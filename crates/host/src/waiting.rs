//! A bounded number of things of one connection that wait for the machine:
//! with all places taken no more is read from the client, and TCP holds it
//! back.

use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

/// The places of a connection.
#[derive(Debug)]
pub struct Queue {
    places: usize,
    taken: Mutex<usize>,
    freed: Condvar,
}

impl Queue {
    /// A queue of so many places.
    pub fn new(places: usize) -> Arc<Self> {
        Arc::new(Self {
            places,
            taken: Mutex::default(),
            freed: Condvar::new(),
        })
    }

    /// A place, once one is free; none if that takes longer than `time`.
    pub fn place(self: &Arc<Self>, time: Duration) -> Option<Place> {
        let taken = self.taken.lock().unwrap();
        let (mut taken, _) = self
            .freed
            .wait_timeout_while(taken, time, |taken| *taken >= self.places)
            .unwrap();
        if *taken >= self.places {
            return None;
        }
        *taken += 1;
        Some(Place(Arc::clone(self)))
    }

    /// A place, free or not: for what was read from a client that is gone.
    pub fn beyond(self: &Arc<Self>) -> Place {
        *self.taken.lock().unwrap() += 1;
        Place(Arc::clone(self))
    }
}

/// A place in a [`Queue`]. Dropped, it is free, also with a machine that
/// takes no more.
#[derive(Debug)]
pub struct Place(Arc<Queue>);

/// A place is equal to itself alone.
impl PartialEq for Place {
    fn eq(&self, other: &Self) -> bool {
        std::ptr::eq(self, other)
    }
}

impl Eq for Place {}

impl Drop for Place {
    fn drop(&mut self) {
        *self.0.taken.lock().unwrap() -= 1;
        self.0.freed.notify_one();
    }
}
