//! What a CPU did in a step of the instruction-step position (D263;
//! GA22-7000-10 pp. 4-3, 12-4): the interruptions it took, the
//! instruction it executed, and the registers that the instruction used
//! or changed, for the operator.
//!
//! The CPU records it itself, since only it knows what it executed: a step
//! takes the pending interruptions first, the target of EXECUTE is not as
//! it is in storage, and storage can change after the instruction. The
//! record begins where the step does, with a start or a restart from the
//! stopped state at instruction step, and is complete where the step's
//! stop is performed ([`Cpu::stepped`]). It belongs to that one step: the
//! next start, a load and a reset drop it, and so does the stop of an
//! address compare, which ends a step otherwise.
//!
//! At the process position no record exists. The instructions of a run
//! ask for none; [`Cpu::step`], the interruptions and the target of an
//! EXECUTE that a run does not execute itself find a null pointer.

use std::cell::Cell;

use crate::cpu::{Cpu, RunState, Step};
use crate::psw::Psw;
use crate::x370::bfpe;

/// The class of an interruption (GA22-7000-10 p. 6-2).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InterruptionClass {
    /// Program.
    Program,
    /// Supervisor call.
    SupervisorCall,
    /// External.
    External,
    /// Input/output.
    Io,
    /// Restart.
    Restart,
}

/// An interruption that the CPU took.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Interruption {
    /// Its class.
    pub class: InterruptionClass,
    /// Its code: for an I/O interruption the I/O address, for a restart
    /// zero.
    pub code: u16,
    /// The new PSW.
    pub psw: Psw,
}

/// An instruction that the CPU executed, or began and could not complete.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Executed {
    /// Its address: that of the PSW, logical where DAT is on; of the
    /// target of EXECUTE, the address that EXECUTE designates.
    pub address: u32,
    /// Its 2, 4 or 6 bytes, as they were executed.
    pub bytes: Vec<u8>,
    /// The CPU has the immediate-and-relative-instruction facility, by
    /// which X'84' and X'85' are BRXH and BRXLE, not S/370's WRITE DIRECT
    /// and READ DIRECT (GA22-7000-10 pp. 10-54, 10-36).
    pub relative: bool,
}

/// The kind of a register.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RegisterKind {
    /// General.
    General,
    /// Control.
    Control,
    /// Floating-point.
    FloatingPoint,
}

/// A register that the instruction used or changed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct UsedRegister {
    /// Its kind.
    pub kind: RegisterKind,
    /// Its number.
    pub number: u8,
    /// Its value before the instruction, 32 bits of a general or a
    /// control register.
    pub before: u64,
    /// Its value after it.
    pub after: u64,
}

/// Why a step executed no instruction.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NotExecuted {
    /// The CPU is in the wait state, or was at its start (p. 12-4).
    Wait,
    /// The fetch of the instruction caused a program interruption.
    Fetch,
    /// The VM assist reflected a page-translation exception to the virtual
    /// machine (GA22-7074-0): that of the fetch, or of an operand of the
    /// instruction, which is then in [`Stepped::executed`].
    Reflected,
    /// The CPU was stopped before it came to one.
    Stopped,
}

/// What the CPU did in a step.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Stepped {
    /// The PSW at the stop.
    pub psw: Psw,
    /// The interruptions taken before the instruction, in their order;
    /// all of them where none was executed.
    pub before: Vec<Interruption>,
    /// The instruction, and after EXECUTE its target.
    pub executed: Vec<Executed>,
    /// Why there is no instruction, or why it was not completed
    /// ([`NotExecuted::Reflected`]).
    pub none: Option<NotExecuted>,
    /// The interruptions taken after the instruction, its own first.
    pub after: Vec<Interruption>,
    /// The registers it used or changed: the general, the control and the
    /// floating-point registers, of each the changed ones first, by their
    /// numbers.
    pub registers: Vec<UsedRegister>,
}

/// The registers, before an instruction or after it.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Registers {
    gpr: [u32; 16],
    cr: [u32; 16],
    fpr: [u64; 16],
}

impl Registers {
    fn of(cpu: &Cpu) -> Self {
        Self {
            gpr: *cpu.gpr,
            cr: cpu.cr,
            fpr: std::array::from_fn(|r| cpu.fp_reg(r)),
        }
    }
}

