//! The CPC's configuration resources (D246 step 3): `cpc.toml`
//! (`config`), the reset and load profiles (`profile`), the IOCDS slots
//! with their sources, builds, reports and IOCDSs (`iocds`), and
//! `emio.toml` with its entries (`devmap`).
//!
//! A read writes the file on standard output, as stored (TOML with its
//! comments, or the IOCP source), and its `ETag` on standard error as
//! `etag <value>` (`--json`: `etag`). A write sends the `ETag` the user
//! gives as `If-Match`, or `If-None-Match: *` with `--create` where the
//! write creates (D220 E1): `ferritectl` never reads an `ETag` itself to
//! write over a change it did not see (D246 Q4), and a 412 is exit code 1
//! with the SE's problem.

use std::io::Read;
use std::path::PathBuf;

use ferrite_se_api::{
    BuildIocdsRequest, ChangeIocdsSlotRequest, IocdsSlot, ProfileKind, ProfileSummary, StoreResult,
    TEXT, TOML, TomlDocument,
};
use ferrite_se_client::{Client, Request, Response};
use serde_json::Value;

use crate::args::Args;
use crate::commands::{answer, columns, job_waited, op, or_dash, record, said, yes_no};
use crate::outcome::{End, Fail, Outcome};

/// How a write meets the SE's preconditions (D220 E1).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Write {
    /// `If-Match`: the `ETag` a read wrote, quoted.
    IfMatch(String),
    /// `If-None-Match: *`: only where nothing is there yet.
    Create,
}

impl Write {
    fn apply(&self, r: Request) -> Request {
        match self {
            Self::IfMatch(tag) => r.header("If-Match", tag.clone()),
            Self::Create => r.header("If-None-Match", "*"),
        }
    }
}

/// A file to send: a path, or `-` for standard input.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Source(pub PathBuf);

impl Source {
    /// The file's text: a usage error where it cannot be read or is not
    /// UTF-8, with nothing sent.
    fn text(&self) -> Result<String, Fail> {
        let unreadable = |e: std::io::Error| -> Fail {
            Box::new(End::fail(
                Outcome::Usage,
                format!("cannot read {}: {e}; nothing sent", self.0.display()),
            ))
        };
        let mut bytes = Vec::new();
        if self.0.as_os_str() == "-" {
            std::io::stdin()
                .read_to_end(&mut bytes)
                .map_err(unreadable)?;
        } else {
            bytes = std::fs::read(&self.0).map_err(unreadable)?;
        }
        String::from_utf8(bytes).map_err(|_| {
            Box::new(End::fail(
                Outcome::Usage,
                format!("{} is not UTF-8 text; nothing sent", self.0.display()),
            ))
        })
    }
}

