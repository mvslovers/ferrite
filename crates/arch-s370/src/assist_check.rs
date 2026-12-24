//! The compare mode of FIX PAGE and SVC ASSIST (D186 Q3): a diagnostic for
//! runs of MVS/SP, on the way to the complete forms of GA22-7079-1, pp.
//! 6-9.
//!
//! With `FERRITE_ASSIST_CHECK` naming a file, both instructions take the
//! simplified paths of p. 3 ([`Cpu::fix_page`], [`Cpu::svc_assist`]) in
//! place of their complete forms, so that MVS's own software runs and
//! the CPU does what it did before the complete forms became active
//! (D186 Q3 (b)). Nothing else that the CPU does changes: what the mode
//! reads it reads without side effects (no reference bit, no entry in
//! the translation lookaside buffer, no exception;
//! [`crate::display::real_of_virtual`]), and it stores nothing. Unset,
//! it costs a test on the paths of E502 and E503, and one of a flag of
//! the CPU per run and per step.
//!
//! At each E503 and E502 it works out what the complete form would do
//! ([`Plan`]): the complete form gives up wherever a condition of the
//! manual is not met or MVS's data areas are not settled (D186 Q2), and
//! for SVC ASSIST assists where every condition of p. 8 is met (D188); for
//! FIX PAGE it gives up where p. 6 branches to MPLPFAL, and otherwise
//! assists with the fields of p. 6 as MVS/SP places them. It notes what it
//! read, and where MVS's own path is to be met. For SVC ASSIST that is the
//! point at which the complete form would branch: the type routines MPLESVC1,
//! MPLESVC2 and MPLESVC6 of the MAPL, or MVS/SP's own copies of their start,
//! which its path after E503 reaches without entering the MAPL's: MVS/SP
//! marks both with MONITOR CALL class 7 ([`MVS_MARKS`]). For types 2-4 the
//! watch then goes on to the SVC routine's entry point, since MVS/SP's
//! path takes the SVRB only after its mark ([`TYPE_2_PLACES`]). For FIX
//! PAGE it is the next instruction, to which the routine at MPLPFAL
//! returns (GR14), and the first operand, the loop's address. While it
//! watches, the CPU's runs of general instructions end at once, so that every
//! instruction is a step and its address is seen. When MVS's path meets
//! one of the places, after [`LIMIT`] instructions without, or at the next
//! E502 or E503 of the CPU, it writes one line to the file: what was read,
//! the plan, where MVS's path went and after how many instructions, the
//! general registers there, and the bytes of the watched areas that
//! changed meanwhile. A plan that assists ([`Plan::Assists`]) is compared
//! there with what MVS left (D186 Q3 (b)): FIX PAGE's where MVS's path
//! comes to the place the plan branches to; and for types 2-4 the SVRB it
//! would have dequeued at the SVC routine's entry point
//! ([`Effects::then`]); what it would load that MVS's path does not show
//! the line names as not compared ([`Effects::unseen`]). The lines of a
//! plan that gives up show what MVS's software does in its place, which
//! settles the facts the complete forms need, and the instructions from
//! E503 to the type routine's start are the share of the run that SVC
//! ASSIST would save (Q6).
//!
//! The plans are also the decisions of the complete forms, which read the
//! same fields as operands ([`Reads::Operands`];
//! [`Cpu::svc_assist_complete`], [`Cpu::fix_page_complete`]), so that what
//! the compare runs check is what the complete forms do.

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::fs::File;
use std::io::Write as _;
use std::sync::{LazyLock, Mutex};

use ferrite_mem::MainStorage;

use crate::cpu::{ADDR_MASK, Cpu, Exec, prefixed};
use crate::display::real_of_virtual;
use crate::psw::Psw;
use crate::stats::Counter;

/// The most instructions a watch waits for MVS's path to meet one of its
/// places.
pub(crate) const LIMIT: u64 = 5_000;

/// The file of the compare mode, from `FERRITE_ASSIST_CHECK`, opened at
/// the first E502 or E503: none when the variable is unset or the file
/// cannot be created.
static OUT: LazyLock<Option<Mutex<File>>> = LazyLock::new(|| {
    let path = std::env::var_os("FERRITE_ASSIST_CHECK")?;
    File::create(path).ok().map(Mutex::new)
});

/// The watches of the CPUs, by CPU address.
static WATCHES: LazyLock<Mutex<BTreeMap<u16, Watch>>> =
    LazyLock::new(|| Mutex::new(BTreeMap::new()));

/// Whether the compare mode is on.
#[inline]
pub(crate) fn enabled() -> bool {
    OUT.is_some()
}

/// Location X'A4' (MVS's PSAMPL): bits 8-31 the address of the MAPL
/// (GA22-7079-1, p. 2).
pub(crate) const PSAMPL: u32 = 0xA4;
/// The MAPL's fields (p. 2).
const MPLSVCTA: u32 = 0x00;
const MPLSVRBP: u32 = 0x04;
const MPLESVC1: u32 = 0x08;
const MPLRSVC1: u32 = 0x0C;
const MPLESVC2: u32 = 0x10;
const MPLRSVC2: u32 = 0x14;
const MPLESVC6: u32 = 0x18;
const MPLRSVC6: u32 = 0x1C;
const MPLLCSA: u32 = 0x20;
const MPLLPRIV: u32 = 0x22;
const MPLPFTP: u32 = 0x24;
const MPLMAXFX: u32 = 0x2A;
const MPLCNTRS: u32 = 0x2C;
const MPLPFCM: u32 = 0x38;
const MPLASVTP: u32 = 0x40;
/// Bit 0 of MPLSVCTA and of MPLPFTP: the forms for the dual-address-space
/// facility are used (pp. 6, 8).
const DAS_FORM: u32 = 0x8000_0000;
/// The fields of p. 6 that GA22-7079-1 names but does not place, as
/// MVS/SP 1.3.4 has them: its routine at PVT+X'C4', which counts a fix
/// in the software path (MVS 3.8's mappings the same). The PFTE: the fix
/// count, a halfword at +8; flag byte +X'C' with X'20' an SQA or LSQA
/// frame and X'02' a V=R frame, whose fix count is not examined; flag byte
/// +X'D' with X'04' a frame in the preferred area; the queue index +X'E',
/// X'80' and above a private frame's (the local and LSQA queues).
const PFTE_FIX: u32 = 0x08;
const PFTE_FLAGS: usize = 0x0C;
const PFTE_NOT_COUNTED: u8 = 0x22;
const PFTE_FLAGS2: usize = 0x0D;
const PFTE_PREFERRED: u8 = 0x04;
const PFTE_QUEUE: usize = 0x0E;
const PFTE_PRIVATE_QUEUE: u8 = 0x80;
/// The counters at MPLCNTRS (PVT + X'720'), halfwords: the system's count
/// of fixed frames (PVT+X'726'), and the frames of fixed common pages
/// (PVT+X'72A'), as MVS/SP's routine at PVT+X'C4' counts them.
const CNTRS_FIXED: u32 = 0x06;
const CNTRS_COMMON: u32 = 0x0A;
/// ASCB+X'34': its first byte the address space's RSM flags, X'80' a
/// second-level preferred user; its last three bytes the address of the
/// address space's RSM header, whose halfword at +X'E' counts the frames
/// fixed in the address space.
const ASCB_RSM: u32 = 0x34;
const RSM_SECOND_LEVEL: u32 = 0x8000_0000;
const RSM_FIXED: u32 = 0x0E;
/// The SVC old PSW, and in the EC mode the SVC's ILC and interruption code
/// (GA22-7000-10, pp. 3-38, 6-23).
const SVC_OLD_PSW: u32 = 0x20;
const SVC_ILC: u32 = 0x89;
const SVC_CODE: u32 = 0x8A;
/// The length of an SVC-table entry: MVS/SP's IEAVESVC indexes the table
/// at MPLSVCTA by 8 times the SVC number.
const SVC_ENTRY: u32 = 8;
/// ASCBASID, the ASCB's address-space identifier: +X'24' in MVS/SP's
/// IHAASCB.
const ASCBASID: u32 = 0x24;
/// PSAAOLD, the current ASCB (pp. 6, 8; X'224' in MVS/SP's PSA).
const PSAAOLD: u32 = 0x224;
/// TCBRBP, the TCB's first word: the current RB, into which MVS/SP's SVC
/// path copies the status of the SVC interruption, and in which it puts
/// a new SVRB (MVS/SP reading).
const TCBRBP: u32 = 0x00;
/// The words MVS/SP's SVC path tests before its marks, for the conditions
/// of p. 8 (MVS/SP reading, 2026-12-08): ASCBLOCK, the local lock, at
/// ASCB+X'80'; PSAHLHI, the locks the CPU holds, at X'2F8'; the word at
/// X'49C', nonzero when no task is dispatched (MVS's super bits); in the
/// TCB the flag of SVC screening (TCB+X'CB' bit X'08') and the byte whose
/// bit X'20' marks an SVC suspended for the local lock (TCB+X'F0').
const ASCBLOCK: u32 = 0x80;
const PSAHLHI: u32 = 0x2F8;
const PSASUPER: u32 = 0x49C;
const TCB_SCREENING: u32 = 0xCB;
const SCREENING: u8 = 0x08;
const TCB_SUSPENDED: u32 = 0xF0;
/// In MVS/SP's SVC-table entry: byte +4 says the type (bits X'F0' all
/// zero: type 1; bit X'20': type 6; else types 2 to 4), the halfword at
/// +6 the locks the SVC needs (bit 0 the local lock).
const ENTRY_TYPE: usize = 4;
const TYPE_BITS: u8 = 0xF0;
const TYPE_6: u8 = 0x20;
const ENTRY_LOCKS: usize = 6;
const LOCAL_LOCK: u16 = 0x8000;
/// Bit X'01' of byte +4, SVCASF: the function is assistable (p. 8; D188).
/// Named by IBM's later data area of the table (GA22-7585-05,
/// SVCTABLE); MVS 3.8's mapping calls it reserved. Confirmed on MVS/SP
/// 1.3.4 by measurement: set in every entry whose bits X'0E' (APF, ESR,
/// non-preemptive) are zero but SVC X'65', which needs the CMS lock and
/// which p. 8 excludes anyway, and in none with one of them (2026-12-09).
/// The assist reads this bit alone.
const SVCASF: u8 = 0x01;
/// What MVS/SP's own SVC path leaves by its marks, which the assist leaves
/// in its place (p. 9): the registers at TCB+X'30' (TCBGRS); for type 1
/// the local lock, the CPU's logical address from X'206' in ASCBLOCK, bit
/// X'01' of X'2FB' (PSAHLHI's local lock) and bit X'02' of ASCB+X'67'.
const TCB_GRS: u32 = 0x30;
const LOCK_ID: u32 = 0x206;
const HELD_LOCAL: (u32, u8) = (0x2FB, 0x01);
const ASCB_LOCAL: (u32, u8) = (0x67, 0x02);
/// The SVRB pool of an address space, which types 2-4 dequeue from (p. 8),
/// as MVS/SP's own path does it after its mark X'EFE' (MVS/SP reading,
/// 2026-12-09): at ASCB+X'10' the first free element, zero when the pool
/// is empty, and at ASCB+X'14' a sequence number; COMPARE DOUBLE AND SWAP
/// replaces the two with the element's next (the word at element+4) and
/// the sequence number plus one. The SVRB is MPLSVRBP bytes into the
/// element, after its MBCB part (GR11, p. 9).
const SVRB_POOL: u32 = 0x10;
const POOL_NEXT: u32 = 4;
/// What MVS/SP's path puts into the new SVRB and its TCB besides the
/// pool's work, and the assist in its place: the current RB in RBLINK
/// (SVRB+X'1C'), the registers as at the SVC (the 64 bytes it saved at
/// TCB+X'30') at SVRB+X'20', the SVRB in TCBRBP, and bit X'20' of
/// TCB+X'94'.
const RBLINK: u32 = 0x1C;
const RB_GRS: u32 = 0x20;
const TCB_SVRB: (u32, u8) = (0x94, 0x20);
/// Location X'10', the CVT's address, which the assist loads into GR3
/// (p. 9).
const CVT_POINTER: u32 = 0x10;
/// The bytes before an RB that a watch includes: MVS/SP's RB prefix is
/// X'20' bytes and holds the ILC at RB-3 and the interruption code at
/// RB-2.
const RB_PREFIX: u32 = 0x30;
/// The bytes of an RB that a watch includes, its prefix too.
const RB_LEN: u32 = 0x90;
/// The bytes before GR5's SVRB that the line shows at the SVC routine's
/// entry point after a type routine of types 2-4, and their length:
/// MVS/SP's SVRB is at MPLSVRBP (X'28') in an element of X'118' bytes of
/// the address space's pool.
const SVRB_BEFORE: u32 = 0x30;
const SVRB_LEN: u32 = 0x120;
/// The type routine of types 2-4 and MVS/SP's marks of its start. The
/// complete form enters MPLESVC2 with the SVRB it took from the pool in
/// GR5 (p. 9); MVS/SP's own path takes it only after its mark X'EFE',
/// with GR5 still the caller's RB (MVS/SP on Ferrite, 2026-12-08). So at
/// these the watch notes its line so far and goes on to the SVC routine's
/// entry point, where GR5 holds the SVRB on either path.
const TYPE_2_PLACES: [&str; 3] = ["MPLESVC2", "MC7 EFB", "MC7 EFE"];
/// The name of the SVC routine's entry point as a place.
const ROUTINE: &str = "entry";
/// The codes of MONITOR CALL class 7 with which MVS/SP's IEAVESVC marks
/// the start of the type routines (MVS/SP on Ferrite, 2026-12-08):
/// X'EFC', X'EFB' and X'EFA' at MPLESVC1, MPLESVC2 and MPLESVC6, which
/// only the assist enters, and X'EFF', X'EFE' and X'EFD' on its own path
/// after E503.
pub(crate) const MVS_MARKS: std::ops::RangeInclusive<u32> = 0xEFA..=0xEFF;
/// MONITOR CALL's operation code, and the class of MVS's marks.
const MONITOR_CALL: u8 = 0xAF;
const MARK_CLASS: u8 = 7;

/// An area whose bytes the line names when MVS's path changed them.
#[derive(Clone, Copy, Debug)]
struct Area {
    name: &'static str,
    /// The logical address of the named field, from which the line counts
    /// the offsets.
    at: u32,
    /// The bytes before it that are included, named as negative offsets;
    /// negative where the area starts after the field (the PSA from X'200',
    /// named from 0).
    before: i32,
    /// The bytes included, those before it too.
    len: u32,
}

impl Area {
    const fn new(name: &'static str, at: u32, len: u32) -> Self {
        Self {
            name,
            at,
            before: 0,
            len,
        }
    }

    /// The logical address of the first byte included.
    fn start(&self) -> u32 {
        self.at.wrapping_sub(self.before as u32) & ADDR_MASK
    }
}

/// What the complete form would do (D186): give up, where a condition of
/// the manual is not met or a fact is not settled (Q2), or, for SVC ASSIST
/// with every condition of p. 8 met (D188), assist.
///
/// The effects are not boxed: a plan is made and used at once, for each
/// instruction of the complete forms, and a box would cost an allocation
/// each time.
#[allow(clippy::large_enum_variant)]
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Plan {
    /// Nothing beyond the simplified path, and why.
    GivesUp(Why),
    /// The complete form would assist: `effects` is what it would leave,
    /// for the compare mode to compare with what MVS's own path leaves (Q3
    /// (b)), and what the complete form does ([`Cpu::svc_assist_act`]).
    Assists(Effects),
}

impl std::fmt::Display for Plan {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::GivesUp(why) => write!(f, "gives up: {why}"),
            Self::Assists(e) => {
                write!(f, "assists (not compared:")?;
                for (load, value) in &e.unseen {
                    write!(f, " {load} {value:08X}")?;
                }
                write!(f, ")")
            }
        }
    }
}

