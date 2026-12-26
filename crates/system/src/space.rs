//! The space of the file system that holds a directory: what `getHost`
//! tells of the SE's host (D249 Q5), and what a release and a system's
//! bases need before anything of them is written (D247 step 5e).
//!
//! On Unix it is read by `statvfs` of the directory itself, whatever the
//! file system, which needs no mount point's path to hold it (a btrfs
//! subvolume's device is no mount's; macOS's firmlinks put `/Users` on
//! another volume than `/`); on Windows it is that of the volume sysinfo
//! lists whose mount point holds the directory's plain full path. The free
//! space is what a writer without privileges can still use, as `df` shows
//! it, not what macOS may free of purgeable space.

use std::path::{Path, PathBuf};
use std::sync::OnceLock;

#[cfg(windows)]
use sysinfo::{DiskRefreshKind, Disks};

/// What stays free of a file system that a release or a system's bases are
/// written to: 1 GiB, for the shadow files of the CPCs that run on it,
/// which a full one stops, and for another fetch under way, which counts
/// the same bytes as free.
pub const RESERVE: u64 = 1 << 30;

/// What [`free`] says of every file system once a test told it.
static TOLD: OnceLock<u64> = OnceLock::new();

/// Has [`free`] say 1 TiB for the rest of the process: for tests that
/// place bases or fetch a release, which must pass on a host with less
/// than [`RESERVE`] free too. Nothing but tests calls it.
#[doc(hidden)]
pub fn plenty() {
    TOLD.get_or_init(|| 1 << 40);
}

/// How [`enough`]'s refusal ends.
const REFUSED: &str = "MiB are free there; nothing is written";

/// Refuses `what`, which writes `needs` bytes to `dir`, there or yet to be
/// made, where its file system would have less than [`RESERVE`] left:
/// before anything is written. What needs nothing is not refused, nor is
/// anything on a file system that does not tell its space.
pub fn enough(dir: &Path, needs: u64, what: &str) -> Result<(), String> {
    enough_of(free(dir), dir, needs, what)
}

/// [`enough`] where `free` bytes are free, or it is not told.
fn enough_of(free: Option<u64>, dir: &Path, needs: u64, what: &str) -> Result<(), String> {
    match free {
        Some(free) if needs > 0 && free < needs.saturating_add(RESERVE) => Err(format!(
            "{}: {what} needs {} MiB, and {} MiB more stay free for the CPCs' shadow files, but \
             {} {REFUSED}",
            dir.display(),
            mib(needs),
            RESERVE >> 20,
            free >> 20
        )),
        _ => Ok(()),
    }
}

/// `bytes` in MiB, a part of one as a whole.
pub fn mib(bytes: u64) -> u64 {
    bytes.div_ceil(1 << 20)
}

/// What is free on the file system of `dir`, there or yet to be made; none
/// where it does not tell its space.
pub fn free(dir: &Path) -> Option<u64> {
    if let Some(told) = TOLD.get() {
        return Some(*told);
    }
    of(&there(dir))
        .filter(|(total, _)| *total > 0)
        .map(|(_, free)| free)
}

/// Whether the directories `a` and `b`, there or yet to be made, share
/// their free space: they are on one file system (on Unix by its device
/// number, on Windows by its volume's mount point), or on two that show
/// the same size and the same free space to the byte, as btrfs's
/// subvolumes and the volumes of an APFS container do. Such two are missed
/// where another program writes to them between the two looks.
pub fn shared(a: &Path, b: &Path) -> bool {
    let (a, b) = (there(a), there(b));
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let device = |dir: &Path| std::fs::metadata(dir).ok().map(|m| m.dev());
        if device(&a).is_some_and(|d| device(&b) == Some(d)) {
            return true;
        }
    }
    #[cfg(windows)]
    if volume(&a).is_some_and(|(on, ..)| volume(&b).is_some_and(|(other, ..)| other == on)) {
        return true;
    }
    of(&a).is_some_and(|space| of(&b) == Some(space))
}

/// Whether `e` says that the file system is full, or the user's quota of
/// it.
pub fn is_full(e: &std::io::Error) -> bool {
    use std::io::ErrorKind::{QuotaExceeded, StorageFull};
    matches!(e.kind(), StorageFull | QuotaExceeded)
}

