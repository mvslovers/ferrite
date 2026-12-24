//! The virtual-machine assist (VMA) of GA22-7074-0, pp. 4-28 (D57): IPK,
//! ISK, LPSW, LRA, RRB, SPKA, SSK, SSM, STCTL, STNSM, STOSM and SVC, and
//! the shadow-table validation. Where it passes PTLB, STPT or TCH on,
//! the expanded VM assist may do them (`crate::cpa::Evma`); the
//! virtual-interval-timer assist is here too.
//!
//! VM/370's CP runs a virtual machine with the real PSW in the problem
//! state. Where the virtual machine is in its supervisor state, its
//! privileged instructions and its SVCs would interrupt into CP, which
//! simulates them; with CR6 bit 0 on, the assist does what CP would do,
//! on CP's control blocks: MICBLOK at the real address in CR6 bits 8-28,
//! the virtual PSW (VMPSW) and the virtual control registers (ECBLOK)
//! that MICBLOK points to, by real address with key 0 (pp. 4-6). The
//! virtual PSW's bits 0-15 are in VMPSW; its key, condition code, program
//! mask and instruction address are those of the real PSW, and its
//! problem-state bit is CR6 bit 1 (pp. 5-6).
//!
//! The assist acts only where the CPU would otherwise take the program
//! interruption of a privileged-operation exception, the SVC
//! interruption, or (the validation) the program interruption of a
//! page-translation exception, and only with the facility `vm-assist` installed, CR6
//! bit 0 on and the real PSW in the EC mode and the problem state. It completes the
//! instruction, or ends it with the exception of an operand access of the virtual
//! machine, or passes it on: then the interruption is taken as without the assist,
//! and CP simulates the instruction.
//!
//! Model choices where the manual leaves room: with the real PER mask on,
//! every instruction is passed on; so is the target of EXECUTE; an
//! addressing exception at one of CP's blocks passes on (the assist
//! stores only into blocks it has fetched from first); the assist writes
//! only bytes 0-1 of VMPSW; it uses no MICWORK. The manual's Figure 31,
//! three CR6 cases in which the 168, 3032 and 3033 recognize an access
//! exception (p. 43), is not modelled: always the privileged-operation
//! exception.

use std::sync::LazyLock;

use ferrite_mem::{MainStorage, StorageKey};

use crate::compare::Referenced;
use crate::cpu::{ADDR_MASK, Cpu, Exec, ProgramException as P, Stop};
use crate::dat::Format;
use crate::psw::Psw;

mod stba;

/// CR6 bit 0: the VM assist is on (GA22-7074-0, p. 4).
pub(crate) const CR6_ASSIST: u32 = 0x8000_0000;
/// CR6 bit 1: the virtual machine is in its problem state.
const CR6_PROBLEM: u32 = 0x4000_0000;
/// CR6 bit 2: ISK and SSK are not assisted.
const CR6_NO_KEYS: u32 = 0x2000_0000;
/// CR6 bit 3: a System/360 virtual machine, whose instructions that are
/// not of System/360 are not assisted.
const CR6_S360: u32 = 0x1000_0000;
/// CR6 bit 4: SVC is not assisted.
const CR6_NO_SVC: u32 = 0x0800_0000;
/// CR6 bit 5: the shadow-table validation is permitted.
const CR6_VALIDATE: u32 = 0x0400_0000;
/// The translation-exception address of the secondary space.
const TEA_SECONDARY: u32 = 0x8000_0000;
/// CR6 bits 8-28: the real address of MICBLOK, on a doubleword.
const CR6_MICBLOK: u32 = 0x00FF_FFF8;

/// MICBLOK+0, MICRSEG: the virtual machine's real segment table, as CR1
/// designates one (pp. 4-5), with the format in bits 30 and 31.
const MICRSEG: u32 = 0;
/// MICBLOK+4, MICCREG: the virtual control registers (CP's ECBLOK, or
/// its VMVCR0 for a virtual machine without one).
const MICCREG: u32 = 4;
/// MICBLOK+8, MICVPSW: bit 0 MICPEND, bits 8-31 the address of VMPSW.
const MICVPSW: u32 = 8;
/// MICVPSW bit 0: an interruption is pending for the virtual machine.
const MICPEND: u32 = 0x8000_0000;
/// MICRSEG bit 30: 2K-byte pages (else 4K).
const RSEG_2K: u32 = 0x2;
/// MICRSEG bit 31: 1M-byte segments (else 64K).
const RSEG_1M: u32 = 0x1;
/// MICRSEG bits 8-25: the segment-table origin.
const RSEG_ORIGIN: u32 = 0x00FF_FFC0;

/// Segment-table entry bit 31: invalid.
const STE_INVALID: u32 = 0x1;
/// Bits of a segment-table entry that make its format invalid for the
/// assist: 4-7, and bit 30, the common-segment bit, which only the
/// VM-common-segment modification of VM/370 System Extensions accepts
/// (GA22-7074-0, p. 29).
const STE_FORMAT: u32 = 0x0F00_0002;

/// The 2K half of a 4K page: address bit 20.
const HIGH_HALF: u32 = 0x800;
/// In a storage key and a virtual key of the swap table (SWPKEY1 for the
/// low 2K half, SWPKEY2 for the high one): the reference and change bits.
const KEY_R: u8 = StorageKey::REFERENCE;
const KEY_C: u8 = StorageKey::CHANGE;

/// Virtual CR0 bit 1: SSM suppression.
const CR0_SSM_SUPPRESSION: u32 = 0x4000_0000;

/// EC-mode system-mask bits: PER (bit 1), DAT (bit 5), I/O and external
/// (bits 6 and 7), and those that must be zero (bits 0, 2-4).
const EC_PER: u8 = 0x40;
const EC_DAT: u8 = 0x04;
const EC_INTERRUPTIONS: u8 = 0x03;
const EC_ZERO: u8 = 0xB8;
/// PSW bit 12 (EC mode) and bit 14 (wait), in byte 1.
const EC_MODE: u8 = 0x08;
const WAIT: u8 = 0x02;
/// Bits of an EC-mode PSW the assist does not load: 0-4 (PER and the
/// must-be-zero bits of the system mask), 16-17 and 24-39.
const EC_NOT_LOADED: u64 = 0xF800_C0FF_FF00_0000;

