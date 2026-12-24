//! The dumps the SE keeps (`dump`, `listDumps`, `getDumpPart`; D229
//! step 3c): a client names no host path (D227 (3) (c)). The operator's
//! dump goes to the CPC's dumps directory, cpc.toml's `[diagnostics]
//! dumps` or the CPC directory's `dumps/` (D247 Q6), which the SE reads
//! at each dump and listing and makes at the first dump; it is
//! `dump-NNN` with the next free number at the time of the order, its
//! keys, CPUs and trace beside it as `ferrite run`'s `dump FILE` writes
//! them. A dump at a disabled wait is the CPC process's own, `wait-NNN`
//! in the directory of `[diagnostics] dump_on_disabled_wait` (D63), which
//! in `dumps/` lies in the dumps directory too. Both are read back by
//! their parts.

use std::fs::{self, OpenOptions};
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::thread;
use std::time::UNIX_EPOCH;

use ferrite_control::{OrderKind, ReplyKind};
use ferrite_se::config::DUMPS;
use ferrite_se_api::{self as api, DumpReason, Problem, ProblemType};

use super::message;
use crate::jobs::{Origin, Outcome};
use crate::{Se, problem};

/// The parts of a dump: its name's suffix and the type it is served as.
const PARTS: [(&str, &str, &str); 4] = [
    ("storage", "", api::OCTET_STREAM),
    ("keys", ".keys", api::OCTET_STREAM),
    ("cpus", ".txt", api::TEXT),
    ("trace", ".trace", api::TEXT),
];

/// Whether `id` names a dump of `prefix`: `prefix-` and three digits or
/// more, as the numbers are written.
fn numbered(id: &str, prefix: &str) -> bool {
    id.strip_prefix(prefix)
        .and_then(|n| n.strip_prefix('-'))
        .is_some_and(|n| n.len() >= 3 && n.bytes().all(|b| b.is_ascii_digit()))
}

/// The dump `storage` as its order names it to the CPC process, which
/// resolves it against the CPC directory `dir`: relative to `dir`, its
/// names joined by `/`, where it lies in it, as the CPC's message then
/// names it (`dumps/dump-001`); else absolute, as in a dumps directory
/// under the storage root `dumps` (D247 Q6).
fn order_file(dir: &Path, storage: &Path) -> String {
    match storage.strip_prefix(dir) {
        Ok(relative) => relative
            .components()
            .map(|c| c.as_os_str().to_string_lossy())
            .collect::<Vec<_>>()
            .join("/"),
        Err(_) => storage.to_string_lossy().into_owned(),
    }
}

/// `path` with `suffix` appended to its name.
fn with_suffix(path: &Path, suffix: &str) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(suffix);
    name.into()
}

/// A dump of `dir` named `id`, if it is complete: its CPUs' file is
/// written last.
fn listed(dir: &Path, id: &str, reason: DumpReason) -> Option<api::Dump> {
    let storage = dir.join(id);
    let cpus = fs::metadata(with_suffix(&storage, ".txt")).ok()?;
    let size = fs::metadata(&storage).ok()?.len();
    let written = cpus.modified().ok();
    let written = written.and_then(|t| t.duration_since(UNIX_EPOCH).ok());
    let time = ferrite_se::iocds::utc(written.unwrap_or_default().as_secs()).to_string();
    Some(api::Dump {
        id: id.to_string(),
        time,
        reason,
        size,
    })
}

/// The dumps of `prefix` in `dir`; none where it does not exist.
fn listed_in(dir: &Path, prefix: &str, reason: &DumpReason) -> Result<Vec<api::Dump>, Problem> {
    let entries = match fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(crate::failed(format!("{}: {e}", dir.display()))),
    };
    let mut ids: Vec<String> = entries
        .filter_map(Result::ok)
        .filter_map(|e| e.file_name().into_string().ok())
        .filter(|name| numbered(name, prefix))
        .collect();
    ids.sort();
    Ok(ids
        .iter()
        .filter_map(|id| listed(dir, id, reason.clone()))
        .collect())
}

impl Se {
    /// The directory of the operator's dumps (D247 Q6): cpc.toml's
    /// `[diagnostics] dumps` as it is now, else the CPC directory's
    /// `dumps/`.
    fn dumps_dir(&self) -> PathBuf {
        self.directory()
            .map(|dir| dir.dumps())
            .unwrap_or_else(|_| self.dir.join(DUMPS))
    }

    /// The directory of the dumps at a disabled wait, if cpc.toml names
    /// one: in `dumps/`, in the dumps directory, as the CPC process
    /// writes them there.
    fn wait_dumps(&self) -> Option<PathBuf> {
        let dir = self.directory().ok()?;
        let wait = dir.cpc.diagnostics.dump_on_disabled_wait.clone()?;
        Some(dir.resolve_dump(&wait))
    }

    /// The dumps (`listDumps`): the operator's in the dumps directory,
    /// then those at a disabled wait, each by its number.
    pub fn dumps(&self) -> Result<Vec<api::Dump>, Problem> {
        let mut dumps = listed_in(&self.dumps_dir(), "dump", &DumpReason::Operator)?;
        if let Some(wait) = self.wait_dumps() {
            dumps.extend(listed_in(&wait, "wait", &DumpReason::DisabledWait)?);
        }
        Ok(dumps)
    }

