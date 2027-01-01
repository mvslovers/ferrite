//! The CPC's control interface (D224): what the service element orders
//! the CPC to do ([`Order`]), what the CPC answers ([`Reply`] or
//! [`Refused`]), and what it reports by itself ([`Event`]), behind one
//! trait, [`Cpc`]. `ferrite run` has an in-process implementation; the
//! control connection over TCP (D229) serves any implementation to a
//! service element in another process ([`serve`]), which holds it as a
//! [`Cpc`] of its own ([`Remote`]), and both run the same suite (the
//! feature `suite`).
//!
//! Plain data: a PSW, registers and storage are bytes and words here, not
//! the machine's types, so that the service element, `ferritectl` and the
//! HMC can use this crate without the emulator. It depends on serde,
//! serde_json for the connection's frames ([`wire`]) and getrandom for its
//! token ([`files`]); the connection is std's TCP.
//!
//! Every order carries an id that its reply repeats (D220). A reply
//! comes after every event the CPC sent before it (note 2):
//! the service element takes the events that wait before it shows a
//! reply.

use std::fmt;
use std::time::Duration;

use serde::{Deserialize, Serialize};

pub mod fault;
pub mod files;
pub mod number;
pub mod remote;
pub mod serve;
#[cfg(feature = "suite")]
pub mod suite;
pub mod wire;

pub use fault::{FaultOrder, FaultSelector};
pub use files::{Files, Token};
pub use remote::{Ending, Remote};
pub use serve::{Events, Server, Stopper};

/// The protocol's version (D220 A1). The enums only grow within a
/// version; `Hello`, `Status` and `PowerOff` are kept by every version.
/// Version 2 adds [`OrderKind::Consoles`] (D241 Q3); version 3 adds
/// [`OrderKind::Devices`] and [`OrderKind::Faults`] (D242 Q5, Q7) and
/// [`Event::CompareHit`] (Q8); version 4 adds
/// [`OrderKind::AlterRegisters`] (D244); version 5 adds
/// [`ConsoleOutput::TypedAhead`] (draft.9); version 6 adds
/// [`OrderKind::AlterKeys`] (D268). A service element speaks its
/// version and the previous one, a CPC its own. Members that only grow a
/// struct or a reply, left out where none, need no new version (D249 Q2's
/// `busy_ns`, `host_ns`, `io_starts` and `starts`; D263's `step`;
/// D277's `highest`).
pub const VERSION: u32 = 6;

/// How long an order waits for a CPU (D220 A2, D224 Q8): a CPU order
/// replies with the CPUs not done as pending after it, and an order that
/// reads the CPUs' state is refused.
pub const BOUND: Duration = Duration::from_secs(2);

// ----------------------------------------------------------------------
// Messages
// ----------------------------------------------------------------------

/// The severity of a message, the last letter of its identifier.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum Severity {
    /// T: a trace, for following what the machine does.
    Trace,
    /// D: for finding errors in Ferrite.
    Debug,
    /// I: information.
    Info,
    /// W: a warning: something is not as configured, and the run goes on.
    Warning,
    /// E: an error: a command or an operation failed.
    Error,
    /// F: fatal: Ferrite ends.
    Fatal,
}

impl Severity {
    /// The letter of the severity.
    pub const fn letter(self) -> char {
        match self {
            Self::Trace => 'T',
            Self::Debug => 'D',
            Self::Info => 'I',
            Self::Warning => 'W',
            Self::Error => 'E',
            Self::Fatal => 'F',
        }
    }
}

/// A message `FEnnnnS text`: its number, severity and text (D65; the
/// numbers are listed in `docs/messages.md`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Message {
    /// The number, 0 to 9999.
    pub number: u16,
    /// The severity.
    pub severity: Severity,
    /// The text.
    pub text: String,
}

impl Message {
    /// A message of a number and severity.
    pub fn new(number: u16, severity: Severity, text: impl Into<String>) -> Self {
        Self {
            number,
            severity,
            text: text.into(),
        }
    }

    /// An information message.
    pub fn info(number: u16, text: impl Into<String>) -> Self {
        Self::new(number, Severity::Info, text)
    }

    /// A warning.
    pub fn warning(number: u16, text: impl Into<String>) -> Self {
        Self::new(number, Severity::Warning, text)
    }

    /// An error.
    pub fn error(number: u16, text: impl Into<String>) -> Self {
        Self::new(number, Severity::Error, text)
    }

    /// The identifier, such as `FE0201I`.
    pub fn id(&self) -> String {
        format!("FE{:04}{}", self.number, self.severity.letter())
    }
}

impl fmt::Display for Message {
    /// The identifier and the text; the lines of a text of several lines
    /// after the first are indented to the text.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut lines = self.text.lines();
        write!(f, "{} {}", self.id(), lines.next().unwrap_or(""))?;
        for l in lines {
            write!(f, "\n        {l}")?;
        }
        Ok(())
    }
}

// ----------------------------------------------------------------------
// The trait
// ----------------------------------------------------------------------

/// A CPC under the control of a service element. The orders are carried
/// out one at a time, in the order they come, from any thread. The
/// events are handed out once, when the implementation is made, as a
/// receiver that ends after the reply to [`OrderKind::PowerOff`] (note
/// 6).
pub trait Cpc: Send + Sync {
    /// Carries out `order`, and returns when it is done, or when
    /// [`BOUND`] is over for a CPU that has not done its part.
    fn order(&self, order: Order) -> Result<Reply, Refused>;
}

