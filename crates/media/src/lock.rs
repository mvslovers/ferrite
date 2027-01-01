//! Advisory locks on the files of media (D60).
//!
//! A medium that is written is locked exclusively, one that is only read
//! is locked shared. The lock is taken on the very file the medium reads
//! and writes, so that it lasts until that file is closed: after a DASD
//! image's last write-back and its close, and also after the process was
//! killed, since the system releases it. A lock is taken at once or not at
//! all, but for a lock another holds for a moment: a child process that
//! this process starts holds its files' locks from its fork to its exec,
//! since it shares their open files until the exec closes them; so a lock
//! refused is tried again for [`WAIT`] (D60).
//!
//! The locks hold between processes under the same kernel only: not over
//! NFS or SMB, and not across a bind mount between a host and a container
//! or virtual machine. On Windows they are mandatory locks: no other
//! handle reads or writes the file, so a medium uses one handle of it, and
//! several media on parts of one file share theirs ([`crate::shared`]).
//!
//! A print or punch file is there to be read while the run writes it, so
//! on Windows it is not locked: [`append`] shares its file with others for
//! reading alone, which refuses a second writer as the lock does. Whoever
//! looks for a file in use, or locks one that may be such an output file,
//! opens it by [`open_to_lock`], which finds that too.

use std::fmt;
use std::fs::{File, OpenOptions, TryLockError};
use std::io;
use std::path::Path;
use std::thread;
use std::time::{Duration, Instant};

/// How long [`lock`] tries again a lock that another holds: a child process
/// that this process starts, at the same time, holds the locks of its files
/// from its fork to its exec, a few milliseconds on a busy host (at most
/// 5 ms measured); a lock held longer is another's use.
pub const WAIT: Duration = Duration::from_secs(1);

/// The pause between two tries of [`lock`].
const PAUSE: Duration = Duration::from_millis(5);

/// The lock a medium takes on its file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Lock {
    /// For a medium that is written: no other lock at the same time.
    Exclusive,
    /// For a medium that is only read: other shared locks at the same
    /// time, no exclusive one.
    Shared,
}

impl Lock {
    /// The lock in words, for messages: "an exclusive lock".
    pub fn describe(self) -> &'static str {
        match self {
            Self::Exclusive => "an exclusive lock",
            Self::Shared => "a shared lock",
        }
    }
}

/// Why a file could not be locked.
#[derive(Debug)]
pub enum LockError {
    /// Another holder has a lock that conflicts: the file is in use by
    /// another process.
    InUse,
    /// The system could not lock the file.
    Io(io::Error),
}

impl fmt::Display for LockError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InUse => f.write_str("in use by another process"),
            Self::Io(e) => write!(f, "not locked: {e}"),
        }
    }
}

/// Locks `file`, or fails: at once, or, while another holds a lock that
/// conflicts, after tries for [`WAIT`].
pub fn lock(file: &File, lock: Lock) -> Result<(), LockError> {
    let start = Instant::now();
    loop {
        let locked = match lock {
            Lock::Exclusive => file.try_lock(),
            Lock::Shared => file.try_lock_shared(),
        };
        match locked {
            Ok(()) => return Ok(()),
            Err(TryLockError::WouldBlock) if start.elapsed() < WAIT => thread::sleep(PAUSE),
            Err(TryLockError::WouldBlock) => return Err(LockError::InUse),
            Err(TryLockError::Error(e)) => return Err(LockError::Io(e)),
        }
    }
}

/// The message for `path`, which could not be locked: the file, why, and
/// the lock wanted.
pub fn message(path: &Path, lock: Lock, e: &LockError) -> String {
    format!("{}: {e} ({} wanted)", path.display(), lock.describe())
}

/// Opens `path` with `options`, or fails, for [`LockError::InUse`] after
/// tries for `wait`: on Windows another handle does not share the file for
/// what `options` ask, or `options` do not share it for what another
/// handle has (ERROR_SHARING_VIOLATION). Elsewhere no open fails so.
pub fn open_within(options: &OpenOptions, path: &Path, wait: Duration) -> Result<File, LockError> {
    const ERROR_SHARING_VIOLATION: i32 = 32;
    let start = Instant::now();
    loop {
        match options.open(path) {
            Err(e) if cfg!(windows) && e.raw_os_error() == Some(ERROR_SHARING_VIOLATION) => {
                if start.elapsed() >= wait {
                    return Err(LockError::InUse);
                }
                thread::sleep(PAUSE);
            }
            opened => return opened.map_err(LockError::Io),
        }
    }
}

/// Opens the print or punch file `path` to append to it, created if it
/// does not exist, for this holder alone, so that two runs do not write
/// into each other's output: locked exclusively, or, on Windows, where a
/// lock would keep every reader out until the end of the run, shared for
/// reading alone. A file another has is refused after tries for [`WAIT`]
/// on either.
pub fn append(path: &Path) -> Result<File, String> {
    let mut options = OpenOptions::new();
    options.read(true).create(true).append(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        const FILE_SHARE_READ: u32 = 1;
        options.share_mode(FILE_SHARE_READ);
    }
    let file = match open_within(&options, path, WAIT) {
        Ok(file) => file,
        Err(LockError::Io(e)) => return Err(format!("{}: {e}", path.display())),
        Err(e) => return Err(message(path, Lock::Exclusive, &e)),
    };
    #[cfg(not(windows))]
    lock(&file, Lock::Exclusive).map_err(|e| message(path, Lock::Exclusive, &e))?;
    Ok(file)
}