/// The record of a step in progress.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Recording {
    before: Vec<Interruption>,
    executed: Vec<Executed>,
    after: Vec<Interruption>,
    none: Option<NotExecuted>,
    /// The registers before the instruction.
    registers: Option<Registers>,
    /// [`Executed::relative`] of the CPU.
    relative: bool,
}

/// A CPU's record of a step: in progress, then complete.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Steps {
    recording: Option<Box<Recording>>,
    done: Option<Box<Stepped>>,
    /// The complete record has not been asked for as news.
    news: Cell<bool>,
}

impl Recording {
    /// An instruction is executed, or the target of EXECUTE.
    #[cold]
    pub(crate) fn executes(&mut self, address: u32, text: &[u8]) {
        let bytes = text[..ferrite_isa::length(text[0])].to_vec();
        self.executed.push(Executed {
            address,
            bytes,
            relative: self.relative,
        });
    }

    /// An interruption was taken, whose new PSW is `psw`.
    #[cold]
    pub(crate) fn interrupted(&mut self, class: InterruptionClass, code: u16, psw: Psw) {
        let taken = Interruption { class, code, psw };
        if self.executed.is_empty() {
            self.before.push(taken);
        } else {
            self.after.push(taken);
        }
    }
}

impl Steps {
    /// The record of the step in progress, if one is.
    #[inline(always)]
    pub(crate) fn recording(&mut self) -> Option<&mut Recording> {
        self.recording.as_deref_mut()
    }

    /// The CPU leaves the stopped state, in a step if `step`: what was
    /// recorded before is dropped.
    pub(crate) fn begin(&mut self, step: bool) {
        *self = Self {
            recording: step.then(Box::default),
            ..Self::default()
        };
    }

    /// The step executes no instruction.
    pub(crate) fn executes_none(&mut self, why: NotExecuted) {
        if let Some(r) = self.recording() {
            r.none = Some(why);
        }
    }
}

impl Cpu {
    /// What the CPU did in the step that its last stop ended; none where
    /// that stop ended no step, and since the CPU was started again.
    pub fn stepped(&self) -> Option<&Stepped> {
        self.tests.record.done.as_deref()
    }

    /// [`Self::stepped`] once for each step, for a report of it.
    pub fn stepped_news(&self) -> Option<Box<Stepped>> {
        self.tests
            .record
            .news
            .take()
            .then(|| self.tests.record.done.clone())
            .flatten()
    }

    /// Whether the start function was performed and its step has not begun:
    /// the CPU's next interruption point begins it.
    pub fn step_pending(&self) -> bool {
        self.tests.started
            && self.config.rate(self.cpu_address) == crate::RateControl::InstructionStep
    }

    /// Whether the CPU is in a step: it has left the stopped state for one,
    /// by a start or a restart, and not yet stopped again.
    pub fn in_step(&self) -> bool {
        self.state == RunState::Operating && self.tests.record.recording.is_some()
    }

    /// The CPU comes to the instruction of a step that is recorded.
    #[cold]
    #[inline(never)]
    pub(crate) fn step_record_begins(&mut self) {
        let registers = Registers::of(self);
        let relative = self.installed("immediate-and-relative");
        if let Some(r) = self.tests.record.recording() {
            r.relative = relative;
            r.registers = Some(registers);
            r.executed.clear();
        }
    }

    /// What became of the instruction of a step that is recorded: `step`,
    /// where the PSW was `psw` before it.
    #[cold]
    #[inline(never)]
    pub(crate) fn step_recorded(&mut self, step: &Step, psw: Psw) {
        let moved = self.psw != psw;
        if let Some(r) = self.tests.record.recording() {
            match step {
                Step::FetchException(_) => r.none = Some(NotExecuted::Fetch),
                Step::Validated if moved => r.none = Some(NotExecuted::Reflected),
                // Executed again later: nothing was done yet.
                Step::Validated | Step::Unimplemented(_) => r.executed.clear(),
                _ => {}
            }
        }
    }

    /// The stop of a step is performed: its record is complete.
    #[cold]
    pub(crate) fn step_recording_ends(&mut self) {
        let Some(r) = self.tests.record.recording.take() else {
            return;
        };
        let registers = match &r.registers {
            Some(before) if !r.executed.is_empty() => self.used_registers(before, &r.executed),
            _ => Vec::new(),
        };
        let none = r
            .none
            .or_else(|| r.executed.is_empty().then_some(NotExecuted::Stopped));
        self.tests.record.done = Some(Box::new(Stepped {
            psw: self.psw,
            before: r.before,
            executed: r.executed,
            none,
            after: r.after,
            registers,
        }));
        self.tests.record.news.set(true);
    }

