//! What z/Architecture alone defines of the instructions beyond S/370,
//! on this machine's registers of 32 bits: each as SA22-7832-12
//! defines its form of 32 bits, whose register is bits 32-63 of
//! z/Architecture's.
//!
//! - `hercules-halfword-immediates`: IILH (X'A5x2'), IILL (X'A5x3'),
//!   NILH (X'A5x6'), NILL (X'A5x7'), OILH (X'A5xA'), OILL (X'A5xB'),
//!   LLILH (X'A5xE') and LLILL (X'A5xF') (pp. 7-34, 7-262, 7-280,
//!   7-313): basic instructions of z/Architecture, of no facility
//!   there.
//! - `long-displacement`, the nineteen of its instructions that
//!   Hercules has in S/370 mode: eighteen instructions of S/370 and
//!   MULTIPLY SINGLE in the format RXY with a signed displacement of 20
//!   bits (LY, STY, AY, SY, ALY, SLY, CY, CLY, NY, OY, XY, MSY, LHY,
//!   AHY, SHY, CHY, CVBY, CVDY), and LOAD BYTE (LB), its one new
//!   function. The seventeen that S/370 has in the format RX are
//!   executed by the handlers of those ([`crate::general::long_form`]),
//!   so that a form does what its RX instruction does; MSY and LB are
//!   here.

//! - `extended-immediate`, the seventeen of its instructions that
//!   Hercules has in S/370 mode, its forms of 32 bits: AFI (X'C2x9'),
//!   ALFI (X'C2xB'), SLFI (X'C2x5'), CFI (X'C2xD'), CLFI (X'C2xF'),
//!   IILF (X'C0x9'), NILF (X'C0xB'), OILF (X'C0xD'), XILF (X'C0x7') and
//!   LLILF (X'C0xF') with an immediate operand of 32 bits; LBR
//!   (X'B926'), LHR (X'B927'), LLCR (X'B994') and LLHR (X'B995'), which
//!   load a byte or a halfword of a register with its sign or with
//!   zeros; LT (X'E312'), LLC (X'E394') and LLH (X'E395') from storage.

use ferrite_arch::general::{
    Half, add_logical_32, add_signed_32, and_32, and_immediate_16, compare_logical_32,
    compare_signed_32, exclusive_or_32, insert_immediate_16, load_byte_32, load_halfword_32,
    load_logical_character_32, load_logical_halfword_32, load_logical_immediate_16,
    multiply_single_32, or_32, or_immediate_16, subtract_logical_32, test_32,
};
use ferrite_mem::MainStorage;

use crate::cpu::{Cpu, Exec};

impl Cpu {
    /// The eight halfword immediates of X'A5', in the RI format: R1, the
    /// operation code's last four bits, and I2. The caller has found
    /// the instruction in the catalogue: X'A5' has one of the eight.
    pub(crate) fn halfword_immediate(&mut self, insn: &[u8; 6]) -> Exec {
        let r1 = usize::from(insn[1] >> 4);
        let i2 = u16::from_be_bytes([insn[2], insn[3]]);
        let half = if insn[1] & 0x1 == 0 {
            Half::High
        } else {
            Half::Low
        };
        match insn[1] & 0xE {
            0x2 => self.gpr[r1] = insert_immediate_16(self.gpr[r1], half, i2),
            0x6 | 0xA => {
                let result = if insn[1] & 0xE == 0x6 {
                    and_immediate_16(self.gpr[r1], half, i2)
                } else {
                    or_immediate_16(self.gpr[r1], half, i2)
                };
                self.gpr[r1] = result.value;
                self.psw.cc = result.cc;
            }
            0xE => self.gpr[r1] = load_logical_immediate_16(half, i2),
            _ => unreachable!("not an instruction of the catalogue"),
        }
        Ok(())
    }

    /// MSY (X'E351') and LB (X'E376'), in the RXY format. MSY is
    /// MULTIPLY SINGLE with the displacement of 20 bits: no overflow,
    /// and the condition code stays. LB places the byte of storage in
    /// R1 with its sign extended.
    pub(crate) fn long_displacement_own(&mut self, mem: &MainStorage, insn: &[u8; 6]) -> Exec {
        let (r1, x2) = (usize::from(insn[1] >> 4), usize::from(insn[1] & 0xF));
        let addr = self.long_effective(x2, insn);
        match insn[5] {
            0x51 => {
                let word = self.fetch_be::<4>(mem, addr)? as u32;
                self.gpr[r1] = multiply_single_32(self.gpr[r1], word as i32);
            }
            0x76 => self.gpr[r1] = load_byte_32(self.fetch_byte(mem, addr)?),
            _ => unreachable!("not an instruction of the catalogue"),
        }
        Ok(())
    }

