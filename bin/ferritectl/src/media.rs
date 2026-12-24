//! The media libraries, the DASD jobs and the dumps (D246 step 4):
//! `media` lists, reads, stores and deletes the files of the CPC's
//! library and of the shared one (D231); `dasd` makes, checks and copies
//! a volume by the SE's jobs, as `ferrite dasd` does on the host; and
//! `dumps` lists the dumps the SE keeps and reads one.
//!
//! A file goes both ways streamed (D241), never whole in memory: a
//! download is written into its new file as it comes, an upload read
//! from its file as it goes. An upload's head goes first, with `Expect:
//! 100-continue`, so the SE refuses one (the name, a precondition, the
//! bound, a lock) before a byte of the body is sent. As for the
//! configuration (D246 Q4), a write sends the `ETag` the user gives as
//! `If-Match`, or `If-None-Match: *` with `--create`; ferritectl never
//! reads an `ETag` itself to write over a change it did not see. The
//! `host` library is the SE's own: no command names it.

use std::fs::File;
use std::io;
use std::path::{Path, PathBuf};

use ferrite_se_api::{
    DasdCheck, DasdCheckResult, DasdCopy, DasdInit, Dump, DumpPart, ListMediaQuery, MediaFile,
    MediaFileQuery, MediaLibrary,
};
use ferrite_se_client::{Client, Precondition, Request};
use serde_json::Value;

use crate::args::Args;
use crate::commands::{columns, get, job_request, job_waited, op, or_dash, record, said, yes_no};
use crate::config::{ERRORS, Write, etag_of};
use crate::machine::{dump_files, new_files, write_new, write_parts};
use crate::orders::image_of;
use crate::outcome::{End, Fail, Outcome};

/// What a command of `media`, `dasd` or `dumps` does.
#[derive(Clone, Debug, PartialEq)]
pub enum Order {
    /// `media <cpc> [list [cpc|shared]]`: both libraries without one.
    List {
        /// The library; `None`: the CPC's, then the shared one.
        library: Option<MediaLibrary>,
    },
    /// `media <cpc> get LIB/PATH --out FILE`.
    Get {
        /// The file.
        file: MediaFileQuery,
        /// The new file here.
        out: PathBuf,
    },
    /// `media <cpc> put LIB/PATH FILE (--if-match ETAG | --create)`.
    Put {
        /// The file.
        file: MediaFileQuery,
        /// The file here that is sent.
        from: PathBuf,
        /// `If-Match` or `--create`.
        write: Write,
    },
    /// `media <cpc> delete LIB/PATH --if-match ETAG`.
    Delete {
        /// The file.
        file: MediaFileQuery,
        /// Its `ETag`, as listed or downloaded.
        etag: String,
    },
    /// `dasd <cpc> init LIB/PATH TYPE [N] ...`: `newDasd`, a job.
    Init(DasdInit),
    /// `dasd <cpc> check LIB/PATH ...`: `checkDasd`, a job.
    Check(DasdCheck),
    /// `dasd <cpc> copy LIB/FROM LIB/TO ...`: `copyDasd`, a job.
    Copy(DasdCopy),
    /// `dumps <cpc>`: the dumps the SE keeps of the CPC's image.
    Dumps,
    /// `dumps <cpc> get <dump> --out FILE [--part P]`.
    DumpGet {
        /// The dump, as listed (`dump-001`).
        dump: String,
        /// FILE: the storage, and the other parts beside it, as `do
        /// <cpc> dump FILE` writes them; with `part`, that part alone.
        out: String,
        /// One part only.
        part: Option<DumpPart>,
    },
}

/// Runs a command of `media`, `dasd` or `dumps`.
pub fn run(c: &Client, args: &Args, cpc: &str, order: &Order) -> Result<End, Fail> {
    match order {
        Order::List { library } => list(c, cpc, library.clone()),
        Order::Get { file, out } => download(c, cpc, file, out),
        Order::Put { file, from, write } => upload(c, cpc, file, from, write),
        Order::Delete { file, etag } => {
            c.delete_medium(cpc, file, etag)?;
            Ok(End::ok(
                Value::Null,
                format!("{cpc}: {} deleted\n", named(file)),
                record(&["deleted".into()]),
            ))
        }
        Order::Init(init) => {
            let r = Request::operation(op("newDasd"), &[cpc]).json(init);
            job_request(c, r, args)
        }
        Order::Check(check) => checked(c, args, cpc, check),
        Order::Copy(copy) => {
            let r = Request::operation(op("copyDasd"), &[cpc]).json(copy);
            job_request(c, r, args)
        }
        Order::Dumps => dumps(c, cpc),
        Order::DumpGet { dump, out, part } => dump_get(c, cpc, dump, out, part.as_ref()),
    }
}

