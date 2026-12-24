//! The log of the signals between CPUs (`FERRITE_SIGNAL_LOG`). The log is
//! taken from the environment once per process, so the test runs the
//! program in a process of its own: this test binary again, with the
//! variable set.
//!
//! Two CPUs. CPU 1 runs disabled while CPU 0 senses it, makes an external
//! call and an emergency signal pending in it, tries a second external
//! call (cc 1, external call pending), addresses a CPU that is not there
//! (cc 3), orders CPU 1 to restart, and loads a disabled wait. CPU 1
//! performs the restart, whose new PSW leads to its LPSW of an enabled
//! wait; there it takes the emergency signal. Its external handler runs
//! disabled (LR, then the LPSW again), and the external call stays pending
//! meanwhile (GA22-7000-10, pp. 6-11, 6-12): CPU 1 takes it in the wait,
//! and after the handler waits with nothing pending.
//!
//! The watch (`FERRITE_SIGNAL_WATCH`), the keys and the program
//! interruptions, in a process of their own: [`watched`]; the I/O of a
//! traced device in another: [`traced_io`]; the windows of steps
//! (`FERRITE_SIGNAL_STEPS`) in a third: [`windowed`]; the rings
//! (`FERRITE_SIGNAL_RING`) in a fourth: [`ringed`]; the clock comparator
//! and the CPU timer in a fifth: [`timed`].

use std::process::Command;
use std::sync::atomic::{AtomicU32, Ordering};

use ferrite_arch_s370::{Configuration, Psw, RunState, Step};
use ferrite_mem::MainStorage;

/// CPU 1's prefix.
const PREFIX_1: u64 = 0x4000;

/// A line without the registers a wait line ends with.
fn without_registers(line: &str) -> &str {
    line.split_once("; registers ")
        .map_or(line, |(before, _)| before)
}

#[test]
fn the_log_has_the_signals_in_order() {
    let file = std::env::temp_dir().join(format!("ferrite-signal-log-{}", std::process::id()));
    let status = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "program", "--ignored", "--test-threads=1"])
        .env("FERRITE_SIGNAL_LOG", &file)
        .status()
        .unwrap();
    let text = std::fs::read_to_string(&file);
    let _ = std::fs::remove_file(&file);
    assert!(status.success(), "the program failed");
    let text = text.expect("the log was written");
    // Each line: the host's time in seconds to the microsecond, then what
    // the CPU did; a wait line's registers are left out (the unit test of
    // the line has them).
    let lines: Vec<&str> = text
        .lines()
        .map(|l| {
            let (time, rest) = l.trim_start().split_once(' ').unwrap();
            let (s, us) = time.split_once('.').unwrap();
            assert!(s.parse::<u64>().is_ok() && us.len() == 6, "{l}");
            without_registers(rest)
        })
        .collect();
    // The k-th SIGNAL PROCESSOR of CPU 0, after its LR, with the PSW after
    // it (its cc in byte 2).
    let to_1 = |order: &str, k: u32, cc: &str| {
        format!(
            "cpu 0 at {} sigp {order} to cpu 1 at {:06X}: cc {cc}, psw 0008{}000 {:08X}",
            k + 1,
            0x1002 + 4 * (k - 1),
            &cc[..1],
            0x1006 + 4 * (k - 1)
        )
    };
    // A SIGNAL PROCESSOR's line ends with the registers, as a wait line.
    let first = text.lines().next().unwrap();
    assert!(
        first.ends_with(
            "; registers 00000000 00000000 00000000 00000001 00000002 00000000 \
             00000000 00000000 00000000 00000000 00000000 00000000 00001000 00000000 \
             00000000 00000000"
        ),
        "{first}"
    );
    let expected = [
        to_1("01 sense", 1, "0"),
        to_1("02 external call", 2, "0"),
        to_1("03 emergency signal", 3, "0"),
        to_1("02 external call", 4, "1, status 00000080"),
        "cpu 0 at 6 sigp 01 sense to cpu 2 at 001012: cc 3, psw 00083000 00001016".to_string(),
        to_1("06 restart", 6, "0"),
        "cpu 0 at 8 wait psw 000A0000 00000EEE cr0 00000000; \
         pending in it: clock comparator, CPU timer; \
         cpu 0: nothing; cpu 1: emergency signal from cpu 0, external call from cpu 0, \
         orders restart"
            .to_string(),
        "cpu 1 at 2 performs restart".to_string(),
        "cpu 1 at 2 restart, old psw 00080000 00002004".to_string(),
        "cpu 1 at 3 wait psw 010A0000 00000000 cr0 00006000; pending in it: nothing; \
         cpu 0: nothing; cpu 1: emergency signal from cpu 0, external call from cpu 0"
            .to_string(),
        "cpu 1 at 3 external 1201 from cpu 0, old psw 010A0000 00000000".to_string(),
        "cpu 1 at 5 wait psw 010A0000 00000000 cr0 00006000; pending in it: nothing; \
         cpu 0: nothing; cpu 1: external call from cpu 0"
            .to_string(),
        "cpu 1 at 5 external 1202 from cpu 0, old psw 010A0000 00000000".to_string(),
        "cpu 1 at 7 wait psw 010A0000 00000000 cr0 00006000; pending in it: nothing; \
         cpu 0: nothing; cpu 1: nothing"
            .to_string(),
    ];
    assert_eq!(lines, expected, "{text}");
}

