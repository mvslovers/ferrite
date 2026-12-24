//! The operator's alter of a CPU's registers (D244): the manual operation
//! of GA22-7000-10 p. 12-2 on the PSW, the general, floating-point and
//! control registers and the prefix, and, as an extension of Ferrite's, on
//! the CPU timer and the clock comparator. Only in the stopped state: the
//! load and check-stop states refuse it, as the operating state does.
//!
//! Each register is set as the instruction that sets it sets it, with
//! that instruction's side effects, so that the CPU goes on as the
//! instruction would leave it:
//! - the prefix as SET PREFIX: bits 0-7 and 20-31 are ignored (p. 3-10),
//!   a prefix area beyond storage is refused, the TLB is cleared;
//! - a control register as LOAD CONTROL: the TLB is cleared when the
//!   translation format, bits 8-12 of control register 0, changes; the
//!   entries carry the segment-table designation they were made with, so
//!   a change of control register 1 needs none;
//! - the CPU timer as SET CPU TIMER and the clock comparator as SET CLOCK
//!   COMPARATOR: the bits right of the model's resolution are ignored; the
//!   CPU's next interruption point reads both, and finds the conditions
//!   they bring;
//! - the PSW as given, valid or not, as the manual alter controls store it:
//!   one that is not valid is an early specification exception, with ILC
//!   0, when the CPU next leaves the stopped state (pp. 6-7, 6-9), after
//!   the interruptions pending for which it is enabled, whose new PSW
//!   replaces it.
//!
//! The access cache and the instruction cache follow without more: their
//! contexts hold the PSW key, the prefix, the segment-table designation
//! and the TLB's generation. Nothing is altered unless all of it can be:
//! the values are checked before the first is set.

use std::fmt;

use ferrite_mem::MainStorage;

use crate::cpu::{Cpu, RunState};
use crate::psw::Psw;

/// Bits 8-12 of control register 0: the translation format. The TLB holds
/// translations of one format (LOAD CONTROL, `control.rs`).
const CR0_FORMAT: u32 = 0x00F8_0000;

/// A set of a CPU's registers, as the operator displays and alters it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum RegisterSet {
    /// The current PSW, in its eight bytes.
    Psw,
    /// General registers 0-15.
    Gpr,
    /// Control registers 0-15.
    Cr,
    /// Floating-point registers 0, 2, 4 and 6; 0-15 with the basic
    /// floating-point extensions.
    Fpr,
    /// The prefix register.
    Prefix,
    /// The CPU timer.
    Timer,
    /// The clock comparator.
    Ckc,
}

impl RegisterSet {
    /// Every set, in the order the operator's command names them.
    pub const ALL: [Self; 7] = [
        Self::Psw,
        Self::Gpr,
        Self::Cr,
        Self::Fpr,
        Self::Prefix,
        Self::Timer,
        Self::Ckc,
    ];

    /// The set's name in the operator's command: `psw`, `gpr`, `cr`,
    /// `fpr`, `prefix`, `timer`, `ckc`.
    pub const fn name(self) -> &'static str {
        match self {
            Self::Psw => "psw",
            Self::Gpr => "gpr",
            Self::Cr => "cr",
            Self::Fpr => "fpr",
            Self::Prefix => "prefix",
            Self::Timer => "timer",
            Self::Ckc => "ckc",
        }
    }

    /// The set named `name`.
    pub fn named(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|s| s.name() == name)
    }

    /// The width of its registers in bits: 32 for the general and control
    /// registers and the prefix, 64 for the others.
    pub const fn width(self) -> u32 {
        match self {
            Self::Gpr | Self::Cr | Self::Prefix => 32,
            Self::Psw | Self::Fpr | Self::Timer | Self::Ckc => 64,
        }
    }
}

impl fmt::Display for RegisterSet {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

/// Why an alter of registers altered nothing.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AlterError {
    /// The CPU is not in the stopped state, but in this one.
    NotStopped(RunState),
    /// The set has no register of this number.
    NoRegister(usize),
    /// No values, or more than the set has registers from the first.
    Count {
        /// The first register's number.
        first: usize,
        /// The number of values.
        count: usize,
    },
    /// The value at this place of the values is wider than its register.
    TooWide(usize),
    /// The prefix area lies beyond storage: the value at this place of
    /// the values, the prefix as it would be set.
    PrefixBeyondStorage(usize, u32),
}

