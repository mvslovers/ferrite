//! A CPU stops the other with SIGNAL PROCESSOR and senses it until it is no
//! longer busy: it is stopped then (GA22-7000-10 p. 4-40, condition 3: an
//! order accepted and not completed is cc 2), each CPU on its own thread.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use ferrite_arch_s370::{Configuration, Psw, Step};
use ferrite_mem::MainStorage;

/// The rounds in which the sense after `order` did not find the stopped
/// bit (cc 0, or a status without it), and those in which the sense after
/// the start or restart that follows still found it. On a host with fewer
/// processors than the two threads each order waits for the scheduler:
/// after `BOUND` the round that runs is the last.
fn senses(stop: u8, start: u8, call: bool) -> (u32, u32) {
    const ROUNDS: u32 = 300_000;
    const BOUND: Duration = Duration::from_secs(5);
    let mem = Arc::new(MainStorage::new(64 * 1024));
    let program = [
        [0xAE, 0x43, 0x00, stop],  //  +00 SIGP  4,3,stop
        [0x47, 0x20, 0xB0, 0x00],  //      BC    2,+00          busy
        [0x1B, 0x44, 0x07, 0x00],  //  +08 SR    4,4
        [0xAE, 0x43, 0x00, 0x01],  //  +0C SIGP  4,3,sense
        [0x47, 0x20, 0xB0, 0x0C],  //      BC    2,+0C          busy
        [0x54, 0x40, 0xB0, 0x60],  //      N     4,=X'40'       stopped?
        [0x47, 0x70, 0xB0, 0x20],  //      BC    7,+20
        [0x41, 0x60, 0x60, 0x01],  //      LA    6,1(,6)        no: counted
        [0xAE, 0x43, 0x00, start], // +20 SIGP  4,3,start
        [0x47, 0x20, 0xB0, 0x20],  //      BC    2,+20
        [0x1B, 0x44, 0x07, 0x00],  //  +28 SR    4,4
        [0xAE, 0x43, 0x00, 0x01],  //  +2C SIGP  4,3,sense
        [0x47, 0x20, 0xB0, 0x2C],  //      BC    2,+2C
        [0x54, 0x40, 0xB0, 0x60],  //      N     4,=X'40'
        [0x47, 0x80, 0xB0, 0x40],  //      BC    8,+40
        [0x41, 0x70, 0x70, 0x01],  //      LA    7,1(,7)        still stopped
        [0x46, 0x50, 0xB0, 0x00],  //  +40 BCT   5,+00
        [0x82, 0x00, 0xB0, 0x58],  //      LPSW  +58
    ]
    .concat();
    mem.write(0x1000, &program).unwrap();
    mem.write(0x1058, &[0, 2, 0, 0, 0, 0, 0, 0]).unwrap();
    mem.write(0x1060, &[0, 0, 0, 0x40]).unwrap();
    // The other CPU: BC 15,* at X'1800', where a restart takes it again.
    mem.write(0x1800, &[0x47, 0xF0, 0xB8, 0x00]).unwrap();
    let config = Configuration::new(2);
    let done = Arc::new(AtomicBool::new(false));
    let other = {
        let (config, mem, done) = (config.clone(), Arc::clone(&mem), Arc::clone(&done));
        thread::spawn(move || {
            let mut cpu = config.cpu(0);
            cpu.prefix = 0x4000;
            mem.write(0x4000, &[0, 0, 0, 0, 0, 0, 0x18, 0]).unwrap();
            cpu.psw = Psw::from_bytes([0, 0, 0, 0, 0, 0, 0x18, 0]);
            cpu.gpr[11] = 0x1000;
            while !done.load(Ordering::Relaxed) {
                cpu.run(&mem, 1000);
            }
        })
    };
    let mut cpu = config.cpu(1);
    cpu.prefix = 0x8000;
    cpu.psw = Psw::from_bytes([0, 0, 0, 0, 0, 0, 0x10, 0]);
    cpu.gpr[11] = 0x1000;
    cpu.gpr[5] = ROUNDS;
    if call {
        // An external call, for which the other CPU is disabled: pending
        // all the while, so that a sense has a status (cc 1) without the
        // stopped bit too, as MVS's QUIESCE met it.
        mem.write(0x2000, &[0xAE, 0x43, 0x00, 0x02]).unwrap();
        cpu.psw = Psw::from_bytes([0, 0, 0, 0, 0, 0, 0x20, 0]);
        assert_eq!(cpu.step(&mem), Step::Executed);
        cpu.psw = Psw::from_bytes([0, 0, 0, 0, 0, 0, 0x10, 0]);
    }
    let end = Instant::now() + BOUND;
    while cpu.run(&mem, 100_000).1 == Step::Executed {
        if Instant::now() >= end {
            cpu.gpr[5] = cpu.gpr[5].min(1);
        }
    }
    assert_eq!(cpu.gpr[5], 0, "{:?}", cpu.psw);
    done.store(true, Ordering::Relaxed);
    other.join().unwrap();
    (cpu.gpr[6], cpu.gpr[7])
}

#[test]
fn a_cpu_no_longer_busy_after_a_stop_is_stopped_and_after_a_start_is_not() {
    let mut found = Vec::new();
    for (stop, start, call) in [(5, 4, false), (9, 4, true), (9, 6, true)] {
        let wrong = senses(stop, start, call);
        println!("stop order {stop}, start order {start}, external call {call}: {wrong:?}");
        found.push(wrong);
    }
    assert_eq!(found, [(0, 0); 3]);
}
