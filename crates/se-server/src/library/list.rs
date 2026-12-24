//! `listMedia`: the files of the libraries (D231), each with its kind,
//! size, time and ETag, and the devices of this SE's CPC that name it.
//! Left out: dot-files, which are not media (a bed's markers beside its
//! volumes); the CPC directory's control entries; links, which the SE does
//! not follow; and names this host's rules refuse, which no client could
//! name back.

use std::collections::BTreeMap;
use std::fs::Metadata;
use std::io::Read;
use std::path::{Component, Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use ferrite_control::DeviceState;
use ferrite_media::lock::{self, LockError};
use ferrite_media::name::{self, Host, Library};
use ferrite_se::config::{Backend, CpcDirectory};
use ferrite_se::iocp;
use ferrite_se_api::{DeviceNumber, InUse, MediaFile, MediaKind, Problem};

/// What the devices of the CPC's `emio.toml` say of the files they name.
#[derive(Debug, Default)]
pub(crate) struct Devices {
    /// The CPC.
    cpc: String,
    /// The files by their path, made lexical (`lexical`).
    files: BTreeMap<PathBuf, Named>,
    /// Whether the devices hold their files now: the CPC process is past
    /// its power-on reset, or the SE cannot ask it.
    attached: bool,
}

/// A file a device names.
#[derive(Debug)]
struct Named {
    kind: MediaKind,
    /// A shadow file's base image.
    base: Option<PathBuf>,
    /// The devices that name it, each with whether it writes the file:
    /// a volume or a tape attached read-only, or a base image under
    /// shadow files (D133, D141), is only read, under a shared lock.
    devices: Vec<(DeviceNumber, bool)>,
}

impl Devices {
    /// The files `directory`'s devices name; `attached` if they hold them
    /// now. A device whose number is no device number names nothing here:
    /// the CPC refuses such a configuration at its power-on.
    ///
    /// `states` are the devices as a CPC process of version 3 says them
    /// (D242 Q5), which then hold what it says: a device it did not
    /// attach, or that the IOCDS in use does not have, holds nothing, and
    /// a tape drive or a card reader holds the medium it has now,
    /// whichever file a mount or a deck put there, and none once it was
    /// unloaded or read to its end; that also where `emio.toml` has no
    /// entry for the drive, as it needs none, or gives the reader a
    /// socket. A disk holds its image and its shadow files, a printer or a
    /// punch its file, as `emio.toml` names them.
    pub(crate) fn of(
        directory: &CpcDirectory,
        cpc: &str,
        attached: bool,
        states: Option<&[DeviceState]>,
    ) -> Self {
        let mut files: BTreeMap<PathBuf, Named> = BTreeMap::new();
        let mut name =
            |path: PathBuf, kind: MediaKind, base: Option<PathBuf>, n: u16, writes: bool| {
                files
                    .entry(lexical(&path))
                    .or_insert(Named {
                        kind,
                        base,
                        devices: Vec::new(),
                    })
                    .devices
                    .push((DeviceNumber::new(None, n), writes));
            };
        let states: Option<BTreeMap<u16, &DeviceState>> =
            states.map(|all| all.iter().map(|s| (s.number, s)).collect());
        for (&n, state) in states.iter().flatten().filter(|(_, s)| s.attached) {
            let kind = match iocp::takes(&state.device_type) {
                Some(iocp::Takes::Tape) => MediaKind::Tape,
                Some(iocp::Takes::Deck) => MediaKind::Cards,
                None => continue,
            };
            if let Some(m) = &state.medium {
                // A tape without its write ring is only read.
                let writes = kind != MediaKind::Tape || m.read_only != Some(true);
                name(PathBuf::from(&m.file), kind, None, n, writes);
            }
        }
        for (n, backend) in directory.emio.devices().unwrap_or_default() {
            if let Some(states) = &states {
                let attached = states.get(&n).is_some_and(|s| s.attached);
                // What these hold is told above.
                let said = matches!(backend, Backend::Tape { .. } | Backend::CardReader { .. });
                if !attached || said {
                    continue;
                }
            }
            match backend {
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
                } => {
                    let image = directory.resolve(&path);
                    // With shadow files the image is only read, and one
                    // of them written (D133); without, it is written
                    // unless it is read-only (D141).
                    let written = shadow.is_none() && !readonly;
                    if let Some(template) = shadow {
                        let template = directory.resolve(&template);
                        for s in 1..=8 {
                            let shadow = name::shadow_name(&template, s);
                            let base = Some(lexical(&image));
                            name(shadow, MediaKind::Shadow, base, n, true);
                        }
                    }
                    name(image, MediaKind::Dasd, None, n, written);
                }
                Backend::Tape { path, readonly, .. } => name(
                    directory.resolve(&path),
                    MediaKind::Tape,
                    None,
                    n,
                    !readonly,
                ),
                Backend::CardReader { path, .. } | Backend::PunchFile { path, .. } => {
                    name(directory.resolve(&path), MediaKind::Cards, None, n, true);
                }
                Backend::PrintFile { path } => {
                    name(directory.resolve(&path), MediaKind::Print, None, n, true)
                }
                _ => {}
            }
        }
        Self {
            cpc: cpc.to_string(),
            files,
            attached,
        }
    }

    /// The devices that hold the file `path` now, if any.
    pub(crate) fn holding(&self, path: &Path) -> Option<Vec<InUse>> {
        self.held(path, false)
    }

    /// The devices that hold the file `path` now to write it, if any: a
    /// read of the file, under a shared lock, waits for none of the others.
    pub(crate) fn writing(&self, path: &Path) -> Option<Vec<InUse>> {
        self.held(path, true)
    }

    fn held(&self, path: &Path, writers: bool) -> Option<Vec<InUse>> {
        let named = self.files.get(&lexical(path)).filter(|_| self.attached)?;
        let by: Vec<_> = named
            .devices
            .iter()
            .filter(|(_, writes)| *writes || !writers)
            .map(|(d, _)| InUse {
                cpc: self.cpc.clone(),
                device: d.clone(),
            })
            .collect();
        (!by.is_empty()).then_some(by)
    }

    /// The shadow files the devices name for the image `path` (D133),
    /// there or not.
    pub(crate) fn shadows_of(&self, path: &Path) -> Vec<PathBuf> {
        let image = lexical(path);
        self.files
            .iter()
            .filter(|(_, n)| n.base.as_ref() == Some(&image))
            .map(|(p, _)| p.clone())
            .collect()
    }
}

