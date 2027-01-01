//! The CPC process, `ferrite cpc` (D229 step 2): started as its service
//! element starts it, waited for by its port's file,
//! and ended by a power-off, after which both files are gone (B4), or by
//! a kill and a wait, after which they stay until the next start replaces
//! them and the compressed image keeps its option "opened" until the next
//! clean end (B5), or by a signal, which powers the CPC off as its service
//! element does (D183). Each test has a CPC directory of its own (B2). The
//! orders themselves are the suite's, through the process too
//! (control.rs).
//!
//! Unix only (D228 Q10): the token file's mode 0600, as
//! Windows has no mode bits; there the file lies in the user's profile,
//! `%LOCALAPPDATA%\Ferrite\tokens`, whose ACL keeps it private (D229 Q7).
//! And the two tests of signals, as Windows has none: a CPC process that
//! its SE starts runs there detached, without a console (D228 Q2), so its
//! SE's power-off alone ends it, which the power-off's test checks on
//! every host; one started from a console takes Ctrl-C and Ctrl-Break
//! through ctrlc's handler (D228 Q3 (a)), which D228 Q11's run on a
//! Windows host checks.

mod common;

use std::process::Command;
use std::sync::mpsc::Receiver;
use std::time::Duration;

use common::{directory, state};
use ferrite_control::files::Files;
use ferrite_control::{Cpc, Event, LoadFrom, Order, OrderKind, Remote, Reply, ReplyKind, VERSION};

/// The lines said so far.
fn said(received: &Receiver<String>) -> Vec<String> {
    received.try_iter().collect()
}

/// Opens the CPC as its service element does: `Hello`, then the program
/// loaded by list-directed IPL; waits until it has printed.
fn open_and_load(
    dir: &std::path::Path,
    port: u16,
    token: &str,
    seen: &mut Vec<String>,
    received: &Receiver<String>,
) -> (Remote, Receiver<Event>) {
    let (remote, events) = Remote::connect(port, token).unwrap();
    let hello = remote
        .order(Order::new(1, OrderKind::Hello { version: VERSION }))
        .unwrap();
    assert!(matches!(hello.kind, ReplyKind::Hello { .. }), "{hello:?}");
    remote
        .order(Order::new(
            2,
            OrderKind::Load {
                from: LoadFrom::List("prog.txt".into()),
                clear: false,
                stop: false,
            },
        ))
        .unwrap();
    common::printed(dir, received, seen);
    (remote, events)
}

/// The power-off's reply.
fn power_off(remote: &Remote) -> Reply {
    remote.order(Order::new(9, OrderKind::PowerOff)).unwrap()
}

/// The files, the build named first, and the end by a power-off: the
/// token's file private to the user, both files gone once the reply is
/// there, the media closed, and the process ending with success.
#[test]
fn a_power_off_ends_the_process_and_removes_its_files() {
    let d = directory("cpc-power-off");
    common::cpc(&d);
    let vol = d.join("vol.cckd");
    let (mut child, received) = common::start_cpc(&d, &[]);
    let (port, token) = common::serving(&d, &mut child, &received);
    let files = Files::of(&d).unwrap();
    assert_eq!(token.len(), 64);
    assert!(token.bytes().all(|b| b.is_ascii_hexdigit()), "{token}");
    // Windows has no mode: the profile's ACL guards the token there.
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(&files.token)
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o600, "{mode:o}");
    }
    let mut seen = Vec::new();
    let (remote, events) = open_and_load(&d, port, &token, &mut seen, &received);
    if !cfg!(windows) {
        assert_eq!(state(&vol), (true, true));
    }
    let reply = power_off(&remote);
    assert!(
        matches!(reply.kind, ReplyKind::PoweredOff { failed: false, .. }),
        "{reply:?}"
    );
    // Removed before the reply went out (D229 Q10, B4).
    assert!(!files.port.exists() && !files.token.exists());
    let status = common::ended(&mut child, &seen);
    seen.extend(received.iter());
    assert!(status.success(), "{status:?}: {seen:?}");
    assert!(
        common::first(&seen).starts_with("FE0004I ferrite "),
        "the build first: {seen:?}"
    );
    for m in ["FE0714I CPC SIGTERM powered on", "FE0220I", "FE0715I"] {
        assert!(seen.iter().any(|l| l.starts_with(m)), "{m}: {seen:?}");
    }
    // The token is in the user's profile on Windows.
    let token = if cfg!(windows) {
        files.token.display().to_string()
    } else {
        "run/cpc.token".to_string()
    };
    let places = common::slashes(&format!("(run/cpc.port), the token in {token}"));
    assert!(
        seen.iter().any(|l| common::slashes(l).contains(&places)),
        "{places}: {seen:?}"
    );
    // The CPC's messages went to the service element too.
    assert!(
        events
            .try_iter()
            .any(|e| matches!(&e, Event::Message(m) if m.number == 201)),
        "FE0201I as an event"
    );
    assert_eq!(state(&vol), (true, false), "{seen:?}");
}