/// What a configuration command does.
#[derive(Clone, Debug, PartialEq)]
pub enum Order {
    /// `config <cpc> [get]`: `cpc.toml`.
    ConfigGet,
    /// `config <cpc> put <file>`.
    ConfigPut {
        /// The new `cpc.toml`.
        file: Source,
        /// Its precondition: `If-Match` only.
        write: Write,
    },
    /// `profile <cpc> [list [reset|load]]`: both kinds without one.
    ProfileList {
        /// The kind; `None`: reset, then load.
        kind: Option<ProfileKind>,
    },
    /// `profile <cpc> get reset|load <name>`.
    ProfileGet {
        /// Its kind.
        kind: ProfileKind,
        /// Its name.
        name: String,
    },
    /// `profile <cpc> put reset|load <name> <file>`.
    ProfilePut {
        /// Its kind.
        kind: ProfileKind,
        /// Its name.
        name: String,
        /// The profile.
        file: Source,
        /// `If-Match` or `--create`.
        write: Write,
    },
    /// `profile <cpc> delete reset|load <name>`.
    ProfileDelete {
        /// Its kind.
        kind: ProfileKind,
        /// Its name.
        name: String,
        /// The `ETag` read.
        etag: String,
    },
    /// `iocds <cpc> [list]`: the slots.
    IocdsList,
    /// `iocds <cpc> get <slot>`.
    IocdsGet {
        /// The slot.
        slot: String,
    },
    /// `iocds <cpc> protect <slot> on|off`: the write protection.
    IocdsProtect {
        /// The slot.
        slot: String,
        /// On or off.
        on: bool,
        /// The slot's `ETag` read.
        etag: String,
    },
    /// `iocds <cpc> erase <slot>`: its IOCDS and report, not its source.
    IocdsErase {
        /// The slot.
        slot: String,
        /// The slot's `ETag` read.
        etag: String,
    },
    /// `iocds <cpc> build <slot> [--check]`: a job.
    IocdsBuild {
        /// The slot.
        slot: String,
        /// Check only: the report, nothing written.
        check: bool,
    },
    /// `iocds <cpc> report <slot>`: the last written build's report.
    IocdsReport {
        /// The slot.
        slot: String,
    },
    /// `iocds <cpc> data <slot>`: the IOCDS as stored.
    IocdsData {
        /// The slot.
        slot: String,
    },
    /// `iocds <cpc> source get <slot>`.
    SourceGet {
        /// The slot.
        slot: String,
    },
    /// `iocds <cpc> source put <slot> <file>`.
    SourcePut {
        /// The slot.
        slot: String,
        /// The IOCP source.
        file: Source,
        /// `If-Match` or `--create`.
        write: Write,
    },
    /// `devmap <cpc> [get]`: `emio.toml`.
    DevmapGet,
    /// `devmap <cpc> put <file>`.
    DevmapPut {
        /// The new `emio.toml`.
        file: Source,
        /// Its precondition: `If-Match` only.
        write: Write,
    },
    /// `devmap <cpc> entry get <device>`: the table `device.<number>`.
    EntryGet {
        /// The device.
        device: String,
    },
    /// `devmap <cpc> entry put <device> <file>`: the file holds the
    /// entry's keys, as `entry get` writes them.
    EntryPut {
        /// The device.
        device: String,
        /// The entry's keys, TOML.
        file: Source,
        /// `If-Match` (the map's) or `--create`.
        write: Write,
    },
    /// `devmap <cpc> entry delete <device>`.
    EntryDelete {
        /// The device.
        device: String,
        /// The map's `ETag` read.
        etag: String,
    },
}

