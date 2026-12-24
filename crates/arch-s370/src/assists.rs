//! The assists for MVS of GA22-7079-1 (D56): ADD FRR, the six TRACE
//! instructions, the four lock instructions, FIX PAGE and SVC ASSIST
//! complete (SVC ASSIST D186, D188; FIX PAGE D186, D187); the page-fault
//! assist not performed (`crate::dat`). The catalogues say so:
//! `implementation` and `limits` of the instruction catalogue, `limits`
//! of the facility catalogue.
//!
//! The assists work on MVS's control blocks. Where GA22-7079-1 leaves a
//! format to MVS's data areas, the format is MVS/SP's (IHAFRRS, IHAPSA,
//! IHASRB and IKJRB of an MVS/SP system); what neither the manual nor
//! MVS/SP settles follows the oracle, as a model choice said so below.
//!
//! With them comes the virtual-machine extended-facility assist, a part
//! of the System/370 extended facility (GA22-7072-0, pp. 5, 12; D119):
//! with CR6 bit 1 zero and bit 29 one, the twelve instructions are
//! executed in the problem state as in the supervisor state
//! ([`Cpu::extended_facility_assisted`]).

use std::sync::LazyLock;

use ferrite_mem::MainStorage;

use crate::assist_check::{Effects, PSAMPL, Plan, Reads};
use crate::cpu::{ADDR_MASK, Cpu, Exec, ProgramException as P, exc};
use crate::stats::Counter;

/// CR6 bit 1: the virtual machine is in its problem state, for this
/// assist as for the VM assist (GA22-7072-0, p. 12; `crate::vma`).
const CR6_VIRTUAL_PROBLEM: u32 = 0x4000_0000;
/// CR6 bit 29: the virtual-machine extended-facility assist is active
/// while bit 1 is zero (GA22-7072-0, p. 12).
const CR6_EXTENDED_FACILITY_ASSIST: u32 = 0x0000_0004;

/// The index of `mvs-assists`, the twelve MVS-dependent instructions
/// E502-E50D, in the facility catalogue.
static MVS_ASSISTS: LazyLock<Option<u8>> = LazyLock::new(|| {
    crate::S370_FACILITIES
        .iter()
        .find(|f| f.id == "mvs-assists")
        .map(|f| f.index)
});

/// Logical location X'380': the address of the header of the current FRR
/// stack (GA22-7079-1, p. 9; MVS/SP's PSACSTK).
const STACK: u32 = 0x380;
/// Logical location X'BA8': the offset of the table of stack-entry
/// extensions from the start of the stack, and the encoded length of an
/// extension (p. 9; MVS/SP's PSAXSTK, X'00000078').
const EXTENSIONS: u32 = 0xBA8;
/// The length of an FRR stack entry: the first word of the header is the
/// address 32 less than the first entry (p. 9); MVS/SP's FRRSESZE.
const ENTRY: u32 = 32;
/// Model choice: where ADD FRR goes when the stack is full, logical
/// location X'3F4', MVS/SP's PSALSFCC (`L 1,X'3F0'`, then the SVC 13 at
/// X'3F8': ABEND 07D). GA22-7079-1 defines no full stack; MVS/SP's SETFRR
/// tests for none before ADD FRR, and its software path branches there.
const FULL_STACK: u32 = 0x3F4;
/// FRRSXFLG: bit 31 of the entry's first word, "flags initialized by
/// SETFRR" (MVS/SP's IHAFRRS).
const INITIALIZED: u32 = 1;
/// FRRSSBIT in byte 7 of the entry: the S bit, PSW bit 16, was one
/// (p. 9; MVS/SP's IHAFRRS).
const S_BIT: u8 = 0x40;

/// Location X'54': the address of the trace-table header (GA22-7079-1,
/// p. 6; MVS's FLCTRACE), which is DAS tracing's trace-table designation
/// too (GA22-7000-10, p. 4-12).
const TRACE_TABLE: u32 = 0x54;
/// The length of a trace entry, and its boundary (p. 6).
const TRACE_ENTRY: u32 = 32;
/// PSATOLD, the address of the current TCB, in byte 24 of most trace
/// entries (p. 7): X'21C' in MVS/SP's PSA, as in the form of SVC ASSIST
/// that MVS uses (p. 8).
const PSATOLD: u32 = 0x21C;
/// PSACSID, the channel-set identifier, whose bits 12-15 go into an I/O
/// entry with channel-set switching (p. 7): X'414' in MVS/SP's PSA.
const PSACSID: u32 = 0x414;
/// SRBPASID and SRBPTCB, the SRB's purge ASID and TCB (p. 7): X'0E' and
/// X'10' in MVS/SP's IHASRB.
const SRBPASID: u32 = 0x0E;
const SRBPTCB: u32 = 0x10;
/// RBINLNTH and RBINTCOD, the ILC and the interruption code of an RB, in
/// the prefix just before the RB (p. 7): RB-3 and RB-2 in MVS/SP's IKJRB.
/// TRACE SVC RETURN finds them as the bytes 19 and 17 before its second
/// operand, the RB's old PSW at RB+X'10' (p. 7; MVS/SP's RBOPSW).
const RBINLNTH: u32 = 3;
const RBINTCOD_LOW: u32 = 1;
const SVC_RETURN_ILC: u32 = 19;
const SVC_RETURN_CODE: u32 = 17;

