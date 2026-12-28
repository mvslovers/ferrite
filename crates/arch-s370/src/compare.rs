//! Address compare and the rate control, the manual controls of
//! GA22-7000-10 chapter 12 (pp. 12-1 to 12-6), as D218 decided
//! them.
//!
//! The configuration keeps the compares, up to [`COMPARES`] (one control
//! per configuration suffices, p. 12-6; a model may have more settings,
//! p. 12-1), the rate control of each CPU, and the trace of the matches
//! that go on. A change is an order to every CPU (the order `TESTS`): at
//! its next interruption point each takes a copy of what applies to it
//! (`Local`) and begins a new generation of the storage keys, which
//! puts its caches of instructions and accesses in use anew, without the
//! entries made before, so that a reference the compares look at is not
//! answered by them. A compare thus applies to a CPU from its next
//! interruption point after the change, and to a stopped CPU from its
//! next start, or its load. A CPU made after a change has it from the
//! start.
//! Nothing on the paths of instructions that run reads the
//! configuration's set.
//!
//! The channel programs run on the CPUs' threads (START I/O, the load,
//! the devices a CPU polls): a CPU's copy has every io compare, whatever
//! CPU it names, for the channel's references to be compared with
//! (`Local::io`). An io compare's CPU is the one that a stop stops (D218
//! Q4), not one whose references it compares.
//!
//! A CPU at instruction step makes steps instead of runs. One with
//! instruction compares compares each instruction's address after the
//! interruptions it takes and before the fetch, in a step or in a run (a
//! run then takes its observed path, as with the signal log's ring, and
//! leaves an I/O instruction to the step); a stop leaves the CPU stopped
//! before the instruction, with [`crate::Step::Compared`]. Its next start
//! executes that instruction without comparing it again (N123 (4)),
//! whatever compares are set meanwhile; an instruction at another
//! address first drops the exemption.
//!
//! A CPU with storage compares (fetch, store, any) compares each operand
//! reference its instructions make, over the bytes it references: a
//! fetch, a store, or an update, which is a fetch and then a store
//! (GA22-7000-10, p. 5-28). A byte is taken as the instruction gives it,
//! as its real address (the absolute one with the prefixing undone), or
//! as its absolute address. The CPU's cache of accesses makes no entry
//! for a 2K block that has a compared byte, so that each reference there
//! takes a checked path, which compares it; its runs take the observed
//! path. CLC, TR and TRT then take their paths byte by byte, so that a
//! byte compared is one referenced. A stop comes at the end of the
//! instruction, after the interruption it may cause (Q4 (b)); MOVE LONG
//! and COMPARE LOGICAL LONG end after the unit of operation that
//! matched, with the PSW at the instruction, and the next start goes on
//! from there. The PSW of a trace entry or a stop has the instruction's
//! address.
//!
//! The implicit references are compared too (Q2): an interruption's
//! stores (its codes, the old PSW) and the fetch of its new PSW, the
//! fetch of the CAW by START I/O, the CSW stored, store status. Their
//! logical address is their real one (a model choice: they are made to
//! real storage whatever the translation mode). An instruction's
//! interruption is a part of it; one taken between instructions stops
//! the CPU after it, before the next instruction, the stop's PSW with
//! the address from before it. Store status, made while the CPU is
//! stopped, counts and traces, and its stop all stops the others.
//!
//! The interval timer's update at real location 80 is an implicit
//! update, a fetch and a store of its word between instructions (N123
//! (15)): a stop comes before the next instruction, and in the wait state
//! before the interruption the update may bring. A DAS trace entry's
//! references are implicit ones made in the address space of the
//! instruction, at their logical addresses (N123 (16)). An operand that
//! an instruction designates by its real address (IPTE's page-table
//! entry, TEST BLOCK's block, DIAGNOSE X'008''s text and response) has
//! its real address for its logical one (N123 (14)). The assists'
//! references, the tables of CP and of the virtual machine they read
//! among them, are implicit references to real storage (N123 (17)).
//! The fetches of the segment and page tables by DAT and of the DAS
//! tables never match (N123 (2), (16)).
//!
//! The rate control at instruction step (p. 12-4, N123 (18)): a start
//! marks the CPU started (`Local::started`), and its next interruption
//! point, with the rate control taken there, begins a step
//! (`Local::stepping`); in the wait state the CPU only takes the pending
//! interruptions and stops. In a step the CPU takes the pending
//! interruptions, executes one instruction, and stops after the
//! interruptions pending then. A restart of a stopped CPU begins a step
//! too; a load at instruction step ends in the stopped state.
//!
//! Every stop, a CPU's and a channel's, is kept for the console's message
//! until it takes them ([`Configuration::stops`]), up to [`STOPS`]; the
//! later ones are counted. The stopping does not depend on the list.

use std::cell::Cell;
use std::collections::VecDeque;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};

use ferrite_mem::{KEY_BLOCK, MainStorage};

use crate::display::real_of_virtual;
use crate::mp::Configuration;
use crate::{Cpu, Psw, RateControl, RunState};

/// The compares a configuration can have at once (D218 Q1).
pub const COMPARES: usize = 8;

/// The entries the trace keeps, the oldest dropped first (D218 Q5).
pub const TRACE_ENTRIES: usize = 20_000;

/// What a compare matches (D218 Q2).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reference {
    /// The fetch of an instruction's first byte; not the target of
    /// EXECUTE.
    Instruction,
    /// An operand store, and the stores of an interruption, of store
    /// status and of the CSW.
    Store,
    /// An operand fetch, and the fetches of a new PSW and of the CAW; not
    /// the fetch of instructions.
    Fetch,
    /// Any of the three.
    Any,
    /// A channel's transfer of data either way, and its fetch of CCWs and
    /// IDAWs.
    Io,
}

/// How a compare's address is taken (D218 Q3).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Space {
    /// Virtual where DAT is on, real where it is off.
    Logical,
    /// Before prefixing.
    Real,
    /// After prefixing; the only one of [`Reference::Io`].
    Absolute,
}

/// What a match does (D218 Q5).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    /// The CPU that made the reference stops, as by its stop key.
    Stop,
    /// Every CPU of the configuration stops.
    StopAll,
    /// The CPU goes on; the match is an entry of the trace.
    Trace,
}

/// One address compare (D218 Q1).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Compare {
    /// The references it compares.
    pub reference: Reference,
    /// The byte's address.
    pub address: u32,
    /// How the address is taken.
    pub space: Space,
    /// What a match does.
    pub action: Action,
    /// The CPU whose references it compares, or all; for
    /// [`Reference::Io`], the CPU that [`Action::Stop`] stops, or all
    /// (D218 Q4).
    pub cpu: Option<u16>,
}

impl Compare {
    /// Whether it compares the references of the CPU at `cpu`: never
    /// for an io compare, which compares the channels' references.
    pub fn applies_to(&self, cpu: u16) -> bool {
        self.reference != Reference::Io && self.names(cpu)
    }

    /// Whether it names the CPU at `cpu`, or all: the CPUs whose test
    /// indicator it lights (D218 Q8), and those an io compare's stop
    /// stops.
    pub fn names(&self, cpu: u16) -> bool {
        self.cpu.is_none_or(|c| c == cpu)
    }
}

/// Why a compare or a rate is refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CompareError {
    /// The configuration has [`COMPARES`] already.
    Full,
    /// An instruction begins on an even address.
    OddInstructionAddress,
    /// A channel's references are compared by absolute address only.
    IoNotAbsolute,
    /// The configuration has no CPU at this address.
    NoSuchCpu(u16),
}

impl std::fmt::Display for CompareError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Full => write!(f, "the configuration has {COMPARES} compares already"),
            Self::OddInstructionAddress => f.write_str("an instruction's address is even"),
            Self::IoNotAbsolute => {
                f.write_str("a channel's references are compared by absolute address")
            }
            Self::NoSuchCpu(cpu) => write!(f, "the configuration has no CPU {cpu:X}"),
        }
    }
}

impl std::error::Error for CompareError {}

/// Who made a reference of the trace.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    /// The CPU at this address.
    Cpu(u16),
    /// The channel, for the device at the I/O address `address` of the
    /// channel set `set` (the console's `0C0`, `1:0C0`).
    Device {
        /// The channel set.
        set: u16,
        /// The I/O address.
        address: u16,
    },
}

/// The reference that matched, by its kind.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Referenced {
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

/// A match of a compare whose action is [`Action::Trace`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TraceEntry {
    /// The order of the matches in the configuration, over all CPUs and
    /// channels.
    pub sequence: u64,
    /// The compare's number, 1 to [`COMPARES`].
    pub compare: usize,
    /// Who made the reference.
    pub source: Source,
    /// The reference, by its kind.
    pub referenced: Referenced,
    /// The compare's byte, in [`Self::space`].
    pub address: u32,
    /// The compare's space at the match, in which `address` is: the
    /// SE's trace shows it (D218 Q3); [`Space::Absolute`] for a
    /// channel's reference.
    pub space: Space,
    /// A CPU's PSW at the reference: its address is that of the
    /// instruction.
    pub psw: Option<Psw>,
    /// A CPU's general registers at the reference.
    pub gprs: Option<[u32; 16]>,
}

/// A match that stopped the CPU that made the reference (D218 Q4, Q5),
/// as [`Step::Compared`] reports it; the CPU is in the stopped state.
///
/// [`Step::Compared`]: crate::cpu::Step::Compared
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Matched {
    /// The compare's number, 1 to [`COMPARES`].
    pub compare: usize,
    /// The reference, by its kind.
    pub referenced: Referenced,
    /// The compare's byte, in its space.
    pub address: u32,
    /// The PSW at the reference: for an instruction, its address is the
    /// instruction's, which is the next to be executed.
    pub psw: Psw,
}

/// A match whose action stops CPUs (D218 Q4, Q5), for the console's
/// message: a CPU's reference, which stopped that CPU (and reports it as
/// [`Step::Compared`] too), or a channel's, whose CPUs stop by an order,
/// as by SIGNAL PROCESSOR, and know nothing of the match.
///
/// [`Step::Compared`]: crate::cpu::Step::Compared
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Stop {
    /// The compare's number, 1 to [`COMPARES`].
    pub compare: usize,
    /// The CPU that made the reference, or the device whose channel
    /// program made it.
    pub source: Source,
    /// The reference, by its kind.
    pub referenced: Referenced,
    /// The compare's byte, in its space.
    pub address: u32,
    /// A CPU's PSW at the reference: its address is that of the
    /// instruction. None for a device.
    pub psw: Option<Psw>,
}

/// The stops since the console last took them ([`Configuration::stops`]).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Stops {
    /// The first [`STOPS`] of them, oldest first.
    pub kept: Vec<Stop>,
    /// The later ones, which were not kept; each CPU stopped all the
    /// same, and each compare counted them.
    pub dropped: u64,
}

/// The stops kept until the console takes them.
pub const STOPS: usize = 64;

/// The configuration's compares, rates and trace.
pub(crate) struct Tests {
    set: Mutex<Set>,
    /// The matches of each compare since it was set, by number - 1.
    hits: [AtomicU64; COMPARES],
    /// The next entry's number in the trace.
    sequence: AtomicU64,
    trace: Mutex<VecDeque<TraceEntry>>,
    stops: Mutex<Stops>,
}

struct Set {
    compares: [Option<Compare>; COMPARES],
    /// By CPU address (D218 Q6, p. 12-4).
    rates: Box<[RateControl]>,
}

impl Tests {
    pub(crate) fn new(cpus: u16) -> Self {
        Self {
            set: Mutex::new(Set {
                compares: [None; COMPARES],
                rates: vec![RateControl::Process; usize::from(cpus)].into_boxed_slice(),
            }),
            hits: std::array::from_fn(|_| AtomicU64::new(0)),
            sequence: AtomicU64::new(0),
            trace: Mutex::new(VecDeque::new()),
            stops: Mutex::new(Stops::default()),
        }
    }

    fn set(&self) -> std::sync::MutexGuard<'_, Set> {
        self.set
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }
}

/// What applies to a CPU, its copy of the configuration's ([`Tests`]),
/// taken at an interruption point.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Local {
    /// The compares that apply to the CPU's references, with their
    /// numbers.
    pub(crate) compares: Vec<(usize, Compare)>,
    /// Every io compare, whatever CPU it names, as its number and its
    /// absolute address: the channel programs the CPU runs are compared
    /// with them.
    pub(crate) io: Vec<(usize, u32)>,
    pub(crate) rate: RateControl,
    /// The address of the instruction before which a compare stopped the
    /// CPU: the next start executes it without its matching again
    /// (N123 (4)). The CPU's next instruction drops it, wherever it is.
    pub(crate) skip: Option<u32>,
    /// Whether a compare of operand fetches or stores applies to the CPU:
    /// its accesses are then compared, and its runs take their observed
    /// path.
    pub(crate) storage: bool,
    /// The address of the instruction whose references are compared, for
    /// the PSW at the reference; set before each instruction where
    /// [`Self::storage`].
    pub(crate) at: u32,
    /// A storage compare's match that stops the CPU at the end of the
    /// instruction, or of its unit of operation (D218 Q4 (b)): the first
    /// of the instruction.
    pub(crate) matched: Cell<Option<Matched>>,
    /// The CPU left the stopped state by a start function since its last
    /// interruption point: there, with the rate control taken by then,
    /// it begins a step where that is at instruction step (D218 Q6,
    /// N123 (9)).
    pub(crate) started: bool,
    /// The CPU is in a step of the instruction-step position (p. 12-4):
    /// it executes one instruction, or one unit of operation of an
    /// interruptible one, and then stops after the pending allowed
    /// interruptions (N123 (18)). Set anew wherever the CPU leaves the
    /// stopped state: by a start, a restart, a load.
    pub(crate) stepping: bool,
    /// The record of the step, in progress or complete (D263).
    pub(crate) record: crate::stepped::Steps,
}

/// How an instruction uses the storage of an operand that it has
/// checked, for the storage compares (D218 Q2).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Used {
    /// Fetched.
    Fetch,
    /// Stored.
    Store,
    /// Fetched and then stored ("Storage-Operand Update References",
    /// GA22-7000-10, p. 5-28): a fetch and a store as the compares see
    /// it.
    Update,
    /// Checked for a fetch, or for a store if `true`, and not yet
    /// referenced: the reference comes later, or not at all.
    Check(bool),
}

impl Used {
    /// A fetch, or a store where `store`.
    pub(crate) fn of(store: bool) -> Self {
        if store { Self::Store } else { Self::Fetch }
    }

    /// Whether the operand is checked for a store.
    pub(crate) fn stores(self) -> bool {
        matches!(self, Self::Store | Self::Update | Self::Check(true))
    }

    /// The references it makes, in their order.
    fn references(self) -> &'static [Referenced] {
        match self {
            Self::Fetch => &[Referenced::Fetch],
            Self::Store => &[Referenced::Store],
            Self::Update => &[Referenced::Fetch, Referenced::Store],
            Self::Check(_) => &[],
        }
    }
}

impl Local {
    /// Whether the CPU steps instead of running: its rate control is at
    /// instruction step.
    pub(crate) fn steps(&self) -> bool {
        self.rate == RateControl::InstructionStep
    }

    /// Whether a compare of instruction fetches applies to the CPU: its
    /// runs then compare each instruction before it.
    pub(crate) fn instructions(&self) -> bool {
        self.compares
            .iter()
            .any(|(_, c)| matches!(c.reference, Reference::Instruction | Reference::Any))
    }
}

impl Reference {
    /// Whether a compare of these references compares the storage
    /// reference `referenced` of a CPU.
    fn compares(self, referenced: Referenced) -> bool {
        match self {
            Self::Any => true,
            Self::Fetch => matches!(referenced, Referenced::Fetch | Referenced::ImplicitFetch),
            Self::Store => matches!(referenced, Referenced::Store | Referenced::ImplicitStore),
            Self::Instruction | Self::Io => false,
        }
    }

    /// Whether it compares a CPU's operand or implicit references.
    fn storage(self) -> bool {
        matches!(self, Self::Fetch | Self::Store | Self::Any)
    }
}

