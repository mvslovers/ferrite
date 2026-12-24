//! The stamps of the bases (D246 Part 2, Q6 to Q8): for a base that
//! `ferrite cpc new` placed ([`crate::place`]), what the host's file
//! system says of the file when its SHA-256 was last taken, with that
//! SHA-256. A stamp is its size and the time of its last write, on Unix
//! also the time of its last change (ctime), its device and its inode, on
//! Windows its creation time.
//!
//! A base is hashed in full only where nothing waits on it: by `ferrite
//! cpc new`, by `ferrite cpc check`, and before a power-on reset on the
//! thread that starts it ([`verify`]), never on a CPU's thread or the
//! CPC's. The power-on reset itself compares the stamp alone
//! ([`compare`]), with the metadata of the handle it opened and locked
//! shared, before a shadow file is opened or made: a stamp equal to the
//! file of the record's SHA-256 takes the base unread; any other answer
//! leaves the drive not attached (FE0819E). A base without a record is
//! not checked.
//!
//! The stamps are a cache, `.ferrite-base-stamp.toml` beside the record
//! ([`STAMPS`]): one missing or that cannot be read means the full hash,
//! never a refusal. An activation reads them and writes its own in the CPC
//! directory alone, `run/base-stamps.toml` ([`kept_in`]), by the bases'
//! full paths: `ferrite run` writes nothing outside the CPC directory that
//! its files do not name (the folder rule, D251 M4), and the CPC process
//! of an activation takes the bases its SE just hashed by their stamps
//! instead of hashing them again (D246). `ferrite cpc check` writes beside
//! the record, and in the CPC directory where the base directory does not
//! take them (a shared root that is read-only to its user); a stamp that
//! is written nowhere is only a note (FE0836W). Each writer reads the
//! file, sets its own stamp and renames its new file over it: two
//! processes that write the stamps of one base directory at once may lose
//! one's update, which costs one more hash in full later, and on Windows
//! the rename fails while another process has the file open, which is
//! FE0836W. A stamp names the SHA-256 it vouches for, the one found when
//! it was written, and counts only while that is the record's: a base
//! hashed to another SHA-256 keeps a stamp that says so, and is refused by
//! it without being read again.
//!
//! What the stamp misses: a change made by the medium itself or by a
//! write to the raw device; on Windows a write in place that keeps the
//! time of the last write, and a base damaged by a copy that keeps the
//! creation time too (robocopy's), where any other copy has the bases
//! hashed; and where the ctime and the inode are not
//! reliable (some network file systems), a change that keeps the size and
//! the time of the last write. `ferrite cpc check <name>` hashes every
//! base of a CPC's drives in full.

use std::collections::BTreeMap;
use std::fs::File;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use ferrite_command::message::{Message, number};
use serde::{Deserialize, Serialize};

use ferrite_se::config::{Backend, CpcDirectory, plain};

use crate::place::{self, PLACED, Placed, PlacedBase};

/// The file of the stamps in a base directory, beside the record
/// ([`PLACED`]): a dot-file, which the media library does not list.
pub const STAMPS: &str = ".ferrite-base-stamp.toml";

/// The file in a CPC directory's `run/` of the stamps of its bases that
/// its activations took ([`kept_in`]).
pub const KEPT: &str = "base-stamps.toml";

/// The stamps that the CPC directory `dir` keeps of its bases:
/// `run/base-stamps.toml` (D246, D251 M4).
pub fn kept_in(dir: &Path) -> PathBuf {
    dir.join("run").join(KEPT)
}

/// A base's stamp: the file as the host's file system describes it, and
/// the SHA-256 found when it was taken.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct Stamp {
    /// Its path in the base directory, as the record names it.
    pub path: String,
    /// The SHA-256 the file had when the stamp was taken.
    pub sha256: String,
    /// Its size in bytes.
    pub size: u64,
    /// The time of its last write: seconds and nanoseconds since 1970 on
    /// Unix, 100 ns units since 1601 on Windows.
    pub modified: String,
    /// On Unix, the time of its last change (ctime), which a write, a
    /// rename onto it and a change of its mode all set.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub changed: Option<String>,
    /// On Unix, the device of its file system.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub device: Option<String>,
    /// On Unix, its inode, which another file put in its place has not.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub inode: Option<String>,
    /// On Windows, its creation time, in 100 ns units since 1601.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub created: Option<String>,
}