/// ASCBLOCK, the local lock in the ASCB, and the word after it, which
/// must be zero for RELEASE LOCAL LOCK (p. 5): +X'80' in MVS/SP's IHAASCB.
const ASCBLOCK: u32 = 0x80;
/// PSALCPUA, the logical CPU address, which a local lock held by this CPU
/// contains (p. 4): X'2F4' in MVS/SP's PSA.
const PSALCPUA: u32 = 0x2F4;
/// The bits of the highest-lock-held word, the second operand (pp. 4-5):
/// the local lock and a CMS lock held, X'01' (PSALCLLI) and X'02'
/// (PSACMSLI) in the last byte of MVS/SP's PSAHLHI.
const LOCAL_HELD: u32 = 0x01;
const CMS_HELD: u32 = 0x02;
/// MPLPFAL, the address of MVS's routine that moves a page to a preferred
/// frame, at X'34' in the MAPL (GA22-7079-1, p. 2).
const MPLPFAL: u32 = 0x34;
/// The routines for OBTAIN and RELEASE LOCAL LOCK and OBTAIN and RELEASE
/// CMS LOCK, in the four words before the lock-interface table, whose
/// address is in the word after the second operand (p. 2): MVS/SP's
/// LITOLOC, LITRLOC, LITOCMS and LITRCMS.
const LIT_ROUTINE: [u32; 4] = [16, 12, 8, 4];

impl Cpu {
    /// Whether the virtual-machine extended-facility assist executes an
    /// instruction of the facility `facility` in the problem state
    /// (GA22-7072-0, p. 12; D119): one of the twelve MVS-dependent
    /// instructions, `mvs-assists`, with CR6 bit 1 zero and bit 29 one.
    /// It is then executed exactly as in the supervisor state; none of the
    /// twelve looks at the problem-state bit otherwise, and the PSW keeps
    /// it. TEST PROTECTION, INVALIDATE PAGE TABLE ENTRY and ADD FRR are
    /// not assisted. The assist is separate from the VM assist: it needs
    /// neither CR6 bit 0 nor `vm-assist` (p. 12; GA22-7074-0, p. 1), as
    /// on the oracle.
    pub(crate) fn extended_facility_assisted(&self, facility: u8) -> bool {
        Some(facility) == *MVS_ASSISTS
            && self.cr[6] & (CR6_VIRTUAL_PROBLEM | CR6_EXTENDED_FACILITY_ASSIST)
                == CR6_EXTENDED_FACILITY_ASSIST
    }

