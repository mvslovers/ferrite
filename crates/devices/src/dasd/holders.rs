//! Who holds a disk reached through more than one interface (D135, D211,
//! D213): the bookkeeping that the CKD drives ([`super::Dasd`]) and the
//! 3370 ([`crate::fba::FbaDrive`]) share, so that the rules of busy and the
//! device end owed cannot drift apart between the two (D213 Q2, Q4).
//!
//! An interface is the drive's own channel path ([`ferrite_ccw::LOCAL`]),
//! a further channel path of its CPC (D211, from [`ferrite_ccw::PATHS`]
//! up), or another CPC's connection through the device server (D135).

use std::collections::BTreeSet;

use ferrite_ccw::{Due, Interface};

/// Who holds a drive among the interfaces it is reached through (D135):
/// the interface whose channel program runs on it (its implicit
/// allegiance, GA32-0099-06 2.4.1), those it is reserved to (one, or the
/// members of a path group, D212), the one whose unit check it presented
/// and that has not given its next command (the contingent allegiance,
/// 2.4; model choice, N41: per drive on every storage control), and the
/// one whose program's commit the writer still makes. To every other
/// interface the drive is busy, and each interface presented busy is owed
/// a device end for when it is free (GA26-1592-5 p. 74; GA26-1617-3 p. 67;
/// GA26-1661-9 pp. 2-8, 2-9; GA32-0099-06 2.3.3.2).
#[derive(Debug, Default)]
pub(crate) struct Holders {
    pub(crate) allegiance: Option<Interface>,
    pub(crate) reserved: BTreeSet<Interface>,
    pub(crate) contingent: Option<Interface>,
    pub(crate) committing: Option<Interface>,
    /// The interfaces presented busy and not yet free to.
    owed: BTreeSet<Interface>,
    /// The interfaces whose device end is due.
    due: BTreeSet<Interface>,
    /// Who learns that a device end is due to an interface; none while
    /// the drive is reached through its own channel path alone.
    due_to: Option<DueTo>,
}

/// Who learns that a device end is due to an interface
/// ([`ferrite_ccw::Paths::on_due`]).
struct DueTo(Due);

impl std::fmt::Debug for DueTo {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("DueTo")
    }
}

impl Holders {
    /// Whether the drive is reached through more than one interface: a
    /// further channel path or the device server learned of it
    /// ([`Self::on_due`]). A drive that is not runs its commands as before
    /// D135, with no test of the others.
    pub(crate) fn shared(&self) -> bool {
        self.due_to.is_some()
    }

    /// Who learns that a device end is due to an interface.
    pub(crate) fn on_due(&mut self, due: Due) {
        self.due_to = Some(DueTo(due));
    }

    /// Whether an interface other than `interface` holds the drive.
    pub(crate) fn held_from(&self, interface: Interface) -> bool {
        [self.allegiance, self.contingent, self.committing]
            .into_iter()
            .flatten()
            .any(|holder| holder != interface)
            || (!self.reserved.is_empty() && !self.reserved.contains(&interface))
    }

    /// `interface` was presented busy: it is owed a device end for when
    /// the drive is free to it ([3880] p. 2-9: "Busy status was presented
    /// and the device is no longer busy").
    pub(crate) fn owe(&mut self, interface: Interface) {
        self.owed.insert(interface);
    }

    /// Whether the drive is busy to `interface`, held from it by another
    /// interface; if so, `interface` is owed a device end ([3880] p. 2-8:
    /// "the busy bit appears alone in the initial status byte ... if the
    /// device is reserved by another interface"). The one test of busy
    /// for every kind of drive (D213 Q2).
    pub(crate) fn busy_to(&mut self, interface: Interface) -> bool {
        let held = self.held_from(interface);
        if held {
            self.owe(interface);
        }
        held
    }

    /// The device ends due to the interfaces owed one and no longer held
    /// from, told to whoever serves them.
    pub(crate) fn release(&mut self) {
        let free: Vec<Interface> = self
            .owed
            .iter()
            .copied()
            .filter(|&i| !self.held_from(i))
            .collect();
        for i in free {
            self.owed.remove(&i);
            self.due.insert(i);
            if let Some(DueTo(due)) = &self.due_to {
                due(i);
            }
        }
    }

    /// Takes the device end due to `interface`, if one is.
    pub(crate) fn take_due(&mut self, interface: Interface) -> bool {
        self.due.remove(&interface)
    }

    /// A system reset of `interface`: its reservation, its contingent
    /// allegiance and the device end owed to it end, and nothing of
    /// another interface's ("A system reset cancels reservation of a
    /// device to the resetting channel only", [3880] pp. 3-21, 4-65).
    /// Whether it held a reservation. Its program's allegiance is the
    /// drive's to end, with the program's state; then [`Self::release`].
    pub(crate) fn reset(&mut self, interface: Interface) -> bool {
        let reserved = self.reserved.remove(&interface);
        if self.contingent == Some(interface) {
            self.contingent = None;
        }
        self.owed.remove(&interface);
        self.due.remove(&interface);
        reserved
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use ferrite_ccw::{LOCAL, PATHS};

    use super::*;

    /// Busy to the others while one interface holds the drive, by each of
    /// the four holds, and the device end owed to each interface presented
    /// busy is told once the drive is free to it.
    #[test]
    fn busy_and_the_device_end_owed() {
        let told = Arc::new(Mutex::new(Vec::new()));
        let mut h = Holders::default();
        let to = Arc::clone(&told);
        h.on_due(Arc::new(move |i| to.lock().unwrap().push(i)));
        assert!(h.shared());
        let other = PATHS;
        for hold in 0..4 {
            match hold {
                0 => h.allegiance = Some(LOCAL),
                1 => h.contingent = Some(LOCAL),
                2 => h.committing = Some(LOCAL),
                _ => {
                    h.reserved.insert(LOCAL);
                }
            }
            assert!(!h.busy_to(LOCAL), "{hold}");
            assert!(h.busy_to(other), "{hold}");
            h.release();
            assert!(told.lock().unwrap().is_empty(), "{hold}");
            (h.allegiance, h.contingent, h.committing) = (None, None, None);
            h.reserved.clear();
            h.release();
            assert_eq!(*told.lock().unwrap(), [other], "{hold}");
            assert!(h.take_due(other) && !h.take_due(other), "{hold}");
            told.lock().unwrap().clear();
        }
    }

    /// A system reset of one interface ends its reservation and what it was
    /// owed, and leaves another interface's reservation in place.
    #[test]
    fn a_reset_ends_only_its_own() {
        let mut h = Holders::default();
        h.on_due(Arc::new(|_| {}));
        h.reserved.insert(LOCAL);
        assert!(h.busy_to(PATHS));
        assert!(!h.reset(PATHS));
        assert!(h.held_from(PATHS));
        h.release();
        assert!(!h.take_due(PATHS));
        assert!(h.busy_to(PATHS));
        assert!(h.reset(LOCAL));
        h.release();
        assert!(h.take_due(PATHS));
        h.contingent = Some(PATHS);
        assert!(!h.reset(PATHS));
        assert!(!h.held_from(LOCAL));
    }
}
