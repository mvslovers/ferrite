//! The 3990's subsystem commands for the 3380 and the 3390 behind it
//! ([3990] 4.10.2, 4.11.5, 4.12.4, 4.13.2 to 4.13.5): Sense ID with its
//! twelve bytes, Read Configuration Data, Reset Allegiance and Sense
//! Subsystem Status (D144 step 2), Perform Subsystem Function, Read
//! Subsystem Data and Read Message ID (D145). The 3990 is a model 2 on a
//! synchronous channel: no cache, no nonvolatile storage, one channel
//! interface and storage cluster 0; its path groups are D212's
//! ([`super::paths`]). The identifying values
//! are model choices (N67, N91, N93); Reset Allegiance on a drive served
//! to other CPCs follows D135 (N69).

use super::*;

/// Read Configuration Data's command code.
pub(super) const READ_CONFIGURATION_DATA: u8 = 0xFA;
/// Sense Subsystem Status's command code.
pub(super) const SENSE_SUBSYSTEM_STATUS: u8 = 0x54;
/// Reset Allegiance's command code.
pub(super) const RESET_ALLEGIANCE: u8 = 0x44;
/// Perform Subsystem Function's command code.
pub(super) const PERFORM_SUBSYSTEM_FUNCTION: u8 = 0x27;
/// Read Subsystem Data's command code.
pub(super) const READ_SUBSYSTEM_DATA: u8 = 0x3E;
/// Read Message ID's command code.
pub(super) const READ_MESSAGE_ID: u8 = 0x4E;
/// Read Device Characteristics' command code.
const READ_DEVICE_CHARACTERISTICS: u8 = 0x64;

/// Format 0 message F, status not as required, with a reason code in
/// sense byte 8 ([3990] 5.3.1.2).
const STATUS_NOT_AS_REQUIRED: u8 = 0x0F;
/// Message F's reason codes ([3990] 5.3.1.2): Set Special Intercept
/// Condition on an interface without a path group; a command chained from
/// an unsuccessful Reset Allegiance; an interface identifier that is not
/// a channel interface of this subsystem.
const NO_PATH_GROUP: u8 = 0x29;
const RESET_ALLEGIANCE_UNSUCCESSFUL: u8 = 0x2F;
const NOT_AN_INTERFACE: u8 = 0x34;

/// Perform Subsystem Function's orders on a model 2 ([3990] 4.13.2, Table
/// 50): the others need cache or are reserved.
const PREPARE_FOR_READ_SUBSYSTEM_DATA: u8 = 0x18;
const SET_SPECIAL_INTERCEPT_CONDITION: u8 = 0x1B;
const SET_INTERFACE_IDENTIFIER: u8 = 0xB0;

/// Storage path status ([3990] 4.13.4.1, Table 68; N91): four storage
/// paths, two in each storage cluster, each with the device attached and
/// the parallel interfaces A to D of its cluster configured and enabled,
/// none fenced; every Ferrite interface comes in on storage path 0 as
/// channel A.
const STORAGE_PATH_STATUS: [u8; 16] = [
    0xC8, 0xF0, 0xF0, 0x00, 0xC0, 0xF0, 0xF0, 0x00, 0xC0, 0xF0, 0xF0, 0x00, 0xC0, 0xF0, 0xF0, 0x00,
];

/// The node qualifier's interface ranges ([3990] 4.13.4.7, Table 72; N93):
/// one system adapter card in each storage cluster, its parallel
/// interfaces A to D; entry type '10' (first or last of a range), parallel
/// I/O, LED.
const INTERFACE_RANGES: [u8; 16] = [
    0x81, 0x01, 0x00, 0x00, 0x81, 0x01, 0x00, 0x03, 0x81, 0x01, 0x00, 0x10, 0x81, 0x01, 0x00, 0x13,
];

/// Sense ID's bytes 8-11 on a 3990 without ESCON channels: the command
/// interface word of Read Configuration Data, X'40FA0100' ([3990] 4.10.2,
/// Table 34).
const CIW: [u8; 4] = [0x40, READ_CONFIGURATION_DATA, 0x01, 0x00];