    /// ADD FRR (GA22-7079-1, p. 9): a new entry on top of the current FRR
    /// stack. The header is at the logical address in location X'380':
    /// at +0 the address 32 less than the first entry, at +4 the last
    /// entry, at +12 the current entry (+8 holds the entry length in MVS/SP;
    /// it is not used). The new entry, 32 bytes above the current one,
    /// gets the FRR address of R2 with bit 31 one, R1 bits 8-31 in its
    /// bytes 5-7 with X'40' added for PSW bit 16, and a cleared work area
    /// of six words at +8; byte 4 (RTM's) is not stored. When R1 bits
    /// 24-31 are not zero, CR3 and CR4 go to the entry's extension at the
    /// stack's start plus the word at location X'BA8' plus a quarter of
    /// the entry's distance from the first word of the header. The header
    /// then points to the new entry, and R1 holds the address of its work
    /// area. All operands are logical addresses (p. 1), accessed as
    /// operands of the program with its key; the condition code is
    /// unchanged; ADD FRR is privileged (p. 3), which the instruction
    /// table checks.
    ///
    /// Model choices: on a full stack (the new entry above the last) the
    /// instruction address becomes X'3F4' and nothing else changes, with
    /// no PER branching event (p. 3: an assist that branches causes none);
    /// the save of CR3 and CR4 depends on R1 bits 24-31, as on the oracle;
    /// no specification exception is recognised (p. 9 lists one without
    /// its conditions; the oracle recognises none); every access is
    /// checked before anything is stored, so an access exception
    /// suppresses the instruction, as on the oracle.
    pub(crate) fn add_frr(&mut self, mem: &MainStorage, r1: usize, r2: usize) -> Exec {
        let word = |cpu: &Self, addr: u32| -> Exec<u32> {
            let mut b = [0u8; 4];
            cpu.fetch(mem, addr & ADDR_MASK, &mut b)?;
            Ok(u32::from_be_bytes(b))
        };
        let stack = word(self, STACK)? & ADDR_MASK;
        let empty = word(self, stack)?;
        let last = word(self, stack + 4)?;
        let current = word(self, stack + 12)?;
        let new = current.wrapping_add(ENTRY);
        if new > last {
            self.psw.address = FULL_STACK;
            return Ok(());
        }
        let flags = self.gpr[r1];
        let entry = new & ADDR_MASK;
        let extension = if flags & 0xFF != 0 {
            let offset = word(self, EXTENSIONS)?;
            let index = new.wrapping_sub(empty) >> 2;
            Some(stack.wrapping_add(offset).wrapping_add(index) & ADDR_MASK)
        } else {
            None
        };
        // Bytes 5-31 of the entry: R1 bits 8-31, the S bit, the work area.
        let mut rest = [0u8; 27];
        rest[..3].copy_from_slice(&flags.to_be_bytes()[1..]);
        if self.psw.ec && self.psw.space_control {
            rest[2] |= S_BIT;
        }
        // Every store is checked before the first.
        self.extent(mem, entry, 4, true)?;
        self.extent(mem, (entry + 5) & ADDR_MASK, 27, true)?;
        if let Some(x) = extension {
            self.extent(mem, x, 8, true)?;
        }
        self.extent(mem, (stack + 12) & ADDR_MASK, 4, true)?;
        // In the order of MVS/SP's SETFRR software: the entry, its
        // extension, then the header.
        let first = self.gpr[r2] | INITIALIZED;
        self.store(mem, entry, &first.to_be_bytes())?;
        self.store(mem, (entry + 5) & ADDR_MASK, &rest)?;
        if let Some(x) = extension {
            let mut cr = [0u8; 8];
            cr[..4].copy_from_slice(&self.cr[3].to_be_bytes());
            cr[4..].copy_from_slice(&self.cr[4].to_be_bytes());
            self.store(mem, x, &cr)?;
        }
        self.store(mem, (stack + 12) & ADDR_MASK, &new.to_be_bytes())?;
        self.gpr[r1] = new.wrapping_add(8);
        Ok(())
    }

