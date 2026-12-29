//! An S/370 CPU: architected state, instruction fetch, storage access and
//! interruptions. The instructions themselves are in the modules `general`,
//! `decimal`, `float`, `control`, `timer`, `asn` and `linkage`.
//!
//! Implemented: dynamic address translation (see `dat`), prefixing,
//! key-controlled, low-address and segment protection; program,
//! supervisor-call, external and restart interruptions in BC and EC mode;
//! the operating and stopped states and the CPU resets; ASN translation
//! and authorization; DAS tracing (see `trace`); program-event recording
//! (see `per`). Not yet: channels and I/O interruptions, and machine
//! checks.
//! Behaviour follows IBM System/370 Principles of Operation, GA22-7000-10
//! (cited by printed page).
//!
//! Where the architecture leaves a choice to the model ("unpredictable"),
//! Ferrite follows Hercules, so that both can be compared in lockstep. Such
//! places are marked "Model choice".

use std::cell::Cell;
use std::ops::{Deref, Index, IndexMut};

use ferrite_isa::FacilitySet;
use ferrite_mem::{Addressing, KEY_BLOCK, MainStorage};

use crate::compare::{Referenced, Used};
use crate::dat::{INSTRUCTION_SPACE, Space};
use crate::psw::Psw;
use crate::stepped::{InterruptionClass, NotExecuted};
use crate::timer::{External, HostClock, TOD_MICROSECOND, TodClock};

/// Mask for 24-bit addresses.
pub(crate) const ADDR_MASK: u32 = 0x00FF_FFFF;

/// Size of the prefix area in S/370 (GA22-7000-10, "Prefixing", p. 3-12).
const PREFIX_AREA: u32 = 4096;

/// CR0 bit 3: low-address protection (GA22-7000-10, p. 3-9).
const CR0_LOW_ADDRESS_PROTECTION: u32 = 0x1000_0000;

/// CR0 bits 16-26: the external subclass masks (GA22-7000-10, p. 4-10).
const CR0_EXTERNAL_MASKS: u32 = 0x0000_FFE0;

/// The bits of an EC-mode system mask that an STOSM in a run may turn on
/// without ending it (D126): the I/O mask, bit 6, and the external mask,
/// bit 7 (GA22-7000-10, p. 4-6).
const STOSM_EC_RUN: u8 = 0x03;

/// Highest effective address covered by low-address protection.
const LOW_ADDRESS_LIMIT: u32 = 511;

/// The block of logical addresses whose bytes all pass or fail the access
/// checks alike: translation maps pages of 2K or 4K, prefixing moves 4K
/// blocks, storage keys belong to 2K blocks, storage is a multiple of 4K,
/// and low-address protection covers bytes 0 to 511 of the first block,
/// so for bytes checked in ascending order the first byte of a block that
/// fails is its first byte checked.
const CHECK_BLOCK: u32 = 2048;

/// The absolute storage of an operand: per 2K block of its logical
/// addresses, in order, the absolute address of the first byte and the
/// number of bytes.
#[derive(Debug, Default)]
pub(crate) struct Extent {
    inline: [(u64, u32); 2],
    n: usize,
    more: Vec<(u64, u32)>,
}

impl Extent {
    fn push(&mut self, part: (u64, u32)) {
        if self.n < self.inline.len() {
            self.inline[self.n] = part;
        } else {
            self.more.push(part);
        }
        self.n += 1;
    }

    /// The parts in order.
    pub(crate) fn parts(&self) -> impl DoubleEndedIterator<Item = (u64, u32)> + '_ {
        self.inline[..self.n.min(self.inline.len())]
            .iter()
            .copied()
            .chain(self.more.iter().copied())
    }

    /// The absolute address and length of an operand in one 2K block.
    #[inline]
    pub(crate) fn single(&self) -> Option<(u64, u32)> {
        (self.n == 1).then_some(self.inline[0])
    }

    /// The absolute address of each byte, in order.
    pub(crate) fn addresses(&self) -> impl DoubleEndedIterator<Item = u64> + '_ {
        self.parts().flat_map(|(abs, n)| abs..abs + u64::from(n))
    }

    /// The absolute address of the first byte (0 for an operand of no
    /// bytes).
    #[inline]
    pub(crate) fn first(&self) -> u64 {
        self.inline[0].0
    }

    /// The absolute address of byte `i`, if the operand has it.
    pub(crate) fn address(&self, i: usize) -> Option<u64> {
        let mut i = i as u64;
        for (abs, n) in self.parts() {
            if i < u64::from(n) {
                return Some(abs + i);
            }
            i -= u64::from(n);
        }
        None
    }

    /// Sets the reference bits, and the change bits if `changed`, of the
    /// blocks.
    pub(crate) fn mark(&self, mem: &MainStorage, changed: bool) {
        for (abs, _) in self.parts() {
            let _ = mem.mark(abs, changed);
        }
    }
}

/// Upper bound on consecutive interruptions while settling, to stop
/// interruption loops (e.g. an invalid new PSW).
const SETTLE_LIMIT: usize = 16;

/// With a host clock (the real-time mode): the instructions of a run
/// between its looks for an external call, an emergency signal or an
/// order that another CPU made pending by SIGP (D53). A CPU takes an
/// interruption at the next point of interruption once it is pending;
/// the CPUs on threads of their own see each other's signals at these
/// looks, some 3 µs apart at today's speed, as Hercules does every few
/// hundred instructions.
pub(crate) const LOOK: u64 = 1024;

/// The instructions for which a CPU takes no I/O interruption after a
/// START I/O of its own, while it stays in the supervisor state and does
/// not wait (D97, [`Cpu::io_hold`]). MVS/CE's part monitor executes 203
/// from its START I/O to the unlock that the completion must not come
/// before, 652 at most with interruptions on the way; the IPL and the
/// jobs measured take no longer with this number.
pub(crate) const IO_HOLD: u64 = 4096;

/// How long a CPU in the problem state takes no I/O interruption after a
/// START I/O of its own, in TOD units (D139, [`Cpu::io_hold_until`]):
/// 200 µs, a model choice (N49). MVS/CE resumes a program that an I/O
/// interruption finds less than 112 µs after its dispatch, and its
/// dispatcher puts a program back on the CPU some 40 to 90 µs after that
/// CPU's START I/O; 120 µs was too little in this race, 150 µs not
/// always enough, 200 µs enough in every run. Each DASD operation of the
/// target systems' devices takes milliseconds by its manual.
pub(crate) const IO_HOLD_TIME: u64 = 200 * TOD_MICROSECOND;

/// Program interruption codes (GA22-7000-10, pp. 6-15 to 6-27).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u16)]
pub enum ProgramException {
    /// Code 1 (p. 6-21).
    Operation = 0x0001,
    /// Code 2 (p. 6-23).
    PrivilegedOperation = 0x0002,
    /// Code 3.
    Execute = 0x0003,
    /// Code 4.
    Protection = 0x0004,
    /// Code 5.
    Addressing = 0x0005,
    /// Code 6.
    Specification = 0x0006,
    /// Code 7.
    Data = 0x0007,
    /// Code 8.
    FixedPointOverflow = 0x0008,
    /// Code 9.
    FixedPointDivide = 0x0009,
    /// Code 10 (pp. 8-3, 8-5).
    DecimalOverflow = 0x000A,
    /// Code 11 (p. 8-5).
    DecimalDivide = 0x000B,
    /// Code 12 (p. 6-19).
    ExponentOverflow = 0x000C,
    /// Code 13 (pp. 6-19, 6-20).
    ExponentUnderflow = 0x000D,
    /// Code 14 (p. 6-25).
    Significance = 0x000E,
    /// Code 15 (p. 6-20).
    FloatingPointDivide = 0x000F,
    /// Code 16 (pp. 6-24, 6-25).
    SegmentTranslation = 0x0010,
    /// Code 17 (p. 6-22).
    PageTranslation = 0x0011,
    /// Code 18 (p. 6-27).
    TranslationSpecification = 0x0012,
    /// Code 19 (p. 6-25).
    SpecialOperation = 0x0013,
    /// Code 23 (p. 6-17).
    AsnTranslationSpecification = 0x0017,
    /// Code 28 (p. 6-25).
    SpaceSwitchEvent = 0x001C,
    /// Code 29: the HFP-square-root exception of ESA/390's square-root
    /// facility (SA22-7201-08, p. 6-24), a code that S/370 does not
    /// assign. The operation is suppressed.
    SquareRoot = 0x001D,
    /// Code 31 (p. 6-22).
    PcTranslationSpecification = 0x001F,
    /// Code 32 (p. 6-18).
    AfxTranslation = 0x0020,
    /// Code 33 (p. 6-18).
    AsxTranslation = 0x0021,
    /// Code 34 (pp. 6-20, 6-21).
    LxTranslation = 0x0022,
    /// Code 35 (p. 6-20).
    ExTranslation = 0x0023,
    /// Code 36 (p. 6-23).
    PrimaryAuthority = 0x0024,
    /// Code 37 (p. 6-24).
    SecondaryAuthority = 0x0025,
    /// Code 64 (p. 6-21).
    MonitorEvent = 0x0040,
    /// Code 128: a PER event alone (pp. 4-17, 6-15). With another
    /// exception, its code has bit 8 set too.
    Per = 0x0080,
}

impl ProgramException {
    /// Whether the exception nullifies the operation.
    pub(crate) fn nullifies(self) -> bool {
        matches!(
            self,
            Self::SegmentTranslation
                | Self::PageTranslation
                | Self::AfxTranslation
                | Self::AsxTranslation
                | Self::LxTranslation
                | Self::ExTranslation
                | Self::PrimaryAuthority
                | Self::SecondaryAuthority
        )
    }
}

/// The two interruption classes implemented so far. Old/new PSW and the
/// interruption identification in low storage (GA22-7000-10, pp. 6-6,
/// 6-14 and 6-15).
#[derive(Clone, Copy)]
enum Class {
    Program,
    SupervisorCall,
    External,
    Io,
    Restart,
}

impl Class {
    const fn old_psw(self) -> u32 {
        match self {
            Self::Program => 40,
            Self::SupervisorCall => 32,
            Self::External => 24,
            Self::Io => 56,
            Self::Restart => 8,
        }
    }
    const fn new_psw(self) -> u32 {
        match self {
            Self::Program => 104,
            Self::SupervisorCall => 96,
            Self::External => 88,
            Self::Io => 120,
            Self::Restart => 0,
        }
    }
    /// EC mode: byte zero, ILC byte, two-byte code; the external
    /// interruption stores only the code, at 134-135 (p. 6-10); the
    /// restart interruption stores nothing (p. 6-35).
    const fn identification(self) -> Option<u32> {
        match self {
            Self::Program => Some(140),
            Self::SupervisorCall => Some(136),
            Self::External => Some(134),
            Self::Io => Some(185),
            Self::Restart => None,
        }
    }
    /// The mark of an interruption with `code` in the ring of the signal
    /// log; none for an external one, which is marked where it is taken,
    /// with the CPU that signalled.
    const fn mark(self, code: u16) -> Option<crate::signal_log::Mark> {
        use crate::signal_log::Mark;
        match self {
            Self::Program => Some(Mark::Program(code)),
            Self::SupervisorCall => Some(Mark::SupervisorCall(code)),
            Self::External => None,
            Self::Io => Some(Mark::Io(code)),
            Self::Restart => Some(Mark::Restart),
        }
    }
}

impl From<Class> for InterruptionClass {
    fn from(class: Class) -> Self {
        match class {
            Class::Program => Self::Program,
            Class::SupervisorCall => Self::SupervisorCall,
            Class::External => Self::External,
            Class::Io => Self::Io,
            Class::Restart => Self::Restart,
        }
    }
}

/// Result of executing one step.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Step {
    /// An instruction was executed and completed normally.
    Executed,
    /// An instruction caused a program interruption, which was taken.
    ProgramInterruption(ProgramException),
    /// A SUPERVISOR CALL was executed and its interruption taken.
    SupervisorCall(u8),
    /// The next instruction could not be fetched; the program interruption
    /// was taken. No instruction was executed.
    FetchException(ProgramException),
    /// The VM assist validated a shadow page-table entry in place of the
    /// program interruption of a page-translation exception (GA22-7074-0,
    /// `crate::vma`), and the instruction is fetched again; or the
    /// shadow-table-bypass assist reflected that interruption to the
    /// virtual machine, whose program new PSW is current (D123). No
    /// instruction was executed, no interruption of the CPU taken.
    Validated,
    /// An external interruption was taken; no instruction was executed.
    ExternalInterruption(u16),
    /// An I/O interruption was taken for the device at this I/O address;
    /// no instruction was executed.
    IoInterruption(u16),
    /// A restart interruption was taken; no instruction was executed.
    RestartInterruption,
    /// The CPU is in the wait state; nothing was executed.
    Wait,
    /// The CPU is in the stopped state; nothing was executed.
    Stopped,
    /// The instruction or situation is not implemented yet. The CPU state
    /// is unchanged: an instruction is found not implemented before it
    /// changes anything, and the PSW is restored. (The other case, an
    /// interruption whose old PSW cannot be stored as the prefix area lies
    /// outside storage, which SET PREFIX prevents, may leave storage
    /// changed.)
    Unimplemented(String),
    /// DIAGNOSE X'008' asks the service element to carry out commands: the
    /// instruction has changed nothing yet and the PSW is the one before
    /// it. The CPU must not run until the answer has come
    /// ([`Cpu::answer`]), which completes the instruction.
    Service(crate::diagnose::Diagnose8),
    /// An address compare stopped the CPU (D218): before the instruction
    /// it matched, which the next start executes. The CPU is in the
    /// stopped state.
    Compared(crate::compare::Matched),
}

/// What a run fetches instructions from: the 2K block of the instruction
/// address (its address), its fetch context, and the instruction cache's
/// block if it is kept for this context.
struct RunFetch<'a> {
    base: u32,
    context: crate::icache::Context,
    block: crate::icache::Block<'a>,
    /// A block that keeps no instruction.
    none: crate::icache::Block<'a>,
}

impl RunFetch<'_> {
    /// Gives up the block where the storage keys changed since the run
    /// entered it (another CPU's SSK, D127): the run fetches its next
    /// instruction with the keys of now.
    #[inline(always)]
    fn renew_on_keys(&mut self, mem: &MainStorage) {
        if self.context[2] != mem.key_generation() {
            self.base = u32::MAX;
        }
    }
}

/// Why the loop of a run ended ([`Cpu::run_kept`]).
enum Kept {
    /// The next instruction is not kept with a handler: its text, or none
    /// if it could not be fetched.
    Left(Option<crate::icache::Text>),
    /// As many as asked for were executed.
    Limit,
    /// The instruction at this address, of this length, stopped.
    Stopped(Stop, u32, u32),
    /// An instruction compare stopped the CPU before the instruction
    /// (D218).
    Compared(crate::compare::Matched),
    /// A storage compare stopped the CPU at the end of the instruction
    /// just executed (D218).
    Matched(crate::compare::Matched),
}

/// What the loop of a run finds where it did not find an instruction with
/// a handler in its block ([`Cpu::run_enter`]).
enum Entered {
    /// The instruction is kept with this handler and these fields, in the
    /// block that is now the block of the run.
    Kept(crate::general::Stepper, crate::general::Op, bool),
    /// It is not kept (it lies across two blocks, or the program goes on
    /// writing it, D87), and was fetched now: what executes it in a run,
    /// its fields and its length.
    Fetched(crate::general::Stepper, crate::general::Op, u32),
    /// A run does not execute it by a handler: its text, or none if it
    /// could not be fetched.
    Other(Option<crate::icache::Text>),
}

/// Why an instruction did not complete normally.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Stop {
    /// A program exception; the interruption stores the given ILC.
    Exception(ProgramException, u8),
    /// SUPERVISOR CALL with its interruption code.
    SupervisorCall(u8),
    /// Not implemented yet: what is kept by the CPU
    /// ([`Cpu::unimplemented`]), so that an [`Exec`] result fits in a
    /// register.
    Unimplemented,
    /// In a run of instructions only: the instruction is not one that its
    /// handler of a run executes (EXECUTE, by its target; an instruction
    /// of the supervisor in the problem state), and has changed nothing.
    /// The run executes it as a step does, and ends with it.
    NotInRun,
    /// In a run of instructions only, and not a stop: the instruction
    /// completed and changed what the fetches of the run depend on (SET
    /// PSW KEY FROM ADDRESS: the key). The run goes on and enters its
    /// block anew.
    NewContext,
    /// In a run of instructions only, and not a stop: the instruction
    /// completed and serialized the CPU (GA22-7000-10 p. 5-33), which
    /// discards the instructions it fetched ahead (p. 5-27), and another
    /// CPU set a storage key since the run entered its block. The run goes
    /// on and fetches the next instruction with the keys of now (D127);
    /// where no key was set, the instruction does not stop the run.
    Serialized,
    /// DIAGNOSE X'008' asks the service element (`crate::diagnose`): the
    /// instruction has changed nothing yet; the answer completes it.
    Service,
}

impl From<Addressing> for Stop {
    fn from(_: Addressing) -> Self {
        exc(ProgramException::Addressing)
    }
}

pub(crate) type Exec<T = ()> = Result<T, Stop>;

/// What a run goes by that an instruction of the CP assist may change:
/// the PSW but for its instruction address, condition code and ILC; the
/// control registers; the CPU timer beyond the time that passes (as SPT
/// sets it); the context of operand accesses (the TLB purged with DAT on,
/// a storage key set). Taken before the instruction, compared after it.
#[derive(Clone, Copy)]
struct RunBasis {
    psw: Psw,
    cr: [u32; 16],
    cpu_timer: u64,
    base: u64,
    access: crate::acache::Context,
}

impl RunBasis {
    fn of(cpu: &Cpu, mem: &MainStorage) -> Self {
        Self {
            psw: cpu.psw,
            cr: cpu.cr,
            cpu_timer: cpu.cpu_timer,
            base: cpu.tod.base,
            access: cpu.access_context(mem),
        }
    }

    /// The instruction changed it: the run ends with it. The CPU timer
    /// has counted the time that passed with the clock (a host clock
    /// read by DSP0, DSP1 or DSP2), and is otherwise as it was.
    fn changed(&self, cpu: &Cpu, mem: &MainStorage) -> bool {
        let mut psw = cpu.psw;
        (psw.address, psw.cc, psw.ilc) = (self.psw.address, self.psw.cc, self.psw.ilc);
        let passed = cpu.tod.base.wrapping_sub(self.base);
        psw != self.psw
            || cpu.cr != self.cr
            || cpu.cpu_timer != self.cpu_timer.wrapping_sub(passed)
            || cpu.access_context(mem) != self.access
    }
}

/// The absolute address of a real address under the prefix `prefix`
/// (GA22-7000-10, "Prefixing", p. 3-12).
pub fn prefixed(prefix: u32, real: u32) -> u64 {
    let prefix = prefix & ADDR_MASK & !(PREFIX_AREA - 1);
    let abs = if real < PREFIX_AREA {
        real | prefix
    } else if real & !(PREFIX_AREA - 1) == prefix {
        real & (PREFIX_AREA - 1)
    } else {
        real
    };
    u64::from(abs)
}

/// ILC placeholder: replaced by the ILC of the executing instruction.
pub(crate) const ILC_OF_INSTRUCTION: u8 = u8::MAX;

/// A program exception that stores the ILC of the executing instruction.
pub(crate) fn exc(e: ProgramException) -> Stop {
    Stop::Exception(e, ILC_OF_INSTRUCTION)
}

