//! The diagnostic commands of the 3830 and the 3880 (D194): Diagnostic Load
//! (X'53'), Diagnostic Write (X'73'), Diagnostic Sense (X'44'), Diagnostic
//! Control (X'F3') and Diagnostic Sense/Read (X'C4') ([3880] Fig. 4-1, pp.
//! 4-88 to 4-94; [1592] Fig. 12, folios 28, 53). Ferrite's storage director
//! has no diagnostic diskette and no ROS device, keeps no microcode trace
//! and finds no data checks, so the microdiagnostics run nothing and the
//! buffers are zeros (N112). Diagnostic Control's Inhibit Write and Enable
//! Write keep the inhibit-write state of the storage director
//! ([`Director`]), which every drive of its control unit asks before a write
//! (D194 Q4). A drive on more than one control unit asks the director of the
//! interface its write comes on, and its Diagnostic Control acts on that
//! director alone (D198 Q5).

use std::collections::BTreeSet;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use ferrite_ccw::PATHS;

use super::paths::Key;
use super::*;

/// Diagnostic Sense's command code (the 3830's Read Diagnostic Status 1).
const DIAGNOSTIC_SENSE: u8 = 0x44;
/// Diagnostic Load's command code.
const DIAGNOSTIC_LOAD: u8 = 0x53;
/// Diagnostic Write's command code.
const DIAGNOSTIC_WRITE: u8 = 0x73;
/// Diagnostic Control's command code.
const DIAGNOSTIC_CONTROL: u8 = 0xF3;
/// Diagnostic Sense/Read's command code.
const DIAGNOSTIC_SENSE_READ: u8 = 0xC4;

/// Format 0 message 8: "A Diagnostic Load command was issued but the IML
/// device was not ready" ([3880] pp. 8-9, 9-9, 10-8); "23FD Not Ready" on
/// the 3830 ([1592] Fig. 26).
const IML_DEVICE_NOT_READY: u8 = 0x08;
/// The 3830's format 0 message D: "Diagnostic Write Code Mismatch"
/// ([1592] Fig. 26).
const CODE_MISMATCH: u8 = 0x0D;
/// Format 2, message B of the 3350: "The Diagnostic Control command has
/// inhibited write operations on this data path" ([3880] p. 9-16).
const FORMAT_2_INHIBITED: u8 = 0x2B;
/// Format 2, message 8: "No message" ([3880] pp. 8-15, 12-20), for the
/// drives whose format 2 table has no row for an inhibited write (N112).
const FORMAT_2_NO_MESSAGE: u8 = 0x28;

/// The bytes Diagnostic Sense transfers: "the error code message
/// accumulated during a previous Diagnostic Write command" ([3880] p.
/// 4-90), of which there is none.
const ERROR_CODE: [u8; 16] = [0; 16];
/// The trace/dump buffer of Diagnostic Sense/Read, at its longest: 5,632
/// bytes on a 3380 with the speed matching buffer, 4,092 otherwise
/// ([3880] p. 4-94). Ferrite's storage director keeps no microcode trace.
static TRACE: [u8; 5632] = [0; 5632];
/// The 1,024 bytes of Diagnostic Sense/Read after Locate Data Checks and
/// a read: "information about the location of all data checks found in
/// the first field read" ([3880] p. 4-94), of which there are none.
const DATA_CHECKS: [u8; 1024] = [0; 1024];

/// What Diagnostic Control did to the writes of a storage director, for
/// the operator (D194).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Writes {
    /// Inhibit Write took effect.
    Inhibited,
    /// Enable Write cancelled the inhibits in effect.
    Enabled,
}

/// Tells the operator what Diagnostic Control did to the writes of the
/// drive's storage director, and how (FE0227W, FE0228I).
pub type Tells = Box<dyn Fn(Writes, String) + Send>;

/// Who learns what Diagnostic Control did ([`Dasd::with_notices`]).
pub(super) struct Notices(Tells);

impl std::fmt::Debug for Notices {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Notices")
    }
}

/// The inhibit-write state of a 3880 storage director (D194 Q4): what
/// Diagnostic Control's Inhibit Write set and Enable Write cancels. A
/// 3880 control unit is one storage director (D209), so the drives of a
/// control unit share one; a drive without one has its own. It keeps its
/// paths by channel ([`Route`], D198 Q5). It lasts
/// until Enable Write or the end of the run: resets leave it, as no page
/// says a reset ends it ([3880] pp. 4-91 to 4-93; model choice, N112),
/// and the CPC's power-on reset makes a new one. It is part of the state
/// a snapshot of the CPC keeps.
///
/// It is kept apart from the holders of the drives (D135), whose state a
/// reset of an interface clears.
///
/// It also has the storage director's ID, which the sense bytes of its
/// drives report (D221, N124): given at the power-on reset, zero on a
/// director made without one.
#[derive(Debug, Default)]
pub struct Director {
    /// The storage director's ID (D221 Q1).
    id: u8,
    /// An inhibit is in effect: the one test a write makes on a storage
    /// director that has none.
    inhibiting: AtomicBool,
    inhibits: Mutex<Inhibits>,
    /// The contingent connection after a unit check, and the control-unit
    /// ends owed (D217; [`super::connection`]).
    pub(super) connection: super::connection::Connection,
}

