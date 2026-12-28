//! The IBM 3480 Magnetic Tape Subsystem: the control unit model A22 with
//! the 1 MB buffer and the tape units model B22 (GC35-0042-4, *IBM 3480
//! Magnetic Tape Subsystem Reference*, November 1987, cited by printed
//! page; D136). The cartridge is an AWSTAPE or HET image
//! (`ferrite_media::tape`), as the 3420's tape is.
//!
//! Model choices (D136): each block is written to the image when its
//! Write ends, so the control unit's buffer is empty after every command:
//! no channel command retry, no deferred unit check, Read Block ID's two
//! block IDs equal, Read Buffer transfers nothing. The physical reference
//! value of every block ID is X'01' (N44). The book gives no speed: a
//! block takes its bytes at 3 MB/s and 1 ms, a rewind 1 ms a block, in
//! virtual time (N43).
//!
//! The control unit's channel adapters A to D reach a drive through up to
//! four channels of one CPC (D216 Q1): the drive takes D211's interfaces
//! ([`Paths`]), with the busy of D216 Q2, and keeps its assignment, its
//! password and its path groups per interface (D216 Q4, pp. 4-12, 45-57).
//! A path group spans the paths that set one ID; the drive is assigned to
//! a set of paths, and a command of the 22 that assignment protects, over
//! a path outside it, ends with unit check, assigned elsewhere (p. 7). The
//! tape control's own busy and channel command retry for another path are
//! not modelled (N120).
//!
//! Not modelled: the automatic cartridge loader, forced error logging (its
//! Control Access is accepted without effect), the dual control unit, tape
//! synchronous mode, overrun on the channel, errors of the medium, and the
//! logical end-of-tape, whose place the book does not give.

use std::io;

use std::collections::{BTreeMap, BTreeSet};

use ferrite_ccw::{DataTransfer, Device, Due, Interface, LOCAL, PATHS, Paths, unit};
use ferrite_media::tape::{Block, Medium, TapeImage};

use crate::MILLISECOND;
use crate::dasd::holders::Holders;
use crate::tape::{Drive, Unloads};

/// Sense byte 0 (Figure 3, p. 72): command reject.
pub const COMMAND_REJECT: u8 = 0x80;
/// Sense byte 0: intervention required.
pub const INTERVENTION_REQUIRED: u8 = 0x40;
/// Sense byte 0: equipment check.
pub const EQUIPMENT_CHECK: u8 = 0x10;
/// Sense byte 0: data check.
pub const DATA_CHECK: u8 = 0x08;
/// Sense byte 0: overrun.
pub const OVERRUN: u8 = 0x04;
/// Sense byte 0 bit 7: the drive is assigned to another path (p. 72;
/// D216 Q4).
pub const ASSIGNED_ELSEWHERE: u8 = 0x01;
/// Sense byte 1: locate block function failed.
pub const LOCATE_FAILED: u8 = 0x80;
/// Sense byte 1: drive online to the control unit.
pub const ONLINE: u8 = 0x40;
/// Sense byte 1: beginning of tape.
pub const BEGINNING_OF_TAPE: u8 = 0x08;
/// Sense byte 1: write status (the most recent command was write-type).
pub const WRITE_STATUS: u8 = 0x04;
/// Sense byte 1: file protect.
pub const FILE_PROTECT: u8 = 0x02;

/// The error recovery procedure action codes of sense byte 3 that the
/// drive gives (Figure 5, pp. 89-99).
pub mod erpa {
    /// Command reject (p. 92).
    pub const COMMAND_REJECT: u8 = 0x27;
    /// Buffered log data present: a rewind unload occurred, or Read
    /// Buffered Log (p. 93).
    pub const UNLOADED: u8 = 0x2B;
    /// Permanent equipment check (p. 93): here an error of the image file.
    pub const EQUIPMENT_CHECK: u8 = 0x2C;
    /// File protected (p. 94).
    pub const FILE_PROTECTED: u8 = 0x30;
    /// Tape void: no data where the tape was read (p. 94).
    pub const TAPE_VOID: u8 = 0x31;
    /// Backward at the beginning of tape (p. 96).
    pub const BACKWARD_AT_BOT: u8 = 0x39;
    /// Overrun: a block larger than the buffer (p. 97).
    pub const OVERRUN: u8 = 0x40;
    /// Intervention required: the drive is not ready (p. 97).
    pub const INTERVENTION_REQUIRED: u8 = 0x43;
    /// Locate Block unsuccessful (p. 97).
    pub const LOCATE_UNSUCCESSFUL: u8 = 0x44;
    /// Drive assigned elsewhere (p. 97; D216 Q4).
    pub const ASSIGNED_ELSEWHERE: u8 = 0x45;
}

/// Sense format 20, drive and control unit errors (p. 67).
const FORMAT_20: u8 = 0x20;
/// Sense format 21, the buffered log (p. 67-68).
const FORMAT_21: u8 = 0x21;

/// The largest block the A22 with the 1 MB buffer writes (p. 58).
pub const MAX_WRITE: usize = 204_826;
/// The largest block it reads (p. 29).
pub const MAX_READ: usize = 204_813;

const END: u8 = unit::CHANNEL_END | unit::DEVICE_END;

/// The command codes (Figure 1, pp. 2-3).
mod command {
    pub const WRITE: u8 = 0x01;
    pub const READ: u8 = 0x02;
    pub const NO_OPERATION: u8 = 0x03;
    pub const SENSE: u8 = 0x04;
    pub const REWIND: u8 = 0x07;
    pub const READ_BACKWARD: u8 = 0x0C;
    pub const REWIND_UNLOAD: u8 = 0x0F;
    pub const READ_BUFFER: u8 = 0x12;
    pub const ERASE_GAP: u8 = 0x17;
    pub const WRITE_TAPE_MARK: u8 = 0x1F;
    pub const READ_BLOCK_ID: u8 = 0x22;
    pub const READ_BUFFERED_LOG: u8 = 0x24;
    pub const BACKSPACE_BLOCK: u8 = 0x27;
    pub const BACKSPACE_FILE: u8 = 0x2F;
    pub const SENSE_PATH_GROUP_ID: u8 = 0x34;
    pub const FORWARD_SPACE_BLOCK: u8 = 0x37;
    pub const FORWARD_SPACE_FILE: u8 = 0x3F;
    pub const SYNCHRONIZE: u8 = 0x43;
    pub const LOCATE_BLOCK: u8 = 0x4F;
    pub const SUSPEND_MULTIPATH: u8 = 0x5B;
    pub const DATA_SECURITY_ERASE: u8 = 0x97;
    pub const LOAD_DISPLAY: u8 = 0x9F;
    pub const SET_PATH_GROUP_ID: u8 = 0xAF;
    pub const ASSIGN: u8 = 0xB7;
    pub const SET_TAPE_WRITE_IMMEDIATE: u8 = 0xC3;
    pub const UNASSIGN: u8 = 0xC7;
    pub const MODE_SET: u8 = 0xDB;
    pub const CONTROL_ACCESS: u8 = 0xE3;
    pub const SENSE_ID: u8 = 0xE4;
}

/// The times of the drive in virtual time (N43): the book gives no
/// speed.
mod timing {
    use super::MILLISECOND;

    /// A block of `bytes`: 1 ms and the bytes at 3 MB/s.
    pub fn block(bytes: usize) -> u64 {
        MILLISECOND + bytes as u64 * MILLISECOND / 3000
    }

    /// Moving over `blocks` blocks at high speed: 1 ms each.
    pub fn blocks(blocks: u64) -> u64 {
        blocks.max(1) * MILLISECOND
    }
}

/// What a channel path of the drive is in a path group (pp. 45-51): an
/// interface without one has had no Set Path Group ID since its last
/// reset.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Grouping {
    /// A path group ID, not grouped (disbanded, or resigned).
    Ungrouped([u8; 11]),
    /// In the group of the paths with this ID.
    Grouped([u8; 11]),
}

/// The state of one channel program, which ends with it.
#[derive(Clone, Copy, Debug, Default)]
struct Chain {
    /// Commands executed so far.
    commands: u32,
    /// The previous command was Erase Gap (for Data Security Erase).
    after_erase_gap: bool,
    /// The previous command was Set or Sense Path Group ID, which must be
    /// alone (Figure 1 note 2).
    after_path_group: bool,
    /// Mode Set inhibited the supervisor commands (p. 25).
    inhibited: bool,
    /// Tape-write-immediate: by Mode Set bit 2 or Set Tape-Write-Immediate
    /// (pp. 25, 52).
    immediate: bool,
    /// Control Access's Request Temporary Unassignment suspended the
    /// assignment protection for the rest of the program (p. 9).
    unprotected: bool,
}

/// Tells the operator a drive's message display (Load Display, FE0404I).
pub type Shows = Box<dyn Fn(String) + Send>;

/// A 3480 tape drive on its control unit.
pub struct Ibm3480<F> {
    tape: Option<TapeImage<F>>,
    file_protected: bool,
    /// The unit address (sense byte 30).
    address: u8,
    /// Sense bytes 0, 1 (the locate-failed bit) and 3 of the last unit
    /// check; the others are made at the Sense.
    sense: [u8; 32],
    /// The next Sense gives format 21, the buffered log (after Rewind
    /// Unload).
    log: bool,
    later: Option<(u64, u8)>,
    elapsed: u64,
    /// A command found the drive not ready, or Rewind Unload completed:
    /// attention, device end and unit exception when it becomes ready
    /// (p. 69-72).
    primed: bool,
    chain: Chain,
    /// The most recent command was write-type (sense byte 1 bit 5).
    wrote: bool,
    /// A Locate Block did not find its block and left the tape after the
    /// block before it: a read-type command next fails (pp. 22-24).
    locate_failed: bool,
    /// The paths the drive is assigned to (pp. 4-5; D216 Q4).
    assigned: BTreeSet<Interface>,
    /// The paths' path group IDs (pp. 47-51).
    groups: BTreeMap<Interface, Grouping>,
    password: Option<[u8; 11]>,
    shows: Option<Shows>,
    /// Where the unload by a program is told.
    unloads: Option<Unloads>,
    /// The interface whose command runs: the channel adapter of sense
    /// byte 2.
    current: Interface,
    /// The channel adapters installed, one for each of the drive's paths
    /// (sense byte 24; D216 Q4).
    adapters: u8,
    /// Who holds the drive among its interfaces (D216 Q2).
    holders: Holders,
}

