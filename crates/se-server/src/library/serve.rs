//! The operations on one media file (D231 step 2): `downloadMedium`,
//! `uploadMedium` and `deleteMedium`.
//!
//! Each names its file by a library and a path, checked at its use
//! ([`resolve`]). A file that a CPC has attached is not written over,
//! deleted or downloaded while it is written: the devices of this SE's CPC
//! that hold it are named (`in_use_by`), and the media lock (D59, D60)
//! answers for the CPCs of the host, this one's included. A download holds
//! a shared lock on its file until its last byte is sent, so that no CPC
//! attaches the volume read-write while it is copied (D231 Q3); a delete
//! and an upload over a file hold an exclusive one until the file is gone
//! or replaced. An upload is written to a temporary file in the same
//! directory, a dot-file that no listing shows, and renamed over the old
//! file, or linked as the new one, when it is complete. A file's sidecar
//! and tracks file (`<file>.ferrite.toml`, `<file>.ferrite.tracks`; D199
//! Q1, D219) go with it: a delete removes them, and so does an upload
//! once its file is in place, as they hold what the volume there before
//! had; they are listed, downloaded and uploaded as files of their own,
//! so that an image uploaded before its sidecar keeps the sidecar.

use std::fs::{File, OpenOptions};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime};

use ferrite_media::lock::{self, Lock, LockError};
use ferrite_media::name::{self, Library};
use ferrite_se_api::{FieldError, LOCK_HELD, MediaFileQuery, Problem, ProblemType};
use ferrite_system::{place, space, stamp};

use super::list::etag;
use super::resolve::{Resolved, resolve};
use crate::{Se, failed, problem};

/// The largest upload (413 beyond): above the image of any volume Ferrite
/// attaches, uncompressed, and of any tape a client would send whole.
pub(crate) const UPLOAD_LIMIT: u64 = 64 << 30;

/// An upload longer than this keeps [`space::RESERVE`] free, as a release
/// and a system's bases do: a volume stops no CPC whose shadow files are
/// on the same file system. A shorter one, a deck or a sidecar, needs its
/// own room alone.
const LARGE: u64 = 64 << 20;

/// The start of the name of an upload's temporary file: a dot-file, which
/// no listing shows and no client can name.
const TEMP_PREFIX: &str = ".ferrite-upload-";

/// A temporary file left unchanged and unlocked this long is one of an
/// upload that never ended ([`sweep`]): far longer than an upload takes
/// between making its file and locking it, or between its last write and
/// its rename.
const LEFT_FOR: Duration = Duration::from_secs(600);

/// A new name for an upload's temporary file, of this process and its
/// count.
fn temp_name() -> String {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    format!(
        "{TEMP_PREFIX}{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    )
}

/// Removes under `root`, the root of `library`, the temporary files of
/// uploads that never ended, as an SE killed during an upload leaves
/// them; returns their paths in the library. Each is a file with an
/// upload's name, unchanged for [`LEFT_FOR`] and locked by none, since an
/// upload under way holds its file locked, whichever SE serves it: the
/// shared library is every CPC's. No link is followed, and neither the
/// CPC directory's control entries nor dot-directories are entered, as
/// no upload goes there.
pub(crate) fn sweep(root: &Path, library: Library) -> Vec<String> {
    let mut swept = Vec::new();
    let mut dirs = vec![(root.to_path_buf(), String::new())];
    while let Some((dir, shown)) = dirs.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let Ok(name) = entry.file_name().into_string() else {
                continue;
            };
            let Ok(m) = entry.metadata() else { continue };
            let path = entry.path();
            let named = if shown.is_empty() {
                name.clone()
            } else {
                format!("{shown}/{name}")
            };
            if m.is_dir() {
                let control =
                    shown.is_empty() && library == Library::Cpc && name::is_control(&name);
                if !name.starts_with('.') && !control {
                    dirs.push((path, named));
                }
            } else if m.is_file() && name.starts_with(TEMP_PREFIX) && left(&path, &m) {
                swept.push(named);
            }
        }
    }
    swept.sort();
    swept
}

