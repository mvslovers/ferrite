//! Program-event recording (GA22-7000-10, "Program-Event Recording",
//! pp. 4-15 to 4-23).
//!
//! PER is enabled in the EC mode by PSW bit 1 and the event masks in CR9
//! bits 0-3: successful branching, instruction fetching, storage
//! alteration and general-register alteration. CR10 and CR11 designate the
//! storage area for instruction fetching and storage alteration, CR9 bits
//! 16-31 the registers. The controls in effect at the start of an
//! instruction decide (p. 4-16).
//!
//! The events of an instruction are reported together by a program
//! interruption with code bit 8 set, alone or with the program exception
//! that ends the instruction (pp. 4-17, 6-15). Following the figure
//! "Concurrent PER Events and Program Interruptions" (p. 4-22), a
//! nullified instruction reports only instruction fetching; a suppressed
//! one has stored nothing and altered no register, so it reports only
//! instruction fetching too; a terminated one also reports what it stored
//! and altered; branching is recognized only when the branch is taken.
//! An interruptible instruction (MOVE LONG, COMPARE LOGICAL LONG) whose
//! later unit of operation is nullified reports the events of its
//! completed units (the figure's note 1, p. 4-22; p. 4-21, rules 2 and
//! 3), and none of the unit that is nullified.

use crate::cpu::{ADDR_MASK, Cpu};

/// PER event bits, in the order of CR9 bits 0-3 and of the PER code in
/// bits 0-3 of location 150.
pub(crate) const BRANCH: u8 = 0x8;
pub(crate) const FETCH: u8 = 0x4;
pub(crate) const STORE: u8 = 0x2;
pub(crate) const REGISTER: u8 = 0x1;
/// Not an event: an interruptible instruction completed units of
/// operation before the exception that ends it ([`Cpu::per_partial`]).
const PARTIAL: u8 = 0x10;

/// PSW bit 1: PER mask.
const PER_MASK: u8 = 0x40;

/// The PER controls in effect for an instruction.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct PerControls {
    /// The event masks (CR9 bits 0-3).
    events: u8,
    /// The general-register masks (CR9 bits 16-31, GR0 leftmost).
    registers: u16,
    /// Starting and ending address of the storage area (CR10, CR11 bits
    /// 8-31).
    start: u32,
    end: u32,
}

impl PerControls {
    /// Whether an address is in the storage area: from the starting
    /// address up to and including the ending address, wrapping from the
    /// largest address to zero when the ending address is lower (p. 4-18).
    fn in_area(&self, addr: u32) -> bool {
        let addr = addr & ADDR_MASK;
        if self.start <= self.end {
            (self.start..=self.end).contains(&addr)
        } else {
            addr >= self.start || addr <= self.end
        }
    }
}

impl Cpu {
    /// The PER controls, if PER is enabled for any event.
    /// PER is in effect: an instruction may cause PER events.
    #[inline]
    pub(crate) fn per_controls_in_effect(&self) -> bool {
        self.per_controls().is_some()
    }

    #[inline]
    fn per_controls(&self) -> Option<PerControls> {
        if !self.psw.ec || self.psw.system_mask & PER_MASK == 0 {
            return None;
        }
        let events = (self.cr[9] >> 28) as u8;
        (events != 0).then_some(PerControls {
            events,
            registers: self.cr[9] as u16,
            start: self.cr[10] & ADDR_MASK,
            end: self.cr[11] & ADDR_MASK,
        })
    }

    /// Records an event of a type for which PER is enabled.
    fn per_event(&self, event: u8, enabled: impl FnOnce(&PerControls) -> bool) {
        if let Some(c) = self.per.get()
            && c.events & event != 0
            && enabled(&c)
        {
            self.per_events.set(self.per_events.get() | event);
        }
    }

