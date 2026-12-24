//! The counters of the feature `stats` for the CP assist: an instruction
//! of the assist that changes neither the PSW (but for its instruction
//! address and condition code), the control registers nor the CPU timer
//! does not end a run. A test binary of its own, so that no other test
//! counts at the same time.
#![cfg(feature = "stats")]

use ferrite_arch_s370::{Cpu, Psw, Reset, RunState, S370_FACILITIES, Step};
use ferrite_mem::MainStorage;

/// The count of the line that begins with `key` in a report.
fn count(report: &str, key: &str) -> u64 {
    report
        .lines()
        .find(|l| l.starts_with(key))
        .and_then(|l| l.split_whitespace().last()?.parse().ok())
        .unwrap_or(0)
}

#[test]
fn an_instruction_of_the_cp_assist_goes_on_in_a_run() {
    let mem = MainStorage::new(64 * 1024);
    mem.write(
        0x1000,
        &[
            0xE6, 0x12, 0x30, 0x00, 0x00, 0x00, // STECPSVM 0(3),0
            0xE6, 0x12, 0x30, 0x04, 0x00, 0x00, // STECPSVM 4(3),0
            0x46, 0x80, 0xB0, 0x00, //             BCT  8,0(0,11)
            0x82, 0x00, 0xB0, 0x20, //             LPSW X'20'(11)
        ],
    )
    .unwrap();
    // A disabled wait in the EC mode.
    mem.write(0x1020, &[0x00, 0x0A, 0, 0, 0, 0, 0, 0]).unwrap();
    let mut cpu = Cpu::new();
    cpu.reset(Reset::InitialCpu);
    cpu.facilities.insert(
        S370_FACILITIES
            .iter()
            .find(|f| f.id == "cp-assist")
            .unwrap()
            .index,
    );
    cpu.state = RunState::Operating;
    // The EC mode, the supervisor state, disabled; CR6 bit 6 (the CP
    // assist on).
    cpu.psw = Psw::from_bytes([0x00, 0x08, 0, 0, 0, 0, 0x10, 0x00]);
    cpu.cr[6] = 0x0200_0000;
    cpu.gpr[3] = 0x4000;
    cpu.gpr[8] = 100;
    cpu.gpr[11] = 0x1000;
    assert_eq!(cpu.run(&mem, 1_000).1, Step::Wait);
    assert_eq!(mem.read_u32(0x4000).unwrap(), 20);
    assert_eq!(mem.read_u32(0x4004).unwrap(), 20);
    let report = ferrite_arch_s370::stats::report();
    // 200 instructions of the assist, by Cpu::operation and by their
    // second byte, in one run that ended at the LPSW.
    assert_eq!(count(&report, "executed E612 STECPSVM"), 200, "{report}");
    assert_eq!(count(&report, "executed E600"), 0, "{report}");
    assert_eq!(count(&report, "runs "), 1, "{report}");
    assert_eq!(count(&report, "ended at 82"), 1, "{report}");
    assert!(!report.contains("ended at E6"), "{report}");
}