impl<F> std::fmt::Debug for Ibm3480<F> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Ibm3480")
            .field("address", &self.address)
            .field("mounted", &self.tape.is_some())
            .field("assigned", &self.assigned)
            .finish_non_exhaustive()
    }
}

impl<F: Medium> Ibm3480<F> {
    /// A drive at unit address `address` with `tape` mounted at the load
    /// point and ready, file protected if `file_protected`; or without a
    /// cartridge.
    pub fn new(address: u8, tape: Option<TapeImage<F>>, file_protected: bool) -> Self {
        Self {
            tape,
            file_protected,
            address,
            sense: [0; 32],
            log: false,
            later: None,
            elapsed: 0,
            primed: false,
            chain: Chain::default(),
            wrote: false,
            locate_failed: false,
            assigned: BTreeSet::new(),
            groups: BTreeMap::new(),
            password: None,
            shows: None,
            unloads: None,
            current: LOCAL,
            adapters: 1,
            holders: Holders::default(),
        }
    }

    /// The drive reached through `paths` channels (1 to 4, D216 Q1): the
    /// channel adapters A to D installed (sense byte 24, p. 83).
    #[must_use]
    pub fn with_channel_adapters(mut self, paths: u8) -> Self {
        self.adapters = paths.clamp(1, 4);
        self
    }

    /// The drive tells its message display through `shows` (Load
    /// Display).
    #[must_use]
    pub fn with_display(mut self, shows: Shows) -> Self {
        self.shows = Some(shows);
        self
    }

    /// The drive tells the operator through `unloads` when a program
    /// unloads its cartridge.
    #[must_use]
    pub fn with_unloads(mut self, unloads: Unloads) -> Self {
        self.unloads = Some(unloads);
        self
    }

    /// The 20-bit logical block position of the next block (pp. 35, 77).
    fn position(&self) -> u32 {
        self.tape
            .as_ref()
            .map_or(0, |t| (t.block_number() & 0xF_FFFF) as u32)
    }

    /// The block ID of the next block: physical reference value X'01'
    /// (N44) and the logical block position (pp. 22, 35).
    fn block_id(&self) -> [u8; 4] {
        (0x0100_0000 | self.position()).to_be_bytes()
    }

    /// The 32 sense bytes (Figures 3 and 4, pp. 72-85).
    fn sense_bytes(&self) -> [u8; 32] {
        let mut s = self.sense;
        if self.tape.is_none() {
            s[0] |= INTERVENTION_REQUIRED;
        }
        s[1] |= ONLINE;
        if let Some(t) = &self.tape {
            if t.at_load_point() {
                s[1] |= BEGINNING_OF_TAPE;
            }
            if self.file_protected {
                s[1] |= FILE_PROTECT;
            }
        }
        if self.wrote {
            s[1] |= WRITE_STATUS;
        }
        // The channel adapter of the interface, in control unit 0, which
        // detected it (pp. 72, 77: 001 A, 010 B, 011 C, 100 D).
        s[2] = adapter(self.current) << 5;
        let [_, p1, p2, p3] = self.position().to_be_bytes();
        s[4] = p1 & 0x0F;
        s[5] = p2;
        s[6] = p3;
        let address = (self.address & 0x0F) << 4 | (self.address & 0x0F);
        if self.log {
            // Format 21: the buffered log, its counters zero.
            s[7] = FORMAT_21;
            s[31] = address;
        } else {
            s[7] = FORMAT_20;
            // The drive model B22.
            s[19] = 0x02;
            // The channel adapters installed, bits 0-3 (D216 Q4); a 3 MB/s
            // data-streaming channel (p. 83: bits 4-7 0110; Figure 4: bits
            // 5-7 110; X'06' both).
            s[24] = !(0xFF >> self.adapters) | 0x06;
            s[30] = address;
        }
        s
    }

    /// Unit check: sense byte 0 `byte0`, ERPA `code`.
    fn check(&mut self, byte0: u8, code: u8) {
        self.sense = [0; 32];
        self.sense[0] = byte0;
        self.sense[3] = code;
        self.log = false;
    }

    /// Command reject in initial status (p. 72).
    fn reject(&mut self) -> u8 {
        self.check(COMMAND_REJECT, erpa::COMMAND_REJECT);
        unit::UNIT_CHECK
    }

    /// An error of the image file: equipment check, ERPA 2C.
    fn equipment(&mut self, _: io::Error) -> u8 {
        self.check(EQUIPMENT_CHECK, erpa::EQUIPMENT_CHECK);
        END | unit::UNIT_CHECK
    }

    /// Channel end now, device end with `status` after `time`. Control
    /// unit end "is always set along with the device end status bit if the
    /// channel end status bit was set earlier and the unit check status bit
    /// or the unit exception status bit is set along with the device end
    /// status bit" (p. 69; D217 Q3).
    fn motion(&mut self, time: u64, status: u8) -> u8 {
        self.later = Some((time.max(1), unit::DEVICE_END | crate::tape::ended(status)));
        unit::CHANNEL_END
    }

    /// Reads a block in either direction. Backward at the beginning of
    /// tape: unit check, ERPA 39 (p. 70, 96); forward past the recorded
    /// data: data check, tape void, ERPA 31 (p. 94).
    fn next_block(&mut self, backward: bool) -> Result<Block, u8> {
        let tape = self.tape.as_mut().expect("a mounted tape");
        let read = if backward {
            tape.read_backward()
        } else {
            tape.read_forward()
        };
        match read {
            Ok(Some(block)) => Ok(block),
            Ok(None) if backward => {
                self.check(0, erpa::BACKWARD_AT_BOT);
                Err(unit::UNIT_CHECK)
            }
            Ok(None) => {
                self.check(DATA_CHECK, erpa::TAPE_VOID);
                Err(unit::UNIT_CHECK)
            }
            Err(e) => Err(self.equipment(e) & !END),
        }
    }

    /// Read, Read Backward (pp. 29-34): channel end and device end
    /// together; a tape mark gives unit exception and no data.
    fn read(&mut self, backward: bool, data: &mut dyn DataTransfer) -> u8 {
        self.wrote = false;
        if std::mem::take(&mut self.locate_failed) {
            // After a Locate Block that did not find its block (p. 23-24;
            // the ERPA a model choice, N44).
            self.check(DATA_CHECK, erpa::TAPE_VOID);
            self.sense[1] = LOCATE_FAILED;
            return END | unit::UNIT_CHECK;
        }
        match self.next_block(backward) {
            Ok(Block::Data(bytes)) if bytes.len() > MAX_READ => {
                self.elapsed = timing::block(bytes.len());
                self.check(OVERRUN, erpa::OVERRUN);
                END | unit::UNIT_CHECK
            }
            Ok(Block::Data(mut bytes)) => {
                self.elapsed = timing::block(bytes.len());
                if backward {
                    bytes.reverse();
                }
                data.store(&bytes);
                END
            }
            Ok(Block::TapeMark) => {
                self.elapsed = timing::block(0);
                END | unit::UNIT_EXCEPTION
            }
            Err(status) => END | status,
        }
    }

    /// Write (pp. 58-59): the block goes to the image now. Buffered,
    /// channel end and device end together; tape-write-immediate, device
    /// end when the block is written.
    fn write(&mut self, data: &mut dyn DataTransfer) -> u8 {
        let mut bytes = Vec::new();
        let mut buf = [0u8; 4096];
        loop {
            let n = data.fetch_up_to(&mut buf);
            bytes.extend_from_slice(&buf[..n]);
            if n < buf.len() || bytes.len() > MAX_WRITE {
                break;
            }
        }
        // "A block to be written does not fit into the data buffer" (p. 73).
        if bytes.len() > MAX_WRITE {
            self.check(COMMAND_REJECT, erpa::COMMAND_REJECT);
            return END | unit::UNIT_CHECK;
        }
        self.wrote = true;
        self.locate_failed = false;
        let time = timing::block(bytes.len());
        let tape = self.tape.as_mut().expect("a mounted tape");
        if let Err(e) = tape.write(&Block::Data(bytes)) {
            return self.equipment(e);
        }
        if self.chain.immediate {
            self.motion(time, 0)
        } else {
            self.elapsed = time;
            END
        }
    }

    /// Forward Space Block, Backspace Block (pp. 6, 16): channel end now,
    /// device end after the block; a tape mark gives unit exception.
    fn space_block(&mut self, backward: bool) -> u8 {
        self.wrote = false;
        self.locate_failed = false;
        match self.next_block(backward) {
            Ok(Block::Data(bytes)) => self.motion(timing::block(bytes.len()), 0),
            Ok(Block::TapeMark) => self.motion(timing::block(0), unit::UNIT_EXCEPTION),
            Err(status) => self.motion(timing::block(0), status & !END),
        }
    }

    /// Forward Space File, Backspace File (pp. 7, 17): over the next tape
    /// mark, without unit exception (none is stated).
    fn space_file(&mut self, backward: bool) -> u8 {
        self.wrote = false;
        self.locate_failed = false;
        let mut time = 0;
        loop {
            match self.next_block(backward) {
                Ok(Block::Data(bytes)) => time += timing::block(bytes.len()),
                Ok(Block::TapeMark) => return self.motion(time + timing::block(0), 0),
                Err(status) => return self.motion(time, status & !END),
            }
        }
    }

    /// Write Tape Mark, Erase Gap, Data Security Erase (pp. 13-15, 60).
    fn write_motion(&mut self, command: u8) -> u8 {
        self.wrote = true;
        self.locate_failed = false;
        let tape = self.tape.as_mut().expect("a mounted tape");
        let (result, time) = match command {
            command::WRITE_TAPE_MARK => (tape.write(&Block::TapeMark), timing::block(0)),
            // Erasing: what follows on the tape is lost.
            command::ERASE_GAP => (tape.erase(), timing::block(0)),
            _ => (tape.erase(), timing::blocks(1000)),
        };
        if let Err(e) = result {
            return self.equipment(e);
        }
        self.motion(time, 0)
    }