    /// Starts recording for the instruction at `addr`, which has been
    /// fetched: its fetch is an event if its first byte is in the area.
    #[inline]
    pub(crate) fn per_start(&mut self, addr: u32) {
        let controls = self.per_controls();
        self.per.set(controls);
        self.gpr
            .record(controls.is_some_and(|c| c.events & REGISTER != 0));
        // Without PER nothing is recorded; the rest is reset when PER is
        // in effect for an instruction.
        if controls.is_none() {
            return;
        }
        self.per_events.set(0);
        self.per_store_area.set(false);
        self.per_stored.set(false);
        self.gpr.take_altered();
        self.per_fetch(addr);
    }

    /// Instruction fetching: the first byte of the instruction, or of the
    /// target of EXECUTE, is in the area (pp. 4-18, 4-19).
    pub(crate) fn per_fetch(&self, addr: u32) {
        self.per_event(FETCH, |c| c.in_area(addr));
    }

    /// A store-type access to a byte at a logical address; it is a
    /// storage-alteration event if the byte is in the area and the
    /// instruction stores (pp. 4-19, 4-20).
    pub(crate) fn per_store(&self, logical: u32) {
        if let Some(c) = self.per.get()
            && c.events & STORE != 0
            && c.in_area(logical)
        {
            self.per_store_area.set(true);
        }
    }

    /// Successful branching (p. 4-19).
    pub(crate) fn per_branch(&self) {
        self.per_event(BRANCH, |_| true);
    }

    /// An interruptible instruction that an exception ends after it
    /// completed units of operation: their events are indicated also when
    /// the exception nullifies the current unit (the figure's note 1,
    /// p. 4-22). The instruction records no event of that unit.
    pub(crate) fn per_partial(&self) {
        if self.per.get().is_some() {
            self.per_events.set(self.per_events.get() | PARTIAL);
        }
    }

