//! The expanded virtual-machine assist (EVMA) of ECPS:VM/370: its three
//! complete instructions PTLB, STPT and TCH and, in part, LPSW, SSM,
//! STNSM and STOSM, SCKC and SPT and SIO and SIOF (SY20-0886-1, pp.
//! 1-419, 1-420; D57).
//!
//! No architectural specification exists. Each is the functional
//! equivalent of CP's own simulation of the instruction in VM/370 Release
//! 6 with VM/370 CE V1R1.2's updates: what the virtual machine and CP's
//! blocks hold when CP's own path dispatches the machine again at its next
//! instruction, CP's own fields excepted (the prologue's saves, VMEXWAIT,
//! its trace entry and counters).
//!
//! EVMA acts where the VM assist would pass a privileged-operation
//! exception on: with `expanded-vm-assist` installed, CR6 bits 0 and 6 on
//! and bit 1 off (the machine in its supervisor state), the instruction's
//! bit in MICEVMA (MICBLOK+X'14') on, the real PER mask off (the VM
//! assist's caller) and VMPERCM off. CP's own path also for PTLB and STPT
//! on a System/370 machine without the EC option (CR6 bit 3: CP's
//! operation exception), for TCH while CP traces the machine's I/O
//! (VMTRSIO: CP traces the TCH), for STPT for a machine running a shared
//! system (CR6 bit 2: CP's store check refuses a shared page the key
//! permits) and for all three while CP's monitor collects class 5 (CPCREG8
//! bit 21: CP's simulation records a monitor event). Each is worked out as
//! a plan before anything changes; where a case is CP's, nothing has
//! changed. None makes a trace entry or counts in the VMALIST.

use super::*;

/// The index of `expanded-vm-assist` in the facility catalogue.
static EXPANDED_VM_ASSIST: LazyLock<Option<u8>> = LazyLock::new(|| {
    crate::S370_FACILITIES
        .iter()
        .find(|f| f.id == "expanded-vm-assist")
        .map(|f| f.index)
});

/// CR6: bit 0 the VM assist, bit 1 the virtual problem state, bit 2 a
/// machine running a shared system (VMMNOSK, no ISK/SSK assist), bit 3 a
/// System/370 machine without the EC option (VMM360).
const CR6_VM_ASSIST: u32 = 0x8000_0000;
const CR6_VIRTUAL_PROBLEM: u32 = 0x4000_0000;
const CR6_SHARED: u32 = 0x2000_0000;
const CR6_S360: u32 = 0x1000_0000;
/// CR6 bits 8-28: the real address of MICBLOK.
const CR6_MICBLOK: u32 = 0x00FF_FFF8;

/// MICBLOK: MICCREG, the ECBLOK of a machine with the EC option;
/// MICVPSW, bytes 1-3 the real address of VMPSW; MICEVMA, byte 0 of
/// MICACF, a bit per instruction (SY20-0886-1, p. 1-420).
const MICCREG: u32 = 0x04;
const MICVPSW: u32 = 0x08;
const MICEVMA: u32 = 0x14;
const EVMA_LPSW: u8 = 0x80;
const EVMA_PTLB: u8 = 0x40;
const EVMA_TIMERS: u8 = 0x20;
const EVMA_SIO: u8 = 0x10;
const EVMA_SSM: u8 = 0x08;
const EVMA_STPT: u8 = 0x04;
const EVMA_TCH: u8 = 0x02;

/// CP's PSA: CPCREG8, the CR8 CP loads at a program interruption, whose
/// bit 21 enables monitor class 5 (MNCLINST); AVMALIST, the address of
/// the VMALIST, whose word 6 is DMKVATAT, DMKVAT's architecture table.
const CPCREG8: u32 = 0x3DC;
const CR8_MONITOR_CLASS_5: u32 = 0x0000_0400;
const AVMALIST: u32 = 0x3E8;
const VMALIST_VATAT: u32 = 24;

/// The VMBLOK: the machine's channel blocks (VMCHSTRT) and the 16
/// halfword offsets of its channels from them (VMCHTBL); VMDSTAT's VMTIO,
/// the machine is in a TIO busy loop; VMESTAT's VMSHADT, its shadow
/// tables exist, VMPERCM, PER storage alteration, VMBADCR0, its CR0 of a
/// format DMKVAT does not know, and VMNEWCR0, VMINVSEG, VMINVPAG;
/// VMTRCTL's VMTRSIO, CP traces its I/O; VMPEND's VMIOPND, an I/O
/// interruption pending; VMTLEVEL's VMCPUTMR, the real CPU timer runs the
/// machine's while it runs.
const VMCHSTRT: u32 = 0x18;
const VMCHTBL: u32 = 0x38;
const VMTIO: u8 = 0x10;
const VMSHADT: u8 = 0x80;
const VMPERCM: u8 = 0x40;
const VMBADCR0: u8 = 0x20;
const VMNEWCR0: u8 = 0x04;
const VMINVSEG: u8 = 0x02;
const VMINVPAG: u8 = 0x01;
const VMTRSIO: u8 = 0x02;
const VMIOPND: u8 = 0x02;
const VMCPUTMR: u8 = 0x20;