/// Whether `why`, the words of a tool that failed, tells of a full file
/// system: they hold the host's own words for it ([`is_full`]), or are
/// [`enough`]'s refusal.
pub fn tells_of_full(why: &str) -> bool {
    why.contains(REFUSED) || host_tells_of_full(why)
}

/// [`tells_of_full`] by the host's words alone, which name no space.
pub fn host_tells_of_full(why: &str) -> bool {
    #[cfg(unix)]
    let codes = [
        rustix::io::Errno::NOSPC.raw_os_error(),
        rustix::io::Errno::DQUOT.raw_os_error(),
    ];
    // ERROR_DISK_FULL, ERROR_HANDLE_DISK_FULL, ERROR_DISK_QUOTA_EXCEEDED.
    #[cfg(windows)]
    let codes = [112, 39, 1295];
    #[cfg(not(any(unix, windows)))]
    let codes: [i32; 0] = [];
    codes
        .iter()
        .any(|&c| why.contains(&std::io::Error::from_raw_os_error(c).to_string()))
}

/// The nearest directory above `dir` that is there, or itself.
fn there(dir: &Path) -> PathBuf {
    let mut there = dir.to_path_buf();
    while !there.exists() {
        if !there.pop() {
            break;
        }
    }
    if there.as_os_str().is_empty() {
        there = PathBuf::from(".");
    }
    there
}

/// The size of the file system that holds `dir` and what of it a writer
/// without privileges can still use (`f_bavail`, not the blocks kept for
/// the administrator), in bytes: `statvfs` of `dir` itself.
#[cfg(unix)]
pub fn of(dir: &Path) -> Option<(u64, u64)> {
    let s = rustix::fs::statvfs(dir).ok()?;
    Some((
        s.f_blocks.saturating_mul(s.f_frsize),
        s.f_bavail.saturating_mul(s.f_frsize),
    ))
}

/// The size of the volume that holds `dir` and what of it is free, in
/// bytes.
#[cfg(windows)]
pub fn of(dir: &Path) -> Option<(u64, u64)> {
    volume(dir).map(|(_, total, available)| (total, available))
}

/// The volume that holds `dir`: its mount point, its size and what of it
/// is free, in bytes. Of the volumes sysinfo lists, it is the one whose
/// mount point is the longest that holds `dir`'s plain full path, both
/// without regard to case, as Windows names them.
#[cfg(windows)]
fn volume(dir: &Path) -> Option<(PathBuf, u64, u64)> {
    let dir = folded(&plain(dir)?);
    let disks = Disks::new_with_refreshed_list_specifics(DiskRefreshKind::nothing().with_storage());
    holding(
        disks.list().iter().map(|d| {
            (
                folded(d.mount_point()),
                d.total_space(),
                d.available_space(),
            )
        }),
        &dir,
    )
}

#[cfg(not(any(unix, windows)))]
pub fn of(_dir: &Path) -> Option<(u64, u64)> {
    None
}

/// `dir`'s full path as Windows' mount points name it: resolved, with its
/// junctions, links and substituted drives, and the `\\?\D:\` that
/// resolving gives made `D:\` again; where it is not on a drive letter (a
/// share), only made absolute.
#[cfg(windows)]
pub fn plain(dir: &Path) -> Option<PathBuf> {
    use std::path::{Component, Prefix};
    if let Ok(resolved) = dir.canonicalize() {
        let mut parts = resolved.components();
        if let Some(Component::Prefix(p)) = parts.next()
            && let Prefix::VerbatimDisk(drive) = p.kind()
        {
            let mut plain = PathBuf::from(format!("{}:\\", char::from(drive)));
            plain.extend(parts.filter(|c| matches!(c, Component::Normal(_))));
            return Some(plain);
        }
    }
    std::path::absolute(dir).ok()
}

/// A path in lower case, as Windows compares paths.
#[cfg(windows)]
fn folded(path: &Path) -> PathBuf {
    PathBuf::from(path.to_string_lossy().to_lowercase())
}

