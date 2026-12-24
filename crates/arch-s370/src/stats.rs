//! Counters of the interpreter's paths, for profiling a workload (cargo
//! feature `stats`): how long runs of instructions are and why they end,
//! how often the instruction and access caches miss, the instructions
//! executed by opcode, the program interruptions taken by code and state,
//! and what the complete forms of SVC ASSIST and FIX PAGE and the
//! shadow-table-bypass assist did. Without the feature, counting compiles
//! to nothing and the report is empty.

/// What is counted.
#[derive(Clone, Copy, Debug)]
#[allow(dead_code)]
pub(crate) enum Counter {
    /// Runs that executed an instruction, and their instructions.
    Runs,
    RunInstructions,
    /// Why runs ended: their limit or the next event; an interruption
    /// due after a decrement of the interval timer; an instruction that
    /// a run executes only as its last (counted by opcode as well); a
    /// fetch that failed or an odd address; an exception.
    EndLimit,
    EndInterruption,
    EndInstruction,
    EndFetch,
    EndException,
    /// Instructions fetched for runs outside their block of the
    /// instruction cache, kept, and kept again after their line was
    /// written.
    RunFetches,
    Fills,
    Revalidations,
    /// Operand accesses without the access cache, and changes of its
    /// context.
    AccessMisses,
    AccessContexts,
    /// Instructions not kept because a program goes on writing them.
    Changing,
    /// Branches taken, and those that went elsewhere than the time
    /// before, or than another branch with the same place among the
    /// targets remembered.
    Branches,
    Targets,
    /// The devices of a channel set looked at for an I/O interruption
    /// condition, where the summary of the last time did not answer.
    IoScans,
    /// A CPU's waits for another CPU whose thread the host held up
    /// (`lead.rs`), their microseconds, and those that reached the limit.
    LeadWaits,
    LeadMicros,
    LeadLimits,
    /// The holds of I/O interruptions after a START I/O (D97): begun;
    /// those that ran out in the supervisor state; those at whose end an
    /// I/O interruption was pending, which the hold kept back; and the
    /// most instructions one of these was kept back for.
    IoHolds,
    IoHoldsOut,
    IoHoldsKept,
    IoHoldLongest,
    /// SVC ASSIST's complete form: it assisted; its interlocked update
    /// failed because another CPU changed the local lock or the SVRB
    /// pool since its plan read them (p. 8); an access exception ended
    /// it; or its plan gave up, by the reason
    /// ([`crate::assist_check::Why::svc_counter`]). Without the compare
    /// mode, they add up to the instructions E503 executed.
    SvcAssisted,
    SvcChanged,
    SvcException,
    SvcInaccessible,
    SvcUnsettled,
    SvcSpaces,
    SvcSecondary,
    SvcDisabled,
    SvcNoTask,
    SvcLocks,
    SvcScreening,
    SvcNotAssistable,
    SvcType1Locks,
    SvcLocalLock,
    SvcType6Locks,
    SvcPoolEmpty,
    /// FIX PAGE's complete form: it assisted; an access exception ended
    /// it; or its plan gave up, by the reason
    /// ([`crate::assist_check::Why::fix_counter`]): the branch to MPLPFAL
    /// that p. 6 prescribes, a count at X'FFFF', the ASN's ASVT entry
    /// free, or a reason its plan does not give (it stays zero). Without
    /// the compare mode, they add up to the instructions E502 executed.
    FixAssisted,
    FixException,
    FixToPfal,
    FixCountFull,
    FixFreeAsvt,
    FixOther,
    /// The shadow-table-bypass assist's seven instructions (D123): done,
    /// passed on to CP, handed to the VM assist, or ended with an
    /// exception of the virtual machine's; LRAs it did whose result is
    /// the frame of the machine's page 0, which CP relocated (D123 Q4
    /// (a)); page-translation exceptions it reflected to the machine, and
    /// those it left to CP.
    StbaDone,
    StbaPassedOn,
    StbaToVma,
    StbaException,
    StbaLraPage0,
    PfrReflected,
    PfrPassedOn,
    /// Instructions that serialized the CPU in a run and stopped it, for
    /// it to enter its block anew, another CPU having set a storage key
    /// since the run entered it (D127; `general::fast::serialized`).
    SerializedStops,
}

