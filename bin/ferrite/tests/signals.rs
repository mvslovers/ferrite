//! SIGTERM ends `ferrite run` as `quit` does: a program writes a record
//! to a CCKD volume, prints a line, and loops. When the line is in the
//! print file, the record is in the image file already: the tracks a
//! channel program changed are written to the file before the program's
//! ending is presented.
//! SIGTERM comes; after the run the image file is closed (its option
//! "opened" off). A run that is killed leaves the record in the file as
//! well, and the image open; `ferrite dasd check --repair` closes it.
//!
//! D183: SIGHUP and SIGQUIT end the run as SIGTERM does,
//! the image closed so that `ferrite dasd check` finds it clean without
//! `--repair`; Ctrl-C (SIGINT) does not end a system that is up, but ends
//! a run that is not loaded; `quit` from a pipe ends at once, as does
//! `quit force`.
//!
//! Unix only (D228 Q10): most tests here send signals, which
//! Windows does not have, and the tests of `fsync`, of a kill and of `quit
//! force` share their helpers. On Windows, Ctrl-C and Ctrl-Break are
//! D183's Ctrl-C, and closing the console window, logging off and shutting
//! down end the run at once (D228 Q3 (a)), all through ctrlc's handler;
//! they need a console, so D228 Q11's run on a Windows host checks them.
//! For the synchronization `handles.rs` stands there: it runs on every
//! host and closes images through what synchronizes them, with `fsync =
//! always` too.

#![cfg(unix)]

mod common;

use std::io::Write;
use std::time::{Duration, Instant};

use common::{
    cpc, cpc_with, directory, ended, printed, signal, sigterm, start, start_env, start_with, state,
    threads, threads_with,
};
use ferrite_media::ckd::{CkdImage, Track};

#[test]
fn sigterm_ends_the_run_as_quit_does() {
    let dir = directory("sigterm");
    cpc(&dir);
    let vol = dir.join("vol.cckd");
    assert_eq!(state(&vol), (false, false));
    let (mut child, received) = start(&dir);
    let mut seen = Vec::new();
    printed(&dir, &received, &mut seen);
    // The record is in the file, the image open.
    assert_eq!(state(&vol), (true, true), "{seen:?}");
    sigterm(&child);
    let status = ended(&mut child, &seen);
    seen.extend(received.iter());
    assert!(status.success(), "{status:?}: {seen:?}");
    assert!(seen.iter().any(|l| l.contains("FE0220I")), "{seen:?}");
    // The record in the file, the image closed.
    assert_eq!(state(&vol), (true, false), "{seen:?}");
    let _ = std::fs::remove_dir_all(&dir);
}

/// What `fsync` in `emio.toml` says is what the image is told.
#[test]
fn the_setting_of_fsync() {
    use ferrite_media::ckd::Fsync;
    use ferrite_se::config::Fsync as Setting;
    assert_eq!(ferrite::fsync_of(Setting::Never), Fsync::Never);
    assert_eq!(ferrite::fsync_of(Setting::Always), Fsync::Always);
    assert_eq!(
        ferrite::fsync_of(Setting::Seconds(90)),
        Fsync::Within(std::time::Duration::from_secs(90))
    );
    // The message of a synchronization that failed names the device.
    let m = ferrite::unsynced(0x190, "no space").to_string();
    assert!(
        m.starts_with("FE0508E 190: ") && m.contains("no space"),
        "{m}"
    );
}

