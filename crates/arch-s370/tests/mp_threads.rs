//! Two CPUs of one configuration, each on a thread of its own, on the same
//! storage: what they update with an interlocked update stays whole
//! (GA22-7000-10 p. 5-29), and a TEST AND SET lock keeps their
//! noninterlocked updates apart (p. 5-30, programming notes 1 and 2). A
//! running CPU takes an external call or a stop order from the other
//! within its run (D53), and does not go far on while the other's thread
//! is not run (D96). A running CPU sees a storage key that the other set
//! within its run, and the TLB purge of the other's IPTE; a store after
//! the other's SET STORAGE KEY, as the CPU observes it, finds the new key
//! at once.

use std::io::{self, Write};
use std::num::NonZeroUsize;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use ferrite_arch_s370::{Configuration, Cpu, HostClock, ProgramException, Psw, Step, Waits};
use ferrite_mem::{MainStorage, StorageKey};

/// The times each CPU counts.
const TIMES: u32 = 200_000;

/// The program's base register R11 (code at X'1000') and R12 (data at
/// X'3000'), above the prefix areas, so that both CPUs address the same
/// absolute locations.
const CODE: u32 = 0x1000;
const DATA: u32 = 0x3000;

/// A disabled wait PSW (BC mode) at X'1020', where each program ends.
const WAIT: [u8; 8] = [0x00, 0x02, 0, 0, 0, 0, 0, 0];

/// The instructions a CPU may execute before the test fails: far more
/// than the counting takes, even with the other CPU holding the lock.
const LIMIT: u64 = 400_000_000;

/// Runs `program` on two CPUs at once, each on a thread of its own with
/// its own prefix, until each is in the disabled wait; returns storage.
fn run_on_two_cpus(program: &[u8]) -> Arc<MainStorage> {
    let mem = Arc::new(MainStorage::new(64 * 1024));
    mem.write(u64::from(CODE), program).unwrap();
    mem.write(u64::from(CODE) + 0x20, &WAIT).unwrap();
    let config = Configuration::new(2);
    let threads: Vec<_> = (0..2u16)
        .map(|address| {
            let (config, mem) = (config.clone(), Arc::clone(&mem));
            thread::spawn(move || {
                let mut cpu = config.cpu(address);
                cpu.prefix = 0x4000 * u32::from(address + 1);
                cpu.psw = Psw::from_bytes([0, 0, 0, 0, 0, 0, 0x10, 0x00]);
                cpu.gpr[3] = TIMES;
                cpu.gpr[11] = CODE;
                cpu.gpr[12] = DATA;
                let mut executed = 0;
                loop {
                    match cpu.run(&mem, 100_000) {
                        (n, Step::Executed) => executed += n,
                        (_, Step::Wait) => break,
                        (_, step) => panic!("CPU {address}: {step:?} at {:?}", cpu.psw),
                    }
                    assert!(executed < LIMIT, "CPU {address} did not finish");
                }
            })
        })
        .collect();
    for t in threads {
        t.join().unwrap();
    }
    mem
}

#[test]
fn compare_and_swap_loses_no_count() {
    let program = [
        0x58, 0x10, 0xC0, 0x00, //       L     1,0(,12)       the count
        0x41, 0x21, 0x00, 0x01, //  +4   LA    2,1(1)         plus one
        0xBA, 0x12, 0xC0, 0x00, //       CS    1,2,0(12)
        0x47, 0x40, 0xB0, 0x04, //       BC    4,4(,11)       changed: again
        0x18, 0x12, //                   LR    1,2
        0x46, 0x30, 0xB0, 0x04, //       BCT   3,4(,11)
        0x82, 0x00, 0xB0, 0x20, //       LPSW  X'20'(11)      wait
    ];
    let mem = run_on_two_cpus(&program);
    assert_eq!(mem.read_u32(u64::from(DATA)).unwrap(), 2 * TIMES);
}

#[test]
fn a_test_and_set_lock_keeps_the_updates_apart() {
    let program = [
        0x93, 0x00, 0xC0, 0x08, //       TS    8(12)          the lock
        0x47, 0x40, 0xB0, 0x00, //       BC    4,0(,11)       held: again
        0x58, 0x10, 0xC0, 0x0C, //       L     1,12(,12)      the count
        0x41, 0x11, 0x00, 0x01, //       LA    1,1(1)
        0x50, 0x10, 0xC0, 0x0C, //       ST    1,12(,12)
        0x92, 0x00, 0xC0, 0x08, //       MVI   8(12),0        unlocked
        0x46, 0x30, 0xB0, 0x00, //       BCT   3,0(,11)
        0x82, 0x00, 0xB0, 0x20, //       LPSW  X'20'(11)      wait
    ];
    let mem = run_on_two_cpus(&program);
    assert_eq!(mem.read_u32(u64::from(DATA) + 12).unwrap(), 2 * TIMES);
    assert_eq!(mem.read_u8(u64::from(DATA) + 8).unwrap(), 0);
}

/// A CPU stores into an instruction and then sets a flag; the other,
/// which executes that instruction all the while, executes it once more
/// when it has found the flag with COMPARE AND SWAP, a serializing
/// instruction: as it was stored, not as the CPU had it before
/// (GA22-7000-10 pp. 5-26, 5-27 and 5-33). The instruction is stored
/// twice in a row (`stores`), so that the other CPU fetches it or keeps
/// it again after the first store while the second comes. It is at two
/// places, taken in turn by the rounds: a CPU no more keeps an
/// instruction that it finds written again and again, and the two
/// places, X'80' apart, are one among those it remembers as written, so
/// that it takes neither for such an instruction. How often the
/// instruction was not executed as stored.
fn executed_not_as_stored(stores: [[u8; 4]; 2]) -> u32 {
    let mem = Arc::new(MainStorage::new(64 * 1024));
    // CPU 1, the one that stores, at X'1040'; R3 counts the rounds.
    let [first, second] = stores;
    let storing = [
        [0x41, 0x30, 0x00, 0x01], //     LA    3,1
        first,                    //                  +44   the two stores
        second,
        [0x50, 0x30, 0xC0, 0x00], //     ST    3,0(,12)       the flag
    ]
    .concat();
    let rest = [
        0x55, 0x30, 0xC0, 0x04, // +50   CL    3,4(,12)       seen?
        0x47, 0x70, 0xB0, 0x50, //       BC    7,X'50'(,11)
        0x57, 0xA0, 0xC0, 0x10, //       X     10,16(,12)     the other place
        0x41, 0x30, 0x30, 0x01, //       LA    3,1(,3)
        0x15, 0x36, //                   CLR   3,6
        0x47, 0x40, 0xB0, 0x44, //       BC    4,X'44'(,11)
        0x82, 0x00, 0xB0, 0x20, //       LPSW  X'20'(11)      wait
    ];
    // CPU 0, the one that executes, at X'1800'.
    let executing = [
        0x41, 0x30, 0x00, 0x01, //       LA    3,1
        0x05, 0xEA, //             +4    BALR  14,10          the instruction
        0x18, 0x03, //                   LR    0,3
        0xBA, 0x00, 0xC0, 0x00, //       CS    0,0,0(12)      the flag of the round?
        0x47, 0x70, 0x90, 0x04, //       BC    7,4(,9)        not yet
        0x05, 0xEA, //                   BALR  14,10          the instruction, as stored
        0x41, 0x70, 0x00, 0xFF, //       LA    7,255
        0x14, 0x73, //                   NR    7,3
        0x19, 0x57, //                   CR    5,7
        0x47, 0x80, 0x90, 0x2A, //       BC    8,X'2A'(,9)
        0x58, 0x80, 0xC0, 0x08, //       L     8,8(,12)       not as stored: counted
        0x41, 0x80, 0x80, 0x01, //       LA    8,1(,8)
        0x50, 0x80, 0xC0, 0x08, //       ST    8,8(,12)
        0x57, 0xA0, 0xC0, 0x10, // +2A   X     10,16(,12)     the other place
        0x50, 0x30, 0xC0, 0x04, //       ST    3,4(,12)       seen
        0x41, 0x30, 0x30, 0x01, //       LA    3,1(,3)
        0x15, 0x36, //                   CLR   3,6
        0x47, 0x40, 0x90, 0x04, //       BC    4,4(,9)
        0x82, 0x00, 0xB0, 0x20, //       LPSW  X'20'(11)      wait
    ];
    mem.write(u64::from(CODE) + 0x20, &WAIT).unwrap();
    mem.write(
        u64::from(CODE) + 0x40,
        &[storing.as_slice(), &rest].concat(),
    )
    .unwrap();
    mem.write(0x1800, &executing).unwrap();
    // The instruction, at its two places: LA 5,0; and BCR 15,14 back.
    for place in [0x2000, 0x2080] {
        mem.write(place, &[0x41, 0x50, 0x00, 0x00, 0x07, 0xFE])
            .unwrap();
    }
    // What makes one place the other.
    mem.write_be::<4>(u64::from(DATA) + 16, 0x80).unwrap();
    store_and_execute(&mem)
}