/// What a Reset Allegiance left for an interface ([3990] 4.12.4; N69).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Left {
    /// Another interface's Reset Allegiance ended its program in progress:
    /// its next command ends with unit check, equipment check, format 3,
    /// message F.
    Program,
    /// Sense pending for it: its next Sense reads it, any other command
    /// resets it, as a contingent allegiance's.
    Sense([u8; 32]),
    /// Chain UR-ed ([3990] 2.3.5, 4.12.3; D215 Q2): another interface's
    /// Unconditional Reserve ended its program, or reset its reservation
    /// or its contingent allegiance. Its next command ends with unit check
    /// alone, equipment check, format 3, message F, a Sense too; Set and
    /// Sense Path Group ID run and keep it; Unconditional Reserve, Device
    /// Reserve and Device Release run and transfer that sense (Table 8).
    /// A path group owes it once.
    ChainUrEd,
}

/// The sense of an allegiance another interface's Reset Allegiance reset:
/// equipment check, format 3, message F ([3990] 4.12.4).
pub(super) fn reset_by_another() -> [u8; 32] {
    let mut sense = [0; 32];
    sense[0] = EQUIPMENT_CHECK;
    sense[7] = 0x30 | STATUS_NOT_AS_REQUIRED;
    sense
}

/// A character in EBCDIC: digits, capital letters A to I and S to Z as
/// far as the identifiers need them, and the blank.
fn ebcdic(c: u8) -> u8 {
    match c {
        b'0'..=b'9' => 0xF0 + (c - b'0'),
        b'A'..=b'I' => 0xC1 + (c - b'A'),
        b'J'..=b'R' => 0xD1 + (c - b'J'),
        b'S'..=b'Z' => 0xE2 + (c - b'S'),
        _ => 0x40,
    }
}

/// `text` in EBCDIC into `field`.
fn put(field: &mut [u8], text: &str) {
    for (b, c) in field.iter_mut().zip(text.bytes()) {
        *b = ebcdic(c);
    }
}