/// A medium that cannot take its changes (FE0505E): the power-off says
/// so, and its reply has `failed`.
/// The process runs with the host's limit of a file's size at 1 KiB,
/// `ulimit -f 2` in POSIX's blocks of 512 bytes (macOS' `sh` counts in
/// 1024, so 1 there), and SIGXFSZ ignored, as it stays through `exec`: a
/// write at or beyond 1 KiB then fails with EFBIG instead of ending the
/// process. A new 3350 compressed image has
/// 1288 bytes; its device headers, with the option "opened" in byte 515,
/// lie below the limit, and its level-1 table and every track it adds
/// above it, while the port's and the token's files and the print file
/// are smaller (the IOCDS's report is not, so it is built beforehand).
/// So the program's Write CKD of R1 cannot reach the image: the write
/// after its channel program fails (FE0505E, the changes kept in
/// storage), the power-off's fails again and loses them, and the close's
/// too, which then writes the image's header all the same: the image is
/// closed, its option "opened" off, without R1 and as large as before,
/// and the process ends with failure. Each failure is EFBIG's, "File too
/// large", so that no other cause passes. Unix only (D228 Q10): Windows
/// has no limit of a file's size that a test can set for a process.
#[cfg(unix)]
#[test]
fn a_power_off_with_a_medium_that_cannot_take_its_changes() {
    let d = directory("cpc-medium-fails");
    common::cpc(&d);
    let vol = d.join("vol.cckd");
    let size = std::fs::metadata(&vol).unwrap().len();
    assert!(size > 1024, "the image within the limit: {size}");
    // The IOCDS and its report beforehand, as the report is larger.
    let built = Command::new(env!("CARGO_BIN_EXE_ferrite"))
        .args(["iocp", "build", d.to_str().unwrap()])
        .output()
        .unwrap();
    assert!(built.status.success(), "{built:?}");
    let blocks = if cfg!(target_os = "macos") { "1" } else { "2" };
    let mut sh = Command::new("sh");
    sh.args([
        "-c",
        "ulimit -f \"$2\" && trap '' XFSZ && exec \"$0\" cpc \"$1\"",
        env!("CARGO_BIN_EXE_ferrite"),
        d.to_str().unwrap(),
        blocks,
    ]);
    let (mut child, received) = common::spawn_cpc(sh);
    let (port, token) = common::serving(&d, &mut child, &received);
    let files = Files::of(&d).unwrap();
    let mut seen = Vec::new();
    let (remote, events) = open_and_load(&d, port, &token, &mut seen, &received);
    // The image is open: its option "opened" was written below the limit.
    assert_eq!(state(&vol), (false, true), "{seen:?}");
    let failed = |l: &str| {
        l.starts_with("FE0505E 190: writing to its medium failed: ")
            && l.contains("File too large")
            && l.ends_with("the changes stay in storage, its commands end with equipment check until a write works")
    };
    let end = std::time::Instant::now() + Duration::from_secs(30);
    while !seen.iter().any(|l| failed(l)) {
        seen.extend(received.try_iter());
        assert!(std::time::Instant::now() < end, "no FE0505E: {seen:?}");
        std::thread::sleep(Duration::from_millis(5));
    }
    // The event comes on its own connection, maybe after the line.
    while !events
        .try_iter()
        .any(|e| matches!(&e, Event::Message(m) if m.number == 505))
    {
        assert!(std::time::Instant::now() < end, "no FE0505E as an event");
        std::thread::sleep(Duration::from_millis(5));
    }
    let reply = power_off(&remote);
    let ReplyKind::PoweredOff { messages, failed } = &reply.kind else {
        panic!("{reply:?}");
    };
    assert!(*failed, "{reply:?}");
    assert!(
        messages.iter().any(|m| m.number == 505
            && m.text
                .starts_with("190: writing to its medium failed at the end: ")
            && m.text.contains("File too large")
            && m.text.ends_with("; changes are lost")),
        "{messages:?}"
    );
    assert!(!files.port.exists() && !files.token.exists());
    let status = common::ended(&mut child, &seen);
    seen.extend(received.iter());
    assert!(!status.success(), "{status:?}: {seen:?}");
    // The close writes the tracks first, which fails as well, and then
    // the header, below the limit (`CkdImage::flush`).
    assert!(
        messages.iter().any(|m| m.number == 505
            && m.text
                .starts_with("190: closing its medium failed at the end: ")
            && m.text.contains("File too large")),
        "{messages:?}"
    );
    assert_eq!(state(&vol), (false, false), "{seen:?}");
    assert_eq!(
        std::fs::metadata(&vol).unwrap().len(),
        size,
        "nothing added"
    );
}