/// The inhibits in effect on a storage director.
#[derive(Debug, Default)]
struct Inhibits {
    /// Modifier X'80': "all write operations on the selected storage
    /// director", or X'40' escalated.
    all: bool,
    /// Modifier X'40': "the selected channel path", by channel.
    paths: BTreeSet<Key>,
    /// Modifier X'20': "all devices associated with the selected device
    /// controller", as the drive type and its controller.
    controllers: BTreeSet<(u8, u8)>,
}

/// What an Inhibit Write took effect on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Scope {
    Director,
    Path,
    /// X'40' while another path was inhibited: the storage director.
    Escalated,
    Controller,
}

impl Director {
    /// A storage director with no inhibit in effect, and ID zero.
    pub fn new() -> Arc<Self> {
        Arc::default()
    }

    /// A storage director with no inhibit in effect, and the ID `id`
    /// (D221 Q1).
    pub fn with_id(id: u8) -> Arc<Self> {
        Arc::new(Self {
            id,
            ..Self::default()
        })
    }

    /// The storage director's ID, as the sense bytes of its drives report
    /// it (D221 Q2, Q3).
    pub fn id(&self) -> u8 {
        self.id
    }

    fn lock(&self) -> MutexGuard<'_, Inhibits> {
        self.inhibits.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Whether a write from `path` to a drive of `controller` is
    /// inhibited.
    fn inhibits(&self, path: Key, controller: (u8, u8)) -> bool {
        if !self.inhibiting.load(Ordering::Acquire) {
            return false;
        }
        let s = self.lock();
        s.all || s.paths.contains(&path) || s.controllers.contains(&controller)
    }

    /// Inhibit Write with `modifier` (X'80', X'40' or X'20') from `path`
    /// on a drive of `controller`: what it took effect on, none when it
    /// changed nothing. With X'40', "the storage director will verify
    /// whether the inhibit write function is active on any other channel
    /// path. If so, all write operations are inhibited on the selected
    /// storage director" ([3880] p. 4-93).
    fn inhibit(&self, modifier: u8, path: Key, controller: (u8, u8)) -> Option<Scope> {
        let mut s = self.lock();
        let scope = match modifier {
            0x80 => (!std::mem::replace(&mut s.all, true)).then_some(Scope::Director),
            0x40 => {
                let other = s.paths.iter().any(|&p| p != path);
                let new = s.paths.insert(path);
                if other && !s.all {
                    s.all = true;
                    Some(Scope::Escalated)
                } else {
                    (new && !s.all).then_some(Scope::Path)
                }
            }
            _ => (s.controllers.insert(controller) && !s.all).then_some(Scope::Controller),
        };
        self.inhibiting.store(true, Ordering::Release);
        scope
    }

    /// Enable Write: "cancels the effect of any previous Inhibit Write
    /// subcommands" ([3880] p. 4-93), from any interface; whether one was
    /// in effect.
    fn enable(&self) -> bool {
        let mut s = self.lock();
        let was = s.all || !s.paths.is_empty() || !s.controllers.is_empty();
        *s = Inhibits::default();
        self.inhibiting.store(false, Ordering::Release);
        was
    }
}

/// The interface a command came on, for the operator: the CPC's first
/// channel path to the drive ([`LOCAL`]), a further one (D211), or another
/// CPC's connection (D135).
fn path_name(path: Interface) -> String {
    match path {
        LOCAL => "its first channel path".to_string(),
        p if p >= PATHS => format!("its channel path {}", p - PATHS + 2),
        p => format!("another CPC's connection {p}"),
    }
}

/// Whether `base` reads a field of a record or the home address, for
/// Diagnostic Sense/Read after Locate Data Checks.
fn reads(base: u8) -> bool {
    matches!(
        base,
        0x1A | 0x12 | 0x16 | 0x06 | 0x0E | 0x1E | 0x5E | 0x02 | 0x0A
    )
}

impl<F: Read + Write + Seek> Dasd<F> {
    /// The drive's storage director: the inhibit-write state it shares
    /// with the other drives of its control unit (D194 Q4). Without, it
    /// has its own.
    pub fn with_director(mut self, director: Arc<Director>) -> Self {
        self.director = director;
        self
    }

