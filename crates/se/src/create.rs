//! A new CPC directory, written whole (D234 N1): the one writer of a CPC
//! directory that is not there yet, for `ferrite import hercules` and the
//! recipes of `ferrite cpc new`.
//!
//! [`create`] takes the directory's files by their paths in it and their
//! texts, and the directories to make (of the print and punch files, the
//! shadow files). It checks each file as the power-on reset and the load
//! read it, writes everything into a directory of its own beside the
//! target, `.ferrite-new-<name>-<pid>-<n>` (`n` counts the process's
//! creates), builds there the IOCDS of each slot that has its source
//! (D223), writes it all through to the disk and renames that directory to
//! the target. A refusal removes it again, so that the target is either
//! the CPC directory whole or not there: never a directory half written,
//! nor one whose IOCP does not build, nor one with warnings its caller
//! refuses ([`Warnings`]). The parent of the target is made where it is
//! not there.
//!
//! A process killed on the way leaves its `.ferrite-new-` directory beside
//! the target; whatever lists the CPC directories skips names that start
//! with a dot.
//!
//! What it checks:
//!
//! - every path of the files and directories is a plain relative path
//!   inside the directory: no root, no drive, no `.` or `..` component,
//!   and no file given twice;
//! - `cpc.toml` as [`Cpc`] reads it; `emio.toml`, where given, as [`Emio`]
//!   with its devices ([`Emio::devices`]);
//! - each reset profile, `profiles/reset/<name>.toml`, as
//!   [`ResetProfile`], by a profile's name ([`profile_name`]), with an
//!   IOCDS slot's name ([`slot_name`]) whose source is among the files,
//!   and the name of the load profile it loads with; the default reset
//!   profile also where it has no file (slot A0);
//! - each load profile, `profiles/load/<name>.toml`, as [`LoadProfile`];
//! - each source, `iocds/<slot>.iocp`, by its build: errors refuse, and
//!   warnings as the caller says ([`Warnings`]).
//!
//! It writes `.gitignore` with the SE API's token's file, `se.token`, and
//! the logs' directory, `logs/`, or adds those lines to a `.gitignore`
//! among the files (D248).
//!
//! What it does not check: the paths the files name, of volumes, tapes,
//! decks, print and punch files, IPL lists and scripts. They are written
//! as given and no volume is opened. That is right for its callers: the
//! import names the volumes by absolute paths, and a recipe names its
//! bases in the shared library by `../../media/...` or an absolute path,
//! neither of them in the CPC's own media library. A caller whose files
//! come from a client (the HMC's new CPC, D234's step 3) checks those
//! paths itself first, by the rules of the SE's writes (D242 Q1: a file
//! of the CPC's media library by `MediaRef`'s rules), as `ferrite-se`
//! has no access to the media library's rules.
//!
//! The caller names and registers the CPC and says its own message.

use std::collections::HashSet;
use std::fmt;
use std::fs;
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use toml::value::Datetime;

use crate::config::{
    Cpc, CpcDirectory, Emio, Load, LoadProfile, ResetProfile, profile_name, slot_name,
};
use crate::iocds;
use crate::iocp::{self, Severity};

/// The prefix of the directory written beside the target, a dot-file that
/// no listing of a media library shows.
pub const TEMPORARY: &str = ".ferrite-new-";

/// What [`create`] does with an IOCP's warnings, which build the IOCDS
/// (return code 4).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Warnings {
    /// They refuse as errors do ([`Refused::Iocp`]): for a source that is
    /// meant to build clean, a recipe's or the import's.
    Refuse,
    /// They are returned ([`Created::built`]) for the caller to say.
    Keep,
}

/// What [`create`] made.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Created {
    /// The slots built, in the order of their names, each with the IOCP's
    /// warnings: none with errors, nor with [`Warnings::Refuse`].
    pub built: Vec<(String, Vec<iocp::Message>)>,
}

/// Why [`create`] made nothing.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Refused {
    /// The directory is there and not empty: a new CPC directory is
    /// written only where none is.
    Exists,
    /// A path of the files or the directories that is not a plain relative
    /// path inside the directory.
    Path {
        /// The path as given.
        path: String,
        /// Why.
        why: String,
    },
    /// A file its reader refuses, or a reset profile whose slot has no
    /// source.
    Invalid {
        /// The file's path in the directory.
        file: String,
        /// Why, with the reader's line and column where it gives them.
        why: String,
    },
    /// A slot's source with errors, or with warnings that the caller
    /// refuses ([`Warnings::Refuse`]).
    Iocp {
        /// The slot.
        slot: String,
        /// The IOCP's messages, its warnings among them.
        messages: Vec<iocp::Message>,
    },
    /// The host's file system: the path and its error.
    Io(String),
}