/// The turns of the tests that run [`store_and_execute`].
static TURNS: Mutex<()> = Mutex::new(());

/// The rounds of [`store_and_execute`] where the host runs the two CPUs'
/// threads at once.
const STORE_ROUNDS: u32 = 200_000;

/// The rounds where the host has one processor: there the threads take
/// turns on it, and a round waits for the host to switch threads each
/// way (some 2.7 ms on the cloud host, so that [`STORE_ROUNDS`] would
/// take nine minutes a test). These still pass the instruction from one
/// CPU to the other again and again, at both places and with both
/// texts.
const STORE_ROUNDS_ON_ONE: u32 = 100;

/// The rounds of [`store_and_execute`] on this host, said on the test's
/// standard error (past the harness's capture) when they are the fewer.
fn store_rounds() -> u32 {
    let processors = thread::available_parallelism().map_or(1, NonZeroUsize::get);
    if processors >= 2 {
        return STORE_ROUNDS;
    }
    let _ = writeln!(
        io::stderr(),
        "mp_threads: one processor, so {STORE_ROUNDS_ON_ONE} rounds of store and \
         execute rather than {STORE_ROUNDS}"
    );
    STORE_ROUNDS_ON_ONE
}

/// Runs CPU 0 from X'1800', the one that executes, and CPU 1 from
/// X'1040', the one that stores, for [`store_rounds`] rounds (R6 one
/// more), until each is in the disabled wait: R9 the base of CPU 0's
/// program, R10 the place of the instruction, R11 and R12 those of the
/// code and data. How often CPU 0 executed the instruction not as stored
/// (the word at X'3008').
///
/// Each CPU waits for the other in every round, so the test's time is
/// the host's: a CPU whose thread shares a processor with the other's
/// spins until the host runs the other. The tests take turns, which
/// keeps their threads two rather than six, and a CPU that found the
/// round as before at the end of its slice yields its thread. A CPU
/// fails the test when the round stays as it is for `LIMIT` of its
/// instructions, not by its total, which on a busy host grows with
/// every wait.
fn store_and_execute(mem: &Arc<MainStorage>) -> u32 {
    let _turn = TURNS.lock().unwrap_or_else(PoisonError::into_inner);
    let rounds = store_rounds();
    let config = Configuration::new(2);
    let threads: Vec<_> = [0x1800u32, CODE + 0x40]
        .into_iter()
        .enumerate()
        .map(|(address, start)| {
            let (config, mem) = (config.clone(), Arc::clone(mem));
            thread::spawn(move || {
                let mut cpu = config.cpu(address as u16);
                cpu.prefix = 0x4000 * (address as u32 + 1);
                cpu.psw = Psw::from_bytes([0, 0, 0, 0, 0, 0, 0, 0]);
                cpu.psw.address = start;
                cpu.gpr[6] = rounds + 1;
                cpu.gpr[9] = 0x1800;
                cpu.gpr[10] = 0x2000;
                cpu.gpr[11] = CODE;
                cpu.gpr[12] = DATA;
                // The round CPU 0 has seen, and this CPU's instructions
                // since it changed.
                let (mut round, mut since) = (0, 0);
                loop {
                    match cpu.run(&mem, 100_000) {
                        (n, Step::Executed) => since += n,
                        (_, Step::Wait) => break,
                        (_, step) => panic!("CPU {address}: {step:?} at {:?}", cpu.psw),
                    }
                    let seen = mem.read_u32(u64::from(DATA) + 4).unwrap();
                    if seen == round {
                        thread::yield_now();
                    } else {
                        (round, since) = (seen, 0);
                    }
                    assert!(since < LIMIT, "CPU {address} stuck after round {round}");
                }
            })
        })
        .collect();
    for t in threads {
        t.join().unwrap();
    }
    assert_eq!(mem.read_u32(u64::from(DATA) + 4).unwrap(), rounds);
    mem.read_u32(u64::from(DATA) + 8).unwrap()
}

/// The text changes with each of the two stores: the other CPU, which
/// finds it changed after the first, fetches it and keeps it anew.
#[test]
fn an_instruction_stored_by_the_other_cpu_before_its_flag() {
    let stores = [
        [0x97, 0xFF, 0xA0, 0x03], //     XI    3(10),X'FF'    something else
        [0x42, 0x30, 0xA0, 0x03], //     STC   3,3(,10)       the round
    ];
    assert_eq!(executed_not_as_stored(stores), 0);
}

/// The first store leaves the text as it is: the other CPU, which finds
/// the instruction written and its text unchanged, keeps it again, while
/// the second store changes it.
#[test]
fn an_instruction_stored_as_it_is_and_then_changed_by_the_other_cpu() {
    let stores = [
        [0x97, 0x00, 0xA0, 0x03], //     XI    3(10),0        as it is
        [0x42, 0x30, 0xA0, 0x03], //     STC   3,3(,10)       the round
    ];
    assert_eq!(executed_not_as_stored(stores), 0);
}