impl<F: Read + Write + Seek + Send + 'static> Dasd<F> {
    /// The 3990's own drive address: the unit address's device part, as
    /// sense byte 4 has it (one of eight drives).
    fn logical_address(&self) -> u8 {
        self.drive
    }

    /// The storage control's sequence number: twelve hexadecimal digits
    /// of the subsystem identifier (N67).
    fn control_sequence(&self) -> String {
        format!("{:012X}", self.ssid)
    }

    /// Sense ID on the 3990: twelve bytes, the CIW of Read Configuration
    /// Data in bytes 8-11 ([3990] 4.10.2, Table 34; N40 retired).
    pub(super) fn sense_id_3990(&self, id: [u8; 7]) -> [u8; 12] {
        let mut b = [0; 12];
        b[..7].copy_from_slice(&id);
        b[8..].copy_from_slice(&CIW);
        b
    }

    /// Read Configuration Data's 256 bytes ([3990] 4.11.5, Tables 40 to
    /// 45): the node element descriptors of the head-disk assembly, the
    /// string, the storage director and the subsystem, then the node
    /// element qualifier. Types and models are the hexadecimal digits of
    /// Read Device Characteristics' values ([3990] Appendix A); the
    /// identifying values are N67's.
    pub(super) fn configuration(&self) -> [u8; 256] {
        let mut b = [0u8; 256];
        let id = self.geometry.sense_id.unwrap_or_default();
        let device = format!("{:02X}{:02X}", id[4], id[5]);
        let model = format!("{:03X}", id[6]);
        let control = "3990";
        let sequence = self.control_sequence();
        let is_3380 = self.geometry.image_type == 0x80;
        // NED 1, the head-disk assembly (Table 40). The 3380's carries the
        // storage control's serial number (bit 4); the 3390's its own.
        b[0] = if is_3380 { 0xCC } else { 0xC4 };
        b[1] = 0x01;
        b[2] = 0x01;
        put(&mut b[4..10], &format!("00{device}"));
        put(&mut b[10..13], &model);
        put(&mut b[13..16], "IBM");
        put(&mut b[16..18], "00");
        let hda = if is_3380 {
            sequence.clone()
        } else {
            format!("{:012X}", self.number)
        };
        put(&mut b[18..30], &hda);
        b[31] = self.logical_address();
        // NED 2, the string (Table 41): serial number valid on the 3390,
        // the storage control's on the 3380.
        b[32] = if is_3380 { 0xCC } else { 0xD4 };
        put(&mut b[36..42], &format!("00{device}"));
        put(&mut b[42..45], &model);
        put(&mut b[45..48], "IBM");
        put(&mut b[48..50], "00");
        put(&mut b[50..62], &sequence);
        // NED 3, the storage director (Table 42).
        b[64] = 0xD4;
        b[65] = 0x02;
        put(&mut b[68..74], &format!("00{control}"));
        put(&mut b[74..77], &format!("{:03X}", self.geometry_model()));
        put(&mut b[77..80], "IBM");
        put(&mut b[80..82], "00");
        put(&mut b[82..94], &sequence);
        // NED 4, the subsystem (Table 43).
        b[96] = 0xF0;
        b[98..100].copy_from_slice(&[0x00, 0x01]);
        put(&mut b[100..106], &format!("00{control}"));
        put(&mut b[106..109], "   ");
        put(&mut b[109..112], "IBM");
        put(&mut b[112..114], "00");
        put(&mut b[114..126], &sequence);
        // The node element qualifier (Table 45): interface A of storage
        // cluster 0, both storage paths of the cluster, a parallel channel.
        b[224] = 0x80;
        b[232..234].copy_from_slice(&self.ssid.to_be_bytes());
        b[234] = 0xC0;
        b[235] = self.unit;
        b[236] = self.logical_address();
        b[237] = self.logical_address();
        b[241] = 0x80;
        b[242] = 0x80;
        b[243] = self.logical_address();
        b
    }

    /// The storage control's model byte, Sense ID byte 3.
    fn geometry_model(&self) -> u8 {
        self.geometry.sense_id.map_or(0, |id| id[3])
    }

    /// Sense Subsystem Status's 40 bytes ([3990] 4.13.3, Table 62): on a
    /// model 2 every field of the cache and the nonvolatile storage is
    /// zero, and so is byte 2 (the devices with statistics); byte 1 the
    /// unit address, bytes 38-39 the subsystem identifier. Only first in
    /// the chain, or chained from Read Device Characteristics or Read
    /// Configuration Data.
    pub(super) fn subsystem_status(&mut self, previous: u8, data: &mut dyn DataTransfer) -> u8 {
        if !matches!(
            previous,
            0 | READ_DEVICE_CHARACTERISTICS | READ_CONFIGURATION_DATA
        ) {
            return self.reject(message::INVALID_SEQUENCE);
        }
        let mut b = [0u8; 40];
        b[1] = self.unit;
        b[38..40].copy_from_slice(&self.ssid.to_be_bytes());
        data.store(&b);
        END
    }

    /// Reset Allegiance ([3990] 4.12.4, Table 46): the first command of
    /// the chain, or chained directly from a Suspend Multipath
    /// Reconnection that was (D214 Q3). Byte 0: the device selected (bit
    /// 0), its reservation (bits 2-3: '10' to this interface, '01' to
    /// another), the allegiance it reset (bits 4-5: '01' implicit, '10'
    /// contingent); byte 1 bit 2, path group identifiers supported; bytes
    /// 5-15, reserved to another, its path group ID (D214 Q1). The reset
    /// allegiance's bits are `reset_bits`, or on a drive no other CPC
    /// reaches the contingent allegiance of the sense its own channel has
    /// not read (`pending`).
    pub(super) fn reset_allegiance(
        &mut self,
        previous: u8,
        pending: bool,
        data: &mut dyn DataTransfer,
    ) -> u8 {
        if !self.path_sequence(previous) {
            self.reset_bits = None;
            return self.reject(message::INVALID_SEQUENCE);
        }
        let allegiance = self
            .reset_bits
            .take()
            .unwrap_or(if pending { 0x08 } else { 0 });
        let reservation = if self.holders.reserved.contains(&self.current) {
            0x20
        } else if self.holders.reserved.is_empty() {
            0
        } else {
            0x10
        };
        let mut b = [0u8; 32];
        b[0] = 0x80 | reservation | allegiance;
        b[1] = 0x20;
        if reservation == 0x10 {
            b[5..16].copy_from_slice(&self.reserved_path_group_id());
        }
        data.store(&b);
        END
    }

    /// Reset Allegiance from `interface` on a drive served to other CPCs,
    /// as the first command of its program ([3990] 4.12.4; N69). It runs
    /// although another interface holds the drive, but not while a writer
    /// commits another's program. Reserved to another interface: the 32
    /// bytes with X'90' and that one's path group ID (D214 Q1), nothing
    /// reset, and a command chained to it is rejected with message F.
    /// Otherwise another interface's program in
    /// progress (its implicit allegiance) is ended, its next command ends
    /// with unit check; another interface's pending sense (its contingent
    /// allegiance) is replaced; both with equipment check, format 3,
    /// message F; and the drive is this interface's.
    pub(super) fn reset_allegiance_from(
        &mut self,
        interface: Interface,
        own_contingent: bool,
        data: &mut dyn DataTransfer,
    ) -> u8 {
        if self
            .holders
            .committing
            .is_some_and(|holder| holder != interface)
        {
            self.holders.owe(interface);
            return unit::BUSY;
        }
        if !self.holders.reserved.is_empty() && !self.holders.reserved.contains(&interface) {
            let mut b = [0u8; 32];
            b[0] = 0x90;
            b[1] = 0x20;
            b[5..16].copy_from_slice(&self.reserved_path_group_id());
            data.store(&b);
            self.refused.insert(interface);
            return END;
        }
        let mut bits = if own_contingent { 0x08 } else { 0 };
        if let Some(other) = self
            .holders
            .allegiance
            .filter(|&holder| holder != interface)
        {
            self.later = None;
            self.end_chain();
            self.reset_left.insert(other, Left::Program);
            bits = 0x04;
        } else if let Some(other) = self
            .holders
            .contingent
            .filter(|&holder| holder != interface)
        {
            self.reset_left
                .insert(other, Left::Sense(reset_by_another()));
            bits = 0x08;
        }
        self.holders.contingent = None;
        self.holders.allegiance = Some(interface);
        self.current = interface;
        self.reset_bits = Some(bits);
        let status = self.command(RESET_ALLEGIANCE, data);
        if status & unit::UNIT_CHECK != 0 {
            self.holders.contingent = Some(interface);
        }
        status
    }

    /// A command chained to a Reset Allegiance that found the drive
    /// reserved to another interface: command reject, format 0, message F,
    /// reason code X'2F', in initial status ([3990] 4.12.4, 5.3.1.2). The
    /// drive is not this interface's, so the sense waits for its next
    /// Sense.
    pub(super) fn refused_from(&mut self, interface: Interface) -> Option<u8> {
        if !self.refused.remove(&interface) {
            return None;
        }
        let mut sense = [0; 32];
        sense[0] = COMMAND_REJECT;
        sense[7] = STATUS_NOT_AS_REQUIRED;
        sense[8] = RESET_ALLEGIANCE_UNSUCCESSFUL;
        self.reset_left.insert(interface, Left::Sense(sense));
        Some(unit::UNIT_CHECK)
    }

    /// What a Reset Allegiance left for `interface`, when the drive takes
    /// its next command `command`: the unit check that ends the command
    /// of a program it ended, or the sense a Sense reads. Any other
    /// command resets pending sense.
    pub(super) fn left_for(&mut self, interface: Interface, command: u8) -> Option<u8> {
        match self.reset_left.remove(&interface)? {
            Left::Program if command != 0x04 => {
                self.sense = reset_by_another();
                Some(unit::UNIT_CHECK)
            }
            Left::Program => {
                self.sense = reset_by_another();
                None
            }
            Left::Sense(sense) if command == 0x04 => {
                self.sense = sense;
                None
            }
            Left::Sense(_) => None,
            Left::ChainUrEd => {
                if matches!(
                    command,
                    paths::SET_PATH_GROUP_ID | paths::SENSE_PATH_GROUP_ID
                ) {
                    self.reset_left.insert(interface, Left::ChainUrEd);
                    return None;
                }
                self.chain_ur_ed_presented(interface);
                self.sense = reset_by_another();
                (!matches!(command, 0x14 | 0xB4 | 0x94)).then_some(unit::UNIT_CHECK)
            }
        }
    }

    /// The unit check of Chain UR-ed was presented to `interface`, or its
    /// sense transferred: the other members of its path group, which owed
    /// it for the same reservation, no longer do (D215 Q2).
    pub(super) fn chain_ur_ed_presented(&mut self, interface: Interface) {
        for member in self.group_of(interface) {
            if self.reset_left.get(&member) == Some(&Left::ChainUrEd) {
                self.reset_left.remove(&member);
            }
        }
    }

    /// The order of the 3990's subsystem commands in a chain ([3990]
    /// 4.13.2.7, 4.13.2.10, 4.13.4): after a Perform Subsystem Function
    /// that prepared data only Read Subsystem Data, else message 2 and the
    /// data is lost; after Read Subsystem Data only Perform Subsystem
    /// Function (whose order [`Self::perform_subsystem_function`] checks).
    pub(super) fn subsystem_sequence(&mut self, previous: u8, command: u8) -> Option<u8> {
        let prepared = self.prepared.is_some() && previous == PERFORM_SUBSYSTEM_FUNCTION;
        if (prepared && command != READ_SUBSYSTEM_DATA)
            || (previous == READ_SUBSYSTEM_DATA && command != PERFORM_SUBSYSTEM_FUNCTION)
        {
            self.prepared = None;
            return Some(self.reject(message::INVALID_SEQUENCE));
        }
        None
    }

    /// Perform Subsystem Function ([3990] 4.13.2, Table 50) on a model 2:
    /// the orders Prepare for Read Subsystem Data, Set Special Intercept
    /// Condition and Set Interface Identifier; every other order needs
    /// cache or is reserved, message 4. Checked in this order (N90): after
    /// Read Subsystem Data an order other than X'18' (message 2); the order
    /// byte (message 4); the count (message 3); for X'1B' its place in the
    /// chain (message 2); the parameters (message 4); the status (message
    /// F). The storage path takes the bytes it needs: the order byte, then
    /// the order's; with any other count the channel shows incorrect length
    /// without SLI.
    pub(super) fn perform_subsystem_function(
        &mut self,
        previous: u8,
        data: &mut dyn DataTransfer,
    ) -> u8 {
        let mut p = [0u8; 12];
        if data.fetch(&mut p[..1]) < 1 {
            return self.reject_after(message::COUNT_TOO_SHORT);
        }
        let order = p[0];
        if previous == READ_SUBSYSTEM_DATA && order != PREPARE_FOR_READ_SUBSYSTEM_DATA {
            return self.reject_after(message::INVALID_SEQUENCE);
        }
        let size = match order {
            PREPARE_FOR_READ_SUBSYSTEM_DATA => 12,
            SET_SPECIAL_INTERCEPT_CONDITION => 2,
            SET_INTERFACE_IDENTIFIER => 4,
            _ => return self.reject_after(message::INVALID_ARGUMENT),
        };
        if data.fetch(&mut p[1..size]) < size - 1 {
            return self.reject_after(message::COUNT_TOO_SHORT);
        }
        match order {
            PREPARE_FOR_READ_SUBSYSTEM_DATA => self.prepare_for_read(&p),
            SET_SPECIAL_INTERCEPT_CONDITION => self.special_intercept(previous, p[1]),
            _ => self.interface_identifier(&p),
        }
    }

    /// Prepare for Read Subsystem Data ([3990] 4.13.2.7, Table 59): on a
    /// model 2 the suborders X'00' (storage path status, 16 bytes, N91)
    /// and X'03' (the message buffer). No message is ever pending without
    /// cache, so the buffer is "no message", 9 bytes, with the identifier
    /// asked for (Table 70).
    fn prepare_for_read(&mut self, p: &[u8; 12]) -> u8 {
        let suborder = p[6];
        let invalid = p[1..6] != [0; 5]
            || !matches!(suborder, 0x00 | 0x03)
            || p[7] != 0
            || (suborder != 0x03 && p[8..12] != [0; 4]);
        if invalid {
            return self.reject_after(message::INVALID_ARGUMENT);
        }
        self.prepared = Some(if suborder == 0x00 {
            STORAGE_PATH_STATUS.to_vec()
        } else {
            let mut b = vec![0x00, 0x09, 0x00, 0x00];
            b.extend_from_slice(&p[8..12]);
            b.push(0x00);
            b
        });
        END
    }

    /// Set Special Intercept Condition ([3990] 4.13.2.9): the first
    /// command of the chain, or chained directly from a Suspend Multipath
    /// Reconnection that was (message 2; D214 Q3), its flag byte X'00'
    /// (message 4). On an interface that has established a group on the
    /// drive it ends with channel end and device end; on any other with
    /// message F, reason code X'29' (D214 Q2). No condition is kept: only
    /// "cached models" reject the commands it names, and a model 2 presents
    /// no attention to add unit check to (N92).
    fn special_intercept(&mut self, previous: u8, flags: u8) -> u8 {
        if !self.path_sequence(previous) {
            return self.reject_after(message::INVALID_SEQUENCE);
        }
        if flags != 0 {
            return self.reject_after(message::INVALID_ARGUMENT);
        }
        if self.grouped(self.current) {
            return END;
        }
        self.status_not_as_required(NO_PATH_GROUP)
    }

    /// Set Interface Identifier ([3990] 4.13.2.10, Table 61; GA32-0274-05
    /// 2.13.2.18): flag bits 0-5 zero and a node selector '00' or '01',
    /// else message 4. Selector '00' prepares the node descriptor and the
    /// two node qualifiers, 96 bytes; '01' the node descriptor of the
    /// interface in bytes 2-3, 32 bytes: an identifier outside X'0000' to
    /// X'0007' and X'0010' to X'0017' is message 4, one the model does not
    /// have message F, reason code X'34' (N93).
    fn interface_identifier(&mut self, p: &[u8; 12]) -> u8 {
        let (flags, id) = (p[1], u16::from_be_bytes([p[2], p[3]]));
        let selector = flags & 0x03;
        if flags & 0xFC != 0 || selector > 1 {
            return self.reject_after(message::INVALID_ARGUMENT);
        }
        let tag = if selector == 1 {
            if !matches!(id, 0x0000..=0x0007 | 0x0010..=0x0017) {
                return self.reject_after(message::INVALID_ARGUMENT);
            }
            if id & 0x000F > 3 {
                return self.status_not_as_required(NOT_AN_INTERFACE);
            }
            id
        } else {
            0
        };
        let mut b = vec![0u8; if selector == 1 { 32 } else { 96 }];
        b[..32].copy_from_slice(&self.node_descriptor(tag));
        if selector == 0 {
            b[40..56].copy_from_slice(&INTERFACE_RANGES);
        }
        self.prepared = Some(b);
        END
    }

    /// The subsystem's node descriptor ([3990] 4.13.4.7, Table 72; N93):
    /// a device-type node of class DASD, the storage control "003990" of
    /// "IBM", plant "00", the sequence number of RCD's storage director
    /// (N67), and `tag` the interface identifier.
    fn node_descriptor(&self, tag: u16) -> [u8; 32] {
        let mut b = [0u8; 32];
        b[2] = 0x01;
        put(&mut b[4..10], "003990");
        put(&mut b[10..13], "   ");
        put(&mut b[13..16], "IBM");
        put(&mut b[16..18], "00");
        put(&mut b[18..30], &self.control_sequence());
        b[30..32].copy_from_slice(&tag.to_be_bytes());
        b
    }

    /// Read Subsystem Data ([3990] 4.13.4): the data the Perform Subsystem
    /// Function before it in the chain prepared, as far as the count goes;
    /// not chained from one that prepared data, message 2.
    pub(super) fn read_subsystem_data(&mut self, previous: u8, data: &mut dyn DataTransfer) -> u8 {
        match self.prepared.take() {
            Some(b) if previous == PERFORM_SUBSYSTEM_FUNCTION => {
                data.store(&b);
                END
            }
            _ => self.reject(message::INVALID_SEQUENCE),
        }
    }

    /// Command reject, format 0, message F with `reason` in sense byte 8,
    /// after the parameters ([3990] 5.3.1.2).
    fn status_not_as_required(&mut self, reason: u8) -> u8 {
        let status = self.reject_after(STATUS_NOT_AS_REQUIRED);
        self.sense[8] = reason;
        status
    }

    /// At the end of `interface`'s program: a program a Reset Allegiance
    /// ended leaves its sense pending; a refused Reset Allegiance no
    /// longer rejects.
    pub(super) fn left_at_end(&mut self, interface: Interface) {
        self.refused.remove(&interface);
        if let Some(left) = self.reset_left.get_mut(&interface)
            && *left == Left::Program
        {
            *left = Left::Sense(reset_by_another());
        }
    }
}