impl Stamp {
    /// The stamp of the file whose metadata is `meta`, for the base
    /// `path` of the SHA-256 `sha256`.
    pub fn of(path: &str, sha256: &str, meta: &std::fs::Metadata) -> Stamp {
        let mut stamp = Stamp {
            path: path.to_string(),
            sha256: sha256.to_string(),
            size: meta.len(),
            modified: String::new(),
            changed: None,
            device: None,
            inode: None,
            created: None,
        };
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            stamp.modified = format!("{}.{:09}", meta.mtime(), meta.mtime_nsec());
            stamp.changed = Some(format!("{}.{:09}", meta.ctime(), meta.ctime_nsec()));
            stamp.device = Some(meta.dev().to_string());
            stamp.inode = Some(meta.ino().to_string());
        }
        #[cfg(windows)]
        {
            use std::os::windows::fs::MetadataExt;
            stamp.modified = meta.last_write_time().to_string();
            stamp.created = Some(meta.creation_time().to_string());
        }
        #[cfg(not(any(unix, windows)))]
        {
            stamp.modified = meta
                .modified()
                .ok()
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map(|d| format!("{}.{:09}", d.as_secs(), d.subsec_nanos()))
                .unwrap_or_default();
        }
        stamp
    }

    /// Whether `other` describes the same file as this stamp, whatever
    /// SHA-256 each names.
    pub fn same_file(&self, other: &Stamp) -> bool {
        self.path == other.path
            && self.size == other.size
            && self.modified == other.modified
            && self.changed == other.changed
            && self.device == other.device
            && self.inode == other.inode
            && self.created == other.created
    }
}

/// The stamps of a base directory, [`STAMPS`].
#[derive(Clone, Debug, Default, Deserialize, Serialize)]
struct Stamps {
    #[serde(default, rename = "base")]
    bases: Vec<Stamp>,
}

impl Stamps {
    /// The stamps of the base directory `dir`: none where it has none, or
    /// they cannot be read (a cache, never a refusal).
    fn read(dir: &Path) -> Stamps {
        std::fs::read_to_string(dir.join(STAMPS))
            .ok()
            .and_then(|text| toml::from_str(&text).ok())
            .unwrap_or_default()
    }

    /// Writes the stamps.
    fn write(&self, dir: &Path) -> Result<(), String> {
        let text = format!(
            "# The stamps of the bases here: per base its size and times as the\n\
             # host's file system has them, with the SHA-256 they had. A cache: removing\n\
             # it means the bases are hashed in full again.\n{}",
            toml::to_string(self).map_err(|e| e.to_string())?
        );
        write_new(&dir.join(STAMPS), &text)
    }

    fn set(&mut self, stamp: Stamp) {
        self.bases.retain(|s| s.path != stamp.path);
        self.bases.push(stamp);
        self.bases.sort_by(|a, b| a.path.cmp(&b.path));
    }
}

/// Writes `text` to `p` by a new file of this writer's own beside it and
/// a rename, so that `p` is the old file or the new one. The new file's
/// name has the process's ID and a number of the process's own: two
/// threads of one SE that check two CPCs at once write two (D247).
fn write_new(p: &Path, text: &str) -> Result<(), String> {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let name = p.file_name().unwrap_or_default().to_string_lossy();
    let new = p.with_file_name(format!("{name}.{}.{n}.new", std::process::id()));
    std::fs::write(&new, text).map_err(|e| format!("{}: {e}", new.display()))?;
    std::fs::rename(&new, p).map_err(|e| {
        let _ = std::fs::remove_file(&new);
        format!("{}: {e}", p.display())
    })
}

/// The stamps a CPC directory keeps of its bases ([`kept_in`]), by the
/// bases' full paths.
#[derive(Clone, Debug, Default, Deserialize, Serialize)]
struct Kept {
    #[serde(default, rename = "base")]
    bases: BTreeMap<String, Stamp>,
}