/// As [`an_instruction_stored_by_the_other_cpu_before_its_flag`], the
/// two stores MOVE LONG's padding of 16 bytes, whose doublewords are
/// relaxed stores after a release fence (D191): the CPU that finds the
/// flag executes the text as padded, not as it was before nor a mix of
/// the two. The text is eight RR instructions of the pad byte, then BCR
/// 15,14: X'16' (OR 1,6) by the first padding; by the second X'07' (BCR
/// 0,7, R1 stays 0) or X'1A' (AR 1,10, R1 eight times the place's
/// address), the one other than at the place's round before.
#[test]
fn an_instruction_padded_by_the_other_cpu_before_its_flag() {
    let mem = Arc::new(MainStorage::new(64 * 1024));
    // CPU 1, the one that pads, at X'1040'; R3 counts the rounds.
    let padding = [
        0x41, 0x30, 0x00, 0x01, //       LA    3,1
        0x18, 0x4A, //             +44   LR    4,10           the place
        0x41, 0x50, 0x00, 0x10, //       LA    5,16
        0x58, 0x90, 0xC0, 0x18, //       L     9,24(,12)      X'16', no source
        0x0E, 0x48, //                   MVCL  4,8
        0x18, 0x4A, //                   LR    4,10
        0x41, 0x50, 0x00, 0x10, //       LA    5,16
        0x41, 0x90, 0x00, 0x02, //       LA    9,2
        0x14, 0x93, //                   NR    9,3
        0x89, 0x90, 0x00, 0x01, //       SLL   9,1
        0x58, 0x99, 0xC0, 0x1C, //       L     9,28(9,12)     X'07' or X'1A'
        0x0E, 0x48, //                   MVCL  4,8
        0x50, 0x30, 0xC0, 0x00, //       ST    3,0(,12)       the flag
        0x55, 0x30, 0xC0, 0x04, // +6A   CL    3,4(,12)       seen?
        0x47, 0x70, 0xB0, 0x6A, //       BC    7,X'6A'(,11)
        0x57, 0xA0, 0xC0, 0x10, //       X     10,16(,12)     the other place
        0x41, 0x30, 0x30, 0x01, //       LA    3,1(,3)
        0x15, 0x36, //                   CLR   3,6
        0x47, 0x40, 0xB0, 0x44, //       BC    4,X'44'(,11)
        0x82, 0x00, 0xB0, 0x20, //       LPSW  X'20'(11)      wait
    ];
    // CPU 0, the one that executes, at X'1800'.
    let executing = [
        0x41, 0x30, 0x00, 0x01, //       LA    3,1
        0x1B, 0x11, //             +4    SR    1,1
        0x05, 0xEA, //                   BALR  14,10          the text
        0x18, 0x03, //                   LR    0,3
        0xBA, 0x00, 0xC0, 0x00, //       CS    0,0,0(12)      the flag of the round?
        0x47, 0x70, 0x90, 0x04, //       BC    7,4(,9)        not yet
        0x1B, 0x11, //                   SR    1,1
        0x05, 0xEA, //                   BALR  14,10          the text, as padded
        0x41, 0x70, 0x00, 0x02, //       LA    7,2
        0x14, 0x73, //                   NR    7,3
        0x47, 0x80, 0x90, 0x26, //       BC    8,X'26'(,9)    X'07': R1 zero
        0x18, 0x7A, //                   LR    7,10
        0x89, 0x70, 0x00, 0x03, //       SLL   7,3            X'1A': eight places
        0x19, 0x17, //             +26   CR    1,7
        0x47, 0x80, 0x90, 0x38, //       BC    8,X'38'(,9)
        0x58, 0x80, 0xC0, 0x08, //       L     8,8(,12)       not as padded: counted
        0x41, 0x80, 0x80, 0x01, //       LA    8,1(,8)
        0x50, 0x80, 0xC0, 0x08, //       ST    8,8(,12)
        0x57, 0xA0, 0xC0, 0x10, // +38   X     10,16(,12)     the other place
        0x50, 0x30, 0xC0, 0x04, //       ST    3,4(,12)       seen
        0x41, 0x30, 0x30, 0x01, //       LA    3,1(,3)
        0x15, 0x36, //                   CLR   3,6
        0x47, 0x40, 0x90, 0x04, //       BC    4,4(,9)
        0x82, 0x00, 0xB0, 0x20, //       LPSW  X'20'(11)      wait
    ];
    mem.write(u64::from(CODE) + 0x20, &WAIT).unwrap();
    mem.write(u64::from(CODE) + 0x40, &padding).unwrap();
    mem.write(0x1800, &executing).unwrap();
    // The text at its two places, a doubleword boundary each: eight
    // times BCR 0,7; and BCR 15,14 back.
    for place in [0x2000, 0x2080] {
        mem.write(place, &[[0x07; 16].as_slice(), &[0x07, 0xFE]].concat())
            .unwrap();
    }
    // What makes one place the other, and the pad bytes.
    for (at, word) in [
        (16, 0x80),
        (24, 0x1600_0000),
        (28, 0x0700_0000),
        (32, 0x1A00_0000),
    ] {
        mem.write_be::<4>(u64::from(DATA) + at, word).unwrap();
    }
    assert_eq!(store_and_execute(&mem), 0);
}

/// A run longer than the signalling CPU needs by far: some seconds of
/// instructions.
const RUN: u64 = 2_000_000_000;

/// CPU 1 runs a loop of BCT, enabled for external calls (CR0 bit 18), on
/// a host clock as in the real-time mode, in one run of `RUN`
/// instructions; once it has started, CPU 0 sends it SIGP `order`.
/// Returns what ended CPU 1's run and the instructions it executed.
fn signal_a_running_cpu(order: u8) -> (Step, u64) {
    let mem = Arc::new(MainStorage::new(64 * 1024));
    let cpu0 = [
        0x95, 0x01, 0xC0, 0x00, //       CLI   0(12),1        CPU 1 runs?
        0x47, 0x70, 0xB0, 0x00, //       BC    7,0(,11)
        0x41, 0x30, 0x00, 0x01, //       LA    3,1            CPU 1
        0xAE, 0x23, 0x00, order, //      SIGP  2,3,order
        0x82, 0x00, 0xB0, 0x20, //       LPSW  X'20'(11)      wait
    ];
    let cpu1 = [
        0xB7, 0x00, 0xB0, 0x40, //       LCTL  0,0,X'40'(11)  bit 18
        0x92, 0x01, 0xC0, 0x00, //       MVI   0(12),1        runs
        0x80, 0x00, 0xB0, 0x48, //       SSM   X'48'(11)      external mask
        0x58, 0x20, 0xB0, 0x4C, // +10C  L     2,X'4C'(11)
        0x46, 0x20, 0xB1, 0x10, // +110  BCT   2,X'110'(11)
        0x47, 0xF0, 0xB1, 0x0C, //       B     X'10C'(11)
    ];
    mem.write(u64::from(CODE), &cpu0).unwrap();
    mem.write(u64::from(CODE) + 0x20, &WAIT).unwrap();
    mem.write(u64::from(CODE) + 0x40, &0x0000_2000u32.to_be_bytes())
        .unwrap();
    mem.write(u64::from(CODE) + 0x48, &[0x01]).unwrap();
    mem.write(u64::from(CODE) + 0x4C, &0x7FFF_FFFFu32.to_be_bytes())
        .unwrap();
    mem.write(u64::from(CODE) + 0x100, &cpu1).unwrap();
    let config = Configuration::new(2);
    let threads: Vec<_> = (0..2u16)
        .map(|address| {
            let (config, mem) = (config.clone(), Arc::clone(&mem));
            thread::spawn(move || {
                let mut cpu = config.cpu(address);
                let prefix = 0x4000 * u32::from(address + 1);
                cpu.prefix = prefix;
                // The external new PSW: a disabled wait.
                mem.write(u64::from(prefix) + 88, &WAIT).unwrap();
                let at = 0x10 + address as u8;
                cpu.psw = Psw::from_bytes([0, 0, 0, 0, 0, 0, at, 0x00]);
                cpu.gpr[11] = CODE;
                cpu.gpr[12] = DATA;
                let epoch = Instant::now();
                cpu.host_clock = Some(HostClock::new(move || {
                    (epoch.elapsed().as_nanos() * 512 / 125) as u64
                }));
                if address == 1 {
                    let (n, step) = cpu.run(&mem, RUN);
                    return Some((step, n));
                }
                loop {
                    match cpu.run(&mem, 100_000) {
                        (_, Step::Executed) => {}
                        (_, Step::Wait) => return None,
                        (_, step) => panic!("CPU 0: {step:?} at {:?}", cpu.psw),
                    }
                }
            })
        })
        .collect();
    let mut ended = threads.into_iter().map(|t| t.join().unwrap());
    assert_eq!(ended.next(), Some(None));
    ended.next().flatten().unwrap()
}

#[test]
fn a_running_cpu_takes_an_external_call_within_its_run() {
    let (step, n) = signal_a_running_cpu(0x02);
    assert_eq!(step, Step::ExternalInterruption(0x1202));
    assert!(n < RUN, "{n}");
}

#[test]
fn a_running_cpu_takes_a_stop_order_within_its_run() {
    let (step, n) = signal_a_running_cpu(0x05);
    assert_eq!(step, Step::Stopped);
    assert!(n < RUN, "{n}");
}

/// How long CPU 1's thread sleeps while its CPU is running.
const HOLD: Duration = Duration::from_millis(30);

