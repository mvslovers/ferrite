//! S/370 control instructions (GA22-7000-10, chapter 10), without those of
//! the I/O subsystem.
//!
//! The facilities installed are the configuration's (`Cpu::facilities`,
//! D56), by default the standard ones of ferrite-isa's facility
//! catalogue, as on the oracle: translation, dual address space,
//! multiprocessing, PSW-key handling, extended, storage-key-instruction
//! extensions, test block and channel-set switching; not direct control.
//! The storage-key 4K-byte block is optional (D189): installed, a 4K
//! block has one key, which Ferrite keeps as its two 2K keys alike, and
//! bit 7 of control register 0 decides whether ISK, SSK and RRB are
//! performed (p. 3-7); not installed, the bit is ignored.
//! DIAGNOSE (model-dependent) is in `diagnose`. The I/O
//! instructions, CONCS and DISCS are in `io`.
//! The clock and timer instructions are in `timer`, SSAR and LASP in
//! `asn`, PC and PT in `linkage`.

use std::sync::LazyLock;

use ferrite_mem::{MainStorage, StorageKey};

use crate::cpu::{ADDR_MASK, Cpu, Exec, ProgramException as P, RunState, exc};
use crate::dat::{Format, Space, Walk};
use crate::psw::Psw;

/// CR0 bit 3: low-address protection.
const CR0_LOW_ADDRESS_PROTECTION: u32 = 0x1000_0000;
/// CR0 bit 1: SSM suppression.
const CR0_SSM_SUPPRESSION: u32 = 0x4000_0000;
/// CR0 bit 4: extraction authority.
const CR0_EXTRACTION_AUTHORITY: u32 = 0x0800_0000;
/// CR0 bit 5: secondary-space control.
const CR0_SECONDARY_SPACE: u32 = 0x0400_0000;
/// CR0 bit 7: storage-key-exception control (p. 3-7).
const CR0_STORAGE_KEY_EXCEPTION: u32 = 0x0100_0000;

/// The catalogue's index of the storage-key 4K-byte block (D189).
static STORAGE_KEY_4K: LazyLock<Option<u8>> = LazyLock::new(|| {
    crate::S370_FACILITIES
        .iter()
        .find(|f| f.id == "storage-key-4k-byte-block")
        .map(|f| f.index)
});

/// The catalogue's index of the dual-address-space facility.
static DUAL_ADDRESS_SPACE: LazyLock<Option<u8>> = LazyLock::new(|| {
    crate::S370_FACILITIES
        .iter()
        .find(|f| f.id == "dual-address-space")
        .map(|f| f.index)
});

/// Bits 8-20 of an address: the real address of a 2K block.
const BLOCK_2K: u32 = 0x00FF_F800;
/// Bits 1-19 of a real address: a 4K block for ISKE, SSKE, RRBE and TB.
const BLOCK_4K: u32 = 0x7FFF_F000;
/// Bits 8-19 of the prefix register.
pub(crate) const PREFIX_MASK: u32 = 0x00FF_F000;

/// SIGNAL PROCESSOR status bits (pp. 4-41, 4-42): bit 24 external call
/// pending, bit 25 stopped, bit 27 check stop, bit 30 invalid order.
const SIGP_EXTERNAL_CALL_PENDING: u32 = 0x0000_0080;
const SIGP_STOPPED: u32 = 0x0000_0040;
const SIGP_CHECK_STOP: u32 = 0x0000_0010;
const SIGP_INVALID_ORDER: u32 = 0x0000_0002;
/// Status bits 22 and 23, which S/370 does not assign: ESA/390's, for
/// store extended status at address alone here (SA22-7201-08, p. 4-52).
const SIGP_INCORRECT_STATE: u32 = 0x0000_0200;
const SIGP_INVALID_PARAMETER: u32 = 0x0000_0100;

fn aligned(addr: u32, size: u32) -> Exec {
    if addr.is_multiple_of(size) {
        Ok(())
    } else {
        Err(exc(P::Specification))
    }
}

impl Cpu {
    /// Whether the dual-address-space facility is installed (GA22-7000-10,
    /// pp. D-2, D-3).
    fn dual_address_space(&self) -> bool {
        DUAL_ADDRESS_SPACE.is_some_and(|i| self.facilities.contains(i))
    }

    /// Whether `psw` is free of early exceptions on this CPU
    /// (GA22-7000-10, p. 6-9): [`Psw::is_valid`], and bit 16 of an EC-mode
    /// PSW is one only with the dual-address-space facility.
    pub(crate) fn accepts(&self, psw: &Psw) -> bool {
        psw.is_valid() && (!psw.space_control || self.dual_address_space())
    }

    /// The PSW-key mask in CR3 bits 0-15 allows the key `key` (p. 10-41).
    fn key_allowed(&self, key: u8) -> bool {
        self.cr[3] & (0x8000_0000 >> key) != 0
    }

    /// Semiprivileged instructions controlled by the PSW-key mask: in the
    /// problem state the key must be allowed (privileged-operation
    /// exception). Without the dual-address-space facility, SPKA is
    /// privileged whatever the mask (p. 10-41).
    fn check_key_mask(&self, key: u8) -> Exec {
        if self.psw.problem && !(self.dual_address_space() && self.key_allowed(key)) {
            Err(exc(P::PrivilegedOperation))
        } else {
            Ok(())
        }
    }

    /// Semiprivileged instructions controlled by the extraction-authority
    /// control (CR0 bit 4) in the problem state. Without the
    /// dual-address-space facility, IPK is privileged whatever the
    /// control (p. 10-8).
    fn check_extraction_authority(&self) -> Exec {
        if self.psw.problem
            && !(self.dual_address_space() && self.cr[0] & CR0_EXTRACTION_AUTHORITY != 0)
        {
            Err(exc(P::PrivilegedOperation))
        } else {
            Ok(())
        }
    }

