//! z/Architecture's general-instructions-extension facility on an
//! S/370: the thirty-nine of its instructions that Hercules has in
//! S/370 mode, each as SA22-7832-12 defines it. A register is this
//! machine's of 32 bits; the operands of 64 bits among them are in
//! storage.
//!
//! - Compare and branch: CRB, CLRB (X'ECF6', X'ECF7'), CRJ, CLRJ
//!   (X'EC76', X'EC77'), CIB, CLIB (X'ECFE', X'ECFF'), CIJ, CLIJ
//!   (X'EC7E', X'EC7F').
//! - Compare and trap: CRT, CLRT (X'B972', X'B973'), CIT, CLFIT
//!   (X'EC72', X'EC73').
//! - A storage operand at an address relative to the instruction: LRL,
//!   LHRL, LLHRL, STRL, STHRL of X'C4', CRL, CHRL, CLRL, CLHRL of X'C6'.
//! - PFD (X'E336') and PFDRL (X'C6x2'), which do nothing here.
//! - MSFI (X'C2x1'); MFY and MHY are M and MH with the format RXY
//!   ([`crate::general::long_form`]).
//! - An immediate operand of 16 bits moved to storage (MVHHI, MVHI,
//!   MVGHI) and compared with it (CHHSI, CHSI, CGHSI, CLHHSI, CLFHSI,
//!   CLGHSI), of X'E5'.
//! - An immediate operand of eight bits added to storage: ASI, AGSI,
//!   ALSI, ALGSI of X'EB'.

use ferrite_arch::general::{
    add_logical_32, add_logical_64, add_signed_32, add_signed_64, compare_logical_32,
    compare_logical_64, compare_signed_32, compare_signed_64, comparison_selected,
    load_halfword_32, load_logical_halfword_32, multiply_single_32, relative_long_address,
};
use std::sync::LazyLock;

use ferrite_isa::FacilitySet;
use ferrite_mem::MainStorage;

use super::MODE;
use crate::ProgramException as P;
use crate::cpu::{Cpu, Exec, exc};

/// The data-exception code of a compare-and-trap instruction
/// (SA22-7832-12, Figure 6-2: "FF Compare-and-trap instruction").
const DXC_COMPARE_AND_TRAP: u8 = 0xFF;

/// The index of `general-instructions-extension` in the facility
/// catalogue.
static FACILITY: LazyLock<Option<u8>> = LazyLock::new(|| {
    crate::S370_FACILITIES
        .iter()
        .find(|f| f.id == "general-instructions-extension")
        .map(|f| f.index)
});

/// Whether the general-instructions extension is among `facilities`:
/// with it a data exception has its data-exception code stored
/// ([`Cpu::interrupt`]).
pub(crate) fn installed(facilities: &FacilitySet) -> bool {
    FACILITY.is_some_and(|i| facilities.contains(i))
}

impl Cpu {
    /// The eight compare-and-branch instructions of X'EC'. The second
    /// operand is R2, with the mask M3 in bits 32-35 (CRB, CLRB, CRJ,
    /// CLRJ), or the immediate byte I2 in bits 32-39, with M3 in bits
    /// 12-15 (CIB, CLIB, CIJ, CLIJ); the comparison is signed or, for
    /// the operation codes that are odd, logical. When the mask selects
    /// its result, the branch goes to D4(B4) or to the relative address
    /// I4, counted from `ia`. The condition code stays (pp. 7-134 and
    /// 7-153).
    pub(crate) fn compare_and_branch(&mut self, insn: &[u8; 6], ia: u32) -> Exec {
        let op = insn[5];
        let first = self.gpr[usize::from(insn[1] >> 4)];
        let logical = op & 0x01 != 0;
        let (second, m3) = if op & 0x08 == 0 {
            (self.gpr[usize::from(insn[1] & 0xF)], insn[4] >> 4)
        } else if logical {
            (u32::from(insn[4]), insn[1] & 0xF)
        } else {
            (i32::from(insn[4] as i8) as u32, insn[1] & 0xF)
        };
        let result = if logical {
            compare_logical_32(first, second)
        } else {
            compare_signed_32(first, second as i32)
        };
        if comparison_selected(m3, result) {
            if op & 0x80 == 0 {
                self.branch_relative(ia, i16::from_be_bytes([insn[2], insn[3]]));
            } else {
                let d4 = u32::from(u16::from_be_bytes([insn[2], insn[3]]) & 0xFFF);
                let target = self.effective(0, usize::from(insn[2] >> 4), d4);
                self.branch(target);
            }
        }
        Ok(())
    }