    /// The registers that `executed` used, by the rule of
    /// [`ferrite_isa::registers_used`], or changed: the values `before`
    /// it and those of now, as no interruption changes a register.
    fn used_registers(&self, before: &Registers, executed: &[Executed]) -> Vec<UsedRegister> {
        let mut used = ferrite_isa::RegistersUsed::default();
        for e in executed {
            let mut text = [0u8; 6];
            text[..e.bytes.len()].copy_from_slice(&e.bytes);
            let tables = &ferrite_isa::S370_TABLES;
            let second = tables.second_byte(&text);
            if let Some(insn) = tables.lookup_named(text[0], second, &self.facilities) {
                let u = ferrite_isa::registers_used(insn, &e.bytes);
                used.gpr |= u.gpr;
                used.cr |= u.cr;
                used.fpr |= u.fpr;
            }
        }
        // A register that the CPU does not have is none.
        if !bfpe::installed(&self.facilities) {
            used.fpr &= 0b0101_0101;
        }
        let now = Registers::of(self);
        let wide = |r: &[u32; 16]| r.map(u64::from);
        [
            (
                RegisterKind::General,
                used.gpr,
                wide(&before.gpr),
                wide(&now.gpr),
            ),
            (
                RegisterKind::Control,
                used.cr,
                wide(&before.cr),
                wide(&now.cr),
            ),
            (RegisterKind::FloatingPoint, used.fpr, before.fpr, now.fpr),
        ]
        .into_iter()
        .flat_map(|(kind, used, before, after)| {
            let register = move |n: usize| UsedRegister {
                kind,
                number: n as u8,
                before: before[n],
                after: after[n],
            };
            let changed = (0..16).filter(move |&n| before[n] != after[n]);
            let same = (0..16).filter(move |&n| before[n] == after[n] && used & 1 << n != 0);
            changed.chain(same).map(register)
        })
        .collect()
    }
}

#[cfg(test)]
mod tests {
    use ferrite_mem::MainStorage;

    use super::*;
    use crate::compare::{Action, Compare, Reference, Space};
    use crate::{Configuration, RateControl, Reset};

    /// A CPU stopped at instruction step before `program` at X'1000', in
    /// the BC mode; the new PSWs for restart, external, SVC, program and
    /// I/O interruptions at X'2000' to X'2400', BCR 0,0 at each.
    fn machine(program: &[u8]) -> (Cpu, MainStorage, Configuration) {
        machine_of(program, Configuration::new(1))
    }

    fn machine_of(program: &[u8], config: Configuration) -> (Cpu, MainStorage, Configuration) {
        let mem = MainStorage::new(64 * 1024);
        mem.write(0x1000, program).unwrap();
        for (k, new) in [0u64, 0x58, 0x60, 0x68, 0x78].into_iter().enumerate() {
            let at = 0x2000 + 0x100 * k as u32;
            mem.write(new, &u64::from(at).to_be_bytes()).unwrap();
            mem.write(u64::from(at), &[0x07, 0x00, 0x07, 0x00]).unwrap();
        }
        let mut cpu = config.cpu(0);
        cpu.reset(Reset::InitialCpu);
        cpu.psw = Psw::from_bytes([0, 0, 0, 0, 0, 0, 0x10, 0x00]);
        config
            .set_rate(Some(0), RateControl::InstructionStep)
            .unwrap();
        (cpu, mem, config)
    }

    /// Runs until the CPU stops.
    fn runs(cpu: &mut Cpu, mem: &MainStorage) {
        for _ in 0..100 {
            cpu.run(mem, 100);
            if cpu.state == RunState::Stopped {
                return;
            }
        }
        panic!("no stop");
    }

    /// A start, and what its step did.
    fn step(cpu: &mut Cpu, mem: &MainStorage) -> Stepped {
        cpu.start();
        assert_eq!(cpu.stepped(), None);
        runs(cpu, mem);
        assert_eq!(cpu.stepped_news().as_deref(), cpu.stepped());
        assert_eq!(cpu.stepped_news(), None, "news once");
        cpu.stepped().expect("a step").clone()
    }