/// A kill and a wait (B4, B5): the files stay, the image keeps its option
/// "opened"; the next start replaces both files, so that the old token
/// opens nothing, and its clean end closes the image.
#[test]
fn a_killed_cpc_leaves_its_files_and_the_next_start_replaces_them() {
    let d = directory("cpc-killed");
    common::cpc(&d);
    let vol = d.join("vol.cckd");
    let files = Files::of(&d).unwrap();
    let (mut child, received) = common::start_cpc(&d, &[]);
    let (port, old) = common::serving(&d, &mut child, &received);
    let mut seen = Vec::new();
    let (remote, _events) = open_and_load(&d, port, &old, &mut seen, &received);
    child.kill().unwrap();
    child.wait().unwrap();
    drop(remote);
    assert!(files.port.exists() && files.token.exists());
    assert_eq!(state(&vol), (true, true));

    let (mut child, received) = common::start_cpc(&d, &[]);
    // The old files may still be read until the new start has removed
    // them: a starter that found no CPC answering removes them first.
    let (port, token) = loop {
        let (port, token) = common::serving(&d, &mut child, &received);
        if token != old {
            break (port, token);
        }
        std::thread::sleep(Duration::from_millis(5));
    };
    let refused = Remote::connect(port, &old).map(|_| ()).unwrap_err();
    assert_eq!(refused.number, 713, "{refused}");
    let (remote, _events) = Remote::connect(port, &token).unwrap();
    let reply = power_off(&remote);
    assert!(
        matches!(reply.kind, ReplyKind::PoweredOff { failed: false, .. }),
        "{reply:?}"
    );
    let status = common::ended(&mut child, &seen);
    seen.extend(received.iter());
    assert!(status.success(), "{status:?}: {seen:?}");
    assert_eq!(state(&vol), (true, false), "{seen:?}");
}

/// A power-on reset that fails ends the process with failure, after the
/// build's line and the error, and writes no files.
#[test]
fn a_power_on_reset_that_fails_writes_no_files() {
    let d = directory("cpc-no-reset");
    common::cpc(&d);
    let (mut child, received) = common::start_cpc(&d, &["--reset", "nosuch"]);
    let mut seen = said(&received);
    let status = common::ended(&mut child, &seen);
    seen.extend(received.iter());
    assert!(!status.success(), "{seen:?}");
    assert!(common::first(&seen).starts_with("FE0004I "), "{seen:?}");
    assert!(seen.iter().any(|l| l.contains("nosuch")), "{seen:?}");
    let files = Files::of(&d).unwrap();
    assert!(!files.port.exists() && !files.token.exists());
}