    /// Whether the storage-key 4K-byte block is installed (GA22-7000-10,
    /// pp. 3-7, D-5; D189): one key for each 4K block.
    pub(crate) fn single_key(&self) -> bool {
        STORAGE_KEY_4K.is_some_and(|i| self.facilities.contains(i))
    }

    /// ISK, SSK and RRB with the storage-key 4K-byte block: CR0 bit 7
    /// zero, a special-operation exception (pp. 6-25, 10-9, 10-37, 10-45),
    /// which comes after the privileged-operation exception and before
    /// the instructions' specification and addressing exceptions (the
    /// priority of pp. 6-30 to 6-32).
    fn storage_key_exception(&self) -> Exec<bool> {
        let single = self.single_key();
        if single && self.cr[0] & CR0_STORAGE_KEY_EXCEPTION == 0 {
            return Err(exc(P::SpecialOperation));
        }
        Ok(single)
    }

    /// The key of the 2K block of `abs` set to `key` in one access, by SSK
    /// or the VM assist's SSK: the other CPUs find it at their next access
    /// (D127). Gives the key before.
    pub(crate) fn swap_key(
        &self,
        mem: &MainStorage,
        abs: u64,
        key: StorageKey,
    ) -> Result<StorageKey, ferrite_mem::Addressing> {
        let old = mem.swap_key(abs, key)?;
        self.config.keys_set(self.cpu_address);
        Ok(old)
    }

    /// The keys of the 4K block of `abs` set to `key` in one access, and
    /// the signal log told of both; the other CPUs find them at their
    /// next access.
    fn set_keys_4k(&self, mem: &MainStorage, name: &str, abs: u64, key: StorageKey) -> Exec {
        let old = mem.swap_keys_4k(abs, key)?;
        self.config.keys_set(self.cpu_address);
        let first = abs & !0xFFF;
        for (half, k) in [first, first + 2048].into_iter().zip(old) {
            crate::signal_log::key_set(self, name, half, k.to_byte(), key.to_byte());
        }
        Ok(())
    }

    /// The reference bits of the 4K block of `abs` reset in one access,
    /// the signal log told of both; the condition code from the
    /// reference and change bits of both before (pp. 10-37, 10-38).
    fn reset_references_4k(&mut self, mem: &MainStorage, name: &str, abs: u64) -> Exec {
        let old = mem.reset_references_4k(abs)?;
        let first = abs & !0xFFF;
        for (half, k) in [first, first + 2048].into_iter().zip(old) {
            let k = k.to_byte();
            crate::signal_log::key_set(self, name, half, k, k & !StorageKey::REFERENCE);
        }
        self.psw.cc = ((old[0].to_byte() | old[1].to_byte()) >> 1) & 0x3;
        Ok(())
    }

    /// The key of a 4K block as ISKE gives it, and ISK with the storage-key
    /// 4K-byte block: the access-control and fetch-protection bits of the
    /// first 2K block, the reference and change bits of both (p. 10-9).
    fn key_4k(mem: &MainStorage, abs: u64) -> Exec<u8> {
        let [a, b] = mem.keys_4k(abs)?.map(StorageKey::to_byte);
        Ok((a & 0xF8) | ((a | b) & 0x06))
    }

    /// The absolute address of the 2K block designated by a real address
    /// for the storage-key instructions; its existence is checked
    /// (addressing exception).
    fn key_block(&self, mem: &MainStorage, real: u32) -> Exec<u64> {
        let abs = self.absolute(real & BLOCK_2K);
        mem.key(abs)?;
        Ok(abs)
    }

    /// The block address for SSK and ISK: R2 bits 28-31 must be zero
    /// (pp. 10-8, 10-45).
    fn key_operand(&self, mem: &MainStorage, r2: usize) -> Exec<u64> {
        if self.gpr[r2] & 0xF != 0 {
            return Err(exc(P::Specification));
        }
        self.key_block(mem, self.gpr[r2])
    }

    /// Control instructions; `insn` is the instruction, `addr` the
    /// second-operand address of the RS, SI and S formats.
    pub(crate) fn control(&mut self, mem: &MainStorage, insn: &[u8; 6], addr: u32) -> Exec {
        let op = u16::from_be_bytes([insn[0], insn[1]]);
        // The serializing ones of them (p. 5-33): SSK, WRD, RDD, SIGP,
        // MVCP, MVCS; CONCS, DISCS, STCK, PTLB, SPX, PC, SAC, IPTE, SSAR,
        // PT, TB. Before the operation and again after it (p. 5-34).
        let serializing = matches!(insn[0], 0x08 | 0x84 | 0x85 | 0xAE | 0xDA | 0xDB)
            || matches!(
                op,
                0xB200
                    | 0xB201
                    | 0xB205
                    | 0xB20D
                    | 0xB210
                    | 0xB218
                    | 0xB219
                    | 0xB221
                    | 0xB225
                    | 0xB228
                    | 0xB22C
            );
        if !serializing {
            return self.control_operation(mem, insn, addr);
        }
        self.serialize();
        let result = self.control_operation(mem, insn, addr);
        self.serialize();
        result
    }

