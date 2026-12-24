//! Instructions beyond S/370 that Hercules offers in S/370 mode
//! (D101): the machine stays an S/370, and these work on its registers
//! of 32 bits with its addresses of 24.
//!
//! Each is bound to an optional facility of the catalogue, cut as IBM
//! cuts them, and does what the manual of its architecture says; what an
//! instruction means is in `ferrite_arch::general`, without this CPU's
//! type. Here are the decoding, the operands and the results.
//!
//! - `immediate-and-relative`: the thirteen instructions of ESA/390's
//!   immediate-and-relative-instruction facility (SA22-7832-12, chapters
//!   5 and 7): AHI, CHI, LHI, MHI, TMH, TML, BRC, BRAS, BRCT of X'A7',
//!   BRXH (X'84'), BRXLE (X'85'), MS (X'71') and MSR (X'B252').
//! - `hercules-ipm-dxr`: INSERT PROGRAM MASK (X'B222') and DIVIDE,
//!   extended (X'B22D'), basic instructions of 370-XA (SA22-7085-1,
//!   pp. 7-27 and 9-9).
//! - `n3-instructions`: TAM (X'010B'), SAM24 (X'010C') and SAM31
//!   (X'010D') here (SA22-7832-12, pp. 7-377 and 7-399), its other
//!   eighteen in [`n3`]; and
//!   `hercules-bsm-bassm`: BSM (X'0B') and BASSM (X'0C') of 370-XA
//!   (SA22-7085-1, pp. 7-11 and 7-12). An S/370 has one addressing mode,
//!   and its PSW has no place for another (GA22-7000-10, p. 4-7): where
//!   one of these asks for the 31-bit mode, IBM defines nothing for this
//!   machine, and the mode stays as it is, as on the oracle (model
//!   choice).
//! - `string-instruction`, `compare-and-move-extended`, `checksum` and
//!   `extended-translation-1` of ESA/390: the instructions that work
//!   through storage operands of any length, in [`strings`].
//! - `extended-translation-2` of ESA/390, with z/Architecture's
//!   `etf2-enhancement`: the translates between characters of one and
//!   two bytes, MVCLU and CLCLU, the conversions between packed decimal
//!   and ASCII or Unicode digits, and TEST DECIMAL, in [`etf2`].
//! - `hercules-halfword-immediates` and the instructions of
//!   `long-displacement` that Hercules has: what z/Architecture alone
//!   defines, in [`z`].
//! - `extended-immediate` and `general-instructions-extension`, as far
//!   as Hercules has them in S/370 mode: in [`z`] and in [`gie`].
//! - `hercules-cfc-upt`: COMPARE AND FORM CODEWORD (X'B21A') and UPDATE
//!   TREE (X'0102'), basic instructions of 370-XA, in [`sort`]; and
//!   `hercules-cuse`: COMPARE UNTIL SUBSTRING EQUAL (X'B257') of
//!   ESA/390, in [`strings`].
//! - `message-security-assist` and `msa-dea`: KM, KMC, KMAC, KIMD and
//!   KLMD of the message-security assist, in [`msa`].
//! - `compression`: COMPRESSION CALL (X'B263') of ESA/390, in
//!   [`cmpsc`].

use ferrite_arch::general::{
    AddressingMode, add_signed_32, branch_address, compare_signed_32, count_32, index_32,
    insert_addressing_mode, insert_program_mask, link_32, multiply_single_32, relative_address,
    test_addressing_mode, test_under_mask_16,
};
use ferrite_mem::MainStorage;

use crate::cpu::{Cpu, Exec};

pub(crate) mod bfp;
pub(crate) mod bfpe;
mod cmpsc;
mod csst;
mod distinct;
mod etf2;
mod etf3;
mod fps;
pub(crate) mod gie;
mod hfp;
mod hfpx;
pub(crate) mod interlocked;
mod msa;
mod n3;
mod onc;
mod sort;
mod strings;
mod z;

