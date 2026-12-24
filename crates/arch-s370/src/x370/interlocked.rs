//! z/Architecture's interlocked-access facility 1 on an S/370: the six
//! of its instructions for registers of 32 bits, each as SA22-7832-12
//! defines it, and what the facility does to the sums in storage of the
//! general-instructions extension.
//!
//! - LAA, LAAL, LAN, LAX and LAO (X'EBF8', X'EBFA', X'EBF4', X'EBF7',
//!   X'EBF6'): the word in storage is combined with R3 and stored, and
//!   R1 gets what the word held, as one interlocked update.
//! - LPD (X'C8x4'): two words from two locations to a pair of
//!   registers, with a condition code that tells whether the two were
//!   fetched as by one interlocked fetch: here they are in a
//!   configuration of one CPU, and in no other.
//! - ASI, ALSI, AGSI and ALGSI are interlocked updates when the
//!   facility is installed and their operand is on its boundary
//!   ([`Cpu::interlocked_update`], used by `crate::x370::gie`).
//!
//! An interlocked update is what COMPARE AND SWAP has always been
//! here: "all store accesses by other CPUs and channel programs and the
//! fetch and store accesses associated with interlocked-update
//! references by other CPUs are prevented from occurring at the same
//! location between the fetch and the store accesses" (p. 5-124). The
//! word is replaced by a compare-and-swap of the host, again until no
//! store came between the fetch and the store. A channel program's
//! store is no interlocked update and has no block concurrency of its
//! own: when it changes the word in between, the update is made again
//! with what it stored, as for COMPARE AND SWAP.

use std::sync::LazyLock;

use ferrite_arch::general::{add_logical_32, add_signed_32, and_32, exclusive_or_32, or_32};
use ferrite_isa::FacilitySet;
use ferrite_mem::MainStorage;

use crate::ProgramException as P;
use crate::compare::Used;
use crate::cpu::{Cpu, Exec, exc};

/// The index of `interlocked-access-1` in the facility catalogue.
static FACILITY: LazyLock<Option<u8>> = LazyLock::new(|| {
    crate::S370_FACILITIES
        .iter()
        .find(|f| f.id == "interlocked-access-1")
        .map(|f| f.index)
});

/// Whether the interlocked-access facility 1 is among `facilities`:
/// with it ASI, ALSI, AGSI and ALGSI update an operand on its boundary
/// as one interlocked update (p. 1-17).
pub(crate) fn installed(facilities: &FacilitySet) -> bool {
    FACILITY.is_some_and(|i| facilities.contains(i))
}

impl Cpu {
    /// One interlocked update of the word (`N` = 4) or doubleword (8) on
    /// its boundary at the logical address `addr`: `update` gets what
    /// the location holds and returns what is to be stored, and is
    /// asked again while another store came between. Returns what the
    /// location held when the store succeeded, and what `update`
    /// returned beside the new value. The location is one for a store,
    /// whatever is stored; the update is a serialization point, and a
    /// store for PER.
    pub(crate) fn interlocked_update<const N: usize, T>(
        &self,
        mem: &MainStorage,
        addr: u32,
        update: impl Fn(u64) -> (u64, T),
    ) -> Exec<(u64, T)> {
        let abs = self.operand(mem, addr, N as u32, Used::Update)?;
        self.serialize();
        let mut held = mem.read_be::<N>(abs).unwrap_or(0);
        let rest = loop {
            let (new, rest) = update(held);
            match mem
                .compare_and_swap::<N>(abs, held, new)
                .unwrap_or(Ok(held))
            {
                Ok(_) => break rest,
                Err(found) => held = found,
            }
        };
        self.serialize();
        self.per_stored.set(true);
        Ok((held, rest))
    }