/// Two CPUs in a loop of two instructions, each on a thread of its own,
/// with a host clock, in a configuration that bounds a CPU's lead (D96;
/// its longest wait far beyond the test's time). CPU 1's thread sleeps
/// for [`HOLD`] between two of its runs, as a thread does that the host
/// does not run: its CPU is running and makes no progress. Returns the
/// instructions CPU 0 executed in that time, as its thread counted them
/// (after each run of 10,000), and the waits CPU 0 made in all.
fn the_other_cpus_thread_sleeps() -> (u64, Waits) {
    let mem = Arc::new(MainStorage::new(64 * 1024));
    // LR 3,2 and a branch back.
    mem.write(
        u64::from(CODE) + 0x200,
        &[0x18, 0x32, 0x47, 0xF0, 0xB2, 0x00],
    )
    .unwrap();
    let config = Configuration::new(2);
    config.bound_leads(Duration::from_secs(60));
    let cpu = |config: &Configuration, address: u16| {
        let mut cpu = config.cpu(address);
        cpu.prefix = 0x4000 * u32::from(address + 1);
        // Enabled, as a CPU waits only where it is; no subclass mask is
        // one, so that no interruption comes.
        cpu.psw = Psw::from_bytes([0xFF, 0, 0, 0, 0, 0, 0x12, 0x00]);
        cpu.cr[0] = 0;
        cpu.gpr[11] = CODE;
        let epoch = Instant::now();
        cpu.host_clock = Some(HostClock::new(move || {
            (epoch.elapsed().as_nanos() * 512 / 125) as u64
        }));
        cpu
    };
    let executed = Arc::new(AtomicU64::new(0));
    let stop = Arc::new(AtomicBool::new(false));
    let thread = {
        let (config, mem) = (config.clone(), Arc::clone(&mem));
        let (executed, stop) = (Arc::clone(&executed), Arc::clone(&stop));
        thread::spawn(move || {
            let mut cpu0 = cpu(&config, 0);
            while !stop.load(Ordering::Relaxed) {
                let (n, step) = cpu0.run(&mem, 10_000);
                assert_eq!(step, Step::Executed);
                executed.fetch_add(n, Ordering::Relaxed);
            }
            cpu0.rests();
            cpu0.lead_waits()
        })
    };
    let mut cpu1 = cpu(&config, 1);
    let run = |cpu1: &mut Cpu| {
        for _ in 0..200 {
            assert_eq!(cpu1.run(&mem, 10_000), (10_000, Step::Executed));
        }
    };
    run(&mut cpu1);
    let before = executed.load(Ordering::Relaxed);
    thread::sleep(HOLD);
    let during = executed.load(Ordering::Relaxed) - before;
    // CPU 1 goes on, and CPU 0 with it, to the end of its thread.
    stop.store(true, Ordering::Relaxed);
    while !thread.is_finished() {
        run(&mut cpu1);
    }
    (during, thread.join().unwrap())
}

/// While CPU 1's thread sleeps, CPU 0 executes some thousand
/// instructions and then waits for it: the bound and a look, and what it
/// executes in the 40 µs for which CPU 1 must have stood still (up to
/// 16,000 in this loop), and its thread's count is 10,000 coarse.
/// Without the bound it executes some ten million in that time. No wait
/// reaches the configuration's limit: each ends when CPU 1 moves.
#[test]
fn a_cpu_does_not_go_far_on_while_the_other_cpus_thread_sleeps() {
    let (during, waits) = the_other_cpus_thread_sleeps();
    assert!(during < 100_000, "{during} instructions, {waits:?}");
    assert_eq!(waits.limits, 0, "{waits:?}");
}

/// CPU 1, with a host clock and in the PSW key 1, stores a count into a
/// 2K block of key 1 in a loop, in one run; CPU 0 waits for the count and
/// sets the block's key to 2 (SSK, GA22-7000-10 p. 10-45). CPU 1's next
/// store is protected (p. 3-9): it takes the protection exception within
/// its run, at its next look at the other CPUs at the latest, and not
/// with the key its access cache found when the run began.
#[test]
fn a_running_cpu_sees_a_storage_key_the_other_set() {
    let mem = Arc::new(MainStorage::new(64 * 1024));
    // CPU 0 at X'1200': L 1,0(12); LTR 1,1; BC 8,X'1200'(11);
    // SSK 4,12; LPSW X'20'(11).
    mem.write(
        u64::from(CODE) + 0x200,
        &[
            0x58, 0x10, 0xC0, 0x00, 0x12, 0x11, 0x47, 0x80, 0xB2, 0x00, 0x08, 0x4C, 0x82, 0x00,
            0xB0, 0x20,
        ],
    )
    .unwrap();
    // CPU 1 at X'1100': LA 1,1(1); ST 1,0(12); BCT 3,X'100'(11);
    // LPSW X'20'(11).
    mem.write(
        u64::from(CODE) + 0x100,
        &[
            0x41, 0x11, 0x00, 0x01, 0x50, 0x10, 0xC0, 0x00, 0x46, 0x30, 0xB1, 0x00, 0x82, 0x00,
            0xB0, 0x20,
        ],
    )
    .unwrap();
    mem.write(u64::from(CODE) + 0x20, &WAIT).unwrap();
    mem.set_key(u64::from(DATA), StorageKey::from_byte(0x10))
        .unwrap();
    let config = Configuration::new(2);
    let threads: Vec<_> = (0..2u16)
        .map(|address| {
            let (config, mem) = (config.clone(), Arc::clone(&mem));
            thread::spawn(move || {
                let mut cpu = config.cpu(address);
                let prefix = 0x4000 * u32::from(address + 1);
                cpu.prefix = prefix;
                // The program new PSW: a disabled wait.
                mem.write(u64::from(prefix) + 104, &WAIT).unwrap();
                let (key, at) = if address == 0 {
                    (0, 0x12)
                } else {
                    (0x10, 0x11)
                };
                cpu.psw = Psw::from_bytes([0, key, 0, 0, 0, 0, at, 0x00]);
                cpu.gpr[3] = 0x7FFF_FFFF;
                cpu.gpr[4] = 0x20;
                cpu.gpr[11] = CODE;
                cpu.gpr[12] = DATA;
                let epoch = Instant::now();
                cpu.host_clock = Some(HostClock::new(move || {
                    (epoch.elapsed().as_nanos() * 512 / 125) as u64
                }));
                if address == 1 {
                    let (n, step) = cpu.run(&mem, RUN);
                    return Some((step, n));
                }
                loop {
                    match cpu.run(&mem, 100_000) {
                        (_, Step::Executed) => {}
                        (_, Step::Wait) => return None,
                        (_, step) => panic!("CPU 0: {step:?} at {:?}", cpu.psw),
                    }
                }
            })
        })
        .collect();
    let mut ended = threads.into_iter().map(|t| t.join().unwrap());
    assert_eq!(ended.next(), Some(None));
    let (step, n) = ended.next().flatten().unwrap();
    assert_eq!(
        step,
        Step::ProgramInterruption(ProgramException::Protection)
    );
    assert!(n < RUN, "{n}");
}

