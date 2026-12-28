//! A message that can come very often, told at most once in a time, with the
//! count of the others.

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

#[cfg(test)]
mod tests {
    use super::*;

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
