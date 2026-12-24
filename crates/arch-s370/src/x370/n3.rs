//! The rest of N3, the instructions that z/Architecture added to
//! ESA/390: the logical arithmetic with carry and borrow, MULTIPLY
//! LOGICAL and DIVIDE LOGICAL, LOAD REVERSED and STORE REVERSED, ROTATE
//! LEFT SINGLE LOGICAL, EXTRACT PSW, and the relative instructions with
//! an immediate field of 32 bits. Each as ESA/390 defines it
//! (SA22-7201-08, chapter 7); what an instruction means is in
//! `ferrite_arch::general`.
//!
//! ESA/390 has the instructions of X'E3' and X'EB' in the formats RXE
//! and RSE: a displacement of 12 bits, and bits 32-39 not assigned
//! ("should contain zeros", p. 5-5). z/Architecture's long-displacement
//! facility makes those bits the high part of a signed displacement of
//! 20 bits, and without the facility they are ignored (SA22-7832-12,
//! p. 5-11). So it is here: by the facility `long-displacement`.

use std::sync::LazyLock;

use ferrite_arch::general::{
    add_logical_with_carry_32, carry, divide_logical_32, link_32, multiply_logical_32,
    relative_long_address, reverse_16, reverse_32, rotate_left_32, subtract_logical_with_borrow_32,
};
use ferrite_isa::long_displacement;
use ferrite_mem::MainStorage;

use super::MODE;
use crate::ProgramException as P;
use crate::cpu::{Cpu, Exec, exc};

/// The index of `long-displacement` in the facility catalogue.
static LONG_DISPLACEMENT: LazyLock<Option<u8>> = LazyLock::new(|| {
    crate::S370_FACILITIES
        .iter()
        .find(|f| f.id == "long-displacement")
        .map(|f| f.index)
});

impl Cpu {
    /// The second-operand address of an instruction of the format RXY,
    /// or RSY with `x2` zero: base, index and the displacement, which
    /// has its high part in bits 32-39 when the long-displacement
    /// facility is installed and is bits 20-31 alone when not.
    pub(crate) fn long_effective(&self, x2: usize, insn: &[u8; 6]) -> u32 {
        let b2 = usize::from(insn[2] >> 4);
        self.effective(x2, b2, self.displacement_20(insn))
    }

    /// The displacement of an instruction of the formats RXY, RSY and
    /// SIY: 20 bits with their sign when the long-displacement facility
    /// is installed, and bits 20-31 alone, with bits 32-39 ignored, when
    /// it is not (SA22-7832-12, p. 5-11).
    pub(crate) fn displacement_20(&self, insn: &[u8; 6]) -> u32 {
        if LONG_DISPLACEMENT.is_some_and(|i| self.facilities.contains(i)) {
            long_displacement(insn) as u32
        } else {
            u32::from(u16::from_be_bytes([insn[2], insn[3]]) & 0xFFF)
        }
    }

    /// ALC and ALCR, SLB and SLBR: the carry is the left bit of the
    /// condition code, and a borrow its absence (pp. 7-13 and 7-128), in
    /// the BC mode as in the EC mode.
    fn with_carry(&mut self, r1: usize, second: u32, subtract: bool) {
        let carry = carry(self.psw.cc);
        let result = if subtract {
            subtract_logical_with_borrow_32(self.gpr[r1], second, carry)
        } else {
            add_logical_with_carry_32(self.gpr[r1], second, carry)
        };
        self.gpr[r1] = result.value;
        self.psw.cc = result.cc;
    }

    /// ML and MLR: the multiplicand is R1 + 1, the product of 64 bits
    /// the pair; R1 must be even (p. 7-99).
    fn multiply_logical(&mut self, r1: usize, multiplier: u32) {
        let product = multiply_logical_32(self.gpr[r1 + 1], multiplier);
        self.gpr[r1] = (product >> 32) as u32;
        self.gpr[r1 + 1] = product as u32;
    }

    /// DL and DLR: the dividend is the pair, the remainder goes to R1
    /// and the quotient to R1 + 1; a divisor of zero or a quotient of
    /// more than 32 bits is a fixed-point-divide exception, and the
    /// registers stay (p. 7-73).
    fn divide_logical(&mut self, r1: usize, divisor: u32) -> Exec {
        let dividend = u64::from(self.gpr[r1]) << 32 | u64::from(self.gpr[r1 + 1]);
        let Some((remainder, quotient)) = divide_logical_32(dividend, divisor) else {
            return Err(exc(P::FixedPointDivide));
        };
        self.gpr[r1] = remainder;
        self.gpr[r1 + 1] = quotient;
        Ok(())
    }

