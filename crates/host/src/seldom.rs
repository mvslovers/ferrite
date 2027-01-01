//! A message that can come very often, told at most once in a time: with the
//! count of the others ([`Seldom`]), or each kind of it once ([`Told`]).

use std::collections::VecDeque;
use std::time::{Duration, Instant};

/// How often it is told, and what was not.
#[derive(Debug)]
pub struct Seldom {
    every: Duration,
    last: Option<Instant>,
    untold: u32,
}

impl Seldom {
    /// Told at most once in `every`.
    pub fn new(every: Duration) -> Self {
        Self {
            every,
            last: None,
            untold: 0,
        }
    }

    /// Whether the one that comes at `now` is told; it is counted if not.
    pub fn tells(&mut self, now: Instant) -> bool {
        if self
            .last
            .is_some_and(|t| now.saturating_duration_since(t) < self.every)
        {
            self.untold += 1;
            return false;
        }
        self.last = Some(now);
        true
    }

    /// The count of those not told, once the time is over; then it begins
    /// anew.
    pub fn due(&mut self, now: Instant) -> Option<u32> {
        let over = self
            .last
            .is_some_and(|t| now.saturating_duration_since(t) >= self.every);
        if !over || self.untold == 0 {
            return None;
        }
        self.last = Some(now);
        self.rest()
    }

    /// The count of those not told, whatever the time.
    pub fn rest(&mut self) -> Option<u32> {
        let n = std::mem::take(&mut self.untold);
        (n > 0).then_some(n)
    }
}

/// The time in which the operator is told the same of a client once (D256).
pub const QUIET: Duration = Duration::from_secs(60);

/// How many of them in [`QUIET`] altogether: a client chooses its type and
/// size, so that each connection could bring a new one.
pub const LINES: usize = 64;

/// What the operator was told of clients in the last minute (D256).
#[derive(Clone, Debug)]
pub struct Told<K>(VecDeque<(Instant, K)>);

impl<K> Default for Told<K> {
    fn default() -> Self {
        Self(VecDeque::new())
    }
}

impl<K: PartialEq> Told<K> {
    /// Whether to tell `what` at `now`; it is kept then.
    pub fn takes(&mut self, what: K, now: Instant) -> bool {
        while let Some((at, _)) = self.0.front()
            && now.saturating_duration_since(*at) >= QUIET
        {
            self.0.pop_front();
        }
        if self.0.len() >= LINES || self.0.iter().any(|(_, w)| *w == what) {
            return false;
        }
        self.0.push_back((now, what));
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The same once a minute, and no more than [`LINES`] in all, which is
    /// what is kept.
    #[test]
    fn each_is_told_once_a_minute() {
        let mut told = Told::default();
        let start = Instant::now();
        let second = Duration::from_secs(1);
        assert!(told.takes(0, start));
        assert!(!told.takes(0, start + 59 * second));
        assert!(told.takes(1, start + 59 * second));
        assert!(told.takes(0, start + 60 * second));
        let later = start + 200 * second;
        let lines = (0..1000).filter(|&n| told.takes(n, later)).count();
        assert_eq!((lines, told.0.len()), (LINES, LINES));
        assert!(told.takes(5, later + QUIET));
        assert_eq!(told.0.len(), 1);
    }

    #[test]
    fn the_first_is_told_and_the_others_counted() {
        let at = Instant::now();
        let s = |n| at + Duration::from_secs(n);
        let mut m = Seldom::new(Duration::from_secs(10));
        assert_eq!(m.due(s(0)), None);
        assert!(m.tells(s(0)));
        assert_eq!(m.due(s(20)), None);
        assert!(m.tells(s(20)));
        assert!(!m.tells(s(21)));
        assert!(!m.tells(s(29)));
        assert_eq!(m.due(s(29)), None);
        assert_eq!(m.due(s(30)), Some(2));
        // The time begins anew.
        assert!(!m.tells(s(31)));
        assert_eq!(m.rest(), Some(1));
        assert_eq!(m.rest(), None);
        assert!(m.tells(s(40)));
    }
}
