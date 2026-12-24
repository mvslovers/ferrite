//! The locks on the files of media (D60), in one test: this
//! binary runs no other test, so no child another test spawns can hold a
//! copy of a file this process has locked between its fork and its exec,
//! which would keep the lock for that moment.
//!
//! - `ferrite dasd`: `init` on an existing file refused; an image locked
//!   exclusively, as by a run, is not checked (exit 12), not repaired,
//!   not copied; a shared lock lets a check go on, not `--repair`; a copy
//!   onto its own source refused.
//! - `ferrite run`: a locked volume or print file stops the power-on
//!   reset (FE0001E); the run holds its volume until it has ended, with
//!   the record written; then the lock is gone.
//! - Tapes: one mounted read-only shared by two holders, a writable one by
//!   one.
//!
//! Unix only: it locks a print file itself, which has no lock on Windows
//! (D228 Q6 (iv)), and ends runs with SIGTERM. On Windows `crates/media/src/lock.rs`'s tests stand
//! for it (an exclusive and a shared lock, refused in the same process
//! too, a lock held for a moment waited for; a print file read meanwhile),
//! and `handles.rs` (a print file refused to a second holder, an image
//! synchronized through the handle that holds its lock); an image in use
//! against `ferrite dasd` and a copy program is D228 Q11's run.

#![cfg(unix)]

mod common;

use std::fs::File;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use common::{cpc, directory, ended, printed, sigterm, start, state};
use ferrite::{HetOptions, tape_image};
use ferrite_media::lock::{Lock, LockError, lock};

/// `ferrite` itself with `args`: its exit code and its output. A process
/// still running after 20 seconds (a run that should have been refused)
/// is killed, with the exit code -1.
fn ferrite(args: &[&str]) -> (i32, String) {
    let mut child = Command::new(env!("CARGO_BIN_EXE_ferrite"))
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let end = Instant::now() + Duration::from_secs(20);
    while child.try_wait().unwrap().is_none() && Instant::now() < end {
        std::thread::sleep(Duration::from_millis(20));
    }
    let _ = child.kill();
    let out = child.wait_with_output().unwrap();
    (
        out.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&out.stdout).to_string() + &String::from_utf8_lossy(&out.stderr),
    )
}

/// `file` opened and locked by this process.
fn held(file: &Path, mode: Lock) -> File {
    let f = File::open(file).unwrap();
    lock(&f, mode).unwrap();
    f
}

fn dasd(dir: &Path) {
    let file = dir.join("vol.cckd");
    let path = file.to_str().unwrap();
    assert_eq!(
        ferrite(&["dasd", "init", path, "3330", "--volser", "LOCKED"]).0,
        0
    );
    // init on an existing file: refused (create_new), the file kept.
    let before = std::fs::read(&file).unwrap();
    let (rc, out) = ferrite(&["dasd", "init", path, "3330"]);
    assert_ne!(rc, 0, "{out}");
    assert_eq!(std::fs::read(&file).unwrap(), before);
    // Held exclusively, as by a ferrite run: check and --repair refused
    // with exit code 12, copy refused.
    let h = held(&file, Lock::Exclusive);
    let (rc, out) = ferrite(&["dasd", "check", path]);
    assert_eq!(rc, 12, "{out}");
    assert!(
        out.contains("not checked: in use by another process (a shared lock wanted)"),
        "{out}"
    );
    let (rc, out) = ferrite(&["dasd", "check", path, "--repair"]);
    assert_eq!(rc, 12, "{out}");
    let copy = dir.join("copy.cckd");
    let (rc, out) = ferrite(&["dasd", "copy", path, copy.to_str().unwrap()]);
    assert_ne!(rc, 0, "{out}");
    assert!(
        out.contains("in use by another process (a shared lock wanted)"),
        "{out}"
    );
    assert!(!copy.exists());
    drop(h);
    // Held shared, as by another check: a check goes on, --repair not.
    let h = held(&file, Lock::Shared);
    assert_eq!(ferrite(&["dasd", "check", path]).0, 0);
    let (rc, out) = ferrite(&["dasd", "check", path, "--repair"]);
    assert_eq!(rc, 12, "{out}");
    assert!(out.contains("(an exclusive lock wanted)"), "{out}");
    drop(h);
    // A copy onto its own source: refused, the source kept.
    let (rc, out) = ferrite(&["dasd", "copy", path, path]);
    assert_ne!(rc, 0, "{out}");
    assert_eq!(std::fs::read(&file).unwrap(), before);
    assert_eq!(ferrite(&["dasd", "check", path]).0, 0);
}

