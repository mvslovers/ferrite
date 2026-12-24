//! Hexadecimal floating point beyond S/370.
//!
//! ESA/390's HFP multiply-add/subtract facility (SA22-7201-08, p. 18-20;
//! SA22-7832-12, pp. 18-19 and 18-20): MULTIPLY AND ADD (MAER, X'B32E';
//! MADR, X'B33E'; MAE, X'ED2E'; MAD, X'ED3E') and MULTIPLY AND SUBTRACT
//! (MSER, X'B32F'; MSDR, X'B33F'; MSE, X'ED2F'; MSD, X'ED3F').
//!
//! z/Architecture's HFP-unnormalized-extensions facility (SA22-7832-12,
//! pp. 18-20 to 18-23): MULTIPLY AND ADD UNNORMALIZED (MAYLR, X'B338';
//! MAYR, X'B33A'; MAYHR, X'B33C'; MAYL, X'ED38'; MAY, X'ED3A'; MAYH,
//! X'ED3C') and MULTIPLY UNNORMALIZED (MYLR, X'B339'; MYR, X'B33B';
//! MYHR, X'B33D'; MYL, X'ED39'; MY, X'ED3B'; MYH, X'ED3D').
//!
//! What they compute is in `ferrite_arch::hfp`; here are the operands,
//! the result's place and the exceptions.

use ferrite_arch::hfp::{self, Exponent};
use ferrite_mem::MainStorage;

use crate::cpu::{Cpu, Exec, ProgramException as P, exc};
use crate::float::Format;
use crate::psw::Psw;

impl Cpu {
    /// The eight instructions: "The third operand is multiplied by the
    /// second operand, and then the first operand is added to or
    /// subtracted from the product. The sum or difference is placed at
    /// the first-operand location."
    ///
    /// The register forms have R1 in bits 16-19, R3 in bits 24-27 and
    /// R2 in bits 28-31; bits 20-23 are ignored. The storage forms have
    /// R3 in bits 8-11, the second operand's address as an RX
    /// instruction has it, R1 in bits 32-35, and the operation code's
    /// second part in the sixth byte; bits 36-39 are ignored. In the
    /// code's second part, bit 3 is the long format and bit 7 the
    /// subtraction.
    ///
    /// The operands are short or long, so any register holds one
    /// ([`Cpu::fp_registers`]); a short result leaves its register's
    /// right half. The condition code stays.
    ///
    /// The result's exponent alone is judged. Overflow: the result with
    /// a characteristic 128 too small is placed, then the
    /// HFP-exponent-overflow exception. Underflow: with the PSW's mask
    /// bit, the result with a characteristic 128 too large and the
    /// HFP-exponent-underflow exception; without it, "the operation is
    /// completed by making the result a positive true zero". There is
    /// no HFP-significance exception (programming note 2).
    pub(crate) fn multiply_add(&mut self, mem: &MainStorage, insn: &[u8; 6]) -> Exec {
        let storage = insn[0] == 0xED;
        let code = if storage { insn[5] } else { insn[1] };
        let (long, subtract) = (code & 0x10 != 0, code & 0x01 != 0);
        let format = if long { Format::Long } else { Format::Short };
        let (r1, r3, second) = if storage {
            let (r1, r3) = (usize::from(insn[4] >> 4), usize::from(insn[1] >> 4));
            // The registers before the operand in storage, as for every
            // floating-point instruction.
            self.fp_registers([(r1, format), (r3, format)])?;
            let address = self.effective(
                usize::from(insn[1] & 0xF),
                usize::from(insn[2] >> 4),
                u32::from(insn[2] & 0xF) << 8 | u32::from(insn[3]),
            );
            let second = if long {
                self.fetch_be::<8>(mem, address)?
            } else {
                self.fetch_be::<4>(mem, address)? << 32
            };
            (r1, r3, second)
        } else {
            let (r1, r3, r2) = (
                usize::from(insn[2] >> 4),
                usize::from(insn[3] >> 4),
                usize::from(insn[3] & 0xF),
            );
            self.fp_registers([(r1, format), (r3, format), (r2, format)])?;
            (r1, r3, self.fp_reg(r2))
        };
        let (first, third) = (self.fp_reg(r1), self.fp_reg(r3));
        // The result as the register gets it, the same with a true zero
        // in the result's place, and where the exponent lies.
        let (result, zero, exponent) = if long {
            let (result, exponent) = if subtract {
                hfp::multiply_subtract_long(first, second, third)
            } else {
                hfp::multiply_add_long(first, second, third)
            };
            (result, 0, exponent)
        } else {
            let (a, b, c) = (
                (first >> 32) as u32,
                (second >> 32) as u32,
                (third >> 32) as u32,
            );
            let (result, exponent) = if subtract {
                hfp::multiply_subtract_short(a, b, c)
            } else {
                hfp::multiply_add_short(a, b, c)
            };
            let right = first & 0xFFFF_FFFF;
            (right | u64::from(result) << 32, right, exponent)
        };
        match exponent {
            Exponent::InRange => {
                self.set_fp_reg(r1, result);
                Ok(())
            }
            Exponent::Overflow => {
                self.set_fp_reg(r1, result);
                Err(exc(P::ExponentOverflow))
            }
            Exponent::Underflow if self.psw.program_mask & Psw::EXPONENT_UNDERFLOW != 0 => {
                self.set_fp_reg(r1, result);
                Err(exc(P::ExponentUnderflow))
            }
            Exponent::Underflow => {
                self.set_fp_reg(r1, zero);
                Ok(())
            }
        }
    }

