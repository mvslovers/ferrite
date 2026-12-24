//! z/Architecture's extended-translation facility 3 and its
//! parsing-enhancement facility on an S/370: the decoding, the
//! registers and how much one execution processes. What the
//! instructions do is in `ferrite_arch::etf3`; the definitions are
//! SA22-7832-12's.
//!
//! - `extended-translation-3`: CU24 (X'B9B1'), CU42 (X'B9B3'), CU41
//!   (X'B9B2') and CU14 (X'B9B0') (pp. 7-230 to 7-251), SRSTU (X'B9BE')
//!   (pp. 7-374, 7-375) and TRTR (X'D0') (p. 7-415).
//! - `parsing-enhancement`: TRTE (X'B9BF') and TRTRE (X'B9BD')
//!   (pp. 7-410 to 7-414).
//!
//! The ETF3-enhancement facility, which would give CU24 and CU14 a
//! check of well-formedness by their M3 field, is not in the catalogue:
//! Hercules has not got it in S/370 mode (measured), and without it
//! "the M3 field is ignored" (pp. 7-232, 7-248).
//!
//! The registers have 32 bits and the addresses 24: a length is a whole
//! register, an address its bits 8-31, and an address that is placed in
//! a register has zeros in bits 0-7, which the manual says for SRSTU
//! and leaves open for the others.
//!
//! **Model choices, as on the oracle**. How much one execution
//! processes before it ends with condition code 3: a conversion ends
//! when 4096 bytes of its second operand are processed, also when the
//! operand ends with them; SRSTU after 4096 characters; TRTE and TRTRE
//! when the next character is in another block of 2K bytes than the one
//! before. Which accesses beyond the bytes processed are checked: the
//! whole function-code table of TRTE and TRTRE, of the size that the M3
//! field gives it, and TRTR's 256 bytes, before the first operand is
//! looked at ("access exceptions for any byte of the function-code
//! table ... may be recognized, even if not all bytes are used", p.
//! 7-413); and for CU14 the first byte of each operand that has one,
//! the first operand's for the store, before anything is converted. A
//! low surrogate alone is converted by all four conversions, the first
//! of the two behaviours that the manual offers.
//!
//! **An access exception after characters were converted** is treated
//! as for CUUTF and CUTFU (`crate::x370::strings`): the conversions are
//! not interruptible, so an exception that nullifies or suppresses must
//! leave the registers and the first operand as they were, and the
//! execution ends before the character whose access fails, with
//! condition code 3; an exception that terminates is taken at once,
//! with the registers after the characters converted, as on the oracle.
//! The others store nothing and place their registers at the end only.

use ferrite_arch::etf3::{self, Conversion, Parsing};
use ferrite_arch::strings::Operand;
use ferrite_mem::MainStorage;

use super::MODE;
use super::strings::{Operands, to_end};
use crate::compare::Used;
use crate::cpu::{ADDR_MASK, Cpu, Exec, ProgramException as P, exc};

/// The bytes of the second operand after which a conversion ends an
/// execution.
const CONVERT_BYTES: u64 = 4096;

/// The characters that one execution of SRSTU examines at most ("the
/// CPU-determined number is at least 256", p. 7-374).
const SEARCH_CHARACTERS: u64 = 4096;

/// The blocks at whose ends TRTE and TRTRE end an execution, and by
/// which a table's bytes are checked.
const BLOCK: u32 = 0x800;

impl Cpu {
    /// The instructions of this module with the operation code X'B9':
    /// R1 in bits 24-27, R2 in bits 28-31, and for TRTE and TRTRE the
    /// M3 field in bits 16-19. The caller has found the instruction in
    /// the catalogue and its facility installed.
    pub(crate) fn extended_translation_3(&mut self, mem: &MainStorage, insn: &[u8; 6]) -> Exec {
        let (r1, r2) = (usize::from(insn[3] >> 4), usize::from(insn[3] & 0xF));
        match insn[1] {
            0xB0 => self.convert_utf(mem, Conversion::Utf8ToUtf32, r1, r2),
            0xB1 => self.convert_utf(mem, Conversion::Utf16ToUtf32, r1, r2),
            0xB2 => self.convert_utf(mem, Conversion::Utf32ToUtf8, r1, r2),
            0xB3 => self.convert_utf(mem, Conversion::Utf32ToUtf16, r1, r2),
            0xBE => self.search_string_unicode(mem, r1, r2),
            0xBD | 0xBF => self.translate_and_test_extended(mem, insn, r1, r2),
            _ => unreachable!("not an instruction of this module"),
        }
    }