// ----------------------------------------------------------------------
// Orders
// ----------------------------------------------------------------------

/// An order of the service element, with the id its reply repeats.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Order {
    /// The service element's number of the order.
    pub id: u64,
    /// What is ordered.
    pub kind: OrderKind,
}

impl Order {
    /// The order `kind` numbered `id`.
    pub fn new(id: u64, kind: OrderKind) -> Self {
        Self { id, kind }
    }
}

/// What the service element orders (D224 Q3): `ferrite run`'s commands as
/// they are, after the service element has resolved their profiles and
/// operands.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum OrderKind {
    /// The protocol's version the service element speaks (D220 A1).
    Hello {
        /// Its version.
        version: u32,
    },
    /// The CPUs' state and the steps run.
    Status,
    /// The start key of a CPU; without one, of the CPUs the operator
    /// stopped, or of CPU 0 if he stopped none.
    Start {
        /// The CPU address.
        cpu: Option<u16>,
    },
    /// The stop key of a CPU; without one, of every CPU it is effective
    /// on (not in the check-stop state).
    Stop {
        /// The CPU address.
        cpu: Option<u16>,
    },
    /// PSW restart.
    Restart {
        /// The CPU address.
        cpu: u16,
    },
    /// A machine malfunction: the CPU enters the check-stop state (D118
    /// Q4).
    CheckStop {
        /// The CPU address.
        cpu: u16,
    },
    /// The interrupt key.
    Interrupt {
        /// The CPU address.
        cpu: u16,
    },
    /// System reset normal, or clear.
    Reset {
        /// The clear reset.
        clear: bool,
    },
    /// A load (the service element has resolved the load profile and runs
    /// its script).
    Load {
        /// Where from.
        from: LoadFrom,
        /// The load-clear key (D160).
        clear: bool,
        /// Load and stop (D179).
        stop: bool,
    },
    /// The operator's look into the machine (D63).
    Display(Shown),
    /// Stores bytes, with every CPU stopped (D75).
    Alter {
        /// The address space of `address`.
        space: Space,
        /// The first address.
        address: u32,
        /// The bytes.
        bytes: Vec<u8>,
        /// The CPU whose prefix and translation apply.
        cpu: u16,
    },
    /// Alters registers of a stopped CPU (D244, version 4): the set
    /// `set` from register `first`, each to its value in turn, as the
    /// instructions that set them do (the prefix masked to bits 8-19,
    /// the TLB cleared as SET PREFIX and LOAD CONTROL clear it, a PSW
    /// stored as given). The registers of a set are those
    /// [`OrderKind::Display`] shows: the floating-point registers 0, 2,
    /// 4 and 6, or 0 to 15 with the basic floating-point extensions,
    /// `first` one of them and the values going to it and the following
    /// ones. Refused, with nothing altered, for a CPU not stopped, a
    /// register the set does not have, too many values, a value wider
    /// than its register, and a prefix area beyond storage; the reply is
    /// the CPU's state after it, as [`ReplyKind::Cpus`] gives it.
    AlterRegisters {
        /// The CPU address.
        cpu: u16,
        /// The set.
        set: RegisterSet,
        /// The number of the first register altered.
        first: u8,
        /// The values, a PSW's eight bytes as one; a register of 32 bits
        /// takes 32.
        values: Vec<u64>,
    },
    /// Alters storage keys, with every CPU stopped (D268, version 6): the
    /// key of the 2K block that holds `address` and those of the blocks
    /// after it, each to its value in turn, the reference and change bits
    /// too. With the storage-key 4K-byte block a value is the key of its
    /// whole 4K block, and two values for one block are its halves, whose
    /// reference and change bits may differ. Refused, with nothing altered,
    /// for a CPU not stopped, no value or too many, a value with bit 7 on,
    /// a block beyond storage, and two values for one 4K block whose access
    /// key or fetch protection differ; the reply is the keys altered, as
    /// [`ReplyKind::Keys`] gives them.
    AlterKeys {
        /// An absolute address in the first block.
        address: u32,
        /// The keys, as SET STORAGE KEY takes them (access key, F, R, C in
        /// bits 0-6).
        keys: Vec<u8>,
    },
    /// Store status of a stopped CPU.
    StoreStatus {
        /// The CPU address.
        cpu: u16,
    },
    /// All of storage, the keys and the CPUs' states to `file` and its
    /// siblings, relative to the CPC directory.
    Dump {
        /// The file.
        file: String,
    },
    /// A medium into a device, by what the device takes (D224): a deck
    /// into a card reader's hopper, with the options
    /// `binary` (EBCDIC, 80 bytes a card) and `noeof` (no End of File key
    /// after it); a tape onto a drive, with `ro` (no write ring).
    Mount {
        /// The device number.
        device: u16,
        /// The medium's file, relative to the CPC directory.
        file: String,
        /// The options, as the command has them.
        options: Vec<String>,
    },
    /// The tape off a drive.
    Unmount {
        /// The device number.
        device: u16,
    },
    /// A deck into a card reader's hopper.
    Deck {
        /// The device number.
        device: u16,
        /// The deck's file, relative to the CPC directory.
        file: String,
        /// EBCDIC, 80 bytes a card; otherwise text.
        binary: bool,
        /// The End of File key after it.
        eof: bool,
    },
    /// A line the operator types at the integrated console (a `/` line).
    Console {
        /// The line.
        text: String,
    },
    /// CANCEL at the integrated console.
    Cancel,
    /// The answer to a CPU's DIAGNOSE X'008' ([`Event::Diagnose`]).
    Answer {
        /// The CPU address.
        cpu: u16,
        /// The request's number.
        id: u64,
        /// The return code: 0, or the number of the message of the
        /// command that failed.
        code: u32,
        /// The response, EBCDIC, each line ended by X'15'.
        response: Vec<u8>,
    },
    /// A disk's usage counts owe an offload (D197 Q3).
    Offload {
        /// The device number or I/O address.
        device: u16,
        /// `device` is a device number only, never the address of a path
        /// (the service element's, D242 step 3-1): the operator's
        /// command names either. A member that only grows
        /// the order: a CPC of an earlier build takes either.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        by_number: bool,
    },
    /// Errors of a disk's medium: set, listed, cleared (D199 Q4).
    Fault {
        /// The device number or I/O address.
        device: u16,
        /// The operands, as the command has them.
        operands: Vec<String>,
        /// `device` is a device number only, as for
        /// [`OrderKind::Offload`].
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        by_number: bool,
    },
    /// Sets an address compare (D218 Q1): the reply lists it with its
    /// number.
    SetCompare(Compare),
    /// Ends the compare of a number, or every compare.
    ClearCompare {
        /// The compare's number, 1 to 8; none for all.
        number: Option<u8>,
    },
    /// The compares set, with their matches.
    Compares,
    /// The rate control of a CPU, or of each (D218 Q6).
    Rate {
        /// The CPU address; none for every CPU.
        cpu: Option<u16>,
        /// The position.
        rate: Rate,
    },
    /// The last entries of the compares' trace (D218 Q5).
    Trace {
        /// How many, at most.
        last: u32,
    },
    /// The consoles' state: the integrated console and the telnet
    /// consoles (D241 Q3, version 2).
    Consoles,
    /// The devices of the IOCDS in use, as the CPC holds them, or the one
    /// of a device number (D242 Q5, version 3): refused for a number the
    /// IOCDS does not have.
    Devices {
        /// The device number; none for every device.
        device: Option<u16>,
    },
    /// The faults set on a disk's medium (D242 Q7, version 3): refused,
    /// with why, for a device that is no disk whose medium the CPC
    /// faults (D199 Q4).
    Faults {
        /// The device number: never the address of a path (D242 step
        /// 3-1).
        device: u16,
    },
    /// The end: the CPUs stop, the devices write and drain what they hold
    /// and close their media (D224 Q7).
    PowerOff,
}

