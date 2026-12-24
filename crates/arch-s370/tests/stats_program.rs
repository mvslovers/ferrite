//! The program interruptions of the feature `stats`, by code and by the
//! problem bit of the old PSW. A test binary of its own, so that no
//! other test counts at the same time.
#![cfg(feature = "stats")]

use ferrite_arch_s370::{Cpu, ProgramException as P, Psw, Step};
use ferrite_mem::MainStorage;

/// The count of `program <code> <state>` in a report.
fn program(report: &str, code: &str, state: &str) -> u64 {
    report
        .lines()
        .find(|l| {
            let mut w = l.split_whitespace();
            w.next() == Some("program") && w.next() == Some(code) && w.next() == Some(state)
        })
        .and_then(|l| l.split_whitespace().last()?.parse().ok())
        .unwrap_or(0)
}

/// A BC-mode PSW at `addr`, in the problem state where `problem`.
fn bc(addr: u16, problem: bool) -> Psw {
    let [hi, lo] = addr.to_be_bytes();
    Psw::from_bytes([0, u8::from(problem), 0, 0, 0, 0, hi, lo])
}

#[test]
fn program_interruptions_are_counted_by_code_and_state() {
    let mem = MainStorage::new(64 * 1024);
    mem.write(
        0x1000,
        &[
            0x00, 0x00, //             an operation exception
            0x80, 0x00, 0x02, 0x00, // SSM   X'200'    privileged
            0x09, 0x12, //             ISK   1,2       privileged
            0x0A, 0x01, //             SVC   1         not a program one
        ],
    )
    .unwrap();
    // The program and SVC new PSWs: a disabled wait.
    for new in [104, 96] {
        mem.write(new, &[0x00, 0x02, 0, 0, 0, 0, 0x0E, 0xEE])
            .unwrap();
    }
    let mut cpu = Cpu::new();
    let cases = [
        (0x1000, false, Step::ProgramInterruption(P::Operation)),
        (
            0x1002,
            true,
            Step::ProgramInterruption(P::PrivilegedOperation),
        ),
        (
            0x1006,
            true,
            Step::ProgramInterruption(P::PrivilegedOperation),
        ),
        (0x1008, true, Step::SupervisorCall(1)),
    ];
    for (at, problem, step) in cases {
        cpu.psw = bc(at, problem);
        assert_eq!(cpu.step(&mem), step, "at {at:04X}");
    }
    let report = ferrite_arch_s370::stats::report();
    assert_eq!(program(&report, "0001", "supervisor"), 1, "{report}");
    assert_eq!(program(&report, "0002", "problem"), 2, "{report}");
    // SVC 1 has the code 1 in the problem state, and is no program
    // interruption; nothing else is counted.
    assert_eq!(program(&report, "0001", "problem"), 0, "{report}");
    assert_eq!(
        report.lines().filter(|l| l.starts_with("program ")).count(),
        2,
        "{report}"
    );
}