#[test]
#[ignore = "run by the_log_has_the_signals_in_order, with the log on"]
fn program() {
    let mem = MainStorage::new(64 * 1024);
    let put = |at: u64, b: &[u8]| mem.write(at, b).unwrap();
    // CPU 0 at X'1000': LR 1,1 (so that the first SIGNAL PROCESSOR is not
    // the first instruction of its run); SIGP 2,3 sense, external call,
    // emergency signal, external call; SIGP 2,4 sense; SIGP 2,3 restart;
    // LPSW X'20'(12).
    put(
        0x1000,
        &[
            0x18, 0x11, 0xAE, 0x23, 0x00, 0x01, 0xAE, 0x23, 0x00, 0x02, 0xAE, 0x23, 0x00,
            0x03, //
            0xAE, 0x23, 0x00, 0x02, 0xAE, 0x24, 0x00, 0x01, 0xAE, 0x23, 0x00, 0x06, //
            0x82, 0x00, 0xC0, 0x20,
        ],
    );
    put(0x1020, &[0x00, 0x0A, 0, 0, 0, 0, 0x0E, 0xEE]);
    // CPU 1 at X'2000': LR 1,1 twice, LPSW X'20'(12), an enabled wait; its
    // external handler at X'2008': LR 1,1, the LPSW again.
    put(0x2000, &[0x18, 0x11, 0x18, 0x11, 0x82, 0x00, 0xC0, 0x20]);
    put(0x2008, &[0x18, 0x11, 0x82, 0x00, 0xC0, 0x20]);
    put(0x2020, &[0x01, 0x0A, 0, 0, 0, 0, 0, 0]);
    // CPU 1's restart new PSW to its LPSW, its external new PSW to the
    // handler, both disabled.
    put(PREFIX_1, &[0x00, 0x08, 0, 0, 0, 0, 0x20, 0x04]);
    put(PREFIX_1 + 88, &[0x00, 0x08, 0, 0, 0, 0, 0x20, 0x08]);
    let config = Configuration::new(2);
    let mut cpu0 = config.cpu(0);
    let mut cpu1 = config.cpu(1);
    for (cpu, at) in [(&mut cpu0, 0x10u8), (&mut cpu1, 0x20)] {
        cpu.state = RunState::Operating;
        cpu.psw = Psw::from_bytes([0, 0x08, 0, 0, 0, 0, at, 0x00]);
        cpu.gpr[12] = u32::from(at) << 8;
    }
    cpu0.gpr[3] = 1;
    cpu0.gpr[4] = 2;
    // CPU 1's clock comparator and CPU timer far from a condition; CPU 0's
    // with theirs (the log names them, whatever the masks).
    cpu1.clock_comparator = u64::MAX;
    cpu1.cpu_timer = 1 << 62;
    cpu0.clock_comparator = 0;
    cpu0.cpu_timer = u64::MAX;
    cpu1.prefix = PREFIX_1 as u32;
    // CPU 1: the emergency-signal and external-call subclasses.
    cpu1.cr[0] = 0x0000_6000;
    cpu0.cr[0] = 0;
    assert_eq!(cpu1.step(&mem), Step::Executed);
    assert_eq!(cpu1.step(&mem), Step::Executed);
    // CPU 0 in a run: each SIGNAL PROCESSOR ends one.
    assert_eq!(cpu0.run(&mem, 100).1, Step::Wait);
    assert_eq!(cpu1.step(&mem), Step::RestartInterruption);
    // The LPSW, then each interruption from the enabled wait, and the
    // handler's LR and LPSW.
    let mut steps = vec![];
    for _ in 0..8 {
        steps.push(cpu1.step(&mem));
    }
    assert_eq!(
        steps,
        [
            Step::Executed,
            Step::ExternalInterruption(0x1201),
            Step::Executed,
            Step::Executed,
            Step::ExternalInterruption(0x1202),
            Step::Executed,
            Step::Executed,
            Step::Wait
        ]
    );
}

/// The word watched by [`watched`].
const WORD: u64 = 0x3008;

#[test]
fn the_log_has_the_watch_the_keys_and_the_program_interruptions() {
    let file = std::env::temp_dir().join(format!("ferrite-signal-watch-{}", std::process::id()));
    let status = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "watched", "--ignored", "--test-threads=1"])
        .env("FERRITE_SIGNAL_LOG", &file)
        .env("FERRITE_SIGNAL_WATCH", format!("{:X}", WORD + 2))
        .status()
        .unwrap();
    let text = std::fs::read_to_string(&file);
    let _ = std::fs::remove_file(&file);
    assert!(status.success(), "the program failed");
    let text = text.expect("the log was written");
    let lines: Vec<&str> = text
        .lines()
        .map(|l| without_registers(l.trim_start().split_once(' ').unwrap().1))
        .collect();
    // In one run: the L of the word, and two STs of it, the second as the
    // first (the access cache has no entry for the word's block); the
    // SSK ends the run, and the word stored by the second ST is seen at
    // its end. Then the RRB, and an operation exception, whose new PSW is
    // a disabled wait. A store that is no CPU's (a channel's) is seen at
    // the end of the next step, one whose instruction fetch has a
    // segment-translation exception (it counts as a step), and that
    // loads the wait PSW again, with an ILC of 0.
    let at = |what: &str, ia: u32, word: u32| {
        format!(
            "cpu 0 at 0 {what} at 003008 (absolute 00003008) by the instruction at {ia:06X}: \
             word {word:08X}"
        )
    };
    let changed = |n: u32, was: u32, now: u32| {
        format!("cpu 0 at {n} word 003008 (absolute 00003008) changed from {was:08X} to {now:08X}")
    };
    let expected = [
        at("fetch", 0x1000, 0x1111_1111),
        at("store", 0x1004, 0x1111_1111),
        changed(0, 0x1111_1111, 0x4100_0000),
        at("store", 0x1008, 0x4100_0000),
        "cpu 0 at 4 ssk 00003000 key 06 to 34 at 00100C".to_string(),
        changed(4, 0x4100_0000, 0x2222_2222),
        "cpu 0 at 5 rrb 00003000 key 34 to 30 at 00100E".to_string(),
        "cpu 0 at 5 program 0001 ilc 1, old psw 00000001 60001014".to_string(),
        // The new PSW keeps the ILC of the last instruction (a model
        // choice, as on the oracle).
        "cpu 0 at 6 wait psw 00020000 40000EEE cr0 00000000; pending in it: nothing; \
         cpu 0: nothing"
            .to_string(),
        "cpu 0 at 6 program 0010 ilc 1, old psw 04080000 00001000, \
         translation-exception address 00001000"
            .to_string(),
        changed(7, 0x2222_2222, 0xCAFE_BABE),
        "cpu 0 at 7 wait psw 00020000 00000EEE cr0 00800000; pending in it: nothing; \
         cpu 0: nothing"
            .to_string(),
        // Three fetches of the same word by the same instruction: one line.
        "cpu 0 at 7 fetch at 003008 (absolute 00003008) by the instruction at 001100: \
         word CAFEBABE"
            .to_string(),
        "cpu 0 at 13 program 0001 ilc 1, old psw 00000001 4000110A".to_string(),
        "cpu 0 at 14 wait psw 00020000 40000EEE cr0 00800000; pending in it: nothing; \
         cpu 0: nothing"
            .to_string(),
    ];
    assert_eq!(lines, expected, "{text}");
}

