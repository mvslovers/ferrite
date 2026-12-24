//! The shadow-table-bypass assist (STBA) of GA22-7074-0, pp. 31-41
//! (D123): IPTE, LCTL, LRA, PTLB, STNSM, STOSM and TPROT, and the
//! page-fault reflection (PFR).
//!
//! For a V=R virtual machine CP may let the real DAT use the machine's own
//! segment and page tables instead of shadow tables (SET STBYPASS VR):
//! while the machine's DAT is on, the real CR0 and CR1 are its own, and
//! CP has changed the one page-table entry that maps its page 0, which is
//! elsewhere in real storage; while its DAT is off, they designate CP's
//! tables of the machine's real storage (MICRSEG, 4K pages and 64K
//! segments). The assist does what CP would do for the seven
//! instructions in the machine's supervisor state, and reflects a
//! page-translation exception to the machine's own program-interruption
//! handler, on CP's blocks as the VM assist has them (`super`), with no
//! new CR6 bit and no new MICBLOK word (pp. 4, 31): MICACF's second byte,
//! at MICBLOK+X'15', has bit 8, the assist on, and a bit for each
//! function (Figure 22). VM/ESA 370's and VM/SP R5's CP set it to X'FB',
//! VM/370 CE's to X'FF' (D123); none probes for the assist.
//!
//! It acts where the VM assist does (the real PSW in the EC mode and the
//! problem state, CR6 bit 0 on, the real PER mask off) and before it
//! (p. 5): each step ends with the instruction done, passed on to CP
//! ([`Exit::PassOn`]), handed to the VM assist's function for it
//! ([`Exit::Vma`], and where that passes on, the expanded VM assist's as
//! before), or with the exception of an access of the machine. An
//! addressing condition at one of CP's fields passes on (p. 6), for PFR
//! the original interruption.
//!
//! Model choices where the manual leaves room (D123 Q4, N30): LRA of the
//! page CP relocated gives that frame (step 5); LCTL checks EXTCR1 and
//! EXTSHCR1 before it loads CR1, so that it is never half done; nothing is
//! stored at real X'90'; PTLB's steps for the other CPU are taken with one
//! CPU too; IPTE does not test the page-table origin; MICACF bit 13 is
//! ignored; STNSM and STOSM read in the manual's order and hand a machine
//! in the BC mode to the VM assist; a page-translation exception in the
//! secondary space goes to CP. The second-halfword access conditions of
//! the steps never arise: the whole instruction is fetched before it is
//! executed.

use std::sync::LazyLock;

use ferrite_mem::MainStorage;

use super::{
    CR6_PROBLEM, CR6_S360, CR6_VALIDATE, EC_DAT, EC_INTERRUPTIONS, EC_MODE, EC_PER, Exit, MICRSEG,
    RSEG_1M, RSEG_2K, TEA_SECONDARY, Vma, loadable, require,
};
use crate::compare::Referenced;
use crate::cpu::{ADDR_MASK, Cpu, Exec, ProgramException as P, exc};
use crate::dat::{Format, Space, Walk};
use crate::psw::Psw;
use crate::stats::{Counter, count};

/// The facility's index, if the catalogue has it.
static STBA: LazyLock<Option<u8>> = LazyLock::new(|| {
    crate::S370_FACILITIES
        .iter()
        .find(|f| f.id == "shadow-table-bypass-assist")
        .map(|f| f.index)
});

/// MICACF's second byte, MICBLOK+X'15' (bits 8-15 of MICACF, Figure 22):
/// the assist on, and its functions. Bit 13 (X'04') has none (model
/// choice: ignored).
const MICACF_STBA: u32 = 0x15;
const ACF_ON: u8 = 0x80;
const ACF_PTLB: u8 = 0x40;
const ACF_IPTE_TPROT: u8 = 0x20;
const ACF_PFR: u8 = 0x10;
const ACF_LRA: u8 = 0x08;
const ACF_SYSTEM_MASK: u8 = 0x02;
const ACF_LCTL: u8 = 0x01;