/// CPU 1, with DAT on (4K pages, 64K segments; the segment table at
/// X'6000', the page table at X'7000'; its code in page 1, a count in
/// page 3, page 5 in frame X'C000'), loads from page 5 in a loop, in one
/// run; CPU 0 waits for the count and invalidates page 5 by IPTE, which
/// clears the page's entries from the TLBs of all CPUs (GA22-7000-10
/// p. 10-12). CPU 1's next load from it has the page-translation
/// exception within its run, not its TLB's entry; in a configuration
/// that bounds the CPUs' leads, where CPU 0's IPTE waits for CPU 1's
/// purge.
#[test]
fn a_running_cpu_sees_the_tlb_purge_of_the_other_s_ipte() {
    let mem = Arc::new(MainStorage::new(64 * 1024));
    // CPU 0 at X'1200': L 1,0(12); LTR 1,1; BC 8,X'200'(11); IPTE 5,6;
    // LPSW X'20'(11).
    mem.write(
        u64::from(CODE) + 0x200,
        &[
            0x58, 0x10, 0xC0, 0x00, 0x12, 0x11, 0x47, 0x80, 0xB2, 0x00, 0xB2, 0x21, 0x00, 0x56,
            0x82, 0x00, 0xB0, 0x20,
        ],
    )
    .unwrap();
    // CPU 1 at X'1100': LA 1,1(1); ST 1,0(12); L 2,0(3); B X'100'(11).
    mem.write(
        u64::from(CODE) + 0x100,
        &[
            0x41, 0x11, 0x00, 0x01, 0x50, 0x10, 0xC0, 0x00, 0x58, 0x20, 0x30, 0x00, 0x47, 0xF0,
            0xB1, 0x00,
        ],
    )
    .unwrap();
    mem.write(u64::from(CODE) + 0x20, &WAIT).unwrap();
    mem.write(0x6000, &0xF000_7000u32.to_be_bytes()).unwrap();
    for page in 0..16u64 {
        let entry: u16 = match page {
            1 => 0x0010,
            3 => 0x0030,
            5 => 0x00C0,
            _ => 0x0008,
        };
        mem.write(0x7000 + 2 * page, &entry.to_be_bytes()).unwrap();
    }
    let config = Configuration::new(2);
    config.bound_leads(Duration::from_secs(60));
    let threads: Vec<_> = (0..2u16)
        .map(|address| {
            let (config, mem) = (config.clone(), Arc::clone(&mem));
            thread::spawn(move || {
                let mut cpu = config.cpu(address);
                let prefix = 0x4000 * u32::from(address + 1);
                cpu.prefix = prefix;
                // The program new PSW: a disabled wait.
                mem.write(u64::from(prefix) + 104, &WAIT).unwrap();
                cpu.cr[0] = 0x0080_0000;
                cpu.cr[1] = 0x0000_6000;
                cpu.psw = if address == 0 {
                    Psw::from_bytes([0, 0, 0, 0, 0, 0, 0x12, 0x00])
                } else {
                    Psw::from_bytes([0x04, 0x08, 0, 0, 0, 0, 0x11, 0x00])
                };
                cpu.gpr[3] = 0x5000;
                cpu.gpr[5] = 0x7000;
                cpu.gpr[6] = 0x5000;
                cpu.gpr[11] = CODE;
                cpu.gpr[12] = DATA;
                let epoch = Instant::now();
                cpu.host_clock = Some(HostClock::new(move || {
                    (epoch.elapsed().as_nanos() * 512 / 125) as u64
                }));
                let ended = if address == 1 {
                    let (n, step) = cpu.run(&mem, RUN);
                    Some((step, n))
                } else {
                    loop {
                        match cpu.run(&mem, 100_000) {
                            (_, Step::Executed) => {}
                            (_, Step::Wait) => break None,
                            (_, step) => panic!("CPU 0: {step:?} at {:?}", cpu.psw),
                        }
                    }
                };
                cpu.rests();
                ended
            })
        })
        .collect();
    let mut ended = threads.into_iter().map(|t| t.join().unwrap());
    assert_eq!(ended.next(), Some(None));
    let (step, n) = ended.next().flatten().unwrap();
    assert_eq!(
        step,
        Step::ProgramInterruption(ProgramException::PageTranslation)
    );
    assert!(n < RUN, "{n}");
}

/// The storage-key 4K-byte block (D189).
fn storage_key_4k() -> u8 {
    ferrite_arch_s370::S370_FACILITIES
        .iter()
        .find(|f| f.id == "storage-key-4k-byte-block")
        .unwrap()
        .index
}

/// CR0 bit 7, the storage-key-exception control.
const CR0_BIT_7: u32 = 0x0100_0000;

/// A disabled wait PSW at X'BAD', where a program ends that found what
/// it should not.
const BAD: [u8; 8] = [0x00, 0x02, 0, 0, 0, 0, 0x0B, 0xAD];

/// Runs CPU 0's `program0` at X'1200' (PSW key 0) and CPU 1's `program1`
/// at X'1100' (PSW key `key1`), each on a thread with a host clock, CPU 1
/// in one run, CPU 0 in the EC mode (for ISK's reference and change
/// bits); R11 X'1000', R12 [`DATA`], R13 X'2000'. With `single` both
/// have the storage-key 4K-byte block, and CR0 bit 7 on. Returns CPU 0's
/// R4 and PSW address in its wait, and what ended CPU 1's run with the
/// instructions it executed.
fn keys_on_two_cpus(
    mem: &Arc<MainStorage>,
    program0: &[u8],
    program1: &[u8],
    key1: u8,
    single: bool,
) -> ((u32, u32), (Step, u64)) {
    mem.write(u64::from(CODE) + 0x200, program0).unwrap();
    mem.write(u64::from(CODE) + 0x100, program1).unwrap();
    mem.write(u64::from(CODE) + 0x20, &WAIT).unwrap();
    mem.write(u64::from(CODE) + 0x28, &BAD).unwrap();
    let config = Configuration::new(2);
    let threads: Vec<_> = (0..2u16)
        .map(|address| {
            let (config, mem) = (config.clone(), Arc::clone(mem));
            thread::spawn(move || {
                let mut cpu = config.cpu(address);
                if single {
                    cpu.facilities.insert(storage_key_4k());
                    cpu.cr[0] |= CR0_BIT_7;
                }
                let prefix = 0x4000 * u32::from(address + 1);
                cpu.prefix = prefix;
                // The program new PSW: a disabled wait.
                mem.write(u64::from(prefix) + 104, &WAIT).unwrap();
                let (key, at) = if address == 0 {
                    (0x08, 0x12)
                } else {
                    (key1 << 4, 0x11)
                };
                cpu.psw = Psw::from_bytes([0, key, 0, 0, 0, 0, at, 0x00]);
                cpu.gpr[3] = 0x7FFF_FFFF;
                cpu.gpr[4] = 0x20;
                cpu.gpr[11] = CODE;
                cpu.gpr[12] = DATA;
                cpu.gpr[13] = 0x2000;
                let epoch = Instant::now();
                cpu.host_clock = Some(HostClock::new(move || {
                    (epoch.elapsed().as_nanos() * 512 / 125) as u64
                }));
                if address == 1 {
                    let (n, step) = cpu.run(&mem, RUN);
                    return ((0, 0), (step, n));
                }
                let mut executed = 0;
                loop {
                    match cpu.run(&mem, 100_000) {
                        (n, Step::Executed) => executed += n,
                        (_, Step::Wait) => return ((cpu.gpr[4], cpu.psw.address), (Step::Wait, 0)),
                        (_, step) => panic!("CPU 0: {step:?} at {:?}", cpu.psw),
                    }
                    assert!(executed < LIMIT, "CPU 0 did not finish");
                }
            })
        })
        .collect();
    let mut ended = threads.into_iter().map(|t| t.join().unwrap());
    let (cpu0, _) = ended.next().unwrap();
    let (_, cpu1) = ended.next().unwrap();
    (cpu0, cpu1)
}

/// CPU 1, in the PSW key 1, stores a count into the second 2K block of a
/// 4K block of key 1 in a loop, in one run; CPU 0 waits for the count and
/// sets the key of the 4K block to 2 through its first 2K block, with
/// `change`: SSK with the storage-key 4K-byte block, SSKE without (D189;
/// GA22-7000-10, pp. 3-7, 10-45). Both 2K keys change in one access and
/// the keys' generation with them, so CPU 1's next store into the second
/// block is protected, within its run.
fn a_running_cpu_sees_the_4k_key_the_other_set(change: &[u8], single: bool) {
    let mem = Arc::new(MainStorage::new(64 * 1024));
    mem.swap_keys_4k(u64::from(DATA), StorageKey::from_byte(0x10))
        .unwrap();
    // CPU 0: L 1,X'800'(12); LTR 1,1; BC 8,X'200'(11); `change`;
    // LPSW X'20'(11).
    let mut program0 = vec![0x58, 0x10, 0xC8, 0x00, 0x12, 0x11, 0x47, 0x80, 0xB2, 0x00];
    program0.extend(change);
    program0.extend([0x82, 0x00, 0xB0, 0x20]);
    // CPU 1: LA 1,1(1); ST 1,X'800'(12); BCT 3,X'100'(11); LPSW X'20'(11).
    let program1 = [
        0x41, 0x11, 0x00, 0x01, 0x50, 0x10, 0xC8, 0x00, 0x46, 0x30, 0xB1, 0x00, 0x82, 0x00, 0xB0,
        0x20,
    ];
    let ((_, at), (step, n)) = keys_on_two_cpus(&mem, &program0, &program1, 1, single);
    assert_eq!(at, 0);
    assert_eq!(
        step,
        Step::ProgramInterruption(ProgramException::Protection)
    );
    assert!(n < RUN, "{n}");
    let keys = mem.keys_4k(u64::from(DATA)).unwrap();
    assert_eq!(keys.map(StorageKey::access), [2, 2]);
}

#[test]
fn a_running_cpu_sees_the_4k_key_the_other_set_by_ssk() {
    // SSK 4,12
    a_running_cpu_sees_the_4k_key_the_other_set(&[0x08, 0x4C], true);
}

