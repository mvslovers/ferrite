//! A waiting CPU's thread and its next event (D98): the thread sleeps
//! half the way to the event, again and again, so that the sleep that
//! passes the event is a short one, whatever the host lets a long sleep
//! run over; on Windows, whose park ends on the system timer's tick, it
//! parks no closer to the event than the tick, and sleeps the rest in
//! pieces (D228 Q7 (1)).

use std::sync::mpsc::channel;
use std::time::{Duration, Instant};

use ferrite_arch_s370::{Psw, RunState, S370_STANDARD_FACILITIES};
use ferrite_cpc::{Ended, Machine, host_tod};
use ferrite_mem::MainStorage;

/// TOD-clock units per microsecond (bit 51).
const MICROSECOND: u64 = 1 << 12;

/// TOD-clock units per millisecond.
const MILLISECOND: u64 = 1000 * MICROSECOND;

/// A CPU that waits for its clock comparator, 160 ms ahead: its thread
/// chooses no sleep of more than half of what is left, but for the last
/// ones of a millisecond at most, sleeps between its looks (a thread that
/// did not would look thousands of times), and the interruption comes when
/// it is due. The sleeps are judged as the thread chose them: a host under
/// load lets them run over, and then there are fewer of them, but none
/// goes further.
#[test]
fn a_waiting_cpu_goes_to_its_event_in_halves() {
    let mem = MainStorage::new(64 * 1024);
    // The external new PSW: a disabled wait.
    mem.write(88, &[0x00, 0x02, 0x00, 0x00, 0x00, 0x00, 0x0D, 0xAD])
        .unwrap();
    let (reports, received) = channel();
    let mut m = Machine::new(1, 0, S370_STANDARD_FACILITIES, host_tod(), mem, reports);
    let before = m.looks();
    let began = Instant::now();
    m.with_cpu(0, |cpu, mem| {
        cpu.sync_time(mem);
        // The clock comparator's subclass mask.
        cpu.cr[0] = 0x0000_0800;
        cpu.clock_comparator = cpu.tod.value + 160 * MILLISECOND;
        // Waiting, enabled for external interruptions.
        cpu.psw = Psw::from_bytes([0x01, 0x02, 0, 0, 0, 0, 0, 0]);
        cpu.state = RunState::Operating;
    });
    let Ended::DisabledWait(psw) = m.until_ended(&received, 0) else {
        panic!("no disabled wait");
    };
    let took = began.elapsed();
    assert_eq!(psw.address, 0x0DAD);
    assert!(took >= Duration::from_millis(160), "after {took:?}");
    let looks = m.looks() - before;
    let far = m.longest_sleep_past_half();
    eprintln!("{looks} looks in {took:?}, the longest sleep past half {far:?}");
    assert!(far <= Duration::from_millis(1), "{far:?}");
    assert!(looks <= 60, "{looks} looks");
    m.stop();
}

/// How late a waiting CPU takes its clock comparator's interruptions
/// (D228 Q7 (7)): the CPU waits for it, at distances from under a piece
/// to past a tick and its parks, and its handler stores the clock. No
/// interruption comes before its time, and half come within 5 ms of it:
/// a host whose park ended on Windows' tick would be some 8 ms late half
/// the time. The times go to standard error, for a run on a host to be
/// measured (`--nocapture`).
#[test]
fn a_waiting_cpu_takes_its_clock_comparator_on_time() {
    const AT: u64 = 0x200;
    let mem = MainStorage::new(64 * 1024);
    // The external new PSW: disabled, at 400.
    mem.write(88, &[0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x04, 0x00])
        .unwrap();
    // STCK 200; LPSW 208, a disabled wait.
    mem.write(0x400, &[0xB2, 0x05, 0x02, 0x00, 0x82, 0x00, 0x02, 0x08])
        .unwrap();
    mem.write(0x208, &[0x00, 0x02, 0x00, 0x00, 0x00, 0x00, 0x0D, 0xAD])
        .unwrap();
    let (reports, _received) = channel();
    let mut m = Machine::new(1, 0, S370_STANDARD_FACILITIES, host_tod(), mem, reports);
    let mut lates = Vec::new();
    for round in 0..3 {
        for ahead in [700, 2_000, 9_000, 17_000, 21_000, 40_000] {
            m.mem.write(AT, &[0; 8]).unwrap();
            let comparator = m.with_cpu(0, move |cpu, mem| {
                cpu.sync_time(mem);
                // The clock comparator's subclass mask.
                cpu.cr[0] = 0x0000_0800;
                cpu.clock_comparator = cpu.tod.value + ahead * MICROSECOND;
                // Waiting, enabled for external interruptions.
                cpu.psw = Psw::from_bytes([0x01, 0x02, 0, 0, 0, 0, 0, 0]);
                cpu.state = RunState::Operating;
                cpu.clock_comparator
            });
            // Looked at without waking the CPU's thread.
            let began = Instant::now();
            let clock = loop {
                match m.mem.read_u64(AT).unwrap() {
                    0 => {
                        assert!(began.elapsed() < Duration::from_secs(10), "no interruption");
                        std::thread::sleep(Duration::from_millis(1));
                    }
                    clock => break clock,
                }
            };
            assert!(
                clock > comparator,
                "round {round}, {ahead} µs: the interruption before its time"
            );
            lates.push((ahead, (clock - comparator) / MICROSECOND));
        }
    }
    eprintln!("(µs ahead, µs late): {lates:?}");
    let mut late: Vec<u64> = lates.iter().map(|&(_, l)| l).collect();
    late.sort_unstable();
    let median = late[late.len() / 2];
    assert!(median <= 5_000, "{median} µs late half the time");
    m.stop();
}
