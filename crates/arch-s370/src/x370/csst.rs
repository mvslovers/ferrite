//! z/Architecture's compare-and-swap-and-store facility on an S/370:
//! COMPARE AND SWAP AND STORE (CSST, X'C8x2') as SA22-7832-12 defines
//! it (pp. 7-145 to 7-148), with the function code 0, whose operands
//! have 32 bits.
//!
//! "The first operand is compared with the third operand. If they are
//! equal, the replacement value is stored into the first-operand
//! location, and subsequently, the store value is placed into the
//! second-operand location. If they are not equal, then the first
//! operand is loaded into the third-operand location, and the second
//! operand is not changed." The replacement value and the store value
//! come from a parameter list of 32 bytes that general register 1
//! addresses; general register 0 has the function code and the store
//! characteristic.
//!
//! The compare and the swap are an interlocked update as COMPARE AND
//! SWAP's; the store of the store value follows it, and no
//! interruption comes between the two: that is what the instruction is
//! for ("a separate footprint of the interlocked-update operation ...
//! in a single unit of operation", programming note 3).
//!
//! The function code 1 compares a doubleword with "bits 0-63 of
//! general register R3". An S/370 has no such register, so the code
//! is no assigned one here and a specification exception (N17: what
//! Hercules does with it).

use ferrite_mem::MainStorage;

use crate::ProgramException as P;
use crate::compare::Used;
use crate::cpu::{Cpu, Exec, exc};

impl Cpu {
    /// CSST, in the format SSF: R3 in bits 8-11, the first operand at
    /// D1(B1) and the second at D2(B2), with displacements of 12 bits.
    ///
    /// General register 0 has the store characteristic in bits 16-23
    /// (the store value has 1, 2, 4 or 8 bytes: two to its power) and
    /// the function code in bits 24-31; its other bits are reserved
    /// and ignored. General register 1 has the address of the
    /// parameter list: its bits 8-27 "with four zeros appended to the
    /// right". The replacement value is in bytes 0-3 of the list, the
    /// store value begins at byte 16.
    ///
    /// A specification exception: a function code or a store
    /// characteristic that is not assigned, the first operand off a
    /// word boundary, the second off the boundary of its size. It
    /// comes before the access exceptions.
    ///
    /// "All fetches appear to occur before all stores, and the store
    /// into the first operand appears to occur before the store into
    /// the second operand. Access-exception conditions are recognized
    /// for the entire 32-byte parameter list and for the second
    /// operand, regardless of whether the first and third operands are
    /// or are not equal. For the second operand, PER storage-alteration
    /// ... events are recognized, and a change bit is set, only if a
    /// store occurs" (p. 7-147): so the second operand is checked as
    /// for a store and left alone when the comparison is unequal.
    ///
    /// Model choice, as the oracle and as COMPARE AND SWAP here: when
    /// the comparison is unequal the first operand counts as stored
    /// back ("on some models, the contents of the first operand may be
    /// fetched and subsequently stored back unchanged"): its change
    /// bit is set, and it is a storage-alteration event of PER.
    pub(crate) fn compare_and_swap_and_store(&mut self, mem: &MainStorage, insn: &[u8; 6]) -> Exec {
        let r3 = usize::from(insn[1] >> 4);
        let d1 = u32::from(u16::from_be_bytes([insn[2], insn[3]]) & 0xFFF);
        let d2 = u32::from(u16::from_be_bytes([insn[4], insn[5]]) & 0xFFF);
        let first_at = self.effective(0, usize::from(insn[2] >> 4), d1);
        let second_at = self.effective(0, usize::from(insn[4] >> 4), d2);
        let function = self.gpr[0] as u8;
        let characteristic = (self.gpr[0] >> 8) as u8;
        if function != 0 || characteristic > 3 {
            return Err(exc(P::Specification));
        }
        let len = 1u32 << characteristic;
        if first_at & 3 != 0 || second_at & (len - 1) != 0 {
            return Err(exc(P::Specification));
        }
        let list_at = self.gpr[1] & 0x00FF_FFF0;
        self.serialize();
        let mut list = [0u8; 32];
        // The access exceptions in the oracle's order: the first
        // operand's, the second's, the list's. Nothing is touched
        // before both operands are known to be good for a store, and
        // the list is fetched before anything is stored.
        self.check_update(mem, first_at, 4)?;
        self.check_update(mem, second_at, len)?;
        self.fetch(mem, list_at, &mut list)?;
        let abs = self.operand(mem, first_at, 4, Used::Update)?;
        let replacement = u32::from_be_bytes([list[0], list[1], list[2], list[3]]);
        let found = mem
            .compare_and_swap::<4>(abs, u64::from(self.gpr[r3]), u64::from(replacement))
            .unwrap_or(Ok(0));
        self.per_stored.set(true);
        match found {
            Ok(_) => {
                self.store(mem, second_at, &list[16..16 + len as usize])?;
                self.psw.cc = 0;
            }
            Err(first) => {
                self.gpr[r3] = first as u32;
                self.psw.cc = 1;
            }
        }
        self.serialize();
        Ok(())
    }
}