    fn general(number: u8, before: u64, after: u64) -> UsedRegister {
        UsedRegister {
            kind: RegisterKind::General,
            number,
            before,
            after,
        }
    }

    /// The class, the code and the address in the new PSW.
    fn taken(list: &[Interruption]) -> Vec<(InterruptionClass, u16, u32)> {
        list.iter()
            .map(|i| (i.class, i.code, i.psw.address))
            .collect()
    }

    /// L 2,0(3,12), then L 2,0(3,12) again: loaded with its old value the
    /// register is shown too, and the changed one comes first.
    #[test]
    fn the_instruction_and_its_registers() {
        let load = [0x58, 0x23, 0xC0, 0x00];
        let (mut cpu, mem, _) = machine(&[load, load].concat());
        mem.write(0x3004, &[0, 1, 0x23, 0x40]).unwrap();
        (cpu.gpr[0], cpu.gpr[3], cpu.gpr[12]) = (9, 4, 0x3000);
        cpu.gpr[2] = 0xFFFF_FFFF;
        let s = step(&mut cpu, &mem);
        let executed = |address| Executed {
            address,
            bytes: load.to_vec(),
            relative: false,
        };
        assert_eq!(s.executed, [executed(0x1000)]);
        assert_eq!(
            s.registers,
            [
                general(2, 0xFFFF_FFFF, 0x1_2340),
                general(3, 4, 4),
                general(12, 0x3000, 0x3000)
            ]
        );
        assert_eq!((s.psw.address, s.none), (0x1004, None));
        assert!(s.before.is_empty() && s.after.is_empty());
        let s = step(&mut cpu, &mem);
        assert_eq!(s.executed, [executed(0x1004)]);
        assert_eq!(s.registers[0], general(2, 0x1_2340, 0x1_2340));
    }

    /// LM 14,1,0(12) wraps; LCTL 1,1,0(12) and LD 2,0(,12).
    #[test]
    fn ranges_control_and_floating_point_registers() {
        let (mut cpu, mem, _) = machine(&[
            0x98, 0xE1, 0xC0, 0x00, 0xB7, 0x11, 0xC0, 0x00, 0x68, 0x20, 0xC0, 0x00,
        ]);
        mem.write(0x3000, &[0x11; 16]).unwrap();
        cpu.gpr[12] = 0x3000;
        let s = step(&mut cpu, &mem);
        let numbers: Vec<u8> = s.registers.iter().map(|r| r.number).collect();
        assert_eq!(numbers, [0, 1, 14, 15, 12]);
        let s = step(&mut cpu, &mem);
        let control = UsedRegister {
            kind: RegisterKind::Control,
            number: 1,
            before: 0,
            after: 0x1111_1111,
        };
        assert_eq!(s.registers, [general(12, 0x3000, 0x3000), control]);
        let s = step(&mut cpu, &mem);
        let floating = UsedRegister {
            kind: RegisterKind::FloatingPoint,
            number: 2,
            before: 0,
            after: 0x1111_1111_1111_1111,
        };
        assert_eq!(s.registers, [general(12, 0x3000, 0x3000), floating]);
    }

    /// EX 1,X'100'(,12): the target MVC as R1 makes it, at its address.
    #[test]
    fn execute_and_its_target() {
        let (mut cpu, mem, _) = machine(&[0x44, 0x10, 0xC1, 0x00]);
        mem.write(0x3100, &[0xD2, 0x00, 0xC2, 0x00, 0x70, 0x00])
            .unwrap();
        (cpu.gpr[1], cpu.gpr[7], cpu.gpr[12]) = (3, 0x3300, 0x3000);
        let s = step(&mut cpu, &mem);
        let of = |address, bytes: &[u8]| Executed {
            address,
            bytes: bytes.to_vec(),
            relative: false,
        };
        assert_eq!(
            s.executed,
            [
                of(0x1000, &[0x44, 0x10, 0xC1, 0x00]),
                of(0x3100, &[0xD2, 0x03, 0xC2, 0x00, 0x70, 0x00])
            ]
        );
        let numbers: Vec<u8> = s.registers.iter().map(|r| r.number).collect();
        assert_eq!(numbers, [1, 7, 12]);
        assert_eq!(s.psw.address, 0x1004);
    }