    /// The N3 instructions of X'B9', in the RRE format with R1 in bits
    /// 24-27 and R2 in bits 28-31: LRVR (X'B91F'), EPSW (X'B98D'), MLR
    /// (X'B996'), DLR (X'B997'), ALCR (X'B998') and SLBR (X'B999'). The
    /// caller has found the instruction in the catalogue.
    pub(crate) fn n3_rre(&mut self, insn: &[u8; 6]) -> Exec {
        let (r1, r2) = (usize::from(insn[3] >> 4), usize::from(insn[3] & 0xF));
        match insn[1] {
            // LRVR (p. 7-81)
            0x1F => self.gpr[r1] = reverse_32(self.gpr[r2]),
            // EPSW: bits 0-31 of the PSW as it is, in the EC mode or the
            // BC mode; then, unless the R2 field is zero, bit 32 of the
            // PSW in bit 0 of R2 and zeros in its bits 1-31, "instead of
            // an instruction address" (p. 7-76). Bit 32 of a System/370
            // PSW is zero in the EC mode and the left bit of the
            // instruction-length code in the BC mode (GA22-7000-10,
            // pp. 4-7 and 4-9).
            0x8D => {
                let psw = self.psw.to_bytes();
                self.gpr[r1] = u32::from_be_bytes([psw[0], psw[1], psw[2], psw[3]]);
                if r2 != 0 {
                    self.gpr[r2] = u32::from(psw[4] >> 7) << 31;
                }
            }
            0x96 | 0x97 if r1 & 1 != 0 => return Err(exc(P::Specification)),
            0x96 => self.multiply_logical(r1, self.gpr[r2]),
            0x97 => self.divide_logical(r1, self.gpr[r2])?,
            0x98 => self.with_carry(r1, self.gpr[r2], false),
            0x99 => self.with_carry(r1, self.gpr[r2], true),
            _ => unreachable!("not an instruction of the catalogue"),
        }
        Ok(())
    }

    /// The N3 instructions of X'E3', in the RXY format with the
    /// operation code's second byte at the end: LRV (X'1E'), LRVH
    /// (X'1F'), STRV (X'3E'), STRVH (X'3F'), ML (X'96'), DL (X'97'), ALC
    /// (X'98') and SLB (X'99'). The storage operand is on any boundary.
    pub(crate) fn n3_rxy(&mut self, mem: &MainStorage, insn: &[u8; 6]) -> Exec {
        let (r1, x2) = (usize::from(insn[1] >> 4), usize::from(insn[1] & 0xF));
        let addr = self.long_effective(x2, insn);
        match insn[5] {
            // LRV and LRVH: the halfword goes to bits 16-31, and bits
            // 0-15 stay (p. 7-81).
            0x1E => self.gpr[r1] = reverse_32(self.fetch_be::<4>(mem, addr)? as u32),
            0x1F => {
                let half = reverse_16(self.fetch_be::<2>(mem, addr)? as u16);
                self.gpr[r1] = self.gpr[r1] & 0xFFFF_0000 | u32::from(half);
            }
            // STRV and STRVH (p. 7-126)
            0x3E => self.store_be::<4>(mem, addr, u64::from(reverse_32(self.gpr[r1])))?,
            0x3F => self.store_be::<2>(mem, addr, u64::from(reverse_16(self.gpr[r1] as u16)))?,
            // An odd R1 is a specification exception before the second
            // operand is fetched.
            0x96 | 0x97 if r1 & 1 != 0 => return Err(exc(P::Specification)),
            0x96 => {
                let multiplier = self.fetch_be::<4>(mem, addr)? as u32;
                self.multiply_logical(r1, multiplier);
            }
            0x97 => {
                let divisor = self.fetch_be::<4>(mem, addr)? as u32;
                self.divide_logical(r1, divisor)?;
            }
            0x98 | 0x99 => {
                let second = self.fetch_be::<4>(mem, addr)? as u32;
                self.with_carry(r1, second, insn[5] == 0x99);
            }
            _ => unreachable!("not an instruction of the catalogue"),
        }
        Ok(())
    }

    /// RLL (X'EB1D'), in the RSY format: the second-operand address is
    /// not used for storage, its rightmost six bits are the amount
    /// (p. 7-116).
    pub(crate) fn n3_rsy(&mut self, insn: &[u8; 6]) -> Exec {
        let (r1, r3) = (usize::from(insn[1] >> 4), usize::from(insn[1] & 0xF));
        match insn[5] {
            0x1D => {
                let amount = self.long_effective(0, insn);
                self.gpr[r1] = rotate_left_32(self.gpr[r3], u64::from(amount));
            }
            _ => unreachable!("not an instruction of the catalogue"),
        }
        Ok(())
    }

    /// LARL (X'C0x0'), BRCL (X'C0x4') and BRASL (X'C0x5'), in the RIL
    /// format: the immediate field of 32 bits is a number of halfwords
    /// from the instruction's address `ia`, which is the address of
    /// EXECUTE's target when EXECUTE executes it (pp. 5-8 and 5-9). The
    /// address has 24 bits, and bits 0-7 of what goes to a register are
    /// zeros (pp. 7-19 and 7-79).
    pub(crate) fn relative_long(&mut self, insn: &[u8; 6], ia: u32) -> Exec {
        let r1 = usize::from(insn[1] >> 4);
        let i2 = i32::from_be_bytes([insn[2], insn[3], insn[4], insn[5]]);
        let address = relative_long_address(u64::from(ia), i2, MODE) as u32;
        match insn[1] & 0xF {
            // LARL: no storage is accessed (p. 7-79).
            0x0 => self.gpr[r1] = address,
            // BRCL: the mask as BC's (p. 7-20).
            0x4 => {
                if self.condition(r1) {
                    self.branch(address);
                }
            }
            // BRASL: the link information as BAS's, then the branch
            // (p. 7-19).
            0x5 => {
                self.gpr[r1] = link_32(u64::from(self.psw.address), MODE)
                    .expect("an S/370's link information has 32 bits");
                self.branch(address);
            }
            _ => unreachable!("not an instruction of the catalogue"),
        }
        Ok(())
    }
}