/// In the virtual control registers' block (MICCREG, ECBLOK): EXTCR1, and
/// EXTSHCR0 and EXTSHCR1, the CR0 and CR1 CP loads while the machine's
/// DAT is on.
const EXTCR1: u32 = 0x04;
const EXTSHCR0: u32 = 0x40;
const EXTSHCR1: u32 = 0x44;
/// CP's copies of the real CR0 and CR1 in the PSA: RUNCR0, RUNCR1.
const RUNCR0: u32 = 0x340;
const RUNCR1: u32 = 0x344;
/// PTLB's fields of the PSA: PREFIXB, the other CPU's prefix; APSTAT1
/// with APUOPER, the other CPU operating; APSTAT2 with CPPTLB, purge the
/// TLB before the next dispatch.
const PREFIXB: u32 = 0x664;
const APSTAT1: u32 = 0x69A;
const APUOPER: u8 = 0x80;
const APSTAT2: u32 = 0x69B;
const CPPTLB: u8 = 0x02;
/// The prefix register's bits (S/370, 4K units below 16M).
const PREFIX_MASK: u32 = 0x00FF_F000;

/// CR0 bits 8-12, the translation format; for the machine's real storage
/// 10000, 4K pages and 64K segments.
const CR0_FORMAT: u32 = 0x00F8_0000;
const CR0_MACHINE_REAL: u32 = 0x0080_0000;

/// In the machine's page 0: the program old and new PSWs, the
/// interruption code and the translation-exception address.
const PROGRAM_OLD_PSW: u32 = 0x28;
const PROGRAM_NEW_PSW: u32 = 0x68;
const PROGRAM_CODE: u32 = 0x8C;
const TRANSLATION_EXCEPTION: u32 = 0x90;
/// The page-translation exception's code.
const PAGE_TRANSLATION: u8 = 0x11;
/// The page-table entries in the first 4K of real storage, IPTE's bound.
const FIRST_4K: u32 = 4096;

impl Cpu {
    /// Whether the assist is installed.
    fn stba_installed(&self) -> bool {
        STBA.is_some_and(|i| self.facilities.contains(i))
    }

    /// Whether MICACF has bit 8 and the function `bits` on.
    fn stba_on(&self, mem: &MainStorage, bits: u8) -> Vma<bool> {
        let mut b = [0u8; 1];
        self.cp_fetch(mem, self.micblok() + MICACF_STBA, &mut b)?;
        Ok(b[0] & (ACF_ON | bits) == ACF_ON | bits)
    }

    /// The assist for the privileged instruction `insn`, before the VM
    /// assist's (p. 5): [`Exit::Vma`] where it does not take it.
    pub(super) fn stba_instruction(&mut self, mem: &MainStorage, insn: &[u8; 6]) -> Vma {
        if !self.stba_installed() {
            return Err(Exit::Vma);
        }
        let (r1, r3) = (usize::from(insn[1] >> 4), usize::from(insn[1] & 0xF));
        let d = u32::from(insn[2] & 0xF) << 8 | u32::from(insn[3]);
        let b2 = usize::from(insn[2] >> 4);
        let result = match (insn[0], insn[1]) {
            (0xB2, 0x21) => self.stba_ipte(mem, insn),
            (0xB7, _) => self.stba_lctl(mem, r1, r3, self.effective(0, b2, d)),
            // LRA, of the RX format: X2 too.
            (0xB1, _) => self.stba_lra(mem, r1, self.effective(r3, b2, d)),
            (0xB2, 0x0D) => self.stba_ptlb(mem, insn),
            (0xAC | 0xAD, i2) => {
                self.stba_system_mask(mem, insn[0] == 0xAD, i2, self.effective(0, b2, d))
            }
            (0xE5, 0x01) => self.stba_tprot(mem, insn),
            _ => return Err(Exit::Vma),
        };
        count(
            match &result {
                Ok(()) => Counter::StbaDone,
                Err(Exit::PassOn) => Counter::StbaPassedOn,
                Err(Exit::Vma) => Counter::StbaToVma,
                Err(Exit::Stop(_)) => Counter::StbaException,
            },
            1,
        );
        result
    }

    /// Step 1 of the seven: CR6 bits 0-3 10X0, the assist on, the virtual
    /// supervisor state, not a System/360 machine (Figure 22).
    fn stba_cr6(&self) -> Vma {
        self.cr6_is(
            super::CR6_ASSIST | CR6_PROBLEM | CR6_S360,
            super::CR6_ASSIST,
        )
    }