    /// Locate Block (pp. 22-24): to the logical block position of the
    /// argument, whatever its physical reference value. A position just
    /// after the recorded data is not found, and the tape stays there for
    /// a Write; one beyond it is not found either, the tape after the last
    /// block, with unit check (ERPA 44).
    fn locate(&mut self, data: &mut dyn DataTransfer) -> u8 {
        let mut id = [0u8; 4];
        if data.fetch(&mut id) < 4 {
            self.check(COMMAND_REJECT, erpa::COMMAND_REJECT);
            return END | unit::UNIT_CHECK;
        }
        let target = u64::from(u32::from_be_bytes(id) & 0xF_FFFF);
        self.wrote = false;
        self.locate_failed = false;
        let tape = self.tape.as_mut().expect("a mounted tape");
        let moved = tape.block_number().abs_diff(target);
        tape.rewind();
        let mut status = 0;
        loop {
            if tape.block_number() == target {
                // Whether the block is on the tape.
                match tape.read_forward() {
                    Ok(Some(_)) => {
                        if let Err(e) = tape.read_backward() {
                            return self.equipment(e);
                        }
                    }
                    Ok(None) => self.locate_failed = true,
                    Err(e) => return self.equipment(e),
                }
                break;
            }
            match tape.read_forward() {
                Ok(Some(_)) => {}
                Ok(None) => {
                    // Not even the block before it.
                    self.locate_failed = true;
                    self.check(0, erpa::LOCATE_UNSUCCESSFUL);
                    self.sense[1] = LOCATE_FAILED;
                    status = unit::UNIT_CHECK;
                    break;
                }
                Err(e) => return self.equipment(e),
            }
        }
        self.motion(timing::blocks(moved), status)
    }

    /// Load Display (pp. 18-21): the messages of the 17 bytes, told to the
    /// operator unless the overlay only tests the drive (011).
    fn load_display(&mut self, data: &mut dyn DataTransfer) -> u8 {
        let mut b = [0u8; 17];
        if data.fetch(&mut b) < 17 {
            self.check(COMMAND_REJECT, erpa::COMMAND_REJECT);
            return END | unit::UNIT_CHECK;
        }
        // The automatic cartridge loader is not installed (p. 21).
        if b[0] & 0x01 != 0 {
            self.check(COMMAND_REJECT, erpa::COMMAND_REJECT);
            return END | unit::UNIT_CHECK;
        }
        if b[0] >> 5 != 0b011
            && let Some(shows) = &self.shows
        {
            let text = |m: &[u8]| -> String {
                m.iter()
                    .map(|&c| char::from(ferrite_media::ebcdic::to_ascii(c)))
                    .collect::<String>()
                    .trim_end()
                    .to_string()
            };
            let (low, high) = (text(&b[1..9]), text(&b[9..17]));
            shows(if high.is_empty() {
                low
            } else {
                format!("{low} / {high}")
            });
        }
        self.motion(MILLISECOND, 0)
    }

    /// The paths of `interface`'s path group: those grouped with its ID,
    /// or the path alone when it is not grouped (pp. 4, 56: "an ungrouped
    /// path is a group of one").
    fn group_of(&self, interface: Interface) -> BTreeSet<Interface> {
        match self.groups.get(&interface) {
            Some(Grouping::Grouped(id)) => self.grouped(id),
            _ => BTreeSet::from([interface]),
        }
    }

    /// The paths grouped with the path group ID `id`.
    fn grouped(&self, id: &[u8; 11]) -> BTreeSet<Interface> {
        self.groups
            .iter()
            .filter(|&(_, g)| *g == Grouping::Grouped(*id))
            .map(|(&i, _)| i)
            .collect()
    }

    /// Whether the drive is assigned to another path than `interface` and
    /// not to it: the commands assignment protects end with unit check,
    /// assigned elsewhere (p. 7), unless the program suspended it (p. 9).
    fn assigned_elsewhere(&self, interface: Interface) -> bool {
        !self.assigned.is_empty() && !self.assigned.contains(&interface)
    }

    /// Unit check, assigned elsewhere: sense byte 0 bit 7, ERPA X'45'
    /// (pp. 7, 72, 97).
    fn elsewhere(&mut self) -> u8 {
        self.check(ASSIGNED_ELSEWHERE, erpa::ASSIGNED_ELSEWHERE);
        unit::UNIT_CHECK
    }

    /// The paths an Assign or Unassign of `interface` names (pp. 4-5,
    /// 56-57): zeros, the path's own group; a path group ID, the paths
    /// grouped with it, which need not be the issuer's. None if the ID is
    /// no group's, or the issuer is not grouped (Assign, p. 5).
    fn named(
        &self,
        interface: Interface,
        id: &[u8; 11],
        assign: bool,
    ) -> Option<BTreeSet<Interface>> {
        if *id == [0; 11] {
            return Some(self.group_of(interface));
        }
        let grouped = matches!(self.groups.get(&interface), Some(Grouping::Grouped(_)));
        let paths = self.grouped(id);
        (!paths.is_empty() && (grouped || !assign)).then_some(paths)
    }

    /// Assign, Unassign (pp. 4-5, 56-57): 11 bytes, zeros for the issuing
    /// path's group, or a path group ID. Assign while the drive is assigned
    /// to other paths and not to this one: assigned elsewhere. Unassign
    /// over a path the drive is not assigned to, or of paths it is not
    /// assigned to: command reject. The password ends with the last
    /// assignment.
    fn assignment(&mut self, assign: bool, data: &mut dyn DataTransfer) -> u8 {
        let mut id = [0u8; 11];
        if data.fetch(&mut id) < 11 {
            return END | self.reject();
        }
        let interface = self.current;
        let Some(paths) = self.named(interface, &id, assign) else {
            return END | self.reject();
        };
        if assign {
            if self.assigned_elsewhere(interface) {
                return END | self.elsewhere();
            }
            self.assigned.extend(paths);
        } else {
            if !self.assigned.contains(&interface) || self.assigned.is_disjoint(&paths) {
                return END | self.reject();
            }
            self.assigned.retain(|i| !paths.contains(i));
            if self.assigned.is_empty() {
                self.password = None;
            }
        }
        END
    }

    /// Control Access (pp. 8-12): 12 bytes, the mode of use and a
    /// password.
    fn control_access(&mut self, data: &mut dyn DataTransfer) -> u8 {
        let mut b = [0u8; 12];
        if data.fetch(&mut b) < 12 {
            return END | self.reject();
        }
        let mut password = [0u8; 11];
        password.copy_from_slice(&b[1..]);
        let zero = password == [0; 11];
        let matches = |p: &Option<[u8; 11]>| p.is_none_or(|p| p == password);
        let here = self.assigned.contains(&self.current);
        let accepted = match b[0] {
            // Set Password: over a path the drive is assigned to.
            0x00 => !zero && here,
            // Forced error logging: accepted, without effect.
            0x01 | 0x02 => matches!(b[1], 0x01 | 0x02) && b[2..4] == [0x02, 0x00],
            // Generalized Unassign: from all paths, over an assigned one.
            0x40 => here && matches(&self.password),
            // Request Temporary Unassignment: for the rest of the program.
            0x80 => !zero && self.password.is_some_and(|p| p == password),
            _ => false,
        };
        if !accepted {
            return END | self.reject();
        }
        match b[0] {
            0x00 => self.password = Some(password),
            0x40 => {
                self.assigned.clear();
                self.password = None;
            }
            0x80 => self.chain.unprotected = true,
            _ => {}
        }
        END
    }

    /// Set Path Group ID (pp. 47-51): the function byte and 11 bytes.
    /// Establish: the path joins the paths grouped with its ID, and shares
    /// their assignment (D216 Q4, our reading of "Assign once per group",
    /// N120). Disband: the group's paths are ungrouped, and the drive
    /// stays assigned only to the issuing path. Resign: the path leaves its
    /// group, the assignment staying with the others, or with it if none
    /// is left. Disband and resign are ignored unless the path is grouped
    /// by the ID.
    fn set_path_group(&mut self, data: &mut dyn DataTransfer) -> u8 {
        let mut b = [0u8; 12];
        if data.fetch(&mut b) < 12 {
            return END | self.reject();
        }
        let mut id = [0u8; 11];
        id.copy_from_slice(&b[1..]);
        // Bit 0 (multipath mode), group code 11, or a zero ID: command
        // reject (pp. 47, 49, 50).
        if b[0] & 0x80 != 0 || b[0] & 0x60 == 0x60 || id == [0; 11] {
            return END | self.reject();
        }
        let interface = self.current;
        let grouped = self.groups.get(&interface) == Some(&Grouping::Grouped(id));
        match b[0] & 0x60 {
            0x00 => {
                let group = self.grouped(&id);
                self.groups.insert(interface, Grouping::Grouped(id));
                if !self.assigned.is_disjoint(&group) {
                    self.assigned.insert(interface);
                }
            }
            0x20 if grouped => {
                let group = self.grouped(&id);
                let assigned = !self.assigned.is_disjoint(&group);
                for i in &group {
                    self.groups.insert(*i, Grouping::Ungrouped(id));
                    self.assigned.remove(i);
                }
                if assigned {
                    self.assigned.insert(interface);
                }
            }
            0x40 if grouped => {
                self.groups.insert(interface, Grouping::Ungrouped(id));
                if !self.assigned.is_disjoint(&self.grouped(&id)) {
                    self.assigned.remove(&interface);
                }
            }
            _ => {}
        }
        END
    }

    /// Sense Path Group ID (pp. 45-46): the issuing path's state byte and
    /// path group ID. Assignment 11, assigned to it (and maybe others); 10,
    /// assigned elsewhere; 00, not assigned. 01, the extended contingent
    /// allegiance, does not occur: no buffered write fails (D136).
    fn sense_path_group(&self) -> [u8; 12] {
        let (grouping, id) = match self.groups.get(&self.current) {
            None => (0x00, [0; 11]),
            Some(Grouping::Ungrouped(id)) => (0x80, *id),
            Some(Grouping::Grouped(id)) => (0xC0, *id),
        };
        let assigned = if self.assigned.contains(&self.current) {
            0x30
        } else if self.assigned.is_empty() {
            0x00
        } else {
            0x20
        };
        let mut b = [0u8; 12];
        b[0] = grouping | assigned;
        b[1..].copy_from_slice(&id);
        b
    }