    /// The ten instructions of the extended-immediate facility in the
    /// RIL format: R1, the operation code's last four bits, and I2 of
    /// 32 bits. X'C2' has the arithmetic and the comparisons, X'C0' the
    /// operations on the register's bits. The caller has found the
    /// instruction in the catalogue.
    pub(crate) fn extended_immediate(&mut self, insn: &[u8; 6]) -> Exec {
        let r1 = usize::from(insn[1] >> 4);
        let i2 = u32::from_be_bytes([insn[2], insn[3], insn[4], insn[5]]);
        let first = self.gpr[r1];
        let logical = match (insn[0], insn[1] & 0xF) {
            // AFI: the sum is stored also when it overflows; then the
            // condition code is 3, and the interruption follows when
            // the fixed-point-overflow mask is one (p. 7-26).
            (0xC2, 0x9) => {
                let sum = add_signed_32(first, i2 as i32);
                self.gpr[r1] = sum.value;
                if sum.overflow() {
                    return self.overflow();
                }
                self.psw.cc = sum.cc;
                return Ok(());
            }
            // CFI and CLFI: the register stays.
            (0xC2, 0xD) => {
                self.psw.cc = compare_signed_32(first, i2 as i32);
                return Ok(());
            }
            (0xC2, 0xF) => {
                self.psw.cc = compare_logical_32(first, i2);
                return Ok(());
            }
            // IILF and LLILF: the whole register of 32 bits; the zeros
            // of LLILF's "remainder" are in the left half of
            // z/Architecture's register. The condition code stays.
            (0xC0, 0x9 | 0xF) => {
                self.gpr[r1] = i2;
                return Ok(());
            }
            (0xC2, 0xB) => add_logical_32(first, i2),
            (0xC2, 0x5) => subtract_logical_32(first, i2),
            (0xC0, 0x7) => exclusive_or_32(first, i2),
            (0xC0, 0xB) => and_32(first, i2),
            (0xC0, 0xD) => or_32(first, i2),
            _ => unreachable!("not an instruction of the catalogue"),
        };
        self.gpr[r1] = logical.value;
        self.psw.cc = logical.cc;
        Ok(())
    }

    /// LBR (X'B926'), LHR (X'B927'), LLCR (X'B994') and LLHR (X'B995'),
    /// in the RRE format: the rightmost byte or halfword of R2, with its
    /// sign or with zeros. The condition code stays.
    pub(crate) fn extended_immediate_rre(&mut self, insn: &[u8; 6]) -> Exec {
        let (r1, r2) = (usize::from(insn[3] >> 4), usize::from(insn[3] & 0xF));
        let second = self.gpr[r2];
        self.gpr[r1] = match insn[1] {
            0x26 => load_byte_32(second as u8),
            0x27 => load_halfword_32(second as u16),
            0x94 => load_logical_character_32(second as u8),
            0x95 => load_logical_halfword_32(second as u16),
            _ => unreachable!("not an instruction of the catalogue"),
        };
        Ok(())
    }

    /// LT (X'E312'), LLC (X'E394') and LLH (X'E395'), in the RXY format.
    /// The displacement has 20 bits when the long-displacement facility
    /// is installed and 12 when not: these three name the
    /// extended-immediate facility alone, and the rule of the format
    /// decides (SA22-7832-12, p. 5-11).
    pub(crate) fn extended_immediate_rxy(&mut self, mem: &MainStorage, insn: &[u8; 6]) -> Exec {
        let (r1, x2) = (usize::from(insn[1] >> 4), usize::from(insn[1] & 0xF));
        let addr = self.long_effective(x2, insn);
        match insn[5] {
            0x12 => {
                let word = self.fetch_be::<4>(mem, addr)? as u32;
                self.gpr[r1] = word;
                self.psw.cc = test_32(word);
            }
            0x94 => self.gpr[r1] = load_logical_character_32(self.fetch_byte(mem, addr)?),
            0x95 => {
                self.gpr[r1] = load_logical_halfword_32(self.fetch_be::<2>(mem, addr)? as u16);
            }
            _ => unreachable!("not an instruction of the catalogue"),
        }
        Ok(())
    }
}