#[test]
#[ignore = "run by the_log_has_the_watch_the_keys_and_the_program_interruptions"]
fn watched() {
    let mem = MainStorage::new(64 * 1024);
    let put = |at: u64, b: &[u8]| mem.write(at, b).unwrap();
    // L 1,8(12); ST 2,8(12); ST 3,8(12); SSK 4,5; RRB 0(5); X'0000'.
    put(
        0x1000,
        &[
            0x58, 0x10, 0xC0, 0x08, 0x50, 0x20, 0xC0, 0x08, 0x50, 0x30, 0xC0, 0x08, 0x08, 0x45,
            0xB2, 0x13, 0x50, 0x00, 0x00, 0x00,
        ],
    );
    put(WORD, &0x1111_1111u32.to_be_bytes());
    // The program new PSW: a disabled wait.
    put(104, &[0x00, 0x02, 0, 0, 0, 0, 0x0E, 0xEE]);
    let config = Configuration::new(1);
    let mut cpu = config.cpu(0);
    cpu.state = RunState::Operating;
    cpu.psw = Psw::from_bytes([0, 0, 0, 0, 0, 0, 0x10, 0x00]);
    cpu.clock_comparator = u64::MAX;
    cpu.cpu_timer = 1 << 62;
    cpu.gpr[2] = 0x4100_0000;
    cpu.gpr[3] = 0x2222_2222;
    cpu.gpr[4] = 0x34;
    cpu.gpr[5] = 0x3000;
    cpu.gpr[12] = 0x3000;
    let (_, step) = cpu.run(&mem, 100);
    assert_eq!(
        step,
        Step::ProgramInterruption(ferrite_arch_s370::ProgramException::Operation)
    );
    // A channel's store, then a step in the EC mode with DAT on, segment 0
    // invalid (4K pages, 64K segments; the segment table at X'5000').
    put(WORD, &0xCAFE_BABEu32.to_be_bytes());
    put(0x5000, &[0, 0, 0, 1]);
    cpu.cr[0] = 0x0080_0000;
    cpu.cr[1] = 0x0000_5000;
    cpu.psw = Psw::from_bytes([0x04, 0x08, 0, 0, 0, 0, 0x10, 0x00]);
    let step = cpu.step(&mem);
    assert!(
        matches!(
            step,
            Step::FetchException(..) | Step::ProgramInterruption(..)
        ),
        "{step:?}"
    );
    // A loop that fetches the word three times, as one that waits for it
    // does, with DAT off: L 1,8(12); BCT 7,X'100'(15); then X'0000'.
    put(
        0x1100,
        &[0x58, 0x10, 0xC0, 0x08, 0x46, 0x70, 0xF1, 0x00, 0x00, 0x00],
    );
    cpu.psw = Psw::from_bytes([0, 0, 0, 0, 0, 0, 0x11, 0x00]);
    cpu.gpr[7] = 3;
    cpu.gpr[15] = 0x1000;
    let (_, step) = cpu.run(&mem, 100);
    assert_eq!(
        step,
        Step::ProgramInterruption(ferrite_arch_s370::ProgramException::Operation)
    );
}

#[test]
fn the_log_has_the_comparator_and_the_cpu_timer() {
    let file = std::env::temp_dir().join(format!("ferrite-signal-timer-{}", std::process::id()));
    let status = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "timed", "--ignored", "--test-threads=1"])
        .env("FERRITE_SIGNAL_LOG", &file)
        .status()
        .unwrap();
    let text = std::fs::read_to_string(&file);
    let _ = std::fs::remove_file(&file);
    assert!(status.success(), "the program failed");
    let text = text.expect("the log was written");
    let lines: Vec<&str> = text
        .lines()
        .map(|l| without_registers(l.trim_start().split_once(' ').unwrap().1))
        .collect();
    // Virtual time: a quarter of a microsecond (X'400') with each
    // instruction, after it. The comparator's condition arises when bits
    // 0-55 of the clock pass it: at X'2100' for X'2000'. The timer goes
    // negative one unit after zero.
    let expected = [
        "cpu 0 at 1 spt 00000000 003E8000 at 001000, clock 00000000 00000000, \
         negative in 1000.000 us, cr0 mask off",
        "cpu 0 at 2 sckc 00000000 00002000 at 001004, clock 00000000 00000400, \
         due in 1.812 us, cr0 mask on",
        "cpu 0 at 3 stckc 00000000 00002000 at 001008, clock 00000000 00000800, \
         due in 1.562 us, cr0 mask on",
        "cpu 0 at 4 stpt 00000000 003E7400 at 00100C, clock 00000000 00000C00, \
         negative in 999.250 us, cr0 mask off",
        "cpu 0 at 5 sckc 00000000 00000000 at 001010, clock 00000000 00001000, \
         condition pending, cr0 mask on",
        "cpu 0 at 6 wait psw 000A0000 00000EEE cr0 00000800; \
         pending in it: clock comparator; cpu 0: nothing",
    ];
    assert_eq!(lines, expected, "{text}");
}

#[test]
#[ignore = "run by the_log_has_the_comparator_and_the_cpu_timer, with the log on"]
fn timed() {
    let mem = MainStorage::new(64 * 1024);
    let put = |at: u64, b: &[u8]| mem.write(at, b).unwrap();
    // SPT X'200'; SCKC X'208'; STCKC X'210'; STPT X'218'; SCKC X'228';
    // LPSW X'220', a disabled wait.
    put(
        0x1000,
        &[
            0xB2, 0x08, 0x02, 0x00, 0xB2, 0x06, 0x02, 0x08, 0xB2, 0x07, 0x02, 0x10, 0xB2, 0x09,
            0x02, 0x18, 0xB2, 0x06, 0x02, 0x28, 0x82, 0x00, 0x02, 0x20,
        ],
    );
    // A thousand microseconds; two.
    put(0x200, &(1000u64 << 12).to_be_bytes());
    put(0x208, &(2u64 << 12).to_be_bytes());
    put(0x220, &[0x00, 0x0A, 0, 0, 0, 0, 0x0E, 0xEE]);
    put(0x228, &[0; 8]);
    let config = Configuration::new(1);
    let mut cpu = config.cpu(0);
    cpu.state = RunState::Operating;
    cpu.psw = Psw::from_bytes([0, 0, 0, 0, 0, 0, 0x10, 0x00]);
    cpu.cr[0] = 0x0000_0800;
    let (_, step) = cpu.run(&mem, 100);
    assert_eq!(step, Step::Wait);
}