impl fmt::Display for AlterError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotStopped(state) => {
                let state = match state {
                    RunState::Operating => "operating",
                    RunState::Stopped => "stopped",
                    RunState::Load => "in the load state",
                    RunState::CheckStop => "in the check-stop state",
                };
                write!(
                    f,
                    "the CPU is {state}: registers are altered in the stopped state"
                )
            }
            Self::NoRegister(r) => write!(f, "the set has no register {r}"),
            Self::Count { first, count: 0 } => write!(f, "no value for register {first}"),
            Self::Count { first, count } => {
                write!(
                    f,
                    "{count} values from register {first} go past the set's last register"
                )
            }
            Self::TooWide(at) => write!(f, "value {at} is wider than its register"),
            Self::PrefixBeyondStorage(_, prefix) => {
                write!(f, "the prefix area at {prefix:08X} lies beyond storage")
            }
        }
    }
}

impl std::error::Error for AlterError {}

/// The numbers of sixteen registers.
const SIXTEEN: [usize; 16] = [0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15];
/// The floating-point registers of S/370.
const FOUR: [usize; 4] = [0, 2, 4, 6];
/// The one register of a set that has one.
const ONE: [usize; 1] = [0];

impl Cpu {
    /// The numbers of the registers of `set`, in their order: the general
    /// and control registers 0-15; the floating-point registers 0, 2, 4
    /// and 6, and 0-15 with the basic floating-point extensions installed,
    /// as the display shows them ([`crate::display::Snapshot::afp`]); 0
    /// for the one register of the other sets.
    pub fn register_numbers(&self, set: RegisterSet) -> &'static [usize] {
        match set {
            RegisterSet::Gpr | RegisterSet::Cr => &SIXTEEN,
            RegisterSet::Fpr if crate::x370::bfpe::installed(&self.facilities) => &SIXTEEN,
            RegisterSet::Fpr => &FOUR,
            RegisterSet::Psw | RegisterSet::Prefix | RegisterSet::Timer | RegisterSet::Ckc => &ONE,
        }
    }

    /// The operator alters the registers of `set` from register `first`,
    /// each to its value of `values` in turn (see the module's text): only
    /// in the stopped state; registers of 32 bits take values of 32 bits.
    /// An error alters nothing.
    pub fn alter_registers(
        &mut self,
        mem: &MainStorage,
        set: RegisterSet,
        first: usize,
        values: &[u64],
    ) -> Result<(), AlterError> {
        if self.state != RunState::Stopped {
            return Err(AlterError::NotStopped(self.state));
        }
        let numbers = self.register_numbers(set);
        let start = numbers
            .iter()
            .position(|&r| r == first)
            .ok_or(AlterError::NoRegister(first))?;
        if values.is_empty() || values.len() > numbers.len() - start {
            return Err(AlterError::Count {
                first,
                count: values.len(),
            });
        }
        if set.width() == 32
            && let Some(at) = values.iter().position(|&v| v > u64::from(u32::MAX))
        {
            return Err(AlterError::TooWide(at));
        }
        let registers = numbers[start..].iter().copied().zip(values.iter().copied());
        match set {
            RegisterSet::Psw => {
                let ilc = self.psw.ilc;
                self.psw = Psw::from_bytes(values[0].to_be_bytes());
                // The EC mode has no ILC: the field keeps the last
                // instruction's, as LOAD PSW leaves it.
                if self.psw.ec {
                    self.psw.ilc = ilc;
                }
                self.psw_altered = true;
            }
            // An assignment the PER general-register-alteration event
            // records is forgotten before the next instruction
            // (`Cpu::per_start`): the operator's is no event.
            RegisterSet::Gpr => registers.for_each(|(r, v)| self.gpr[r] = v as u32),
            RegisterSet::Cr => {
                let format = self.cr[0] & CR0_FORMAT;
                registers.for_each(|(r, v)| self.cr[r] = v as u32);
                if self.cr[0] & CR0_FORMAT != format {
                    self.tlb.clear();
                }
            }
            RegisterSet::Fpr => registers.for_each(|(r, v)| self.set_fp_reg(r, v)),
            RegisterSet::Prefix => {
                let prefix = values[0] as u32 & crate::control::PREFIX_MASK;
                mem.key(u64::from(prefix))
                    .map_err(|_| AlterError::PrefixBeyondStorage(0, prefix))?;
                self.prefix = prefix;
                self.tlb.clear();
            }
            RegisterSet::Timer => {
                // The time up to the alter passes with the timer as it was.
                self.sync_time(mem);
                self.set_cpu_timer(values[0]);
            }
            RegisterSet::Ckc => self.set_clock_comparator(values[0]),
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::S370_FACILITIES;
    use crate::cpu::{ProgramException, Step};

    /// A stopped CPU at X'1000' in 64K of storage.
    fn stopped() -> (Cpu, MainStorage) {
        let mem = MainStorage::new(64 * 1024);
        let mut cpu = Cpu::new();
        cpu.psw = Psw::from_bytes([0, 0x08, 0, 0, 0, 0, 0x10, 0]);
        cpu.state = RunState::Stopped;
        (cpu, mem)
    }

    #[test]
    fn the_sets_have_their_registers() {
        let (mut cpu, _) = stopped();
        let count = |cpu: &Cpu, set| cpu.register_numbers(set).len();
        let counts: Vec<usize> = RegisterSet::ALL.iter().map(|&s| count(&cpu, s)).collect();
        assert_eq!(counts, [1, 16, 16, 4, 1, 1, 1]);
        assert_eq!(cpu.register_numbers(RegisterSet::Fpr), [0, 2, 4, 6]);
        let afp = S370_FACILITIES
            .iter()
            .find(|f| f.id == "basic-floating-point-extensions")
            .map(|f| f.index)
            .expect("the facility");
        cpu.facilities.insert(afp);
        assert_eq!(count(&cpu, RegisterSet::Fpr), 16);
        for s in RegisterSet::ALL {
            assert_eq!(RegisterSet::named(s.name()), Some(s));
        }
        assert_eq!(RegisterSet::named("fpc"), None);
    }

    #[test]
    fn only_a_stopped_cpu_is_altered() {
        for state in [RunState::Operating, RunState::Load, RunState::CheckStop] {
            let (mut cpu, mem) = stopped();
            cpu.state = state;
            let r = cpu.alter_registers(&mem, RegisterSet::Gpr, 0, &[1]);
            assert_eq!(r, Err(AlterError::NotStopped(state)));
            assert_eq!(cpu.gpr[0], 0);
        }
    }

    #[test]
    fn the_registers_from_the_first_are_altered() {
        let (mut cpu, mem) = stopped();
        cpu.alter_registers(&mem, RegisterSet::Gpr, 14, &[0xE, 0xF])
            .unwrap();
        assert_eq!((cpu.gpr[13], cpu.gpr[14], cpu.gpr[15]), (0, 0xE, 0xF));
        cpu.alter_registers(&mem, RegisterSet::Fpr, 2, &[0x4110_0000_0000_0000, 1])
            .unwrap();
        assert_eq!(cpu.fpr, [0, 0x4110_0000_0000_0000, 1, 0]);
        cpu.alter_registers(&mem, RegisterSet::Cr, 9, &[0x4000_0000])
            .unwrap();
        assert_eq!(cpu.cr[9], 0x4000_0000);
    }

    #[test]
    fn an_alter_that_cannot_be_done_alters_nothing() {
        let (mut cpu, mem) = stopped();
        let before = cpu.snapshot();
        let refused = [
            (RegisterSet::Gpr, 16, vec![1], AlterError::NoRegister(16)),
            (RegisterSet::Fpr, 1, vec![1], AlterError::NoRegister(1)),
            (
                RegisterSet::Gpr,
                15,
                vec![1, 2],
                AlterError::Count {
                    first: 15,
                    count: 2,
                },
            ),
            (
                RegisterSet::Psw,
                0,
                vec![],
                AlterError::Count { first: 0, count: 0 },
            ),
            (RegisterSet::Cr, 0, vec![1, 1 << 32], AlterError::TooWide(1)),
            (
                RegisterSet::Prefix,
                0,
                vec![0x1_0000],
                AlterError::PrefixBeyondStorage(0, 0x1_0000),
            ),
        ];
        for (set, first, values, error) in refused {
            assert_eq!(cpu.alter_registers(&mem, set, first, &values), Err(error));
        }
        assert_eq!(cpu.snapshot(), before);
        assert!(!cpu.psw_altered);
    }

    #[test]
    fn the_prefix_is_set_as_set_prefix_sets_it() {
        let (mut cpu, mem) = stopped();
        let generation = cpu.tlb.generation();
        // Bits 0-7 and 20-31 are ignored (p. 3-10).
        cpu.alter_registers(&mem, RegisterSet::Prefix, 0, &[0xFF00_2FFF])
            .unwrap();
        assert_eq!(cpu.prefix, 0x2000);
        assert_ne!(cpu.tlb.generation(), generation);
        // The last 4K of storage is a prefix area; the next is beyond.
        cpu.alter_registers(&mem, RegisterSet::Prefix, 0, &[0xF000])
            .unwrap();
        assert_eq!(cpu.prefix, 0xF000);
    }

    #[test]
    fn control_register_0_clears_the_tlb_when_the_format_changes() {
        let (mut cpu, mem) = stopped();
        cpu.cr[0] = 0x0080_0000;
        let generation = cpu.tlb.generation();
        // Another bit of CR0, and CR1: the translations stay.
        cpu.alter_registers(&mem, RegisterSet::Cr, 0, &[0x0080_00E0, 0x0100_0000])
            .unwrap();
        assert_eq!(cpu.tlb.generation(), generation);
        // Bits 8-12: they go.
        cpu.alter_registers(&mem, RegisterSet::Cr, 0, &[0x00B0_00E0])
            .unwrap();
        assert_ne!(cpu.tlb.generation(), generation);
    }

    #[test]
    fn the_timers_are_set_as_their_instructions_set_them() {
        let (mut cpu, mem) = stopped();
        cpu.alter_registers(&mem, RegisterSet::Timer, 0, &[0x0000_0000_1234_56FF])
            .unwrap();
        assert_eq!(cpu.snapshot().cpu_timer, 0x0000_0000_1234_5600);
        cpu.alter_registers(&mem, RegisterSet::Ckc, 0, &[0x0000_0000_1234_56FF])
            .unwrap();
        assert_eq!(cpu.snapshot().clock_comparator, 0x0000_0000_1234_5600);
    }

    #[test]
    fn a_psw_is_stored_as_given() {
        let (mut cpu, mem) = stopped();
        cpu.psw.ilc = 2;
        // EC mode, bit 24 one: not valid, and kept so.
        let invalid = 0x0008_0000_8000_2000;
        cpu.alter_registers(&mem, RegisterSet::Psw, 0, &[invalid])
            .unwrap();
        assert!(!cpu.psw.is_valid());
        assert_eq!(u64::from_be_bytes(cpu.psw.to_bytes()), invalid);
        assert_eq!(cpu.psw.ilc, 2);
        assert!(cpu.psw_altered);
        // BC mode: the ILC is the PSW's.
        cpu.alter_registers(&mem, RegisterSet::Psw, 0, &[0x0000_0000_4000_3000])
            .unwrap();
        assert_eq!((cpu.psw.ilc, cpu.psw.address), (1, 0x3000));
    }

    /// A program new PSW of a disabled wait, at X'0EEE'.
    fn program_new_psw(mem: &MainStorage) {
        mem.write(104, &[0, 0x0A, 0, 0, 0, 0, 0x0E, 0xEE]).unwrap();
    }

    #[test]
    fn an_invalid_psw_is_an_early_exception_when_the_cpu_is_started() {
        let (mut cpu, mem) = stopped();
        program_new_psw(&mem);
        mem.write(0x2000, &[0x07, 0x00]).unwrap();
        let invalid = 0x0008_0000_8000_2000;
        cpu.alter_registers(&mem, RegisterSet::Psw, 0, &[invalid])
            .unwrap();
        // Stopped, it stays as it is.
        assert_eq!(cpu.step(&mem), Step::Stopped);
        assert_eq!(u64::from_be_bytes(cpu.psw.to_bytes()), invalid);
        cpu.start();
        assert_eq!(
            cpu.step(&mem),
            Step::FetchException(ProgramException::Specification)
        );
        // Old PSW at 40, unchanged; code 6 with ILC 0 at 140.
        let mut old = [0u8; 8];
        mem.read(40, &mut old).unwrap();
        assert_eq!(u64::from_be_bytes(old), invalid);
        let mut code = [0u8; 4];
        mem.read(140, &mut code).unwrap();
        assert_eq!(code, [0, 0, 0, 6]);
        assert_eq!(cpu.psw.address, 0x0EEE);
        assert!(!cpu.psw_altered);
        assert_eq!(cpu.instructions(), 0);
    }

    #[test]
    fn a_valid_psw_altered_starts_where_it_points() {
        let (mut cpu, mem) = stopped();
        program_new_psw(&mem);
        // BCR 0,0 at X'2000'.
        mem.write(0x2000, &[0x07, 0x00]).unwrap();
        cpu.alter_registers(&mem, RegisterSet::Psw, 0, &[0x0008_0000_0000_2000])
            .unwrap();
        cpu.start();
        assert_eq!(cpu.step(&mem), Step::Executed);
        assert_eq!(cpu.psw.address, 0x2002);
        assert!(!cpu.psw_altered);
    }

    #[test]
    fn a_restart_replaces_an_invalid_psw_before_it_is_checked() {
        let (mut cpu, mem) = stopped();
        program_new_psw(&mem);
        // Restart new PSW at 0: EC mode, enabled for nothing, at X'3000'.
        mem.write(0, &[0, 0x08, 0, 0, 0, 0, 0x30, 0]).unwrap();
        mem.write(0x3000, &[0x07, 0x00]).unwrap();
        let invalid = 0x0008_0000_8000_2000;
        cpu.alter_registers(&mem, RegisterSet::Psw, 0, &[invalid])
            .unwrap();
        cpu.restart();
        assert_eq!(cpu.step(&mem), Step::RestartInterruption);
        // The restart old PSW at 8 is the PSW altered.
        let mut old = [0u8; 8];
        mem.read(8, &mut old).unwrap();
        assert_eq!(u64::from_be_bytes(old), invalid);
        assert_eq!(cpu.step(&mem), Step::Executed);
        assert_eq!(cpu.psw.address, 0x3002);
    }
}
