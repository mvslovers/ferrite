//! Path groups (D212): Set Path Group ID (X'AF'), Sense Path Group ID
//! (X'34') and Suspend Multipath Reconnection (X'5B') on the drives with
//! dynamic path selection: every 3380 on a 3880, whose Sense ID
//! announces it in byte 6 ([3880] Fig. 4-3, notes 4 and 5), and every
//! 3380 and 3390 on a 3990 ([3990] 4.12.5 to 4.12.7).
//!
//! The storage control keeps a path group ID for each of its channels,
//! shared by its drives ([`PathGroupIds`]; [3880] p. 4-21: "The path group
//! ID for a given channel is common for all the devices attached to the
//! storage director through the same channel"). A drive on more than one
//! control unit reaches each through its own interfaces, and looks an
//! interface's ID up at the storage director it comes through, by its
//! channel ([`Route`], D198 Q5). Each drive keeps its own
//! groups: the interfaces that established a group on it, a group being
//! those with the same ID ("Devices are grouped on an individual basis").
//! A drive's reservation belongs to the group of the interface that
//! reserved it ([3880] pp. 4-22, 4-65, 4-68; [0274] 2.12.1 to 2.12.3), and
//! a system reset of an interface takes it out of every group, the
//! reservation staying with the other members ([3990] 2.7.1).
//!
//! In S/370 every program completes on the path that started it ([3990]
//! 1.4.6.1, 1.4.6.7): the multipath mode bit is kept and shown, and
//! Suspend Multipath Reconnection has nothing to suspend (D212 Q6, Q7;
//! N116).
//!
//! A drive's groups span the control units it is on: "The same path group
//! ID is assigned to all of the paths a system has to a device" ([1664] p.
//! 32), whose paths are on two storage directors ([1661] A-6), and "By
//! comparing the path group IDs, the subsystem can determine which I/O
//! interfaces are grouped to each SCP" ([3990] 1.4.6.5). Our reading, as no
//! page says in so many words that one group spans both (D198 Q5, N119).

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex, PoisonError};

use ferrite_ccw::PATHS;

use super::subsystem::Left;
use super::*;

/// Set Path Group ID's command code ([3880] p. 4-20; [3990] 4.12.5).
pub(super) const SET_PATH_GROUP_ID: u8 = 0xAF;
/// Sense Path Group ID's command code ([3880] p. 4-60; [3990] 4.12.6).
pub(super) const SENSE_PATH_GROUP_ID: u8 = 0x34;
/// Suspend Multipath Reconnection's command code ([3880] p. 4-19; [3990]
/// 4.12.7).
pub(super) const SUSPEND_MULTIPATH_RECONNECTION: u8 = 0x5B;

/// A channel of the CPC: its channel set and its number, under which a
/// storage director keeps the path group ID and the inhibits of a path
/// (D198 Q5).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Channel {
    /// The channel set.
    pub set: u16,
    /// The channel's number in its set.
    pub number: u8,
}

/// How one of the CPC's own interfaces reaches the drive (D198 Q5): the
/// storage director it comes through, which keeps its path group ID and
/// the inhibits of Diagnostic Control by its channel.
#[derive(Clone, Debug)]
pub struct Route {
    /// The interface's channel.
    pub channel: Channel,
    /// The storage director's path group IDs (D212 Q2).
    pub ids: Arc<PathGroupIds>,
    /// The storage director's inhibit-write state (D194 Q4).
    pub director: Arc<Director>,
}

/// What a storage director keeps a path's state under: the channel of a
/// routed interface ([`Route`]); another CPC's connection to one drive,
/// as each drive numbers its served clients from one, so that one
/// drive's client 1 is not another's (D198, N119); else the drive's
/// interface, on a drive told no routes, which is its control unit's one
/// drive or shares its paths with every other.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Key {
    Channel(Channel),
    /// The drive's token and the client's interface.
    Client(u32, Interface),
    Interface(Interface),
}

/// An interface's path group ID: the eleven bytes that identify its
/// system control program, and the path mode of Set Path Group ID's byte 0
/// bit 0 ([3880] p. 4-21).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct PathGroupId {
    id: [u8; 11],
    multipath: bool,
}