    /// The virtual PSW's DAT and EC bits (5 and 12) both on, else passed
    /// on (IPTE, LCTL, LRA).
    fn stba_virtual_dat(&self, mem: &MainStorage) -> Vma {
        let v = self.virtual_psw(mem, false)?;
        require(v.ec() && v.mask & EC_DAT != 0)
    }

    /// Executes an instruction as the CPU does in the supervisor state
    /// ("as if the real problem-state bit were zero"): its exceptions,
    /// the access cache and the TLB purges are those of the instruction.
    fn stba_as_supervisor(&mut self, f: impl FnOnce(&mut Self) -> Exec) -> Vma {
        self.psw.problem = false;
        let result = f(self);
        self.psw.problem = true;
        result.map_err(Exit::from)
    }

    /// INVALIDATE PAGE TABLE ENTRY (pp. 33, 34): passed on for an entry in
    /// the first 4K of real storage, which may be CP's or the relocated
    /// page 0's; the page index by the real CR0, which is the machine's.
    fn stba_ipte(&mut self, mem: &MainStorage, insn: &[u8; 6]) -> Vma {
        self.stba_cr6()?;
        require(self.stba_on(mem, ACF_IPTE_TPROT)?)?;
        self.stba_virtual_dat(mem)?;
        let (r1, r2) = (usize::from(insn[3] >> 4), usize::from(insn[3] & 0xF));
        // An invalid CR0 format is the instruction's own exception.
        if let Some(format) = Format::from_cr0(self.cr[0]) {
            let (_, px) = format.split(self.gpr[r2]);
            let entry = (self.gpr[r1] & 0x00FF_FFF8).wrapping_add(px * 2) & ADDR_MASK;
            require(entry >= FIRST_4K)?;
        }
        self.stba_as_supervisor(|cpu| cpu.control(mem, insn, 0))
    }

    /// LOAD CONTROL (pp. 34, 35), only LCTL 1,1: the real CR1 from the
    /// operand; where it changed, the same in EXTCR1, EXTSHCR1 and
    /// RUNCR1. The two in MICCREG's block are checked before CR1 is
    /// loaded (model choice: never half done).
    fn stba_lctl(&mut self, mem: &MainStorage, r1: usize, r3: usize, addr: u32) -> Vma {
        self.stba_cr6()?;
        require(self.stba_on(mem, ACF_LCTL)?)?;
        self.stba_virtual_dat(mem)?;
        require(r1 == 1 && r3 == 1)?;
        let mut cr1 = [0u8; 4];
        self.stba_as_supervisor(|cpu| {
            if addr & 3 != 0 {
                return Err(exc(P::Specification));
            }
            cpu.fetch(mem, addr, &mut cr1)
        })?;
        let cr1 = u32::from_be_bytes(cr1);
        if cr1 == self.cr[1] {
            return Ok(());
        }
        let crs = self.virtual_crs(mem)?;
        self.cp_word(mem, crs + EXTCR1)?;
        self.cp_word(mem, crs + EXTSHCR1)?;
        self.cr[1] = cr1;
        let w = cr1.to_be_bytes();
        self.cp_store(mem, crs + EXTCR1, &w)?;
        self.cp_store(mem, crs + EXTSHCR1, &w)?;
        self.cp_store(mem, RUNCR1, &w)
    }

    /// LOAD REAL ADDRESS (pp. 35, 36): translated as in the supervisor
    /// state through the real CR0 and CR1, the machine's own tables; of
    /// the page CP relocated, its frame (model choice). Without its bit in
    /// MICACF, the VM assist's LRA.
    fn stba_lra(&mut self, mem: &MainStorage, r1: usize, addr: u32) -> Vma {
        self.stba_cr6()?;
        if !self.stba_on(mem, ACF_LRA)? {
            return Err(Exit::Vma);
        }
        self.stba_virtual_dat(mem)?;
        let walk = self.walk(mem, addr, Space::Primary)?;
        let (cc, value) = match walk {
            Walk::Real { real, .. } => (0, real),
            Walk::SegmentInvalid(entry) => (1, entry),
            Walk::PageInvalid(entry) => (2, entry),
            Walk::SegmentLength(entry) | Walk::PageLength(entry) => (3, entry),
        };
        if cfg!(feature = "stats")
            && cc == 0
            && self
                .machine_real(mem, 0)
                .is_ok_and(|page0| value & !0xFFF == page0)
        {
            count(Counter::StbaLraPage0, 1);
        }
        self.gpr[r1] = value;
        self.psw.cc = cc;
        Ok(())
    }