impl Kept {
    /// The stamps kept in `file`: none where it is not there, or cannot
    /// be read (a cache, as [`Stamps`]).
    fn read(file: &Path) -> Kept {
        std::fs::read_to_string(file)
            .ok()
            .and_then(|text| toml::from_str(&text).ok())
            .unwrap_or_default()
    }

    /// The stamp kept in `file` of the base of the full path `full`.
    fn stamp(file: &Path, full: &Path) -> Option<Stamp> {
        Kept::read(file).bases.remove(full.to_str()?)
    }

    /// Sets `stamp` as the one of the base of the full path `full` among
    /// the stamps kept in `file`, `run/` made where it is missing; those
    /// of bases no longer there are dropped.
    fn set(file: &Path, full: &Path, stamp: &Stamp) -> Result<(), String> {
        let key = full
            .to_str()
            .ok_or_else(|| format!("{}: a path that is not UTF-8", full.display()))?;
        let mut kept = Kept::read(file);
        kept.bases.retain(|path, _| Path::new(path).exists());
        kept.bases.insert(key.to_string(), stamp.clone());
        let text = format!(
            "# The stamps of this CPC's bases, by their full paths, as in\n\
             # a base directory's {STAMPS}. A cache: removing it means the\n\
             # bases are hashed in full again.\n{}",
            toml::to_string(&kept).map_err(|e| e.to_string())?
        );
        if let Some(run) = file.parent() {
            std::fs::create_dir_all(run).map_err(|e| format!("{}: {e}", run.display()))?;
        }
        write_new(file, &text)
    }
}

/// The stamps this process took, by the base's full path: what a stamp
/// that could not be written still tells the power-on reset that follows
/// its hash.
static TAKEN: Mutex<BTreeMap<PathBuf, Stamp>> = Mutex::new(BTreeMap::new());

fn remember(full: &Path, stamp: &Stamp) {
    TAKEN
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .insert(full.to_path_buf(), stamp.clone());
}

/// Forgets what this process took of `base`: the tests' look at the
/// stamps on disk alone.
#[cfg(test)]
pub(crate) fn forget(base: &Path) {
    if let Ok(full) = std::fs::canonicalize(base) {
        TAKEN
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .remove(&full);
    }
}

fn remembered(full: &Path) -> Option<Stamp> {
    TAKEN
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .get(full)
        .cloned()
}

/// The stamp of the base `rec` that describes the file `now`, if one does:
/// the one this process took, the one of its base directory, or the one
/// that the CPC directory keeps in `kept` ([`kept_in`]).
fn stamp_of(rec: &Recorded, now: &Stamp, kept: Option<&Path>) -> Option<Stamp> {
    remembered(&rec.full)
        .filter(|s| s.same_file(now))
        .or_else(|| {
            Stamps::read(&rec.dir)
                .bases
                .into_iter()
                .find(|s| s.same_file(now))
        })
        .or_else(|| {
            kept.and_then(|file| Kept::stamp(file, &rec.full))
                .filter(|s| s.same_file(now))
        })
}

/// A base and its record.
#[derive(Clone, Debug)]
pub struct Recorded {
    /// The base's full path, its links resolved: the key of its stamp in
    /// this process and in a CPC directory's stamps.
    pub full: PathBuf,
    /// The same path as a person writes it ([`plain`]), to open the base
    /// and to name it in a message.
    pub path: PathBuf,
    /// The base directory, the one of the record, as a person writes it.
    pub dir: PathBuf,
    /// Its record.
    pub base: PlacedBase,
}

/// The record of the file `base`, if it is a base: the nearest directory
/// above it with a record ([`PLACED`]) is its base directory, and the
/// record names it by its path there. None where no directory above it
/// has a record, or the record does not name it; an error where the
/// record cannot be read.
pub fn recorded(base: &Path) -> Result<Option<Recorded>, String> {
    let full = std::fs::canonicalize(base).map_err(|e| format!("{}: {e}", base.display()))?;
    let mut above = full.parent();
    while let Some(dir) = above {
        if std::fs::symlink_metadata(dir.join(PLACED)).is_ok() {
            let placed = Placed::read(dir)?;
            let path = full
                .strip_prefix(dir)
                .expect("a path under its parent")
                .components()
                .map(|c| c.as_os_str().to_string_lossy())
                .collect::<Vec<_>>()
                .join("/");
            return Ok(placed.get(&path).cloned().map(|base| Recorded {
                path: plain(&full),
                dir: plain(dir),
                full: full.clone(),
                base,
            }));
        }
        above = dir.parent();
    }
    Ok(None)
}