/// Whether the file `path`, of the metadata `m`, is one an upload left:
/// unchanged for [`LEFT_FOR`] and locked by none; then it is removed, under
/// its lock.
fn left(path: &Path, m: &std::fs::Metadata) -> bool {
    let old = m
        .modified()
        .ok()
        .and_then(|t| SystemTime::now().duration_since(t).ok())
        .is_some_and(|age| age >= LEFT_FOR);
    if !old {
        return false;
    }
    let Ok(file) = OpenOptions::new().read(true).write(true).open(path) else {
        return false;
    };
    lock::lock(&file, Lock::Exclusive).is_ok() && std::fs::remove_file(path).is_ok()
}

/// The operation whose body is streamed into its file, rather than read
/// whole first.
pub(crate) fn streams(op: &str) -> bool {
    op == "uploadMedium"
}

/// A request on one media file: its query and its preconditions.
#[derive(Debug)]
pub(crate) struct Request {
    pub(crate) library: Library,
    pub(crate) path: String,
    /// `If-Match`.
    pub(crate) if_match: Option<String>,
    /// `If-None-Match`.
    pub(crate) if_none_match: Option<String>,
}

impl Request {
    /// The request of `query`: 422 for a library this version does not
    /// know.
    pub(crate) fn of(
        query: MediaFileQuery,
        if_match: Option<String>,
        if_none_match: Option<String>,
    ) -> Result<Self, Problem> {
        let library = super::library_of(query.library.as_ref()).ok_or_else(|| {
            Problem::invalid(vec![FieldError::parameter(
                "library",
                "cpc, shared or image; host is refused",
            )])
        })?;
        Ok(Self {
            library,
            path: query.path,
            if_match,
            if_none_match,
        })
    }
}

/// Whether `If-Match` admits the file whose ETag is `tag`: `*`, or one of
/// its tags, compared strongly (RFC 9110 13.1.1).
fn admits(if_match: &str, tag: &str) -> bool {
    if_match.trim() == "*" || if_match.split(',').any(|t| t.trim() == tag)
}

/// 412 `changed`.
fn changed(detail: impl Into<String>) -> Problem {
    problem(ProblemType::Changed, 412, detail)
}

/// 428 `precondition-required`.
fn precondition_required(path: &str, what: &str) -> Problem {
    problem(
        ProblemType::PreconditionRequired,
        428,
        format!("{path}: {what}"),
    )
}

/// 404 for a path that names no file.
pub(super) fn no_file(path: &str, m: Option<&std::fs::Metadata>) -> Problem {
    let detail = match m {
        Some(m) if m.is_dir() => format!("{path} is a directory"),
        Some(_) => format!("{path} is not a file"),
        None => format!("no file {path}"),
    };
    problem(ProblemType::NotFound, 404, detail)
}

/// 413, a problem of the codec's: no type of the API's.
pub(crate) fn too_large(detail: impl Into<String>) -> Problem {
    Problem {
        status: Some(413),
        detail: Some(detail.into()),
        ..Problem::default()
    }
}

fn io_failed(path: &Path, e: &io::Error) -> Problem {
    let dir = path.parent().unwrap_or(path);
    crate::job_failed(failed(format!("{}: {e}", path.display())), dir)
}

/// The bytes that must be free for an upload of `length`.
fn needed(length: u64) -> u64 {
    if length > LARGE {
        length.saturating_add(space::RESERVE)
    } else {
        length
    }
}

/// 507 for an upload of `length` bytes, or of more than the `written`
/// that came, to a file in `dir` with `free` bytes left.
fn no_room(shown: &str, length: Option<u64>, written: u64, free: Option<u64>) -> Problem {
    let needs = match length {
        Some(n) => format!("{} MiB", space::mib(n)),
        None => format!("more than {} MiB", written >> 20),
    };
    // What came of one without a length passed the bound to be told so.
    let large = length.unwrap_or(written) > LARGE;
    let reserve = if large {
        let mib = space::RESERVE >> 20;
        format!("{mib} MiB more stay free for the CPCs' shadow files, but ")
    } else {
        String::new()
    };
    let free = free.map_or_else(
        || "its file system is full".to_string(),
        |free| format!("{} MiB are free there", free >> 20),
    );
    crate::no_space(format!(
        "{shown}: the upload needs {needs}, and {reserve}{free}"
    ))
}