/// The path group IDs a storage control keeps for its interfaces (D212
/// Q2): those of its own CPC's channel paths, the drive's own channel
/// ([`LOCAL`]) and its further ones (from [`PATHS`] up, D211), by channel
/// (`Key`, D198 Q5), shared by the drives of its control unit. Another CPC's connection to a served
/// drive is an interface of that drive alone, whose ID the drive keeps
/// (N114). A new power-on reset makes the storage control anew, with no
/// IDs ([3990] 2.7.1: zero is "the default value of the path group ID for
/// a 3990 that has just powered on").
///
/// Its lock is a leaf: it is taken under the control unit's lock and takes
/// no other.
#[derive(Debug, Default)]
pub struct PathGroupIds(Mutex<BTreeMap<Key, PathGroupId>>);

impl PathGroupIds {
    /// A storage control without path group IDs.
    pub fn new() -> Arc<Self> {
        Arc::default()
    }

    fn ids(&self) -> std::sync::MutexGuard<'_, BTreeMap<Key, PathGroupId>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// A drive's path groups (D212 Q3) and its served clients' path group IDs
/// (N114).
#[derive(Debug, Default)]
pub(super) struct Groups {
    /// The interfaces that established a group on this drive, with their
    /// IDs: those with the same ID are one group.
    members: BTreeMap<Interface, [u8; 11]>,
    /// The path group IDs of the other CPCs' connections to this drive.
    clients: BTreeMap<Interface, PathGroupId>,
}

/// Whether `interface` is another CPC's connection to a served drive
/// (D135): its interfaces are below [`PATHS`], above [`LOCAL`].
fn is_client(interface: Interface) -> bool {
    interface != LOCAL && interface < PATHS
}

/// The storage director `interface` of the drive `token` comes through,
/// and the key of its path there (D198 Q5): its route's, by channel; else
/// the drive's `own`, by the client or the interface.
pub(crate) fn director_at<'a>(
    route: Option<&'a Route>,
    own: &'a Director,
    token: u32,
    interface: Interface,
) -> (&'a Director, Key) {
    match route {
        Some(route) => (&route.director, Key::Channel(route.channel)),
        None if is_client(interface) => (own, Key::Client(token, interface)),
        None => (own, Key::Interface(interface)),
    }
}

impl<F: Read + Write + Seek> Dasd<F> {
    /// The drive on a storage control whose path group IDs are `ids`,
    /// shared with the other drives of its control unit (D212 Q2). Without,
    /// the drive's storage control is its own.
    pub fn with_path_group_ids(mut self, ids: Arc<PathGroupIds>) -> Self {
        self.path_ids = ids;
        self
    }

    /// How each of the CPC's own interfaces reaches the drive, its own
    /// channel path first, then its further ones in order (D198 Q5): the
    /// storage director and the channel. Every drive of a control unit is
    /// given its routes, so that its storage director keeps each path's
    /// state under one channel whatever the drive's interfaces. Without, or
    /// for an interface beyond them, the drive's own storage director
    /// ([`Self::with_path_group_ids`], [`Self::with_director`]) keeps it
    /// under the interface, as for another CPC's connection.
    pub fn with_routes(mut self, routes: Vec<Route>) -> Self {
        self.routes = routes;
        self
    }

    /// The route of `interface`, one of the CPC's own the drive was told.
    /// A drive told routes is told one for each of its CPC's interfaces,
    /// so that its director keeps no channel under two keys.
    fn route(&self, interface: Interface) -> Option<&Route> {
        let route = usage::own_slot(interface).and_then(|slot| self.routes.get(slot));
        debug_assert!(
            route.is_some() || self.routes.is_empty() || is_client(interface),
            "interface {interface:#06X} beyond the drive's {} routes",
            self.routes.len()
        );
        route
    }

    /// The path group IDs of the storage director `interface` comes
    /// through, and the key its ID is kept under there (D198 Q5).
    fn ids_of(&self, interface: Interface) -> (&PathGroupIds, Key) {
        match self.route(interface) {
            Some(route) => (&route.ids, Key::Channel(route.channel)),
            None => (&self.path_ids, Key::Interface(interface)),
        }
    }