/// The CPU states (pp. 4-2, 4-3). The check-stop state does not occur
/// yet.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum RunState {
    /// Instructions are executed and interruptions taken; the wait state
    /// is part of the operating state.
    #[default]
    Operating,
    /// No instructions are executed and no interruptions taken, except
    /// the restart interruption.
    Stopped,
    /// Initial program load is in progress or has failed: only a reset or
    /// another initial program load leaves the state.
    Load,
    /// The check-stop state (GA22-7000-10 pp. 4-2, 11-11; D118): no
    /// instructions are executed and no interruptions taken, which stay
    /// pending; the interval timer and the CPU timer stand, the TOD clock
    /// runs, and the channels of the CPU's channel set go on. Only a CPU
    /// reset leaves it, for the stopped state (p. 4-3). No hardware fails
    /// on Ferrite: the operator's command `checkstop` puts a CPU into it
    /// as a malfunction would ([`Cpu::check_stop`]).
    CheckStop,
}

/// The rate control's position (pp. 4-3, 4-36, 12-4): at instruction
/// step a load ends in the stopped state, and each start executes one
/// instruction and stops again ([`Cpu::start`]). The configuration keeps
/// each CPU's position as the operator set it
/// ([`crate::Configuration::set_rate`], D218 Q6); a load and stop (D179)
/// asks for the position for its load alone.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum RateControl {
    /// The process position: a load ends in the operating state, under
    /// the new PSW, and a start leaves the CPU operating.
    #[default]
    Process,
    /// The instruction-step position: a load ends in the stopped state,
    /// with the manual indicator on, and a start executes one
    /// instruction and stops again.
    InstructionStep,
}

/// The resets that act on a CPU alone (p. 4-32).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reset {
    /// CPU reset: the CPU is stopped and its local interruption
    /// conditions are cleared; registers and storage are unchanged.
    Cpu,
    /// Initial CPU reset: a CPU reset that also clears the PSW, the
    /// prefix, the CPU timer and the clock comparator, and sets the
    /// control registers to their initial values.
    InitialCpu,
}

/// Initial values of the control registers (pp. 4-10, 4-11): CR0 with
/// the interval-timer, interrupt-key and external-signal masks, CR2 with
/// all channel masks, CR14 with the check-stop control, synchronous MCEL
/// control and external-damage mask, CR15 with the MCEL address 512.
const INITIAL_CR: [(usize, u32); 4] = [
    (0, 0x0000_00E0),
    (2, 0xFFFF_FFFF),
    (14, 0xC200_0000),
    (15, 0x0000_0200),
];

/// An instruction of a facility that is not installed: an operation
/// exception (D56), and the operator is told once per facility what would
/// make it an instruction.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NotInstalled {
    /// The facility.
    pub facility: &'static ferrite_isa::Facility,
    /// The instruction's address.
    pub address: u32,
    /// The instruction's text.
    pub text: Vec<u8>,
}

/// Architected state of an S/370 CPU.
///
/// The fields lie in storage as they are declared here (`repr(C)`), in
/// the order of falling alignment, without padding between them: the
/// registers and what else is eight bytes wide, the general registers,
/// then the small fields. A compiler that orders the fields itself
/// moves others when one is added, and nobody sees it; with the order
/// declared a change of the layout is in the change's text (D103). So
/// a new field goes to the end, or to a place that is chosen for it,
/// and the assertions behind the structure say where the small fields
/// lie. No speed was measured to depend on these places.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[repr(C)]
pub struct Cpu {
    /// The first instruction executed of a facility that is not installed,
    /// one per facility, for the operator (FE0213I): taken by the caller
    /// of [`Cpu::run`].
    pub not_installed: Option<NotInstalled>,
    /// DIAGNOSE X'008' between its request and its completion
    /// (`crate::diagnose`).
    pub(crate) service: crate::diagnose::Service,
    /// The time-of-day clock.
    pub tod: TodClock,
    /// Current PSW. Its ILC field holds the ILC of the last instruction
    /// executed, as it would be stored by a BC-mode interruption.
    pub psw: Psw,
    /// The channels and devices, shared by the CPUs of the configuration,
    /// with the channel set connected to each CPU.
    pub io: crate::io::Io,
    /// The CPUs of the configuration, as far as this one must know them.
    pub config: crate::mp::Configuration,
    /// The translation-lookaside buffer.
    pub(crate) tlb: crate::dat::Tlb,
    /// The instructions fetched.
    pub(crate) icache: crate::icache::ICache,
    /// The blocks accessed by operands.
    pub(crate) acache: crate::acache::ACache,
    /// Control registers.
    pub cr: [u32; 16],
    /// Floating-point registers 0, 2, 4 and 6.
    pub fpr: [u64; 4],
    /// The additional floating-point registers of ESA/390's basic
    /// floating-point extensions: 1, 3, 5 and 7, then 8 to 15
    /// ([`Cpu::fp_reg`] has any of the sixteen by its number). No
    /// instruction reaches them without the facility.
    pub afp: [u64; 12],
    /// CPU identification as stored by STORE CPU ID: version code, CPU
    /// identification number, model number and maximum MCEL length.
    pub cpu_id: u64,
    /// The facilities installed (D56): an instruction of another facility
    /// is an operation exception (p. 6-21). The standard
    /// facilities of the catalogue, unless the configuration changes them
    /// ([`crate::mp::Configuration::with_facilities`]).
    pub facilities: FacilitySet,
    /// The facilities whose first instruction was noted.
    not_installed_noted: FacilitySet,
    /// The least value the CPU's next STORE CLOCK may store: two on the
    /// same CPU never store the same value while its clock runs (p. 4-25;
    /// D124).
    pub(crate) next_stck: u64,
    /// CPU timer (bit 0 is the sign; bit 51 is one microsecond).
    pub cpu_timer: u64,
    /// Clock comparator.
    pub clock_comparator: u64,
    /// Virtual time per step, in TOD units (bit 63); without a
    /// [`Self::host_clock`].
    pub time_per_instruction: u64,
    /// The time base of the real-time mode: with it, time passes with the
    /// host clock, read where the program can observe time
    /// ([`Cpu::sync_time`]), and not with the instructions.
    pub host_clock: Option<HostClock>,
    /// Interval-timer time not yet subtracted, in thirds of a TOD unit.
    pub(crate) interval_remainder: u64,
    /// The hold of I/O interruptions after a START I/O (D97): the
    /// instructions left of it, zero for none.
    ///
    /// Where the devices present their endings at once (the real-time
    /// mode, [`crate::Io::untimed`]), a channel program is over when its
    /// START I/O ends. On a machine it takes milliseconds, and a system
    /// counts on that: MVS's part monitor locks a paging data set's
    /// entry, starts the I/O and unlocks 203 instructions later; a
    /// completion before the unlock schedules a second part monitor,
    /// which another CPU runs, and which skips the locked entry for good.
    /// So after a START I/O or START I/O FAST RELEASE that was accepted
    /// (condition code 0), the CPU that issued it takes no I/O
    /// interruption while it stays in the supervisor state and does not
    /// wait, for `IO_HOLD` instructions at most, counted from its last
    /// such instruction; an instruction that ends in an interruption of
    /// its own (a supervisor call, a program interruption) counts as one
    /// of them, like any other. In the wait state there is no hold: a CPU
    /// that waits takes the interruption at once. In the problem state
    /// this count holds nothing, whatever is left of it
    /// (`Self::io_condition` tests the PSW itself), and the time of
    /// [`Self::io_hold_until`] holds instead (D139).
    ///
    /// Nothing of a device, a subchannel or a channel set changes: the
    /// ending is pending as ever, and TEST I/O stores it. Only the CPU
    /// that issued the instruction can take the interruption, as the
    /// channel set is connected to it, so no other CPU is concerned. No
    /// time of the host passes for a hold: a CPU that executes nothing
    /// (its thread held up, or waiting for another CPU by D96) keeps it.
    /// With devices that take their times (virtual time, the
    /// deterministic mode) there is none.
    ///
    /// Both holds, this count and [`Self::io_hold_until`], exist only
    /// where the devices are untimed, which is the real-time mode. In
    /// virtual time the devices take their times and neither is ever set,
    /// so neither has a place in `Self::next_io_event` or in the time
    /// that a waiting CPU skips.
    pub io_hold: u64,
    /// The hold of I/O interruptions from a CPU in the problem state after
    /// a START I/O (D139): the TOD value before which such a CPU takes
    /// none, zero for none.
    ///
    /// MVS resumes the program that an I/O interruption finds less than
    /// 112 µs after its dispatch, and goes to its dispatcher otherwise.
    /// With the devices untimed, the ending of the START I/O that a CPU's
    /// external interruption handler issues for another CPU is pending
    /// when the dispatcher puts a program back on that CPU, and D97 holds
    /// it only up to that point. So the CPU took it at the program's first
    /// instruction, MVS resumed the program, and the work that the
    /// ending made ready waited for the next entry to the dispatcher on
    /// that CPU, about a second later: a job beside a CPU loop on two CPUs
    /// waited 3 to 13 s where Hercules takes 1. So after a START I/O or
    /// START I/O FAST RELEASE that was accepted, where the devices are
    /// untimed, the CPU that issued it takes no I/O interruption while it
    /// is in the problem state and does not wait, until its TOD clock has
    /// passed the instruction's by `IO_HOLD_TIME`. In the supervisor
    /// state [`Self::io_hold`] holds as before; in the wait state nothing
    /// holds. Nothing of a device or subchannel changes, and the CPU
    /// executes on: only the interruption comes later. A reset ends it.
    pub io_hold_until: u64,
    /// What the CPU last found looking for an I/O interruption condition.
    pub(crate) io_summary: crate::io::IoSummary,
    /// PER: the controls in effect for the current instruction, the
    /// events recognized so far, whether a store-type operand byte lies in
    /// the storage area, and whether the instruction stored.
    pub(crate) per: Cell<Option<crate::per::PerControls>>,
    /// What is not implemented, of the instruction that stopped with
    /// [`Stop::Unimplemented`].
    unimplemented_what: std::cell::RefCell<String>,
    /// What the CPU keeps for the bound on its lead over a CPU that the
    /// host holds up, in a configuration whose CPUs are on threads
    /// ([`crate::mp::Configuration::bound_leads`]).
    pub(crate) lead: Option<Box<crate::lead::Lead>>,
    /// The storage keys' generation in the fetch context of the block a
    /// run executes from (`RunFetch`), set where the run enters a block:
    /// an instruction that serializes the CPU in the run compares it with
    /// the generation of now, and stops for the run to enter its block
    /// anew only where another CPU set a key since
    /// (`general::fast::serialized`, D127).
    pub(crate) run_keys: Cell<u64>,
    /// General registers.
    pub gpr: Registers,
    /// Prefix register.
    pub prefix: u32,
    /// The translation-exception address of the last segment- or
    /// page-translation exception, stored at locations 144-147.
    pub(crate) translation_exception: Cell<u32>,
    /// Why the instruction did not complete normally whose handler
    /// returned [`crate::general::STOPPED`], until the caller takes it.
    stop: Cell<Option<Stop>>,
    /// CPU address.
    pub cpu_address: u16,
    /// The manual interval-timer control is enabled: the interval timer
    /// at location 80 is updated.
    pub interval_timer: bool,
    /// Virtual time: in an enabled wait, time jumps to the next timer or
    /// I/O event. Off in the real-time mode, where time passes with the
    /// host clock.
    pub virtual_wait: bool,
    /// Interval-timer interruption condition.
    pub interval_timer_pending: bool,
    /// The virtual-interval-timer assist's interruption condition: a
    /// virtual machine's interval timer went negative (external code
    /// X'0100').
    pub vm_timer_pending: bool,
    /// Interrupt-key interruption condition.
    pub interrupt_key_pending: bool,
    /// The stop function has been requested.
    pub(crate) stop_pending: bool,
    /// Status is to be stored when the CPU has stopped.
    pub(crate) store_status_pending: bool,
    /// A restart interruption is pending.
    pub(crate) restart_pending: bool,
    /// The CPU state.
    pub state: RunState,
    /// A reset requested by SIGNAL PROCESSOR, performed at the end of
    /// the instruction.
    pub(crate) reset_pending: Option<Reset>,
    /// The data-exception code of the data exception that an instruction
    /// is about to end with, when it is not zero (X'FF', compare and
    /// trap; 1, an additional floating-point register that control
    /// register 0 does not allow): the program interruption takes it
    /// and leaves zero ([`Cpu::interrupt`]).
    pub(crate) data_exception_code: Cell<u8>,
    pub(crate) per_events: Cell<u8>,
    pub(crate) per_store_area: Cell<bool>,
    pub(crate) per_stored: Cell<bool>,
    /// The floating-point-control register of ESA/390's binary floating
    /// point (SA22-7201-08, p. 19-2): the IEEE masks in byte 0, the
    /// IEEE flags in byte 1, the data-exception code in byte 2 and the
    /// rounding mode in bits 30-31. No instruction reaches it without
    /// the facility. A CPU reset and an initial CPU reset keep it: the
    /// manual's list of what an initial CPU reset sets has no such
    /// register (p. 4-41).
    pub fpc: u32,
    /// The compare mode of FIX PAGE and SVC ASSIST watches MVS's path
    /// after one of them (D186, `crate::assist_check`): the CPU steps,
    /// and each step looks where it is. Never set without the mode.
    pub(crate) assist_watching: bool,
    /// The address compares and the rate control that apply to the CPU,
    /// as it took them at its last interruption point after the operator
    /// changed them (D218).
    pub(crate) tests: crate::compare::Local,
    /// The instructions executed since the CPU was made, at the power-on
    /// reset ([`Cpu::instructions`]).
    pub(crate) instructions: u64,
    /// The operator altered the PSW in the stopped state, and the CPU has
    /// not checked it since (D244, `crate::alter`): it does at its first
    /// interruption point in the operating state. An interruption, a
    /// load and an initial CPU reset replace the PSW, and end it. It is
    /// the structure's last field (D103).
    pub(crate) psw_altered: bool,
}

/// Whether `step`, which the execution of an instruction ended with,
/// executed none ([`Cpu::instructions`]): an instruction that could not
/// be fetched, one not implemented, or one whose page-translation
/// exception the VM assist took, validating a shadow entry or
/// reflecting the fault. What a storage compare's stop at the end of
/// the instruction makes of the step comes after.
fn executed_none(step: &Step) -> bool {
    matches!(
        step,
        Step::FetchException(_) | Step::Unimplemented(_) | Step::Validated
    )
}

/// The small fields' places, counted from the general registers (D103):
/// the same on every host, since none of them has a host's type. The
/// general registers' own place is held for x86-64 Linux, where the
/// gate runs: a field in front of them that grows is noticed there.
const _: () = {
    use core::mem::offset_of;
    let base = offset_of!(Cpu, gpr);
    assert!(offset_of!(Cpu, prefix) == base + 132);
    assert!(offset_of!(Cpu, translation_exception) == base + 136);
    assert!(offset_of!(Cpu, stop) == base + 140);
    assert!(offset_of!(Cpu, cpu_address) == base + 144);
    assert!(offset_of!(Cpu, interval_timer) == base + 146);
    assert!(offset_of!(Cpu, virtual_wait) == base + 147);
    assert!(offset_of!(Cpu, interval_timer_pending) == base + 148);
    assert!(offset_of!(Cpu, vm_timer_pending) == base + 149);
    assert!(offset_of!(Cpu, interrupt_key_pending) == base + 150);
    assert!(offset_of!(Cpu, stop_pending) == base + 151);
    assert!(offset_of!(Cpu, store_status_pending) == base + 152);
    assert!(offset_of!(Cpu, restart_pending) == base + 153);
    assert!(offset_of!(Cpu, state) == base + 154);
    assert!(offset_of!(Cpu, reset_pending) == base + 155);
    assert!(offset_of!(Cpu, data_exception_code) == base + 156);
    assert!(offset_of!(Cpu, per_events) == base + 157);
    assert!(offset_of!(Cpu, per_store_area) == base + 158);
    assert!(offset_of!(Cpu, per_stored) == base + 159);
    assert!(offset_of!(Cpu, fpc) == base + 160);
    assert!(offset_of!(Cpu, assist_watching) == base + 164);
};

#[cfg(all(target_arch = "x86_64", target_os = "linux"))]
const _: () = assert!(core::mem::offset_of!(Cpu, gpr) == 656);

/// Marks the path of its call as unlikely, so that the other is laid out
/// as the straight one.
#[cold]
#[inline]
fn unlikely() {}

/// A base or index field of zero, decoded: no register takes part in the
/// address ([`Registers::part`]).
pub(crate) const NO_REGISTER: usize = 16;

/// The general registers. While PER general-register-alteration events
/// are enabled, every assignment to a register is recorded: an
/// instruction alters a register when it places a value in it, even the
/// same value (p. 4-20).
///
/// After the sixteen registers come zeros: the value in an address of a
/// base or index field that designates no register, decoded as
/// `NO_REGISTER` (`Registers::part`).
#[derive(Clone, Default)]
pub struct Registers {
    values: [u32; 32],
    /// The registers assigned since the last [`Registers::take_altered`],
    /// in the bit order of CR9 bits 16-31 (GR0 leftmost), while recorded.
    altered: u16,
    recorded: bool,
}

impl Registers {
    /// The registers assigned since the last call.
    pub(crate) fn take_altered(&mut self) -> u16 {
        std::mem::take(&mut self.altered)
    }

    /// Whether assignments are recorded.
    pub(crate) fn record(&mut self, recorded: bool) {
        self.recorded = recorded;
    }

    /// The value in an address of a base or index field, decoded: of the
    /// register it designates, or zero for [`NO_REGISTER`].
    #[inline(always)]
    pub(crate) fn part(&self, field: usize) -> u32 {
        self.values[field & 31]
    }

    /// Records an assignment to register `r`.
    #[inline(always)]
    fn alter(&mut self, r: usize) {
        unlikely();
        self.altered |= 0x8000 >> r;
    }
}

impl From<[u32; 16]> for Registers {
    fn from(registers: [u32; 16]) -> Self {
        let mut values = [0; 32];
        values[..16].copy_from_slice(&registers);
        Self {
            values,
            altered: 0,
            recorded: false,
        }
    }
}

impl std::fmt::Debug for Registers {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_list().entries(self.iter()).finish()
    }
}

impl Deref for Registers {
    type Target = [u32; 16];
    #[inline(always)]
    fn deref(&self) -> &[u32; 16] {
        self.values.first_chunk().expect("sixteen registers")
    }
}

impl Index<usize> for Registers {
    type Output = u32;
    #[inline(always)]
    fn index(&self, r: usize) -> &u32 {
        &self.values[..16][r]
    }
}

impl IndexMut<usize> for Registers {
    #[inline(always)]
    fn index_mut(&mut self, r: usize) -> &mut u32 {
        if self.recorded {
            self.alter(r);
        }
        &mut self.values[..16][r]
    }
}

impl PartialEq for Registers {
    fn eq(&self, other: &Self) -> bool {
        self.values == other.values
    }
}

impl Eq for Registers {}

/// The CPU identification of a new CPU until the support element sets one:
/// version code X'00', CPU identification number 000001, model number 0370,
/// no machine-check extended logout.
pub const DEFAULT_CPU_ID: u64 = 0x0000_0001_0370_0000;

impl Cpu {
    /// A CPU with all-zero state, the default CPU identification, a set
    /// TOD clock at zero, a step time of a quarter microsecond, the
    /// interval timer enabled, alone in its configuration (CPU address 0,
    /// channel set 0 connected; [`crate::mp::configuration`] makes
    /// several).
    pub fn new() -> Self {
        Self {
            cpu_id: DEFAULT_CPU_ID,
            facilities: ferrite_isa::S370_STANDARD_FACILITIES,
            time_per_instruction: TOD_MICROSECOND / 4,
            virtual_wait: true,
            interval_timer: true,
            ..Self::default()
        }
    }

    /// Notes an instruction of a facility that is not installed, the first
    /// of its facility ([`Cpu::not_installed`]).
    #[cold]
    pub(crate) fn note_not_installed(
        &mut self,
        facility: &'static ferrite_isa::Facility,
        address: u32,
        insn: &[u8; 6],
    ) {
        if !self.not_installed_noted.contains(facility.index) {
            self.not_installed_noted.insert(facility.index);
            self.not_installed = Some(NotInstalled {
                facility,
                address: address & ADDR_MASK,
                text: insn[..ferrite_isa::length(insn[0])].to_vec(),
            });
        }
    }