impl fmt::Display for Refused {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Exists => f.write_str(
                "the directory is there and not empty: a new CPC directory is written only \
                 where none is",
            ),
            Self::Path { path, why } => write!(f, "{path:?}: {why}"),
            Self::Invalid { file, why } => write!(f, "{file}: {why}"),
            Self::Iocp { slot, messages } => {
                let what = if messages.iter().any(|m| m.severity == Severity::Error) {
                    "errors"
                } else {
                    "warnings"
                };
                write!(f, "IOCDS {slot}: the IOCP's source has {what}")?;
                for m in messages {
                    write!(f, "\n{m}")?;
                }
                Ok(())
            }
            Self::Io(why) => f.write_str(why),
        }
    }
}

impl std::error::Error for Refused {}

/// An error of the host's file system at `path`.
fn io(path: &Path, e: &std::io::Error) -> Refused {
    Refused::Io(format!("{}: {e}", path.display()))
}

/// Checks that `path` is a plain relative path inside the directory.
fn inside(path: &str) -> Result<(), Refused> {
    let p = Path::new(path);
    if path.is_empty() || !p.components().all(|c| matches!(c, Component::Normal(_))) {
        return Err(Refused::Path {
            path: path.to_string(),
            why: "not a relative path inside the CPC directory (no root, no drive, no `.` or \
                  `..`)"
                .into(),
        });
    }
    Ok(())
}

/// `text` as `T`, the reader's type; the file's refusal otherwise.
fn read<T: serde::de::DeserializeOwned>(file: &str, text: &str) -> Result<T, Refused> {
    crate::config::from_toml(text).map_err(|why| Refused::Invalid {
        file: file.to_string(),
        why,
    })
}

/// The name of a file `<dir>/<name>.<ext>` among the files, if `path` is
/// one.
fn named<'a>(path: &'a str, dir: &str, ext: &str) -> Option<&'a str> {
    path.strip_prefix(dir)?
        .strip_prefix('/')?
        .strip_suffix(ext)
        .filter(|n| !n.contains('/'))
}

/// The files read: `cpc.toml` and `emio.toml`, and the slots to build.
struct Checked {
    cpc: Cpc,
    emio: Emio,
    slots: Vec<String>,
}

/// Checks the files as the power-on reset and the load read them, before
/// a byte is written.
fn check(files: &[(String, String)]) -> Result<Checked, Refused> {
    let mut cpc = None;
    let mut emio = Emio::default();
    let mut slots = Vec::new();
    let mut resets = Vec::new();
    let mut given = HashSet::new();
    for (path, text) in files {
        inside(path)?;
        if !given.insert(path.as_str()) {
            return Err(Refused::Path {
                path: path.clone(),
                why: "given twice".into(),
            });
        }
        let invalid = |why: String| Refused::Invalid {
            file: path.clone(),
            why,
        };
        if path == "cpc.toml" {
            let configuration: Cpc = read(path, text)?;
            if let Some(server) = &configuration.device_server {
                server
                    .drives()
                    .map_err(|e| invalid(format!("[device-server] devices: {e}")))?;
            }
            cpc = Some(configuration);
        } else if path == "emio.toml" {
            emio = read(path, text)?;
            emio.devices().map_err(invalid)?;
        } else if let Some(name) = named(path, "profiles/reset", ".toml") {
            if !profile_name(name) {
                return Err(invalid("not a profile's name".into()));
            }
            let profile: ResetProfile = read(path, text)?;
            if let Some(Load::Profile(load)) = &profile.load
                && !profile_name(load)
            {
                return Err(invalid(format!(
                    "load = {load:?}: not a load profile's name"
                )));
            }
            profile.awaited().map_err(invalid)?;
            resets.push((path.clone(), profile));
        } else if let Some(name) = named(path, "profiles/load", ".toml") {
            if !profile_name(name) {
                return Err(invalid("not a profile's name".into()));
            }
            read::<LoadProfile>(path, text)?;
        } else if let Some(slot) = named(path, "iocds", ".iocp") {
            if !slot_name(slot) {
                return Err(invalid(
                    "an IOCDS slot's name is 1 to 8 letters and digits, as A0".into(),
                ));
            }
            slots.push(slot.to_string());
        }
    }
    let cpc = cpc.ok_or_else(|| Refused::Invalid {
        file: "cpc.toml".into(),
        why: "not among the files: every CPC directory has it".into(),
    })?;
    // The default reset profile reads as the default where it has no
    // file, as the power-on reset reads it.
    let default = "profiles/reset/default.toml";
    if !resets.iter().any(|(p, _)| p == default) {
        resets.push((default.to_string(), ResetProfile::default()));
    }
    for (path, profile) in &resets {
        if !slot_name(&profile.iocds) {
            return Err(Refused::Invalid {
                file: path.clone(),
                why: format!(
                    "iocds = {:?}: an IOCDS slot's name is 1 to 8 letters and digits, as A0",
                    profile.iocds
                ),
            });
        }
        if !slots.contains(&profile.iocds) {
            return Err(Refused::Invalid {
                file: path.clone(),
                why: format!(
                    "IOCDS {} has no source among the files (iocds/{}.iocp)",
                    profile.iocds, profile.iocds
                ),
            });
        }
    }
    slots.sort();
    slots.dedup();
    Ok(Checked { cpc, emio, slots })
}