/// A position of the rate control (GA22-7000-10 p. 12-4; D218 Q6).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Rate {
    /// The CPU runs.
    Process,
    /// Each start executes one instruction (the instruction step).
    Step,
}

/// Who stopped a stopped CPU (D218, D224 step 2): a
/// start without an address starts again the CPUs the operator, a
/// compare, the instruction step or a load and stop stopped.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum StoppedBy {
    /// The operator's stop key.
    Operator,
    /// The program (SIGNAL PROCESSOR), or nobody since the power-on reset.
    Program,
    /// An address compare (D218 Q5).
    Compare,
    /// The instruction step, after one instruction (D218 Q6).
    Step,
    /// A load and stop (D179).
    Load,
}

impl StoppedBy {
    /// Whether a start without an address starts the CPU again: every
    /// stop but the program's.
    pub const fn held(self) -> bool {
        !matches!(self, Self::Program)
    }
}

/// What a compare compares (D218 Q2).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Reference {
    /// The fetch of an instruction's first byte.
    Instruction,
    /// An operand store, and the stores of an interruption, store status
    /// and the CSW.
    Store,
    /// An operand fetch, and the fetches of a new PSW and of the CAW.
    Fetch,
    /// Any of the three.
    Any,
    /// A channel's transfer of data, and its fetch of CCWs and IDAWs.
    Io,
}

/// How a compare's address is taken (D218 Q3).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum CompareSpace {
    /// Virtual where DAT is on, real where it is off.
    Logical,
    /// Before prefixing.
    Real,
    /// After prefixing; the only one of [`Reference::Io`].
    Absolute,
}

/// What a match of a compare does (D218 Q5).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum CompareAction {
    /// The CPU that made the reference stops.
    Stop,
    /// Every CPU stops.
    StopAll,
    /// The match is an entry of the trace, and the CPU goes on.
    Trace,
}

/// An address compare (D218 Q1, the API's Compare).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Compare {
    /// The references it compares.
    pub kind: Reference,
    /// The byte's address.
    pub address: u32,
    /// How the address is taken.
    pub space: CompareSpace,
    /// What a match does.
    pub action: CompareAction,
    /// The CPU whose references it compares (none: every CPU's); for an
    /// io compare, the CPU its stop stops.
    pub cpu: Option<u16>,
}

/// A compare set, with its number and its matches.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Compared {
    /// Its number, 1 to 8.
    pub number: u8,
    /// The compare.
    pub compare: Compare,
    /// Its matches since it was set.
    pub hits: u64,
}

/// The reference a compare matched, by its kind (the API's
/// ReferenceKind).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ReferenceKind {
    /// The fetch of an instruction's first byte.
    Instruction,
    /// An operand fetch.
    Fetch,
    /// An operand store.
    Store,
    /// The fetch of a new PSW or of the CAW.
    ImplicitFetch,
    /// The store of an old PSW, an interruption's codes, status or the
    /// CSW.
    ImplicitStore,
    /// A channel's transfer of data into storage.
    IoRead,
    /// A channel's transfer of data from storage.
    IoWrite,
    /// A channel's fetch of a CCW.
    Ccw,
    /// A channel's fetch of an IDAW.
    Idaw,
}

