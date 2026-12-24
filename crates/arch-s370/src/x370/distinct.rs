//! z/Architecture's distinct-operands facility on an S/370: the
//! thirteen of its instructions for registers of 32 bits, each as
//! SA22-7832-12 defines it. They are the additions, the subtractions,
//! AND, OR, EXCLUSIVE OR and the single shifts of S/370 with a
//! register of its own for the result: an operand stays as it was
//! unless its register is also the result's.
//!
//! - RRF-a, R1 = R2 op R3: ARK, SRK, ALRK, SLRK (X'B9F8' to X'B9FB'),
//!   NRK, ORK, XRK (X'B9F4', X'B9F6', X'B9F7').
//! - RIE-d, R1 = R3 + I2, an immediate operand of 16 bits with its
//!   sign: AHIK (X'ECD8'), ALHSIK (X'ECDA').
//! - RSY-a, R1 = R3 shifted: SRAK, SLAK, SRLK, SLLK (X'EBDC' to
//!   X'EBDF').

use ferrite_arch::general::{
    Logical, Sum, add_logical_32, add_signed_32, and_32, exclusive_or_32, or_32,
    shift_left_single_32, shift_left_single_logical_32, shift_right_single_32,
    shift_right_single_logical_32, subtract_logical_32, subtract_signed_32,
};

use crate::cpu::{Cpu, Exec};

impl Cpu {
    /// Places a signed result in R1 with its condition code. An overflow
    /// is condition code 3 with the result placed, and "if the
    /// fixed-point-overflow mask is one, a program interruption for
    /// fixed-point overflow occurs" (p. 7-27).
    fn place_signed(&mut self, r1: usize, result: Sum) -> Exec {
        self.gpr[r1] = result.value;
        if result.overflow() {
            return self.overflow();
        }
        self.psw.cc = result.cc;
        Ok(())
    }

    /// Places a logical result in R1 with its condition code.
    fn place_logical(&mut self, r1: usize, result: Logical) {
        self.gpr[r1] = result.value;
        self.psw.cc = result.cc;
    }

    /// ARK, SRK, ALRK, SLRK, NRK, ORK and XRK, in the format RRF-a: R3
    /// in bits 16-19, R1 and R2 in the fourth byte; bits 20-23 are
    /// ignored. "The second operand is added to the third operand, and
    /// the sum is placed at the first-operand location" (p. 7-26); "the
    /// third operand is subtracted from the second operand" (p. 7-395).
    pub(crate) fn distinct_operands_rrf(&mut self, insn: &[u8; 6]) -> Exec {
        let r1 = usize::from(insn[3] >> 4);
        let second = self.gpr[usize::from(insn[3] & 0xF)];
        let third = self.gpr[usize::from(insn[2] >> 4)];
        match insn[1] {
            0xF8 => return self.place_signed(r1, add_signed_32(second, third as i32)),
            0xF9 => return self.place_signed(r1, subtract_signed_32(second, third as i32)),
            0xFA => self.place_logical(r1, add_logical_32(second, third)),
            0xFB => self.place_logical(r1, subtract_logical_32(second, third)),
            0xF4 => self.place_logical(r1, and_32(second, third)),
            0xF6 => self.place_logical(r1, or_32(second, third)),
            0xF7 => self.place_logical(r1, exclusive_or_32(second, third)),
            _ => unreachable!("not an instruction of the catalogue"),
        }
        Ok(())
    }

    /// AHIK and ALHSIK, in the format RIE-d: R1 and R3 in the second
    /// byte, the immediate operand I2 of 16 bits, a signed number; bits
    /// 32-39 are ignored. I2 is added to the third operand, and the sum
    /// is placed in R1. AHIK adds signed numbers (p. 7-26). ALHSIK adds
    /// unsigned numbers, I2 extended with its sign: "When the second
    /// operand contains a negative value, the condition code is set as
    /// though a SUBTRACT LOGICAL operation was performed" (p. 7-31),
    /// which is the carry of this sum.
    pub(crate) fn distinct_operands_immediate(&mut self, insn: &[u8; 6]) -> Exec {
        let r1 = usize::from(insn[1] >> 4);
        let third = self.gpr[usize::from(insn[1] & 0xF)];
        let i2 = i32::from(i16::from_be_bytes([insn[2], insn[3]]));
        match insn[5] {
            0xD8 => return self.place_signed(r1, add_signed_32(third, i2)),
            0xDA => self.place_logical(r1, add_logical_32(third, i2 as u32)),
            _ => unreachable!("not an instruction of the catalogue"),
        }
        Ok(())
    }

    /// SRAK, SLAK, SRLK and SLLK, in the format RSY-a: the third operand
    /// in R3 is shifted, and the result is placed in R1. "The
    /// second-operand address is not used to address data; its rightmost
    /// six bits indicate the number of bit positions to be shifted"
    /// (p. 7-379); the displacement's high part cannot reach those bits.
    /// The arithmetic shifts keep the sign and set the condition code,
    /// and SLAK has the overflow; the logical shifts leave the condition
    /// code (pp. 7-379 to 7-383).
    pub(crate) fn distinct_operands_shift(&mut self, insn: &[u8; 6]) -> Exec {
        let r1 = usize::from(insn[1] >> 4);
        let third = self.gpr[usize::from(insn[1] & 0xF)];
        let amount = u64::from(self.long_effective(0, insn));
        match insn[5] {
            0xDC => return self.place_signed(r1, shift_right_single_32(third, amount)),
            0xDD => return self.place_signed(r1, shift_left_single_32(third, amount)),
            0xDE => self.gpr[r1] = shift_right_single_logical_32(third, amount),
            0xDF => self.gpr[r1] = shift_left_single_logical_32(third, amount),
            _ => unreachable!("not an instruction of the catalogue"),
        }
        Ok(())
    }
}
