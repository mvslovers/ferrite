//! The contingent connection of a storage control (D217): after the
//! channel accepts unit check from a drive, the 3830's storage control and
//! a 3880's storage director stay with that drive and interface until the
//! sense is read, busy to every other address ("During the contingent
//! connection state, the storage control appears busy to all other
//! addresses except the one with the unit check", [1592] p. 15; control
//! unit busy when "The storage director is maintaining a contingent
//! connection to some device other than the addressed device", [1661] p.
//! 2-7), and the 2314's two-channel switch stays with its channel "unless
//! there is a unit check condition and the sense information has not been
//! read" ([3599] p. 52). The 3990 is not so ([0099] 2.4, 2.3.3.1: "This is
//! not the case in this subsystem"): its drives keep the contingent
//! allegiance of D135 alone, as the drives of every storage control do
//! besides (N41).
//!
//! A START I/O or TEST I/O that the connection is busy to gets busy and
//! status modifier (GA22-7000-10 p. 13-29 case 5, p. 13-34 case 2, the
//! figure on p. 13-66, "CU working"); each interface so answered is owed
//! one control-unit end, however many it got ([6974] 2.6.5), at the
//! address that last got it (D217 Q2 (a)), pending once the connection
//! ends (p. 13-65 item 1). The connection ends with the holder's next
//! command but No-op, a Sense too ([1661] p. 2-8: zero initial status for
//! Sense "if the Sense command is issued while in a contingent
//! connection"), and with a system reset of the holder's interface.
//!
//! It is kept by the storage director the unit check came through
//! ([`Director`], D198 Q5), shared by the drives of its control unit, so
//! that a drive on two control units holds only the one: the other
//! director's addresses see the drive's own busy, as before (D135).

use std::collections::{BTreeMap, BTreeSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, MutexGuard, PoisonError};

use std::io::{Read, Seek, Write};

use ferrite_ccw::{Due, Interface, unit};

use super::paths::Key;
use super::{Dasd, Director, StorageControl};

/// No-op's command code: the holder's No-op keeps the connection ([1592]
/// p. 15: "a command other than Test I/O or No-op").
const NO_OP: u8 = 0x03;

/// How far a storage control's contingent connection reaches (D217 Q1).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Reach {
    /// The 3830's storage control and a 3880's storage director: busy to
    /// every other address on every interface, and to the drive itself on
    /// another interface, the storage control staying with the interface
    /// of the unit check ([1592] p. 74; [1617] p. 67).
    Director,
    /// The 2314's two-channel switch: it stays with its channel, busy to
    /// the other channel at every address of the 2314 ([3599] p. 52), the
    /// same channel's other drives free.
    Channel,
}

/// An interface of a drive at the storage director it comes through: the
/// drive (its token), the interface, and the path the director keeps it
/// under.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct At {
    pub(crate) drive: u32,
    pub(crate) interface: Interface,
    pub(crate) path: Key,
}

impl At {
    /// The address: the drive and its interface.
    fn address(self) -> (u32, Interface) {
        (self.drive, self.interface)
    }
}

/// A storage director's contingent connection and the control-unit ends
/// it owes (D217). Its lock is a leaf, taken under a control unit's lock;
/// who learns of a control-unit end due is told after it is let go.
#[derive(Debug, Default)]
pub(crate) struct Connection {
    /// A connection is held or a control-unit end is due: the one test a
    /// START I/O, TEST I/O or the poll of a device's status makes on a
    /// storage director that has neither.
    active: AtomicBool,
    state: Mutex<State>,
}

/// The connection's state.
#[derive(Default)]
struct State {
    /// The address whose unit check the director holds, and how far.
    holder: Option<(At, Reach)>,
    /// The paths answered busy and status modifier, by path: the address
    /// that last got it, which the control-unit end is owed to (Q2 (a)).
    owed: BTreeMap<Key, (u32, Interface)>,
    /// The control-unit ends due, by drive and interface.
    due: BTreeSet<(u32, Interface)>,
    /// Who learns that a control-unit end is due to an interface of a
    /// drive reached through more than one ([`ferrite_ccw::Paths::on_due`]).
    told: BTreeMap<u32, Due>,
    /// Who learns it for the other drives: the CPC's I/O system.
    local: Option<Due>,
}