/// Whether a rename failed as another program holds the file open
/// without letting it be replaced: a sharing or lock violation, or the
/// access denied that `MoveFileEx` gives for it, on Windows; never
/// elsewhere, where a rename replaces an open file.
fn held_open(e: &io::Error) -> bool {
    cfg!(windows) && matches!(e.raw_os_error(), Some(5 | 32 | 33))
}

/// A rename onto `target`, `shown` to the client, failed: 409 `in-use`
/// where another program holds the file open (D231), else 500.
fn rename_failed(target: &Path, shown: &str, e: &io::Error) -> Problem {
    if held_open(e) {
        problem(
            ProblemType::InUse,
            409,
            format!("{shown}: another program holds it open, so it cannot be replaced: {e}"),
        )
    } else {
        io_failed(target, e)
    }
}

impl Se {
    /// 409 `in-use` for the file `path`, with the devices of this SE's CPC
    /// that hold it.
    fn in_use(&self, path: &Path, shown: &str, why: &str) -> Problem {
        let mut p = problem(ProblemType::InUse, 409, format!("{shown}: {why}"));
        p.in_use_by = self.devices().holding(path).map(Into::into);
        p
    }

    /// The file `path` locked as `mode`, or 409 `in-use`; first 409 if a
    /// device of this SE's CPC holds it, for a shared lock only if the
    /// device writes it: a volume attached read-only, or a base image
    /// under shadow files, is read under its shared lock.
    pub(super) fn locked(&self, path: &Path, shown: &str, mode: Lock) -> Result<File, Problem> {
        let devices = self.devices();
        let by = match mode {
            Lock::Shared => devices.writing(path),
            Lock::Exclusive => devices.holding(path),
        };
        if let Some(by) = by {
            let mut p = problem(
                ProblemType::InUse,
                409,
                format!("{shown}: a device of the CPC has it attached"),
            );
            p.in_use_by = Some(by.into());
            return Err(p);
        }
        // A print or punch file that another CPC writes has no lock on
        // Windows, and one taken here would fail its writes.
        let locked = lock::open_to_lock(path, lock::WAIT)
            .and_then(|file| lock::lock(&file, mode).map(|()| file));
        match locked {
            Ok(file) => Ok(file),
            Err(LockError::InUse) => Err(self.in_use(path, shown, LOCK_HELD)),
            Err(LockError::Io(e)) => Err(io_failed(path, &e)),
        }
    }

    /// 409 for a base that Ferrite placed for a system, which the record
    /// beside it names ([`stamp::recorded`]): the shadow files of any CPC
    /// may rest on one of the shared library, also of a CPC that this SE
    /// knows nothing of, and those of its image on one of its own, so it
    /// is never changed through the API.
    pub(super) fn not_placed(
        &self,
        library: Library,
        path: &Path,
        shown: &str,
    ) -> Result<(), Problem> {
        let why = match stamp::recorded(path) {
            Ok(None) => return Ok(()),
            Ok(Some(_)) if library != Library::Shared => {
                "a base that Ferrite placed for a system, of its image's own: the image's shadow \
                 files rest on it, so it is not replaced, repaired or deleted through the SE; it \
                 goes when the system is taken off its CPC"
                    .to_string()
            }
            Ok(Some(_)) => {
                "a base that Ferrite placed for a system: the shadow files of other CPCs may rest \
                 on it, so it is not replaced, repaired or deleted through the SE; a system's \
                 bases are taken away on the SE's host"
                    .to_string()
            }
            Err(_) => format!(
                "the record of its directory's bases ({}) cannot be read, so whether it is one \
                 of them is not known",
                place::PLACED
            ),
        };
        Err(problem(
            ProblemType::WrongState,
            409,
            format!("{shown}: {why}"),
        ))
    }

    /// 409 for a file that shadow files rest on, before it is replaced or
    /// deleted: a system's base ([`Se::not_placed`]), or another base image
    /// with shadow files that the CPC's devices name (D133), `has-shadows`.
    fn no_base(&self, library: Library, path: &Path, shown: &str) -> Result<(), Problem> {
        self.not_placed(library, path, shown)?;
        let names: Vec<_> = self
            .devices()
            .shadows_of(path)
            .iter()
            .filter(|s| std::fs::symlink_metadata(s).is_ok())
            .filter_map(|s| s.file_name())
            .map(|n| n.to_string_lossy().into_owned())
            .collect();
        if names.is_empty() {
            return Ok(());
        }
        Err(problem(
            ProblemType::HasShadows,
            409,
            format!(
                "{shown}: a base image with the shadow files {}",
                names.join(", ")
            ),
        ))
    }