#[test]
fn the_log_has_the_io_of_a_traced_device() {
    let file = std::env::temp_dir().join(format!("ferrite-signal-io-{}", std::process::id()));
    let status = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "traced_io", "--ignored", "--test-threads=1"])
        .env("FERRITE_SIGNAL_LOG", &file)
        .status()
        .unwrap();
    let text = std::fs::read_to_string(&file);
    let _ = std::fs::remove_file(&file);
    assert!(status.success(), "the program failed");
    let text = text.expect("the log was written");
    let lines: Vec<&str> = text
        .lines()
        .map(|l| without_registers(l.trim_start().split_once(' ').unwrap().1))
        .collect();
    // The traced device's SIO, the TIO that takes its ending (cc 1, the
    // CSW: channel end and device end, a residual count of 1), the SIO
    // again, and in the enabled wait the I/O interruption with the old
    // PSW; the untraced device's TIO has no line. Then the disabled wait
    // of the I/O new PSW.
    let expected = [
        "cpu 0 at 1 sio 00E at 001000: cc 0, psw 00000000 80001004 cr2 80000000",
        "cpu 0 at 2 tio 00E at 001004: cc 1, csw 000020080C000001, \
         psw 00000000 90001008 cr2 80000000",
        "cpu 0 at 4 sio 00E at 00100C: cc 0, psw 00000000 80001010 cr2 80000000",
        "cpu 0 at 5 wait psw 80020000 80001020 cr0 00000000; \
         pending in it: clock comparator, CPU timer; cpu 0: nothing",
        "cpu 0 at 5 io 00E, csw 000020080C000001, old psw 80020000 80001020 cr2 80000000",
        "cpu 0 at 5 wait psw 00020000 80000EEE cr0 00000000; \
         pending in it: clock comparator, CPU timer; cpu 0: nothing",
    ];
    assert_eq!(lines, expected, "{text}");
}

/// A device that ends each command at once with channel end and device
/// end.
struct Ready;

impl ferrite_ccw::Device for Ready {
    fn execute(&mut self, _: u8, _: &mut dyn ferrite_ccw::DataTransfer) -> u8 {
        0x0C
    }
}

#[test]
#[ignore = "run by the_log_has_the_io_of_a_traced_device, with the log on"]
fn traced_io() {
    let mem = MainStorage::new(64 * 1024);
    let put = |at: u64, b: &[u8]| mem.write(at, b).unwrap();
    // SIO X'00E', TIO X'00E', TIO X'00F', SIO X'00E', LPSW X'F00'.
    put(
        0x1000,
        &[
            0x9C, 0x00, 0x00, 0x0E, 0x9D, 0x00, 0x00, 0x0E, 0x9D, 0x00, 0x00, 0x0F, 0x9C, 0x00,
            0x00, 0x0E, 0x82, 0x00, 0x0F, 0x00,
        ],
    );
    // An enabled wait (BC mode, channel 0); the I/O new PSW a disabled
    // wait. The CAW and a write of one byte, SLI.
    put(0xF00, &[0x80, 0x02, 0, 0, 0, 0, 0x10, 0x20]);
    put(0x78, &[0x00, 0x02, 0, 0, 0, 0, 0x0E, 0xEE]);
    put(0x48, &[0, 0, 0x20, 0x00]);
    put(0x2000, &[0x01, 0x00, 0x30, 0x00, 0x20, 0x00, 0x00, 0x01]);
    let config = Configuration::new(1);
    let mut cpu = config.cpu(0);
    cpu.io.trace([0x00E]);
    for address in [0x00E, 0x00F] {
        cpu.io.attach(
            address,
            ferrite_arch_s370::ChannelType::ByteMultiplexer,
            Box::new(Ready),
        );
    }
    cpu.state = RunState::Operating;
    cpu.psw = Psw::from_bytes([0, 0, 0, 0, 0, 0, 0x10, 0x00]);
    cpu.cr[2] = 0x8000_0000;
    let mut steps = vec![];
    for _ in 0..40 {
        let step = cpu.step(&mem);
        let done = step == Step::Wait && cpu.psw.address == 0xEEE;
        steps.push(step);
        if done {
            break;
        }
    }
    assert_eq!(steps.last(), Some(&Step::Wait), "{steps:?}");
}

/// With the storage-key 4K-byte block (D189) a key change of a 4K block is
/// logged for both of its 2K blocks: SSK and RRB with CR0 bit 7 on, then
/// SSKE and RRBE, all through the second 2K block.
#[test]
fn the_log_has_both_keys_of_a_4k_block() {
    let file = std::env::temp_dir().join(format!("ferrite-signal-keys-{}", std::process::id()));
    let status = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "keys_4k", "--ignored", "--test-threads=1"])
        .env("FERRITE_SIGNAL_LOG", &file)
        .status()
        .unwrap();
    let text = std::fs::read_to_string(&file);
    let _ = std::fs::remove_file(&file);
    assert!(status.success(), "the program failed");
    let text = text.expect("the log was written");
    let lines: Vec<&str> = text
        .lines()
        .map(|l| l.trim_start().split_once(' ').unwrap().1)
        .filter(|l| l.contains(" key "))
        .collect();
    let expected = [
        "cpu 0 at 1 ssk 00003000 key 00 to 34 at 001000",
        "cpu 0 at 1 ssk 00003800 key 00 to 34 at 001000",
        "cpu 0 at 2 rrb 00003000 key 34 to 30 at 001002",
        "cpu 0 at 2 rrb 00003800 key 34 to 30 at 001002",
        "cpu 0 at 3 sske 00003000 key 30 to 56 at 001006",
        "cpu 0 at 3 sske 00003800 key 30 to 56 at 001006",
        "cpu 0 at 4 rrbe 00003000 key 56 to 52 at 00100A",
        "cpu 0 at 4 rrbe 00003800 key 56 to 52 at 00100A",
    ];
    assert_eq!(lines, expected, "{text}");
}