#[test]
fn a_running_cpu_sees_the_4k_key_the_other_set_by_sske() {
    // SSKE 4,12
    a_running_cpu_sees_the_4k_key_the_other_set(&[0xB2, 0x2B, 0x00, 0x4C], false);
}

/// CPU 1 stores a count into the second 2K block of a 4K block and into
/// X'2000' in a loop, in one run, until CPU 0 sets the byte at X'2004'.
/// CPU 0 waits for the count, resets the reference bits of the 4K block
/// through its first 2K block with `reset` (cc 3, from CPU 1's stores),
/// waits for 2,048 more of CPU 1's stores, more than one look apart, and
/// gives the 4K block's key with `insert`: CPU 1's stores after the reset
/// have set the reference bit again, as the reset changed the keys'
/// generation that CPU 1 compares at each look. `reset` and `insert` are
/// RRB and ISK with the storage-key 4K-byte block, RRBE and ISKE without
/// (D189; GA22-7000-10, pp. 10-9, 10-37).
fn a_running_cpu_sets_the_reference_bit_the_other_reset(reset: &[u8], insert: &[u8], single: bool) {
    let mem = Arc::new(MainStorage::new(64 * 1024));
    // CPU 0: L 1,0(13); LTR 1,1; BC 8,X'200'(11); `reset`;
    // BC 1,X'240'(11); LPSW X'28'(11).
    let mut program0 = vec![0x58, 0x10, 0xD0, 0x00, 0x12, 0x11, 0x47, 0x80, 0xB2, 0x00];
    program0.extend(reset);
    program0.extend([0x47, 0x10, 0xB2, 0x40, 0x82, 0x00, 0xB0, 0x28]);
    program0.resize(0x40, 0);
    // At X'1240': L 2,0(13); A 2,X'30'(11); L 1,0(13); CR 1,2;
    // BC 12,X'248'(11); `insert`; MVI 4(13),1; LPSW X'20'(11).
    program0.extend([
        0x58, 0x20, 0xD0, 0x00, 0x5A, 0x20, 0xB0, 0x30, 0x58, 0x10, 0xD0, 0x00, 0x19, 0x12, 0x47,
        0xC0, 0xB2, 0x48,
    ]);
    program0.extend(insert);
    program0.extend([0x92, 0x01, 0xD0, 0x04, 0x82, 0x00, 0xB0, 0x20]);
    mem.write(u64::from(CODE) + 0x30, &2048u32.to_be_bytes())
        .unwrap();
    // CPU 1: LA 1,1(1); ST 1,X'800'(12); ST 1,0(13); CLI 4(13),0;
    // BC 8,X'100'(11); LPSW X'20'(11).
    let program1 = [
        0x41, 0x11, 0x00, 0x01, 0x50, 0x10, 0xC8, 0x00, 0x50, 0x10, 0xD0, 0x00, 0x95, 0x00, 0xD0,
        0x04, 0x47, 0x80, 0xB1, 0x00, 0x82, 0x00, 0xB0, 0x20,
    ];
    let ((r4, at), (step, _)) = keys_on_two_cpus(&mem, &program0, &program1, 0, single);
    assert_eq!(at, 0, "the reset's cc was not 3");
    assert_eq!(step, Step::Wait);
    // The reference and change bits of the second block, through the
    // first; the first block's own reference bit stays reset.
    assert_eq!(r4 & 0x06, 0x06, "{r4:08X}");
    let keys = mem.keys_4k(u64::from(DATA)).unwrap();
    assert!(!keys[0].referenced() && keys[1].referenced(), "{keys:?}");
}

#[test]
fn a_running_cpu_sets_the_reference_bit_the_other_reset_by_rrb() {
    // RRB 0(12); ISK 4,12
    a_running_cpu_sets_the_reference_bit_the_other_reset(
        &[0xB2, 0x13, 0xC0, 0x00],
        &[0x09, 0x4C],
        true,
    );
}

#[test]
fn a_running_cpu_sets_the_reference_bit_the_other_reset_by_rrbe() {
    // RRBE 0,12; ISKE 4,12
    a_running_cpu_sets_the_reference_bit_the_other_reset(
        &[0xB2, 0x2A, 0x00, 0x0C],
        &[0xB2, 0x29, 0x00, 0x4C],
        false,
    );
}

/// CPU 0 sets the key of a 4K block with SSK, the storage-key 4K-byte
/// block installed, to 1 and 2 by turns, until a reader of storage that
/// has seen each many times sets the byte at X'2000'. The reader never
/// finds the two 2K keys apart: SSK sets them in one access of their
/// halfword (D189; GA22-7000-10, p. 5-28). The two accesses of a pair set
/// one after the other leave a window too short for a reader to find;
/// `ferrite-mem`'s test finds them by the keys' generation, which the
/// pair changes once.
#[test]
fn no_reader_sees_the_two_halves_of_a_4k_key_apart() {
    let mem = Arc::new(MainStorage::new(64 * 1024));
    // SSK 4,12; SSK 5,12; CLI 0(13),0; BC 8,X'200'(11); LPSW X'20'(11).
    let program = [
        0x08, 0x4C, 0x08, 0x5C, 0x95, 0x00, 0xD0, 0x00, 0x47, 0x80, 0xB2, 0x00, 0x82, 0x00, 0xB0,
        0x20,
    ];
    mem.write(u64::from(CODE) + 0x200, &program).unwrap();
    mem.write(u64::from(CODE) + 0x20, &WAIT).unwrap();
    let reader = {
        let mem = Arc::clone(&mem);
        thread::spawn(move || {
            let (mut seen, mut apart) = ([0u64; 3], 0u64);
            let start = Instant::now();
            while seen[1] < 10_000 || seen[2] < 10_000 {
                let [a, b] = mem.keys_4k(u64::from(DATA)).unwrap();
                if a != b {
                    apart += 1;
                }
                seen[usize::from(a.access()).min(2)] += 1;
                assert!(start.elapsed() < Duration::from_secs(60), "{seen:?}");
            }
            mem.write(0x2000, &[1]).unwrap();
            apart
        })
    };
    let config = Configuration::new(1);
    let mut cpu = config.cpu(0);
    cpu.facilities.insert(storage_key_4k());
    cpu.cr[0] |= CR0_BIT_7;
    cpu.prefix = 0x4000;
    mem.write(0x4000 + 104, &WAIT).unwrap();
    cpu.psw = Psw::from_bytes([0, 0, 0, 0, 0, 0, 0x12, 0x00]);
    cpu.gpr[4] = 0x10;
    cpu.gpr[5] = 0x20;
    cpu.gpr[11] = CODE;
    cpu.gpr[12] = DATA;
    cpu.gpr[13] = 0x2000;
    let mut executed = 0;
    loop {
        match cpu.run(&mem, 100_000) {
            (n, Step::Executed) => executed += n,
            (_, Step::Wait) => break,
            (_, step) => panic!("CPU 0: {step:?} at {:?}", cpu.psw),
        }
        assert!(executed < LIMIT, "CPU 0 did not finish");
    }
    assert_eq!(cpu.psw.address, 0);
    assert_eq!(reader.join().unwrap(), 0);
}