    /// The TRACE instructions E508-E50D (GA22-7079-1, pp. 5-7, SSE): an
    /// entry of 32 bytes in MVS's system trace table. The word at location
    /// X'54' addresses the table's header, three words on a doubleword
    /// boundary: the current entry, the first and the end. The current
    /// entry is updated interlocked to the next one, 32 bytes on, with cc
    /// 0; when that is not below the end (a logical comparison), to the
    /// first, with cc 1. The entry at the updated address (figure, p. 7)
    /// holds bytes 0-1 and 4-7 of the PSW of the second operand; in byte 2
    /// the kind (2 SVC, 3 program, 4 SRB, 5 I/O, 7 task, 8 SVC return); in
    /// byte 3 the interruption code's low byte; general registers, the
    /// translation-exception address or the CSW in bytes 8-19; in byte 20
    /// an ILC with bits 18-23 of the PSW; bits 8-15 of the CPU address in
    /// byte 21; the first operand, a halfword, in bytes 22-23; PSATOLD (for
    /// an SRB its SRBPTCB) in bytes 24-27; bytes 3-6 of a STORE CLOCK
    /// value in bytes 28-31. All operands are logical addresses, accessed
    /// with the PSW key in the operand space (p. 1); the instructions are
    /// privileged (p. 3), which the instruction table checks.
    ///
    /// Model choices, as DAS tracing on the same header
    /// ([`crate::trace`]): the header's address is bits 8-28 of location
    /// X'54', whose bit 0, DAS tracing's switch, is not looked at; a
    /// specification exception when bits 29-31 are not zero or the updated
    /// entry is not on a 32-byte boundary; every access is checked before
    /// the update, so an access exception suppresses the instruction.
    pub(crate) fn trace_entry(&mut self, mem: &MainStorage, op: u8, a1: u32, a2: u32) -> Exec {
        // The kind of each of E508-E50D, in bits 0-3 of byte 2.
        const KIND: [u8; 6] = [0x20, 0x30, 0x40, 0x50, 0x70, 0x80];
        let op1 = self.fetch_be::<2>(mem, a1)? as u16;
        let mut psw = [0u8; 8];
        self.fetch(mem, a2, &mut psw)?;
        // Byte 20 from an ILC in bits 5-6 of a byte: the ILC in bits 0-1,
        // the PSW's bits 18-23 (cc and program mask) after it.
        let ilc = |byte: u8| ((byte >> 1) & 3) << 6 | (psw[2] & 0x3F);
        let (gr0, gr1, gr15) = (self.gpr[0], self.gpr[1], self.gpr[15]);
        let mut e = [0u8; 32];
        e[..2].copy_from_slice(&psw[..2]);
        e[2] = KIND[usize::from(op - 0x08)];
        e[4..8].copy_from_slice(&psw[4..]);
        e[8..12].copy_from_slice(&gr15.to_be_bytes());
        e[12..16].copy_from_slice(&gr0.to_be_bytes());
        e[16..20].copy_from_slice(&gr1.to_be_bytes());
        e[21] = self.cpu_address as u8;
        e[22..24].copy_from_slice(&op1.to_be_bytes());
        let mut tcb = PSATOLD;
        match op {
            // SVC: the SVC number and the ILC of the SVC interruption.
            0x08 => {
                e[3] = self.fetch_byte(mem, 0x8B)?;
                e[20] = ilc(self.fetch_byte(mem, 0x89)?);
            }
            // Program: the interruption code, the translation-exception
            // address instead of GR0, the ILC.
            0x09 => {
                e[3] = self.fetch_byte(mem, 0x8F)?;
                self.fetch(mem, 0x90, &mut e[12..16])?;
                e[20] = ilc(self.fetch_byte(mem, 0x8D)?);
            }
            // SRB, at GR0 bits 8-31 (it needs no alignment, p. 6): its
            // SRBPASID instead of GR15, its SRBPTCB for PSATOLD; bytes 3
            // and 20 stay zero.
            0x0A => {
                let srb = gr0 & ADDR_MASK;
                e[8..10].fill(0);
                self.fetch(mem, srb.wrapping_add(SRBPASID), &mut e[10..12])?;
                tcb = srb.wrapping_add(SRBPTCB);
            }
            // I/O: bits 12-23 of the I/O address at X'B9'-X'BB' (MVS's
            // FLCIOAA) in bits 4-15 of bytes 2-3, the CSW instead of the
            // registers, byte 2 of the PSW whole; with channel-set
            // switching, bits 12-15 of PSACSID and of the CPU address in
            // byte 21.
            0x0B => {
                let mut address = [0u8; 2];
                self.fetch(mem, 0xBA, &mut address)?;
                e[2] |= address[0] & 0x0F;
                e[3] = address[1];
                self.fetch(mem, 0x40, &mut e[8..16])?;
                e[16..20].fill(0);
                e[20] = psw[2];
                if self.installed("channel-set-switching") {
                    let set = self.fetch_byte(mem, PSACSID + 1)?;
                    e[21] = (set & 0x0F) << 4 | (self.cpu_address as u8 & 0x0F);
                }
            }
            // Task: the RB at GR3 bits 8-31, its RBINTCOD and RBINLNTH.
            0x0C => {
                let rb = self.gpr[3] & ADDR_MASK;
                e[3] = self.fetch_byte(mem, rb.wrapping_sub(RBINTCOD_LOW))?;
                e[20] = ilc(self.fetch_byte(mem, rb.wrapping_sub(RBINLNTH))?);
            }
            // SVC return: the bytes 17 and 19 before the second operand.
            _ => {
                e[3] = self.fetch_byte(mem, a2.wrapping_sub(SVC_RETURN_CODE))?;
                e[20] = ilc(self.fetch_byte(mem, a2.wrapping_sub(SVC_RETURN_ILC))?);
            }
        }
        self.fetch(mem, tcb, &mut e[24..28])?;
        self.sync_time(mem);
        let (clock, _) = self.store_clock_value();
        e[28..32].copy_from_slice(&clock.to_be_bytes()[3..7]);

        // The header, and the interlocked update of its current entry.
        let designation = self.fetch_be::<4>(mem, TRACE_TABLE)? as u32;
        if designation & 7 != 0 {
            return Err(exc(P::Specification));
        }
        let header = designation & 0x00FF_FFF8;
        let current_abs = self.extent(mem, header, 4, true)?.first();
        let (entry, cc) = loop {
            let mut h = [0u8; 12];
            self.fetch(mem, header, &mut h)?;
            let word = |i: usize| u32::from_be_bytes([h[i], h[i + 1], h[i + 2], h[i + 3]]);
            let (current, first, end) = (word(0), word(4), word(8));
            let next = current.wrapping_add(TRACE_ENTRY);
            let (new, cc) = if next < end { (next, 0) } else { (first, 1) };
            if new % TRACE_ENTRY != 0 {
                return Err(exc(P::Specification));
            }
            self.extent(mem, new, TRACE_ENTRY, true)?;
            self.serialize();
            let updated =
                mem.compare_and_swap::<4>(current_abs, u64::from(current), u64::from(new))?;
            self.serialize();
            // Another CPU took the entry: the next one, again.
            if updated.is_ok() {
                break (new, cc);
            }
        };
        let _ = mem.mark(current_abs, true);
        self.per_stored.set(true);
        self.store(mem, entry, &e)?;
        self.psw.cc = cc;
        Ok(())
    }