impl Configuration {
    /// Sets a compare in the first number free, which it returns: the
    /// numbers are 1 to [`COMPARES`], as the operator sees them. Each CPU
    /// it may apply to takes it at its next interruption point.
    pub fn set_compare(&self, compare: Compare) -> Result<usize, CompareError> {
        if let Some(cpu) = compare.cpu
            && cpu >= self.cpus()
        {
            return Err(CompareError::NoSuchCpu(cpu));
        }
        match compare.reference {
            Reference::Instruction if compare.address & 1 != 0 => {
                return Err(CompareError::OddInstructionAddress);
            }
            Reference::Io if compare.space != Space::Absolute => {
                return Err(CompareError::IoNotAbsolute);
            }
            _ => {}
        }
        let n = {
            let mut set = self.tests().set();
            let n = set
                .compares
                .iter()
                .position(Option::is_none)
                .ok_or(CompareError::Full)?;
            set.compares[n] = Some(compare);
            self.tests().hits[n].store(0, Ordering::Relaxed);
            n + 1
        };
        self.tests_changed();
        Ok(n)
    }

    /// Removes the compare `n`, or all where `None`; a number without one
    /// is no error.
    pub fn clear_compare(&self, n: Option<usize>) {
        {
            let mut set = self.tests().set();
            match n {
                Some(n) => {
                    if let Some(c) = n.checked_sub(1).and_then(|i| set.compares.get_mut(i)) {
                        *c = None;
                    }
                }
                None => set.compares = [None; COMPARES],
            }
        }
        self.tests_changed();
    }

    /// The matches of the compare `n` since it was set; 0 for a number
    /// without one.
    pub fn hits(&self, n: usize) -> u64 {
        let set = self.tests().set();
        match n.checked_sub(1).and_then(|i| set.compares.get(i)) {
            Some(Some(_)) => self.tests().hits[n - 1].load(Ordering::Relaxed),
            _ => 0,
        }
    }

    /// The compares set, by number.
    pub fn compares(&self) -> Vec<(usize, Compare)> {
        let set = self.tests().set();
        set.compares
            .iter()
            .enumerate()
            .filter_map(|(n, c)| c.map(|c| (n + 1, c)))
            .collect()
    }

    /// Sets the rate control of the CPU at `cpu`, or of all. A CPU takes
    /// it at its next interruption point.
    pub fn set_rate(&self, cpu: Option<u16>, rate: RateControl) -> Result<(), CompareError> {
        {
            let mut set = self.tests().set();
            match cpu {
                Some(cpu) => {
                    *set.rates
                        .get_mut(usize::from(cpu))
                        .ok_or(CompareError::NoSuchCpu(cpu))? = rate;
                }
                None => set.rates.fill(rate),
            }
        }
        self.tests_changed();
        Ok(())
    }

    /// The rate control of the CPU at `cpu`.
    pub fn rate(&self, cpu: u16) -> RateControl {
        self.tests()
            .set()
            .rates
            .get(usize::from(cpu))
            .copied()
            .unwrap_or_default()
    }

    /// The test indicator of the CPU at `cpu` (D218 Q8, pp. 12-5, 12-6): a
    /// compare names it (one that compares its references, or an io
    /// compare that stops it), or its rate control is at instruction
    /// step.
    pub fn test_indicator(&self, cpu: u16) -> bool {
        let set = self.tests().set();
        set.compares.iter().flatten().any(|c| c.names(cpu))
            || set.rates.get(usize::from(cpu)) == Some(&RateControl::InstructionStep)
    }

    /// The stops since the last call, a CPU's and a channel's (D218 Q5's
    /// message).
    pub fn stops(&self) -> Stops {
        std::mem::take(
            &mut *self
                .tests()
                .stops
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner),
        )
    }

    /// Keeps a stop for the console, or counts it where [`STOPS`] are
    /// kept already.
    fn keep_stop(&self, stop: Stop) {
        let mut stops = self
            .tests()
            .stops
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if stops.kept.len() < STOPS {
            stops.kept.push(stop);
        } else {
            stops.dropped += 1;
        }
    }

    /// The trace, oldest first: its last `last` entries, or all.
    pub fn trace(&self, last: Option<usize>) -> Vec<TraceEntry> {
        let trace = self
            .tests()
            .trace
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let skip = last.map_or(0, |n| trace.len().saturating_sub(n));
        trace.iter().skip(skip).cloned().collect()
    }

    /// What applies to the CPU at `cpu` now.
    pub(crate) fn tests_of(&self, cpu: u16) -> Local {
        let set = self.tests().set();
        let compares: Vec<(usize, Compare)> = set
            .compares
            .iter()
            .enumerate()
            .filter_map(|(n, c)| c.filter(|c| c.applies_to(cpu)).map(|c| (n + 1, c)))
            .collect();
        Local {
            storage: compares.iter().any(|(_, c)| c.reference.storage()),
            compares,
            io: set
                .compares
                .iter()
                .enumerate()
                .filter_map(|(n, c)| {
                    c.filter(|c| c.reference == Reference::Io)
                        .map(|c| (n + 1, c.address))
                })
                .collect(),
            rate: set.rates.get(usize::from(cpu)).copied().unwrap_or_default(),
            skip: None,
            at: 0,
            matched: Cell::new(None),
            started: false,
            stepping: false,
            record: crate::stepped::Steps::default(),
        }
    }

    /// A channel's reference matched the io compare `n` at its byte
    /// `address` (D218 Q2, Q4 (b), Q5): for [`Action::Trace`] an entry of
    /// the trace, without a PSW and registers; for [`Action::Stop`] the
    /// stop of the CPU the compare names, or of every CPU where it names
    /// none, and for [`Action::StopAll`] of every CPU. A CPU stops as by
    /// SIGNAL PROCESSOR stop, at its next interruption point: the end of
    /// its current instruction, the START I/O whose channel program made
    /// the reference included; the console finds the match among
    /// [`Self::stops`]. Nothing where the compare is no longer set as
    /// the CPU's copy had it (cleared or set anew since).
    pub(crate) fn io_matched(
        &self,
        n: usize,
        source: Source,
        referenced: Referenced,
        address: u32,
    ) {
        let tests = self.tests();
        let compare = {
            let set = tests.set();
            match n.checked_sub(1).and_then(|i| set.compares.get(i)) {
                Some(&Some(c)) if c.reference == Reference::Io && c.address == address => c,
                _ => return,
            }
        };
        tests.hits[n - 1].fetch_add(1, Ordering::Relaxed);
        let stops = match compare.action {
            Action::Trace => {
                self.trace_match(TraceEntry {
                    sequence: 0,
                    compare: n,
                    source,
                    referenced,
                    address,
                    space: compare.space,
                    psw: None,
                    gprs: None,
                });
                return;
            }
            Action::Stop => compare.cpu,
            Action::StopAll => None,
        };
        for cpu in (0..self.cpus()).filter(|&cpu| stops.is_none_or(|c| c == cpu)) {
            self.post(cpu, crate::mp::order::STOP);
        }
        self.keep_stop(Stop {
            compare: n,
            source,
            referenced,
            address,
            psw: None,
        });
    }

    /// Counts a match of the compare `n` where it is still set as `c`.
    fn count_hit(&self, n: usize, c: &Compare) {
        let tests = self.tests();
        if tests.set().compares.get(n - 1) == Some(&Some(*c)) {
            tests.hits[n - 1].fetch_add(1, Ordering::Relaxed);
        }
    }

    /// Every CPU but the one at `me` stops, as by SIGNAL PROCESSOR stop.
    fn stop_others(&self, me: u16) {
        for cpu in (0..self.cpus()).filter(|&cpu| cpu != me) {
            self.post(cpu, crate::mp::order::STOP);
        }
    }

    /// Writes an entry of the trace, numbered in the configuration's
    /// order of matches; the oldest goes where the trace is full.
    pub(crate) fn trace_match(&self, mut entry: TraceEntry) {
        let tests = self.tests();
        let mut trace = tests
            .trace
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        // Numbered under the lock, so that the trace is in its order.
        entry.sequence = tests.sequence.fetch_add(1, Ordering::Relaxed);
        if trace.len() == TRACE_ENTRIES {
            trace.pop_front();
        }
        trace.push_back(entry);
    }

    /// Every CPU takes what applies to it now at its next interruption
    /// point.
    fn tests_changed(&self) {
        for cpu in 0..self.cpus() {
            self.post(cpu, crate::mp::order::TESTS);
        }
    }
}

impl Cpu {
    /// The address of the instruction at `ia` in `space` (D218 Q3): `ia`
    /// itself; the real address through the primary space's tables where
    /// DAT is on, translated without side effects; the absolute address
    /// after prefixing. None where it does not translate: no byte of the
    /// instruction is fetched, and nothing matches.
    fn instruction_in(&self, mem: &MainStorage, ia: u32, space: Space) -> Option<u32> {
        if space == Space::Logical {
            return Some(ia);
        }
        let real = if self.psw.dat() {
            real_of_virtual(
                mem,
                self.cr[0],
                self.cr[1],
                self.prefix,
                ia,
                self.extended_real(),
            )
            .ok()?
        } else {
            ia
        };
        Some(match space {
            Space::Real => real,
            _ => crate::cpu::prefixed(self.prefix, real) as u32,
        })
    }

    /// The instruction compares at the instruction the CPU is to fetch
    /// next, at `ia`, after the interruptions it takes before it (D218 Q2,
    /// Q4 (a), Q5), in a step or in a run: each one whose byte is the
    /// instruction's first, in its space, writes a trace entry or stops
    /// the CPU before the instruction; stop all stops every other CPU too,
    /// as by SIGNAL PROCESSOR stop. The match that stopped it, if one did,
    /// also kept for the console ([`Configuration::stops`]).
    /// The target of EXECUTE is not fetched as an instruction, and is not
    /// compared (N123 (1)).
    pub(crate) fn instruction_compares(&mut self, mem: &MainStorage, ia: u32) -> Option<Matched> {
        if self.tests.skip.take() == Some(ia) {
            return None;
        }
        let mut stopped = None;
        for k in 0..self.tests.compares.len() {
            let (n, c) = self.tests.compares[k];
            if !matches!(c.reference, Reference::Instruction | Reference::Any)
                || self.instruction_in(mem, ia, c.space) != Some(c.address)
            {
                continue;
            }
            self.config.count_hit(n, &c);
            match c.action {
                Action::Trace => self.config.trace_match(TraceEntry {
                    sequence: 0,
                    compare: n,
                    source: Source::Cpu(self.cpu_address),
                    referenced: Referenced::Instruction,
                    address: c.address,
                    space: c.space,
                    psw: Some(self.psw),
                    gprs: Some(*self.gpr),
                }),
                Action::Stop | Action::StopAll => {
                    if c.action == Action::StopAll {
                        self.config.stop_others(self.cpu_address);
                    }
                    stopped.get_or_insert(Matched {
                        compare: n,
                        referenced: Referenced::Instruction,
                        address: c.address,
                        psw: self.psw,
                    });
                }
            }
        }
        let matched = stopped?;
        self.stop_matched(matched);
        self.tests.skip = Some(ia);
        Some(matched)
    }

    /// A compare stopped the CPU: it is in the stopped state, and the
    /// stop is kept for the console.
    fn stop_matched(&mut self, matched: Matched) {
        self.config.keep_stop(Stop {
            compare: matched.compare,
            source: Source::Cpu(self.cpu_address),
            referenced: matched.referenced,
            address: matched.address,
            psw: Some(matched.psw),
        });
        // Not a step's stop: a step that it ends has no record (D263).
        self.tests.record.begin(false);
        self.state = RunState::Stopped;
    }

    /// The storage compares' match that stops the CPU at the end of the
    /// instruction just executed, or of its unit of operation, if one
    /// matched (D218 Q4 (b)): the CPU is stopped, after the interruption
    /// that the instruction may have caused.
    pub(crate) fn storage_stopped(&mut self) -> Option<Matched> {
        let matched = self.tests.matched.take()?;
        self.stop_matched(matched);
        Some(matched)
    }

    /// The first byte of a reference to the `len` bytes at the logical
    /// address `logical`, all in one 2K block, whose first byte is at the
    /// absolute address `abs`, as the space `space` has it: the real
    /// address is that of the absolute address by prefixing, which is its
    /// own inverse (p. 3-12), and is the logical one where DAT is off.
    fn reference_in(&self, logical: u32, abs: u64, space: Space) -> u64 {
        match space {
            Space::Logical => u64::from(logical),
            Space::Real => crate::cpu::prefixed(self.prefix, abs as u32),
            Space::Absolute => abs,
        }
    }

    /// The CPU's storage reference `referenced` to the `len` bytes at the
    /// logical address `logical`, all in one 2K block, the first at the
    /// absolute address `abs`, made by the instruction at
    /// [`Local::at`] (D218 Q2, Q4 (b), Q5): each storage compare of the
    /// reference whose byte is one of them, in its space, writes a trace
    /// entry, or stops the CPU at the end of the instruction (the first
    /// such match), stop all every other CPU at once, as by SIGNAL
    /// PROCESSOR stop. Nothing without storage compares.
    #[inline]
    pub(crate) fn storage_reference(
        &self,
        logical: u32,
        abs: u64,
        len: u32,
        referenced: Referenced,
    ) {
        if self.tests.storage && len != 0 {
            self.storage_compares(logical, abs, len, referenced);
        }
    }

    /// The references that `used` makes to the `len` bytes at the logical
    /// address `logical`, in one 2K block, the first at the absolute
    /// address `abs` ([`Self::storage_reference`]).
    #[inline]
    pub(crate) fn operand_referenced(&self, logical: u32, abs: u64, len: u32, used: Used) {
        if self.tests.storage && len != 0 {
            for &referenced in used.references() {
                self.storage_compares(logical, abs, len, referenced);
            }
        }
    }

    /// The references that `used` makes to the storage of `e`, at the
    /// logical address `logical` ([`Self::storage_reference`]).
    #[inline]
    pub(crate) fn extent_referenced(&self, logical: u32, e: &crate::cpu::Extent, used: Used) {
        if !self.tests.storage {
            return;
        }
        let mut at = logical;
        for (abs, n) in e.parts() {
            for &referenced in used.references() {
                self.storage_compares(at, abs, n, referenced);
            }
            at = at.wrapping_add(n) & crate::cpu::ADDR_MASK;
        }
    }

    /// The CPU's implicit reference `referenced` to the `len` bytes at
    /// the absolute address `abs`: of an interruption, the CAW, the CSW
    /// (D218 Q2) or an assist (N123 (17)), made at [`Local::at`]. Model
    /// choice: its logical address is its real one, as with DAT off, for
    /// it is a reference to real storage whatever the translation mode.
    #[inline]
    pub(crate) fn implicit_referenced(&self, abs: u64, len: usize, referenced: Referenced) {
        if self.tests.storage && len != 0 {
            self.implicit_compares(abs, len as u64, referenced, self.tests.at);
        }
    }

    /// The stores of store status to the `len` bytes at the absolute
    /// address `abs` ([`Self::implicit_referenced`]), made between
    /// instructions: their PSW is the CPU's.
    #[inline]
    pub(crate) fn status_referenced(&self, abs: u64, len: usize) {
        if self.tests.storage && len != 0 {
            let at = self.psw.address;
            self.implicit_compares(abs, len as u64, Referenced::ImplicitStore, at);
        }
    }

    /// The references that `used` makes to an operand of `len` bytes
    /// that the instruction designates by its real address, the first at
    /// the absolute address `abs` ([`Self::storage_reference`]). Model
    /// choice: its logical address is its real one (N123 (14)).
    #[inline]
    pub(crate) fn real_referenced(&self, abs: u64, len: usize, used: Used) {
        if self.tests.storage && len != 0 {
            for &referenced in used.references() {
                self.implicit_compares(abs, len as u64, referenced, self.tests.at);
            }
        }
    }