#[cfg_attr(not(feature = "stats"), allow(dead_code))]
const NAMES: [&str; 53] = [
    "runs",
    "instructions in runs",
    "ended: limit or event",
    "ended: interruption",
    "ended: instruction",
    "ended: fetch",
    "ended: exception",
    "fetches outside the block",
    "instructions kept",
    "instructions kept again",
    "operand accesses missed",
    "access contexts changed",
    "instructions not kept",
    "branches taken",
    "branch targets learned",
    "devices looked at",
    "waits for a CPU held up",
    "microseconds waited",
    "waits at the limit",
    "I/O holds begun",
    "I/O holds run out",
    "I/O holds that kept one",
    "most instructions kept",
    "E503 assisted",
    "E503 lock or pool changed",
    "E503 access exception",
    "E503 gave up: inaccessible",
    "E503 gave up: not settled",
    "E503 gave up: spaces differ",
    "E503 gave up: secondary",
    "E503 gave up: not enabled",
    "E503 gave up: no task",
    "E503 gave up: locks held",
    "E503 gave up: screening",
    "E503 gave up: not assistable",
    "E503 gave up: type 1 locks",
    "E503 gave up: local lock",
    "E503 gave up: type 6 locks",
    "E503 gave up: pool empty",
    "E502 assisted",
    "E502 access exception",
    "E502 gave up: to MPLPFAL",
    "E502 gave up: count full",
    "E502 gave up: ASVT free",
    "E502 gave up: other",
    "STBA done",
    "STBA passed on",
    "STBA to the VM assist",
    "STBA exception",
    "STBA LRA of page 0's frame",
    "PFR reflected",
    "PFR left to CP",
    "stops at a serialization",
];

#[cfg(feature = "stats")]
mod imp {
    use std::sync::atomic::{AtomicU64, Ordering};

    pub(super) static COUNTERS: [AtomicU64; super::NAMES.len()] =
        [const { AtomicU64::new(0) }; super::NAMES.len()];
    pub(super) static ENDS: [AtomicU64; 256] = [const { AtomicU64::new(0) }; 256];
    /// The instructions executed, by [`super::opcode`].
    pub(super) static OPS: [AtomicU64; 1 << 16] = [const { AtomicU64::new(0) }; 1 << 16];

    pub(super) fn op(b0: u8, b1: u8) {
        OPS[usize::from(super::opcode(b0, b1))].fetch_add(1, Ordering::Relaxed);
    }

    /// The program interruptions taken, by the problem bit of the old
    /// PSW (the high half) and the interruption code's low byte.
    pub(super) static PROGRAM: [AtomicU64; 512] = [const { AtomicU64::new(0) }; 512];

    pub(super) fn program(code: u16, problem: bool) {
        PROGRAM[usize::from(problem) << 8 | usize::from(code & 0xFF)]
            .fetch_add(1, Ordering::Relaxed);
    }

    /// The program interruptions taken, as (code, problem state, count),
    /// by code and the supervisor state first.
    pub(super) fn programs() -> Vec<(u16, bool, u64)> {
        (0..256u16)
            .flat_map(|code| [false, true].map(|problem| (code, problem)))
            .map(|(code, problem)| {
                let k = usize::from(problem) << 8 | usize::from(code);
                (code, problem, PROGRAM[k].load(Ordering::Relaxed))
            })
            .filter(|&(_, _, n)| n != 0)
            .collect()
    }

    pub(super) fn ops() -> Vec<(u16, u64)> {
        (0..=u16::MAX)
            .map(|k| (k, OPS[usize::from(k)].load(Ordering::Relaxed)))
            .filter(|&(_, n)| n != 0)
            .collect()
    }

    pub(super) fn most(c: usize, n: u64) {
        COUNTERS[c].fetch_max(n, Ordering::Relaxed);
    }

    pub(super) fn add(c: usize, n: u64) {
        let before = COUNTERS[c].fetch_add(n, Ordering::Relaxed);
        // Every 2^16 runs, the report to a file whose name is that given
        // by FERRITE_STATS and a sequence number, so that the counters of
        // a part of a workload are the difference of two reports.
        if c == super::Counter::Runs as usize
            && (before + n).is_multiple_of(1 << 16)
            && let Some(path) = std::env::var_os("FERRITE_STATS")
        {
            let mut path = path;
            path.push(format!(".{:06}", (before + n) >> 16));
            let _ = std::fs::write(path, super::report());
        }
    }

    pub(super) fn end(op: u8) {
        ENDS[usize::from(op)].fetch_add(1, Ordering::Relaxed);
    }

    pub(super) fn get(c: usize) -> u64 {
        COUNTERS[c].load(Ordering::Relaxed)
    }

    pub(super) fn ends() -> Vec<(u8, u64)> {
        (0..=255u8)
            .map(|op| (op, ENDS[usize::from(op)].load(Ordering::Relaxed)))
            .filter(|&(_, n)| n != 0)
            .collect()
    }
}

/// Counts `n` of `c`.
#[inline(always)]
pub(crate) fn count(c: Counter, n: u64) {
    #[cfg(feature = "stats")]
    imp::add(c as usize, n);
    #[cfg(not(feature = "stats"))]
    let _ = (c, n);
}

/// `c` is `n` where that is more than it was.
#[inline(always)]
pub(crate) fn count_most(c: Counter, n: u64) {
    #[cfg(feature = "stats")]
    imp::most(c as usize, n);
    #[cfg(not(feature = "stats"))]
    let _ = (c, n);
}