    /// OBTAIN LOCAL LOCK, RELEASE LOCAL LOCK, OBTAIN CMS LOCK and RELEASE
    /// CMS LOCK (E504-E507; GA22-7079-1, pp. 2, 4-5, SSE). The first
    /// operand is the word with the ASCB's address (MVS: PSAAOLD), the
    /// second the highest-lock-held word (MVS: PSAHLHI), with the local lock
    /// held in X'01' and a CMS lock held in X'02'. They complete when:
    ///
    /// - OBTAIN LOCAL LOCK: the ASCB's local lock is zero; it is replaced
    ///   interlocked by PSALCPUA, and the local bit is set.
    /// - RELEASE LOCAL LOCK: the second operand shows the local lock and no
    ///   CMS lock held, the local lock holds PSALCPUA and the word after it
    ///   is zero; the doubleword is set to zero interlocked, and the local
    ///   bit to zero.
    /// - OBTAIN CMS LOCK: the second operand shows the local lock and no
    ///   CMS lock held, and the CMS lock at GR11 bits 8-31 is zero; it is
    ///   replaced interlocked by the first operand, and the CMS bit is set.
    /// - RELEASE CMS LOCK: the second operand shows a CMS lock held, the
    ///   CMS lock holds the first operand and the word after it is zero;
    ///   the doubleword is set to zero interlocked, and the CMS bit to zero.
    ///
    /// Then GR13 is zero. Otherwise MVS's routine does it: GR12 gets the
    /// address of the next instruction, GR13 the routine's word from the
    /// lock-interface table, and the instruction address its bits 8-31,
    /// with no PER branching event (p. 3). The condition code is unchanged;
    /// the instructions are privileged (p. 3), which the instruction table
    /// checks.
    ///
    /// Model choices, as on the oracle: the ASCB's address is the whole
    /// first-operand word, so one with a bit of 0-7 on designates no
    /// location (addressing exception); the release needs the lock to hold
    /// PSALCPUA or the first operand, the values the interlocked update
    /// compares; RELEASE CMS LOCK does not look at the local bit; no operand
    /// needs alignment ([`Self::interlocked`]); OBTAIN LOCAL LOCK's update
    /// counts as a store into the lock also when the lock is held (change
    /// bit, PER storage alteration), as COMPARE AND SWAP's does, the other
    /// three store into the lock only when they complete; every access of
    /// the completing path is checked before the lock is updated, and the
    /// lock-interface table is accessed only to branch.
    pub(crate) fn lock(&mut self, mem: &MainStorage, op: u8, a1: u32, a2: u32) -> Exec {
        let op1 = self.fetch_be::<4>(mem, a1)? as u32;
        let held = self.fetch_be::<4>(mem, a2)? as u32;
        self.extent(mem, a2, 4, true)?;
        let local_only = held & (LOCAL_HELD | CMS_HELD) == LOCAL_HELD;
        let cms = self.gpr[11] & ADDR_MASK;
        let done = match op {
            0x04 => {
                let lock = Self::ascb_lock(op1)?;
                let cpu = self.fetch_be::<4>(mem, PSALCPUA)?;
                self.interlocked::<4>(mem, lock, 0, cpu, true)?
                    .then_some(held | LOCAL_HELD)
            }
            0x05 if local_only => {
                let lock = Self::ascb_lock(op1)?;
                let cpu = self.fetch_be::<4>(mem, PSALCPUA)?;
                self.interlocked::<8>(mem, lock, cpu << 32, 0, false)?
                    .then_some(held & !LOCAL_HELD)
            }
            0x06 if local_only => self
                .interlocked::<4>(mem, cms, 0, u64::from(op1), false)?
                .then_some(held | CMS_HELD),
            0x07 if held & CMS_HELD != 0 => self
                .interlocked::<8>(mem, cms, u64::from(op1) << 32, 0, false)?
                .then_some(held & !CMS_HELD),
            _ => None,
        };
        match done {
            Some(new) => {
                self.store(mem, a2, &new.to_be_bytes())?;
                self.gpr[13] = 0;
            }
            None => {
                let table = self.fetch_be::<4>(mem, a2.wrapping_add(4))? as u32;
                let at = table.wrapping_sub(LIT_ROUTINE[usize::from(op - 0x04)]);
                let routine = self.fetch_be::<4>(mem, at)? as u32;
                self.gpr[12] = self.psw.address & ADDR_MASK;
                self.gpr[13] = routine;
                self.psw.address = routine & ADDR_MASK;
            }
        }
        Ok(())
    }