/// Opens `path` to read it and to lock it, or to see whether it is in use,
/// where it may be a print or punch file that [`append`] holds:
/// [`LockError::InUse`] for one, after tries for `wait`.
///
/// On Windows the file is opened to write too, though nothing is written:
/// that is what the holder does not share, and as long as this handle is
/// open, `append` opens the file no more, so a lock taken on it never meets
/// the holder's writes, which it would fail. Where that fails, as for a
/// file that this user may only read, or one that a reader shares with no
/// writer, the file is opened to read and is not shared with a writer,
/// which says the same: it fails while anyone, another user's CPC too, has
/// the file open to write. Elsewhere the holder's lock tells, once this
/// file is locked.
pub fn open_to_lock(path: &Path, wait: Duration) -> Result<File, LockError> {
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        const FILE_SHARE_READ_DELETE: u32 = 1 | 4;
        let mut writer = OpenOptions::new();
        writer.read(true).write(true);
        options.share_mode(FILE_SHARE_READ_DELETE);
        let start = Instant::now();
        loop {
            if let Ok(file) = writer.open(path) {
                return Ok(file);
            }
            match open_within(&options, path, Duration::ZERO) {
                Err(LockError::InUse) if start.elapsed() < wait => thread::sleep(PAUSE),
                opened => return opened,
            }
        }
    }
    #[cfg(not(windows))]
    open_within(&options, path, wait)
}

/// Opens `path` to read it under a shared lock for as long as it is read,
/// for a tool that is given a file and may be given a print or punch file
/// that a CPC writes ([`open_to_lock`]).
pub fn open_source(path: &Path) -> Result<File, String> {
    match open_to_lock(path, WAIT).and_then(|file| lock(&file, Lock::Shared).map(|()| file)) {
        Err(LockError::Io(e)) => Err(format!("{}: {e}", path.display())),
        locked => locked.map_err(|e| message(path, Lock::Shared, &e)),
    }
}

/// Opens `path` for a medium and locks it: for reading and writing with an
/// exclusive lock, created if it does not exist and `create`; or, unless
/// `write`, for reading with a shared lock.
pub fn open(path: &Path, write: bool, create: bool) -> Result<File, String> {
    let mut options = OpenOptions::new();
    options
        .read(true)
        .write(write)
        .create(write && create)
        .truncate(false);
    let mode = if write { Lock::Exclusive } else { Lock::Shared };
    let file = match open_within(&options, path, WAIT) {
        Ok(file) => file,
        Err(LockError::Io(e)) => return Err(format!("{}: {e}", path.display())),
        Err(e) => return Err(message(path, mode, &e)),
    };
    self::lock(&file, mode).map_err(|e| message(path, mode, &e))?;
    Ok(file)
}

#[cfg(test)]
mod tests {
    use std::io::Write;

    use super::*;

    fn file(name: &str) -> std::path::PathBuf {
        let p = std::env::temp_dir().join(format!("ferrite-lock-{name}-{}", std::process::id()));
        std::fs::write(&p, b"medium").unwrap();
        p
    }

    #[test]
    fn exclusive_and_shared_locks() {
        let p = file("modes");
        // Two exclusive: the second refused, also in the same process,
        // after the tries of a second.
        let a = open(&p, true, false).unwrap();
        let start = Instant::now();
        let e = open(&p, true, false).unwrap_err();
        assert!(start.elapsed() >= WAIT);
        assert!(
            e.contains("in use by another process (an exclusive lock wanted)"),
            "{e}"
        );
        let e = open(&p, false, false).unwrap_err();
        assert!(
            e.contains("in use by another process (a shared lock wanted)"),
            "{e}"
        );
        // Closed: the lock is gone.
        drop(a);
        let b = open(&p, false, false).unwrap();
        let c = open(&p, false, false).unwrap();
        assert!(matches!(
            lock(&File::open(&p).unwrap(), Lock::Exclusive),
            Err(LockError::InUse)
        ));
        drop((b, c));
        assert!(lock(&File::open(&p).unwrap(), Lock::Exclusive).is_ok());
        let _ = std::fs::remove_file(p);
    }

    /// A lock held for a moment, as a child process holds it between its
    /// fork and its exec, is waited for.
    #[test]
    fn a_lock_held_for_a_moment_is_waited_for() {
        let p = file("moment");
        let a = open(&p, true, false).unwrap();
        let held = thread::spawn(move || {
            thread::sleep(Duration::from_millis(50));
            drop(a);
        });
        let start = Instant::now();
        let b = open(&p, true, false).unwrap();
        assert!(start.elapsed() < WAIT);
        held.join().unwrap();
        drop(b);
        let _ = std::fs::remove_file(p);
    }