impl std::fmt::Debug for State {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("State")
            .field("holder", &self.holder)
            .field("owed", &self.owed)
            .field("due", &self.due)
            .finish_non_exhaustive()
    }
}

impl State {
    /// Whether the connection is busy to `at`.
    fn busy_to(&self, at: At) -> bool {
        match self.holder {
            Some((h, Reach::Director)) => h.address() != at.address(),
            Some((h, Reach::Channel)) => h.path != at.path,
            None => false,
        }
    }

    /// The connection ends: each control-unit end owed is due, and who
    /// serves its interface is to be told.
    fn end(&mut self) -> Vec<(Due, Interface)> {
        self.holder = None;
        let owed = std::mem::take(&mut self.owed);
        let mut tell = Vec::new();
        for (_, (drive, interface)) in owed {
            self.due.insert((drive, interface));
            if let Some(due) = self.told.get(&drive).or(self.local.as_ref()) {
                tell.push((due.clone(), interface));
            }
        }
        tell
    }
}

impl Connection {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// After a change: whether a connection is held or an end is due.
    fn settle(&self, s: &State) {
        self.active
            .store(s.holder.is_some() || !s.due.is_empty(), Ordering::Release);
    }

    /// A command, `command`, from `at`, `first` if its program's first:
    /// the status the storage director answers instead of starting it, if
    /// any. At a program's first command, busy and control-unit end when a
    /// control-unit end is due to `at`, which is cleared (status pending at
    /// the address, p. 13-29 case 4); busy and status modifier while the
    /// connection is busy to `at`, whose path is owed a control-unit end.
    /// The holder's command but No-op, its first or a chained one, ends the
    /// connection, and the command runs: "It lasts until a command other
    /// than Test I/O or No-Operation receives an initial status byte of
    /// zero" ([1661] p. 2-9).
    pub(crate) fn select(&self, at: At, command: u8, first: bool) -> Option<u8> {
        if !self.active.load(Ordering::Acquire) {
            return None;
        }
        let mut s = self.lock();
        if first && s.due.remove(&at.address()) {
            self.settle(&s);
            return Some(unit::BUSY | unit::CONTROL_UNIT_END);
        }
        if first && s.busy_to(at) {
            s.owed.insert(at.path, at.address());
            return Some(unit::BUSY | unit::STATUS_MODIFIER);
        }
        if s.holder.is_some_and(|(h, _)| h.address() == at.address()) && command != NO_OP {
            let tell = s.end();
            self.settle(&s);
            drop(s);
            for (due, interface) in tell {
                due(interface);
            }
        }
        None
    }

    /// TEST I/O, HALT I/O or HALT DEVICE at `at`: busy and status modifier
    /// while the connection is busy to it, its path then owed a
    /// control-unit end (p. 13-65 item 1: "the instructions ... TEST I/O,
    /// HALT I/O, or HALT DEVICE"); zero otherwise. The holder's own keeps
    /// the connection.
    pub(crate) fn test(&self, at: At) -> u8 {
        if !self.active.load(Ordering::Acquire) {
            return 0;
        }
        let mut s = self.lock();
        if !s.busy_to(at) {
            return 0;
        }
        s.owed.insert(at.path, at.address());
        unit::BUSY | unit::STATUS_MODIFIER
    }

    /// The channel accepted unit check from `at`: the director holds it,
    /// as far as `reach`.
    pub(crate) fn hold(&self, at: At, reach: Reach) {
        let mut s = self.lock();
        s.holder = Some((at, reach));
        self.settle(&s);
    }

    /// Takes the control-unit end due to `interface` of `drive`, if one is.
    pub(crate) fn take_end(&self, drive: u32, interface: Interface) -> bool {
        if !self.active.load(Ordering::Acquire) {
            return false;
        }
        let mut s = self.lock();
        let taken = s.due.remove(&(drive, interface));
        self.settle(&s);
        taken
    }