    /// FIX PAGE (E502; GA22-7079-1, pp. 2, 3, 6-8, SSE) in its complete
    /// form (D186, D187): [`Cpu::fix_page_complete`]. FIX PAGE is
    /// privileged (p. 3), which the instruction table checks.
    ///
    /// With the compare mode of D186 on (`crate::assist_check`), it takes
    /// the simplified path of p. 3 instead, as before the complete form
    /// became active (D186 Q3 (b)): MVS's routine at MPLPFAL does the work,
    /// and what the complete form would do is noted and later compared with
    /// what MVS's routine does. GR14 gets the address of the next
    /// instruction, GR15 the word MPLPFAL at X'34' in the MAPL, whose
    /// address is in bits 8-31 of the second operand (MVS: PSAMPL, location
    /// X'A4'), and the instruction address its bits 8-31, with no PER
    /// branching event (p. 3). The condition code is unchanged.
    ///
    /// Model choice: both words are fetched before a register changes, so
    /// an access exception suppresses the instruction (the oracle changes
    /// GR14 first, N9).
    pub(crate) fn fix_page(&mut self, mem: &MainStorage, a1: u32, a2: u32) -> Exec {
        if !crate::assist_check::enabled() {
            return self.fix_page_complete(mem, a1, a2);
        }
        let mapl = self.fetch_be::<4>(mem, a2)? as u32 & ADDR_MASK;
        let routine = self.fetch_be::<4>(mem, mapl.wrapping_add(MPLPFAL))? as u32;
        self.check_fix_page(mem, a1, a2);
        self.gpr[14] = self.psw.address & ADDR_MASK;
        self.gpr[15] = routine;
        self.psw.address = routine & ADDR_MASK;
        Ok(())
    }

    /// FIX PAGE's complete form (GA22-7079-1, pp. 6-8, D186, D187). The
    /// plan decides, the one the compare mode checks against MVS/SP's own
    /// routine ([`Cpu::fix_page_plan`]), here reading its fields as
    /// operands: their access exceptions end the instruction before
    /// anything has changed. The MAPL's address is in bits 8-31 of the
    /// second operand (p. 2). Where the plan gives up (p. 6 branches to
    /// MPLPFAL, or a count is at X'FFFF'), the instruction does what the
    /// simplified path does: GR14 the next instruction's address, GR15 the
    /// word MPLPFAL, and a branch to its bits 8-31, both words fetched
    /// before a register changes. Where it assists, it acts as SVC
    /// ASSIST's complete form does ([`Cpu::svc_assist_act`]), with plain
    /// fetches and stores, not an interlocked update (D187 Q2): every
    /// location stored into checked first, then the counts stored, the
    /// registers loaded, and the branch to the first operand, MPLPFCM or
    /// the next instruction, without a PER branching event (p. 3). The
    /// condition code is unchanged.
    ///
    /// With the feature `stats`, what it did is counted: assisted, an
    /// access exception, or the reason its plan gave up
    /// ([`crate::stats::Counter::FixAssisted`] and those after it).
    pub(crate) fn fix_page_complete(&mut self, mem: &MainStorage, a1: u32, a2: u32) -> Exec {
        let done = self.fix_page_outcome(mem, a1, a2);
        crate::stats::count(*done.as_ref().unwrap_or(&Counter::FixException), 1);
        done.map(drop)
    }

    /// FIX PAGE's complete form, and what it did as the counter of
    /// `stats` ([`Cpu::fix_page_complete`]). Its effects have no
    /// interlocked update, so that acting cannot fail.
    fn fix_page_outcome(&mut self, mem: &MainStorage, a1: u32, a2: u32) -> Exec<Counter> {
        let mapl = self.fetch_be::<4>(mem, a2)? as u32 & ADDR_MASK;
        let next = self.psw.address & ADDR_MASK;
        Ok(match self.fix_page_plan(mem, mapl, a1)? {
            Plan::Assists(e) => {
                self.svc_assist_act(mem, &e)?;
                Counter::FixAssisted
            }
            Plan::GivesUp(why) => {
                let routine = self.fetch_be::<4>(mem, mapl.wrapping_add(MPLPFAL))? as u32;
                self.gpr[14] = next;
                self.gpr[15] = routine;
                self.psw.address = routine & ADDR_MASK;
                why.fix_counter()
            }
        })
    }

