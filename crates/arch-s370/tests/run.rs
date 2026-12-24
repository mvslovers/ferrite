//! `Cpu::run` against `Cpu::step`: the same programs, with timer
//! interruptions in the middle of loops of general instructions, end in
//! the same state after the same number of steps.

use ferrite_arch_s370::{Configuration, Cpu, Psw, Reset, RunState, S370_FACILITIES, Step};
use ferrite_mem::MainStorage;

/// A loop at X'1000' (A, ST, BCT) with R6 at the data at X'8000'; the
/// external new PSW leads to X'2000', where the loop counter is stored at
/// X'3000' before a disabled wait.
fn machine(setup: impl Fn(&mut Cpu, &MainStorage)) -> (Cpu, MainStorage) {
    let mem = MainStorage::new(64 * 1024);
    mem.write(
        0x1000,
        &[
            0x5A, 0x50, 0x60, 0x00, // A    5,0(0,6)
            0x50, 0x50, 0x60, 0x04, // ST   5,4(0,6)
            0x18, 0x15, // LR   1,5
            0x46, 0x80, 0xB0, 0x00, // BCT  8,0(0,11)
        ],
    )
    .unwrap();
    mem.write(0x8000, &7u32.to_be_bytes()).unwrap();
    // The interval timer far from zero: it interrupts only where a test
    // wants it to.
    mem.write(80, &0x7F00_0000u32.to_be_bytes()).unwrap();
    // External and program new PSWs: EC mode, disabled, at X'2000'.
    mem.write(88, &[0x00, 0x08, 0, 0, 0, 0, 0x20, 0x00])
        .unwrap();
    mem.write(104, &[0x00, 0x08, 0, 0, 0, 0, 0x20, 0x00])
        .unwrap();
    mem.write(
        0x2000,
        &[
            0x50, 0x80, 0xC0, 0x00, // ST   8,0(0,12)
            0x82, 0x00, 0xC0, 0x08, // LPSW 8(12)
        ],
    )
    .unwrap();
    // A disabled wait in the EC mode.
    mem.write(0x3008, &[0x00, 0x0A, 0, 0, 0, 0, 0, 0]).unwrap();
    let mut cpu = Cpu::new();
    cpu.reset(Reset::InitialCpu);
    cpu.state = RunState::Operating;
    cpu.gpr[6] = 0x8000;
    cpu.gpr[8] = 1_000_000;
    cpu.gpr[11] = 0x1000;
    cpu.gpr[12] = 0x3000;
    // A unit of the clock for each instruction, as in the real-time mode.
    cpu.time_per_instruction = 1;
    // EC mode, external interruptions enabled.
    cpu.psw = Psw::from_bytes([0x01, 0x08, 0, 0, 0, 0, 0x10, 0x00]);
    setup(&mut cpu, &mem);
    (cpu, mem)
}

fn by_steps(cpu: &mut Cpu, mem: &MainStorage) -> u64 {
    let mut n = 0;
    loop {
        n += 1;
        match cpu.step(mem) {
            Step::Wait => return n,
            Step::Unimplemented(w) => panic!("{w}"),
            _ => assert!(n < 10_000_000, "no wait"),
        }
    }
}

/// Runs of varying length, so that runs end anywhere; or long runs, in
/// which the interval timer is decremented many times.
fn by_runs(cpu: &mut Cpu, mem: &MainStorage, long: bool) -> u64 {
    let mut n = 0;
    loop {
        let (k, step) = cpu.run(mem, if long { 1_000_000 } else { 1 + n % 997 });
        n += k;
        match step {
            Step::Wait => return n,
            Step::Unimplemented(w) => panic!("{w}"),
            _ => assert!(n < 10_000_000, "no wait"),
        }
    }
}