/// A VCHBLOK: VCHADD, the channel's address; VCHSTAT's VCHBUSY;
/// VCHTYPE's VCHSEL, a selector channel.
const VCHADD: u32 = 0x00;
const VCHSTAT: u32 = 0x06;
const VCHTYPE: u32 = 0x07;
const VCHBUSY: u8 = 0x80;
const VCHSEL: u8 = 0x80;

/// The ECBLOK: EXTCPTMR, the machine's CPU timer; EXTCPTRQ, the address
/// of the CPU timer's TRQBLOK, whose TRQBQUE is the queue-drop interval
/// the real CPU timer runs.
const EXTCPTMR: u32 = 0x60;
const EXTCPTRQ: u32 = 0x68;
const TRQBQUE: u32 = 0x20;

/// The partial instructions: CP's PSA (CPSTATUS's CPSUPER; PROPSW and
/// INTPRL, the program old PSW and the interruption's ILC and code; the
/// program new PSW; TRACFLG1's TRAC03, the trace of program
/// interruptions), the
/// VMBLOK (VMRSTAT's VMEXWAIT; VMPRGIL, VMINST; VMPEND's VMPGPND, a
/// pseudo page fault pending; VMDSTAT's VMINQ; VMTRCTL's VMTRPRV and
/// VMTRBRIN, privileged-instruction and branch tracing) and the VMALIST
/// (+8 DMKDSPCH, +28 DMKDSPB, +12 DMKTMRCC and +20 DMKTMRSP with +16
/// DMKTMR, their base; +36, +40, +44 and +52 EVMA's counts of LPSW, of
/// SSM, STNSM and STOSM, of SCKC and of SPT).
const CPSUPER: u8 = 0x08;
const PROPSW: u32 = 0x28;
const INTPRL: u32 = 0x8C;
const PRNPSW: u32 = 0x68;
const TRAC03: u8 = 0x20;
const VMEXWAIT: u8 = 0x08;
const VMPRGIL: u32 = 0x156;
const VMINST: u32 = 0x98;
const VMPGPND: u8 = 0x08;
const VMINQ: u8 = 0x04;
const VMTRPRV_BRIN: u8 = 0x05;
const VMALIST_DSPCH: u32 = 8;
const VMALIST_DSPB: u32 = 28;
const VMALIST_TMRCC: u32 = 12;
const VMALIST_TMR: u32 = 16;
const VMALIST_TMRSP: u32 = 20;
const VMALIST_LPSW: u32 = 36;
const VMALIST_SSM: u32 = 40;
const VMALIST_SCKC: u32 = 44;
const VMALIST_SPT: u32 = 52;
/// The VMBLOK's VMECEXT, the ECBLOK of a machine with the EC option (the
/// word of VMVCR0).
const VMECEXT: u32 = 0x0C;
/// SIO and SIOF: the VMALIST's DMKVSIVS (+0) and DMKVSIEX (+4, DMKVSI's
/// base), EVMA's count (+32); VMCUSTRT, the machine's control-unit
/// blocks.
const VMALIST_VSIVS: u32 = 0;
const VMALIST_VSIEX: u32 = 4;
const VMALIST_SIO: u32 = 32;
const VMCUSTRT: u32 = 0x1C;
/// The machine's device blocks: VCUBLOK's VCUTYPE (VCUSHRD, VCUCTCA: a
/// shared subchannel, a channel-to-channel adapter), VCUSTAT's VCUBUSY,
/// VCUINTS's CUE; VDEVBLOK's VDEVINTS, VDEVSTAT's VDEVBUSY, VDEVFLG2's
/// VDEVRRF (virtual reserve/release); the subchannel's busy and channel
/// end pending at +6 of the block that holds it.
const VCUTYPE: u32 = 0x07;
const VCU_SHARED: u8 = 0xC0;
const VCUSTAT: u32 = 0x06;
const VCUBUSY: u8 = 0x20;
const VCUINTS: u32 = 0x04;
const VCUCUE: u8 = 0x20;
const VDEVINTS: u32 = 0x02;
const VDEVSTAT: u32 = 0x06;
const VDEVBUSY: u8 = 0x20;
const VDEVFLG2: u32 = 0x38;
const VDEVRRF: u8 = 0x80;
const SUBCHANNEL: u32 = 0x06;
const SUBCHANNEL_BUSY: u8 = 0x80;
const SUBCHANNEL_CE: u8 = 0x40;
/// A trace entry of CP's program interruption (TRCPGM), the first bit on
/// for an entry of ECPS (SY20-0886-1, p. 1-411).
const TRCPGM_ECPS: u8 = 0x83;

/// What EVMA does with an instruction: a plan for CP's blocks, the
/// registers and the condition code (and, for a partial instruction, the
/// PSW of its exit to CP); for STPT, the doubleword to store at the
/// operand; for STNSM and STOSM, the byte to store at the operand before
/// the plan, both by the real DAT with the real PSW's key. The effect is
/// not boxed: it is made and done at once, and a box would cost an
/// allocation for each instruction the assist does.
pub(crate) enum Evma {
    Done(Effect),
    Store([u8; 8]),
    StoreThen(u8, Effect),
}