    fn control_operation(&mut self, mem: &MainStorage, insn: &[u8; 6], addr: u32) -> Exec {
        let (r1, r2) = (usize::from(insn[1] >> 4), usize::from(insn[1] & 0xF));
        let (r3, i2) = (r2, insn[1]);
        let op = u16::from_be_bytes([insn[0], insn[1]]);
        match insn[0] {
            // SSK (p. 10-45): key from R1 bits 24-30, reference and change
            // bits included; with the storage-key 4K-byte block the key of
            // the 4K block.
            0x08 => {
                let single = self.storage_key_exception()?;
                let abs = self.key_operand(mem, r2)?;
                let key = StorageKey::from_byte(self.gpr[r1] as u8);
                if single {
                    self.set_keys_4k(mem, "ssk", abs, key)?;
                } else {
                    let old = self.swap_key(mem, abs, key)?.to_byte();
                    crate::signal_log::key_set(self, "ssk", abs, old, key.to_byte());
                }
            }
            // ISK (pp. 10-8, 10-9): EC mode inserts the seven key bits, BC
            // mode the access-control and fetch-protection bits; with the
            // storage-key 4K-byte block those of the 4K block.
            0x09 => {
                let single = self.storage_key_exception()?;
                let abs = self.key_operand(mem, r2)?;
                let key = if single {
                    Self::key_4k(mem, abs)?
                } else {
                    mem.key(abs)?.to_byte()
                };
                let bits = if self.psw.ec { key & 0xFE } else { key & 0xF8 };
                self.gpr[r1] = (self.gpr[r1] & 0xFFFF_FF00) | u32::from(bits);
            }
            // SSM (p. 10-46). With an EC-mode PSW, bits 0 and 2-4 must be
            // zero afterwards; the operation is completed.
            0x80 => {
                if self.cr[0] & CR0_SSM_SUPPRESSION != 0 {
                    return Err(exc(P::SpecialOperation));
                }
                let mask = self.fetch_be::<1>(mem, addr)? as u8;
                self.set_system_mask_checked(mask)?;
            }
            // STNSM, STOSM (p. 10-50): the system mask is stored, then
            // ANDed or ORed with I2.
            0xAC | 0xAD => {
                self.store(mem, addr, &[self.psw.system_mask])?;
                let mask = if insn[0] == 0xAC {
                    self.psw.system_mask & i2
                } else {
                    self.psw.system_mask | i2
                };
                self.set_system_mask_checked(mask)?;
            }
            // SIGP (p. 10-46)
            0xAE => self.signal_processor(mem, r1, r3, addr)?,
            // STCTL, LCTL (pp. 10-48, 10-20): control registers R1
            // through R3, wrapping from 15 to 0; unassigned bits are
            // stored as loaded. Without an allocation: MVS executes them
            // millions of times in an IPL. One register is one word;
            // more go through an array of 16 words.
            0xB6 => {
                aligned(addr, 4)?;
                if r1 == r3 {
                    self.store_be::<4>(mem, addr, u64::from(self.cr[r1]))?;
                } else {
                    let mut data = [0u8; 64];
                    let mut at = 0;
                    for r in Self::register_range(r1, r3) {
                        data[at..at + 4].copy_from_slice(&self.cr[r].to_be_bytes());
                        at += 4;
                    }
                    self.store(mem, addr, &data[..at])?;
                }
            }
            0xB7 => {
                aligned(addr, 4)?;
                let format = self.cr[0] & 0x00F8_0000;
                if r1 == r3 {
                    self.cr[r1] = self.fetch_be::<4>(mem, addr)? as u32;
                } else {
                    // All of the operand is fetched before a register is
                    // loaded: an access exception leaves them as they were.
                    let n = (r3 + 16 - r1) % 16 + 1;
                    let mut data = [0u8; 64];
                    self.fetch(mem, addr, &mut data[..4 * n])?;
                    for (r, w) in Self::register_range(r1, r3).zip(data.as_chunks::<4>().0) {
                        self.cr[r] = u32::from_be_bytes(*w);
                    }
                }
                // The TLB holds translations of one format (CR0 bits 8-12).
                if self.cr[0] & 0x00F8_0000 != format {
                    self.tlb.clear();
                }
            }
            0xB2 => self.control_b2(mem, insn, op, addr)?,
            // MVCK, MVCP, MVCS (pp. 10-22 to 10-25)
            // The special-operation exception comes before the privileged-
            // operation exception of the PSW-key mask (priority of
            // execution, p. 10-23); MVCK has no special-operation exception
            // (p. 10-24).
            0xD9..=0xDB => {
                let key = ((self.gpr[r3] >> 4) & 0xF) as u8;
                if insn[0] != 0xD9 && (self.cr[0] & CR0_SECONDARY_SPACE == 0 || !self.psw.dat()) {
                    return Err(exc(P::SpecialOperation));
                }
                self.check_key_mask(key)?;
                let (a1, a2) = self.ss_addresses(insn);
                let (pkey, space) = (self.psw.key, self.operand_space());
                // MVCK: op2 with the R3 key. MVCP: op1 primary, op2
                // secondary with the R3 key. MVCS: the reverse.
                let (op1, op2) = match insn[0] {
                    0xD9 => ((pkey, space), (key, space)),
                    0xDA => ((pkey, Space::Primary), (key, Space::Secondary)),
                    _ => ((key, Space::Secondary), (pkey, Space::Primary)),
                };
                self.move_with_key(mem, r1, (a1, op1), (a2, op2))?;
            }
            // LASP, TPROT (pp. 10-12, 10-52 to 10-54); the assists for MVS
            // (GA22-7079-1, `assists`).
            0xE5 => {
                let (a1, a2) = self.ss_addresses(insn);
                match insn[1] {
                    0x00 => self.load_address_space_parameters(mem, a1, a2)?,
                    0x01 => self.test_protection(mem, a1, ((a2 >> 4) & 0xF) as u8)?,
                    0x02 => self.fix_page(mem, a1, a2)?,
                    0x03 => self.svc_assist(mem, a1, a2)?,
                    0x04..=0x07 => self.lock(mem, insn[1], a1, a2)?,
                    0x08..=0x0D => self.trace_entry(mem, insn[1], a1, a2)?,
                    _ => unreachable!("not a control instruction: {op:04X}"),
                }
            }
            _ => unreachable!("not a control instruction: {op:04X}"),
        }
        Ok(())
    }

    /// The first- and second-operand addresses of the SS and SSE formats.
    pub(crate) fn ss_addresses(&self, insn: &[u8; 6]) -> (u32, u32) {
        let displacement = |hi: u8, lo: u8| u32::from(hi & 0xF) << 8 | u32::from(lo);
        (
            self.effective(0, usize::from(insn[2] >> 4), displacement(insn[2], insn[3])),
            self.effective(0, usize::from(insn[4] >> 4), displacement(insn[4], insn[5])),
        )
    }

