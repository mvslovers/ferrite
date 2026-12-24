//! Extended-translation facility 2 of ESA/390 on an S/370: the
//! decoding, the registers and how much one execution processes. What
//! the instructions do is in `ferrite_arch::strings` and
//! `ferrite_arch::decimal`; the definitions are ESA/390's own
//! (SA22-7201-08).
//!
//! - TROO (X'B993'), TROT (X'B992'), TRTO (X'B991') and TRTT (X'B990')
//!   (pp. 7-134 to 7-138), with z/Architecture's ETF2-enhancement
//!   facility where it is installed (SA22-7832-12, pp. 7-418 to 7-422).
//! - MVCLU (X'EB8E') and CLCLU (X'EB8F') (pp. 7-90 and 7-47).
//! - PKA (X'E9'), PKU (X'E1'), UNPKA (X'EA') and UNPKU (X'E2')
//!   (pp. 7-101 to 7-103 and 7-139 to 7-141).
//! - TP (X'EBC0') (p. 8-14).
//!
//! **Model choices, as on the oracle**. The manual leaves to the CPU
//! how many characters one execution of a translate, of MVCLU or of
//! CLCLU processes before it ends with condition code 3: here, as on
//! Hercules, an execution ends where an operand's address comes to a
//! multiple of 4K bytes. It also leaves open bits 0-7 of an address
//! register (zeros here whenever an instruction places an address) and
//! whether registers are placed when nothing was processed (they are
//! not).
//!
//! **An access exception after characters were processed.** None of
//! these instructions is interruptible: "each execution is considered
//! the execution of one unit of operation" (SA22-7201-08, p. 5-19). An
//! exception that nullifies or suppresses must then leave the registers
//! and the first operand as they were (p. 5-17), so a translate and
//! MVCLU end before the character whose access fails, with condition
//! code 3, and the exception is recognized when that character is the
//! first of an execution ([`Cpu::access_terminates`]). An exception that
//! terminates leaves what was due to be changed unpredictable
//! (GA22-7000-10, p. 5-9): there Ferrite does as Hercules does, the
//! interruption at once with the registers advanced, for a translate
//! with condition code 3 in the old PSW, for MVCLU with the condition
//! code as it was.

use std::sync::LazyLock;

use ferrite_arch::decimal;
use ferrite_arch::strings::{
    self, Operand, Stopped, Translation, TranslationEnd, compare_logical_long_unicode,
    move_long_unicode,
};
use ferrite_mem::MainStorage;

use super::MODE;
use super::strings::{Operands, to_end};
use crate::cpu::{Cpu, Exec, ProgramException as P, exc};

/// The index of `etf2-enhancement` in the facility catalogue.
static ETF2_ENHANCEMENT: LazyLock<Option<u8>> = LazyLock::new(|| {
    crate::S370_FACILITIES
        .iter()
        .find(|f| f.id == "etf2-enhancement")
        .map(|f| f.index)
});

/// The addresses at whose multiples the translates, MVCLU and CLCLU end
/// an execution.
const BLOCK: u32 = 0x1000;

/// The characters of `size` bytes from `address` until an address is a
/// multiple of [`BLOCK`]: an operand of two-byte characters at an odd
/// address never comes to one.
const fn characters_to_block(address: u32, size: u64) -> u64 {
    let bytes = to_end(address, BLOCK);
    if bytes.is_multiple_of(size) {
        bytes / size
    } else {
        u64::MAX
    }
}

impl Cpu {
    /// TROO (X'B993'), TROT (X'B992'), TRTO (X'B991') and TRTT (X'B990'),
    /// in the RRE format: R1 is a pair of registers with the first
    /// operand's address and the second operand's length in bytes, R2
    /// has the second operand's address, general register 1 the table's,
    /// and general register 0 the test character. A second operand of
    /// length zero accesses nothing, and the registers stay.
    ///
    /// With the ETF2-enhancement facility bit 19 of the instruction, the
    /// C bit of the M3 field, bypasses the comparison with the test
    /// character, and every table is on a doubleword boundary; without
    /// it the field is ignored, and the tables of TRTO and TRTT are on a
    /// boundary of 4K bytes.
    pub(crate) fn translate_characters(&mut self, mem: &MainStorage, insn: &[u8; 6]) -> Exec {
        let (r1, r2) = (usize::from(insn[3] >> 4), usize::from(insn[3] & 0xF));
        let kind = Translation {
            from_two: insn[1] & 0x02 == 0,
            to_two: insn[1] & 0x01 == 0,
        };
        let length = self.gpr[r1 | 1];
        if r1 & 1 != 0 || (kind.from_two && length & 1 != 0) {
            return Err(exc(P::Specification));
        }
        let enhanced = ETF2_ENHANCEMENT.is_some_and(|i| self.facilities.contains(i));
        let ignored = if kind.from_two && !enhanced {
            0xFFF
        } else {
            0x7
        };
        let table = self.gpr[1] & !ignored;
        let test = if enhanced && insn[2] & 0x10 != 0 {
            None
        } else if kind.to_two {
            Some(self.gpr[0] as u16)
        } else {
            Some(u16::from(self.gpr[0] as u8))
        };
        // The addresses are bits 8-31 of the registers: what the
        // translation makes of them.
        let (a1, a2) = (self.gpr[r1], self.gpr[r2]);
        let limit = characters_to_block(a1, kind.function_bytes())
            .min(characters_to_block(a2, kind.argument_bytes()));
        let second = Operand {
            address: u64::from(a2),
            length: u64::from(length),
        };
        let mut s = Operands { cpu: self, mem };
        let end = strings::translate_characters(
            &mut s,
            kind,
            u64::from(a1),
            second,
            u64::from(table),
            test,
            limit,
            MODE,
        );
        let place = |cpu: &mut Self, e: TranslationEnd| {
            if e.characters != 0 {
                cpu.gpr[r1] = e.first as u32;
                cpu.gpr[r1 + 1] = e.second.length as u32;
                cpu.gpr[r2] = e.second.address as u32;
            }
        };
        let e = match end {
            Ok(e) => e,
            // An access failed after characters were translated: the
            // execution ends before that character with condition code
            // 3. An exception that terminates the operation is taken at
            // once, with the registers and the condition code as that
            // end would leave them.
            Err(Stopped {
                fault,
                before: Some(e),
            }) => {
                if self.access_terminates(fault) {
                    place(self, e);
                    self.psw.cc = 3;
                    return Err(fault);
                }
                e
            }
            Err(stopped) => return Err(stopped.fault),
        };
        place(self, e);
        self.psw.cc = e.cc;
        Ok(())
    }