    /// The instructions the CPU executed since it was made, at the
    /// power-on reset: `status`'s count (FE0304I) and the SE API's
    /// `instructions` (D220). An instruction counts once, whether it
    /// completed or ended in a program interruption, in a step or in a
    /// run; an interruption taken between instructions, the wait state
    /// and the stopped state count none, and neither does an instruction
    /// that could not be fetched, one not implemented, one whose
    /// page-translation exception the VM assist took, or a stop by an
    /// instruction compare before its instruction (D218).
    pub fn instructions(&self) -> u64 {
        self.instructions
    }

    /// The channel set connected to this CPU, if any.
    pub fn channel_set(&self) -> Option<u16> {
        self.io.channel_set(self.cpu_address)
    }

    /// The CPU whose external call is pending in this one (SIGP).
    pub fn external_call(&self) -> Option<u16> {
        self.config.external_call(self.cpu_address)
    }

    /// The emergency signals pending in this CPU, a bit per sending CPU
    /// (bit k for CPU k).
    pub fn emergency_signals(&self) -> u32 {
        self.config.emergency_signals(self.cpu_address)
    }

    /// Performs the orders SIGNAL PROCESSOR left for this CPU (p. 4-39): a
    /// reset first, then start, stop, restart, stop and store status. Each
    /// stays in the mailbox, the CPU busy to the others, until it is
    /// performed (p. 4-40): a reset and a start here, a stop when the CPU
    /// has stopped ([`Self::interrupt_point`]; here if it is stopped
    /// already), a stop and store status when the status is stored, a
    /// restart when its interruption is taken. The CPU comes here at each
    /// interruption point while an order is there, so that what remains is
    /// asked for again; that changes nothing.
    fn take_orders(&mut self, mem: &MainStorage) {
        use crate::mp::order;
        let orders = self.config.orders(self.cpu_address);
        crate::signal_log::performs(self, orders);
        let reset = if orders & order::INITIAL_CPU_RESET != 0 {
            Some(Reset::InitialCpu)
        } else if orders & order::CPU_RESET != 0 {
            Some(Reset::Cpu)
        } else {
            None
        };
        if let Some(kind) = reset {
            // The orders accepted before the reset and not yet performed
            // are lost with it (p. 4-41); an order after it was refused as
            // busy until now.
            self.reset_with(kind, false);
            self.config
                .performed(self.cpu_address, orders & !order::NOT_SIGP);
        } else if self.state == RunState::CheckStop {
            // In the check-stop state SIGNAL PROCESSOR accepts only the
            // resets (p. 4-42); the orders the CPU had accepted before it
            // entered the state were dropped then (N29).
            self.config
                .performed(self.cpu_address, orders & !order::NOT_SIGP);
        } else if self.state == RunState::Load {
            // In the load state start, stop, restart and stop and store
            // status are not effective (p. 4-39): performed without
            // effect, so that nothing is pending when the load state
            // ends and the CPU is not busy for them. SIGNAL PROCESSOR
            // does not give them to a CPU in the state; an address
            // compare's stop of every CPU may.
            let functions = order::START | order::STOP | order::RESTART | order::STORE_STATUS;
            self.config.performed(self.cpu_address, orders & functions);
        } else {
            if orders & order::START != 0 {
                self.start();
            }
            if orders & (order::STOP | order::STORE_STATUS) != 0 {
                if self.state == RunState::Stopped {
                    self.config
                        .performed(self.cpu_address, orders & order::STOP);
                } else {
                    self.stop_pending = true;
                }
            }
            if orders & order::STORE_STATUS != 0 {
                self.store_status_pending = true;
            }
            if orders & order::RESTART != 0 {
                self.restart_pending = true;
            }
            self.config
                .performed(self.cpu_address, orders & order::START);
        }
        if orders & order::PURGE_TLB != 0 {
            self.tlb.clear();
            self.config.performed(self.cpu_address, order::PURGE_TLB);
        }
        if orders & order::TESTS != 0 {
            self.take_tests(mem);
        }
    }

    /// Takes the address compares and the rate control that apply now
    /// (D218). A new generation of the keys is a new context of the
    /// caches of instructions and accesses, which each run and each step
    /// put in use again: no entry made before is used, so that each
    /// reference from here on is made where the checks that the compares
    /// need are. The instruction a compare stopped the CPU before stays
    /// one to execute without a match, and a match pending stays, with
    /// the address its PSW has.
    pub(crate) fn take_tests(&mut self, mem: &MainStorage) {
        // Performed before the copy is taken: a change made meanwhile is
        // an order again, taken at the next interruption point.
        self.config
            .performed(self.cpu_address, crate::mp::order::TESTS);
        let kept = std::mem::replace(&mut self.tests, self.config.tests_of(self.cpu_address));
        self.tests.skip = kept.skip;
        self.tests.at = kept.at;
        self.tests.matched = kept.matched;
        self.tests.started = kept.started;
        self.tests.stepping = kept.stepping;
        self.tests.record = kept.record;
        mem.renew_key_generation();
    }

    /// CPU serialization (GA22-7000-10 pp. 5-33, 5-34): the CPU's earlier
    /// stores are completed, as other CPUs observe them, before its later
    /// fetches; between the others the order of acquire loads and release
    /// stores holds already (`ferrite_mem`). Alone in its configuration, no
    /// other CPU observes it.
    #[inline]
    pub(crate) fn serialize(&self) {
        if self.config.cpus() > 1 {
            std::sync::atomic::fence(std::sync::atomic::Ordering::SeqCst);
        }
    }

    /// Makes the CPU's state known to the other CPUs of the
    /// configuration.
    #[inline]
    pub(crate) fn publish(&self) {
        self.config.publish(self.cpu_address, self.state);
    }

    /// The operator presses the interrupt key.
    pub fn press_interrupt_key(&mut self) {
        self.interrupt_key_pending = true;
    }

    /// The end of a load, whose new PSW is `psw`, as `end_load` does it. A
    /// PSW that is not valid on this CPU does not complete the load: the
    /// CPU is in the load state, its load indicator on (p. 6-9), and its
    /// current PSW stays as it was.
    pub fn end_load_checked(&mut self, psw: Psw, rate: RateControl) -> Result<(), crate::IplError> {
        if !self.accepts(&psw) {
            self.state = RunState::Load;
            self.publish();
            return Err(crate::IplError::InvalidPsw);
        }
        self.end_load(psw, rate);
        Ok(())
    }

    /// The end of a load that loaded `psw` (pp. 4-3, 4-36): the CPU leaves
    /// the load state for the operating state with the rate control at
    /// the process position, or for the stopped state at the
    /// instruction-step position: where `rate` asks for it (load and
    /// stop, D179) or where the CPU's rate control is set there (D218
    /// Q6). The new state is published once, so that the other CPUs and
    /// SIGNAL PROCESSOR never see a CPU operating that stays stopped.
    pub(crate) fn end_load(&mut self, psw: Psw, rate: RateControl) {
        self.psw = psw;
        self.psw_altered = false;
        self.tests.stepping = false;
        self.tests.record.begin(false);
        let step = rate == RateControl::InstructionStep
            || self.config.rate(self.cpu_address) == RateControl::InstructionStep;
        self.state = if step {
            RunState::Stopped
        } else {
            RunState::Operating
        };
        self.publish();
    }

    /// The start function (start key, SIGP start): a stopped CPU enters
    /// the operating state (p. 4-2). At the instruction-step position it
    /// executes one instruction and stops again (D218 Q6): it begins the
    /// step at its next interruption point, with the rate control as it
    /// takes it there.
    pub fn start(&mut self) {
        if self.state == RunState::Stopped {
            self.state = RunState::Operating;
            self.tests.started = true;
            self.tests.record.begin(false);
        }
        self.publish();
    }

    /// The stop function (stop key, SIGP stop): the CPU stops after the
    /// current instruction and after the pending interruptions for which
    /// it is enabled (pp. 4-2, 6-37). The stop key is effective only in
    /// the operating state (p. 12-4): in the stopped, load and check-stop
    /// states no stop stays pending to stop the CPU later, at its next
    /// start or when its load ends.
    pub fn stop(&mut self) {
        if self.state == RunState::Operating {
            self.stop_pending = true;
        }
    }

    /// The restart key: a restart interruption, taken after the other
    /// pending interruptions, or at once in the stopped state (p. 6-35).
    pub fn restart(&mut self) {
        self.restart_pending = true;
    }

    /// Whether the stop function or a restart interruption is pending:
    /// the CPU's next interruption point performs it, after the pending
    /// interruptions for which it is enabled.
    pub fn stop_or_restart_pending(&self) -> bool {
        self.stop_pending || self.restart_pending
    }

    /// The CPU enters the check-stop state, as a machine malfunction would
    /// put it there (D118 Q1, Q4): the operator's command `checkstop`,
    /// since no hardware fails on Ferrite. It executes no instructions and
    /// takes no interruptions from now on, until a CPU reset (p. 4-3). The
    /// orders of SIGNAL PROCESSOR it had accepted and not yet performed
    /// are dropped, a reset order excepted: the manual has no rule for
    /// them (a model choice, N29); a stop or store status still pending
    /// has no meaning in the state. Every other CPU of the configuration
    /// gets a malfunction alert from this one (pp. 6-12, 6-13). A CPU in
    /// the state already stays in it, and sends nothing.
    pub fn check_stop(&mut self, mem: &MainStorage) {
        use crate::mp::order;
        if self.state == RunState::CheckStop {
            return;
        }
        // The time until now passes in the state the CPU was in.
        self.sync_time(mem);
        self.state = RunState::CheckStop;
        self.stop_pending = false;
        self.store_status_pending = false;
        let resets = order::CPU_RESET | order::INITIAL_CPU_RESET | order::NOT_SIGP;
        self.config.enter_check_stop(self.cpu_address, resets);
    }

    /// Clears the TLB, as PURGE TLB does: after the operator altered
    /// storage, so that the CPU translates by the tables as they are now
    /// (the manual says nothing of a manual alter and the TLB,
    /// GA22-7000-10 p. 12-2).
    pub fn purge_tlb(&mut self) {
        self.tlb.clear();
    }

    /// Performs a CPU reset or an initial CPU reset (pp. 4-32 to 4-34).
    /// The CPU is stopped, also from the check-stop state (p. 4-3);
    /// pending stop, store-status and restart requests and the CPU-local
    /// external conditions are cleared (the interval-timer and
    /// interrupt-key conditions count as CPU-local, and the malfunction
    /// alerts, p. 6-13), and so are the orders of SIGNAL PROCESSOR not
    /// yet performed.
    pub fn reset(&mut self, kind: Reset) {
        self.reset_with(kind, true);
    }

    /// The reset, from outside SIGNAL PROCESSOR (`orders`: its orders not
    /// yet performed are lost, p. 4-41) or by one of its orders.
    fn reset_with(&mut self, kind: Reset, orders: bool) {
        // The CPU reset, and so every reset, clears the TLB (p. 4-33).
        self.tlb.clear();
        self.state = RunState::Stopped;
        self.stop_pending = false;
        self.store_status_pending = false;
        self.restart_pending = false;
        self.reset_pending = None;
        self.tests.record.begin(false);
        // The external call, emergency signals and malfunction alerts
        // pending (pp. 6-11 to 6-13), and the orders not yet performed
        // (p. 4-41).
        self.config.clear_signals(self.cpu_address);
        // The state is known before the orders are gone, as at a stop: a
        // CPU that senses this one, which it reset by an order, finds it
        // busy or stopped.
        self.publish();
        if orders {
            self.config.drop_orders(self.cpu_address);
        }
        self.interval_timer_pending = false;
        self.vm_timer_pending = false;
        self.interrupt_key_pending = false;
        // A DIAGNOSE X'008' that waits is forgotten.
        self.forget_service();
        // What a START I/O before the reset left (D97, D139).
        self.io_hold = 0;
        self.io_hold_until = 0;
        if kind == Reset::InitialCpu {
            self.psw = Psw::default();
            self.psw_altered = false;
            self.prefix = 0;
            self.cpu_timer = 0;
            self.clock_comparator = 0;
            self.cr = [0; 16];
            for (r, value) in INITIAL_CR {
                self.cr[r] = value;
            }
        }
    }

    /// Store status (p. 4-37): the CPU timer, clock comparator, current
    /// PSW, prefix, floating-point, general and control registers at
    /// absolute locations 216-511. A BC-mode PSW is stored with a zero
    /// interruption code; model choice, as on the oracle: with the ILC of
    /// the last instruction (it is unpredictable).
    ///
    /// With the basic floating-point extensions installed ESA/390 also
    /// stores registers 0-15 and the floating-point-control register in an
    /// extended save area when bit 2 of control register 14 is one
    /// (SA22-7201-08, p. 4-44). On an S/370 that bit is the
    /// I/O-extended-logout control (GA22-7000-10, p. 11-29), which MVS sets
    /// with that meaning: here it keeps it, and store status has S/370's
    /// places alone (N20).
    pub fn store_status(&self, mem: &MainStorage) -> Result<(), String> {
        self.store_status_at(mem, 0)
    }

    /// The fields of store status in the 512 bytes at the absolute
    /// address `base`: 216-231, 256-267, 352-511. Nothing else of them
    /// is stored: an S/370 has no access registers for 288-351. The
    /// storage compares see each field stored (D218).
    fn store_status_at(&self, mem: &MainStorage, base: u64) -> Result<(), String> {
        let mut psw = self.psw;
        if !psw.ec {
            psw.interruption_code = 0;
        }
        let mut fields: Vec<(u64, Vec<u8>)> = vec![
            (216, self.cpu_timer_value().to_be_bytes().to_vec()),
            (224, self.clock_comparator.to_be_bytes().to_vec()),
            (256, psw.to_bytes().to_vec()),
            (264, self.prefix.to_be_bytes().to_vec()),
        ];
        fields.push((352, self.fpr.iter().flat_map(|f| f.to_be_bytes()).collect()));
        fields.push((384, self.gpr.iter().flat_map(|r| r.to_be_bytes()).collect()));
        fields.push((448, self.cr.iter().flat_map(|r| r.to_be_bytes()).collect()));
        for (offset, bytes) in fields {
            let abs = base + offset;
            mem.write(abs, &bytes)
                .and_then(|()| mem.mark(abs, true))
                .map_err(|_| "store status outside storage".to_string())?;
            self.status_referenced(abs, bytes.len());
        }
        Ok(())
    }

    /// Store extended status at address, the SIGNAL PROCESSOR order of the
    /// basic floating-point extensions (SA22-7201-08, pp. 4-47 to 4-49):
    /// the fields of store status in the 512-byte save area at `save`
    /// (Figure 4-13; bytes 0-211, 232-255 and 268-287 stay, and 288-351
    /// too, an S/370 having no access registers), and in the 4K extended
    /// save area at `extended` floating-point registers 0-15 at 0-127, the
    /// floating-point-control register at 128-131 and zeros at 132-143
    /// (Figure 4-14). Both addresses are absolute and were found
    /// available when the order was accepted.
    fn store_extended_status(
        &self,
        mem: &MainStorage,
        save: u32,
        extended: u32,
    ) -> Result<(), String> {
        self.store_status_at(mem, u64::from(save))?;
        let mut area = [0u8; 144];
        for r in 0..16 {
            area[8 * r..][..8].copy_from_slice(&self.fp_reg(r).to_be_bytes());
        }
        area[128..132].copy_from_slice(&self.fpc.to_be_bytes());
        let abs = u64::from(extended);
        mem.write(abs, &area)
            .and_then(|()| mem.mark(abs, true))
            .map_err(|_| "store extended status outside storage".to_string())?;
        self.status_referenced(abs, area.len());
        Ok(())
    }

    /// The actions between instructions, in the order of p. 6-36: a reset
    /// requested by SIGNAL PROCESSOR; one external interruption for which
    /// the CPU is enabled; the stop function, then store status; a restart
    /// interruption, which also leaves the stopped state. Returns the step
    /// if the CPU does not go on to an instruction. In the wait state with
    /// `advance`, virtual time first passes until the next timer condition
    /// if nothing else is pending.
    fn interrupt_point(
        &mut self,
        mem: &MainStorage,
        advance: bool,
    ) -> Result<Option<Step>, String> {
        use crate::mp::order;
        if self.config.orders(self.cpu_address) != 0 {
            self.take_orders(mem);
        }
        if let Some(kind) = self.reset_pending.take() {
            self.reset(kind);
        }
        // A start at the instruction-step position begins a step, with
        // the rate control the orders just taken may have changed (D218
        // Q6, N123 (9)); not where a reset stopped the CPU since. In the
        // wait state the CPU executes no instruction: it stops after the
        // pending interruptions (p. 12-4).
        if std::mem::take(&mut self.tests.started) && self.state == RunState::Operating {
            let steps = self.tests.steps();
            self.tests.stepping = steps && !self.psw.wait;
            self.tests.record.begin(steps);
            if steps && self.psw.wait {
                self.tests.record.executes_none(NotExecuted::Wait);
                self.stop_pending = true;
            }
        }
        if self.state == RunState::Operating {
            self.io.poll(
                self.cpu_address,
                mem,
                self.tod.base,
                crate::io::IoCompares::of(self),
            );
            let idle = self.psw.wait && !self.stop_pending && !self.restart_pending;
            if advance
                && self.virtual_wait
                && idle
                && self.external_condition().is_none()
                && self.io_condition().is_none()
            {
                let next = [self.next_timer_event(mem), self.next_io_event()];
                if let Some(units) = next.into_iter().flatten().min() {
                    self.elapse(mem, units);
                    // A storage compare's stop at the interval timer's
                    // update in the wait state: before the interruption
                    // the update may bring (D218, N123 (15)).
                    if self.tests.storage
                        && let Some(matched) = self.storage_stopped()
                    {
                        return Ok(Some(Step::Compared(matched)));
                    }
                }
            }
            if let Some(e) = self.external_condition() {
                self.take_external(mem, e)?;
                return Ok(Some(Step::ExternalInterruption(e.code)));
            }
            if let Some((address, c)) = self.io_condition() {
                self.take_io(mem, address, c)?;
                return Ok(Some(Step::IoInterruption(address)));
            }
            if self.stop_pending {
                self.stop_pending = false;
                self.state = RunState::Stopped;
                self.step_recording_ends();
                // Known before the order is performed: a CPU that finds
                // this one no longer busy finds it stopped.
                self.publish();
                self.config.performed(self.cpu_address, order::STOP);
            }
        }
        if self.state == RunState::Stopped && self.store_status_pending {
            self.store_status_pending = false;
            // The CPU timer stored is that of now.
            self.sync_time(mem);
            self.store_status(mem)?;
            self.config.performed(self.cpu_address, order::STORE_STATUS);
        }
        // Store extended status at address, accepted while the CPU was
        // stopped; it is performed whatever the state now, so that the
        // CPU does not stay busy for it.
        if self.config.orders(self.cpu_address) & order::STORE_EXTENDED != 0 {
            let (save, extended) = self.config.store_extended(self.cpu_address);
            self.sync_time(mem);
            self.store_extended_status(mem, save, extended)?;
            self.config
                .performed(self.cpu_address, order::STORE_EXTENDED);
        }
        // A restart is an interruption: in the check-stop state it stays
        // pending (p. 11-11), until a CPU reset clears it.
        if self.restart_pending && self.state != RunState::CheckStop {
            self.restart_pending = false;
            // From the stopped state at instruction step, as a start:
            // the interruption, one instruction, the stop (N123 (18)).
            if self.state == RunState::Stopped {
                self.tests.stepping = self.tests.steps();
                self.tests.record.begin(self.tests.stepping);
            }
            self.state = RunState::Operating;
            self.publish();
            crate::signal_log::restart(self);
            // Model choice, as on the oracle: a BC-mode old PSW has the ILC
            // of the last instruction (it is unpredictable, p. 6-35).
            self.interrupt(mem, Class::Restart, 0, self.psw.ilc)?;
            self.config.performed(self.cpu_address, order::RESTART);
            return Ok(Some(Step::RestartInterruption));
        }
        if self.state != RunState::Operating {
            return Ok(Some(Step::Stopped));
        }
        // A PSW the operator altered, as the CPU leaves the stopped state:
        // one that is not valid is an early specification exception with
        // ILC 0 (pp. 6-7, 6-9; D244), after the interruptions pending for
        // which the CPU is enabled, whose new PSW would have replaced it.
        if self.psw_altered {
            self.psw_altered = false;
            if !self.accepts(&self.psw) {
                let code = ProgramException::Specification;
                self.interrupt(mem, Class::Program, code as u16, 0)?;
                return Ok(Some(Step::FetchException(code)));
            }
        }
        if self.psw.wait {
            return Ok(Some(Step::Wait));
        }
        Ok(None)
    }