/// The files of `library`, whose root is `root`, sorted by path; none if
/// the root is not there. The root may be a link, as an image's storage
/// can be elsewhere. `bases` are the roots of the libraries that the
/// shadow files' bases are in, a base named in the first that has it: an
/// image's before the CPC's, whose directory holds it.
pub(crate) fn files(
    root: &Path,
    bases: &[(Library, PathBuf)],
    library: Library,
    devices: &Devices,
) -> Result<Vec<MediaFile>, Problem> {
    let mut found = Vec::new();
    if std::fs::metadata(root).is_ok_and(|m| m.is_dir()) {
        let walk = Walk {
            root: lexical(root),
            bases: bases.iter().map(|(l, root)| (*l, lexical(root))).collect(),
            library,
            devices,
        };
        walk.dir(&walk.root, "", &mut found)?;
    }
    found.sort_by(|a, b| a.path.cmp(&b.path));
    Ok(found)
}

struct Walk<'a> {
    root: PathBuf,
    bases: Vec<(Library, PathBuf)>,
    library: Library,
    devices: &'a Devices,
}

impl Walk<'_> {
    /// The files below `dir`, whose path in the library is `prefix`.
    fn dir(&self, dir: &Path, prefix: &str, found: &mut Vec<MediaFile>) -> Result<(), Problem> {
        let entries =
            std::fs::read_dir(dir).map_err(|e| crate::failed(format!("{}: {e}", dir.display())))?;
        for entry in entries {
            let entry = entry.map_err(|e| crate::failed(format!("{}: {e}", dir.display())))?;
            let Ok(name) = entry.file_name().into_string() else {
                continue;
            };
            let path = if prefix.is_empty() {
                name.clone()
            } else {
                format!("{prefix}/{name}")
            };
            if name::check(&path, self.library, Host::THIS).is_err() {
                continue;
            }
            let full = dir.join(&name);
            let Ok(m) = std::fs::symlink_metadata(&full) else {
                continue;
            };
            if m.is_dir() {
                self.dir(&full, &path, found)?;
            } else if m.is_file() {
                found.push(self.file(&full, path, &m));
            }
        }
        Ok(())
    }

    fn file(&self, full: &Path, path: String, m: &Metadata) -> MediaFile {
        let named = self.devices.files.get(full);
        let kind = header(full)
            .or_else(|| named.map(|n| n.kind.clone()))
            .unwrap_or_else(|| by_extension(&path));
        let base = named.and_then(|n| n.base.as_deref());
        let base = base.and_then(|base| {
            self.bases.iter().find_map(|(library, root)| {
                let parts = base.strip_prefix(root).ok()?.components();
                let parts: Vec<_> = parts.map(|c| c.as_os_str().to_string_lossy()).collect();
                Some((super::wire(*library), parts.join("/")))
            })
        });
        let (base_library, base) = base.unzip();
        let in_use_by = self.devices.holding(full);
        let locked = in_use_by.is_none() && held_elsewhere(full);
        MediaFile {
            library: super::wire(self.library),
            path,
            kind,
            base,
            base_library,
            size: m.len(),
            modified: m.modified().ok().and_then(rfc3339),
            etag: etag(m),
            in_use_by,
            locked: locked.then_some(true),
        }
    }
}