    /// An existing file of a library: 404 for none, or a directory.
    fn existing(&self, req: &Request) -> Result<Resolved, Problem> {
        let root = self.library_root(req.library)?;
        let found = resolve(&root, req.library, &req.path, false)?;
        match &found.metadata {
            Some(m) if m.is_file() => Ok(found),
            m => Err(no_file(&req.path, m.as_ref())),
        }
    }

    /// `downloadMedium`: the file, held with a shared lock, its length and
    /// its ETag. A file a CPC writes is refused, 409 `in-use`; one only
    /// read, as a base image under shadow files or a volume attached
    /// read-only, is sent.
    pub(crate) fn download(&self, req: &Request) -> Result<(File, u64, String), Problem> {
        let found = self.existing(req)?;
        let file = self.locked(&found.path, &req.path, Lock::Shared)?;
        let m = file.metadata().map_err(|e| io_failed(&found.path, &e))?;
        Ok((file, m.len(), etag(&m)))
    }

    /// `deleteMedium`: a file not in use whose ETag `If-Match` names, and
    /// no base ([`Se::no_base`]); its sidecar and tracks file with it.
    pub(crate) fn delete(&self, req: &Request) -> Result<(), Problem> {
        let found = self.existing(req)?;
        self.not_held(&found.path, &req.path)?;
        let Some(if_match) = &req.if_match else {
            return Err(precondition_required(
                &req.path,
                "a delete takes If-Match, the ETag read",
            ));
        };
        self.no_base(req.library, &found.path, &req.path)?;
        let file = self.locked(&found.path, &req.path, Lock::Exclusive)?;
        let m = file.metadata().map_err(|e| io_failed(&found.path, &e))?;
        if !admits(if_match, &etag(&m)) {
            return Err(changed(format!(
                "{}: changed since it was read (its ETag is {})",
                req.path,
                etag(&m)
            )));
        }
        std::fs::remove_file(&found.path).map_err(|e| io_failed(&found.path, &e))?;
        super::remove_companions(&found.path, &req.path, "deleted")?;
        drop(file);
        Ok(())
    }

