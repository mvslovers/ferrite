//! What `ferrite run` showed, for the step `wait` of a script: the lines
//! the integrated console printed, not those the operator typed, and
//! Ferrite's messages, but not those of the scripts
//! and of DIAGNOSE X'008' themselves, which name the text waited for. The
//! last [`KEPT`] lines are kept, each with its number.

use std::collections::VecDeque;
use std::sync::{Arc, Condvar, Mutex};
use std::time::Instant;

/// How [`Transcript::wait_unless`] ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Waited {
    /// A line with the text was shown.
    Seen,
    /// The deadline came first.
    TimedOut,
    /// The waiter was told to end ([`Transcript::wake`]).
    Ended,
}

/// The lines kept.
pub const KEPT: usize = 10_000;

/// The lines shown; clones share them.
#[derive(Clone, Default)]
pub struct Transcript(Arc<(Mutex<Lines>, Condvar)>);

#[derive(Default)]
struct Lines {
    /// The lines kept, each with its number.
    kept: VecDeque<(u64, String)>,
    /// The number of the next line.
    next: u64,
    /// The console's line not yet ended.
    partial: String,
}

impl Lines {
    fn push(&mut self, line: String) {
        if self.kept.len() == KEPT {
            self.kept.pop_front();
        }
        self.kept.push_back((self.next, line));
        self.next += 1;
    }
}

impl Transcript {
    /// The number the next line will have: [`Self::wait_for`] from here
    /// looks at the lines shown after this call.
    pub fn mark(&self) -> u64 {
        self.0.0.lock().unwrap().next
    }

    /// Text the console printed: a line ends at each new line; the rest
    /// waits for its end, and is seen meanwhile.
    pub fn printed(&self, text: &str) {
        let mut lines = self.0.0.lock().unwrap();
        for (k, part) in text.split('\n').enumerate() {
            if k > 0 {
                let line = std::mem::take(&mut lines.partial);
                lines.push(line);
            }
            lines.partial.push_str(part);
        }
        self.0.1.notify_all();
    }

    /// A line shown whole, such as a message.
    pub fn line(&self, line: String) {
        let mut lines = self.0.0.lock().unwrap();
        lines.push(line);
        self.0.1.notify_all();
    }

    /// Waits until a line numbered `since` or later contains `text`,
    /// ASCII case ignored (the console's line not yet ended counts), or
    /// until `deadline`: whether one did.
    pub fn wait_for(&self, since: u64, text: &str, deadline: Option<Instant>) -> bool {
        let wanted = text.to_ascii_uppercase();
        let has = |_, line: &str| line.to_ascii_uppercase().contains(&wanted);
        self.wait_unless(since, &has, deadline, &|| false) == Waited::Seen
    }

    /// Waits until `seen` takes a line numbered `since` or later, given
    /// its number and its text (the console's line not yet ended with the
    /// number it will have), until `deadline`, or until `ended` tells so,
    /// as it is asked each time the transcript wakes its waiters: at each
    /// line, and at [`Self::wake`] (a load script that a new load ends,
    /// D185).
    pub fn wait_unless(
        &self,
        since: u64,
        seen: &dyn Fn(u64, &str) -> bool,
        deadline: Option<Instant>,
        ended: &dyn Fn() -> bool,
    ) -> Waited {
        let mut lines = self.0.0.lock().unwrap();
        loop {
            if ended() {
                return Waited::Ended;
            }
            let taken = lines
                .kept
                .iter()
                .rev()
                .take_while(|(n, _)| *n >= since)
                .any(|(n, l)| seen(*n, l));
            if taken || (lines.next >= since && seen(lines.next, &lines.partial)) {
                return Waited::Seen;
            }
            lines = match deadline {
                Some(d) => {
                    let now = Instant::now();
                    if now >= d {
                        return Waited::TimedOut;
                    }
                    self.0.1.wait_timeout(lines, d - now).unwrap().0
                }
                None => self.0.1.wait(lines).unwrap(),
            };
        }
    }

    /// Wakes the waiters, so that they ask whether they are to end. Under
    /// the lock: a waiter that asked before the end was set is waiting
    /// by now, and is woken.
    pub fn wake(&self) {
        let _lines = self.0.0.lock().unwrap();
        self.0.1.notify_all();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn a_wait_sees_the_lines_after_its_mark() {
        let t = Transcript::default();
        t.line("IEE334I HALT OR SWITCH".into());
        let mark = t.mark();
        let soon = || Some(Instant::now() + Duration::from_millis(20));
        // Before the mark: not seen.
        assert!(!t.wait_for(mark, "iee334i", soon()));
        t.printed("$HASP099 ALL AVAILABLE FUNCTIONS COMPLETE\n$HASP085 JES2 TERM");
        assert!(t.wait_for(mark, "hasp099", soon()));
        // The line not yet ended counts.
        assert!(t.wait_for(mark, "$HASP085", soon()));
        assert!(!t.wait_for(t.mark() + 1, "$HASP085", soon()));
        // From another thread, while it waits.
        let other = t.clone();
        let mark = t.mark();
        let waiter = std::thread::spawn(move || other.wait_for(mark, "IEF404I", None));
        std::thread::sleep(Duration::from_millis(20));
        t.line("IEF404I SHUTDOWN - ENDED".into());
        assert!(waiter.join().unwrap());
    }

    #[test]
    fn a_wait_ends_when_told() {
        use std::sync::atomic::{AtomicBool, Ordering};
        let t = Transcript::default();
        let end = Arc::new(AtomicBool::new(false));
        let (other, flag) = (t.clone(), Arc::clone(&end));
        let waiter = std::thread::spawn(move || {
            other.wait_unless(0, &|_, _| false, None, &|| flag.load(Ordering::SeqCst))
        });
        std::thread::sleep(Duration::from_millis(20));
        end.store(true, Ordering::SeqCst);
        t.wake();
        assert_eq!(waiter.join().unwrap(), Waited::Ended);
        // Not told: the deadline, the line, by its number and its text.
        let x = |n: u64, line: &str| (n, line) == (0, "X");
        let soon = Some(Instant::now() + Duration::from_millis(10));
        assert_eq!(t.wait_unless(0, &x, soon, &|| false), Waited::TimedOut);
        t.line("X".into());
        assert_eq!(t.wait_unless(0, &x, None, &|| false), Waited::Seen);
    }

    #[test]
    fn the_transcript_keeps_the_last_lines() {
        let t = Transcript::default();
        for n in 0..KEPT + 5 {
            t.line(format!("<{n}>"));
        }
        let now = Some(Instant::now());
        assert!(!t.wait_for(0, "<4>", now));
        assert!(t.wait_for(0, "<5>", now));
        assert!(t.wait_for(0, &format!("<{}>", KEPT + 4), now));
    }
}