/// An S/370's one addressing mode.
pub(crate) const MODE: AddressingMode = AddressingMode::Bits24;

impl Cpu {
    /// The branch of a relative-branch instruction at `ia`, the address
    /// of EXECUTE's target when EXECUTE executes it: a successful branch
    /// (a PER event), to an address that is not used to access storage
    /// here (SA22-7832-12, p. 5-12).
    fn branch_relative(&mut self, ia: u32, i2: i16) {
        self.branch(relative_address(u64::from(ia), i2, MODE) as u32);
    }

    /// The instructions of the immediate-and-relative-instruction
    /// facility with the operation codes X'71', X'84', X'85' and X'A7'.
    /// The caller has found the instruction in the catalogue and its
    /// facility installed: X'84' and X'85' are BRXH and BRXLE here, not
    /// the direct control's, and X'A7' has one of its nine extensions.
    pub(crate) fn immediate_and_relative(
        &mut self,
        mem: &MainStorage,
        insn: &[u8; 6],
        ia: u32,
    ) -> Exec {
        let r1 = usize::from(insn[1] >> 4);
        let i2 = i16::from_be_bytes([insn[2], insn[3]]);
        match (insn[0], insn[1] & 0xF) {
            // MS: a word of storage, on any boundary; no overflow, the
            // condition code stays (p. 7-307).
            (0x71, x2) => {
                let b2 = usize::from(insn[2] >> 4);
                let d2 = u32::from(i2 as u16 & 0xFFF);
                let addr = self.effective(usize::from(x2), b2, d2);
                let word = self.fetch_be::<4>(mem, addr)? as u32;
                self.gpr[r1] = multiply_single_32(self.gpr[r1], word as i32);
            }
            // BRXH, BRXLE: R3 is the increment and R3|1 the compare
            // value, both read before the sum is stored (pp. 7-47, 7-48).
            (0x84 | 0x85, r3) => {
                let r3 = usize::from(r3);
                let (sum, high) = index_32(self.gpr[r1], self.gpr[r3], self.gpr[r3 | 1]);
                self.gpr[r1] = sum;
                if high == (insn[0] == 0x84) {
                    self.branch_relative(ia, i2);
                }
            }
            // TMH, TML: bits 0-15 and bits 16-31 of the register (p. 7-400).
            (0xA7, 0x0) => {
                self.psw.cc = test_under_mask_16((self.gpr[r1] >> 16) as u16, i2 as u16);
            }
            (0xA7, 0x1) => self.psw.cc = test_under_mask_16(self.gpr[r1] as u16, i2 as u16),
            // BRC: the mask's bits 8, 4, 2 and 1 for the condition codes
            // 0 to 3, as BC's (p. 7-46).
            (0xA7, 0x4) => {
                if self.condition(r1) {
                    self.branch_relative(ia, i2);
                }
            }
            // BRAS: the link information as BAS's, then the branch
            // (p. 7-45).
            (0xA7, 0x5) => {
                self.gpr[r1] = link_32(u64::from(self.psw.address), MODE)
                    .expect("an S/370's link information has 32 bits");
                self.branch_relative(ia, i2);
            }
            // BRCT (p. 7-47)
            (0xA7, 0x6) => {
                let (count, branch) = count_32(self.gpr[r1]);
                self.gpr[r1] = count;
                if branch {
                    self.branch_relative(ia, i2);
                }
            }
            // LHI: the condition code stays (p. 7-275).
            (0xA7, 0x8) => self.gpr[r1] = i32::from(i2) as u32,
            // AHI: the sum is stored also when it overflows; then the
            // condition code is 3, and the interruption follows when the
            // fixed-point-overflow mask is one (p. 7-28).
            (0xA7, 0xA) => {
                let sum = add_signed_32(self.gpr[r1], i32::from(i2));
                self.gpr[r1] = sum.value;
                if sum.overflow() {
                    return self.overflow();
                }
                self.psw.cc = sum.cc;
            }
            // MHI: no overflow, the condition code stays (p. 7-305).
            (0xA7, 0xC) => self.gpr[r1] = multiply_single_32(self.gpr[r1], i32::from(i2)),
            // CHI (p. 7-149)
            (0xA7, 0xE) => self.psw.cc = compare_signed_32(self.gpr[r1], i32::from(i2)),
            _ => unreachable!("not an instruction of the catalogue"),
        }
        Ok(())
    }