    /// `uploadMedium`, the checks that need no body: the name (422, 403),
    /// the preconditions (428, 412), a name that differs from one there
    /// only in case (409 `exists`, D231 R4), a length beyond
    /// [`UPLOAD_LIMIT`] (413), a base (409, [`Se::no_base`]), a file in use
    /// (409), a length beyond what is free (507); then the directories
    /// that the path names and are not there, and the temporary file.
    pub(crate) fn upload(&self, req: &Request, length: Option<u64>) -> Result<Upload, Problem> {
        let root = self.library_root(req.library)?;
        let found = match resolve(&root, req.library, &req.path, false) {
            Ok(found) if found.metadata.is_some() => found,
            Ok(_) => resolve(&root, req.library, &req.path, true)?,
            Err(p) if p.problem_type() == Some(ProblemType::NotFound) => {
                resolve(&root, req.library, &req.path, true)?
            }
            Err(p) => return Err(p),
        };
        self.not_held(&found.path, &req.path)?;
        if let Some(m) = &found.metadata
            && !m.is_file()
        {
            return Err(problem(
                ProblemType::Exists,
                409,
                format!("{} is a directory", req.path),
            ));
        }
        if let Some(twin) = case_twin(&found.path) {
            let mut shown = found.components.clone();
            shown.pop();
            shown.push(twin);
            return Err(problem(
                ProblemType::Exists,
                409,
                format!(
                    "{}: the library has {}, a name that differs only in case, which \
                     Windows and macOS take for the same file",
                    req.path,
                    shown.join("/")
                ),
            ));
        }
        let created = found.metadata.is_none();
        if created && let Some(m) = super::long_path(&req.path, &found.path) {
            self.say(m);
        }
        match (created, &req.if_match, req.if_none_match.as_deref()) {
            (_, _, Some(other)) if other.trim() != "*" => {
                return Err(Problem::invalid(vec![FieldError::parameter(
                    "If-None-Match",
                    "only `*`, for a write that creates",
                )]));
            }
            (_, None, None) => {
                return Err(precondition_required(
                    &req.path,
                    "an upload takes If-None-Match: * for a new file, or If-Match with the \
                     ETag read for one it replaces",
                ));
            }
            (false, _, Some(_)) => {
                return Err(changed(format!("{} exists", req.path)));
            }
            (true, Some(_), _) => {
                return Err(changed(format!("no file {}", req.path)));
            }
            _ => {}
        }
        if let Some(n) = length.filter(|n| *n > UPLOAD_LIMIT) {
            return Err(too_large(format!(
                "{n} bytes: an upload takes {UPLOAD_LIMIT} bytes at most"
            )));
        }
        let old = if created {
            None
        } else {
            self.no_base(req.library, &found.path, &req.path)?;
            let file = self.locked(&found.path, &req.path, Lock::Exclusive)?;
            let m = file.metadata().map_err(|e| io_failed(&found.path, &e))?;
            let tag = etag(&m);
            if !req.if_match.as_deref().is_some_and(|t| admits(t, &tag)) {
                return Err(changed(format!(
                    "{}: changed since it was read (its ETag is {tag})",
                    req.path
                )));
            }
            Some(file)
        };
        let dir = found
            .path
            .parent()
            .expect("a library's file is in a directory");
        let free = self.starter.free(dir);
        if let Some(n) = length
            && free.is_some_and(|free| free < needed(n))
        {
            return Err(no_room(&req.path, length, 0, free));
        }
        let mut tries = 0;
        let (made, temp, file) = loop {
            let made = super::make_dirs(dir).map_err(|e| io_failed(dir, &e))?;
            let temp = dir.join(temp_name());
            match OpenOptions::new()
                .read(true)
                .write(true)
                .create_new(true)
                .open(&temp)
            {
                Ok(file) => break (made, temp, file),
                // Another upload that failed removed a directory it made,
                // which this one found there.
                Err(e) if e.kind() == io::ErrorKind::NotFound && tries < 3 => tries += 1,
                Err(e) => {
                    super::unmake_dirs(&made);
                    return Err(io_failed(&temp, &e));
                }
            }
        };
        let upload = Upload {
            shown: req.path.clone(),
            target: found.path,
            temp,
            file: Some(file),
            old,
            created,
            made,
            length,
            written: 0,
            done: false,
        };
        // Held while the body comes, so that no SE takes the file for one
        // left by an upload that never ended ([`sweep`]).
        let file = upload.file.as_ref().expect("just opened");
        lock::lock(file, Lock::Exclusive).map_err(|e| match e {
            LockError::InUse => failed(format!("{}: locked by another", upload.temp.display())),
            LockError::Io(e) => io_failed(&upload.temp, &e),
        })?;
        Ok(upload)
    }
}

/// The name in `path`'s directory that differs from its last component
/// only in ASCII case, if any and none is that name itself.
pub(crate) fn case_twin(path: &Path) -> Option<String> {
    let name = path.file_name()?.to_str()?;
    let mut twin = None;
    for entry in std::fs::read_dir(path.parent()?).ok()?.flatten() {
        let Ok(other) = entry.file_name().into_string() else {
            continue;
        };
        if other == name {
            return None;
        }
        if other.eq_ignore_ascii_case(name) {
            twin = Some(other);
        }
    }
    twin
}

/// Why an upload's body did not reach its file.
#[derive(Debug)]
pub(crate) enum Partway {
    /// The body passed [`UPLOAD_LIMIT`].
    TooLarge,
    /// The body could not be read: cut short, malformed, or too slow.
    Read(io::Error),
    /// The file could not be written: the disk is full, or failed.
    Write(io::Error),
    /// The body, without a length, is longer than [`LARGE`] and leaves
    /// less than [`space::RESERVE`] free.
    Reserve,
}

/// An upload under way: its temporary file, removed unless the upload
/// completes, with the directories made for it; and the old file's lock,
/// held until it is replaced.
#[derive(Debug)]
pub(crate) struct Upload {
    shown: String,
    target: PathBuf,
    temp: PathBuf,
    file: Option<File>,
    old: Option<File>,
    created: bool,
    made: Vec<PathBuf>,
    length: Option<u64>,
    written: u64,
    done: bool,
}