/// Why a plan gives up (D186): a condition of the manual not met, or a
/// fact not settled (Q2). Its text is the compare mode's line; for the
/// complete forms, its counter of `stats` is [`Why::svc_counter`] (SVC
/// ASSIST) or [`Why::fix_counter`] (FIX PAGE).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Why {
    /// A field the plan reads is not accessible: the whole text. Only
    /// quiet reads give it ([`Reads::Quiet`]); the complete form's reads
    /// end the instruction instead.
    Inaccessible(&'static str),
    /// SVC ASSIST: the SVC old PSW in the BC mode, where "enabled" is not
    /// settled (p. 8).
    BcMode,
    /// SVC ASSIST's dual-address-space form: the primary, the secondary
    /// and the last-dispatched space differ (p. 8).
    Spaces {
        primary: u32,
        secondary: u32,
        dispatched: u32,
    },
    /// SVC ASSIST's dual-address-space form: the SVC old PSW specifies
    /// the secondary-space mode (p. 8).
    SecondaryMode,
    /// SVC ASSIST: the CPU was not enabled before the SVC, the SVC old
    /// PSW's I/O and external masks (p. 8).
    Disabled(u8),
    /// SVC ASSIST: no task is dispatched, MVS/SP's word at X'49C' (p. 8).
    NoTask(u32),
    /// SVC ASSIST: locks are held, PSAHLHI (p. 8).
    Locks(u32),
    /// SVC ASSIST: SVC screening is active (p. 8).
    Screening,
    /// SVC ASSIST: SVCASF zero (p. 8, D188), with the entry's byte 4.
    NotAssistable(u8),
    /// SVC ASSIST: type 1 needs locks beyond the local lock (p. 8).
    Type1Locks(u16),
    /// SVC ASSIST: type 1 and the local lock held (p. 8).
    LocalLock(u32),
    /// SVC ASSIST: type 6 needs locks (p. 8).
    Type6Locks(u16),
    /// SVC ASSIST: types 2-4 and the SVRB pool empty (p. 8).
    PoolEmpty,
    /// FIX PAGE's dual-address-space form: the ASN's ASVT entry is
    /// free.
    FreeAsvt(u32),
    /// FIX PAGE: the branch to MPLPFAL that p. 6 prescribes: the fix
    /// count zero, the frame not in the preferred area, and the page a
    /// common one or a private one of a second-level preferred user (the
    /// text).
    FixToPfal(&'static str),
    /// FIX PAGE: a count it would increase is at X'FFFF', the fix count
    /// or one of the counts of fixed frames, whose increase p. 6 does not
    /// settle (the count's name).
    FixCountFull(&'static str),
}

impl Why {
    /// The counter of `stats` for SVC ASSIST's complete form that gives
    /// up so ([`Cpu::svc_assist_complete`]). FIX PAGE's reasons, which
    /// SVC ASSIST's plan does not give, map to the counter of facts not
    /// settled; they have their own counters ([`Why::fix_counter`]).
    pub(crate) fn svc_counter(self) -> Counter {
        match self {
            Self::Inaccessible(_) => Counter::SvcInaccessible,
            Self::BcMode | Self::FreeAsvt(_) | Self::FixToPfal(_) | Self::FixCountFull(_) => {
                Counter::SvcUnsettled
            }
            Self::Spaces { .. } => Counter::SvcSpaces,
            Self::SecondaryMode => Counter::SvcSecondary,
            Self::Disabled(_) => Counter::SvcDisabled,
            Self::NoTask(_) => Counter::SvcNoTask,
            Self::Locks(_) => Counter::SvcLocks,
            Self::Screening => Counter::SvcScreening,
            Self::NotAssistable(_) => Counter::SvcNotAssistable,
            Self::Type1Locks(_) => Counter::SvcType1Locks,
            Self::LocalLock(_) => Counter::SvcLocalLock,
            Self::Type6Locks(_) => Counter::SvcType6Locks,
            Self::PoolEmpty => Counter::SvcPoolEmpty,
        }
    }

    /// The counter of `stats` for FIX PAGE's complete form that gives up
    /// so ([`Cpu::fix_page_complete`]). A field not accessible (only quiet
    /// reads give it) and SVC ASSIST's reasons, which FIX PAGE's plan does
    /// not give, map to the counter of other reasons.
    pub(crate) fn fix_counter(self) -> Counter {
        match self {
            Self::FixToPfal(_) => Counter::FixToPfal,
            Self::FixCountFull(_) => Counter::FixCountFull,
            Self::FreeAsvt(_) => Counter::FixFreeAsvt,
            Self::Inaccessible(_)
            | Self::BcMode
            | Self::Spaces { .. }
            | Self::SecondaryMode
            | Self::Disabled(_)
            | Self::NoTask(_)
            | Self::Locks(_)
            | Self::Screening
            | Self::NotAssistable(_)
            | Self::Type1Locks(_)
            | Self::LocalLock(_)
            | Self::Type6Locks(_)
            | Self::PoolEmpty => Counter::FixOther,
        }
    }
}

impl std::fmt::Display for Why {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match *self {
            Self::Inaccessible(what) => f.write_str(what),
            Self::BcMode => f.write_str("not settled: enabled in the BC mode (p. 8)"),
            Self::Spaces {
                primary,
                secondary,
                dispatched,
            } => write!(
                f,
                "the spaces differ (p. 8): primary {primary:04X}, secondary {secondary:04X}, \
                 last dispatched {dispatched:04X}"
            ),
            Self::SecondaryMode => {
                f.write_str("the SVC old PSW specifies the secondary-space mode (p. 8)")
            }
            Self::Disabled(bits) => write!(
                f,
                "the CPU was not enabled before the SVC: masks {bits:02b} (p. 8)"
            ),
            Self::NoTask(s) => write!(f, "no task is dispatched: PSA+49C {s:08X} (p. 8)"),
            Self::Locks(h) => write!(f, "locks are held: PSA+2F8 {h:08X} (p. 8)"),
            Self::Screening => f.write_str("SVC screening is active (p. 8)"),
            Self::NotAssistable(kind) => write!(
                f,
                "the function is not assistable: SVCASF zero, byte 4 {kind:02X} (p. 8)"
            ),
            Self::Type1Locks(locks) => write!(
                f,
                "type 1 needs locks beyond the local lock: {locks:04X} (p. 8)"
            ),
            Self::LocalLock(l) => write!(f, "the local lock is held: {l:08X} (p. 8)"),
            Self::Type6Locks(locks) => write!(f, "type 6 needs locks: {locks:04X} (p. 8)"),
            Self::PoolEmpty => f.write_str("the SVRB pool is empty (p. 8)"),
            Self::FreeAsvt(asn) => write!(f, "ASN {asn:04X}'s ASVT entry is free"),
            Self::FixToPfal(page) => write!(
                f,
                "to MPLPFAL: the fix count zero, the frame not preferred, {page} (p. 6)"
            ),
            Self::FixCountFull(count) => write!(f, "not settled: {count} is X'FFFF' (p. 6)"),
        }
    }
}

/// What a plan would leave: bytes it would store, each with its name in
/// the line and its logical address, and the general registers it would
/// load. `then` is what it would leave that MVS's own path leaves only
/// after its mark, by the SVC routine's entry point: the SVRB of types
/// 2-4. `unseen` is what it would load that MVS's own path does not show,
/// which the line names as not compared: registers that path uses
/// otherwise, and the instruction address it would branch to ("psw").
/// `interlock` is the interlocked update the complete form makes before
/// it stores anything else (pp. 8-9), which is also among `stores` or
/// those of `then` for the comparison. `checks` are bytes the plan would
/// leave as they are, compared like `stores` but never stored: FIX
/// PAGE's PFTE beside its fix count.
///
/// It is kept in place, with no allocation, as the complete forms make a
/// plan for each instruction: the names are those of the code, the bytes
/// of every field are in `bytes`, and each list holds as many as the
/// plans of [`Cpu::svc_plan`] and [`Cpu::fix_plan`] make at most.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Effects {
    bytes: Few<u8, 192>,
    stores: Few<Field, 8>,
    checks: Few<Field, 6>,
    gprs: Few<(usize, u32), 4>,
    then: Option<Then>,
    unseen: Few<(Load, u32), 8>,
    interlock: Option<Interlock>,
}

/// What a plan of types 2-4 would leave by the SVC routine's entry point
/// ([`Effects::then`]): its stores, whose bytes are in the plan's, and the
/// general registers.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Then {
    stores: Few<Field, 5>,
    gprs: Few<(usize, u32), 5>,
}

/// A field of [`Effects`]: its name in the line, its logical address, and
/// where its bytes are in [`Effects::bytes`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Field {
    name: &'static str,
    at: u32,
    from: u8,
    len: u8,
}

/// Up to `N` of `T`, in place: a list whose most is fixed by the code
/// that fills it. A push beyond `N` is a fault of that code and panics.
#[derive(Clone, Copy)]
struct Few<T, const N: usize> {
    n: u8,
    items: [T; N],
}

impl<T: Copy + Default, const N: usize> Default for Few<T, N> {
    fn default() -> Self {
        Self {
            n: 0,
            items: [T::default(); N],
        }
    }
}

impl<T: Copy, const N: usize> Few<T, N> {
    fn push(&mut self, item: T) {
        self.items[usize::from(self.n)] = item;
        self.n += 1;
    }
}

impl<T, const N: usize> std::ops::Deref for Few<T, N> {
    type Target = [T];

    fn deref(&self) -> &[T] {
        &self.items[..usize::from(self.n)]
    }
}

impl<'a, T, const N: usize> IntoIterator for &'a Few<T, N> {
    type Item = &'a T;
    type IntoIter = std::slice::Iter<'a, T>;

    fn into_iter(self) -> Self::IntoIter {
        self.iter()
    }
}

impl<T: PartialEq, const N: usize> PartialEq for Few<T, N> {
    fn eq(&self, other: &Self) -> bool {
        **self == **other
    }
}

impl<T: Eq, const N: usize> Eq for Few<T, N> {}

impl<T: std::fmt::Debug, const N: usize> std::fmt::Debug for Few<T, N> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_list().entries(self.iter()).finish()
    }
}

/// What a plan would load that MVS's own path does not show.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Load {
    /// A general register.
    Gr(usize),
    /// The PSW's instruction address.
    #[default]
    Psw,
}

impl std::fmt::Display for Load {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Gr(r) => write!(f, "gr{r}"),
            Self::Psw => write!(f, "psw"),
        }
    }
}

/// The interlocked update of SVC ASSIST's complete form (p. 8): the
/// attempt to obtain the local lock, COMPARE AND SWAP of ASCBLOCK from
/// zero (type 1), or to dequeue an SVRB, COMPARE DOUBLE AND SWAP of the
/// pool's first element and sequence number at ASCB+X'10' (types 2-4), as
/// MVS/SP's own path makes them. It replaces the word, or the doubleword
/// if `double`, at the logical address `at` by `new` only if it is still
/// `expected`, as the plan read it; if not, the attempt fails and the
/// assist does nothing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Interlock {
    pub(crate) at: u32,
    pub(crate) double: bool,
    pub(crate) expected: u64,
    pub(crate) new: u64,
}

/// How a plan reads storage: without side effects for the compare mode
/// (`Quiet`, an inaccessible field a reason to give up), or as the
/// operands of the complete form (`Operands`: reference bits, and an
/// access exception that ends the instruction).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Reads {
    Quiet,
    Operands,
}

/// An SVC's table entry: its logical address and its 8 bytes.
#[derive(Clone, Copy, Debug)]
struct SvcEntry {
    at: u32,
    bytes: [u8; 8],
}

/// The SVRB a plan of types 2-4 dequeues (p. 8): the pool's first word as
/// read (`head`) and the element's address in it, the sequence number as
/// read, the element's next, and the SVRB's address in the element.
#[derive(Clone, Copy, Debug)]
struct Dequeue {
    head: u32,
    element: u32,
    sequence: u32,
    next: u32,
    svrb: u32,
}

impl Effects {
    /// `bytes` kept in [`Effects::bytes`], as a field named `name` at `at`.
    fn field(&mut self, name: &'static str, at: u32, bytes: &[u8]) -> Field {
        let from = self.bytes.n;
        for &b in bytes {
            self.bytes.push(b);
        }
        Field {
            name,
            at,
            from,
            len: bytes.len() as u8,
        }
    }

    fn store(&mut self, name: &'static str, at: u32, bytes: &[u8]) {
        let f = self.field(name, at & ADDR_MASK, bytes);
        self.stores.push(f);
    }

    fn check(&mut self, name: &'static str, at: u32, bytes: &[u8]) {
        let f = self.field(name, at, bytes);
        self.checks.push(f);
    }

    /// A store of [`Effects::then`].
    fn then_store(&mut self, name: &'static str, at: u32, bytes: &[u8]) {
        let f = self.field(name, at & ADDR_MASK, bytes);
        self.then.get_or_insert_default().stores.push(f);
    }

    /// A field's name, logical address and bytes.
    fn named(&self, f: &Field) -> (&'static str, u32, &[u8]) {
        let from = usize::from(f.from);
        (f.name, f.at, &self.bytes[from..from + usize::from(f.len)])
    }

    /// The stores and then the checks of the plan's own effects, or with
    /// `then` those of [`Effects::then`]: name, logical address and bytes.
    fn fields(&self, then: bool) -> impl Iterator<Item = (&'static str, u32, &[u8])> {
        let (stores, checks): (&[Field], &[Field]) = match (then, &self.then) {
            (false, _) => (&self.stores, &self.checks),
            (true, Some(t)) => (&t.stores, &[]),
            (true, None) => (&[], &[]),
        };
        stores.iter().chain(checks).map(|f| self.named(f))
    }

    /// The general registers the plan's own effects load, or with `then`
    /// those of [`Effects::then`].
    fn registers(&self, then: bool) -> &[(usize, u32)] {
        match (then, &self.then) {
            (false, _) => &self.gprs,
            (true, Some(t)) => &t.gprs,
            (true, None) => &[],
        }
    }

    /// Every store, with those of [`Effects::then`]: logical address and
    /// bytes.
    pub(crate) fn writes(&self) -> impl Iterator<Item = (u32, &[u8])> {
        let then: &[Field] = self.then.as_ref().map_or(&[], |t| &t.stores);
        self.stores
            .iter()
            .chain(then)
            .map(|f| self.named(f))
            .map(|(_, at, b)| (at, b))
    }

    /// The interlocked update, if any.
    pub(crate) fn interlock(&self) -> Option<Interlock> {
        self.interlock
    }

    /// Every general register loaded, with those of [`Effects::then`] and
    /// [`Effects::unseen`], by its number: the last of them where several
    /// load one.
    pub(crate) fn loads(&self) -> [Option<u32>; 16] {
        let mut out = [None; 16];
        let then = self.registers(true).iter().copied();
        let unseen = self.unseen.iter().filter_map(|(l, v)| match l {
            Load::Gr(r) => Some((*r, *v)),
            Load::Psw => None,
        });
        for (r, v) in self.gprs.iter().copied().chain(then).chain(unseen) {
            out[r] = Some(v);
        }
        out
    }

    /// The instruction address loaded, if any.
    pub(crate) fn address(&self) -> Option<u32> {
        self.unseen
            .iter()
            .find(|(l, _)| *l == Load::Psw)
            .map(|(_, v)| *v)
    }
}

/// What a CPU's watch notes at its instruction.
#[derive(Clone, Debug)]
struct Watch {
    /// The start of the line: the instruction, what was read, the plan.
    head: String,
    /// The places of MVS's path, with their names.
    places: Vec<(&'static str, u32)>,
    /// Whether this is SVC ASSIST's watch: MVS's marks of the type routines
    /// end it too ([`MVS_MARKS`]), and at the type routine of types 2-4 it
    /// goes on to the SVC routine's entry point ([`TYPE_2_PLACES`]).
    svc: bool,
    /// SVC ASSIST's watch: the SVC routine's entry point, the first word of
    /// the SVC's table entry.
    routine: Option<u32>,
    /// The line up to the type routine of types 2-4, once met: from there
    /// the watch waits for [`Watch::routine`] only.
    first: Option<String>,
    /// What a plan that assists would leave ([`Plan::Assists`]), compared
    /// at the type routine's start with what MVS's path left, and its
    /// [`Effects::then`] at the SVC routine's entry point.
    as_if: Option<Effects>,
    /// The watched areas, and their bytes at the instruction (`None`
    /// where they could not be read).
    areas: Vec<(Area, Option<Vec<u8>>)>,
    /// The instructions executed since.
    steps: u64,
}

impl Cpu {
    /// The real address of the logical address `logical` as an operand of
    /// the MVS assists (GA22-7079-1, p. 1), without side effects: through
    /// CR1, or CR7 in the secondary-space mode, when DAT is on.
    fn quiet_real(&self, mem: &MainStorage, logical: u32) -> Option<u32> {
        let logical = logical & ADDR_MASK;
        if !self.psw.dat() {
            return Some(logical);
        }
        let std = if self.psw.space_control {
            self.cr[7]
        } else {
            self.cr[1]
        };
        real_of_virtual(
            mem,
            self.cr[0],
            std,
            self.prefix,
            logical,
            self.extended_real(),
        )
        .ok()
    }

    /// The bytes at the logical address `logical`, as many as `out` holds,
    /// read into it without side effects; `None` if a byte cannot be.
    fn quiet_into(&self, mem: &MainStorage, logical: u32, out: &mut [u8]) -> Option<()> {
        let len = out.len() as u32;
        let mut done = 0u32;
        while done < len {
            let at = logical.wrapping_add(done) & ADDR_MASK;
            let in_page = (0x1000 - (at & 0xFFF)).min(len - done);
            let real = self.quiet_real(mem, at)?;
            let abs = prefixed(self.prefix, real);
            let to = (done + in_page) as usize;
            mem.read(abs, &mut out[done as usize..to]).ok()?;
            done += in_page;
        }
        Some(())
    }

    /// `len` bytes at the logical address `logical`, read without side
    /// effects; `None` if a byte cannot be.
    fn quiet_bytes(&self, mem: &MainStorage, logical: u32, len: u32) -> Option<Vec<u8>> {
        let mut out = vec![0u8; len as usize];
        self.quiet_into(mem, logical, &mut out)?;
        Some(out)
    }

    /// The word at the logical address `logical`, read without side
    /// effects.
    fn quiet_word(&self, mem: &MainStorage, logical: u32) -> Option<u32> {
        let mut b = [0u8; 4];
        self.quiet_into(mem, logical, &mut b)?;
        Some(u32::from_be_bytes(b))
    }

    /// The `N` bytes at the logical address `logical` as a plan reads them
    /// ([`Reads`]): quietly, `None` if a byte cannot be read; or as an
    /// operand, with its access exception.
    fn plan_read<const N: usize>(
        &self,
        mem: &MainStorage,
        how: Reads,
        logical: u32,
    ) -> Exec<Option<[u8; N]>> {
        let mut b = [0u8; N];
        match how {
            Reads::Quiet => Ok(self.quiet_into(mem, logical, &mut b).map(|()| b)),
            Reads::Operands => {
                self.fetch(mem, logical & ADDR_MASK, &mut b)?;
                Ok(Some(b))
            }
        }
    }