#[test]
#[ignore = "run by the_log_has_both_keys_of_a_4k_block"]
fn keys_4k() {
    let mem = MainStorage::new(64 * 1024);
    let put = |at: u64, b: &[u8]| mem.write(at, b).unwrap();
    // SSK 4,5; RRB 0(5); SSKE 6,5; RRBE 0,5; X'0000'.
    put(
        0x1000,
        &[
            0x08, 0x45, 0xB2, 0x13, 0x50, 0x00, 0xB2, 0x2B, 0x00, 0x65, 0xB2, 0x2A, 0x00, 0x05,
            0x00, 0x00,
        ],
    );
    // The program new PSW: a disabled wait.
    put(104, &[0x00, 0x02, 0, 0, 0, 0, 0x0E, 0xEE]);
    let config = Configuration::new(1);
    let mut cpu = config.cpu(0);
    cpu.facilities.insert(
        ferrite_arch_s370::S370_FACILITIES
            .iter()
            .find(|f| f.id == "storage-key-4k-byte-block")
            .unwrap()
            .index,
    );
    cpu.state = RunState::Operating;
    cpu.cr[0] = 0x0100_0000;
    cpu.psw = Psw::from_bytes([0, 0, 0, 0, 0, 0, 0x10, 0x00]);
    cpu.clock_comparator = u64::MAX;
    cpu.cpu_timer = 1 << 62;
    cpu.gpr[4] = 0x34;
    cpu.gpr[5] = 0x3800;
    cpu.gpr[6] = 0x56;
    let (_, step) = cpu.run(&mem, 100);
    assert_eq!(
        step,
        Step::ProgramInterruption(ferrite_arch_s370::ProgramException::Operation)
    );
}

/// The log of [`windowed`] with windows of three instructions, from the
/// time `from` (`FERRITE_SIGNAL_FROM`) if given, after the external
/// interruptions `after` (`FERRITE_SIGNAL_STEPS_AFTER`) if given: its
/// lines without the time and the registers.
fn windowed_log(from: Option<&str>, after: Option<&str>) -> Vec<String> {
    // A file for each call: two tests ask for the same window at the same
    // time.
    static CALLS: AtomicU32 = AtomicU32::new(0);
    let file = std::env::temp_dir().join(format!(
        "ferrite-signal-steps-{}-{}",
        std::process::id(),
        CALLS.fetch_add(1, Ordering::Relaxed)
    ));
    let mut command = Command::new(std::env::current_exe().unwrap());
    command
        .args(["--exact", "windowed", "--ignored", "--test-threads=1"])
        .env("FERRITE_SIGNAL_LOG", &file)
        .env("FERRITE_SIGNAL_STEPS", "3");
    if let Some(from) = from {
        command.env("FERRITE_SIGNAL_FROM", from);
    }
    if let Some(after) = after {
        command.env("FERRITE_SIGNAL_STEPS_AFTER", after);
    }
    let status = command.status().unwrap();
    let text = std::fs::read_to_string(&file);
    let _ = std::fs::remove_file(&file);
    assert!(status.success(), "the program failed");
    let text = text.expect("the log was written");
    text.lines()
        .map(|l| without_registers(l.trim_start().split_once(' ').unwrap().1).to_string())
        .collect()
}

#[test]
fn the_log_has_a_window_of_steps_after_a_signal() {
    let lines = windowed_log(None, None);
    // CPU 0's window of three after its first emergency signal: the ST
    // (its store at a real address), the second SIGNAL PROCESSOR, which
    // opens the window anew, and three more: the LA (the register it
    // changed), the CR (cc 1) and the first LR; not the second LR nor the
    // LPSW. CPU 1's window after the emergency signal: its handler's ST,
    // MVC (a store at a real address under the prefix of X'4000', and the
    // six bytes of SS format) and L; not the LPSW. No window after the
    // interrupt key's external interruption, which is not a signal.
    let expected = [
        "cpu 1 at 1 wait psw 010A0000 00000000 cr0 00006040; pending in it: nothing; \
         cpu 0: nothing; cpu 1: nothing",
        "cpu 0 at 2 sigp 03 emergency signal to cpu 1 at 001002: cc 0, psw 00080000 00001006",
        "cpu 0 at 3 step 001006 50300200: cc 0, store at real 000200",
        "cpu 0 at 4 sigp 03 emergency signal to cpu 1 at 00100A: cc 0, psw 00080000 0000100E",
        "cpu 0 at 4 step 00100A AE230003: cc 0",
        "cpu 0 at 5 step 00100E 41660001: cc 0, r6 00000001",
        "cpu 0 at 6 step 001012 1964: cc 1",
        "cpu 0 at 7 step 001014 1811: cc 1",
        "cpu 0 at 9 wait psw 000A0000 00000EEE cr0 00000000; pending in it: nothing; \
         cpu 0: nothing; cpu 1: emergency signal from cpu 0",
        "cpu 1 at 1 external 1201 from cpu 0, old psw 010A0000 00000000",
        "cpu 1 at 2 step 002008 50700300: cc 0, store at real 000300",
        "cpu 1 at 3 step 00200C D20304000300: cc 0, store at real 000400",
        "cpu 1 at 4 step 002012 58800400: cc 0, r8 12345678",
        "cpu 1 at 5 wait psw 010A0000 00000000 cr0 00006040; pending in it: nothing; \
         cpu 0: nothing; cpu 1: nothing",
        "cpu 1 at 5 external 0040, old psw 010A0000 00000000",
        "cpu 1 at 9 wait psw 010A0000 00000000 cr0 00006040; pending in it: nothing; \
         cpu 0: nothing; cpu 1: nothing",
    ];
    assert_eq!(lines, expected);
    // From the time of FERRITE_SIGNAL_FROM: at once, the same lines after
    // the one of the beginning, which CPU 1 writes after its first
    // instruction.
    let lines = windowed_log(Some("0"), None);
    assert_eq!(
        lines[0],
        "cpu 1 at 1 from here the watch and the windows (FERRITE_SIGNAL_FROM)"
    );
    assert_eq!(lines[1..], expected);
    // A time that does not come in the run: no window.
    let lines = windowed_log(Some("1000"), None);
    let unwindowed: Vec<&str> = expected
        .into_iter()
        .filter(|l| !l.contains(" step "))
        .collect();
    assert_eq!(lines, unwindowed);
}