/// What the stamp of a base says at a power-on reset ([`compare`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Compared {
    /// No record names the file: it is not checked.
    NotRecorded,
    /// Its stamp is the file's, of the record's SHA-256: it is taken
    /// unread.
    Taken,
    /// Why it is refused: the drive is not attached (FE0819E).
    Refused(String),
}

/// The stamp of the base `base` against the file `file`, the handle the
/// power-on reset opened and locked shared: its metadata, not a second
/// look at the path (D246). Nothing is read of the file, nor hashed:
/// [`verify`] does that before. `kept` is the file of the stamps its
/// CPC directory keeps ([`kept_in`]).
pub fn compare(base: &Path, file: &File, kept: Option<&Path>) -> Compared {
    let rec = match recorded(base) {
        Ok(None) => return Compared::NotRecorded,
        Ok(Some(rec)) => rec,
        Err(e) => {
            return Compared::Refused(format!(
                "its record {PLACED} cannot be read, so the base cannot be checked: {e}"
            ));
        }
    };
    let meta = match file.metadata() {
        Ok(meta) => meta,
        Err(e) => return Compared::Refused(format!("its metadata cannot be read: {e}")),
    };
    let now = Stamp::of(&rec.base.path, "", &meta);
    match stamp_of(&rec, &now, kept) {
        Some(s) if s.sha256 == rec.base.sha256 => Compared::Taken,
        Some(s) => Compared::Refused(differs(&s.sha256, &rec.base.sha256)),
        None => Compared::Refused(
            "the file is not as at the last check of its SHA-256 (its size, times or file \
             differ from its stamp): it may have changed since it was placed"
                .into(),
        ),
    }
}

/// The refusal of a base hashed to `got`, where its record has `want`.
fn differs(got: &str, want: &str) -> String {
    format!(
        "SHA-256 {got}, not {want} as placed: the base has changed since it was placed. A base \
         is never written: its CPCs write shadow files, which would no longer fit it"
    )
}

/// What a check of a base in full found ([`verify`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Verified {
    /// No record names the file: it is not checked.
    NotRecorded,
    /// Its stamp is the file's, of the record's SHA-256: not read.
    Stamped,
    /// Hashed in full, the record's SHA-256: its stamp taken, and written
    /// where it can be (FE0836W).
    Hashed,
    /// Hashed, or by its stamp, another SHA-256 than the record's: why.
    Differs(String),
}

/// What [`verify`] and [`check_cpc`] answer when `stop` said so: the hash
/// ended unfinished, and no stamp was written.
pub const STOPPED: &str = "the check was stopped";

/// A reader that ends in an error ([`STOPPED`]) once `stop` says so: a
/// hash of a large file that its job's cancel ends.
struct Stoppable<'a, R> {
    inner: R,
    stop: &'a dyn Fn() -> bool,
}

impl<R: std::io::Read> std::io::Read for Stoppable<'_, R> {
    fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
        if (self.stop)() {
            return Err(std::io::Error::other(STOPPED));
        }
        self.inner.read(buffer)
    }
}