    /// CU24, CU42, CU41 and CU14: R1 and R2 are pairs of registers with
    /// an address and a length, and "must designate an even-numbered
    /// register". The M3 field of CU24 and CU14 is ignored. The
    /// registers follow each character that is converted; when none is
    /// converted they stay. "When the length of an operand is zero, no
    /// access exceptions are recognized for that operand."
    fn convert_utf(&mut self, mem: &MainStorage, kind: Conversion, r1: usize, r2: usize) -> Exec {
        if (r1 | r2) & 1 != 0 {
            return Err(exc(P::Specification));
        }
        let (mut first, mut second) = (self.long_operand(r1), self.long_operand(r2));
        // CU14 accesses the first byte of each operand that has one
        // before it looks at anything, the second operand's and then the
        // first's for the store: the block is changed for its storage
        // key, and it is an alteration for PER, also when nothing is
        // converted ("a store access that does not change the contents
        // of storage may or may not set the change bit to one",
        // p. 3-20).
        if kind == Conversion::Utf8ToUtf32 {
            if second.length != 0 {
                self.fetch_byte(mem, second.address as u32)?;
            }
            if first.length != 0 {
                self.operand(mem, first.address as u32, 1, Used::Store)?;
                self.per_stored.set(true);
            }
        }
        let mut converted = false;
        let mut processed = 0;
        let end = loop {
            let mut s = Operands { cpu: self, mem };
            match etf3::convert_utf(&mut s, kind, first, second, 1, MODE) {
                Ok(e) if e.cc == 3 => {
                    processed += second.length - e.other.length;
                    (first, second) = (e.first, e.other);
                    converted = true;
                    if processed >= CONVERT_BYTES {
                        break Ok(3);
                    }
                }
                Ok(e) => break Ok(e.cc),
                // An access for a later character failed: the execution
                // ends before it with condition code 3, unless the
                // exception terminates the operation.
                Err(stop) => {
                    if !converted || self.access_terminates(stop) {
                        break Err(stop);
                    }
                    break Ok(3);
                }
            }
        };
        if converted {
            self.set_long_operand(r1, first);
            self.set_long_operand(r2, second);
        }
        self.psw.cc = end?;
        Ok(())
    }

    /// SRSTU: R2 has the address of the second operand's first
    /// character, R1 that of the first character after it, or one less.
    /// The character searched for is in bits 16-31 of general register
    /// 0, whose bits 0-15 "must contain all zeros; otherwise, a
    /// specification exception is recognized". R1 or R2 may be 0: then
    /// register 0 is an address too.
    fn search_string_unicode(&mut self, mem: &MainStorage, r1: usize, r2: usize) -> Exec {
        if self.gpr[0] & 0xFFFF_0000 != 0 {
            return Err(exc(P::Specification));
        }
        let character = self.gpr[0] as u16;
        let (end, start) = (u64::from(self.gpr[r1]), u64::from(self.gpr[r2]));
        let mut s = Operands { cpu: self, mem };
        let e =
            etf3::search_string_unicode(&mut s, end, start, character, SEARCH_CHARACTERS, MODE)?;
        if let Some(a) = e.first {
            self.gpr[r1] = a as u32;
        }
        if let Some(a) = e.second {
            self.gpr[r2] = a as u32;
        }
        self.psw.cc = e.cc;
        Ok(())
    }

    /// The access checks of a fetch for every byte of a table of `len`
    /// bytes at `addr`, block by block, with the reference bits set.
    fn check_table(&self, mem: &MainStorage, addr: u32, len: u32) -> Exec {
        let mut done = 0;
        while done < len {
            let at = addr.wrapping_add(done) & ADDR_MASK;
            self.operand(mem, at, 1, Used::Check(false))?;
            done += to_end(at, BLOCK) as u32;
        }
        Ok(())
    }