/// The virtual machine's SVC interruption: the old PSW at its
/// real X'20', the new PSW at X'60', in the EC mode the code at X'88'.
const SVC_OLD_PSW: u32 = 0x20;
const SVC_NEW_PSW: u32 = 0x60;
const SVC_CODE: u32 = 0x88;
/// SVC 76, error recording, is always CP's.
const SVC_ERROR_RECORDING: u8 = 76;

/// The index of `vm-assist` in the facility catalogue.
static VM_ASSIST: LazyLock<Option<u8>> = LazyLock::new(|| {
    crate::S370_FACILITIES
        .iter()
        .find(|f| f.id == "vm-assist")
        .map(|f| f.index)
});

/// The index of `vm-timer-assist` in the facility catalogue.
static VM_TIMER_ASSIST: LazyLock<Option<u8>> = LazyLock::new(|| {
    crate::S370_FACILITIES
        .iter()
        .find(|f| f.id == "vm-timer-assist")
        .map(|f| f.index)
});

/// CR6 bits 0 and 7: the VM assist and the virtual-interval-timer assist
/// on (SY20-0886-1, p. 1-421).
const CR6_TIMER_ASSIST: u32 = 0x8100_0000;
/// MICBLOK+X'10', MICVTMR: the real address of the virtual interval
/// timer CP keeps for the timer assist.
const MICVTMR: u32 = 0x10;
/// MICVPSW points at VMPSW, X'A8' into the VMBLOK; VMTIMER, where CP
/// keeps the machine's interval timer while its page 0 is not in real
/// storage, is at X'6C'.
const VMPSW_IN_VMBLOK: u32 = 0xA8;
const VMTIMER: u32 = 0x6C;
/// The machine's interval timer: its real location 80.
const MACHINE_TIMER: u32 = 0x50;

/// Why the assist did not complete an instruction.
enum Exit {
    /// Passed on: the interruption as without the assist.
    PassOn,
    /// The shadow-table-bypass assist does not take the instruction: the
    /// VM assist's function for it (`stba`, GA22-7074-0, p. 5).
    Vma,
    /// An exception of an operand access of the virtual machine.
    Stop(Stop),
}

impl From<Stop> for Exit {
    fn from(stop: Stop) -> Self {
        Exit::Stop(stop)
    }
}

type Vma<T = ()> = Result<T, Exit>;

/// Passes on unless `condition` holds.
fn require(condition: bool) -> Vma {
    if condition { Ok(()) } else { Err(Exit::PassOn) }
}

/// The page frame of a valid entry `pte` of the virtual machine's own page
/// table, of the format `format`: decoded without extended real
/// addressing, so that bit 13 or 14 on with 4K pages passes on, as a
/// format error does, and CP decides whatever it gives the machine
/// (model choice: the assist's results hold 24-bit addresses of the
/// machine's real storage). The frames of CP's own tables for the machine
/// (MICRSEG) are decoded with the real CPU's facility.
fn guest_frame(format: Format, pte: u16) -> Vma<u32> {
    format.frame(pte, false).ok_or(Exit::PassOn)
}

/// A real address of 26 bits, with extended real addressing (D137).
const REAL_MASK_26: u32 = 0x03FF_FFFF;

/// The virtual PSW: where VMPSW is, what of it was fetched, and
/// MICPEND.
struct VirtualPsw {
    /// The real address of VMPSW.
    at: u32,
    /// Bits 0-7: the system mask.
    mask: u8,
    /// Bits 8-15: the key, EC mode, machine-check mask, wait, problem.
    byte1: u8,
    /// VMPSW's eight bytes where they were fetched (SVC), else bytes 0-1
    /// and zeros.
    bytes: [u8; 8],
    /// An interruption is pending for the virtual machine.
    pending: bool,
}

impl VirtualPsw {
    fn ec(&self) -> bool {
        self.byte1 & EC_MODE != 0
    }

    /// An EC-mode virtual PSW with the PER mask on.
    fn per(&self) -> bool {
        self.ec() && self.mask & EC_PER != 0
    }

    /// Whether loading `new` would change what the assist does not
    /// handle (LPSW, SVC): the BC or EC mode, in the EC mode the DAT
    /// mode, or, while an interruption is pending, enable for one (the
    /// system mask in the BC mode, the I/O and external masks in the EC
    /// mode).
    fn switches(&self, new: &[u8; 8]) -> bool {
        let enabled = new[0] & !self.mask & if self.ec() { EC_INTERRUPTIONS } else { 0xFF };
        (new[1] ^ self.byte1) & EC_MODE != 0
            || (self.ec() && (new[0] ^ self.mask) & EC_DAT != 0)
            || (self.pending && enabled != 0)
    }
}

/// Whether the assist may load `new` as the virtual PSW: not a wait
/// state, and in the EC mode with PER off and none of the bits that must
/// be zero (LPSW, SVC).
fn loadable(new: &[u8; 8]) -> bool {
    new[1] & WAIT == 0 && (new[1] & EC_MODE == 0 || u64::from_be_bytes(*new) & EC_NOT_LOADED == 0)
}

/// A 2K half of a 4K page of the virtual machine's real storage, as ISK,
/// SSK and RRB find it through its real tables (MICRSEG) and CP's swap
/// table: PAGSWP, the word before the page table's first entry, is the
/// address of the swap-table entry of page 0, 8 bytes per page.
struct Half {
    /// The real address of the page's swap-table entry, and the entry.
    swap_at: u32,
    swap: u32,
    /// The absolute address of the half's real 2K block, where the
    /// page-table entry is valid.
    block: Option<u64>,
    /// The high half (address bit 20 one).
    high: bool,
}

impl Half {
    /// The virtual key of the half: SWPKEY1 or SWPKEY2.
    fn virtual_key(&self) -> u8 {
        if self.high {
            self.swap as u8
        } else {
            (self.swap >> 8) as u8
        }
    }

