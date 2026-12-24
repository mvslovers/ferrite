//! The counters of the feature `stats`: the instructions executed, by
//! opcode, in steps and in runs. A test binary of its own, so that no
//! other test counts at the same time.
#![cfg(feature = "stats")]

use ferrite_arch_s370::{Cpu, Psw, Step};
use ferrite_mem::MainStorage;

/// The count of `executed <key> ...` in a report.
fn executed(report: &str, key: &str) -> u64 {
    report
        .lines()
        .find(|l| l.starts_with(&format!("executed {key} ")))
        .and_then(|l| l.split_whitespace().last()?.parse().ok())
        .unwrap_or(0)
}

#[test]
fn instructions_are_counted_by_opcode_in_steps_and_runs() {
    let mem = MainStorage::new(64 * 1024);
    mem.write(
        0x1000,
        &[
            0x18, 0x12, //             LR    1,2       in a step
            0xB2, 0x05, 0x02, 0x00, // STCK  X'200'    in a run
            0x18, 0x12, //             LR    1,2       in a run
            0x82, 0x00, 0x02, 0x10, // LPSW  X'210'    in a step
        ],
    )
    .unwrap();
    // A disabled wait.
    mem.write(0x210, &[0x00, 0x02, 0, 0, 0, 0, 0x0E, 0xEE])
        .unwrap();
    let mut cpu = Cpu::new();
    cpu.psw = Psw::from_bytes([0, 0, 0, 0, 0, 0, 0x10, 0x00]);
    assert_eq!(cpu.step(&mem), Step::Executed);
    assert_eq!(cpu.run(&mem, 10).1, Step::Wait);
    let report = ferrite_arch_s370::stats::report();
    // LR by its handler, STCK and LPSW by Cpu::operation; STCK with its
    // second byte.
    assert_eq!(executed(&report, "1800"), 2, "{report}");
    assert_eq!(executed(&report, "B205"), 1, "{report}");
    assert_eq!(executed(&report, "8200"), 1, "{report}");
    assert!(report.contains("executed B205 STCK"), "{report}");
    assert_eq!(
        report
            .lines()
            .find(|l| l.starts_with("instructions executed"))
            .and_then(|l| l.split_whitespace().last()?.parse::<u64>().ok()),
        Some(4)
    );
}