    /// The interrupt key pending and enabled at the start: its
    /// interruption, then the first instruction of its program, not the
    /// one at the old PSW.
    #[test]
    fn an_interruption_before_the_instruction() {
        let (mut cpu, mem, _) = machine(&[0x1A, 0x11]);
        cpu.psw.system_mask = 0x01;
        cpu.press_interrupt_key();
        let s = step(&mut cpu, &mem);
        assert_eq!(
            taken(&s.before),
            [(InterruptionClass::External, 0x40, 0x2100)]
        );
        assert_eq!(
            s.executed,
            [Executed {
                address: 0x2100,
                bytes: vec![0x07, 0x00],
                relative: false,
            }]
        );
        assert!(s.registers.is_empty() && s.after.is_empty());
    }

    /// SVC 5 whose new PSW enables for the interrupt key: both, in their
    /// order, after the instruction.
    #[test]
    fn two_interruptions_after_the_instruction() {
        let (mut cpu, mem, _) = machine(&[0x0A, 0x05]);
        mem.write(0x60, &[0x01]).unwrap();
        cpu.press_interrupt_key();
        let s = step(&mut cpu, &mem);
        assert!(s.before.is_empty());
        assert_eq!(s.executed[0].bytes, [0x0A, 0x05]);
        assert_eq!(
            taken(&s.after),
            [
                (InterruptionClass::SupervisorCall, 5, 0x2200),
                (InterruptionClass::External, 0x40, 0x2100)
            ]
        );
        assert_eq!(s.psw.address, 0x2100);
    }

    /// In the wait state no instruction, with an interruption or without;
    /// the same where the interruption's new PSW is a wait PSW.
    #[test]
    fn the_wait_state() {
        let (mut cpu, mem, _) = machine(&[0x07, 0x00]);
        (cpu.psw.system_mask, cpu.psw.wait) = (0x01, true);
        for _ in 0..2 {
            let s = step(&mut cpu, &mem);
            assert_eq!(
                (s.none, &s.executed[..]),
                (Some(NotExecuted::Wait), &[][..])
            );
            assert!(s.before.is_empty() && s.registers.is_empty());
        }
        cpu.press_interrupt_key();
        let s = step(&mut cpu, &mem);
        assert_eq!(s.none, Some(NotExecuted::Wait));
        assert_eq!(
            taken(&s.before),
            [(InterruptionClass::External, 0x40, 0x2100)]
        );
        mem.write(0x58, &[0x00, 0x02]).unwrap();
        cpu.psw.system_mask = 0x01;
        cpu.press_interrupt_key();
        let s = step(&mut cpu, &mem);
        assert_eq!((s.none, s.before.len()), (Some(NotExecuted::Wait), 1));
    }

    /// An instruction with a program interruption is shown with it; one
    /// that cannot be fetched is none; an operation code of no
    /// instruction uses no register.
    #[test]
    fn program_interruptions() {
        // L 2,1(,12), 12 beyond storage: an addressing exception.
        let (mut cpu, mem, _) = machine(&[0x58, 0x20, 0xC0, 0x00]);
        cpu.gpr[12] = 0x0010_0000;
        let s = step(&mut cpu, &mem);
        assert_eq!(s.executed.len(), 1);
        assert_eq!(taken(&s.after), [(InterruptionClass::Program, 5, 0x2300)]);
        assert_eq!(s.registers.len(), 2);
        assert!(s.registers.iter().all(|r| r.before == r.after));
        // At an odd address.
        cpu.psw.address = 0x1001;
        let s = step(&mut cpu, &mem);
        assert_eq!(s.none, Some(NotExecuted::Fetch));
        assert_eq!(taken(&s.before), [(InterruptionClass::Program, 6, 0x2300)]);
        // X'FF'.
        let (mut cpu, mem, _) = machine(&[0xFF, 0x11, 0x22, 0x33, 0x44, 0x55]);
        let s = step(&mut cpu, &mem);
        assert_eq!(s.executed[0].bytes, [0xFF, 0x11, 0x22, 0x33, 0x44, 0x55]);
        assert!(s.registers.is_empty());
        assert_eq!(taken(&s.after), [(InterruptionClass::Program, 1, 0x2300)]);
    }