fn compare(name: &str, setup: impl Fn(&mut Cpu, &MainStorage) + Copy) {
    let (mut a, mem_a) = machine(setup);
    let steps_a = by_steps(&mut a, &mem_a);
    let mut x = vec![0u8; 64 * 1024];
    mem_a.read(0, &mut x).unwrap();
    for long in [false, true] {
        let (mut b, mem_b) = machine(setup);
        let steps_b = by_runs(&mut b, &mem_b, long);
        assert_eq!(steps_a, steps_b, "{name}: steps");
        assert_eq!(*a.gpr, *b.gpr, "{name}: registers");
        assert_eq!(a.psw, b.psw, "{name}: PSW");
        assert_eq!(a.tod.value, b.tod.value, "{name}: clock");
        assert_eq!(a.cpu_timer, b.cpu_timer, "{name}: CPU timer");
        let mut y = vec![0u8; 64 * 1024];
        mem_b.read(0, &mut y).unwrap();
        assert!(x == y, "{name}: storage");
    }
    // The interruption came in the loop, not at once.
    let counter = mem_a.read_u32(0x3000).unwrap();
    eprintln!(
        "{name}: counter {counter}, {steps_a} steps, R7 {:08X}",
        a.gpr[7]
    );
    assert!(
        counter < 1_000_000 && counter > 300_000,
        "{name}: {counter}"
    );
}

#[test]
fn a_cpu_timer_interruption_in_a_loop() {
    compare("CPU timer", |cpu, _| {
        // CR0 bit 21: the CPU-timer subclass.
        cpu.cr[0] |= 0x0000_0400;
        cpu.cpu_timer = 123_457;
    });
}

#[test]
fn a_clock_comparator_interruption_in_a_loop() {
    compare("clock comparator", |cpu, _| {
        // CR0 bit 20: the clock-comparator subclass.
        cpu.cr[0] |= 0x0000_0800;
        cpu.clock_comparator = cpu.tod.value + 98_765;
    });
}

#[test]
fn a_program_interruption_in_a_loop() {
    compare("fixed-point overflow", |cpu, mem| {
        // A adds X'00000100' each time: the sum overflows after a while.
        mem.write(0x8000, &0x0000_0100u32.to_be_bytes()).unwrap();
        cpu.gpr[5] = 0x7FF0_0000;
        // The fixed-point-overflow mask.
        cpu.psw.program_mask = 0x8;
    });
}

#[test]
fn the_interval_timer_read_in_a_loop() {
    compare("interval timer", |cpu, mem| {
        // L 5,80(0,0); AR 7,5; BCT 8 back: the sum shows at which
        // instruction each decrement of location 80 is seen.
        mem.write(
            0x1000,
            &[0x58, 0x50, 0x00, 0x50, 0x1A, 0x75, 0x46, 0x80, 0xB0, 0x00],
        )
        .unwrap();
        mem.write(80, &0x0100_0000u32.to_be_bytes()).unwrap();
        cpu.interval_timer = true;
        cpu.cr[0] |= 0x0000_0400;
        cpu.cpu_timer = 2_000_000;
    });
}

#[test]
fn an_interval_timer_interruption_in_a_loop() {
    compare("interval timer interruption", |cpu, mem| {
        // Three decrements (of bit 31) to zero, the fourth makes it
        // negative; CR0
        // enables the interval timer after the reset.
        mem.write(80, &3u32.to_be_bytes()).unwrap();
        cpu.interval_timer = true;
    });
}

#[test]
fn instructions_without_handlers_in_a_loop() {
    compare("without handlers", |cpu, mem| {
        // M 4,0(0,6); SRDL 4,3; LD 0,8(0,6); AD 0,8(0,6); STD 0,16(0,6);
        // CVD 5,24(0,6); AP 24(8,6),32(2,6); BCT 8 back: run without
        // ending the run, interrupted by the CPU timer.
        mem.write(
            0x1000,
            &[
                0x5C, 0x40, 0x60, 0x00, 0x8C, 0x40, 0x00, 0x03, 0x68, 0x00, 0x60, 0x08, 0x6A, 0x00,
                0x60, 0x08, 0x60, 0x00, 0x60, 0x10, 0x4E, 0x50, 0x60, 0x18, 0xFA, 0x71, 0x60, 0x18,
                0x60, 0x20, 0x46, 0x80, 0xB0, 0x00,
            ],
        )
        .unwrap();
        mem.write(0x8000, &3u32.to_be_bytes()).unwrap();
        mem.write(0x8008, &[0x41, 0x10, 0, 0, 0, 0, 0, 0]).unwrap();
        mem.write(0x8020, &[0x01, 0x0C]).unwrap();
        cpu.gpr[5] = 0x0012_3456;
        cpu.cr[0] |= 0x0000_0400;
        cpu.cpu_timer = 123_457;
    });
}