    /// MVCLU (X'EB8E') and CLCLU (X'EB8F'), in the RSY format: R1 and R3
    /// are pairs of registers with an address and a length in bytes, an
    /// even number, and the second-operand address is not one: its bits
    /// 16-31 are the padding character.
    pub(crate) fn long_unicode(&mut self, mem: &MainStorage, insn: &[u8; 6]) -> Exec {
        let (r1, r3) = (usize::from(insn[1] >> 4), usize::from(insn[1] & 0xF));
        if (r1 | r3) & 1 != 0 {
            return Err(exc(P::Specification));
        }
        let (first, third) = (self.long_operand(r1), self.long_operand(r3));
        if (first.length | third.length) & 1 != 0 {
            return Err(exc(P::Specification));
        }
        let pad = self.long_effective(0, insn) as u16;
        let (a1, a3) = (first.address as u32, third.address as u32);
        // A character that the block's end divides is processed.
        let limit = to_end(a1, BLOCK).min(to_end(a3, BLOCK)).div_ceil(2);
        let mut s = Operands { cpu: self, mem };
        let e = if insn[5] == 0x8F {
            compare_logical_long_unicode(&mut s, first, third, pad, limit, MODE)?
        } else {
            // Nothing to store: the lengths are compared, and the
            // registers stay.
            if first.length == 0 {
                self.psw.cc = u8::from(third.length != 0);
                return Ok(());
            }
            match move_long_unicode(&mut s, first, third, pad, limit, MODE) {
                Ok(e) => e,
                // An access failed after characters were moved: the
                // execution ends before that character with condition
                // code 3. An exception that terminates the operation is
                // taken at once, with the registers as that end would
                // leave them and the condition code as it was.
                Err(Stopped {
                    fault,
                    before: Some(e),
                }) => {
                    if self.access_terminates(fault) {
                        self.set_long_operand(r1, e.first);
                        self.set_long_operand(r3, e.other);
                        return Err(fault);
                    }
                    e
                }
                Err(stopped) => return Err(stopped.fault),
            }
        };
        self.set_long_operand(r1, e.first);
        self.set_long_operand(r3, e.other);
        self.psw.cc = e.cc;
        Ok(())
    }

    /// PKA (X'E9') and PKU (X'E1'), UNPKA (X'EA') and UNPKU (X'E2'), in
    /// the SS format with one length field of eight bits: the length of
    /// the operand that is not the packed number, which has 16 bytes.
    /// The length is at most 32 bytes, for the Unicode forms 64 bytes
    /// and an even number.
    pub(crate) fn pack_unpack(&mut self, mem: &MainStorage, insn: &[u8; 6]) -> Exec {
        let unicode = matches!(insn[0], 0xE1 | 0xE2);
        let l = usize::from(insn[1]);
        if l > if unicode { 63 } else { 31 } || (unicode && l & 1 == 0) {
            return Err(exc(P::Specification));
        }
        let address = |b: u8, d: u8| {
            self.effective(
                0,
                usize::from(b >> 4),
                u32::from(b & 0xF) << 8 | u32::from(d),
            )
        };
        let (a1, a2) = (address(insn[2], insn[3]), address(insn[4], insn[5]));
        let mut text = [0u8; 64];
        let text = &mut text[..=l];
        let mut packed = [0u8; 16];
        if matches!(insn[0], 0xE1 | 0xE9) {
            self.fetch(mem, a2, text)?;
            packed = if unicode {
                decimal::pack_unicode(text)
            } else {
                decimal::pack_ascii(text)
            };
            self.store(mem, a1, &packed)
        } else {
            self.fetch(mem, a2, &mut packed)?;
            let cc = if unicode {
                decimal::unpack_unicode(&packed, text)
            } else {
                decimal::unpack_ascii(&packed, text)
            };
            self.store(mem, a1, text)?;
            self.psw.cc = cc;
            Ok(())
        }
    }

    /// TP (X'EBC0'), in the RSL format: the length of the packed operand
    /// is in bits 8-11; bits 12-15 and 32-39 are not assigned.
    pub(crate) fn test_decimal(&mut self, mem: &MainStorage, insn: &[u8; 6]) -> Exec {
        let l = usize::from(insn[1] >> 4);
        let d1 = u32::from(insn[2] & 0xF) << 8 | u32::from(insn[3]);
        let a1 = self.effective(0, usize::from(insn[2] >> 4), d1);
        let mut operand = [0u8; 16];
        self.fetch(mem, a1, &mut operand[..=l])?;
        self.psw.cc = decimal::test_decimal(&operand[..=l]);
        Ok(())
    }
}