    /// LOAD REAL ADDRESS (p. 10-21): translates through the tables, whether
    /// DAT is on or not, and gives the real address (cc 0), or the address
    /// of the invalid segment-table entry (cc 1), of the invalid page-table
    /// entry (cc 2), or of the entry beyond a table length (cc 3).
    pub(crate) fn load_real_address(&mut self, mem: &MainStorage, r1: usize, addr: u32) -> Exec {
        let space = if self.psw.ec && self.psw.space_control {
            Space::Secondary
        } else {
            Space::Primary
        };
        let (cc, value) = match self.walk(mem, addr, space)? {
            Walk::Real { real, .. } => (0, real),
            Walk::SegmentInvalid(entry) => (1, entry),
            Walk::PageInvalid(entry) => (2, entry),
            Walk::SegmentLength(entry) | Walk::PageLength(entry) => (3, entry),
        };
        self.gpr[r1] = value;
        self.psw.cc = cc;
        Ok(())
    }

    /// TEST PROTECTION: cc 0 fetch and store permitted, 1 fetch only, 2
    /// neither, 3 the translation is not available. Key-controlled,
    /// segment and low-address protection are tested; storage is not
    /// accessed.
    fn test_protection(&mut self, mem: &MainStorage, logical: u32, key: u8) -> Exec {
        let (real, protected) = if self.psw.dat() {
            match self.walk(mem, logical, self.operand_space())? {
                Walk::Real { real, protected } => (real, protected),
                _ => {
                    self.psw.cc = 3;
                    return Ok(());
                }
            }
        } else {
            (logical, false)
        };
        let k = mem.key(self.absolute(real))?;
        let matches = key == 0 || k.access() == key;
        let fetch = matches || !k.fetch_protected();
        let low = self.cr[0] & CR0_LOW_ADDRESS_PROTECTION != 0 && logical <= 511;
        let store = matches && !protected && !low;
        self.psw.cc = if store {
            0
        } else if fetch {
            1
        } else {
            2
        };
        Ok(())
    }

    /// The absolute addresses of the two 2K blocks of a 4K block at a real
    /// address; both must be available (addressing exception).
    fn block_4k(&self, mem: &MainStorage, real: u32) -> Exec<(u64, u64)> {
        let abs = self.absolute(real & BLOCK_4K);
        mem.key(abs)?;
        mem.key(abs + 2048)?;
        Ok((abs, abs + 2048))
    }

