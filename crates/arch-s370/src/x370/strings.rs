//! The instructions beyond S/370 that work through storage operands of
//! any length and end with a condition code when the CPU chooses to:
//! the decoding, the registers and how much one execution processes.
//! What they do is in `ferrite_arch::strings`.
//!
//! - `string-instruction`: CLST (X'B25D'), MVST (X'B255') and SRST
//!   (X'B25E') (SA22-7832-12, pp. 7-165, 7-301, 7-372).
//! - `compare-and-move-extended`: CLCLE (X'A9') and MVCLE (X'A8')
//!   (pp. 7-159, 7-293).
//! - `checksum`: CKSM (X'B241') (p. 7-49).
//! - `extended-translation-1`: TRE (X'B2A5') (p. 7-415), CUUTF (X'B2A6')
//!   and CUTFU (X'B2A7') as ESA/390 defines them, without the M3 field of
//!   z/Architecture (SA22-7201-06, pp. 7-40 to 7-44).
//! - `hercules-cuse`: CUSE (X'B257') of ESA/390 (SA22-7201-08, pp. 7-51
//!   to 7-54), which is interruptible.
//!
//! The registers have 32 bits and the addresses 24: a length is a whole
//! register, an address its bits 8-31, and an address that is placed in
//! a register has zeros in bits 0-7.
//!
//! **Model choices, as on the oracle**. The manuals leave to the CPU how
//! many bytes one execution processes before it ends with condition code
//! 3; Ferrite takes the amounts of Hercules in S/370 mode, so that a
//! program runs alike on both: to the end of a block of 2K bytes for the
//! string instructions, CHECKSUM and TRANSLATE EXTENDED, of both
//! operands' where there are two and at least 256 bytes for CLST and
//! SRST, as the manual asks; 1792 bytes for CLCLE; to the end of 4K
//! bytes of either operand for MVCLE; 4096 characters for the
//! conversions; and for CUSE all that the operands have, as on Hercules
//! with operands of one length, up to the X'1000000' bytes that 24 bits
//! address, which only an operand that wraps round storage comes to.
//! They also leave open the bits 0-7 of an address register (zeros here
//! whenever an instruction places an address), whether registers are
//! placed when nothing was processed (they are not, where the manual
//! does not say that they are), and which accesses beyond the bytes
//! processed are checked: the first byte of the first operand of MVST,
//! TRE and CUTFU for the store before the second operand is looked at,
//! all 256 bytes of TRE's table, and all bytes that one execution of
//! MVCLE moves before it moves one.
//!
//! **An access exception after characters were converted.** None of
//! these instructions is interruptible, and each execution is one unit
//! of operation (SA22-7201-06, p. 5-19), so an exception that nullifies
//! or suppresses must leave the registers and the first operand as they
//! were. CUUTF and CUTFU, which store as they go through as many as
//! 4096 characters, therefore end before the character whose access
//! fails, with condition code 3, and the exception comes with the next
//! execution; an exception that terminates is taken at once, with the
//! registers after the characters converted, as on the oracle
//! ([`Cpu::access_terminates`]; H58). The others stop where a block of
//! 2K bytes ends, check what they store before they store, or store
//! nothing.
//!
//! **An access exception of CUSE.** An interruption places the
//! registers as an end does, the addresses with zeros in bits 0-7. With
//! an access exception they tell of no byte compared when the byte
//! whose access fails is one of the first 4K bytes that the execution
//! compares, or when the exception terminates the operation: the manual
//! allows the first ("access exceptions for the portion of a storage
//! operand to the right of the last byte processed may or may not be
//! recognized", p. 7-53) and leaves the second unpredictable, and
//! Hercules does both. Further on, the manual does not allow it
//! ("access exceptions are not recognized for locations more than 4K
//! bytes beyond the last byte processed"): there the registers are
//! placed after the unequal bytes compared, and the instruction resumes
//! there (H59).
//!
//! PER's storage-alteration event goes with the store accesses
//! (GA22-7000-10, p. 4-19: "whenever storing is considered to take place
//! for purposes of indicating protection exceptions"): for the bytes
//! that MVST, MVCLE and the conversions store; for TRE for all the first
//! operand's bytes that an execution may translate, the test byte and
//! those after it too; and for CUTFU also for the first byte of its
//! first operand when it stores nothing. The last two are as on the
//! oracle, within what the instructions' access rules allow.