#[test]
fn the_interruptions_that_open_a_window_are_chosen() {
    // FERRITE_SIGNAL_STEPS_AFTER naming the interrupt key's code alone:
    // CPU 0's windows after its SIGNAL PROCESSORs as before; no window
    // after CPU 1's emergency signal, and one of three after its
    // interrupt key: the handler's ST, MVC and L (whose register is
    // unchanged), not the LPSW.
    let lines = windowed_log(None, Some("0040"));
    let cpu1: Vec<&str> = lines
        .iter()
        .map(String::as_str)
        .filter(|l| l.starts_with("cpu 1 "))
        .collect();
    assert_eq!(
        cpu1,
        [
            "cpu 1 at 1 wait psw 010A0000 00000000 cr0 00006040; pending in it: nothing; \
             cpu 0: nothing; cpu 1: nothing",
            "cpu 1 at 1 external 1201 from cpu 0, old psw 010A0000 00000000",
            "cpu 1 at 5 wait psw 010A0000 00000000 cr0 00006040; pending in it: nothing; \
             cpu 0: nothing; cpu 1: nothing",
            "cpu 1 at 5 external 0040, old psw 010A0000 00000000",
            "cpu 1 at 6 step 002008 50700300: cc 0, store at real 000300",
            "cpu 1 at 7 step 00200C D20304000300: cc 0, store at real 000400",
            "cpu 1 at 8 step 002012 58800400: cc 0",
            "cpu 1 at 9 wait psw 010A0000 00000000 cr0 00006040; pending in it: nothing; \
             cpu 0: nothing; cpu 1: nothing",
        ]
    );
    let cpu0 = |lines: &[String]| -> Vec<String> {
        lines
            .iter()
            .filter(|l| l.starts_with("cpu 0 "))
            .cloned()
            .collect()
    };
    let default = windowed_log(None, None);
    assert_eq!(cpu0(&lines), cpu0(&default), "CPU 0's lines as before");
    // An empty list: no interruption opens one, the SIGNAL PROCESSORs
    // still do. One that does not parse leaves the default.
    let lines = windowed_log(None, Some(""));
    assert!(!lines.iter().any(|l| l.contains(" step 00200")));
    assert_eq!(cpu0(&lines), cpu0(&default));
    assert_eq!(windowed_log(None, Some("12O1")), default);
}

#[test]
#[ignore = "run by the_log_has_a_window_of_steps_after_a_signal, with the log on"]
fn windowed() {
    let mem = MainStorage::new(64 * 1024);
    let put = |at: u64, b: &[u8]| mem.write(at, b).unwrap();
    // CPU 0 at X'1000': LR 1,1; SIGP 2,3 emergency signal; ST 3,X'200';
    // the SIGP again; LA 6,1(6); CR 6,4; LR 1,1 twice; LPSW X'20'(12), a
    // disabled wait.
    put(
        0x1000,
        &[
            0x18, 0x11, 0xAE, 0x23, 0x00, 0x03, 0x50, 0x30, 0x02, 0x00, 0xAE, 0x23, 0x00,
            0x03, //
            0x41, 0x66, 0x00, 0x01, 0x19, 0x64, 0x18, 0x11, 0x18, 0x11, 0x82, 0x00, 0xC0, 0x20,
        ],
    );
    put(0x1020, &[0x00, 0x0A, 0, 0, 0, 0, 0x0E, 0xEE]);
    // CPU 1 at X'2000': LPSW X'20'(12), an enabled wait; its external
    // handler at X'2008': ST 7,X'300'; MVC X'400'(4),X'300'; L 8,X'400';
    // the LPSW again.
    put(0x2000, &[0x82, 0x00, 0xC0, 0x20]);
    put(
        0x2008,
        &[
            0x50, 0x70, 0x03, 0x00, 0xD2, 0x03, 0x04, 0x00, 0x03, 0x00, 0x58, 0x80, 0x04, 0x00,
            0x82, 0x00, 0xC0, 0x20,
        ],
    );
    put(0x2020, &[0x01, 0x0A, 0, 0, 0, 0, 0, 0]);
    // CPU 1's external new PSW to the handler, disabled.
    put(PREFIX_1 + 88, &[0x00, 0x08, 0, 0, 0, 0, 0x20, 0x08]);
    let config = Configuration::new(2);
    let mut cpu0 = config.cpu(0);
    let mut cpu1 = config.cpu(1);
    for (cpu, at) in [(&mut cpu0, 0x10u8), (&mut cpu1, 0x20)] {
        cpu.state = RunState::Operating;
        cpu.psw = Psw::from_bytes([0, 0x08, 0, 0, 0, 0, at, 0x00]);
        cpu.gpr[12] = u32::from(at) << 8;
        cpu.clock_comparator = u64::MAX;
        cpu.cpu_timer = 1 << 62;
    }
    cpu0.gpr[3] = 1;
    cpu0.gpr[4] = 2;
    cpu1.gpr[7] = 0x1234_5678;
    cpu1.prefix = PREFIX_1 as u32;
    // CPU 1: the emergency-signal, external-call and interrupt-key
    // subclasses.
    cpu1.cr[0] = 0x0000_6040;
    cpu0.cr[0] = 0;
    assert_eq!(cpu1.step(&mem), Step::Executed);
    // CPU 0 in a run, which steps in its windows.
    assert_eq!(cpu0.run(&mem, 100).1, Step::Wait);
    let mut steps = vec![];
    for _ in 0..6 {
        steps.push(cpu1.step(&mem));
    }
    assert_eq!(
        steps,
        [
            Step::ExternalInterruption(0x1201),
            Step::Executed,
            Step::Executed,
            Step::Executed,
            Step::Executed,
            Step::Wait
        ]
    );
    // The handler's stores, under CPU 1's prefix.
    assert_eq!(mem.read_u32(PREFIX_1 + 0x400).unwrap(), 0x1234_5678);
    // The interrupt key: the handler again.
    cpu1.interrupt_key_pending = true;
    let mut steps = vec![];
    for _ in 0..6 {
        steps.push(cpu1.step(&mem));
    }
    assert_eq!(
        steps,
        [
            Step::ExternalInterruption(0x0040),
            Step::Executed,
            Step::Executed,
            Step::Executed,
            Step::Executed,
            Step::Wait
        ]
    );
}

