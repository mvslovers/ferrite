//! The disks' usage counts in a run (D195): with `FERRITE_DASD_USAGE`
//! each disk reports its highest counts and its offloads on standard
//! error when it is closed at the run's end; `offload` and the warning at
//! a system reset (D197).
//!
//! Unix only: it reads the print file while the run holds its lock, which
//! Windows enforces against every other process (D228 Q6 (i)), and ends
//! the run with SIGTERM. On Windows the tests of
//! `crates/devices/src/dasd/usage.rs` and `dasd/tests/usage.rs` stand for
//! it: the counts, the offloads and the report's text; a run's report on
//! standard error and the warning at a system reset are this test's
//! alone.

#![cfg(unix)]

mod common;

use std::io::Write;
use std::sync::mpsc::Receiver;
use std::time::{Duration, Instant};

use common::{cpc, directory, ended, printed, sigterm, start_env};

#[test]
fn a_run_reports_the_usage_counts_at_its_end() {
    let dir = directory("dasd-usage");
    cpc(&dir);
    let (mut child, received) = start_env(&dir, &[], &[("FERRITE_DASD_USAGE", "1")]);
    let mut seen = Vec::new();
    printed(&dir, &received, &mut seen);
    sigterm(&child);
    let status = ended(&mut child, &seen);
    // All of standard error, to its end.
    seen.extend(received.iter());
    assert!(status.success(), "{status:?}: {seen:?}");
    // The 3350 counts the program's Seek; Search ID Equal compares no key
    // or data area.
    let report =
        "device 190: highest usage counts: read 0 of 4294967295, seeks 1 of 65535; offloads 0";
    assert!(seen.iter().any(|l| l.ends_with(report)), "{seen:?}");
    let _ = std::fs::remove_dir_all(&dir);
}

/// Waits up to 30 seconds for a line of standard error that contains
/// `text`.
fn wait_for(received: &Receiver<String>, seen: &mut Vec<String>, text: &str) {
    wait_count(received, seen, text, 1);
}

/// Waits up to 30 seconds for `n` lines of standard error that contain
/// `text`.
fn wait_count(received: &Receiver<String>, seen: &mut Vec<String>, text: &str, n: usize) {
    let end = Instant::now() + Duration::from_secs(30);
    while seen.iter().filter(|l| l.contains(text)).count() < n {
        if let Ok(line) = received.recv_timeout(Duration::from_millis(50)) {
            seen.push(line);
        }
        assert!(Instant::now() < end, "no {text:?}: {seen:?}");
    }
}

/// `offload` (D197 Q3) and the warning at a system reset (FE0231W): the
/// drive owes an offload; the reset and the load keep it and say so; the
/// program's next Start I/O to the drive meets unit check alone in
/// initial status; a printer is no disk.
#[test]
fn the_operators_offload_and_the_reset() {
    let dir = directory("dasd-offload");
    cpc(&dir);
    let (mut child, received) = start_env(
        &dir,
        &[],
        &[("FERRITE_DASD_USAGE", "1"), ("FERRITE_TRACE_IO", "190")],
    );
    let mut seen = Vec::new();
    printed(&dir, &received, &mut seen);
    let mut type_line = |line: &str| {
        let stdin = child.stdin.as_mut().unwrap();
        writeln!(stdin, "{line}").unwrap();
    };
    type_line("offload 00E");
    wait_for(
        &received,
        &mut seen,
        "FE0230W offload 00E: no disk with usage counts at 00E",
    );
    // Nothing to name before the offload is owed.
    type_line("reset normal");
    wait_for(&received, &mut seen, "system reset normal");
    type_line("offload 190");
    wait_for(&received, &mut seen, "FE0229I device 190 owes an offload:");
    type_line("reset normal");
    let kept =
        "FE0231W device 190: usage counts kept over the system reset: an offload owed at 190";
    wait_count(&received, &mut seen, "system reset normal", 2);
    wait_for(&received, &mut seen, kept);
    // Named after the reset, not after the offload's own message.
    let reset = seen
        .iter()
        .rposition(|l| l.contains("system reset normal"))
        .unwrap();
    let first = seen.iter().position(|l| l.contains("FE0231W")).unwrap();
    assert!(first > reset, "{seen:?}");
    assert_eq!(
        seen.iter().filter(|l| l.contains("FE0231W")).count(),
        1,
        "{seen:?}"
    );
    // The load's system reset keeps it too; the program's Start I/O meets
    // the unit check.
    type_line("load");
    wait_for(&received, &mut seen, "FE0302I");
    wait_count(&received, &mut seen, kept, 2);
    wait_count(&received, &mut seen, "trace 190: instruction 9C00", 2);
    // Unit check alone, condition code 1 with the CSW stored; the program
    // does not sense, so the offload stays owed and none is counted.
    assert!(
        seen.iter()
            .any(|l| l.ends_with("trace 190: command 07 status 02, 0 bytes ")),
        "{seen:?}"
    );
    assert!(
        seen.iter()
            .any(|l| l == "trace 190: instruction 9C00 cc 1, CSW 0000000002000000"),
        "{seen:?}"
    );
    type_line("quit force");
    let status = ended(&mut child, &seen);
    seen.extend(received.iter());
    assert!(status.success(), "{status:?}: {seen:?}");
    let report =
        "device 190: highest usage counts: read 0 of 4294967295, seeks 1 of 65535; offloads 0";
    assert!(seen.iter().any(|l| l.ends_with(report)), "{seen:?}");
    let _ = std::fs::remove_dir_all(&dir);
}
