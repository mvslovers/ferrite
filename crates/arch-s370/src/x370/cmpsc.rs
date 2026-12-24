//! COMPRESSION CALL (X'B263') of ESA/390's compression facility (D113),
//! as SA22-7208-01 defines it (1.2.1), on an S/370: the checks of
//! general register 0 and of R1 and R2, the operands from the
//! registers, and the registers after an execution. The processes are
//! `ferrite_arch::cmpsc`'s: the expansion, and the compression with
//! sibling descriptors of format 0 or format 1, with or without symbol
//! translation.
//!
//! Model choices (D113, as on the oracle where the text leaves the
//! choice):
//! - one execution does the whole operands: condition code 3 is never
//!   set;
//! - general register 0's bits other than ST, CDSS, F1 and E are ignored
//!   ("reserved for possible future extensions"), z/Architecture's bits
//!   for zero padding, order preservation and entropy encoding among them
//!   (bits 12-14 here), which the oracle does not have;
//! - the registers are written at the end of an execution, also when
//!   nothing was processed: R1, R1 + 1, R2, R2 + 1 and general register 1
//!   in this order, bits 0-7 of the addresses and of general register 1
//!   zeros, general register 1's bits 20-28 as they were, its CBN new. So
//!   with R1 or R2 zero general register 0 is the operand's address and
//!   general register 1 its length, as the text has it, and general
//!   register 1's last value is the dictionary's and the CBN (N27);
//! - an access exception after index symbols were processed leaves the
//!   registers after them: a nullifying one, so that "the instruction,
//!   when reexecuted, resumes at the point of interruption" (1.2.1), and a
//!   terminating one by D106's rule; without progress the registers are
//!   not written. A data exception terminates the same way, and the
//!   registers are written also without progress, as on the oracle.

use ferrite_arch::cmpsc::{self, End, Operands};
use ferrite_mem::MainStorage;

use super::MODE;
use crate::cpu::{ADDR_MASK, Cpu, Exec, ProgramException as P, Stop, exc};

/// The storage as the instruction accesses it: logical addresses in the
/// operand space, with the PSW key.
struct Access<'a> {
    cpu: &'a Cpu,
    mem: &'a MainStorage,
}

impl cmpsc::Storage for Access<'_> {
    type Fault = Stop;

    fn fetch(&mut self, address: u64, buf: &mut [u8]) -> Exec {
        self.cpu.fetch(self.mem, address as u32, buf)
    }

    fn store(&mut self, address: u64, bytes: &[u8]) -> Exec {
        self.cpu.store(self.mem, address as u32, bytes)
    }
}

/// General register 0's expansion bit (E, bit 23), its symbol-translation
/// bit (ST, bit 15) and its format-1 bit (F1, bit 22).
const EXPANSION: u32 = 0x100;
const SYMBOL_TRANSLATION: u32 = 0x1_0000;
const FORMAT_1: u32 = 0x200;

/// General register 1's bits that an execution keeps: the dictionary's
/// origin and the offset of the symbol-translation table, bits 8-28.
const GR1_KEPT: u32 = 0x00FF_FFF8;

impl Cpu {
    /// COMPRESSION CALL (SA22-7208-01, 1.2.1): R1 and R2 even, the CDSS
    /// in bits 16-19 of general register 0 from 1 to 5, otherwise a
    /// specification exception; then the expansion of the second operand
    /// into the first (bit 23 one) or its compression (bit 23 zero), with
    /// sibling descriptors of format 0 or 1 (F1) and with symbol
    /// translation or without (ST).
    pub(crate) fn compression_call(&mut self, mem: &MainStorage, insn: &[u8; 6]) -> Exec {
        let (r1, r2) = (usize::from(insn[3] >> 4), usize::from(insn[3] & 0xF));
        let gr0 = self.gpr[0];
        let cdss = gr0 >> 12 & 0xF;
        if r1 & 1 != 0 || r2 & 1 != 0 || !(1..=5).contains(&cdss) {
            return Err(exc(P::Specification));
        }
        let expansion = gr0 & EXPANSION != 0;
        let gr1 = self.gpr[1];
        let start = Operands {
            dictionary: u64::from(gr1 & 0x00FF_F000),
            cdss,
            first: u64::from(self.gpr[r1] & ADDR_MASK),
            first_length: u64::from(self.gpr[r1 + 1]),
            second: u64::from(self.gpr[r2] & ADDR_MASK),
            second_length: u64::from(self.gpr[r2 + 1]),
            cbn: gr1 & 7,
            mode: MODE,
            // Both are ignored in an expansion (which looks at no sibling
            // descriptor). ST and F1 together are unpredictable (1.2.1):
            // the format-1 descriptors' second halves then follow the
            // dictionary as far as the table.
            translation: (!expansion && gr0 & SYMBOL_TRANSLATION != 0)
                .then_some(u64::from(gr1 >> 3 & 0x1FF) << 7),
            format_1: gr0 & FORMAT_1 != 0,
        };
        let mut op = start;
        let mut access = Access { cpu: self, mem };
        let end = if expansion {
            cmpsc::expand(&mut access, &mut op)
        } else {
            cmpsc::compress(&mut access, &mut op)
        };
        let fault = match end {
            End::Cc(cc) => {
                self.psw.cc = cc;
                None
            }
            End::Data => Some(exc(P::Data)),
            End::Fault(f) => Some(f),
        };
        if fault.is_none() || end == End::Data || op != start {
            self.gpr[r1] = op.first as u32;
            self.gpr[r1 + 1] = op.first_length as u32;
            self.gpr[r2] = op.second as u32;
            self.gpr[r2 + 1] = op.second_length as u32;
            self.gpr[1] = gr1 & GR1_KEPT | op.cbn;
        }
        fault.map_or(Ok(()), Err)
    }
}