/// A base outside the CPC directory that is not there, as in a copy made
/// without the media library, fails the power-on reset: the error names
/// the device, the base and the two ways on, and no print file is made.
/// A volume in the CPC directory that is not there is named alone.
#[test]
fn a_base_of_the_media_library_that_is_not_there() {
    let d = directory("cpc-no-base");
    let home = d.join("cpcs/ONE");
    for part in ["iocds", "profiles/load"] {
        std::fs::create_dir_all(home.join(part)).unwrap();
    }
    common::cpc(&home);
    let emio = std::fs::read_to_string(home.join("emio.toml")).unwrap();
    let end = |path: &str| {
        std::fs::write(
            home.join("emio.toml"),
            emio.replace(
                "path = \"vol.cckd\"",
                &format!("path = \"{path}\"\nreadonly = true\nshadow = \"vol_*.cckd\""),
            ),
        )
        .unwrap();
        let (mut child, received) = common::start(&home);
        let mut seen = said(&received);
        let status = common::ended(&mut child, &seen);
        seen.extend(received.iter());
        assert!(!status.success(), "{seen:?}");
        let error = seen
            .into_iter()
            .find(|l| l.starts_with("FE0001E "))
            .unwrap();
        assert!(!home.join("prt.txt").exists(), "{error}");
        error
    };
    let e = end("../../media/test-1/vol.cckd");
    let base = ferrite_se::config::plain(&std::fs::canonicalize(&d).unwrap())
        .join("media/test-1/vol.cckd");
    for part in [
        "device 190: ",
        &base.display().to_string(),
        "bring the library to that place",
        "ferrite cpc new --standalone",
    ] {
        assert!(
            common::slashes(&e).contains(&common::slashes(part)),
            "{part}: {e}"
        );
    }
    let e = end("images/TEST/bases/vol.cckd");
    assert!(e.contains("device 190: "), "{e}");
    assert!(!e.contains("media library"), "{e}");
}

/// The empty directories of a CPC that has not run yet, which Git and
/// some archives do not keep, are made again by the power-on reset; one
/// above another is not, as that is a path written wrong (D247 step 7).
#[test]
fn a_directory_for_print_or_shadow_files_that_is_not_there() {
    let d = directory("cpc-no-directory");
    common::cpc(&d);
    let emio = std::fs::read_to_string(d.join("emio.toml")).unwrap();
    let with = |print: &str| {
        let text = emio.replace("prt.txt", print).replace(
            "path = \"vol.cckd\"",
            "path = \"vol.cckd\"\nreadonly = true\nshadow = \"dasd/vol_*.cckd\"",
        );
        std::fs::write(d.join("emio.toml"), text).unwrap();
    };
    with("printers/new/prt.txt");
    let (mut child, received) = common::start_cpc(&d, &[]);
    let mut seen = said(&received);
    let status = common::ended(&mut child, &seen);
    seen.extend(received.iter());
    assert!(!status.success(), "{seen:?}");
    assert!(!d.join("printers").exists(), "{seen:?}");
    with("printers/prt.txt");
    let (mut child, received) = common::start_cpc(&d, &[]);
    let (port, token) = common::serving(&d, &mut child, &received);
    let (remote, _events) = Remote::connect(port, &token).unwrap();
    let hello = remote
        .order(Order::new(1, OrderKind::Hello { version: VERSION }))
        .unwrap();
    assert!(matches!(hello.kind, ReplyKind::Hello { .. }), "{hello:?}");
    assert!(d.join("printers/prt.txt").is_file());
    assert!(d.join("dasd").is_dir());
    power_off(&remote);
    assert!(common::ended(&mut child, &said(&received)).success());
}

/// `--iocds` names the slot of the power-on reset (D229 step 3c): one
/// that is not there fails it as above, naming the slot.
#[test]
fn the_power_on_reset_of_another_iocds_slot() {
    let d = directory("cpc-iocds");
    common::cpc(&d);
    let (mut child, received) = common::start_cpc(&d, &["--iocds", "B9"]);
    let mut seen = said(&received);
    let status = common::ended(&mut child, &seen);
    seen.extend(received.iter());
    assert!(!status.success(), "{seen:?}");
    assert!(seen.iter().any(|l| l.contains("B9")), "{seen:?}");
    let files = Files::of(&d).unwrap();
    assert!(!files.port.exists() && !files.token.exists());
}

