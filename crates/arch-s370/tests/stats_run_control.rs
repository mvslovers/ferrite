//! The counters of the feature `stats` for STCTL and LCTL in runs: STCTL,
//! and an LCTL that changes no more than CR0's external subclass masks
//! (bits 16-26), go on in a run; an LCTL that changes anything else ends
//! it, and one that enables a pending condition ends it before the next
//! instruction. And for STOSM (D126): in the supervisor state it goes on,
//! unless in the EC mode it turns on PER, DAT or a bit that must be zero;
//! where it enables a pending condition, the run ends before the next
//! instruction. A test binary of its own with one test, so that no other
//! test counts at the same time.
#![cfg(feature = "stats")]

use ferrite_arch_s370::{Configuration, Cpu, Psw, Reset, RunState, Step};
use ferrite_mem::MainStorage;

/// The count of the line that begins with `key` in a report.
fn count(report: &str, key: &str) -> u64 {
    report
        .lines()
        .find(|l| l.starts_with(key))
        .and_then(|l| l.split_whitespace().last()?.parse().ok())
        .unwrap_or(0)
}

/// The counts of runs ended at STCTL, at LCTL, at LPSW, by an
/// interruption and at STOSM, so far.
fn ends() -> [u64; 5] {
    let report = ferrite_arch_s370::stats::report();
    [
        count(&report, "ended at B6"),
        count(&report, "ended at B7"),
        count(&report, "ended at 82"),
        count(&report, "ended: interruption"),
        count(&report, "ended at AD"),
    ]
}

/// LPSW X'F0'(11): a disabled wait in the EC mode.
const LPSW: [u8; 4] = [0x82, 0x00, 0xB0, 0xF0];

/// `program` at X'1000', then LPSW of a disabled wait, run once on a CPU
/// in the EC mode and the supervisor state, the PSW's external mask on;
/// R6 X'8000', where the operands are, R8 100 and R11 X'1000'. What runs
/// ended at, as [`ends`] has them, and the step that ended the run.
fn run(
    program: &[u8],
    setup: impl Fn(&mut Cpu, &MainStorage),
) -> ([u64; 5], Step, Cpu, MainStorage) {
    let mem = MainStorage::new(64 * 1024);
    mem.write(0x1000, program).unwrap();
    mem.write(0x1000 + program.len() as u64, &LPSW).unwrap();
    mem.write(0x10F0, &[0x00, 0x0A, 0, 0, 0, 0, 0, 0]).unwrap();
    // The interval timer far from zero.
    mem.write(80, &0x7F00_0000u32.to_be_bytes()).unwrap();
    // The external new PSW: a disabled wait at X'2000'.
    mem.write(88, &[0x00, 0x0A, 0, 0, 0, 0, 0x20, 0x00])
        .unwrap();
    let mut cpu = Cpu::new();
    cpu.reset(Reset::InitialCpu);
    cpu.state = RunState::Operating;
    cpu.psw = Psw::from_bytes([0x01, 0x08, 0, 0, 0, 0, 0x10, 0x00]);
    cpu.gpr[6] = 0x8000;
    cpu.gpr[8] = 100;
    cpu.gpr[11] = 0x1000;
    // A CPU timer that does not go negative, a clock comparator the clock
    // does not pass.
    cpu.cpu_timer = u64::MAX >> 1;
    cpu.clock_comparator = u64::MAX;
    setup(&mut cpu, &mem);
    let before = ends();
    let step = cpu.run(&mem, 10_000).1;
    let after = ends();
    let delta = [0, 1, 2, 3, 4].map(|i| after[i] - before[i]);
    (delta, step, cpu, mem)
}

/// LCTL `r`,`r`,X'40'(6) with X'40'(6) the register's value changed by
/// `bits`.
fn lctl_changing(r: usize, bits: u32) -> ([u64; 5], Step) {
    let (ends, step, ..) = run(&[0xB7, (r as u8) << 4 | r as u8, 0x60, 0x40], |cpu, mem| {
        mem.write(0x8040, &(cpu.cr[r] ^ bits).to_be_bytes())
            .unwrap();
    });
    (ends, step)
}