    /// The drive tells the operator what its Diagnostic Control did to
    /// the writes of its storage director (D194).
    pub fn with_notices(mut self, tells: Tells) -> Self {
        self.notices = Some(Notices(tells));
        self
    }

    /// Whether the drive takes the diagnostic command `base` (D194 Q1):
    /// on the 3880, Diagnostic Sense, Load and Write on the 3330, 3340,
    /// 3344 and 3350 ("not valid for 3375s and 3380s", [3880] pp. 4-88 to
    /// 4-90), Diagnostic Control on the 3330, 3350 and 3380 but a 3380 with
    /// the speed matching buffer (p. 4-91), Diagnostic Sense/Read on every
    /// drive (p. 4-94); on the 3830, the first three on the 3330 ([1592]
    /// Fig. 12). Elsewhere they stay invalid commands.
    pub(super) fn diagnostic_valid(&self, base: u8) -> bool {
        let t = self.geometry.image_type;
        match self.geometry.control {
            StorageControl::S3880 => match base {
                DIAGNOSTIC_SENSE | DIAGNOSTIC_LOAD | DIAGNOSTIC_WRITE => {
                    matches!(t, 0x30 | 0x40 | 0x50)
                }
                DIAGNOSTIC_CONTROL => {
                    matches!(t, 0x30 | 0x50 | 0x80) && !self.speed_matching_buffer()
                }
                DIAGNOSTIC_SENSE_READ => true,
                _ => false,
            },
            StorageControl::S3830 => {
                matches!(base, DIAGNOSTIC_SENSE | DIAGNOSTIC_LOAD | DIAGNOSTIC_WRITE) && t == 0x30
            }
            _ => false,
        }
    }

    /// The diagnostic command `base`, one the drive takes
    /// ([`Self::diagnostic_valid`]); `previous` is the command before it in
    /// the chain.
    pub(super) fn diagnostic(&mut self, base: u8, previous: u8, data: &mut dyn DataTransfer) -> u8 {
        // Diagnostic Write is not executed without the file mask's
        // permission, nor on the 3880 without a test loaded (Q2).
        if base == DIAGNOSTIC_WRITE {
            if !self.diagnostic_permitted() {
                return self.reject(message::DIAGNOSTIC_NOT_PERMITTED);
            }
            if self.geometry.control == StorageControl::S3880 {
                return self.reject(message::INVALID_SEQUENCE);
            }
        }
        // A sense or control command: the index points are counted anew
        // (p. 89); on the 3880 the orientation is lost, as after Read and
        // Reset Buffered Log.
        self.indexes = 0;
        if self.geometry.control == StorageControl::S3880 {
            self.position = self.position.passed();
        }
        self.last = Last::Other;
        match base {
            DIAGNOSTIC_SENSE => {
                data.store(&ERROR_CODE);
                END
            }
            DIAGNOSTIC_LOAD => self.diagnostic_load(data),
            DIAGNOSTIC_WRITE => self.diagnostic_write_3830(data),
            DIAGNOSTIC_CONTROL => self.diagnostic_control(data),
            _ => self.diagnostic_sense_read(previous, data),
        }
    }

    /// Diagnostic Load (Q2): its byte, the diagnostic program's number,
    /// then channel end, device end and unit check, as the program cannot
    /// be loaded: intervention required, format 0, message 8 (model
    /// choice for byte 0, N112).
    fn diagnostic_load(&mut self, data: &mut dyn DataTransfer) -> u8 {
        let mut id = [0u8];
        if data.fetch(&mut id) < 1 {
            return self.reject_after(message::COUNT_TOO_SHORT);
        }
        self.check(INTERVENTION_REQUIRED, 0, IML_DEVICE_NOT_READY);
        END | unit::UNIT_CHECK
    }

    /// The 3830's Diagnostic Write with the file mask's permission (Q2):
    /// the 512 bytes of the test, then channel end, device end and unit
    /// check, as no microprogram level matches the test's key: command
    /// reject, message D ("INVALID COMPARISON ends command", [1592] folio
    /// 53); fewer than 512 bytes, message 3 ("CCW COUNT < 512").
    fn diagnostic_write_3830(&mut self, data: &mut dyn DataTransfer) -> u8 {
        let mut test = [0u8; 512];
        if data.fetch(&mut test) < test.len() {
            return self.reject_after(message::COUNT_TOO_SHORT);
        }
        self.reject_after(CODE_MISMATCH)
    }