    /// The twelve instructions without normalization: the product of
    /// the second and the third operand, long numbers both, with all
    /// its 28 digits, and for MULTIPLY AND ADD UNNORMALIZED the first
    /// operand added to it; "all (or a part) of the intermediate
    /// extended result is placed in the floating-point-register pair
    /// (or floating-point register) designated by the R1 field".
    ///
    /// The fields are those of [`Cpu::multiply_add`]. In the code's
    /// second part, bit 7 is the multiplication alone, and bits 5 and 6
    /// say what is placed: B'00' the low-order part, B'01' both parts,
    /// B'10' the high-order part.
    ///
    /// Both parts: for MY and MYR "the R1 field ... must designate a
    /// valid floating-point-register pair. Otherwise, a specification
    /// exception is recognized"; for MAY and MAYR "the R1 field may
    /// designate either the lower-numbered or higher-numbered register
    /// of a floating-point-register pair", and there is no
    /// specification exception. The pair gets the high-order part in
    /// its lower-numbered register, as every extended result (p. 18-4),
    /// while the first operand is "in the floating-point register
    /// designated by the R1 field", which may be the other one. A
    /// pair's registers are additional ones both or neither, so the R1
    /// field alone decides the data exception.
    ///
    /// There is no exponent overflow, underflow or significance
    /// ("characteristics of the intermediate extended result
    /// wrap-around modulo 128 and no exception is reported"), and the
    /// condition code stays.
    pub(crate) fn multiply_unnormalized(&mut self, mem: &MainStorage, insn: &[u8; 6]) -> Exec {
        let storage = insn[0] == 0xED;
        let code = if storage { insn[5] } else { insn[1] };
        let (add, both, high) = (code & 0x01 == 0, code & 0x06 == 0x02, code & 0x04 != 0);
        let pair = if both && !add {
            Format::Extended
        } else {
            Format::Long
        };
        let (r1, r3, second) = if storage {
            let (r1, r3) = (usize::from(insn[4] >> 4), usize::from(insn[1] >> 4));
            self.fp_registers([(r1, pair), (r3, Format::Long)])?;
            let address = self.effective(
                usize::from(insn[1] & 0xF),
                usize::from(insn[2] >> 4),
                u32::from(insn[2] & 0xF) << 8 | u32::from(insn[3]),
            );
            (r1, r3, self.fetch_be::<8>(mem, address)?)
        } else {
            let (r1, r3, r2) = (
                usize::from(insn[2] >> 4),
                usize::from(insn[3] >> 4),
                usize::from(insn[3] & 0xF),
            );
            self.fp_registers([(r1, pair), (r3, Format::Long), (r2, Format::Long)])?;
            (r1, r3, self.fp_reg(r2))
        };
        let third = self.fp_reg(r3);
        let (high_order, low_order) = if add {
            hfp::multiply_add_unnormalized(self.fp_reg(r1), second, third)
        } else {
            hfp::multiply_unnormalized(second, third)
        };
        if both {
            self.set_fp_reg(r1 & !0x2, high_order);
            self.set_fp_reg(r1 | 0x2, low_order);
        } else if high {
            self.set_fp_reg(r1, high_order);
        } else {
            self.set_fp_reg(r1, low_order);
        }
        Ok(())
    }
}