/// Writes the files and directories into `temp`, made for them, and
/// builds its slots.
fn write(
    temp: &Path,
    files: &[(String, String)],
    directories: &[String],
    checked: Checked,
    warnings: Warnings,
    version: &str,
    at: &Datetime,
) -> Result<Created, Refused> {
    let make = |p: &Path| fs::create_dir_all(p).map_err(|e| io(p, &e));
    for (path, text) in files {
        let p = temp.join(path);
        if let Some(parent) = p.parent() {
            make(parent)?;
        }
        fs::write(&p, text).map_err(|e| io(&p, &e))?;
    }
    for d in directories {
        make(&temp.join(d))?;
    }
    ignore_private(temp)?;
    let dir = CpcDirectory {
        path: temp.to_path_buf(),
        cpc: checked.cpc,
        emio: checked.emio,
    };
    let mut built = Vec::new();
    for slot in checked.slots {
        let build = iocds::build(&dir, &slot, version, *at).map_err(Refused::Io)?;
        let refused = match warnings {
            Warnings::Refuse => !build.messages.is_empty(),
            Warnings::Keep => build.messages.iter().any(|m| m.severity == Severity::Error),
        };
        if build.iocds.is_none() || refused {
            return Err(Refused::Iocp {
                slot,
                messages: build.messages,
            });
        }
        if let Some(e) = build.unwritten {
            return Err(Refused::Io(format!("IOCDS {slot} or its report: {e}")));
        }
        built.push((slot, build.messages));
    }
    Ok(Created { built })
}

/// The file of the SE API's token in a CPC directory on Unix (D248),
/// `ferrite_se_api::token::FILE_NAME`.
pub const TOKEN_FILE: &str = "se.token";

/// The directory of the logs in a CPC directory: the SE's, and that of
/// `ferrite run`, which can have passwords in it.
pub const LOGS: &str = "logs/";

/// The lines of `.gitignore` in the new directory `dir` for what is not to
/// go into a repository with it: the SE API's token (D248), which stays
/// valid while it is kept, and the logs. The SE writes the token at its
/// first start; `.gitignore` is written here, or the lines added to one
/// among the files that lacks them.
fn ignore_private(dir: &Path) -> Result<(), Refused> {
    let p = dir.join(".gitignore");
    let mut text = match fs::read_to_string(&p) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(e) => return Err(io(&p, &e)),
    };
    let lacking: Vec<&str> = [TOKEN_FILE, LOGS]
        .into_iter()
        .filter(|name| {
            !text.lines().any(|l| {
                let l = l.trim();
                l.strip_prefix('/').unwrap_or(l) == *name
            })
        })
        .collect();
    if lacking.is_empty() {
        return Ok(());
    }
    if !text.is_empty() && !text.ends_with('\n') {
        text.push('\n');
    }
    for name in lacking {
        text.push_str(name);
        text.push('\n');
    }
    fs::write(&p, text).map_err(|e| io(&p, &e))
}

/// Writes `dir`'s files, and on Unix its directories' entries, through to
/// the disk, so that a crash after the rename leaves no CPC directory with
/// files empty or missing. A file is opened for writing, as Windows
/// flushes no other.
fn sync(dir: &Path) -> Result<(), Refused> {
    for entry in fs::read_dir(dir).map_err(|e| io(dir, &e))? {
        let entry = entry.map_err(|e| io(dir, &e))?;
        let path = entry.path();
        let kind = entry.file_type().map_err(|e| io(&path, &e))?;
        if kind.is_dir() {
            sync(&path)?;
        } else if kind.is_file() {
            fs::OpenOptions::new()
                .write(true)
                .open(&path)
                .and_then(|f| f.sync_all())
                .map_err(|e| io(&path, &e))?;
        }
    }
    sync_directory(dir).map_err(|e| io(dir, &e))
}