    /// The reference and change bits of a key as the half's backup bits
    /// in byte 0 of the entry (SWPFLG): X'08' and X'04' for the low half,
    /// X'02' and X'01' for the high one.
    fn backup(&self, key: u8) -> u32 {
        let low = u32::from(key & (KEY_R | KEY_C)) << 25;
        if self.high { low >> 2 } else { low }
    }

    /// The entry with the reference and change bits of `real` ORed into
    /// the half's backup bits, and `key` the half's virtual key.
    fn with(&self, real: u8, key: u8) -> u32 {
        let (shift, mask) = if self.high { (0, 0xFF) } else { (8, 0xFF00) };
        (self.swap | self.backup(real)) & !mask | u32::from(key) << shift
    }
}

impl Cpu {
    /// The VM assist for the instruction at `ia` of `len` bytes, which
    /// ended with `outcome`, a privileged-operation exception or a
    /// supervisor call, with CR6 bit 0 on: the outcome of the instruction
    /// as the assist leaves it, `outcome` itself where it passes the
    /// instruction on.
    #[cold]
    #[inline(never)]
    pub(crate) fn vm_assist(
        &mut self,
        mem: &MainStorage,
        ia: u32,
        len: u32,
        outcome: Exec,
    ) -> Exec {
        // Only with the real CPU in the EC mode and the problem state
        // (pp. 5-6); model choice: not with the real PER mask on.
        let installed = VM_ASSIST.is_some_and(|i| self.facilities.contains(i));
        if !installed || !self.psw.ec || !self.psw.problem || self.psw.system_mask & EC_PER != 0 {
            return outcome;
        }
        // The instruction at `ia`: the target of EXECUTE is passed on, as
        // EXECUTE is not one of the assist's (model choice).
        let Ok((insn, _)) = self.fetch_text(mem, ia) else {
            return outcome;
        };
        let assisted = match &outcome {
            Err(Stop::SupervisorCall(code)) if insn[0] == 0x0A => self.vma_svc(mem, *code),
            // The shadow-table-bypass assist first (p. 5).
            Err(Stop::Exception(P::PrivilegedOperation, _)) => {
                match self.stba_instruction(mem, &insn) {
                    Err(Exit::Vma) => self.vma_instruction(mem, &insn),
                    other => other,
                }
            }
            _ => Err(Exit::PassOn),
        };
        match assisted {
            Ok(()) => Ok(()),
            Err(Exit::PassOn | Exit::Vma) => outcome,
            Err(Exit::Stop(stop)) => self.exception_address(ia, (len / 2) as u8, Err(stop)),
        }
    }

    /// The assists for the page-translation exception with the ILC `ilc`
    /// that the CPU recognized, with CR6 bit 0 on: with CR6 bit 5 on the
    /// shadow-table validation (GA22-7074-0, pp. 24-27), with it off the
    /// shadow-table-bypass assist's page-fault reflection (pp. 39-41,
    /// `stba`). Whether the shadow page-table entry was made valid, so
    /// that the instruction is fetched again, or the interruption was
    /// reflected to the virtual machine; if neither, the program
    /// interruption is taken as without the assists. The validation's
    /// failing address is the one the translation-exception address keeps
    /// (2K-byte blocks: all the validation needs); the secondary space is
    /// not validated (model choice: CP's shadow tables are those of CR1).
    /// Model choices where the manual says "on some models": nothing is
    /// placed at real X'90', and no interruption is taken before the
    /// restart.
    #[cold]
    #[inline(never)]
    pub(crate) fn vm_page_translation(&mut self, mem: &MainStorage, ilc: u8) -> bool {
        let installed = VM_ASSIST.is_some_and(|i| self.facilities.contains(i));
        if !installed || !self.psw.ec || !self.psw.problem || self.psw.system_mask & EC_PER != 0 {
            return false;
        }
        if self.cr[6] & CR6_VALIDATE == 0 {
            return self.stba_pfr(mem, ilc);
        }
        let tea = self.translation_exception.get();
        tea & TEA_SECONDARY == 0 && self.vma_validate(mem, tea & ADDR_MASK).is_ok()
    }

    /// The validation's steps: the failing address `vaddr` through the
    /// virtual machine's own tables (its CR0 and CR1 at MICCREG), each
    /// entry through its real tables, then the page's real address
    /// through them; the shadow page-table entry, by the real CR0 and CR1
    /// (the shadow tables), made valid with that real address.
    fn vma_validate(&self, mem: &MainStorage, vaddr: u32) -> Vma {
        self.cr6_is(CR6_ASSIST | CR6_VALIDATE, CR6_ASSIST | CR6_VALIDATE)?;
        let crs = self.virtual_crs(mem)?;
        let (cr0, cr1) = (self.cp_word(mem, crs)?, self.cp_word(mem, crs + 4)?);
        let format = Format::from_cr0(cr0).ok_or(Exit::PassOn)?;
        let (sx, px) = format.split(vaddr);
        require(format.segment_1m || cr1 >> 24 >= sx >> 4)?;
        let mut ste = [0u8; 4];
        self.machine_fetch(mem, ((cr1 & 0x00FF_FFC0) + 4 * sx) & ADDR_MASK, &mut ste)?;
        let ste = u32::from_be_bytes(ste);
        require(ste & STE_INVALID == 0 && ste & STE_FORMAT == 0)?;
        require(ste >> 28 >= px >> (format.page_bits() - 4))?;
        let mut pte = [0u8; 2];
        self.machine_fetch(mem, ((ste & 0x00FF_FFF8) + 2 * px) & ADDR_MASK, &mut pte)?;
        let pte = u16::from_be_bytes(pte);
        require(pte & format.invalid_bit() == 0)?;
        let frame = guest_frame(format, pte)?;
        let real = self.machine_real(mem, frame | (vaddr & ((1 << format.byte_bits()) - 1)))?;
        // The shadow tables: the real CR0's format, the real CR1's table.
        let shadow = Format::from_cr0(self.cr[0]).ok_or(Exit::PassOn)?;
        let (sx, px) = shadow.split(vaddr);
        let ste = self.cp_word(mem, ((self.cr[1] & 0x00FF_FFC0) + 4 * sx) & ADDR_MASK)?;
        require(ste & STE_INVALID == 0 && ste & STE_FORMAT == 0)?;
        require(ste >> 28 >= px >> (shadow.page_bits() - 4))?;
        // 4K pages: the real address's bits 8-19 in bits 0-11 of the
        // entry and, with extended real addressing, its bits 6 and 7 in
        // bits 13 and 14 (GA22-7000-10, p. 3-26). 2K pages: its bits 8-20
        // in bits 0-12; a frame above 16M does not fit and passes on.
        let entry = if shadow.page_4k {
            ((real >> 8) as u16 & 0xFFF0) | ((real >> 23) as u16 & 0x0006)
        } else {
            require(real >> 24 == 0)?;
            (real >> 8) as u16 & 0xFFF8
        };
        self.cp_store(mem, (ste & 0x00FF_FFF8) + 2 * px, &entry.to_be_bytes())
    }

