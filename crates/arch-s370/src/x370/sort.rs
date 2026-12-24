//! The two sort instructions of 370-XA and ESA/390 on an S/370: the
//! registers and what they must contain. What the instructions do is
//! in `ferrite_arch::sort`; the definitions are ESA/390's
//! (SA22-7201-08, pp. 7-36 to 7-39 and 7-141 to 7-143).
//!
//! - UPT (X'0102'), in the E format.
//! - CFC (X'B21A'), in the S format.
//!
//! Both are interruptible. A unit of operation whose access fails
//! leaves the units before it done, and the registers tell where the
//! instruction resumes: for UPT general register 5 with the index of
//! the node last examined and the pair in general registers 0 and 1 as
//! exchanged so far, for CFC general register 2 with the index of the
//! halfwords that were not compared.

use ferrite_arch::sort::{self, CodewordEnd, Tree, TreeEnd};
use ferrite_mem::MainStorage;

use super::MODE;
use super::strings::Operands;
use crate::cpu::{Cpu, Exec, ProgramException as P, exc};

impl Cpu {
    /// UPT (X'0102'): general register 4 has the tree's base and general
    /// register 5 the index of a node, both multiples of 8; general
    /// registers 0 and 1 are the pair that is compared with the nodes on
    /// the path to the root, and general registers 2 and 3 get the node
    /// whose first word equals general register 0.
    pub(crate) fn update_tree(&mut self, mem: &MainStorage) -> Exec {
        if (self.gpr[4] | self.gpr[5]) & 7 != 0 {
            return Err(exc(P::Specification));
        }
        let mut tree = Tree {
            key: self.gpr[0],
            value: self.gpr[1],
            index: self.gpr[5],
        };
        let base = self.gpr[4];
        let mut s = Operands { cpu: self, mem };
        let end = sort::update_tree(&mut s, &mut tree, base, MODE);
        // The units of operation before an access that failed are done.
        self.gpr[0] = tree.key;
        self.gpr[1] = tree.value;
        self.gpr[5] = tree.index;
        self.psw.cc = match end? {
            TreeEnd::Equal(first, second) => {
                self.gpr[2] = first;
                self.gpr[3] = second;
                0
            }
            TreeEnd::Root => 1,
            TreeEnd::Negative => 3,
        };
        Ok(())
    }

    /// CFC (X'B21A'): general registers 1 and 3 have the bases of the
    /// first and third operands and bits 16-31 of general register 2
    /// the index, all even. The second-operand address is not one: its
    /// bits 17-30, with a zero on each side, are the index limit, and
    /// its bit 31 is the operand-control bit. General register 2 gets
    /// the codeword, and the bases are interchanged when the third
    /// operand is the one whose key the codeword is not formed from.
    pub(crate) fn compare_and_form_codeword(&mut self, mem: &MainStorage, insn: &[u8; 6]) -> Exec {
        if (self.gpr[1] | self.gpr[2] | self.gpr[3]) & 1 != 0 {
            return Err(exc(P::Specification));
        }
        let d2 = u32::from(insn[2] & 0xF) << 8 | u32::from(insn[3]);
        let control = self.effective(0, usize::from(insn[2] >> 4), d2);
        let (first, third) = (self.gpr[1], self.gpr[3]);
        let mut index = self.gpr[2];
        let mut s = Operands { cpu: self, mem };
        let end = sort::compare_and_form_codeword(
            &mut s,
            first,
            third,
            &mut index,
            (control & 0x7FFE) as u16,
            control & 1 != 0,
            MODE,
        );
        // The units of operation before an access that failed are done.
        self.gpr[2] = index;
        match end? {
            CodewordEnd::Equal => {
                self.gpr[2] = third | 0x8000_0000;
                self.psw.cc = 0;
            }
            CodewordEnd::Unequal {
                cc,
                codeword,
                interchange,
            } => {
                self.gpr[2] = codeword;
                if interchange {
                    self.gpr[1] = third;
                    self.gpr[3] = first;
                }
                self.psw.cc = cc;
            }
        }
        Ok(())
    }
}