    /// An output file that is appended to: read by others meanwhile, on
    /// Windows too; a second writer, and one that would lock it, refused;
    /// free once closed.
    #[test]
    fn an_output_file_is_read_while_it_is_written() {
        let p = file("output");
        let mut a = append(&p).unwrap();
        a.write_all(b"line 1\n").unwrap();
        assert_eq!(std::fs::read(&p).unwrap(), b"mediumline 1\n");
        let start = Instant::now();
        let e = append(&p).unwrap_err();
        assert!(start.elapsed() >= WAIT);
        assert!(
            e.contains("in use by another process (an exclusive lock wanted)"),
            "{e}"
        );
        for mode in [Lock::Exclusive, Lock::Shared] {
            let locked = open_to_lock(&p, Duration::ZERO).and_then(|f| lock(&f, mode));
            assert!(matches!(locked, Err(LockError::InUse)), "{mode:?}");
        }
        // None of them kept the holder from writing.
        a.write_all(b"line 2\n").unwrap();
        drop(a);
        // One that has it locked refuses the next writer, for as long as
        // it has it.
        let reader = open_to_lock(&p, Duration::ZERO).unwrap();
        lock(&reader, Lock::Shared).unwrap();
        assert!(append(&p).unwrap_err().contains("in use"));
        drop(reader);
        append(&p).unwrap().write_all(b"line 3\n").unwrap();
        assert_eq!(
            std::fs::read(&p).unwrap(),
            b"mediumline 1\nline 2\nline 3\n"
        );
        let _ = std::fs::remove_file(p);
    }

    /// The next writer waits for one that looks at the file for a moment,
    /// as the SE's list of its media does.
    #[test]
    fn a_writer_waits_for_a_look_at_its_file() {
        let p = file("look");
        let look = open_to_lock(&p, Duration::ZERO).unwrap();
        lock(&look, Lock::Exclusive).unwrap();
        let held = thread::spawn(move || {
            thread::sleep(Duration::from_millis(50));
            drop(look);
        });
        let start = Instant::now();
        let a = append(&p).unwrap();
        assert!(start.elapsed() < WAIT);
        held.join().unwrap();
        drop(a);
        let _ = std::fs::remove_file(p);
    }

    /// A file that is not to be written can still be locked and read.
    #[test]
    fn a_read_only_file_is_opened_to_be_locked() {
        let p = file("read-only");
        let writable = std::fs::metadata(&p).unwrap().permissions();
        let mut read_only = writable.clone();
        read_only.set_readonly(true);
        std::fs::set_permissions(&p, read_only).unwrap();
        let f = open_to_lock(&p, Duration::ZERO).unwrap();
        lock(&f, Lock::Shared).unwrap();
        drop(f);
        std::fs::set_permissions(&p, writable).unwrap();
        let _ = std::fs::remove_file(p);
    }

    /// Nor does the read-only open miss the holder: here the file is made
    /// read-only once the holder has it, which stands for a file that
    /// another user's CPC writes and this user may only read.
    #[test]
    fn a_holder_is_found_by_one_who_may_only_read() {
        let p = file("other-user");
        let mut a = append(&p).unwrap();
        let writable = std::fs::metadata(&p).unwrap().permissions();
        let mut read_only = writable.clone();
        read_only.set_readonly(true);
        std::fs::set_permissions(&p, read_only).unwrap();
        for mode in [Lock::Exclusive, Lock::Shared] {
            let locked = open_to_lock(&p, Duration::ZERO).and_then(|f| lock(&f, mode));
            assert!(matches!(locked, Err(LockError::InUse)), "{mode:?}");
        }
        a.write_all(b"line 1\n").unwrap();
        drop(a);
        let f = open_to_lock(&p, Duration::ZERO).unwrap();
        lock(&f, Lock::Shared).unwrap();
        drop(f);
        std::fs::set_permissions(&p, writable).unwrap();
        let _ = std::fs::remove_file(p);
    }

    /// A reader that shares the file with no writer, as some programs do,
    /// is no holder: the file is still opened to be locked and read.
    #[cfg(windows)]
    #[test]
    fn a_reader_that_shares_with_no_writer_is_no_holder() {
        use std::os::windows::fs::OpenOptionsExt;
        let p = file("picky");
        let reader = OpenOptions::new()
            .read(true)
            .share_mode(1)
            .open(&p)
            .unwrap();
        let f = open_to_lock(&p, Duration::ZERO).unwrap();
        lock(&f, Lock::Shared).unwrap();
        drop((reader, f));
        let _ = std::fs::remove_file(p);
    }

    #[test]
    fn create_only_for_writing() {
        let p = std::env::temp_dir().join(format!("ferrite-lock-new-{}", std::process::id()));
        let _ = std::fs::remove_file(&p);
        assert!(open(&p, false, true).is_err());
        assert!(open(&p, true, false).is_err());
        assert!(open(&p, true, true).is_ok());
        assert!(p.exists());
        let _ = std::fs::remove_file(p);
    }
}