    /// The inhibit-write state of the storage director `interface` comes
    /// through, and the key of its path there (D198 Q5).
    pub(super) fn director_of(&self, interface: Interface) -> (&Director, Key) {
        director_at(self.route(interface), &self.director, self.token, interface)
    }

    /// Whether the drive has dynamic path selection (D212 Q1): a 3380 on
    /// the 3880 whose Sense ID byte 6 says so ([3880] Fig. 4-3 note 4:
    /// "If dynamic path selection function is installed, byte 6 = '02'"),
    /// every drive on the 3990.
    pub(super) fn dynamic_path_selection(&self) -> bool {
        match self.geometry.control {
            StorageControl::S3880 => {
                self.geometry.image_type == 0x80
                    && self.geometry.sense_id.is_some_and(|id| id[6] & 0x02 != 0)
            }
            StorageControl::S3990 => true,
            _ => false,
        }
    }

    /// Whether `command` is one of the path commands of a drive with
    /// dynamic path selection.
    pub(super) fn is_path_command(&self, command: u8) -> bool {
        matches!(
            command,
            SET_PATH_GROUP_ID | SENSE_PATH_GROUP_ID | SUSPEND_MULTIPATH_RECONNECTION
        ) && self.dynamic_path_selection()
    }

    /// The path group ID of `interface`, if it has one.
    fn path_group_id(&self, interface: Interface) -> Option<PathGroupId> {
        if is_client(interface) {
            return self.groups.clients.get(&interface).copied();
        }
        let (ids, key) = self.ids_of(interface);
        ids.ids().get(&key).copied()
    }

    /// Whether `interface` has established a group on this drive ([3990]
    /// 4.13.2.9: "an interface for which a path group has not been
    /// established"; D214 Q2). An ID alone, as Disband and Resign leave
    /// it, is no group.
    pub(super) fn grouped(&self, interface: Interface) -> bool {
        self.groups.members.contains_key(&interface)
    }

    /// The path group ID of the channel path or path group the drive is
    /// reserved to, zeros if it has none: Reset Allegiance's bytes 5-15
    /// when the drive is reserved to another ([3990] 4.12.4, Table 46; D214
    /// Q1). A group's members share one ID; an interface in no group that
    /// has an ID gives it as well.
    pub(super) fn reserved_path_group_id(&self) -> [u8; 11] {
        self.holders
            .reserved
            .iter()
            .find_map(|&interface| self.path_group_id(interface))
            .map_or([0; 11], |id| id.id)
    }

    fn set_path_group_id_of(&mut self, interface: Interface, id: PathGroupId) {
        if is_client(interface) {
            self.groups.clients.insert(interface, id);
        } else {
            let (ids, key) = self.ids_of(interface);
            ids.ids().insert(key, id);
        }
    }

    /// The interfaces a reservation by `interface` goes to: its group on
    /// this drive, or itself alone when it is in none ([0274] 2.12.1: "If
    /// the command is received over a channel path for which the device is
    /// not grouped, the addressed device will be reserved to that channel
    /// path").
    pub(super) fn group_of(&self, interface: Interface) -> BTreeSet<Interface> {
        match self.groups.members.get(&interface) {
            Some(id) => self
                .groups
                .members
                .iter()
                .filter(|&(_, other)| other == id)
                .map(|(&i, _)| i)
                .collect(),
            None => BTreeSet::from([interface]),
        }
    }

    /// A system reset of `interface` (D212 Q5): its path group ID is zero,
    /// at the storage director it comes through only (D198 Q5), and it is
    /// in no group of the drive; a reservation of its group stays with the
    /// other members, which the caller sees to ([3990] 2.7.1).
    pub(super) fn reset_path_group(&mut self, interface: Interface) {
        self.groups.members.remove(&interface);
        if is_client(interface) {
            self.groups.clients.remove(&interface);
        } else {
            let (ids, key) = self.ids_of(interface);
            ids.ids().remove(&key);
        }
    }