#[test]
fn execute_and_store_clock_in_a_loop() {
    compare("EX and STCK", |cpu, mem| {
        // EX 0,X'20'(0,11) of AR 7,5; STCK 16(6); EX 0,X'24'(0,11) of
        // IPK, which runs do not execute; L 5,16(0,6); BCT 8 back:
        // interrupted by the CPU timer.
        mem.write(
            0x1000,
            &[
                0x44, 0x00, 0xB0, 0x20, 0xB2, 0x05, 0x60, 0x10, 0x44, 0x00, 0xB0, 0x24, 0x58, 0x50,
                0x60, 0x14, 0x46, 0x80, 0xB0, 0x00,
            ],
        )
        .unwrap();
        mem.write(0x1020, &[0x1A, 0x75, 0x00, 0x00, 0xB2, 0x0B, 0x00, 0x00])
            .unwrap();
        cpu.cr[0] |= 0x0000_0400;
        cpu.cpu_timer = 123_457;
    });
}

/// MVS's way with the external subclasses: STCTL 0,0; NI, which turns off
/// the external-call, clock-comparator and CPU-timer masks; LCTL 0,0;
/// with them off, AR 7,5 and IPK, which ends a run, so that a run begins
/// with them off; STCTL 0,0; OI; LCTL 0,0, which turns them on again; BCT
/// 8 back. CR0 at X'8010'.
fn masks_off_and_on(cpu: &mut Cpu, mem: &MainStorage) {
    mem.write(
        0x1000,
        &[
            0xB6, 0x00, 0x60, 0x10, // STCTL 0,0,16(6)
            0x94, 0xD3, 0x60, 0x12, // NI    18(6),X'D3'
            0xB7, 0x00, 0x60, 0x10, // LCTL  0,0,16(6)
            0x1A, 0x75, //             AR    7,5
            0xB2, 0x0B, 0x00, 0x00, // IPK
            0xB6, 0x00, 0x60, 0x10, // STCTL 0,0,16(6)
            0x96, 0x2C, 0x60, 0x12, // OI    18(6),X'2C'
            0xB7, 0x00, 0x60, 0x10, // LCTL  0,0,16(6)
            0x46, 0x80, 0xB0, 0x00, // BCT   8,0(0,11)
        ],
    )
    .unwrap();
    cpu.gpr[5] = 3;
    cpu.cr[0] |= 0x0000_2000;
}

/// The instruction address of the external old PSW (EC mode).
fn external_old_address(mem: &MainStorage) -> u32 {
    mem.read_u32(24 + 4).unwrap() & 0x00FF_FFFF
}

#[test]
fn a_cpu_timer_interruption_where_lctl_enables_it_again() {
    let setup = |cpu: &mut Cpu, mem: &MainStorage| {
        masks_off_and_on(cpu, mem);
        cpu.cr[0] |= 0x0000_0400;
        cpu.cpu_timer = 123_457;
    };
    compare("CPU timer, masks off and on", setup);
    // It came due with the mask off and was taken after the LCTL that
    // turned it on.
    let (mut cpu, mem) = machine(setup);
    by_steps(&mut cpu, &mem);
    assert_eq!(external_old_address(&mem), 0x101E);
}

#[test]
fn a_clock_comparator_interruption_where_lctl_enables_it_again() {
    let setup = |cpu: &mut Cpu, mem: &MainStorage| {
        masks_off_and_on(cpu, mem);
        cpu.cr[0] |= 0x0000_0800;
        cpu.clock_comparator = cpu.tod.value + 98_765;
        // The OI turns the CPU-timer mask on too: a CPU timer that does
        // not go negative.
        cpu.cpu_timer = u64::MAX >> 1;
    };
    compare("clock comparator, masks off and on", setup);
    let (mut cpu, mem) = machine(setup);
    by_steps(&mut cpu, &mem);
    assert_eq!(external_old_address(&mem), 0x101E);
}

/// A run that begins with the mask of `mask` off: STCTL 0,0; OI, which
/// turns it on; LCTL 0,0; then AR 7,5 and BCT 8 back to the AR, in the
/// same run, until the timer's interruption.
fn enabled_in_the_run(cpu: &mut Cpu, mem: &MainStorage, mask: u32) {
    mem.write(
        0x1000,
        &[
            0xB6,
            0x00,
            0x60,
            0x10, // STCTL 0,0,16(6)
            0x96,
            (mask >> 8) as u8,
            0x60,
            0x12, // OI 18(6),mask
            0xB7,
            0x00,
            0x60,
            0x10, // LCTL  0,0,16(6)
            0x1A,
            0x75, //             AR    7,5
            0x46,
            0x80,
            0xB0,
            0x0C, // BCT   8,X'C'(0,11)
        ],
    )
    .unwrap();
    cpu.gpr[5] = 3;
    cpu.cr[0] &= !mask;
}