use ferrite_arch::strings::{
    self, LongEnd, Operand, Storage, compare_logical_long_extended, compare_logical_string,
    compare_until_substring_equal, convert_unicode_to_utf8, convert_utf8_to_unicode,
    move_long_extended, move_string, search_string,
};
use ferrite_mem::MainStorage;

use super::MODE;
use crate::cpu::{ADDR_MASK, Cpu, Exec, ProgramException as P, Stop, exc};

/// The blocks at whose ends the string instructions, CHECKSUM and
/// TRANSLATE EXTENDED end an execution.
const BLOCK: u32 = 0x800;

/// The blocks at whose ends MOVE LONG EXTENDED ends an execution.
const MOVE_BLOCK: u32 = 0x1000;

/// The least that one execution of CLST and SRST processes when nothing
/// ends it (SA22-7832-12, pp. 7-165, 7-372: "at least 256").
const STRING_LEAST: u64 = 256;

/// The bytes that one execution of CLCLE compares at most.
const COMPARE_LIMIT: u64 = 0x700;

/// The characters that one execution of CUUTF and CUTFU converts at most.
const CONVERT_LIMIT: u32 = 4096;

/// The bytes that one execution of CUSE compares at most while the last
/// ones compared are unequal: all that 24 bits address.
const SUBSTRING_LIMIT: u64 = 0x100_0000;

/// The bytes from the first that an execution of CUSE compares for
/// which an access exception is recognized as if none were compared.
const SUBSTRING_AHEAD: u64 = 0x1000;

/// The bytes from an address to the end of its block of `size` bytes, a
/// power of two.
pub(super) const fn to_end(address: u32, size: u32) -> u64 {
    (size - (address & (size - 1))) as u64
}

/// The CPU's storage operands as `ferrite_arch::strings` sees them:
/// logical addresses in the operand space, accessed with the PSW key.
pub(super) struct Operands<'a> {
    pub(super) cpu: &'a Cpu,
    pub(super) mem: &'a MainStorage,
}

impl Storage for Operands<'_> {
    type Fault = Stop;

    fn fetch(&mut self, address: u64) -> Exec<u8> {
        self.cpu.fetch_byte(self.mem, address as u32)
    }

    fn store(&mut self, address: u64, bytes: &[u8]) -> Exec {
        self.cpu.store(self.mem, address as u32, bytes)
    }
}

impl Cpu {
    /// Whether an access exception of an operand terminates the
    /// operation: a protection exception, and an addressing exception
    /// for a location that is not available (GA22-7000-10, pp. 6-15 and
    /// 6-23). The translation exceptions nullify or suppress it (pp. 6-22,
    /// 6-24, 6-27), and so does an addressing exception for an entry of
    /// a translation table (p. 6-15), which is not told apart here: with
    /// DAT on, an addressing exception is not taken for a termination.
    pub(super) fn access_terminates(&self, stop: Stop) -> bool {
        match stop {
            Stop::Exception(P::Protection, _) => true,
            Stop::Exception(P::Addressing, _) => !self.psw.dat(),
            _ => false,
        }
    }

    /// The operand that the registers `r` and `r + 1` designate: the
    /// address in bits 8-31 of the first, the length in the second.
    pub(super) fn long_operand(&self, r: usize) -> Operand {
        Operand {
            address: u64::from(self.gpr[r] & ADDR_MASK),
            length: u64::from(self.gpr[r + 1]),
        }
    }

    /// Places what is left of an operand in its pair of registers.
    pub(super) fn set_long_operand(&mut self, r: usize, operand: Operand) {
        self.gpr[r] = operand.address as u32;
        self.gpr[r + 1] = operand.length as u32;
    }