    /// The word at the logical address `logical` as a plan reads it.
    fn plan_word(&self, mem: &MainStorage, how: Reads, logical: u32) -> Exec<Option<u32>> {
        Ok(self.plan_read(mem, how, logical)?.map(u32::from_be_bytes))
    }

    /// The compare mode at SVC ASSIST, `a1` and `a2` its operands' logical
    /// addresses; [`Cpu::svc_assist`] calls it when [`enabled`].
    pub(crate) fn check_svc_assist(&mut self, mem: &MainStorage, a1: u32, a2: u32) {
        let at = self.psw.address.wrapping_sub(6) & ADDR_MASK;
        let w = |cpu: &Self, a: u32| cpu.quiet_word(mem, a);
        let mapl = w(self, PSAMPL).map(|m| m & ADDR_MASK);
        let svcta = mapl.and_then(|m| w(self, m + MPLSVCTA));
        let mut head = format!(
            "E503 cpu {:X} at {at:06X} form {}",
            self.cpu_address,
            self.form(svcta)
        );
        let ascb = w(self, a1);
        let tcb = w(self, a2);
        let old = self.quiet_bytes(mem, SVC_OLD_PSW, 8);
        let number = self.svc_number(mem, Reads::Quiet).ok().flatten();
        let ilc = match &old {
            Some(b) if b[1] & 0x08 != 0 => {
                self.quiet_bytes(mem, SVC_ILC, 1).map(|v| (v[0] >> 1) & 3)
            }
            Some(b) => Some(b[4] >> 6),
            None => None,
        };
        let _ = write!(
            head,
            " svc {} ilc {} old-psw {} ascb {} tcb {} mapl {}",
            opt_hex(number.map(u32::from), 2),
            ilc.map_or("-".into(), |i| i.to_string()),
            old.as_deref().map_or("-".into(), hex),
            opt_hex(ascb, 8),
            opt_hex(tcb, 8),
            opt_hex(mapl, 6),
        );
        let mut places = Vec::new();
        let mut routine = None;
        if let Some(m) = mapl {
            let _ = write!(
                head,
                " svcta {} svrbp {}",
                opt_hex(svcta, 8),
                opt_hex(w(self, m + MPLSVRBP), 8)
            );
            if let (Some(t), Some(n)) = (svcta, number) {
                let entry = (t & ADDR_MASK).wrapping_add(SVC_ENTRY * u32::from(n));
                let bytes = self.quiet_bytes(mem, entry, SVC_ENTRY);
                routine = bytes
                    .as_deref()
                    .map(|b| u32::from_be_bytes([b[0], b[1], b[2], b[3]]) & ADDR_MASK);
                let _ = write!(
                    head,
                    " entry {:06X}={}",
                    entry & ADDR_MASK,
                    bytes.as_deref().map_or("-".into(), hex)
                );
            }
            for (name, field) in [
                ("MPLESVC1", MPLESVC1),
                ("MPLESVC2", MPLESVC2),
                ("MPLESVC6", MPLESVC6),
            ] {
                if let Some(e) = w(self, m + field) {
                    places.push((name, e & ADDR_MASK));
                }
            }
        }
        // The PSA from X'200', its offsets named from 0.
        let mut areas = vec![Area {
            name: "PSA",
            at: 0,
            before: -0x200,
            len: 0x500,
        }];
        if let Some(t) = tcb {
            let t = t & ADDR_MASK;
            areas.push(Area::new("TCB", t, 0x100));
            if let Some(rb) = w(self, t.wrapping_add(TCBRBP)) {
                let rb = rb & ADDR_MASK;
                let _ = write!(head, " rb {rb:06X}");
                areas.push(Area {
                    name: "RB",
                    at: rb,
                    before: RB_PREFIX as i32,
                    len: RB_LEN,
                });
            }
        }
        if let Some(a) = ascb {
            areas.push(Area::new("ASCB", a & ADDR_MASK, 0xE0));
        }
        // The words the conditions of p. 8 rest on, as read here.
        let byte = |cpu: &Self, a: u32| cpu.quiet_bytes(mem, a, 1).map(|b| u32::from(b[0]));
        let at_tcb = |off: u32| tcb.and_then(|t| byte(self, (t & ADDR_MASK).wrapping_add(off)));
        let _ = write!(
            head,
            " ascb+80 {} psa+2f8 {} psa+49c {} tcb+cb {} tcb+f0 {}",
            opt_hex(
                ascb.and_then(|a| w(self, (a & ADDR_MASK).wrapping_add(ASCBLOCK))),
                8
            ),
            opt_hex(w(self, PSAHLHI), 8),
            opt_hex(w(self, PSASUPER), 8),
            opt_hex(at_tcb(TCB_SCREENING), 2),
            opt_hex(at_tcb(TCB_SUSPENDED), 2),
        );
        let plan = self
            .svc_plan(mem, Reads::Quiet, a1, a2, mapl)
            .unwrap_or(Plan::GivesUp(Why::Inaccessible(
                "an access exception in a quiet read",
            )));
        let _ = write!(head, " plan {plan}");
        let as_if = match plan {
            Plan::Assists(effects) => Some(effects),
            Plan::GivesUp(_) => None,
        };
        self.watch(mem, head, places, routine, areas, as_if);
    }

    /// The form of the complete assist a line is about (D187 Q1): the one
    /// for dual address space with `mvs-assists-3033x` installed and bit 0
    /// of `word` (MPLSVCTA for E503, MPLPFTP for E502) one, else the first
    /// form (p. 8); "-" where the word could not be read.
    fn form(&self, word: Option<u32>) -> &'static str {
        if !self.installed("mvs-assists-3033x") {
            return "first";
        }
        match word {
            Some(w) if w & DAS_FORM != 0 => "das",
            Some(_) => "first",
            None => "-",
        }
    }

    /// The SVC's number: in the EC mode the interruption code's low byte at
    /// X'8B', in the BC mode the SVC old PSW's (GA22-7000-10, p. 6-23).
    fn svc_number(&self, mem: &MainStorage, how: Reads) -> Exec<Option<u16>> {
        Ok(match self.plan_read::<8>(mem, how, SVC_OLD_PSW)? {
            Some(b) if b[1] & 0x08 != 0 => self
                .plan_read::<2>(mem, how, SVC_CODE)?
                .map(|c| u16::from(c[1])),
            Some(b) => Some(u16::from_be_bytes([b[2], b[3]]) & 0xFF),
            None => None,
        })
    }

    /// What the complete form of SVC ASSIST does (pp. 8-9; D186, D188):
    /// it gives up where a condition is not met or a fact not settled, and
    /// assists where every condition is met. `a1` and `a2` are the
    /// operands' logical addresses, the words with the current ASCB and
    /// TCB, `mapl` the MAPL's address. The compare mode reads quietly
    /// ([`Reads::Quiet`]), the complete form reads its operands
    /// ([`Reads::Operands`]; [`Cpu::svc_assist_complete`]), the one plan
    /// for both.
    pub(crate) fn svc_plan(
        &self,
        mem: &MainStorage,
        how: Reads,
        a1: u32,
        a2: u32,
        mapl: Option<u32>,
    ) -> Exec<Plan> {
        let w = |a: u32| self.plan_word(mem, how, a);
        let give_up = |what: &'static str| Ok(Plan::GivesUp(Why::Inaccessible(what)));
        let not = |why: Why| Ok(Plan::GivesUp(why));
        let Some(mapl) = mapl else {
            return give_up("the MAPL is not accessible");
        };
        let Some(svcta) = w(mapl + MPLSVCTA)? else {
            return give_up("MPLSVCTA is not accessible");
        };
        let Some(old) = self.plan_read(mem, how, SVC_OLD_PSW)? else {
            return give_up("the SVC old PSW is not accessible");
        };
        let old = Psw::from_bytes(old);
        // The dual-address-space form (p. 8): with the facility installed
        // and MPLSVCTA bit 0 one, only when the primary, the secondary and
        // the last-dispatched space are the same, and the SVC old PSW
        // specifies the primary-space mode.
        if self.installed("mvs-assists-3033x") && svcta & DAS_FORM != 0 {
            let Some(ascb) = w(a1)? else {
                return give_up("the first operand is not accessible");
            };
            let Some(asid) = w((ascb & ADDR_MASK).wrapping_add(ASCBASID))?.map(|v| v >> 16) else {
                return give_up("ASCBASID is not accessible");
            };
            let (pasn, sasn) = (self.cr[4] & 0xFFFF, self.cr[3] & 0xFFFF);
            if pasn != sasn || pasn != asid {
                return not(Why::Spaces {
                    primary: pasn,
                    secondary: sasn,
                    dispatched: asid,
                });
            }
            if old.ec && old.space_control {
                return not(Why::SecondaryMode);
            }
        }
        // The CPU enabled before the SVC interruption (p. 8): as MVS/SP's
        // path tests it, the SVC old PSW's I/O and external masks both
        // one. In the BC mode, whose byte 0 holds channel masks, it is not
        // settled.
        if !old.ec {
            return not(Why::BcMode);
        }
        let bits = old.to_bytes()[0] & 0x03;
        if bits != 0x03 {
            return not(Why::Disabled(bits));
        }
        // A task dispatched, holding no locks (p. 8): MVS/SP's word at
        // X'49C' and PSAHLHI both zero.
        match (w(PSASUPER)?, w(PSAHLHI)?) {
            (Some(0), Some(0)) => {}
            (Some(s), Some(0)) => return not(Why::NoTask(s)),
            (Some(_), Some(h)) => return not(Why::Locks(h)),
            _ => return give_up("the PSA's words are not accessible"),
        }
        let Some(tcb) = w(a2)?.map(|t| t & ADDR_MASK) else {
            return give_up("the second operand is not accessible");
        };
        match self.plan_read::<1>(mem, how, tcb.wrapping_add(TCB_SCREENING))? {
            Some(b) if b[0] & SCREENING != 0 => {
                return not(Why::Screening);
            }
            Some(_) => {}
            None => return give_up("the TCB is not accessible"),
        }
        let Some(number) = self.svc_number(mem, how)? else {
            return give_up("the SVC number is not accessible");
        };
        let at = (svcta & ADDR_MASK).wrapping_add(SVC_ENTRY * u32::from(number));
        let Some(entry) = self.plan_read::<{ SVC_ENTRY as usize }>(mem, how, at)? else {
            return give_up("the SVC's table entry is not accessible");
        };
        let locks = u16::from_be_bytes([entry[ENTRY_LOCKS], entry[ENTRY_LOCKS + 1]]);
        let kind = entry[ENTRY_TYPE];
        // An assistable function (p. 8): SVCASF, before the lock or the
        // SVRB is taken (D188).
        if kind & SVCASF == 0 {
            return not(Why::NotAssistable(kind));
        }
        let mut dequeue = None;
        if kind & TYPE_BITS == 0 {
            // Type 1 (p. 8): the local lock the only one it needs, and the
            // attempt to obtain it successful.
            if locks & !LOCAL_LOCK != 0 {
                return not(Why::Type1Locks(locks));
            }
            let lock = match w(a1)? {
                Some(a) => w((a & ADDR_MASK).wrapping_add(ASCBLOCK))?,
                None => None,
            };
            match lock {
                Some(0) => {}
                Some(l) => return not(Why::LocalLock(l)),
                None => return give_up("ASCBLOCK is not accessible"),
            }
        } else if kind & TYPE_6 != 0 {
            // Type 6 (p. 8): only a function that needs no locks.
            if locks != 0 {
                return not(Why::Type6Locks(locks));
            }
        } else {
            // Types 2-4 (p. 8): an SVRB dequeued from the pool of the
            // current address space, as MVS/SP keeps it.
            let Some(ascb) = w(a1)?.map(|a| a & ADDR_MASK) else {
                return give_up("the first operand is not accessible");
            };
            let pool = ascb.wrapping_add(SVRB_POOL);
            let (Some(head), Some(sequence)) = (w(pool)?, w(pool.wrapping_add(4))?) else {
                return give_up("the SVRB pool is not accessible");
            };
            if head == 0 {
                return not(Why::PoolEmpty);
            }
            let Some(next) = w((head & ADDR_MASK).wrapping_add(POOL_NEXT))? else {
                return give_up("the SVRB pool's first element is not accessible");
            };
            let Some(prefix) = w(mapl + MPLSVRBP)? else {
                return give_up("MPLSVRBP is not accessible");
            };
            dequeue = Some(Dequeue {
                head,
                element: head & ADDR_MASK,
                sequence,
                next,
                svrb: head.wrapping_add(prefix) & ADDR_MASK,
            });
        }
        let entry = SvcEntry {
            at: at & ADDR_MASK,
            bytes: entry,
        };
        Ok(
            match self.svc_effects(mem, how, a1, a2, mapl, &entry, dequeue)? {
                Some(effects) => Plan::Assists(effects),
                None => Plan::GivesUp(Why::Inaccessible(
                    "a field the assist reads is not accessible",
                )),
            },
        )
    }

    /// What SVC ASSIST would leave (p. 9), where MVS/SP's own path leaves
    /// it by its mark: the status of the SVC interruption in the current RB
    /// (the SVC old PSW at RB+X'10', the ILC's byte at RB-3, the
    /// interruption code at RB-2), the general registers at TCB+X'30', for
    /// type 1 the local lock; in GR4 and GR7 the operands' words, in GR5 for
    /// types 1 and 6 the RB. For types 2-4 (`dequeue`) what MVS/SP's path
    /// leaves only after its mark, by the SVC routine's entry point
    /// ([`Effects::then`]): the pool's new first element and sequence
    /// number, the SVRB's RBLINK and registers, TCBRBP and TCB+X'94', and
    /// the registers the routine receives, GR3 to GR7 (p. 9). What MVS/SP's
    /// path does not show goes to [`Effects::unseen`]: GR8 the current RB,
    /// GR9 and GR14 the type's entry and exit addresses from the MAPL, for
    /// types 2-4 GR11 the pool element, GR12 the table entry's address, for
    /// types 1 and 6 GR3 and GR6 (the watch ends at the mark), and the
    /// instruction address from GR9 (p. 9). `None` where something cannot be
    /// read.
    #[allow(clippy::too_many_arguments)]
    fn svc_effects(
        &self,
        mem: &MainStorage,
        how: Reads,
        a1: u32,
        a2: u32,
        mapl: u32,
        entry: &SvcEntry,
        dequeue: Option<Dequeue>,
    ) -> Exec<Option<Effects>> {
        // A field as the plan reads it; without it, no effects.
        macro_rules! read {
            ($r:expr) => {
                match $r? {
                    Some(v) => v,
                    None => return Ok(None),
                }
            };
        }
        let w = |a: u32| self.plan_word(mem, how, a);
        let byte = |a: u32| self.plan_read::<1>(mem, how, a);
        let kind = entry.bytes[ENTRY_TYPE];
        let routine = u32::from_be_bytes([
            entry.bytes[0],
            entry.bytes[1],
            entry.bytes[2],
            entry.bytes[3],
        ]);
        let (ascb_word, tcb_word) = (read!(w(a1)), read!(w(a2)));
        let (ascb, tcb) = (ascb_word & ADDR_MASK, tcb_word & ADDR_MASK);
        let rb = read!(w(tcb.wrapping_add(TCBRBP))) & ADDR_MASK;
        let mut e = Effects::default();
        let old = read!(self.plan_read::<8>(mem, how, SVC_OLD_PSW));
        e.store("RB+10", rb.wrapping_add(0x10), &old);
        e.store("RB-3", rb.wrapping_sub(3), &read!(byte(SVC_ILC)));
        let code = read!(self.plan_read::<2>(mem, how, SVC_CODE));
        e.store("RB-2", rb.wrapping_sub(2), &code);
        let mut regs = [0u8; 64];
        for (to, r) in regs.as_chunks_mut::<4>().0.iter_mut().zip(self.gpr.iter()) {
            *to = r.to_be_bytes();
        }
        e.store("TCB+30", tcb.wrapping_add(TCB_GRS), &regs);
        e.gprs.push((4, tcb_word));
        if kind & TYPE_BITS == 0 || kind & TYPE_6 != 0 {
            e.gprs.push((5, rb));
        }
        e.gprs.push((7, ascb_word));
        if let Some(d) = dequeue {
            let pool = u64::from(d.next) << 32 | u64::from(d.sequence.wrapping_add(1));
            e.then_store("ASCB+10", ascb.wrapping_add(SVRB_POOL), &pool.to_be_bytes());
            e.then_store("SVRB+1C", d.svrb.wrapping_add(RBLINK), &rb.to_be_bytes());
            e.then_store("SVRB+20", d.svrb.wrapping_add(RB_GRS), &regs);
            e.then_store("TCB+0", tcb.wrapping_add(TCBRBP), &d.svrb.to_be_bytes());
            let (off, bit) = TCB_SVRB;
            let flags = read!(byte(tcb.wrapping_add(off)))[0];
            e.then_store("TCB+94", tcb.wrapping_add(off), &[flags | bit]);
            let cvt = read!(w(CVT_POINTER));
            let then = e.then.get_or_insert_default();
            for r in [
                (3, cvt),
                (4, tcb_word),
                (5, d.svrb),
                (6, routine),
                (7, ascb_word),
            ] {
                then.gprs.push(r);
            }
            e.interlock = Some(Interlock {
                at: ascb.wrapping_add(SVRB_POOL),
                double: true,
                expected: u64::from(d.head) << 32 | u64::from(d.sequence),
                new: pool,
            });
        }
        let (entry_field, exit_field) = if kind & TYPE_BITS == 0 {
            (MPLESVC1, MPLRSVC1)
        } else if kind & TYPE_6 != 0 {
            (MPLESVC6, MPLRSVC6)
        } else {
            (MPLESVC2, MPLRSVC2)
        };
        let gr9 = read!(w(mapl.wrapping_add(entry_field)));
        if dequeue.is_none() {
            e.unseen.push((Load::Gr(3), read!(w(CVT_POINTER))));
            e.unseen.push((Load::Gr(6), routine));
        }
        e.unseen.push((Load::Gr(8), rb));
        e.unseen.push((Load::Gr(9), gr9));
        if let Some(d) = dequeue {
            e.unseen.push((Load::Gr(11), d.element));
        }
        e.unseen.push((Load::Gr(12), entry.at));
        e.unseen
            .push((Load::Gr(14), read!(w(mapl.wrapping_add(exit_field)))));
        e.unseen.push((Load::Psw, gr9 & ADDR_MASK));
        if kind & TYPE_BITS == 0 {
            let id = read!(self.plan_read(mem, how, LOCK_ID));
            let lock = u32::from(u16::from_be_bytes(id));
            e.store("ASCB+80", ascb.wrapping_add(ASCBLOCK), &lock.to_be_bytes());
            e.interlock = Some(Interlock {
                at: ascb.wrapping_add(ASCBLOCK),
                double: false,
                expected: 0,
                new: u64::from(lock),
            });
            let (at, bit) = HELD_LOCAL;
            let held = read!(byte(at))[0];
            e.store("PSA+2FB", at, &[held | bit]);
            let (off, bit) = ASCB_LOCAL;
            let flags = read!(byte(ascb.wrapping_add(off)))[0];
            e.store("ASCB+67", ascb.wrapping_add(off), &[flags | bit]);
        }
        Ok(Some(e))
    }