/// Where the partial instructions exit to CP: DMKDSPCH, "no need to check
/// the new PSW", or DMKDSPB, "must check out the new PSW".
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Exit {
    Dspch,
    Dspb,
}

impl Cpu {
    /// Whether EVMA may act on the privileged instruction `insn`, by the
    /// facility and CR6 alone (no storage is read): installed, CR6 bits 0
    /// and 6 on and bit 1 off; PTLB, STPT, STNSM and STOSM on a machine
    /// with the EC option (CR6 bit 3 off); STPT, STNSM and STOSM not for a
    /// machine running a shared system (CR6 bit 2, CP's store check). The
    /// instruction's MICEVMA bit, or `None`.
    pub(crate) fn evma_on(&self, insn: &[u8; 6]) -> Option<u8> {
        let installed = EXPANDED_VM_ASSIST.is_some_and(|i| self.facilities.contains(i));
        let on = CR6_VM_ASSIST | CR6_CP_ASSIST;
        if !installed || self.cr[6] & (on | CR6_VIRTUAL_PROBLEM) != on {
            return None;
        }
        let (bit, ec_option, stores) = match (insn[0], insn[1]) {
            (0xB2, 0x0D) => (EVMA_PTLB, true, false),
            (0xB2, 0x09) => (EVMA_STPT, true, true),
            (0x9F, _) => (EVMA_TCH, false, false),
            (0x82, _) => (EVMA_LPSW, false, false),
            (0x80, _) => (EVMA_SSM, false, false),
            (0xAC | 0xAD, _) => (EVMA_SSM, true, true),
            (0xB2, 0x06 | 0x08) => (EVMA_TIMERS, true, false),
            (0x9C, 0x00 | 0x01) => (EVMA_SIO, false, false),
            _ => return None,
        };
        if ec_option && self.cr[6] & CR6_S360 != 0 || stores && self.cr[6] & CR6_SHARED != 0 {
            return None;
        }
        Some(bit)
    }

    /// EVMA for the privileged instruction `insn` with the operand address
    /// `addr`, which the VM assist passes on, and for LPSW and SSM the
    /// operand the caller fetched, for SCKC and SPT the real address of
    /// theirs in bytes 0-3, which the caller translated and checked: what
    /// it does, or `None` for CP's own path (the privileged-operation
    /// exception).
    pub(crate) fn evma(
        &self,
        mem: &MainStorage,
        insn: &[u8; 6],
        addr: u32,
        operand: Option<[u8; 8]>,
    ) -> Option<Evma> {
        let bit = self.evma_on(insn)?;
        let mut p = Plan::new(self, mem);
        let micblok = self.cr[6] & CR6_MICBLOK;
        if p.byte(micblok + MICEVMA)? & bit == 0 || p.word(CPCREG8)? & CR8_MONITOR_CLASS_5 != 0 {
            return None;
        }
        let user = (p.word(micblok + MICVPSW)? & ADDR_MASK).wrapping_sub(VMPSW) & ADDR_MASK;
        if p.byte(user + VMESTAT)? & VMPERCM != 0 {
            return None;
        }
        match insn[0] {
            0xB2 if bit == EVMA_TIMERS => {
                let o = operand?;
                let real = u32::from_be_bytes([o[0], o[1], o[2], o[3]]);
                self.evma_prologue(&mut p, user, insn)?;
                let (to, count) = if insn[1] == 0x06 {
                    (VMALIST_TMRCC, VMALIST_SCKC)
                } else {
                    (VMALIST_TMRSP, VMALIST_SPT)
                };
                // DMKTMR's registers: R2 the operand's real address, R8
                // VMECEXT; VMEXWAIT stays on (CP's TMREXIT turns it off).
                p.gpr[2] = real;
                p.gpr[8] = p.word(user + VMECEXT)?;
                self.evma_exit(&mut p, user, to, VMALIST_TMR, count, false)?;
                Some(Evma::Done(p.finish()))
            }
            0xB2 if bit == EVMA_PTLB => {
                Self::evma_ptlb(&mut p, user, micblok)?;
                Some(Evma::Done(p.finish()))
            }
            0xB2 => self.evma_stpt(&p, user, micblok, addr).map(Evma::Store),
            0x9F => {
                Self::evma_tch(&mut p, user, addr)?;
                Some(Evma::Done(p.finish()))
            }
            0x9C => {
                self.evma_sio(&mut p, user, insn)?;
                Some(Evma::Done(p.finish()))
            }
            0x82 => {
                let exit = self.evma_lpsw(&mut p, user, insn, operand?)?;
                self.evma_dsp(&mut p, user, exit, VMALIST_LPSW)?;
                Some(Evma::Done(p.finish()))
            }
            0x80 => {
                let exit = self.evma_ssm(&mut p, user, micblok, insn, operand?[0])?;
                self.evma_dsp(&mut p, user, exit, VMALIST_SSM)?;
                Some(Evma::Done(p.finish()))
            }
            _ => {
                let (old, exit) = self.evma_system_mask(&mut p, user, insn)?;
                self.evma_dsp(&mut p, user, exit, VMALIST_SSM)?;
                Some(Evma::StoreThen(old, p.finish()))
            }
        }
    }