    /// CRT and CLRT (X'B972', X'B973': the mask in bits 16-19, R1 and R2
    /// in the fourth byte) and CIT and CLFIT (X'EC72', X'EC73': R1, an
    /// immediate operand of 16 bits, the mask in bits 32-35). When the
    /// mask selects the comparison's result, "a compare-and-trap-
    /// instruction data exception is recognized, and the operation is
    /// completed" (p. 7-148), with the data-exception code X'FF'
    /// (p. 6-17). The condition code stays.
    pub(crate) fn compare_and_trap(&mut self, insn: &[u8; 6]) -> Exec {
        let (first, second, m3, logical) = if insn[0] == 0xB9 {
            (
                self.gpr[usize::from(insn[3] >> 4)],
                self.gpr[usize::from(insn[3] & 0xF)],
                insn[2] >> 4,
                insn[1] & 0x01 != 0,
            )
        } else {
            let i2 = u16::from_be_bytes([insn[2], insn[3]]);
            let logical = insn[5] & 0x01 != 0;
            let second = if logical {
                u32::from(i2)
            } else {
                i32::from(i2 as i16) as u32
            };
            (
                self.gpr[usize::from(insn[1] >> 4)],
                second,
                insn[4] >> 4,
                logical,
            )
        };
        let result = if logical {
            compare_logical_32(first, second)
        } else {
            compare_signed_32(first, second as i32)
        };
        if comparison_selected(m3, result) {
            self.data_exception_code.set(DXC_COMPARE_AND_TRAP);
            return Err(exc(P::Data));
        }
        Ok(())
    }

    /// The instructions of X'C4' and X'C6' with a storage operand at the
    /// address of the instruction and I2 halfwords, counted from `ia`
    /// (the address of EXECUTE's target when EXECUTE executes it). The
    /// operand is in the space that instructions are fetched from
    /// ([`Cpu::fetch_beside_instruction`]). A fullword operand "must be
    /// aligned on a word boundary ... otherwise, a specification
    /// exception is recognized" (LRL, STRL, CRL, CLRL); a halfword is
    /// on its boundary always. PFDRL does nothing: "No access exceptions
    /// ... are recognized for the second operand" (p. 7-366).
    pub(crate) fn relative_long_storage(
        &mut self,
        mem: &MainStorage,
        insn: &[u8; 6],
        ia: u32,
    ) -> Exec {
        let r1 = usize::from(insn[1] >> 4);
        let i2 = i32::from_be_bytes([insn[2], insn[3], insn[4], insn[5]]);
        let addr = relative_long_address(u64::from(ia), i2, MODE) as u32;
        let op = (insn[0], insn[1] & 0xF);
        if op == (0xC6, 0x2) {
            return Ok(());
        }
        if matches!(op.1, 0xD | 0xF) && addr & 0x3 != 0 {
            return Err(exc(P::Specification));
        }
        match op {
            // LRL, LHRL, LLHRL
            (0xC4, 0xD) => self.gpr[r1] = self.fetch_beside_instruction::<4>(mem, addr)? as u32,
            (0xC4, 0x5) => {
                let half = self.fetch_beside_instruction::<2>(mem, addr)? as u16;
                self.gpr[r1] = load_halfword_32(half);
            }
            (0xC4, 0x2) => {
                let half = self.fetch_beside_instruction::<2>(mem, addr)? as u16;
                self.gpr[r1] = load_logical_halfword_32(half);
            }
            // STRL, STHRL
            (0xC4, 0xF) => {
                self.store_beside_instruction::<4>(mem, addr, u64::from(self.gpr[r1]))?;
            }
            (0xC4, 0x7) => {
                self.store_beside_instruction::<2>(mem, addr, u64::from(self.gpr[r1] as u16))?;
            }
            // CRL, CHRL: signed; CLRL, CLHRL: logical, the halfword with
            // zeros on its left.
            (0xC6, 0xD) => {
                let word = self.fetch_beside_instruction::<4>(mem, addr)? as u32;
                self.psw.cc = compare_signed_32(self.gpr[r1], word as i32);
            }
            (0xC6, 0x5) => {
                let half = self.fetch_beside_instruction::<2>(mem, addr)? as u16;
                self.psw.cc = compare_signed_32(self.gpr[r1], i32::from(half as i16));
            }
            (0xC6, 0xF) => {
                let word = self.fetch_beside_instruction::<4>(mem, addr)? as u32;
                self.psw.cc = compare_logical_32(self.gpr[r1], word);
            }
            (0xC6, 0x7) => {
                let half = self.fetch_beside_instruction::<2>(mem, addr)? as u16;
                self.psw.cc = compare_logical_32(self.gpr[r1], u32::from(half));
            }
            _ => unreachable!("not an instruction of the catalogue"),
        }
        Ok(())
    }

    /// MSFI (X'C2x1'): R1 times the immediate operand of 32 bits, the
    /// rightmost 32 bits of the product; no overflow, and the condition
    /// code stays (p. 7-306).
    pub(crate) fn multiply_single_immediate(&mut self, insn: &[u8; 6]) -> Exec {
        let r1 = usize::from(insn[1] >> 4);
        let i2 = i32::from_be_bytes([insn[2], insn[3], insn[4], insn[5]]);
        self.gpr[r1] = multiply_single_32(self.gpr[r1], i2);
        Ok(())
    }