    /// Takes an external interruption: the CPU address of an emergency
    /// signal or external call at 132-133 (zeros in EC mode otherwise),
    /// the code, old PSW at 24, new PSW from 88. Model choice, as on the
    /// oracle: a BC-mode old PSW has the ILC of the last instruction (it is
    /// unpredictable, pp. 6-4, 6-10).
    fn take_external(&mut self, mem: &MainStorage, e: External) -> Result<(), String> {
        crate::signal_log::external(self, e.code, e.cpu);
        match e.cpu {
            Some(cpu) => self.store_implicit(mem, 132, &cpu.to_be_bytes())?,
            None if self.psw.ec => self.store_implicit(mem, 132, &[0, 0])?,
            None => {}
        }
        self.clear_external(e);
        self.interrupt(mem, Class::External, e.code, self.psw.ilc)
    }

    /// Takes an I/O interruption (p. 13-60): the CSW at location 64, the
    /// I/O address at 186-187 in the EC mode or in the old PSW in the BC
    /// mode, old PSW at 56, new PSW from 120. Model choice: a BC-mode old
    /// PSW has the ILC of the last instruction (it is unpredictable).
    fn take_io(
        &mut self,
        mem: &MainStorage,
        address: u16,
        c: ferrite_ccw::Completion,
    ) -> Result<(), String> {
        self.store_implicit(mem, 64, &c.csw().to_be_bytes())?;
        if self.io.traced(address) {
            ferrite_ccw::trace_line(format_args!(
                "trace {:03X}: I/O interruption, CSW {:016X}",
                address & 0xFFF,
                c.csw()
            ));
            crate::signal_log::io_interruption(self, address & 0xFFF, c.csw());
        }
        self.clear_io(address);
        self.interrupt(mem, Class::Io, address, self.psw.ilc)
    }

    /// Fetches and executes one instruction, including the interruption it
    /// causes. An exception during the instruction fetch is reported as
    /// [`Step::FetchException`]. A pending reset, external or restart
    /// interruption, or stop is acted on first, instead of an instruction.
    pub fn step(&mut self, mem: &MainStorage) -> Step {
        // The address in the PSW of the storage compares' matches at the
        // interruptions taken before the instruction (D218).
        self.tests.at = self.psw.address;
        // In a step the time does not pass to the next timer event in the
        // wait state: only what is pending now is taken (p. 12-4).
        let mut point = self.interrupt_point(mem, !self.tests.stepping);
        // A step in the wait state executes no instruction: the CPU stops
        // after the pending interruptions, of which there is none now.
        if self.tests.stepping && matches!(point, Ok(Some(Step::Wait))) {
            self.tests.stepping = false;
            self.tests.record.executes_none(NotExecuted::Wait);
            self.stop_pending = true;
            point = self.interrupt_point(mem, false);
        }
        // A storage compare's stop at the references of an interruption
        // or of store extended status: after them, before the next
        // instruction (D218 Q4 (b)).
        if self.tests.storage
            && point.is_ok()
            && let Some(matched) = self.storage_stopped()
        {
            point = Ok(Some(Step::Compared(matched)));
        }
        match point {
            Ok(Some(step)) => {
                self.publish();
                crate::signal_log::passed(self, mem, 0);
                return step;
            }
            Ok(None) => {}
            Err(what) => return Step::Unimplemented(what),
        }
        if !self.tests.compares.is_empty() {
            if let Some(matched) = self.instruction_compares(mem, self.psw.address) {
                self.publish();
                crate::signal_log::passed(self, mem, 0);
                return Step::Compared(matched);
            }
            self.tests.at = self.psw.address;
        }
        if self.assist_watching {
            self.watch_step(mem);
        }
        if let Some(ring) = crate::signal_log::ring(self.cpu_address) {
            ring.push(self.psw.address);
        }
        let psw = self.psw;
        let recording = self.tests.record.recording().is_some();
        if recording {
            self.step_record_begins();
        }
        let mut step = self.step_instruction(mem, psw);
        if recording {
            self.step_recorded(&step, psw);
        }
        if !executed_none(&step) {
            self.instructions += 1;
        }
        if !matches!(step, Step::Unimplemented(_) | Step::Service(_)) {
            self.elapse(mem, self.instruction_time());
            // A storage compare's stop, at the end of the instruction
            // (D218).
            if self.tests.storage
                && let Some(matched) = self.storage_stopped()
            {
                step = Step::Compared(matched);
            }
            // The instruction of a step, with what it caused: the CPU
            // stops after the pending interruptions (D218 Q6). A shadow
            // entry the VM assist validated, which leaves the PSW as it
            // was, executed nothing: the instruction is still to come.
            if self.tests.stepping && (step != Step::Validated || self.psw != psw) {
                self.tests.stepping = false;
                self.stop_pending = true;
            }
        }
        self.io_hold_passes(1);
        self.publish();
        crate::signal_log::passed(self, mem, 1);
        step
    }

    /// `n` instructions were executed: so much less is left of the hold
    /// of I/O interruptions (D97, [`Self::io_hold`]), and nothing where
    /// they left the CPU in the problem state or the wait state, so that
    /// a hold does not come back when the CPU is in the supervisor state
    /// again. The problem-state and wait bits change only by an
    /// instruction that ends a run or by an interruption, which executes
    /// no instruction, so the look where a step or a run ends sees every
    /// change.
    #[inline]
    pub(crate) fn io_hold_passes(&mut self, n: u64) {
        if self.io_hold == 0 {
            return;
        }
        let before = self.io_hold;
        self.io_hold = if self.psw.problem || self.psw.wait {
            0
        } else {
            before.saturating_sub(n)
        };
        if self.io_hold == 0 {
            self.io_hold_ended(before, n);
        }
    }

    /// A hold ended with `before` left of it before the last `n`
    /// instructions: counted where an I/O interruption is pending now,
    /// which the hold kept back, with the instructions executed since
    /// the START I/O. Only a build with the counters asks for the
    /// condition here ([`Self::io_condition`], which looks at what the
    /// CPU keeps of the devices' summary); a build without them asks
    /// where it next looks for interruptions, as ever.
    #[inline]
    fn io_hold_ended(&self, before: u64, n: u64) {
        if !cfg!(feature = "stats") {
            return;
        }
        if before <= n && !self.psw.problem && !self.psw.wait {
            crate::stats::count(crate::stats::Counter::IoHoldsOut, 1);
        }
        if self.io_condition().is_some() {
            crate::stats::count(crate::stats::Counter::IoHoldsKept, 1);
            let since = (IO_HOLD + 1 - before).saturating_add(n).saturating_sub(1);
            crate::stats::count_most(crate::stats::Counter::IoHoldLongest, since.min(IO_HOLD));
        }
    }

    /// Steps, as [`Self::step`] does, up to `limit` times, until a step is
    /// not an executed instruction; returns the steps made and the last
    /// step ([`Step::Executed`] if the limit was reached). The result is
    /// that of as many calls of [`Self::step`]: runs of the general
    /// instructions that have handlers of their own, fetched from the
    /// instruction cache, go without the checks between instructions,
    /// which they cannot change, until the next timer or I/O event for
    /// which the CPU is enabled; a run executes any other instruction it
    /// comes to as a step does, and ends with it, but for the I/O
    /// instructions, which are steps.
    pub fn run(&mut self, mem: &MainStorage, limit: u64) -> (u64, Step) {
        let ended = self.run_to(mem, limit);
        // Whether it is running now, for the other CPUs (`lead.rs`).
        self.lead_state();
        ended
    }

    fn run_to(&mut self, mem: &MainStorage, limit: u64) -> (u64, Step) {
        let mut done = 0;
        while done < limit {
            // Where the CPUs are on threads, each makes known that it
            // is running and how far it is, and waits for one that the
            // host holds up (`lead.rs`).
            self.lead_state();
            // A run ends where a hold of I/O interruptions does (D97), so
            // that the interruption is taken at the next instruction.
            let room = match self.io_hold {
                0 => limit - done,
                hold => hold.min(limit - done),
            };
            let (n, step) = self.run_general(mem, room);
            self.io_hold_passes(n);
            done += n;
            self.lead_count(n);
            crate::signal_log::passed(self, mem, n);
            if let Some(step) = step {
                if !matches!(step, Step::Executed | Step::Validated) {
                    return (done, step);
                }
                continue;
            }
            if done == limit {
                break;
            }
            let step = self.step(mem);
            done += 1;
            self.lead_count(1);
            if !matches!(step, Step::Executed | Step::Validated) {
                return (done, step);
            }
        }
        (done, Step::Executed)
    }

    /// Runs, as [`Self::run`] does, and goes on after an interruption that
    /// was taken (program, supervisor call, external, I/O, restart), up to
    /// `limit` steps: the steps made and the step it ended with, which is
    /// an interruption only at the limit. For a CPU's thread, which has
    /// nothing to do between an interruption and the instruction after it:
    /// what it does between its calls it then does once for as many steps,
    /// not for each supervisor call and each ending of an I/O operation.
    pub fn run_on(&mut self, mem: &MainStorage, limit: u64) -> (u64, Step) {
        let mut done = 0;
        loop {
            let (n, step) = self.run(mem, limit - done);
            done += n;
            let taken = matches!(
                step,
                Step::ProgramInterruption(_)
                    | Step::SupervisorCall(_)
                    | Step::FetchException(_)
                    | Step::ExternalInterruption(_)
                    | Step::IoInterruption(_)
                    | Step::RestartInterruption
            );
            if !taken || done >= limit {
                return (done, step);
            }
        }
    }

    /// Executes general instructions with handlers of their own from the
    /// instruction cache, up to `limit`, while nothing is due between
    /// them, and with them the instruction that is none of these, which
    /// ends the run ([`Self::run_last`]; an I/O instruction ends it
    /// before): the steps made and, if the last of them ended the run,
    /// its step.
    fn run_general(&mut self, mem: &MainStorage, limit: u64) -> (u64, Option<Step>) {
        // What the checks between instructions would find: nothing.
        if self.state != RunState::Operating
            || self.psw.wait
            || self.reset_pending.is_some()
            || self.stop_pending
            || self.restart_pending
            || self.config.orders(self.cpu_address) != 0
            || !self.tod.running()
            || self.per_controls_in_effect()
            || self.assist_watching
            // At instruction step the CPU steps, and a start is taken at
            // a step's interruption point (D218).
            || self.tests.steps()
            || self.tests.started
            || crate::signal_log::stepping(self.cpu_address)
        {
            return (0, None);
        }
        // The devices are asked as a step asks them before its
        // instruction, where one of them signalled or a timer of theirs
        // is due: a run that follows a run has no step between them, and
        // with a host clock no run is bounded by the devices' timers.
        self.io.poll(
            self.cpu_address,
            mem,
            self.tod.base,
            crate::io::IoCompares::of(self),
        );
        if self.external_condition().is_some() || self.io_condition().is_some() {
            return (0, None);
        }
        // The handlers change no mask, key, control register or timer:
        // only time brings an interruption condition.
        let timer = self
            .next_timer_event(mem)
            .map_or(u64::MAX, |units| self.tod.base.saturating_add(units));
        // The devices' timers too, whatever the masks, and the end of a
        // hold of I/O interruptions in the problem state (D139), which a
        // run does not change: the instructions that change the state end
        // it.
        let deadline = timer
            .min(self.io_summary_next())
            .min(self.io.timers(self.cpu_address))
            .min(self.io_hold_end().unwrap_or(u64::MAX));
        let units = self.instruction_time();
        // The checks before the k-th instruction would see the clock at
        // tod + k·units: the run ends before an event is due, and the time
        // of its instructions passes at its end. Location 80 changes
        // between the instructions after which a decrement of the interval
        // timer is due, as in steps: there the run passes the time of its
        // instructions so far, and goes on unless an interruption is due.
        // With a host clock no time passes with the instructions: the run
        // goes to its limit, unless a STORE CLOCK brings a condition, and
        // looks every LOOK instructions for what another CPU made pending
        // by SIGP (D53).
        let mut max = limit;
        if deadline != u64::MAX && units != 0 {
            max = max.min(deadline.saturating_sub(self.tod.base).div_ceil(units));
        }
        let look = if units == 0 { LOOK } else { u64::MAX };
        let mut end = max
            .min(self.instructions_to_interval_decrement(units))
            .min(look);
        let mut passed = 0;
        let icache = self.icache.clone();
        let Some(none) = icache.none(mem) else {
            return (0, None);
        };
        let mut fetch = RunFetch {
            base: u32::MAX,
            context: [0; 4],
            block: none,
            none,
        };
        self.acache.enable(mem, &self.access_context(mem));
        // The ring of the signal log, which has each instruction executed,
        // the instruction compares, which each instruction is compared
        // with before it, and the storage compares, whose stop comes at
        // the end of an instruction (D218): each makes the run take its
        // observed path. A change of the compares is taken between runs.
        let ring = crate::signal_log::ring(self.cpu_address);
        let compares = self.tests.instructions();
        let storage = self.tests.storage;
        // The instructions executed are end - left.
        let mut left = end;
        loop {
            // A storage compare's stop at the end of the instruction that
            // ended the kept ones with a new context or a serialization
            // (D218): the run ends after it.
            if storage && let Some(matched) = self.storage_stopped() {
                return self.run_matched(mem, matched, end - left, passed, units);
            }
            if left == 0 {
                let n = end;
                self.elapse(mem, (n - passed) * units);
                passed = n;
                // A storage compare's stop at the interval timer's update
                // that the time brought (D218): at the end of the
                // instruction, before an interruption it makes due, as in
                // steps.
                if storage && let Some(matched) = self.storage_stopped() {
                    return self.run_matched(mem, matched, n, passed, units);
                }
                if n == max {
                    crate::stats::count(crate::stats::Counter::EndLimit, 1);
                    break;
                }
                // An interruption due after a decrement of the interval
                // timer; with a host clock, at a look: an external call
                // or emergency signal another CPU made pending by SIGP,
                // or an order. And the look at the other CPUs' progress
                // (`lead.rs`).
                self.lead_look(n);
                let due = self.external_condition().is_some()
                    || self.config.orders(self.cpu_address) != 0;
                if due {
                    crate::stats::count(crate::stats::Counter::EndInterruption, 1);
                    break;
                }
                // The reference bits another CPU reset (RRB) since the
                // access cache was put in use: its entries took them as
                // set, and are not used for another generation of the
                // keys. A key another CPU set took effect at the next
                // access; the run's block of instructions is fetched
                // again where the keys changed.
                self.acache.enable(mem, &self.access_context(mem));
                fetch.renew_on_keys(mem);
                crate::signal_log::look(self, mem);
                end = max
                    .min(n.saturating_add(self.instructions_to_interval_decrement(units)))
                    .min(n.saturating_add(look));
                left = end - n;
            }
            // The instructions kept, by their handlers.
            let (after, kept) = if ring.is_some() || compares || storage {
                self.run_kept::<true>(mem, &icache, &mut fetch, left, ring, compares)
            } else {
                self.run_kept::<false>(mem, &icache, &mut fetch, left, None, false)
            };
            left = after;
            // The instruction left to this path, and whether it was
            // compared before its handler.
            let (text, compared) = match kept {
                Kept::Limit => continue,
                Kept::Stopped(Stop::NotInRun, ia, _) => {
                    // Its handler left the instruction as it was: the run
                    // executes it as a step does, from what its block
                    // keeps of it (the handler was called for an
                    // instruction of that block). One that is not kept
                    // is the step's. Either pushes it to the ring again.
                    if let Some(ring) = ring {
                        ring.unpush();
                    }
                    let Some(text) = fetch.block.get(ia) else {
                        // The step executes it, which does not compare it
                        // again (D218).
                        if compares {
                            self.tests.skip = Some(ia);
                        }
                        crate::stats::count(crate::stats::Counter::EndInstruction, 1);
                        crate::stats::count_end(0x44);
                        break;
                    };
                    (text, true)
                }
                Kept::Stopped(Stop::NewContext, ..) => {
                    // The instruction completed: the run has no block, as
                    // when it began, and fetches the next instruction in
                    // the context that is now.
                    fetch.base = u32::MAX;
                    left -= 1;
                    continue;
                }
                Kept::Stopped(Stop::Serialized, ..) => {
                    // The instruction completed, and another CPU set a key
                    // since the run entered its block: the run fetches the
                    // next instruction with the keys of now.
                    crate::stats::count(crate::stats::Counter::SerializedStops, 1);
                    fetch.renew_on_keys(mem);
                    left -= 1;
                    continue;
                }
                Kept::Stopped(stop, ia, len) => {
                    return self.run_stopped(mem, stop, ia, len, end - left, passed, units);
                }
                Kept::Left(None) => {
                    crate::stats::count(crate::stats::Counter::EndFetch, 1);
                    break;
                }
                Kept::Compared(matched) => {
                    return self.run_compared(mem, matched, end - left, passed, units);
                }
                Kept::Matched(matched) => {
                    return self.run_matched(mem, matched, end - left, passed, units);
                }
                Kept::Left(Some(text)) => (text, false),
            };
            // One that a run does not execute by a handler. An I/O
            // instruction is the step's: the run ends before it.
            let ia = self.psw.address;
            let op = text.byte(0);
            if self.asks_the_devices(mem, text, ia) {
                crate::stats::count(crate::stats::Counter::EndInstruction, 1);
                crate::stats::count_end(op);
                break;
            }
            if compares
                && !compared
                && let Some(matched) = self.instruction_compares(mem, ia)
            {
                return self.run_compared(mem, matched, end - left, passed, units);
            }
            if let Some(ring) = ring {
                ring.push(ia);
            }
            if storage {
                self.tests.at = ia;
            }
            // The time of the instructions so far passes first, so that
            // the clock and the timers are as in steps.
            let n = end - left;
            self.elapse(mem, (n - passed) * units);
            passed = n;
            let stck = op == 0xB2 && text.byte(1) == 0x05;
            // STOSM in the supervisor state, unless in the EC mode it
            // turns on a bit other than the I/O and external masks: PER or
            // DAT, which change what a run goes by, or a bit that must be
            // zero, a specification exception (D126). In the BC mode bits
            // 0-6 are channel masks (GA22-7000-10, p. 4-8).
            let stosm = op == 0xAD
                && !self.psw.problem
                && (!self.psw.ec || text.byte(1) & !self.psw.system_mask & !STOSM_EC_RUN == 0);
            if !stck && !stosm && !matches!(op, 0xB6 | 0xB7 | 0xE6) {
                // Whatever else it is, the run executes it as a step
                // does, and ends with it: it may have changed what a run
                // goes by.
                crate::stats::count(crate::stats::Counter::EndInstruction, 1);
                crate::stats::count_end(op);
                return self.run_last(mem, text, n);
            }
            // STORE CLOCK changes none of that: the run goes on. So does
            // an instruction of the CP assist that did not change it:
            // most of them do CP's work between its branches, and a run
            // that ended at each cost more than they save. So do STCTL,
            // a store, and an LCTL that changes no more than CR0's
            // external subclass masks: MVS turns some of them off and on
            // again with STCTL, NI or OI, LCTL, millions of times in an
            // IPL. So does STOSM, which MVS executes as often to enable
            // the CPU again after STNSM (D126).
            let before = (op == 0xE6).then(|| RunBasis::of(self, mem));
            let cr = (op == 0xB7).then_some(self.cr);
            let mask = stosm.then_some(self.psw.system_mask);
            match self.run_operation(mem, text, ia) {
                Ok(()) => {
                    left -= 1;
                    if let Some(matched) = self.storage_stopped() {
                        return self.run_matched(mem, matched, end - left, passed, units);
                    }
                    // An instruction of the CP assist that locks or takes a
                    // trace entry serializes the CPU, as CS does: the run
                    // goes on with the keys of now (D127). For the others
                    // the same costs a comparison.
                    fetch.renew_on_keys(mem);
                    if stck {
                        // It reads the host's clock, which takes many
                        // times an instruction's time: a loop of it (MVS
                        // waits so for the clock's next second) is seen to
                        // move with each, not only at a look (`lead.rs`).
                        self.lead_told(end - left);
                    } else if before.is_some_and(|b| b.changed(self, mem)) {
                        // It dispatched (an LPSW), loaded a control
                        // register, set the CPU timer or purged the TLB:
                        // the run ends with it, as at LPSW, LCTL, SPT or
                        // PTLB.
                        crate::stats::count(crate::stats::Counter::EndInstruction, 1);
                        crate::stats::count_end(op);
                        break;
                    } else if let Some(cr) = cr
                        && let others = (1..16).fold(0, |d, r| d | (self.cr[r] ^ cr[r]))
                        && others | (self.cr[0] ^ cr[0]) != 0
                    {
                        // The registers compared word by word: an array's
                        // comparison is a call of memcmp, slow in musl.
                        if others != 0 || (self.cr[0] ^ cr[0]) & !CR0_EXTERNAL_MASKS != 0 {
                            // Any other control register, or another bit
                            // of CR0: the run ends with it.
                            crate::stats::count(crate::stats::Counter::EndInstruction, 1);
                            crate::stats::count_end(op);
                            break;
                        }
                        if self.cr[0] & !cr[0] != 0 {
                            // A subclass enabled: a condition pending in it
                            // is taken before the next instruction, and an
                            // enabled timer's event ends the run before it
                            // is due, as at the run's start (D125). The
                            // check is the run's start's, with the PSW's
                            // external mask: where that is off, SSM or LPSW
                            // turns it on, each of which ends a run, or
                            // STOSM, which checks again (D126). One
                            // disabled leaves the run as it was: it may end
                            // before an event no longer taken.
                            if self.external_condition().is_some() {
                                crate::stats::count(crate::stats::Counter::EndInterruption, 1);
                                break;
                            }
                            if units != 0
                                && let Some(t) = self.next_timer_event(mem)
                            {
                                let done = end - left;
                                max = max.min(n.saturating_add(t.div_ceil(units)).max(done));
                                end = end.min(max);
                                left = end - done;
                            }
                        }
                        continue;
                    } else if let Some(old) = mask
                        && let on = self.psw.system_mask & !old
                        && on != 0
                    {
                        // STOSM turned on masks of channels or the external
                        // mask (D126): a condition pending for which the CPU
                        // is now enabled is taken before the next
                        // instruction, as at the run's start, the devices
                        // asked first where a channel's mask came on; then
                        // the run ends before an event now enabled is due.
                        // The channels as io_condition() masks them: bit 6
                        // in the EC mode, bits 0-6 in the BC mode.
                        let channels = if self.psw.ec { 0x02 } else { 0xFE };
                        if on & channels != 0 {
                            self.io.poll(
                                self.cpu_address,
                                mem,
                                self.tod.base,
                                crate::io::IoCompares::of(self),
                            );
                        }
                        if (on & 0x01 != 0 && self.external_condition().is_some())
                            || (on & channels != 0 && self.io_condition().is_some())
                        {
                            crate::stats::count(crate::stats::Counter::EndInterruption, 1);
                            break;
                        }
                        if units != 0 {
                            let done = end - left;
                            max = self.enabled_bound(mem, max, n, done, units);
                            end = end.min(max);
                            left = end - done;
                        }
                        continue;
                    }
                    // With a host clock, STORE CLOCK read it: the time that
                    // passed may have brought a timer condition, to be
                    // taken before the next instruction. Not so STOSM,
                    // which turned on no mask where it comes here.
                    if units == 0
                        && !matches!(op, 0xAD | 0xB6 | 0xB7)
                        && self.external_condition().is_some()
                    {
                        crate::stats::count(crate::stats::Counter::EndInterruption, 1);
                        break;
                    }
                }
                Err(stop) => {
                    return self.run_stopped(mem, stop, ia, text.len(), end - left, passed, units);
                }
            }
        }
        let n = end - left;
        self.acache.disable();
        self.elapse(mem, (n - passed) * units);
        self.instructions += n;
        if n > 0 {
            crate::stats::count(crate::stats::Counter::RunInstructions, n);
            crate::stats::count(crate::stats::Counter::Runs, 1);
        }
        (n, None)
    }