    /// The privileged-operation interruption's PROPSW and INTPRL/INTPR,
    /// then CP's program-interruption prologue (DMKPRGIN, %-flagged) and
    /// DMKPRVLG for the privileged instruction `insn`, as CP's own path
    /// leaves them for the instruction's own work: the program old PSW at
    /// X'28' (DMKDSPA, which CP's I/O simulation ends in, reloads it) and
    /// X'00040002' at X'8C'; CPSTATUS with CPSUPER; QUANTUMR the real
    /// interval timer (TIMER); VMTMOUTQ the real CPU timer, which is loaded
    /// from VMTTIME; VMGPRS and VMFPRS the machine's registers; CR0 and CR8
    /// CPCREG0 and CPCREG8, CR1 VMSEG; VMEXWAIT on; with TRAC03, the trace
    /// entry (X'83', VMPSW's bytes 0-2 as they were, the interruption's ILC
    /// and code, the program old PSW); VMPRGIL the ILC halfword; VMPSW's
    /// address and cc and program mask those of the program old PSW (the EC
    /// mode: bytes 2-7; the BC mode: byte 4 the ILC, cc and program mask,
    /// 5-7 the address); VMINST the instruction.
    fn evma_prologue(&self, p: &mut Plan<'_>, user: u32, insn: &[u8; 6]) -> Option<()> {
        let status = p.byte(CPSTATUS)?;
        p.set_byte(CPSTATUS, status | CPSUPER)?;
        let timer = p.word(TIMER)?;
        p.set_word(QUANTUMR, timer)?;
        p.set_doubleword(user + VMTMOUTQ, self.cpu_timer_value())?;
        p.cpu_timer = Some(p.doubleword(user + VMTTIME)?);
        for r in 0..16 {
            p.set_word(user + VMGPRS + 4 * r as u32, self.gpr[r])?;
        }
        p.cr[8] = Some(p.word(CPCREG8)?);
        p.cr[0] = Some(p.word(CPCREG0)?);
        p.cr[1] = Some(p.word(user + VMSEG)?);
        let rstat = p.byte(user + VMRSTAT)?;
        p.set_byte(user + VMRSTAT, rstat | VMEXWAIT)?;
        for (f, &fpr) in self.fpr.iter().enumerate() {
            p.set_doubleword(user + VMFPRS + 8 * f as u32, fpr)?;
        }
        // The program old PSW of the privileged-operation exception: the
        // real PSW at the next instruction, ILC 2 (the four instructions'
        // length) in INTPRL with the code 2.
        let propsw = self.psw.to_bytes();
        p.store(PROPSW, &propsw)?;
        p.store(INTPRL, &[0x00, 0x04, 0x00, 0x02])?;
        let vmpsw = user + VMPSW;
        if p.byte(TRACFLG1)? & TRAC03 != 0 {
            let at = p.word(TRACCURR)? & ADDR_MASK;
            let mut next = at.wrapping_add(16);
            if next == p.word(TRACEND)? {
                next = p.word(TRACSTRT)?;
            }
            p.set_word(TRACCURR, next)?;
            let mut entry = [0u8; 16];
            entry[0] = TRCPGM_ECPS;
            for i in 0..3 {
                entry[1 + i] = p.byte(vmpsw + i as u32)?;
            }
            entry[4..8].copy_from_slice(&[0x00, 0x04, 0x00, 0x02]);
            entry[8..].copy_from_slice(&propsw);
            p.store(at, &entry)?;
        }
        p.set_half(user + VMPRGIL, 0x0004)?;
        if p.byte(user + VMESTAT)? & VMECMODE != 0 {
            p.store(vmpsw + 2, &propsw[2..])?;
        } else {
            let mut b = [0u8; 4];
            b[0] = propsw[2] | 0x80;
            b[1..].copy_from_slice(&propsw[5..]);
            p.store(vmpsw + 4, &b)?;
        }
        p.store(user + VMINST, &insn[..4])
    }

    /// The exit to CP's DMKDSPB or DMKDSPCH after LPSW, SSM, STNSM or
    /// STOSM, VMEXWAIT off.
    fn evma_dsp(&self, p: &mut Plan<'_>, user: u32, exit: Exit, count: u32) -> Option<()> {
        let at = match exit {
            Exit::Dspch => VMALIST_DSPCH,
            Exit::Dspb => VMALIST_DSPB,
        };
        self.evma_exit(p, user, at, at, count, true)
    }