/// Who made a reference of the trace.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Source {
    /// The CPU at this address.
    Cpu(u16),
    /// The channel, for the device at an I/O address of a channel set.
    Device {
        /// The channel set.
        set: u16,
        /// The I/O address.
        address: u16,
    },
}

/// A match of a trace compare (D218 Q5, the API's TraceEntry).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TraceEntry {
    /// The order of the matches, over all CPUs and channels.
    pub sequence: u64,
    /// The compare's number.
    pub compare: u8,
    /// Who made the reference.
    pub source: Source,
    /// The reference.
    pub kind: ReferenceKind,
    /// The address, in the compare's space.
    pub address: u32,
    /// The compare's space at the match, in which `address` is (D218):
    /// absolute for a channel's reference. A CPC of version 1 that does
    /// not report it gives none: the member only grows the struct, as
    /// [`VERSION`] allows.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub space: Option<CompareSpace>,
    /// A CPU's PSW at the reference.
    pub psw: Option<[u8; 8]>,
    /// A CPU's general registers at the reference.
    pub gpr: Option<[u32; 16]>,
}

/// Where a load reads its program from.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum LoadFrom {
    /// A device, by its number.
    Device(u16),
    /// A list-directed IPL control file, relative to the CPC directory.
    List(String),
}

/// A set of a CPU's registers, as the operator displays and alters it
/// (D63, D244).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum RegisterSet {
    /// The current PSW.
    Psw,
    /// The general registers.
    Gpr,
    /// The control registers.
    Cr,
    /// The floating-point registers.
    Fpr,
    /// The prefix register.
    Prefix,
    /// The CPU timer.
    Timer,
    /// The clock comparator.
    Ckc,
}

/// The address spaces of storage, by the SE's names.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Space {
    /// Absolute addresses.
    Absolute,
    /// Real addresses, by the CPU's prefix.
    Real,
    /// Virtual addresses, by the CPU's CR0 and CR1.
    Virtual,
}

/// What [`OrderKind::Display`] shows.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Shown {
    /// Storage, in lines of sixteen bytes.
    Storage {
        /// The address space.
        space: Space,
        /// The first address.
        address: u32,
        /// The bytes.
        length: u32,
        /// The CPU whose prefix and translation apply.
        cpu: u16,
    },
    /// The storage keys of the 2K blocks.
    Keys {
        /// The first address.
        address: u32,
        /// The bytes whose keys are shown.
        length: u32,
    },
    /// A CPU, or all of them.
    Cpus {
        /// The CPU address.
        cpu: Option<u16>,
    },
}

// ----------------------------------------------------------------------
// Replies
// ----------------------------------------------------------------------

/// The CPC's reply to an order, with the order's id.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Reply {
    /// The order's id.
    pub id: u64,
    /// What it gives.
    pub kind: ReplyKind,
}

/// An order the CPC did not carry out, with the order's id.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Refused {
    /// The order's id.
    pub id: u64,
    /// Why, as `ferrite run` says it to the operator.
    pub text: String,
}

/// What an order gives.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ReplyKind {
    /// The protocol's version and the CPC's CPUs.
    Hello {
        /// The CPC's version.
        version: u32,
        /// The number of CPUs.
        cpus: u16,
        /// The device number of the integrated console (D49), if the CPC
        /// has one (D229 step 3b): a member that only grows the reply, so
        /// a CPC of an earlier build leaves it out.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        console: Option<u16>,
        /// The address the CPC's TN3270 server listens on, as it bound it
        /// (D241 Q4), the port it took for port 0 included: a member that
        /// only grows the reply, so a CPC of an earlier build leaves it
        /// out.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        tn3270: Option<String>,
    },
    /// The CPUs' state.
    Status {
        /// Each CPU, by address.
        cpus: Vec<CpuStatus>,
        /// The instructions and interruptions run.
        steps: u64,
        /// The host time in nanoseconds since the power-on reset, read as
        /// the reply was made (D249 Q2): the interval of the CPUs'
        /// `busy_ns` and of `io_starts` on the CPC's own clock. It starts
        /// again at 0 with a new power-on reset. A member that only grows
        /// the reply, as [`VERSION`] allows: a CPC that does not keep it
        /// leaves it out.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        host_ns: Option<u64>,
        /// The starts of the devices' channel programs since the power-on
        /// reset, all devices together (D249 Q2): the image's
        /// [`DeviceState::starts`]. A member that only grows the reply.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        io_starts: Option<u64>,
        /// The highest rates since the power-on reset (D277). A member
        /// that only grows the reply: a CPC that does not keep them leaves
        /// it out.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        highest: Option<Highest>,
    },
    /// Done: the messages for the operator, and the CPUs whose part was
    /// not done within [`BOUND`]; it is done later, and
    /// [`Event::Late`] says when.
    Done {
        /// The messages.
        messages: Vec<Message>,
        /// The CPUs not done yet.
        pending: Vec<u16>,
    },
    /// Storage, line by line.
    Storage {
        /// The lines.
        lines: Vec<StorageLine>,
        /// Where a virtual address could not be translated, and why: the
        /// lines end before it.
        ended: Option<StorageEnd>,
    },
    /// Storage keys, block by block.
    Keys(Vec<KeyLine>),
    /// The CPUs' states.
    Cpus(Vec<CpuState>),
    /// The pieces of storage altered.
    Altered(Vec<Altered>),
    /// Compares, with their numbers and matches.
    Compares(Vec<Compared>),
    /// Entries of the trace, oldest first.
    Trace(Vec<TraceEntry>),
    /// The consoles, by device number.
    Consoles(Vec<ConsoleState>),
    /// The devices, by device number (version 3).
    Devices(Vec<DeviceState>),
    /// A disk's faults, as its drive lists them (version 3).
    Faults(Vec<FaultState>),
    /// The CPC is off: the messages of the end, and whether a medium
    /// could not take its changes (FE0505E).
    PoweredOff {
        /// The messages.
        messages: Vec<Message>,
        /// A medium failed.
        failed: bool,
    },
}