    /// The comparison of a plan's effects with what MVS's path left, at the
    /// type routine's start ("as-if") or, for [`Effects::then`], at the SVC
    /// routine's entry point ("as-if at entry"): "same" with the bytes and
    /// registers compared, or each byte run and register that differs, the
    /// plan's value first. Only `e`'s own effects, or with `then` only
    /// those of [`Effects::then`].
    fn as_if_part(&self, mem: &MainStorage, e: &Effects, then: bool, label: &str) -> String {
        let mut differ = String::new();
        let mut bytes = 0;
        for (name, at, want) in e.fields(then) {
            bytes += want.len();
            let got = self.quiet_bytes(mem, at, want.len() as u32);
            if got.as_deref() != Some(want) {
                let _ = write!(
                    differ,
                    " {name} {}/{}",
                    hex(want),
                    got.as_deref().map_or("-".into(), hex)
                );
            }
        }
        for &(r, want) in e.registers(then) {
            if self.gpr[r] != want {
                let _ = write!(differ, " gr{r} {want:08X}/{:08X}", self.gpr[r]);
            }
        }
        if differ.is_empty() {
            let regs: Vec<String> = e
                .registers(then)
                .iter()
                .map(|(r, _)| format!("gr{r}"))
                .collect();
            format!(" | {label} same: {bytes} bytes, {}", regs.join(" "))
        } else {
            format!(" | {label} differs (plan/mvs):{differ}")
        }
    }

    /// The compare mode at FIX PAGE, `a1` and `a2` its operands' logical
    /// addresses; [`Cpu::fix_page`] calls it when [`enabled`], before the
    /// simplified path changes GR14 and GR15.
    pub(crate) fn check_fix_page(&mut self, mem: &MainStorage, a1: u32, a2: u32) {
        let at = self.psw.address.wrapping_sub(6) & ADDR_MASK;
        let next = self.psw.address & ADDR_MASK;
        let w = |cpu: &Self, a: u32| cpu.quiet_word(mem, a);
        let mapl = w(self, a2).map(|m| m & ADDR_MASK);
        let pftp = mapl.and_then(|m| w(self, m + MPLPFTP));
        let mut head = format!(
            "E502 cpu {:X} at {at:06X} form {} gr0 {:08X} gr1 {:08X} gr2 {:08X} mapl {}",
            self.cpu_address,
            self.form(pftp),
            self.gpr[0],
            self.gpr[1],
            self.gpr[2],
            opt_hex(mapl, 6)
        );
        let mut areas = Vec::new();
        if let Some(m) = mapl {
            let fields = self.quiet_bytes(mem, m + MPLLCSA, 0x24);
            let _ = write!(
                head,
                " mapl+20 {}",
                fields.as_deref().map_or("-".into(), hex)
            );
            if let Some(pftp) = pftp {
                // The PFTE of the frame at GR0, by the page-fault assist's
                // figure (pp. 9-12): 16 bytes per frame from the origin.
                // The line has all of them as they are at the instruction,
                // the marks that p. 6 tests among them.
                let pfte = (pftp & ADDR_MASK).wrapping_add((self.gpr[0] & ADDR_MASK) >> 12 << 4);
                let bytes = self.quiet_bytes(mem, pfte & ADDR_MASK, 16);
                let _ = write!(head, " pfte {}", bytes.as_deref().map_or("-".into(), hex));
                areas.push(Area::new("PFTE", pfte & ADDR_MASK, 16));
            }
            if let Some(c) = w(self, m + MPLCNTRS) {
                // The counters' first 16 bytes as they are at the
                // instruction: the system's count of fixed frames, compared
                // with MPLMAXFX, among them.
                let bytes = self.quiet_bytes(mem, c & ADDR_MASK, 16);
                let _ = write!(head, " cntrs {}", bytes.as_deref().map_or("-".into(), hex));
                areas.push(Area::new("CNTRS", c & ADDR_MASK, 0x40));
            }
        }
        let psaaold = w(self, PSAAOLD);
        let _ = write!(head, " psaaold {}", opt_hex(psaaold, 8));
        if let Some(a) = psaaold {
            areas.push(Area::new("ASCB", a & ADDR_MASK, 0xE0));
        }
        let plan = self
            .fix_plan(
                mem,
                Reads::Quiet,
                mapl,
                a1,
                Some(&mut head),
                Some(&mut areas),
            )
            .unwrap_or(Plan::GivesUp(Why::Inaccessible(
                "an access exception in a quiet read",
            )));
        let _ = write!(head, " plan {plan}");
        let as_if = match plan {
            Plan::Assists(effects) => Some(effects),
            Plan::GivesUp(_) => None,
        };
        let places = vec![("next", next), ("op1", a1 & ADDR_MASK)];
        self.watch(mem, head, places, None, areas, as_if);
    }

    /// FIX PAGE's plan for its complete form ([`Cpu::fix_page_complete`]):
    /// [`Cpu::fix_plan`] reading its fields as operands, with reference
    /// bits and access exceptions, `mapl` the MAPL's address from the
    /// second operand.
    pub(crate) fn fix_page_plan(&self, mem: &MainStorage, mapl: u32, a1: u32) -> Exec<Plan> {
        self.fix_plan(mem, Reads::Operands, Some(mapl), a1, None, None)
    }

    /// What the complete form of FIX PAGE would do (pp. 6-8; D186), for
    /// one page, `a1` the first operand's address; the PSW's instruction
    /// address is the next instruction's. It branches to MPLPFAL (gives up) where p. 6 says
    /// so and where a fact is not settled; else it leaves the fix count of
    /// a nucleus, LSQA/SQA or V=R page as it is, or increases it and, if
    /// it became one, the counts of fixed frames; then it branches to the
    /// first operand for the group's next page, or, after its last, to
    /// MPLPFCM when the system's count reached MPLMAXFX, else to the next
    /// instruction with GR15 zero. It reads its fields as `how` says
    /// ([`Reads`]): quietly for the compare mode, as operands for the
    /// complete form, so that what the compare runs check is what the
    /// complete form does. The compare mode's `head` gets the ASN and its
    /// ASCB in the dual-address-space form, and the case; its `areas` the
    /// RSM header. The complete form passes neither.
    fn fix_plan(
        &self,
        mem: &MainStorage,
        how: Reads,
        mapl: Option<u32>,
        a1: u32,
        mut head: Option<&mut String>,
        areas: Option<&mut Vec<Area>>,
    ) -> Exec<Plan> {
        let w = |a: u32| self.plan_word(mem, how, a);
        let mut note = |text: std::fmt::Arguments<'_>| {
            if let Some(h) = head.as_deref_mut() {
                let _ = h.write_fmt(text);
            }
        };
        let next = self.psw.address & ADDR_MASK;
        let Some(mapl) = mapl else {
            return Ok(Plan::GivesUp(Why::Inaccessible(
                "the MAPL is not accessible",
            )));
        };
        let Some(pftp) = w(mapl + MPLPFTP)? else {
            return Ok(Plan::GivesUp(Why::Inaccessible(
                "the MAPL's fields are not accessible",
            )));
        };
        // The ASCB (p. 8): PSAAOLD's, or with the dual-address-space form
        // the one of the ASN in CR3 (PSW bits 12 and 16 both one) or CR4,
        // the ASN indexing the ASVT. MVS/SP's MPLASVTP is its ASVT + X'20C'
        // (CVTASVT + X'20C'), so ASN n's ASCB is the word at MPLASVTP + 4n,
        // as the page-fault assist has it from CVTASVT (pp. 9-12). An entry
        // with bit 0 one is free, no ASCB.
        let ascb = if self.installed("mvs-assists-3033x") && pftp & DAS_FORM != 0 {
            let asn = if self.psw.ec && self.psw.space_control {
                self.cr[3] & 0xFFFF
            } else {
                self.cr[4] & 0xFFFF
            };
            let entry = match w(mapl + MPLASVTP)? {
                Some(a) => w((a & ADDR_MASK).wrapping_add(4 * asn))?,
                None => None,
            };
            match entry {
                Some(a) => note(format_args!(" asn {asn:04X} ascb {a:08X}")),
                None => note(format_args!(" asn {asn:04X} ascb -")),
            }
            match entry {
                Some(e) if e & DAS_FORM != 0 => {
                    return Ok(Plan::GivesUp(Why::FreeAsvt(asn)));
                }
                e => e,
            }
        } else {
            w(PSAAOLD)?
        };
        let Some(ascb) = ascb else {
            return Ok(Plan::GivesUp(Why::Inaccessible(
                "the ASCB is not accessible",
            )));
        };
        let half = |a: u32| -> Exec<Option<u16>> {
            Ok(self
                .plan_read(mem, how, a & ADDR_MASK)?
                .map(u16::from_be_bytes))
        };
        let (Some(lcsa), Some(lpriv), Some(maxfx), Some(cntrs), Some(pfcm)) = (
            half(mapl + MPLLCSA)?,
            half(mapl + MPLLPRIV)?,
            half(mapl + MPLMAXFX)?,
            w(mapl + MPLCNTRS)?,
            w(mapl + MPLPFCM)?,
        ) else {
            return Ok(Plan::GivesUp(Why::Inaccessible(
                "the MAPL's fields are not accessible",
            )));
        };
        let cntrs = cntrs & ADDR_MASK;
        let (Some(fixed), Some(common_frames)) =
            (half(cntrs + CNTRS_FIXED)?, half(cntrs + CNTRS_COMMON)?)
        else {
            return Ok(Plan::GivesUp(Why::Inaccessible(
                "the counters are not accessible",
            )));
        };
        let at = (pftp & ADDR_MASK).wrapping_add((self.gpr[0] & ADDR_MASK) >> 12 << 4) & ADDR_MASK;
        let Some(pfte) = self.plan_read::<16>(mem, how, at)? else {
            return Ok(Plan::GivesUp(Why::Inaccessible(
                "the PFTE is not accessible",
            )));
        };
        // The page at GR1 as 16 times its page number, the unit of MPLLCSA
        // and MPLLPRIV (p. 6): below MPLLPRIV a nucleus page, from MPLLCSA
        // on a common one.
        let page = (self.gpr[1] & 0x00FF_F000) >> 8;
        let common = page >= u32::from(lcsa);
        let fix = u16::from_be_bytes([pfte[8], pfte[9]]);
        let mut e = Effects::default();
        // The counts of fixed frames, each with whether the plan raises it:
        // the system's, the common pages', and for a private frame the
        // address space's in its RSM header.
        let mut counts = [
            ("CNTRS+6", cntrs + CNTRS_FIXED, fixed, false),
            ("CNTRS+A", cntrs + CNTRS_COMMON, common_frames, false),
            ("RSM+E", 0, 0, false),
        ];
        let mut n_counts = 2;
        if page < u32::from(lpriv) {
            note(format_args!(" case nucleus"));
            e.check("PFTE", at, &pfte);
        } else if pfte[PFTE_FLAGS] & PFTE_NOT_COUNTED != 0 {
            note(format_args!(" case sqa-lsqa-vr"));
            e.check("PFTE", at, &pfte);
        } else {
            let Some(rsm) = w((ascb & ADDR_MASK) + ASCB_RSM)? else {
                return Ok(Plan::GivesUp(Why::Inaccessible(
                    "the ASCB is not accessible",
                )));
            };
            let preferred = pfte[PFTE_FLAGS2] & PFTE_PREFERRED != 0;
            if fix == 0 && !preferred && common {
                return Ok(Plan::GivesUp(Why::FixToPfal("a common page")));
            }
            if fix == 0 && !preferred && rsm & RSM_SECOND_LEVEL != 0 {
                return Ok(Plan::GivesUp(Why::FixToPfal(
                    "a private page of a second-level preferred user",
                )));
            }
            if fix == 0xFFFF {
                return Ok(Plan::GivesUp(Why::FixCountFull("the fix count")));
            }
            e.store("PFTE+8", at + PFTE_FIX, &(fix + 1).to_be_bytes());
            e.check("PFTE", at, &pfte[..8]);
            e.check("PFTE+A", at + 0x0A, &pfte[0x0A..]);
            if fix == 0 {
                // The first fix of the frame: the system's count, and the
                // count of the frame's kind, as its queue index has it.
                let private = pfte[PFTE_QUEUE] >= PFTE_PRIVATE_QUEUE;
                let kind = if private { "private" } else { "common" };
                note(format_args!(" case first-fix {kind}"));
                counts[0].3 = true;
                if private {
                    let header = rsm & ADDR_MASK;
                    if let Some(areas) = areas {
                        areas.push(Area::new("RSM", header, 0x10));
                    }
                    let Some(n) = half(header + RSM_FIXED)? else {
                        return Ok(Plan::GivesUp(Why::Inaccessible(
                            "the RSM header is not accessible",
                        )));
                    };
                    counts[2] = ("RSM+E", header + RSM_FIXED, n, true);
                    n_counts = 3;
                } else {
                    counts[1].3 = true;
                }
            } else {
                note(format_args!(" case fix"));
            }
        }
        for (name, at, n, raise) in &mut counts[..n_counts] {
            if !*raise {
                e.check(name, *at, &n.to_be_bytes());
                continue;
            }
            if *n == 0xFFFF {
                return Ok(Plan::GivesUp(Why::FixCountFull(match *name {
                    "CNTRS+6" => "the system's count of fixed frames",
                    "CNTRS+A" => "the count of frames of fixed common pages",
                    _ => "the address space's count of fixed pages",
                })));
            }
            *n += 1;
            e.store(name, *at, &n.to_be_bytes());
        }
        let fixed_now = counts[0].2;
        // The loop (p. 6): the group's next page, else the threshold.
        if self.gpr[1] & 0x00FF_F000 < self.gpr[2] & 0x00FF_F000 {
            e.unseen.push((Load::Gr(1), self.gpr[1].wrapping_add(4096)));
            e.unseen.push((Load::Psw, a1 & ADDR_MASK));
        } else if fixed_now >= maxfx {
            e.unseen.push((Load::Gr(14), next));
            e.unseen.push((Load::Gr(15), pfcm));
            e.unseen.push((Load::Psw, pfcm & ADDR_MASK));
        } else {
            e.gprs.push((15, 0));
            e.unseen.push((Load::Psw, next));
        }
        Ok(Plan::Assists(e))
    }

    /// Starts the CPU's watch: ends one it had (at its next E502 or E503),
    /// reads the areas, and makes the CPU step while it watches. `routine`
    /// is SVC ASSIST's: the SVC routine's entry point, if it could be read.
    fn watch(
        &mut self,
        mem: &MainStorage,
        head: String,
        places: Vec<(&'static str, u32)>,
        routine: Option<u32>,
        areas: Vec<Area>,
        as_if: Option<Effects>,
    ) {
        let svc = head.starts_with("E503");
        let at = self.psw.address.wrapping_sub(6) & ADDR_MASK;
        self.end_watch(mem, "the next E502 or E503", at);
        let areas = areas
            .into_iter()
            .map(|a| (a, self.quiet_bytes(mem, a.start(), a.len)))
            .collect();
        let watch = Watch {
            head,
            places,
            svc,
            routine,
            first: None,
            as_if,
            areas,
            steps: 0,
        };
        WATCHES
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(self.cpu_address, watch);
        self.assist_watching = true;
    }

    /// Before an instruction while the CPU watches ([`Cpu::step`]): if MVS's
    /// path has met one of the places or marks, or the limit is reached,
    /// the watch ends with its line; at the type routine of types 2-4 it
    /// goes on to the SVC routine's entry point.
    pub(crate) fn watch_step(&mut self, mem: &MainStorage) {
        let at = self.psw.address & ADDR_MASK;
        let met = {
            let mut watches = WATCHES.lock().unwrap_or_else(|e| e.into_inner());
            let Some(w) = watches.get_mut(&self.cpu_address) else {
                self.assist_watching = false;
                return;
            };
            let met = w
                .places
                .iter()
                .find(|p| p.1 == at)
                .map(|p| p.0.to_string())
                .or_else(|| {
                    (w.svc && w.first.is_none())
                        .then(|| self.mvs_mark(mem, at))
                        .flatten()
                });
            if let (Some(place), Some(routine), None) = (&met, w.routine, &w.first)
                && TYPE_2_PLACES.contains(&place.as_str())
            {
                let mut part = self.line_part(mem, w, place, at);
                if let Some(e) = &w.as_if {
                    part.push_str(&self.as_if_part(mem, e, false, "as-if"));
                }
                for (area, before) in &mut w.areas {
                    *before = self.quiet_bytes(mem, area.start(), area.len);
                }
                w.first = Some(part);
                w.places = vec![(ROUTINE, routine)];
                // The mark's instruction itself.
                w.steps += 1;
                return;
            }
            if met.is_none() {
                w.steps += 1;
                if w.steps <= LIMIT {
                    return;
                }
            }
            met
        };
        match met {
            Some(place) => self.end_watch(mem, &place, at),
            None => self.end_watch(mem, "no place within the limit", at),
        }
    }

    /// The name of MVS's mark of a type routine if the instruction at `at`
    /// is one: MONITOR CALL class 7 with a code of [`MVS_MARKS`] (its
    /// effective address, GA22-7000-10, p. 7-30).
    fn mvs_mark(&self, mem: &MainStorage, at: u32) -> Option<String> {
        let i = self.quiet_bytes(mem, at, 4)?;
        if i[0] != MONITOR_CALL || i[1] & 0x0F != MARK_CLASS {
            return None;
        }
        let b = usize::from(i[2] >> 4);
        let d = (u32::from(i[2] & 0x0F) << 8) | u32::from(i[3]);
        let code = d.wrapping_add(if b == 0 { 0 } else { self.gpr[b] }) & ADDR_MASK;
        MVS_MARKS.contains(&code).then(|| format!("MC7 {code:03X}"))
    }

    /// Ends the CPU's watch, if it has one, with its line: where MVS's path
    /// went (`place`, at the instruction address `at`), the instructions
    /// since, the registers, and the bytes of the areas that changed.
    fn end_watch(&mut self, mem: &MainStorage, place: &str, at: u32) {
        self.assist_watching = false;
        let Some(w) = WATCHES
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&self.cpu_address)
        else {
            return;
        };
        let mut line = w.head.clone();
        if let Some(first) = &w.first {
            line.push_str(first);
        }
        line.push_str(&self.line_part(mem, &w, place, at));
        let at_type_routine = place.starts_with("MPLESVC") || place.starts_with("MC7 ");
        if let (Some(e), None, true) = (&w.as_if, &w.first, at_type_routine) {
            line.push_str(&self.as_if_part(mem, e, false, "as-if"));
        }
        // FIX PAGE's plan is compared where MVS's path comes back to the
        // place the plan would branch to: the next instruction or the
        // first operand. Elsewhere the line says where the plan would
        // have gone.
        if let (Some(e), false, "next" | "op1") = (&w.as_if, w.svc, place) {
            match e.address() {
                Some(to) if to == at => line.push_str(&self.as_if_part(mem, e, false, "as-if")),
                to => {
                    let _ = write!(line, " | as-if not compared: plan to {}", opt_hex(to, 6));
                }
            }
        }
        let then = w.as_if.as_ref().filter(|e| e.then.is_some());
        if let (Some(e), Some(_), ROUTINE) = (then, &w.first, place) {
            line.push_str(&self.as_if_part(mem, e, true, "as-if at entry"));
        }
        if w.svc && place == ROUTINE {
            let start = self.gpr[5].wrapping_sub(SVRB_BEFORE) & ADDR_MASK;
            let bytes = self.quiet_bytes(mem, start, SVRB_LEN);
            let _ = write!(
                line,
                " | gr5-{SVRB_BEFORE:X} {}",
                bytes.as_deref().map_or("-".into(), hex)
            );
        }
        line.push('\n');
        if let Some(out) = OUT.as_ref() {
            let _ = out
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .write_all(line.as_bytes());
        }
    }

    /// A part of a watch's line: where MVS's path went (`place`, at `at`),
    /// the instructions since the E502 or E503, the registers, and the
    /// bytes of the areas that changed since they were read. After the
    /// type routine of types 2-4 the part begins with "then".
    fn line_part(&self, mem: &MainStorage, w: &Watch, place: &str, at: u32) -> String {
        let mut part = String::new();
        let lead = if w.first.is_some() { "then" } else { "mvs" };
        let _ = write!(part, " | {lead} {place} at {at:06X} after {} | gr", w.steps);
        for r in self.gpr.iter() {
            let _ = write!(part, " {r:08X}");
        }
        let _ = write!(part, " | changed");
        for (area, before) in &w.areas {
            let after = self.quiet_bytes(mem, area.start(), area.len);
            match (before, after) {
                (Some(b), Some(a)) => {
                    for (off, len) in differences(b, &a) {
                        let _ = write!(
                            part,
                            " {}{} {}>{}",
                            area.name,
                            signed_offset(off as u32, area.before),
                            hex(&b[off..off + len]),
                            hex(&a[off..off + len])
                        );
                    }
                }
                _ => {
                    let _ = write!(part, " {} -", area.name);
                }
            }
        }
        part
    }
}