    /// The instructions of this module with the operation code X'B2', in
    /// the RRE format with R1 in bits 24-27 and R2 in bits 28-31; bits
    /// 16-23 are ignored. The caller has found the instruction in the
    /// catalogue and its facility installed.
    pub(crate) fn x370_storage(&mut self, mem: &MainStorage, insn: &[u8; 6]) -> Exec {
        let (r1, r2) = (usize::from(insn[3] >> 4), usize::from(insn[3] & 0xF));
        match insn[1] {
            0x41 => self.checksum(mem, r1, r2),
            0x55 | 0x5D | 0x5E => self.string_instruction(mem, insn[1], r1, r2),
            0x57 => self.substring_equal(mem, r1, r2),
            0xA5 => self.translate_extended(mem, r1, r2),
            0xA6 | 0xA7 => self.convert_unicode(mem, insn[1] == 0xA6, r1, r2),
            _ => unreachable!("not an instruction of this module"),
        }
    }

    /// CLST (X'B25D'), MVST (X'B255') and SRST (X'B25E'). The ending
    /// character, for SRST the character searched for, is in bits 24-31
    /// of general register 0, whose bits 0-23 must be zeros. R1 or R2
    /// may be 0: then register 0 is an address too.
    fn string_instruction(&mut self, mem: &MainStorage, op: u8, r1: usize, r2: usize) -> Exec {
        if self.gpr[0] & 0xFFFF_FF00 != 0 {
            return Err(exc(P::Specification));
        }
        let end = self.gpr[0] as u8;
        let (a1, a2) = (self.gpr[r1] & ADDR_MASK, self.gpr[r2] & ADDR_MASK);
        let (d1, d2) = (to_end(a1, BLOCK), to_end(a2, BLOCK));
        let (first, second) = (u64::from(a1), u64::from(a2));
        let mut s = Operands { cpu: self, mem };
        let e = match op {
            0x5D => {
                let limit = d1.min(d2).max(STRING_LEAST);
                compare_logical_string(&mut s, first, second, end, limit, MODE)?
            }
            0x55 => {
                self.check_store(mem, a1)?;
                move_string(&mut s, first, second, end, d1.min(d2), MODE)?
            }
            // R1 has the address after the operand, R2 that of its first
            // byte.
            _ => search_string(&mut s, first, second, end, d2.max(STRING_LEAST), MODE)?,
        };
        if let Some(a) = e.first {
            self.gpr[r1] = a as u32;
        }
        if let Some(a) = e.second {
            self.gpr[r2] = a as u32;
        }
        self.psw.cc = e.cc;
        Ok(())
    }

    /// CUSE (X'B257'): R1 and R2 are pairs of registers with an address
    /// and a length, a signed number; bits 24-31 of general register 0
    /// are the substring length and those of general register 1 the
    /// padding byte. A negative length is treated as zero and remains.
    /// The addresses are placed whenever the instruction ends, with
    /// zeros in bits 0-7. With R1 the same as R2 the operand is not
    /// compared with itself, nor accessed (programming note 2).
    fn substring_equal(&mut self, mem: &MainStorage, r1: usize, r2: usize) -> Exec {
        if (r1 | r2) & 1 != 0 {
            return Err(exc(P::Specification));
        }
        let (substring, pad) = (self.gpr[0] as u8, self.gpr[1] as u8);
        let operand = |r: usize| {
            let mut operand = self.long_operand(r);
            if (self.gpr[r + 1] as i32) < 0 {
                operand.length = 0;
            }
            operand
        };
        let (first, second) = (operand(r1), operand(r2));
        let place = |cpu: &mut Self, r: usize, operand: Operand| {
            cpu.gpr[r] = operand.address as u32;
            if (cpu.gpr[r + 1] as i32) >= 0 {
                cpu.gpr[r + 1] = operand.length as u32;
            }
        };
        if r1 == r2 {
            self.psw.cc = if first.length >= u64::from(substring) {
                0
            } else if first.length != 0 {
                1
            } else {
                2
            };
            place(self, r1, first);
            return Ok(());
        }
        // In stretches after each of which the CPU makes known that it
        // goes on, as CLCL does (`lead.rs`).
        let stretch = u64::from(crate::lead::UNIT);
        let (mut a, mut b) = (first, second);
        let mut compared = 0;
        let end = loop {
            let mut s = Operands { cpu: self, mem };
            match compare_until_substring_equal(&mut s, a, b, substring, pad, stretch, MODE) {
                Ok(e) if e.cc == 3 => {
                    compared += (a.length - e.first.length).max(b.length - e.other.length);
                    if compared >= SUBSTRING_LIMIT {
                        break Ok(e);
                    }
                    (a, b) = (e.first, e.other);
                    self.lead_unit();
                }
                Ok(e) => break Ok(e),
                Err(mut stop) => {
                    stop.compared += compared;
                    break Err(stop);
                }
            }
        };
        match end {
            Ok(e) => {
                place(self, r1, e.first);
                place(self, r2, e.other);
                self.psw.cc = e.cc;
                Ok(())
            }
            // An interruption places the registers as an end does. Here
            // nothing is taken for compared, unless the byte is too far
            // on for that and the unequal bytes before it stay compared.
            Err(stop) => {
                let (first, second) =
                    if stop.compared >= SUBSTRING_AHEAD && !self.access_terminates(stop.fault) {
                        (stop.first, stop.second)
                    } else {
                        (first, second)
                    };
                place(self, r1, first);
                place(self, r2, second);
                Err(stop.fault)
            }
        }
    }