/// SIGTERM, SIGHUP, SIGQUIT and Ctrl-C end the process as they end
/// `ferrite run` (D183): the CPC is powered off as by its service element,
/// the media closed and both files removed, and the process ends with
/// success; the service element gets the signal's message, then the end of
/// its connection, without a power-off's reply.
#[cfg(unix)]
#[test]
fn a_signal_powers_the_cpc_off_and_ends_the_process() {
    for (signal, name) in [
        ("TERM", "SIGTERM"),
        ("HUP", "SIGHUP"),
        ("QUIT", "SIGQUIT"),
        ("INT", "Ctrl-C"),
    ] {
        let d = directory(&format!("cpc-signal-{signal}"));
        common::cpc(&d);
        let vol = d.join("vol.cckd");
        let files = Files::of(&d).unwrap();
        let (mut child, received) = common::start_cpc(&d, &[]);
        let (port, token) = common::serving(&d, &mut child, &received);
        let mut seen = Vec::new();
        let (remote, events) = open_and_load(&d, port, &token, &mut seen, &received);
        assert_eq!(state(&vol), (true, true));
        common::signal(&child, signal);
        let status = common::ended(&mut child, &seen);
        seen.extend(received.iter());
        assert!(status.success(), "{signal}: {status:?}: {seen:?}");
        assert!(
            !files.port.exists() && !files.token.exists(),
            "{signal}: {seen:?}"
        );
        assert_eq!(state(&vol), (true, false), "{signal}: {seen:?}");
        let begun = format!("FE0716I {name}: the CPC is powered off as by its service element");
        for m in [begun.as_str(), "FE0220I", "FE0715I"] {
            assert!(
                seen.iter().any(|l| l.starts_with(m)),
                "{signal}: {m}: {seen:?}"
            );
        }
        let told: Vec<Event> = events.iter().collect();
        let ids: Vec<String> = told
            .iter()
            .filter_map(|e| match e {
                Event::Message(m) => Some(m.id()),
                _ => None,
            })
            .collect();
        assert!(ids.iter().any(|i| i == "FE0716I"), "{signal}: {ids:?}");
        assert_eq!(
            ids.last().map(String::as_str),
            Some("FE0712E"),
            "{signal}: {ids:?}"
        );
        assert!(
            matches!(remote.ending(), Some(ferrite_control::Ending::Lost(_))),
            "{signal}: {:?}",
            remote.ending()
        );
    }
}

/// A signal with no service element connected ends the process as well.
#[cfg(unix)]
#[test]
fn a_signal_without_a_service_element_ends_the_process() {
    let d = directory("cpc-signal-alone");
    common::cpc(&d);
    let files = Files::of(&d).unwrap();
    let (mut child, received) = common::start_cpc(&d, &[]);
    common::serving(&d, &mut child, &received);
    common::sigterm(&child);
    let mut seen = said(&received);
    let status = common::ended(&mut child, &seen);
    seen.extend(received.iter());
    assert!(status.success(), "{status:?}: {seen:?}");
    assert!(!files.port.exists() && !files.token.exists(), "{seen:?}");
    assert!(seen.iter().any(|l| l.starts_with("FE0715I")), "{seen:?}");
}

/// The command line: a directory, `--reset` and `--iocds` alone.
#[test]
fn the_usage() {
    for args in [
        &["cpc"][..],
        &["cpc", "a", "b"],
        &["cpc", "a", "--reset"],
        &["cpc", "a", "--iocds"],
    ] {
        let out = Command::new(env!("CARGO_BIN_EXE_ferrite"))
            .args(args)
            .output()
            .unwrap();
        let err = String::from_utf8_lossy(&out.stderr);
        assert!(!out.status.success(), "{args:?}");
        assert!(
            err.contains(" usage: ferrite run ")
                && err.contains("ferrite cpc <name|cpc-directory>"),
            "{args:?}: {err}"
        );
    }
}