/// A file as the commands name it: `cpc/PATH`, `shared/PATH` or
/// `image/PATH`.
fn named(file: &MediaFileQuery) -> String {
    let library = file.library.as_ref().map_or("cpc", MediaLibrary::name);
    format!("{library}/{}", file.path)
}

/// Who holds a file: the devices that have it attached (`MVS1 0A1`),
/// else `locked` where another process does, else `-`.
fn holders(f: &MediaFile) -> String {
    match f.in_use_by.as_deref() {
        Some(by) if !by.is_empty() => by
            .iter()
            .map(|u| format!("{} {}", u.cpc, u.device.0))
            .collect::<Vec<_>>()
            .join(", "),
        _ if f.locked == Some(true) => "locked".into(),
        _ => "-".into(),
    }
}

/// `media <cpc> [list [cpc|shared|image]]`.
fn list(c: &Client, cpc: &str, library: Option<MediaLibrary>) -> Result<End, Fail> {
    let query = ListMediaQuery { library };
    let with = |r: Request| r.query(&query);
    let (files, value): (Vec<MediaFile>, _) = get(c, "listMedia", &[cpc], Some(&with))?;
    let mut rows = vec![vec![
        "LIBRARY".into(),
        "PATH".into(),
        "KIND".into(),
        "SIZE".into(),
        "MODIFIED".into(),
        "IN USE".into(),
    ]];
    let mut plain = String::new();
    for f in &files {
        let mut kind = f.kind.to_string();
        if let Some(base) = &f.base {
            // With its library, where that is another than the file's.
            let other = f.base_library.as_ref().filter(|l| **l != f.library);
            let other = other.map_or_else(String::new, |l| format!("{l}/"));
            kind.push_str(&format!(" of {other}{base}"));
        }
        let held = holders(f);
        plain.push_str(&record(&[
            f.library.to_string(),
            f.path.clone(),
            f.kind.to_string(),
            f.size.to_string(),
            or_dash(f.modified.as_ref()),
            f.etag.clone(),
            held.clone(),
            or_dash(f.base.as_ref()),
            or_dash(f.base_library.as_ref()),
        ]));
        rows.push(vec![
            f.library.to_string(),
            f.path.clone(),
            kind,
            f.size.to_string(),
            or_dash(f.modified.as_ref()),
            held,
        ]);
    }
    Ok(End::ok(value, columns(&rows), plain))
}

/// A file not written here: what ends the command, the file left out.
fn not_written(what: &str, out: &Path, e: &io::Error) -> Fail {
    Box::new(End::fail(
        Outcome::Failed,
        format!("{what}: {} not written: {e}", out.display()),
    ))
}

/// `media <cpc> get LIB/PATH --out FILE`: the file streamed into a new
/// file here, which must not be there yet; its `ETag` beside, for a
/// later `put` or `delete`.
fn download(c: &Client, cpc: &str, file: &MediaFileQuery, out: &Path) -> Result<End, Fail> {
    new_files(&[out], "media get")?;
    let mut body = c.download_medium(cpc, file)?;
    let Some(tag) = body.etag().map(str::to_owned) else {
        let status = body.status;
        return Err(Box::new(
            End::fail(
                Outcome::Invalid,
                format!(
                    "an answer not of the API ({status}): downloadMedium without its ETag; \
                     nothing written"
                ),
            )
            .with("status", status),
        ));
    };
    let bytes = write_new(out, &mut body).map_err(|e| not_written(&named(file), out, &e))?;
    let shown = out.display().to_string();
    Ok(End::ok(
        Value::Null,
        format!("{cpc}: {} written to {shown}, {bytes} bytes\n", named(file)),
        record(&["written".into(), shown.clone(), bytes.to_string()]),
    )
    .with_etag(tag)
    .with("file", shown)
    .with("bytes", bytes))
}

/// `media <cpc> put LIB/PATH FILE`: the file here streamed to the SE,
/// its length sent first (`Content-Length`), so a file only; the new
/// `ETag` beside.
fn upload(
    c: &Client,
    cpc: &str,
    file: &MediaFileQuery,
    from: &Path,
    write: &Write,
) -> Result<End, Fail> {
    let unreadable = |e: io::Error| -> Fail {
        Box::new(End::fail(
            Outcome::Usage,
            format!("cannot read {}: {e}; nothing sent", from.display()),
        ))
    };
    let mut source = File::open(from).map_err(unreadable)?;
    let meta = source.metadata().map_err(unreadable)?;
    if !meta.is_file() {
        return Err(Box::new(End::fail(
            Outcome::Usage,
            format!("{} is not a file; nothing sent", from.display()),
        )));
    }
    let precondition = match write {
        Write::IfMatch(tag) => Precondition::Matches(tag.clone()),
        Write::Create => Precondition::Absent,
    };
    let length = meta.len();
    let response = c.upload_medium(cpc, file, &precondition, &mut source, length)?;
    let tag = etag_of(&response, "uploadMedium")?;
    let done = if response.status == 201 {
        "created"
    } else {
        "stored"
    };
    Ok(End::ok(
        Value::Null,
        format!("{cpc}: {} {done}, {length} bytes\n", named(file)),
        record(&[done.into(), length.to_string()]),
    )
    .with_etag(tag)
    .with("status", response.status)
    .with("bytes", length))
}