    /// Mode Set (pp. 25-27): one byte for the rest of the chain.
    fn mode_set(&mut self, data: &mut dyn DataTransfer) -> u8 {
        let mut b = [0u8; 1];
        if data.fetch(&mut b) < 1 || b[0] & 0xCE != 0 {
            self.check(COMMAND_REJECT, erpa::COMMAND_REJECT);
            return END | unit::UNIT_CHECK;
        }
        self.chain.immediate = b[0] & 0x20 != 0;
        self.chain.inhibited = b[0] & 0x10 != 0;
        self.motion(1, 0)
    }
}

/// Whether a command is a supervisor command, which a Mode Set may inhibit
/// (Figure 1 note 1).
fn supervisor(command: u8) -> bool {
    matches!(
        command,
        command::ASSIGN
            | command::CONTROL_ACCESS
            | command::LOAD_DISPLAY
            | command::MODE_SET
            | command::SUSPEND_MULTIPATH
            | command::UNASSIGN
    )
}

/// Whether a command is performed with the drive not ready (Figure 1 note
/// 3; pp. 37-57).
fn without_tape(command: u8) -> bool {
    matches!(
        command,
        command::ASSIGN
            | command::CONTROL_ACCESS
            | command::LOAD_DISPLAY
            | command::MODE_SET
            | command::READ_BLOCK_ID
            | command::READ_BUFFER
            | command::READ_BUFFERED_LOG
            | command::SENSE
            | command::SENSE_ID
            | command::SENSE_PATH_GROUP_ID
            | command::SET_PATH_GROUP_ID
            | command::SUSPEND_MULTIPATH
            | command::UNASSIGN
    )
}

/// Whether a command is one that assignment protects (p. 7): over a path
/// the drive is not assigned to, while it is assigned to another, it ends
/// with unit check, assigned elsewhere. Assign tests it itself, after its
/// argument (p. 5).
fn protected(command: u8) -> bool {
    matches!(
        command,
        command::BACKSPACE_BLOCK
            | command::BACKSPACE_FILE
            | command::DATA_SECURITY_ERASE
            | command::ERASE_GAP
            | command::FORWARD_SPACE_BLOCK
            | command::FORWARD_SPACE_FILE
            | command::LOAD_DISPLAY
            | command::LOCATE_BLOCK
            | command::MODE_SET
            | command::READ
            | command::READ_BACKWARD
            | command::READ_BLOCK_ID
            | command::READ_BUFFER
            | command::READ_BUFFERED_LOG
            | command::REWIND
            | command::REWIND_UNLOAD
            | command::SET_TAPE_WRITE_IMMEDIATE
            | command::SUSPEND_MULTIPATH
            | command::SYNCHRONIZE
            | command::WRITE
            | command::WRITE_TAPE_MARK
    )
}

/// The channel adapter code of sense byte 2 for `interface` (p. 77): A
/// for the drive's own channel path, B, C and D for its further ones
/// (D216 Q4).
fn adapter(interface: Interface) -> u8 {
    match interface.checked_sub(PATHS) {
        Some(n) => (n + 2).min(4) as u8,
        None => 1,
    }
}

/// The Mode Set commands of other tape drives, performed as No-operation
/// (p. 27).
fn other_mode_set(command: u8) -> bool {
    matches!(
        command,
        0x23 | 0x2B
            | 0x33
            | 0x3B
            | 0x53
            | 0x63
            | 0x6B
            | 0x73
            | 0x7B
            | 0x93
            | 0xA3
            | 0xAB
            | 0xB3
            | 0xBB
            | 0xCB
            | 0xD3
    )
}

impl<F: Medium + Send> Ibm3480<F> {
    /// A command of the drive's program, whichever interface it came from
    /// (`self.current`).
    fn command(&mut self, command: u8, data: &mut dyn DataTransfer) -> u8 {
        self.elapsed = 0;
        let chain = self.chain;
        self.chain.commands += 1;
        self.chain.after_erase_gap = command == command::ERASE_GAP;
        self.chain.after_path_group = false;
        // Sense keeps the sense data for itself; every other command but
        // No-operation begins anew (p. 68).
        if !matches!(command, command::SENSE | command::NO_OPERATION) {
            self.sense = [0; 32];
            self.log = false;
        }
        // Set and Sense Path Group ID alone in their channel program
        // (Figure 1 note 2; pp. 46, 50).
        let path_group = matches!(
            command,
            command::SET_PATH_GROUP_ID | command::SENSE_PATH_GROUP_ID
        );
        if chain.after_path_group || (path_group && chain.commands > 0) {
            return self.reject();
        }
        if chain.inhibited && supervisor(command) {
            return self.reject();
        }
        if protected(command) && !chain.unprotected && self.assigned_elsewhere(self.current) {
            return self.elsewhere();
        }
        if self.tape.is_none() && !without_tape(command) {
            self.primed = true;
            self.check(INTERVENTION_REQUIRED, erpa::INTERVENTION_REQUIRED);
            return unit::UNIT_CHECK;
        }
        let writes = matches!(
            command,
            command::WRITE
                | command::WRITE_TAPE_MARK
                | command::ERASE_GAP
                | command::DATA_SECURITY_ERASE
        );
        if writes && self.file_protected {
            self.check(COMMAND_REJECT, erpa::FILE_PROTECTED);
            return unit::UNIT_CHECK;
        }
        match command {
            command::WRITE => self.write(data),
            command::READ => self.read(false, data),
            command::READ_BACKWARD => self.read(true, data),
            command::NO_OPERATION => END,
            c if other_mode_set(c) => END,
            command::SENSE => {
                data.store(&self.sense_bytes());
                self.sense = [0; 32];
                self.log = false;
                END
            }
            command::SENSE_ID => {
                data.store(&[0xFF, 0x34, 0x80, 0x22, 0x34, 0x80, 0x22]);
                END
            }
            command::READ_BLOCK_ID => {
                let id = self.block_id();
                data.store(&[id, id].concat());
                END
            }
            // The buffer holds no block (D136).
            command::READ_BUFFER => END,
            command::READ_BUFFERED_LOG => {
                self.log = true;
                let log = self.sense_bytes();
                self.log = false;
                data.store(&log);
                END
            }
            command::SYNCHRONIZE => END,
            command::REWIND => {
                self.wrote = false;
                self.locate_failed = false;
                let tape = self.tape.as_mut().expect("a mounted tape");
                let blocks = tape.block_number();
                tape.rewind();
                self.motion(timing::blocks(blocks), 0)
            }
            // Rewind Unload (p. 42): later device end and unit check with
            // intervention required; the next Sense gives the buffered
            // log, ERPA 2B (pp. 67-68, 93). The drive is primed (p. 70).
            command::REWIND_UNLOAD => {
                self.wrote = false;
                self.locate_failed = false;
                let tape = self.tape.take().expect("a mounted tape");
                let blocks = tape.block_number();
                if let Some(unloads) = &self.unloads {
                    unloads.tell(tape);
                }
                self.primed = true;
                self.check(INTERVENTION_REQUIRED, erpa::UNLOADED);
                self.log = true;
                self.motion(
                    timing::blocks(blocks) + 1000 * MILLISECOND,
                    unit::UNIT_CHECK,
                )
            }
            command::ERASE_GAP | command::WRITE_TAPE_MARK => self.write_motion(command),
            // Data Security Erase: only chained from Erase Gap (p. 13).
            command::DATA_SECURITY_ERASE if chain.after_erase_gap => self.write_motion(command),
            command::BACKSPACE_BLOCK => self.space_block(true),
            command::FORWARD_SPACE_BLOCK => self.space_block(false),
            command::BACKSPACE_FILE => self.space_file(true),
            command::FORWARD_SPACE_FILE => self.space_file(false),
            command::LOCATE_BLOCK => self.locate(data),
            command::MODE_SET => self.mode_set(data),
            command::SET_TAPE_WRITE_IMMEDIATE => {
                self.chain.immediate = true;
                self.motion(1, 0)
            }
            command::SUSPEND_MULTIPATH => self.motion(1, 0),
            command::LOAD_DISPLAY => self.load_display(data),
            command::ASSIGN => self.assignment(true, data),
            command::UNASSIGN => self.assignment(false, data),
            command::CONTROL_ACCESS => self.control_access(data),
            command::SET_PATH_GROUP_ID => {
                self.chain.after_path_group = true;
                self.set_path_group(data)
            }
            command::SENSE_PATH_GROUP_ID => {
                self.chain.after_path_group = true;
                data.store(&self.sense_path_group());
                END
            }
            _ => self.reject(),
        }
    }
}

impl<F: Medium + Send> Device for Ibm3480<F> {
    /// A drive no other interface reaches runs the command as before
    /// D216: no other interface can hold it.
    fn execute(&mut self, command: u8, data: &mut dyn DataTransfer) -> u8 {
        if !self.holders.shared() {
            return self.command(command, data);
        }
        self.execute_from(LOCAL, command, data)
    }

    fn deferred(&mut self) -> Option<(u64, u8)> {
        self.later.take()
    }

    fn elapsed(&mut self) -> u64 {
        std::mem::take(&mut self.elapsed)
    }

    fn chain_end(&mut self) {
        if !self.holders.shared() {
            self.chain = Chain::default();
            return;
        }
        self.chain_end_from(LOCAL);
    }

    /// Attention, device end and unit exception when a primed drive
    /// becomes ready (pp. 69-72), at the drive's own channel path,
    /// whichever interface primed it (N120); and the device end owed to
    /// that path, presented busy while another interface held the drive
    /// (D216 Q2).
    fn status(&mut self) -> Option<u8> {
        if self.primed && self.tape.is_some() {
            self.primed = false;
            return Some(unit::ATTENTION | unit::DEVICE_END | unit::UNIT_EXCEPTION);
        }
        let owed = if self.holders.shared() {
            self.owed_from(LOCAL)
        } else {
            0
        };
        (owed != 0).then_some(owed)
    }

    /// A system reset of the drive's own channel path (p. 63; D216 Q5).
    fn reset(&mut self) {
        self.reset_from(LOCAL);
    }

    fn busy_elsewhere(&mut self) -> u8 {
        if self.holders.shared() {
            self.busy_from(LOCAL)
        } else {
            0
        }
    }

    /// The drive takes D211's interfaces, one for each channel adapter
    /// (D216 Q1).
    fn paths(&mut self) -> Option<&mut dyn Paths> {
        Some(self)
    }
}