    /// Whether a path command may come after `previous` in the chain
    /// (D212 Q6): Set and Sense Path Group ID only as the first command or
    /// right after a Suspend Multipath Reconnection that was the first
    /// ([3880] pp. 4-20, 4-60: "must be the only command in the chain";
    /// [3990] 4.12.5, 4.12.6; [0274] 2.12.5).
    pub(super) fn path_sequence(&self, previous: u8) -> bool {
        previous == 0 || (previous == SUSPEND_MULTIPATH_RECONNECTION && self.suspended)
    }

    /// The path commands for `interface`, which holds the drive or runs
    /// one beside another interface's hold ([`Self::path_beside`]).
    pub(super) fn path_command(
        &mut self,
        interface: Interface,
        command: u8,
        previous: u8,
        data: &mut dyn DataTransfer,
    ) -> u8 {
        match command {
            SET_PATH_GROUP_ID => self.set_path_group(interface, data),
            SENSE_PATH_GROUP_ID => self.sense_path_group(interface, data),
            // No reconnection on another path in S/370: "If the command is
            // sent to a channel path in single-path mode, or in multipath
            // mode with the device not grouped, the command has no effect
            // (implied single path)" ([3990] 4.12.7); it affects "neither
            // the state of device reservations nor the state of the path
            // groups". It transfers no data, so the channel takes it as an
            // immediate command, and a count without SLI is no incorrect
            // length (GA22-7000-10 p. 13-41; N116).
            _ => {
                self.suspended = previous == 0;
                END
            }
        }
    }

    /// Set Path Group ID: the 12 bytes, checked in this order (model
    /// choice, N116): the count (message 3); byte 0's function, bits 1-2
    /// '11' or bits 3-7 not zero (message 4); an ID of zeros (message 4);
    /// another ID or mode than the interface's (message 4) ([3990] 4.12.5;
    /// [0274] 2.12.5). Then the interface has the ID, and the function is
    /// done on this drive's groups ([3880] pp. 4-21, 4-22).
    fn set_path_group(&mut self, interface: Interface, data: &mut dyn DataTransfer) -> u8 {
        let mut b = [0u8; 12];
        if data.fetch(&mut b) < 12 {
            return self.reject_after(message::COUNT_TOO_SHORT);
        }
        let function = (b[0] >> 5) & 3;
        if function == 3 || b[0] & 0x1F != 0 || b[1..] == [0; 11] {
            return self.reject_after(message::INVALID_ARGUMENT);
        }
        let mut id = [0u8; 11];
        id.copy_from_slice(&b[1..]);
        let id = PathGroupId {
            id,
            multipath: b[0] & 0x80 != 0,
        };
        match self.path_group_id(interface) {
            Some(set) if set != id => return self.reject_after(message::INVALID_ARGUMENT),
            Some(_) => {}
            None => self.set_path_group_id_of(interface, id),
        }
        match function {
            0 => self.establish(interface, id.id),
            1 => self.disband(interface),
            _ => self.resign(interface),
        }
        END
    }

    /// Establish Group: the interface is in the drive's group of its ID,
    /// one of one if no other has it ([3990] 1.4.6.1). A reservation of
    /// that group takes it in ([3880] p. 4-22: "If the addressed device is
    /// reserved to a path group which is expanded, the device is reserved
    /// to the expanded group").
    fn establish(&mut self, interface: Interface, id: [u8; 11]) {
        let reserved_to_group = self
            .holders
            .reserved
            .iter()
            .any(|r| *r != interface && self.groups.members.get(r) == Some(&id));
        self.groups.members.insert(interface, id);
        if reserved_to_group {
            self.holders.reserved.insert(interface);
        }
    }

    /// Disband Group: every member of the interface's group stands alone;
    /// a reservation of the group stays with the interface ([3880] p.
    /// 4-22). Another group of the drive is not affected (p. 4-21).
    fn disband(&mut self, interface: Interface) {
        if !self.groups.members.contains_key(&interface) {
            return;
        }
        let group = self.group_of(interface);
        self.groups.members.retain(|i, _| !group.contains(i));
        if self.holders.reserved.iter().any(|r| group.contains(r)) {
            self.holders.reserved = BTreeSet::from([interface]);
        }
    }