    /// The exit to CP at the address in the VMALIST's word at `to`, R12
    /// the VMALIST's word at `base`: with `wait_off`, VMEXWAIT off (it is
    /// on from the prologue); EVMA's count in the VMALIST at `count`; R11
    /// the VMBLOK; the other registers as the caller left them (the
    /// machine's, but those the exit's header lists); the real PSW CP's
    /// program new PSW with the exit's address.
    fn evma_exit(
        &self,
        p: &mut Plan<'_>,
        user: u32,
        to: u32,
        base: u32,
        count: u32,
        wait_off: bool,
    ) -> Option<()> {
        if wait_off {
            let rstat = p.byte(user + VMRSTAT)?;
            p.set_byte(user + VMRSTAT, rstat & !VMEXWAIT)?;
        }
        let vmalist = p.word(AVMALIST)? & ADDR_MASK;
        let n = p.word(vmalist + count)?;
        p.set_word(vmalist + count, n.wrapping_add(1))?;
        let to = p.word(vmalist + to)? & ADDR_MASK;
        p.gpr[11] = user;
        p.gpr[12] = p.word(vmalist + base)? & ADDR_MASK;
        let mut b = [0u8; 8];
        p.fetch(PRNPSW, &mut b)?;
        b[5..].copy_from_slice(&to.to_be_bytes()[1..]);
        let psw = Psw::from_bytes(b);
        if !self.accepts(&psw) {
            return None;
        }
        p.psw = Some(psw);
        Some(())
    }

    /// LPSW (CP's PRLPSW): after the prologue, VMPSW the new PSW `new`
    /// (the operand, on a doubleword, which the caller fetched), then the
    /// exit by what changed: the difference of its word 1 from VMPSW's as
    /// the prologue left it. A new PSW of the BC mode (its bit 12 off):
    /// DMKDSPCH where bits 0-7, 12 and 14 are the same; DMKDSPB where bit
    /// 12 or 14 changed, where VMIOINT in bits 0-15 meets the new word 1,
    /// or where the new PSW enables external interruptions (bit 7) with
    /// one queued (VMPXINT). Of the EC mode: DMKDSPB where bits 32-39 are
    /// not zero; DMKDSPCH where bits 0-7, 12, 14, 16-17 and 24-31 are the
    /// same; DMKDSPB where any of them but bits 6 and 7 changed, where the
    /// new PSW enables I/O (bit 6) with a pseudo page fault (VMPGPND) or
    /// any I/O interruption (VMIOINT) pending, or external interruptions
    /// with one queued. CP's fast path also needs VMDSP, VMRUN and VMINQ
    /// on and no privileged-instruction or branch tracing; where not,
    /// DMKDSPB.
    fn evma_lpsw(&self, p: &mut Plan<'_>, user: u32, insn: &[u8; 6], new: [u8; 8]) -> Option<Exit> {
        self.evma_prologue(p, user, insn)?;
        let vmpsw = user + VMPSW;
        let old = p.word(vmpsw)?;
        p.store(vmpsw, &new)?;
        let w1 = u32::from_be_bytes([new[0], new[1], new[2], new[3]]);
        let diff = old ^ w1;
        let ioint = u32::from(p.half(user + VMIOINT)?) << 16;
        let external = new[0] & 0x01 != 0 && p.word(user + VMPXINT)? != 0;
        let check = if new[1] & 0x08 == 0 {
            if diff & 0xFF0A_0000 == 0 {
                false
            } else {
                diff & 0x000A_0000 != 0 || ioint & w1 != 0 || external
            }
        } else if new[4] != 0 {
            true
        } else if diff & 0xFF0A_C0FF == 0 {
            false
        } else {
            diff & 0xFC0A_C0FF != 0
                || new[0] & 0x02 != 0 && (p.byte(user + VMPEND)? & VMPGPND != 0 || ioint != 0)
                || external
        };
        if check {
            return Some(Exit::Dspb);
        }
        self.evma_fast(p, user)
    }

    /// SIO and SIOF (CP's DMKVSIEX, its front part, CHSCAN, CUSCAN and
    /// DEVSCAN): after the prologue, the device at D2 plus the low
    /// halfword, signed, of the machine's R(B2) (the 32-bit sum, R13). With
    /// all three of its blocks found (DMKSCNVU) and a free path, the front
    /// part and the exit to DMKVSIVS: VMPSW's bytes 2 and 4 ANDed with
    /// X'CF' (the cc's places in both modes), VMTIO off, R3 the block of
    /// the subchannel (the VCHBLOK of a selector channel, the VCUBLOK of a
    /// shared subchannel or a channel-to-channel adapter, else the
    /// VDEVBLOK), R4 zero, R6-R8 the blocks, R13 the address. A free path:
    /// the subchannel neither busy nor with channel end pending, the
    /// control unit neither busy nor with control unit end pending, the
    /// device not busy, no interruption pending for it (VDEVINTS) and no
    /// virtual reserve/release (VDEVRRF). Otherwise the exit to DMKVSIEX,
    /// where CP does the whole simulation. Both: R12 DMKVSIEX, VMEXWAIT on,
    /// EVMA's count at +32 (every SIO and SIOF it takes).
    fn evma_sio(&self, p: &mut Plan<'_>, user: u32, insn: &[u8; 6]) -> Option<()> {
        self.evma_prologue(p, user, insn)?;
        let b2 = usize::from(insn[2] >> 4);
        let d2 = u32::from(insn[2] & 0x0F) << 8 | u32::from(insn[3]);
        let r1 = if b2 == 0 {
            d2
        } else {
            d2.wrapping_add(self.gpr[b2] as u16 as i16 as u32)
        };
        let to = match Self::evma_free_path(p, user, r1)? {
            Some((r3, [vch, vcu, vdev])) => {
                let vmpsw = user + VMPSW;
                for at in [vmpsw + 2, vmpsw + 4] {
                    let b = p.byte(at)?;
                    p.set_byte(at, b & 0xCF)?;
                }
                let dstat = p.byte(user + VMDSTAT)?;
                p.set_byte(user + VMDSTAT, dstat & !VMTIO)?;
                p.gpr[3] = r3;
                p.gpr[4] = 0;
                p.gpr[6] = vch;
                p.gpr[7] = vcu;
                p.gpr[8] = vdev;
                p.gpr[13] = r1;
                VMALIST_VSIVS
            }
            None => VMALIST_VSIEX,
        };
        self.evma_exit(p, user, to, VMALIST_VSIEX, VMALIST_SIO, false)
    }