impl<F: Medium + Send> Paths for Ibm3480<F> {
    /// While another interface holds the drive, busy alone and a device
    /// end owed (p. 70: device end "when busy was returned and the drive
    /// busy condition is cleared"). Otherwise the command runs for
    /// `interface`, which then holds the drive until its program ends; a
    /// unit check holds it until the interface's next command but a No-op
    /// ("Until the controlling computer issues a command other than Test
    /// I/O or No Operation, the addressed tape drive is busy to I/O
    /// requests on other channel paths", p. 69; D216 Q2).
    fn execute_from(
        &mut self,
        interface: Interface,
        command: u8,
        data: &mut dyn DataTransfer,
    ) -> u8 {
        if self.holders.contingent == Some(interface) && command != command::NO_OPERATION {
            self.holders.contingent = None;
        }
        if self.holders.busy_to(interface) {
            return unit::BUSY;
        }
        self.holders.allegiance = Some(interface);
        self.current = interface;
        let status = self.command(command, data);
        if status & unit::UNIT_CHECK != 0 {
            self.holders.contingent = Some(interface);
        }
        status
    }

    fn chain_end_from(&mut self, interface: Interface) {
        if self.holders.allegiance == Some(interface) {
            self.chain = Chain::default();
            self.holders.allegiance = None;
        }
        self.holders.release();
    }

    /// Each block goes to the image when its Write ends (D136).
    fn commit_from(&mut self, _interface: Interface) -> Option<u8> {
        None
    }

    fn commit_later_from(&mut self, _interface: Interface) -> bool {
        false
    }

    fn busy_from(&mut self, interface: Interface) -> u8 {
        if self.holders.busy_to(interface) {
            unit::BUSY
        } else {
            0
        }
    }

    /// A system reset of an interface (pp. 63-65): its program, its path
    /// group ID and its place in every group, the drive's assignment to
    /// it, the password if the drive was assigned to it alone, and the
    /// sense data of its unit check; nothing of another's (D216 Q5).
    fn reset_from(&mut self, interface: Interface) -> bool {
        if self
            .holders
            .allegiance
            .is_none_or(|holder| holder == interface)
        {
            self.later = None;
            self.chain = Chain::default();
            self.holders.allegiance = None;
        }
        self.groups.remove(&interface);
        self.assigned.remove(&interface);
        if self.assigned.is_empty() {
            self.password = None;
        }
        if !self.holders.shared() || self.holders.contingent == Some(interface) {
            self.sense = [0; 32];
            self.log = false;
        }
        // The device end of a mount before the reset is a status of the
        // drive's own path, and cleared with it; one of a mount to come is
        // still given.
        if interface == LOCAL && self.tape.is_some() {
            self.primed = false;
        }
        let reserved = self.holders.reset(interface);
        self.holders.release();
        reserved
    }

    fn owed_from(&mut self, interface: Interface) -> u8 {
        if self.holders.take_due(interface) {
            unit::DEVICE_END
        } else {
            0
        }
    }

    fn on_due(&mut self, due: Due) {
        self.holders.on_due(due);
    }
}

impl<F: Medium + Send> Drive<F> for Ibm3480<F> {
    fn mounted(&self) -> bool {
        self.tape.is_some()
    }

    fn mount(&mut self, tape: TapeImage<F>, file_protected: bool) {
        self.tape = Some(tape);
        self.file_protected = file_protected;
        self.wrote = false;
        self.locate_failed = false;
    }