    /// The privileged instructions of the assist.
    fn vma_instruction(&mut self, mem: &MainStorage, insn: &[u8; 6]) -> Vma {
        let (r1, r3) = (usize::from(insn[1] >> 4), usize::from(insn[1] & 0xF));
        let d = u32::from(insn[2] & 0xF) << 8 | u32::from(insn[3]);
        let addr = self.effective(0, usize::from(insn[2] >> 4), d);
        match (insn[0], insn[1]) {
            // With the storage-key 4K-byte block, which GA22-7074-0 does
            // not know, ISK, SSK and RRB go to CP, whose own simulation
            // follows the virtual machine's CR0 bit 7 (D189).
            (0x08 | 0x09, _) | (0xB2, 0x13) if self.single_key() => Err(Exit::PassOn),
            (0x08, _) => self.vma_ssk(mem, r1, r3),
            (0x09, _) => self.vma_isk(mem, r1, r3),
            // Where the VM assist passes them on, the expanded VM assist
            // may take them in part.
            (0x80, _) => self
                .vma_ssm(mem, addr)
                .or_else(|e| self.vma_evma_after(mem, insn, addr, e)),
            (0x82, _) => self
                .vma_lpsw(mem, addr)
                .or_else(|e| self.vma_evma_after(mem, insn, addr, e)),
            (0xAC | 0xAD, i2) => self
                .vma_system_mask(mem, insn[0] == 0xAD, i2, addr)
                .or_else(|e| self.vma_evma_after(mem, insn, addr, e)),
            (0xB6, _) => self.vma_stctl(mem, r1, r3, addr),
            (0xB2, 0x0A) => self.vma_spka(mem, addr),
            (0xB2, 0x0B) => self.vma_ipk(mem),
            (0xB2, 0x13) => self.vma_rrb(mem, addr),
            // LRA, of the RX format: X2 too.
            (0xB1, _) => self.vma_lra(mem, r1, self.effective(r3, usize::from(insn[2] >> 4), d)),
            // The expanded VM assist's complete instructions, and SCKC,
            // SPT, SIO and SIOF in part.
            (0xB2, 0x0D | 0x09 | 0x06 | 0x08) | (0x9F, _) | (0x9C, 0x00 | 0x01) => {
                self.vma_evma(mem, insn, addr)
            }
            _ => Err(Exit::PassOn),
        }
    }

    /// The expanded VM assist for an instruction the VM assist ended with
    /// `exit`: only where that passed it on.
    fn vma_evma_after(&mut self, mem: &MainStorage, insn: &[u8; 6], addr: u32, exit: Exit) -> Vma {
        match exit {
            Exit::PassOn => self.vma_evma(mem, insn, addr),
            stop => Err(stop),
        }
    }

    /// PTLB, STPT and TCH, and LPSW, SSM, STNSM, STOSM, SCKC, SPT, SIO and
    /// SIOF in part, by the expanded VM assist (`crate::cpa::Evma`), or passed on.
    /// STPT and the partial instructions read the host clock first (the
    /// CPU timer, and the interval timer CP's prologue keeps). The
    /// machine's operands go by the real DAT with the real PSW's key,
    /// LPSW's, SCKC's and SPT's on a doubleword (SCKC's and SPT's only
    /// translated and checked for a fetch: CP fetches them by the real
    /// address, so one above 16M passes on too): an exception of one
    /// passes on, for CP's own path to report it.
    fn vma_evma(&mut self, mem: &MainStorage, insn: &[u8; 6], addr: u32) -> Vma {
        if self.evma_on(insn).is_none() {
            return Err(Exit::PassOn);
        }
        if matches!(
            (insn[0], insn[1]),
            (0xB2, 0x09 | 0x06 | 0x08) | (0x80 | 0x82 | 0xAC | 0xAD | 0x9C, _)
        ) {
            self.sync_time(mem);
        }
        let operand = match insn[0] {
            0x82 => {
                require(addr & 7 == 0)?;
                let w = self.fetch_be::<8>(mem, addr).map_err(|_| Exit::PassOn)?;
                Some(w.to_be_bytes())
            }
            0x80 => {
                let b = self.fetch_be::<1>(mem, addr).map_err(|_| Exit::PassOn)? as u8;
                Some([b, 0, 0, 0, 0, 0, 0, 0])
            }
            0xB2 if matches!(insn[1], 0x06 | 0x08) => {
                require(addr & 7 == 0)?;
                let logical = addr & ADDR_MASK;
                let real = if self.psw.dat() {
                    let space = self.operand_space();
                    self.translate(mem, logical, space)
                        .map_err(|_| Exit::PassOn)?
                        .0
                } else {
                    logical
                };
                self.access_real(mem, real, false, self.psw.key, false)
                    .map_err(|_| Exit::PassOn)?;
                // R2 gives CP the operand's real address, and without DAT
                // a real address has 24 bits: an operand in a frame above
                // 16M passes on.
                require(real >> 24 == 0)?;
                let r = real.to_be_bytes();
                Some([r[0], r[1], r[2], r[3], 0, 0, 0, 0])
            }
            _ => None,
        };
        match self.evma(mem, insn, addr, operand) {
            Some(crate::cpa::Evma::Done(effect)) => {
                self.cp_assisted(mem, effect).map_err(|_| Exit::PassOn)
            }
            Some(crate::cpa::Evma::Store(value)) => {
                self.store(mem, addr, &value).map_err(|_| Exit::PassOn)
            }
            Some(crate::cpa::Evma::StoreThen(byte, effect)) => {
                self.store(mem, addr, &[byte]).map_err(|_| Exit::PassOn)?;
                self.cp_assisted(mem, effect).map_err(|_| Exit::PassOn)
            }
            None => Err(Exit::PassOn),
        }
    }