    /// The two-byte opcodes X'B2xx'.
    fn control_b2(&mut self, mem: &MainStorage, insn: &[u8; 6], op: u16, addr: u32) -> Exec {
        // RRE format: R1 and R2 in the fourth byte.
        let (r1, r2) = (usize::from(insn[3] >> 4), usize::from(insn[3] & 0xF));
        match op {
            // STIDP (pp. 10-48, 10-49)
            0xB202 => {
                aligned(addr, 8)?;
                self.store(mem, addr, &self.cpu_id.to_be_bytes())?;
            }
            // SPKA (p. 10-41): the key is address bits 24-27.
            0xB20A => {
                let key = ((addr >> 4) & 0xF) as u8;
                self.check_key_mask(key)?;
                self.psw.key = key;
            }
            // IPK (p. 10-8): the PSW key to GR2 bits 24-27.
            0xB20B => {
                self.check_extraction_authority()?;
                self.gpr[2] = (self.gpr[2] & 0xFFFF_FF00) | u32::from(self.psw.key) << 4;
            }
            // PTLB (p. 10-36).
            0xB20D => {
                self.tlb.clear();
                crate::signal_log::purge(self, "ptlb", None);
            }
            // SPX (pp. 10-40, 10-41). Model choice, as on the oracle: the
            // new prefix area is tested (addressing exception, suppressed).
            0xB210 => {
                aligned(addr, 4)?;
                let prefix = self.fetch_be::<4>(mem, addr)? as u32 & PREFIX_MASK;
                mem.key(u64::from(prefix))?;
                self.prefix = prefix;
                self.tlb.clear();
            }
            // STPX, STAP (p. 10-49, 10-48)
            0xB211 => {
                aligned(addr, 4)?;
                self.store(mem, addr, &(self.prefix & PREFIX_MASK).to_be_bytes())?;
            }
            0xB212 => {
                aligned(addr, 2)?;
                self.store(mem, addr, &self.cpu_address.to_be_bytes())?;
            }
            // RRB (pp. 10-36, 10-37): cc from the reference and change bits
            // before the reference bit is reset; with the storage-key
            // 4K-byte block those of the 4K block.
            0xB213 => {
                let single = self.storage_key_exception()?;
                let abs = self.key_block(mem, addr)?;
                if single {
                    self.reset_references_4k(mem, "rrb", abs)?;
                } else {
                    let key = mem.reset_reference(abs)?;
                    self.psw.cc = (u8::from(key.referenced()) << 1) | u8::from(key.changed());
                    let reset = key.to_byte() & !StorageKey::REFERENCE;
                    crate::signal_log::key_set(self, "rrb", abs, key.to_byte(), reset);
                }
            }
            // SAC (p. 10-38): not privileged; needs the secondary-space
            // control and DAT on.
            0xB219 => {
                if self.cr[0] & CR0_SECONDARY_SPACE == 0 || !self.psw.dat() {
                    return Err(exc(P::SpecialOperation));
                }
                // Address bits 20-23: bits 20-22 must be zero, bit 23 is
                // the new PSW bit 16.
                let mode = (addr >> 8) & 0xF;
                if mode & 0xE != 0 {
                    return Err(exc(P::Specification));
                }
                self.psw.space_control = mode & 1 != 0;
            }
            // IPTE (pp. 10-11, 10-12): the page-table origin in R1, the
            // page index from the virtual address in R2. The entry is
            // fetched and the byte with the invalid bit stored, subject to
            // key-controlled and (for the store) low-address protection.
            0xB221 => {
                let format =
                    Format::from_cr0(self.cr[0]).ok_or_else(|| exc(P::TranslationSpecification))?;
                let (_, px) = format.split(self.gpr[r2]);
                let entry = (self.gpr[r1] & 0x00FF_FFF8).wrapping_add(px * 2) & ADDR_MASK;
                let key = self.psw.key;
                let first = self.access_real(mem, entry, false, key, false)?;
                let second = self.access_real(mem, (entry + 1) & ADDR_MASK, false, key, false)?;
                let target = self.access_real(mem, (entry + 1) & ADDR_MASK, true, key, true)?;
                let _ = Self::rd(mem, first);
                let byte = Self::rd(mem, second) | format.invalid_bit() as u8;
                self.wr(mem, target, byte);
                // The entry is IPTE's operand, by its real address: its
                // fetch and the store of its second byte (N123 (14)).
                self.real_referenced(first, 1, crate::compare::Used::Fetch);
                self.real_referenced(second, 1, crate::compare::Used::Fetch);
                self.real_referenced(target, 1, crate::compare::Used::Store);
                // Clearing all of the TLB clears at least the entries made
                // with this page-table entry (p. 10-12), in this CPU and
                // in the others of the configuration.
                self.tlb.clear();
                crate::signal_log::purge(self, "ipte", Some((self.gpr[r1], self.gpr[r2])));
                self.config.purge_tlbs(self.cpu_address);
                self.tlbs_purged();
            }
            // IVSK, IAC, EPAR, ESAR (pp. 10-6, 10-7, 10-10). DAT off comes
            // before the extraction authority (priority of execution,
            // pp. 10-7, 10-8, 10-11).
            0xB223 | 0xB224 | 0xB226 | 0xB227 => {
                if !self.psw.dat() {
                    return Err(exc(P::SpecialOperation));
                }
                self.check_extraction_authority()?;
                match op {
                    // IVSK: the access-control and fetch-protection bits of
                    // the key of a virtual address.
                    0xB223 => {
                        let (real, _) =
                            self.translate(mem, self.gpr[r2] & ADDR_MASK, self.operand_space())?;
                        let key = mem.key(self.absolute(real))?.to_byte() & 0xF8;
                        self.gpr[r1] = (self.gpr[r1] & 0xFFFF_FF00) | u32::from(key);
                    }
                    // IAC: PSW bit 16 to R1 bit 23 and to the cc.
                    0xB224 => {
                        let secondary = u32::from(self.psw.space_control);
                        self.gpr[r1] = (self.gpr[r1] & 0xFFFF_00FF) | secondary << 8;
                        self.psw.cc = secondary as u8;
                    }
                    // EPAR, ESAR: PASN (CR4) and SASN (CR3), bits 16-31.
                    0xB226 => self.gpr[r1] = self.cr[4] & 0xFFFF,
                    _ => self.gpr[r1] = self.cr[3] & 0xFFFF,
                }
            }
            // ISKE (p. 10-9): of a double-key 4K block, the key of the first
            // 2K block with the reference and change bits of both; of a
            // single-key block its key, which is the same (D189). Both keys
            // in one access (p. 5-28).
            0xB229 => {
                let (a, _) = self.block_4k(mem, self.gpr[r2])?;
                let key = Self::key_4k(mem, a)?;
                self.gpr[r1] = (self.gpr[r1] & 0xFFFF_FF00) | u32::from(key);
            }
            // RRBE (p. 10-37): the reference bits of both keys are reset;
            // cc from the reference and change bits of both before. In one
            // access, so that no CPU sees one reset and not the other.
            0xB22A => {
                let (a, _) = self.block_4k(mem, self.gpr[r2])?;
                self.reset_references_4k(mem, "rrbe", a)?;
            }
            // SSKE (p. 10-45): both keys from R1 bits 24-30, in one access.
            0xB22B => {
                let (a, _) = self.block_4k(mem, self.gpr[r2])?;
                let key = StorageKey::from_byte(self.gpr[r1] as u8);
                self.set_keys_4k(mem, "sske", a, key)?;
            }
            // TB (pp. 10-50 to 10-52): the 4K block is usable and cleared
            // (cc 0); only low-address protection applies.
            0xB22C => {
                let real = self.gpr[r2] & BLOCK_4K;
                if self.cr[0] & CR0_LOW_ADDRESS_PROTECTION != 0 && real < 512 {
                    return Err(exc(P::Protection));
                }
                let (a, b) = self.block_4k(mem, real)?;
                mem.write(a, &[0u8; 4096])?;
                mem.mark(a, true)?;
                mem.mark(b, true)?;
                self.real_referenced(a, 4096, crate::compare::Used::Store);
                self.gpr[0] = 0;
                self.psw.cc = 0;
            }
            // CONCS, DISCS (pp. 10-4 to 10-6); STIDC (p. 13-32)
            0xB200 => self.connect_channel_set(addr)?,
            0xB201 => self.disconnect_channel_set(addr)?,
            0xB203 => self.io_instruction(mem, op, addr)?,
            0xB204..=0xB209 => self.clock_instruction(mem, op, addr)?,
            0xB218 => self.program_call(mem, addr)?,
            0xB225 => self.set_secondary_asn(mem, r1)?,
            0xB228 => self.program_transfer(mem, r1, r2)?,
            // ADD FRR (GA22-7079-1, p. 9), an assist for MVS (`assists`).
            0xB242 => self.add_frr(mem, r1, r2)?,
            _ => {
                return Err(self.unimplemented(format!("control instruction {op:04X}")));
            }
        }
        Ok(())
    }

    /// Replaces the system mask; in EC mode an invalid result is a
    /// specification exception after the operation is completed (early
    /// exception, ILC of the instruction).
    fn set_system_mask_checked(&mut self, mask: u8) -> Exec {
        self.psw.set_system_mask(mask);
        if self.accepts(&self.psw) {
            Ok(())
        } else {
            Err(exc(P::Specification))
        }
    }

