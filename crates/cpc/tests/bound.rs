//! The bound of the CPC's orders (D220 A2, D224 Q8): a job a CPU does
//! not carry out within it is late, and is carried out later, which its
//! `late` says; a pause that a CPU does not reach within it is given up,
//! and the CPUs that paused go on.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::channel;
use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant};

use ferrite_cpc::{Machine, host_tod};
use ferrite_mem::MainStorage;

/// The bound where a CPU must be late.
const SHORT: Duration = Duration::from_millis(200);

/// The bound where a CPU must answer: longer than a host under load keeps
/// its thread from running. A test that passes does not wait for it.
const LONG: Duration = Duration::from_secs(10);

/// The bound where one CPU must answer and another one be late: the test
/// waits for all of it.
const BOTH: Duration = Duration::from_secs(2);

fn machine(cpus: u16) -> Machine {
    let (reports, _received) = channel();
    Machine::new(
        cpus,
        0,
        ferrite_arch_s370::S370_STANDARD_FACILITIES,
        host_tod(),
        MainStorage::new(64 * 1024),
        reports,
    )
}

#[test]
fn a_job_within_the_bound_gives_its_result() {
    let m = machine(1);
    let late = Arc::new(AtomicBool::new(false));
    let l = Arc::clone(&late);
    let r = m.with_cpu_within(
        0,
        LONG,
        |c, _| c.state,
        move || l.store(true, Ordering::SeqCst),
    );
    assert_eq!(r, Some(ferrite_arch_s370::RunState::Stopped));
    assert!(!late.load(Ordering::SeqCst));
}

#[test]
fn a_held_cpu_is_late_and_carries_the_job_out_later() {
    let m = machine(2);
    let hold = m.hold(0);
    let (done, late) = mpsc::channel();
    let begun = Instant::now();
    let r = m.with_cpu_within(0, SHORT, |c, _| c.restart(), move || done.send(()).unwrap());
    assert_eq!(r, None);
    assert!(begun.elapsed() >= SHORT);
    // Not before the CPU is let go.
    assert!(late.recv_timeout(SHORT).is_err());
    drop(hold);
    late.recv_timeout(LONG).unwrap();
    // CPU 1 was not held.
    assert!(
        m.with_cpu_within(1, LONG, |_, _| (), || panic!("CPU 1 is late"))
            .is_some()
    );
}

#[test]
fn a_pause_a_cpu_does_not_reach_lets_the_others_go_on() {
    let m = machine(2);
    let hold = m.hold(1);
    let called = AtomicBool::new(false);
    let r = m.paused_within(BOTH, |_, _| called.store(true, Ordering::SeqCst));
    assert_eq!(r, Err(vec![1]));
    assert!(!called.load(Ordering::SeqCst));
    // CPU 0 paused and was let go: it carries out the next job at once.
    assert!(
        m.with_cpu_within(0, LONG, |_, _| (), || panic!("CPU 0 is late"))
            .is_some()
    );
    // CPU 1, let go, passes its pause and goes on too.
    drop(hold);
    assert!(
        m.with_cpu_within(1, LONG, |_, _| (), || panic!("CPU 1 is late"))
            .is_some()
    );
    assert_eq!(m.paused_within(LONG, |s, _| s.len()), Ok(2));
}