    /// PURGE TLB (pp. 36, 37): this CPU's CPPTLB reset and, where the
    /// other CPU is operating (APUOPER), its CPPTLB set, through PREFIXB;
    /// then the TLB purged. Without its bit in MICACF, the expanded VM
    /// assist's PTLB, if any.
    fn stba_ptlb(&mut self, mem: &MainStorage, insn: &[u8; 6]) -> Vma {
        self.stba_cr6()?;
        if !self.stba_on(mem, ACF_PTLB)? {
            return Err(Exit::Vma);
        }
        let mut status = [0u8; 2];
        self.cp_fetch(mem, APSTAT1, &mut status)?;
        let other = if status[0] & APUOPER != 0 {
            let prefix = self.cp_word(mem, PREFIXB)? & PREFIX_MASK;
            let at = u64::from(prefix + APSTAT2);
            let byte = mem.read_u8(at).map_err(|_| Exit::PassOn)?;
            self.implicit_referenced(at, 1, Referenced::ImplicitFetch);
            Some((at, byte))
        } else {
            None
        };
        self.cp_store(mem, APSTAT2, &[status[1] & !CPPTLB])?;
        if let Some((at, byte)) = other {
            let _ = mem.write_u8(at, byte | CPPTLB);
            let _ = mem.mark(at, true);
            self.implicit_referenced(at, 1, Referenced::ImplicitStore);
        }
        self.stba_as_supervisor(|cpu| cpu.control(mem, insn, 0))
    }

    /// STORE THEN AND SYSTEM MASK with X'FB' and STORE THEN OR SYSTEM
    /// MASK with X'04' (pp. 37, 38): the machine's DAT off or on. The
    /// virtual PSW is read first; a machine in the BC mode, another mask
    /// or the function's bit off hand the instruction to the VM assist.
    /// The old system mask is stored with the real PSW's key; where DAT
    /// changes, VMPSW bit 5, and the real CR0 and CR1: those of the
    /// machine's real storage (MICRSEG) for DAT off, EXTSHCR0 and
    /// EXTSHCR1 for DAT on; RUNCR0 and RUNCR1 the same.
    fn stba_system_mask(&mut self, mem: &MainStorage, or: bool, i2: u8, addr: u32) -> Vma {
        self.stba_cr6()?;
        let v = self.virtual_psw(mem, false)?;
        if !v.ec() || i2 != if or { EC_DAT } else { !EC_DAT } {
            return Err(Exit::Vma);
        }
        if !self.stba_on(mem, ACF_SYSTEM_MASK)? {
            return Err(Exit::Vma);
        }
        let dat = v.mask & EC_DAT != 0;
        // The new CR0 and CR1, fetched before anything is stored.
        let crs = if dat == or {
            None
        } else if or {
            let at = self.virtual_crs(mem)?;
            Some((
                self.cp_word(mem, at + EXTSHCR0)?,
                self.cp_word(mem, at + EXTSHCR1)?,
            ))
        } else {
            let rseg = self.cp_word(mem, self.micblok() + MICRSEG)?;
            Some((self.cr[0] & !CR0_FORMAT | CR0_MACHINE_REAL, rseg))
        };
        self.store(mem, addr, &[v.mask])?;
        let Some((cr0, cr1)) = crs else {
            return Ok(());
        };
        let mask = if or {
            v.mask | EC_DAT
        } else {
            v.mask & !EC_DAT
        };
        self.cp_store(mem, v.at, &[mask])?;
        self.stba_load_crs(mem, cr0, cr1)
    }

    /// TEST PROTECTION (pp. 38, 39): as in the supervisor state; the
    /// virtual PSW is not looked at.
    fn stba_tprot(&mut self, mem: &MainStorage, insn: &[u8; 6]) -> Vma {
        self.stba_cr6()?;
        require(self.stba_on(mem, ACF_IPTE_TPROT)?)?;
        self.stba_as_supervisor(|cpu| cpu.control(mem, insn, 0))
    }