    /// CLCLE (X'A9') and MVCLE (X'A8'), in the RS format: R1 and R3 are
    /// pairs of registers with an address and a length, and the
    /// second-operand address is not one: its bits 24-31 are the padding
    /// byte.
    pub(crate) fn long_extended(&mut self, mem: &MainStorage, insn: &[u8; 6]) -> Exec {
        let (r1, r3) = (usize::from(insn[1] >> 4), usize::from(insn[1] & 0xF));
        if (r1 | r3) & 1 != 0 {
            return Err(exc(P::Specification));
        }
        let d2 = (u32::from(insn[2] & 0xF) << 8) | u32::from(insn[3]);
        let pad = self.effective(0, usize::from(insn[2] >> 4), d2) as u8;
        let (first, third) = (self.long_operand(r1), self.long_operand(r3));
        let mut s = Operands { cpu: self, mem };
        let e = if insn[0] == 0xA9 {
            // Operands of length zero are equal, and their registers stay.
            if first.length == 0 && third.length == 0 {
                self.psw.cc = 0;
                return Ok(());
            }
            compare_logical_long_extended(&mut s, first, third, pad, COMPARE_LIMIT, MODE)?
        } else {
            // Nothing to store: the lengths are compared, and the
            // registers stay.
            if first.length == 0 {
                self.psw.cc = u8::from(third.length != 0);
                return Ok(());
            }
            let (a1, a3) = (first.address as u32, third.address as u32);
            let limit = to_end(a1, MOVE_BLOCK).min(to_end(a3, MOVE_BLOCK));
            // All that this execution moves is checked before a byte is
            // moved: the first operand, then the third as far as it is
            // used.
            let stored = limit.min(first.length);
            self.extent(mem, a1, stored as u32, true)?;
            let fetched = stored.min(third.length);
            if fetched != 0 {
                self.extent(mem, a3, fetched as u32, false)?;
            }
            move_long_extended(&mut s, first, third, pad, limit, MODE)?
        };
        self.set_long_operand(r1, e.first);
        self.set_long_operand(r3, e.other);
        self.psw.cc = e.cc;
        Ok(())
    }

    /// CKSM (X'B241'): R1 has the checksum, R2 is a pair of registers
    /// with the second operand's address and length. The checksum is
    /// placed first: when R1 is one of the pair, which the manual calls
    /// unpredictable, the pair's address or length stays in it.
    fn checksum(&mut self, mem: &MainStorage, r1: usize, r2: usize) -> Exec {
        if r2 & 1 != 0 {
            return Err(exc(P::Specification));
        }
        let operand = self.long_operand(r2);
        // The whole elements that end with the block, at least one.
        let limit = to_end(operand.address as u32, BLOCK);
        let mut s = Operands { cpu: self, mem };
        let e = strings::checksum(&mut s, self.gpr[r1], operand, limit, MODE)?;
        self.gpr[r1] = e.sum;
        self.set_long_operand(r2, e.operand);
        self.psw.cc = e.cc;
        Ok(())
    }

