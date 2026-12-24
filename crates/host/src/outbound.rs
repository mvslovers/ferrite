//! What a link has handed to its writing thread and not yet written, so
//! that the end of a run waits for it. Counted only while a connection
//! is up: what is queued without one is for no one, and what is left
//! when a connection is lost goes with it, whose loss is told.

use std::sync::{Condvar, Mutex};
use std::time::Instant;

#[derive(Debug, Default)]
struct State {
    up: bool,
    pending: usize,
}

/// The bytes a link's writer has to write.
#[derive(Debug, Default)]
pub struct Outbound {
    state: Mutex<State>,
    written: Condvar,
}

impl Outbound {
    /// A connection is up; nothing is pending on it yet.
    pub fn up(&self) {
        *self.state.lock().unwrap() = State {
            up: true,
            pending: 0,
        };
        self.written.notify_all();
    }

    /// The connection is gone, with what was pending on it.
    pub fn down(&self) {
        *self.state.lock().unwrap() = State::default();
        self.written.notify_all();
    }

    /// `n` bytes are handed to the writer: the bytes counted, `n` while a
    /// connection is up, else 0; the writer gives them back by
    /// [`Self::written`].
    pub fn queued(&self, n: usize) -> usize {
        let mut s = self.state.lock().unwrap();
        if !s.up {
            return 0;
        }
        s.pending += n;
        n
    }

    /// The writer has written (or dropped) bytes counted by
    /// [`Self::queued`].
    pub fn written(&self, n: usize) {
        if n == 0 {
            return;
        }
        let mut s = self.state.lock().unwrap();
        s.pending = s.pending.saturating_sub(n);
        drop(s);
        self.written.notify_all();
    }

    /// Waits until `until` for the writer to have written all: the bytes
    /// not written then.
    pub fn unsent(&self, until: Instant) -> usize {
        let mut s = self.state.lock().unwrap();
        while s.pending > 0 {
            let now = Instant::now();
            if now >= until {
                break;
            }
            s = self.written.wait_timeout(s, until - now).unwrap().0;
        }
        s.pending
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use std::time::Duration;

    #[test]
    fn counted_while_up_and_waited_for() {
        let o = Arc::new(Outbound::default());
        assert_eq!(o.queued(5), 0);
        o.up();
        assert_eq!(o.queued(5), 5);
        assert_eq!(o.queued(3), 3);
        assert_eq!(o.unsent(Instant::now() + Duration::from_millis(20)), 8);
        let w = Arc::clone(&o);
        let t = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(50));
            w.written(5);
            w.written(3);
        });
        assert_eq!(o.unsent(Instant::now() + Duration::from_secs(10)), 0);
        t.join().unwrap();
        o.queued(4);
        o.down();
        assert_eq!(o.unsent(Instant::now()), 0);
    }
}