    /// The interval timer's update of its word at the absolute address
    /// `abs`, a fetch and then a store (N123 (15)), made between
    /// instructions: their PSW is the CPU's.
    #[inline]
    pub(crate) fn timer_referenced(&self, abs: u64) {
        if self.tests.storage {
            let at = self.psw.address;
            self.implicit_compares(abs, 4, Referenced::ImplicitFetch, at);
            self.implicit_compares(abs, 4, Referenced::ImplicitStore, at);
        }
    }

    #[cold]
    #[inline(never)]
    fn implicit_compares(&self, abs: u64, len: u64, referenced: Referenced, at: u32) {
        let end = abs + len;
        let mut from = abs;
        while from < end {
            let to = ((from | (KEY_BLOCK - 1)) + 1).min(end);
            let real = crate::cpu::prefixed(self.prefix, from as u32) as u32;
            self.compares_at(real, from, (to - from) as u32, referenced, at);
            from = to;
        }
    }

    #[cold]
    #[inline(never)]
    fn storage_compares(&self, logical: u32, abs: u64, len: u32, referenced: Referenced) {
        self.compares_at(logical, abs, len, referenced, self.tests.at);
    }

    /// Each storage compare of a reference, as [`Self::storage_reference`]
    /// has it, the PSW of its match with the address `at`. A stop is
    /// taken only where the CPU is operating: a stopped one (store
    /// status) stays as it is.
    fn compares_at(&self, logical: u32, abs: u64, len: u32, referenced: Referenced, at: u32) {
        for &(n, c) in &self.tests.compares {
            if !c.reference.compares(referenced)
                || u64::from(c.address).wrapping_sub(self.reference_in(logical, abs, c.space))
                    >= u64::from(len)
            {
                continue;
            }
            self.config.count_hit(n, &c);
            let mut psw = self.psw;
            psw.address = at;
            match c.action {
                Action::Trace => self.config.trace_match(TraceEntry {
                    sequence: 0,
                    compare: n,
                    source: Source::Cpu(self.cpu_address),
                    referenced,
                    address: c.address,
                    space: c.space,
                    psw: Some(psw),
                    gprs: Some(*self.gpr),
                }),
                Action::Stop | Action::StopAll => {
                    if c.action == Action::StopAll {
                        self.config.stop_others(self.cpu_address);
                    }
                    if self.state == RunState::Operating && self.tests.matched.get().is_none() {
                        self.tests.matched.set(Some(Matched {
                            compare: n,
                            referenced,
                            address: c.address,
                            psw,
                        }));
                    }
                }
            }
        }
    }

    /// The offset in the reference of [`Self::storage_reference`] of the
    /// first byte that a compare matches whose action stops: where an
    /// interruptible instruction's unit of operation ends for it.
    /// Nothing is recorded.
    pub(crate) fn storage_stop_at(
        &self,
        logical: u32,
        abs: u64,
        len: u32,
        referenced: Referenced,
    ) -> Option<u32> {
        if !self.tests.storage {
            return None;
        }
        self.tests
            .compares
            .iter()
            .filter(|(_, c)| c.action != Action::Trace && c.reference.compares(referenced))
            .filter_map(|(_, c)| {
                let k = u64::from(c.address).wrapping_sub(self.reference_in(logical, abs, c.space));
                (k < u64::from(len)).then_some(k as u32)
            })
            .min()
    }