/// Of the `mounts` (a mount point, its size and what is free), the one
/// whose mount point is the longest that `dir` lies under.
#[cfg(any(windows, test))]
fn holding<P: AsRef<Path>>(
    mounts: impl Iterator<Item = (P, u64, u64)>,
    dir: &Path,
) -> Option<(P, u64, u64)> {
    mounts
        .filter(|(m, _, _)| dir.starts_with(m))
        .max_by_key(|(m, _, _)| m.as_ref().components().count())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_does_not_fit_is_refused_and_what_does_is_not() {
        let here = std::env::temp_dir();
        // Also where the directory is not there yet.
        for dir in [here.clone(), here.join("ferrite-none/of/it")] {
            assert_eq!(enough(&dir, 0, "it"), Ok(()));
            let e = enough(&dir, u64::MAX, "the release").unwrap_err();
            let said = format!(
                "{}: the release needs 17592186044416 MiB, and ",
                dir.display()
            );
            assert!(e.starts_with(&said), "{e}");
            assert!(e.contains("1024 MiB more stay free"), "{e}");
            assert!(
                e.ends_with(" MiB are free there; nothing is written"),
                "{e}"
            );
            assert!(tells_of_full(&e) && !host_tells_of_full(&e), "{e}");
        }
        assert!(enough(Path::new("ferrite-none"), u64::MAX, "it").is_err());
    }

    /// What would leave less than the reserve is refused, though it fits.
    /// In numbers, not with what is free here: that changes while the
    /// tests run, also by [`plenty`].
    #[test]
    fn the_reserve_stays_free() {
        let dir = Path::new("it");
        let free = Some(4 * RESERVE);
        assert_eq!(enough_of(free, dir, 3 * RESERVE, "it"), Ok(()));
        let e = enough_of(free, dir, 3 * RESERVE + 1, "it").unwrap_err();
        assert!(tells_of_full(&e), "{e}");
        assert_eq!(enough_of(None, dir, u64::MAX, "it"), Ok(()));
    }

    #[test]
    fn directories_of_one_file_system_share_their_space() {
        let here = std::env::temp_dir();
        assert!(shared(&here, &here.join("ferrite-none/of/it")));
        #[cfg(target_os = "linux")]
        assert!(!shared(&here, Path::new("/proc")));
    }

    #[test]
    fn a_full_disk_by_its_error_and_by_a_tool_s_words() {
        let code = if cfg!(windows) { 112 } else { 28 };
        let e = std::io::Error::from_raw_os_error(code);
        assert!(is_full(&e), "{e}");
        assert!(tells_of_full(&format!("v/A.cckd: {e}")));
        assert!(host_tells_of_full(&format!("v/A.cckd: {e}")));
        let other = std::io::Error::from_raw_os_error(5);
        assert!(!is_full(&other) && !tells_of_full(&other.to_string()));
    }

    #[test]
    fn the_longest_mount_point_holds_a_directory() {
        let root = Path::new("/");
        let home = Path::new("/home");
        let homes = Path::new("/homes");
        let mounts = [(root, 9, 1), (home, 5, 2), (homes, 7, 3)];
        let dir = Path::new("/home/mvs/cpc");
        assert_eq!(holding(mounts.iter().copied(), dir), Some((home, 5, 2)));
        // By component, not by text: /homes does not hold /home/mvs.
        let dir = Path::new("/srv/cpc");
        assert_eq!(holding(mounts.iter().copied(), dir), Some((root, 9, 1)));
        assert_eq!(holding(std::iter::empty::<(&Path, u64, u64)>(), dir), None);
    }

    /// A path resolves to the drive letter that Windows' mount points
    /// name, not to the `\\?\` form of `canonicalize`.
    #[cfg(windows)]
    #[test]
    fn a_full_path_is_on_its_drive_letter() {
        use std::path::{Component, Prefix};
        let dir = std::env::temp_dir();
        let plain = plain(&dir).expect("the temporary directory resolves");
        match plain.components().next() {
            Some(Component::Prefix(p)) => {
                assert!(matches!(p.kind(), Prefix::Disk(_)), "{plain:?}")
            }
            other => panic!("{plain:?}: {other:?}"),
        }
        assert!(plain.is_absolute(), "{plain:?}");
        assert!(plain.is_dir(), "{plain:?}");
    }
}
