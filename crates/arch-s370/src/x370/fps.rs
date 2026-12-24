//! z/Architecture's floating-point-support sign-handling facility
//! (SA22-7832-12, pp. 9-30 to 9-34): LOAD POSITIVE (LPDFR, X'B370'),
//! LOAD NEGATIVE (LNDFR, X'B371'), COPY SIGN (CPSDR, X'B372') and LOAD
//! COMPLEMENT (LCDFR, X'B373'). What each means is in
//! `ferrite_arch::fps`; here are the registers.

use ferrite_arch::fps;

use super::bfpe;
use crate::cpu::{Cpu, Exec};

impl Cpu {
    /// The four instructions: "The second operand is placed at the
    /// first-operand location" with its sign bit set to zero, set to
    /// one, set to the sign of the third operand, or inverted. R1 is in
    /// bits 24-27 and R2 in bits 28-31; COPY SIGN has R3 in bits 16-19,
    /// and the other bits of the third byte are ignored (the oracle
    /// ignores them all in the other three). "Both the first and second
    /// operands are each in a 64-bit floating-point register": any of
    /// the sixteen, and no specification exception. The condition code
    /// stays. An additional register that control register 0 does not
    /// allow, in any of the fields, is the data exception with the
    /// data-exception code 1 ([`Cpu::additional_register`]).
    pub(crate) fn sign_handling(&mut self, insn: &[u8; 6]) -> Exec {
        let (r1, r2) = (usize::from(insn[3] >> 4), usize::from(insn[3] & 0xF));
        let copy = insn[1] == 0x72;
        let r3 = if copy { usize::from(insn[2] >> 4) } else { 0 };
        if bfpe::additional(r1 | r2 | r3) {
            self.additional_register()?;
        }
        let second = self.fp_reg(r2);
        let result = match insn[1] {
            0x70 => fps::load_positive(second),
            0x71 => fps::load_negative(second),
            0x72 => fps::copy_sign(second, self.fp_reg(r3)),
            0x73 => fps::load_complement(second),
            _ => unreachable!("not an instruction of this module"),
        };
        self.set_fp_reg(r1, result);
        Ok(())
    }
}