#[test]
fn stctl_and_lctl_in_runs() {
    stctl_and_lctl_of_the_external_subclass_masks_go_on_in_a_run();
    an_lctl_that_changes_anything_else_ends_the_run();
    an_lctl_that_enables_a_pending_condition_ends_the_run_before_the_next_instruction();
    an_external_call_from_the_other_cpu_ends_the_run_where_lctl_enables_it();
    stosm_in_runs();
}

fn stctl_and_lctl_of_the_external_subclass_masks_go_on_in_a_run() {
    // MVS's loop: STCTL 0,0; NI; LCTL 0,0 (the external-call, clock-
    // comparator and CPU-timer masks off); OI; LCTL 0,0 (on again);
    // STCTL 0,15 and LCTL 0,15 of the same values; BCT 8 back. 600
    // instructions of them in one run, which ended at the LPSW.
    let program = [
        0xB6, 0x00, 0x60, 0x10, // STCTL 0,0,16(6)
        0x94, 0xD3, 0x60, 0x12, // NI    18(6),X'D3'
        0xB7, 0x00, 0x60, 0x10, // LCTL  0,0,16(6)
        0x96, 0x2C, 0x60, 0x12, // OI    18(6),X'2C'
        0xB7, 0x00, 0x60, 0x10, // LCTL  0,0,16(6)
        0xB6, 0x0F, 0x60, 0x40, // STCTL 0,15,X'40'(6)
        0xB7, 0x0F, 0x60, 0x40, // LCTL  0,15,X'40'(6)
        0x46, 0x80, 0xB0, 0x00, // BCT   8,0(0,11)
    ];
    let (ends, step, cpu, mem) = run(&program, |cpu, _| cpu.cr[0] |= 0x0000_2C00);
    assert_eq!(step, Step::Wait);
    assert_eq!(ends, [0, 0, 1, 0, 0]);
    assert_eq!(cpu.cr[0] & 0x0000_2C00, 0x0000_2C00);
    assert_eq!(mem.read_u32(0x8010).unwrap(), cpu.cr[0]);
    let report = ferrite_arch_s370::stats::report();
    assert!(count(&report, "executed B700") >= 300, "{report}");
    // The masks at both ends of bits 16-26, off and on.
    for bits in [0x0000_8000, 0x0000_0020] {
        assert_eq!(
            lctl_changing(0, bits),
            ([0, 0, 1, 0, 0], Step::Wait),
            "{bits:08X}"
        );
    }
}

fn an_lctl_that_changes_anything_else_ends_the_run() {
    // CR0 bits 1 (SSM suppression), 8 (the translation format), 15 and
    // 27 (next to the masks); CR1, CR2 (the channel masks), CR6, CR8,
    // CR9 to CR11 (PER), CR14, CR15, and each other register. The run
    // ends with it, and the LPSW after it is a step's.
    let cases = [
        (0, 0x4000_0000),
        (0, 0x0080_0000),
        (0, 0x0001_0000),
        (0, 0x0000_0010),
        (1, 0x0000_1000),
        (2, 0x8000_0000),
        (3, 0x0000_0001),
        (4, 0x0000_0001),
        (5, 0x0000_0001),
        (6, 0x8000_0000),
        (7, 0x0000_0001),
        (8, 0x0000_0001),
        (9, 0x4000_0000),
        (10, 0x0000_1000),
        (11, 0x0000_1000),
        (12, 0x0000_0001),
        (13, 0x0000_0001),
        (14, 0x0100_0000),
        (15, 0x0000_0100),
    ];
    for (r, bits) in cases {
        assert_eq!(
            lctl_changing(r, bits),
            ([0, 1, 0, 0, 0], Step::Wait),
            "CR{r} {bits:08X}"
        );
    }
}