    /// A system reset of `interface` of `drive`: a connection it holds
    /// ends, the others owed their control-unit ends; what is owed or due
    /// to it ends ("Reservations, status, and device interrupts for the
    /// other channels ... are not affected", [1592] p. 74).
    pub(crate) fn reset(&self, drive: u32, interface: Interface) {
        if !self.active.load(Ordering::Acquire) {
            return;
        }
        let mut s = self.lock();
        let tell = if s
            .holder
            .is_some_and(|(h, _)| h.address() == (drive, interface))
        {
            s.end()
        } else {
            Vec::new()
        };
        s.owed.retain(|_, &mut owed| owed != (drive, interface));
        s.due.remove(&(drive, interface));
        self.settle(&s);
        drop(s);
        for (due, i) in tell {
            due(i);
        }
    }

    /// Who learns that a control-unit end is due to an interface of
    /// `drive`, one reached through more than one.
    pub(crate) fn tell(&self, drive: u32, due: Due) {
        self.lock().told.insert(drive, due);
    }

    /// Who learns that a control-unit end is due to an interface of a
    /// drive that told no one of its own: the CPC's I/O system.
    pub(crate) fn tell_local(&self, due: Due) {
        self.lock().local = Some(due);
    }
}

impl Director {
    /// Who learns that a control-unit end is due to an interface of this
    /// CPC on a drive of the storage director, unless the drive was told
    /// of its interfaces' server ([`ferrite_ccw::Paths::on_due`]): its I/O
    /// system, which then asks the drive's status (D217).
    pub fn on_due(&self, due: Due) {
        self.connection.tell_local(due);
    }
}

/// An interface of a drive at the storage director it comes through, for
/// the connection: what [`Dasd`] and [`crate::fba::FbaDrive`] ask of it.
#[derive(Clone, Copy)]
pub(crate) struct Place<'a> {
    connection: &'a Connection,
    at: At,
    reach: Reach,
}

impl<'a> Place<'a> {
    /// `interface` of the drive `drive` at `director`, under `path`, on a
    /// storage control whose connection reaches as far as `reach`.
    pub(crate) fn new(
        director: &'a Director,
        drive: u32,
        interface: Interface,
        path: Key,
        reach: Reach,
    ) -> Self {
        Self {
            connection: &director.connection,
            at: At {
                drive,
                interface,
                path,
            },
            reach,
        }
    }

    /// At a command, `command`, `first` if its program's first: what the
    /// storage director answers instead of starting it, if anything
    /// ([`Connection::select`]).
    pub(crate) fn select(self, command: u8, first: bool) -> Option<u8> {
        self.connection.select(self.at, command, first)
    }

    /// A command ended with `status`: a unit check, which the channel
    /// accepts, opens the connection.
    pub(crate) fn ended(self, status: u8) {
        if status & unit::UNIT_CHECK != 0 {
            self.connection.hold(self.at, self.reach);
        }
    }

    /// For TEST I/O, HALT I/O and HALT DEVICE: busy and status modifier
    /// while the connection is busy to it, zero otherwise.
    pub(crate) fn busy(self) -> u8 {
        self.connection.test(self.at)
    }

    /// The control-unit end due, taken; zero if none is.
    pub(crate) fn end(self) -> u8 {
        if self.connection.take_end(self.at.drive, self.at.interface) {
            unit::CONTROL_UNIT_END
        } else {
            0
        }
    }

    /// A system reset of the interface ([`Connection::reset`]).
    pub(crate) fn reset(self) {
        self.connection.reset(self.at.drive, self.at.interface);
    }
}

/// Each storage director a drive comes through, its own and its routes',
/// learns who serves the interfaces of `drive`.
pub(crate) fn tell_directors(own: &Director, routes: &[super::Route], drive: u32, due: &Due) {
    own.connection.tell(drive, due.clone());
    for route in routes {
        route.director.connection.tell(drive, due.clone());
    }
}