    fn unload(&mut self) -> Option<TapeImage<F>> {
        self.tape.take()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ferrite_ccw::{Ccw, Start, start};
    use ferrite_mem::MainStorage;
    use std::io::Cursor;
    use std::sync::{Arc, Mutex};

    type Cartridge = Ibm3480<Cursor<Vec<u8>>>;

    const CC: u8 = Ccw::CC;
    const SLI: u8 = Ccw::SLI;

    fn drive() -> Cartridge {
        Ibm3480::new(0x70, Some(TapeImage::open(Cursor::new(Vec::new()))), false)
    }

    fn ccw(command: u8, address: u32, flags: u8, count: u16) -> [u8; 8] {
        let [_, a1, a2, a3] = address.to_be_bytes();
        let [c0, c1] = count.to_be_bytes();
        [command, a1, a2, a3, flags, 0, c0, c1]
    }

    fn run(d: &mut Cartridge, ccws: &[[u8; 8]], data: &[(u64, &[u8])]) -> (Start, MainStorage) {
        let mem = MainStorage::new(64 * 1024);
        mem.write(0x100, &ccws.concat()).unwrap();
        for (a, b) in data {
            mem.write(*a, b).unwrap();
        }
        let s = start(&mem, 0x100, d);
        d.chain_end();
        (s, mem)
    }

    /// The unit status of a program's ending and of the device end after
    /// it, whether that came later, and the residual count.
    fn status(s: Start) -> (u8, bool, u16) {
        match s {
            Start::Completed(c) => (
                c.unit | c.deferred.map_or(0, |(_, u)| u),
                c.deferred.is_some(),
                c.count,
            ),
            Start::Immediate { unit, deferred, .. } => {
                (unit | deferred.map_or(0, |(_, u)| u), deferred.is_some(), 0)
            }
            Start::Rejected { unit, .. } => (unit, false, 0),
            other => panic!("{other:?}"),
        }
    }

    fn sense(d: &mut Cartridge) -> [u8; 32] {
        let (_, mem) = run(d, &[ccw(0x04, 0x3000, 0, 32)], &[]);
        let mut s = [0u8; 32];
        mem.read(0x3000, &mut s).unwrap();
        s
    }

    fn read_block_id(d: &mut Cartridge) -> [u8; 8] {
        let (s, mem) = run(d, &[ccw(0x22, 0x3000, 0, 8)], &[]);
        assert_eq!(status(s).0, END);
        let mut b = [0u8; 8];
        mem.read(0x3000, &mut b).unwrap();
        b
    }

    /// Writes blocks "A", "B", "C" of 80 bytes and a tape mark, and
    /// rewinds.
    fn write_file(d: &mut Cartridge) {
        let (s, _) = run(
            d,
            &[
                ccw(0x01, 0x2000, CC, 80),
                ccw(0x01, 0x2100, CC, 80),
                ccw(0x01, 0x2200, CC, 80),
                ccw(0x1F, 0, CC | SLI, 1),
                ccw(0x07, 0, SLI, 1),
            ],
            &[
                (0x2000, &[0xC1; 80]),
                (0x2100, &[0xC2; 80]),
                (0x2200, &[0xC3; 80]),
            ],
        );
        assert_eq!(status(s).0, END);
    }

    /// Sense ID gives the A22 and the B22 (p. 44, D136 Q2; N45); Read
    /// Block ID the next block's ID twice (pp. 35-36), and Locate Block
    /// goes to a block by its logical position (pp. 22-24).
    #[test]
    fn sense_id_and_block_ids() {
        let mut d = drive();
        let (s, mem) = run(&mut d, &[ccw(0xE4, 0x3000, SLI, 16)], &[]);
        assert_eq!(status(s), (END, false, 9));
        let mut id = [0u8; 7];
        mem.read(0x3000, &mut id).unwrap();
        assert_eq!(id, [0xFF, 0x34, 0x80, 0x22, 0x34, 0x80, 0x22]);
        assert_eq!(read_block_id(&mut d), [1, 0, 0, 0, 1, 0, 0, 0]);
        write_file(&mut d);
        // After two reads: block 2 next.
        let (s, _) = run(
            &mut d,
            &[ccw(0x02, 0x3000, CC, 80), ccw(0x02, 0x3000, 0, 80)],
            &[],
        );
        assert_eq!(status(s).0, END);
        assert_eq!(read_block_id(&mut d), [1, 0, 0, 2, 1, 0, 0, 2]);
        // Locate block 1, with a physical reference value of 0: CE, then
        // DE; the next read is "B".
        let (s, mem) = run(
            &mut d,
            &[ccw(0x4F, 0x2F00, CC, 4), ccw(0x02, 0x3000, 0, 80)],
            &[(0x2F00, &[0, 0, 0, 1])],
        );
        assert_eq!(status(s).0, END);
        let mut b = [0u8; 80];
        mem.read(0x3000, &mut b).unwrap();
        assert_eq!(b, [0xC2; 80]);
        // The tape mark is block 3: unit exception.
        let (s, _) = run(
            &mut d,
            &[ccw(0x4F, 0x2F00, CC, 4), ccw(0x02, 0x3000, SLI, 80)],
            &[(0x2F00, &[1, 0, 0, 3])],
        );
        assert_eq!(status(s).0, END | unit::UNIT_EXCEPTION);
        // Sense bytes 4-6: the next block, 4 (p. 77).
        assert_eq!(sense(&mut d)[4..7], [0, 0, 4]);
    }

    /// Forward Space Block over the tape mark: unit exception with the
    /// later device end, and control unit end with it, as channel end came
    /// first (D217 Q3; [0042] p. 69).
    #[test]
    fn control_unit_end_with_a_motions_exception() {
        let mut d = drive();
        write_file(&mut d);
        let (s, _) = run(
            &mut d,
            &[
                ccw(0x37, 0, CC | SLI, 1),
                ccw(0x37, 0, CC | SLI, 1),
                ccw(0x37, 0, SLI, 1),
            ],
            &[],
        );
        assert_eq!(status(s), (END, true, 1));
        let (s, _) = run(&mut d, &[ccw(0x37, 0, SLI, 1)], &[]);
        assert_eq!(
            status(s),
            (END | unit::CONTROL_UNIT_END | unit::UNIT_EXCEPTION, true, 0)
        );
    }

    /// Locate Block's two failures (pp. 22-24, 97; D136 Q4, N44): the
    /// position just after the recorded data, where a Write may follow
    /// and a Read fails; and one beyond it, ERPA 44.
    #[test]
    fn locate_block_not_found() {
        let mut d = drive();
        write_file(&mut d);
        // Block 4 is not on the tape (0-2 data, 3 the tape mark).
        let (s, _) = run(
            &mut d,
            &[ccw(0x4F, 0x2F00, 0, 4)],
            &[(0x2F00, &[1, 0, 0, 4])],
        );
        assert_eq!(status(s), (END, true, 0));
        let (s, _) = run(&mut d, &[ccw(0x02, 0x3000, SLI, 80)], &[]);
        assert_eq!(status(s).0, END | unit::UNIT_CHECK);
        let s = sense(&mut d);
        assert_eq!(
            (s[0], s[1] & LOCATE_FAILED, s[3]),
            (DATA_CHECK, LOCATE_FAILED, 0x31)
        );
        // There a Write appends block 4.
        let (s, _) = run(
            &mut d,
            &[ccw(0x4F, 0x2F00, CC, 4), ccw(0x01, 0x2000, 0, 80)],
            &[(0x2F00, &[1, 0, 0, 4]), (0x2000, &[0xC4; 80])],
        );
        assert_eq!(status(s).0, END);
        assert_eq!(read_block_id(&mut d)[..4], [1, 0, 0, 5]);
        // Block 9: not even the block before it.
        let (s, _) = run(
            &mut d,
            &[ccw(0x4F, 0x2F00, 0, 4)],
            &[(0x2F00, &[1, 0, 0, 9])],
        );
        assert_eq!(
            status(s),
            (END | unit::CONTROL_UNIT_END | unit::UNIT_CHECK, true, 0)
        );
        let s = sense(&mut d);
        assert_eq!((s[0], s[1] & LOCATE_FAILED, s[3]), (0, LOCATE_FAILED, 0x44));
        // Fewer than four bytes: command reject.
        let (s, _) = run(&mut d, &[ccw(0x4F, 0x2F00, SLI, 3)], &[]);
        assert_eq!(status(s).0, END | unit::UNIT_CHECK);
        assert_eq!(sense(&mut d)[3], 0x27);
    }

    /// The sense bytes of format 20 (Figures 3 and 4): backward at the
    /// beginning of tape (p. 70, ERPA 39).
    #[test]
    fn sense_format_20() {
        let mut d = drive();
        let (s, _) = run(&mut d, &[ccw(0x27, 0, SLI, 1)], &[]);
        assert_eq!(
            status(s),
            (END | unit::CONTROL_UNIT_END | unit::UNIT_CHECK, true, 0)
        );
        let s = sense(&mut d);
        assert_eq!(
            s[..8],
            [0, ONLINE | BEGINNING_OF_TAPE, 0x20, 0x39, 0, 0, 0, 0x20]
        );
        assert_eq!((s[19], s[24], s[30], s[31]), (0x02, 0x86, 0x00, 0));
        // The sense data is reset by the Sense: ERPA 00 next.
        assert_eq!(sense(&mut d)[3], 0);
        // Read past the recorded data: tape void, data check (p. 94).
        let (s, _) = run(&mut d, &[ccw(0x02, 0x3000, SLI, 80)], &[]);
        assert_eq!(status(s).0, END | unit::UNIT_CHECK);
        assert_eq!(
            sense(&mut d)[..4],
            [DATA_CHECK, ONLINE | BEGINNING_OF_TAPE, 0x20, 0x31]
        );
    }

    /// Mode Set (pp. 25-27): the reserved bits and the tape format are
    /// rejected; tape-write-immediate gives a Write channel end before
    /// device end; the supervisor commands may be inhibited.
    #[test]
    fn mode_set() {
        let mut d = drive();
        for bad in [0x08, 0xC0, 0x02] {
            let (s, _) = run(&mut d, &[ccw(0xDB, 0x2F00, 0, 1)], &[(0x2F00, &[bad])]);
            assert_eq!(status(s).0, END | unit::UNIT_CHECK, "{bad:02X}");
            assert_eq!(
                sense(&mut d)[..4],
                [COMMAND_REJECT, ONLINE | BEGINNING_OF_TAPE, 0x20, 0x27]
            );
        }
        // Buffered: CE and DE together.
        let (s, _) = run(&mut d, &[ccw(0x01, 0x2000, 0, 80)], &[]);
        assert_eq!(status(s), (END, false, 0));
        // Tape-write-immediate: DE later.
        let (s, _) = run(
            &mut d,
            &[ccw(0xDB, 0x2F00, CC, 1), ccw(0x01, 0x2000, 0, 80)],
            &[(0x2F00, &[0x20])],
        );
        assert_eq!(status(s), (END, true, 0));
        // Set Tape-Write-Immediate, for its chain only.
        let (s, _) = run(
            &mut d,
            &[ccw(0xC3, 0, CC | SLI, 1), ccw(0x01, 0x2000, 0, 80)],
            &[],
        );
        assert_eq!(status(s), (END, true, 0));
        let (s, _) = run(&mut d, &[ccw(0x01, 0x2000, 0, 80)], &[]);
        assert_eq!(status(s), (END, false, 0));
        // Supervisor commands inhibited: Assign rejected.
        let (s, _) = run(
            &mut d,
            &[ccw(0xDB, 0x2F00, CC, 1), ccw(0xB7, 0x2E00, 0, 11)],
            &[(0x2F00, &[0x10])],
        );
        // Rejected in its initial status: unit check alone.
        assert_eq!(status(s).0, unit::UNIT_CHECK);
        assert_eq!(sense(&mut d)[3], 0x27);
        // Another drive's Mode Set: a No-operation.
        let (s, _) = run(&mut d, &[ccw(0xD3, 0, SLI, 1)], &[]);
        assert_eq!(status(s).0, END);
    }

    /// Assign, Unassign, Control Access and the path groups on the one
    /// path (pp. 4-12, 45-57).
    #[test]
    fn assignment_and_path_groups() {
        let mut d = drive();
        let zeros = [0u8; 11];
        // Unassign of a drive not assigned: command reject.
        let (s, _) = run(&mut d, &[ccw(0xC7, 0x2E00, 0, 11)], &[(0x2E00, &zeros)]);
        assert_eq!(status(s).0, END | unit::UNIT_CHECK);
        assert_eq!(sense(&mut d)[0], COMMAND_REJECT);
        // Fewer than 11 bytes: command reject.
        let (s, _) = run(&mut d, &[ccw(0xB7, 0x2E00, SLI, 4)], &[]);
        assert_eq!(status(s).0, END | unit::UNIT_CHECK);
        // Set Path Group ID, alone; then Assign by the group's ID.
        let id = *b"PATHGROUP01";
        let mut spgid = [0u8; 12];
        spgid[1..].copy_from_slice(&id);
        let (s, _) = run(&mut d, &[ccw(0xAF, 0x2D00, 0, 12)], &[(0x2D00, &spgid)]);
        assert_eq!(status(s).0, END);
        let (s, _) = run(&mut d, &[ccw(0xB7, 0x2E00, 0, 11)], &[(0x2E00, &id)]);
        assert_eq!(status(s).0, END);
        let (s, mem) = run(&mut d, &[ccw(0x34, 0x3000, 0, 12)], &[]);
        assert_eq!(status(s).0, END);
        let mut state = [0u8; 12];
        mem.read(0x3000, &mut state).unwrap();
        assert_eq!(state[0], 0xF0);
        assert_eq!(state[1..], id);
        // Chained after another command, or with one after it: rejected.
        let (s, _) = run(
            &mut d,
            &[ccw(0x03, 0, CC | SLI, 1), ccw(0x34, 0x3000, 0, 12)],
            &[],
        );
        assert_eq!(status(s).0, unit::UNIT_CHECK);
        let (s, _) = run(
            &mut d,
            &[ccw(0x34, 0x3000, CC, 12), ccw(0x03, 0, SLI, 1)],
            &[],
        );
        assert_eq!(status(s).0, unit::UNIT_CHECK);
        // A password, then Generalized Unassign with it.
        let mut access = [0u8; 12];
        access[1..].copy_from_slice(b"SECRET     ");
        let (s, _) = run(&mut d, &[ccw(0xE3, 0x2C00, 0, 12)], &[(0x2C00, &access)]);
        assert_eq!(status(s).0, END);
        access[0] = 0x40;
        access[1] = b'X';
        let (s, _) = run(&mut d, &[ccw(0xE3, 0x2C00, 0, 12)], &[(0x2C00, &access)]);
        assert_eq!(status(s).0, END | unit::UNIT_CHECK);
        access[1] = b'S';
        let (s, _) = run(&mut d, &[ccw(0xE3, 0x2C00, 0, 12)], &[(0x2C00, &access)]);
        assert_eq!(status(s).0, END);
        let (s, _) = run(&mut d, &[ccw(0xC7, 0x2E00, 0, 11)], &[(0x2E00, &zeros)]);
        assert_eq!(status(s).0, END | unit::UNIT_CHECK);
        // A system reset clears the group (p. 63).
        d.reset();
        let (_, mem) = run(&mut d, &[ccw(0x34, 0x3000, 0, 12)], &[]);
        mem.read(0x3000, &mut state).unwrap();
        assert_eq!(state, [0; 12]);
    }

    /// A program's Rewind Unload is told to the operator once, with the
    /// image's name; the operator's own unload and a Rewind Unload of an
    /// empty drive are not.
    #[test]
    fn a_rewind_unload_is_told() {
        let told = Arc::new(Mutex::new(Vec::new()));
        let to = Arc::clone(&told);
        let mut d = drive().with_unloads(Unloads::new(move |name| {
            to.lock().unwrap().push(name.to_owned());
        }));
        assert!(d.unload().is_some());
        run(&mut d, &[ccw(0x0F, 0, 0, 1)], &[]);
        assert!(told.lock().unwrap().is_empty());
        let named = TapeImage::open(Cursor::new(Vec::new())).named("a.aws".into());
        d.mount(named, false);
        run(&mut d, &[ccw(0x07, 0, 0, 1)], &[]);
        assert!(told.lock().unwrap().is_empty());
        run(&mut d, &[ccw(0x0F, 0, 0, 1)], &[]);
        assert!(!d.mounted());
        assert_eq!(*told.lock().unwrap(), ["a.aws"]);
    }

    /// Rewind Unload (p. 42): device end with unit check later, then the
    /// buffered log in the sense (format 21, ERPA 2B); not ready, a motion
    /// command gets intervention required (ERPA 43); a cartridge mounted:
    /// attention, device end and unit exception (pp. 69-72).
    #[test]
    fn unload_and_ready() {
        let mut d = drive();
        let (s, _) = run(&mut d, &[ccw(0x0F, 0, SLI, 1)], &[]);
        assert_eq!(
            status(s),
            (END | unit::CONTROL_UNIT_END | unit::UNIT_CHECK, true, 0)
        );
        let s = sense(&mut d);
        assert_eq!(
            s[..8],
            [INTERVENTION_REQUIRED, ONLINE, 0x20, 0x2B, 0, 0, 0, 0x21]
        );
        let (s, _) = run(&mut d, &[ccw(0x07, 0, SLI, 1)], &[]);
        assert_eq!(status(s).0, unit::UNIT_CHECK);
        assert_eq!(
            sense(&mut d)[..4],
            [INTERVENTION_REQUIRED, ONLINE, 0x20, 0x43]
        );
        // A system reset clears the status of a mount before it, not the
        // one of a mount after it.
        d.mount(TapeImage::open(Cursor::new(Vec::new())), true);
        d.reset();
        assert_eq!(d.status(), None);
        run(&mut d, &[ccw(0x0F, 0, SLI, 1)], &[]);
        d.reset();
        // Without a cartridge: Sense ID, Read Block ID, Mode Set.
        let (s, _) = run(&mut d, &[ccw(0xE4, 0x3000, 0, 7)], &[]);
        assert_eq!(status(s).0, END);
        assert_eq!(d.status(), None);
        d.mount(TapeImage::open(Cursor::new(Vec::new())), true);
        assert_eq!(
            d.status(),
            Some(unit::ATTENTION | unit::DEVICE_END | unit::UNIT_EXCEPTION)
        );
        // File protected: Write rejected, ERPA 30.
        let (s, _) = run(&mut d, &[ccw(0x01, 0x2000, 0, 80)], &[]);
        assert_eq!(status(s).0, unit::UNIT_CHECK);
        let s = sense(&mut d);
        assert_eq!(
            (s[0], s[1] & FILE_PROTECT, s[3]),
            (COMMAND_REJECT, FILE_PROTECT, 0x30)
        );
    }

    /// Load Display (pp. 18-21): the messages to the operator; the test
    /// overlay shows nothing; the loader bit is rejected. Read Buffered
    /// Log gives format 21, Read Buffer nothing (pp. 38-40).
    #[test]
    fn load_display_and_logs() {
        let shown = Arc::new(Mutex::new(Vec::new()));
        let to = Arc::clone(&shown);
        let mut d = drive().with_display(Box::new(move |t| to.lock().unwrap().push(t)));
        let ebcdic =
            |s: &str| -> Vec<u8> { s.bytes().map(ferrite_media::ebcdic::from_ascii).collect() };
        let mut arg = vec![0x00];
        arg.extend(ebcdic("MOUNT   "));
        arg.extend(ebcdic("TAPE01  "));
        let (s, _) = run(&mut d, &[ccw(0x9F, 0x2B00, 0, 17)], &[(0x2B00, &arg)]);
        assert_eq!(status(s), (END, true, 0));
        arg[0] = 0x60;
        let (s, _) = run(&mut d, &[ccw(0x9F, 0x2B00, 0, 17)], &[(0x2B00, &arg)]);
        assert_eq!(status(s).0, END);
        assert_eq!(*shown.lock().unwrap(), ["MOUNT / TAPE01"]);
        arg[0] = 0x01;
        let (s, _) = run(&mut d, &[ccw(0x9F, 0x2B00, 0, 17)], &[(0x2B00, &arg)]);
        assert_eq!(status(s).0, END | unit::UNIT_CHECK);
        let (s, mem) = run(&mut d, &[ccw(0x24, 0x3000, 0, 32)], &[]);
        assert_eq!(status(s).0, END);
        let mut log = [0u8; 32];
        mem.read(0x3000, &mut log).unwrap();
        assert_eq!((log[7], log[31]), (0x21, 0x00));
        let (s, _) = run(&mut d, &[ccw(0x12, 0x3000, SLI, 100)], &[]);
        assert_eq!(status(s), (END, false, 100));
    }

    /// Bytes to fetch, for a command executed directly.
    struct Bytes(Vec<u8>);

    impl DataTransfer for Bytes {
        fn fetch(&mut self, buf: &mut [u8]) -> usize {
            let n = buf.len().min(self.0.len());
            buf[..n].copy_from_slice(&self.0[..n]);
            self.0.drain(..n);
            n
        }

        fn store(&mut self, data: &[u8]) -> usize {
            data.len()
        }
    }

    /// The drive through one of its interfaces.
    struct On<'a>(&'a mut Cartridge, Interface);