fn an_lctl_that_enables_a_pending_condition_ends_the_run_before_the_next_instruction() {
    // The CPU timer negative with its mask off; LCTL 0,0 turns it on: the
    // interruption comes after the LCTL, before AR 7,5.
    let program = [
        0xB7, 0x00, 0x60, 0x10, // LCTL 0,0,16(6)
        0x1A, 0x75, //             AR   7,5
    ];
    let (ends, step, cpu, mem) = run(&program, |cpu, mem| {
        cpu.cr[0] &= !0x0000_0400;
        cpu.cpu_timer = u64::MAX;
        cpu.gpr[5] = 1;
        mem.write(0x8010, &(cpu.cr[0] | 0x0000_0400).to_be_bytes())
            .unwrap();
    });
    assert!(matches!(step, Step::ExternalInterruption(_)), "{step:?}");
    assert_eq!(ends, [0, 0, 0, 1, 0]);
    assert_eq!(cpu.gpr[7], 0);
    // The external old PSW's instruction address: the AR.
    assert_eq!(mem.read_u32(28).unwrap() & 0x00FF_FFFF, 0x1004);
}

fn an_external_call_from_the_other_cpu_ends_the_run_where_lctl_enables_it() {
    // CPU 0 sends CPU 1 an external call (SIGP 2,3,X'02') while CR0 bit 18
    // is off on CPU 1; CPU 1's run goes on after AR 7,5 and ends at the
    // LCTL 0,0 that turns the bit on, by the interruption, which is taken
    // before the next AR.
    let mem = MainStorage::new(64 * 1024);
    mem.write(
        0x1000,
        &[
            0x1A, 0x75, //             AR    7,5
            0xB7, 0x00, 0x60, 0x10, // LCTL  0,0,16(6)
            0x1A, 0x75, //             AR    7,5
        ],
    )
    .unwrap();
    mem.write(0x1008, &LPSW).unwrap();
    mem.write(
        0x3000,
        &[
            0x41, 0x30, 0x00, 0x01, // LA    3,1
            0xAE, 0x23, 0x00, 0x02, // SIGP  2,3,X'02'
        ],
    )
    .unwrap();
    mem.write(0x3008, &LPSW).unwrap();
    mem.write(0x10F0, &[0x00, 0x0A, 0, 0, 0, 0, 0, 0]).unwrap();
    mem.write(80, &0x7F00_0000u32.to_be_bytes()).unwrap();
    mem.write(88, &[0x00, 0x0A, 0, 0, 0, 0, 0x20, 0x00])
        .unwrap();
    let config = Configuration::new(2);
    let mut cpu0 = config.cpu(0);
    let mut cpu1 = config.cpu(1);
    cpu0.state = RunState::Operating;
    cpu0.prefix = 0x4000;
    cpu0.psw = Psw::from_bytes([0x00, 0x08, 0, 0, 0, 0, 0x30, 0x00]);
    cpu0.gpr[11] = 0x1000;
    assert_eq!(cpu0.run(&mem, 100).1, Step::Wait);
    cpu1.state = RunState::Operating;
    cpu1.psw = Psw::from_bytes([0x01, 0x08, 0, 0, 0, 0, 0x10, 0x00]);
    cpu1.gpr[5] = 3;
    cpu1.gpr[6] = 0x8000;
    cpu1.gpr[11] = 0x1000;
    cpu1.cr[0] &= !0x0000_2000;
    cpu1.clock_comparator = u64::MAX;
    cpu1.cpu_timer = u64::MAX >> 1;
    mem.write(0x8010, &(cpu1.cr[0] | 0x0000_2000).to_be_bytes())
        .unwrap();
    let before = ends();
    let (n, step) = cpu1.run(&mem, 1000);
    let after = ends();
    assert_eq!(step, Step::ExternalInterruption(0x1202));
    assert_eq!(n, 3);
    assert_eq!(
        [0, 1, 2, 3, 4].map(|i| after[i] - before[i]),
        [0, 0, 0, 1, 0]
    );
    assert_eq!(cpu1.gpr[7], 3);
    assert_eq!(mem.read_u32(28).unwrap() & 0x00FF_FFFF, 0x1006);
}