/// Runs a configuration command.
pub fn run(c: &Client, args: &Args, cpc: &str, order: &Order) -> Result<End, Fail> {
    let json = args.format == crate::args::Format::Json;
    match order {
        Order::ConfigGet => read_toml(c, json, "getConfiguration", &[cpc]),
        Order::ConfigPut { file, write } => {
            let r = toml_body(Request::operation(op("putConfiguration"), &[cpc]), file)?;
            stored(
                c,
                write.apply(r),
                "putConfiguration",
                &format!("{cpc}: cpc.toml"),
            )
        }
        Order::ProfileList { kind } => profiles(c, cpc, kind.as_ref()),
        Order::ProfileGet { kind, name } => {
            read_toml(c, json, "getProfile", &[cpc, kind.name(), name])
        }
        Order::ProfilePut {
            kind,
            name,
            file,
            write,
        } => {
            let r = Request::operation(op("putProfile"), &[cpc, kind.name(), name]);
            let r = toml_body(r, file)?;
            let what = format!("{cpc}: {kind} profile {name}");
            stored(c, write.apply(r), "putProfile", &what)
        }
        Order::ProfileDelete { kind, name, etag } => {
            let r = Request::operation(op("deleteProfile"), &[cpc, kind.name(), name])
                .header("If-Match", etag.clone());
            deleted(c, r, &format!("{cpc}: {kind} profile {name}"))
        }
        Order::IocdsList => slots(c, cpc),
        Order::IocdsGet { slot } => {
            let response = c.send(Request::operation(op("getIocdsSlot"), &[cpc, slot]))?;
            slot_end(&response, "getIocdsSlot")
        }
        Order::IocdsProtect { slot, on, etag } => {
            let change = ChangeIocdsSlotRequest {
                write_protected: Some(*on),
                ..ChangeIocdsSlotRequest::default()
            };
            let r = Request::operation(op("changeIocdsSlot"), &[cpc, slot])
                .header("If-Match", etag.clone())
                .json(&change)?;
            slot_end(&c.send(r)?, "changeIocdsSlot")
        }
        Order::IocdsErase { slot, etag } => {
            let r =
                Request::operation(op("eraseIocds"), &[cpc, slot]).header("If-Match", etag.clone());
            deleted(c, r, &format!("{cpc}: the IOCDS of slot {slot}")).map(|mut end| {
                end.table = format!("{cpc}: the IOCDS of slot {slot} erased, its source kept\n");
                end
            })
        }
        Order::IocdsBuild { slot, check } => build(c, args, cpc, slot, *check),
        Order::IocdsReport { slot } => read_text(c, json, "getIocpReport", &[cpc, slot], false),
        Order::IocdsData { slot } => read_text(c, json, "getIocds", &[cpc, slot], false),
        Order::SourceGet { slot } => read_text(c, json, "getIocpSource", &[cpc, slot], true),
        Order::SourcePut { slot, file, write } => {
            let text = file.text()?;
            let r =
                Request::operation(op("putIocpSource"), &[cpc, slot]).body(TEXT, text.into_bytes());
            let what = format!("{cpc}: the IOCP source of slot {slot}");
            stored(c, write.apply(r), "putIocpSource", &what)
        }
        Order::DevmapGet => read_toml(c, json, "getDeviceMap", &[cpc]),
        Order::DevmapPut { file, write } => {
            let r = toml_body(Request::operation(op("putDeviceMap"), &[cpc]), file)?;
            stored(
                c,
                write.apply(r),
                "putDeviceMap",
                &format!("{cpc}: emio.toml"),
            )
        }
        Order::EntryGet { device } => entry(c, cpc, device),
        Order::EntryPut {
            device,
            file,
            write,
        } => {
            let path = file.0.display().to_string();
            let entry: TomlDocument = file.text()?.parse().map_err(|e| {
                Box::new(End::fail(
                    Outcome::Usage,
                    format!("{path} is not TOML: {e}; nothing sent"),
                ))
            })?;
            let r = Request::operation(op("putDeviceMapEntry"), &[cpc, device]).json(&entry)?;
            let what = format!("{cpc}: the entry of device {device}");
            stored(c, write.apply(r), "putDeviceMapEntry", &what)
        }
        Order::EntryDelete { device, etag } => {
            let r = Request::operation(op("deleteDeviceMapEntry"), &[cpc, device])
                .header("If-Match", etag.clone());
            deleted(c, r, &format!("{cpc}: the entry of device {device}"))
        }
    }
}

/// A file's TOML as the body, as it is, with its comments.
fn toml_body(r: Request, file: &Source) -> Result<Request, Fail> {
    Ok(r.body(TOML, file.text()?.into_bytes()))
}

/// The `ETag` an answer must have: one without it is not the API's.
pub(crate) fn etag_of(response: &Response, id: &str) -> Result<String, Fail> {
    response.etag().map(str::to_owned).ok_or_else(|| {
        Box::new(
            End::fail(
                Outcome::Invalid,
                format!(
                    "an answer not of the API ({}): {id} without its ETag",
                    response.status
                ),
            )
            .with("status", response.status),
        )
    })
}

/// A body that is UTF-8 text, else not the API's.
fn text_of(response: &Response, id: &str) -> Result<String, Fail> {
    String::from_utf8(response.body.clone()).map_err(|_| {
        Box::new(
            End::fail(
                Outcome::Invalid,
                format!(
                    "an answer not of the API ({}): {id} not UTF-8",
                    response.status
                ),
            )
            .with("status", response.status),
        )
    })
}

/// A TOML file read: as stored for a person and a script, as its JSON
/// (`TomlDocument`) for `--json`; its `ETag` beside.
fn read_toml(c: &Client, json: bool, id: &str, values: &[&str]) -> Result<End, Fail> {
    let accept = if json { ferrite_se_api::JSON } else { TOML };
    let response = c.send(Request::operation(op(id), values).header("Accept", accept))?;
    let tag = etag_of(&response, id)?;
    let end = if json {
        let doc: Value = response.json()?;
        End::ok(doc, String::new(), String::new())
    } else {
        let text = text_of(&response, id)?;
        End::ok(Value::Null, text.clone(), text)
    };
    Ok(end.with_etag(tag))
}