    /// TAM (X'010B'), SAM24 (X'010C') and SAM31 (X'010D'): the operation
    /// code alone, of two bytes. The caller has found the instruction in
    /// the catalogue.
    pub(crate) fn addressing_mode(&mut self, insn: &[u8; 6]) -> Exec {
        match insn[1] {
            // TAM: the 24-bit mode always (p. 7-399).
            0x0B => self.psw.cc = test_addressing_mode(MODE),
            // SAM24: the instruction's address must fit the new mode,
            // which an address of 24 bits does; nothing changes, the
            // condition code stays (p. 7-377). SAM31: this machine has
            // no such mode; nothing changes either (model choice).
            0x0C | 0x0D => {}
            _ => unreachable!("not an instruction of the catalogue"),
        }
        Ok(())
    }

    /// BSM (X'0B') and BASSM (X'0C'). The branch address is taken from
    /// R2 before R1 is changed, and there is no branch when R2 is 0. BSM
    /// puts the addressing mode's bit, a zero, into bit 0 of R1, unless
    /// R1 is 0; BASSM stores the link information as BAS does, whatever
    /// R1 and R2 are. A branch is a PER event of successful branching
    /// (SA22-7085-1, pp. 7-11, 7-12, 4-14). Bit 0 of R2, the new mode, is
    /// ignored (model choice): the address is bits 8-31.
    pub(crate) fn branch_and_set_mode(&mut self, insn: &[u8; 6]) -> Exec {
        let (r1, r2) = (usize::from(insn[1] >> 4), usize::from(insn[1] & 0xF));
        let target = branch_address(u64::from(self.gpr[r2]), MODE) as u32;
        if insn[0] == 0x0C {
            self.gpr[r1] = link_32(u64::from(self.psw.address), MODE)
                .expect("an S/370's link information has 32 bits");
        } else if r1 != 0 {
            self.gpr[r1] = insert_addressing_mode(self.gpr[r1], MODE)
                .expect("an S/370's addressing mode has its bit");
        }
        if r2 != 0 {
            self.branch(target);
        }
        Ok(())
    }

    /// The instructions of this module with the operation code X'B2':
    /// IPM (X'B222'), DXR (X'B22D') and MSR (X'B252'), in the RRE format
    /// with R1 in bits 24-27 and R2 in bits 28-31. Bits 16-23 are ignored.
    pub(crate) fn x370_rre(&mut self, insn: &[u8; 6]) -> Exec {
        let (r1, r2) = (usize::from(insn[3] >> 4), usize::from(insn[3] & 0xF));
        match insn[1] {
            // IPM: R2's field is ignored too (SA22-7085-1, p. 7-27).
            0x22 => {
                self.gpr[r1] =
                    insert_program_mask(self.gpr[r1], self.psw.cc, self.psw.program_mask);
            }
            // DXR (SA22-7085-1, p. 9-9; `crate::float`)
            0x2D => self.divide_extended(r1, r2)?,
            // SQDR and SQER (SA22-7201-08, pp. 18-21 and 18-22;
            // `crate::float`)
            0x44 => self.square_root(true, r1, r2)?,
            0x45 => self.square_root(false, r1, r2)?,
            // MSR (SA22-7832-12, p. 7-307)
            0x52 => self.gpr[r1] = multiply_single_32(self.gpr[r1], self.gpr[r2] as i32),
            _ => unreachable!("not an instruction of this module"),
        }
        Ok(())
    }
}