    /// TRTR, in the SS format with one length: "the first-operand
    /// address designates the rightmost byte of the first operand". A
    /// function byte that is not zero replaces bits 24-31 of general
    /// register 2, and its argument's address bits 8-31 of general
    /// register 1; the other bits of both stay.
    pub(crate) fn translate_and_test_reverse(&mut self, mem: &MainStorage, insn: &[u8; 6]) -> Exec {
        let length = u64::from(insn[1]) + 1;
        let d1 = u32::from(u16::from_be_bytes([insn[2], insn[3]]) & 0xFFF);
        let d2 = u32::from(u16::from_be_bytes([insn[4], insn[5]]) & 0xFFF);
        let first = self.effective(0, usize::from(insn[2] >> 4), d1);
        let table = self.effective(0, usize::from(insn[4] >> 4), d2);
        self.check_table(mem, table, 256)?;
        let mut s = Operands { cpu: self, mem };
        let e = etf3::translate_and_test_reverse(
            &mut s,
            u64::from(first),
            length,
            u64::from(table),
            MODE,
        )?;
        if let Some((address, function)) = e.found {
            self.gpr[1] = (self.gpr[1] & !ADDR_MASK) | address as u32;
            self.gpr[2] = (self.gpr[2] & 0xFFFF_FF00) | u32::from(function);
        }
        self.psw.cc = e.cc;
        Ok(())
    }

    /// TRTE (X'B9BF') and TRTRE (X'B9BD'): R1 is a pair of registers
    /// with the address of the first argument character to process, for
    /// TRTRE the rightmost one's, and the first operand's length in
    /// bytes; general register 1 has the function-code table's address,
    /// which "is treated as being on a doubleword boundary": its bits
    /// 29-31 are ignored. Of the M3 field bit 0 is A, argument
    /// characters of two bytes, bit 1 is F, function codes of two
    /// bytes, bit 2 is L, no function code for a character above 255;
    /// bit 3 is ignored. R1 must be even, and with A the length too.
    ///
    /// R2 gets the function code, zero when the operand is exhausted,
    /// and stays at condition code 3. Where R2 is R1 or R1 + 1, "the
    /// updated first-operand address" or length "is placed in the
    /// register": the length is placed after the function code, and
    /// the address instead of it. A first operand of length zero
    /// accesses nothing, the table neither.
    fn translate_and_test_extended(
        &mut self,
        mem: &MainStorage,
        insn: &[u8; 6],
        r1: usize,
        r2: usize,
    ) -> Exec {
        let m3 = insn[2] >> 4;
        let kind = Parsing {
            two_byte_arguments: m3 & 0x8 != 0,
            two_byte_codes: m3 & 0x4 != 0,
            limit_arguments: m3 & 0x2 != 0,
            reverse: insn[1] == 0xBD,
        };
        let length = self.gpr[r1 | 1];
        if r1 & 1 != 0 || (kind.two_byte_arguments && length & 1 != 0) {
            return Err(exc(P::Specification));
        }
        let operand = Operand {
            address: u64::from(self.gpr[r1] & ADDR_MASK),
            length: u64::from(length),
        };
        let table = self.gpr[1] & ADDR_MASK & !0x7;
        // The characters whose first bytes are in the block of the
        // first one's: to the block's end, or down to its beginning.
        let at = operand.address as u32;
        let size = kind.argument_bytes();
        let limit = if kind.reverse {
            u64::from(at & (BLOCK - 1)) / size + 1
        } else {
            to_end(at, BLOCK).div_ceil(size)
        };
        if length != 0 {
            self.check_table(mem, table, kind.table_bytes() as u32)?;
        }
        let mut s = Operands { cpu: self, mem };
        let e = etf3::translate_and_test_extended(
            &mut s,
            kind,
            operand,
            u64::from(table),
            limit,
            MODE,
        )?;
        if e.cc != 3 && r2 != r1 {
            self.gpr[r2] = u32::from(e.code);
        }
        if length != 0 {
            self.gpr[r1] = e.operand.address as u32;
            self.gpr[r1 + 1] = e.operand.length as u32;
        }
        self.psw.cc = e.cc;
        Ok(())
    }
}