    /// The blocks of `device` and the subchannel's where its path is free
    /// (`Cpu::evma_sio`), else `None` inside.
    fn evma_free_path(p: &Plan<'_>, user: u32, device: u32) -> Option<Option<(u32, [u32; 3])>> {
        let Some(blocks) = Self::evma_scnvu(p, user, device)? else {
            return Some(None);
        };
        let [vch, vcu, vdev] = blocks.map(|b| b & ADDR_MASK);
        let r3 = if p.byte(vch + VCHTYPE)? & VCHSEL != 0 {
            blocks[0]
        } else if p.byte(vcu + VCUTYPE)? & VCU_SHARED != 0 {
            blocks[1]
        } else {
            blocks[2]
        };
        let free = p.byte((r3 & ADDR_MASK) + SUBCHANNEL)? & (SUBCHANNEL_BUSY | SUBCHANNEL_CE) == 0
            && p.byte(vcu + VCUSTAT)? & VCUBUSY == 0
            && p.byte(vcu + VCUINTS)? & VCUCUE == 0
            && p.byte(vdev + VDEVSTAT)? & VDEVBUSY == 0
            && p.half(vdev + VDEVINTS)? == 0
            && p.byte(vdev + VDEVFLG2)? & VDEVRRF == 0;
        Some(free.then_some((r3, blocks)))
    }

    /// DMKSCNVU (as E606, `Cpu::scnvu`): the VCHBLOK, VCUBLOK and VDEVBLOK
    /// of `device` (bits 20-31) through VMCHTBL and the halfword tables of
    /// the blocks, as CP's code adds them (VMCHSTRT, VMCUSTRT, VMDVSTRT);
    /// `None` inside where one is missing or the device is being detached.
    fn evma_scnvu(p: &Plan<'_>, user: u32, device: u32) -> Option<Option<[u32; 3]>> {
        let half = |at: u32| p.half(at).map(|h| h as i16 as u32);
        let channel = half(user + VMCHTBL + ((device & 0xF00) >> 7))?;
        if (channel as i32) < 0 {
            return Some(None);
        }
        let vch = channel.wrapping_add(p.word(user + VMCHSTRT)?);
        let unit = half((vch & ADDR_MASK) + VCHCUTBL + ((device & 0x0F0) >> 3))?;
        if (unit as i32) < 0 {
            return Some(None);
        }
        let vcu = unit.wrapping_add(p.word(user + VMCUSTRT)?);
        let dev = half((vcu & ADDR_MASK) + VCUDVTBL + (device & 0x00F) * 2)?;
        if (dev as i32) < 0 {
            return Some(None);
        }
        let vdev = dev.wrapping_add(p.word(user + VMDVSTRT)?);
        if p.byte((vdev & ADDR_MASK) + VDEVFLAG)? & VDEVDET != 0 {
            return Some(None);
        }
        Some(Some([vch, vcu, vdev]))
    }

    /// Where CP's own path takes its fast way back (PRLPSWA, FASTER):
    /// DMKDSPCH, unless VMDSTAT lacks any of VMDSP, VMRUN and VMINQ or CP
    /// traces the machine's privileged instructions or branches
    /// (VMTRCTL): then DMKDSPB, where CP's path goes to VPSWCHK.
    fn evma_fast(&self, p: &Plan<'_>, user: u32) -> Option<Exit> {
        let all = VMDSP | VMRUN | VMINQ;
        let fast =
            p.byte(user + VMDSTAT)? & all == all && p.byte(user + VMTRCTL)? & VMTRPRV_BRIN == 0;
        Some(if fast { Exit::Dspch } else { Exit::Dspb })
    }

