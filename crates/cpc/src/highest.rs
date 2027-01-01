//! The highest rates since the power-on reset (D277): the instructions of
//! all CPUs together and the starts of the devices' channel programs, each
//! over an interval of one second. A thread of the machine reads the two
//! counts that there are anyway once a second, so that the CPUs do nothing
//! for it and the rates are kept without a Support Element too.
//!
//! The intervals follow each other without a gap from the power-on reset
//! on. One is never shorter than a second; where the host lets the thread
//! run late it is longer, and the rate is over all of it, so that a pause
//! of the process makes a rate lower, never higher. While the host sleeps
//! its monotonic clock stands still (Linux, macOS) or runs on (Windows):
//! the CPUs stand still too, so no rate gets higher. The interval under way
//! counts once it is over.

use std::io;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use ferrite_arch_s370::Io;
use ferrite_control::{Highest, Peak};

use crate::nanos;

/// The interval a rate is measured over.
pub const INTERVAL: Duration = Duration::from_secs(1);

/// What the counts were when an interval began, and the highest rates of
/// the intervals before it.
pub(crate) struct Meter {
    /// Before the counts were read.
    began: Instant,
    instructions: u64,
    io_starts: u64,
    highest: Highest,
}

impl Meter {
    /// The first interval begins at `epoch`, with both counts zero.
    fn new(epoch: Instant) -> Self {
        Self {
            began: epoch,
            instructions: 0,
            io_starts: 0,
            highest: Highest::default(),
        }
    }

    /// Ends the interval with the counts as `read` gives them, and begins
    /// the next. It lasted from before the counts were read at its begin
    /// until after they were read now: a thread held up between a count and
    /// the clock does not make a rate higher than it was.
    fn end(&mut self, read: impl FnOnce() -> (u64, u64), at: impl FnOnce() -> u64) {
        let next = Instant::now();
        let (instructions, io_starts) = read();
        self.ended(next, Instant::now(), instructions, io_starts, at());
    }

    /// [`end`](Self::end) with the times before and after the counts were
    /// read, and the host's time of day in seconds since 1970.
    fn ended(&mut self, next: Instant, now: Instant, instructions: u64, io_starts: u64, at: u64) {
        let interval_ns = nanos(now.saturating_duration_since(self.began)).max(1);
        let peak = |count: u64| Peak {
            count,
            interval_ns,
            at,
        };
        raise(
            &mut self.highest.instructions,
            peak(instructions.saturating_sub(self.instructions)),
        );
        raise(
            &mut self.highest.io_starts,
            peak(io_starts.saturating_sub(self.io_starts)),
        );
        self.began = next;
        self.instructions = instructions;
        self.io_starts = io_starts;
    }
}

/// Keeps `new` where it is higher than `kept`: of equal rates the first. An
/// interval in which nothing was counted has no rate.
fn raise(kept: &mut Option<Peak>, new: Peak) {
    if new.count > 0 && kept.is_none_or(|k| new.exceeds(&k)) {
        *kept = Some(new);
    }
}

/// The thread that measures, and what it measured. Without the thread, as
/// the host gave none, the CPC runs all the same and keeps no rates.
pub(crate) struct Rates {
    meter: Arc<Mutex<Meter>>,
    quit: Arc<AtomicBool>,
    thread: Option<thread::JoinHandle<()>>,
    /// A thread measures, or did until the machine stopped.
    kept: bool,
}

impl Rates {
    /// Measures from `epoch`, the power-on reset, on a thread of its own.
    pub(crate) fn start(epoch: Instant, steps: Arc<AtomicU64>, io: Io) -> Self {
        let meter = Arc::new(Mutex::new(Meter::new(epoch)));
        let quit = Arc::new(AtomicBool::new(false));
        let (shared, end) = (Arc::clone(&meter), Arc::clone(&quit));
        let thread = thread::Builder::new().name("rates".into()).spawn(move || {
            let mut began = epoch;
            while !end.load(Ordering::Acquire) {
                // A wake-up may come early, and for no reason.
                if let Some(left) = INTERVAL.checked_sub(began.elapsed())
                    && !left.is_zero()
                {
                    thread::park_timeout(left);
                    continue;
                }
                let mut m = shared.lock().unwrap_or_else(PoisonError::into_inner);
                m.end(
                    || (steps.load(Ordering::Relaxed), io.io_starts()),
                    seconds_since_1970,
                );
                began = m.began;
            }
        });
        Self::measured_by(thread, meter, quit)
    }