/// The log of [`watched_from`] with the time `from`
/// (`FERRITE_SIGNAL_FROM`): its lines without the time.
fn watched_from_log(from: &str) -> Vec<String> {
    let file =
        std::env::temp_dir().join(format!("ferrite-signal-from-{}-{from}", std::process::id()));
    let status = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "watched_from", "--ignored", "--test-threads=1"])
        .env("FERRITE_SIGNAL_LOG", &file)
        .env("FERRITE_SIGNAL_WATCH", "3008")
        .env("FERRITE_SIGNAL_FROM", from)
        .status()
        .unwrap();
    let text = std::fs::read_to_string(&file);
    let _ = std::fs::remove_file(&file);
    assert!(status.success(), "the program failed");
    let text = text.expect("the log was written");
    text.lines()
        .map(|l| l.trim_start().split_once(' ').unwrap().1.to_string())
        .collect()
}

#[test]
fn the_watch_begins_at_the_time_given() {
    // The time comes after the first instruction, whose fetch of the word
    // is not watched (and made the access cache's entry for its block):
    // the second one's is, with the entry dropped.
    assert_eq!(
        watched_from_log("0"),
        [
            "cpu 0 at 1 from here the watch and the windows (FERRITE_SIGNAL_FROM)",
            "cpu 0 at 1 fetch at 003008 (absolute 00003008) by the instruction at 001004: \
             word 11223344",
        ]
    );
    // A time that does not come in the run: no watch.
    assert!(watched_from_log("1000").is_empty());
}

#[test]
#[ignore = "run by the_watch_begins_at_the_time_given, with the log on"]
fn watched_from() {
    let mem = MainStorage::new(64 * 1024);
    let put = |at: u64, b: &[u8]| mem.write(at, b).unwrap();
    // L 1,8(12) twice, R12 X'3000', each in a run of its own.
    put(0x1000, &[0x58, 0x10, 0xC0, 0x08, 0x58, 0x10, 0xC0, 0x08]);
    put(0x3008, &[0x11, 0x22, 0x33, 0x44]);
    let config = Configuration::new(1);
    let mut cpu = config.cpu(0);
    cpu.state = RunState::Operating;
    cpu.psw = Psw::from_bytes([0, 0x08, 0, 0, 0, 0, 0x10, 0x00]);
    cpu.gpr[12] = 0x3000;
    cpu.clock_comparator = u64::MAX;
    cpu.cpu_timer = 1 << 62;
    assert_eq!(cpu.run(&mem, 1), (1, Step::Executed));
    assert_eq!(cpu.run(&mem, 1), (1, Step::Executed));
    assert_eq!(cpu.gpr[1], 0x1122_3344);
}

/// The log of [`ringed`] with rings of `kept` entries
/// (`FERRITE_SIGNAL_RING`) written at the time `at`
/// (`FERRITE_SIGNAL_RING_AT`): its lines without the time and the
/// registers.
fn ringed_log(kept: &str, at: &str) -> Vec<String> {
    ringed_with(kept, Some(at), None)
}

/// The log of [`ringed`] with rings of `kept` entries, written at the
/// time `at` if given, and once a file exists if `when` is given
/// (`FERRITE_SIGNAL_RING_WHEN`): made before the program if true, by the
/// program while CPU 0 waits if false.
fn ringed_with(kept: &str, at: Option<&str>, when: Option<bool>) -> Vec<String> {
    let name = format!(
        "ferrite-signal-ring-{}-{kept}-{}-{when:?}",
        std::process::id(),
        at.unwrap_or("none")
    );
    let file = std::env::temp_dir().join(&name);
    let made = std::env::temp_dir().join(format!("{name}-when"));
    let mut command = Command::new(std::env::current_exe().unwrap());
    command
        .args(["--exact", "ringed", "--ignored", "--test-threads=1"])
        .env("FERRITE_SIGNAL_LOG", &file)
        .env("FERRITE_SIGNAL_RING", kept);
    if let Some(at) = at {
        command.env("FERRITE_SIGNAL_RING_AT", at);
    }
    if let Some(before) = when {
        let _ = std::fs::remove_file(&made);
        if before {
            std::fs::write(&made, b"").unwrap();
        }
        command.env("FERRITE_SIGNAL_RING_WHEN", &made);
    }
    let status = command.status().unwrap();
    let text = std::fs::read_to_string(&file);
    let _ = std::fs::remove_file(&file);
    let _ = std::fs::remove_file(&made);
    assert!(status.success(), "the program failed");
    let text = text.expect("the log was written");
    text.lines()
        .map(|l| without_registers(l.trim_start().split_once(' ').unwrap().1).to_string())
        .collect()
}