    /// SSM (CP's PRSSM): CP's own path where the machine's CR0 bit 1 is
    /// on (CP's program interruption X'13'; CR0 at MICCREG, the ECBLOK or
    /// VMVCR0). After the prologue, VMPSW's byte 0 the operand `mask`,
    /// then the exit: DMKDSPCH where the mask is unchanged; DMKDSPB on a
    /// machine with the EC option; otherwise DMKDSPCH for a mask of zero,
    /// DMKDSPB where it enables external interruptions with one of the
    /// CR0 bits 24-26 on and one queued, or where it meets VMIOINT's byte
    /// 0, else DMKDSPCH. (A mask of zero does not come here: the VM
    /// assist passes on only an SSM that enables; CP's order is kept all
    /// the same.)
    fn evma_ssm(
        &self,
        p: &mut Plan<'_>,
        user: u32,
        micblok: u32,
        insn: &[u8; 6],
        mask: u8,
    ) -> Option<Exit> {
        let crs = p.word(micblok + MICCREG)? & ADDR_MASK;
        if p.byte(crs)? & 0x40 != 0 {
            return None;
        }
        self.evma_prologue(p, user, insn)?;
        let vmpsw = user + VMPSW;
        let old = p.byte(vmpsw)?;
        p.set_byte(vmpsw, mask)?;
        if mask == old {
            return Some(Exit::Dspch);
        }
        if p.byte(user + VMPSTAT)? & VMV370R != 0 {
            return Some(Exit::Dspb);
        }
        if mask == 0 {
            return Some(Exit::Dspch);
        }
        let external = mask & 0x01 != 0
            && p.byte(user + VMVCR0 + 3)? & 0xE0 != 0
            && p.word(user + VMPXINT)? != 0;
        let io = p.byte(user + VMIOINT)? & mask != 0;
        Some(if external || io {
            Exit::Dspb
        } else {
            Exit::Dspch
        })
    }

    /// STNSM and STOSM (CP's PSTSSM, a machine with the EC option): the
    /// old system mask, VMPSW's byte 0, to store at the operand first
    /// (the caller, by the real DAT and key); after the prologue, VMPSW's
    /// byte 0 the old mask ANDed or ORed with I2; the exit DMKDSPCH where
    /// it is unchanged, else DMKDSPB.
    fn evma_system_mask(&self, p: &mut Plan<'_>, user: u32, insn: &[u8; 6]) -> Option<(u8, Exit)> {
        self.evma_prologue(p, user, insn)?;
        let vmpsw = user + VMPSW;
        let old = p.byte(vmpsw)?;
        let new = if insn[0] == 0xAD {
            old | insn[1]
        } else {
            old & insn[1]
        };
        p.set_byte(vmpsw, new)?;
        Some((old, if new == old { Exit::Dspch } else { Exit::Dspb }))
    }

    /// PTLB: CP's PRPTLB in its plain case, where DMKVATAB does nothing but
    /// CHKFORM, ZAPSEGS and VACLEAN: shadow tables (VMSHADT), neither
    /// VMNEWCR0 nor VMINVSEG, the EC option, CE's VMSTBYPS off, the
    /// machine's CR0 of a format CHKFORM passes (EXTCR0 byte 1: bits 8-9
    /// B'01' or B'10', bits 10 and 12-15 zero). Then, as CP's path leaves
    /// them: every shadow segment-table entry invalid and its page table
    /// invalidated (ZAPSEGS with DMKVATAT and the row EXTARCH), VMBADCR0,
    /// VMNEWCR0, VMINVSEG and VMINVPAG off, CPPTLBR off in this PSA, the
    /// TLB purged; the machine's registers and cc as they were. Otherwise
    /// `None`.
    fn evma_ptlb(p: &mut Plan<'_>, user: u32, micblok: u32) -> Option<()> {
        let estat = p.byte(user + VMESTAT)?;
        if estat & VMSHADT == 0
            || estat & (VMNEWCR0 | VMINVSEG) != 0
            || p.byte(user + VMPSTAT)? & VMV370R == 0
            || p.byte(user + VMCXSTAT)? & VMSTBYPS != 0
        {
            return None;
        }
        let ecblok = p.word(micblok + MICCREG)? & ADDR_MASK;
        let format = p.byte(ecblok + 1)?;
        if !matches!(format & 0xC0, 0x40 | 0x80) || format & 0x2F != 0 {
            return None;
        }
        let vmalist = p.word(AVMALIST)? & ADDR_MASK;
        let archtect = p.word(vmalist + VMALIST_VATAT)? & ADDR_MASK;
        let row = p.half(ecblok + EXTARCH)? as i16 as u32 & ADDR_MASK;
        let (gpr, cc) = (p.gpr, p.cc);
        p.zapsegs(archtect, row, ecblok + EXTSHCR1, ecblok, 0)?;
        // CP's registers are not the machine's.
        p.gpr = gpr;
        p.cc = cc;
        let estat = p.byte(user + VMESTAT)?;
        p.set_byte(
            user + VMESTAT,
            estat & !(VMBADCR0 | VMNEWCR0 | VMINVSEG | VMINVPAG),
        )?;
        let ap = p.byte(APSTAT2)?;
        p.set_byte(APSTAT2, ap & !CPPTLBR)?;
        p.ptlb = true;
        Some(())
    }