/// Checks the base `base` against its record, where nothing waits on it
/// (D246 L1): a stamp equal to the file of the record's SHA-256 takes it
/// unread, unless `full`; else it is hashed in full, as a stream through
/// a buffer of 1 MiB, FE0828I telling the progress of a large one,
/// through a handle locked shared, so that no writer changes it under the
/// hash, and its stamp taken with the SHA-256 found, whether the record's or
/// not, and written: an activation's (not `full`) to `kept` alone
/// ([`kept_in`]), the folder rule (D251 M4), another's among the stamps of
/// its base directory, or, where that does not take it, of `kept`; a write
/// that fails is only a note (FE0836W). The stamp is taken before the hash
/// and compared after it: a file that changed meanwhile gets none. `stop` is
/// asked before each part read: once it says so, the check ends in an error,
/// [`STOPPED`].
pub fn verify(
    base: &Path,
    full: bool,
    kept: Option<&Path>,
    stop: &dyn Fn() -> bool,
    out: &mut dyn FnMut(Message),
) -> Result<Verified, String> {
    let Some(rec) = recorded(base)? else {
        return Ok(Verified::NotRecorded);
    };
    let file = ferrite_media::lock::open(&rec.path, false, false)?;
    let meta = file
        .metadata()
        .map_err(|e| format!("{}: {e}", rec.path.display()))?;
    let before = Stamp::of(&rec.base.path, "", &meta);
    if !full {
        match stamp_of(&rec, &before, kept) {
            Some(s) if s.sha256 == rec.base.sha256 => return Ok(Verified::Stamped),
            Some(s) => return Ok(Verified::Differs(differs(&s.sha256, &rec.base.sha256))),
            None => {}
        }
    }
    let reader = Stoppable { inner: &file, stop };
    let (sha256, _) = place::hash_read(reader, &rec.path, meta.len(), out)?;
    let after = file
        .metadata()
        .map_err(|e| format!("{}: {e}", rec.path.display()))?;
    if !before.same_file(&Stamp::of(&rec.base.path, "", &after)) {
        return Ok(Verified::Differs(
            "the file changed while it was hashed: something writes it, which nothing may".into(),
        ));
    }
    let stamp = Stamp {
        sha256: sha256.clone(),
        ..before
    };
    record_stamp(&rec, &stamp, !full, kept, out);
    if sha256 == rec.base.sha256 {
        Ok(Verified::Hashed)
    } else {
        Ok(Verified::Differs(differs(&sha256, &rec.base.sha256)))
    }
}

/// Keeps `stamp` for this process and writes it: with `inside` among those
/// of `kept`, the CPC directory's ([`kept_in`]), alone; else among the
/// stamps of its base directory, or, where that does not take it, among
/// those of `kept`. Where it is written nowhere, a note (FE0836W): the next
/// process hashes the base again.
fn record_stamp(
    rec: &Recorded,
    stamp: &Stamp,
    inside: bool,
    kept: Option<&Path>,
    out: &mut dyn FnMut(Message),
) {
    remember(&rec.full, stamp);
    let beside = || {
        let mut stamps = Stamps::read(&rec.dir);
        stamps.set(stamp.clone());
        stamps.write(&rec.dir)
    };
    let written = match kept {
        Some(file) if inside => Kept::set(file, &rec.full, stamp),
        Some(file) => {
            beside().or_else(|e| Kept::set(file, &rec.full, stamp).map_err(|k| format!("{e}; {k}")))
        }
        None => beside(),
    };
    if let Err(e) = written {
        out(Message::warning(
            number::STAMP_NOT_WRITTEN,
            format!(
                "{}: its stamp could not be written ({e}): its SHA-256 as found, {}, is kept \
                 by this process; the next one hashes it in full again",
                rec.path.display(),
                stamp.sha256
            ),
        ));
    }
}

/// Stamps the base `base` of the SHA-256 `sha256` just found right, by
/// `ferrite cpc new` after it placed or checked it: the metadata of a
/// handle opened and locked shared, after the base was made read-only,
/// whose change of mode changes the ctime (D246). A base that no
/// record names gets none.
pub fn stamp_placed(base: &Path, sha256: &str, out: &mut dyn FnMut(Message)) {
    let stamped = || -> Result<Option<(Recorded, Stamp)>, String> {
        let Some(rec) = recorded(base)? else {
            return Ok(None);
        };
        let file = ferrite_media::lock::open(&rec.path, false, false)?;
        let meta = file
            .metadata()
            .map_err(|e| format!("{}: {e}", rec.path.display()))?;
        let stamp = Stamp::of(&rec.base.path, sha256, &meta);
        Ok(Some((rec, stamp)))
    };
    match stamped() {
        // A base no record names is not checked: it needs no stamp.
        Ok(None) => {}
        // The CPC directory is not written yet: where the base directory
        // does not take the stamp, its first activation keeps one.
        Ok(Some((rec, stamp))) => record_stamp(&rec, &stamp, false, None, out),
        Err(e) => out(Message::warning(
            number::STAMP_NOT_WRITTEN,
            format!(
                "{}: its stamp could not be taken ({e}): its first activation hashes it in full",
                base.display()
            ),
        )),
    }
}