    /// SVC ASSIST (E503; GA22-7079-1, pp. 2, 3, 8-9, SSE) in its complete
    /// form (D186, D188): [`Cpu::svc_assist_complete`]. SVC ASSIST is
    /// privileged (p. 3), which the instruction table checks.
    ///
    /// With the compare mode of D186 on (`crate::assist_check`), it takes
    /// the simplified path of p. 3 instead, as before the complete form
    /// became active (D186 Q3 (b)): it completes and does nothing else, so
    /// that MVS's own SVC path after the instruction does the work, and
    /// what the complete form would do is noted and later compared with
    /// what MVS's path does.
    pub(crate) fn svc_assist(&mut self, mem: &MainStorage, a1: u32, a2: u32) -> Exec {
        if crate::assist_check::enabled() {
            self.check_svc_assist(mem, a1, a2);
            return Ok(());
        }
        self.svc_assist_complete(mem, a1, a2)
    }

    /// SVC ASSIST's complete form (GA22-7079-1, pp. 8-9; D186, D188). The
    /// plan decides, the one the compare mode checks against MVS/SP's own
    /// path ([`Cpu::svc_plan`]), here reading its fields as operands: their
    /// access exceptions end the instruction. Where a condition of p. 8 is
    /// not met, or a fact is not settled (D186 Q2), the instruction
    /// completes with nothing else done, and MVS's own SVC path after the
    /// instruction does the work; where every condition is met, the assist
    /// acts ([`Cpu::svc_assist_act`]). The MAPL's address is in bits 8-31
    /// of the word at location X'A4' (p. 2).
    ///
    /// With the feature `stats`, what it did is counted: assisted, the
    /// interlocked update failed, an access exception, or the reason its
    /// plan gave up ([`crate::stats::Counter::SvcAssisted`] and those
    /// after it).
    pub(crate) fn svc_assist_complete(&mut self, mem: &MainStorage, a1: u32, a2: u32) -> Exec {
        let done = self.svc_assist_outcome(mem, a1, a2);
        crate::stats::count(*done.as_ref().unwrap_or(&Counter::SvcException), 1);
        done.map(drop)
    }

    /// SVC ASSIST's complete form, and what it did as the counter of
    /// `stats` ([`Cpu::svc_assist_complete`]).
    fn svc_assist_outcome(&mut self, mem: &MainStorage, a1: u32, a2: u32) -> Exec<Counter> {
        let mapl = self.fetch_be::<4>(mem, PSAMPL)? as u32 & ADDR_MASK;
        Ok(
            match self.svc_plan(mem, Reads::Operands, a1, a2, Some(mapl))? {
                Plan::Assists(e) => {
                    if self.svc_assist_act(mem, &e)? {
                        Counter::SvcAssisted
                    } else {
                        Counter::SvcChanged
                    }
                }
                Plan::GivesUp(why) => why.svc_counter(),
            },
        )
    }

    /// What SVC ASSIST's complete form does once its plan assists (pp.
    /// 8-9), in this order:
    ///
    /// - Every location it stores into is checked first, so that an access
    ///   exception ends the instruction before anything has changed (a
    ///   model choice: suppression).
    /// - The interlocked update ([`crate::assist_check::Interlock`]): the
    ///   local lock obtained (type 1) or an SVRB dequeued (types 2-4). If
    ///   the lock or the pool changed since the plan read it, by another
    ///   CPU, the attempt failed (p. 8): nothing else is done, and the
    ///   result is `false`.
    /// - The stores: the status of the SVC interruption in the current RB,
    ///   the general registers as they were at TCB+X'30', and for type 1
    ///   the marks of the local lock held, for types 2-4 the SVRB.
    /// - The general registers loaded (p. 9), and the instruction address
    ///   from GR9 bits 8-31, without a PER branching event (p. 3).
    ///
    /// The condition code is unchanged. FIX PAGE's complete form acts the
    /// same way, with no interlocked update ([`Cpu::fix_page_complete`]).
    pub(crate) fn svc_assist_act(&mut self, mem: &MainStorage, e: &Effects) -> Exec<bool> {
        for (at, bytes) in e.writes() {
            self.extent(mem, at, bytes.len() as u32, true)?;
        }
        let interlock = e.interlock();
        if let Some(i) = interlock {
            let done = if i.double {
                self.interlocked::<8>(mem, i.at, i.expected, i.new, false)?
            } else {
                self.interlocked::<4>(mem, i.at, i.expected, i.new, false)?
            };
            if !done {
                return Ok(false);
            }
        }
        for (at, bytes) in e.writes() {
            if interlock.is_none_or(|i| i.at != at) {
                self.store(mem, at, bytes)?;
            }
        }
        for (r, v) in e.loads().into_iter().enumerate() {
            if let Some(v) = v {
                self.gpr[r] = v;
            }
        }
        if let Some(ia) = e.address() {
            self.psw.address = ia & ADDR_MASK;
        }
        Ok(true)
    }

