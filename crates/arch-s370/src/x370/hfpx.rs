//! ESA/390's HFP-extensions facility on an S/370 (SA22-7201-08,
//! chapter 18; SA22-7832-12, pp. 18-10 to 18-24): 26 instructions
//! that complete the hexadecimal floating point with the extended
//! format and with conversions.
//!
//! With registers (RRE; R1 in bits 24-27, R2 in bits 28-31, bits 16-23
//! ignored): LPXR (X'B360'), LNXR (X'B361'), LTXR (X'B362'), LCXR
//! (X'B363'), LEXR (X'B366'), FIXR (X'B367'), CXR (X'B369'), LDER
//! (X'B324'), LXDR (X'B325'), LXER (X'B326'), SQXR (X'B336'), MEER
//! (X'B337'), FIER (X'B377'), FIDR (X'B37F'), CEFR (X'B3B4'), CDFR
//! (X'B3B5') and CXFR (X'B3B6'), and with a modifier M3 in bits 16-19
//! (RRF) CFER (X'B3B8'), CFDR (X'B3B9') and CFXR (X'B3BA'). With the
//! second operand in storage (RXE; R1, X2, B2 and D2 as an RX
//! instruction has them, bits 32-39 ignored, the operation code's
//! second part in the sixth byte): LDE (X'ED24'), LXD (X'ED25'), LXE
//! (X'ED26'), SQE (X'ED34'), SQD (X'ED35') and MEE (X'ED37').
//!
//! What they compute is in `ferrite_arch::hfpx`; here are the
//! operands, the result's place and the exceptions.

use ferrite_arch::hfp::{self, Exponent};
use ferrite_arch::hfpx::{self, Extended, Rounding};
use ferrite_mem::MainStorage;

use crate::cpu::{Cpu, Exec, ProgramException as P, exc};
use crate::float::Format;
use crate::psw::Psw;

impl Cpu {
    /// The extended number in the register pair of `r`.
    fn fp_pair(&self, r: usize) -> Extended {
        (self.fp_reg(r), self.fp_reg(r + 2))
    }

    /// Places an extended result in the register pair of `r`.
    fn set_fp_pair(&mut self, r: usize, x: Extended) {
        self.set_fp_reg(r, x.0);
        self.set_fp_reg(r + 2, x.1);
    }

    /// The short number in register `r`, its left half.
    fn fp_short(&self, r: usize) -> u32 {
        (self.fp_reg(r) >> 32) as u32
    }

    /// Places a short result: "the result replaces the leftmost 32 bits
    /// of the target register, and the rightmost 32 bit positions of
    /// the target register remain unchanged".
    fn set_fp_short(&mut self, r: usize, x: u32) {
        self.set_fp_reg(r, self.fp_reg(r) & 0xFFFF_FFFF | u64::from(x) << 32);
    }

    /// Completes MEER and MEE: an exponent overflow places the result
    /// with a characteristic 128 too small and interrupts; an exponent
    /// underflow does the like with the PSW's mask bit, and makes the
    /// result a positive true zero without it.
    fn place_short_product(&mut self, r1: usize, (product, exponent): (u32, Exponent)) -> Exec {
        match exponent {
            Exponent::InRange => self.set_fp_short(r1, product),
            Exponent::Overflow => {
                self.set_fp_short(r1, product);
                return Err(exc(P::ExponentOverflow));
            }
            Exponent::Underflow if self.psw.program_mask & Psw::EXPONENT_UNDERFLOW != 0 => {
                self.set_fp_short(r1, product);
                return Err(exc(P::ExponentUnderflow));
            }
            Exponent::Underflow => self.set_fp_short(r1, 0),
        }
        Ok(())
    }

