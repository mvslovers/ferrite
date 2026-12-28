//! A job after one that leaves a stop or a restart pending finds it
//! performed: the CPU's thread lets the CPU come to its interruption point
//! before it carries out the next job, so that a status after the stop
//! key finds the CPU stopped. The jobs held back come at once after it.

use std::sync::mpsc::channel;
use std::time::{Duration, Instant};

use ferrite_arch_s370::{Psw, RateControl, RunState, S370_STANDARD_FACILITIES};
use ferrite_cpc::{Machine, host_tod};
use ferrite_mem::MainStorage;

/// What a test waits for a job at most.
const LONG: Duration = Duration::from_secs(10);

/// BC 15 to itself, at X'800'.
const LOOP: [u8; 4] = [0x47, 0xF0, 0x08, 0x00];

/// A PSW at the loop, and a disabled wait.
const AT_LOOP: [u8; 8] = [0, 0, 0, 0, 0, 0, 0x08, 0x00];
const DISABLED_WAIT: [u8; 8] = [0x00, 0x02, 0, 0, 0, 0, 0, 0];

fn machine() -> Machine {
    let mem = MainStorage::new(64 * 1024);
    mem.write(0x800, &LOOP).unwrap();
    // The restart new PSW: the loop.
    mem.write(0, &AT_LOOP).unwrap();
    let (reports, _received) = channel();
    Machine::new(1, 0, S370_STANDARD_FACILITIES, host_tod(), mem, reports)
}

#[test]
fn a_job_after_a_stop_finds_the_cpu_stopped() {
    let m = machine();
    m.with_cpu(0, |c, _| {
        c.psw = Psw::from_bytes(AT_LOOP);
        c.start();
    });
    // The two jobs come to the CPU's thread together: it is held while
    // they are given.
    let hold = m.hold(0);
    let stop = m.queue(0, |c, _| c.stop(), || {});
    let state = m.queue(0, |c, _| (c.state, c.psw.address), || {});
    drop(hold);
    let until = Instant::now() + LONG;
    assert_eq!(stop.within(until), Some(()));
    let (state, address) = state.within(until).unwrap();
    assert_eq!(state, RunState::Stopped);
    assert_eq!(address, 0x800);
}

/// Whether every CPU is stopped, as a thread beside them sees it
/// (D236 Q2): a CPU in a wait is not.
#[test]
fn all_cpus_stopped_as_seen_from_beside() {
    let m = machine();
    let stopped = m.configuration().all_stopped();
    let until = |is: bool| {
        let end = Instant::now() + LONG;
        while stopped() != is {
            assert!(Instant::now() < end, "stopped is not {is}");
            std::thread::sleep(Duration::from_millis(2));
        }
    };
    until(true);
    for psw in [AT_LOOP, DISABLED_WAIT] {
        m.with_cpu(0, move |c, _| {
            c.psw = Psw::from_bytes(psw);
            c.start();
        });
        until(false);
        m.with_cpu(0, |c, _| c.stop());
        until(true);
    }
    drop(m);
    assert!(stopped());
}

#[test]
fn a_job_after_a_restart_finds_its_interruption_taken() {
    let m = machine();
    // Stopped since power-on, at X'900'.
    m.with_cpu(0, |c, _| {
        c.psw = Psw::from_bytes([0, 0, 0, 0, 0, 0, 0x09, 0x00])
    });
    let hold = m.hold(0);
    let restart = m.queue(0, |c, _| c.restart(), || {});
    let state = m.queue(0, |c, m| (c.state, m.read_u64(8).unwrap()), || {});
    drop(hold);
    let until = Instant::now() + LONG;
    assert_eq!(restart.within(until), Some(()));
    let (state, old) = state.within(until).unwrap();
    assert_eq!(state, RunState::Operating);
    // The restart old PSW: where the CPU was stopped.
    assert_eq!(Psw::from_bytes(old.to_be_bytes()).address, 0x900);
}

/// The jobs held back after a stop do not wait for the thread's sleep
/// (250 ms in a disabled wait): the wake-up of the two jobs given to a
/// sleeping thread can be one, which the first job's round has used.
#[test]
fn the_jobs_after_a_stop_come_at_once() {
    let m = machine();
    let mut slowest = Duration::ZERO;
    for _ in 0..20 {
        m.with_cpu(0, |c, _| {
            c.psw = Psw::from_bytes(DISABLED_WAIT);
            c.state = RunState::Operating;
        });
        // The thread comes to its sleep.
        std::thread::sleep(Duration::from_millis(5));
        let began = Instant::now();
        let stop = m.queue(0, |c, _| c.stop(), || {});
        let state = m.queue(0, |c, _| c.state, || {});
        assert_eq!(stop.within(began + LONG), Some(()));
        assert_eq!(state.within(began + LONG), Some(RunState::Stopped));
        slowest = slowest.max(began.elapsed());
    }
    assert!(slowest < Duration::from_millis(200), "{slowest:?}");
}

/// A restart from the stopped state at instruction step is a step: the
/// interruption, one instruction, the stop. A job after it finds all of it
/// done, not the CPU operating between the interruption and the
/// instruction.
#[test]
fn a_job_after_a_restart_at_instruction_step_finds_the_step_ended() {
    let m = machine();
    m.configuration()
        .set_rate(Some(0), RateControl::InstructionStep)
        .unwrap();
    let hold = m.hold(0);
    let restart = m.queue(0, |c, _| c.restart(), || {});
    let state = m.queue(0, |c, _| (c.state, c.stepped().cloned()), || {});
    drop(hold);
    let until = Instant::now() + LONG;
    assert_eq!(restart.within(until), Some(()));
    let (state, step) = state.within(until).unwrap();
    assert_eq!(state, RunState::Stopped);
    let step = step.expect("the step's record");
    assert_eq!(step.before.len(), 1, "{step:?}");
    assert_eq!(step.executed.len(), 1, "{step:?}");
    assert_eq!(step.executed[0].address, 0x800);
}
