//! The counter of the feature `stats` for the instructions that serialize
//! the CPU in a run (D127): on a CPU of a configuration of more than one,
//! CS, CDS, TS, BCR 15,0 and EXECUTE of BCR 15,0 stop the run, for it to
//! enter its block anew, only where another CPU set a storage key since
//! the run entered it; where none did, the run goes on in its block. A
//! test binary of its own with one test, so that no other test counts at
//! the same time.
#![cfg(feature = "stats")]

use ferrite_arch_s370::{Configuration, Psw, Reset, RunState, Step};
use ferrite_mem::MainStorage;

/// The count of the line that begins with `key` in a report.
fn count(report: &str, key: &str) -> u64 {
    report
        .lines()
        .find(|l| l.starts_with(key))
        .and_then(|l| l.split_whitespace().last()?.parse().ok())
        .unwrap_or(0)
}

/// The counts of the stops at a serialization, and of the instructions
/// executed of CS, CDS, TS, BCR and EX, so far.
fn counts() -> [u64; 6] {
    let report = ferrite_arch_s370::stats::report();
    [
        count(&report, "stops at a serialization"),
        count(&report, "executed BA00"),
        count(&report, "executed BB00"),
        count(&report, "executed 9300"),
        count(&report, "executed 0700"),
        count(&report, "executed 4400"),
    ]
}

#[test]
fn a_serialization_goes_on_in_the_block_where_no_key_was_set() {
    // CPU 0 of two, the other not running, at X'1000': CS 2,3,X'10'(6);
    // CDS 2,4,X'18'(6); TS X'20'(6); BCR 15,0; EX 0,X'80'(11) of BCR 15,0
    // at X'1080'; BCT 8,0(0,11), 100 times; then LPSW of a disabled wait.
    let mem = MainStorage::new(64 * 1024);
    mem.write(
        0x1000,
        &[
            0xBA, 0x23, 0x60, 0x10, // CS   2,3,X'10'(6)
            0xBB, 0x24, 0x60, 0x18, // CDS  2,4,X'18'(6)
            0x93, 0x00, 0x60, 0x20, // TS   X'20'(6)
            0x07, 0xF0, //             BCR  15,0
            0x44, 0x00, 0xB0, 0x80, // EX   0,X'80'(11)
            0x46, 0x80, 0xB0, 0x00, // BCT  8,0(0,11)
            0x82, 0x00, 0xB0, 0xF0, // LPSW X'F0'(11)
        ],
    )
    .unwrap();
    mem.write(0x1080, &[0x07, 0xF0]).unwrap();
    mem.write(0x10F0, &[0x00, 0x0A, 0, 0, 0, 0, 0, 0]).unwrap();
    // The interval timer far from zero.
    mem.write(80, &0x7F00_0000u32.to_be_bytes()).unwrap();
    // The keys' generation is not that of a storage just made, so that a
    // run that took it as zero would be seen to stop.
    mem.renew_key_generation();
    let config = Configuration::new(2);
    let mut cpu = config.cpu(0);
    cpu.reset(Reset::InitialCpu);
    cpu.state = RunState::Operating;
    cpu.psw = Psw::from_bytes([0x00, 0x08, 0, 0, 0, 0, 0x10, 0x00]);
    cpu.gpr[6] = 0x8000;
    cpu.gpr[8] = 100;
    cpu.gpr[11] = 0x1000;
    let before = counts();
    let step = cpu.run(&mem, 10_000).1;
    let after = counts();
    let delta = [0, 1, 2, 3, 4, 5].map(|i| after[i] - before[i]);
    assert_eq!(step, Step::Wait);
    assert_eq!(cpu.gpr[8], 0);
    // No stop; CS, CDS and TS 100 times each, BCR 15,0 200 times (100 of
    // them the targets of EX).
    assert_eq!(delta, [0, 100, 100, 100, 200, 100]);
    // TS set its byte, and the run went on to the end of the loop.
    assert_eq!(mem.read_u8(0x8020).unwrap(), 0xFF);
}
