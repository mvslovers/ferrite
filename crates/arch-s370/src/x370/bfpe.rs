//! ESA/390's basic floating-point extensions (SA22-7201-08, pp. 9-2 and
//! 9-3): the twelve additional floating-point registers, 1, 3, 5, 7 and
//! 8 to 15, and the AFP-register-control bit that allows them. The
//! facility has no instructions: it changes which registers the
//! floating-point instructions may name ([`crate::float`]), and has the
//! data-exception code stored ([`Cpu::interrupt`]).

use std::sync::LazyLock;

use ferrite_isa::FacilitySet;

use crate::ProgramException as P;
use crate::cpu::{Cpu, Exec, exc};

/// The AFP-register-control bit: "Bit 13 of control register 0 is the
/// AFP-register-control bit. The AFP registers and the BFP instructions
/// can be used successfully only when the AFP-register-control bit is
/// one" (SA22-7201-08, p. 9-3). Its initial value is zero.
pub(crate) const CR0_AFP_REGISTER_CONTROL: u32 = 0x0004_0000;

/// The data-exception code of an instruction that names an additional
/// floating-point register while the AFP-register-control bit is zero,
/// "an AFP-register data exception (DXC 1)" (SA22-7201-08, p. 9-3).
const DXC_AFP_REGISTER: u8 = 0x01;

/// The index of `basic-floating-point-extensions` in the facility
/// catalogue.
static FACILITY: LazyLock<Option<u8>> = LazyLock::new(|| {
    crate::S370_FACILITIES
        .iter()
        .find(|f| f.id == "basic-floating-point-extensions")
        .map(|f| f.index)
});

/// Whether the basic floating-point extensions are among `facilities`:
/// with them there are sixteen floating-point registers, and a data
/// exception has its data-exception code stored ([`Cpu::interrupt`]).
pub(crate) fn installed(facilities: &FacilitySet) -> bool {
    FACILITY.is_some_and(|i| facilities.contains(i))
}

/// Whether `r` is one of the additional floating-point registers: any
/// but 0, 2, 4 and 6.
#[inline(always)]
pub(crate) const fn additional(r: usize) -> bool {
    r & 0x9 != 0
}

impl Cpu {
    /// Floating-point register `r` of the sixteen: [`Cpu::fpr`] has
    /// S/370's four, [`Cpu::afp`] the additional ones.
    #[inline(always)]
    pub fn fp_reg(&self, r: usize) -> u64 {
        if additional(r) {
            self.afp[Self::afp_index(r)]
        } else {
            self.fpr[r / 2]
        }
    }

    /// Sets floating-point register `r` of the sixteen.
    #[inline(always)]
    pub fn set_fp_reg(&mut self, r: usize, value: u64) {
        if additional(r) {
            self.afp[Self::afp_index(r)] = value;
        } else {
            self.fpr[r / 2] = value;
        }
    }

    /// The place in [`Cpu::afp`] of the additional register `r`: 1, 3,
    /// 5 and 7 first, then 8 to 15.
    #[inline(always)]
    const fn afp_index(r: usize) -> usize {
        if r & 0x8 == 0 { r / 2 } else { (r & 0xF) - 4 }
    }

    /// An instruction names an additional floating-point register:
    /// "Attempting to use an AFP register when the
    /// basic-floating-point-extensions facility is not installed results
    /// in a specification exception. Attempting to use an AFP register
    /// when the basic-floating-point-extensions facility is installed
    /// and the AFP-register-control bit is zero results in an
    /// AFP-register data exception (DXC 1)" (SA22-7201-08, p. 9-3).
    /// Without the facility that is S/370's rule (GA22-7000-10, p. 9-2).
    #[cold]
    pub(crate) fn additional_register(&self) -> Exec {
        if !installed(&self.facilities) {
            return Err(exc(P::Specification));
        }
        if self.cr[0] & CR0_AFP_REGISTER_CONTROL == 0 {
            self.data_exception_code.set(DXC_AFP_REGISTER);
            return Err(exc(P::Data));
        }
        Ok(())
    }
}