impl Upload {
    /// Writes the body into the temporary file, to its end: at most
    /// `limit` bytes ([`UPLOAD_LIMIT`]), counted as they come, whatever
    /// the body's framing. One without a length is looked at for its room
    /// as it comes, by `free`, what is free in a directory.
    pub(crate) fn receive(
        &mut self,
        body: &mut impl Read,
        limit: u64,
        free: &dyn Fn(&Path) -> Option<u64>,
    ) -> Result<(), Partway> {
        let dir = self.temp.parent().expect("in a directory").to_path_buf();
        // Looked at after each so many bytes.
        let mut look = LARGE;
        let file = self.file.as_mut().expect("received once");
        let mut buf = vec![0u8; 64 * 1024];
        loop {
            let n = match body.read(&mut buf) {
                Ok(0) => return Ok(()),
                Ok(n) => n,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(e) => return Err(Partway::Read(e)),
            };
            self.written += n as u64;
            if self.written > limit {
                return Err(Partway::TooLarge);
            }
            file.write_all(&buf[..n]).map_err(Partway::Write)?;
            if self.length.is_none() && self.written > look {
                look += LARGE;
                if free(&dir).is_some_and(|free| free < space::RESERVE) {
                    return Err(Partway::Reserve);
                }
            }
        }
    }

    /// 507 `no-space` for [`Partway::Reserve`], with what is free, by
    /// `free`, once the part written is removed.
    pub(crate) fn beyond_the_room(self, free: &dyn Fn(&Path) -> Option<u64>) -> Problem {
        let (shown, written) = (self.shown.clone(), self.written);
        let dir = self.target.parent().unwrap_or(&self.target).to_path_buf();
        drop(self);
        no_room(&shown, None, written, free(&dir))
    }

    /// The problem of an upload whose file could not be written: 507
    /// `no-space` on a full disk, with what is free once the part written
    /// is removed, else 500.
    pub(crate) fn unwritten(self, e: &io::Error) -> Problem {
        let (shown, length, written) = (self.shown.clone(), self.length, self.written);
        let dir = self.target.parent().unwrap_or(&self.target).to_path_buf();
        drop(self);
        if space::is_full(e) {
            no_room(&shown, length, written, space::free(&dir))
        } else {
            failed(format!("{shown}: {e}"))
        }
    }

    /// The file in its place, without a sidecar or tracks file of the
    /// volume there before: 201 and its ETag for a new one, 200 for one
    /// replaced; 412 for a new name that another made meanwhile.
    pub(crate) fn finish(mut self) -> Result<(u16, String), Problem> {
        let file = self.file.take().expect("finished once");
        file.sync_all().map_err(|e| io_failed(&self.temp, &e))?;
        drop(file);
        if self.created {
            // A link makes the name only if it is not there: no rename
            // over a file that another upload made meanwhile.
            match std::fs::hard_link(&self.temp, &self.target) {
                Ok(()) => {}
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
                    return Err(changed(format!("{} was made meanwhile", self.shown)));
                }
                // A file system without links, as FAT.
                Err(_) if std::fs::symlink_metadata(&self.target).is_err() => {
                    std::fs::rename(&self.temp, &self.target)
                        .map_err(|e| rename_failed(&self.target, &self.shown, &e))?;
                }
                Err(_) => {
                    return Err(changed(format!("{} was made meanwhile", self.shown)));
                }
            }
            let _ = std::fs::remove_file(&self.temp);
        } else {
            // Windows renames over a file that is open only with POSIX
            // semantics, which not every file system has: the old file's
            // lock ends first there.
            #[cfg(windows)]
            drop(self.old.take());
            std::fs::rename(&self.temp, &self.target)
                .map_err(|e| rename_failed(&self.target, &self.shown, &e))?;
        }
        self.done = true;
        // The new file is not the volume whose flags and tracks these
        // held, even where it replaced it.
        super::remove_companions(&self.target, &self.shown, "written")?;
        drop(self.old.take());
        let m = std::fs::symlink_metadata(&self.target).map_err(|e| io_failed(&self.target, &e))?;
        Ok((if self.created { 201 } else { 200 }, etag(&m)))
    }
}