    /// Registers R1 through R3, wrapping around from 15 to 0.
    pub(crate) fn register_range(r1: usize, r3: usize) -> impl Iterator<Item = usize> {
        let n = (r3 + 16 - r1) % 16 + 1;
        (0..n).map(move |i| (r1 + i) % 16)
    }

    /// MOVE WITH KEY, MOVE TO PRIMARY, MOVE TO SECONDARY (pp. 10-22 to
    /// 10-25): at most 256 bytes, the true length in R1, each operand with
    /// its own access key and address space. cc 3 if the true length
    /// exceeds 256.
    fn move_with_key(
        &mut self,
        mem: &MainStorage,
        r1: usize,
        (a1, (key1, space1)): (u32, (u8, Space)),
        (a2, (key2, space2)): (u32, (u8, Space)),
    ) -> Exec {
        let length = self.gpr[r1];
        let n = length.min(256);
        // Model choice, as on the oracle: the operands are checked byte by
        // byte, the source before the target, so the first byte that
        // cannot be accessed decides the exception. Nothing is moved before
        // all bytes are checked.
        let mut src = Vec::with_capacity(n as usize);
        let mut dst = Vec::with_capacity(n as usize);
        for i in 0..n {
            src.push(self.access_in(mem, a2.wrapping_add(i), false, key2, space2)?);
            dst.push(self.access_in(mem, a1.wrapping_add(i), true, key1, space1)?);
        }
        for (i, (s, d)) in (0u32..).zip(src.iter().zip(&dst)) {
            self.wr(mem, *d, Self::rd(mem, *s));
            // Each byte's fetch and store, in the operand's own space
            // (D218).
            self.operand_referenced(
                a2.wrapping_add(i) & ADDR_MASK,
                *s,
                1,
                crate::compare::Used::Fetch,
            );
            self.operand_referenced(
                a1.wrapping_add(i) & ADDR_MASK,
                *d,
                1,
                crate::compare::Used::Store,
            );
        }
        self.psw.cc = if length > 256 { 3 } else { 0 };
        Ok(())
    }

    /// SIGNAL PROCESSOR (p. 10-46; orders pp. 4-38 to 4-43). The CPU
    /// address is R3 bits 16-31, the order code address bits 24-31. A CPU
    /// address outside the configuration is not operational (cc 3). The
    /// signaling facility in use by another CPU, or an addressed CPU that
    /// has not yet performed a start, stop, restart or stop-and-store-status
    /// order, gives cc 2 to every order but the resets and the unassigned
    /// ones (p. 4-40). An order is accepted (cc 0) or rejected with the
    /// status in R1 (cc 1), as the chart on p. 4-42 has it. The addressed
    /// CPU performs it at its next interruption point; an external call or
    /// emergency signal is pending in it at once, with this CPU's address.
    /// A CPU in the check-stop state is never busy; it accepts the resets,
    /// which leave the state, and rejects sense, external call, emergency
    /// signal, start, stop, restart and stop and store status with the
    /// check-stop bit (sense with the external call pending too), an
    /// unassigned order with invalid order alone (pp. 4-40 to 4-42; D118
    /// Q2).
    ///
    /// A CPU in the load state, as a failed load leaves it until a reset
    /// or another load (pp. 4-2, 4-3, 4-36), accepts the orders that
    /// change its state or its interruptions without effect: start is
    /// effective only in the stopped state, stop only in the operating
    /// state, and stop and store status, restart, external call and
    /// emergency signal only in the stopped or the operating state (p.
    /// 4-39). The manual gives no condition code or status for an order
    /// that is not effective: no status bit names the load state, and
    /// bits 24 to 29 are presented "only when the condition precludes the
    /// successful execution of the specified order" (pp. 4-41, 4-42). So
    /// such an order is accepted (cc 0) and nothing becomes pending, as
    /// the stop key has no effect in the load state (p. 12-4); a sense
    /// then finds the CPU neither stopped nor busy. A model may present
    /// operator intervening (cc 1, bit 26) instead, a model-dependent
    /// condition, which Ferrite does not choose.
    ///
    /// With the basic floating-point extensions there is ESA/390's order
    /// X'11', store extended status at address, which S/370 does not
    /// assign (SA22-7201-08, pp. 4-47 to 4-49): accepted for a stopped
    /// CPU only, so in a configuration of one CPU it answers incorrect
    /// state; its parameter is in R1 + 1 for an even R1 and in R1 for an
    /// odd one.
    fn signal_processor(&mut self, mem: &MainStorage, r1: usize, r3: usize, addr: u32) -> Exec {
        let target = self.gpr[r3] as u16;
        let order = addr & ADDR_MASK & 0xFF;
        self.signal_order(mem, r1, target, order);
        // The log of the signals between CPUs.
        if crate::signal_log::enabled() {
            let status = (self.psw.cc == 1).then(|| self.gpr[r1]);
            crate::signal_log::sigp(self, order as u8, target, status);
        }
        Ok(())
    }