/// The highest rates since the power-on reset (D277), each of an interval
/// of one second; none before the first interval in which something was
/// counted.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Highest {
    /// The instructions of all CPUs together ([`ReplyKind::Status`]'s
    /// `steps`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub instructions: Option<Peak>,
    /// The starts of the devices' channel programs ([`ReplyKind::Status`]'s
    /// `io_starts`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub io_starts: Option<Peak>,
}

/// The interval with the highest rate of something counted (D277).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Peak {
    /// What was counted in the interval.
    pub count: u64,
    /// Its length in nanoseconds: a second, and what the host let the
    /// thread that measures run late.
    pub interval_ns: u64,
    /// When it ended, by the host's clock, in seconds since 1970.
    pub at: u64,
}

impl Peak {
    /// The rate a second.
    pub fn per_second(&self) -> f64 {
        self.count as f64 / (self.interval_ns.max(1) as f64 / 1e9)
    }

    /// Whether the rate is higher than `other`'s.
    pub fn exceeds(&self, other: &Self) -> bool {
        u128::from(self.count) * u128::from(other.interval_ns)
            > u128::from(other.count) * u128::from(self.interval_ns)
    }
}

/// Where a console's operator is (D241 Q3).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Backend {
    /// The integrated console (D49): `ferrite run`'s prompt, or the
    /// service element.
    Integrated,
    /// A telnet client in line mode on the TN3270 port (D163).
    Telnet,
}

/// A console's state (D241 Q3).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConsoleState {
    /// The device number.
    pub device: u16,
    /// The device type, `3215` or `1052`.
    pub device_type: String,
    /// Where its operator is.
    pub backend: Backend,
    /// A read waits for the operator: the PROCEED light.
    pub read_waiting: bool,
    /// The lines and CANCELs typed ahead and not yet read; a line typed
    /// while a read waits is that read's input, not typed ahead.
    pub typed_ahead: u16,
    /// A telnet console's client is connected; `None` for the integrated
    /// console.
    pub connected: Option<bool>,
}

/// A device of the IOCDS in use, as the CPC holds it (D242 Q5, the API's
/// Device): what the IOCDS says of it, its backend of `emio.toml`, and
/// its state.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeviceState {
    /// The device number.
    pub number: u16,
    /// The device type, UNIT of the IOCDS: `3350`.
    pub device_type: String,
    /// MODEL of the IOCDS.
    pub model: Option<String>,
    /// The numbers of its control units, CUNUMBR (D198).
    pub control_units: Vec<u16>,
    /// The CHPIDs of its control units' paths, ascending.
    pub paths: Vec<u8>,
    /// The power-on reset attached it.
    pub attached: bool,
    /// Why the power-on reset did not attach it, as its message said
    /// (D242 step 3-1): none for a device attached. A
    /// member that only grows the struct: a CPC of an earlier build
    /// leaves it out.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub not_attached: Option<String>,
    /// Its backend of `emio.toml`, by the name `backend` gives it there:
    /// `ckd`, `tape`, `tn3270`.
    pub backend: Option<String>,
    /// Whether it is ready: a tape mounted, cards in a reader's hopper, a
    /// client on a display, to which a program can write, or on a telnet
    /// console; an attached device of
    /// another kind is; none for one not attached.
    pub ready: Option<bool>,
    /// A display's or a telnet console's LU name, as a client asks for it.
    pub lu: Option<String>,
    /// The address of the client connected to a display or a telnet
    /// console.
    pub session: Option<String>,
    /// The medium the operator gave it: a tape while it is mounted, a
    /// reader's last deck while cards are in its hopper, a disk's image.
    pub medium: Option<MediumState>,
    /// The starts of its channel programs by this CPC since the power-on
    /// reset, on all its paths (D249 Q2): each START I/O and START I/O
    /// FAST RELEASE that selected the device and gave it the program's
    /// first command, condition code 0, or 1 where the program ended or
    /// was rejected at its start; and a load from it. Not a TEST I/O or
    /// HALT I/O, nor a start refused busy (2), not operational (3) or
    /// with status pending; not the next command of a chain. A drive
    /// served to other CPCs (D135) counts the starts of this CPC's CPUs
    /// only. None for a device not attached. A member that only grows
    /// the struct, as [`VERSION`] allows.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub starts: Option<u64>,
    /// The channel set that it is attached in, if not set 0 (D55): a load
    /// is from set 0 only. A member that only grows the struct.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub channel_set: Option<u8>,
}

