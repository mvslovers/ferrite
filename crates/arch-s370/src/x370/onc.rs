//! z/Architecture's load/store-on-condition facility 1 on an S/370:
//! the three of its instructions for registers of 32 bits, each as
//! SA22-7832-12 defines it. A mask selects condition codes as BRANCH
//! ON CONDITION's does, and the load or the store is performed when
//! the condition code is one of them; the condition code stays.
//!
//! - LOCR (X'B9F2'): R2 to R1.
//! - LOC (X'EBF2'): four bytes of storage to R1.
//! - STOC (X'EBF3'): R1 to four bytes of storage.
//!
//! What happens to the storage operand when the condition is not met
//! is left to the model, and is as on the oracle here (D101, point E):
//! LOC fetches its operand all the same, STOC does not touch its.

use ferrite_arch::general::condition_met;
use ferrite_mem::MainStorage;

use crate::cpu::{Cpu, Exec};

impl Cpu {
    /// LOCR, in the format RRF-c: the mask M3 in bits 16-19, R1 and R2
    /// in the fourth byte; bits 20-23 are ignored. "The second operand
    /// is placed unchanged at the first-operand location if the
    /// condition code has one of the values specified by M3; otherwise,
    /// the first operand remains unchanged" (p. 7-283). A register that
    /// is not loaded is not altered for PER either.
    pub(crate) fn load_on_condition_register(&mut self, insn: &[u8; 6]) {
        if condition_met(insn[2] >> 4, self.psw.cc) {
            self.gpr[usize::from(insn[3] >> 4)] = self.gpr[usize::from(insn[3] & 0xF)];
        }
    }

    /// LOC and STOC, in the format RSY-b: R1 in bits 8-11, the mask M3
    /// in bits 12-15, the second operand at D2(B2), without an index.
    ///
    /// When the condition is not met, "it is model dependent whether an
    /// access exception ... is recognized for the second operand" of
    /// LOC (p. 7-284), and for STOC whether "an access exception is
    /// recognized, the change bit is set, or a PER storage-alteration
    /// ... event is recognized" (p. 7-393). As on the oracle: LOC
    /// fetches its operand whether the condition is met or not, with
    /// the fetch's access exceptions and the reference bit, and loads
    /// R1 when it is met; STOC with a condition that is not met does
    /// nothing, and its operand is not accessed. The zero-address-
    /// detection event that the same sentences name is an event of
    /// z/Architecture's PER; an S/370 has none.
    pub(crate) fn on_condition_storage(&mut self, mem: &MainStorage, insn: &[u8; 6]) -> Exec {
        let r1 = usize::from(insn[1] >> 4);
        let met = condition_met(insn[1] & 0xF, self.psw.cc);
        let addr = self.long_effective(0, insn);
        match insn[5] {
            0xF2 => {
                let second = self.fetch_be::<4>(mem, addr)? as u32;
                if met {
                    self.gpr[r1] = second;
                }
            }
            0xF3 => {
                if met {
                    self.store_be::<4>(mem, addr, u64::from(self.gpr[r1]))?;
                }
            }
            _ => unreachable!("not an instruction of the catalogue"),
        }
        Ok(())
    }
}