    /// The order `order` of SIGNAL PROCESSOR for the CPU at `target`: the
    /// condition code, and the status in R1 where it is stored.
    fn signal_order(&mut self, mem: &MainStorage, r1: usize, target: u16, order: u32) {
        use crate::mp::order;
        let me = self.cpu_address;
        let config = self.config.clone();
        if target >= config.cpus() {
            self.psw.cc = 3;
            return;
        }
        let Some(_facility) = config.signaling() else {
            self.psw.cc = 2;
            return;
        };
        let extended = crate::x370::bfpe::installed(&self.facilities);
        let functions = matches!(order, 0x01..=0x06 | 0x09) || (extended && order == 0x11);
        // The orders before the state: an order is performed after the
        // state it brings is known, and no other comes while this CPU has
        // the signaling facility.
        let orders = config.orders(target);
        let state = if target == me {
            None
        } else {
            config.state(target)
        };
        let check_stop = state == Some(RunState::CheckStop);
        if functions && !check_stop && orders & !order::NOT_SIGP != 0 {
            self.psw.cc = 2;
            return;
        }
        let stopped = state == Some(RunState::Stopped);
        let load = state == Some(RunState::Load);
        let status = match order {
            // The check-stop state (p. 4-42): sense with every status the
            // CPU has, the others with the check stop alone.
            0x01 if check_stop => {
                let pending = config.external_call(target).is_some();
                SIGP_CHECK_STOP
                    | if pending {
                        SIGP_EXTERNAL_CALL_PENDING
                    } else {
                        0
                    }
            }
            0x02..=0x06 | 0x09 if check_stop => SIGP_CHECK_STOP,
            // The load state: accepted, not effective (above).
            0x02..=0x06 | 0x09 if load => 0,
            // Sense: the external call pending and the stopped state.
            0x01 => {
                let mut status = 0;
                if config.external_call(target).is_some() {
                    status |= SIGP_EXTERNAL_CALL_PENDING;
                }
                if stopped {
                    status |= SIGP_STOPPED;
                }
                status
            }
            // External call: only one can be pending (p. 6-12).
            0x02 => {
                if config.call(target, me) {
                    0
                } else {
                    SIGP_EXTERNAL_CALL_PENDING
                }
            }
            // Emergency signal: one pending per sending CPU (p. 6-11).
            0x03 => {
                config.signal_emergency(target, me);
                0
            }
            // Start, effective in the stopped state; stop, in the operating
            // state; restart and stop and store status in either. A CPU
            // stopping itself takes its pending interruptions first, at the
            // end of this instruction (p. 4-43, programming note 1).
            0x04 => {
                config.post(target, order::START);
                0
            }
            0x05 => {
                config.post(target, order::STOP);
                0
            }
            0x06 => {
                config.post(target, order::RESTART);
                0
            }
            0x09 => {
                config.post(target, order::STORE_STATUS);
                0
            }
            // Initial program reset, initial microprogram load (model
            // choice, as on the oracle: like initial program reset),
            // initial CPU reset; program reset, CPU reset. The program
            // resets also reset the channels connected to the CPU, and
            // only those (p. 4-43); the CPU resets reset no I/O (p. 4-39).
            0x07 | 0x0A => {
                self.io.reset_connected(target);
                config.post(target, order::INITIAL_CPU_RESET);
                0
            }
            0x0B => {
                config.post(target, order::INITIAL_CPU_RESET);
                0
            }
            0x08 => {
                self.io.reset_connected(target);
                config.post(target, order::CPU_RESET);
                0
            }
            0x0C => {
                config.post(target, order::CPU_RESET);
                0
            }
            0x11 if extended => {
                if stopped {
                    Self::store_extended_order(mem, &config, target, self.gpr[r1 | 1])
                } else {
                    SIGP_INCORRECT_STATE
                }
            }
            _ => SIGP_INVALID_ORDER,
        };
        if status == 0 {
            self.psw.cc = 0;
        } else {
            self.gpr[r1] = status;
            self.psw.cc = 1;
        }
    }

    /// Store extended status at address for the stopped CPU at `target`:
    /// the 512-byte save area at bits 1-22 of the parameter, the 4K
    /// extended save area at bits 1-19 of the save area's bytes 212-215,
    /// both absolute; either one not available in the configuration, or
    /// an extended save area at 0, is an invalid parameter. Storage ends
    /// on a 4K boundary, so a save area is there when its word at 212
    /// is, and an extended save area when its first byte is. Returns the
    /// status, zero when the order is accepted.
    fn store_extended_order(
        mem: &MainStorage,
        config: &crate::mp::Configuration,
        target: u16,
        parameter: u32,
    ) -> u32 {
        let save = parameter & 0x7FFF_FE00;
        let Ok(word) = mem.read_u32(u64::from(save) + 212) else {
            return SIGP_INVALID_PARAMETER;
        };
        let extended = word & 0x7FFF_F000;
        if extended == 0 || u64::from(extended) >= mem.size() {
            return SIGP_INVALID_PARAMETER;
        }
        config.post_store_extended(target, save, extended);
        0
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Psw, Reset, Step};