    /// Diagnostic Control (Q3): the file mask's permission, the count and
    /// the four bytes are checked in this order, each with channel end,
    /// device end and unit check ([3880] pp. 4-91 to 4-93); then Locate
    /// Data Checks (feature 3005), Inhibit Write or Enable Write.
    fn diagnostic_control(&mut self, data: &mut dyn DataTransfer) -> u8 {
        if !self.diagnostic_permitted() {
            return self.reject_after(message::DIAGNOSTIC_NOT_PERMITTED);
        }
        let mut p = [0u8; 4];
        if data.fetch(&mut p) < p.len() {
            return self.reject_after(message::COUNT_TOO_SHORT);
        }
        match p {
            [0x01, 0, 0, 0] if self.feature_3005() => {
                self.data_checks = true;
                END
            }
            [0x02, modifier @ (0x80 | 0x40 | 0x20), 0, 0] => {
                let path = self.current;
                let (director, key) = self.director_of(path);
                let scope = director.inhibit(modifier, key, self.controller_key());
                if let Some(scope) = scope {
                    let on = match scope {
                        Scope::Director => "every drive of the storage director".to_string(),
                        Scope::Path => {
                            "that path, to every drive of the storage director".to_string()
                        }
                        Scope::Escalated => {
                            "every drive of the storage director, as another path was inhibited"
                                .to_string()
                        }
                        Scope::Controller => "every drive of the drive's controller".to_string(),
                    };
                    self.tell(
                        Writes::Inhibited,
                        format!(
                            "Diagnostic Control from {}: writes inhibited on {on}",
                            path_name(path)
                        ),
                    );
                }
                END
            }
            [0x08, 0, 0, 0] => {
                if self.director_of(self.current).0.enable() {
                    self.tell(
                        Writes::Enabled,
                        format!(
                            "Diagnostic Control from {}: writes enabled again on the storage director",
                            path_name(self.current)
                        ),
                    );
                }
                END
            }
            _ => self.reject_after(message::INVALID_ARGUMENT),
        }
    }

    /// Diagnostic Sense/Read (Q5): after Locate Data Checks in the chain,
    /// chained from a read, the 1,024 bytes of the data checks it found,
    /// none; without that read, command reject, message 2. Otherwise the
    /// trace/dump buffer: 4,092 bytes, 5,632 on a 3380 with the speed
    /// matching buffer ([3880] p. 4-94), zeros (N112).
    fn diagnostic_sense_read(&mut self, previous: u8, data: &mut dyn DataTransfer) -> u8 {
        if self.data_checks {
            if !reads(previous) {
                return self.reject(message::INVALID_SEQUENCE);
            }
            data.store(&DATA_CHECKS);
            return END;
        }
        let length = if self.geometry.image_type == 0x80 && self.speed_matching_buffer() {
            5632
        } else {
            4092
        };
        data.store(&TRACE[..length]);
        END
    }

    /// The drive's controller for Inhibit Write's X'20': the drive type
    /// and its controller. The drives that take Diagnostic Control (the
    /// 3330, 3350 and 3380) have one controller per storage director in
    /// Ferrite, so X'20' reaches the drives X'80' reaches (N112).
    fn controller_key(&self) -> (u8, u8) {
        (self.geometry.image_type, self.controller)
    }

    fn tell(&self, writes: Writes, text: String) {
        if let Some(Notices(tells)) = &self.notices {
            tells(writes, text);
        }
    }

    /// A write that reaches the drive on a path in the inhibit-write state
    /// (D194 Q4), at the storage director of its interface (D198 Q5), its
    /// sequence and file mask checked: a read-only 3380 or
    /// 3390, every path of whose storage control is in that state (N59),
    /// or one Diagnostic Control's Inhibit Write set. On the 3880 channel
    /// end, device end and unit check (p. 4-92), equipment check and write
    /// inhibited, format 2: message B on the 3350 (p. 9-16), message 8 ("No
    /// message") on the others, whose format 2 tables have no row for it
    /// (N112). On the 3990 unit check in initial status, format 0, message
    /// 0 (N59). None when the write may go on.
    pub(super) fn write_inhibited(&mut self) -> Option<Failed> {
        let read_only = self.read_only && self.read_only_kind() == ReadOnly::Path;
        let (director, key) = self.director_of(self.current);
        if !read_only && !director.inhibits(key, self.controller_key()) {
            return None;
        }
        Some(if self.geometry.control == StorageControl::S3880 {
            let message = if self.geometry.image_type == 0x50 {
                FORMAT_2_INHIBITED
            } else {
                FORMAT_2_NO_MESSAGE
            };
            self.check(EQUIPMENT_CHECK, WRITE_INHIBITED, message);
            END | unit::UNIT_CHECK
        } else {
            self.inhibited(EQUIPMENT_CHECK, WRITE_INHIBITED)
        })
    }
}