    impl Device for On<'_> {
        fn execute(&mut self, command: u8, data: &mut dyn DataTransfer) -> u8 {
            self.0.execute_from(self.1, command, data)
        }

        fn deferred(&mut self) -> Option<(u64, u8)> {
            self.0.deferred()
        }

        fn elapsed(&mut self) -> u64 {
            self.0.elapsed()
        }
    }

    /// The interfaces told that a device end is due to them.
    type Told = Arc<Mutex<Vec<Interface>>>;

    /// The second and third paths.
    const B: Interface = PATHS;
    const C: Interface = PATHS + 1;

    /// A drive reached through three channel adapters (D216 Q1): the
    /// device ends due are told.
    fn shared() -> (Cartridge, Told) {
        let told = Told::default();
        let to = Arc::clone(&told);
        let mut d = drive().with_channel_adapters(3);
        d.on_due(Arc::new(move |i| to.lock().unwrap().push(i)));
        (d, told)
    }

    /// A program through `interface`, ended.
    fn run_on(
        d: &mut Cartridge,
        interface: Interface,
        ccws: &[[u8; 8]],
        data: &[(u64, &[u8])],
    ) -> (Start, MainStorage) {
        let mem = MainStorage::new(64 * 1024);
        mem.write(0x100, &ccws.concat()).unwrap();
        for (a, b) in data {
            mem.write(*a, b).unwrap();
        }
        let s = start(&mem, 0x100, &mut On(d, interface));
        d.chain_end_from(interface);
        (s, mem)
    }

    /// The unit status of one command through `interface`.
    fn one(d: &mut Cartridge, interface: Interface, command: u8, arg: &[u8]) -> u8 {
        let flags = if arg.is_empty() { SLI } else { 0 };
        let count = arg.len().max(1) as u16;
        status(
            run_on(
                d,
                interface,
                &[ccw(command, 0x2E00, flags, count)],
                &[(0x2E00, arg)],
            )
            .0,
        )
        .0
    }

    /// The sense bytes through `interface`.
    fn sense_on(d: &mut Cartridge, interface: Interface) -> [u8; 32] {
        let (_, mem) = run_on(d, interface, &[ccw(0x04, 0x3000, 0, 32)], &[]);
        let mut s = [0u8; 32];
        mem.read(0x3000, &mut s).unwrap();
        s
    }

    /// Sense Path Group ID through `interface`.
    fn snid(d: &mut Cartridge, interface: Interface) -> [u8; 12] {
        let (s, mem) = run_on(d, interface, &[ccw(0x34, 0x3000, 0, 12)], &[]);
        assert_eq!(status(s).0, END);
        let mut b = [0u8; 12];
        mem.read(0x3000, &mut b).unwrap();
        b
    }

    /// Set Path Group ID's argument: the function byte and the ID.
    fn spid(function: u8, id: &[u8; 11]) -> [u8; 12] {
        let mut b = [function; 12];
        b[1..].copy_from_slice(id);
        b
    }

    /// Read Block ID through `interface`, a command assignment protects.
    fn protected_read(d: &mut Cartridge, interface: Interface) -> u8 {
        one(d, interface, 0x22, &[0; 8])
    }

    /// Unit check, assigned elsewhere, ERPA X'45' (D216 Q4).
    fn assigned_elsewhere(d: &mut Cartridge, interface: Interface, status: u8) {
        assert_eq!(status, unit::UNIT_CHECK);
        let s = sense_on(d, interface);
        assert_eq!((s[0], s[3]), (ASSIGNED_ELSEWHERE, erpa::ASSIGNED_ELSEWHERE));
    }

    /// Busy between the paths (D216 Q2): a program of one path holds the
    /// drive between its commands, and a unit check until that path's next
    /// command but a No-op; the others are busy alone and owed a device
    /// end, told when it is due. A drive on one path is as before.
    #[test]
    fn busy_between_the_paths() {
        assert!(!drive().holders.shared());
        let (mut d, told) = shared();
        assert!(Device::paths(&mut d).is_some());
        assert_eq!(d.execute_from(B, 0x03, &mut Bytes(vec![])), END);
        assert_eq!(one(&mut d, LOCAL, 0x03, &[]), unit::BUSY);
        assert_eq!(d.busy_elsewhere(), unit::BUSY);
        assert_eq!(one(&mut d, C, 0x04, &[0; 32]), unit::BUSY);
        assert!(told.lock().unwrap().is_empty());
        d.chain_end_from(B);
        assert_eq!(*told.lock().unwrap(), [LOCAL, C]);
        assert_eq!(Device::status(&mut d), Some(unit::DEVICE_END));
        assert_eq!(Device::status(&mut d), None);
        assert_eq!(d.owed_from(C), unit::DEVICE_END);
        assert_eq!(d.owed_from(C), 0);
        // A unit check through C: busy to the others until C's next
        // command but a No-op; C's Sense reads its own sense bytes.
        told.lock().unwrap().clear();
        assert_eq!(one(&mut d, C, 0xFF, &[]), unit::UNIT_CHECK);
        assert_eq!(one(&mut d, LOCAL, 0x04, &[0; 32]), unit::BUSY);
        assert_eq!(one(&mut d, C, 0x03, &[]), END);
        assert_eq!(one(&mut d, B, 0x03, &[]), unit::BUSY);
        let s = sense_on(&mut d, C);
        assert_eq!((s[0], s[2]), (COMMAND_REJECT, 0x60));
        assert_eq!(*told.lock().unwrap(), [LOCAL, B]);
        // Each path's channel adapter in sense byte 2, the three installed
        // in byte 24.
        assert_eq!(sense_on(&mut d, LOCAL)[2], 0x20);
        assert_eq!(sense_on(&mut d, B)[2], 0x40);
        assert_eq!(sense_on(&mut d, B)[24], 0xE6);
        assert_eq!(sense(&mut drive())[24], 0x86);
        // A reset of the path that holds the drive frees it, and nothing
        // of the others'.
        told.lock().unwrap().clear();
        assert_eq!(d.execute_from(B, 0x03, &mut Bytes(vec![])), END);
        assert_eq!(one(&mut d, LOCAL, 0x03, &[]), unit::BUSY);
        assert!(!d.reset_from(B));
        assert_eq!(*told.lock().unwrap(), [LOCAL]);
        assert_eq!(one(&mut d, LOCAL, 0x03, &[]), END);
    }

    /// Assignment per path (D216 Q4, pp. 4-12, 56-57): the 22 commands it
    /// protects over another path end with unit check, assigned elsewhere;
    /// Sense, Sense ID, Sense and Set Path Group ID and No-op run there;
    /// Assign there is assigned elsewhere, Unassign and Generalized
    /// Unassign there command reject; Request Temporary Unassignment with
    /// the password lifts the protection for the rest of its program.
    #[test]
    fn assignment_per_path() {
        let (mut d, _) = shared();
        let zeros = [0u8; 11];
        assert_eq!(protected_read(&mut d, B), END);
        assert_eq!(one(&mut d, LOCAL, 0xB7, &zeros), END);
        assert_eq!(protected_read(&mut d, LOCAL), END);
        let r = protected_read(&mut d, B);
        assigned_elsewhere(&mut d, B, r);
        for command in [
            0x01, 0x02, 0x07, 0x0F, 0x1F, 0x27, 0x37, 0x4F, 0xDB, 0x5B, 0x9F,
        ] {
            let r = one(&mut d, B, command, &[0; 8]);
            assigned_elsewhere(&mut d, B, r);
        }
        assert_eq!(one(&mut d, B, 0x03, &[]), END);
        assert_eq!(one(&mut d, B, 0xE4, &[0; 7]), END);
        assert_eq!(snid(&mut d, B)[0], 0x20);
        assert_eq!(snid(&mut d, LOCAL)[0], 0x30);
        // Assign takes its argument first: channel end and device end.
        let r = one(&mut d, B, 0xB7, &zeros);
        assigned_elsewhere(&mut d, B, r & !END);
        assert_eq!(r, END | unit::UNIT_CHECK);
        assert_eq!(one(&mut d, B, 0xC7, &zeros), END | unit::UNIT_CHECK);
        assert_eq!(sense_on(&mut d, B)[0], COMMAND_REJECT);
        let mut access = [0u8; 12];
        access[0] = 0x40;
        assert_eq!(one(&mut d, B, 0xE3, &access), END | unit::UNIT_CHECK);
        // A password set over the assigned path; with it, the other path's
        // program reads, and its next does not.
        access[0] = 0x00;
        access[1..].copy_from_slice(b"SECRET     ");
        assert_eq!(one(&mut d, B, 0xE3, &access), END | unit::UNIT_CHECK);
        assert_eq!(sense_on(&mut d, B)[0], COMMAND_REJECT);
        assert_eq!(one(&mut d, LOCAL, 0xE3, &access), END);
        access[0] = 0x80;
        let (s, _) = run_on(
            &mut d,
            B,
            &[ccw(0xE3, 0x2C00, CC, 12), ccw(0x22, 0x3000, 0, 8)],
            &[(0x2C00, &access)],
        );
        assert_eq!(status(s).0, END);
        let r = protected_read(&mut d, B);
        assigned_elsewhere(&mut d, B, r);
        // Unassign over the assigned path frees the drive for all, and
        // takes the password with it.
        assert_eq!(one(&mut d, LOCAL, 0xC7, &zeros), END);
        assert_eq!(protected_read(&mut d, B), END);
        assert_eq!(one(&mut d, B, 0xE3, &access), END | unit::UNIT_CHECK);
        assert_eq!(sense_on(&mut d, B)[0], COMMAND_REJECT);
        assert_eq!(snid(&mut d, B)[0], 0x00);
    }

    /// Path groups spanning the paths (D216 Q4, pp. 4-5, 47-51, 56-57):
    /// paths that set one ID are a group, assigned together; a path that
    /// joins an assigned group shares its assignment (N120); resign leaves
    /// the assignment with the others, disband with the issuing path; an
    /// Assign or Unassign by ID names another group's paths.
    #[test]
    fn path_groups_across_the_paths() {
        let (mut d, _) = shared();
        let x = *b"GROUPX     ";
        let y = *b"GROUPY     ";
        let zeros = [0u8; 11];
        assert_eq!(one(&mut d, LOCAL, 0xAF, &spid(0x00, &x)), END);
        assert_eq!(one(&mut d, B, 0xAF, &spid(0x00, &x)), END);
        assert_eq!(snid(&mut d, B), spid(0xC0, &x));
        // Assign over LOCAL with zeros: the group, B too.
        assert_eq!(one(&mut d, LOCAL, 0xB7, &zeros), END);
        assert_eq!(protected_read(&mut d, B), END);
        assert_eq!(snid(&mut d, B)[0], 0xF0);
        let r = protected_read(&mut d, C);
        assigned_elsewhere(&mut d, C, r);
        // C joins the group, and the assignment.
        assert_eq!(one(&mut d, C, 0xAF, &spid(0x00, &x)), END);
        assert_eq!(protected_read(&mut d, C), END);
        // B resigns: the others keep the assignment.
        assert_eq!(one(&mut d, B, 0xAF, &spid(0x40, &x)), END);
        assert_eq!(snid(&mut d, B), spid(0xA0, &x));
        let r = protected_read(&mut d, B);
        assigned_elsewhere(&mut d, B, r);
        assert_eq!(protected_read(&mut d, C), END);
        // C disbands: the drive stays assigned to C alone.
        assert_eq!(one(&mut d, C, 0xAF, &spid(0x20, &x)), END);
        assert_eq!(snid(&mut d, C), spid(0xB0, &x));
        assert_eq!(snid(&mut d, LOCAL), spid(0xA0, &x));
        let r = protected_read(&mut d, LOCAL);
        assigned_elsewhere(&mut d, LOCAL, r);
        // Disband or resign by a path not grouped with the ID: ignored.
        assert_eq!(one(&mut d, LOCAL, 0xAF, &spid(0x20, &x)), END);
        assert_eq!(snid(&mut d, LOCAL), spid(0xA0, &x));
        // Unassign over C with zeros frees the drive.
        assert_eq!(one(&mut d, C, 0xC7, &zeros), END);
        // B and LOCAL form group Y; C, ungrouped, assigns it by its ID: it
        // must be grouped itself, so first a group of its own.
        assert_eq!(one(&mut d, B, 0xAF, &spid(0x00, &y)), END);
        assert_eq!(one(&mut d, LOCAL, 0xAF, &spid(0x00, &y)), END);
        assert_eq!(one(&mut d, C, 0xB7, &y), END | unit::UNIT_CHECK);
        assert_eq!(sense_on(&mut d, C)[0], COMMAND_REJECT);
        assert_eq!(one(&mut d, C, 0xAF, &spid(0x00, &x)), END);
        assert_eq!(one(&mut d, C, 0xB7, b"NOSUCHGROUP"), END | unit::UNIT_CHECK);
        assert_eq!(sense_on(&mut d, C)[0], COMMAND_REJECT);
        assert_eq!(one(&mut d, C, 0xB7, &y), END);
        assert_eq!(protected_read(&mut d, B), END);
        assert_eq!(protected_read(&mut d, LOCAL), END);
        let r = protected_read(&mut d, C);
        assigned_elsewhere(&mut d, C, r);
        // Unassign by Y's ID over C, not assigned: command reject; over B
        // by X's ID, of paths not assigned: command reject; over B by Y's
        // ID: the group is free.
        assert_eq!(one(&mut d, C, 0xC7, &y), END | unit::UNIT_CHECK);
        assert_eq!(sense_on(&mut d, C)[0], COMMAND_REJECT);
        assert_eq!(one(&mut d, B, 0xC7, &x), END | unit::UNIT_CHECK);
        assert_eq!(sense_on(&mut d, B)[0], COMMAND_REJECT);
        assert_eq!(one(&mut d, B, 0xC7, &y), END);
        assert_eq!(protected_read(&mut d, C), END);
    }

    /// A system reset of one path (D216 Q5, pp. 63-65): its group and ID,
    /// the drive's assignment to it and its unit check's sense end; the
    /// others keep theirs, and the password stays while the drive is
    /// assigned to another path; a reset of the last ends it.
    #[test]
    fn a_reset_of_one_path() {
        let (mut d, _) = shared();
        let x = *b"GROUPX     ";
        assert_eq!(one(&mut d, LOCAL, 0xAF, &spid(0x00, &x)), END);
        assert_eq!(one(&mut d, B, 0xAF, &spid(0x00, &x)), END);
        assert_eq!(one(&mut d, B, 0xB7, &[0; 11]), END);
        let mut access = [0u8; 12];
        access[1..].copy_from_slice(b"SECRET     ");
        assert_eq!(one(&mut d, B, 0xE3, &access), END);
        // B's unit check: another path's reset keeps its sense, and B's
        // own ends it.
        assert_eq!(one(&mut d, B, 0xFF, &[]), unit::UNIT_CHECK);
        assert!(!d.reset_from(C));
        assert_eq!(sense_on(&mut d, B)[0], COMMAND_REJECT);
        assert_eq!(one(&mut d, B, 0xFF, &[]), unit::UNIT_CHECK);
        assert!(!d.reset_from(B));
        assert_eq!(sense_on(&mut d, B)[0], 0);
        assert_eq!(snid(&mut d, B), [0x20, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
        assert_eq!(snid(&mut d, LOCAL), spid(0xF0, &x));
        assert_eq!(protected_read(&mut d, LOCAL), END);
        access[0] = 0x80;
        assert_eq!(one(&mut d, LOCAL, 0xE3, &access), END);
        d.reset();
        assert_eq!(snid(&mut d, LOCAL), [0; 12]);
        assert_eq!(protected_read(&mut d, B), END);
        assert_eq!(one(&mut d, LOCAL, 0xE3, &access), END | unit::UNIT_CHECK);
        assert_eq!(sense_on(&mut d, LOCAL)[0], COMMAND_REJECT);
        // Resign of the one path of a group the drive is assigned to: the
        // assignment stays with it.
        let y = *b"GROUPY     ";
        assert_eq!(one(&mut d, C, 0xAF, &spid(0x00, &y)), END);
        assert_eq!(one(&mut d, C, 0xB7, &[0; 11]), END);
        assert_eq!(one(&mut d, C, 0xAF, &spid(0x40, &y)), END);
        assert_eq!(snid(&mut d, C), spid(0xB0, &y));
    }
}