/// Writes a directory's entries through to the disk: on Unix, where a
/// directory opens as a file; elsewhere the file system's own.
fn sync_directory(dir: &Path) -> std::io::Result<()> {
    if cfg!(unix) {
        fs::File::open(dir)?.sync_all()
    } else {
        Ok(())
    }
}

/// The directory beside the target that [`create`] writes into, made
/// with `create_dir`, so that a name taken fails rather than mixes: the
/// process's number and a count of its creates, so that two creates of
/// the same name in one process (the SE's) have each their own. A name
/// left by a killed process of the same number is passed over, never
/// removed.
fn temporary(parent: &Path, name: &str) -> Result<PathBuf, Refused> {
    static COUNT: AtomicU64 = AtomicU64::new(0);
    let mut tries = 0;
    loop {
        let n = COUNT.fetch_add(1, Ordering::Relaxed);
        let temp = parent.join(format!("{TEMPORARY}{name}-{}-{n}", std::process::id()));
        match fs::create_dir(&temp) {
            Ok(()) => return Ok(temp),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists && tries < 16 => tries += 1,
            Err(e) => return Err(io(&temp, &e)),
        }
    }
}

/// [`Refused::Exists`] where `dir` is there now, the host's error
/// otherwise.
fn there(dir: &Path, e: &std::io::Error) -> Refused {
    if fs::symlink_metadata(dir).is_ok() {
        Refused::Exists
    } else {
        io(dir, e)
    }
}

/// Writes the new CPC directory `dir` (see the module's text): `files`
/// by their paths in it and their texts, `directories` made in it, the
/// IOCP's warnings refused or kept by `warnings`, `version` the Ferrite
/// and `at` the time the IOCDS's header and the IOCP's report name. An
/// empty directory there is replaced; one that is not empty, a file or a
/// link (whatever it points to, never followed) refuses. Nothing is at
/// `dir` after a refusal that was not there before.
pub fn create(
    dir: &Path,
    files: &[(String, String)],
    directories: &[String],
    warnings: Warnings,
    version: &str,
    at: Datetime,
) -> Result<Created, Refused> {
    let empty = match fs::symlink_metadata(dir) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => false,
        Err(e) => return Err(io(dir, &e)),
        Ok(m) if m.is_dir() => {
            let mut entries = fs::read_dir(dir).map_err(|e| io(dir, &e))?;
            if entries.next().is_some() {
                return Err(Refused::Exists);
            }
            true
        }
        Ok(_) => return Err(Refused::Exists),
    };
    for d in directories {
        inside(d)?;
    }
    let checked = check(files)?;
    let Some(name) = dir.file_name() else {
        return Err(Refused::Path {
            path: dir.display().to_string(),
            why: "names no directory".into(),
        });
    };
    let parent = match dir.parent() {
        Some(p) if !p.as_os_str().is_empty() => p.to_path_buf(),
        _ => PathBuf::from("."),
    };
    fs::create_dir_all(&parent).map_err(|e| io(&parent, &e))?;
    let temp = temporary(&parent, &name.to_string_lossy())?;
    let done =
        write(&temp, files, directories, checked, warnings, version, &at).and_then(|created| {
            sync(&temp)?;
            // A directory is not renamed onto another on every host, not
            // even onto an empty one (Windows): the empty one goes first,
            // and one that is not empty now, or a directory made there
            // meanwhile, refuses.
            if empty {
                fs::remove_dir(dir).map_err(|e| there(dir, &e))?;
            }
            if let Err(e) = fs::rename(&temp, dir) {
                if empty {
                    // The empty directory back, as it was.
                    let _ = fs::create_dir(dir);
                }
                return Err(there(dir, &e));
            }
            Ok(created)
        });
    match done {
        Ok(created) => {
            // The rename through to the disk. The directory is in place
            // whatever this says, and a refusal now would say otherwise.
            let _ = sync_directory(&parent);
            Ok(created)
        }
        Err(e) => {
            let _ = fs::remove_dir_all(&temp);
            Err(e)
        }
    }
}

#[cfg(test)]
mod tests;