fn run(dir: &Path) {
    cpc(dir);
    let vol = dir.join("vol.cckd");
    // The volume locked: the power-on reset fails, nothing runs.
    let h = held(&vol, Lock::Shared);
    let (rc, out) = ferrite(&["run", dir.to_str().unwrap(), "--plain"]);
    assert_ne!(rc, 0, "{out}");
    assert!(out.contains("FE0001E"), "{out}");
    assert!(
        out.contains("vol.cckd: in use by another process (an exclusive lock wanted)"),
        "{out}"
    );
    drop(h);
    // The print file locked: the same.
    std::fs::write(dir.join("prt.txt"), "").unwrap();
    let h = held(&dir.join("prt.txt"), Lock::Shared);
    let (rc, out) = ferrite(&["run", dir.to_str().unwrap(), "--plain"]);
    assert_ne!(rc, 0, "{out}");
    assert!(
        out.contains("prt.txt: in use by another process (an exclusive lock wanted)"),
        "{out}"
    );
    drop(h);
    // A second drive on the volume, of this CPC: the power-on reset names
    // the drive that has it (D133, N57), not another process.
    let emio = std::fs::read_to_string(dir.join("emio.toml")).unwrap();
    let iocp = std::fs::read_to_string(dir.join("iocds/A0.iocp")).unwrap();
    std::fs::write(
        dir.join("emio.toml"),
        format!("{emio}[device.\"191\"]\nbackend = \"ckd\"\npath = \"vol.cckd\"\n"),
    )
    .unwrap();
    std::fs::write(
        dir.join("iocds/A0.iocp"),
        iocp.replace("ADDRESS=(190,1)", "ADDRESS=(190,2)"),
    )
    .unwrap();
    let (rc, out) = ferrite(&["run", dir.to_str().unwrap(), "--plain"]);
    assert_ne!(rc, 0, "{out}");
    assert!(
        out.contains("device 191: ")
            && out.contains("vol.cckd is opened by device 190 too, and each of them writes it")
            && !out.contains("another process"),
        "{out}"
    );
    std::fs::write(dir.join("emio.toml"), emio).unwrap();
    std::fs::write(dir.join("iocds/A0.iocp"), iocp).unwrap();
    // A run holds its volume until it has ended, its record written to
    // the file at the end; then the lock is gone.
    let (mut child, received) = start(dir);
    let mut seen = Vec::new();
    printed(dir, &received, &mut seen);
    let f = File::open(&vol).unwrap();
    assert!(matches!(lock(&f, Lock::Shared), Err(LockError::InUse)));
    let (rc, out) = ferrite(&["dasd", "check", vol.to_str().unwrap()]);
    assert_eq!(rc, 12, "{out}");
    sigterm(&child);
    let status = ended(&mut child, &seen);
    seen.extend(received.try_iter());
    assert!(status.success(), "{status:?}: {seen:?}");
    assert_eq!(state(&vol), (true, false), "{seen:?}");
    assert!(lock(&f, Lock::Exclusive).is_ok());
}

fn tapes(dir: &Path) {
    let tape = dir.join("tape.aws");
    std::fs::write(&tape, []).unwrap();
    // Read-only: two holders.
    let a = tape_image(&tape, HetOptions::default(), true).unwrap();
    let b = tape_image(&tape, HetOptions::default(), true).unwrap();
    assert!(tape_image(&tape, HetOptions::default(), false).is_err());
    drop((a, b));
    // Writable: one.
    let a = tape_image(&tape, HetOptions::default(), false).unwrap();
    let e = tape_image(&tape, HetOptions::default(), true)
        .err()
        .unwrap();
    assert!(
        e.contains("in use by another process (a shared lock wanted)"),
        "{e}"
    );
    drop(a);
    assert!(tape_image(&tape, HetOptions::default(), true).is_ok());
}

#[test]
fn locks_of_media() {
    let dir = directory("locks");
    dasd(&dir);
    std::fs::remove_file(dir.join("vol.cckd")).unwrap();
    run(&dir);
    tapes(&dir);
    let _ = std::fs::remove_dir_all(&dir);
}