/// A base of a CPC's drives, as [`check_cpc`] found it.
#[derive(Clone, Debug)]
pub struct Checked {
    /// The drives that read it.
    pub devices: Vec<u16>,
    /// Its path, as the CPC directory names it.
    pub path: PathBuf,
    /// What its check found, or why it could not be checked.
    pub result: Result<Verified, String>,
}

impl Checked {
    /// Whether the base is as placed, or not checked as no record names
    /// it: not refused.
    pub fn right(&self) -> bool {
        matches!(
            self.result,
            Ok(Verified::Stamped | Verified::Hashed | Verified::NotRecorded)
        )
    }

    /// What its check says: FE0826I for a base as placed, or not checked
    /// as no record names it; FE0819E for one found changed, or that could
    /// not be checked, whose drives a power-on reset leaves not attached.
    pub fn message(&self) -> Message {
        let devices = self
            .devices
            .iter()
            .map(|d| format!("{d:03X}"))
            .collect::<Vec<_>>()
            .join(", ");
        let at = format!(
            "{} {devices}: {}",
            if self.devices.len() == 1 {
                "device"
            } else {
                "devices"
            },
            self.path.display()
        );
        match &self.result {
            Ok(Verified::Hashed) => Message::info(
                number::RECIPE_CHECKED,
                format!("{at}: SHA-256 as placed, hashed in full"),
            ),
            Ok(Verified::Stamped) => Message::info(
                number::RECIPE_CHECKED,
                format!("{at}: as placed, by its stamp"),
            ),
            Ok(Verified::NotRecorded) => Message::info(
                number::RECIPE_CHECKED,
                format!("{at}: not checked, as no record of `ferrite cpc new` names it"),
            ),
            Ok(Verified::Differs(why)) => Message::error(
                number::BASE_CHANGED,
                format!("{at}: {why}; a power-on reset leaves its drives not attached"),
            ),
            Err(e) => Message::error(
                number::BASE_CHANGED,
                format!(
                    "{at}: it cannot be checked ({e}); a power-on reset leaves its drives not \
                     attached"
                ),
            ),
        }
    }
}

/// Checks the bases of the drives of the CPC directory `dir` ([`verify`];
/// in full with `full`): the image of each CKD or FBA drive that is read
/// as a base, with shadow files or read only, once for all drives that
/// read it, in the order of their first drives. A base without a record
/// is not checked ([`Verified::NotRecorded`]). The stamps of an activation,
/// which is not `full`, are written to the CPC directory alone
/// ([`kept_in`]; D251 M4), those of `ferrite cpc check` where [`verify`]
/// says.
/// What it says, the progress of a large file's hash and a stamp not
/// written, goes to `out`; what each base was found to be is returned,
/// for the caller to tell ([`Checked::message`]). Once `stop` says so, it
/// ends in an error, [`STOPPED`].
pub fn check_cpc(
    dir: &CpcDirectory,
    full: bool,
    stop: &dyn Fn() -> bool,
    out: &mut dyn FnMut(Message),
) -> Result<Vec<Checked>, String> {
    let mut bases: BTreeMap<PathBuf, Vec<u16>> = BTreeMap::new();
    for (number, backend) in dir.emio.devices()? {
        let (path, shadow, readonly) = match &backend {
            Backend::Ckd {
                path,
                shadow,
                readonly,
                ..
            }
            | Backend::Fba {
                path,
                shadow,
                readonly,
                ..
            } => (path, shadow, *readonly),
            _ => continue,
        };
        if shadow.is_some() || readonly {
            bases.entry(dir.resolve(path)).or_default().push(number);
        }
    }
    // In the order of their first drives.
    let mut bases: Vec<(PathBuf, Vec<u16>)> = bases.into_iter().collect();
    bases.sort_by_key(|(_, devices)| devices[0]);
    let kept = kept_in(&dir.path);
    let mut checked = Vec::with_capacity(bases.len());
    for (path, devices) in bases {
        if stop() {
            return Err(STOPPED.into());
        }
        let result = verify(&path, full, Some(&kept), stop, out);
        if stop() {
            return Err(STOPPED.into());
        }
        checked.push(Checked {
            devices,
            path,
            result,
        });
    }
    Ok(checked)
}