    /// LAA, LAAL, LAN, LAX and LAO, in the format RSY-a: "The second
    /// operand is added to the third operand, and the sum is placed at
    /// the second-operand location. Subsequently, the original contents
    /// of the second operand (prior to the addition) are placed
    /// unchanged at the first-operand location" (p. 7-267); AND,
    /// EXCLUSIVE OR and OR likewise. The condition code is that of what
    /// is stored. The second operand "must be designated on a word
    /// boundary", or the exception is a specification exception. An
    /// overflow of LAA completes: the sum is stored, R1 is loaded, and
    /// the interruption comes when its mask is one. When R1 and R3 are
    /// one register, R3's value before is the operand.
    pub(crate) fn load_and_update(&mut self, mem: &MainStorage, insn: &[u8; 6]) -> Exec {
        let r1 = usize::from(insn[1] >> 4);
        let third = self.gpr[usize::from(insn[1] & 0xF)];
        let addr = self.long_effective(0, insn);
        if addr & 3 != 0 {
            return Err(exc(P::Specification));
        }
        let op = insn[5];
        let (held, cc) = self.interlocked_update::<4, u8>(mem, addr, |held| {
            let second = held as u32;
            let (value, cc) = match op {
                0xF8 => {
                    let sum = add_signed_32(second, third as i32);
                    (sum.value, sum.cc)
                }
                0xFA => {
                    let sum = add_logical_32(second, third);
                    (sum.value, sum.cc)
                }
                0xF4 => {
                    let result = and_32(second, third);
                    (result.value, result.cc)
                }
                0xF7 => {
                    let result = exclusive_or_32(second, third);
                    (result.value, result.cc)
                }
                _ => {
                    let result = or_32(second, third);
                    (result.value, result.cc)
                }
            };
            (u64::from(value), cc)
        })?;
        self.gpr[r1] = held as u32;
        if op == 0xF8 && cc == 3 {
            return self.overflow();
        }
        self.psw.cc = cc;
        Ok(())
    }

    /// LPD, in the format SSF: R3 in bits 8-11, the first operand at
    /// D1(B1) and the second at D2(B2), with displacements of 12 bits.
    /// "The first operand is placed unchanged into the even-numbered
    /// register of the third operand, and the second operand is placed
    /// unchanged into odd-numbered register"; R3 must be even and both
    /// operands on a word boundary, or the exception is a specification
    /// exception (p. 7-284).
    ///
    /// The condition code is 0 when "the first and second operands
    /// appear to be fetched by means of block-concurrent interlocked
    /// fetch", and 3 when not; "the third operand is loaded regardless
    /// of the condition code". An interlocked fetch is one in which
    /// "store accesses by other CPUs may not occur at the same
    /// locations ... between the fetch accesses" (p. 5-123).
    ///
    /// Here no CPU can hold off the stores of another, and none can
    /// tell afterwards that there was no store: to fetch both again and
    /// compare does not see a store that put back what a word held, and
    /// one CPU that stores A, B, B, A in a loop can make a pair appear
    /// that never was. So the condition code is 0 only where it is
    /// certain, in a configuration of one CPU, and 3 in one with more:
    /// "the program should be able to accommodate a situation where
    /// condition code 0 is never set" (programming note 3). A channel
    /// program's store is not among those that the fetch is interlocked
    /// against.
    pub(crate) fn load_pair_disjoint(&mut self, mem: &MainStorage, insn: &[u8; 6]) -> Exec {
        let r3 = usize::from(insn[1] >> 4);
        let d1 = u32::from(u16::from_be_bytes([insn[2], insn[3]]) & 0xFFF);
        let d2 = u32::from(u16::from_be_bytes([insn[4], insn[5]]) & 0xFFF);
        let first_at = self.effective(0, usize::from(insn[2] >> 4), d1);
        let second_at = self.effective(0, usize::from(insn[4] >> 4), d2);
        if r3 & 1 != 0 || (first_at | second_at) & 3 != 0 {
            return Err(exc(P::Specification));
        }
        let first = self.fetch_be::<4>(mem, first_at)? as u32;
        let second = self.fetch_be::<4>(mem, second_at)? as u32;
        self.gpr[r3] = first;
        self.gpr[r3 + 1] = second;
        self.psw.cc = if self.config.cpus() > 1 { 3 } else { 0 };
        Ok(())
    }
}