    /// A part of the dump `id` (`getDumpPart`): its bytes and their type;
    /// 404 for a dump or a part that is not there, the trace of a dump
    /// without compares among them.
    pub fn dump_part(&self, id: &str, part: &str) -> Result<(&'static str, Vec<u8>), Problem> {
        let not_found = || problem(ProblemType::NotFound, 404, format!("no dump {id}"));
        let dir = if numbered(id, "dump") {
            self.dumps_dir()
        } else if numbered(id, "wait") {
            self.wait_dumps().ok_or_else(not_found)?
        } else {
            return Err(not_found());
        };
        let storage = dir.join(id);
        // A number taken by a dump not yet written, or one that failed.
        if !with_suffix(&storage, ".txt").is_file() {
            return Err(not_found());
        }
        let (_, suffix, kind) = PARTS
            .iter()
            .find(|(name, ..)| *name == part)
            .ok_or_else(|| problem(ProblemType::NotFound, 404, format!("no part {part}")))?;
        match fs::read(with_suffix(&storage, suffix)) {
            Ok(bytes) => Ok((kind, bytes)),
            Err(e) if e.kind() == ErrorKind::NotFound => Err(problem(
                ProblemType::NotFound,
                404,
                format!("dump {id} has no {part}"),
            )),
            Err(e) => Err(crate::failed(format!("dump {id}: {part}: {e}"))),
        }
    }

    /// A dump (`dump`): the next free `dump-NNN` of the dumps directory,
    /// made at the first dump, taken now by creating its file, so that two
    /// dumps cannot take one number; the CPC process writes it where the
    /// SE took it, and the job's result names it (`dump`). Not disruptive
    /// (D240 Q1): it pauses the CPUs as `ferrite run`'s `dump` does.
    pub fn dump(self: &Arc<Self>, origin: &Origin) -> Result<api::Job, Problem> {
        self.refresh();
        let cpc = self.serving(&self.state())?;
        let dumps = self.dumps_dir();
        fs::create_dir_all(&dumps)
            .map_err(|e| crate::not_written(&dumps.display().to_string(), None, &dumps, &e))?;
        let mut n = 1u32;
        let id = loop {
            let id = format!("dump-{n:03}");
            match OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(dumps.join(&id))
            {
                Ok(_) => break id,
                Err(e) if e.kind() == ErrorKind::AlreadyExists => n += 1,
                Err(e) => {
                    let file = dumps.join(&id).display().to_string();
                    return Err(crate::not_written(&file, None, &dumps, &e));
                }
            }
        };
        let storage = dumps.join(&id);
        let file = order_file(&self.dir, &storage);
        let target = format!("{}/dumps", self.image_target());
        let (running, job) = self
            .jobs
            .start(&self.events, "dump", &target, origin, false);
        let se = Arc::clone(self);
        thread::Builder::new()
            .name("dump".into())
            .spawn(move || {
                let given = se.give(&*cpc, se.next_order(), OrderKind::Dump { file });
                let outcome = match given {
                    Ok(ReplyKind::Done { messages, .. }) => {
                        let mut result = toml::Table::new();
                        result.insert("dump".into(), toml::Value::String(id));
                        se.jobs.set_result(&running.id, result);
                        Outcome::Succeeded(messages.iter().map(message).collect())
                    }
                    Ok(other) => Outcome::Failed(
                        crate::failed(format!("the CPC replied to the dump with {other:?}")),
                        Vec::new(),
                    ),
                    Err(p) => {
                        // The number is free again.
                        if fs::metadata(&storage).is_ok_and(|m| m.len() == 0) {
                            let _ = fs::remove_file(storage);
                        }
                        Outcome::Failed(crate::job_failed(p, &dumps), Vec::new())
                    }
                };
                se.jobs.end(&se.events, &running.id, outcome);
            })
            .map_err(|e| crate::failed(format!("the job's thread: {e}")))?;
        Ok(job)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_dump_is_named_by_its_number() {
        for good in ["dump-001", "dump-1000"] {
            assert!(numbered(good, "dump"), "{good}");
        }
        for bad in [
            "dump-01",
            "dump-001.txt",
            "dump-0a1",
            "wait-001",
            "dump001",
            "../dump-001",
            "",
        ] {
            assert!(!numbered(bad, "dump"), "{bad}");
        }
        assert!(numbered("wait-007", "wait"));
    }

    /// The order names a dump in the CPC directory relative to it, one
    /// elsewhere by its absolute path.
    #[test]
    fn a_dump_is_ordered_where_the_se_took_it() {
        let dir = Path::new("cpcs").join("MVS1");
        assert_eq!(
            order_file(&dir, &dir.join("dumps").join("dump-001")),
            "dumps/dump-001"
        );
        assert_eq!(
            order_file(&dir, &dir.join("mine").join("x").join("dump-002")),
            "mine/x/dump-002"
        );
        let elsewhere = std::env::temp_dir()
            .join("dumps")
            .join("MVS1")
            .join("dump-003");
        assert_eq!(order_file(&dir, &elsewhere), elsewhere.to_string_lossy());
    }
}