/// The tables of an identity translation of the first 64K, 4K pages and
/// 64K segments, with CR0 and CR1 for them: segment table at X'10000',
/// page table at X'10100'. The storage must have 128K.
fn identity(cpu: &mut Cpu, mem: &MainStorage) {
    mem.write(0x10000, &(0xF000_0000u32 | 0x10100).to_be_bytes())
        .unwrap();
    for page in 0..16u16 {
        mem.write(0x10100 + u64::from(page) * 2, &(page << 4).to_be_bytes())
            .unwrap();
    }
    cpu.cr[0] = (cpu.cr[0] & !0x00F8_0000) | 0x0080_0000;
    cpu.cr[1] = 0x0001_0000;
}

/// `program` as [`run`] has it, with 128K of storage.
fn run_128k(
    program: &[u8],
    setup: impl Fn(&mut Cpu, &MainStorage),
) -> ([u64; 5], Step, Cpu, MainStorage) {
    let mem = MainStorage::new(128 * 1024);
    mem.write(0x1000, program).unwrap();
    mem.write(0x1000 + program.len() as u64, &LPSW).unwrap();
    mem.write(0x10F0, &[0x00, 0x0A, 0, 0, 0, 0, 0, 0]).unwrap();
    mem.write(80, &0x7F00_0000u32.to_be_bytes()).unwrap();
    mem.write(88, &[0x00, 0x0A, 0, 0, 0, 0, 0x20, 0x00])
        .unwrap();
    // The program new PSW: a disabled wait at X'2100'.
    mem.write(104, &[0x00, 0x0A, 0, 0, 0, 0, 0x21, 0x00])
        .unwrap();
    let mut cpu = Cpu::new();
    cpu.reset(Reset::InitialCpu);
    cpu.state = RunState::Operating;
    cpu.psw = Psw::from_bytes([0x01, 0x08, 0, 0, 0, 0, 0x10, 0x00]);
    cpu.gpr[6] = 0x8000;
    cpu.gpr[8] = 100;
    cpu.gpr[11] = 0x1000;
    cpu.cpu_timer = u64::MAX >> 1;
    cpu.clock_comparator = u64::MAX;
    setup(&mut cpu, &mem);
    let before = ends();
    let step = cpu.run(&mem, 10_000).1;
    let after = ends();
    let delta = [0, 1, 2, 3, 4].map(|i| after[i] - before[i]);
    (delta, step, cpu, mem)
}

/// STNSM 16(6),`and`; STOSM 16(6),`or`; BCT 8 back: 100 times, in the
/// mode and with DAT as `psw` has it.
fn stnsm_stosm(and: u8, or: u8, psw: [u8; 8]) -> ([u64; 5], Step, Cpu) {
    let program = [
        0xAC, and, 0x60, 0x10, // STNSM 16(6),and
        0xAD, or, 0x60, 0x10, //  STOSM 16(6),or
        0x46, 0x80, 0xB0, 0x00, // BCT  8,0(0,11)
    ];
    let (ends, step, cpu, _) = run_128k(&program, |cpu, mem| {
        identity(cpu, mem);
        cpu.psw = Psw::from_bytes(psw);
    });
    (ends, step, cpu)
}

/// STOSM `or` once, in the EC mode with the system mask `mask`.
fn stosm_once(mask: u8, or: u8) -> ([u64; 5], Step) {
    let (ends, step, ..) = run_128k(&[0xAD, or, 0x60, 0x10], |cpu, mem| {
        identity(cpu, mem);
        cpu.psw.system_mask = mask;
    });
    (ends, step)
}