/// The image of a drive that cannot be synchronized before its first write
/// is written, and the operator is told at once, naming the drive: of a CKD
/// image, and of a CFBA one.
#[test]
fn an_image_that_cannot_be_synchronized_is_told() {
    use ferrite_media::ckd::{Compression, Format, Fsync, Header, SyncFile};
    use ferrite_media::fba::{self, FbaImage};
    use std::io::Cursor;
    let (reports, told) = std::sync::mpsc::channel();
    let sync: SyncFile = std::sync::Arc::new(|| Err(std::io::Error::other("no sync")));
    let told = || {
        let Ok(ferrite_cpc::Input::Unsynced { device, failure }) = told.try_recv() else {
            panic!("not told");
        };
        assert!(told.try_recv().is_err(), "once");
        ferrite::unsynced(device, &failure).to_string()
    };

    let header = Header {
        heads: 30,
        track_size: 19456,
        device_type: 0x50,
        serial: *b"000000000001",
    };
    let (new, zlib) = (Cursor::new(Vec::new()), Compression::Zlib);
    let mut ckd = CkdImage::create_compressed(new, header, 1, Format::Compressed, zlib).unwrap();
    // Closed, as a run finds it: a new one is "opened" from the first.
    ckd.flush().unwrap();
    ferrite::synchronize_ckd(&mut ckd, Fsync::Never, sync.clone(), 0x190, &reports);
    let track = Track::empty(0, 1).to_bytes(19456).unwrap();
    ckd.write_track(0, 1, &track).unwrap();
    let mut other = Track::parse(&track).unwrap();
    other.records[0].data[0] ^= 1;
    ckd.write_track(0, 1, &other.to_bytes(19456).unwrap())
        .unwrap();
    ckd.write_through().unwrap();
    let m = told();
    assert!(
        m.starts_with("FE0508E 190: ") && m.contains("no sync"),
        "{m}"
    );

    let header = fba::Header {
        blocks: 1000,
        device_type: 0x70,
        serial: *b"000000000001",
    };
    let new = Cursor::new(Vec::new());
    let mut cfba = FbaImage::create_compressed(new, header, zlib).unwrap();
    cfba.close().unwrap();
    ferrite::synchronize_fba(&mut cfba, sync, 0x2A0, &reports);
    cfba.write(7, &[0xF1; 512]).unwrap();
    let m = told();
    assert!(
        m.starts_with("FE0508E 2A0: ") && m.contains("no sync"),
        "{m}"
    );
}