    /// Whether a storage compare's byte is in the 2K block of the logical
    /// address `logical`, whose absolute address is `abs`, in its space:
    /// the access cache makes no entry for the block, so that each
    /// reference to it is compared.
    pub(crate) fn storage_compared(&self, logical: u32, abs: u64) -> bool {
        self.tests.storage
            && self.tests.compares.iter().any(|(_, c)| {
                c.reference.storage()
                    && u64::from(c.address) >> 11 == self.reference_in(logical, abs, c.space) >> 11
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Step;

    fn compare(reference: Reference, address: u32, space: Space) -> Compare {
        Compare {
            reference,
            address,
            space,
            action: Action::Stop,
            cpu: None,
        }
    }

    #[test]
    fn compares_take_the_first_number_free_up_to_eight() {
        let config = Configuration::new(2);
        let c = compare(Reference::Store, 0x1000, Space::Logical);
        for n in 1..=COMPARES {
            assert_eq!(config.set_compare(c), Ok(n));
        }
        assert_eq!(config.set_compare(c), Err(CompareError::Full));
        config.clear_compare(Some(4));
        config.clear_compare(Some(0));
        config.clear_compare(Some(COMPARES + 1));
        assert_eq!(config.compares().len(), COMPARES - 1);
        assert_eq!(config.set_compare(c), Ok(4));
        config.clear_compare(None);
        assert!(config.compares().is_empty());
    }

    #[test]
    fn a_compare_is_refused_where_the_manual_has_no_such_one() {
        let config = Configuration::new(2);
        let mut c = compare(Reference::Instruction, 0x1001, Space::Logical);
        assert_eq!(
            config.set_compare(c),
            Err(CompareError::OddInstructionAddress)
        );
        c = compare(Reference::Io, 0x1000, Space::Real);
        assert_eq!(config.set_compare(c), Err(CompareError::IoNotAbsolute));
        c = compare(Reference::Fetch, 0x1001, Space::Logical);
        c.cpu = Some(2);
        assert_eq!(config.set_compare(c), Err(CompareError::NoSuchCpu(2)));
        c.cpu = Some(1);
        assert_eq!(config.set_compare(c), Ok(1));
        assert_eq!(
            config.set_rate(Some(2), RateControl::InstructionStep),
            Err(CompareError::NoSuchCpu(2))
        );
    }

    #[test]
    fn a_cpu_has_the_compares_for_it_and_its_rate() {
        let config = Configuration::new(2);
        let mut c = compare(Reference::Any, 0x2000, Space::Real);
        c.cpu = Some(1);
        config.set_compare(c).unwrap();
        assert!(!config.test_indicator(0));
        assert!(config.test_indicator(1));
        assert_eq!(config.tests_of(1).compares, vec![(1, c)]);
        config
            .set_rate(Some(0), RateControl::InstructionStep)
            .unwrap();
        assert!(config.test_indicator(0));
        assert_eq!(config.rate(0), RateControl::InstructionStep);
        assert_eq!(config.rate(1), RateControl::Process);
        config.set_rate(None, RateControl::Process).unwrap();
        config.clear_compare(Some(1));
        assert!(!config.test_indicator(0) && !config.test_indicator(1));
    }

    /// A CPU takes a change at its next interruption point, not before,
    /// with a new generation of the keys, so that an entry its cache of
    /// accesses made before is not used again.
    #[test]
    fn a_cpu_takes_a_change_at_its_next_interruption_point() {
        use crate::mp::order;
        use crate::{Reset, RunState, Step};
        use ferrite_mem::MainStorage;

        let mem = MainStorage::new(64 * 1024);
        // BCR 0,0 twice.
        mem.write(0x1000, &[0x07, 0x00, 0x07, 0x00]).unwrap();
        let config = Configuration::new(2);
        let mut cpu = config.cpu(1);
        cpu.reset(Reset::InitialCpu);
        cpu.state = RunState::Operating;
        cpu.psw = Psw::from_bytes([0, 0, 0, 0, 0, 0, 0x10, 0x00]);
        cpu.acache.enable(&mem, &cpu.access_context(&mem));
        cpu.acache.fill(0x1234, 0x5234, true);
        let mut c = compare(Reference::Store, 0x2000, Space::Real);
        c.action = Action::Trace;
        c.cpu = Some(1);
        config.set_compare(c).unwrap();
        config
            .set_rate(Some(0), RateControl::InstructionStep)
            .unwrap();
        // Posted, not yet taken.
        assert_ne!(config.orders(1) & order::TESTS, 0);
        assert_eq!(cpu.tests, Local::default());
        assert_eq!(cpu.acache.get(0x1238, true), Some(0x5238));
        let generation = mem.key_generation();

        assert_eq!(cpu.step(&mem), Step::Executed);
        assert_eq!(config.orders(1) & order::TESTS, 0);
        assert_eq!(
            cpu.tests,
            Local {
                compares: vec![(1, c)],
                io: vec![],
                rate: RateControl::Process,
                skip: None,
                storage: true,
                at: 0x1000,
                matched: Cell::new(None),
                started: false,
                stepping: false,
                record: crate::stepped::Steps::default(),
            }
        );
        assert_ne!(mem.key_generation(), generation);
        assert_eq!(cpu.acache.get(0x1238, true), None);
        // The other CPU's order waits for its own interruption point.
        assert_ne!(config.orders(0) & order::TESTS, 0);

        // Cleared: the next interruption point takes that too, the
        // address of the instruction kept.
        config.clear_compare(None);
        assert_eq!(cpu.step(&mem), Step::Executed);
        assert_eq!(
            cpu.tests,
            Local {
                at: 0x1002,
                ..Local::default()
            }
        );
        assert!(!cpu.tests.steps() && !cpu.tests.instructions());

        // A CPU made after a change has it from the start.
        c.cpu = Some(0);
        config.set_compare(c).unwrap();
        let made = config.cpu(0);
        assert_eq!(made.tests.compares, [(1, c)]);
        assert_eq!(made.tests.rate, RateControl::InstructionStep);
    }

    /// A run after the interruption point that took a change does not
    /// store where an entry its cache of accesses made before says.
    #[test]
    fn a_run_does_not_use_an_entry_made_before_a_change() {
        use crate::{Reset, RunState, Step};
        use ferrite_mem::MainStorage;

        let mem = MainStorage::new(64 * 1024);
        // ST 5,0(0,6).
        mem.write(0x1000, &[0x50, 0x50, 0x60, 0x00]).unwrap();
        let config = Configuration::new(2);
        let mut cpu = config.cpu(1);
        cpu.reset(Reset::InitialCpu);
        cpu.state = RunState::Operating;
        cpu.psw = Psw::from_bytes([0, 0, 0, 0, 0, 0, 0x10, 0x00]);
        cpu.gpr[5] = 0x1122_3344;
        cpu.gpr[6] = 0x1238;
        cpu.acache.enable(&mem, &cpu.access_context(&mem));
        // As if the block of 0x1238 were at 0x5000.
        cpu.acache.fill(0x1000, 0x5000, true);
        config
            .set_rate(Some(1), RateControl::InstructionStep)
            .unwrap();
        assert_eq!(cpu.run(&mem, 1).1, Step::Executed);
        assert_eq!(cpu.tests.rate, RateControl::InstructionStep);
        assert_eq!(mem.read_u32(0x1238), Ok(0x1122_3344));
        assert_eq!(mem.read_u32(0x5238), Ok(0));
    }

    /// Every CPU's copy has every io compare, whatever CPU it names, and
    /// none of them among the compares of its references; the test
    /// indicator is lit on the CPUs an io compare names.
    #[test]
    fn io_compares_are_every_cpus_and_name_the_cpu_they_stop() {
        let config = Configuration::new(3);
        let mut io = compare(Reference::Io, 0x3000, Space::Absolute);
        io.cpu = Some(1);
        assert_eq!(config.set_compare(io), Ok(1));
        let store = compare(Reference::Store, 0x4000, Space::Logical);
        assert_eq!(config.set_compare(store), Ok(2));
        for cpu in 0..3 {
            let local = config.tests_of(cpu);
            assert_eq!(local.io, [(1, 0x3000)]);
            assert_eq!(local.compares, [(2, store)]);
            assert!(!local.instructions());
        }
        config.clear_compare(Some(2));
        assert!(config.tests_of(0).compares.is_empty());
        let lit: Vec<bool> = (0..3).map(|cpu| config.test_indicator(cpu)).collect();
        assert_eq!(lit, [false, true, false]);
        io.cpu = None;
        config.set_compare(io).unwrap();
        assert!((0..3).all(|cpu| config.test_indicator(cpu)));
    }

    /// A channel's match: a trace entry without PSW and registers, or the
    /// stop of the CPUs the compare names, with the match kept for the
    /// console; counted either way. A compare no longer set as the CPU's
    /// copy had it is no match.
    #[test]
    fn a_channels_match_traces_or_stops_the_cpus_named() {
        use crate::mp::order;
        let config = Configuration::new(3);
        let device = Source::Device {
            set: 1,
            address: 0x0C0,
        };
        let stops = |config: &Configuration| -> Vec<bool> {
            (0..3)
                .map(|cpu| config.orders(cpu) & order::STOP != 0)
                .collect()
        };
        let mut c = compare(Reference::Io, 0x3000, Space::Absolute);
        c.action = Action::Trace;
        assert_eq!(config.set_compare(c), Ok(1));
        config.io_matched(1, device, Referenced::IoRead, 0x3000);
        let trace = config.trace(None);
        assert_eq!(trace.len(), 1);
        assert_eq!(
            (trace[0].compare, trace[0].source, trace[0].referenced),
            (1, device, Referenced::IoRead)
        );
        assert_eq!(
            (
                trace[0].address,
                trace[0].space,
                trace[0].psw,
                trace[0].gprs
            ),
            (0x3000, Space::Absolute, None, None)
        );
        assert_eq!(stops(&config), [false; 3]);
        assert_eq!(config.stops(), Stops::default());
        assert_eq!(config.hits(1), 1);

        // Stop, the CPU named.
        c.action = Action::Stop;
        c.cpu = Some(2);
        c.address = 0x3100;
        assert_eq!(config.set_compare(c), Ok(2));
        config.io_matched(2, device, Referenced::Ccw, 0x3100);
        assert_eq!(stops(&config), [false, false, true]);
        let stop = Stop {
            compare: 2,
            source: device,
            referenced: Referenced::Ccw,
            address: 0x3100,
            psw: None,
        };
        assert_eq!(config.stops().kept, [stop]);
        assert_eq!(config.stops(), Stops::default());
        assert_eq!(config.trace(None).len(), 1);

        // Stop all; and stop without a CPU, all too.
        for (action, cpu) in [(Action::StopAll, Some(2)), (Action::Stop, None)] {
            let config = Configuration::new(3);
            c.action = action;
            c.cpu = cpu;
            config.set_compare(c).unwrap();
            config.io_matched(1, device, Referenced::IoWrite, 0x3100);
            assert_eq!(stops(&config), [true; 3]);
            assert_eq!(config.stops().kept.len(), 1);
        }

        // Cleared, or set anew at another address: nothing.
        config.clear_compare(Some(2));
        config.io_matched(2, device, Referenced::Ccw, 0x3100);
        c.address = 0x3200;
        assert_eq!(config.set_compare(c), Ok(2));
        config.io_matched(2, device, Referenced::Ccw, 0x3100);
        config.io_matched(9, device, Referenced::Ccw, 0x3100);
        assert_eq!(config.stops(), Stops::default());
        assert_eq!((config.hits(1), config.hits(2)), (1, 0));
        assert_eq!(config.hits(3), 0);
    }

    /// The stops kept for the console are bounded, the later ones
    /// counted; the compare counts every match.
    #[test]
    fn the_stops_kept_are_bounded() {
        let config = Configuration::new(1);
        let device = Source::Device {
            set: 0,
            address: 0x0C0,
        };
        let c = compare(Reference::Io, 0x3000, Space::Absolute);
        config.set_compare(c).unwrap();
        for _ in 0..STOPS + 3 {
            config.io_matched(1, device, Referenced::IoRead, 0x3000);
        }
        let stops = config.stops();
        assert_eq!((stops.kept.len(), stops.dropped), (STOPS, 3));
        assert_eq!(config.stops(), Stops::default());
        assert_eq!(config.hits(1), STOPS as u64 + 3);
        // Set anew, it counts from zero.
        config.clear_compare(Some(1));
        config.set_compare(c).unwrap();
        assert_eq!(config.hits(1), 0);
    }

    /// The CPU at `address` of `config`, operating at X'1000' in the BC
    /// mode, with `program` there.
    fn operating(config: &Configuration, address: u16, mem: &MainStorage, program: &[u8]) -> Cpu {
        mem.write(0x1000, program).unwrap();
        let mut cpu = config.cpu(address);
        cpu.reset(crate::Reset::InitialCpu);
        cpu.state = RunState::Operating;
        cpu.psw = Psw::from_bytes([0, 0, 0, 0, 0, 0, 0x10, 0x00]);
        cpu
    }

    fn at(reference: Reference, address: u32, space: Space, action: Action) -> Compare {
        Compare {
            reference,
            address,
            space,
            action,
            cpu: None,
        }
    }

    /// BCR 0,0 three times, then BCR 15,1 with R1 at X'1002'.
    const LOOP: [u8; 8] = [0x07, 0x00, 0x07, 0x00, 0x07, 0x00, 0x07, 0xF1];

    /// An instruction compare stops the CPU before the instruction, the
    /// stop kept for the console; the next start executes it without a
    /// match (N123 (4)), and fetched again it matches again.
    #[test]
    fn an_instruction_compare_stops_before_the_instruction() {
        let mem = MainStorage::new(64 * 1024);
        let config = Configuration::new(1);
        let mut cpu = operating(&config, 0, &mem, &LOOP);
        cpu.gpr[1] = 0x1002;
        let c = at(Reference::Instruction, 0x1002, Space::Logical, Action::Stop);
        assert_eq!(config.set_compare(c), Ok(1));
        // Fetches and stores at the address are not the instruction's.
        for reference in [Reference::Fetch, Reference::Store] {
            config
                .set_compare(at(reference, 0x1002, Space::Logical, Action::Stop))
                .unwrap();
        }
        assert_eq!(cpu.step(&mem), Step::Executed);
        let step = cpu.step(&mem);
        let Step::Compared(m) = step else {
            panic!("{step:?}")
        };
        assert_eq!(
            (m.compare, m.referenced, m.address, m.psw.address),
            (1, Referenced::Instruction, 0x1002, 0x1002)
        );
        assert_eq!((cpu.state, cpu.psw.address), (RunState::Stopped, 0x1002));
        let stop = Stop {
            compare: 1,
            source: Source::Cpu(0),
            referenced: Referenced::Instruction,
            address: 0x1002,
            psw: Some(m.psw),
        };
        assert_eq!(config.stops().kept, [stop]);
        assert_eq!(cpu.step(&mem), Step::Stopped);
        assert_eq!(config.stops(), Stops::default());
        // A compare set while it is stopped keeps the instruction's skip.
        config
            .set_compare(at(
                Reference::Instruction,
                0x2000,
                Space::Logical,
                Action::Stop,
            ))
            .unwrap();
        cpu.start();
        assert_eq!(cpu.step(&mem), Step::Executed);
        assert_eq!(cpu.psw.address, 0x1004);
        assert_eq!(cpu.step(&mem), Step::Executed);
        assert_eq!(cpu.step(&mem), Step::Executed);
        assert_eq!(cpu.psw.address, 0x1002);
        assert!(matches!(cpu.step(&mem), Step::Compared(_)));
        assert_eq!(config.hits(1), 2);
        assert_eq!((config.hits(2), config.hits(3)), (0, 0));

        // The skip is for that instruction: elsewhere first, it is gone.
        cpu.psw.address = 0x1000;
        cpu.start();
        assert_eq!(cpu.step(&mem), Step::Executed);
        assert!(matches!(cpu.step(&mem), Step::Compared(_)));
    }

    /// A CPU with compares of its references steps where it would run:
    /// the run stops at the instruction matched.
    #[test]
    fn a_run_stops_at_the_instruction() {
        let mem = MainStorage::new(64 * 1024);
        let config = Configuration::new(1);
        let mut cpu = operating(&config, 0, &mem, &LOOP);
        cpu.gpr[1] = 0x1002;
        let c = at(Reference::Any, 0x1006, Space::Logical, Action::Stop);
        config.set_compare(c).unwrap();
        let (n, step) = cpu.run(&mem, 100);
        assert!(matches!(step, Step::Compared(_)), "{step:?}");
        // Three instructions and the step that stopped before the fourth.
        assert_eq!((n, cpu.psw.address), (4, 0x1006));
        assert_eq!(cpu.state, RunState::Stopped);
    }

    /// STCK, which a run leaves to its own path, SIO X'123' (no device:
    /// cc 3), which a run leaves to the step, AR, BCT back to X'1000' with
    /// R8 at 50 and R11 at X'1000', then two BCR 0,0.
    const COUNTED: [u8; 18] = [
        0xB2, 0x05, 0xC0, 0x00, 0x9C, 0x00, 0x01, 0x23, 0x1A, 0x51, 0x46, 0x80, 0xB0, 0x00, 0x07,
        0x00, 0x07, 0x00,
    ];

    /// COUNTED on a CPU of its own configuration, with a trace compare at
    /// STCK, SIO and BCT and a stop compare at the second BCR 0,0: by steps
    /// or by runs of `runs` instructions, to the stop. The steps made, the
    /// CPU, its configuration and the stop.
    fn counted(runs: Option<u64>) -> (u64, Cpu, Configuration, Matched) {
        let mem = MainStorage::new(64 * 1024);
        let config = Configuration::new(1);
        let mut cpu = operating(&config, 0, &mem, &COUNTED);
        (cpu.gpr[1], cpu.gpr[8], cpu.gpr[11], cpu.gpr[12]) = (1, 50, 0x1000, 0x3000);
        // A unit of the clock for each instruction: steps and runs keep
        // the same time.
        cpu.time_per_instruction = 1;
        for (address, action) in [
            (0x1000, Action::Trace),
            (0x1004, Action::Trace),
            (0x100A, Action::Trace),
            (0x1010, Action::Stop),
        ] {
            config
                .set_compare(at(Reference::Instruction, address, Space::Logical, action))
                .unwrap();
        }
        let mut n = 0;
        loop {
            let (k, step) = match runs {
                Some(limit) => cpu.run(&mem, limit),
                None => (1, cpu.step(&mem)),
            };
            n += k;
            match step {
                Step::Compared(m) => return (n, cpu, config, m),
                Step::Executed => assert!(n < 10_000, "no stop"),
                step => panic!("{step:?}"),
            }
        }
    }

    /// Runs compare each instruction as steps do: the instructions a run
    /// keeps and one it leaves to the step's path, each once; the same
    /// entries, the same stop, kept once, the same steps made.
    #[test]
    fn runs_compare_as_steps_do() {
        let (n, cpu, config, m) = counted(None);
        let stops = config.stops();
        assert_eq!((stops.kept.len(), stops.dropped), (1, 0));
        let entries = |config: &Configuration| -> Vec<(usize, u32, Option<u32>, Option<u32>)> {
            config
                .trace(None)
                .iter()
                .map(|e| {
                    (
                        e.compare,
                        e.address,
                        e.psw.map(|p| p.address),
                        e.gprs.map(|g| g[8]),
                    )
                })
                .collect()
        };
        let hits = |config: &Configuration| (1..=4).map(|n| config.hits(n)).collect::<Vec<_>>();
        assert_eq!(hits(&config), [50, 50, 50, 1]);
        assert_eq!(
            entries(&config)[..3],
            [
                (1, 0x1000, Some(0x1000), Some(50)),
                (2, 0x1004, Some(0x1004), Some(50)),
                (3, 0x100A, Some(0x100A), Some(50))
            ]
        );
        assert_eq!(
            (m.compare, m.address, cpu.psw.address, cpu.gpr[5]),
            (4, 0x1010, 0x1010, 50)
        );
        // The stop before the instruction executed none.
        assert_eq!(cpu.instructions(), n - 1);
        for limit in [1, 3, 7, 1000] {
            let (k, run, config_run, matched) = counted(Some(limit));
            assert_eq!(k, n, "{limit}");
            assert_eq!(run.instructions(), n - 1, "{limit}");
            assert_eq!(matched, m, "{limit}");
            assert_eq!(*run.gpr, *cpu.gpr, "{limit}");
            assert_eq!(run.state, RunState::Stopped, "{limit}");
            assert_eq!(config_run.state(0), Some(RunState::Stopped), "{limit}");
            assert_eq!(run.tod.value, cpu.tod.value, "{limit}");
            assert_eq!(entries(&config_run), entries(&config), "{limit}");
            assert_eq!(hits(&config_run), [50, 50, 50, 1], "{limit}");
            assert_eq!(config_run.stops(), stops, "{limit}");
        }
    }

    /// A run that a compare stopped goes on after the start with the
    /// instruction it stopped before, which does not match again.
    #[test]
    fn a_run_goes_on_with_the_instruction_it_stopped_before() {
        let mem = MainStorage::new(64 * 1024);
        let config = Configuration::new(1);
        let mut cpu = operating(&config, 0, &mem, &COUNTED);
        (cpu.gpr[1], cpu.gpr[8], cpu.gpr[11], cpu.gpr[12]) = (1, 50, 0x1000, 0x3000);
        config
            .set_compare(at(
                Reference::Instruction,
                0x100A,
                Space::Logical,
                Action::Stop,
            ))
            .unwrap();
        for pass in 0..3 {
            let (n, step) = cpu.run(&mem, 1000);
            assert!(matches!(step, Step::Compared(_)), "{pass}: {step:?}");
            // STCK, SIO and AR, and the step that stopped; after the
            // first, BCT before them.
            assert_eq!(n, if pass == 0 { 4 } else { 5 }, "{pass}");
            assert_eq!((cpu.psw.address, cpu.gpr[8]), (0x100A, 50 - pass), "{pass}");
            cpu.start();
        }
    }

    /// An instruction whose run handler leaves it to the run's own path
    /// (LRA in the problem state, Stop::NotInRun) or to the step (EXECUTE
    /// across two blocks of the instruction cache, of SVC) is compared
    /// once, by steps and by runs alike.
    #[test]
    fn instructions_left_by_their_handlers_are_compared_once() {
        // BCR 0,0, then LRA 1,0 in the problem state: a privileged
        // operation.
        let lra: (u32, &[u8]) = (0x1002, &[0x07, 0x00, 0xB1, 0x10, 0x00, 0x00]);
        // BCR 0,0 at X'17FC', EX 0,X'100' at X'17FE' (into the next
        // block), SVC 1 its target.
        let ex: (u32, &[u8]) = (0x17FE, &[0x07, 0x00, 0x44, 0x00, 0x01, 0x00]);
        for (case, (address, program)) in [lra, ex].into_iter().enumerate() {
            for runs in [false, true] {
                let mem = MainStorage::new(64 * 1024);
                mem.write(0x100, &[0x0A, 0x01]).unwrap();
                let config = Configuration::new(1);
                let mut cpu = operating(&config, 0, &mem, &[]);
                let start = address - 2;
                mem.write(u64::from(start), program).unwrap();
                cpu.psw = Psw::from_bytes([0, 0x01, 0, 0, 0, 0, (start >> 8) as u8, start as u8]);
                config
                    .set_compare(at(
                        Reference::Instruction,
                        address,
                        Space::Logical,
                        Action::Trace,
                    ))
                    .unwrap();
                let step = loop {
                    let step = if runs {
                        cpu.run(&mem, 100).1
                    } else {
                        cpu.step(&mem)
                    };
                    if step != Step::Executed {
                        break step;
                    }
                };
                let expected = if case == 0 {
                    matches!(step, Step::ProgramInterruption(_))
                } else {
                    matches!(step, Step::SupervisorCall(_))
                };
                assert!(expected, "{case} {runs}: {step:?}");
                assert_eq!(config.hits(1), 1, "{case} {runs}");
                assert_eq!(config.trace(None).len(), 1, "{case} {runs}");
            }
        }
    }

    /// A trace compare writes an entry with the PSW and the registers at
    /// the instruction, and the CPU goes on.
    #[test]
    fn an_instruction_is_traced() {
        let mem = MainStorage::new(64 * 1024);
        let config = Configuration::new(2);
        let mut cpu = operating(&config, 1, &mem, &LOOP);
        cpu.gpr[1] = 0x1002;
        config
            .set_compare(at(
                Reference::Instruction,
                0x1002,
                Space::Logical,
                Action::Trace,
            ))
            .unwrap();
        for _ in 0..3 {
            assert_eq!(cpu.step(&mem), Step::Executed);
        }
        let trace = config.trace(None);
        assert_eq!(trace.len(), 1);
        let e = &trace[0];
        assert_eq!(
            (e.compare, e.source, e.referenced, e.address),
            (1, Source::Cpu(1), Referenced::Instruction, 0x1002)
        );
        assert_eq!(e.psw.map(|p| p.address), Some(0x1002));
        assert_eq!(e.gprs.map(|g| g[1]), Some(0x1002));
    }

    /// Stop all stops the CPU that matched, and the others by an order;
    /// one stop is kept, the matching CPU's.
    #[test]
    fn stop_all_stops_the_other_cpus() {
        use crate::mp::order;
        let mem = MainStorage::new(64 * 1024);
        let config = Configuration::new(3);
        let mut cpu = operating(&config, 1, &mem, &LOOP);
        config
            .set_compare(at(
                Reference::Instruction,
                0x1002,
                Space::Logical,
                Action::StopAll,
            ))
            .unwrap();
        assert_eq!(cpu.step(&mem), Step::Executed);
        assert!(matches!(cpu.step(&mem), Step::Compared(_)));
        let stops: Vec<bool> = (0..3)
            .map(|c| config.orders(c) & order::STOP != 0)
            .collect();
        assert_eq!(stops, [true, false, true]);
        let kept = config.stops().kept;
        assert_eq!(kept.len(), 1);
        assert_eq!(
            (kept[0].source, kept[0].psw.map(|p| p.address)),
            (Source::Cpu(1), Some(0x1002))
        );
    }

    /// The instruction's address in each space: under a prefix with DAT
    /// off, and through the tables with DAT on; one that does not
    /// translate matches no real or absolute compare.
    #[test]
    fn an_instruction_address_in_each_space() {
        let mem = MainStorage::new(64 * 1024);
        let config = Configuration::new(1);
        let mut cpu = operating(&config, 0, &mem, &[]);
        // DAT off, prefix X'4000': real X'800' is absolute X'4800'.
        cpu.prefix = 0x4000;
        mem.write(0x4800, &[0x07, 0x00]).unwrap();
        cpu.psw.address = 0x800;
        for c in [
            at(Reference::Instruction, 0x800, Space::Logical, Action::Trace),
            at(Reference::Instruction, 0x800, Space::Real, Action::Trace),
            at(
                Reference::Instruction,
                0x4800,
                Space::Absolute,
                Action::Trace,
            ),
            at(
                Reference::Instruction,
                0x800,
                Space::Absolute,
                Action::Trace,
            ),
        ] {
            config.set_compare(c).unwrap();
        }
        assert_eq!(cpu.step(&mem), Step::Executed);
        let numbers = |config: &Configuration| -> Vec<usize> {
            config.trace(None).iter().map(|e| e.compare).collect()
        };
        assert_eq!(numbers(&config), [1, 2, 3]);
        // Each entry in its compare's space.
        assert_eq!(
            config
                .trace(None)
                .iter()
                .map(|e| (e.address, e.space))
                .collect::<Vec<_>>(),
            [
                (0x800, Space::Logical),
                (0x800, Space::Real),
                (0x4800, Space::Absolute)
            ]
        );

        // DAT on: virtual X'1800' is real X'5800' (segment table at
        // X'6000', its page table at X'6100', page 1 at X'5000', page 0
        // invalid), with prefix 0.
        let config = Configuration::new(1);
        let mut cpu = operating(&config, 0, &mem, &[]);
        mem.write(0x6000, &0x1000_6100u32.to_be_bytes()).unwrap();
        mem.write(0x6100, &0x0008u16.to_be_bytes()).unwrap();
        mem.write(0x6102, &0x0050u16.to_be_bytes()).unwrap();
        mem.write(0x5800, &[0x07, 0x00]).unwrap();
        cpu.cr[0] |= 0x0080_0000;
        cpu.cr[1] = 0x0000_6000;
        cpu.psw = Psw::from_bytes([0x04, 0x08, 0, 0, 0, 0, 0x18, 0x00]);
        for c in [
            at(
                Reference::Instruction,
                0x1800,
                Space::Logical,
                Action::Trace,
            ),
            at(Reference::Instruction, 0x5800, Space::Real, Action::Trace),
            at(Reference::Instruction, 0x1800, Space::Real, Action::Trace),
            at(
                Reference::Instruction,
                0x5800,
                Space::Absolute,
                Action::Trace,
            ),
            at(Reference::Instruction, 0x0800, Space::Real, Action::Trace),
        ] {
            config.set_compare(c).unwrap();
        }
        assert_eq!(cpu.step(&mem), Step::Executed);
        assert_eq!(numbers(&config), [1, 2, 4]);
        // Page 0 is invalid: virtual X'800' has no real address.
        cpu.psw.address = 0x0800;
        assert!(matches!(cpu.step(&mem), Step::FetchException(_)));
        assert_eq!(numbers(&config), [1, 2, 4]);
    }

    /// The target of EXECUTE is not fetched as an instruction, and no
    /// instruction compare matches it (N123 (1)).
    #[test]
    fn the_target_of_execute_is_not_compared() {
        let mem = MainStorage::new(64 * 1024);
        let config = Configuration::new(1);
        // EX 0,X'100'(0,2), its target BCR 0,0 at X'1100'.
        let mut cpu = operating(&config, 0, &mem, &[0x44, 0x00, 0x21, 0x00]);
        mem.write(0x1100, &[0x07, 0x00]).unwrap();
        cpu.gpr[2] = 0x1000;
        config
            .set_compare(at(
                Reference::Instruction,
                0x1100,
                Space::Logical,
                Action::Stop,
            ))
            .unwrap();
        assert_eq!(cpu.step(&mem), Step::Executed);
        assert_eq!(cpu.psw.address, 0x1004);
        assert_eq!(config.hits(1), 0);
    }

    #[test]
    fn the_trace_keeps_its_last_entries_in_order() {
        let config = Configuration::new(1);
        let entry = |address| TraceEntry {
            sequence: 0,
            compare: 0,
            source: Source::Cpu(0),
            referenced: Referenced::Store,
            address,
            space: Space::Logical,
            psw: None,
            gprs: None,
        };
        for k in 0..(TRACE_ENTRIES as u32 + 5) {
            config.trace_match(entry(k));
        }
        let all = config.trace(None);
        assert_eq!(all.len(), TRACE_ENTRIES);
        assert_eq!((all[0].sequence, all[0].address), (5, 5));
        let last = config.trace(Some(2));
        assert_eq!(
            last.iter().map(|e| e.sequence).collect::<Vec<_>>(),
            [TRACE_ENTRIES as u64 + 3, TRACE_ENTRIES as u64 + 4]
        );
    }

    /// The compares of `list`, numbered from 1 in order.
    fn set_all(config: &Configuration, list: &[Compare]) {
        for (k, c) in list.iter().enumerate() {
            assert_eq!(config.set_compare(*c), Ok(k + 1));
        }
    }

    fn hits(config: &Configuration, n: usize) -> Vec<u64> {
        (1..=n).map(|k| config.hits(k)).collect()
    }

    /// MVC 0(5,12),0(13); MVC 6(4,12),0(13); MVC 0(10,12),0(13); BCR 0,0.
    const MOVES: [u8; 20] = [
        0xD2, 0x04, 0xC0, 0x00, 0xD0, 0x00, 0xD2, 0x03, 0xC0, 0x06, 0xD0, 0x00, 0xD2, 0x09, 0xC0,
        0x00, 0xD0, 0x00, 0x07, 0x00,
    ];

    /// A store compare matches a store whose operand covers its byte, not
    /// one beside it, and stops the CPU at the end of the instruction:
    /// the PSW past it, the stop's PSW at it. The instruction's first
    /// match is the stop, here a fetch of MVC. By steps and by runs.
    #[test]
    fn a_store_compare_stops_after_a_store_covering_its_byte() {
        for runs in [false, true] {
            let mem = MainStorage::new(64 * 1024);
            let config = Configuration::new(1);
            let mut cpu = operating(&config, 0, &mem, &MOVES);
            (cpu.gpr[12], cpu.gpr[13]) = (0x3000, 0x4000);
            mem.write(0x4000, &[1, 2, 3, 4, 5, 6, 7, 8, 9, 10]).unwrap();
            set_all(
                &config,
                &[
                    at(Reference::Store, 0x3005, Space::Logical, Action::Stop),
                    at(Reference::Fetch, 0x4007, Space::Logical, Action::Stop),
                ],
            );
            let (n, step) = if runs {
                cpu.run(&mem, 100)
            } else {
                let mut n = 0;
                loop {
                    n += 1;
                    match cpu.step(&mem) {
                        Step::Executed => continue,
                        step => break (n, step),
                    }
                }
            };
            let Step::Compared(m) = step else {
                panic!("{runs}: {step:?}")
            };
            assert_eq!(n, 3, "{runs}");
            assert_eq!(
                (m.compare, m.referenced, m.address, m.psw.address),
                (2, Referenced::Fetch, 0x4007, 0x100C),
                "{runs}"
            );
            assert_eq!((cpu.state, cpu.psw.address), (RunState::Stopped, 0x1012));
            assert_eq!(mem.read_u8(0x3009).unwrap(), 10);
            assert_eq!(hits(&config, 2), [1, 1]);
            let kept = config.stops().kept;
            assert_eq!(kept.len(), 1);
            assert_eq!(kept[0].psw.map(|p| p.address), Some(0x100C));
            cpu.start();
            assert_eq!(cpu.step(&mem), Step::Executed);
        }
    }

    /// Fetches and stores as each compare sees them: MVC's second operand
    /// fetched and its first stored; NI and OC update theirs, a fetch and
    /// a store, which a compare of any reference matches twice.
    #[test]
    fn fetches_stores_and_updates() {
        let mem = MainStorage::new(64 * 1024);
        let config = Configuration::new(1);
        // MVC 0(4,12),0(13); NI 2(12),X'0F'; OC 0(4,12),0(13); L 0,0(13).
        let program = [
            0xD2, 0x03, 0xC0, 0x00, 0xD0, 0x00, 0x94, 0x0F, 0xC0, 0x02, 0xD6, 0x03, 0xC0, 0x00,
            0xD0, 0x00, 0x58, 0x00, 0xD0, 0x00,
        ];
        let mut cpu = operating(&config, 0, &mem, &program);
        (cpu.gpr[12], cpu.gpr[13]) = (0x3000, 0x4000);
        set_all(
            &config,
            &[
                at(Reference::Fetch, 0x4002, Space::Logical, Action::Trace),
                at(Reference::Store, 0x4002, Space::Logical, Action::Trace),
                at(Reference::Any, 0x3002, Space::Logical, Action::Trace),
                at(Reference::Fetch, 0x3002, Space::Logical, Action::Trace),
            ],
        );
        assert_eq!(cpu.step(&mem), Step::Executed);
        assert_eq!(hits(&config, 4), [1, 0, 1, 0]);
        assert_eq!(cpu.step(&mem), Step::Executed);
        assert_eq!(hits(&config, 4), [1, 0, 3, 1]);
        assert_eq!(cpu.step(&mem), Step::Executed);
        assert_eq!(hits(&config, 4), [2, 0, 5, 2]);
        assert_eq!(cpu.step(&mem), Step::Executed);
        assert_eq!(hits(&config, 4), [3, 0, 5, 2]);
        let trace: Vec<_> = config
            .trace(None)
            .iter()
            .map(|e| (e.compare, e.referenced, e.psw.map(|p| p.address)))
            .collect();
        assert_eq!(
            trace[..4],
            [
                (1, Referenced::Fetch, Some(0x1000)),
                (3, Referenced::Store, Some(0x1000)),
                (3, Referenced::Fetch, Some(0x1006)),
                (4, Referenced::Fetch, Some(0x1006)),
            ]
        );
        assert_eq!(trace[4], (3, Referenced::Store, Some(0x1006)));
    }

    /// A reference's byte in each space: real by undoing the prefix of its
    /// absolute address, absolute after prefixing, logical as the
    /// instruction gives it with DAT off.
    #[test]
    fn a_reference_in_each_space() {
        let mem = MainStorage::new(64 * 1024);
        let config = Configuration::new(1);
        // ST 0,X'10'; ST 0,X'10'(12).
        let program = [0x50, 0x00, 0x00, 0x10, 0x50, 0x00, 0xC0, 0x10];
        let mut cpu = operating(&config, 0, &mem, &program);
        cpu.prefix = 0x8000;
        cpu.gpr[12] = 0x8000;
        set_all(
            &config,
            &[
                at(Reference::Store, 0x8012, Space::Absolute, Action::Trace),
                at(Reference::Store, 0x0013, Space::Real, Action::Trace),
                at(Reference::Store, 0x0010, Space::Logical, Action::Trace),
                at(Reference::Store, 0x0011, Space::Absolute, Action::Trace),
                at(Reference::Store, 0x8011, Space::Real, Action::Trace),
                at(Reference::Store, 0x0014, Space::Logical, Action::Trace),
            ],
        );
        assert_eq!(cpu.step(&mem), Step::Executed);
        assert_eq!(hits(&config, 6), [1, 1, 1, 0, 0, 0]);
        assert_eq!(cpu.step(&mem), Step::Executed);
        assert_eq!(hits(&config, 6), [1, 1, 1, 1, 1, 0]);
        // Each entry in its compare's space.
        assert_eq!(
            config
                .trace(None)
                .iter()
                .map(|e| (e.compare, e.space))
                .collect::<Vec<_>>(),
            [
                (1, Space::Absolute),
                (2, Space::Real),
                (3, Space::Logical),
                (4, Space::Absolute),
                (5, Space::Real)
            ]
        );
    }

    /// ST 5,0(12); LA 5,1(5); BCT 8,0(11); MVI 16(12),X'FF'; BCR 0,0.
    const STORING: [u8; 18] = [
        0x50, 0x50, 0xC0, 0x00, 0x41, 0x55, 0x00, 0x01, 0x46, 0x80, 0xB0, 0x00, 0x92, 0xFF, 0xC0,
        0x10, 0x07, 0x00,
    ];

    /// A loop of stores to a compared word, then a store that stops: by
    /// steps or by runs of `runs` instructions. The steps made, the CPU,
    /// its configuration and the stop.
    fn stored(runs: Option<u64>) -> (u64, Cpu, Configuration, Matched) {
        let mem = MainStorage::new(64 * 1024);
        let config = Configuration::new(1);
        let mut cpu = operating(&config, 0, &mem, &STORING);
        (cpu.gpr[8], cpu.gpr[11], cpu.gpr[12]) = (50, 0x1000, 0x3000);
        cpu.time_per_instruction = 1;
        set_all(
            &config,
            &[
                at(Reference::Store, 0x3002, Space::Logical, Action::Trace),
                at(Reference::Store, 0x3004, Space::Logical, Action::Trace),
                at(Reference::Store, 0x3010, Space::Logical, Action::Stop),
            ],
        );
        let mut n = 0;
        loop {
            let (k, step) = match runs {
                Some(limit) => cpu.run(&mem, limit),
                None => (1, cpu.step(&mem)),
            };
            n += k;
            match step {
                Step::Compared(m) => return (n, cpu, config, m),
                Step::Executed => assert!(n < 10_000, "no stop"),
                step => panic!("{step:?}"),
            }
        }
    }

    /// Runs compare each store as steps do: the access cache has no entry
    /// for a compared block, which would answer the stores after the
    /// first without them; the same entries, the same stop, the same
    /// steps made and the same time.
    #[test]
    fn runs_compare_storage_as_steps_do() {
        let (n, cpu, config, m) = stored(None);
        assert_eq!(n, 151);
        // The stop after the instruction: each step executed one.
        assert_eq!(cpu.instructions(), n);
        assert_eq!(hits(&config, 3), [50, 0, 1]);
        assert_eq!(
            (m.compare, m.psw.address, cpu.psw.address),
            (3, 0x100C, 0x1010)
        );
        let entries = |config: &Configuration| -> Vec<(u32, Option<u32>, Option<u32>)> {
            config
                .trace(None)
                .iter()
                .map(|e| (e.address, e.psw.map(|p| p.address), e.gprs.map(|g| g[5])))
                .collect()
        };
        assert_eq!(entries(&config)[49], (0x3002, Some(0x1000), Some(49)));
        let stops = config.stops();
        for limit in [1, 3, 7, 1000] {
            let (k, run, config_run, matched) = stored(Some(limit));
            assert_eq!(k, n, "{limit}");
            assert_eq!(run.instructions(), n, "{limit}");
            assert_eq!(matched, m, "{limit}");
            assert_eq!(*run.gpr, *cpu.gpr, "{limit}");
            assert_eq!(run.psw, cpu.psw, "{limit}");
            assert_eq!(run.state, RunState::Stopped, "{limit}");
            assert_eq!(run.tod.value, cpu.tod.value, "{limit}");
            assert_eq!(hits(&config_run, 3), [50, 0, 1], "{limit}");
            assert_eq!(entries(&config_run), entries(&config), "{limit}");
            assert_eq!(config_run.stops(), stops, "{limit}");
        }
    }

    /// MVCL 2,4; BCR 0,0.
    const MVCL: [u8; 4] = [0x0E, 0x24, 0x07, 0x00];

    /// MOVE LONG ends after the unit (a byte) whose store or fetch a stop
    /// compare matched, with the registers so far and the PSW at it; the
    /// next start goes on from there. A match in its last unit ends it;
    /// a trace compare's ends nothing.
    #[test]
    fn move_long_stops_after_the_unit_that_matched() {
        for runs in [false, true] {
            let mem = MainStorage::new(64 * 1024);
            let config = Configuration::new(1);
            let mut cpu = operating(&config, 0, &mem, &MVCL);
            (cpu.gpr[2], cpu.gpr[3], cpu.gpr[4], cpu.gpr[5]) = (0x5000, 0x100, 0x3000, 0x100);
            mem.write(0x3000, &[0xAA; 0x100]).unwrap();
            set_all(
                &config,
                &[
                    at(Reference::Store, 0x5010, Space::Logical, Action::Stop),
                    at(Reference::Fetch, 0x3020, Space::Absolute, Action::Stop),
                    at(Reference::Store, 0x50FF, Space::Real, Action::Stop),
                    at(Reference::Store, 0x5008, Space::Logical, Action::Trace),
                ],
            );
            let go = |cpu: &mut Cpu| {
                let step = if runs {
                    cpu.run(&mem, 10).1
                } else {
                    cpu.step(&mem)
                };
                cpu.start();
                step
            };
            let regs = |cpu: &Cpu| (cpu.gpr[2], cpu.gpr[3], cpu.gpr[4], cpu.gpr[5]);
            let step = go(&mut cpu);
            assert!(
                matches!(step, Step::Compared(m) if m.compare == 1),
                "{step:?}"
            );
            assert_eq!(regs(&cpu), (0x5011, 0xEF, 0x3011, 0xEF));
            assert_eq!(cpu.psw.address, 0x1000);
            assert_eq!(mem.read_u8(0x5010).unwrap(), 0xAA);
            assert_eq!(mem.read_u8(0x5011).unwrap(), 0);
            let step = go(&mut cpu);
            assert!(
                matches!(step, Step::Compared(m) if m.compare == 2),
                "{step:?}"
            );
            assert_eq!(regs(&cpu), (0x5021, 0xDF, 0x3021, 0xDF));
            assert_eq!(cpu.psw.address, 0x1000);
            let step = go(&mut cpu);
            assert!(
                matches!(step, Step::Compared(m) if m.compare == 3),
                "{step:?}"
            );
            assert_eq!(regs(&cpu), (0x5100, 0, 0x3100, 0));
            assert_eq!((cpu.psw.address, cpu.psw.cc), (0x1002, 0));
            assert_eq!(hits(&config, 4), [1, 1, 1, 1]);
            assert_eq!(config.stops().kept.len(), 3);
        }
    }

    /// CLCL 2,4; BCR 0,0.
    const CLCL: [u8; 4] = [0x0F, 0x24, 0x07, 0x00];

    /// COMPARE LOGICAL LONG ends after the unit whose fetch a stop
    /// compare matched, with the registers so far, the condition code
    /// unchanged and the PSW at it; the next start goes on from there.
    /// The bytes after the first unequal one are not fetched.
    #[test]
    fn compare_logical_long_stops_after_the_unit_that_matched() {
        let mem = MainStorage::new(64 * 1024);
        let config = Configuration::new(1);
        let mut cpu = operating(&config, 0, &mem, &CLCL);
        (cpu.gpr[2], cpu.gpr[3], cpu.gpr[4], cpu.gpr[5]) = (0x2000, 0x1000, 0x4000, 0x1000);
        mem.write(0x2F00, &[1]).unwrap();
        cpu.psw.cc = 3;
        set_all(
            &config,
            &[
                at(Reference::Fetch, 0x4710, Space::Logical, Action::Stop),
                at(Reference::Fetch, 0x2F01, Space::Logical, Action::Trace),
                at(Reference::Fetch, 0x4F00, Space::Logical, Action::Trace),
            ],
        );
        let step = cpu.step(&mem);
        assert!(
            matches!(step, Step::Compared(m) if m.compare == 1),
            "{step:?}"
        );
        let regs = |cpu: &Cpu| (cpu.gpr[2], cpu.gpr[3], cpu.gpr[4], cpu.gpr[5]);
        assert_eq!(regs(&cpu), (0x2E00, 0x200, 0x4E00, 0x200));
        assert_eq!((cpu.psw.address, cpu.psw.cc), (0x1000, 3));
        cpu.start();
        assert_eq!(cpu.step(&mem), Step::Executed);
        assert_eq!(regs(&cpu), (0x2F00, 0x100, 0x4F00, 0x100));
        assert_eq!((cpu.psw.address, cpu.psw.cc), (0x1002, 2));
        assert_eq!(hits(&config, 3), [1, 0, 1]);
    }

    /// CLC, TR and TRT reference the bytes they use: CLC up to the first
    /// unequal one, TR its first operand, an update, TRT its first
    /// operand's bytes, and both the table's bytes they translate with.
    #[test]
    fn instructions_reference_the_bytes_they_use() {
        let mem = MainStorage::new(64 * 1024);
        let config = Configuration::new(1);
        // CLC 0(16,12),0(13); TR 0(4,12),0(14); TRT 0(4,12),0(14).
        let program = [
            0xD5, 0x0F, 0xC0, 0x00, 0xD0, 0x00, 0xDC, 0x03, 0xC0, 0x00, 0xE0, 0x00, 0xDD, 0x03,
            0xC0, 0x00, 0xE0, 0x00,
        ];
        let mut cpu = operating(&config, 0, &mem, &program);
        (cpu.gpr[12], cpu.gpr[13], cpu.gpr[14]) = (0x3000, 0x4000, 0x5000);
        mem.write(0x3000, &[0, 1, 2, 3]).unwrap();
        mem.write(0x4000, &[0, 1, 2, 9]).unwrap();
        set_all(
            &config,
            &[
                at(Reference::Fetch, 0x3003, Space::Logical, Action::Trace),
                at(Reference::Fetch, 0x3008, Space::Logical, Action::Trace),
                at(Reference::Fetch, 0x4003, Space::Logical, Action::Trace),
                at(Reference::Fetch, 0x5002, Space::Logical, Action::Trace),
                at(Reference::Fetch, 0x5005, Space::Logical, Action::Trace),
                at(Reference::Store, 0x3001, Space::Logical, Action::Trace),
                at(Reference::Fetch, 0x5000, Space::Logical, Action::Trace),
                at(Reference::Fetch, 0x3002, Space::Logical, Action::Trace),
            ],
        );
        assert_eq!(cpu.step(&mem), Step::Executed);
        assert_eq!(cpu.psw.cc, 1);
        assert_eq!(hits(&config, 8), [1, 0, 1, 0, 0, 0, 0, 1]);
        assert_eq!(cpu.step(&mem), Step::Executed);
        assert_eq!(hits(&config, 8), [2, 0, 1, 1, 0, 1, 1, 2]);
        // The table is zeros: each argument is zero now.
        assert_eq!(cpu.step(&mem), Step::Executed);
        assert_eq!(cpu.psw.cc, 0);
        assert_eq!(hits(&config, 8), [3, 0, 1, 1, 0, 1, 5, 3]);
    }

    /// MVO updates its first operand, whose rightmost digit it keeps; ED
    /// fetches its pattern, also one over a 2K boundary, which it checks
    /// for a store first, and stores the result.
    #[test]
    fn decimal_operands_are_fetched_and_stored() {
        let mem = MainStorage::new(64 * 1024);
        let config = Configuration::new(1);
        // MVO 0(3,12),0(2,13); ED X'7FE'(4,12),0(13).
        let program = [
            0xF1, 0x21, 0xC0, 0x00, 0xD0, 0x00, 0xDE, 0x03, 0xC7, 0xFE, 0xD0, 0x00,
        ];
        let mut cpu = operating(&config, 0, &mem, &program);
        (cpu.gpr[12], cpu.gpr[13]) = (0x3000, 0x4000);
        mem.write(0x4000, &[0x12, 0x3C]).unwrap();
        mem.write(0x37FE, &[0x40, 0x20, 0x20, 0x20]).unwrap();
        set_all(
            &config,
            &[
                at(Reference::Fetch, 0x3002, Space::Logical, Action::Trace),
                at(Reference::Store, 0x3002, Space::Logical, Action::Trace),
                at(Reference::Fetch, 0x3800, Space::Logical, Action::Trace),
                at(Reference::Store, 0x3800, Space::Logical, Action::Trace),
            ],
        );
        assert_eq!(cpu.step(&mem), Step::Executed);
        assert_eq!(hits(&config, 4), [1, 1, 0, 0]);
        assert_eq!(cpu.step(&mem), Step::Executed);
        assert_eq!(hits(&config, 4), [1, 1, 1, 1]);
    }

    /// After BCR 0,0, which the step that takes the change of the
    /// compares executes: STCK, which a run executes on its own path;
    /// STPX, which it executes as a step does; MVC with a fetch that
    /// matched before the access exception of its store. A run stops
    /// where the steps do: after the instruction, or its interruption.
    #[test]
    fn a_run_stops_after_the_instructions_it_leaves_to_the_step() {
        // BCR 0,0; STCK 0(12); STPX 8(12); MVC X'FF0'(16,15),0(12).
        let program = [
            0x07, 0x00, 0xB2, 0x05, 0xC0, 0x00, 0xB2, 0x11, 0xC0, 0x08, 0xD2, 0x0F, 0xFF, 0xF0,
            0xC0, 0x00,
        ];
        let compares = [
            at(Reference::Store, 0x3004, Space::Logical, Action::Stop),
            at(Reference::Store, 0x300B, Space::Logical, Action::Stop),
            at(Reference::Fetch, 0x3001, Space::Logical, Action::Stop),
        ];
        let mut ends = Vec::new();
        for runs in [None, Some(1000)] {
            let mem = MainStorage::new(64 * 1024);
            let config = Configuration::new(1);
            let mut cpu = operating(&config, 0, &mem, &program);
            (cpu.gpr[12], cpu.gpr[15]) = (0x3000, 0xF100);
            set_all(&config, &compares);
            let mut seen = Vec::new();
            for _ in 0..3 {
                let mut n = 0;
                let m = loop {
                    let (k, step) = match runs {
                        Some(limit) => cpu.run(&mem, limit),
                        None => (1, cpu.step(&mem)),
                    };
                    n += k;
                    match step {
                        Step::Compared(m) => break m,
                        Step::Executed => assert!(n < 10, "no stop"),
                        step => panic!("{runs:?}: {step:?}"),
                    }
                };
                seen.push((n, m.compare, m.psw.address, cpu.psw.address));
                cpu.start();
            }
            ends.push(seen);
        }
        assert_eq!(
            ends[0],
            [
                (2, 1, 0x1002, 0x1006),
                (1, 2, 0x1006, 0x100A),
                (1, 3, 0x100A, 0)
            ]
        );
        assert_eq!(ends[1], ends[0]);
    }

    /// A run stops after an instruction it fetched across two blocks
    /// (the text no block keeps) as steps do.
    #[test]
    fn a_run_stops_after_an_instruction_across_two_blocks() {
        let mut ends = Vec::new();
        for runs in [false, true] {
            let mem = MainStorage::new(64 * 1024);
            let config = Configuration::new(1);
            let mut cpu = operating(&config, 0, &mem, &[]);
            // BCR 0,0; ST 0,0(12) over X'1800'; BCR 0,0.
            mem.write(0x17FC, &[0x07, 0x00, 0x50, 0x00, 0xC0, 0x00, 0x07, 0x00])
                .unwrap();
            cpu.psw.address = 0x17FC;
            cpu.gpr[12] = 0x3000;
            set_all(
                &config,
                &[at(Reference::Store, 0x3001, Space::Logical, Action::Stop)],
            );
            let (n, step) = if runs {
                cpu.run(&mem, 100)
            } else {
                assert_eq!(cpu.step(&mem), Step::Executed);
                (2, cpu.step(&mem))
            };
            let Step::Compared(m) = step else {
                panic!("{runs}: {step:?}")
            };
            ends.push((n, m.psw.address, cpu.psw.address));
        }
        assert_eq!(ends, [(2, 0x17FE, 0x1802); 2]);
    }

    /// A run stops after a serializing instruction whose store a stop
    /// compare matched as steps do, also where the serialization ends
    /// the instructions kept because another CPU set a storage key since
    /// the run entered its block (D127): here another thread renews the
    /// keys' generation all along. Without the interval timer, after
    /// whose decrements a run looks at the keys anew, the run looks only
    /// where it enters its block, so that the serialization sees another
    /// generation of the keys wherever the thread ran meanwhile.
    #[test]
    fn a_run_stops_after_a_serialization() {
        use std::sync::atomic::{AtomicBool, Ordering};
        let mut ends = Vec::new();
        for runs in [false, true] {
            let mem = MainStorage::new(64 * 1024);
            let config = Configuration::new(2);
            // BCT 8,0(11); CS 2,3,0(12); BCR 0,0.
            let program = [0x46, 0x80, 0xB0, 0x00, 0xBA, 0x23, 0xC0, 0x00, 0x07, 0x00];
            let mut cpu = operating(&config, 0, &mem, &program);
            (cpu.gpr[3], cpu.gpr[8]) = (7, 200_000);
            cpu.interval_timer = false;
            (cpu.gpr[11], cpu.gpr[12]) = (0x1000, 0x3000);
            set_all(
                &config,
                &[at(Reference::Store, 0x3002, Space::Logical, Action::Stop)],
            );
            let (started, done) = (AtomicBool::new(false), AtomicBool::new(false));
            let (n, step) = std::thread::scope(|s| {
                if runs {
                    s.spawn(|| {
                        while !done.load(Ordering::Relaxed) {
                            mem.renew_key_generation();
                            started.store(true, Ordering::Relaxed);
                            std::hint::spin_loop();
                        }
                    });
                    while !started.load(Ordering::Relaxed) {
                        std::hint::spin_loop();
                    }
                }
                let mut n = 0;
                let step = loop {
                    let (k, step) = if runs {
                        cpu.run(&mem, 1_000_000)
                    } else {
                        (1, cpu.step(&mem))
                    };
                    n += k;
                    if step != Step::Executed {
                        break step;
                    }
                };
                done.store(true, Ordering::Relaxed);
                (n, step)
            });
            let Step::Compared(m) = step else {
                panic!("{runs}: {step:?}")
            };
            ends.push((
                n,
                m.psw.address,
                cpu.psw.address,
                mem.read_u32(0x3000).unwrap(),
            ));
        }
        assert_eq!(ends, [(200_001, 0x1004, 0x1008, 7); 2]);
    }

    /// A run stops after an instruction that ends it, as steps do: LCTL,
    /// which loads another control register 1, and LPSW of a wait PSW,
    /// each a fetch that a stop compare matched.
    #[test]
    fn a_run_stops_after_an_instruction_that_ends_it() {
        // BCR 0,0; LCTL 1,1,0(12); LPSW 8(12).
        let program = [0x07, 0x00, 0xB7, 0x11, 0xC0, 0x00, 0x82, 0x00, 0xC0, 0x08];
        let mut ends = Vec::new();
        for runs in [false, true] {
            let mem = MainStorage::new(64 * 1024);
            let config = Configuration::new(1);
            let mut cpu = operating(&config, 0, &mem, &program);
            cpu.gpr[12] = 0x3000;
            mem.write(0x3000, &0x0000_5000u32.to_be_bytes()).unwrap();
            mem.write(0x3008, &[0x00, 0x02, 0, 0, 0, 0, 0x20, 0x00])
                .unwrap();
            set_all(
                &config,
                &[
                    at(Reference::Fetch, 0x3001, Space::Logical, Action::Stop),
                    at(Reference::Fetch, 0x300C, Space::Logical, Action::Stop),
                ],
            );
            let mut seen = Vec::new();
            for _ in 0..2 {
                let mut n = 0;
                let m = loop {
                    let (k, step) = if runs {
                        cpu.run(&mem, 100)
                    } else {
                        (1, cpu.step(&mem))
                    };
                    n += k;
                    match step {
                        Step::Compared(m) => break m,
                        Step::Executed => assert!(n < 10, "no stop"),
                        step => panic!("{runs}: {step:?}"),
                    }
                };
                seen.push((n, m.compare, m.psw.address, cpu.psw.address));
                cpu.start();
            }
            assert_eq!(cpu.cr[1], 0x5000);
            ends.push(seen);
        }
        assert_eq!(ends[0], [(2, 1, 0x1002, 0x1006), (1, 2, 0x1006, 0x2000)]);
        assert_eq!(ends[1], ends[0]);
    }

    /// A store compare's stop all stops the CPU that matched at the end of
    /// the instruction, and the others by an order at once.
    #[test]
    fn a_storage_stop_all_stops_the_other_cpus() {
        use crate::mp::order;
        let mem = MainStorage::new(64 * 1024);
        let config = Configuration::new(3);
        let mut cpu = operating(&config, 2, &mem, &MOVES);
        (cpu.gpr[12], cpu.gpr[13]) = (0x3000, 0x4000);
        set_all(
            &config,
            &[at(
                Reference::Store,
                0x3000,
                Space::Logical,
                Action::StopAll,
            )],
        );
        let step = cpu.step(&mem);
        assert!(matches!(step, Step::Compared(_)), "{step:?}");
        let stops: Vec<bool> = (0..3)
            .map(|c| config.orders(c) & order::STOP != 0)
            .collect();
        assert_eq!(stops, [true, true, false]);
        assert_eq!(cpu.state, RunState::Stopped);
    }

    /// SVC 5; at X'1100' an operation exception; at X'1200' BCR 0,0: the
    /// CPU under the prefix X'8000', with the new PSWs of the supervisor
    /// call and of the program interruption at real 96 and 104.
    fn interrupted(config: &Configuration, mem: &MainStorage) -> Cpu {
        let mut cpu = operating(config, 0, mem, &[0x0A, 0x05]);
        cpu.prefix = 0x8000;
        mem.write(0x8060, &[0, 0, 0, 0, 0, 0, 0x11, 0x00]).unwrap();
        mem.write(0x8068, &[0, 0, 0, 0, 0, 0, 0x12, 0x00]).unwrap();
        mem.write(0x1100, &[0x00, 0x00, 0x00, 0x00]).unwrap();
        mem.write(0x1200, &[0x07, 0x00]).unwrap();
        cpu
    }

    /// An interruption stores its old PSW and fetches its new one, each
    /// an implicit reference to its real address, which is its logical
    /// one; an instruction's interruption has the instruction's address.
    /// A stop comes after the interruption, by steps and by runs.
    #[test]
    fn an_interruption_stores_its_old_psw_and_fetches_its_new_one() {
        let mem = MainStorage::new(64 * 1024);
        let config = Configuration::new(1);
        let mut cpu = interrupted(&config, &mem);
        set_all(
            &config,
            &[
                at(Reference::Store, 0x20, Space::Logical, Action::Trace),
                at(Reference::Fetch, 0x8064, Space::Absolute, Action::Trace),
                at(Reference::Store, 0x2C, Space::Real, Action::Trace),
                at(Reference::Fetch, 0x68, Space::Absolute, Action::Trace),
                at(Reference::Any, 0x6F, Space::Real, Action::Trace),
                at(Reference::Store, 0x8020, Space::Logical, Action::Trace),
            ],
        );
        assert_eq!(cpu.step(&mem), Step::SupervisorCall(5));
        let step = cpu.step(&mem);
        assert!(matches!(step, Step::ProgramInterruption(_)), "{step:?}");
        assert_eq!(cpu.step(&mem), Step::Executed);
        assert_eq!(hits(&config, 6), [1, 1, 1, 0, 1, 0]);
        let trace: Vec<_> = config
            .trace(None)
            .iter()
            .map(|e| (e.compare, e.referenced, e.psw.map(|p| p.address)))
            .collect();
        assert_eq!(
            trace,
            [
                (1, Referenced::ImplicitStore, Some(0x1000)),
                (2, Referenced::ImplicitFetch, Some(0x1000)),
                (3, Referenced::ImplicitStore, Some(0x1100)),
                (5, Referenced::ImplicitFetch, Some(0x1100)),
            ]
        );
        let mut ends = Vec::new();
        for runs in [false, true] {
            let mem = MainStorage::new(64 * 1024);
            let config = Configuration::new(1);
            let mut cpu = interrupted(&config, &mem);
            set_all(
                &config,
                &[at(Reference::Store, 0x2C, Space::Real, Action::Stop)],
            );
            let mut n = 0;
            let m = loop {
                let (k, step) = if runs {
                    cpu.run(&mem, 100)
                } else {
                    (1, cpu.step(&mem))
                };
                n += k;
                match step {
                    Step::Compared(m) => break m,
                    Step::SupervisorCall(5) => assert!(n < 10, "no stop"),
                    step => panic!("{runs}: {step:?}"),
                }
            };
            assert_eq!(cpu.state, RunState::Stopped);
            ends.push((n, m.compare, m.referenced, m.psw.address, cpu.psw.address));
        }
        assert_eq!(ends, [(2, 1, Referenced::ImplicitStore, 0x1100, 0x1200); 2]);
    }

    /// START I/O fetches the CAW, TEST I/O does not; the I/O interruption,
    /// taken between instructions, stores the CSW and stops the CPU after
    /// it, the stop's PSW with the address of the instruction it came
    /// before.
    #[test]
    fn start_io_fetches_the_caw_and_the_interruption_stores_the_csw() {
        use ferrite_ccw::loopback::Loopback;
        let mem = MainStorage::new(64 * 1024);
        let config = Configuration::new(1);
        // SIO X'00E'; TIO X'610'; BCR 0,0.
        let program = [0x9C, 0x00, 0x00, 0x0E, 0x9D, 0x00, 0x06, 0x10, 0x07, 0x00];
        let mut cpu = operating(&config, 0, &mem, &program);
        cpu.psw = Psw::from_bytes([0, 0x08, 0, 0, 0, 0, 0x10, 0x00]);
        mem.write(120, &[0x00, 0x08, 0, 0, 0, 0, 0x20, 0x00])
            .unwrap();
        mem.write(72, &0x0000_0800u32.to_be_bytes()).unwrap();
        mem.write(0x800, &[0x02, 0x00, 0x30, 0x00, 0x00, 0x00, 0x00, 0x50])
            .unwrap();
        let kinds = [
            (0x00E, crate::ChannelType::ByteMultiplexer),
            (0x610, crate::ChannelType::BlockMultiplexer),
        ];
        for (address, kind) in kinds {
            cpu.io.attach(address, kind, Box::new(Loopback::new(80)));
        }
        set_all(
            &config,
            &[
                at(Reference::Fetch, 0x4B, Space::Logical, Action::Stop),
                at(Reference::Store, 0x40, Space::Absolute, Action::Stop),
                at(Reference::Fetch, 0x7F, Space::Real, Action::Trace),
            ],
        );
        let step = cpu.step(&mem);
        let Step::Compared(m) = step else {
            panic!("{step:?}")
        };
        assert_eq!(
            (m.compare, m.referenced, m.address, m.psw.address),
            (1, Referenced::ImplicitFetch, 0x4B, 0x1000)
        );
        assert_eq!((cpu.psw.address, cpu.psw.cc), (0x1004, 0));
        cpu.start();
        assert_eq!(cpu.step(&mem), Step::Executed);
        assert_eq!(cpu.psw.cc, 0);
        assert_eq!(hits(&config, 3), [1, 0, 0]);
        // Enabled in the EC mode by PSW bit 6 and CR2 bit 0.
        cpu.psw.system_mask = 0x02;
        cpu.cr[2] = 0x8000_0000;
        let step = cpu.step(&mem);
        let Step::Compared(m) = step else {
            panic!("{step:?}")
        };
        assert_eq!(
            (m.compare, m.referenced, m.psw.address),
            (2, Referenced::ImplicitStore, 0x1008)
        );
        assert_eq!((cpu.state, cpu.psw.address), (RunState::Stopped, 0x2000));
        assert_eq!(mem.read_u64(64).unwrap(), 0x0000_0808_0C00_0000);
        let trace = config.trace(None);
        assert_eq!(trace.len(), 1);
        assert_eq!(
            (trace[0].referenced, trace[0].psw.map(|p| p.address)),
            (Referenced::ImplicitFetch, Some(0x1008))
        );
        assert_eq!(hits(&config, 3), [1, 1, 1]);
    }

    /// A restart fetches its new PSW and stops the CPU after the
    /// interruption, the stop's PSW with the address it had. Store
    /// status of the stopped CPU is compared at the real addresses of
    /// its absolute ones and stops nothing, the PSW of its entry the
    /// CPU's; store extended status, made while it operates,
    /// stops it before the next instruction, each byte compared at its
    /// own real address.
    #[test]
    fn a_restart_and_store_status() {
        let mem = MainStorage::new(64 * 1024);
        let config = Configuration::new(1);
        let mut cpu = operating(&config, 0, &mem, &[0x07, 0x00]);
        cpu.prefix = 0x8000;
        mem.write(0x8000, &[0, 0, 0, 0, 0, 0, 0x11, 0x00]).unwrap();
        mem.write(0x1100, &[0x07, 0x00]).unwrap();
        cpu.state = RunState::Stopped;
        set_all(
            &config,
            &[
                at(Reference::Fetch, 0x0, Space::Logical, Action::Stop),
                at(Reference::Store, 0x108, Space::Absolute, Action::Trace),
                at(Reference::Store, 0x8108, Space::Real, Action::Stop),
                at(Reference::Store, 0x108, Space::Real, Action::Trace),
                at(Reference::Store, 0x40, Space::Real, Action::Stop),
            ],
        );
        // The restart, at the first interruption point after the change.
        cpu.restart_pending = true;
        let step = cpu.step(&mem);
        let Step::Compared(m) = step else {
            panic!("{step:?}")
        };
        assert_eq!(
            (m.compare, m.referenced, m.psw.address),
            (1, Referenced::ImplicitFetch, 0x1000)
        );
        assert_eq!((cpu.state, cpu.psw.address), (RunState::Stopped, 0x1100));
        // Store status by the operator, as the console's command does it.
        cpu.store_status(&mem).unwrap();
        assert_eq!(mem.read_u32(0x108).unwrap(), 0x8000);
        assert_eq!(hits(&config, 5), [1, 1, 1, 0, 0]);
        let trace = config.trace(None);
        assert_eq!(trace.len(), 1);
        assert_eq!(
            (trace[0].referenced, trace[0].psw.map(|p| p.address)),
            (Referenced::ImplicitStore, Some(0x1100))
        );
        assert_eq!(config.stops().kept.len(), 1);
        cpu.start();
        assert_eq!(cpu.step(&mem), Step::Executed);
        assert_eq!(cpu.psw.address, 0x1102);
        // Store extended status, its extended save area across the start
        // of the prefix area: the floating-point-control register, at
        // 128 of it, is at real 64.
        mem.write(0x1102, &[0x07, 0x00]).unwrap();
        config.post_store_extended(0, 0x4000, 0x7FC0);
        let step = cpu.step(&mem);
        let Step::Compared(m) = step else {
            panic!("{step:?}")
        };
        assert_eq!(
            (m.compare, m.referenced, m.psw.address),
            (5, Referenced::ImplicitStore, 0x1102)
        );
        assert_eq!((cpu.state, cpu.psw.address), (RunState::Stopped, 0x1102));
        assert_eq!(hits(&config, 5), [1, 1, 1, 0, 1]);
    }

    /// IPTE; TB 0,3; MVCK 0(4,5),0(6),7; BCR 0,0; DIAG 8,10,8 (X'008'
    /// with a response), under the prefix X'8000'.
    fn by_real_address(config: &Configuration, mem: &MainStorage) -> Cpu {
        let program = [
            0xB2, 0x21, 0x00, 0x12, 0xB2, 0x2C, 0x00, 0x03, 0xD9, 0x47, 0x50, 0x00, 0x60, 0x00,
            0x07, 0x00, 0x83, 0x8A, 0x00, 0x08,
        ];
        let mut cpu = operating(config, 0, mem, &program);
        let diag8 = ferrite_isa::S370_FACILITIES
            .iter()
            .find(|f| f.id == "diag8")
            .unwrap();
        cpu.facilities.insert(diag8.index);
        cpu.prefix = 0x8000;
        // IPTE: 4K pages, 64K segments; the page table at real X'100',
        // the entry of page 1 at real X'102'.
        cpu.cr[0] = 0x0080_0000;
        (cpu.gpr[1], cpu.gpr[2]) = (0x100, 0x1000);
        // TB: the block at real 0, absolute X'8000'.
        cpu.gpr[3] = 0;
        // MVCK: 3 bytes from X'4100' to X'4000' with key 0.
        (cpu.gpr[4], cpu.gpr[5], cpu.gpr[6], cpu.gpr[7]) = (3, 0x4000, 0x4100, 0);
        // DIAGNOSE X'008': 4 bytes of text at real X'5000', a response
        // of up to 16 bytes to real X'300'.
        (cpu.gpr[8], cpu.gpr[9]) = (0x5000, 0x300);
        (cpu.gpr[10], cpu.gpr[11]) = (0x4000_0004, 16);
        cpu
    }

    /// The step of `cpu`, the answer of the service element given to a
    /// DIAGNOSE X'008' that asks for one.
    fn answered(cpu: &mut Cpu, mem: &MainStorage) -> Step {
        let step = cpu.step(mem);
        if let Step::Service(request) = &step {
            let answer = crate::Answer {
                code: 0,
                response: vec![0xC1, 0xC2, 0x15],
            };
            cpu.answer(mem, request.id, &answer);
        }
        step
    }

    /// IPTE's page-table entry, TEST BLOCK's block and DIAGNOSE X'008''s
    /// text and response are operands by their real address, which is
    /// their logical one (N123 (14)); MOVE WITH KEY fetches and stores
    /// each byte in its operand's space. A stop by steps and by runs.
    #[test]
    fn operands_by_real_address_and_move_with_key() {
        let mem = MainStorage::new(64 * 1024);
        let config = Configuration::new(1);
        let mut cpu = by_real_address(&config, &mem);
        set_all(
            &config,
            &[
                at(Reference::Fetch, 0x102, Space::Logical, Action::Trace),
                at(Reference::Any, 0x8103, Space::Absolute, Action::Trace),
                at(Reference::Store, 0xFFF, Space::Real, Action::Trace),
                at(Reference::Store, 0x8000, Space::Absolute, Action::Trace),
                at(Reference::Any, 0x4101, Space::Logical, Action::Trace),
                at(Reference::Store, 0x4002, Space::Logical, Action::Trace),
                at(Reference::Fetch, 0x5003, Space::Real, Action::Trace),
                at(Reference::Store, 0x301, Space::Logical, Action::Trace),
            ],
        );
        for _ in 0..4 {
            assert_eq!(answered(&mut cpu, &mem), Step::Executed);
        }
        assert!(matches!(answered(&mut cpu, &mem), Step::Service(_)));
        assert_eq!(mem.read_u16(0x8300).unwrap(), 0xC1C2);
        let trace: Vec<_> = config
            .trace(None)
            .iter()
            .map(|e| (e.compare, e.referenced, e.psw.map(|p| p.address)))
            .collect();
        assert_eq!(
            trace,
            [
                (1, Referenced::Fetch, Some(0x1000)),
                (2, Referenced::Fetch, Some(0x1000)),
                (2, Referenced::Store, Some(0x1000)),
                // TB clears real 0 to X'FFF', which holds the bytes of
                // compares 2 and 8 as well: by 2K block, each in the
                // order of the compares.
                (2, Referenced::Store, Some(0x1004)),
                (4, Referenced::Store, Some(0x1004)),
                (8, Referenced::Store, Some(0x1004)),
                (3, Referenced::Store, Some(0x1004)),
                (5, Referenced::Fetch, Some(0x1008)),
                (6, Referenced::Store, Some(0x1008)),
                (7, Referenced::Fetch, Some(0x1010)),
                (8, Referenced::Store, Some(0x1010)),
            ]
        );
        let mut ends = Vec::new();
        for runs in [false, true] {
            let mem = MainStorage::new(64 * 1024);
            let config = Configuration::new(1);
            let mut cpu = by_real_address(&config, &mem);
            set_all(
                &config,
                &[
                    at(Reference::Store, 0x4002, Space::Logical, Action::Stop),
                    at(Reference::Store, 0x302, Space::Real, Action::Stop),
                ],
            );
            let mut seen = Vec::new();
            let mut calls = 0;
            while seen.len() < 3 {
                let step = if runs {
                    cpu.run(&mem, 100).1
                } else {
                    answered(&mut cpu, &mem)
                };
                calls += 1;
                match step {
                    Step::Compared(m) => {
                        seen.push((m.compare, m.psw.address, cpu.psw.address));
                        cpu.state = RunState::Operating;
                    }
                    Step::Service(request) => {
                        let answer = crate::Answer {
                            code: 0,
                            response: vec![0xC1, 0xC2, 0x15],
                        };
                        if runs {
                            cpu.answer(&mem, request.id, &answer);
                        }
                    }
                    Step::Executed => {}
                    step => panic!("{runs}: {step:?}"),
                }
                assert!(calls < 20, "{runs}: no stop");
            }
            ends.push(seen);
        }
        assert_eq!(ends[0], ends[1]);
        // TB's store, MVCK's, and the response of DIAGNOSE X'008', whose
        // stop comes when the answer completes it.
        assert_eq!(
            ends[0],
            [
                (2, 0x1004, 0x1008),
                (1, 0x1008, 0x100E),
                (2, 0x1010, 0x1014)
            ]
        );
    }

    /// BCR 0,0; BCR 15,1 with R1 at X'1000': a loop, under the prefix
    /// X'8000', with the interval timer at real 80 (absolute X'8050') at
    /// 100.
    fn timed(config: &Configuration, mem: &MainStorage) -> Cpu {
        let mut cpu = operating(config, 0, mem, &[0x07, 0x00, 0x07, 0xF1]);
        cpu.gpr[1] = 0x1000;
        cpu.prefix = 0x8000;
        mem.write(0x8050, &100u32.to_be_bytes()).unwrap();
        cpu
    }

    /// The interval timer's update at real 80 is a fetch and then a
    /// store, made between instructions: the PSW of its match is the
    /// CPU's (N123 (15)). Its stop comes before the next instruction, by
    /// steps and by runs of any length alike.
    #[test]
    fn the_interval_timer_update_is_compared() {
        let mut ends = Vec::new();
        for runs in [None, Some(1), Some(3), Some(7), Some(1000)] {
            let mem = MainStorage::new(64 * 1024);
            let config = Configuration::new(1);
            let mut cpu = timed(&config, &mem);
            set_all(
                &config,
                &[
                    at(Reference::Any, 0x53, Space::Logical, Action::Trace),
                    at(Reference::Store, 0x8050, Space::Absolute, Action::Stop),
                ],
            );
            let mut n = 0;
            let m = loop {
                let (k, step) = match runs {
                    Some(limit) => cpu.run(&mem, limit),
                    None => (1, cpu.step(&mem)),
                };
                n += k;
                match step {
                    Step::Compared(m) => break m,
                    Step::Executed => assert!(n < 10_000, "{runs:?}: no stop"),
                    step => panic!("{runs:?}: {step:?}"),
                }
            };
            assert_eq!(cpu.state, RunState::Stopped);
            assert_eq!(m.psw.address, cpu.psw.address, "{runs:?}");
            let trace: Vec<_> = config
                .trace(None)
                .iter()
                .map(|e| (e.compare, e.referenced, e.psw.map(|p| p.address)))
                .collect();
            ends.push((
                n,
                m.referenced,
                cpu.psw.address,
                mem.read_u32(0x8050).unwrap(),
                trace,
            ));
        }
        let first = ends[0].clone();
        assert!(ends.iter().all(|e| *e == first), "{ends:?}");
        let (n, referenced, address, timer, trace) = first;
        assert!(n > 1, "{n}");
        assert_eq!((referenced, timer), (Referenced::ImplicitStore, 99));
        assert_eq!(
            trace,
            [
                (1, Referenced::ImplicitFetch, Some(address)),
                (1, Referenced::ImplicitStore, Some(address)),
            ]
        );
    }

    /// In the wait state, the interval timer's update that brings its
    /// interruption stops the CPU before the interruption: the old PSW
    /// is not stored, and the interruption stays pending.
    #[test]
    fn the_interval_timer_update_stops_a_waiting_cpu_before_its_interruption() {
        let mem = MainStorage::new(64 * 1024);
        let config = Configuration::new(1);
        let mut cpu = timed(&config, &mem);
        mem.write(0x8050, &0u32.to_be_bytes()).unwrap();
        // BC mode, enabled for external interruptions, waiting.
        cpu.psw = Psw::from_bytes([0x01, 0x02, 0, 0, 0, 0, 0x10, 0x00]);
        cpu.cr[0] |= 0x80;
        mem.write(0x8058, &[0, 0, 0, 0, 0, 0, 0x12, 0x00]).unwrap();
        set_all(
            &config,
            &[at(Reference::Store, 0x50, Space::Real, Action::Stop)],
        );
        let step = cpu.step(&mem);
        assert!(matches!(step, Step::Compared(_)), "{step:?}");
        assert_eq!(cpu.state, RunState::Stopped);
        assert_eq!(mem.read_u32(0x8050).unwrap(), 0xFFFF_FFFF);
        assert_eq!(mem.read_u64(0x8018).unwrap(), 0, "the old PSW stored");
        assert_eq!(cpu.psw.address, 0x1000);
        assert!(cpu.external_condition().is_some());
    }

    /// Starts the CPU and lets it go by runs or by steps until it stops:
    /// the step it stops with.
    fn stepped(cpu: &mut Cpu, mem: &MainStorage, runs: bool) -> Step {
        cpu.start();
        let mut steps = 0;
        loop {
            let step = if runs {
                cpu.run(mem, 1000).1
            } else {
                cpu.step(mem)
            };
            if cpu.state != RunState::Operating {
                return step;
            }
            steps += 1;
            assert!(steps < 100, "{step:?}: no stop");
        }
    }

    /// A stopped CPU at instruction step before X'1000', the program
    /// there, R1 for [`LOOP`]'s branch.
    fn at_step(config: &Configuration, mem: &MainStorage, program: &[u8]) -> Cpu {
        let mut cpu = operating(config, 0, mem, program);
        cpu.gpr[1] = 0x1002;
        config
            .set_rate(Some(0), RateControl::InstructionStep)
            .unwrap();
        cpu.state = RunState::Stopped;
        cpu
    }

    /// At instruction step each start executes one instruction and stops
    /// again (D218 Q6, p. 12-4), by runs and by steps alike, and a load
    /// ends in the stopped state; at process a start runs on.
    #[test]
    fn a_start_at_instruction_step_executes_one_instruction() {
        for runs in [false, true] {
            let mem = MainStorage::new(64 * 1024);
            let config = Configuration::new(1);
            let mut cpu = at_step(&config, &mem, &LOOP);
            let psw = cpu.psw;
            cpu.end_load(psw, RateControl::Process);
            assert_eq!(cpu.state, RunState::Stopped, "the load at step");
            for address in [0x1002, 0x1004, 0x1006, 0x1002, 0x1004] {
                assert_eq!(stepped(&mut cpu, &mem, runs), Step::Stopped);
                assert_eq!(cpu.psw.address, address, "runs {runs}");
            }
            assert_eq!(cpu.instructions(), 5, "runs {runs}");
            config.set_rate(None, RateControl::Process).unwrap();
            cpu.end_load(psw, RateControl::Process);
            assert_eq!(cpu.state, RunState::Operating, "the load at process");
            assert_eq!(cpu.run(&mem, 100), (100, Step::Executed));
            cpu.state = RunState::Stopped;
            cpu.start();
            assert_eq!(cpu.run(&mem, 100), (100, Step::Executed));
            // A change to step while the CPU operates acts from its next
            // start (N123 (9)).
            config.set_rate(None, RateControl::InstructionStep).unwrap();
            assert_eq!(cpu.run(&mem, 100), (100, Step::Executed));
            assert_eq!(cpu.state, RunState::Operating);
        }
    }

    /// A reset between a start and the interruption point that takes it
    /// leaves nothing of the start; a load leaves nothing of a step that
    /// an interruption interrupted.
    #[test]
    fn a_reset_and_a_load_end_what_a_start_began() {
        let mem = MainStorage::new(64 * 1024);
        let config = Configuration::new(1);
        let mut cpu = interruptible(&config, &mem, &LOOP);
        // A disabled wait.
        cpu.psw = Psw::from_bytes([0x00, 0x02, 0, 0, 0, 0, 0x10, 0x00]);
        cpu.start();
        cpu.reset(crate::Reset::Cpu);
        assert_eq!(cpu.step(&mem), Step::Stopped);
        config.set_rate(None, RateControl::Process).unwrap();
        cpu.start();
        assert_eq!(cpu.step(&mem), Step::Wait);
        // At step, enabled, the interrupt key pending: the start's step
        // takes the interruption; the load at process ends the step.
        config.set_rate(None, RateControl::InstructionStep).unwrap();
        cpu.state = RunState::Stopped;
        cpu.psw = Psw::from_bytes([0x01, 0, 0, 0, 0, 0, 0x10, 0x00]);
        cpu.press_interrupt_key();
        cpu.start();
        assert_eq!(cpu.step(&mem), Step::ExternalInterruption(0x0040));
        config.set_rate(None, RateControl::Process).unwrap();
        cpu.end_load(
            Psw::from_bytes([0, 0, 0, 0, 0, 0, 0x10, 0x00]),
            RateControl::Process,
        );
        assert_eq!(cpu.run(&mem, 100), (100, Step::Executed));
        assert_eq!(cpu.state, RunState::Operating);
    }

    /// SSM X'100' (the mask byte there), then BCR 0,0; the external new
    /// PSW at X'2000' (BCR 0,0 there), the SVC new PSW at X'3000', the
    /// restart new PSW at X'2000'.
    fn interruptible(config: &Configuration, mem: &MainStorage, program: &[u8]) -> Cpu {
        let cpu = at_step(config, mem, program);
        mem.write(0x100, &[0x01]).unwrap();
        mem.write(0x58, &[0, 0, 0, 0, 0, 0, 0x20, 0x00]).unwrap();
        mem.write(0x60, &[0, 0, 0, 0, 0, 0, 0x30, 0x00]).unwrap();
        mem.write(0, &[0, 0, 0, 0, 0, 0, 0x20, 0x00]).unwrap();
        mem.write(0x2000, &[0x07, 0x00, 0x07, 0x00]).unwrap();
        cpu
    }

    /// The interruptions pending at a start at step are taken first, then
    /// its instruction; those pending after it are taken before the stop,
    /// and an instruction's own interruption is a part of it (N123 (18)).
    #[test]
    fn a_step_takes_the_pending_interruptions() {
        const SSM: [u8; 6] = [0x80, 0x00, 0x01, 0x00, 0x07, 0x00];
        for runs in [false, true] {
            // Pending, the CPU disabled: SSM enables, and the interruption
            // comes before the stop, without an instruction after it.
            let mem = MainStorage::new(64 * 1024);
            let config = Configuration::new(1);
            let mut cpu = interruptible(&config, &mem, &SSM);
            cpu.press_interrupt_key();
            assert_eq!(stepped(&mut cpu, &mem, runs), Step::Stopped);
            assert_eq!(cpu.psw.address, 0x2000);
            assert_eq!(
                mem.read_u32(0x1C).unwrap() & crate::cpu::ADDR_MASK,
                0x1004,
                "old PSW"
            );
            // Pending and enabled: first the interruption, then the
            // instruction at the new PSW.
            let mem = MainStorage::new(64 * 1024);
            let mut cpu = interruptible(&config, &mem, &SSM);
            cpu.psw.system_mask = 0x01;
            cpu.press_interrupt_key();
            assert_eq!(stepped(&mut cpu, &mem, runs), Step::Stopped);
            assert_eq!((cpu.psw.address, cpu.instructions()), (0x2002, 1));
            assert_eq!(
                mem.read_u32(0x1C).unwrap() & crate::cpu::ADDR_MASK,
                0x1000,
                "old PSW"
            );
            // SVC 1: its interruption ends its step.
            let mem = MainStorage::new(64 * 1024);
            let mut cpu = interruptible(&config, &mem, &[0x0A, 0x01]);
            assert_eq!(stepped(&mut cpu, &mem, runs), Step::Stopped);
            assert_eq!((cpu.psw.address, cpu.instructions()), (0x3000, 1));
        }
    }

    /// A start at step in the wait state executes no instruction and lets
    /// no time pass to the next timer event: the CPU stops after the
    /// interruptions pending, if any (p. 12-4).
    #[test]
    fn a_step_in_the_wait_state_executes_nothing() {
        for runs in [false, true] {
            let mem = MainStorage::new(64 * 1024);
            let config = Configuration::new(1);
            let mut cpu = interruptible(&config, &mem, &LOOP);
            // BC mode, enabled for external interruptions, waiting; the
            // interval timer's interruption a decrement away.
            cpu.psw = Psw::from_bytes([0x01, 0x02, 0, 0, 0, 0, 0x10, 0x00]);
            mem.write(0x50, &0x0000_0100u32.to_be_bytes()).unwrap();
            let tod = cpu.tod.value;
            assert_eq!(stepped(&mut cpu, &mem, runs), Step::Stopped);
            assert_eq!((cpu.psw.address, cpu.psw.wait), (0x1000, true));
            assert_eq!(cpu.tod.value, tod, "the time passed");
            // With one pending: the interruption, and no instruction.
            cpu.press_interrupt_key();
            assert_eq!(stepped(&mut cpu, &mem, runs), Step::Stopped);
            assert_eq!((cpu.psw.address, cpu.psw.wait), (0x2000, false));
            // A step whose interruption loads a wait PSW stops in the wait
            // state, and no time passes there either.
            mem.write(0x58, &[0x01, 0x02, 0, 0, 0, 0, 0x20, 0x00])
                .unwrap();
            cpu.psw.system_mask = 0x01;
            cpu.press_interrupt_key();
            let tod = cpu.tod.value;
            assert_eq!(stepped(&mut cpu, &mem, runs), Step::Stopped);
            assert_eq!((cpu.psw.address, cpu.psw.wait), (0x2000, true));
            assert_eq!(cpu.tod.value, tod, "the time passed");
            assert_eq!(cpu.instructions(), 0, "runs {runs}");
        }
    }

    /// SIGNAL PROCESSOR's start steps as the start key does, and so does a
    /// restart from the stopped state, its interruption first.
    #[test]
    fn signal_processor_s_start_and_a_restart_step() {
        for runs in [false, true] {
            let mem = MainStorage::new(64 * 1024);
            let config = Configuration::new(1);
            let mut cpu = interruptible(&config, &mem, &LOOP);
            let go = |cpu: &mut Cpu| {
                let mut steps = 0;
                loop {
                    let step = if runs {
                        cpu.run(&mem, 1000).1
                    } else {
                        cpu.step(&mem)
                    };
                    if cpu.state == RunState::Stopped && step == Step::Stopped {
                        return;
                    }
                    steps += 1;
                    assert!(steps < 100, "{step:?}: no stop");
                }
            };
            config.post(0, crate::mp::order::START);
            go(&mut cpu);
            assert_eq!(cpu.psw.address, 0x1002);
            config.post(0, crate::mp::order::RESTART);
            go(&mut cpu);
            assert_eq!(cpu.psw.address, 0x2002);
            assert_eq!(
                mem.read_u32(0xC).unwrap() & crate::cpu::ADDR_MASK,
                0x1002,
                "old PSW"
            );
            // A CPU set to step while it operates goes on after a restart,
            // as it left no stopped state (N123 (9), (18)).
            config.set_rate(None, RateControl::Process).unwrap();
            mem.write(0x2004, &[0x07, 0xF1]).unwrap();
            config.post(0, crate::mp::order::START);
            let on = |cpu: &mut Cpu, n: usize| {
                for _ in 0..n {
                    if runs {
                        cpu.run(&mem, 1);
                    } else {
                        cpu.step(&mem);
                    }
                }
            };
            on(&mut cpu, 3);
            assert_eq!(cpu.state, RunState::Operating);
            config.set_rate(None, RateControl::InstructionStep).unwrap();
            mem.write(0x8, &[0; 8]).unwrap();
            config.post(0, crate::mp::order::RESTART);
            on(&mut cpu, 10);
            assert_eq!(cpu.state, RunState::Operating, "runs {runs}");
            assert_ne!(mem.read_u32(0xC).unwrap(), 0, "the restart taken");
        }
    }

    /// An instruction compare and the instruction step (N123 (18)): a
    /// start at the compared instruction stops once, before it, and the
    /// next start executes it; where a step's stop comes before the
    /// compared instruction, the next start fetches it, matches and
    /// stops, and the one after executes it.
    #[test]
    fn an_instruction_compare_at_instruction_step() {
        for runs in [false, true] {
            let mem = MainStorage::new(64 * 1024);
            let config = Configuration::new(1);
            let mut cpu = at_step(&config, &mem, &LOOP);
            set_all(
                &config,
                &[at(
                    Reference::Instruction,
                    0x1000,
                    Space::Logical,
                    Action::Stop,
                )],
            );
            let step = stepped(&mut cpu, &mem, runs);
            assert!(matches!(step, Step::Compared(_)), "{step:?}");
            assert_eq!(cpu.psw.address, 0x1000);
            for address in [0x1002, 0x1004] {
                assert_eq!(stepped(&mut cpu, &mem, runs), Step::Stopped);
                assert_eq!(cpu.psw.address, address);
            }
            assert_eq!(config.hits(1), 1);
            // The compare at X'1006', the step's stop before it.
            config.clear_compare(None);
            set_all(
                &config,
                &[at(
                    Reference::Instruction,
                    0x1006,
                    Space::Logical,
                    Action::Stop,
                )],
            );
            assert_eq!(stepped(&mut cpu, &mem, runs), Step::Stopped);
            assert_eq!((cpu.psw.address, config.hits(1)), (0x1006, 0));
            let step = stepped(&mut cpu, &mem, runs);
            assert!(matches!(step, Step::Compared(_)), "{step:?}");
            assert_eq!((cpu.psw.address, config.hits(1)), (0x1006, 1));
            assert_eq!(stepped(&mut cpu, &mem, runs), Step::Stopped);
            assert_eq!((cpu.psw.address, config.hits(1)), (0x1002, 1));
        }
    }
}
