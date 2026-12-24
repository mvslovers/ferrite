//! PROGRAM CALL and PROGRAM TRANSFER of the dual-address-space facility
//! (GA22-7000-10, "PC-Number Translation", pp. 5-21 to 5-24; pp. 10-25 to
//! 10-35).
//!
//! The linkage table and the entry table are in real storage; their
//! entries are fetched without key-controlled protection. DAS tracing is
//! in `trace`.

use ferrite_mem::MainStorage;

use crate::asn::CR14_ASN_TRANSLATION;
use crate::cpu::{ADDR_MASK, Cpu, Exec, ProgramException as P, Stop, exc};
use crate::dat::Space;
use crate::trace::{PROGRAM_CALL, PROGRAM_TRANSFER};

/// CR5 bit 0: subsystem-linkage control.
const CR5_SUBSYSTEM_LINKAGE: u32 = 0x8000_0000;

/// CR1 bit 31: space-switch-event control.
const SPACE_SWITCH_EVENT: u32 = 0x0000_0001;

/// An entry-table entry (pp. 5-22, 10-25).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Entry {
    /// Authorization key mask.
    akm: u16,
    /// The ASN of the called space; zero for PC to the current primary.
    asn: u16,
    /// Entry instruction address.
    address: u32,
    /// The new problem-state bit (PSW bit 15).
    problem: bool,
    /// Entry parameter, loaded into GR4.
    parameter: u32,
    /// Entry key mask, ORed into the PSW-key mask.
    ekm: u16,
}

impl Cpu {
    /// The conditions of PC and PT in both states: the primary-space mode
    /// (DAT on, PSW bit 16 zero) and the subsystem-linkage control
    /// (special-operation exception).
    fn check_linkage(&self) -> Exec {
        if !self.psw.dat() || self.psw.space_control || self.cr[5] & CR5_SUBSYSTEM_LINKAGE == 0 {
            return Err(exc(P::SpecialOperation));
        }
        Ok(())
    }

    /// The exception for a PC number that cannot be translated: the PC
    /// number is stored in bits 12-31 of locations 144-147 (pp. 6-20,
    /// 6-21).
    fn pc_exception(&self, pc: u32, e: P) -> Stop {
        self.translation_exception.set(pc);
        exc(e)
    }

    /// PC-number translation (pp. 5-23, 5-24), in the order of the
    /// priority of execution of PROGRAM CALL (p. 10-27): the linkage-table
    /// length, the linkage-table entry, the entry-table length, the
    /// entry-table entry.
    fn translate_pc_number(&self, mem: &MainStorage, pc: u32) -> Exec<Entry> {
        // LX = bits 12-23, EX = bits 24-31 of the PC number.
        let (lx, ex) = (pc >> 8, pc & 0xFF);
        // CR5: linkage-table origin with 7 zeros appended, and the length
        // in units of 32 entries, compared with the leftmost 7 LX bits.
        let ltd = self.cr[5];
        if lx >> 5 > ltd & 0x7F {
            return Err(self.pc_exception(pc, P::LxTranslation));
        }
        let lte_addr = (ltd & 0x00FF_FF80).wrapping_add(lx * 4) & ADDR_MASK;
        let lte = self.table_entry::<4>(mem, lte_addr)? as u32;
        if lte & 0x8000_0000 != 0 {
            return Err(self.pc_exception(pc, P::LxTranslation));
        }
        if lte & 0x7F00_0000 != 0 {
            return Err(exc(P::PcTranslationSpecification));
        }
        // Entry-table origin with 6 zeros appended, and the length in
        // units of 4 entries, compared with the leftmost 6 EX bits.
        if ex >> 2 > lte & 0x3F {
            return Err(self.pc_exception(pc, P::ExTranslation));
        }
        let ete_addr = (lte & 0x00FF_FFC0).wrapping_add(ex * 16) & ADDR_MASK;
        // The entry is 16-byte aligned: both halves are in one block.
        let first = self.table_entry::<8>(mem, ete_addr)?;
        let second = self.table_entry::<8>(mem, ete_addr + 8)?;
        let (w0, w1) = ((first >> 32) as u32, first as u32);
        if w1 & 0xFF00_0000 != 0 {
            return Err(exc(P::PcTranslationSpecification));
        }
        Ok(Entry {
            akm: (w0 >> 16) as u16,
            asn: w0 as u16,
            address: w1 & 0x00FF_FFFE,
            problem: w1 & 1 != 0,
            parameter: (second >> 32) as u32,
            ekm: (second >> 16) as u16,
        })
    }

    /// The space-switch event of PC and PT with a space switch (p. 6-25):
    /// after the operation is completed, when the space-switch-event
    /// control was one before or is one after. The old PASN is stored at
    /// locations 146-147, the old control in bit 0 of 144.
    fn space_switch_event(&self, old_cr1: u32, old_pasn: u16) -> Exec {
        if (old_cr1 | self.cr[1]) & SPACE_SWITCH_EVENT == 0 {
            return Ok(());
        }
        self.translation_exception
            .set((old_cr1 & SPACE_SWITCH_EVENT) << 31 | u32::from(old_pasn));
        Err(exc(P::SpaceSwitchEvent))
    }

