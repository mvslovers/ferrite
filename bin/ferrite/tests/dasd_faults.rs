//! `fault` at the console in a run (D199 Q4): a fault set on the disk's
//! medium, by a record's place or its ID (D225), kept over a system
//! reset, listed and cleared; a printer is no disk.
//!
//! Unix only: it reads the print file while the run holds its lock, which
//! Windows enforces against every other process (D228 Q6 (i)). On Windows
//! the tests of `crates/devices/src/dasd/faults.rs` and
//! `dasd/tests/errors.rs` stand for it: a fault by place and by ID, what
//! the program sees of it, and its clearing; the console's `fault`
//! command in a run is this test's alone.

#![cfg(unix)]

mod common;

use std::io::Write;
use std::time::{Duration, Instant};

use common::{cpc, directory, ended, printed, start_env};

#[test]
fn the_operators_faults() {
    let dir = directory("dasd-faults");
    cpc(&dir);
    let (mut child, received) = start_env(&dir, &[], &[]);
    let mut seen = Vec::new();
    printed(&dir, &received, &mut seen);
    let wait_for = |seen: &mut Vec<String>, text: &str| {
        let end = Instant::now() + Duration::from_secs(30);
        while !seen.iter().any(|l| l.contains(text)) {
            if let Ok(line) = received.recv_timeout(Duration::from_millis(50)) {
                seen.push(line);
            }
            assert!(Instant::now() < end, "no {text:?}: {seen:?}");
        }
    };
    let mut type_line = |line: &str| {
        let stdin = child.stdin.as_mut().unwrap();
        writeln!(stdin, "{line}").unwrap();
    };
    type_line("fault 00E");
    wait_for(&mut seen, "FE0235W fault 00E: no disk at 00E");
    type_line("fault 190 0 1 1 data permanent");
    wait_for(&mut seen, "FE0232I device 190: fault 0 1 1 data permanent");
    // A record by its ID (D225).
    type_line("fault 190 0 1 id 18 data permanent");
    wait_for(
        &mut seen,
        "FE0232I device 190: fault 0 1 id 18 data permanent",
    );
    type_line("reset normal");
    wait_for(&mut seen, "system reset normal");
    type_line("fault 190");
    wait_for(
        &mut seen,
        "FE0233I device 190: faults: 0 1 1 data permanent; 0 1 id 18 data permanent",
    );
    type_line("fault 190 clear 0 1 id 18");
    wait_for(
        &mut seen,
        "FE0234I device 190: 1 fault(s) cleared at 0 1 id 18",
    );
    type_line("fault 190 clear");
    wait_for(&mut seen, "FE0234I device 190: 1 fault(s) cleared");
    type_line("quit force");
    let status = ended(&mut child, &seen);
    seen.extend(received.iter());
    assert!(status.success(), "{status:?}: {seen:?}");
    let _ = std::fs::remove_dir_all(&dir);
}