#[test]
fn a_cpu_timer_interruption_after_lctl_enabled_it_in_the_run() {
    // The timer is not due at the LCTL: its event bounds the rest of the
    // run, as it would at the run's start.
    let setup = |cpu: &mut Cpu, mem: &MainStorage| {
        enabled_in_the_run(cpu, mem, 0x0000_0400);
        cpu.cpu_timer = 123_457;
    };
    compare("CPU timer enabled in the run", setup);
    let (mut cpu, mem) = machine(setup);
    by_steps(&mut cpu, &mem);
    assert!(external_old_address(&mem) >= 0x100C);
}

#[test]
fn a_clock_comparator_interruption_after_lctl_enabled_it_in_the_run() {
    let setup = |cpu: &mut Cpu, mem: &MainStorage| {
        enabled_in_the_run(cpu, mem, 0x0000_0800);
        cpu.clock_comparator = cpu.tod.value + 98_765;
        cpu.cpu_timer = u64::MAX >> 1;
    };
    compare("clock comparator enabled in the run", setup);
    let (mut cpu, mem) = machine(setup);
    by_steps(&mut cpu, &mem);
    assert!(external_old_address(&mem) >= 0x100C);
}

/// MVS's way with the PSW's external mask (D126): STNSM 16(6),X'FE', which
/// turns it off; AR 7,5; IPK, which ends a run, so that a run begins with
/// it off; STOSM 16(6),X'01', which turns it on again; BCT 8 back.
fn mask_off_and_on(cpu: &mut Cpu, mem: &MainStorage) {
    mem.write(
        0x1000,
        &[
            0xAC, 0xFE, 0x60, 0x10, // STNSM 16(6),X'FE'
            0x1A, 0x75, //             AR    7,5
            0xB2, 0x0B, 0x00, 0x00, // IPK
            0xAD, 0x01, 0x60, 0x10, // STOSM 16(6),X'01'
            0x46, 0x80, 0xB0, 0x00, // BCT   8,0(0,11)
        ],
    )
    .unwrap();
    cpu.gpr[5] = 3;
}

#[test]
fn a_cpu_timer_interruption_where_stosm_enables_it_again() {
    let setup = |cpu: &mut Cpu, mem: &MainStorage| {
        mask_off_and_on(cpu, mem);
        cpu.cr[0] |= 0x0000_0400;
        cpu.cpu_timer = 123_457;
    };
    compare("CPU timer, STNSM and STOSM", setup);
    // It came due with the mask off and was taken after the STOSM that
    // turned it on, before the BCT.
    let (mut cpu, mem) = machine(setup);
    by_steps(&mut cpu, &mem);
    assert_eq!(external_old_address(&mem), 0x100E);
}

#[test]
fn a_clock_comparator_interruption_where_stosm_enables_it_again() {
    let setup = |cpu: &mut Cpu, mem: &MainStorage| {
        mask_off_and_on(cpu, mem);
        cpu.cr[0] |= 0x0000_0800;
        cpu.clock_comparator = cpu.tod.value + 98_765;
    };
    compare("clock comparator, STNSM and STOSM", setup);
    let (mut cpu, mem) = machine(setup);
    by_steps(&mut cpu, &mem);
    assert_eq!(external_old_address(&mem), 0x100E);
}

#[test]
fn an_interval_timer_interruption_where_stosm_enables_it_again() {
    compare("interval timer, STNSM and STOSM", |cpu, mem| {
        mask_off_and_on(cpu, mem);
        // As in `an_interval_timer_interruption_in_a_loop`.
        mem.write(80, &3u32.to_be_bytes()).unwrap();
        cpu.interval_timer = true;
    });
}

/// A run that begins with the PSW's external mask off (D126): STOSM
/// 16(6),X'01', which turns it on; then AR 7,5 and BCT 8 back to the AR,
/// in the same run, until the timer's interruption.
fn stosm_enabled_in_the_run(cpu: &mut Cpu, mem: &MainStorage) {
    mem.write(
        0x1000,
        &[
            0xAD, 0x01, 0x60, 0x10, // STOSM 16(6),X'01'
            0x1A, 0x75, //             AR    7,5
            0x46, 0x80, 0xB0, 0x04, // BCT   8,4(0,11)
        ],
    )
    .unwrap();
    cpu.gpr[5] = 3;
    cpu.psw.system_mask = 0;
}