#[test]
fn the_log_has_the_rings_of_the_cpus() {
    // The lines of the log alone.
    let log = [
        "cpu 1 at 1 wait psw 010A0000 00000000 cr0 00006040; pending in it: nothing; \
         cpu 0: nothing; cpu 1: nothing",
        "cpu 0 at 2 sigp 03 emergency signal to cpu 1 at 001002: cc 0, psw 00080000 00001006",
        "cpu 0 at 5 wait psw 000A0000 00000EEE cr0 00000000; pending in it: nothing; \
         cpu 0: nothing; cpu 1: emergency signal from cpu 0",
        "cpu 1 at 1 external 1201 from cpu 0, old psw 010A0000 00000000",
        "cpu 1 at 3 wait psw 010A0000 00000000 cr0 00006040; pending in it: nothing; \
         cpu 0: nothing; cpu 1: nothing",
    ];
    // Each CPU writes its ring at its first step without an instruction:
    // CPU 0 in the wait, CPU 1 at its interruption. CPU 0's has its runs'
    // instructions, its steps' and the marks between them, each with its
    // count; the EXECUTE of the LPSW, which the run's handler leaves to
    // the run's end, once.
    let ring_0 = [
        "cpu 0 at 1 ring 001000",
        "cpu 0 at 2 ring 001002",
        "cpu 0 at 2 ring sigp 03 to cpu 1: cc 0",
        "cpu 0 at 3 ring 001006",
        "cpu 0 at 3 ring svc 05",
        "cpu 0 at 4 ring 001100",
        "cpu 0 at 5 ring 001104",
        "cpu 0 at 5 ring wait, psw address 000EEE",
    ];
    let ring_1 = [
        "cpu 1 at 1 ring: the last 3 entries, 1 of them instructions",
        "cpu 1 at 1 ring 002000",
        "cpu 1 at 1 ring wait, psw address 000000",
        "cpu 1 at 1 ring external 1201 from cpu 0",
    ];
    let with = |head: &str, ring_0: &[&str]| -> Vec<String> {
        let mut lines: Vec<&str> = log[..3].to_vec();
        lines.push(head);
        lines.extend(ring_0);
        lines.push(log[3]);
        lines.extend(ring_1);
        lines.push(log[4]);
        lines.into_iter().map(String::from).collect()
    };
    assert_eq!(
        ringed_log("16", "0"),
        with(
            "cpu 0 at 5 ring: the last 8 entries, 5 of them instructions",
            &ring_0
        )
    );
    // A ring of three keeps the last three entries, with their counts.
    assert_eq!(
        ringed_log("3", "0"),
        with(
            "cpu 0 at 5 ring: the last 3 entries, 2 of them instructions",
            &ring_0[5..]
        )
    );
    // A time that does not come in the run: no ring is written.
    assert_eq!(ringed_log("16", "1000"), log);
    // The file of FERRITE_SIGNAL_RING_WHEN there from the start: as at
    // the time zero. Made while CPU 0 waits, after it looked for it: CPU
    // 1 writes its ring at its next look, its interruption; CPU 0, which
    // does not look again, none.
    assert_eq!(ringed_with("16", None, Some(true)), ringed_log("16", "0"));
    let mut lines: Vec<String> = log[..4].iter().map(|l| l.to_string()).collect();
    lines.extend(ring_1.iter().map(|l| l.to_string()));
    lines.push(log[4].to_string());
    assert_eq!(ringed_with("16", None, Some(false)), lines);
    // A time that does not come does not keep the file from asking.
    assert_eq!(ringed_with("16", Some("1000"), Some(false)), lines);
}

#[test]
#[ignore = "run by the_log_has_the_rings_of_the_cpus, with the log on"]
fn ringed() {
    let mem = MainStorage::new(64 * 1024);
    let put = |at: u64, b: &[u8]| mem.write(at, b).unwrap();
    // CPU 0 at X'1000': LR 1,1; SIGP 2,3 emergency signal; SVC 5. Its SVC
    // new PSW to X'1100': LA 6,1(6); EX 0,X'108'(12) of the LPSW
    // X'20'(12) at X'1108', a disabled wait.
    put(0x1000, &[0x18, 0x11, 0xAE, 0x23, 0x00, 0x03, 0x0A, 0x05]);
    put(96, &[0x00, 0x08, 0, 0, 0, 0, 0x11, 0x00]);
    put(
        0x1100,
        &[
            0x41, 0x66, 0x00, 0x01, 0x44, 0x00, 0xC1, 0x08, 0x82, 0x00, 0xC0, 0x20,
        ],
    );
    put(0x1020, &[0x00, 0x0A, 0, 0, 0, 0, 0x0E, 0xEE]);
    // CPU 1 at X'2000': LPSW X'20'(12), an enabled wait; its external
    // handler at X'2008': LR 1,1; the LPSW again.
    put(0x2000, &[0x82, 0x00, 0xC0, 0x20]);
    put(0x2008, &[0x18, 0x11, 0x82, 0x00, 0xC0, 0x20]);
    put(0x2020, &[0x01, 0x0A, 0, 0, 0, 0, 0, 0]);
    put(PREFIX_1 + 88, &[0x00, 0x08, 0, 0, 0, 0, 0x20, 0x08]);
    let config = Configuration::new(2);
    let mut cpu0 = config.cpu(0);
    let mut cpu1 = config.cpu(1);
    for (cpu, at) in [(&mut cpu0, 0x10u8), (&mut cpu1, 0x20)] {
        cpu.state = RunState::Operating;
        cpu.psw = Psw::from_bytes([0, 0x08, 0, 0, 0, 0, at, 0x00]);
        cpu.gpr[12] = u32::from(at) << 8;
        cpu.clock_comparator = u64::MAX;
        cpu.cpu_timer = 1 << 62;
    }
    cpu0.gpr[3] = 1;
    cpu1.prefix = PREFIX_1 as u32;
    cpu1.cr[0] = 0x0000_6040;
    cpu0.cr[0] = 0;
    assert_eq!(cpu1.step(&mem), Step::Executed);
    // CPU 0 in runs.
    assert_eq!(cpu0.run(&mem, 100), (3, Step::SupervisorCall(5)));
    assert_eq!(cpu0.run(&mem, 100).1, Step::Wait);
    assert_eq!(cpu0.gpr[6], 1);
    // The file of FERRITE_SIGNAL_RING_WHEN, if it names one that is not
    // there yet, made now: after CPU 0 looked for it in its wait, and
    // longer before CPU 1's next look than a look waits for the next.
    // One there from the start CPU 0 found, and CPU 1 looks at once.
    if let Some(path) = std::env::var_os("FERRITE_SIGNAL_RING_WHEN")
        && !std::fs::exists(&path).unwrap()
    {
        std::fs::write(path, b"").unwrap();
        std::thread::sleep(std::time::Duration::from_millis(300));
    }
    let mut steps = vec![];
    for _ in 0..4 {
        steps.push(cpu1.step(&mem));
    }
    assert_eq!(
        steps,
        [
            Step::ExternalInterruption(0x1201),
            Step::Executed,
            Step::Executed,
            Step::Wait
        ]
    );
}