/// The image of a volume with `fsync` is synchronized with the host's
/// disk as the setting says (D82): the run works as without, and a volume
/// that is synchronized while in use has a writer for it, compressed or
/// not: at an interval the writer synchronizes, and with `"always"` it
/// makes the commits of the volume's programs (D83).
#[test]
fn a_run_synchronizes_its_images() {
    for (n, (fsync, format)) in [
        ("\"always\"", "cckd"),
        ("\"always\"", "ckd"),
        ("1", "ckd"),
        ("\"never\"", "ckd"),
    ]
    .into_iter()
    .enumerate()
    {
        let dir = directory(&format!("fsync{n}"));
        cpc_with(&dir, &format!("fsync = {fsync}\n"), format);
        let vol = dir.join("vol.cckd");
        let record = || {
            let mut image = CkdImage::open(std::fs::File::open(&vol).unwrap()).unwrap();
            Track::parse(&image.read_track(0, 1).unwrap())
                .unwrap()
                .records
                .len()
                == 2
        };
        assert!(!record(), "{fsync} {format}");
        let (mut child, received) = start(&dir);
        let mut seen = Vec::new();
        printed(&dir, &received, &mut seen);
        // The record is in the file when its program's ending is made:
        // at once, or with `"always"` when the storage control's writer
        // has written and synchronized (D83), which the program, a loop
        // after its second SIO, does not wait for.
        let limit = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while !record() && std::time::Instant::now() < limit {
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        let written = record();
        // A compressed image has a writer, which packs; an uncompressed
        // one only if it is synchronized while in use. Where a writer is
        // to be there, it is looked for until its thread has its name.
        let writer = format == "cckd" || fsync != "\"never\"";
        let names = if writer {
            threads_with(&child, "writer0")
        } else {
            threads(&child)
        };
        sigterm(&child);
        let status = ended(&mut child, &seen);
        seen.extend(received.iter());
        assert!(written, "{fsync} {format}: {seen:?}");
        assert!(status.success(), "{fsync} {format}: {status:?}: {seen:?}");
        assert!(record(), "{fsync} {format}");
        if let Some(names) = names {
            assert_eq!(
                names.iter().any(|n| n == "writer0"),
                writer,
                "{fsync} {format}: {names:?}"
            );
        }
        let check = std::process::Command::new(env!("CARGO_BIN_EXE_ferrite"))
            .args(["dasd", "check", vol.to_str().unwrap()])
            .output()
            .unwrap();
        assert_eq!(check.status.code(), Some(0), "{fsync} {format}: {check:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }
}

/// A run that is killed loses nothing its program was told is written:
/// the record is in the image file, which stays open (its option
/// "opened" on) and is read as it is.
#[test]
fn a_killed_run_leaves_what_was_written() {
    let dir = directory("sigkill");
    cpc(&dir);
    let vol = dir.join("vol.cckd");
    assert_eq!(state(&vol), (false, false));
    let (mut child, received) = start(&dir);
    let mut seen = Vec::new();
    printed(&dir, &received, &mut seen);
    // The run's threads, by name, where the host tells them, once the
    // writer's thread has its name.
    let threads = threads_with(&child, "writer0");
    child.kill().unwrap();
    let status = child.wait().unwrap();
    assert!(!status.success(), "{status:?}");
    // The volume's storage control has its writer, which packs what the
    // program's end left in the file unpacked.
    if let Some(threads) = threads {
        assert!(threads.iter().any(|n| n == "writer0"), "{threads:?}");
    }
    assert_eq!(state(&vol), (true, true), "{seen:?}");
    // The next run notes the track the program wrote, to pack it: seen
    // on a copy, which that leaves packed and closed.
    {
        let copy = dir.join("copy.cckd");
        std::fs::copy(&vol, &copy).unwrap();
        let file = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(&copy)
            .unwrap();
        let image = ferrite::open_image(file, &copy).unwrap();
        assert!(image.oldest_change().is_some());
        drop(image);
        let mut closed = CkdImage::open(std::fs::File::open(&copy).unwrap()).unwrap();
        assert!(!closed.not_closed());
        assert_eq!(closed.pack_unpacked().unwrap(), 0);
        // A closed image is not looked through, whatever it holds: a
        // track of noise, which packing does not make shorter, stays
        // stored as it is.
        let rw = || {
            std::fs::OpenOptions::new()
                .read(true)
                .write(true)
                .open(&copy)
                .unwrap()
        };
        let mut image = CkdImage::open(rw()).unwrap();
        let mut noise = Track::parse(&image.read_track(0, 2).unwrap()).unwrap();
        let mut x = 99u32;
        noise.records.push(ferrite_media::ckd::Record {
            overflow: false,
            cylinder: 0,
            head: 2,
            record: 1,
            key: Vec::new(),
            data: (0..2000)
                .map(|_| {
                    x = x.wrapping_mul(1_103_515_245).wrapping_add(12345);
                    (x >> 16) as u8
                })
                .collect(),
        });
        let size = image.header().track_size as usize;
        image
            .write_track(0, 2, &noise.to_bytes(size).unwrap())
            .unwrap();
        image.flush().unwrap();
        drop(image);
        let image = ferrite::open_image(rw(), &copy).unwrap();
        assert!(!image.not_closed());
        assert_eq!(image.oldest_change(), None);
    }
    // The check tells that the image was not closed, and its repair
    // closes it and packs the track, the record still there.
    let check = |args: &[&str]| {
        let out = std::process::Command::new(env!("CARGO_BIN_EXE_ferrite"))
            .args(["dasd", "check", vol.to_str().unwrap()])
            .args(args)
            .output()
            .unwrap();
        (
            out.status.code(),
            String::from_utf8_lossy(&out.stdout).to_string(),
        )
    };
    assert_eq!(check(&[]).0, Some(4));
    let (code, out) = check(&["--repair"]);
    assert_eq!(code, Some(0), "{out}");
    assert!(
        out.contains("tracks left unpacked and now packed: 1"),
        "{out}"
    );
    assert_eq!(check(&[]).0, Some(0));
    assert_eq!(state(&vol), (true, false));
    let mut repaired = CkdImage::open(std::fs::File::open(&vol).unwrap()).unwrap();
    assert_eq!(repaired.pack_unpacked().unwrap(), 0);
    let _ = std::fs::remove_dir_all(&dir);
}

/// `ferrite dasd check` of an image, without `--repair`: its exit code.
fn check(vol: &std::path::Path) -> Option<i32> {
    std::process::Command::new(env!("CARGO_BIN_EXE_ferrite"))
        .args(["dasd", "check", vol.to_str().unwrap()])
        .output()
        .unwrap()
        .status
        .code()
}

/// Waits for a line of the run that contains `text`.
fn line_with(
    received: &std::sync::mpsc::Receiver<String>,
    seen: &mut Vec<String>,
    text: &str,
) -> String {
    let end = Instant::now() + Duration::from_secs(30);
    loop {
        if let Some(l) = seen.iter().find(|l| l.contains(text)) {
            return l.clone();
        }
        assert!(Instant::now() < end, "no {text}: {seen:?}");
        seen.extend(received.recv_timeout(Duration::from_millis(50)).ok());
    }
}

/// SIGHUP and SIGQUIT end the run as SIGTERM does: the media written and
/// closed, the image clean for `ferrite dasd check` without `--repair`
/// (D183 Q3, Q4).
#[test]
fn sighup_and_sigquit_end_as_sigterm() {
    for (name, shown) in [("HUP", "SIGHUP"), ("QUIT", "SIGQUIT")] {
        let dir = directory(&format!("sig{name}"));
        cpc(&dir);
        let vol = dir.join("vol.cckd");
        let (mut child, received) = start(&dir);
        let mut seen = Vec::new();
        printed(&dir, &received, &mut seen);
        // The record is in the file, the image open.
        assert_eq!(state(&vol), (true, true), "{name}: {seen:?}");
        signal(&child, name);
        let status = ended(&mut child, &seen);
        seen.extend(received.iter());
        assert!(status.success(), "{name}: {status:?}: {seen:?}");
        assert!(
            seen.iter()
                .any(|l| l.starts_with(&format!("FE0223I {shown}: the run ends"))),
            "{name}: {seen:?}"
        );
        assert!(seen.iter().any(|l| l.contains("FE0220I")), "{seen:?}");
        assert_eq!(state(&vol), (true, false), "{name}: {seen:?}");
        assert_eq!(check(&vol), Some(0), "{name}");
    }
}

/// Ctrl-C does not end a system that is up: the run goes on and says how
/// to end it, however often it comes (D183 Q1). Then `quit` from a pipe
/// ends it at once, without a question (Q2), the media closed.
#[test]
fn sigint_does_not_end_a_system_that_is_up() {
    sigint_up("sigint-up", None);
}

/// Ctrl-C while the loop of the commands lags behind the CPUs after the
/// load, as on a busy host: the loop decides it after what
/// the CPU reported before it came, so that it does not end a system
/// that is up; a second Ctrl-C soon after goes to the loop as well (D192).
#[test]
fn sigint_does_not_end_a_system_that_is_up_while_the_commands_lag() {
    sigint_up("sigint-up-lag", Some("1500"));
}

/// Two Ctrl-Cs to a system that is up, with the loop of the commands
/// held for `pause` milliseconds after the load: both warn, the run goes
/// on, and `quit` from the pipe ends it.
fn sigint_up(name: &str, pause: Option<&str>) {
    let dir = directory(name);
    cpc(&dir);
    let vol = dir.join("vol.cckd");
    let vars: Vec<_> = pause
        .map(|ms| ("FERRITE_TEST_LOOP_PAUSE", ms))
        .into_iter()
        .collect();
    let (mut child, received) = start_env(&dir, &[], &vars);
    let mut seen = Vec::new();
    printed(&dir, &received, &mut seen);
    for _ in 0..2 {
        signal(&child, "INT");
        thread_sleep(300);
    }
    let warning = line_with(&received, &mut seen, "FE0222W");
    assert!(warning.contains("quit force"), "{warning}");
    thread_sleep(300);
    seen.extend(received.try_iter());
    assert!(child.try_wait().unwrap().is_none(), "{seen:?}");
    assert_eq!(
        seen.iter().filter(|l| l.contains("FE0222W")).count(),
        2,
        "{seen:?}"
    );
    let mut stdin = child.stdin.take().unwrap();
    writeln!(stdin, "quit").unwrap();
    let status = ended(&mut child, &seen);
    seen.extend(received.iter());
    assert!(status.success(), "{status:?}: {seen:?}");
    assert!(!seen.iter().any(|l| l.contains("FE0221W")), "{seen:?}");
    assert_eq!(state(&vol), (true, false), "{seen:?}");
    assert_eq!(check(&vol), Some(0));
}

/// A Ctrl-C while the loop of the commands has not taken one for 2 s
/// ends the run as SIGTERM does, the images written and closed (D192):
/// the loop, held for 6 s after the load, does not answer.
#[test]
fn sigint_ends_a_run_whose_commands_do_not_answer() {
    let dir = directory("sigint-unanswered");
    cpc(&dir);
    let vol = dir.join("vol.cckd");
    let (mut child, received) = start_env(&dir, &[], &[("FERRITE_TEST_LOOP_PAUSE", "6000")]);
    let mut seen = Vec::new();
    printed(&dir, &received, &mut seen);
    signal(&child, "INT");
    thread_sleep(2_300);
    signal(&child, "INT");
    let ending = line_with(&received, &mut seen, "FE0223I");
    assert!(
        ending.contains("Ctrl-C again: the commands do not answer"),
        "{seen:?}"
    );
    let status = ended(&mut child, &seen);
    seen.extend(received.iter());
    assert!(status.success(), "{status:?}: {seen:?}");
    assert!(!seen.iter().any(|l| l.contains("FE0222W")), "{seen:?}");
    assert_eq!(
        seen.iter().filter(|l| l.contains("FE0223I")).count(),
        1,
        "{seen:?}"
    );
    assert_eq!(state(&vol), (true, false), "{seen:?}");
    assert_eq!(check(&vol), Some(0));
    let _ = std::fs::remove_dir_all(&dir);
}

/// `quit force` ends a run whose system is up at once.
#[test]
fn quit_force_ends_at_once() {
    let dir = directory("quit-force");
    cpc(&dir);
    let vol = dir.join("vol.cckd");
    let (mut child, received) = start(&dir);
    let mut seen = Vec::new();
    printed(&dir, &received, &mut seen);
    let mut stdin = child.stdin.take().unwrap();
    writeln!(stdin, "quit force").unwrap();
    let status = ended(&mut child, &seen);
    seen.extend(received.iter());
    assert!(status.success(), "{status:?}: {seen:?}");
    assert_eq!(state(&vol), (true, false), "{seen:?}");
}

/// Ctrl-C ends a run that is not loaded: no system is up (D183 Q1).
#[test]
fn sigint_ends_a_run_not_loaded() {
    let dir = directory("sigint-not-loaded");
    cpc(&dir);
    let (mut child, received) = start_with(&dir, &["--no-load"]);
    let mut seen = Vec::new();
    line_with(&received, &mut seen, "FE0204I");
    signal(&child, "INT");
    let status = ended(&mut child, &seen);
    seen.extend(received.iter());
    assert!(status.success(), "{status:?}: {seen:?}");
    assert!(
        seen.iter()
            .any(|l| l.starts_with("FE0223I Ctrl-C: the run ends")),
        "{seen:?}"
    );
    assert!(!seen.iter().any(|l| l.contains("FE0222W")), "{seen:?}");
}

fn thread_sleep(ms: u64) {
    std::thread::sleep(Duration::from_millis(ms));
}