    /// The logical address of the local lock in the ASCB whose address is
    /// the word `ascb`. Model choice, as on the oracle: the whole word is
    /// the address, so a word with a bit of 0-7 on is beyond any storage.
    fn ascb_lock(ascb: u32) -> Exec<u32> {
        if ascb > ADDR_MASK {
            return Err(exc(P::Addressing));
        }
        Ok(ascb.wrapping_add(ASCBLOCK) & ADDR_MASK)
    }

    /// An interlocked update of the word or doubleword (`N` = 4 or 8) at
    /// the logical address `addr`: if it is `expected`, it becomes `new`;
    /// whether it did. The access is checked as a store first. On its
    /// boundary it is one interlocked update (GA22-7000-10, p. 5-29), with
    /// the CPU serialized before and after it (GA22-7079-1, p. 4, for the
    /// obtains; for the releases more than the manual asks, which no
    /// program can tell). The location counts as stored into when it is
    /// replaced, and also when it is not if `stored_anyway`. Model choice,
    /// as on the oracle, which checks no alignment: off its boundary it is
    /// made byte by byte, not interlocked (MVS's locks are on theirs).
    fn interlocked<const N: usize>(
        &self,
        mem: &MainStorage,
        addr: u32,
        expected: u64,
        new: u64,
        stored_anyway: bool,
    ) -> Exec<bool> {
        let abs = self.extent(mem, addr, N as u32, true)?;
        self.serialize();
        // On its boundary the operand is in one block, and contiguous.
        let whole = abs.single().is_some_and(|(a, _)| a % N as u64 == 0);
        let replaced = if whole {
            mem.compare_and_swap::<N>(abs.first(), expected, new)?
                .is_ok()
        } else {
            let found = abs
                .addresses()
                .fold(0u64, |v, a| v << 8 | u64::from(Self::rd(mem, a)));
            if found == expected {
                for (i, a) in abs.addresses().enumerate() {
                    self.wr(mem, a, (new >> (8 * (N - 1 - i))) as u8);
                }
            }
            found == expected
        };
        if replaced || stored_anyway {
            let _ = mem.mark(abs.first(), true);
            let _ = mem.mark(abs.address(N - 1).unwrap_or(abs.first()), true);
            self.per_stored.set(true);
        }
        self.serialize();
        Ok(replaced)
    }

    /// Whether the facility `id` of the facility catalogue is installed.
    pub(crate) fn installed(&self, id: &str) -> bool {
        crate::S370_FACILITIES
            .iter()
            .find(|f| f.id == id)
            .is_some_and(|f| self.facilities.contains(f.index))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A word off its boundary and over a 2K block boundary, at X'7FE':
    /// updated byte by byte, and where it counts as stored into although
    /// it is not replaced, the change bits of both blocks are set.
    #[test]
    fn an_interlocked_update_over_two_blocks_marks_both() {
        let mem = MainStorage::new(64 * 1024);
        let cpu = Cpu::new();
        mem.write(0x7FE, &[0, 0, 0, 1]).unwrap();
        assert_eq!(cpu.interlocked::<4>(&mem, 0x7FE, 2, 3, true), Ok(false));
        assert!(mem.key(0x000).unwrap().changed());
        assert!(mem.key(0x800).unwrap().changed());
        let mem = MainStorage::new(64 * 1024);
        mem.write(0x7FE, &[0, 0, 0, 1]).unwrap();
        assert_eq!(
            cpu.interlocked::<4>(&mem, 0x7FE, 1, 0x0A0B_0C0D, false),
            Ok(true)
        );
        let mut word = [0u8; 4];
        mem.read(0x7FE, &mut word).unwrap();
        assert_eq!(word, [0x0A, 0x0B, 0x0C, 0x0D]);
        assert!(mem.key(0x000).unwrap().changed());
        assert!(mem.key(0x800).unwrap().changed());
    }
}