    /// CR6 bits 0-5 as the manual's Figure 4 asks of an instruction: those of
    /// `mask` are those of `value`.
    fn cr6_is(&self, mask: u32, value: u32) -> Vma {
        require(self.cr[6] & mask == value)
    }

    /// CR6 bits 0-3 for IPK, SPKA, STCTL, STNSM and STOSM (and LRA and
    /// RRB): the assist on, the virtual supervisor state, not a System/360
    /// machine.
    fn cr6_not_s360(&self) -> Vma {
        self.cr6_is(CR6_ASSIST | CR6_PROBLEM | CR6_S360, CR6_ASSIST)
    }

    /// CR6 bits 0-1 for LPSW and SSM: the assist on, the virtual
    /// supervisor state.
    fn cr6_supervisor(&self) -> Vma {
        self.cr6_is(CR6_ASSIST | CR6_PROBLEM, CR6_ASSIST)
    }

    /// Fetches from one of CP's blocks: by real address, without
    /// protection; an addressing exception passes on (model choice).
    fn cp_fetch(&self, mem: &MainStorage, real: u32, buf: &mut [u8]) -> Vma {
        let abs = self.absolute(real & ADDR_MASK);
        mem.read(abs, buf).map_err(|_| Exit::PassOn)?;
        let _ = mem.mark(abs, false);
        self.implicit_referenced(abs, buf.len(), Referenced::ImplicitFetch);
        Ok(())
    }

    fn cp_word(&self, mem: &MainStorage, real: u32) -> Vma<u32> {
        let mut b = [0u8; 4];
        self.cp_fetch(mem, real, &mut b)?;
        Ok(u32::from_be_bytes(b))
    }

    /// Stores into one of CP's blocks, by real address with key 0. The
    /// assist has fetched from it first, so it is available; were it
    /// not, the addressing exception would end the instruction.
    fn cp_store(&self, mem: &MainStorage, real: u32, data: &[u8]) -> Vma {
        self.store_implicit(mem, real & ADDR_MASK, data)
            .map_err(|_| Exit::Stop(crate::cpu::exc(P::Addressing)))
    }

    /// The real address of MICBLOK.
    fn micblok(&self) -> u32 {
        self.cr[6] & CR6_MICBLOK
    }

    /// The virtual PSW through MICVPSW; `whole`: all eight bytes of VMPSW
    /// are fetched (SVC), else its halfword 0.
    fn virtual_psw(&self, mem: &MainStorage, whole: bool) -> Vma<VirtualPsw> {
        let vpsw = self.cp_word(mem, self.micblok() + MICVPSW)?;
        let at = vpsw & ADDR_MASK;
        let mut b = [0u8; 8];
        self.cp_fetch(mem, at, &mut b[..if whole { 8 } else { 2 }])?;
        Ok(VirtualPsw {
            at,
            mask: b[0],
            byte1: b[1],
            bytes: b,
            pending: vpsw & MICPEND != 0,
        })
    }

    /// The virtual control registers' block (MICCREG).
    fn virtual_crs(&self, mem: &MainStorage) -> Vma<u32> {
        Ok(self.cp_word(mem, self.micblok() + MICCREG)? & ADDR_MASK)
    }

    /// The page-table entry of the virtual machine's real address `guest`
    /// in its real segment and page tables (MICRSEG), with its address and
    /// the format; a failing translation passes on. `only_4k`: 2K real
    /// pages pass on too (ISK, SSK, RRB).
    fn machine_pte(&self, mem: &MainStorage, guest: u32, only_4k: bool) -> Vma<(u32, u16, Format)> {
        let rseg = self.cp_word(mem, self.micblok() + MICRSEG)?;
        require(!only_4k || rseg & RSEG_2K == 0)?;
        let format = Format {
            page_4k: rseg & RSEG_2K == 0,
            segment_1m: rseg & RSEG_1M != 0,
        };
        let (sx, px) = format.split(guest);
        // The length in units of 16 entries; 1M segments always fit.
        require(format.segment_1m || rseg >> 24 >= sx >> 4)?;
        let ste = self.cp_word(mem, (rseg & RSEG_ORIGIN) + 4 * sx)?;
        require(ste & STE_INVALID == 0 && ste & STE_FORMAT == 0)?;
        require(ste >> 28 >= px >> (format.page_bits() - 4))?;
        let at = (ste & 0x00FF_FFF8) + 2 * px;
        let mut pte = [0u8; 2];
        self.cp_fetch(mem, at, &mut pte)?;
        Ok((at, u16::from_be_bytes(pte), format))
    }

    /// The real address of the virtual machine's real address `guest`,
    /// through its real tables; a failing translation passes on.
    fn machine_real(&self, mem: &MainStorage, guest: u32) -> Vma<u32> {
        let (_, pte, format) = self.machine_pte(mem, guest, false)?;
        require(pte & format.invalid_bit() == 0)?;
        let frame = format
            .frame(pte, self.extended_real())
            .ok_or(Exit::PassOn)?;
        Ok(frame | (guest & ((1 << format.byte_bits()) - 1)))
    }

    /// A word of the virtual machine's real storage, by its real address,
    /// with key 0 (LRA: its segment-table and page-table entries).
    fn machine_fetch(&self, mem: &MainStorage, guest: u32, buf: &mut [u8]) -> Vma {
        let real = self.machine_real(mem, guest)?;
        self.frame_fetch(mem, real, buf)
    }

    /// Fetches from a frame of the virtual machine's real storage, by the
    /// real address its real tables give: all 26 bits with extended real
    /// addressing, where [`Self::cp_fetch`] takes CP's own blocks by 24.
    /// An addressing exception passes on.
    fn frame_fetch(&self, mem: &MainStorage, real: u32, buf: &mut [u8]) -> Vma {
        let abs = self.absolute(real);
        mem.read(abs, buf).map_err(|_| Exit::PassOn)?;
        let _ = mem.mark(abs, false);
        self.implicit_referenced(abs, buf.len(), Referenced::ImplicitFetch);
        Ok(())
    }