impl Drop for Upload {
    fn drop(&mut self) {
        drop(self.file.take());
        if !self.done {
            let _ = std::fs::remove_file(&self.temp);
            super::unmake_dirs(&self.made);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_tags_if_match_admits() {
        let tag = "\"1-2-3-4\"";
        for (if_match, admitted) in [
            ("*", true),
            ("\"1-2-3-4\"", true),
            ("\"0-0-0-0\", \"1-2-3-4\"", true),
            ("W/\"1-2-3-4\"", false),
            ("1-2-3-4", false),
            ("\"0-0-0-0\"", false),
        ] {
            assert_eq!(admits(if_match, tag), admitted, "{if_match}");
        }
    }

    #[test]
    fn a_rename_onto_a_file_held_open() {
        let violation = io::Error::from_raw_os_error(32);
        let p = rename_failed(Path::new("/l/x"), "x", &violation);
        if cfg!(windows) {
            assert_eq!(p.problem_type(), Some(ProblemType::InUse));
        } else {
            assert_eq!(p.status, Some(500));
        }
        let other = io::Error::other("disk full");
        assert_eq!(
            rename_failed(Path::new("/l/x"), "x", &other).status,
            Some(500)
        );
    }

    #[test]
    fn a_name_that_differs_only_in_case() {
        let dir = std::env::temp_dir().join(format!("ferrite-twin-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("MVSRES.cckd"), b"").unwrap();
        assert_eq!(
            case_twin(&dir.join("mvsres.CKD")),
            None,
            "another name altogether"
        );
        // On a file system that tells case, the twin is another file; on
        // one that does not, the same: refused alike.
        assert_eq!(
            case_twin(&dir.join("mvsres.cckd")).as_deref(),
            Some("MVSRES.cckd")
        );
        assert_eq!(case_twin(&dir.join("MVSRES.cckd")), None);
        assert_eq!(case_twin(&dir.join("NEW.cckd")), None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A scratch directory of its own, empty.
    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("ferrite-serve-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// A body that comes `step` bytes a read.
    struct Trickle<'a> {
        bytes: &'a [u8],
        step: usize,
    }

    impl Read for Trickle<'_> {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            let n = self.step.min(buf.len()).min(self.bytes.len());
            buf[..n].copy_from_slice(&self.bytes[..n]);
            self.bytes = &self.bytes[n..];
            Ok(n)
        }
    }

    /// An upload of a new file `name` in the new directory `new/deep`.
    fn upload_into(dir: &Path, name: &str) -> Upload {
        let target = dir.join("new/deep").join(name);
        let made = super::super::make_dirs(target.parent().unwrap()).unwrap();
        assert_eq!(made, [dir.join("new"), dir.join("new/deep")]);
        let temp = target.with_file_name(temp_name());
        let file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temp)
            .unwrap();
        Upload {
            shown: name.into(),
            target,
            temp,
            file: Some(file),
            old: None,
            created: true,
            made,
            length: None,
            written: 0,
            done: false,
        }
    }

    /// A write that finds the disk full: 507 with what is needed and what
    /// is free, and nothing left of the upload.
    #[cfg(target_os = "linux")]
    #[test]
    fn an_upload_onto_a_full_disk() {
        let dir = scratch("full");
        for (length, needs) in [
            (Some(3 << 20), "needs 3 MiB"),
            (None, "needs more than 0 MiB"),
        ] {
            let mut u = upload_into(&dir, "BIG.cckd");
            u.length = length;
            u.file = Some(OpenOptions::new().write(true).open("/dev/full").unwrap());
            let got = u.receive(&mut &[7u8; 11][..], 100, &|_| None);
            let Err(Partway::Write(e)) = got else {
                panic!("{got:?}")
            };
            let p = u.unwritten(&e);
            assert_eq!(p.problem_type(), Some(ProblemType::NoSpace));
            assert_eq!(p.status, Some(507));
            let detail = p.detail.unwrap();
            let start = format!("BIG.cckd: the upload {needs}, and ");
            assert!(detail.starts_with(&start), "{detail}");
            assert!(detail.ends_with(" MiB are free there"), "{detail}");
            assert!(!dir.join("new").exists());
        }
        // Another failure is the SE's own.
        let u = upload_into(&dir, "BIG.cckd");
        let p = u.unwritten(&io::Error::from_raw_os_error(5));
        assert_eq!((p.status, p.problem_type()), (Some(500), None));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A body without a length: past 64 MiB it leaves 1 GiB free, or is
    /// refused with nothing left of it.
    #[test]
    fn a_long_upload_without_a_length_keeps_the_reserve() {
        let dir = scratch("reserve");
        let body = |n: u64| io::repeat(7).take(n);
        let full = |_: &Path| Some(space::RESERVE - 1);
        let mut u = upload_into(&dir, "BIG.cckd");
        u.receive(&mut body(LARGE), u64::MAX, &full).unwrap();
        drop(u);
        let mut u = upload_into(&dir, "BIG.cckd");
        let got = u.receive(&mut body(LARGE + 1), u64::MAX, &full);
        assert!(matches!(got, Err(Partway::Reserve)), "{got:?}");
        let p = u.beyond_the_room(&|_| Some(1100 << 20));
        assert_eq!(
            (p.status, p.problem_type()),
            (Some(507), Some(ProblemType::NoSpace))
        );
        assert_eq!(
            p.detail.as_deref(),
            Some(
                "BIG.cckd: the upload needs more than 64 MiB, and 1024 MiB more stay free for \
                 the CPCs' shadow files, but 1100 MiB are free there"
            )
        );
        assert!(!dir.join("new").exists());
        let mut u = upload_into(&dir, "BIG.cckd");
        u.receive(&mut body(LARGE + 1), u64::MAX, &|_| Some(space::RESERVE))
            .unwrap();
        drop(u);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_bound_of_an_upload() {
        let dir = scratch("bound");
        // Counted over the reads, whatever their size: past the bound,
        // refused, its temporary file and the directories made for it gone.
        let mut over = upload_into(&dir, "OVER.bin");
        let temp = over.temp.clone();
        let body = [7u8; 11];
        let mut trickle = Trickle {
            bytes: &body,
            step: 3,
        };
        assert!(matches!(
            over.receive(&mut trickle, 10, &|_| None),
            Err(Partway::TooLarge)
        ));
        assert!(temp.exists());
        drop(over);
        assert!(!temp.exists());
        assert!(
            !dir.join("new").exists(),
            "no directory made for it is left"
        );
        // At the bound: taken, and the directories stay.
        let mut at = upload_into(&dir, "AT.bin");
        let mut trickle = Trickle {
            bytes: &body[..10],
            step: 3,
        };
        at.receive(&mut trickle, 10, &|_| None).unwrap();
        assert_eq!(at.finish().unwrap().0, 201);
        assert_eq!(
            std::fs::read(dir.join("new/deep/AT.bin")).unwrap(),
            [7u8; 10]
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn what_a_sweep_removes() {
        let root = scratch("sweep");
        let long_ago = SystemTime::now() - LEFT_FOR - Duration::from_secs(60);
        let put = |path: &str, old: bool| {
            let p = root.join(path);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            let f = File::create(&p).unwrap();
            if old {
                f.set_modified(long_ago).unwrap();
            }
            p
        };
        let left = put("mvs/.ferrite-upload-1-0", true);
        let fresh = put("mvs/.ferrite-upload-1-1", false);
        let held = put("tapes/.ferrite-upload-1-2", true);
        let other = put("mvs/MVSRES.cckd", true);
        let control = put("run/.ferrite-upload-1-3", true);
        let hidden = put(".bed/.ferrite-upload-1-4", true);
        let holder = File::open(&held).unwrap();
        lock::lock(&holder, Lock::Exclusive).unwrap();
        assert_eq!(
            sweep(&root, Library::Cpc),
            ["mvs/.ferrite-upload-1-0".to_string()]
        );
        assert!(!left.exists());
        for kept in [&fresh, &held, &other, &control, &hidden] {
            assert!(kept.exists(), "{}", kept.display());
        }
        // Once its upload has let it go; in the shared library a
        // directory `run` is no control entry.
        drop(holder);
        let shared = sweep(&root, Library::Shared);
        assert_eq!(
            shared,
            [
                "run/.ferrite-upload-1-3".to_string(),
                "tapes/.ferrite-upload-1-2".to_string()
            ]
        );
        let _ = std::fs::remove_dir_all(&root);
    }
}