    /// An invalid new PSW is an interruption of its own.
    #[test]
    fn an_early_exception_is_listed() {
        let (mut cpu, mem, _) = machine(&[0x0A, 0x05]);
        mem.write(0x60, &[0x80, 0x08, 0, 0]).unwrap();
        let s = step(&mut cpu, &mem);
        let codes: Vec<u16> = s.after.iter().map(|i| i.code).collect();
        assert_eq!(codes, [5, 6]);
        assert_eq!(s.after[1].class, InterruptionClass::Program);
    }

    /// X'84' without the facility that makes it BRXH is WRITE DIRECT, an
    /// operation exception; its only register is the base.
    #[test]
    fn a_code_of_two_facilities() {
        let program = [0x84, 0x24, 0xC0, 0x10];
        let (mut cpu, mem, _) = machine(&program);
        cpu.gpr[12] = 0x4000;
        let s = step(&mut cpu, &mem);
        assert!(!s.executed[0].relative);
        assert_eq!(s.registers, [general(12, 0x4000, 0x4000)]);
        let i = crate::facilities(&["immediate-and-relative".to_string()]).unwrap();
        let (mut cpu, mem, _) = machine_of(&program, Configuration::with_facilities(1, i.set));
        let s = step(&mut cpu, &mem);
        assert!(s.executed[0].relative);
        let numbers: Vec<u8> = s.registers.iter().map(|r| r.number).collect();
        assert_eq!(numbers, [2, 4, 5]);
    }

    /// COMPARE LOGICAL LONG uses all four registers of its pairs, also
    /// those that keep their values.
    #[test]
    fn the_registers_of_pairs() {
        let (mut cpu, mem, _) = machine(&[0x0F, 0x24, 0x07, 0x00]);
        (cpu.gpr[2], cpu.gpr[3]) = (0x4000, 0x20);
        (cpu.gpr[4], cpu.gpr[5]) = (0x8000, 0);
        let s = step(&mut cpu, &mem);
        let numbers: Vec<(u8, bool)> = s
            .registers
            .iter()
            .map(|r| (r.number, r.before != r.after))
            .collect();
        assert_eq!(numbers, [(2, true), (3, true), (4, false), (5, false)]);
    }

    /// The stop of a compare has no record, not that of the step before
    /// it either; nor has the stop of the stop key.
    #[test]
    fn stops_that_end_no_step() {
        let (mut cpu, mem, config) = machine(&[0x07, 0x00, 0x50, 0x00, 0x03, 0x00]);
        step(&mut cpu, &mem);
        let compare = |reference, address| Compare {
            reference,
            address,
            space: Space::Logical,
            action: Action::Stop,
            cpu: None,
        };
        // Before the instruction, then at the end of its store.
        config
            .set_compare(compare(Reference::Instruction, 0x1002))
            .unwrap();
        config
            .set_compare(compare(Reference::Store, 0x300))
            .unwrap();
        for address in [0x1002, 0x1006] {
            cpu.start();
            runs(&mut cpu, &mem);
            assert_eq!(cpu.psw.address, address);
            assert_eq!((cpu.stepped(), cpu.stepped_news()), (None, None));
            assert_eq!(cpu.tests.record.recording(), None);
        }
        config.clear_compare(None);
        config.set_rate(None, RateControl::Process).unwrap();
        cpu.psw.address = 0x1000;
        cpu.start();
        cpu.run(&mem, 1);
        cpu.stop();
        runs(&mut cpu, &mem);
        assert_eq!(cpu.stepped(), None);
    }

    /// A reset and a load drop the record; a restart from the stopped
    /// state makes one, its interruption first.
    #[test]
    fn a_restart_a_reset_and_a_load() {
        let (mut cpu, mem, _) = machine(&[0x07, 0x00, 0x07, 0x00]);
        step(&mut cpu, &mem);
        cpu.restart();
        while cpu.stepped().is_none_or(|s| s.before.is_empty()) {
            cpu.run(&mem, 100);
        }
        let s = cpu.stepped().unwrap();
        assert_eq!(taken(&s.before), [(InterruptionClass::Restart, 0, 0x2000)]);
        assert_eq!(s.executed[0].address, 0x2000);
        cpu.reset(Reset::Cpu);
        assert_eq!(cpu.stepped(), None);
        step(&mut cpu, &mem);
        cpu.end_load(cpu.psw, RateControl::Process);
        assert_eq!((cpu.state, cpu.stepped()), (RunState::Stopped, None));
    }