    /// Stores into a frame of the virtual machine's real storage as
    /// [`Self::frame_fetch`] fetches, with key 0 as [`Self::cp_store`].
    fn frame_store(&self, mem: &MainStorage, real: u32, data: &[u8]) -> Vma {
        self.store_implicit(mem, real, data)
            .map_err(|_| Exit::Stop(crate::cpu::exc(P::Addressing)))
    }

    /// The 2K half of the virtual machine's real address `guest` for ISK,
    /// SSK and RRB: 4K real pages only; the swap-table entry; the real
    /// block where the page-table entry is valid (its format checked).
    fn machine_half(&self, mem: &MainStorage, guest: u32) -> Vma<Half> {
        let (at, pte, format) = self.machine_pte(mem, guest, true)?;
        let (_, px) = format.split(guest);
        let pagswp = self.cp_word(mem, (at - 2 * px).wrapping_sub(4))?;
        let swap_at = (pagswp & ADDR_MASK) + 8 * px;
        let swap = self.cp_word(mem, swap_at)?;
        let block = if pte & format.invalid_bit() != 0 {
            None
        } else {
            let frame = format
                .frame(pte, self.extended_real())
                .ok_or(Exit::PassOn)?;
            let abs = self.absolute(frame | (guest & HIGH_HALF));
            mem.key(abs).map_err(|_| Exit::PassOn)?;
            Some(abs)
        };
        Ok(Half {
            swap_at,
            swap,
            block,
            high: guest & HIGH_HALF != 0,
        })
    }

    /// Makes `new` the virtual PSW (LPSW, SVC): the real PSW's key,
    /// condition code, program mask and instruction address, CR6 bit 1
    /// its problem state, and its bits 0-15 in VMPSW.
    fn load_virtual(&mut self, mem: &MainStorage, v: &VirtualPsw, new: [u8; 8]) -> Vma {
        self.cp_store(mem, v.at, &new[..2])?;
        let psw = Psw::from_bytes(new);
        self.psw.key = psw.key;
        self.psw.cc = psw.cc;
        self.psw.program_mask = psw.program_mask;
        self.psw.address = psw.address;
        self.cr[6] = (self.cr[6] & !CR6_PROBLEM) | if psw.problem { CR6_PROBLEM } else { 0 };
        Ok(())
    }

    /// INSERT PSW KEY: the virtual key to GR2 bits 24-27, bits
    /// 28-31 zero.
    fn vma_ipk(&mut self, mem: &MainStorage) -> Vma {
        self.cr6_not_s360()?;
        let v = self.virtual_psw(mem, false)?;
        self.gpr[2] = (self.gpr[2] & 0xFFFF_FF00) | u32::from(v.byte1 & 0xF0);
        Ok(())
    }

    /// SET PSW KEY FROM ADDRESS: address bits 24-27 the key of the
    /// virtual PSW and of the real PSW.
    fn vma_spka(&mut self, mem: &MainStorage, addr: u32) -> Vma {
        self.cr6_not_s360()?;
        let v = self.virtual_psw(mem, false)?;
        let key = ((addr >> 4) & 0xF) as u8;
        self.cp_store(mem, v.at + 1, &[(key << 4) | (v.byte1 & 0x0F)])?;
        self.psw.key = key;
        Ok(())
    }

    /// SET SYSTEM MASK: the byte at the operand the virtual
    /// system mask, unless the virtual CR0 suppresses SSM, or in the EC
    /// mode it changes DAT or PER or turns on a bit that must be zero, or
    /// it enables for an interruption while one is pending.
    fn vma_ssm(&mut self, mem: &MainStorage, addr: u32) -> Vma {
        self.cr6_supervisor()?;
        let crs = self.virtual_crs(mem)?;
        require(self.cp_word(mem, crs)? & CR0_SSM_SUPPRESSION == 0)?;
        let mask = self.fetch_be::<1>(mem, addr)? as u8;
        let v = self.virtual_psw(mem, false)?;
        let enabled = mask & !v.mask;
        if v.ec() {
            require((mask ^ v.mask) & (EC_PER | EC_DAT) == 0 && mask & EC_ZERO == 0)?;
            require(!v.pending || enabled & EC_INTERRUPTIONS == 0)?;
        } else {
            require(!v.pending || enabled == 0)?;
        }
        self.cp_store(mem, v.at, &[mask])
    }

    /// STORE THEN AND SYSTEM MASK, STORE THEN OR SYSTEM MASK:
    /// the virtual system mask stored at the operand, then ANDed or ORed
    /// with I2; passed on where that turns PER or DAT off (STNSM, EC
    /// mode), turns on a bit of 0-5 (STOSM, EC mode), or enables for an
    /// interruption while one is pending (STOSM).
    fn vma_system_mask(&mut self, mem: &MainStorage, or: bool, i2: u8, addr: u32) -> Vma {
        self.cr6_not_s360()?;
        let v = self.virtual_psw(mem, false)?;
        let new = if or { v.mask | i2 } else { v.mask & i2 };
        let (on, off) = (new & !v.mask, v.mask & !new);
        if v.ec() {
            require(off & (EC_PER | EC_DAT) == 0 && on & 0xFC == 0)?;
        }
        require(!v.pending || on == 0)?;
        self.store(mem, addr, &[v.mask])?;
        self.cp_store(mem, v.at, &[new])
    }

    /// LOAD PSW: the doubleword at the operand the virtual PSW,
    /// unless it is not on its boundary, is a wait state, or in the EC
    /// mode has PER on or a bit that must be zero; the current virtual PSW
    /// has PER on; or it changes the mode, DAT, or enables for an
    /// interruption while one is pending.
    fn vma_lpsw(&mut self, mem: &MainStorage, addr: u32) -> Vma {
        self.cr6_supervisor()?;
        require(addr & 7 == 0)?;
        let mut new = [0u8; 8];
        self.fetch(mem, addr, &mut new)?;
        require(loadable(&new))?;
        let v = self.virtual_psw(mem, false)?;
        require(!v.per() && !v.switches(&new))?;
        // LPSW serializes (GA22-7000-10, p. 5-33).
        self.serialize();
        self.load_virtual(mem, &v, new)
    }