    /// Resign from Group: the interface stands alone; a reservation of its
    /// group stays with the other members ([3880] p. 4-22). Model choice
    /// (N116): with no other member it stays with the interface.
    fn resign(&mut self, interface: Interface) {
        if self.groups.members.remove(&interface).is_some() && self.holders.reserved.len() > 1 {
            self.holders.reserved.remove(&interface);
        }
    }

    /// Sense Path Group ID: the path state byte and the interface's ID
    /// ([3880] p. 4-61; [3990] 4.12.6, Table 48).
    fn sense_path_group(&mut self, interface: Interface, data: &mut dyn DataTransfer) -> u8 {
        let id = self.path_group_id(interface);
        let grouped = self.groups.members.contains_key(&interface);
        let mut b = [0u8; 12];
        b[0] = match (id, grouped) {
            (None, _) => 0x00,
            (Some(_), false) => 0x80,
            (Some(_), true) => 0xC0,
        };
        b[0] |= if self.holders.reserved.contains(&interface) {
            0x30
        } else if !self.holders.reserved.is_empty() {
            0x20
        } else if self.geometry.control == StorageControl::S3990
            && grouped
            && self.allegiance_in_group(interface)
        {
            // "Not reserved but a contingent or implicit allegiance to
            // another member of the channel group" (Table 48); the 3880
            // has no '01' (p. 4-61).
            0x10
        } else {
            0x00
        };
        if let Some(id) = id {
            if id.multipath {
                b[0] |= 0x08;
            }
            b[1..].copy_from_slice(&id.id);
        }
        data.store(&b);
        END
    }

    /// Whether another member of `interface`'s group holds the drive's
    /// implicit or contingent allegiance.
    fn allegiance_in_group(&self, interface: Interface) -> bool {
        let group = self.group_of(interface);
        [self.holders.allegiance, self.holders.contingent]
            .into_iter()
            .flatten()
            .any(|holder| holder != interface && group.contains(&holder))
    }

    /// Set or Sense Path Group ID from `interface` while another interface
    /// holds the drive: "executed without testing the status of the
    /// addressed device" ([3880] pp. 4-20, 4-60, 2-8; [0274] Tables 3 and
    /// 4), so beside the other's program, reservation, pending sense or
    /// commit, and without taking the drive (D212 Q6). Its program has
    /// nothing else to run: a command chained to it is rejected
    /// ([`Self::path_chained`]), and its end commits nothing. The sense of
    /// its unit check is the interface's, for its next Sense, as a Reset
    /// Allegiance leaves it (N69); the drive's own sense stays the
    /// holder's.
    pub(super) fn path_beside(
        &mut self,
        interface: Interface,
        command: u8,
        data: &mut dyn DataTransfer,
    ) -> u8 {
        self.beside.insert(interface);
        // A program another interface's Reset Allegiance ended: its next
        // command ends with unit check, as on the drive ([`Self::left_for`]);
        // the sense it left is reset by the command. Chain UR-ed stays
        // owed: the path commands are accepted (D215 Q2).
        match self.reset_left.get(&interface) {
            Some(Left::Program) => {
                self.reset_left
                    .insert(interface, Left::Sense(subsystem::reset_by_another()));
                return unit::UNIT_CHECK;
            }
            Some(Left::Sense(_)) => {
                self.reset_left.remove(&interface);
            }
            Some(Left::ChainUrEd) | None => {}
        }
        let sense = std::mem::take(&mut self.sense);
        let status = self.path_command(interface, command, 0, data);
        if status & unit::UNIT_CHECK != 0 {
            self.reset_left.insert(interface, Left::Sense(self.sense));
        }
        self.sense = sense;
        status
    }

    /// A command chained to a Set or Sense Path Group ID that ran beside
    /// another interface's hold: command reject, format 0, message 2
    /// ([3990] 4.12.5: "If any command follows this command in the chain,
    /// it is rejected with unit check status"), its sense for the
    /// interface's next Sense.
    pub(super) fn path_chained(&mut self, interface: Interface) -> u8 {
        let mut sense = [0u8; 32];
        sense[0] = COMMAND_REJECT;
        sense[7] = message::INVALID_SEQUENCE;
        self.reset_left.insert(interface, Left::Sense(sense));
        unit::UNIT_CHECK
    }
}
