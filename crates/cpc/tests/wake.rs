//! A request given to a CPU after its thread looked for requests, and
//! before the thread sleeps, is carried out at once, also where something
//! on the thread took the wake-up in between: the host's library may, as
//! macOS' does at the first use of a `LazyLock` by two threads at once.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::channel;
use std::thread;
use std::time::{Duration, Instant};

use ferrite_arch_s370::{RunState, S370_STANDARD_FACILITIES};
use ferrite_cpc::{Machine, host_tod};
use ferrite_mem::MainStorage;

/// What the test waits for a job at most.
const LONG: Duration = Duration::from_secs(10);

/// How often the wake-up is taken. A stopped CPU's thread sleeps 250 ms:
/// if each job waited for the end of a sleep, they would take 5 s.
const ROUNDS: u32 = 20;

#[test]
fn a_job_whose_wake_up_was_taken_does_not_wait_for_the_sleep() {
    let (reports, _received) = channel();
    let m = Machine::new(
        1,
        0,
        S370_STANDARD_FACILITIES,
        host_tod(),
        MainStorage::new(64 * 1024),
        reports,
    );
    let mut took = Duration::ZERO;
    for _ in 0..ROUNDS {
        // Lets the CPU's thread go to sleep: the next job then wakes it,
        // and no wake-up is left when that job begins.
        thread::sleep(Duration::from_millis(20));
        // The `late` of a job runs on the CPU's thread between its look
        // for jobs and its sleep. The job waits until it is late.
        let (go, gone) = channel::<()>();
        let (here, is_here) = channel();
        let given = Arc::new(AtomicBool::new(false));
        let next = Arc::clone(&given);
        let io = m.io().clone();
        let late = move || {
            // A host under load may not have let it sleep: of the wake-ups,
            // only that of the job given now is to count.
            io.woken(0);
            here.send(()).unwrap();
            while !next.load(Ordering::Acquire) {
                thread::yield_now();
            }
            // Takes the wake-up, and does not wait.
            thread::park_timeout(Duration::ZERO);
        };
        let waits = move |_: &mut _, _: &_| {
            let _ = gone.recv();
        };
        assert_eq!(m.with_cpu_within(0, Duration::ZERO, waits, late), None);
        drop(go);
        is_here.recv_timeout(LONG).unwrap();
        let begun = Instant::now();
        let job = m.queue(0, |c, _| c.state, || {});
        given.store(true, Ordering::Release);
        assert_eq!(job.within(begun + LONG), Some(RunState::Stopped));
        took += begun.elapsed();
    }
    assert!(took < Duration::from_millis(2500), "{took:?}");
}