    /// STPT: the doubleword CP's DMKTMR stores for the machine with the
    /// EC option, on a doubleword (the operand's access, and every
    /// exception of it, is the caller's): V the real CPU timer now, zero
    /// if negative; with VMCPUTMR, the real CPU timer running the
    /// machine's, V; otherwise the machine's timer EXTCPTMR less the part
    /// of the queue-drop interval TRQBQUE not yet used, EXTCPTMR -
    /// (TRQBQUE - V). `None` for CP's own path.
    fn evma_stpt(&self, p: &Plan<'_>, user: u32, micblok: u32, addr: u32) -> Option<[u8; 8]> {
        if addr & 7 != 0 || p.byte(user + VMPSTAT)? & VMV370R == 0 {
            return None;
        }
        let v = (self.cpu_timer_value() as i64).max(0) as u64;
        let value = if p.byte(user + VMTLEVEL)? & VMCPUTMR != 0 {
            v
        } else {
            let ecblok = p.word(micblok + MICCREG)? & ADDR_MASK;
            let trq = p.word(ecblok + EXTCPTRQ)? & ADDR_MASK;
            if trq == 0 {
                return None;
            }
            let queue = p.doubleword(trq + TRQBQUE)?;
            p.doubleword(ecblok + EXTCPTMR)?
                .wrapping_sub(queue.wrapping_sub(v))
        };
        Some(value.to_be_bytes())
    }

    /// TCH: the cc of CP's VIOTCH for the channel of `addr` (bits 20-23),
    /// from its VCHBLOK through VMCHTBL: 2 a selector channel that is
    /// busy; 0 without an I/O interruption pending (VMIOPND); 1 with one
    /// for the channel in VMIOINT (X'8000' for channel 0 down to X'0001'
    /// for 15, by VCHADD); else 0. A missing control unit or device does
    /// not matter. As DMKVSIEX's front part, VMTIO off. Without a VCHBLOK
    /// (cc 3), `None`: CP's own path, which may wait for a mass storage
    /// mount (CHKMOUNT) first.
    fn evma_tch(p: &mut Plan<'_>, user: u32, addr: u32) -> Option<()> {
        if p.byte(user + VMTRCTL)? & VMTRSIO != 0 {
            return None;
        }
        let offset = p.half(user + VMCHTBL + ((addr & 0xF00) >> 7))? as i16;
        if offset < 0 {
            return None;
        }
        let vchblok = (offset as u32).wrapping_add(p.word(user + VMCHSTRT)?) & ADDR_MASK;
        let busy_selector =
            p.byte(vchblok + VCHTYPE)? & VCHSEL != 0 && p.byte(vchblok + VCHSTAT)? & VCHBUSY != 0;
        let cc = if busy_selector {
            2
        } else if p.byte(user + VMPEND)? & VMIOPND == 0 {
            0
        } else {
            // DMKVIOMK's 16 halfword masks at VCHADD shifted right by 7:
            // off one of them, CP's own path.
            let at = p.half(vchblok + VCHADD)? >> 7;
            if at > 30 || at & 1 != 0 {
                return None;
            }
            u8::from(p.half(user + VMIOINT)? & (0x8000 >> (at / 2)) != 0)
        };
        let dstat = p.byte(user + VMDSTAT)?;
        p.set_byte(user + VMDSTAT, dstat & !VMTIO)?;
        p.cc = cc;
        Some(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cpu::{RunState, Step};

    #[test]
    fn ptlb_purges_the_tlb() {
        // The plain case with one shadow segment-table entry without a
        // page table (tests/evma.rs has the rest).
        let mem = MainStorage::new(64 * 1024);
        let put = |at: u64, data: &[u8]| mem.write(at, data).unwrap();
        put(0x1000, &[0xB2, 0x0D, 0x00, 0x00]);
        put(0x3000, &[0, 0, 0, 0, 0, 0, 0x38, 0, 0, 0, 0x34, 0xA8]);
        put(0x3014, &[EVMA_PTLB]);
        put(0x3400 + u64::from(VMPSTAT), &[VMV370R]);
        put(0x3400 + u64::from(VMESTAT), &[VMSHADT]);
        put(0x3801, &[0x80]);
        put(0x3844, &0x5000u32.to_be_bytes());
        put(0x3848, &0x0040_0040u32.to_be_bytes());
        put(0x3856, &0x80u16.to_be_bytes());
        put(0x5000, &1u32.to_be_bytes());
        put(u64::from(AVMALIST), &0x5A00u32.to_be_bytes());
        put(0x5A18, &0x5800u32.to_be_bytes());
        let mut cpu = Cpu::new();
        for id in ["vm-assist", "expanded-vm-assist"] {
            let f = crate::S370_FACILITIES.iter().find(|f| f.id == id).unwrap();
            cpu.facilities.insert(f.index);
        }
        cpu.state = RunState::Operating;
        cpu.psw = Psw::from_bytes([0x00, 0x09, 0x00, 0, 0, 0, 0x10, 0x00]);
        cpu.cr[6] = CR6_VM_ASSIST | CR6_CP_ASSIST | 0x3000;
        let generation = cpu.tlb.generation();
        assert_eq!(cpu.step(&mem), Step::Executed);
        assert_ne!(cpu.tlb.generation(), generation);
    }
}