/// CPU 1, with a host clock and in the PSW key 1, stores into X'3800'
/// (key 1), sets the byte at X'3000' and waits for the byte at X'2004';
/// then stores into X'3800' again, in one run or by steps. CPU 0 waits
/// for X'3000', sets X'3800''s key to `new` by SSK, or by SSKE with that
/// of X'3000' where `sske`, and then sets X'2004'.
/// CPU 1's second store comes after it saw CPU 0's byte, which CPU 0 set
/// after its SSK, a serializing instruction whose key access follows the
/// sequence of stores (GA22-7000-10 pp. 5-28, 5-33): the store finds the
/// new key, inspected and its change bit set concurrently with it (p.
/// 5-28), and not the key CPU 1's access cache had at the first. Gives
/// what ended CPU 1's run or steps, and X'3800''s key after.
fn a_store_after_the_others_ssk(new: u8, steps: bool, sske: bool) -> (Step, StorageKey) {
    let mem = Arc::new(MainStorage::new(64 * 1024));
    // CPU 1 at X'1100': ST 1,X'800'(12); MVI 0(12),1; CLI 4(13),0;
    // BC 8,X'108'(11); ST 1,X'800'(12); LPSW X'20'(11).
    mem.write(
        u64::from(CODE) + 0x100,
        &[
            0x50, 0x10, 0xC8, 0x00, 0x92, 0x01, 0xC0, 0x00, 0x95, 0x00, 0xD0, 0x04, 0x47, 0x80,
            0xB1, 0x08, 0x50, 0x10, 0xC8, 0x00, 0x82, 0x00, 0xB0, 0x20,
        ],
    )
    .unwrap();
    // CPU 0 at X'1200': CLI 0(12),0; BC 8,X'200'(11); LA 6,X'800'(12);
    // SSK 4,6 or SSKE 4,6; MVI 4(13),1; LPSW X'20'(11).
    let mut program0 = vec![
        0x95, 0x00, 0xC0, 0x00, 0x47, 0x80, 0xB2, 0x00, 0x41, 0x60, 0xC8, 0x00,
    ];
    program0.extend(if sske {
        &[0xB2, 0x2B, 0x00, 0x46][..]
    } else {
        &[0x08, 0x46][..]
    });
    program0.extend([0x92, 0x01, 0xD0, 0x04, 0x82, 0x00, 0xB0, 0x20]);
    mem.write(u64::from(CODE) + 0x200, &program0).unwrap();
    mem.write(u64::from(CODE) + 0x20, &WAIT).unwrap();
    for block in [DATA, DATA + 0x800] {
        mem.set_key(u64::from(block), StorageKey::from_byte(0x10))
            .unwrap();
    }
    let config = Configuration::new(2);
    let threads: Vec<_> = (0..2u16)
        .map(|address| {
            let (config, mem) = (config.clone(), Arc::clone(&mem));
            thread::spawn(move || {
                let mut cpu = config.cpu(address);
                let prefix = 0x4000 * u32::from(address + 1);
                cpu.prefix = prefix;
                // The program new PSW: a disabled wait.
                mem.write(u64::from(prefix) + 104, &WAIT).unwrap();
                let (key, at) = if address == 0 {
                    (0, 0x12)
                } else {
                    (0x10, 0x11)
                };
                cpu.psw = Psw::from_bytes([0, key, 0, 0, 0, 0, at, 0x00]);
                cpu.gpr[4] = u32::from(new);
                cpu.gpr[11] = CODE;
                cpu.gpr[12] = DATA;
                cpu.gpr[13] = 0x2000;
                let epoch = Instant::now();
                cpu.host_clock = Some(HostClock::new(move || {
                    (epoch.elapsed().as_nanos() * 512 / 125) as u64
                }));
                if address == 1 {
                    if !steps {
                        return Some(cpu.run(&mem, RUN).1);
                    }
                    for _ in 0..LIMIT {
                        match cpu.step(&mem) {
                            Step::Executed => {}
                            step => return Some(step),
                        }
                    }
                    panic!("CPU 1 did not finish");
                }
                let mut executed = 0;
                loop {
                    match cpu.run(&mem, 100_000) {
                        (n, Step::Executed) => executed += n,
                        (_, Step::Wait) => return None,
                        (_, step) => panic!("CPU 0: {step:?} at {:?}", cpu.psw),
                    }
                    assert!(executed < LIMIT, "CPU 0 did not finish");
                }
            })
        })
        .collect();
    let mut ended = threads.into_iter().map(|t| t.join().unwrap());
    assert_eq!(ended.next(), Some(None));
    let step = ended.next().flatten().unwrap();
    (step, mem.key(u64::from(DATA) + 0x800).unwrap())
}

/// The rounds of each case: one alone found the store with the old key
/// 49 times in 50 before the cure.
const ROUNDS: u32 = 20;

/// CPU 0 sets the key 2 (p. 10-45): CPU 1's second store is protected
/// (p. 3-9), in a run as by steps, after SSK and after SSKE.
#[test]
fn a_running_cpu_stores_with_the_key_the_other_set_before_its_flag() {
    for (steps, sske) in [(true, false), (false, false), (true, true), (false, true)] {
        for round in 0..ROUNDS {
            let (step, key) = a_store_after_the_others_ssk(0x20, steps, sske);
            let case = format!("steps {steps}, sske {sske}, round {round}");
            assert_eq!(
                step,
                Step::ProgramInterruption(ProgramException::Protection),
                "{case}"
            );
            assert_eq!(key.to_byte(), 0x20, "{case}");
        }
    }
}

/// CPU 0 sets the key 1 again with the reference and change bits off:
/// CPU 1's second store sets both (p. 3-10), in a run as by steps, after
/// SSK and after SSKE, so that a program that pages finds the block
/// changed.
#[test]
fn a_running_cpu_sets_the_change_bit_the_other_reset_before_its_flag() {
    for (steps, sske) in [(true, false), (false, false), (true, true), (false, true)] {
        for round in 0..ROUNDS {
            let (step, key) = a_store_after_the_others_ssk(0x10, steps, sske);
            let case = format!("steps {steps}, sske {sske}, round {round}");
            assert_eq!(step, Step::Wait, "{case}");
            assert_eq!(key.to_byte(), 0x16, "{case}");
        }
    }
}

/// CPU 1, with a host clock and in the PSW key 1, counts at X'3000' in a
/// loop of its own block at X'1800', in one run; CPU 0 waits for the
/// count and sets the key of that block to 2 with fetch protection (SSK).
/// CPU 1's next instruction fetch from it is protected (p. 3-9): within
/// its run, at its next look at the other CPUs at the latest, where the
/// run enters its block again with the keys of then, and not by the
/// block's context as the run entered it.
#[test]
fn a_running_cpu_fetches_with_the_key_the_other_set() {
    let mem = Arc::new(MainStorage::new(64 * 1024));
    // CPU 1 at X'1800': LA 1,1(1); ST 1,0(12); B X'800'(11).
    mem.write(
        u64::from(CODE) + 0x800,
        &[
            0x41, 0x11, 0x00, 0x01, 0x50, 0x10, 0xC0, 0x00, 0x47, 0xF0, 0xB8, 0x00,
        ],
    )
    .unwrap();
    // CPU 0 at X'1200': L 1,0(12); LTR 1,1; BC 8,X'200'(11);
    // LA 6,X'800'(11); SSK 4,6; LPSW X'20'(11).
    mem.write(
        u64::from(CODE) + 0x200,
        &[
            0x58, 0x10, 0xC0, 0x00, 0x12, 0x11, 0x47, 0x80, 0xB2, 0x00, 0x41, 0x60, 0xB8, 0x00,
            0x08, 0x46, 0x82, 0x00, 0xB0, 0x20,
        ],
    )
    .unwrap();
    mem.write(u64::from(CODE) + 0x20, &WAIT).unwrap();
    for block in [DATA, CODE + 0x800] {
        mem.set_key(u64::from(block), StorageKey::from_byte(0x10))
            .unwrap();
    }
    // Far more than the count takes until CPU 0 has set the key, and far
    // fewer than the run of a CPU that does not enter its block again.
    const FETCHES: u64 = 50_000_000;
    let config = Configuration::new(2);
    let threads: Vec<_> = (0..2u16)
        .map(|address| {
            let (config, mem) = (config.clone(), Arc::clone(&mem));
            thread::spawn(move || {
                let mut cpu = config.cpu(address);
                let prefix = 0x4000 * u32::from(address + 1);
                cpu.prefix = prefix;
                // The program new PSW: a disabled wait.
                mem.write(u64::from(prefix) + 104, &WAIT).unwrap();
                let (key, at) = if address == 0 {
                    (0, 0x12)
                } else {
                    (0x10, 0x18)
                };
                cpu.psw = Psw::from_bytes([0, key, 0, 0, 0, 0, at, 0x00]);
                cpu.gpr[4] = 0x28;
                cpu.gpr[11] = CODE;
                cpu.gpr[12] = DATA;
                let epoch = Instant::now();
                cpu.host_clock = Some(HostClock::new(move || {
                    (epoch.elapsed().as_nanos() * 512 / 125) as u64
                }));
                if address == 1 {
                    let (n, step) = cpu.run(&mem, FETCHES);
                    return Some((step, n));
                }
                loop {
                    match cpu.run(&mem, 100_000) {
                        (_, Step::Executed) => {}
                        (_, Step::Wait) => return None,
                        (_, step) => panic!("CPU 0: {step:?} at {:?}", cpu.psw),
                    }
                }
            })
        })
        .collect();
    let mut ended = threads.into_iter().map(|t| t.join().unwrap());
    assert_eq!(ended.next(), Some(None));
    let (step, n) = ended.next().flatten().unwrap();
    assert_eq!(step, Step::FetchException(ProgramException::Protection));
    assert!(n < FETCHES, "{n}");
}