/// Whether another holds the lock of the file `path`, shared or
/// exclusive (D231 Q2): tried once, without the wait of
/// [`lock::lock`], and let go at once; a print or punch file, which has no
/// lock on Windows, by [`lock::open_to_lock`].
fn held_elsewhere(path: &Path) -> bool {
    match lock::open_to_lock(path, Duration::ZERO) {
        Ok(f) => matches!(f.try_lock(), Err(std::fs::TryLockError::WouldBlock)),
        Err(e) => matches!(e, LockError::InUse),
    }
}

/// A file's kind by its first eight bytes, Hercules' eye-catchers: a CKD
/// or compressed FBA image, or a shadow file. A plain FBA image has no
/// header; on Windows, an image another process holds cannot be read.
fn header(path: &Path) -> Option<MediaKind> {
    let mut first = [0u8; 8];
    std::fs::File::open(path)
        .and_then(|mut f| f.read_exact(&mut first))
        .ok()?;
    match &first {
        b"CKD_P370" | b"CKD_P064" | b"CKD_C370" | b"CKD_C064" | b"FBA_C370" => {
            Some(MediaKind::Dasd)
        }
        b"CKD_S370" | b"CKD_S064" | b"FBA_S370" => Some(MediaKind::Shadow),
        _ => None,
    }
}

/// A file no device names and no header tells: a tape by the extensions
/// `ferrite` takes for one, a deck by `.jcl`, else other.
fn by_extension(path: &str) -> MediaKind {
    let extension = path.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase());
    match extension.as_deref() {
        Some("aws" | "het") => MediaKind::Tape,
        Some("jcl") => MediaKind::Cards,
        _ => MediaKind::Other,
    }
}

/// A time as RFC 3339 in UTC, to the second.
fn rfc3339(t: SystemTime) -> Option<String> {
    let secs = t.duration_since(UNIX_EPOCH).ok()?.as_secs();
    Some(ferrite_se::iocds::utc(secs).to_string())
}

/// A file's media ETag (MediaETag), quoted: its device and inode, size
/// and modification time in nanoseconds. On Windows, where std gives no
/// file index, its creation time stands for device and inode: an upload's
/// renamed file is created new, as it gets a new inode.
pub(crate) fn etag(m: &Metadata) -> String {
    let ns = |t: std::io::Result<SystemTime>| {
        t.ok()
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map_or(0, |d| d.as_nanos())
    };
    #[cfg(unix)]
    let identity = {
        use std::os::unix::fs::MetadataExt;
        format!("{:x}-{:x}", m.dev(), m.ino())
    };
    #[cfg(not(unix))]
    let identity = format!("{:x}", ns(m.created()));
    format!("\"{identity}-{:x}-{:x}\"", m.len(), ns(m.modified()))
}

/// `path` without `.` and with `..` taken against the component before
/// it, by the name alone: the configuration's paths and the libraries'
/// meet as the same file without a look at the disk.
pub(crate) fn lexical(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for c in path.components() {
        match c {
            Component::CurDir => {}
            Component::ParentDir => {
                if matches!(out.components().next_back(), Some(Component::Normal(_))) {
                    out.pop();
                } else {
                    out.push(c);
                }
            }
            _ => out.push(c),
        }
    }
    out
}

#[cfg(test)]
mod tests;