    /// PROGRAM CALL (pp. 10-25 to 10-30): the PC number in bits 12-31 of
    /// the second-operand address designates an entry-table entry. The
    /// old PSW-key mask and PASN go to GR3, the return address and problem
    /// state to GR14, the entry parameter to GR4; the old primary space
    /// becomes the secondary space. With an ASN in the entry, the primary
    /// space is switched to that address space.
    pub(crate) fn program_call(&mut self, mem: &MainStorage, addr: u32) -> Exec {
        self.check_linkage()?;
        let trace = self.trace_plan(mem, Space::Primary)?;
        let old_psw = self.psw;
        let pc = addr & 0x000F_FFFF;
        let entry = self.translate_pc_number(mem, pc)?;
        let pkm = (self.cr[3] >> 16) as u16;
        if self.psw.problem && entry.akm & pkm == 0 {
            return Err(exc(P::PrivilegedOperation));
        }
        let space = if entry.asn == 0 {
            None
        } else {
            if self.cr[14] & CR14_ASN_TRANSLATION == 0 {
                return Err(exc(P::SpecialOperation));
            }
            match self.translate_asn(mem, entry.asn)? {
                Ok(space) => Some(space),
                Err(why) => return Err(self.asn_unavailable(entry.asn, why)),
            }
        };

        let (old_cr1, old_pasn) = (self.cr[1], self.cr[4] as u16);
        self.gpr[3] = u32::from(pkm) << 16 | u32::from(old_pasn);
        self.cr[7] = old_cr1;
        self.gpr[14] = (self.psw.address & 0x00FF_FFFE) | u32::from(self.psw.problem);
        self.psw.address = entry.address;
        self.psw.problem = entry.problem;
        self.gpr[4] = entry.parameter;
        self.cr[3] = u32::from(pkm | entry.ekm) << 16 | u32::from(old_pasn);
        // Every completed PC is a successful-branching event (p. 4-19).
        self.per_branch();
        if let Some(space) = space {
            self.cr[1] = space.std;
            self.cr[4] = u32::from(space.ax) << 16 | u32::from(entry.asn);
            self.cr[5] = space.ltd;
        }
        if let Some(plan) = trace {
            let (pasn, sasn, r14) = (self.cr[4] as u16, self.cr[3] as u16, self.gpr[14]);
            let halfwords = [pasn, sasn, (r14 >> 16) as u16, r14 as u16];
            self.trace(
                mem,
                plan,
                PROGRAM_CALL,
                &old_psw,
                halfwords,
                addr & ADDR_MASK,
            );
        }
        if space.is_some() {
            self.space_switch_event(old_cr1, old_pasn)?;
        }
        Ok(())
    }