    /// The nine instructions of X'E5' in the SIL format: the first
    /// operand D1(B1) in storage, of two, four or eight bytes, and an
    /// immediate operand of 16 bits. MVHHI, MVHI and MVGHI store it,
    /// extended with its sign (p. 7-288); CHHSI, CHSI and CGHSI compare
    /// the two as signed numbers, CLHHSI, CLFHSI and CLGHSI as unsigned
    /// ones, the immediate operand with zeros on its left (pp. 7-149 and
    /// 7-151).
    pub(crate) fn storage_halfword_immediate(&mut self, mem: &MainStorage, insn: &[u8; 6]) -> Exec {
        let d1 = u32::from(u16::from_be_bytes([insn[2], insn[3]]) & 0xFFF);
        let addr = self.effective(0, usize::from(insn[2] >> 4), d1);
        let i2 = u16::from_be_bytes([insn[4], insn[5]]);
        let signed = i64::from(i2 as i16);
        match insn[1] {
            0x44 => self.store_be::<2>(mem, addr, u64::from(i2))?,
            0x4C => self.store_be::<4>(mem, addr, signed as u64)?,
            0x48 => self.store_be::<8>(mem, addr, signed as u64)?,
            0x54 => {
                let first = self.fetch_be::<2>(mem, addr)? as u16;
                self.psw.cc = compare_signed_32(load_halfword_32(first), signed as i32);
            }
            0x5C => {
                let first = self.fetch_be::<4>(mem, addr)? as u32;
                self.psw.cc = compare_signed_32(first, signed as i32);
            }
            0x58 => {
                let first = self.fetch_be::<8>(mem, addr)?;
                self.psw.cc = compare_signed_64(first, signed);
            }
            0x55 => {
                let first = self.fetch_be::<2>(mem, addr)? as u32;
                self.psw.cc = compare_logical_32(first, u32::from(i2));
            }
            0x5D => {
                let first = self.fetch_be::<4>(mem, addr)? as u32;
                self.psw.cc = compare_logical_32(first, u32::from(i2));
            }
            0x59 => {
                let first = self.fetch_be::<8>(mem, addr)?;
                self.psw.cc = compare_logical_64(first, u64::from(i2));
            }
            _ => unreachable!("not an instruction of the catalogue"),
        }
        Ok(())
    }

    /// ASI, AGSI, ALSI and ALGSI (X'EB6A', X'EB7A', X'EB6E', X'EB7E'), in
    /// the SIY format: the immediate byte I2, a signed number, is added
    /// to the first operand of four or eight bytes in storage, and the
    /// sum is stored there. ASI and AGSI add signed numbers: an overflow
    /// is condition code 3 with the sum stored, and the interruption
    /// when its mask is one (p. 7-26). ALSI and ALGSI add unsigned
    /// numbers, the immediate operand extended with its sign: "When the
    /// second operand contains a negative value, the condition code is
    /// set as though a SUBTRACT LOGICAL operation was performed"
    /// (p. 7-31), which is the carry of this sum.
    ///
    /// "When the interlocked-access facility 1 is installed and the
    /// first operand ... is aligned on an integral boundary
    /// corresponding to its size, then the fetch and store of the first
    /// operand is performed as an interlocked update" (p. 7-31): a word
    /// boundary for ASI and ALSI, a doubleword boundary for AGSI and
    /// ALGSI. Without the facility, or off that boundary, the fetch and
    /// the store are two accesses, and the operand is an update-type
    /// operand: it is checked for the store before it is fetched
    /// ([`Cpu::check_update`]).
    pub(crate) fn add_to_storage(&mut self, mem: &MainStorage, insn: &[u8; 6]) -> Exec {
        let i2 = insn[1] as i8;
        let addr = self.effective(0, usize::from(insn[2] >> 4), self.displacement_20(insn));
        let wide = insn[5] & 0x10 != 0;
        let logical = insn[5] & 0x04 != 0;
        let len: u32 = if wide { 8 } else { 4 };
        // What one addition stores, and its condition code.
        let sum_32 = move |first: u32| {
            if logical {
                let sum = add_logical_32(first, i32::from(i2) as u32);
                (sum.value, sum.cc)
            } else {
                let sum = add_signed_32(first, i32::from(i2));
                (sum.value, sum.cc)
            }
        };
        let sum_64 = move |first: u64| {
            let sum = if logical {
                add_logical_64(first, i64::from(i2) as u64)
            } else {
                add_signed_64(first, i64::from(i2))
            };
            (sum.value, sum.cc)
        };
        let cc = if super::interlocked::installed(&self.facilities) && addr.is_multiple_of(len) {
            if wide {
                self.interlocked_update::<8, u8>(mem, addr, sum_64)?.1
            } else {
                let sum = |held: u64| {
                    let (value, cc) = sum_32(held as u32);
                    (u64::from(value), cc)
                };
                self.interlocked_update::<4, u8>(mem, addr, sum)?.1
            }
        } else {
            self.check_update(mem, addr, len)?;
            if wide {
                let (value, cc) = sum_64(self.fetch_be::<8>(mem, addr)?);
                self.store_be::<8>(mem, addr, value)?;
                cc
            } else {
                let (value, cc) = sum_32(self.fetch_be::<4>(mem, addr)? as u32);
                self.store_be::<4>(mem, addr, u64::from(value))?;
                cc
            }
        };
        if !logical && cc == 3 {
            return self.overflow();
        }
        self.psw.cc = cc;
        Ok(())
    }
}