/// CPU 1, with a host clock and in the PSW key 1, loops in its own block
/// at X'1800', in one run or by steps: it counts at X'3008', moves 8K
/// from X'E000' to X'C000' (MVCL), inserts the byte at X'3000', executes
/// `insn`, stores the byte inserted at X'3004', and goes round again
/// while it is zero. CPU 0 waits for a count of 256, sets the key of CPU 1's
/// block to 2 with fetch protection (SSK), and then sets X'3000' to one,
/// by steps. The MVCL makes a round long against CPU 0's time between its
/// SSK and its byte, so that a look of CPU 1's run at the other CPUs
/// (every 1,024 instructions) seldom falls between the two. Gives what
/// ended CPU 1's run or steps, the byte at X'3004' and the instruction
/// address of the program old PSW.
fn a_fetch_after_a_serialization(insn: &[u8], steps: bool) -> (Step, u8, u32) {
    let mem = Arc::new(MainStorage::new(64 * 1024));
    // CPU 1 at X'1800': LA 1,1(1); ST 1,8(12); LM 14,15,48(12);
    // LM 8,9,56(12); MVCL 14,8; IC 7,0(12); `insn`; STC 7,4(12); LTR 7,7;
    // BC 8,X'800'(11); B *. Each instruction but the last is kept in the
    // run's block before CPU 0 sets the key.
    let at_b = 0x816 + insn.len() as u32 + 10;
    let mut program1 = vec![
        0x41, 0x11, 0x00, 0x01, 0x50, 0x10, 0xC0, 0x08, 0x98, 0xEF, 0xC0, 0x30, 0x98, 0x89, 0xC0,
        0x38, 0x0E, 0xE8, 0x43, 0x70, 0xC0, 0x00,
    ];
    program1.extend(insn);
    program1.extend([0x42, 0x70, 0xC0, 0x04, 0x12, 0x77, 0x47, 0x80, 0xB8, 0x00]);
    program1.extend([0x47, 0xF0, 0xB0 | (at_b >> 8) as u8, at_b as u8]);
    mem.write(u64::from(CODE) + 0x800, &program1).unwrap();
    // The MVCL's registers.
    mem.write(
        u64::from(DATA) + 48,
        &[0, 0, 0xC0, 0, 0, 0, 0x20, 0, 0, 0, 0xE0, 0, 0, 0, 0x20, 0],
    )
    .unwrap();
    // The target of EXECUTE, in a block of key 0: BCR 15,0.
    mem.write(u64::from(CODE) + 0x40, &[0x07, 0xF0]).unwrap();
    // CPU 0 at X'1200': CLI 10(12),0; BC 8,X'200'(11); LA 6,X'800'(11);
    // SSK 4,6; MVI 0(12),1; LPSW X'20'(11). It waits for a count of 256,
    // with CPU 1's loop kept.
    mem.write(
        u64::from(CODE) + 0x200,
        &[
            0x95, 0x00, 0xC0, 0x0A, 0x47, 0x80, 0xB2, 0x00, 0x41, 0x60, 0xB8, 0x00, 0x08, 0x46,
            0x92, 0x01, 0xC0, 0x00, 0x82, 0x00, 0xB0, 0x20,
        ],
    )
    .unwrap();
    mem.write(u64::from(CODE) + 0x20, &WAIT).unwrap();
    let blocks = [DATA, CODE + 0x800]
        .into_iter()
        .chain((0xC000..0x1_0000).step_by(0x800));
    for block in blocks {
        mem.set_key(u64::from(block), StorageKey::from_byte(0x10))
            .unwrap();
    }
    let config = Configuration::new(2);
    let threads: Vec<_> = (0..2u16)
        .map(|address| {
            let (config, mem) = (config.clone(), Arc::clone(&mem));
            thread::spawn(move || {
                let mut cpu = config.cpu(address);
                let prefix = 0x4000 * u32::from(address + 1);
                cpu.prefix = prefix;
                // The program new PSW: a disabled wait.
                mem.write(u64::from(prefix) + 104, &WAIT).unwrap();
                let (key, at) = if address == 0 {
                    (0, 0x12)
                } else {
                    (0x10, 0x18)
                };
                cpu.psw = Psw::from_bytes([0, key, 0, 0, 0, 0, at, 0x00]);
                cpu.gpr[4] = 0x28;
                cpu.gpr[11] = CODE;
                cpu.gpr[12] = DATA;
                let epoch = Instant::now();
                cpu.host_clock = Some(HostClock::new(move || {
                    (epoch.elapsed().as_nanos() * 512 / 125) as u64
                }));
                if address == 1 {
                    if !steps {
                        return Some(cpu.run(&mem, RUN).1);
                    }
                    for _ in 0..LIMIT {
                        match cpu.step(&mem) {
                            Step::Executed => {}
                            step => return Some(step),
                        }
                    }
                    panic!("CPU 1 did not finish");
                }
                // By steps: a run would end at SSK and set the byte in
                // the next, and CPU 1's look at the other CPUs would most
                // often come between the two.
                for _ in 0..LIMIT {
                    match cpu.step(&mem) {
                        Step::Executed => {}
                        Step::Wait => return None,
                        step => panic!("CPU 0: {step:?} at {:?}", cpu.psw),
                    }
                }
                panic!("CPU 0 did not finish");
            })
        })
        .collect();
    let mut ended = threads.into_iter().map(|t| t.join().unwrap());
    assert_eq!(ended.next(), Some(None));
    let step = ended.next().flatten().unwrap();
    let old = mem.read_u32(0x8000 + 0x2C).unwrap() & 0x00FF_FFFF;
    (step, mem.read_u8(u64::from(DATA) + 4).unwrap(), old)
}

/// A CPU that serializes discards the instructions it fetched ahead
/// (GA22-7000-10 p. 5-27): CPU 1 inserted CPU 0's byte, which CPU 0 set
/// after its SSK, and its fetch of the STC after CS, CDS, TS, BCR 15,0,
/// EXECUTE of BCR 15,0 or STORE CLOCK is protected, in a run as by steps;
/// the run does not go on with the block as it entered it until its next
/// look (D127), which would store the byte. The fetch protected is one of
/// the loop's (where CPU 1 had not yet seen the byte, or a look came
/// first), not that of the branch to itself after the loop: the old PSW's
/// address, past the first halfword of the instruction whose fetch was
/// protected, is below that branch's.
#[test]
fn a_running_cpu_fetches_with_the_key_the_other_set_after_it_serializes() {
    let cases: [(&str, &[u8]); 6] = [
        ("bcr 15,0", &[0x07, 0xF0]),
        ("cs 2,3,16(12)", &[0xBA, 0x23, 0xC0, 0x10]),
        ("cds 2,4,24(12)", &[0xBB, 0x24, 0xC0, 0x18]),
        ("ts 32(12)", &[0x93, 0x00, 0xC0, 0x20]),
        ("ex 0,x'40'(11)", &[0x44, 0x00, 0xB0, 0x40]),
        ("stck 40(12)", &[0xB2, 0x05, 0xC0, 0x28]),
    ];
    for (name, insn) in cases {
        for steps in [true, false] {
            for round in 0..ROUNDS {
                let (step, marker, old) = a_fetch_after_a_serialization(insn, steps);
                let case = format!("{name}, steps {steps}, round {round}");
                assert_eq!(
                    step,
                    Step::FetchException(ProgramException::Protection),
                    "{case}"
                );
                assert_eq!(marker, 0, "{case}");
                assert!(old < CODE + 0x820 + insn.len() as u32, "{case}: {old:06X}");
            }
        }
    }
}