/// A medium on a device, as the CPC opened it (D242 Q5, the API's Medium):
/// a deck has `binary` and `eof`, a tape and a disk `read_only`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MediumState {
    /// The file, as the CPC opened it: its path resolved against the CPC
    /// directory.
    pub file: String,
    /// A deck of EBCDIC cards, 80 bytes each; otherwise text.
    pub binary: Option<bool>,
    /// The End of File key after a deck.
    pub eof: Option<bool>,
    /// A tape without its write ring, or a disk attached read-only.
    pub read_only: Option<bool>,
}

/// The kind of a fault (D199 Q4).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum FaultKind {
    /// Within the reach of the error correction code.
    Correctable,
    /// A read fails and the next read of the area succeeds.
    Temporary,
    /// Beyond correction and retry.
    Permanent,
}

/// The area a fault is in (D199 Q4).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum FaultArea {
    /// A track's home address.
    HomeAddress,
    /// A record's count area.
    Count,
    /// A record's key area.
    Key,
    /// A record's data area, or a block's data field.
    Data,
    /// A block's ID field.
    Id,
}

/// How a fault names the record of a track (D199 Q4, D225 Q1).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum FaultRecord {
    /// The record at this place on the track, 0 for R0.
    Place(u16),
    /// Each record whose count area has this record number.
    Id(u8),
}

/// Where a fault is (D199 Q4).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum FaultPlace {
    /// A CKD drive's track, with the record for a count, key or data area.
    Track {
        /// The cylinder.
        cylinder: u16,
        /// The head.
        head: u16,
        /// The record; none for the home address.
        record: Option<FaultRecord>,
    },
    /// An FBA drive's block.
    Block(u64),
}

/// A fault set on a disk's medium, as its drive keeps it (D242 Q7; the
/// API's Fault).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FaultState {
    /// Its place.
    pub place: FaultPlace,
    /// Its area.
    pub area: FaultArea,
    /// Its kind.
    pub kind: FaultKind,
    /// The times it still acts; none for until it is cleared.
    pub times: Option<u32>,
    /// A correctable fault's first byte in error, from the start of the
    /// area.
    pub at: u32,
    /// A correctable fault's bits in error, from that byte on.
    pub pattern: Vec<u8>,
}

impl FaultArea {
    /// The area as `fault` takes it.
    pub const fn word(self) -> &'static str {
        match self {
            Self::HomeAddress => "ha",
            Self::Count => "count",
            Self::Key => "key",
            Self::Data => "data",
            Self::Id => "id",
        }
    }
}

impl FaultKind {
    /// The kind as `fault` takes it.
    pub const fn word(self) -> &'static str {
        match self {
            Self::Correctable => "correctable",
            Self::Temporary => "temporary",
            Self::Permanent => "permanent",
        }
    }
}

impl FaultPlace {
    /// The place as `fault` takes it after the device: `<cyl> <head>
    /// [<record> | id <hex>]`, `block <n>`.
    pub fn words(&self) -> Vec<String> {
        match *self {
            Self::Track {
                cylinder,
                head,
                record,
            } => {
                let mut words = vec![cylinder.to_string(), head.to_string()];
                match record {
                    Some(FaultRecord::Place(r)) => words.push(r.to_string()),
                    Some(FaultRecord::Id(r)) => words.extend(["id".into(), format!("{r:02X}")]),
                    None => {}
                }
                words
            }
            Self::Block(n) => vec!["block".into(), n.to_string()],
        }
    }
}

impl FaultState {
    /// The fault as `fault` sets it, its operands after the device: the
    /// place, the area, the kind, `times` if it ends, a correctable
    /// fault's `at` and `pattern`. The service element sends these words
    /// in a [`OrderKind::Fault`], so that the command's grammar is the
    /// one the CPC reads (D242 Q7).
    pub fn words(&self) -> Vec<String> {
        let mut words = self.place.words();
        words.push(self.area.word().into());
        words.push(self.kind.word().into());
        if let Some(n) = self.times {
            words.extend(["times".into(), n.to_string()]);
        }
        if self.kind == FaultKind::Correctable {
            words.extend(["at".into(), self.at.to_string(), "pattern".into()]);
            words.push(self.pattern.iter().map(|b| format!("{b:02X}")).collect());
        }
        words
    }
}

/// A CPU's state, as the operator sees it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum State {
    /// Operating.
    Operating,
    /// Operating, in an enabled wait.
    Wait,
    /// Operating, in a disabled wait.
    DisabledWait,
    /// Stopped.
    Stopped,
    /// An IPL in progress or failed.
    Load,
    /// The check-stop state (D118).
    CheckStop,
}

impl State {
    /// The state in one word: operating, wait, disabled_wait, stopped,
    /// load, check_stop.
    pub const fn word(self) -> &'static str {
        match self {
            Self::Operating => "operating",
            Self::Wait => "wait",
            Self::DisabledWait => "disabled_wait",
            Self::Stopped => "stopped",
            Self::Load => "load",
            Self::CheckStop => "check_stop",
        }
    }
}