/// A run ended at an instruction with the opcode `op` that runs do not
/// execute.
#[inline(always)]
pub(crate) fn count_end(op: u8) {
    #[cfg(feature = "stats")]
    imp::end(op);
    #[cfg(not(feature = "stats"))]
    let _ = op;
}

/// A program interruption with the code `code` is taken, from the problem
/// state where `problem`. Under a CP these are the virtual machine's
/// interruptions that go to CP, those of the supervisor state CP's own:
/// what the assists save is the count of the first kind. Counted by the
/// code's low byte (with PER's X'80'), each time an old PSW is stored, so
/// that the specification exception of an invalid new PSW is a second
/// one.
#[inline(always)]
pub(crate) fn count_program(code: u16, problem: bool) {
    #[cfg(feature = "stats")]
    imp::program(code, problem);
    #[cfg(not(feature = "stats"))]
    let _ = (code, problem);
}

/// The opcode of an instruction whose operation code is `b0` and, where
/// it has a second part, `b1` ([`ferrite_isa::Tables::second_byte`]), as
/// a counter's key: the first byte in the high byte, and the second
/// where it is part of the opcode (01xx, B2xx, B9xx, E5xx, E6xx, and E3xx
/// and EBxx, which have it in the sixth byte; bit 15 of 9C to 9F, as
/// [`ferrite_isa::Tables::lookup`] decodes them; bits 12-15 of A7xx and
/// C0xx, the instructions beyond S/370).
#[cfg_attr(not(feature = "stats"), allow(dead_code))]
fn opcode(b0: u8, b1: u8) -> u16 {
    let b1 = match b0 {
        0x01 | 0xB2 | 0xB9 | 0xE3 | 0xE5 | 0xE6 | 0xEB => b1,
        0x9C..=0x9F => b1 & 1,
        0xA7 | 0xC0 => b1 & 0xF,
        _ => 0,
    };
    u16::from(b0) << 8 | u16::from(b1)
}

/// An instruction that begins with `b0` and `b1` is executed. One that is
/// begun again (after an exception that nullifies it, or in a step after
/// a run left it) is counted again; EXECUTE is counted, and its target.
#[inline(always)]
pub(crate) fn count_op(b0: u8, b1: u8) {
    #[cfg(feature = "stats")]
    imp::op(b0, b1);
    #[cfg(not(feature = "stats"))]
    let _ = (b0, b1);
}

/// [`count_op`] for an instruction by its text, whose operation code may
/// have its second byte at the end (X'E3', X'EB'). Without the feature
/// `stats` nothing is looked up.
#[inline(always)]
pub(crate) fn count_insn(insn: &[u8; 6]) {
    #[cfg(feature = "stats")]
    imp::op(insn[0], ferrite_isa::S370_TABLES.second_byte(insn));
    #[cfg(not(feature = "stats"))]
    let _ = insn;
}

/// The counters so far, one per line; the program interruptions taken,
/// by code and state (`program 0011 problem n`, `program 0011 supervisor
/// n`); the opcodes at which runs ended, most frequent first; the
/// instructions executed, in all and by opcode, most frequent first
/// (`executed B205 STCK n`). Empty without the feature `stats`.
pub fn report() -> String {
    #[cfg(feature = "stats")]
    {
        let mut s = String::new();
        for (c, name) in NAMES.iter().enumerate() {
            s.push_str(&format!("{name:28} {:>16}\n", imp::get(c)));
        }
        for (code, problem, n) in imp::programs() {
            let state = if problem { "problem" } else { "supervisor" };
            s.push_str(&format!("program {code:04X} {state:10} {n:>16}\n"));
        }
        let mut ends = imp::ends();
        ends.sort_by_key(|&(_, n)| std::cmp::Reverse(n));
        for (op, n) in ends.iter().take(24) {
            let name = ferrite_isa::S370_TABLES
                .lookup(*op, 0)
                .map_or("?", |e| e.mnemonic);
            s.push_str(&format!("ended at {op:02X} {name:8} {n:>16}\n"));
        }
        let mut ops = imp::ops();
        let all: u64 = ops.iter().map(|&(_, n)| n).sum();
        s.push_str(&format!("{:28} {all:>16}\n", "instructions executed"));
        ops.sort_by_key(|&(k, n)| (std::cmp::Reverse(n), k));
        for (k, n) in ops {
            let [b0, b1] = k.to_be_bytes();
            // Of two instructions with one operation code, the one of
            // the facility that can be installed (X'84', X'85').
            let name = ferrite_isa::S370_TABLES
                .lookup_for(b0, b1, &ferrite_isa::FacilitySet::default())
                .map_or("?", |e| e.mnemonic);
            s.push_str(&format!("executed {k:04X} {name:8} {n:>16}\n"));
        }
        s
    }
    #[cfg(not(feature = "stats"))]
    String::new()
}