    /// PROGRAM TRANSFER (pp. 10-31 to 10-35): R1 holds a PSW-key mask,
    /// ANDed into the current one, and the new PASN; R2 the new
    /// instruction address and problem-state bit. To another ASN, primary
    /// authorization is tested with the current authorization index. The
    /// primary space becomes the secondary space too.
    pub(crate) fn program_transfer(&mut self, mem: &MainStorage, r1: usize, r2: usize) -> Exec {
        self.check_linkage()?;
        let trace = self.trace_plan(mem, Space::Primary)?;
        let old_psw = self.psw;
        let (parameters, target) = (self.gpr[r1], self.gpr[r2]);
        let problem = target & 1 != 0;
        if self.psw.problem && !problem {
            return Err(exc(P::PrivilegedOperation));
        }
        if target & 0xFF00_0000 != 0 {
            return Err(exc(P::Specification));
        }
        let asn = parameters as u16;
        let (old_cr1, old_pasn) = (self.cr[1], self.cr[4] as u16);
        let space = if asn == old_pasn {
            None
        } else {
            if self.cr[14] & CR14_ASN_TRANSLATION == 0 {
                return Err(exc(P::SpecialOperation));
            }
            let space = match self.translate_asn(mem, asn)? {
                Ok(space) => space,
                Err(why) => return Err(self.asn_unavailable(asn, why)),
            };
            let ax = (self.cr[4] >> 16) as u16;
            if !self.authorized(mem, &space, ax, false)? {
                return Err(self.asn_exception(asn, P::PrimaryAuthority));
            }
            Some(space)
        };

        self.psw.address = target & 0x00FF_FFFE;
        self.psw.problem = problem;
        let pkm = (self.cr[3] >> 16) & (parameters >> 16);
        self.cr[3] = pkm << 16 | u32::from(asn);
        if let Some(space) = space {
            self.cr[1] = space.std;
            self.cr[4] = u32::from(space.ax) << 16 | u32::from(asn);
            self.cr[5] = space.ltd;
        }
        self.cr[7] = self.cr[1];
        self.per_branch();
        if let Some(plan) = trace {
            let halfwords = [asn, 0, old_pasn, 0];
            self.trace(mem, plan, PROGRAM_TRANSFER, &old_psw, halfwords, 0);
        }
        if space.is_some() {
            self.space_switch_event(old_cr1, old_pasn)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::asn::tests::das;

    /// Adds a linkage table at X'4000' (CR5) with LX 0 (entry table at
    /// X'5000', 4 entries) and LX 1 with a reserved bit; entry EX 0 calls
    /// ASN 2 at X'6000', EX 1 the current primary.
    fn linkage() -> (Cpu, MainStorage) {
        let (mut cpu, mem) = das();
        cpu.cr[5] = 0x8000_4000;
        mem.write(0x4000, &[0x00, 0x00, 0x50, 0x00, 0x01, 0x00, 0x50, 0x00])
            .unwrap();
        let entries: [u32; 8] = [
            0x8000_0002,
            0x0000_6000,
            0x1111_1111,
            0x0100_0000,
            0x8000_0000,
            0x0000_6001,
            0x2222_2222,
            0,
        ];
        let bytes: Vec<u8> = entries.iter().flat_map(|w| w.to_be_bytes()).collect();
        mem.write(0x5000, &bytes).unwrap();
        (cpu, mem)
    }

    fn exception(result: Exec) -> P {
        match result {
            Err(Stop::Exception(e, _)) => e,
            _ => panic!("no program exception"),
        }
    }

    #[test]
    fn pc_with_a_space_switch_event() {
        let (mut cpu, mem) = linkage();
        cpu.psw.address = 0x1004;
        assert_eq!(
            exception(cpu.program_call(&mem, 0x000)),
            P::SpaceSwitchEvent
        );
        // The operation is completed; the old PASN is stored, and bit 0 of
        // location 144 is the old control (zero).
        assert_eq!(cpu.psw.address, 0x6000);
        assert_eq!(cpu.cr[1], 0x0002_0001);
        assert_eq!(cpu.cr[3], 0x8100_0001);
        assert_eq!(cpu.cr[4], 0x0002_0002);
        assert_eq!(cpu.cr[7], 0x0001_0000);
        assert_eq!(
            (cpu.gpr[3], cpu.gpr[4], cpu.gpr[14]),
            (0x8000_0001, 0x1111_1111, 0x1004)
        );
        assert_eq!(cpu.translation_exception.get(), 0x0000_0001);
        // PT back to ASN 1 with AX 2: ASN 1 grants AX 2 no P bit.
        cpu.gpr[14] = 0x1004;
        assert_eq!(
            exception(cpu.program_transfer(&mem, 3, 14)),
            P::PrimaryAuthority
        );
        assert_eq!(cpu.translation_exception.get(), 0x0000_0001);
    }

    #[test]
    fn pt_with_a_space_switch_event() {
        let (mut cpu, mem) = linkage();
        // PT from ASN 1 to ASN 2 with AX 1: authorized; ASN 2 specifies
        // the event. The old control in CR1 is one.
        cpu.cr[1] |= 1;
        cpu.gpr[1] = 0xFFFF_0002;
        cpu.gpr[2] = 0x0000_7001;
        assert_eq!(
            exception(cpu.program_transfer(&mem, 1, 2)),
            P::SpaceSwitchEvent
        );
        assert_eq!((cpu.psw.address, cpu.psw.problem), (0x7000, true));
        assert_eq!((cpu.cr[1], cpu.cr[7]), (0x0002_0001, 0x0002_0001));
        assert_eq!(cpu.cr[3], 0x8000_0002);
        assert_eq!(cpu.translation_exception.get(), 0x8000_0001);
    }

    #[test]
    fn pc_number_translation_exceptions() {
        let (mut cpu, mem) = linkage();
        // PC to the current primary: the problem state and the return.
        cpu.psw.address = 0x1004;
        cpu.program_call(&mem, 0x001).ok().unwrap();
        assert_eq!((cpu.psw.address, cpu.psw.problem), (0x6000, true));
        assert_eq!(cpu.gpr[14], 0x1004);
        assert_eq!(cpu.cr[4], 0x0001_0001);
        // LX 1: a reserved bit in the linkage-table entry.
        assert_eq!(
            exception(cpu.program_call(&mem, 0x100)),
            P::PcTranslationSpecification
        );
        // LX 32 is beyond the linkage table; EX 4 beyond the entry table.
        assert_eq!(exception(cpu.program_call(&mem, 0x2000)), P::LxTranslation);
        assert_eq!(cpu.translation_exception.get(), 0x2000);
        assert_eq!(exception(cpu.program_call(&mem, 0x004)), P::ExTranslation);
        assert_eq!(cpu.translation_exception.get(), 0x0004);
    }
}