#[test]
fn a_cpu_timer_interruption_after_stosm_enabled_it_in_the_run() {
    // The timer is not due at the STOSM: its event bounds the rest of the
    // run, as it would at the run's start.
    let setup = |cpu: &mut Cpu, mem: &MainStorage| {
        stosm_enabled_in_the_run(cpu, mem);
        cpu.cr[0] |= 0x0000_0400;
        cpu.cpu_timer = 123_457;
    };
    compare("CPU timer enabled by STOSM in the run", setup);
    let (mut cpu, mem) = machine(setup);
    by_steps(&mut cpu, &mem);
    assert!(external_old_address(&mem) >= 0x1004);
}

#[test]
fn a_clock_comparator_interruption_after_stosm_enabled_it_in_the_run() {
    let setup = |cpu: &mut Cpu, mem: &MainStorage| {
        stosm_enabled_in_the_run(cpu, mem);
        cpu.cr[0] |= 0x0000_0800;
        cpu.clock_comparator = cpu.tod.value + 98_765;
    };
    compare("clock comparator enabled by STOSM in the run", setup);
    let (mut cpu, mem) = machine(setup);
    by_steps(&mut cpu, &mem);
    assert!(external_old_address(&mem) >= 0x1004);
}

/// The VM timer assist's condition: X'0100' pending under CR0 bit 24,
/// which is off, as the assist made it pending while a virtual machine
/// ran; then, in the supervisor state, AR 7,5; LCTL 0,0, which turns the
/// bit on; AR 7,5; LPSW of a wait; in steps or in a run. The step it
/// ended with, R7, the external old PSW's instruction address and the
/// interruption code (X'86').
fn timer_assist_then_enabled(stepped: bool) -> (Step, u32, u32, u16) {
    let mem = MainStorage::new(64 * 1024);
    mem.write(
        0x1000,
        &[
            0x1A, 0x75, //             AR    7,5
            0xB7, 0x00, 0x60, 0x10, // LCTL  0,0,16(6)
            0x1A, 0x75, //             AR    7,5
            0x82, 0x00, 0xB0, 0xF0, // LPSW  X'F0'(11)
        ],
    )
    .unwrap();
    mem.write(0x10F0, &[0x00, 0x0A, 0, 0, 0, 0, 0, 0]).unwrap();
    // The interval timer far from zero; the external new PSW a wait.
    mem.write(80, &0x7F00_0000u32.to_be_bytes()).unwrap();
    mem.write(88, &[0x00, 0x0A, 0, 0, 0, 0, 0x20, 0x00])
        .unwrap();
    let mut cpu = Cpu::new();
    cpu.reset(Reset::InitialCpu);
    let timer_assist = S370_FACILITIES
        .iter()
        .find(|f| f.id == "vm-timer-assist")
        .unwrap()
        .index;
    cpu.facilities.insert(timer_assist);
    cpu.state = RunState::Operating;
    cpu.psw = Psw::from_bytes([0x01, 0x08, 0, 0, 0, 0, 0x10, 0x00]);
    cpu.gpr[5] = 3;
    cpu.gpr[6] = 0x8000;
    cpu.gpr[11] = 0x1000;
    cpu.cr[0] &= !0x0000_0080;
    cpu.clock_comparator = u64::MAX;
    cpu.cpu_timer = u64::MAX >> 1;
    cpu.vm_timer_pending = true;
    mem.write(0x8010, &(cpu.cr[0] | 0x0000_0080).to_be_bytes())
        .unwrap();
    let step = if stepped {
        loop {
            match cpu.step(&mem) {
                Step::Executed => {}
                step => break step,
            }
        }
    } else {
        cpu.run(&mem, 1000).1
    };
    let code = mem.read_u16(134).unwrap();
    (step, cpu.gpr[7], external_old_address(&mem), code)
}

#[test]
fn the_timer_assist_s_interruption_where_lctl_enables_it() {
    for stepped in [true, false] {
        assert_eq!(
            timer_assist_then_enabled(stepped),
            (Step::ExternalInterruption(0x0100), 3, 0x1006, 0x0100),
            "stepped {stepped}"
        );
    }
}