    /// STORE CONTROL: the virtual control registers R1 through
    /// R3 from MICCREG's block, stored at the operand, on a word.
    fn vma_stctl(&mut self, mem: &MainStorage, r1: usize, r3: usize, addr: u32) -> Vma {
        self.cr6_not_s360()?;
        let crs = self.virtual_crs(mem)?;
        require(addr & 3 == 0)?;
        let mut data = Vec::with_capacity(64);
        for r in Self::register_range(r1, r3) {
            data.extend(self.cp_word(mem, crs + 4 * r as u32)?.to_be_bytes());
        }
        self.store(mem, addr, &data)?;
        Ok(())
    }

    /// CR6 bits 0-2 for ISK and SSK: the assist on, the virtual supervisor
    /// state, ISK and SSK not inhibited.
    fn cr6_keys(&self) -> Vma {
        self.cr6_is(CR6_ASSIST | CR6_PROBLEM | CR6_NO_KEYS, CR6_ASSIST)
    }

    /// INSERT STORAGE KEY: R1 bits 24-28 the virtual key's access-control
    /// and fetch-protection bits; in the EC mode bits 29-30 its reference
    /// and change bits ORed with the real key's where the page is in real
    /// storage, in the BC mode zero; bit 31 zero. R2 bits 28-31 must be
    /// zero.
    fn vma_isk(&mut self, mem: &MainStorage, r1: usize, r2: usize) -> Vma {
        self.cr6_keys()?;
        require(self.gpr[r2] & 0xF == 0)?;
        let half = self.machine_half(mem, self.gpr[r2])?;
        let real = match half.block {
            Some(abs) => mem.key(abs).map_err(|_| Exit::PassOn)?.to_byte(),
            None => 0,
        };
        let v = self.virtual_psw(mem, false)?;
        let key = half.virtual_key();
        let bits = if v.ec() {
            key & 0xF8 | (key | real) & (KEY_R | KEY_C)
        } else {
            key & 0xF8
        };
        self.gpr[r1] = (self.gpr[r1] & 0xFFFF_FF00) | u32::from(bits);
        Ok(())
    }

    /// SET STORAGE KEY: where the page is in real storage, the real key's
    /// access-control and fetch-protection bits from R1 bits 24-28, its
    /// reference and change bits zero, and their old values ORed into
    /// CP's backup bits; the virtual key from R1 bits 24-30, bit 7 zero
    /// (model choice). R1, as the PoP has it: the manual's step names R2.
    /// R2 bits 28-31 must be zero.
    fn vma_ssk(&mut self, mem: &MainStorage, r1: usize, r2: usize) -> Vma {
        self.cr6_keys()?;
        require(self.gpr[r2] & 0xF == 0)?;
        let half = self.machine_half(mem, self.gpr[r2])?;
        let key = self.gpr[r1] as u8;
        // SSK serializes (GA22-7000-10, p. 5-33).
        self.serialize();
        let mut real = 0;
        if let Some(abs) = half.block {
            // In one access, so that no reference or change bit that
            // another CPU or a channel sets in between is lost.
            real = self
                .swap_key(mem, abs, StorageKey::from_byte(key & 0xF8))
                .map_err(|_| Exit::PassOn)?
                .to_byte();
        }
        let swap = half.with(real, key & 0xFE);
        self.cp_store(mem, half.swap_at, &swap.to_be_bytes())?;
        self.serialize();
        Ok(())
    }

    /// RESET REFERENCE BIT: the condition code from the reference and
    /// change bits of the real key, where the page is in real storage,
    /// ORed with the virtual key's; the real reference bit reset, the real
    /// bits ORed into CP's backup bits, the virtual reference bit reset.
    fn vma_rrb(&mut self, mem: &MainStorage, addr: u32) -> Vma {
        self.cr6_not_s360()?;
        let half = self.machine_half(mem, addr)?;
        let mut real = 0;
        if let Some(abs) = half.block {
            real = mem
                .reset_reference(abs)
                .map_err(|_| Exit::PassOn)?
                .to_byte();
        }
        let key = half.virtual_key();
        let rc = (real | key) & (KEY_R | KEY_C);
        let swap = half.with(real, key & !KEY_R);
        self.cp_store(mem, half.swap_at, &swap.to_be_bytes())?;
        self.psw.cc = rc >> 1;
        Ok(())
    }