    /// Two CPUs step, each with its own record.
    #[test]
    fn two_cpus() {
        let (mut cpu, mem, config) = machine_of(&[0x1A, 0x12], Configuration::new(2));
        config.set_rate(None, RateControl::InstructionStep).unwrap();
        let mut other = config.cpu(1);
        other.reset(Reset::InitialCpu);
        other.psw = Psw::from_bytes([0, 0, 0, 0, 0, 0, 0x20, 0x00]);
        let (a, b) = (step(&mut cpu, &mem), step(&mut other, &mem));
        assert_eq!(a.executed[0].address, 0x1000);
        assert_eq!(b.executed[0].address, 0x2000);
        assert_eq!(cpu.stepped(), Some(&a));
    }

    /// Every register that an instruction changes is one that the rule
    /// says it uses, for each instruction of the catalogue but those the
    /// rule does not cover, with all facilities that can be installed and
    /// operands at random.
    #[test]
    fn the_rule_has_every_changed_register() {
        let all: Vec<String> = ferrite_isa::S370_FACILITIES
            .iter()
            .filter(|f| f.state == ferrite_isa::FacilityState::Optional)
            .map(|f| f.id.to_string())
            .collect();
        // Some exclude each other: each alone, beside the standard ones.
        let sets: Vec<_> = all
            .iter()
            .filter_map(|id| crate::facilities(std::slice::from_ref(id)).ok())
            .map(|i| i.set)
            .collect();
        let mut x = 0x1234_5678_9ABC_DEFFu64;
        let mut random = || {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            x
        };
        let mut changing = std::collections::BTreeSet::new();
        for insn in ferrite_isa::S370_TABLES.instructions() {
            let first = (insn.opcode >> if insn.opcode_bytes == 2 { 8 } else { 0 }) as u8;
            if matches!(first, 0x83 | 0x75 | 0xE5 | 0xE6) || insn.mnemonic.is_empty() {
                continue;
            }
            let index = insn.facility.index;
            let standard = ferrite_isa::S370_STANDARD_FACILITIES;
            let Some(set) = std::iter::once(&standard)
                .chain(&sets)
                .find(|s| s.contains(index))
            else {
                continue;
            };
            for _ in 0..40 {
                let (mut cpu, mem, _) = machine_of(&[], Configuration::with_facilities(1, *set));
                let mut text = random().to_be_bytes()[..6].to_vec();
                text[0] = first;
                if insn.opcode_bytes == 2 {
                    let second = insn.opcode as u8;
                    let mut whole = [0u8; 6];
                    whole.copy_from_slice(&text);
                    if ferrite_isa::S370_TABLES.second_in_sixth_byte(first) {
                        text[5] = second;
                    } else if insn.extension {
                        text[1] = text[1] & 0xF0 | second;
                    } else {
                        text[1] = second;
                    }
                }
                mem.write(0x1000, &text).unwrap();
                // Small even values, so that addresses and lengths fit.
                for r in 0..16 {
                    cpu.gpr[r] = (random() as u32 & 0x3F8) + 0x4000;
                    if random() & 3 == 0 {
                        cpu.gpr[r] = random() as u32 & 0x7F;
                    }
                    cpu.set_fp_reg(r, random());
                }
                let s = step(&mut cpu, &mem);
                let Some(executed) = s.executed.first() else {
                    continue;
                };
                let used = ferrite_isa::registers_used(insn, &executed.bytes);
                for r in s.registers.iter().filter(|r| r.before != r.after) {
                    let mask = match r.kind {
                        RegisterKind::General => used.gpr,
                        // What the program-authorization instructions load.
                        RegisterKind::Control if matches!(insn.mnemonic, "PC" | "PT" | "SSAR") => {
                            continue;
                        }
                        RegisterKind::Control => used.cr,
                        RegisterKind::FloatingPoint => used.fpr,
                    };
                    assert!(
                        mask & 1 << r.number != 0,
                        "{} {:02X?}: {r:?}",
                        insn.mnemonic,
                        executed.bytes
                    );
                    changing.insert(insn.mnemonic);
                }
            }
        }
        assert!(changing.len() > 200, "{}: {changing:?}", changing.len());
    }
}