    /// Ends recording: the events of the instruction, given whether it
    /// was nullified.
    #[inline]
    pub(crate) fn per_finish(&mut self, nullified: bool) -> u8 {
        let Some(c) = self.per.take() else {
            return 0;
        };
        let mut events = self.per_events.get();
        let partial = events & PARTIAL != 0;
        events &= !PARTIAL;
        if self.per_store_area.get() && self.per_stored.get() {
            events |= STORE;
        }
        if c.events & REGISTER != 0 && self.gpr.take_altered() & c.registers != 0 {
            events |= REGISTER;
        }
        if nullified && !partial {
            events & FETCH
        } else {
            events
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{ProgramException, Psw, Step};
    use ferrite_mem::MainStorage;

    /// A CPU at X'1000' in the EC mode with PER enabled for `events` on
    /// all registers and the storage area `start` to `end`. The program
    /// and SVC new PSWs are EC-mode PSWs at X'2000' and X'3000' without
    /// PER.
    fn setup(code: &[u8], events: u8, start: u32, end: u32) -> (Cpu, MainStorage) {
        let mem = MainStorage::new(64 * 1024);
        mem.write(0x1000, code).unwrap();
        mem.write(104, &[0x00, 0x08, 0, 0, 0, 0, 0x20, 0x00])
            .unwrap();
        mem.write(96, &[0x00, 0x08, 0, 0, 0, 0, 0x30, 0x00])
            .unwrap();
        let mut cpu = Cpu::new();
        cpu.psw = Psw::from_bytes([0x40, 0x08, 0, 0, 0, 0, 0x10, 0x00]);
        cpu.cr[9] = u32::from(events) << 28 | 0xFFFF;
        cpu.cr[10] = start;
        cpu.cr[11] = end;
        (cpu, mem)
    }

    /// The PER code at location 150 and the PER address at 153-155.
    fn per_code(mem: &MainStorage) -> (u8, u32) {
        let code = mem.read_u16(150).unwrap();
        ((code >> 12) as u8, mem.read_u32(152).unwrap())
    }

    #[test]
    fn storage_area_wraps() {
        let c = PerControls {
            events: FETCH,
            registers: 0,
            start: 0x00FF_FFF0,
            end: 0x10,
        };
        assert!(c.in_area(0x00FF_FFFF) && c.in_area(0) && c.in_area(0x10));
        assert!(!c.in_area(0x11) && !c.in_area(0x00FF_FFEF));
    }

    #[test]
    fn shift_left_alters_a_register() {
        let (mut cpu, mem) = setup(&[0x8B, 0x30, 0x00, 0x01], REGISTER, 0, 0); // SLA 3,1
        assert_eq!(
            cpu.step(&mem),
            Step::ProgramInterruption(ProgramException::Per)
        );
        assert_eq!(per_code(&mem), (REGISTER, 0x1000));
        // Overflow completes the instruction: both are reported.
        let (mut cpu, mem) = setup(&[0x8B, 0x30, 0x00, 0x01], REGISTER, 0, 0);
        cpu.gpr[3] = 0x4000_0000;
        cpu.psw.program_mask = Psw::FIXED_POINT_OVERFLOW;
        assert_eq!(
            cpu.step(&mem),
            Step::ProgramInterruption(ProgramException::FixedPointOverflow)
        );
        assert_eq!(mem.read_u16(142).unwrap(), 0x0088);
    }

    #[test]
    fn supervisor_call_then_per() {
        let (mut cpu, mem) = setup(&[0x0A, 0x07], FETCH, 0x1000, 0x1000); // SVC 7
        assert_eq!(cpu.step(&mem), Step::SupervisorCall(7));
        // The SVC old PSW, then the program old PSW from the SVC new PSW.
        assert_eq!(mem.read_u64(32).unwrap(), 0x4008_0000_0000_1002);
        assert_eq!(mem.read_u64(40).unwrap(), 0x0008_0000_0000_3000);
        assert_eq!(mem.read_u16(142).unwrap(), 0x0080);
        assert_eq!(per_code(&mem), (FETCH, 0x1000));
        assert_eq!(cpu.psw.address, 0x2000);
    }

    #[test]
    fn branch_not_taken_and_compare_and_swap() {
        // BC 0: no branch event. CS unequal stores the unchanged value
        // back (model choice, as on the oracle): a storage-alteration
        // event.
        let (mut cpu, mem) = setup(
            &[0x47, 0x00, 0x00, 0x00, 0xBA, 0x12, 0x05, 0x00],
            BRANCH | STORE,
            0,
            0x00FF_FFFF,
        );
        cpu.gpr[1] = 1;
        assert_eq!(cpu.step(&mem), Step::Executed);
        assert_eq!(
            cpu.step(&mem),
            Step::ProgramInterruption(ProgramException::Per)
        );
        assert_eq!(per_code(&mem), (STORE, 0x1004));
    }

    #[test]
    fn compare_and_swap_alters_every_byte_of_its_operand() {
        // "all or part of an operand" in the area is an event
        // (GA22-7000-10, p. 4-19): CS 1,2,X'500' and CDS 2,4,X'500' with
        // an area of one byte, before, in and after the operand.
        for (code, len) in [([0xBA, 0x12, 0x05, 0x00], 4), ([0xBB, 0x24, 0x05, 0x00], 8)] {
            for at in 0x4FF..=0x508 {
                let (mut cpu, mem) = setup(&code, STORE, at, at);
                let step = cpu.step(&mem);
                if (0x500..0x500 + len).contains(&at) {
                    assert_eq!(
                        step,
                        Step::ProgramInterruption(ProgramException::Per),
                        "{at:X}"
                    );
                    assert_eq!(per_code(&mem), (STORE, 0x1000));
                } else {
                    assert_eq!(step, Step::Executed, "{at:X}");
                }
            }
        }
    }

    #[test]
    fn nullified_instruction_reports_only_fetching() {
        // L 1,X'800' with DAT on and an invalid segment: page tables are
        // not set up, CR1 designates a segment table of zeros (invalid
        // bit off, page table at 0 of length 0), CR0 4K/64K.
        let (mut cpu, mem) = setup(&[0x58, 0x10, 0x08, 0x00], FETCH | REGISTER, 0x1000, 0x1000);
        cpu.psw = Psw::from_bytes([0x44, 0x08, 0, 0, 0, 0, 0x10, 0x00]);
        cpu.cr[0] = 0x0080_0000;
        cpu.cr[1] = 0x0000_4000;
        mem.write(0x4000, &[0x00, 0x00, 0x00, 0x01]).unwrap(); // segment 0 invalid
        assert_eq!(
            cpu.step(&mem),
            Step::FetchException(ProgramException::SegmentTranslation)
        );
        // The instruction itself could not be fetched: no PER.
        assert_eq!(mem.read_u16(142).unwrap(), 0x0010);
    }

    #[test]
    fn bc_mode_disables_per() {
        let (mut cpu, mem) = setup(&[0x1A, 0x11], REGISTER, 0, 0); // AR 1,1
        cpu.psw = Psw::from_bytes([0x40, 0x00, 0, 0, 0, 0, 0x10, 0x00]);
        assert_eq!(cpu.step(&mem), Step::Executed);
    }
}

#[cfg(test)]
mod more_tests {
    use super::*;
    use crate::{ProgramException, Psw, Step};
    use ferrite_mem::MainStorage;

    fn setup(code: &[u8], events: u8) -> (Cpu, MainStorage) {
        let mem = MainStorage::new(64 * 1024);
        mem.write(0x1000, code).unwrap();
        mem.write(104, &[0x00, 0x08, 0, 0, 0, 0, 0x20, 0x00])
            .unwrap();
        let mut cpu = Cpu::new();
        cpu.psw = Psw::from_bytes([0x40, 0x08, 0, 0, 0, 0, 0x10, 0x00]);
        cpu.cr[9] = u32::from(events) << 28 | 0xFFFF;
        cpu.cr[11] = 0x00FF_FFFF;
        (cpu, mem)
    }

    #[test]
    fn execute_target_events_have_the_address_of_execute() {
        // EX 0,X'800' of LR 1,2: register alteration.
        let (mut cpu, mem) = setup(&[0x44, 0x00, 0x08, 0x00], REGISTER);
        mem.write(0x800, &[0x18, 0x12]).unwrap();
        assert_eq!(
            cpu.step(&mem),
            Step::ProgramInterruption(ProgramException::Per)
        );
        assert_eq!(mem.read_u32(152).unwrap(), 0x1000);
        // ILC 2 of EXECUTE.
        assert_eq!(mem.read_u8(141).unwrap(), 4);
    }

    #[test]
    fn execute_target_that_cannot_be_fetched_is_a_fetch_event_by_its_address() {
        // EX 0,0(9) with the area at the target alone. An access
        // exception for the target: the event is indicated with it,
        // which the manual leaves open (p. 4-20; model choice, as on the
        // oracle). A target at an odd address: no event.
        for (target, exception, code) in [
            (0x0001_0000, ProgramException::Addressing, 0x0085),
            (0x0000_0801, ProgramException::Specification, 0x0006),
        ] {
            let (mut cpu, mem) = setup(&[0x44, 0x00, 0x90, 0x00], FETCH);
            cpu.gpr[9] = target;
            (cpu.cr[10], cpu.cr[11]) = (target, target);
            assert_eq!(cpu.step(&mem), Step::ProgramInterruption(exception));
            assert_eq!(mem.read_u16(142).unwrap(), code);
            if code & 0x80 != 0 {
                assert_eq!(mem.read_u8(150).unwrap(), FETCH << 4);
                assert_eq!(mem.read_u32(152).unwrap(), 0x1000);
            }
        }
        // The target elsewhere than the area: the exception alone.
        let (mut cpu, mem) = setup(&[0x44, 0x00, 0x90, 0x00], FETCH);
        cpu.gpr[9] = 0x0001_0000;
        (cpu.cr[10], cpu.cr[11]) = (0x3000, 0x3000);
        assert_eq!(
            cpu.step(&mem),
            Step::ProgramInterruption(ProgramException::Addressing)
        );
        assert_eq!(mem.read_u16(142).unwrap(), 0x0005);
    }

    #[test]
    fn an_instruction_whose_fetch_is_prohibited_is_no_fetch_event() {
        // The area is the first address beyond storage alone. An access
        // exception for an instruction's first halfword is reported
        // without the event (p. 4-20, rule 1), by whatever path the CPU
        // comes to the instruction: a branch, the sequence, or a PSW
        // that LPSW loads. Hercules indicates the event in all three
        // (H57).
        let beyond = 0x0001_0000;
        let programs: [(u32, &[u8]); 3] = [
            // BCR 15,2
            (0x1000, &[0x07, 0xF2]),
            // LR 1,2 in the last two bytes of storage
            (0xFFFE, &[0x18, 0x12]),
            // LPSW X'200'
            (0x1000, &[0x82, 0x00, 0x02, 0x00]),
        ];
        for (at, program) in programs {
            let (mut cpu, mem) = setup(&[], FETCH);
            mem.write(u64::from(at), program).unwrap();
            mem.write(0x200, &[0x40, 0x08, 0, 0, 0, 0x01, 0x00, 0x00])
                .unwrap();
            cpu.psw.address = at;
            cpu.gpr[2] = beyond;
            (cpu.cr[10], cpu.cr[11]) = (beyond, beyond);
            assert_eq!(cpu.step(&mem), Step::Executed, "at {at:X}");
            assert_eq!(cpu.psw.address, beyond, "at {at:X}");
            assert_eq!(
                cpu.step(&mem),
                Step::FetchException(ProgramException::Addressing),
                "at {at:X}"
            );
            assert_eq!(mem.read_u16(142).unwrap(), 0x0005, "at {at:X}");
        }
        // The same three with an instruction that can be fetched there:
        // the event.
        let (mut cpu, mem) = setup(&[0x07, 0xF2], FETCH);
        mem.write(0x3000, &[0x18, 0x12]).unwrap();
        cpu.gpr[2] = 0x3000;
        (cpu.cr[10], cpu.cr[11]) = (0x3000, 0x3000);
        assert_eq!(cpu.step(&mem), Step::Executed);
        assert_eq!(
            cpu.step(&mem),
            Step::ProgramInterruption(ProgramException::Per)
        );
        assert_eq!(mem.read_u8(150).unwrap(), FETCH << 4);
        assert_eq!(mem.read_u32(152).unwrap(), 0x3000);
    }

    #[test]
    fn ssm_turning_per_off_reports_its_event() {
        // SSM X'800' with a zero byte: PER off; instruction fetching.
        let (mut cpu, mem) = setup(&[0x80, 0x00, 0x08, 0x00], FETCH);
        assert_eq!(
            cpu.step(&mem),
            Step::ProgramInterruption(ProgramException::Per)
        );
        assert_eq!(mem.read_u8(150).unwrap(), FETCH << 4);
        assert_eq!(mem.read_u8(40).unwrap(), 0);
    }

    #[test]
    fn a_register_is_altered_when_a_value_is_placed_in_it() {
        // The paragraph on general-register alteration (p. 4-20). All
        // registers and storage are zero, so that no value changes; the
        // register whose mask bit is on alone, and whether the
        // instruction alters it.
        let cases: [(&str, &[u8], usize, bool); 17] = [
            ("LR 7,7", &[0x18, 0x77], 7, true),
            ("SLR 7,7", &[0x1F, 0x77], 7, true),
            ("LA 7,0(7)", &[0x41, 0x77, 0x00, 0x00], 7, true),
            ("AH 7,X'800'", &[0x4A, 0x70, 0x08, 0x00], 7, true),
            ("SRL 7,0", &[0x88, 0x70, 0x00, 0x00], 7, true),
            ("SLA 7,0", &[0x8B, 0x70, 0x00, 0x00], 7, true),
            ("BXH 7,8,X'800'", &[0x86, 0x78, 0x08, 0x00], 7, true),
            ("BXLE 7,8,X'800'", &[0x87, 0x78, 0x08, 0x00], 7, true),
            // Both lengths zero.
            ("MVCL 4,6", &[0x0E, 0x46], 4, true),
            ("MVCL 4,6", &[0x0E, 0x46], 7, true),
            ("CLCL 4,6", &[0x0F, 0x46], 5, true),
            ("CLCL 4,6", &[0x0F, 0x46], 6, true),
            ("ICM 7,1,X'800'", &[0xBF, 0x71, 0x08, 0x00], 7, true),
            // "Not considered to alter the general register when the
            // mask is zero".
            ("ICM 7,0,X'800'", &[0xBF, 0x70, 0x08, 0x00], 7, false),
            // Equal operands: no register is replaced.
            ("CS 7,8,X'800'", &[0xBA, 0x78, 0x08, 0x00], 7, false),
            ("CDS 6,8,X'800'", &[0xBB, 0x68, 0x08, 0x00], 6, false),
            ("CR 7,7", &[0x19, 0x77], 7, false),
        ];
        for (name, code, register, altered) in cases {
            let (mut cpu, mem) = setup(code, 0);
            cpu.cr[9] = 0x1000_0000 | 0x8000 >> register;
            let step = cpu.step(&mem);
            if altered {
                let per = Step::ProgramInterruption(ProgramException::Per);
                assert_eq!(step, per, "{name}, register {register}");
                assert_eq!(mem.read_u8(150).unwrap(), REGISTER << 4, "{name}");
            } else {
                assert_eq!(step, Step::Executed, "{name}, register {register}");
            }
        }
        // CS with unequal operands loads the first.
        let (mut cpu, mem) = setup(&[0xBA, 0x78, 0x08, 0x00], REGISTER);
        cpu.gpr[7] = 1;
        let per = Step::ProgramInterruption(ProgramException::Per);
        assert_eq!(cpu.step(&mem), per);
    }

    #[test]
    fn load_control_is_judged_by_the_controls_before_it() {
        // LCTL 9,11,X'800'. The controls it loads are not those of its
        // own events (p. 4-16): the fetch is one with the mask or the
        // area taken away, and none with them given.
        let on = [0x4000_FFFF, 0x1000, 0x1000];
        let no_mask = [0x3000_FFFF, 0x1000, 0x1000];
        let elsewhere = [0x4000_FFFF, 0x5000, 0x5000];
        for (before, after, event) in [
            (on, on, true),
            (on, no_mask, true),
            (on, elsewhere, true),
            (no_mask, on, false),
            (elsewhere, on, false),
        ] {
            let (mut cpu, mem) = setup(&[0xB7, 0x9B, 0x08, 0x00], 0);
            for (k, value) in after.into_iter().enumerate() {
                mem.write(0x800 + 4 * k as u64, &u32::to_be_bytes(value))
                    .unwrap();
            }
            cpu.cr[9..12].copy_from_slice(&before);
            let step = cpu.step(&mem);
            assert_eq!(cpu.cr[9..12], after);
            if event {
                assert_eq!(step, Step::ProgramInterruption(ProgramException::Per));
                assert_eq!(mem.read_u8(150).unwrap(), FETCH << 4);
            } else {
                assert_eq!(step, Step::Executed);
            }
        }
    }

    #[test]
    fn mvcl_reports_the_stores_of_its_completed_units() {
        // MVCL 2,4: 512 bytes from X'3000' to X'FF00', so that the unit
        // at X'10000' (beyond the 64K of storage) is an addressing
        // exception after 256 bytes moved, termination for PER (p. 4-21,
        // rule 4). The events that occurred are indicated with the
        // exception; the store that the exception prevents is no event
        // (p. 4-19), which a model may indicate all the same (the figure
        // on p. 4-22, note 2) and Ferrite does not.
        for (area, code) in [(0xFF80, 0x0085), (0x1_0000, 0x0005), (0x1_0080, 0x0005)] {
            let (mut cpu, mem) = setup(&[0x0E, 0x24], STORE);
            (cpu.gpr[2], cpu.gpr[3], cpu.gpr[4], cpu.gpr[5]) = (0xFF00, 0x200, 0x3000, 0x200);
            (cpu.cr[10], cpu.cr[11]) = (area, area);
            assert_eq!(
                cpu.step(&mem),
                Step::ProgramInterruption(ProgramException::Addressing),
                "area {area:X}"
            );
            assert_eq!(mem.read_u16(142).unwrap(), code, "area {area:X}");
            assert_eq!((cpu.gpr[2], cpu.gpr[3]), (0x1_0000, 0x100));
        }
    }

    /// With DAT on (4K pages, 64K segments), segment 0 at its own
    /// addresses and page 9 invalid: X'9000' is a page-translation
    /// exception, which nullifies the unit of operation.
    fn with_page_9_invalid(cpu: &mut Cpu, mem: &MainStorage) {
        cpu.psw.system_mask |= 0x04;
        cpu.cr[0] = 0x0080_0000;
        cpu.cr[1] = 0x6000;
        mem.write(0x6000, &[0xF0, 0x00, 0x70, 0x00]).unwrap();
        for p in 0..16u16 {
            let pte = if p == 9 { 0x0098 } else { p << 4 };
            mem.write(0x7000 + 2 * u64::from(p), &pte.to_be_bytes())
                .unwrap();
        }
    }

    #[test]
    fn a_nullified_unit_leaves_the_events_of_the_completed_ones() {
        // MVCL 2,4 of X'200' bytes from X'3000' to X'8F00': the page of
        // X'9000' is invalid after X'100' bytes. The events of the units
        // completed are indicated with the exception, those of the unit
        // that is nullified are not (the figure's note 1, p. 4-22).
        for (events, area, code, per) in [
            (STORE, 0x8F80, 0x0091, STORE),
            (STORE, 0x9000, 0x0011, 0),
            (REGISTER, 0, 0x0091, REGISTER),
            (STORE | REGISTER, 0x8F80, 0x0091, STORE | REGISTER),
        ] {
            let (mut cpu, mem) = setup(&[0x0E, 0x24], events);
            with_page_9_invalid(&mut cpu, &mem);
            (cpu.gpr[2], cpu.gpr[3], cpu.gpr[4], cpu.gpr[5]) = (0x8F00, 0x200, 0x3000, 0x200);
            (cpu.cr[10], cpu.cr[11]) = (area, area);
            assert_eq!(
                cpu.step(&mem),
                Step::ProgramInterruption(ProgramException::PageTranslation)
            );
            assert_eq!(mem.read_u16(142).unwrap(), code, "{events:X} {area:X}");
            if per != 0 {
                assert_eq!(mem.read_u8(150).unwrap(), per << 4);
                assert_eq!(mem.read_u32(152).unwrap(), 0x1000);
            }
            assert_eq!((cpu.gpr[2], cpu.gpr[3]), (0x9000, 0x100));
            // The old PSW designates MVCL again: the unit is nullified.
            assert_eq!(mem.read_u32(44).unwrap() & 0x00FF_FFFF, 0x1000);
        }
        // CLCL 2,4 of X'1200' equal bytes from X'8000' and X'3000': the
        // page of X'9000' after two units of X'700'; with less than a
        // unit compared, nothing was completed and nothing is indicated.
        for (from, code) in [(0x8000, 0x0091), (0x8F00, 0x0011)] {
            let (mut cpu, mem) = setup(&[0x0F, 0x24], REGISTER);
            with_page_9_invalid(&mut cpu, &mem);
            (cpu.gpr[2], cpu.gpr[3], cpu.gpr[4], cpu.gpr[5]) = (from, 0x1200, 0x3000, 0x1200);
            assert_eq!(
                cpu.step(&mem),
                Step::ProgramInterruption(ProgramException::PageTranslation)
            );
            assert_eq!(mem.read_u16(142).unwrap(), code, "from {from:X}");
        }
    }

    /// MVCL's padding (D191) ends between two chunks at a page that is
    /// not valid: the chunk before it stored from an address off a
    /// doubleword boundary, the registers tell how far, and the bytes
    /// beyond are as they were; with the page made valid, the
    /// instruction resumes and pads the rest, to an address off a
    /// doubleword boundary again.
    #[test]
    fn a_padding_ends_between_two_chunks_and_resumes() {
        // MVCL 2,4 of X'200' bytes of padding X'40' from X'8F03': the page
        // of X'9000' is invalid after X'FD' bytes.
        let (mut cpu, mem) = setup(&[0x0E, 0x24], 0);
        with_page_9_invalid(&mut cpu, &mem);
        mem.write(0x8F00, &[0xEE; 0x300]).unwrap();
        (cpu.gpr[2], cpu.gpr[3], cpu.gpr[4], cpu.gpr[5]) = (0x8F03, 0x200, 0x3000, 0x4000_0000);
        assert_eq!(
            cpu.step(&mem),
            Step::ProgramInterruption(ProgramException::PageTranslation)
        );
        assert_eq!((cpu.gpr[2], cpu.gpr[3]), (0x9000, 0x103));
        assert_eq!((cpu.gpr[4], cpu.gpr[5]), (0x3000, 0x4000_0000));
        let mut area = [0; 0x300];
        mem.read(0x8F00, &mut area).unwrap();
        assert_eq!(area[..3], [0xEE; 3]);
        assert!(area[3..0x100].iter().all(|&b| b == 0x40));
        assert!(area[0x100..].iter().all(|&b| b == 0xEE));
        // The old PSW designates MVCL again.
        let mut old = [0; 8];
        mem.read(40, &mut old).unwrap();
        assert_eq!(
            u32::from_be_bytes(old[4..].try_into().unwrap()) & 0x00FF_FFFF,
            0x1000
        );
        // Page 9 made valid; from the old PSW the MVCL pads the rest.
        mem.write(0x7000 + 18, &0x0090u16.to_be_bytes()).unwrap();
        cpu.purge_tlb();
        cpu.psw = Psw::from_bytes(old);
        assert_eq!(cpu.step(&mem), Step::Executed);
        assert_eq!((cpu.gpr[2], cpu.gpr[3]), (0x9103, 0));
        assert_eq!(cpu.psw.cc, 2);
        mem.read(0x8F00, &mut area).unwrap();
        assert_eq!(area[..3], [0xEE; 3]);
        assert!(area[3..0x203].iter().all(|&b| b == 0x40));
        assert!(area[0x203..].iter().all(|&b| b == 0xEE));
    }

    #[test]
    fn edmk_without_a_mark_leaves_gr1() {
        // EDMK X'800'(2),X'900' with pattern X'4020' and source X'00':
        // no significant digit, no mark.
        let (mut cpu, mem) = setup(&[0xDF, 0x01, 0x08, 0x00, 0x09, 0x00], REGISTER);
        mem.write(0x800, &[0x40, 0x20]).unwrap();
        mem.write(0x900, &[0x00]).unwrap();
        assert_eq!(cpu.step(&mem), Step::Executed);
    }
}