fn stosm_in_runs() {
    // MVS's way: STNSM X'04' and STOSM X'07' with DAT on, in the EC mode;
    // STOSM turns on the I/O and external masks and finds DAT on (Q1: what
    // is turned on is what was off). The 200 instructions in one run,
    // which ended at the LPSW.
    let ec_dat = [0x07, 0x08, 0, 0, 0, 0, 0x10, 0x00];
    let (ends, step, cpu) = stnsm_stosm(0x04, 0x07, ec_dat);
    assert_eq!((ends, step), ([0, 0, 1, 0, 0], Step::Wait));
    assert_eq!(cpu.gpr[8], 0);
    let report = ferrite_arch_s370::stats::report();
    assert!(count(&report, "executed AD00") >= 100, "{report}");
    // DAT off: the external mask off and on, and the I/O mask; and an
    // STOSM that turns on nothing.
    let ec = [0x03, 0x08, 0, 0, 0, 0, 0x10, 0x00];
    for (and, or) in [(0xFE, 0x01), (0xFD, 0x02), (0xFC, 0x03), (0xFF, 0x03)] {
        assert_eq!(
            stnsm_stosm(and, or, ec).0,
            [0, 0, 1, 0, 0],
            "{and:02X} {or:02X}"
        );
    }
    // The BC mode: bits 0-6 are channel masks (p. 4-8), and none of them
    // ends a run: neither the bit of PER nor that of DAT in the EC mode.
    let bc = [0xFF, 0x00, 0, 0, 0, 0, 0x10, 0x00];
    for (and, or) in [(0xBF, 0x40), (0xFB, 0x04), (0x00, 0xFE), (0xFE, 0x01)] {
        let (ends, step, cpu) = stnsm_stosm(and, or, bc);
        assert_eq!(
            (ends, step),
            ([0, 0, 1, 0, 0], Step::Wait),
            "{and:02X} {or:02X}"
        );
        assert_eq!(cpu.gpr[8], 0);
    }
    // The EC mode: STOSM turning on PER (bit 1) or DAT (bit 5) ends the
    // run with it, as a step (Q2), and the LPSW ends the run after it;
    // bits 0 and 2-4, which must be zero, end it with the specification
    // exception, as in steps.
    for or in [0x40, 0x04, 0x44, 0x07] {
        assert_eq!(
            stosm_once(0x01, or),
            ([0, 0, 1, 0, 1], Step::Wait),
            "{or:02X}"
        );
    }
    for or in [0x80, 0x20, 0x10, 0x08] {
        assert_eq!(
            stosm_once(0x01, or),
            (
                [0, 0, 0, 0, 1],
                Step::ProgramInterruption(ferrite_arch_s370::ProgramException::Specification)
            ),
            "{or:02X}"
        );
    }
    // With DAT on, the same bits that were on: Q1.
    let (ends, _) = stosm_once(0x05, 0x04);
    assert_eq!(ends, [0, 0, 1, 0, 0]);
    // A pending condition that STOSM enables: the CPU timer negative with
    // the external mask off; taken after the STOSM, before AR 7,5, and
    // counted as an interruption's end, not as STOSM's.
    let program = [
        0xAD, 0x01, 0x60, 0x10, // STOSM 16(6),X'01'
        0x1A, 0x75, //             AR    7,5
    ];
    let (ends, step, cpu, mem) = run(&program, |cpu, _| {
        cpu.psw.system_mask = 0;
        cpu.cr[0] |= 0x0000_0400;
        cpu.cpu_timer = u64::MAX;
        cpu.gpr[5] = 1;
    });
    assert_eq!(step, Step::ExternalInterruption(0x1005));
    assert_eq!(ends, [0, 0, 0, 1, 0]);
    assert_eq!(cpu.gpr[7], 0);
    assert_eq!(mem.read_u32(28).unwrap() & 0x00FF_FFFF, 0x1004);
    // STOSM in the problem state: a privileged-operation exception, as
    // before, the run ended at it (Q5).
    let (ends, step, ..) = run(&[0xAD, 0x01, 0x60, 0x10], |cpu, mem| {
        cpu.psw.problem = true;
        mem.write(104, &[0x00, 0x0A, 0, 0, 0, 0, 0x21, 0x00])
            .unwrap();
    });
    assert_eq!(
        (ends, step),
        (
            [0, 0, 0, 0, 1],
            Step::ProgramInterruption(ferrite_arch_s370::ProgramException::PrivilegedOperation)
        )
    );
}