impl<F: Read + Write + Seek> Dasd<F> {
    /// How far the contingent connection of the drive's storage control
    /// reaches (Q1): the 3830's and the 3880's storage director, the
    /// 2314's two-channel switch; none on the 3990, and on the 2314
    /// without its switch ([3599] pp. 14, 22, 57: busy there only in
    /// diagnostics, a power switch, after a system reset and in the erase
    /// after a format write, Q5).
    fn connection_reach(&self) -> Option<Reach> {
        match self.geometry.control {
            StorageControl::S3830 | StorageControl::S3880 => Some(Reach::Director),
            StorageControl::S2314 if self.switch => Some(Reach::Channel),
            StorageControl::S2314 | StorageControl::S3990 => None,
        }
    }

    /// Whether a unit check holds the drive's storage control or switch
    /// (D217 Q1): its control unit is then busy to other addresses, which
    /// TEST I/O and HALT I/O are to ask ([`ferrite_ccw::ControlUnit::share`]).
    pub fn holds_its_control_unit(&self) -> bool {
        self.connection_reach().is_some()
    }

    /// `interface` at the storage director it comes through (D198 Q5), on
    /// a storage control with a contingent connection.
    pub(super) fn place(&self, interface: Interface) -> Option<Place<'_>> {
        let reach = self.connection_reach()?;
        let (director, path) = self.director_of(interface);
        Some(Place::new(director, self.token, interface, path, reach))
    }

    /// At a command from `interface`, `first` if its program's first: what
    /// the storage director answers instead of starting it, if anything.
    pub(super) fn selected(&self, interface: Interface, command: u8, first: bool) -> Option<u8> {
        self.place(interface)?.select(command, first)
    }

    /// A command of `interface` ended with `status`.
    pub(super) fn held(&self, interface: Interface, status: u8) {
        if let Some(place) = self.place(interface) {
            place.ended(status);
        }
    }

    /// Busy and status modifier to `interface`'s TEST I/O, or zero.
    pub(super) fn control_unit_busy(&self, interface: Interface) -> u8 {
        self.place(interface).map_or(0, Place::busy)
    }

    /// The control-unit end due to `interface`, taken, or zero.
    pub(super) fn control_unit_end(&self, interface: Interface) -> u8 {
        self.place(interface).map_or(0, Place::end)
    }

    /// A system reset of `interface`.
    pub(super) fn reset_connection(&self, interface: Interface) {
        if let Some(place) = self.place(interface) {
            place.reset();
        }
    }

    /// The storage directors the drive comes through learn who serves its
    /// interfaces.
    pub(super) fn tell_directors(&self, due: &Due) {
        if self.connection_reach().is_some() {
            tell_directors(&self.director, &self.routes, self.token, due);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use ferrite_ccw::{LOCAL, PATHS};

    use super::super::paths::Channel;
    use super::*;

    const B_SM: u8 = unit::BUSY | unit::STATUS_MODIFIER;

    fn at(drive: u32, interface: Interface, channel: u8) -> At {
        At {
            drive,
            interface,
            path: Key::Channel(Channel {
                set: 0,
                number: channel,
            }),
        }
    }

    /// The 3830's and 3880's reach: busy to every other address, the
    /// drive's own on another interface too; the holder's No-op keeps it,
    /// its Sense ends it; one control-unit end owed to each path, at the
    /// address that got busy last, told once the connection ends.
    #[test]
    fn a_director_held_by_a_unit_check() {
        let told = Arc::new(Mutex::new(Vec::new()));
        let c = Connection::default();
        let to = Arc::clone(&told);
        c.tell_local(Arc::new(move |i| to.lock().unwrap().push(i)));
        let (a, b, a5, b5) = (
            at(1, LOCAL, 1),
            at(2, LOCAL, 1),
            at(1, PATHS, 5),
            at(2, PATHS, 5),
        );
        assert_eq!(c.select(b, 0x07, true), None);
        c.hold(a, Reach::Director);
        assert_eq!(c.select(b, 0x07, true), Some(B_SM));
        assert_eq!(c.test(b), B_SM);
        assert_eq!(c.select(a5, 0x07, true), Some(B_SM));
        assert_eq!(c.select(b5, 0x07, true), Some(B_SM));
        assert_eq!(c.test(a), 0);
        assert_eq!(c.select(a, NO_OP, true), None);
        assert_eq!(c.select(b, 0x07, true), Some(B_SM), "the No-op keeps it");
        assert!(!c.take_end(2, LOCAL));
        assert_eq!(c.select(a, 0x04, true), None);
        assert_eq!(*told.lock().unwrap(), [LOCAL, PATHS]);
        // Channel 5's end is owed to the address that got busy last.
        assert!(!c.take_end(1, PATHS));
        assert!(c.take_end(2, PATHS) && !c.take_end(2, PATHS));
        // Channel 1's at SIO: busy and control-unit end, cleared.
        assert_eq!(
            c.select(b, 0x07, true),
            Some(unit::BUSY | unit::CONTROL_UNIT_END)
        );
        assert_eq!(c.select(b, 0x07, true), None);
        assert!(!c.active.load(Ordering::Acquire));
    }

    /// Chained commands: the holder's but No-op ends the connection as its
    /// first does; another address's is neither answered busy nor takes
    /// the control-unit end due to it, both being for initial selection.
    #[test]
    fn chained_commands() {
        let c = Connection::default();
        let (a, b, b5) = (at(1, LOCAL, 1), at(2, LOCAL, 1), at(2, PATHS, 5));
        c.hold(a, Reach::Director);
        assert_eq!(c.select(b, 0x07, false), None);
        assert_eq!(c.select(b5, 0x07, true), Some(B_SM));
        assert_eq!(c.select(a, NO_OP, false), None);
        assert_eq!(c.select(b, 0x07, true), Some(B_SM), "the No-op keeps it");
        assert_eq!(c.select(a, 0x07, false), None);
        assert_eq!(c.select(b, 0x07, false), None);
        assert!(c.take_end(2, LOCAL));
        assert_eq!(
            c.select(b5, 0x07, true),
            Some(unit::BUSY | unit::CONTROL_UNIT_END)
        );
        assert!(!c.active.load(Ordering::Acquire));
    }

    /// The 2314's two-channel switch: busy to the other channel only.
    #[test]
    fn a_switch_held_to_its_channel() {
        let c = Connection::default();
        c.hold(at(1, LOCAL, 1), Reach::Channel);
        assert_eq!(c.select(at(2, LOCAL, 1), 0x07, true), None);
        assert_eq!(c.select(at(2, PATHS, 2), 0x07, true), Some(B_SM));
        assert_eq!(c.select(at(1, PATHS, 2), 0x07, true), Some(B_SM));
        assert_eq!(c.select(at(1, LOCAL, 1), 0x04, true), None);
        assert!(c.take_end(1, PATHS));
        assert!(!c.take_end(2, PATHS));
    }

    /// A system reset of the holder's interface ends the connection, the
    /// others owed their control-unit ends; one of another interface ends
    /// what is owed to it, and leaves the connection.
    #[test]
    fn resets_and_the_connection() {
        let c = Connection::default();
        let (a, b, b5) = (at(1, LOCAL, 1), at(2, LOCAL, 1), at(2, PATHS, 5));
        c.hold(a, Reach::Director);
        assert_eq!(c.select(b, 0x07, true), Some(B_SM));
        assert_eq!(c.select(b5, 0x07, true), Some(B_SM));
        c.reset(2, LOCAL);
        assert_eq!(c.select(b, 0x07, true), Some(B_SM), "still held");
        c.reset(2, LOCAL);
        c.reset(1, LOCAL);
        assert!(!c.take_end(2, LOCAL));
        assert!(c.take_end(2, PATHS));
        assert_eq!(c.select(b, 0x07, true), None);
    }
}