    /// TRE (X'B2A5'): R1 is a pair of registers with the first operand's
    /// address and length, R2 has the address of the table of 256 bytes,
    /// and bits 24-31 of general register 0 are the test byte. A first
    /// operand of length zero accesses nothing, and its registers stay.
    fn translate_extended(&mut self, mem: &MainStorage, r1: usize, r2: usize) -> Exec {
        if r1 & 1 != 0 {
            return Err(exc(P::Specification));
        }
        let operand = self.long_operand(r1);
        if operand.length == 0 {
            self.psw.cc = 0;
            return Ok(());
        }
        let mut table = [0u8; 256];
        self.fetch(mem, self.gpr[r2] & ADDR_MASK, &mut table)?;
        let a1 = operand.address as u32;
        // All that this execution may translate is a store access, and
        // an alteration for PER, whether or not a test byte ends it
        // before.
        let limit = to_end(a1, BLOCK);
        self.extent(mem, a1, limit.min(operand.length) as u32, true)?;
        self.per_stored.set(true);
        let test = self.gpr[0] as u8;
        let mut s = Operands { cpu: self, mem };
        let e = strings::translate_extended(&mut s, operand, &table, test, limit, MODE)?;
        self.set_long_operand(r1, e.operand);
        self.psw.cc = e.cc;
        Ok(())
    }

    /// CUUTF (X'B2A6', `to_utf8`) and CUTFU (X'B2A7'): R1 and R2 are
    /// pairs of registers with an address and a length. The registers
    /// follow each character that is converted; when none is converted
    /// they stay. An access that fails for a later character ends the
    /// execution before it with condition code 3, or with its exception
    /// when that terminates the operation.
    fn convert_unicode(&mut self, mem: &MainStorage, to_utf8: bool, r1: usize, r2: usize) -> Exec {
        if (r1 | r2) & 1 != 0 {
            return Err(exc(P::Specification));
        }
        let (mut first, mut second) = (self.long_operand(r1), self.long_operand(r2));
        let mut converted = false;
        let mut end = Ok(3);
        // CUTFU makes a store access to the first byte of a first operand
        // that has one before it looks at anything: an alteration for
        // PER, also when no character follows.
        if !to_utf8 && first.length != 0 {
            if second.length != 0 {
                self.fetch_byte(mem, second.address as u32)?;
            }
            self.access(mem, first.address as u32, true)?;
            self.per_stored.set(true);
        }
        for _ in 0..CONVERT_LIMIT {
            match self.convert_character(mem, to_utf8, first, second) {
                Ok(e) if e.cc == 3 => {
                    (first, second) = (e.first, e.other);
                    converted = true;
                }
                Ok(e) => {
                    end = Ok(e.cc);
                    break;
                }
                // An access for a later character failed. None of the
                // two is interruptible (SA22-7201-06, p. 5-19): an
                // exception that nullifies or suppresses must leave the
                // registers and the first operand as they were, so the
                // execution ends before that character with condition
                // code 3. One that terminates is taken at once, with
                // the registers after the characters converted, as on
                // the oracle.
                Err(stop) => {
                    if !converted || self.access_terminates(stop) {
                        end = Err(stop);
                    }
                    break;
                }
            }
        }
        if converted {
            self.set_long_operand(r1, first);
            self.set_long_operand(r2, second);
        }
        self.psw.cc = end?;
        Ok(())
    }

    /// One character of CUUTF or CUTFU: condition code 3 with the
    /// operands past it, or the condition code that ends the instruction
    /// before it. CUTFU accesses the next byte of each operand that has
    /// one, the second's and then the first's for the store, before it
    /// looks at the character; CUUTF accesses the first operand when it
    /// has found room in it.
    fn convert_character(
        &self,
        mem: &MainStorage,
        to_utf8: bool,
        first: Operand,
        second: Operand,
    ) -> Exec<LongEnd> {
        if !to_utf8 {
            if second.length != 0 {
                self.fetch_byte(mem, second.address as u32)?;
            }
            if first.length != 0 {
                self.check_store(mem, first.address as u32)?;
            }
        }
        let mut s = Operands { cpu: self, mem };
        if to_utf8 {
            convert_unicode_to_utf8(&mut s, first, second, 1, MODE)
        } else {
            convert_utf8_to_unicode(&mut s, first, second, 1, MODE)
        }
    }
}