/// The runs of bytes that differ between `a` and `b`: (offset, length).
fn differences(a: &[u8], b: &[u8]) -> Vec<(usize, usize)> {
    let mut out: Vec<(usize, usize)> = Vec::new();
    for i in (0..a.len().min(b.len())).filter(|&i| a[i] != b[i]) {
        match out.last_mut() {
            Some((off, len)) if *off + *len == i => *len += 1,
            _ => out.push((i, 1)),
        }
    }
    out
}

/// An offset from the start of an area that has `before` bytes before its
/// named field, as from that field: "+10", "-3".
fn signed_offset(off: u32, before: i32) -> String {
    let from = i64::from(off) - i64::from(before);
    if from < 0 {
        format!("-{:X}", -from)
    } else {
        format!("+{from:X}")
    }
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02X}")).collect()
}

fn opt_hex(v: Option<u32>, digits: usize) -> String {
    v.map_or("-".into(), |v| format!("{v:0digits$X}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::cpu::{ProgramException, Stop};

    /// The size of the tests' storage: room for a second CPU's PSA at
    /// X'10000'.
    const SIZE: usize = 128 * 1024;

    #[test]
    fn differences_are_runs() {
        assert_eq!(differences(b"abcdef", b"abXYeZ"), [(2, 2), (5, 1)]);
        assert_eq!(differences(b"same", b"same"), []);
    }

    #[test]
    fn offsets_name_the_prefix_negative() {
        assert_eq!(signed_offset(0x2D, 0x30), "-3");
        assert_eq!(signed_offset(0x30, 0x30), "+0");
        assert_eq!(signed_offset(0x40, 0x30), "+10");
        assert_eq!(signed_offset(0x32, 0), "+32");
        // The PSA from X'200', named from 0.
        assert_eq!(signed_offset(0x28, -0x200), "+228");
    }

    /// Storage for SVC ASSIST's plan: the MAPL at X'3000' with the type
    /// routines' entry and exit addresses, the SVC table at X'4000', SVC 13
    /// from an enabled EC-mode program, its entry of type `kind` needing
    /// `locks`, the ASCB at X'8000' and the TCB at X'8100' in the words the
    /// operands X'224' and X'21C' address, the current RB at X'8400', the
    /// CVT at X'6000', and the ASCB's SVRB pool with two elements.
    fn svc_storage(kind: u8, locks: u16) -> MainStorage {
        let mem = MainStorage::new(SIZE as u64);
        let put = |at: u32, b: &[u8]| mem.write(u64::from(at), b).unwrap();
        put(PSAMPL, &0x3000_u32.to_be_bytes());
        put(0x3000 + MPLSVCTA, &0x4000_u32.to_be_bytes());
        // MPLESVC1's high byte is not part of the instruction address.
        for (field, at) in [
            (MPLESVC1, 0x8000_5100_u32),
            (MPLRSVC1, 0x5104),
            (MPLESVC2, 0x5200),
            (MPLRSVC2, 0x5204),
            (MPLESVC6, 0x5600),
            (MPLRSVC6, 0x5604),
        ] {
            put(0x3000 + field, &at.to_be_bytes());
        }
        put(CVT_POINTER, &0x6000_u32.to_be_bytes());
        put(0x8100 + TCBRBP, &0x8400_u32.to_be_bytes());
        put(SVC_OLD_PSW, &[0x03, 0x08, 0, 0, 0, 0, 0x10, 0x02]);
        put(SVC_ILC, &[0x02, 0x00, 0x0D]);
        put(PSAAOLD, &0x8000_u32.to_be_bytes());
        put(0x21C, &0x8100_u32.to_be_bytes());
        // The SVRB pool: X'9000', then X'9200'; the SVRB X'28' into each.
        put(0x3000 + MPLSVRBP, &0x28_u32.to_be_bytes());
        put(0x8000 + SVRB_POOL, &[0, 0, 0x90, 0, 0, 0, 0, 0x07]);
        put(0x9000 + POOL_NEXT, &0x9200_u32.to_be_bytes());
        let [hi, lo] = locks.to_be_bytes();
        put(0x4000 + 8 * 13, &[0, 0, 0x54, 0, kind, 0, hi, lo]);
        mem
    }

    fn svc_plan_of(mem: &MainStorage) -> String {
        Cpu::new()
            .svc_plan(mem, Reads::Quiet, PSAAOLD, 0x21C, Some(0x3000))
            .expect("quiet reads")
            .to_string()
    }

    const ASSISTS: &str = "assists (not compared: ";

    /// A case of the plan's conditions: the reason, the change to the
    /// storage of [`svc_storage`], and the entry's type byte and locks.
    type Case<'a> = (&'a str, &'a dyn Fn(&MainStorage), u8, u16);

    /// The conditions of p. 8 in MVS/SP's words (D188): all met, the plan
    /// assists, and names what it would load that MVS's path does not show
    /// (p. 9).
    #[test]
    fn svc_assist_assists_where_p8_is_met() {
        for (kind, locks, unseen) in [
            (
                0x01,
                0x8000,
                "gr3 00006000 gr6 00005400 gr8 00008400 gr9 80005100 gr12 00004068 \
                 gr14 00005104 psw 00005100",
            ),
            (
                0x81,
                0x8000,
                "gr8 00008400 gr9 00005200 gr11 00009000 gr12 00004068 gr14 00005204 \
                 psw 00005200",
            ),
            (
                0xC1,
                0,
                "gr8 00008400 gr9 00005200 gr11 00009000 gr12 00004068 gr14 00005204 \
                 psw 00005200",
            ),
            (
                0x21,
                0,
                "gr3 00006000 gr6 00005400 gr8 00008400 gr9 00005600 gr12 00004068 \
                 gr14 00005604 psw 00005600",
            ),
        ] {
            assert_eq!(
                svc_plan_of(&svc_storage(kind, locks)),
                format!("{ASSISTS}{unseen})"),
                "{kind:02X} {locks:04X}"
            );
        }
    }

    /// The conditions of p. 8 in MVS/SP's words: each one not met gives
    /// up with its reason, also for an entry whose SVCASF is one
    /// (D188).
    #[test]
    fn svc_assist_gives_up_where_p8_is_not_met() {
        let put = |mem: &MainStorage, at: u32, b: &[u8]| mem.write(u64::from(at), b).unwrap();
        let cases: [Case; 9] = [
            (
                "gives up: the CPU was not enabled before the SVC: masks 10 (p. 8)",
                &|m| put(m, SVC_OLD_PSW, &[0x02]),
                0x01,
                0x8000,
            ),
            (
                "gives up: not settled: enabled in the BC mode (p. 8)",
                &|m| put(m, SVC_OLD_PSW, &[0x03, 0x00, 0, 0x0D, 0x40, 0, 0x10, 0x02]),
                0x01,
                0x8000,
            ),
            (
                "gives up: no task is dispatched: PSA+49C 80000000 (p. 8)",
                &|m| put(m, PSASUPER, &[0x80, 0, 0, 0]),
                0x01,
                0x8000,
            ),
            (
                "gives up: locks are held: PSA+2F8 00000001 (p. 8)",
                &|m| put(m, PSAHLHI, &[0, 0, 0, 0x01]),
                0x01,
                0x8000,
            ),
            (
                "gives up: SVC screening is active (p. 8)",
                &|m| put(m, 0x8100 + TCB_SCREENING, &[SCREENING]),
                0x01,
                0x8000,
            ),
            (
                "gives up: type 1 needs locks beyond the local lock: C000 (p. 8)",
                &|_| {},
                0x01,
                0xC000,
            ),
            (
                "gives up: the local lock is held: 00000040 (p. 8)",
                &|m| put(m, 0x8000 + ASCBLOCK, &[0, 0, 0, 0x40]),
                0x01,
                0x8000,
            ),
            (
                "gives up: type 6 needs locks: 8000 (p. 8)",
                &|_| {},
                0x21,
                0x8000,
            ),
            (
                "gives up: the SVRB pool is empty (p. 8)",
                &|m| put(m, 0x8000 + SVRB_POOL, &[0, 0, 0, 0]),
                0xC1,
                0x8000,
            ),
        ];
        for (want, change, kind, locks) in cases {
            let mem = svc_storage(kind, locks);
            change(&mem);
            assert_eq!(svc_plan_of(&mem), want);
        }
        // The local lock held does not matter to types 2-4 and 6.
        for kind in [0xC1, 0x21] {
            let mem = svc_storage(kind, 0);
            put(&mem, 0x8000 + ASCBLOCK, &[0, 0, 0, 0x40]);
            assert!(svc_plan_of(&mem).starts_with(ASSISTS), "{kind:02X}");
        }
        // SVCASF zero: not assistable, whatever the type and the locks,
        // before the lock or the SVRB is looked at (D188).
        for (kind, locks) in [(0x00, 0x8000), (0x80, 0), (0xC0, 0), (0x20, 0), (0x08, 0)] {
            let mem = svc_storage(kind, locks);
            put(&mem, 0x8000 + SVRB_POOL, &[0, 0, 0, 0]);
            assert_eq!(
                svc_plan_of(&mem),
                format!(
                    "gives up: the function is not assistable: SVCASF zero, byte 4 \
                     {kind:02X} (p. 8)"
                ),
            );
        }
        // SVC X'65' as MVS/SP's table has it: type 1, the local and the CMS
        // lock, SVCASF zero; with SVCASF one it would still give up on the
        // locks.
        let svc_65 = |kind: u8| {
            let mem = svc_storage(0x01, 0x8000);
            put(&mem, SVC_ILC, &[0x02, 0x00, 0x65]);
            put(&mem, 0x4000 + 8 * 0x65, &[0, 0, 0x5A, 0, kind, 0, 0xC0, 0]);
            svc_plan_of(&mem)
        };
        assert_eq!(
            svc_65(0x00),
            "gives up: the function is not assistable: SVCASF zero, byte 4 00 (p. 8)"
        );
        assert_eq!(
            svc_65(0x01),
            "gives up: type 1 needs locks beyond the local lock: C000 (p. 8)"
        );
    }

    /// A type-1 SVC with every condition of p. 8 met: the plan says what
    /// the assist would leave (p. 9), and the comparison finds MVS's path
    /// leaving the same, or names what differs.
    #[test]
    fn svc_assist_plan_is_compared() {
        let mem = svc_storage(0x01, 0x8000);
        let put = |at: u32, b: &[u8]| mem.write(u64::from(at), b).unwrap();
        put(LOCK_ID, &[0x00, 0x40]);
        let mut cpu = Cpu::new();
        for r in 0..16 {
            cpu.gpr[r] = 0x0101_0101 * r as u32;
        }
        let Ok(Plan::Assists(effects)) =
            cpu.svc_plan(&mem, Reads::Quiet, PSAAOLD, 0x21C, Some(0x3000))
        else {
            panic!("no effects");
        };
        assert_eq!(
            *effects.unseen,
            [
                (Load::Gr(3), 0x6000),
                (Load::Gr(6), 0x5400),
                (Load::Gr(8), 0x8400),
                (Load::Gr(9), 0x8000_5100),
                (Load::Gr(12), 0x4068),
                (Load::Gr(14), 0x5104),
                (Load::Psw, 0x5100)
            ]
        );
        let stores = listed(&effects, &effects.stores);
        let names: Vec<&str> = stores.iter().map(|s| s.0).collect();
        assert_eq!(
            names,
            [
                "RB+10", "RB-3", "RB-2", "TCB+30", "ASCB+80", "PSA+2FB", "ASCB+67"
            ]
        );
        assert_eq!(stores[0].1, 0x8410);
        assert_eq!(stores[0].2, [0x03, 0x08, 0, 0, 0, 0, 0x10, 0x02]);
        assert_eq!(stores[1].2, [0x02]);
        assert_eq!(stores[2].2, [0x00, 0x0D]);
        assert_eq!(stores[3].2[4..8], [1, 1, 1, 1]);
        assert_eq!(stores[4], ("ASCB+80", 0x8080, &[0, 0, 0, 0x40][..]));
        assert_eq!(*effects.gprs, [(4, 0x8100), (5, 0x8400), (7, 0x8000)]);
        // MVS's path left nothing yet: every store differs.
        assert!(
            cpu.as_if_part(&mem, &effects, false, "as-if")
                .starts_with(" | as-if differs (plan/mvs): RB+10 ")
        );
        // It left what the assist would.
        for (_, at, bytes) in &stores {
            put(*at, bytes);
        }
        let mut mvs = cpu.clone();
        mvs.gpr[4] = 0x8100;
        mvs.gpr[5] = 0x8400;
        mvs.gpr[7] = 0x8000;
        assert_eq!(
            mvs.as_if_part(&mem, &effects, false, "as-if"),
            " | as-if same: 81 bytes, gr4 gr5 gr7"
        );
        // But for one byte of the lock and GR7.
        put(0x8083, &[0x41]);
        mvs.gpr[7] = cpu.gpr[7];
        assert_eq!(
            mvs.as_if_part(&mem, &effects, false, "as-if"),
            " | as-if differs (plan/mvs): ASCB+80 00000040/00000041 gr7 00008000/07070707"
        );
        assert_eq!(effects.then, None);
        // Types 2-4 load no RB into GR5 and take no local lock by the mark;
        // by the SVC routine's entry point the SVRB is theirs.
        let mem = svc_storage(0xC1, 0x8000);
        let put = |at: u32, b: &[u8]| mem.write(u64::from(at), b).unwrap();
        put(0x8100 + 0x94, &[0x81]);
        let Ok(Plan::Assists(effects)) =
            cpu.svc_plan(&mem, Reads::Quiet, PSAAOLD, 0x21C, Some(0x3000))
        else {
            panic!("no effects");
        };
        assert_eq!(
            *effects.unseen,
            [
                (Load::Gr(8), 0x8400),
                (Load::Gr(9), 0x5200),
                (Load::Gr(11), 0x9000),
                (Load::Gr(12), 0x4068),
                (Load::Gr(14), 0x5204),
                (Load::Psw, 0x5200)
            ]
        );
        assert_eq!(effects.stores.len(), 4);
        assert_eq!(*effects.gprs, [(4, 0x8100), (7, 0x8000)]);
        let then = effects.then.as_ref().expect("the SVRB's effects");
        let listed = listed(&effects, &then.stores);
        let stores: Vec<(&str, u32, &[u8])> = listed
            .iter()
            .map(|&(n, at, b)| (n, at, &b[..b.len().min(8)]))
            .collect();
        assert_eq!(
            stores,
            [
                ("ASCB+10", 0x8010, &[0, 0, 0x92, 0, 0, 0, 0, 0x08][..]),
                ("SVRB+1C", 0x9044, &[0, 0, 0x84, 0][..]),
                ("SVRB+20", 0x9048, &[0, 0, 0, 0, 1, 1, 1, 1][..]),
                ("TCB+0", 0x8100, &[0, 0, 0x90, 0x28][..]),
                ("TCB+94", 0x8194, &[0xA1][..]),
            ]
        );
        assert_eq!(listed[2].2.len(), 64);
        assert_eq!(
            *then.gprs,
            [
                (3, 0x6000),
                (4, 0x8100),
                (5, 0x9028),
                (6, 0x5400),
                (7, 0x8000)
            ]
        );
        // At the entry point MVS's path left the same, but for TCB+X'94'.
        for (_, at, bytes) in &listed {
            put(*at, bytes);
        }
        put(0x8194, &[0x81]);
        let mut mvs = cpu.clone();
        for (r, v) in [
            (3, 0x6000),
            (4, 0x8100),
            (5, 0x9028),
            (6, 0x5400),
            (7, 0x8000),
        ] {
            mvs.gpr[r] = v;
        }
        assert_eq!(
            mvs.as_if_part(&mem, &effects, true, "as-if at entry"),
            " | as-if at entry differs (plan/mvs): TCB+94 A1/81"
        );
        put(0x8194, &[0xA1]);
        assert_eq!(
            mvs.as_if_part(&mem, &effects, true, "as-if at entry"),
            " | as-if at entry same: 81 bytes, gr3 gr4 gr5 gr6 gr7"
        );
    }

    /// D187 Q1: each line names its form, by bit 0 of MPLSVCTA or MPLPFTP
    /// only with `mvs-assists-3033x` installed (p. 8).
    #[test]
    fn the_form_follows_bit_0_and_the_facility() {
        let mut cpu = Cpu::new();
        assert_eq!(cpu.form(Some(DAS_FORM)), "first");
        assert_eq!(cpu.form(None), "first");
        let das = crate::S370_FACILITIES
            .iter()
            .find(|f| f.id == "mvs-assists-3033x")
            .expect("in the catalogue");
        cpu.facilities.insert(das.index);
        assert_eq!(cpu.form(Some(DAS_FORM | 0x4000)), "das");
        assert_eq!(cpu.form(Some(0x4000)), "first");
        assert_eq!(cpu.form(None), "-");
    }

    /// The complete form's storage: [`svc_storage`], with the value of the
    /// local lock at X'206' (MVS/SP's: the CPU's address X'40').
    fn complete_storage(kind: u8, locks: u16) -> MainStorage {
        let mem = svc_storage(kind, locks);
        mem.write(u64::from(LOCK_ID), &[0x00, 0x40]).unwrap();
        mem
    }

    /// A CPU after an SVC ASSIST at X'1100': distinct registers, condition
    /// code 2.
    fn complete_cpu() -> Cpu {
        let mut cpu = Cpu::new();
        for r in 0..16 {
            cpu.gpr[r] = 0x0101_0101 * r as u32;
        }
        cpu.psw.address = 0x1106;
        cpu.psw.cc = 2;
        cpu
    }

    fn snapshot(mem: &MainStorage) -> Vec<u8> {
        let mut b = vec![0u8; SIZE];
        mem.read(0, &mut b).unwrap();
        b
    }

    fn word(mem: &MainStorage, at: u32) -> u32 {
        mem.read_u32(u64::from(at)).unwrap()
    }

    fn byte(mem: &MainStorage, at: u32) -> u8 {
        let mut b = [0u8];
        mem.read(u64::from(at), &mut b).unwrap();
        b[0]
    }

    /// The registers and the PSW's instruction address and condition code,
    /// to see that nothing changed.
    fn state(cpu: &Cpu) -> (Vec<u32>, u32, u8) {
        (
            (0..16).map(|r| cpu.gpr[r]).collect(),
            cpu.psw.address,
            cpu.psw.cc,
        )
    }

    fn plan(cpu: &Cpu, mem: &MainStorage) -> Plan {
        cpu.svc_plan(mem, Reads::Operands, PSAAOLD, 0x21C, Some(0x3000))
            .expect("no exception")
    }

    /// The complete form (D186, D188) does what its plan says, for each
    /// type: it stores what the plan would leave, loads the registers of
    /// p. 9, branches to GR9's address, and leaves the other registers and
    /// the condition code alone.
    #[test]
    fn svc_assist_complete_does_what_the_plan_says() {
        for (kind, locks, loaded) in [
            (0x01, 0x8000, &[3, 4, 5, 6, 7, 8, 9, 12, 14][..]),
            (0x81, 0x8000, &[3, 4, 5, 6, 7, 8, 9, 11, 12, 14][..]),
            (0xC1, 0, &[3, 4, 5, 6, 7, 8, 9, 11, 12, 14][..]),
            (0x21, 0, &[3, 4, 5, 6, 7, 8, 9, 12, 14][..]),
        ] {
            let mem = complete_storage(kind, locks);
            let mut cpu = complete_cpu();
            let (before, _, _) = state(&cpu);
            let Plan::Assists(plan) = plan(&cpu, &mem) else {
                panic!("{kind:02X}: no assist");
            };
            cpu.svc_assist_complete(&mem, PSAAOLD, 0x21C)
                .expect("no exception");
            for (at, want) in plan.writes() {
                let mut got = vec![0u8; want.len()];
                mem.read(u64::from(at), &mut got).unwrap();
                assert_eq!(got, want, "{kind:02X} at {at:06X}");
            }
            let loads = plan.loads();
            let numbers: Vec<usize> = (0..16).filter(|&r| loads[r].is_some()).collect();
            assert_eq!(numbers, loaded, "{kind:02X}");
            for (r, was) in before.iter().enumerate() {
                let want = loads[r].unwrap_or(*was);
                assert_eq!(cpu.gpr[r], want, "{kind:02X} gr{r}");
            }
            assert_eq!(Some(cpu.psw.address), plan.address(), "{kind:02X}");
            assert_eq!(cpu.psw.cc, 2, "{kind:02X}");
        }
        // What the interlocked updates left: the local lock, and the pool's
        // next element with the sequence number plus one.
        let mem = complete_storage(0x01, 0x8000);
        complete_cpu()
            .svc_assist_complete(&mem, PSAAOLD, 0x21C)
            .unwrap();
        assert_eq!(word(&mem, 0x8000 + ASCBLOCK), 0x40);
        assert_eq!(byte(&mem, 0x2FB), 0x01);
        let mem = complete_storage(0xC1, 0);
        complete_cpu()
            .svc_assist_complete(&mem, PSAAOLD, 0x21C)
            .unwrap();
        assert_eq!((word(&mem, 0x8010), word(&mem, 0x8014)), (0x9200, 8));
    }

    /// Where its plan gives up, the complete form completes with nothing
    /// else done (p. 8).
    #[test]
    fn svc_assist_complete_gives_up_and_changes_nothing() {
        let put = |mem: &MainStorage, at: u32, b: &[u8]| mem.write(u64::from(at), b).unwrap();
        let cases: [Case; 5] = [
            ("not assistable", &|_| {}, 0xC0, 0),
            (
                "the local lock is held",
                &|m| put(m, 0x8000 + ASCBLOCK, &[0, 0, 0, 0x41]),
                0x01,
                0x8000,
            ),
            (
                "the SVRB pool is empty",
                &|m| put(m, 0x8000 + SVRB_POOL, &[0; 4]),
                0xC1,
                0,
            ),
            ("not enabled", &|m| put(m, SVC_OLD_PSW, &[0x02]), 0x21, 0),
            (
                "SVC screening",
                &|m| put(m, 0x8100 + TCB_SCREENING, &[SCREENING]),
                0x01,
                0x8000,
            ),
        ];
        for (name, change, kind, locks) in cases {
            let mem = complete_storage(kind, locks);
            change(&mem);
            let mut cpu = complete_cpu();
            assert!(
                plan(&cpu, &mem).to_string().starts_with("gives up"),
                "{name}"
            );
            let (storage, before) = (snapshot(&mem), state(&cpu));
            cpu.svc_assist_complete(&mem, PSAAOLD, 0x21C).expect(name);
            assert!(snapshot(&mem) == storage, "{name}: storage changed");
            assert_eq!(state(&cpu), before, "{name}");
        }
    }

    /// An access exception ends the complete form before anything has
    /// changed: one in what the plan reads, and one in a location it
    /// stores into, found before the local lock is obtained.
    #[test]
    fn svc_assist_complete_access_exceptions_change_nothing() {
        let put = |mem: &MainStorage, at: u32, b: &[u8]| mem.write(u64::from(at), b).unwrap();
        let addressing =
            |r: Exec| matches!(r, Err(Stop::Exception(ProgramException::Addressing, _)));
        // The TCB outside storage.
        let mem = complete_storage(0x01, 0x8000);
        put(&mem, 0x21C, &0x00FF_0000_u32.to_be_bytes());
        let mut cpu = complete_cpu();
        let (storage, before) = (snapshot(&mem), state(&cpu));
        assert!(addressing(cpu.svc_assist_complete(&mem, PSAAOLD, 0x21C)));
        assert!(snapshot(&mem) == storage);
        assert_eq!(state(&cpu), before);
        // The current RB at the end of storage: RB+X'10' is outside it.
        let mem = complete_storage(0x01, 0x8000);
        put(&mem, 0x8100 + TCBRBP, &(SIZE as u32 - 8).to_be_bytes());
        let mut cpu = complete_cpu();
        let (storage, before) = (snapshot(&mem), state(&cpu));
        assert!(addressing(cpu.svc_assist_complete(&mem, PSAAOLD, 0x21C)));
        assert!(snapshot(&mem) == storage);
        assert_eq!(state(&cpu), before);
        assert_eq!(word(&mem, 0x8000 + ASCBLOCK), 0);
    }

    /// The dual-address-space form (p. 8): with `mvs-assists-3033x` and
    /// MPLSVCTA bit 0 one, the complete form acts only when the primary,
    /// the secondary and the last-dispatched space are the same.
    #[test]
    fn svc_assist_complete_in_the_dual_address_space_form() {
        let das = crate::S370_FACILITIES
            .iter()
            .find(|f| f.id == "mvs-assists-3033x")
            .expect("in the catalogue");
        for (sasn, acts) in [(5, true), (6, false)] {
            let mem = complete_storage(0x01, 0x8000);
            mem.write(0x3000 + u64::from(MPLSVCTA), &0x8000_4000_u32.to_be_bytes())
                .unwrap();
            mem.write(0x8000 + u64::from(ASCBASID), &[0x00, 0x05])
                .unwrap();
            let mut cpu = complete_cpu();
            cpu.facilities.insert(das.index);
            cpu.cr[4] = 5;
            cpu.cr[3] = sasn;
            cpu.svc_assist_complete(&mem, PSAAOLD, 0x21C).unwrap();
            assert_eq!(cpu.psw.address, if acts { 0x5100 } else { 0x1106 });
            assert_eq!(word(&mem, 0x8000 + ASCBLOCK), if acts { 0x40 } else { 0 });
        }
    }

    /// PER with SVC ASSIST executed (GA22-7079-1, p. 3; GA22-7000-10, pp.
    /// 4-19, 4-20): storage alteration for its stores and general-register
    /// alteration for the registers it loads, each where CR9 to CR11
    /// select them, and no successful-branching event for its branch to
    /// MPLESVCn; nothing where the plan gives up.
    #[test]
    fn svc_assist_and_per() {
        use crate::per::{BRANCH, REGISTER, STORE};
        use crate::{Psw, Step};
        let mvs_assists = crate::S370_FACILITIES
            .iter()
            .find(|f| f.id == "mvs-assists")
            .expect("in the catalogue");
        let all = BRANCH | STORE | REGISTER;
        let storage = (0, 0x00FF_FFFF);
        let elsewhere = (0xF000, 0xF0FF);
        // The events enabled, CR9's register masks, the storage area, the
        // entry's type byte and locks, the events recognized and where the
        // assist went.
        for (events, registers, area, kind, locks, want, to) in [
            (all, 0xFFFF, storage, 0x01, 0x8000, STORE | REGISTER, 0x5100),
            (all, 0xFFFF, storage, 0xC1, 0, STORE | REGISTER, 0x5200),
            // GR0-GR2 alone: none of them is loaded.
            (all, 0xE000, storage, 0x01, 0x8000, STORE, 0x5100),
            // An area that holds no location stored into.
            (all, 0xFFFF, elsewhere, 0x01, 0x8000, REGISTER, 0x5100),
            // Not assistable: the plan gives up.
            (all, 0xFFFF, storage, 0xC0, 0, 0, 0x1106),
        ] {
            let mem = complete_storage(kind, locks);
            // SVC ASSIST X'224'(0),X'21C'(0) at X'1100'; the program new PSW
            // at X'2000'.
            mem.write(0x1100, &[0xE5, 0x03, 0x02, 0x24, 0x02, 0x1C])
                .unwrap();
            mem.write(104, &[0x00, 0x08, 0, 0, 0, 0, 0x20, 0x00])
                .unwrap();
            let mut cpu = complete_cpu();
            cpu.facilities.insert(mvs_assists.index);
            cpu.psw = Psw::from_bytes([0x40, 0x08, 0, 0, 0, 0, 0x11, 0x00]);
            cpu.cr[9] = u32::from(events) << 28 | registers;
            (cpu.cr[10], cpu.cr[11]) = area;
            let step = cpu.step(&mem);
            if want == 0 {
                assert_eq!(step, Step::Executed, "{kind:02X}");
                assert_eq!(cpu.psw.address, to, "{kind:02X}");
                continue;
            }
            assert_eq!(
                step,
                Step::ProgramInterruption(ProgramException::Per),
                "{kind:02X} {registers:04X} {area:X?}"
            );
            let code = (mem.read_u16(150).unwrap() >> 12) as u8;
            assert_eq!(
                (code, mem.read_u32(152).unwrap()),
                (want, 0x1100),
                "{kind:02X} {registers:04X} {area:X?}"
            );
            // The program old PSW: the instruction completed, at MPLESVCn.
            let old = mem.read_u64(40).unwrap() as u32 & ADDR_MASK;
            assert_eq!(old, to, "{kind:02X}");
        }
    }

    /// Two CPUs in one address space (D187 Q2): A with the PSA at X'0',
    /// TCB X'8100', RB X'8400' and the lock value X'40'; B with its PSA at
    /// X'10000' (its prefix), TCB X'8200', RB X'8600' and X'41'; the same
    /// ASCB, local lock and SVRB pool.
    fn two_cpus(kind: u8, locks: u16) -> (MainStorage, Cpu, Cpu) {
        let mem = complete_storage(kind, locks);
        let mut psa = vec![0u8; 0x1000];
        mem.read(0, &mut psa).unwrap();
        mem.write(0x10000, &psa).unwrap();
        let put = |at: u32, b: &[u8]| mem.write(u64::from(at), b).unwrap();
        put(0x10000 + 0x21C, &0x8200_u32.to_be_bytes());
        put(0x10000 + LOCK_ID, &[0x00, 0x41]);
        put(0x8200 + TCBRBP, &0x8600_u32.to_be_bytes());
        let a = complete_cpu();
        let mut b = complete_cpu();
        b.prefix = 0x10000;
        for r in 0..16 {
            b.gpr[r] = 0x0202_0202 * r as u32;
        }
        (mem, a, b)
    }

    /// The local lock's COMPARE AND SWAP with a second CPU (D187 Q2).
    #[test]
    fn two_cpus_contend_for_the_local_lock() {
        // Interleaving 1: A is held between its fetch of ASCBLOCK (its
        // plan) and its COMPARE AND SWAP; B runs the whole assist through
        // that window and obtains the lock. A's attempt fails, and A does
        // nothing: the lock is B's, obtained once.
        let (mem, mut a, mut b) = two_cpus(0x01, 0x8000);
        let Plan::Assists(plan_a) = plan(&a, &mem) else {
            panic!("A: no assist");
        };
        b.svc_assist_complete(&mem, PSAAOLD, 0x21C).unwrap();
        assert_eq!(b.psw.address, 0x5100);
        let (storage, before) = (snapshot(&mem), state(&a));
        assert!(matches!(a.svc_assist_act(&mem, &plan_a), Ok(false)));
        assert!(snapshot(&mem) == storage);
        assert_eq!(state(&a), before);
        assert_eq!(word(&mem, 0x8000 + ASCBLOCK), 0x41);
        assert_eq!(byte(&mem, 0x102FB), 0x01, "B's PSA: the local lock held");
        assert_eq!(byte(&mem, 0x2FB), 0x00, "A's PSA");
        assert_eq!(byte(&mem, 0x8067), 0x02, "ASCB+X'67'");
        assert_eq!(word(&mem, 0x8410), 0, "A's RB: no status");
        // Interleaving 2: one after the other. A obtains the lock; B's plan
        // finds it held and gives up, and B does nothing.
        let (mem, mut a, mut b) = two_cpus(0x01, 0x8000);
        a.svc_assist_complete(&mem, PSAAOLD, 0x21C).unwrap();
        assert_eq!(a.psw.address, 0x5100);
        assert_eq!(
            plan(&b, &mem).to_string(),
            "gives up: the local lock is held: 00000040 (p. 8)"
        );
        let (storage, before) = (snapshot(&mem), state(&b));
        b.svc_assist_complete(&mem, PSAAOLD, 0x21C).unwrap();
        assert!(snapshot(&mem) == storage);
        assert_eq!(state(&b), before);
        assert_eq!(word(&mem, 0x8000 + ASCBLOCK), 0x40);
        assert_eq!(byte(&mem, 0x102FB), 0x00, "B's PSA");
    }

    /// The SVRB pool's COMPARE DOUBLE AND SWAP with a second CPU (D187
    /// Q2): the pool holds X'9000', then X'9200', sequence number 7.
    #[test]
    fn two_cpus_contend_for_an_svrb() {
        let pool = |mem: &MainStorage| (word(mem, 0x8010), word(mem, 0x8014));
        // Interleaving 1: A is held between its fetch of the pool (X'9000',
        // 7; its plan) and its COMPARE DOUBLE AND SWAP; B dequeues X'9000'
        // through that window. A's attempt fails, and A does nothing: one
        // dequeue, B's.
        let (mem, mut a, mut b) = two_cpus(0xC1, 0);
        let Plan::Assists(plan_a) = plan(&a, &mem) else {
            panic!("A: no assist");
        };
        b.svc_assist_complete(&mem, PSAAOLD, 0x21C).unwrap();
        assert_eq!(pool(&mem), (0x9200, 8));
        assert_eq!(word(&mem, 0x8200 + TCBRBP), 0x9028, "B's SVRB");
        assert_eq!(b.gpr[11], 0x9000);
        let (storage, before) = (snapshot(&mem), state(&a));
        assert!(matches!(a.svc_assist_act(&mem, &plan_a), Ok(false)));
        assert!(snapshot(&mem) == storage);
        assert_eq!(state(&a), before);
        assert_eq!(word(&mem, 0x8100 + TCBRBP), 0x8400, "A's RB still current");
        // Interleaving 2: the same window, and before A's COMPARE DOUBLE AND
        // SWAP B's SVRB is back in the pool (as MVS's software frees it:
        // X'9000' first again, its next X'9200', the sequence number 8). The
        // first element is the one A read, but the sequence number is not,
        // so A's attempt fails.
        let (mem, mut a, mut b) = two_cpus(0xC1, 0);
        let Plan::Assists(plan_a) = plan(&a, &mem) else {
            panic!("A: no assist");
        };
        b.svc_assist_complete(&mem, PSAAOLD, 0x21C).unwrap();
        mem.write(0x9004, &0x9200_u32.to_be_bytes()).unwrap();
        mem.write(0x8010, &0x9000_u32.to_be_bytes()).unwrap();
        assert_eq!(pool(&mem), (0x9000, 8));
        let (storage, before) = (snapshot(&mem), state(&a));
        assert!(matches!(a.svc_assist_act(&mem, &plan_a), Ok(false)));
        assert!(snapshot(&mem) == storage);
        assert_eq!(state(&a), before);
        // Interleaving 3: one after the other. A dequeues X'9000', B
        // X'9200', whose next is zero: the pool is empty, and each SVRB is
        // chained to its own CPU's RB.
        let (mem, mut a, mut b) = two_cpus(0xC1, 0);
        a.svc_assist_complete(&mem, PSAAOLD, 0x21C).unwrap();
        b.svc_assist_complete(&mem, PSAAOLD, 0x21C).unwrap();
        assert_eq!(pool(&mem), (0, 9));
        assert_eq!((a.gpr[11], b.gpr[11]), (0x9000, 0x9200));
        assert_eq!((a.gpr[5], b.gpr[5]), (0x9028, 0x9228));
        assert_eq!(word(&mem, 0x8100 + TCBRBP), 0x9028);
        assert_eq!(word(&mem, 0x8200 + TCBRBP), 0x9228);
        assert_eq!(word(&mem, 0x9028 + RBLINK), 0x8400);
        assert_eq!(word(&mem, 0x9228 + RBLINK), 0x8600);
        assert_eq!(
            plan(&a, &mem).to_string(),
            "gives up: the SVRB pool is empty (p. 8)"
        );
    }

    /// Storage for FIX PAGE's plan, in the first form: the MAPL at X'3000'
    /// with MPLLCSA X'8700' and MPLLPRIV X'1000' (MVS/SP's), the PFT at
    /// X'6000', MPLMAXFX X'0100', the counters at X'7000' (16 fixed
    /// frames, 5 of them for common pages), MPLPFAL X'5800' and MPLPFCM
    /// X'5900'; PSAAOLD's ASCB at X'8000' with its RSM header at X'8800'
    /// (3 fixed pages). Frame 9's PFTE is empty.
    fn fix_storage() -> MainStorage {
        let mem = MainStorage::new(SIZE as u64);
        let put = |at: u32, b: &[u8]| mem.write(u64::from(at), b).unwrap();
        put(PSAMPL, &0x3000_u32.to_be_bytes());
        put(0x3000 + MPLLCSA, &[0x87, 0x00, 0x10, 0x00]);
        put(0x3000 + MPLPFTP, &0x6000_u32.to_be_bytes());
        put(0x3000 + MPLMAXFX, &[0x01, 0x00]);
        put(0x3000 + MPLCNTRS, &0x7000_u32.to_be_bytes());
        put(0x3000 + 0x34, &0x5800_u32.to_be_bytes());
        put(0x3000 + MPLPFCM, &0x5900_u32.to_be_bytes());
        put(PSAAOLD, &0x8000_u32.to_be_bytes());
        put(0x8000 + ASCB_RSM, &0x8800_u32.to_be_bytes());
        put(0x8800 + RSM_FIXED, &[0x00, 0x03]);
        put(0x7000 + CNTRS_FIXED, &[0x00, 0x10]);
        put(0x7000 + CNTRS_COMMON, &[0x00, 0x05]);
        mem
    }

    /// Frame 9's PFTE: the fix count and the flag bytes +X'C' to +X'E'.
    fn pfte(mem: &MainStorage, fix: u16, flags: [u8; 3]) {
        mem.write(0x6098, &fix.to_be_bytes()).unwrap();
        mem.write(0x609C, &flags).unwrap();
    }

    /// A CPU at FIX PAGE X'200'(0),X'0A4'(0) at X'5400': GR0 in frame 9,
    /// GR1 and GR2 in the page at `page`.
    fn fix_cpu(page: u32) -> Cpu {
        let mut cpu = Cpu::new();
        cpu.gpr[0] = 0x9123;
        cpu.gpr[1] = page;
        cpu.gpr[2] = page | 0xFFF;
        cpu.psw.address = 0x5406;
        cpu
    }

    /// The plan, what it adds to the line, and the areas it adds.
    fn fix_plan_of(cpu: &Cpu, mem: &MainStorage) -> (Plan, String, Vec<&'static str>) {
        let (mut head, mut areas) = (String::new(), Vec::new());
        let plan = cpu
            .fix_plan(
                mem,
                Reads::Quiet,
                Some(0x3000),
                0x200,
                Some(&mut head),
                Some(&mut areas),
            )
            .expect("quiet reads");
        (plan, head, areas.iter().map(|a| a.name).collect())
    }

    /// Fields of a plan's effects: name, logical address and bytes.
    fn listed<'a>(e: &'a Effects, list: &[Field]) -> Vec<(&'static str, u32, &'a [u8])> {
        list.iter().map(|f| e.named(f)).collect()
    }

    /// The stores' and the checks' names, each with its bytes.
    fn named(e: &Effects, list: &[Field]) -> Vec<(&'static str, String)> {
        listed(e, list)
            .iter()
            .map(|&(n, _, b)| (n, hex(b)))
            .collect()
    }

    /// FIX PAGE's plan (p. 6, with MVS/SP's fields): each case of the
    /// frame and the page, with what it would store and leave as it is.
    #[test]
    fn fix_page_plan_cases() {
        const PRIVATE: u32 = 0x0012_3000;
        const COMMON: u32 = 0x0087_0000;
        const NUCLEUS: u32 = 0x0008_0000;
        let counts = |fixed: &str, common: &str| {
            vec![
                ("CNTRS+6", fixed.to_string()),
                ("CNTRS+A", common.to_string()),
            ]
        };
        // The page, the fix count, the flag bytes, whether the address
        // space is a second-level preferred user; the case, the stores and
        // the counts left as they are.
        type FixCase<'a> = (
            u32,
            u16,
            [u8; 3],
            bool,
            &'a str,
            Vec<(&'a str, String)>,
            Vec<(&'a str, String)>,
        );
        let cases: Vec<FixCase> = vec![
            // A nucleus page, an SQA/LSQA frame, a V=R frame: the count is
            // not looked at, whatever it is.
            (
                NUCLEUS,
                0,
                [0, 0, 0],
                false,
                " case nucleus",
                vec![],
                counts("0010", "0005"),
            ),
            (
                PRIVATE,
                0xFFFF,
                [0x20, 0, 0x80],
                false,
                " case sqa-lsqa-vr",
                vec![],
                counts("0010", "0005"),
            ),
            (
                COMMON,
                0,
                [0x02, 0, 0x08],
                true,
                " case sqa-lsqa-vr",
                vec![],
                counts("0010", "0005"),
            ),
            // Fixed already: the count only, common or private, preferred
            // or not.
            (
                COMMON,
                2,
                [0, 0, 0x08],
                false,
                " case fix",
                vec![("PFTE+8", "0003".into())],
                counts("0010", "0005"),
            ),
            (
                PRIVATE,
                1,
                [0, 0, 0x80],
                true,
                " case fix",
                vec![("PFTE+8", "0002".into())],
                counts("0010", "0005"),
            ),
            // The first fix of a frame in the preferred area holding a
            // common page: the system's count and the common frames'.
            (
                COMMON,
                0,
                [0, PFTE_PREFERRED, 0x08],
                false,
                " case first-fix common",
                vec![
                    ("PFTE+8", "0001".into()),
                    ("CNTRS+6", "0011".into()),
                    ("CNTRS+A", "0006".into()),
                ],
                vec![],
            ),
            // The first fix of a private page: the system's count and the
            // address space's, in its RSM header; a second-level preferred
            // user's only in a preferred frame.
            (
                PRIVATE,
                0,
                [0, 0, 0x80],
                false,
                " case first-fix private",
                vec![
                    ("PFTE+8", "0001".into()),
                    ("CNTRS+6", "0011".into()),
                    ("RSM+E", "0004".into()),
                ],
                vec![("CNTRS+A", "0005".into())],
            ),
            (
                PRIVATE,
                0,
                [0, PFTE_PREFERRED, 0x81],
                true,
                " case first-fix private",
                vec![
                    ("PFTE+8", "0001".into()),
                    ("CNTRS+6", "0011".into()),
                    ("RSM+E", "0004".into()),
                ],
                vec![("CNTRS+A", "0005".into())],
            ),
        ];
        for (page, fix, flags, second_level, case, stores, left) in cases {
            let mem = fix_storage();
            pfte(&mem, fix, flags);
            if second_level {
                mem.write(0x8000 + u64::from(ASCB_RSM), &[0x80]).unwrap();
            }
            let (plan, head, areas) = fix_plan_of(&fix_cpu(page), &mem);
            let what = format!("{page:06X} {fix:04X} {flags:02X?} {second_level}");
            assert_eq!(head, case, "{what}");
            assert_eq!(
                plan.to_string(),
                "assists (not compared: psw 00005406)",
                "{what}"
            );
            let Plan::Assists(e) = plan else {
                unreachable!()
            };
            assert_eq!(named(&e, &e.stores), stores, "{what}");
            // The PFTE is left as it is, but for a fix count raised.
            let mut want = vec![(
                "PFTE",
                format!("{}{fix:04X}0000{}00", "0".repeat(16), hex(&flags)),
            )];
            if !stores.is_empty() {
                want = vec![
                    ("PFTE", "0".repeat(16)),
                    ("PFTE+A", format!("0000{}00", hex(&flags))),
                ];
            }
            want.extend(left);
            assert_eq!(named(&e, &e.checks), want, "{what}");
            assert_eq!(*e.gprs, [(15, 0)], "{what}");
            let rsm = case.ends_with("private");
            assert_eq!(areas, if rsm { vec!["RSM"] } else { vec![] }, "{what}");
        }
    }

    /// Where p. 6 branches to MPLPFAL, and where a count would pass
    /// X'FFFF', the plan gives up.
    #[test]
    fn fix_page_plan_gives_up() {
        let common = "gives up: to MPLPFAL: the fix count zero, the frame not preferred, \
                      a common page (p. 6)";
        let second = "gives up: to MPLPFAL: the fix count zero, the frame not preferred, \
                      a private page of a second-level preferred user (p. 6)";
        let full = |count: &str| format!("gives up: not settled: {count} is X'FFFF' (p. 6)");
        // The page, the fix count, the flag bytes, the RSM flags, a count
        // to set to X'FFFF' (offset), and the reason.
        for (page, fix, flags, rsm, full_at, want) in [
            (0x0087_0000, 0, [0, 0, 0x08], 0, None, common.to_string()),
            (0x00FF_F000, 0, [0, 0, 0x80], 0x80, None, common.to_string()),
            (0x0012_3000, 0, [0, 0, 0x80], 0x80, None, second.to_string()),
            (
                0x0012_3000,
                0xFFFF,
                [0, 0, 0x80],
                0,
                None,
                full("the fix count"),
            ),
            (
                0x0012_3000,
                0,
                [0, 0, 0x80],
                0,
                Some(0x7000 + CNTRS_FIXED),
                full("the system's count of fixed frames"),
            ),
            (
                0x0087_0000,
                0,
                [0, PFTE_PREFERRED, 0x08],
                0,
                Some(0x7000 + CNTRS_COMMON),
                full("the count of frames of fixed common pages"),
            ),
            (
                0x0012_3000,
                0,
                [0, 0, 0x80],
                0,
                Some(0x8800 + RSM_FIXED),
                full("the address space's count of fixed pages"),
            ),
        ] {
            let mem = fix_storage();
            pfte(&mem, fix, flags);
            mem.write(0x8000 + u64::from(ASCB_RSM), &[rsm]).unwrap();
            if let Some(at) = full_at {
                mem.write(u64::from(at), &[0xFF, 0xFF]).unwrap();
            }
            let (plan, _, _) = fix_plan_of(&fix_cpu(page), &mem);
            assert_eq!(plan.to_string(), want, "{page:06X} {fix:04X} {flags:02X?}");
        }
        // A field outside storage.
        let mem = fix_storage();
        mem.write(0x3000 + u64::from(MPLCNTRS), &0x00FF_0000_u32.to_be_bytes())
            .unwrap();
        let (plan, _, _) = fix_plan_of(&fix_cpu(0x0012_3000), &mem);
        assert_eq!(
            plan.to_string(),
            "gives up: the counters are not accessible"
        );
    }

    /// After the page (p. 6): the group's next page at the first operand,
    /// else MPLPFCM once the system's count reached MPLMAXFX, else the
    /// next instruction with GR15 zero.
    #[test]
    fn fix_page_plan_loops_and_meets_the_threshold() {
        let unseen = |mem: &MainStorage, cpu: &Cpu| {
            let (Plan::Assists(e), _, _) = fix_plan_of(cpu, mem) else {
                panic!("no assist");
            };
            (e.unseen.to_vec(), e.gprs.to_vec())
        };
        // A group of two pages: the second next, at the first operand.
        let mem = fix_storage();
        pfte(&mem, 1, [0, 0, 0x80]);
        let mut cpu = fix_cpu(0x0012_3000);
        cpu.gpr[2] = 0x0012_4800;
        assert_eq!(
            unseen(&mem, &cpu),
            (vec![(Load::Gr(1), 0x0012_4000), (Load::Psw, 0x200)], vec![])
        );
        // The last page of a group, the threshold not reached.
        cpu.gpr[1] = 0x0012_4123;
        assert_eq!(
            unseen(&mem, &cpu),
            (vec![(Load::Psw, 0x5406)], vec![(15, 0)])
        );
        // The threshold reached by this first fix (X'11' of X'11'), and
        // reached before a fix that does not count (X'10' of X'10'):
        // MPLPFCM, its whole word in GR15.
        mem.write(0x3000 + u64::from(MPLPFCM), &0x8000_5900_u32.to_be_bytes())
            .unwrap();
        let pfcm = vec![
            (Load::Gr(14), 0x5406),
            (Load::Gr(15), 0x8000_5900),
            (Load::Psw, 0x5900),
        ];
        for (fix, maxfx) in [(0, 0x11), (1, 0x10)] {
            pfte(&mem, fix, [0, 0, 0x80]);
            mem.write(0x3000 + u64::from(MPLMAXFX), &[0, maxfx])
                .unwrap();
            assert_eq!(unseen(&mem, &fix_cpu(0x0012_3000)), (pfcm.clone(), vec![]));
        }
        // One below it.
        mem.write(0x3000 + u64::from(MPLMAXFX), &[0, 0x11]).unwrap();
        assert_eq!(
            unseen(&mem, &fix_cpu(0x0012_3000)),
            (vec![(Load::Psw, 0x5406)], vec![(15, 0)])
        );
    }

    /// FIX PAGE's plan compared with what MVS's routine left: the same,
    /// or what differs.
    #[test]
    fn fix_page_plan_is_compared() {
        let mem = fix_storage();
        pfte(&mem, 0, [0, 0, 0x80]);
        let mut cpu = fix_cpu(0x0012_3000);
        let (Plan::Assists(e), _, _) = fix_plan_of(&cpu, &mem) else {
            panic!("no assist");
        };
        cpu.gpr[15] = 0x5800;
        assert_eq!(
            cpu.as_if_part(&mem, &e, false, "as-if"),
            " | as-if differs (plan/mvs): PFTE+8 0001/0000 CNTRS+6 0011/0010 RSM+E 0004/0003 \
             gr15 00000000/00005800"
        );
        for (_, at, b) in listed(&e, &e.stores) {
            mem.write(u64::from(at), b).unwrap();
        }
        cpu.gpr[15] = 0;
        assert_eq!(
            cpu.as_if_part(&mem, &e, false, "as-if"),
            " | as-if same: 22 bytes, gr15"
        );
        // A mark MVS/SP's routine sets in the PFTE beside the count.
        mem.write(0x609C, &[0x10]).unwrap();
        assert_eq!(
            cpu.as_if_part(&mem, &e, false, "as-if"),
            " | as-if differs (plan/mvs): PFTE+A 000000008000/000010008000"
        );
    }

    /// A CPU after FIX PAGE X'200'(0),X'0A4'(0) at X'5400': [`fix_cpu`]
    /// with distinct registers from GR3 on and condition code 2.
    fn fix_complete_cpu(page: u32) -> Cpu {
        let mut cpu = fix_cpu(page);
        for r in 3..16 {
            cpu.gpr[r] = 0x0101_0101 * r as u32;
        }
        cpu.psw.cc = 2;
        cpu
    }

    /// FIX PAGE's complete form (D186) does what its plan says, in each
    /// case that assists: it stores the counts, loads the registers,
    /// branches, and leaves the other registers, the rest of storage and
    /// the condition code alone.
    #[test]
    fn fix_page_complete_does_what_the_plan_says() {
        // The page, GR2's page, the fix count, the flag bytes, MPLMAXFX;
        // where it branches and the registers it loads.
        for (page, last, fix, flags, maxfx, to, loaded) in [
            (
                0x0012_3000,
                0x0012_3000,
                0,
                [0, 0, 0x80],
                0x0100_u16,
                0x5406,
                &[15][..],
            ),
            (
                0x0087_0000,
                0x0087_0000,
                0,
                [0, PFTE_PREFERRED, 0x08],
                0x0100,
                0x5406,
                &[15][..],
            ),
            (
                0x0087_0000,
                0x0087_0000,
                3,
                [0, 0, 0x08],
                0x0100,
                0x5406,
                &[15][..],
            ),
            (
                0x0008_0000,
                0x0008_0000,
                0,
                [0, 0, 0],
                0x0100,
                0x5406,
                &[15][..],
            ),
            (
                0x0012_3000,
                0x0012_5000,
                0,
                [0, 0, 0x80],
                0x0100,
                0x200,
                &[1][..],
            ),
            (
                0x0012_3000,
                0x0012_3000,
                0,
                [0, 0, 0x80],
                0x0011,
                0x5900,
                &[14, 15][..],
            ),
        ] {
            let mem = fix_storage();
            pfte(&mem, fix, flags);
            mem.write(0x3000 + u64::from(MPLMAXFX), &maxfx.to_be_bytes())
                .unwrap();
            let mut cpu = fix_complete_cpu(page);
            cpu.gpr[2] = last;
            let what = format!("{page:06X} {fix} {flags:02X?}");
            let Plan::Assists(plan) = cpu.fix_page_plan(&mem, 0x3000, 0x200).unwrap() else {
                panic!("{what}: no assist");
            };
            let mut want = snapshot(&mem);
            for (at, bytes) in plan.writes() {
                let at = at as usize;
                want[at..at + bytes.len()].copy_from_slice(bytes);
            }
            let (before, _, _) = state(&cpu);
            cpu.fix_page_complete(&mem, 0x200, PSAMPL)
                .expect("no exception");
            assert!(snapshot(&mem) == want, "{what}: storage");
            let loads = plan.loads();
            let numbers: Vec<usize> = (0..16).filter(|&r| loads[r].is_some()).collect();
            assert_eq!(numbers, loaded, "{what}");
            for (r, was) in before.iter().enumerate() {
                let want = loads[r].unwrap_or(*was);
                assert_eq!(cpu.gpr[r], want, "{what} gr{r}");
            }
            assert_eq!(cpu.psw.address, to, "{what}");
            assert_eq!(cpu.psw.cc, 2, "{what}");
        }
        // The counts as the first fix of a private page leaves them, and the
        // PFT read as an operand: it has its reference bit.
        let mem = fix_storage();
        pfte(&mem, 0, [0, 0, 0x80]);
        fix_complete_cpu(0x0012_3000)
            .fix_page_complete(&mem, 0x200, PSAMPL)
            .unwrap();
        let half = |at: u32| mem.read_u16(u64::from(at)).unwrap();
        assert_eq!(
            (half(0x6098), half(0x7006), half(0x700A), half(0x880E)),
            (1, 0x11, 5, 4)
        );
        let key = mem.key(0x6000).unwrap();
        assert_ne!(key.to_byte() & ferrite_mem::StorageKey::REFERENCE, 0);
    }

    /// Where its plan gives up, FIX PAGE's complete form does what the
    /// simplified path does (p. 3): GR14 the next instruction, GR15 the
    /// word MPLPFAL, the branch; nothing else changes.
    #[test]
    fn fix_page_complete_gives_up_to_mplpfal() {
        for (page, fix, flags, rsm) in [
            (0x0087_0000, 0, [0, 0, 0x08], 0),
            (0x0012_3000, 0, [0, 0, 0x80], 0x80),
            (0x0012_3000, 0xFFFF, [0, 0, 0x80], 0),
        ] {
            let mem = fix_storage();
            pfte(&mem, fix, flags);
            mem.write(0x8000 + u64::from(ASCB_RSM), &[rsm]).unwrap();
            mem.write(0x3034, &0x8000_5800_u32.to_be_bytes()).unwrap();
            let mut cpu = fix_complete_cpu(page);
            let (storage, (mut regs, _, cc)) = (snapshot(&mem), state(&cpu));
            cpu.fix_page_complete(&mem, 0x200, PSAMPL).unwrap();
            assert!(snapshot(&mem) == storage, "{page:06X} {fix:04X}");
            regs[14] = 0x5406;
            regs[15] = 0x8000_5800;
            assert_eq!(state(&cpu), (regs, 0x5800, cc), "{page:06X} {fix:04X}");
        }
    }

    /// An access exception in what FIX PAGE's complete form reads ends it
    /// before anything has changed: the counters, and the RSM header,
    /// outside storage.
    #[test]
    fn fix_page_complete_access_exceptions_change_nothing() {
        let addressing =
            |r: Exec| matches!(r, Err(Stop::Exception(ProgramException::Addressing, _)));
        for (at, word) in [
            (0x3000 + MPLCNTRS, 0x00FF_0000_u32),
            (0x8000 + ASCB_RSM, SIZE as u32 - 8),
        ] {
            let mem = fix_storage();
            pfte(&mem, 0, [0, 0, 0x80]);
            mem.write(u64::from(at), &word.to_be_bytes()).unwrap();
            let mut cpu = fix_complete_cpu(0x0012_3000);
            let (storage, before) = (snapshot(&mem), state(&cpu));
            assert!(
                addressing(cpu.fix_page_complete(&mem, 0x200, PSAMPL)),
                "{at:X}"
            );
            assert!(snapshot(&mem) == storage, "{at:X}");
            assert_eq!(state(&cpu), before, "{at:X}");
        }
    }

    /// PER with FIX PAGE executed (GA22-7079-1, p. 3; GA22-7000-10, pp.
    /// 4-19, 4-20): storage alteration for the counts it stores and
    /// general-register alteration for the registers it loads, each where
    /// CR9 to CR11 select them, and no successful-branching event for its
    /// branch; where the plan gives up, GR14 and GR15 are loaded as on the
    /// simplified path.
    #[test]
    fn fix_page_and_per() {
        use crate::per::{BRANCH, REGISTER, STORE};
        use crate::{Psw, Step};
        let mvs_assists = crate::S370_FACILITIES
            .iter()
            .find(|f| f.id == "mvs-assists")
            .expect("in the catalogue");
        let all = BRANCH | STORE | REGISTER;
        let storage = (0, 0x00FF_FFFF);
        let elsewhere = (0xF000, 0xF0FF);
        // CR9's register masks, the storage area, the page, GR2's page,
        // the PFTE's flag bytes, the events recognized and where FIX PAGE
        // went.
        for (registers, area, page, last, flags, want, to) in [
            // The first fix of a private page: the counts, GR15.
            (
                0xFFFF,
                storage,
                0x0012_3000,
                0x0012_3000,
                [0, 0, 0x80],
                STORE | REGISTER,
                0x5406,
            ),
            // GR0 alone: not loaded.
            (
                0x8000,
                storage,
                0x0012_3000,
                0x0012_3000,
                [0, 0, 0x80],
                STORE,
                0x5406,
            ),
            // An area that holds no location stored into.
            (
                0xFFFF,
                elsewhere,
                0x0012_3000,
                0x0012_3000,
                [0, 0, 0x80],
                REGISTER,
                0x5406,
            ),
            // The group's next page: GR1 loaded, the branch to the first
            // operand.
            (
                0x4000,
                storage,
                0x0012_3000,
                0x0012_5000,
                [0, 0, 0x80],
                STORE | REGISTER,
                0x200,
            ),
            // A common page not fixed yet: the plan gives up, GR14 and GR15
            // loaded, nothing stored.
            (
                0xFFFF,
                storage,
                0x0087_0000,
                0x0087_0000,
                [0, 0, 0x08],
                REGISTER,
                0x5800,
            ),
            (
                0x8000,
                storage,
                0x0087_0000,
                0x0087_0000,
                [0, 0, 0x08],
                0,
                0x5800,
            ),
        ] {
            let mem = fix_storage();
            pfte(&mem, 0, flags);
            // FIX PAGE X'200'(0),X'0A4'(0) at X'5400'; the program new PSW
            // at X'2000'.
            mem.write(0x5400, &[0xE5, 0x02, 0x02, 0x00, 0x00, 0xA4])
                .unwrap();
            mem.write(104, &[0x00, 0x08, 0, 0, 0, 0, 0x20, 0x00])
                .unwrap();
            let mut cpu = fix_complete_cpu(page);
            cpu.gpr[2] = last;
            cpu.facilities.insert(mvs_assists.index);
            cpu.psw = Psw::from_bytes([0x40, 0x08, 0, 0, 0, 0, 0x54, 0x00]);
            cpu.cr[9] = u32::from(all) << 28 | registers;
            (cpu.cr[10], cpu.cr[11]) = area;
            let what = format!("{page:06X} {registers:04X} {area:X?}");
            let step = cpu.step(&mem);
            if want == 0 {
                assert_eq!(step, Step::Executed, "{what}");
                assert_eq!(cpu.psw.address, to, "{what}");
                continue;
            }
            assert_eq!(
                step,
                Step::ProgramInterruption(ProgramException::Per),
                "{what}"
            );
            let code = (mem.read_u16(150).unwrap() >> 12) as u8;
            assert_eq!((code, mem.read_u32(152).unwrap()), (want, 0x5400), "{what}");
            // The program old PSW: the instruction completed, where it went.
            let old = mem.read_u64(40).unwrap() as u32 & ADDR_MASK;
            assert_eq!(old, to, "{what}");
        }
    }

    /// Two CPUs in FIX PAGE in one address space (D187 Q2): A with the
    /// PSA at X'0', B with its PSA at X'10000' (its prefix), the same
    /// MAPL, PFT, counters and ASCB; frame 9 not fixed yet, frame 10 too.
    fn fix_two_cpus() -> (MainStorage, Cpu, Cpu) {
        let mem = fix_storage();
        pfte(&mem, 0, [0, 0, 0x80]);
        mem.write(0x60A0 + 0x0E, &[0x80]).unwrap();
        let mut psa = vec![0u8; 0x1000];
        mem.read(0, &mut psa).unwrap();
        mem.write(0x10000, &psa).unwrap();
        let a = fix_complete_cpu(0x0012_3000);
        let mut b = fix_complete_cpu(0x0012_3000);
        b.prefix = 0x10000;
        (mem, a, b)
    }

    /// The counts of [`fix_two_cpus`]: frame 9's and frame 10's fix
    /// counts, the system's count of fixed frames, the common frames' and
    /// the address space's.
    fn fix_counts(mem: &MainStorage) -> (u16, u16, u16, u16, u16) {
        let half = |at: u32| mem.read_u16(u64::from(at)).unwrap();
        (
            half(0x6098),
            half(0x60A8),
            half(0x7006),
            half(0x700A),
            half(0x880E),
        )
    }

    /// The counts with two CPUs (D187 Q2). GA22-7079-1 names no interlock
    /// for FIX PAGE (p. 6), and MVS/SP updates them with plain fetches
    /// and stores under its own lock, which its sites hold around FIX
    /// PAGE; so does the complete form, from what its plan read.
    #[test]
    fn two_cpus_fix_pages() {
        // One after the other, as MVS's lock serializes them: the same
        // frame, A's fix its first, B's raising its fix count only; then a
        // second frame's first fix.
        let (mem, mut a, mut b) = fix_two_cpus();
        a.fix_page_complete(&mem, 0x200, PSAMPL).unwrap();
        b.fix_page_complete(&mem, 0x200, PSAMPL).unwrap();
        assert_eq!(fix_counts(&mem), (2, 0, 0x11, 5, 4));
        b.gpr[0] = 0xA000;
        b.psw.address = 0x5406;
        b.fix_page_complete(&mem, 0x200, PSAMPL).unwrap();
        assert_eq!(fix_counts(&mem), (2, 1, 0x12, 5, 5));
        assert_eq!((a.psw.address, b.psw.address), (0x5406, 0x5406));
        // Without MVS's lock nothing interlocks the counts: B fixes another
        // frame between A's plan and A's stores, and A stores what its plan
        // computed over B's counts. The later store wins; the system and
        // the address space count one fixed frame where there are two.
        let (mem, mut a, mut b) = fix_two_cpus();
        let Plan::Assists(plan_a) = a.fix_page_plan(&mem, 0x3000, 0x200).unwrap() else {
            panic!("A: no assist");
        };
        b.gpr[0] = 0xA000;
        b.fix_page_complete(&mem, 0x200, PSAMPL).unwrap();
        assert_eq!(fix_counts(&mem), (0, 1, 0x11, 5, 4));
        assert!(a.svc_assist_act(&mem, &plan_a).unwrap());
        assert_eq!(fix_counts(&mem), (1, 1, 0x11, 5, 4));
    }
}