    /// With the thread that the host gave, or its error.
    fn measured_by(
        thread: io::Result<thread::JoinHandle<()>>,
        meter: Arc<Mutex<Meter>>,
        quit: Arc<AtomicBool>,
    ) -> Self {
        Self {
            meter,
            quit,
            kept: thread.is_ok(),
            thread: thread.ok(),
        }
    }

    /// The highest rates of the intervals that are over; none where no
    /// thread measures.
    pub(crate) fn highest(&self) -> Option<Highest> {
        let meter = self.meter.lock().unwrap_or_else(PoisonError::into_inner);
        self.kept.then_some(meter.highest)
    }

    /// Ends the thread.
    pub(crate) fn stop(&mut self) {
        self.quit.store(true, Ordering::Release);
        if let Some(t) = self.thread.take() {
            t.thread().unpark();
            let _ = t.join();
        }
    }
}

/// The host's time of day; 1970 where its clock is before that.
fn seconds_since_1970() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

#[cfg(test)]
mod tests {
    use super::*;

    const S: Duration = Duration::from_secs(1);

    /// Each rate has its own highest interval and the time it ended.
    #[test]
    fn the_highest_of_each_with_its_time() {
        let t = Instant::now();
        let mut m = Meter::new(t);
        assert_eq!(m.highest, Highest::default());
        // Nothing counted: no rate yet.
        m.ended(t + S, t + S, 0, 0, 100);
        assert_eq!(m.highest, Highest::default());
        m.ended(t + 2 * S, t + 2 * S, 5_000_000, 10, 101);
        m.ended(t + 3 * S, t + 3 * S, 6_000_000, 90, 102);
        // As high as before: the first one stays.
        m.ended(t + 4 * S, t + 4 * S, 11_000_000, 90, 103);
        let peak = |count, at| {
            Some(Peak {
                count,
                interval_ns: 1_000_000_000,
                at,
            })
        };
        assert_eq!(
            m.highest,
            Highest {
                instructions: peak(5_000_000, 101),
                io_starts: peak(80, 102),
            }
        );
    }

    /// A host at its limit of threads: no rates, and nothing else is lost.
    #[test]
    fn without_a_thread_there_are_no_rates() {
        let meter = Arc::new(Mutex::new(Meter::new(Instant::now())));
        let none = Err(io::ErrorKind::WouldBlock.into());
        let mut rates = Rates::measured_by(none, meter, Arc::default());
        assert_eq!(rates.highest(), None);
        rates.stop();
        let mut rates = Rates::start(Instant::now(), Arc::default(), Io::default());
        assert_eq!(rates.highest(), Some(Highest::default()));
        rates.stop();
    }

    /// A process that the host held for a minute executed what it did in
    /// the seconds around it: no high rate, and the next interval is one of
    /// its own.
    #[test]
    fn a_pause_lowers_the_rate() {
        let t = Instant::now();
        let mut m = Meter::new(t);
        m.ended(t + S, t + S, 1_000_000, 100, 1);
        m.ended(t + 61 * S, t + 61 * S, 3_000_000, 300, 61);
        assert_eq!(m.highest.instructions.unwrap().at, 1);
        assert_eq!(m.highest.io_starts.unwrap().at, 1);
        m.ended(t + 62 * S, t + 62 * S, 5_000_000, 500, 62);
        let i = m.highest.instructions.unwrap();
        assert_eq!((i.count, i.at), (2_000_000, 62));
    }

    /// Held up between the counts and the clock: the interval that ends
    /// has the time, and the next begins before its counts were read.
    #[test]
    fn held_up_while_reading_the_counts() {
        let t = Instant::now();
        let mut m = Meter::new(t);
        m.ended(t + S, t + 3 * S, 3_000_000, 0, 1);
        assert_eq!(m.highest.instructions.unwrap().per_second(), 1_000_000.0);
        // Read 1 s later than it began: 2 s in all from `t + S` on.
        m.ended(t + 3 * S, t + 3 * S, 5_000_000, 0, 2);
        assert_eq!(m.highest.instructions.unwrap().per_second(), 1_000_000.0);
    }
}