    /// The seventeen with two registers and the three with a modifier.
    ///
    /// An extended operand or result is in a register pair, which its
    /// field names by the lower-numbered register: "the R fields must
    /// designate valid floating-point-register pairs; otherwise, a
    /// specification exception is recognized". The registers are
    /// checked by [`Cpu::fp_registers`], the pair before the
    /// AFP-register-control bit. Of CONVERT FROM FIXED the second
    /// operand, and of CONVERT TO FIXED the first, is a general
    /// register of 32 bits.
    ///
    /// The condition code is set by the four that load with a sign, by
    /// CXR and by CONVERT TO FIXED; it stays for the others.
    pub(crate) fn hfp_extensions_rr(&mut self, insn: &[u8; 6]) -> Exec {
        use Format::{Extended as X, Long as D, Short as E};
        let (r1, r2) = (usize::from(insn[3] >> 4), usize::from(insn[3] & 0xF));
        match insn[1] {
            // LPXR, LNXR, LTXR, LCXR.
            code @ 0x60..=0x63 => {
                self.fp_registers([(r1, X), (r2, X)])?;
                let x = self.fp_pair(r2);
                let (result, cc) = match code {
                    0x60 => hfpx::load_positive_extended(x),
                    0x61 => hfpx::load_negative_extended(x),
                    0x62 => hfpx::load_and_test_extended(x),
                    _ => hfpx::load_complement_extended(x),
                };
                self.set_fp_pair(r1, result);
                self.psw.cc = cc;
            }
            // LEXR: the result is placed, then the overflow.
            0x66 => {
                self.fp_registers([(r1, E), (r2, X)])?;
                let (result, exponent) = hfpx::load_rounded_extended_to_short(self.fp_pair(r2));
                self.set_fp_short(r1, result);
                if exponent == Exponent::Overflow {
                    return Err(exc(P::ExponentOverflow));
                }
            }
            // FIXR, FIER, FIDR.
            0x67 => {
                self.fp_registers([(r1, X), (r2, X)])?;
                self.set_fp_pair(r1, hfpx::load_fp_integer_extended(self.fp_pair(r2)));
            }
            0x77 => {
                self.fp_registers([(r1, E), (r2, E)])?;
                self.set_fp_short(r1, hfpx::load_fp_integer_short(self.fp_short(r2)));
            }
            0x7F => {
                self.fp_registers([(r1, D), (r2, D)])?;
                self.set_fp_reg(r1, hfpx::load_fp_integer_long(self.fp_reg(r2)));
            }
            // CXR.
            0x69 => {
                self.fp_registers([(r1, X), (r2, X)])?;
                self.psw.cc = hfpx::compare_extended(self.fp_pair(r1), self.fp_pair(r2));
            }
            // LDER, LXDR, LXER.
            0x24 => {
                self.fp_registers([(r1, D), (r2, E)])?;
                self.set_fp_reg(r1, hfpx::load_lengthened_short_to_long(self.fp_short(r2)));
            }
            0x25 => {
                self.fp_registers([(r1, X), (r2, D)])?;
                self.set_fp_pair(r1, hfpx::load_lengthened_long_to_extended(self.fp_reg(r2)));
            }
            0x26 => {
                self.fp_registers([(r1, X), (r2, E)])?;
                self.set_fp_pair(
                    r1,
                    hfpx::load_lengthened_short_to_extended(self.fp_short(r2)),
                );
            }
            // SQXR: an operand less than zero is the HFP-square-root
            // exception, which suppresses the operation.
            0x36 => {
                self.fp_registers([(r1, X), (r2, X)])?;
                let root =
                    hfpx::square_root_extended(self.fp_pair(r2)).ok_or(exc(P::SquareRoot))?;
                self.set_fp_pair(r1, root);
            }
            // MEER.
            0x37 => {
                self.fp_registers([(r1, E), (r2, E)])?;
                let product = hfpx::multiply_short(self.fp_short(r1), self.fp_short(r2));
                self.place_short_product(r1, product)?;
            }
            // CEFR, CDFR, CXFR: "a 32-bit signed binary integer that is
            // located in the general register designated by R2".
            0xB4 => {
                self.fp_registers([(r1, E)])?;
                self.set_fp_short(r1, hfpx::convert_from_fixed_short(self.gpr[r2] as i32));
            }
            0xB5 => {
                self.fp_registers([(r1, D)])?;
                self.set_fp_reg(r1, hfpx::convert_from_fixed_long(self.gpr[r2] as i32));
            }
            0xB6 => {
                self.fp_registers([(r1, X)])?;
                self.set_fp_pair(r1, hfpx::convert_from_fixed_extended(self.gpr[r2] as i32));
            }
            // CFER, CFDR, CFXR: "the M3 field must designate a valid
            // modifier; otherwise, a specification exception is
            // recognized", before the registers; bits 20-23 are
            // ignored.
            code => {
                let rounding = Rounding::of_modifier(insn[2] >> 4).ok_or(exc(P::Specification))?;
                let (value, cc) = match code {
                    0xB8 => {
                        self.fp_registers([(r2, E)])?;
                        hfpx::convert_to_fixed_short(self.fp_short(r2), rounding)
                    }
                    0xB9 => {
                        self.fp_registers([(r2, D)])?;
                        hfpx::convert_to_fixed_long(self.fp_reg(r2), rounding)
                    }
                    _ => {
                        self.fp_registers([(r2, X)])?;
                        hfpx::convert_to_fixed_extended(self.fp_pair(r2), rounding)
                    }
                };
                self.gpr[r1] = value as u32;
                self.psw.cc = cc;
            }
        }
        Ok(())
    }

    /// The six with the second operand in storage: LDE, LXD, LXE, SQE,
    /// SQD and MEE. The register is checked before the operand is
    /// reached; the operand needs no boundary. The condition code
    /// stays.
    pub(crate) fn hfp_extensions_rx(&mut self, mem: &MainStorage, insn: &[u8; 6]) -> Exec {
        use Format::{Extended as X, Long as D, Short as E};
        let r1 = usize::from(insn[1] >> 4);
        let code = insn[5];
        self.fp_registers([(
            r1,
            match code {
                0x25 | 0x26 => X,
                0x24 | 0x35 => D,
                _ => E,
            },
        )])?;
        let address = self.effective(
            usize::from(insn[1] & 0xF),
            usize::from(insn[2] >> 4),
            u32::from(insn[2] & 0xF) << 8 | u32::from(insn[3]),
        );
        // A long operand of LXD and SQD, a short one of the others.
        let operand = if matches!(code, 0x25 | 0x35) {
            self.fetch_be::<8>(mem, address)?
        } else {
            self.fetch_be::<4>(mem, address)?
        };
        let short = operand as u32;
        match code {
            0x24 => self.set_fp_reg(r1, hfpx::load_lengthened_short_to_long(short)),
            0x25 => self.set_fp_pair(r1, hfpx::load_lengthened_long_to_extended(operand)),
            0x26 => self.set_fp_pair(r1, hfpx::load_lengthened_short_to_extended(short)),
            0x34 => {
                let root = hfp::square_root_short(short).ok_or(exc(P::SquareRoot))?;
                self.set_fp_short(r1, root);
            }
            0x35 => {
                let root = hfp::square_root_long(operand).ok_or(exc(P::SquareRoot))?;
                self.set_fp_reg(r1, root);
            }
            _ => {
                let product = hfpx::multiply_short(self.fp_short(r1), short);
                self.place_short_product(r1, product)?;
            }
        }
        Ok(())
    }
}