    /// Loads the real CR0 and CR1, as LCTL does, and stores them in RUNCR0
    /// and RUNCR1.
    fn stba_load_crs(&mut self, mem: &MainStorage, cr0: u32, cr1: u32) -> Vma {
        let format = self.cr[0] & CR0_FORMAT;
        self.cr[0] = cr0;
        self.cr[1] = cr1;
        // The TLB holds translations of one format (CR0 bits 8-12).
        if cr0 & CR0_FORMAT != format {
            self.tlb.clear();
        }
        let mut both = [0u8; 8];
        both[..4].copy_from_slice(&cr0.to_be_bytes());
        both[4..].copy_from_slice(&cr1.to_be_bytes());
        debug_assert_eq!(RUNCR1, RUNCR0 + 4);
        self.cp_store(mem, RUNCR0, &both)
    }

    /// The page-fault reflection (pp. 39-41), for the page-translation
    /// exception with the ILC `ilc` that the CPU recognized in the real
    /// problem state, with CR6 bit 0 on and bit 5 off: whether the
    /// interruption was reflected to the machine, whose program new PSW is
    /// then current; if not, it is taken as without the assist.
    pub(super) fn stba_pfr(&mut self, mem: &MainStorage, ilc: u8) -> bool {
        if !self.stba_installed() {
            return false;
        }
        debug_assert_eq!(self.cr[6] & CR6_VALIDATE, 0);
        let reflected = self.stba_reflect(mem, ilc).is_ok();
        count(
            if reflected {
                Counter::PfrReflected
            } else {
                Counter::PfrPassedOn
            },
            1,
        );
        reflected
    }

    /// PFR's steps 3-12.
    fn stba_reflect(&mut self, mem: &MainStorage, ilc: u8) -> Vma {
        require(self.stba_on(mem, ACF_PFR)?)?;
        let v = self.virtual_psw(mem, false)?;
        require(v.ec() && v.mask & EC_PER == 0)?;
        // Model choice: an exception in the secondary space goes to CP.
        let tea = self.translation_exception.get();
        require(tea & TEA_SECONDARY == 0)?;
        // The machine's page 0 through MICRSEG: 4K pages, 64K segments.
        let rseg = self.cp_word(mem, self.micblok() + MICRSEG)?;
        require(rseg & (RSEG_2K | RSEG_1M) == 0)?;
        let page0 = self.machine_real(mem, 0)?;
        let mut new = [0u8; 8];
        self.frame_fetch(mem, page0 + PROGRAM_NEW_PSW, &mut new)?;
        // The new PSW in the EC mode with DAT, PER and wait off and no bit
        // on that must be zero; not enabling for a pending interruption.
        require(new[1] & EC_MODE != 0 && new[0] & EC_DAT == 0 && loadable(&new))?;
        require(!v.pending || new[0] & !v.mask & EC_INTERRUPTIONS == 0)?;
        // Key 0, no protection: the old PSW (VMPSW's bits 0-15, the real
        // PSW's 16-63), the ILC and code, the translation-exception
        // address.
        let mut old = self.psw.to_bytes();
        old[0] = v.mask;
        old[1] = v.byte1;
        self.frame_store(mem, page0 + PROGRAM_OLD_PSW, &old)?;
        self.frame_store(
            mem,
            page0 + PROGRAM_CODE,
            &[0, ilc << 1, 0, PAGE_TRANSLATION],
        )?;
        self.frame_store(mem, page0 + TRANSLATION_EXCEPTION, &tea.to_be_bytes())?;
        // The new PSW: bits 0-15 in VMPSW, the machine's DAT off in the
        // real CR0 and CR1, the rest in the real PSW, its problem state in
        // CR6 bit 1.
        self.cp_store(mem, v.at, &new[..2])?;
        self.stba_load_crs(mem, self.cr[0] & !CR0_FORMAT | CR0_MACHINE_REAL, rseg)?;
        let psw = Psw::from_bytes(new);
        self.psw.space_control = psw.space_control;
        self.psw.cc = psw.cc;
        self.psw.program_mask = psw.program_mask;
        self.psw.key = psw.key;
        self.psw.address = psw.address & ADDR_MASK;
        self.cr[6] = (self.cr[6] & !CR6_PROBLEM) | if psw.problem { CR6_PROBLEM } else { 0 };
        Ok(())
    }
}