    /// The limit of a run, `max`, after a STOSM of it enabled the CPU for
    /// more in virtual time (D126): lowered so that the run ends before an
    /// event it is now enabled for is due, as the deadline at the run's
    /// start has it: an enabled timer's, and an I/O interruption
    /// condition's for which [`Self::io_condition`] has just found the
    /// next time. (LCTL, which changes no mask of I/O interruptions in a
    /// run, bounds it by the timers alone, D125.) The time of `n`
    /// instructions has passed; `done` were executed, and the run makes no
    /// fewer. An event due before the next
    /// instruction ends the run there, and the run that follows takes it
    /// before that instruction, as a step does.
    fn enabled_bound(&self, mem: &MainStorage, max: u64, n: u64, done: u64, units: u64) -> u64 {
        let timer = self
            .next_timer_event(mem)
            .map_or(u64::MAX, |t| self.tod.base.saturating_add(t));
        let deadline = timer.min(self.io_summary_next());
        if deadline == u64::MAX {
            return max;
        }
        let k = deadline.saturating_sub(self.tod.base).div_ceil(units);
        max.min(n.saturating_add(k).max(done))
    }

    /// Executes instructions kept in the instruction cache by their
    /// handlers, up to `left` (not zero) of them: how many are left of
    /// these, and why it ended. This is the loop of a run: for an
    /// instruction kept in the block it is in, it calls nothing but the
    /// handler, so that what it needs stays in registers; for one in
    /// another block or not kept, it calls [`Self::run_enter`], and goes on
    /// there if that instruction has a handler. With `OBSERVED`, it
    /// compares the address of each instruction with the CPU's instruction
    /// compares where `compares` (D218), and pushes it to `ring` before
    /// its handler (the ring of the signal log,
    /// [`crate::signal_log::Ring`]); without, a run has no test for
    /// either.
    #[inline(never)]
    fn run_kept<'a, const OBSERVED: bool>(
        &mut self,
        mem: &'a MainStorage,
        icache: &'a crate::icache::ICache,
        fetch: &mut RunFetch<'a>,
        mut left: u64,
        ring: Option<&crate::signal_log::Ring>,
        compares: bool,
    ) -> (u64, Kept) {
        let (mut base, mut block) = (fetch.base, fetch.block);
        // The address of the instruction, as the PSW has it: taken from
        // what the handler of the instruction before returns, so that it
        // does not wait for the PSW that the handler stored.
        let mut ia = self.psw.address;
        loop {
            let kept = if (ia ^ base) & !0x7FE == 0 {
                block.handler(ia)
            } else {
                None
            };
            let (handler, fields, named) = match kept {
                Some(kept) => kept,
                None => match self.run_enter(mem, icache, ia, fetch) {
                    Entered::Kept(handler, fields, named) => {
                        (base, block) = (fetch.base, fetch.block);
                        (handler, fields, named)
                    }
                    // Executed here, from the text that was fetched: its
                    // length is the text's, not what the block keeps.
                    Entered::Fetched(handler, fields, len) => {
                        (base, block) = (fetch.base, fetch.block);
                        if OBSERVED
                            && compares
                            && let Some(matched) = self.instruction_compares(mem, ia)
                        {
                            return (left, Kept::Compared(matched));
                        }
                        if OBSERVED && let Some(ring) = ring {
                            ring.push(ia);
                        }
                        if OBSERVED && self.tests.storage {
                            self.tests.at = ia;
                        }
                        let next = handler(self, mem, fields, ia);
                        if next == crate::general::STOPPED {
                            return (left, Kept::Stopped(self.take_stop(), ia, len));
                        }
                        ia = next;
                        left -= 1;
                        if OBSERVED
                            && self.tests.storage
                            && let Some(matched) = self.storage_stopped()
                        {
                            return (left, Kept::Matched(matched));
                        }
                        if left == 0 {
                            return (0, Kept::Limit);
                        }
                        continue;
                    }
                    Entered::Other(text) => return (left, Kept::Left(text)),
                },
            };
            // Compared before its handler, as a step compares before the
            // fetch. One that the run leaves to the step's path
            // (Kept::Left) is compared there, after the devices are asked
            // where it is an I/O instruction, or by the step.
            if OBSERVED
                && compares
                && let Some(matched) = self.instruction_compares(mem, ia)
            {
                return (left, Kept::Compared(matched));
            }
            if OBSERVED && let Some(ring) = ring {
                ring.push(ia);
            }
            if OBSERVED && self.tests.storage {
                self.tests.at = ia;
            }
            // A handler updates the ILC and the instruction address, and
            // returns the latter.
            let next = crate::general::dispatch(named, handler, self, mem, fields, ia);
            if next == crate::general::STOPPED {
                return (left, Kept::Stopped(self.take_stop(), ia, block.len(ia)));
            }
            ia = next;
            left -= 1;
            if OBSERVED
                && self.tests.storage
                && let Some(matched) = self.storage_stopped()
            {
                return (left, Kept::Matched(matched));
            }
            if left == 0 {
                return (0, Kept::Limit);
            }
        }
    }

    /// The address of the instruction after one at `ia` that may have
    /// branched, as the PSW has it; `next` is that of the next sequential
    /// instruction, `last` where the instruction went when it last
    /// branched ([`crate::icache::ICache::target`]), looked up before it
    /// executed. Where it went there again, the address is returned as it
    /// was remembered, not as it was computed: what a run does next then
    /// does not wait for the fields of the instruction, the registers of
    /// its address and their sum, but only for the lookup. It is the same
    /// address; a branch that goes elsewhere is remembered anew.
    #[inline(always)]
    pub(crate) fn branched(&self, ia: u32, next: u32, last: u32) -> u32 {
        let to = self.psw.address;
        if to == next {
            return next;
        }
        crate::stats::count(crate::stats::Counter::Branches, 1);
        if to == last {
            last
        } else {
            crate::stats::count(crate::stats::Counter::Targets, 1);
            self.icache.learn(ia, to);
            to
        }
    }

    /// Keeps why an instruction did not complete normally, for the
    /// handler that returns [`crate::general::STOPPED`] for it.
    #[cold]
    #[inline(never)]
    pub(crate) fn stopped(&self, stop: Stop) -> u32 {
        self.stop.set(Some(stop));
        crate::general::STOPPED
    }

    /// Why the instruction did not complete normally whose handler
    /// returned [`crate::general::STOPPED`].
    fn take_stop(&self) -> Stop {
        self.stop.take().expect("the stop of a handler")
    }

    /// Calls the handler of the instruction at `ia`, that of the PSW, with
    /// its fields.
    fn step_by(
        &mut self,
        mem: &MainStorage,
        handler: crate::general::Stepper,
        fields: crate::general::Op,
        ia: u32,
    ) -> Exec {
        if handler(self, mem, fields, ia) == crate::general::STOPPED {
            Err(self.take_stop())
        } else {
            Ok(())
        }
    }

    /// For the loop of a run, the instruction at `ia` that it did not find
    /// with a handler in its block. In another block, that block becomes
    /// the block of the run, as the instruction cache remembers it for the
    /// context of a fetch there ([`crate::icache::ICache::block`]); an
    /// instruction that is not kept in its block is fetched
    /// ([`Self::run_fetch`]). Marked as rarely called, so that the loop
    /// keeps its registers for the instructions of a block.
    #[cold]
    #[inline(never)]
    fn run_enter<'a>(
        &self,
        mem: &'a MainStorage,
        icache: &'a crate::icache::ICache,
        ia: u32,
        f: &mut RunFetch<'a>,
    ) -> Entered {
        if (ia ^ f.base) & !0x7FE == 0 {
            // In the run's block, kept without a handler.
            if let Some(text) = f.block.get(ia) {
                return Entered::Other(Some(text));
            }
            crate::stats::count(crate::stats::Counter::RunFetches, 1);
        } else {
            // Another block, or an odd address.
            crate::stats::count(crate::stats::Counter::RunFetches, 1);
            if ia & 1 != 0 {
                return Entered::Other(None);
            }
            f.base = ia & !0x7FF;
            f.context = self.fetch_context(mem, ia);
            self.run_keys.set(f.context[2]);
            f.block = icache.block(&f.context, mem).unwrap_or(f.none);
            if let Some((handler, fields, named)) = f.block.handler(ia) {
                return Entered::Kept(handler, fields, named);
            }
            if let Some(text) = f.block.get(ia) {
                return Entered::Other(Some(text));
            }
        }
        let Some(text) = self.run_fetch(mem, icache, ia, f) else {
            return Entered::Other(None);
        };
        match f.block.handler(ia) {
            Some((handler, fields, named)) => Entered::Kept(handler, fields, named),
            // Not kept: what the fetch gave is executed, as the step
            // executes what it fetches.
            None => match crate::general::runner(text) {
                Some((handler, fields)) => Entered::Fetched(handler, fields, text.len()),
                None => Entered::Other(Some(text)),
            },
        }
    }

    /// Whether the instruction `text`, which a run executes by no
    /// handler, is an I/O instruction (SIO and SIOF, TIO and CLRIO, HIO
    /// and HDV, TCH and CLRCH: the opcodes X'9C' to X'9F'), or EXECUTE
    /// or EXECUTE RELATIVE LONG (at the address `ia`) of one. A step asks the devices of the CPU's channel set before
    /// each instruction, where one of them signalled or a timer of
    /// theirs is due ([`Self::interrupt_point`]), and takes the
    /// interruption that comes of it; a run does that only where it
    /// begins. So these are left to the step, which executes them
    /// knowing of the devices what a step knows, and a run executes
    /// every other instruction as its last ([`Self::run_last`]).
    fn asks_the_devices(&self, mem: &MainStorage, text: crate::icache::Text, ia: u32) -> bool {
        let io = |op: u8| matches!(op, 0x9C..=0x9F);
        // A target that cannot be fetched is no I/O instruction: the
        // exception is the same either way.
        let io_at = |target: u32| {
            self.fetch_text(mem, target)
                .is_ok_and(|(insn, _)| io(insn[0]))
        };
        match text.byte(0) {
            0x44 => {
                let b = text.bytes();
                let (x2, b2) = (usize::from(b[1] & 0xF), usize::from(b[2] >> 4));
                io_at(self.effective(x2, b2, u32::from(b[2] & 0xF) << 8 | u32::from(b[3])))
            }
            // EXRL, whether its facility is installed or not: without
            // it the step ends with the operation exception.
            0xC6 if text.byte(1) & 0xF == 0 => io_at(crate::general::execute_relative_long_target(
                &text.bytes(),
                ia,
            )),
            op => io(op),
        }
    }

    /// Ends a run with the instruction `text` at the address of the PSW,
    /// which a run executes by no handler, after `n` instructions whose
    /// time has passed: the steps made and the step of the instruction.
    /// The instruction is executed and concluded as [`Self::step`] does
    /// it, with its PER events, its exceptions and what an assist does in
    /// its place, and its time passes as there. What a step does around
    /// it is left out: the instruction is not fetched again; nothing is
    /// looked for between the instruction before and this one, where a
    /// run goes on because nothing is due; and the CPU's state, which no
    /// instruction changes, is not made known anew. So an instruction
    /// that changes what a run goes by (a mask, the key, a control
    /// register, the wait state) costs the run its end and no step: the
    /// run that follows begins with the look at what is due now. Not so
    /// an I/O instruction ([`Self::asks_the_devices`]).
    #[inline(never)]
    fn run_last(
        &mut self,
        mem: &MainStorage,
        text: crate::icache::Text,
        n: u64,
    ) -> (u64, Option<Step>) {
        self.acache.disable();
        crate::signal_log::within(self.cpu_address, n);
        let psw = self.psw;
        let mut step = self.step_fetched(mem, text, psw);
        self.instructions += n + u64::from(!executed_none(&step));
        if !matches!(step, Step::Unimplemented(_) | Step::Service(_)) {
            self.elapse(mem, self.instruction_time());
            if let Some(matched) = self.storage_stopped() {
                step = Step::Compared(matched);
            }
        }
        crate::stats::count(crate::stats::Counter::RunInstructions, n + 1);
        crate::stats::count(crate::stats::Counter::Runs, 1);
        (n + 1, Some(step))
    }

    /// Ends a run where an instruction compare stopped the CPU before its
    /// instruction, after `n` instructions of which the time of `passed`
    /// has passed (D218): as the step that compared it would, which takes
    /// no time. The steps made, that one among them, and its step.
    fn run_compared(
        &mut self,
        mem: &MainStorage,
        matched: crate::compare::Matched,
        n: u64,
        passed: u64,
        units: u64,
    ) -> (u64, Option<Step>) {
        self.acache.disable();
        self.elapse(mem, (n - passed) * units);
        self.instructions += n;
        if n > 0 {
            crate::stats::count(crate::stats::Counter::RunInstructions, n);
            crate::stats::count(crate::stats::Counter::Runs, 1);
        }
        self.publish();
        (n + 1, Some(Step::Compared(matched)))
    }

    /// Ends a run where a storage compare stopped the CPU at the end of
    /// its last instruction, after `n` instructions, that one among them,
    /// of which the time of `passed` has passed (D218): as the step that
    /// executed it would.
    fn run_matched(
        &mut self,
        mem: &MainStorage,
        matched: crate::compare::Matched,
        n: u64,
        passed: u64,
        units: u64,
    ) -> (u64, Option<Step>) {
        self.acache.disable();
        self.elapse(mem, (n - passed) * units);
        self.instructions += n;
        crate::stats::count(crate::stats::Counter::RunInstructions, n);
        crate::stats::count(crate::stats::Counter::Runs, 1);
        self.publish();
        (n, Some(Step::Compared(matched)))
    }

    /// Ends a run at its instruction at `ia` of `len` bytes that stopped,
    /// after `n` instructions of which the time of `passed` has passed:
    /// the steps made and the step of the instruction.
    #[allow(clippy::too_many_arguments)]
    fn run_stopped(
        &mut self,
        mem: &MainStorage,
        stop: Stop,
        ia: u32,
        len: u32,
        n: u64,
        passed: u64,
        units: u64,
    ) -> (u64, Option<Step>) {
        // The PSW before the instruction, for an interruption that cannot
        // be taken: an instruction of a run changes only the address, the
        // ILC, the condition code and the program mask (SPM, which has no
        // exception); one not implemented changes neither ILC nor
        // condition code (run_operation). Model choice: after an exception
        // whose interruption cannot be taken, they are the instruction's.
        let mut psw = self.psw;
        psw.address = ia;
        self.acache.disable();
        self.elapse(mem, (n - passed) * units);
        let outcome = self.exception_address(ia, (len / 2) as u8, Err(stop));
        let mut step = self.conclude(mem, ia, len, psw, outcome);
        self.instructions += n + u64::from(!executed_none(&step));
        if !matches!(step, Step::Unimplemented(_)) {
            self.elapse(mem, units);
            if let Some(matched) = self.storage_stopped() {
                step = Step::Compared(matched);
            }
        }
        crate::stats::count(crate::stats::Counter::EndException, 1);
        crate::stats::count(crate::stats::Counter::RunInstructions, n + 1);
        crate::stats::count(crate::stats::Counter::Runs, 1);
        (n + 1, Some(step))
    }

    /// An instruction of a run without a handler of its own
    /// ([`crate::general::RUNNABLE`]).
    #[inline(never)]
    pub(crate) fn run_operation(
        &mut self,
        mem: &MainStorage,
        text: crate::icache::Text,
        ia: u32,
    ) -> Exec {
        // The text as one word in storage, so that whatever the operation
        // loads of it is within what was stored.
        let word = text.word().to_ne_bytes();
        let insn = word.first_chunk().expect("six bytes of text");
        let len = text.len();
        let (ilc, cc) = (self.psw.ilc, self.psw.cc);
        self.psw.ilc = (len / 2) as u8;
        self.psw.address = (ia + len) & ADDR_MASK;
        let outcome = self.operation(mem, insn, ia);
        if matches!(outcome, Err(Stop::Unimplemented)) {
            (self.psw.ilc, self.psw.cc) = (ilc, cc);
        }
        outcome
    }

    /// The text of the instruction at the even address `ia` for a run that
    /// does not find it kept in its block: kept again where only its line
    /// was written, or fetched and kept. `None` for a fetch that fails,
    /// which changes nothing: the step fetches again.
    #[inline(never)]
    fn run_fetch<'a>(
        &self,
        mem: &'a MainStorage,
        icache: &'a crate::icache::ICache,
        ia: u32,
        f: &mut RunFetch<'a>,
    ) -> Option<crate::icache::Text> {
        // Its line was written: kept again if the text is unchanged.
        if let Some(t) = icache.revalidate(&f.block, mem, ia) {
            crate::stats::count(crate::stats::Counter::Revalidations, 1);
            return Some(t);
        }
        // Not kept, or changed: fetched again.
        let (insn, len, abs) = self.fetch_text_at(mem, ia).ok()?;
        if let Some(abs) = abs
            && icache.fill(f.context, mem, ia, abs, insn, len)
        {
            crate::stats::count(crate::stats::Counter::Fills, 1);
            f.block = icache.current(mem).unwrap_or(f.none);
        }
        Some(crate::icache::Text::new(insn, len))
    }

    /// Fetches and executes one instruction.
    fn step_instruction(&mut self, mem: &MainStorage, psw: Psw) -> Step {
        let text = match self.fetch_instruction(mem) {
            Ok(i) => i,
            Err(Stop::Exception(ProgramException::PageTranslation, ilc))
                if self.cr[6] & crate::vma::CR6_ASSIST != 0
                    && self.vm_page_translation(mem, ilc) =>
            {
                return Step::Validated;
            }
            Err(Stop::Exception(e, ilc)) => {
                return match self.interrupt(mem, Class::Program, e as u16, ilc) {
                    Ok(()) => Step::FetchException(e),
                    Err(what) => {
                        self.psw = psw;
                        Step::Unimplemented(what)
                    }
                };
            }
            Err(Stop::SupervisorCall(_)) => unreachable!("no SVC during fetch"),
            Err(Stop::NotInRun) => unreachable!("no run during fetch"),
            Err(Stop::NewContext | Stop::Serialized) => unreachable!("no run during fetch"),
            Err(Stop::Service) => unreachable!("no DIAGNOSE during fetch"),
            Err(Stop::Unimplemented) => return Step::Unimplemented(self.unimplemented_what()),
        };
        if let Some(step) = self.tests.record.recording() {
            step.executes(psw.address, &text.bytes());
        }
        self.step_fetched(mem, text, psw)
    }

    /// Executes the instruction `text`, fetched at the address of the
    /// PSW, and concludes it. `psw` is the PSW before the instruction.
    fn step_fetched(&mut self, mem: &MainStorage, text: crate::icache::Text, psw: Psw) -> Step {
        let ia = self.psw.address;
        self.per_start(ia);
        if crate::signal_log::stepping(self.cpu_address) {
            return self.step_logged(mem, text, psw);
        }
        let outcome = self.execute(mem, text, true);
        self.conclude(mem, ia, text.len(), psw, outcome)
    }

    /// [`Self::step_fetched`] in a window of the signal log
    /// ([`crate::signal_log::stepping`]): without the access cache, so
    /// that each store is checked, and seen there; the instruction's line
    /// is written after it is executed, before it is concluded, so that it
    /// comes before the line of a program interruption it causes.
    #[cold]
    #[inline(never)]
    fn step_logged(&mut self, mem: &MainStorage, text: crate::icache::Text, psw: Psw) -> Step {
        let ia = self.psw.address;
        let before: [u32; 16] = *self.gpr;
        crate::signal_log::begin(self.cpu_address);
        let outcome = self.execute(mem, text, false);
        let bytes = text.bytes();
        crate::signal_log::stepped(self, ia, &bytes[..text.len() as usize], &before);
        self.conclude(mem, ia, text.len(), psw, outcome)
    }

    /// Concludes an instruction at `ia` of `len` bytes executed with
    /// `outcome`: PER events, and the interruption of an exception or a
    /// supervisor call. `psw` is the PSW before the instruction.
    fn conclude(&mut self, mem: &MainStorage, ia: u32, len: u32, psw: Psw, outcome: Exec) -> Step {
        let ilc = self.psw.ilc;
        // The VM assists (GA22-7074-0, `crate::vma`) where the interruption
        // of a privileged operation, an SVC or a page-translation exception
        // would come, with CR6 bit 0 on.
        let outcome = match outcome {
            // LINK and RETURN of the CP assist (`crate::cpa`).
            Err(Stop::SupervisorCall(8 | 12))
                if self.cr[6] & crate::cpa::CR6_CP_ASSIST != 0 && !self.psw.problem =>
            {
                self.cp_assist_svc(mem, ia, outcome)
            }
            Err(
                Stop::Exception(ProgramException::PrivilegedOperation, _) | Stop::SupervisorCall(_),
            ) if self.cr[6] & crate::vma::CR6_ASSIST != 0 => self.vm_assist(mem, ia, len, outcome),
            outcome => outcome,
        };
        // A page-translation exception, also of an operand of an assisted
        // instruction (D123): the validation or the page-fault reflection.
        if let Err(Stop::Exception(ProgramException::PageTranslation, i)) = outcome
            && self.cr[6] & crate::vma::CR6_ASSIST != 0
            && self.vm_page_translation(mem, i)
        {
            // Nothing was executed: the ILC field is the last one's again.
            let _ = self.per_finish(true);
            self.psw.ilc = psw.ilc;
            return Step::Validated;
        }
        let nullified = matches!(&outcome, Err(Stop::Exception(e, _)) if e.nullifies());
        let per = self.per_finish(nullified);
        let result = match outcome {
            Ok(()) if per == 0 => return Step::Executed,
            // PER alone: the ILC of the instruction, of EXECUTE for its
            // target (p. 6-5).
            Ok(()) => self
                .per_interruption(mem, per, ia, None, (len / 2) as u8)
                .map(|()| Step::ProgramInterruption(ProgramException::Per)),
            Err(Stop::Exception(e, i)) => self
                .per_interruption(mem, per, ia, Some(e), i)
                .map(|()| Step::ProgramInterruption(e)),
            // An SVC interruption comes first; a PER event follows at once
            // as a program interruption (p. 6-36).
            Err(Stop::SupervisorCall(code)) => self
                .interrupt(mem, Class::SupervisorCall, u16::from(code), ilc)
                .and_then(|()| match per {
                    0 => Ok(()),
                    _ => self.per_interruption(mem, per, ia, None, ilc),
                })
                .map(|()| Step::SupervisorCall(code)),
            Err(Stop::Unimplemented) => Err(self.unimplemented_what()),
            Err(Stop::NotInRun) => unreachable!("a run ends before the instruction"),
            Err(Stop::NewContext | Stop::Serialized) => {
                unreachable!("a run goes on after the instruction")
            }
            // DIAGNOSE X'008' waits for the service element: nothing was
            // executed.
            Err(Stop::Service) => {
                self.psw = psw;
                return Step::Service(self.take_service_request());
            }
        };
        result.unwrap_or_else(|what| {
            self.psw = psw;
            Step::Unimplemented(what)
        })
    }

    /// The program interruption for an exception, PER events or both: the
    /// PER code at location 150 and the address of the instruction at
    /// 153-155 (p. 4-17), interruption code bit 8 (p. 6-15).
    fn per_interruption(
        &mut self,
        mem: &MainStorage,
        per: u8,
        ia: u32,
        e: Option<ProgramException>,
        ilc: u8,
    ) -> Result<(), String> {
        let mut code = e.map_or(0, |e| e as u16);
        if per != 0 {
            let a = ia.to_be_bytes();
            self.store_implicit(mem, 150, &[per << 4, 0, 0, a[1], a[2], a[3]])?;
            code |= ProgramException::Per as u16;
        }
        self.interrupt(mem, Class::Program, code, ilc)
    }

    /// TOD units until the next timer or I/O condition for which the CPU
    /// is enabled, if any: how long a CPU in a wait state may sleep.
    pub fn next_event(&self, mem: &MainStorage) -> Option<u64> {
        [self.next_timer_event(mem), self.next_io_event()]
            .into_iter()
            .flatten()
            .min()
    }

    /// Takes all pending external interruptions for which the CPU is
    /// enabled, acts on pending resets, stops and restarts, and takes all
    /// interruptions caused by fetching the next instruction, until an
    /// instruction can be fetched or the CPU waits or is stopped. Returns
    /// the number of interruptions taken.
    ///
    /// The oracle protocol counts only executed instructions as steps; the
    /// oracle takes fetch exceptions before the step that would execute
    /// the instruction.
    pub fn settle(&mut self, mem: &MainStorage) -> Result<usize, String> {
        for taken in 0..SETTLE_LIMIT {
            match self.interrupt_point(mem, false)? {
                Some(
                    Step::ExternalInterruption(_)
                    | Step::IoInterruption(_)
                    | Step::RestartInterruption,
                ) => continue,
                Some(_) => return Ok(taken),
                None => {}
            }
            match self.fetch_instruction(mem) {
                Ok(_) => return Ok(taken),
                Err(Stop::Exception(ProgramException::PageTranslation, ilc))
                    if self.cr[6] & crate::vma::CR6_ASSIST != 0
                        && self.vm_page_translation(mem, ilc) => {}
                Err(Stop::Exception(e, ilc)) => {
                    self.interrupt(mem, Class::Program, e as u16, ilc)?
                }
                Err(Stop::SupervisorCall(_)) => unreachable!("no SVC during fetch"),
                Err(Stop::NotInRun) => unreachable!("no run during fetch"),
                Err(Stop::NewContext | Stop::Serialized) => unreachable!("no run during fetch"),
                Err(Stop::Service) => unreachable!("no DIAGNOSE during fetch"),
                Err(Stop::Unimplemented) => return Err(self.unimplemented_what()),
            }
        }
        Err("interruption loop while fetching instructions".into())
    }

    // ----------------------------------------------------------------
    // Addressing and storage access
    // ----------------------------------------------------------------

    /// Stops an instruction as not implemented yet: what.
    pub(crate) fn unimplemented(&self, what: impl Into<String>) -> Stop {
        *self.unimplemented_what.borrow_mut() = what.into();
        Stop::Unimplemented
    }

    /// What was not implemented, of the instruction that stopped with
    /// [`Stop::Unimplemented`].
    fn unimplemented_what(&self) -> String {
        std::mem::take(&mut *self.unimplemented_what.borrow_mut())
    }

    /// Applies prefixing to a real address (GA22-7000-10, "Prefixing",
    /// p. 3-12).
    pub(crate) fn absolute(&self, real: u32) -> u64 {
        prefixed(self.prefix, real)
    }

    /// Absolute address of the byte at the logical address `logical`, after
    /// wraparound, translation, protection and addressing checks. Nothing is
    /// accessed except the translation tables.
    ///
    /// The checks follow "Priority of Access Exceptions" (p. 6-34):
    /// translation, segment protection for stores, addressing, and
    /// key-controlled protection, which applies to stores, and to fetches
    /// from fetch-protected blocks, unless the access key is zero.
    /// Low-address protection applies to CPU stores to effective addresses
    /// 0-511, before translation and prefixing (pp. 3-9, 3-10). Model
    /// choices, as on the oracle, where the figure defines no order: a
    /// page-translation exception is recognised before segment protection,
    /// and low-address protection after translation, segment protection and
    /// addressing.
    pub(crate) fn access(&self, mem: &MainStorage, logical: u32, store: bool) -> Exec<u64> {
        self.access_in(mem, logical, store, self.psw.key, self.operand_space())
    }

    /// The checks of [`Self::access`] for a store to a byte that the
    /// instruction may not store after all: PER's record of the store is
    /// left to the store itself.
    pub(crate) fn check_store(&self, mem: &MainStorage, logical: u32) -> Exec {
        let seen = self.per_store_area.get();
        let checked = self.access(mem, logical, true);
        self.per_store_area.set(seen);
        checked.map(|_| ())
    }

    /// The checks for a store to the `len` bytes at `logical`, before
    /// they are fetched: for an update-type operand, which an
    /// instruction fetches and then stores (GA22-7000-10,
    /// "Storage-Operand Update References", p. 5-28). The protection
    /// of a store belongs to the whole reference ("a store-type or
    /// update-type reference", SA22-7832-12, Figure 6-9), so the
    /// operand's exceptions are those of a store in a store's order
    /// ([`Self::access`]), and a fetch made first would end with its
    /// own exception where the store's comes before it: a protected
    /// segment whose page has a frame outside the storage. So the
    /// instructions that update one byte or one word do it too (NI,
    /// CS), and so the oracle. PER's record is left to the store.
    pub(crate) fn check_update(&self, mem: &MainStorage, logical: u32, len: u32) -> Exec {
        self.check_store(mem, logical)?;
        let last = logical.wrapping_add(len - 1) & ADDR_MASK;
        if last / CHECK_BLOCK != (logical & ADDR_MASK) / CHECK_BLOCK {
            self.check_store(mem, last)?;
        }
        Ok(())
    }

    /// Like [`Self::access`], with an explicit access key and address space.
    pub(crate) fn access_in(
        &self,
        mem: &MainStorage,
        logical: u32,
        store: bool,
        access_key: u8,
        space: Space,
    ) -> Exec<u64> {
        let logical = logical & ADDR_MASK;
        if store {
            self.per_store(logical);
        }
        let (real, protected) = if self.psw.dat() {
            self.translate(mem, logical, space)?
        } else {
            (logical, false)
        };
        if store && protected {
            return Err(exc(ProgramException::Protection));
        }
        let abs = self.access_checked(mem, real, store, access_key, Some(logical))?;
        if crate::signal_log::watching(logical) {
            crate::signal_log::accessed(self, mem, logical, abs, store);
        }
        Ok(abs)
    }

    /// Absolute address of the byte at a real address, after addressing and
    /// key-controlled protection checks, and low-address protection if
    /// `low_address`.
    pub(crate) fn access_real(
        &self,
        mem: &MainStorage,
        real: u32,
        store: bool,
        access_key: u8,
        low_address: bool,
    ) -> Exec<u64> {
        self.access_checked(mem, real, store, access_key, low_address.then_some(real))
    }

    /// Addressing, low-address protection for a store to the effective
    /// address `effective` if given, and key-controlled protection, for the
    /// byte at a real address.
    fn access_checked(
        &self,
        mem: &MainStorage,
        real: u32,
        store: bool,
        access_key: u8,
        effective: Option<u32>,
    ) -> Exec<u64> {
        let abs = self.absolute(real);
        let key = mem.key(abs)?;
        if store
            && self.cr[0] & CR0_LOW_ADDRESS_PROTECTION != 0
            && effective.is_some_and(|a| a <= LOW_ADDRESS_LIMIT)
        {
            return Err(exc(ProgramException::Protection));
        }
        if access_key != 0 && key.access() != access_key && (store || key.fetch_protected()) {
            return Err(exc(ProgramException::Protection));
        }
        if store && crate::signal_log::stepping(self.cpu_address) {
            crate::signal_log::stored(self.cpu_address, real);
        }
        Ok(abs)
    }

    /// The absolute storage of an operand of `len` bytes at the logical
    /// address `addr`, checked as with [`Self::access_in`] byte by byte
    /// in order: the checks are made for the first byte of each 2K block
    /// of logical addresses, which gives the result of every byte of the
    /// block (see [`CHECK_BLOCK`]); a store is recorded for PER byte by
    /// byte. The operand is fetched, or stored where `store`, as the
    /// storage compares see it ([`Self::extent_used`]).
    pub(crate) fn extent_in(
        &self,
        mem: &MainStorage,
        addr: u32,
        len: u32,
        store: bool,
        access_key: u8,
        space: Space,
    ) -> Exec<Extent> {
        self.extent_used(mem, addr, len, Used::of(store), access_key, space)
    }

    /// [`Self::extent_in`] for an operand that the instruction uses as
    /// `used`, which it is checked for: its references are compared once
    /// all of it is checked (D218).
    pub(crate) fn extent_used(
        &self,
        mem: &MainStorage,
        addr: u32,
        len: u32,
        used: Used,
        access_key: u8,
        space: Space,
    ) -> Exec<Extent> {
        let store = used.stores();
        let mut e = Extent::default();
        let mut done = 0;
        while done < len {
            let a = addr.wrapping_add(done) & ADDR_MASK;
            let n = (CHECK_BLOCK - a % CHECK_BLOCK).min(len - done);
            let abs = self.access_in(mem, a, store, access_key, space)?;
            if store {
                for k in 1..n {
                    self.per_store(a + k);
                }
            }
            e.push((abs, n));
            done += n;
        }
        self.extent_referenced(addr & ADDR_MASK, &e, used);
        Ok(e)
    }

    /// The absolute storage of an operand in the operand space with the
    /// PSW key, as [`Self::extent_in`].
    /// An operand in one block comes from the access cache when it has the
    /// block.
    pub(crate) fn extent(
        &self,
        mem: &MainStorage,
        addr: u32,
        len: u32,
        store: bool,
    ) -> Exec<Extent> {
        self.extent_as(mem, addr, len, Used::of(store))
    }

    /// [`Self::extent`] for an operand that the instruction uses as
    /// `used` ([`Self::extent_used`]).
    pub(crate) fn extent_as(
        &self,
        mem: &MainStorage,
        addr: u32,
        len: u32,
        used: Used,
    ) -> Exec<Extent> {
        let store = used.stores();
        let one = Self::in_one_block(addr, len as usize);
        if one && let Some(abs) = self.acache.get(addr & ADDR_MASK, store) {
            let mut e = Extent::default();
            e.push((abs, len));
            return Ok(e);
        }
        crate::stats::count(crate::stats::Counter::AccessMisses, 1);
        let e = self.extent_used(mem, addr, len, used, self.psw.key, self.operand_space())?;
        if let Some((abs, _)) = e.single().filter(|_| one) {
            self.cache_marked(mem, addr & ADDR_MASK, abs, store);
        }
        Ok(e)
    }

    /// Reads a checked absolute location and sets its reference bit.
    pub(crate) fn rd(mem: &MainStorage, abs: u64) -> u8 {
        let _ = mem.mark(abs, false);
        mem.read_u8(abs).unwrap_or(0)
    }

    /// Writes a checked absolute location and sets reference and change.
    pub(crate) fn wr(&self, mem: &MainStorage, abs: u64, v: u8) {
        let _ = mem.write_u8(abs, v);
        let _ = mem.mark(abs, true);
        self.per_stored.set(true);
    }

    /// Fetches one byte of a storage operand.
    pub(crate) fn fetch_byte(&self, mem: &MainStorage, addr: u32) -> Exec<u8> {
        Ok(mem
            .read_u8(self.operand(mem, addr, 1, Used::Fetch)?)
            .unwrap_or(0))
    }

    /// Whether an operand of `len` bytes at `addr` lies in one block of
    /// [`CHECK_BLOCK`] bytes: then the checks of its first byte are those
    /// of all its bytes.
    fn in_one_block(addr: u32, len: usize) -> bool {
        len != 0 && (addr % CHECK_BLOCK) as usize + len <= CHECK_BLOCK as usize
    }

    /// The absolute address of the byte at `addr` for an access with the
    /// PSW key in the operand space, checked as with [`Self::access`] for
    /// a store where the instruction stores, with the reference bit of its
    /// block set, and for a store the change bit: for an access that
    /// follows at once, of `len` bytes in the block, which the instruction
    /// uses as `used` (D218). From the access cache when it has the block.
    #[inline(always)]
    pub(crate) fn operand(&self, mem: &MainStorage, addr: u32, len: u32, used: Used) -> Exec<u64> {
        match self.acache.get(addr & ADDR_MASK, used.stores()) {
            Some(abs) => Ok(abs),
            None => self.operand_checked(mem, addr & ADDR_MASK, len, used),
        }
    }

    /// [`Self::operand`] without the access cache; the entry is made.
    #[inline(never)]
    fn operand_checked(&self, mem: &MainStorage, logical: u32, len: u32, used: Used) -> Exec<u64> {
        crate::stats::count(crate::stats::Counter::AccessMisses, 1);
        let store = used.stores();
        let abs = self.access(mem, logical, store)?;
        if store && self.per.get().is_some() {
            // The access has recorded the first byte alone.
            for k in 1..len {
                self.per_store(logical + k);
            }
        }
        let _ = mem.mark(abs, store);
        self.cache_access(mem, logical, abs, store);
        self.operand_referenced(logical, abs, len, used);
        Ok(abs)
    }

    /// [`Self::access`], from the access cache when it has the block; the
    /// entry is made if the reference bit of the block, and for a store its
    /// change bit, are set already.
    #[inline(always)]
    pub(crate) fn access_cached(&self, mem: &MainStorage, addr: u32, store: bool) -> Exec<u64> {
        match self.acache.get(addr & ADDR_MASK, store) {
            Some(abs) => Ok(abs),
            None => self.access_marked(mem, addr & ADDR_MASK, store),
        }
    }

    /// [`Self::access_cached`] without the access cache.
    #[inline(never)]
    fn access_marked(&self, mem: &MainStorage, logical: u32, store: bool) -> Exec<u64> {
        crate::stats::count(crate::stats::Counter::AccessMisses, 1);
        let abs = self.access(mem, logical, store)?;
        self.cache_marked(mem, logical, abs, store);
        self.operand_referenced(logical, abs, 1, Used::of(store));
        Ok(abs)
    }

    /// Makes the access cache's entry for a checked access if the bits
    /// that the access sets are set already.
    fn cache_marked(&self, mem: &MainStorage, logical: u32, abs: u64, store: bool) {
        if mem
            .key(abs)
            .is_ok_and(|k| k.referenced() && (!store || k.changed()))
        {
            self.cache_access(mem, logical, abs, store);
        }
    }

    /// Makes the access cache's entry for a checked access whose
    /// reference and change bits are set (see [`crate::acache`]).
    #[inline]
    fn cache_access(&self, mem: &MainStorage, logical: u32, abs: u64, store: bool) {
        // None for a store into the first block while low-address
        // protection is on, nor for the block of the word the signal log
        // watches.
        if store && logical < CHECK_BLOCK && self.cr[0] & CR0_LOW_ADDRESS_PROTECTION != 0 {
            return;
        }
        if crate::signal_log::watching(logical) {
            return;
        }
        // Nor for a block that has a storage compare's byte (D218).
        if self.storage_compared(logical, abs) {
            return;
        }
        // Another CPU set a key: the cache in use again with the keys of
        // now, and no entry for this access, which may have been checked
        // with the key from before.
        if self.acache.cleared() {
            self.acache.enable(mem, &self.access_context(mem));
            return;
        }
        self.acache.fill(logical, abs, store);
    }

    /// Fetches `buf.len()` bytes of a storage operand.
    #[inline(always)]
    pub(crate) fn fetch(&self, mem: &MainStorage, addr: u32, buf: &mut [u8]) -> Exec {
        if Self::in_one_block(addr, buf.len())
            && let Some(abs) = self.acache.get(addr & ADDR_MASK, false)
        {
            let _ = mem.read(abs, buf);
            return Ok(());
        }
        self.fetch_slow(mem, addr, buf)
    }

    /// [`Self::fetch`] without the access cache.
    #[inline(never)]
    fn fetch_slow(&self, mem: &MainStorage, addr: u32, buf: &mut [u8]) -> Exec {
        if Self::in_one_block(addr, buf.len()) {
            let abs = self.operand_checked(mem, addr & ADDR_MASK, buf.len() as u32, Used::Fetch)?;
            let _ = mem.read(abs, buf);
            return Ok(());
        }
        let e = self.extent_in(
            mem,
            addr,
            buf.len() as u32,
            false,
            self.psw.key,
            self.operand_space(),
        )?;
        Self::read_extent(mem, &e, buf);
        Ok(())
    }

    /// Reads checked storage into `buf` and sets the reference bits.
    fn read_extent(mem: &MainStorage, e: &Extent, buf: &mut [u8]) {
        let mut at = 0;
        for (abs, n) in e.parts() {
            let n = n as usize;
            let _ = mem.read(abs, &mut buf[at..at + n]);
            let _ = mem.mark(abs, false);
            at += n;
        }
    }

    /// Stores a storage operand.
    #[inline(always)]
    pub(crate) fn store(&self, mem: &MainStorage, addr: u32, data: &[u8]) -> Exec {
        if Self::in_one_block(addr, data.len())
            && let Some(abs) = self.acache.get(addr & ADDR_MASK, true)
        {
            let _ = mem.write(abs, data);
            self.per_stored.set(true);
            return Ok(());
        }
        self.store_slow(mem, addr, data)
    }

    /// [`Self::store`] without the access cache.
    #[inline(never)]
    fn store_slow(&self, mem: &MainStorage, addr: u32, data: &[u8]) -> Exec {
        if Self::in_one_block(addr, data.len()) {
            let abs = self.store_checked(mem, addr & ADDR_MASK, data.len() as u32)?;
            let _ = mem.write(abs, data);
            self.per_stored.set(true);
            return Ok(());
        }
        let e = self.extent_in(
            mem,
            addr,
            data.len() as u32,
            true,
            self.psw.key,
            self.operand_space(),
        )?;
        let mut at = 0;
        for (abs, n) in e.parts() {
            let n = n as usize;
            let _ = mem.write(abs, &data[at..at + n]);
            let _ = mem.mark(abs, true);
            at += n;
        }
        if !data.is_empty() {
            self.per_stored.set(true);
        }
        Ok(())
    }

    /// The checks and records of a store of the `len` bytes at `addr`
    /// without the store: for a field that counts as stored back
    /// unchanged (a mismatch's chaining value of KMC and KMAC). The change
    /// bits are set and PER's storage alteration is recognized as for a
    /// store; the contents are not written, so a store of another CPU in
    /// the meantime is not undone.
    pub(crate) fn store_unchanged(&self, mem: &MainStorage, addr: u32, len: u32) -> Exec {
        let e = self.extent_in(mem, addr, len, true, self.psw.key, self.operand_space())?;
        for (abs, _) in e.parts() {
            let _ = mem.mark(abs, true);
        }
        if len != 0 {
            self.per_stored.set(true);
        }
        Ok(())
    }

    /// [`Self::operand`] for a store of `len` bytes in one block, recorded
    /// for PER byte by byte.
    fn store_checked(&self, mem: &MainStorage, logical: u32, len: u32) -> Exec<u64> {
        crate::stats::count(crate::stats::Counter::AccessMisses, 1);
        let abs = self.access(mem, logical, true)?;
        if self.per.get().is_some() {
            for k in 1..len {
                self.per_store(logical + k);
            }
        }
        let _ = mem.mark(abs, true);
        self.cache_access(mem, logical, abs, true);
        self.operand_referenced(logical, abs, len, Used::Store);
        Ok(abs)
    }

    /// Fetches a big-endian byte, halfword, word or doubleword: on its
    /// boundary as one access ([`MainStorage::read_be`]).
    #[inline(always)]
    pub(crate) fn fetch_be<const N: usize>(&self, mem: &MainStorage, addr: u32) -> Exec<u64> {
        if Self::in_one_block(addr, N)
            && let Some(abs) = self.acache.get(addr & ADDR_MASK, false)
        {
            return Ok(mem.read_be::<N>(abs).unwrap_or(0));
        }
        let mut b = [0u8; N];
        self.fetch_slow(mem, addr, &mut b)?;
        Ok(b.iter().fold(0u64, |acc, &x| (acc << 8) | u64::from(x)))
    }

    /// Stores the low `N` bytes of `v` big-endian as a byte, halfword,
    /// word or doubleword: on its boundary as one access
    /// ([`MainStorage::write_be`]).
    #[inline(always)]
    pub(crate) fn store_be<const N: usize>(&self, mem: &MainStorage, addr: u32, v: u64) -> Exec {
        if Self::in_one_block(addr, N)
            && let Some(abs) = self.acache.get(addr & ADDR_MASK, true)
        {
            let _ = mem.write_be::<N>(abs, v);
            self.per_stored.set(true);
            return Ok(());
        }
        let b = v.to_be_bytes();
        self.store_slow(mem, addr, &b[8 - N..])
    }

    /// Effective address of a base/index/displacement operand.
    #[inline(always)]
    pub(crate) fn effective(&self, x: usize, b: usize, d: u32) -> u32 {
        let x = self.gpr[x] & u32::from(x != 0).wrapping_neg();
        let b = self.gpr[b] & u32::from(b != 0).wrapping_neg();
        x.wrapping_add(b).wrapping_add(d) & ADDR_MASK
    }

    // ----------------------------------------------------------------
    // Interruptions
    // ----------------------------------------------------------------

    /// Stores into real storage as an implicit store of the CPU, which is
    /// not subject to protection, and which the storage compares see
    /// (D218).
    pub(crate) fn store_implicit(
        &self,
        mem: &MainStorage,
        real: u32,
        data: &[u8],
    ) -> Result<(), String> {
        let abs = self.absolute(real);
        mem.write(abs, data)
            .map_err(|_| format!("real address {real} outside storage"))?;
        self.implicit_referenced(abs, data.len(), Referenced::ImplicitStore);
        // The reference and change bits of each 2K block stored into.
        let end = abs + data.len() as u64;
        let mut at = abs;
        while at < end {
            let _ = mem.mark(at, true);
            at = (at | (KEY_BLOCK - 1)) + 1;
        }
        Ok(())
    }

    /// Takes an interruption with the given code and ILC, then handles an
    /// early specification exception of the new PSW (GA22-7000-10,
    /// "Program Interruption", pp. 6-14 and 6-15; "Supervisor-Call
    /// Interruption", p. 6-6; "Exceptions Associated with the PSW", p. 6-9).
    fn interrupt(
        &mut self,
        mem: &MainStorage,
        class: Class,
        code: u16,
        ilc: u8,
    ) -> Result<(), String> {
        // The virtual machine's time up to the interruption, for the
        // timer assist.
        self.vm_timer_assist_leaves(mem);
        // Every interruption serializes (p. 5-33).
        self.serialize();
        // Its new PSW replaces one the operator altered, unchecked.
        self.psw_altered = false;
        let (mut class, mut code, mut ilc) = (class, code, ilc);
        for _ in 0..SETTLE_LIMIT {
            // The interruption in the ring of the signal log; an external
            // one's, with the CPU that signalled, where it is taken.
            if crate::signal_log::enabled()
                && let Some(mark) = class.mark(code)
            {
                crate::signal_log::mark(self.cpu_address, mark);
            }
            let mut old = self.psw;
            if old.ec {
                match (class, class.identification()) {
                    (Class::External, Some(at)) => {
                        self.store_implicit(mem, at, &code.to_be_bytes())?;
                    }
                    // The measurement byte (zero) and the I/O address.
                    (Class::Io, Some(at)) => {
                        let [hi, lo] = code.to_be_bytes();
                        self.store_implicit(mem, at, &[0, hi, lo])?;
                    }
                    (_, Some(at)) => {
                        let mut id = [0u8; 4];
                        id[1] = ilc << 1;
                        id[2..4].copy_from_slice(&code.to_be_bytes());
                        self.store_implicit(mem, at, &id)?;
                    }
                    (_, None) => {}
                }
            } else {
                old.interruption_code = code;
                old.ilc = ilc;
            }
            // Translation-exception address (p. 3-43), the ASN of an
            // ASN-translation or authority exception (p. 6-18), the PC
            // number (pp. 6-20, 6-21), or the old PASN of a space-switch
            // event (p. 6-25); EC mode only.
            let tea = matches!(
                code & 0x7F,
                0x10 | 0x11 | 0x1C | 0x20 | 0x21 | 0x22 | 0x23 | 0x24 | 0x25
            );
            if old.ec && matches!(class, Class::Program) && tea {
                let tea = self.translation_exception.get();
                self.store_implicit(mem, 144, &tea.to_be_bytes())?;
            }
            if matches!(class, Class::Program) {
                crate::stats::count_program(code, old.problem);
            }
            if matches!(class, Class::Program) && crate::signal_log::enabled() {
                let tea = (old.ec && matches!(code & 0x7F, 0x10 | 0x11))
                    .then(|| self.translation_exception.get());
                crate::signal_log::program(self, code, ilc, &old, tea);
            }
            // The data-exception code. S/370 stores nothing for a data
            // exception (p. 6-18; locations 144-147 have no such use,
            // p. 3-43). z/Architecture has the code "stored at location
            // 147, and zeros are stored at locations 144-146"
            // (SA22-7832-12, p. 6-17), for every data exception, and so
            // has ESA/390 with the basic floating-point extensions
            // (SA22-7201-08, p. 6-21): so it is here when a facility
            // that brings a code other than zero is installed, the
            // general-instructions extension (compare and trap, X'FF')
            // or the basic floating-point extensions (an additional
            // register, 1). Model choice: in the EC mode only, as
            // everything at 144-147 (p. 3-43), and as on the oracle.
            if matches!(class, Class::Program) {
                let dxc = self.data_exception_code.replace(0);
                if old.ec
                    && code & 0x7F == ProgramException::Data as u16
                    && (crate::x370::gie::installed(&self.facilities)
                        || crate::x370::bfpe::installed(&self.facilities))
                {
                    self.store_implicit(mem, 144, &[0, 0, 0, dxc])?;
                    // "When the AFP-register-control bit, bit 13 of
                    // control register 0, is one and a program
                    // interruption causes the DXC to be placed at real
                    // location 147, the DXC is also placed in the DXC
                    // field of the FPC register" (SA22-7201-08,
                    // p. 19-2): of any data exception, a decimal one or
                    // compare and trap too.
                    if crate::x370::bfp::installed(&self.facilities)
                        && self.cr[0] & crate::x370::bfpe::CR0_AFP_REGISTER_CONTROL != 0
                    {
                        self.fpc = self.fpc & !0xFF00 | u32::from(dxc) << 8;
                    }
                }
            }
            self.store_implicit(mem, class.old_psw(), &old.to_bytes())?;
            let at = self.absolute(class.new_psw());
            let new = mem
                .read_u64(at)
                .map_err(|_| "new PSW outside storage".to_string())?;
            self.implicit_referenced(at, 8, Referenced::ImplicitFetch);
            // Model choice: the ILC in the current PSW keeps the value of
            // the last instruction (as Hercules does).
            let last_ilc = self.psw.ilc;
            self.psw = Psw::from_bytes(new.to_be_bytes());
            self.psw.ilc = last_ilc;
            if let Some(step) = self.tests.record.recording() {
                // As in storage, without the CPU's instruction-length code.
                let psw = Psw::from_bytes(new.to_be_bytes());
                step.interrupted(class.into(), code, psw);
            }
            // A new PSW in the problem state or the wait state ends a
            // hold of I/O interruptions, as an instruction's does (D97).
            self.io_hold_passes(0);
            if self.accepts(&self.psw) {
                return Ok(());
            }
            // Early exception on the new PSW: ILC 0 (p. 6-7).
            (class, code, ilc) = (Class::Program, ProgramException::Specification as u16, 0);
        }
        Err("interruption loop (invalid new PSW)".into())
    }

    // ----------------------------------------------------------------
    // Instruction fetch and execution
    // ----------------------------------------------------------------

    /// Fetches the instruction at the current PSW address. On an exception
    /// the PSW address is advanced by twice the stored ILC (GA22-7000-10,
    /// "ILC on Instruction-Fetching Exceptions", p. 6-8), except for
    /// segment- and page-translation exceptions, which nullify. Model
    /// choice, as observed on the oracle: the ILC of the last instruction
    /// executed, or 1 if none was executed (the ILC is 1 to 3).
    fn fetch_instruction(&mut self, mem: &MainStorage) -> Exec<crate::icache::Text> {
        let ia = self.psw.address;
        let context = self.fetch_context(mem, ia);
        // An odd address gets the specification exception from the fetch.
        if ia & 1 == 0
            && let Some(i) = self.icache.get(&context, mem, ia)
        {
            return Ok(i);
        }
        match self.fetch_text_at(mem, ia) {
            Ok((insn, len, abs)) => {
                if let Some(abs) = abs {
                    self.icache.fill(context, mem, ia, abs, insn, len);
                }
                Ok(crate::icache::Text::new(insn, len))
            }
            Err(Stop::Exception(e, _)) => {
                let ilc = self.psw.ilc.max(1);
                if !e.nullifies() {
                    self.psw.address = (ia + 2 * u32::from(ilc)) & ADDR_MASK;
                }
                Err(Stop::Exception(e, ilc))
            }
            Err(other) => Err(other),
        }
    }

    /// What fetching an instruction at `ia` depends on besides the
    /// contents of storage (see [`crate::icache`]).
    #[inline(always)]
    fn fetch_context(&self, mem: &MainStorage, ia: u32) -> crate::icache::Context {
        let dat = self.psw.dat().then(|| (self.cr[1], self.tlb.generation()));
        crate::icache::context(ia & ADDR_MASK, self.psw.key, dat, self.prefix, mem)
    }

    /// What the checks of operand accesses with the PSW key in the operand
    /// space depend on besides the address (see [`crate::acache`]).
    #[inline(always)]
    pub(crate) fn access_context(&self, mem: &MainStorage) -> crate::acache::Context {
        let space = self.operand_space();
        let dat = self.psw.dat().then(|| {
            let std = match space {
                Space::Primary => self.cr[1],
                Space::Secondary => self.cr[7],
            };
            (std, self.tlb.generation())
        });
        crate::acache::context(
            self.psw.key,
            dat,
            space == Space::Secondary,
            self.cr[0] & CR0_LOW_ADDRESS_PROTECTION != 0,
            self.prefix,
            mem,
        )
    }

    /// Reads instruction text at `ia` from the primary space: the first
    /// halfword, then the rest as given by the opcode.
    pub(crate) fn fetch_text(&self, mem: &MainStorage, ia: u32) -> Exec<([u8; 6], u32)> {
        self.fetch_text_at(mem, ia)
            .map(|(insn, len, _)| (insn, len))
    }

    /// [`Self::fetch_text`] of the target of EXECUTE at `addr`, from the
    /// access cache where the operand space is the space of instructions
    /// and the cache has the target's block: its entry is of a fetch with
    /// the PSW key in that space, with the block's reference bit set, which
    /// is what the target's fetch is checked as (GA22-7000-10, "Execute",
    /// p. 7-19). Else fetched and checked, and the entry made.
    #[inline]
    pub(crate) fn fetch_target(&self, mem: &MainStorage, addr: u32) -> Exec<([u8; 6], u32)> {
        let same = self.operand_space() == INSTRUCTION_SPACE;
        if same
            && addr & 1 == 0
            && addr % CHECK_BLOCK <= CHECK_BLOCK - 6
            && let Some(abs) = self.acache.get(addr & ADDR_MASK, false)
        {
            // By halfwords, each a single access of its own.
            let half = |k: u64| mem.read_u16(abs + k).unwrap_or(0).to_be_bytes();
            let mut insn = [0u8; 6];
            insn[..2].copy_from_slice(&half(0));
            let len = ferrite_isa::length(insn[0]);
            if len > 2 {
                insn[2..4].copy_from_slice(&half(2));
            }
            if len > 4 {
                insn[4..6].copy_from_slice(&half(4));
            }
            return Ok((insn, len as u32));
        }
        let (insn, len, abs) = self.fetch_text_at(mem, addr)?;
        if same && let Some(abs) = abs {
            self.cache_access(mem, addr & ADDR_MASK, abs, false);
        }
        Ok((insn, len))
    }

    /// [`Self::fetch_text`], with the absolute address of the text if it
    /// lies in one 2K block: that is told by its length, so also for an
    /// instruction in the last bytes of its block that ends with it.
    #[inline(never)]
    fn fetch_text_at(&self, mem: &MainStorage, ia: u32) -> Exec<([u8; 6], u32, Option<u64>)> {
        if ia & 1 != 0 {
            return Err(exc(ProgramException::Specification));
        }
        let mut insn = [0u8; 6];
        // The first halfword, at an even address, lies in one block.
        let abs = self.access_in(mem, ia, false, self.psw.key, INSTRUCTION_SPACE)?;
        let _ = mem.read(abs, &mut insn[..2]);
        let _ = mem.mark(abs, false);
        let len = ferrite_isa::length(insn[0]);
        // All of it in that block: one check for all.
        if ia % CHECK_BLOCK + len as u32 <= CHECK_BLOCK {
            if len > 2 {
                let _ = mem.read(abs + 2, &mut insn[2..len]);
            }
            return Ok((insn, len as u32, Some(abs)));
        }
        self.fetch_primary(
            mem,
            ia.wrapping_add(2),
            &mut insn[2..len],
            Used::Check(false),
        )?;
        Ok((insn, len as u32, None))
    }

    /// Fetches bytes from the primary space: an instruction's, which no
    /// storage compare compares (`used` a check), or an operand's.
    fn fetch_primary(&self, mem: &MainStorage, addr: u32, buf: &mut [u8], used: Used) -> Exec {
        let e = self.extent_used(
            mem,
            addr,
            buf.len() as u32,
            used,
            self.psw.key,
            INSTRUCTION_SPACE,
        )?;
        Self::read_extent(mem, &e, buf);
        Ok(())
    }

    /// Fetches `N` bytes, big-endian, of a storage operand that an
    /// instruction addresses relative to itself (z/Architecture's
    /// relative-long operands). "When DAT is on, ... the resulting
    /// operand address is in the same address space as that used to
    /// fetch instructions" (SA22-7832-12, p. 5-12): in the
    /// secondary-space mode that is not the space of the other storage
    /// operands.
    pub(crate) fn fetch_beside_instruction<const N: usize>(
        &self,
        mem: &MainStorage,
        addr: u32,
    ) -> Exec<u64> {
        if self.operand_space() == INSTRUCTION_SPACE {
            return self.fetch_be::<N>(mem, addr);
        }
        let mut b = [0u8; N];
        self.fetch_primary(mem, addr, &mut b, Used::Fetch)?;
        Ok(b.iter().fold(0u64, |acc, &x| (acc << 8) | u64::from(x)))
    }

    /// Stores the low `N` bytes of `v`, big-endian, at an operand that an
    /// instruction addresses relative to itself, in the space of
    /// [`Self::fetch_beside_instruction`].
    pub(crate) fn store_beside_instruction<const N: usize>(
        &self,
        mem: &MainStorage,
        addr: u32,
        v: u64,
    ) -> Exec {
        if self.operand_space() == INSTRUCTION_SPACE {
            return self.store_be::<N>(mem, addr, v);
        }
        let b = v.to_be_bytes();
        let e = self.extent_in(mem, addr, N as u32, true, self.psw.key, INSTRUCTION_SPACE)?;
        let mut at = 8 - N;
        for (abs, n) in e.parts() {
            let n = n as usize;
            let _ = mem.write(abs, &b[at..at + n]);
            let _ = mem.mark(abs, true);
            at += n;
        }
        self.per_stored.set(true);
        Ok(())
    }

    /// Executes a fetched instruction; a handler's operands with the
    /// access cache if `cached`.
    fn execute(&mut self, mem: &MainStorage, text: crate::icache::Text, cached: bool) -> Exec {
        let ia = self.psw.address;
        let len = text.len();
        let ilc = (len / 2) as u8;
        // A handler updates the ILC and the instruction address itself.
        let outcome = match crate::general::stepper(text) {
            // A handler changes nothing the access cache depends on.
            Some((handler, fields)) if cached && self.per.get().is_none() => {
                self.acache.enable(mem, &self.access_context(mem));
                let outcome = self.step_by(mem, handler, fields, ia);
                self.acache.disable();
                outcome
            }
            Some((handler, fields)) => self.step_by(mem, handler, fields, ia),
            None => {
                self.psw.ilc = ilc;
                self.psw.address = (ia + len) & ADDR_MASK;
                // The text as one word in storage, so that whatever the
                // operation loads of it is within what was stored.
                let word = text.word().to_ne_bytes();
                let insn = word.first_chunk().expect("six bytes of text");
                self.operation(mem, insn, ia)
            }
        };
        self.exception_address(ia, ilc, outcome)
    }

    /// The outcome of an instruction at `ia` with the ILC `ilc`: an
    /// exception that nullifies leaves the PSW designating the
    /// instruction, and gets the instruction's ILC unless it has its own.
    #[inline]
    pub(crate) fn exception_address(&mut self, ia: u32, ilc: u8, outcome: Exec) -> Exec {
        match outcome {
            Err(Stop::Exception(e, i)) => {
                // Segment- and page-translation exceptions nullify: the old
                // PSW designates the instruction (pp. 6-22, 6-24).
                if e.nullifies() {
                    self.psw.address = ia;
                }
                Err(Stop::Exception(
                    e,
                    if i == ILC_OF_INSTRUCTION { ilc } else { i },
                ))
            }
            other => other,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_extent_tells_the_address_of_each_byte() {
        // An operand over a block boundary: three bytes at the end of one
        // block, two at the start of another that is not next to it.
        let mut e = Extent::default();
        e.push((0x17FD, 3));
        e.push((0x4000, 2));
        assert_eq!(e.first(), 0x17FD);
        let each: Vec<Option<u64>> = (0..6).map(|i| e.address(i)).collect();
        let want = [0x17FD, 0x17FE, 0x17FF, 0x4000, 0x4001];
        assert_eq!(each[..5], want.map(Some));
        assert_eq!(each[5], None);
        assert!(e.addresses().eq(want));
        assert_eq!(Extent::default().address(0), None);
    }

    /// BC-mode disabled wait.
    const DISABLED_WAIT: [u8; 8] = [0x00, 0x02, 0x00, 0x00, 0x00, 0x00, 0x0E, 0xEE];

    /// A CPU at X'1000' (a branch to itself), enabled for external calls,
    /// with a disabled-wait external new PSW and a restart new PSW to
    /// X'2000' that is enabled for external interruptions.
    fn cpu() -> (Cpu, MainStorage) {
        let mem = MainStorage::new(64 * 1024);
        mem.write(0x1000, &[0x47, 0xF0, 0x0F, 0x00]).unwrap(); // B X'F00'
        mem.write(0xF00, &[0x47, 0xF0, 0x0F, 0x00]).unwrap(); // B *
        mem.write(88, &DISABLED_WAIT).unwrap();
        mem.write(0, &[0x01, 0x00, 0x00, 0x00, 0x00, 0x00, 0x20, 0x00])
            .unwrap();
        let mut cpu = Cpu::new();
        cpu.psw = Psw::from_bytes([0x01, 0, 0, 0, 0, 0, 0x10, 0x00]);
        cpu.cr[0] = 0x2000;
        (cpu, mem)
    }

    #[test]
    fn a_run_goes_on_after_an_interruption() {
        // A supervisor call whose new PSW leads back to it, then a
        // program interruption (an operation exception) whose new PSW is a
        // wait state.
        let program = |mem: &MainStorage| {
            mem.write(0x1000, &[0x41, 0x10, 0x10, 0x01, 0x0A, 0x05])
                .unwrap(); // LA 1,1(,1); SVC 5
            mem.write(96, &[0, 0, 0, 0, 0, 0, 0x10, 0x00]).unwrap();
        };
        let (mut cpu, mem) = cpu();
        program(&mem);
        cpu.psw = Psw::from_bytes([0, 0, 0, 0, 0, 0, 0x10, 0x00]);
        // [`Cpu::run`] ends at the interruption.
        assert_eq!(cpu.run(&mem, 100), (2, Step::SupervisorCall(5)));
        // This goes on to the limit: 50 times round.
        let (mut cpu, mem) = self::cpu();
        program(&mem);
        cpu.psw = Psw::from_bytes([0, 0, 0, 0, 0, 0, 0x10, 0x00]);
        assert_eq!(cpu.run_on(&mem, 100), (100, Step::SupervisorCall(5)));
        assert_eq!(cpu.gpr[1], 50);
        // It ends before the limit at what is not an interruption: the
        // wait state that the program new PSW brings.
        mem.write(0x1004, &[0x00, 0x00]).unwrap();
        mem.write(104, &DISABLED_WAIT).unwrap();
        assert_eq!(cpu.run_on(&mem, 100), (3, Step::Wait));
        assert_eq!(cpu.gpr[1], 51);
    }

    #[test]
    fn a_run_goes_on_after_each_kind_of_interruption() {
        // To the loop at X'1000', disabled.
        const ON: [u8; 8] = [0, 0, 0, 0, 0, 0, 0x10, 0x00];
        // An external interruption (an external call).
        let (mut cpu, mem) = cpu();
        mem.write(88, &ON).unwrap();
        assert!(cpu.config.call(0, 0));
        assert_eq!(cpu.run_on(&mem, 10), (10, Step::Executed));
        assert_eq!(mem.read_u32(28).unwrap() & 0x00FF_FFFF, 0x1000);
        // A restart interruption.
        let (mut cpu, mem) = self::cpu();
        mem.write(0, &ON).unwrap();
        cpu.restart();
        assert_eq!(cpu.run_on(&mem, 10), (10, Step::Executed));
        assert_eq!(mem.read_u32(12).unwrap() & 0x00FF_FFFF, 0x1000);
        // An instruction that cannot be fetched (an odd address).
        let (mut cpu, mem) = self::cpu();
        mem.write(104, &ON).unwrap();
        cpu.psw.address = 0x1001;
        assert_eq!(cpu.run_on(&mem, 10), (10, Step::Executed));
        // The program old PSW (BC mode) has the specification exception.
        assert_eq!(mem.read_u32(40).unwrap() & 0xFFFF, 0x0006);
        // At the limit it ends with the interruption.
        let (mut cpu, mem) = self::cpu();
        mem.write(88, &ON).unwrap();
        assert!(cpu.config.call(0, 0));
        assert_eq!(cpu.run_on(&mem, 1), (1, Step::ExternalInterruption(0x1202)));
    }

    /// The instructions executed, by steps and by runs alike: each once,
    /// completed or ended in a program interruption, a supervisor call's
    /// with its interruption; none for an interruption taken between
    /// instructions, an instruction that could not be fetched, the wait
    /// state or the stopped state (FE0304I).
    #[test]
    fn the_instructions_executed_are_counted() {
        // To the loop at X'1000', disabled.
        const ON: [u8; 8] = [0, 0, 0, 0, 0, 0, 0x10, 0x00];
        for runs in [false, true] {
            // `n` steps, or runs that go on after an interruption, to the
            // wait state at most: the last step.
            let go = |cpu: &mut Cpu, mem: &MainStorage, n: u64| -> Step {
                if runs {
                    return cpu.run_on(mem, n).1;
                }
                let mut step = Step::Executed;
                for _ in 0..n {
                    step = cpu.step(mem);
                    if step == Step::Wait {
                        break;
                    }
                }
                step
            };
            // LA 1,1(,1); SVC 5, its new PSW back to the LA.
            let (mut cpu, mem) = self::cpu();
            mem.write(0x1000, &[0x41, 0x10, 0x10, 0x01, 0x0A, 0x05])
                .unwrap();
            mem.write(96, &ON).unwrap();
            cpu.psw = Psw::from_bytes(ON);
            assert_eq!(cpu.instructions(), 0);
            assert_eq!(go(&mut cpu, &mem, 100), Step::SupervisorCall(5));
            assert_eq!((cpu.instructions(), cpu.gpr[1]), (100, 50), "{runs}");
            // An operation exception counts; the wait state that its
            // program new PSW brings does not.
            mem.write(0x1004, &[0x00, 0x00]).unwrap();
            mem.write(104, &DISABLED_WAIT).unwrap();
            assert_eq!(go(&mut cpu, &mem, 100), Step::Wait);
            assert_eq!(cpu.step(&mem), Step::Wait);
            assert_eq!(cpu.instructions(), 102, "{runs}");
            // Stopped, then started in the wait state.
            cpu.stop();
            assert_eq!(cpu.step(&mem), Step::Stopped);
            assert_eq!(cpu.step(&mem), Step::Stopped);
            cpu.start();
            assert_eq!(cpu.step(&mem), Step::Wait);
            assert_eq!(cpu.instructions(), 102, "{runs}");
            // An external interruption (an external call), a restart
            // interruption, and an instruction that cannot be fetched (an
            // odd address), each with nine branches after it.
            let kinds: [fn(&mut Cpu, &MainStorage); 3] = [
                |cpu, mem| {
                    mem.write(88, &ON).unwrap();
                    assert!(cpu.config.call(0, 0));
                },
                |cpu, mem| {
                    mem.write(0, &ON).unwrap();
                    cpu.restart();
                },
                |cpu, mem| {
                    mem.write(104, &ON).unwrap();
                    cpu.psw.address = 0x1001;
                },
            ];
            for (k, kind) in kinds.iter().enumerate() {
                let (mut cpu, mem) = self::cpu();
                kind(&mut cpu, &mem);
                assert_eq!(go(&mut cpu, &mem, 10), Step::Executed);
                assert_eq!(cpu.instructions(), 9, "{runs} {k}");
            }
            // L 2,0(,3) beyond the storage, which a run keeps: its
            // addressing exception counts; where the program new PSW is
            // invalid, the interruption cannot be taken and the
            // instruction counts none.
            let invalid = [0x80, 0x08, 0, 0, 0, 0, 0x10, 0x00];
            for (new, counted) in [(DISABLED_WAIT, 1), (invalid, 0)] {
                let (mut cpu, mem) = self::cpu();
                mem.write(0x1000, &[0x58, 0x20, 0x30, 0x00]).unwrap();
                mem.write(104, &new).unwrap();
                cpu.psw = Psw::from_bytes(ON);
                cpu.gpr[3] = 0x2_0000;
                let step = go(&mut cpu, &mem, 1);
                assert!(
                    matches!(
                        (counted, &step),
                        (1, Step::ProgramInterruption(ProgramException::Addressing))
                            | (0, Step::Unimplemented(_))
                    ),
                    "{runs}: {step:?}"
                );
                assert_eq!(cpu.instructions(), counted, "{runs}");
            }
        }
    }

    #[test]
    fn stop_takes_enabled_interruptions_first() {
        let (mut cpu, mem) = cpu();
        assert!(cpu.config.call(0, 0));
        cpu.stop();
        assert_eq!(cpu.step(&mem), Step::ExternalInterruption(0x1202));
        // Then the CPU stops, also from the wait state.
        assert_eq!(cpu.step(&mem), Step::Stopped);
        assert_eq!(cpu.state, RunState::Stopped);
        assert_eq!(cpu.step(&mem), Step::Stopped);
        cpu.start();
        assert_eq!(cpu.step(&mem), Step::Wait);
    }

    #[test]
    fn a_stop_outside_the_operating_state_leaves_nothing_pending() {
        let (mut cpu, mem) = cpu();
        cpu.stop();
        assert_eq!(cpu.step(&mem), Step::Stopped);
        // The stop key again, which is effective only in the operating
        // state (p. 12-4): the next start is not undone by it.
        cpu.stop();
        assert_eq!(cpu.step(&mem), Step::Stopped);
        cpu.start();
        assert_eq!(cpu.step(&mem), Step::Executed);
        assert_eq!((cpu.state, cpu.instructions()), (RunState::Operating, 1));
        // Nor in the load state: the CPU operates when the load ends.
        cpu.state = RunState::Load;
        cpu.stop();
        cpu.state = RunState::Operating;
        assert_eq!(cpu.step(&mem), Step::Executed);
        assert_eq!(cpu.instructions(), 2);
    }

    #[test]
    fn stop_in_the_wait_state_passes_no_time() {
        let (mut cpu, mem) = cpu();
        cpu.psw = Psw::from_bytes([0x01, 0x02, 0, 0, 0, 0, 0, 0]);
        cpu.cr[0] = 0x0800;
        cpu.clock_comparator = 1 << 40;
        cpu.stop();
        assert_eq!(cpu.step(&mem), Step::Stopped);
        assert_eq!(cpu.tod.value, 0);
    }

    #[test]
    fn restart_from_the_stopped_state() {
        let (mut cpu, mem) = cpu();
        cpu.stop();
        assert_eq!(cpu.step(&mem), Step::Stopped);
        // Pending interruptions are not taken before the restart.
        assert!(cpu.config.call(0, 0));
        cpu.restart();
        assert_eq!(cpu.step(&mem), Step::RestartInterruption);
        assert_eq!(cpu.state, RunState::Operating);
        // BC mode: interruption code zero, the ILC of the last instruction.
        let old = Psw::from_bytes(mem.read_u64(8).unwrap().to_be_bytes());
        assert_eq!((old.interruption_code, old.address), (0, 0x1000));
        assert_eq!(cpu.psw.address, 0x2000);
        assert_eq!(cpu.step(&mem), Step::ExternalInterruption(0x1202));
    }

    #[test]
    fn restart_in_ec_mode_stores_only_the_old_psw() {
        let (mut cpu, mem) = cpu();
        cpu.psw = Psw::from_bytes([0x00, 0x08, 0x00, 0x00, 0x00, 0x00, 0x10, 0x00]);
        mem.write(132, &[0xEE; 12]).unwrap();
        cpu.restart();
        assert_eq!(cpu.step(&mem), Step::RestartInterruption);
        assert_eq!(mem.read_u64(8).unwrap(), 0x0008_0000_0000_1000);
        let mut low = [0u8; 12];
        mem.read(132, &mut low).unwrap();
        assert_eq!(low, [0xEE; 12]);
    }

    #[test]
    fn resets() {
        let (mut cpu, mem) = cpu();
        cpu.psw.cc = 2;
        assert!(cpu.config.call(0, 0));
        cpu.config.signal_emergency(0, 0);
        cpu.prefix = 0x4000;
        cpu.cpu_timer = 5;
        cpu.restart();
        cpu.reset(Reset::Cpu);
        assert_eq!(cpu.state, RunState::Stopped);
        assert!(cpu.external_call().is_none() && !cpu.restart_pending);
        assert_eq!(cpu.emergency_signals(), 0);
        assert_eq!((cpu.psw.cc, cpu.prefix, cpu.cpu_timer), (2, 0x4000, 5));
        assert_eq!(cpu.step(&mem), Step::Stopped);
        cpu.gpr[3] = 3;
        cpu.reset(Reset::InitialCpu);
        assert_eq!(cpu.psw, Psw::default());
        assert_eq!((cpu.prefix, cpu.cpu_timer, cpu.clock_comparator), (0, 0, 0));
        assert_eq!(cpu.cr[0], 0xE0);
        assert_eq!(cpu.cr[2], 0xFFFF_FFFF);
        assert_eq!(cpu.gpr[3], 3);
    }
}