    /// LOAD REAL ADDRESS: the translation through the virtual machine's
    /// own tables (its CR0 and CR1 at MICCREG), each entry fetched through
    /// its real tables: cc 0 and its real address, or cc 1, 2 or 3 and the
    /// address of the invalid segment-table entry, the invalid page-table
    /// entry or the entry beyond a table's length, as LRA gives them
    /// (GA22-7000-10, p. 10-21). An invalid format passes on.
    fn vma_lra(&mut self, mem: &MainStorage, r1: usize, addr: u32) -> Vma {
        self.cr6_not_s360()?;
        let crs = self.virtual_crs(mem)?;
        let (cr0, cr1) = (self.cp_word(mem, crs)?, self.cp_word(mem, crs + 4)?);
        let format = Format::from_cr0(cr0).ok_or(Exit::PassOn)?;
        let (sx, px) = format.split(addr);
        let ste_at = ((cr1 & 0x00FF_FFC0) + 4 * sx) & ADDR_MASK;
        let (cc, value) = 'walk: {
            if !format.segment_1m && cr1 >> 24 < sx >> 4 {
                break 'walk (3, ste_at);
            }
            let mut ste = [0u8; 4];
            self.machine_fetch(mem, ste_at, &mut ste)?;
            let ste = u32::from_be_bytes(ste);
            if ste & STE_INVALID != 0 {
                break 'walk (1, ste_at);
            }
            require(ste & STE_FORMAT == 0)?;
            let pte_at = ((ste & 0x00FF_FFF8) + 2 * px) & ADDR_MASK;
            if ste >> 28 < px >> (format.page_bits() - 4) {
                break 'walk (3, pte_at);
            }
            let mut pte = [0u8; 2];
            self.machine_fetch(mem, pte_at, &mut pte)?;
            let pte = u16::from_be_bytes(pte);
            if pte & format.invalid_bit() != 0 {
                break 'walk (2, pte_at);
            }
            let frame = guest_frame(format, pte)?;
            (0, frame | (addr & ((1 << format.byte_bits()) - 1)))
        };
        self.gpr[r1] = value & ADDR_MASK;
        self.psw.cc = cc;
        Ok(())
    }

    /// SUPERVISOR CALL: the virtual machine's SVC
    /// interruption, through its real page 0, unless CR6 inhibits it, the
    /// virtual PSW has PER on, page 0 cannot be translated, the new PSW
    /// cannot be loaded (as LPSW), or it is SVC 76.
    fn vma_svc(&mut self, mem: &MainStorage, code: u8) -> Vma {
        self.cr6_is(CR6_ASSIST | CR6_NO_SVC, CR6_ASSIST)?;
        let v = self.virtual_psw(mem, true)?;
        require(!v.per())?;
        let page0 = self.machine_real(mem, 0)?;
        let mut new = [0u8; 8];
        self.frame_fetch(mem, page0 + SVC_NEW_PSW, &mut new)?;
        require(loadable(&new) && !v.switches(&new) && code != SVC_ERROR_RECORDING)?;
        // The old PSW in the virtual machine's mode: VMPSW with the real
        // PSW's condition code, program mask and instruction address; the
        // ILC and the code in it in the BC mode, at X'88' in the EC mode.
        // Stored with key 0, without low-address protection.
        let (ilc, cc, pm) = (self.psw.ilc, self.psw.cc, self.psw.program_mask);
        let a = self.psw.address.to_be_bytes();
        let b = v.bytes;
        let old = if v.ec() {
            [
                b[0],
                b[1],
                b[2] & 0xC0 | cc << 4 | pm,
                b[3],
                b[4],
                a[1],
                a[2],
                a[3],
            ]
        } else {
            [
                v.mask,
                v.byte1,
                0,
                code,
                ilc << 6 | cc << 4 | pm,
                a[1],
                a[2],
                a[3],
            ]
        };
        self.frame_store(mem, page0 + SVC_OLD_PSW, &old)?;
        if v.ec() {
            self.frame_store(mem, page0 + SVC_CODE, &[0, ilc << 1, 0, code])?;
        }
        self.load_virtual(mem, &v, new)
    }
}

impl Cpu {
    /// The virtual-interval-timer assist (SY20-0886-1, pp. 1-37, 1-420,
    /// 1-421): where the real interval timer is decremented by
    /// `decrements` while the real PSW is in the problem state and CR6
    /// bits 0 and 7 are on, the virtual machine's interval timer is
    /// decremented too. It is the word MICVTMR names, but only where that
    /// is the machine's timer: VMTIMER, or its location 80 through its
    /// real tables (MICRSEG); any other word is left alone (a model
    /// choice: CP's DMKLOG names AVMREAL there until the machine's page 0
    /// comes in). Going from positive or zero to negative, the real
    /// external interruption with code X'0100' becomes pending, for CP to
    /// queue the machine's. No PER event.
    pub(crate) fn vm_timer_assist(&mut self, mem: &MainStorage, decrements: u64) {
        if !self.psw.problem || !self.vm_timer_assist_on() {
            return;
        }
        let Ok(at) = self.vm_timer_word(mem) else {
            return;
        };
        let abs = self.absolute(at);
        let Ok(old) = mem.read_u32(abs) else {
            return;
        };
        let new = i64::from(old as i32) - decrements as i64;
        if old as i32 >= 0 && new < 0 {
            self.vm_timer_pending = true;
        }
        let _ = mem.write_u32(abs, new as u32);
        let _ = mem.mark(abs, true);
        self.timer_referenced(abs);
    }

    /// The timer assist installed and on (CR6 bits 0 and 7).
    fn vm_timer_assist_on(&self) -> bool {
        self.cr[6] & CR6_TIMER_ASSIST == CR6_TIMER_ASSIST
            && VM_TIMER_ASSIST.is_some_and(|i| self.facilities.contains(i))
    }

    /// In the real-time mode the host's time reaches the timers where the
    /// CPU reads the host clock, most often in CP; so that the timer
    /// assist decrements a virtual machine's timer by the time its real
    /// PSW was in the problem state, the host clock is read where that
    /// state ends with an interruption (here) and where an LPSW begins
    /// it ([`Self::vm_timer_assist_enters`]; DSP2 of the CP assist reads
    /// it as it sets the CPU timer). Reading the host clock anywhere else
    /// changes no result, as the time passes in the state it is read in:
    /// the tests of the state and of the assist only spare the reads
    /// elsewhere.
    pub(crate) fn vm_timer_assist_leaves(&mut self, mem: &MainStorage) {
        if self.psw.problem && self.vm_timer_assist_on() {
            self.sync_time(mem);
        }
    }

    /// The host clock read before an LPSW that begins the problem state
    /// (`problem`), with the timer assist on: the time up to it is CP's.
    pub(crate) fn vm_timer_assist_enters(&mut self, mem: &MainStorage, problem: bool) {
        if problem && !self.psw.problem && self.vm_timer_assist_on() {
            self.sync_time(mem);
        }
    }

    /// The real address of the virtual interval timer MICVTMR names, if it
    /// is VMTIMER or the machine's location 80 through its real tables;
    /// with extended real addressing that may be above 16M, so MICVTMR's
    /// address has 26 bits there, else 24.
    fn vm_timer_word(&self, mem: &MainStorage) -> Vma<u32> {
        let micblok = self.micblok();
        let real_mask = if self.extended_real() {
            REAL_MASK_26
        } else {
            ADDR_MASK
        };
        let at = self.cp_word(mem, micblok + MICVTMR)? & real_mask;
        let vmpsw = self.cp_word(mem, micblok + MICVPSW)? & ADDR_MASK;
        if at == vmpsw.wrapping_sub(VMPSW_IN_VMBLOK).wrapping_add(VMTIMER) & ADDR_MASK {
            return Ok(at);
        }
        require(at == self.machine_real(mem, MACHINE_TIMER)?)?;
        Ok(at)
    }
}