/// Two CPUs: CPU 0 signals CPU 1 with SIGP `order`, a condition pending in
/// a subclass whose mask (`mask`) is off in CPU 1's CR0; then CPU 1, its
/// PSW's external mask on, runs (or steps, `stepped`): AR 7,5; LCTL 0,0,
/// which turns that mask on; AR 7,5; LPSW of a wait. With `stosm` (D126),
/// the mask is on in CR0 and the PSW's external mask off, and STOSM
/// 16(6),X'01' turns that on in the LCTL's place: MVS's release of a lock
/// on two CPUs. The step it ended with, R7, the external old PSW's
/// instruction address and the CPU address stored with the interruption
/// (X'84').
fn signalled_then_enabled(
    order: u8,
    mask: u32,
    stosm: bool,
    stepped: bool,
) -> (Step, u32, u32, u16) {
    let mem = MainStorage::new(64 * 1024);
    // CPU 1, prefix 0, at X'1000'.
    let enable = if stosm {
        [0xAD, 0x01, 0x60, 0x10] // STOSM 16(6),X'01'
    } else {
        [0xB7, 0x00, 0x60, 0x10] // LCTL  0,0,16(6)
    };
    mem.write(
        0x1000,
        &[
            &[0x1A, 0x75][..], //      AR    7,5
            &enable,
            &[0x1A, 0x75],             //          AR    7,5
            &[0x82, 0x00, 0xB0, 0xF0], // LPSW X'F0'(11)
        ]
        .concat(),
    )
    .unwrap();
    // CPU 0, prefix X'4000', at X'3000': SIGP to CPU 1, then the wait.
    mem.write(
        0x3000,
        &[
            0x41, 0x30, 0x00, 0x01, // LA    3,1
            0xAE, 0x23, 0x00, order, // SIGP 2,3,order
            0x82, 0x00, 0xB0, 0xF0, // LPSW  X'F0'(11)
        ],
    )
    .unwrap();
    mem.write(0x10F0, &[0x00, 0x0A, 0, 0, 0, 0, 0, 0]).unwrap();
    // CPU 1's interval timer far from zero; its external new PSW a
    // disabled wait.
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
    if stosm {
        cpu1.cr[0] |= mask;
        cpu1.psw.system_mask = 0;
    } else {
        cpu1.cr[0] &= !mask;
        mem.write(0x8010, &(cpu1.cr[0] | mask).to_be_bytes())
            .unwrap();
    }
    cpu1.clock_comparator = u64::MAX;
    cpu1.cpu_timer = u64::MAX >> 1;
    let step = if stepped {
        loop {
            match cpu1.step(&mem) {
                Step::Executed => {}
                step => break step,
            }
        }
    } else {
        cpu1.run(&mem, 1000).1
    };
    let from = mem.read_u16(132).unwrap();
    (step, cpu1.gpr[7], external_old_address(&mem), from)
}

#[test]
fn an_external_call_from_the_other_cpu_where_lctl_enables_it() {
    // Pending while CR0 bit 18 is off; taken after the LCTL that turns it
    // on, before the next instruction, from CPU 0 (GA22-7000-10, pp. 6-10
    // to 6-12).
    for stepped in [true, false] {
        assert_eq!(
            signalled_then_enabled(0x02, 0x0000_2000, false, stepped),
            (Step::ExternalInterruption(0x1202), 3, 0x1006, 0),
            "stepped {stepped}"
        );
    }
}

#[test]
fn an_emergency_signal_from_the_other_cpu_where_lctl_enables_it() {
    // The same with CR0 bit 17 (p. 6-11).
    for stepped in [true, false] {
        assert_eq!(
            signalled_then_enabled(0x03, 0x0000_4000, false, stepped),
            (Step::ExternalInterruption(0x1201), 3, 0x1006, 0),
            "stepped {stepped}"
        );
    }
}

#[test]
fn an_external_call_or_emergency_signal_from_the_other_cpu_where_stosm_enables_it() {
    // Pending before CPU 1's STOSM turns on the PSW's external mask, which
    // was off: taken after the STOSM, before the next instruction (D126).
    for (order, mask, code) in [(0x02, 0x0000_2000, 0x1202), (0x03, 0x0000_4000, 0x1201)] {
        for stepped in [true, false] {
            assert_eq!(
                signalled_then_enabled(order, mask, true, stepped),
                (Step::ExternalInterruption(code), 3, 0x1006, 0),
                "order {order:02X}, stepped {stepped}"
            );
        }
    }
}