/// A text read: the IOCP source (with its `ETag`), a report, an IOCDS.
fn read_text(
    c: &Client,
    json: bool,
    id: &str,
    values: &[&str],
    has_etag: bool,
) -> Result<End, Fail> {
    let response = c.send(Request::operation(op(id), values))?;
    let tag = has_etag.then(|| etag_of(&response, id)).transpose()?;
    let text = text_of(&response, id)?;
    let mut end = if json {
        End::ok(Value::String(text), String::new(), String::new())
    } else {
        End::ok(Value::Null, text.clone(), text)
    };
    if let Some(tag) = tag {
        end = end.with_etag(tag);
    }
    Ok(end)
}

/// A write's answer (`Stored`): created or replaced, whether the file's
/// comments were dropped and where the old file was kept; the new
/// `ETag` beside, for the next write.
fn stored(c: &Client, request: Request, id: &str, what: &str) -> Result<End, Fail> {
    let response = c.send(request)?;
    let tag = etag_of(&response, id)?;
    let value: Value = response.json()?;
    let result: StoreResult = serde_json::from_value(value.clone()).map_err(|e| {
        Box::new(
            End::fail(
                Outcome::Invalid,
                format!("an answer not of the API ({}): {id}: {e}", response.status),
            )
            .with("status", response.status),
        )
    })?;
    let done = if response.status == 201 {
        "created"
    } else {
        "stored"
    };
    let mut table = format!("{what} {done}");
    if result.comments_dropped == Some(true) {
        table.push_str(", without the old file's comments");
    }
    if let Some(kept) = &result.kept_as {
        table.push_str(&format!(", the old file kept as {kept}"));
    }
    table.push('\n');
    let plain = record(&[
        done.into(),
        yes_no(result.comments_dropped),
        or_dash(result.kept_as.as_ref()),
    ]);
    Ok(End::ok(value, table, plain).with_etag(tag))
}

/// A delete's answer, 204.
fn deleted(c: &Client, request: Request, what: &str) -> Result<End, Fail> {
    c.send(request)?;
    Ok(End::ok(
        Value::Null,
        format!("{what} deleted\n"),
        record(&["deleted".into()]),
    ))
}

/// `profile <cpc> list [<kind>]`.
fn profiles(c: &Client, cpc: &str, kind: Option<&ProfileKind>) -> Result<End, Fail> {
    let kinds = match kind {
        Some(k) => vec![k.clone()],
        None => vec![ProfileKind::Reset, ProfileKind::Load],
    };
    let mut all: Vec<ProfileSummary> = Vec::new();
    for kind in &kinds {
        let r = Request::operation(op("listProfiles"), &[cpc, kind.name()]);
        let (list, _): (Vec<ProfileSummary>, Value) = answer(c, Ok(r), "listProfiles")?;
        all.extend(list);
    }
    let mut rows = vec![vec![
        "KIND".into(),
        "NAME".into(),
        "IN USE".into(),
        "DESCRIPTION".into(),
    ]];
    let mut plain = String::new();
    for p in &all {
        let fields = vec![
            p.kind.to_string(),
            p.name.clone(),
            yes_no(Some(p.in_use)),
            or_dash(p.description.as_ref()),
        ];
        plain.push_str(&record(&fields));
        rows.push(fields);
    }
    let value = serde_json::to_value(&all).unwrap_or(Value::Null);
    Ok(End::ok(value, columns(&rows), plain))
}

/// A slot's fields as a record of `--plain`.
fn slot_record(s: &IocdsSlot) -> Vec<String> {
    vec![
        s.slot.clone(),
        or_dash(s.name.as_ref()),
        yes_no(Some(s.active)),
        yes_no(Some(s.write_protected)),
        or_dash(s.built.as_ref()),
        yes_no(s.current),
        or_dash(s.unusable.as_ref()),
    ]
}

/// `iocds <cpc> [list]`.
fn slots(c: &Client, cpc: &str) -> Result<End, Fail> {
    let r = Request::operation(op("listIocds"), &[cpc]);
    let (all, value): (Vec<IocdsSlot>, Value) = answer(c, Ok(r), "listIocds")?;
    let mut rows = vec![vec![
        "SLOT".into(),
        "NAME".into(),
        "ACTIVE".into(),
        "PROTECTED".into(),
        "BUILT".into(),
        "CURRENT".into(),
        "UNUSABLE".into(),
    ]];
    let mut plain = String::new();
    for s in &all {
        let fields = slot_record(s);
        plain.push_str(&record(&fields));
        rows.push(fields);
    }
    Ok(End::ok(value, columns(&rows), plain))
}