/// `dasd <cpc> check`: the job, waited for as `activate`'s; then the
/// check's exit code, as `ferrite dasd check`'s, and what it means. A
/// check that found errors, or a volume locked and not checked (8, 12),
/// ends with exit code 1, though its job succeeded (N2 to D246 step 3).
fn checked(c: &Client, args: &Args, cpc: &str, check: &DasdCheck) -> Result<End, Fail> {
    let r = Request::operation(op("checkDasd"), &[cpc]).json(check);
    let mut end = job_waited(c, r, args)?;
    let result = end
        .result
        .as_ref()
        .and_then(|j| j.get("result"))
        .and_then(|r| serde_json::from_value::<DasdCheckResult>(r.clone()).ok());
    if let Some(r) = result {
        let meaning = or_dash(r.meaning.as_ref());
        let mut line = format!("exit code {} ({meaning})", r.exit_code);
        if r.repaired == Some(true) {
            line.push_str(", repaired");
        }
        end.table.push_str(&line);
        end.table.push('\n');
        end.plain.push_str(&record(&[
            "check".into(),
            r.exit_code.to_string(),
            meaning.clone(),
            yes_no(r.repaired),
        ]));
        if end.outcome == Outcome::Ok && i64::from(r.exit_code) >= ERRORS {
            end.outcome = Outcome::Failed;
            end.message = Some(format!("the check's exit code {} ({meaning})", r.exit_code));
        }
    }
    Ok(said(end))
}

/// `dumps <cpc>`: the dumps of the CPC's image (D247 C1), the
/// operator's first.
fn dumps(c: &Client, cpc: &str) -> Result<End, Fail> {
    let image = image_of(c, cpc)?;
    let (all, value): (Vec<Dump>, _) = get(c, "listDumps", &[cpc, &image], None)?;
    let mut rows = vec![vec![
        "DUMP".into(),
        "TIME".into(),
        "REASON".into(),
        "SIZE".into(),
    ]];
    let mut plain = String::new();
    for d in &all {
        let fields = vec![
            d.id.clone(),
            d.time.clone(),
            d.reason.to_string(),
            d.size.to_string(),
        ];
        plain.push_str(&record(&fields));
        rows.push(fields);
    }
    Ok(End::ok(value, columns(&rows), plain))
}

/// `dumps <cpc> get <dump> --out FILE [--part P]`: the dump's parts
/// streamed into new files here, as `do <cpc> dump FILE` writes them
/// (FILE, FILE.keys, FILE.txt, FILE.trace when compares were set); with
/// `--part`, that part alone into FILE. None of them may be there yet.
fn dump_get(
    c: &Client,
    cpc: &str,
    dump: &str,
    out: &str,
    part: Option<&DumpPart>,
) -> Result<End, Fail> {
    let Some(part) = part else {
        let files = dump_files(out);
        let paths: Vec<&Path> = files.iter().map(|(_, f)| f.as_path()).collect();
        new_files(&paths, "dumps get")?;
        let image = image_of(c, cpc)?;
        let (table, plain) = write_parts(c, cpc, &image, dump, &files, &format!("{dump}: "))?;
        return Ok(
            End::ok(Value::Null, format!("{dump} written to\n{table}"), plain)
                .with("dump", dump.to_owned()),
        );
    };
    let path = PathBuf::from(out);
    new_files(&[&path], "dumps get")?;
    let image = image_of(c, cpc)?;
    let r = Request::operation(op("getDumpPart"), &[cpc, &image, dump, part.name()]);
    let mut body = c.download(r)?;
    let what = format!("{dump}'s {part}");
    let bytes = write_new(&path, &mut body).map_err(|e| not_written(&what, &path, &e))?;
    Ok(End::ok(
        Value::Null,
        format!("{what} written to {out}, {bytes} bytes\n"),
        record(&[part.to_string(), out.to_owned(), bytes.to_string()]),
    )
    .with("dump", dump.to_owned()))
}