/// A CPU in [`ReplyKind::Status`] (the API's CpuState, D218).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CpuStatus {
    /// The CPU address.
    pub cpu: u16,
    /// Its state.
    pub state: State,
    /// The current PSW.
    pub psw: [u8; 8],
    /// Who stopped it, in the stopped state.
    pub stopped_by: Option<StoppedBy>,
    /// Its rate control.
    pub rate: Rate,
    /// Its test indicator (D218 Q8), as the CPU took it.
    pub test: bool,
    /// An order's part given to it and not yet done.
    pub pending: bool,
    /// The instructions it executed since the power-on reset (the API's
    /// `instructions`, D229 step 3b). A CPC of version 1 that does not
    /// count them gives none: the member only grows the struct, as
    /// [`VERSION`] allows.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub instructions: Option<u64>,
    /// The host time in nanoseconds it spent executing since the power-on
    /// reset (D249 Q2): the host's wall time of each run of its
    /// instructions that executed one, not the time it was stopped or in
    /// the wait state. Over the interval between two replies of
    /// [`OrderKind::Status`], its difference divided by that of
    /// [`ReplyKind::Status`]'s `host_ns` is the CPU's utilization. Wall
    /// time, not the CPU time the host gave the CPU's thread: in the
    /// real-time mode the CPU timer and the TOD clock run on the host's
    /// clock, so the program's own accounting counts the time the host
    /// held the thread back as executing too, and so does this. A CPC
    /// that does not count it gives none: the member only grows the
    /// struct, as [`VERSION`] allows.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub busy_ns: Option<u64>,
    /// What it did in the step that its last stop ended (D263), while it
    /// is stopped; none where that stop ended no step. A CPC that does
    /// not report it gives none: the member only grows the struct, as
    /// [`VERSION`] allows.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub step: Option<Box<StepRecord>>,
}

/// A CPU's registers, as store status would store them.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CpuState {
    /// The CPU address.
    pub address: u16,
    /// Its state.
    pub state: State,
    /// The current PSW, in the BC mode with a zero interruption code.
    pub psw: [u8; 8],
    /// The prefix register.
    pub prefix: u32,
    /// General registers 0-15.
    pub gpr: [u32; 16],
    /// Control registers 0-15.
    pub cr: [u32; 16],
    /// Floating-point registers 0, 2, 4 and 6.
    pub fpr: [u64; 4],
    /// Floating-point registers 1, 3, 5, 7 and 8 to 15, with the basic
    /// floating-point extensions.
    pub afp: Option<[u64; 12]>,
    /// The floating-point-control register, with the binary floating
    /// point.
    pub fpc: Option<u32>,
    /// The CPU timer.
    pub cpu_timer: u64,
    /// The clock comparator.
    pub clock_comparator: u64,
    /// The TOD clock.
    pub tod: u64,
    /// The CPU identification.
    pub cpu_id: u64,
}

/// A line of sixteen bytes of storage.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct StorageLine {
    /// The address in the space shown.
    pub address: u32,
    /// The real address of a virtual one.
    pub real: Option<u32>,
    /// The absolute address.
    pub absolute: u64,
    /// The bytes; none beyond storage.
    pub bytes: Option<[u8; 16]>,
}

/// Where a display of virtual storage ended.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct StorageEnd {
    /// The virtual address.
    pub address: u32,
    /// Why it has no real address.
    pub reason: String,
}

/// The storage key of a 2K block.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct KeyLine {
    /// The block's absolute address.
    pub address: u64,
    /// The key as ISK gives it (access key, F, R, C in bits 0-6); none
    /// beyond storage.
    pub key: Option<u8>,
}

/// A piece of storage [`OrderKind::Alter`] stored, within a 2K page.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Altered {
    /// The address in the space given.
    pub address: u32,
    /// The real address of a virtual one.
    pub real: Option<u32>,
    /// The absolute address.
    pub absolute: u64,
    /// The bytes stored.
    pub count: u32,
}

// ----------------------------------------------------------------------
// Events
// ----------------------------------------------------------------------

/// What the CPC reports by itself, in the order it happened (D224 Q4).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Event {
    /// What became of a CPU.
    Cpu {
        /// The CPU address.
        cpu: u16,
        /// It runs again, or why it no longer runs.
        report: Report,
    },
    /// A CPU's part of an order, pending in its reply, is done. The
    /// [`Event::Cpu`] of a change of state the part made, a
    /// stop's end, comes before it.
    Late {
        /// The order's id.
        order: u64,
        /// The CPU address.
        cpu: u16,
    },
    /// A CPU's DIAGNOSE X'008' asks for commands: the CPU
    /// waits for [`OrderKind::Answer`].
    Diagnose {
        /// The CPU address.
        cpu: u16,
        /// The request's number on its CPU.
        id: u64,
        /// The commands, EBCDIC, separated by X'15'.
        text: Vec<u8>,
        /// The length of the response buffer, if the program gave one.
        buffer: Option<u32>,
    },
    /// What the integrated console shows its operator.
    Console {
        /// The device number.
        device: u16,
        /// What it shows.
        output: ConsoleOutput,
    },
    /// A message of the CPC for the operator: the media, the devices'
    /// notices, the connections (D220 Q14).
    Message(Message),
    /// A stop by an address compare (D242 Q8, version 3), before its
    /// message, FE0236I or FE0237I, which comes before the [`Event::Cpu`]
    /// of each CPU it stopped (D242). A trace compare's matches have
    /// none, and neither have the stops beyond those the CPC keeps
    /// between two looks (N9), which FE0236I counts.
    CompareHit(CompareHit),
}