/// A slot as the SE answered it (`getIocdsSlot`, `changeIocdsSlot`),
/// with its `ETag`.
fn slot_end(response: &Response, id: &str) -> Result<End, Fail> {
    let tag = etag_of(response, id)?;
    let value: Value = response.json()?;
    let s: IocdsSlot = serde_json::from_value(value.clone()).map_err(|e| {
        Box::new(
            End::fail(
                Outcome::Invalid,
                format!("an answer not of the API ({}): {id}: {e}", response.status),
            )
            .with("status", response.status),
        )
    })?;
    let mut facts = vec![vec!["slot".to_owned(), s.slot.clone()]];
    let optional = [
        ("name", s.name.clone()),
        ("active", Some(yes_no(Some(s.active)))),
        ("write-protected", Some(yes_no(Some(s.write_protected)))),
        ("built", s.built.clone()),
        ("source checksum", s.source_checksum.clone()),
        ("current", s.current.map(|c| yes_no(Some(c)))),
        ("unusable", s.unusable.clone()),
    ];
    for (k, v) in optional {
        if let Some(v) = v {
            facts.push(vec![k.into(), v]);
        }
    }
    Ok(End::ok(value, columns(&facts), record(&slot_record(&s))).with_etag(tag))
}

/// `iocds <cpc> build <slot>`: the SE's job, waited for as `activate` is;
/// IOCP's return code, and with `--check` the report, after the job's
/// line. A check that found errors (return code 8 or more) ends with exit
/// code 1, as a build of the source would fail (N2 to D246 step 3); a
/// build that failed for its source's errors names the command that
/// gives their report (N3).
fn build(c: &Client, args: &Args, cpc: &str, slot: &str, check: bool) -> Result<End, Fail> {
    let request = BuildIocdsRequest {
        check: check.then_some(true),
        ..BuildIocdsRequest::default()
    };
    let r = Request::operation(op("buildIocds"), &[cpc, slot]).json(&request);
    let mut end = job_waited(c, r, args)?;
    let result = end
        .result
        .as_ref()
        .and_then(|v| v.get("result"))
        .and_then(Value::as_object);
    let mut code = None;
    if let Some(result) = result {
        code = result.get("return_code").and_then(Value::as_i64);
        let report = result
            .get("report")
            .and_then(Value::as_str)
            .map(str::to_owned);
        if let Some(code) = code {
            end.table.push_str(&format!("return code {code}\n"));
        }
        if let Some(report) = report {
            end.table.push_str(&report);
            end.plain.push_str(&report);
        }
    }
    match (end.outcome, code) {
        (Outcome::Ok, Some(code)) if code >= ERRORS => {
            end.outcome = Outcome::Failed;
            end.message = Some(format!("IOCP return code {code}: the source has errors"));
        }
        (Outcome::Failed, Some(code)) if code >= ERRORS && !check => {
            if let Some(m) = &mut end.message {
                m.push_str(&format!(
                    "; the report: ferritectl iocds {cpc} build {slot} --check"
                ));
            }
        }
        _ => {}
    }
    Ok(said(end))
}

/// The least return code of a check that found errors: IOCP's 8, and
/// `ferrite dasd check`'s 8 (errors) and 12 (the volume locked, not
/// checked); 4 is warnings, a check that passed.
pub(crate) const ERRORS: i64 = 8;

/// `devmap <cpc> entry get <device>`: the entry's keys as TOML, as
/// `entry put` takes them; the map's `ETag` beside.
fn entry(c: &Client, cpc: &str, device: &str) -> Result<End, Fail> {
    let id = "getDeviceMapEntry";
    let response = c.send(Request::operation(op(id), &[cpc, device]))?;
    let tag = etag_of(&response, id)?;
    let value: Value = response.json()?;
    let doc: TomlDocument = serde_json::from_value(value.clone()).map_err(|e| {
        Box::new(
            End::fail(
                Outcome::Invalid,
                format!("an answer not of the API ({}): {id}: {e}", response.status),
            )
            .with("status", response.status),
        )
    })?;
    let text = doc.to_string();
    Ok(End::ok(value, text.clone(), text).with_etag(tag))
}