    /// STCTL and LCTL (GA22-7000-10, pp. 10-48, 10-20), in steps and in a
    /// run: one register, a range that wraps from 15 to 0, all sixteen,
    /// and an operand across a 2K block. LCTL fetches all of its operand
    /// before it loads a register: an addressing exception leaves them
    /// all; STCTL stores nothing then. An operand not on a word boundary
    /// is a specification exception. A changed translation format (CR0
    /// bits 8-12) clears the TLB, a load of the same format keeps it.
    #[test]
    fn store_and_load_control() {
        const FILL: u32 = 0xEEEE_EEEE;
        for run in [false, true] {
            // R12 the base of the operand; storage around it filled.
            let machine = |program: [u8; 4], base: u32| {
                let mem = MainStorage::new(64 * 1024);
                mem.write(0x1000, &program).unwrap();
                for at in (0x2000..0x2900).step_by(4) {
                    mem.write(at, &FILL.to_be_bytes()).unwrap();
                }
                mem.write(0xFFF0, &[0xEE; 16]).unwrap();
                let mut cpu = Cpu::new();
                cpu.reset(Reset::InitialCpu);
                cpu.state = RunState::Operating;
                cpu.psw = Psw::from_bytes([0, 0, 0, 0, 0, 0, 0x10, 0x00]);
                for (r, cr) in cpu.cr.iter_mut().enumerate() {
                    *cr = 0x0101_0101 * (0x10 + r as u32);
                }
                cpu.gpr[12] = base;
                (cpu, mem)
            };
            let one = |cpu: &mut Cpu, mem: &MainStorage| {
                if run {
                    cpu.run(mem, 1).1
                } else {
                    cpu.step(mem)
                }
            };
            let words = |mem: &MainStorage, at: u64, n: u64| -> Vec<u32> {
                (0..n).map(|k| mem.read_u32(at + 4 * k).unwrap()).collect()
            };
            let cr = |r: u32| 0x0101_0101 * (0x10 + r);

            // STCTL: the registers in order, the words around as they
            // were.
            for (program, at, regs) in [
                ([0xB6, 0x55, 0xC0, 0x08], 0x2008, vec![5]), // STCTL 5,5,8(12)
                ([0xB6, 0xE1, 0xC0, 0x08], 0x2008, vec![14, 15, 0, 1]), // 14,1
                ([0xB6, 0xE1, 0xC7, 0xF8], 0x27F8, vec![14, 15, 0, 1]), // X'7F8'
                ([0xB6, 0x0F, 0xC0, 0x08], 0x2008, (0..16).collect()), // 0,15
            ] {
                let (mut cpu, mem) = machine(program, 0x2000);
                assert_eq!(one(&mut cpu, &mem), Step::Executed, "{run} {program:02X?}");
                let n = regs.len() as u64;
                let stored: Vec<u32> = regs.iter().map(|&r| cr(r)).collect();
                assert_eq!(words(&mem, at, n), stored, "{run} {program:02X?}");
                assert_eq!(words(&mem, at - 4, 1), [FILL], "{run} {program:02X?}");
                assert_eq!(words(&mem, at + 4 * n, 1), [FILL], "{run} {program:02X?}");
            }

            // LCTL: the registers in order from the words, the others as
            // they were.
            for (program, at, regs) in [
                ([0xB7, 0x66, 0xC0, 0x08], 0x2008, vec![6]), // LCTL 6,6,8(12)
                ([0xB7, 0xE1, 0xC0, 0x08], 0x2008, vec![14, 15, 0, 1]), // 14,1
                ([0xB7, 0xE1, 0xC7, 0xF8], 0x27F8, vec![14, 15, 0, 1]), // X'7F8'
                ([0xB7, 0x0F, 0xC0, 0x08], 0x2008, (0..16).collect()), // 0,15
            ] {
                let (mut cpu, mem) = machine(program, 0x2000);
                for (k, _) in regs.iter().enumerate() {
                    let w = 0xA000_0000 | (k as u32) << 16 | 0x1234;
                    mem.write(at + 4 * k as u64, &w.to_be_bytes()).unwrap();
                }
                assert_eq!(one(&mut cpu, &mem), Step::Executed, "{run} {program:02X?}");
                for r in 0..16u32 {
                    let want = match regs.iter().position(|&x| x == r) {
                        Some(k) => 0xA000_0000 | (k as u32) << 16 | 0x1234,
                        None => cr(r),
                    };
                    assert_eq!(cpu.cr[r as usize], want, "{run} {program:02X?} CR{r}");
                }
            }

            // Not on a word boundary; past the end of storage, also in
            // part: nothing stored, no register loaded.
            for (program, base) in [
                ([0xB6, 0x55, 0xC0, 0x0A], 0x2000),  // STCTL 5,5,10(12)
                ([0xB6, 0xE1, 0xC7, 0xFA], 0x2000),  // STCTL 14,1,X'7FA'(12)
                ([0xB7, 0x55, 0xC0, 0x0A], 0x2000),  // LCTL 5,5,10(12)
                ([0xB7, 0xE1, 0xC7, 0xFA], 0x2000),  // LCTL 14,1,X'7FA'(12)
                ([0xB6, 0x55, 0xC0, 0x00], 0x10000), // STCTL 5,5,0(12)
                ([0xB6, 0x03, 0xC0, 0x00], 0xFFF8),  // STCTL 0,3,0(12)
                ([0xB7, 0x55, 0xC0, 0x00], 0x10000), // LCTL 5,5,0(12)
                ([0xB7, 0x03, 0xC0, 0x00], 0xFFF8),  // LCTL 0,3,0(12)
            ] {
                let (mut cpu, mem) = machine(program, base);
                let want = if program[3] & 3 != 0 {
                    P::Specification
                } else {
                    P::Addressing
                };
                assert_eq!(
                    one(&mut cpu, &mem),
                    Step::ProgramInterruption(want),
                    "{run} {program:02X?}"
                );
                assert!(
                    words(&mem, 0x2000, 0x240).iter().all(|&w| w == FILL),
                    "{run} {program:02X?}"
                );
                assert_eq!(words(&mem, 0xFFF0, 4), [FILL; 4], "{run} {program:02X?}");
                for r in 0..16u32 {
                    assert_eq!(cpu.cr[r as usize], cr(r), "{run} {program:02X?} CR{r}");
                }
            }

            // LCTL 0,0 and LCTL 0,1: a new format clears the TLB, the same
            // keeps it.
            for (program, format, cleared) in [
                ([0xB7, 0x00, 0xC0, 0x08], 0x0000_0000u32, true),
                ([0xB7, 0x00, 0xC0, 0x08], 0x0010_0000, false),
                ([0xB7, 0x01, 0xC0, 0x08], 0x0080_0000, true),
                ([0xB7, 0x01, 0xC0, 0x08], 0x0010_0000, false),
            ] {
                let (mut cpu, mem) = machine(program, 0x2000);
                // CR0 bits 8-12 B'00010' before; the other bits of the
                // loaded CR0 differ from those it had.
                assert_eq!(cpu.cr[0] & 0x00F8_0000, 0x0010_0000);
                mem.write(0x2008, &(format | 0x0007_0000).to_be_bytes())
                    .unwrap();
                let generation = cpu.tlb.generation();
                assert_eq!(one(&mut cpu, &mem), Step::Executed, "{run} {program:02X?}");
                assert_eq!(cpu.cr[0], format | 0x0007_0000, "{run} {program:02X?}");
                assert_eq!(
                    cpu.tlb.generation() != generation,
                    cleared,
                    "{run} {program:02X?} {format:08X}"
                );
            }
        }
    }
}