/// A stop by an address compare (D242 Q8).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CompareHit {
    /// The compare's number, 1 to 8.
    pub compare: u8,
    /// Who made the reference.
    pub source: Source,
    /// The reference.
    pub kind: ReferenceKind,
    /// The compare's byte, in its space.
    pub address: u32,
    /// The compare's space (D242): absolute for a channel's
    /// reference; none for a CPU's where the compare was
    /// cleared before the CPC looked.
    pub space: Option<CompareSpace>,
    /// A CPU's PSW at the reference: its address is the instruction's.
    pub psw: Option<[u8; 8]>,
    /// A CPU's PSW at the stop (N7), which may differ from that at the
    /// reference; none for a channel's reference, or for a CPU that did
    /// not answer within [`BOUND`].
    pub at_stop: Option<[u8; 8]>,
    /// The CPUs the stop stops (N6): the CPU of the reference, every CPU
    /// for `stop all`, and for an io compare its CPU or every CPU.
    pub stopped: Vec<u16>,
}

/// What became of a CPU.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Report {
    /// It runs again.
    Running,
    /// It no longer runs.
    Ended(Ended),
}

/// What a CPU did in a step of the instruction-step position (D263): the
/// numbers and bytes, which the operator's side makes into text.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct StepRecord {
    /// The interruptions taken before the instruction, in their order;
    /// all of them where none was executed.
    pub before: Vec<StepInterruption>,
    /// The instruction, and after EXECUTE its target.
    pub executed: Vec<StepInstruction>,
    /// Why no instruction was executed, or why the one that was begun is
    /// not completed ([`NoInstruction::Reflected`]).
    pub none: Option<NoInstruction>,
    /// The registers the instruction used or changed, as they are to be
    /// shown: by kind, of each kind the changed ones first.
    pub registers: Vec<StepRegister>,
    /// The interruptions taken after the instruction, in their order.
    pub after: Vec<StepInterruption>,
}

/// An interruption that a CPU took in a step.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct StepInterruption {
    /// Its class.
    pub class: InterruptionClass,
    /// Its code: for an I/O interruption the I/O address, for a restart
    /// zero.
    pub code: u16,
    /// The new PSW.
    pub psw: [u8; 8],
}

/// The class of an interruption.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum InterruptionClass {
    /// Program.
    Program,
    /// Supervisor call.
    SupervisorCall,
    /// External.
    External,
    /// Input/output.
    Io,
    /// Restart.
    Restart,
}

/// An instruction that a CPU executed in a step.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct StepInstruction {
    /// Its address, that of the PSW; of the target of EXECUTE, the one
    /// that EXECUTE designates.
    pub address: u32,
    /// Its bytes, as they were executed.
    pub bytes: Vec<u8>,
    /// The CPU has the immediate-and-relative-instruction facility, which
    /// gives X'84' and X'85' another meaning than S/370's.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub relative: bool,
}

/// Why a step executed no instruction.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum NoInstruction {
    /// The CPU is in the wait state, or was at its start.
    Wait,
    /// The fetch of the instruction caused a program interruption.
    Fetch,
    /// The VM assist reflected a page fault to the virtual machine: that
    /// of the fetch, or of an operand of the instruction.
    Reflected,
    /// The CPU was stopped before it came to one.
    Stopped,
}

/// The kind of a register.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum RegisterKind {
    /// General.
    General,
    /// Control.
    Control,
    /// Floating-point.
    FloatingPoint,
}

/// A register that the instruction of a step used or changed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct StepRegister {
    /// Its kind.
    pub kind: RegisterKind,
    /// Its number.
    pub number: u8,
    /// Its value before the instruction, 32 bits of a general or a
    /// control register.
    pub before: u64,
    /// Its value after it.
    pub after: u64,
}

/// Why a CPU no longer runs.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Ended {
    /// It entered a disabled wait state.
    DisabledWait {
        /// The PSW.
        psw: [u8; 8],
    },
    /// It stopped.
    Stopped {
        /// Who stopped it: a compare's stop has had its
        /// [`Event::CompareHit`] and its message ([`Event::Message`])
        /// just before.
        by: StoppedBy,
        /// The PSW, at the instruction-step position (D218 Q6).
        psw: Option<[u8; 8]>,
        /// What the CPU did in the step that the stop ended (D263); none
        /// where it ended no step, as at a compare's stop. A CPC that does
        /// not report it gives none: the member only grows the variant, as
        /// [`VERSION`] allows.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        step: Option<Box<StepRecord>>,
    },
    /// It entered the check-stop state (D118).
    CheckStop,
    /// An instruction or function is not implemented yet.
    Unimplemented(String),
}

/// What the integrated console shows its operator.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ConsoleOutput {
    /// Text the console printed: each carrier return is a new line;
    /// `typed` for what the operator typed, as the keyboard prints it.
    Printed {
        /// The text.
        text: String,
        /// Typed by the operator.
        typed: bool,
    },
    /// A read waits for the operator (the PROCEED light on), or no longer
    /// (D224 note 4).
    Proceed(bool),
    /// The audible alarm sounded.
    Alarm,
    /// The lines and CANCELs typed ahead of the reads are this many now
    /// (version 5, draft.9): typed and not yet read, but for the input of
    /// a read that waits, as [`ConsoleState::typed_ahead`] counts them.
    /// Sent when the count changes.
    TypedAhead(u16),
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_message_shows_its_identifier_and_indents_its_lines() {
        let m = Message::warning(231, "first\nsecond");
        assert_eq!(m.id(), "FE0231W");
        assert_eq!(m.to_string(), "FE0231W first\n        second");
    }

    #[test]
    fn the_state_words() {
        assert_eq!(State::DisabledWait.word(), "disabled_wait");
        assert_eq!(State::CheckStop.word(), "check_stop");
    }
}
