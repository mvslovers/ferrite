//! The frequent general instructions, each with a handler of its own that
//! the CPU calls by the opcode ([`HANDLERS`]): without the lookup in the
//! instruction tables, the privileged and facility checks and the decoding
//! of all fields that [`Cpu::operation`] makes for every instruction.
//!
//! Only instructions that are valid, not privileged and not bound to a
//! facility have a handler (a test checks this against the tables), so
//! that skipping those checks changes nothing. [`Cpu::operation`] has no
//! arm of its own for them: it calls the same handlers, and their
//! semantics are in one place.
//!
//! A handler gets the fields of its instruction decoded ([`Op`]): the
//! instruction cache keeps them with the handler beside the text of an
//! instruction, so that a run of instructions decodes each once
//! ([`runner`]).

use ferrite_isa::Format;
use ferrite_mem::MainStorage;

use super::{cc_compare, cc_signed, cc_zero, shift_left_arith, to_packed};
use crate::compare::Used;
use crate::cpu::{ADDR_MASK, Cpu, Exec, NO_REGISTER, ProgramException, Stop, exc};
use crate::decimal::decode;
use crate::icache::Text;
use crate::x370::bfpe;

/// A handler: executes the instruction whose fields are given, by value,
/// so that it takes them from a register; the PSW address already points
/// to the next sequential instruction.
pub(crate) type Handler = fn(&mut Cpu, &MainStorage, Op) -> Exec;

/// A handler with the update of the PSW that precedes the execution, as a
/// run of instructions calls it: for the instruction at the address
/// given, which is that of the PSW. It returns the address of the
/// instruction to execute next, as the PSW has it then, so that a run
/// has it in a register and does not wait for the PSW that was stored; or
/// [`STOPPED`] for an instruction that did not complete normally, whose
/// [`Stop`] the CPU keeps ([`Cpu::stopped`]).
pub(crate) type Stepper = fn(&mut Cpu, &MainStorage, Op, u32) -> u32;

/// What a [`Stepper`] returns for an instruction that did not complete
/// normally: no instruction address.
pub(crate) const STOPPED: u32 = u32::MAX;

/// The fields of an instruction, decoded, in one word:
///
/// | Bits | RR | RX | RS | SI | SS with one length |
/// |---|---|---|---|---|---|
/// | 0-7 | R1 | R1 | R1 | I2 | L |
/// | 8-15 | R2 | X2 | R3 | | B2 |
/// | 16-23 | | B2 | B2 | B1 | B1 |
/// | 32-47 | | D2 | D2 | D1 | D1 |
/// | 48-63 | | | | | D2 |
///
/// A base or index field of zero, which designates no register, is
/// decoded as [`NO_REGISTER`], whose value in an address is zero: an
/// address is then a sum without a test of its fields. For an
/// instruction without a handler of its own ([`RUNNABLE`]), the word is
/// its text.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Op(u64);

impl Op {
    /// The fields of the instruction `t` of the format `format`.
    fn decode(format: Format, t: Text) -> Self {
        let b = t.bytes();
        let (high, low) = (u64::from(b[1] >> 4), u64::from(b[1] & 0xF));
        let part = |field: u8| u64::from(if field == 0 { NO_REGISTER as u8 } else { field });
        let d = |k: usize| u64::from(b[k] & 0xF) << 8 | u64::from(b[k + 1]);
        let base = part(b[2] >> 4) << 16 | d(2) << 32;
        Self(match format {
            Format::Rr => high | low << 8,
            Format::Rx => high | part(b[1] & 0xF) << 8 | base,
            Format::Rs => high | low << 8 | base,
            Format::Si => u64::from(b[1]) | base,
            Format::SsL => u64::from(b[1]) | part(b[4] >> 4) << 8 | base | d(4) << 48,
            // No handler takes the fields of another format.
            _ => t.word(),
        })
    }
}

impl Op {
    /// The fields of an instruction of the RXY format for a handler of
    /// the RX format: the displacement, signed and of 20 bits or of 12,
    /// fills bits 32-63, which the sum of an address takes whole.
    fn rxy(b: &[u8; 6], displacement: u32) -> Self {
        let part = |field: u8| u64::from(if field == 0 { NO_REGISTER as u8 } else { field });
        Self(
            u64::from(b[1] >> 4)
                | part(b[1] & 0xF) << 8
                | part(b[2] >> 4) << 16
                | u64::from(displacement) << 32,
        )
    }
}

/// An instruction of the format RXY that is an RX instruction of S/370
/// with the displacement of that format, by the second byte of its
/// operation code X'E3xx': the seventeen of the long-displacement
/// facility, and MFY and MHY of the general-instructions extension. The
/// handler of the RX instruction is called with the fields of this one,
/// so that the two are one in what they do. The displacement has 20
/// bits with the long-displacement facility and 12 without it. The
/// caller has found the instruction in the catalogue and its facility
/// installed.
pub(crate) fn long_form(c: &mut Cpu, mem: &MainStorage, insn: &[u8; 6]) -> Exec {
    let handler: Handler = match insn[5] {
        0x06 => cvb,
        0x26 => cvd,
        0x50 => st,
        0x54 => n,
        0x55 => cl,
        0x56 => o,
        0x57 => x,
        0x58 => l,
        0x59 => compare,
        0x5A => a,
        0x5B => s,
        0x5C => m,
        0x5E => al,
        0x5F => sl,
        0x78 => lh,
        0x79 => ch,
        0x7A => ah,
        0x7B => sh,
        0x7C => mh,
        _ => unreachable!("not an RX instruction's form with a long displacement"),
    };
    let displacement = c.displacement_20(insn);
    handler(c, mem, Op::rxy(insn, displacement))
}

/// R1, or the mask M1.
#[inline(always)]
fn r1(i: Op) -> usize {
    (i.0 & 0xF) as usize
}

/// R2 of RR; R3 or the mask M3 of RS.
#[inline(always)]
fn r2(i: Op) -> usize {
    (i.0 >> 8 & 0xF) as usize
}

/// The second byte of the text: I2 of SI, the length byte of SS.
#[inline(always)]
fn i2(i: Op) -> u8 {
    i.0 as u8
}

impl Cpu {
    /// The value in an address of a base or index field, decoded.
    #[inline(always)]
    fn part(&self, field: u64) -> u32 {
        self.gpr.part(field as usize)
    }

    /// The second-operand address of RX.
    #[inline(always)]
    fn rx(&self, i: Op) -> u32 {
        self.part(i.0 >> 8)
            .wrapping_add(self.part(i.0 >> 16))
            .wrapping_add((i.0 >> 32) as u32)
            & ADDR_MASK
    }

    /// The second-operand address of RS, the first of SI.
    #[inline(always)]
    fn rs(&self, i: Op) -> u32 {
        self.part(i.0 >> 16).wrapping_add((i.0 >> 32) as u32) & ADDR_MASK
    }

    /// The first-operand address of SS.
    #[inline(always)]
    fn ss1(&self, i: Op) -> u32 {
        self.part(i.0 >> 16)
            .wrapping_add((i.0 >> 32) as u32 & 0xFFFF)
            & ADDR_MASK
    }

    /// The second-operand address of SS.
    #[inline(always)]
    fn ss2(&self, i: Op) -> u32 {
        self.part(i.0 >> 8).wrapping_add((i.0 >> 48) as u32) & ADDR_MASK
    }

    /// A fullword operand.
    #[inline(always)]
    fn word(&self, mem: &MainStorage, a: u32) -> Exec<u32> {
        Ok(self.fetch_be::<4>(mem, a)? as u32)
    }

    /// A halfword operand, sign-extended.
    #[inline(always)]
    fn half(&self, mem: &MainStorage, a: u32) -> Exec<i32> {
        Ok(i32::from(self.fetch_be::<2>(mem, a)? as u16 as i16))
    }
}

// -------------------------------------------------------------------
// RR format
// -------------------------------------------------------------------

/// SPM: the condition code and the program mask from bits 2-7 of R1.
#[inline(always)]
fn spm(c: &mut Cpu, _: &MainStorage, i: Op) -> Exec {
    let v = c.gpr[r1(i)];
    c.psw.cc = ((v >> 28) & 3) as u8;
    c.psw.program_mask = ((v >> 24) & 0xF) as u8;
    Ok(())
}

/// BALR
#[inline(always)]
fn balr(c: &mut Cpu, _: &MainStorage, i: Op) -> Exec {
    let target = c.gpr[r2(i)];
    c.gpr[r1(i)] = c.link_bc();
    if r2(i) != 0 {
        c.branch(target);
    }
    Ok(())
}

/// BCTR
#[inline(always)]
fn bctr(c: &mut Cpu, _: &MainStorage, i: Op) -> Exec {
    let (r1, r2) = (r1(i), r2(i));
    let target = c.gpr[r2];
    c.gpr[r1] = c.gpr[r1].wrapping_sub(1);
    if c.gpr[r1] != 0 && r2 != 0 {
        c.branch(target);
    }
    Ok(())
}

/// BCR
#[inline(always)]
fn bcr(c: &mut Cpu, _: &MainStorage, i: Op) -> Exec {
    if r2(i) != 0 {
        if c.condition(r1(i)) {
            c.branch(c.gpr[r2(i)]);
        }
    } else if r1(i) == 15 {
        // BCR 15,0 serializes (p. 7-10).
        c.serialize();
    }
    Ok(())
}

/// BASR: link address with bits 0-7 zero.
#[inline(always)]
fn basr(c: &mut Cpu, _: &MainStorage, i: Op) -> Exec {
    let target = c.gpr[r2(i)];
    c.gpr[r1(i)] = c.psw.address;
    if r2(i) != 0 {
        c.branch(target);
    }
    Ok(())
}

/// MVCL
#[inline(always)]
fn mvcl(c: &mut Cpu, mem: &MainStorage, i: Op) -> Exec {
    c.move_long(mem, r1(i), r2(i))
}

/// CLCL
#[inline(always)]
fn clcl(c: &mut Cpu, mem: &MainStorage, i: Op) -> Exec {
    c.compare_logical_long(mem, r1(i), r2(i))
}

/// LPR
#[inline(always)]
fn lpr(c: &mut Cpu, _: &MainStorage, i: Op) -> Exec {
    let v = c.gpr[r2(i)] as i32;
    if v == i32::MIN {
        c.gpr[r1(i)] = v as u32;
        return c.overflow();
    }
    c.gpr[r1(i)] = v.unsigned_abs();
    c.psw.cc = cc_signed(v.abs().into());
    Ok(())
}

/// LNR
#[inline(always)]
fn lnr(c: &mut Cpu, _: &MainStorage, i: Op) -> Exec {
    let v = c.gpr[r2(i)] as i32;
    let n = if v > 0 { -v } else { v };
    c.gpr[r1(i)] = n as u32;
    c.psw.cc = cc_signed(n.into());
    Ok(())
}

/// LTR
#[inline(always)]
fn ltr(c: &mut Cpu, _: &MainStorage, i: Op) -> Exec {
    let v = c.gpr[r2(i)];
    c.gpr[r1(i)] = v;
    c.psw.cc = cc_signed((v as i32).into());
    Ok(())
}

/// LCR
#[inline(always)]
fn lcr(c: &mut Cpu, _: &MainStorage, i: Op) -> Exec {
    let v = c.gpr[r2(i)] as i32;
    if v == i32::MIN {
        c.gpr[r1(i)] = v as u32;
        return c.overflow();
    }
    c.gpr[r1(i)] = (-v) as u32;
    c.psw.cc = cc_signed((-v).into());
    Ok(())
}

/// NR
#[inline(always)]
fn nr(c: &mut Cpu, _: &MainStorage, i: Op) -> Exec {
    let v = c.gpr[r1(i)] & c.gpr[r2(i)];
    c.gpr[r1(i)] = v;
    c.psw.cc = cc_zero(v);
    Ok(())
}

/// CLR
#[inline(always)]
fn clr(c: &mut Cpu, _: &MainStorage, i: Op) -> Exec {
    c.psw.cc = cc_compare(c.gpr[r1(i)], c.gpr[r2(i)]);
    Ok(())
}

/// OR
#[inline(always)]
fn or(c: &mut Cpu, _: &MainStorage, i: Op) -> Exec {
    let v = c.gpr[r1(i)] | c.gpr[r2(i)];
    c.gpr[r1(i)] = v;
    c.psw.cc = cc_zero(v);
    Ok(())
}

/// XR
#[inline(always)]
fn xr(c: &mut Cpu, _: &MainStorage, i: Op) -> Exec {
    let v = c.gpr[r1(i)] ^ c.gpr[r2(i)];
    c.gpr[r1(i)] = v;
    c.psw.cc = cc_zero(v);
    Ok(())
}

/// MR: the multiplicand in R1+1, the product in the pair (p. 7-28).
#[inline(always)]
fn mr(c: &mut Cpu, _: &MainStorage, i: Op) -> Exec {
    let r1 = r1(i);
    Cpu::even(r1)?;
    let b = i64::from(c.gpr[r2(i)] as i32);
    let a = i64::from(c.gpr[r1 + 1] as i32);
    c.set_pair(r1, (a * b) as u64);
    Ok(())
}

/// DR: the remainder to R1, the quotient to R1+1 (p. 7-17).
#[inline(always)]
fn dr(c: &mut Cpu, _: &MainStorage, i: Op) -> Exec {
    let r1 = r1(i);
    Cpu::even(r1)?;
    c.divide(r1, c.gpr[r2(i)] as i32)
}

/// The floating-point instructions of the RR format but LDR and LER
/// (chapter 9), each by its opcode.
#[inline(always)]
fn float_rr<const OP: u8>(c: &mut Cpu, _: &MainStorage, i: Op) -> Exec {
    c.float_rr(OP, r1(i), r2(i))
}

/// LR
#[inline(always)]
fn lr(c: &mut Cpu, _: &MainStorage, i: Op) -> Exec {
    c.gpr[r1(i)] = c.gpr[r2(i)];
    Ok(())
}

/// CR
#[inline(always)]
fn cr(c: &mut Cpu, _: &MainStorage, i: Op) -> Exec {
    c.psw.cc = cc_compare(c.gpr[r1(i)] as i32, c.gpr[r2(i)] as i32);
    Ok(())
}

/// AR
#[inline(always)]
fn ar(c: &mut Cpu, _: &MainStorage, i: Op) -> Exec {
    c.add_signed(r1(i), c.gpr[r2(i)] as i32)
}

/// SR
#[inline(always)]
fn sr(c: &mut Cpu, _: &MainStorage, i: Op) -> Exec {
    c.sub_signed(r1(i), c.gpr[r2(i)] as i32)
}

/// ALR
#[inline(always)]
fn alr(c: &mut Cpu, _: &MainStorage, i: Op) -> Exec {
    c.add_logical(r1(i), c.gpr[r2(i)]);
    Ok(())
}

/// SLR
#[inline(always)]
fn slr(c: &mut Cpu, _: &MainStorage, i: Op) -> Exec {
    c.sub_logical(r1(i), c.gpr[r2(i)]);
    Ok(())
}

// -------------------------------------------------------------------
// RX format
// -------------------------------------------------------------------

/// STH
#[inline(always)]
fn sth(c: &mut Cpu, mem: &MainStorage, i: Op) -> Exec {
    c.store_be::<2>(mem, c.rx(i), u64::from(c.gpr[r1(i)]))
}

/// LA
#[inline(always)]
fn la(c: &mut Cpu, _: &MainStorage, i: Op) -> Exec {
    c.gpr[r1(i)] = c.rx(i);
    Ok(())
}

/// STC
#[inline(always)]
fn stc(c: &mut Cpu, mem: &MainStorage, i: Op) -> Exec {
    c.store_be::<1>(mem, c.rx(i), u64::from(c.gpr[r1(i)]))
}

/// IC
#[inline(always)]
fn ic(c: &mut Cpu, mem: &MainStorage, i: Op) -> Exec {
    let b = c.fetch_be::<1>(mem, c.rx(i))? as u32;
    c.gpr[r1(i)] = (c.gpr[r1(i)] & 0xFFFF_FF00) | b;
    Ok(())
}

/// BAL
#[inline(always)]
fn bal(c: &mut Cpu, _: &MainStorage, i: Op) -> Exec {
    let target = c.rx(i);
    c.gpr[r1(i)] = c.link_bc();
    c.branch(target);
    Ok(())
}

/// BCT
#[inline(always)]
fn bct(c: &mut Cpu, _: &MainStorage, i: Op) -> Exec {
    let target = c.rx(i);
    let r1 = r1(i);
    c.gpr[r1] = c.gpr[r1].wrapping_sub(1);
    if c.gpr[r1] != 0 {
        c.branch(target);
    }
    Ok(())
}

/// BC
#[inline(always)]
fn bc(c: &mut Cpu, _: &MainStorage, i: Op) -> Exec {
    // The branch address is needed only for a branch; computing it
    // changes nothing.
    if c.condition(r1(i)) {
        let target = c.rx(i);
        c.branch(target);
    }
    Ok(())
}

/// LH
#[inline(always)]
fn lh(c: &mut Cpu, mem: &MainStorage, i: Op) -> Exec {
    c.gpr[r1(i)] = c.half(mem, c.rx(i))? as u32;
    Ok(())
}

/// CH
#[inline(always)]
fn ch(c: &mut Cpu, mem: &MainStorage, i: Op) -> Exec {
    let h = c.half(mem, c.rx(i))?;
    c.psw.cc = cc_compare(c.gpr[r1(i)] as i32, h);
    Ok(())
}

/// AH
#[inline(always)]
fn ah(c: &mut Cpu, mem: &MainStorage, i: Op) -> Exec {
    let h = c.half(mem, c.rx(i))?;
    c.add_signed(r1(i), h)
}

/// SH
#[inline(always)]
fn sh(c: &mut Cpu, mem: &MainStorage, i: Op) -> Exec {
    let h = c.half(mem, c.rx(i))?;
    c.sub_signed(r1(i), h)
}

/// MH
#[inline(always)]
fn mh(c: &mut Cpu, mem: &MainStorage, i: Op) -> Exec {
    let h = i64::from(c.half(mem, c.rx(i))?);
    c.gpr[r1(i)] = (i64::from(c.gpr[r1(i)] as i32) * h) as u32;
    Ok(())
}

/// BAS
#[inline(always)]
fn bas(c: &mut Cpu, _: &MainStorage, i: Op) -> Exec {
    let target = c.rx(i);
    c.gpr[r1(i)] = c.psw.address;
    c.branch(target);
    Ok(())
}

/// CVD (p. 7-16)
#[inline(always)]
fn cvd(c: &mut Cpu, mem: &MainStorage, i: Op) -> Exec {
    c.store(mem, c.rx(i), &to_packed(c.gpr[r1(i)] as i32))
}

/// CVB (p. 7-17)
#[inline(always)]
fn cvb(c: &mut Cpu, mem: &MainStorage, i: Op) -> Exec {
    let mut b = [0u8; 8];
    c.fetch(mem, c.rx(i), &mut b)?;
    let v = decode(&b)?.value();
    c.gpr[r1(i)] = v as u32;
    if i32::try_from(v).is_err() {
        return Err(exc(ProgramException::FixedPointDivide));
    }
    Ok(())
}

/// M: the multiplicand in R1+1, the product in the pair.
#[inline(always)]
fn m(c: &mut Cpu, mem: &MainStorage, i: Op) -> Exec {
    let r1 = r1(i);
    Cpu::even(r1)?;
    let b = i64::from(c.word(mem, c.rx(i))? as i32);
    let a = i64::from(c.gpr[r1 + 1] as i32);
    c.set_pair(r1, (a * b) as u64);
    Ok(())
}

/// D: the remainder to R1, the quotient to R1+1.
#[inline(always)]
fn d(c: &mut Cpu, mem: &MainStorage, i: Op) -> Exec {
    let r1 = r1(i);
    Cpu::even(r1)?;
    let b = c.word(mem, c.rx(i))? as i32;
    c.divide(r1, b)
}

/// The floating-point instructions of the RX format but the loads and
/// stores (chapter 9), each by its opcode.
#[inline(always)]
fn float_rx<const OP: u8>(c: &mut Cpu, mem: &MainStorage, i: Op) -> Exec {
    c.float_rx(mem, OP, r1(i), c.rx(i))
}

/// ST
#[inline(always)]
fn st(c: &mut Cpu, mem: &MainStorage, i: Op) -> Exec {
    c.store_be::<4>(mem, c.rx(i), u64::from(c.gpr[r1(i)]))
}

/// N
#[inline(always)]
fn n(c: &mut Cpu, mem: &MainStorage, i: Op) -> Exec {
    let v = c.gpr[r1(i)] & c.word(mem, c.rx(i))?;
    c.gpr[r1(i)] = v;
    c.psw.cc = cc_zero(v);
    Ok(())
}

/// CL
#[inline(always)]
fn cl(c: &mut Cpu, mem: &MainStorage, i: Op) -> Exec {
    let b = c.word(mem, c.rx(i))?;
    c.psw.cc = cc_compare(c.gpr[r1(i)], b);
    Ok(())
}

/// O
#[inline(always)]
fn o(c: &mut Cpu, mem: &MainStorage, i: Op) -> Exec {
    let v = c.gpr[r1(i)] | c.word(mem, c.rx(i))?;
    c.gpr[r1(i)] = v;
    c.psw.cc = cc_zero(v);
    Ok(())
}

/// X
#[inline(always)]
fn x(c: &mut Cpu, mem: &MainStorage, i: Op) -> Exec {
    let v = c.gpr[r1(i)] ^ c.word(mem, c.rx(i))?;
    c.gpr[r1(i)] = v;
    c.psw.cc = cc_zero(v);
    Ok(())
}

/// L
#[inline(always)]
fn l(c: &mut Cpu, mem: &MainStorage, i: Op) -> Exec {
    c.gpr[r1(i)] = c.word(mem, c.rx(i))?;
    Ok(())
}

/// C
#[inline(always)]
fn compare(c: &mut Cpu, mem: &MainStorage, i: Op) -> Exec {
    let b = c.word(mem, c.rx(i))? as i32;
    c.psw.cc = cc_compare(c.gpr[r1(i)] as i32, b);
    Ok(())
}

/// A
#[inline(always)]
fn a(c: &mut Cpu, mem: &MainStorage, i: Op) -> Exec {
    let b = c.word(mem, c.rx(i))? as i32;
    c.add_signed(r1(i), b)
}

/// S
#[inline(always)]
fn s(c: &mut Cpu, mem: &MainStorage, i: Op) -> Exec {
    let b = c.word(mem, c.rx(i))? as i32;
    c.sub_signed(r1(i), b)
}

/// AL
#[inline(always)]
fn al(c: &mut Cpu, mem: &MainStorage, i: Op) -> Exec {
    let b = c.word(mem, c.rx(i))?;
    c.add_logical(r1(i), b);
    Ok(())
}

/// SL
#[inline(always)]
fn sl(c: &mut Cpu, mem: &MainStorage, i: Op) -> Exec {
    let b = c.word(mem, c.rx(i))?;
    c.sub_logical(r1(i), b);
    Ok(())
}

// -------------------------------------------------------------------
// RS and SI formats
// -------------------------------------------------------------------

/// BXH, BXLE: increment R3, compare value R3|1 (p. 7-11); branches when
/// the sum is high (`high`), or low or equal.
#[inline(always)]
fn branch_on_index(c: &mut Cpu, i: Op, high: bool) -> Exec {
    let (r1, r3) = (r1(i), r2(i));
    let target = c.rs(i);
    let incr = c.gpr[r3] as i32;
    let limit = c.gpr[r3 | 1] as i32;
    let sum = (c.gpr[r1] as i32).wrapping_add(incr);
    c.gpr[r1] = sum as u32;
    if (sum > limit) == high {
        c.branch(target);
    }
    Ok(())
}

/// BXH
#[inline(always)]
fn bxh(c: &mut Cpu, _: &MainStorage, i: Op) -> Exec {
    branch_on_index(c, i, true)
}

/// BXLE
#[inline(always)]
fn bxle(c: &mut Cpu, _: &MainStorage, i: Op) -> Exec {
    branch_on_index(c, i, false)
}

/// SRL
#[inline(always)]
fn srl(c: &mut Cpu, _: &MainStorage, i: Op) -> Exec {
    let n = c.rs(i) & 63;
    let r1 = r1(i);
    c.gpr[r1] = if n > 31 { 0 } else { c.gpr[r1] >> n };
    Ok(())
}

/// SLL
#[inline(always)]
fn sll(c: &mut Cpu, _: &MainStorage, i: Op) -> Exec {
    let n = c.rs(i) & 63;
    let r1 = r1(i);
    c.gpr[r1] = if n > 31 { 0 } else { c.gpr[r1] << n };
    Ok(())
}

/// SRA
#[inline(always)]
fn sra(c: &mut Cpu, _: &MainStorage, i: Op) -> Exec {
    let n = (c.rs(i) & 63).min(31);
    let v = (c.gpr[r1(i)] as i32) >> n;
    c.gpr[r1(i)] = v as u32;
    c.psw.cc = cc_signed(v.into());
    Ok(())
}

/// SLA
#[inline(always)]
fn sla(c: &mut Cpu, _: &MainStorage, i: Op) -> Exec {
    let (v, overflow) = shift_left_arith(i64::from(c.gpr[r1(i)] as i32), c.rs(i) & 63, 32);
    c.gpr[r1(i)] = v as u32;
    if overflow {
        return c.overflow();
    }
    c.psw.cc = cc_signed(v);
    Ok(())
}

/// SRDL: the even-odd pair of R1.
#[inline(always)]
fn srdl(c: &mut Cpu, _: &MainStorage, i: Op) -> Exec {
    let r1 = r1(i);
    Cpu::even(r1)?;
    let n = c.rs(i) & 63;
    c.set_pair(r1, c.pair(r1) >> n);
    Ok(())
}

/// SLDL
#[inline(always)]
fn sldl(c: &mut Cpu, _: &MainStorage, i: Op) -> Exec {
    let r1 = r1(i);
    Cpu::even(r1)?;
    let n = c.rs(i) & 63;
    c.set_pair(r1, c.pair(r1) << n);
    Ok(())
}

/// SRDA
#[inline(always)]
fn srda(c: &mut Cpu, _: &MainStorage, i: Op) -> Exec {
    let r1 = r1(i);
    Cpu::even(r1)?;
    let v = (c.pair(r1) as i64) >> (c.rs(i) & 63);
    c.set_pair(r1, v as u64);
    c.psw.cc = cc_signed(v);
    Ok(())
}

/// SLDA
#[inline(always)]
fn slda(c: &mut Cpu, _: &MainStorage, i: Op) -> Exec {
    let r1 = r1(i);
    Cpu::even(r1)?;
    let (v, overflow) = shift_left_arith(c.pair(r1) as i64, c.rs(i) & 63, 64);
    c.set_pair(r1, v as u64);
    if overflow {
        return c.overflow();
    }
    c.psw.cc = cc_signed(v);
    Ok(())
}

/// STM: registers R1 through R3, wrapping from 15 to 0.
#[inline(always)]
fn stm(c: &mut Cpu, mem: &MainStorage, i: Op) -> Exec {
    let (r1, r3) = (r1(i), r2(i));
    let a = c.rs(i);
    // The registers up to 15, and after them those from 0 if they wrap.
    let n = (r3.wrapping_sub(r1) & 15) + 1;
    let first = n.min(16 - r1);
    // In a block that the access cache has: as words, from the registers.
    if in_block(a, 4 * n as u32)
        && let Some(abs) = c.acache.get(a, true)
    {
        let registers: &[u32; 16] = &c.gpr;
        let _ = mem.write_words(abs, &registers[r1..r1 + first]);
        if first < n {
            let _ = mem.write_words(abs + 4 * first as u64, &registers[..n - first]);
        }
        c.per_stored.set(true);
        return Ok(());
    }
    let mut data = [0u8; 64];
    let mut at = 0;
    for r in Cpu::range(r1, r3) {
        data[at..at + 4].copy_from_slice(&c.gpr[r].to_be_bytes());
        at += 4;
    }
    c.store(mem, a, &data[..at])
}

/// LM: registers R1 through R3, wrapping from 15 to 0.
#[inline(always)]
fn lm(c: &mut Cpu, mem: &MainStorage, i: Op) -> Exec {
    let (r1, r3) = (r1(i), r2(i));
    let n = Cpu::range(r1, r3).count();
    let a = c.rs(i);
    // In a block that the access cache has: word by word.
    if in_block(a, 4 * n as u32)
        && let Some(abs) = c.acache.get(a, false)
    {
        for (k, r) in Cpu::range(r1, r3).enumerate() {
            c.gpr[r] = mem.read_be::<4>(abs + 4 * k as u64).unwrap_or(0) as u32;
        }
        return Ok(());
    }
    let mut data = [0u8; 64];
    c.fetch(mem, a, &mut data[..4 * n])?;
    for (k, r) in Cpu::range(r1, r3).enumerate() {
        c.gpr[r] = u32::from_be_bytes(data[4 * k..4 * k + 4].try_into().unwrap());
    }
    Ok(())
}

/// CS (GA22-7000-10 p. 7-12): the fetch for the comparison and the store
/// are one interlocked update as other CPUs observe them (p. 5-29). Model
/// choice (p. 7-13, programming note 5), as on the oracle: when the
/// operands are unequal, the location counts as stored into (the change
/// bit, PER storage alteration), as if the unchanged value were stored
/// back; the access is one for a store in either case.
#[inline(always)]
fn cs(c: &mut Cpu, mem: &MainStorage, i: Op) -> Exec {
    let ea = c.rs(i);
    if ea & 3 != 0 {
        return Err(exc(ProgramException::Specification));
    }
    let abs = c.operand(mem, ea, 4, Used::Update)?;
    let (r1, r3) = (r1(i), r2(i));
    let (expected, new) = (c.gpr[r1], c.gpr[r3]);
    c.serialize();
    let found = mem
        .compare_and_swap::<4>(abs, u64::from(expected), u64::from(new))
        .unwrap_or(Ok(0));
    c.serialize();
    c.per_stored.set(true);
    match found {
        Ok(_) => c.psw.cc = 0,
        Err(v) => {
            c.gpr[r1] = v as u32;
            c.psw.cc = 1;
        }
    }
    Ok(())
}

/// CDS (p. 7-12): as CS, of a doubleword and two pairs of registers.
#[inline(always)]
fn cds(c: &mut Cpu, mem: &MainStorage, i: Op) -> Exec {
    let (r1, r3) = (r1(i), r2(i));
    let ea = c.rs(i);
    if (r1 | r3) & 1 != 0 || ea & 7 != 0 {
        return Err(exc(ProgramException::Specification));
    }
    let abs = c.operand(mem, ea, 8, Used::Update)?;
    let pair = |c: &Cpu, r: usize| u64::from(c.gpr[r]) << 32 | u64::from(c.gpr[r + 1]);
    let (expected, new) = (pair(c, r1), pair(c, r3));
    c.serialize();
    let found = mem
        .compare_and_swap::<8>(abs, expected, new)
        .unwrap_or(Ok(0));
    c.serialize();
    c.per_stored.set(true);
    match found {
        Ok(_) => c.psw.cc = 0,
        Err(v) => {
            c.gpr[r1] = (v >> 32) as u32;
            c.gpr[r1 + 1] = v as u32;
            c.psw.cc = 1;
        }
    }
    Ok(())
}

/// TS
#[inline(always)]
fn ts(c: &mut Cpu, mem: &MainStorage, i: Op) -> Exec {
    c.storage_immediate(mem, 0x93, i2(i), c.rs(i))
}

/// NI
#[inline(always)]
fn ni(c: &mut Cpu, mem: &MainStorage, i: Op) -> Exec {
    c.storage_immediate(mem, 0x94, i2(i), c.rs(i))
}

/// OI
#[inline(always)]
fn oi(c: &mut Cpu, mem: &MainStorage, i: Op) -> Exec {
    c.storage_immediate(mem, 0x96, i2(i), c.rs(i))
}

/// XI
#[inline(always)]
fn xi(c: &mut Cpu, mem: &MainStorage, i: Op) -> Exec {
    c.storage_immediate(mem, 0x97, i2(i), c.rs(i))
}

/// TM: cc 0 selected bits zero (or mask zero), 1 mixed, 3 ones.
#[inline(always)]
fn tm(c: &mut Cpu, mem: &MainStorage, i: Op) -> Exec {
    let mask = i2(i);
    let b = c.fetch_be::<1>(mem, c.rs(i))? as u8 & mask;
    c.psw.cc = if b == 0 {
        0
    } else if b == mask {
        3
    } else {
        1
    };
    Ok(())
}

/// MC (p. 7-23): I2 bits 0-3 must be zero, bits 4-7 are the monitor
/// class, enabled by CR8 bits 16-31. The monitor code is the first-operand
/// address; storage is not accessed.
#[inline(always)]
fn mc(c: &mut Cpu, mem: &MainStorage, i: Op) -> Exec {
    let class = i2(i);
    if class & 0xF0 != 0 {
        return Err(exc(ProgramException::Specification));
    }
    if c.cr[8] & (0x8000 >> class) != 0 {
        return c.monitor_event(mem, class, c.rs(i));
    }
    Ok(())
}

/// MVI
#[inline(always)]
fn mvi(c: &mut Cpu, mem: &MainStorage, i: Op) -> Exec {
    c.store_be::<1>(mem, c.rs(i), u64::from(i2(i)))
}

/// CLI
#[inline(always)]
fn cli(c: &mut Cpu, mem: &MainStorage, i: Op) -> Exec {
    let b = c.fetch_be::<1>(mem, c.rs(i))? as u8;
    c.psw.cc = cc_compare(b, i2(i));
    Ok(())
}

/// The bytes of a register that a mask selects (bit 8 >> k for byte k),
/// left to right as one big-endian value, and their number. A macro, not
/// a function: as a function, inlined all the same, it took CLM from 147
/// to 207 host instructions and STCM from 152 to 201 (callgrind, the
/// loops of `examples/speed.rs`).
macro_rules! masked {
    ($reg:expr, $mask:expr) => {{
        let (reg, mask): (u32, usize) = ($reg, $mask);
        let mut v = 0u64;
        let mut n = 0usize;
        for k in 0..4 {
            if mask & (8 >> k) != 0 {
                v = (v << 8) | u64::from((reg >> (24 - 8 * k)) as u8);
                n += 1;
            }
        }
        (v, n)
    }};
}

/// The `n` bytes of the operand of ICM or CLM as one big-endian value,
/// one byte for a mask of 0. Fetched as L fetches its word
/// ([`Cpu::fetch_be`]), with a length the compiler knows: through a slice
/// of any length, the copy and the compare of a few bytes took about 60
/// of CLM's 185 host instructions.
#[inline(always)]
fn fetch_masked(c: &Cpu, mem: &MainStorage, addr: u32, n: usize) -> Exec<u64> {
    match n {
        0 | 1 => c.fetch_be::<1>(mem, addr),
        2 => c.fetch_be::<2>(mem, addr),
        3 => c.fetch_be::<3>(mem, addr),
        _ => c.fetch_be::<4>(mem, addr),
    }
}

/// CLM: the mask is the R3 field. Model choice: with mask 0, one byte is
/// fetched, and the condition code is 0. The selected bytes and the
/// operand are compared as unsigned integers of the same length, which
/// orders them as their bytes do, left to right.
#[inline(always)]
fn clm(c: &mut Cpu, mem: &MainStorage, i: Op) -> Exec {
    let (sel, n) = masked!(c.gpr[r1(i)], r2(i));
    let v = fetch_masked(c, mem, c.rs(i), n)?;
    c.psw.cc = if n == 0 { 0 } else { cc_compare(sel, v) };
    Ok(())
}

/// STCM. Model choice: with mask 0 nothing is stored or checked. The
/// selected bytes are stored as ST stores its word ([`Cpu::store_be`]).
#[inline(always)]
fn stcm(c: &mut Cpu, mem: &MainStorage, i: Op) -> Exec {
    let (sel, n) = masked!(c.gpr[r1(i)], r2(i));
    let addr = c.rs(i);
    match n {
        0 => Ok(()),
        1 => c.store_be::<1>(mem, addr, sel),
        2 => c.store_be::<2>(mem, addr, sel),
        3 => c.store_be::<3>(mem, addr, sel),
        _ => c.store_be::<4>(mem, addr, sel),
    }
}

/// ICM: cc 0 all inserted bits zero (or mask zero), 1 leftmost inserted
/// bit one, 2 otherwise. Model choice: with mask 0, one byte is fetched.
#[inline(always)]
fn icm(c: &mut Cpu, mem: &MainStorage, i: Op) -> Exec {
    let mask = r2(i);
    let n = mask.count_ones() as usize;
    let v = fetch_masked(c, mem, c.rs(i), n)?;
    let r1 = r1(i);
    let mut reg = c.gpr[r1];
    // The bytes of the operand, left to right, into the selected bytes of
    // the register, left to right.
    let mut k = n;
    for j in 0..4 {
        if mask & (8 >> j) != 0 {
            k -= 1;
            let shift = 24 - 8 * j;
            reg = (reg & !(0xFF << shift)) | (u32::from((v >> (8 * k)) as u8) << shift);
        }
    }
    // With mask 0 the register is not altered: no PER event (p. 4-20).
    if n != 0 {
        c.gpr[r1] = reg;
    }
    c.psw.cc = if n == 0 || v == 0 {
        0
    } else if (v >> (8 * n - 1)) & 1 != 0 {
        1
    } else {
        2
    };
    Ok(())
}

// -------------------------------------------------------------------
// Floating-point loads and stores
// -------------------------------------------------------------------

/// A floating-point register of a short or long operand: 0, 2, 4 or 6
/// (p. 9-2), or any of the sixteen with the basic floating-point
/// extensions, when control register 0 allows the additional ones
/// ([`Cpu::additional_register`]).
#[inline(always)]
fn fp(c: &Cpu, r: usize) -> Exec<usize> {
    if bfpe::additional(r) {
        c.additional_register()?;
    }
    Ok(r)
}

/// LDR
#[inline(always)]
fn ldr(c: &mut Cpu, _: &MainStorage, i: Op) -> Exec {
    let (r1, r2) = (r1(i), r2(i));
    if bfpe::additional(r1 | r2) {
        c.additional_register()?;
    }
    c.set_fp_reg(r1, c.fp_reg(r2));
    Ok(())
}

/// LER: the left halves; the right half of R1 is unchanged.
#[inline(always)]
fn ler(c: &mut Cpu, _: &MainStorage, i: Op) -> Exec {
    let (r1, r2) = (r1(i), r2(i));
    if bfpe::additional(r1 | r2) {
        c.additional_register()?;
    }
    c.set_fp_reg(
        r1,
        (c.fp_reg(r1) & 0xFFFF_FFFF) | (c.fp_reg(r2) & !0xFFFF_FFFF),
    );
    Ok(())
}

/// STD
#[inline(always)]
fn std(c: &mut Cpu, mem: &MainStorage, i: Op) -> Exec {
    let r1 = fp(c, r1(i))?;
    c.store_be::<8>(mem, c.rx(i), c.fp_reg(r1))
}

/// LD
#[inline(always)]
fn ld(c: &mut Cpu, mem: &MainStorage, i: Op) -> Exec {
    let r1 = fp(c, r1(i))?;
    let v = c.fetch_be::<8>(mem, c.rx(i))?;
    c.set_fp_reg(r1, v);
    Ok(())
}

/// STE
#[inline(always)]
fn ste(c: &mut Cpu, mem: &MainStorage, i: Op) -> Exec {
    let r1 = fp(c, r1(i))?;
    c.store_be::<4>(mem, c.rx(i), c.fp_reg(r1) >> 32)
}

/// LE: the left half; the right half is unchanged.
#[inline(always)]
fn le(c: &mut Cpu, mem: &MainStorage, i: Op) -> Exec {
    let r1 = fp(c, r1(i))?;
    let v = c.fetch_be::<4>(mem, c.rx(i))?;
    c.set_fp_reg(r1, (c.fp_reg(r1) & 0xFFFF_FFFF) | v << 32);
    Ok(())
}

// -------------------------------------------------------------------
// SS format
// -------------------------------------------------------------------

/// TR: with the first operand and the whole table in one block each that
/// the access cache has, in storage, byte by byte left to right.
#[inline(always)]
fn tr(c: &mut Cpu, mem: &MainStorage, i: Op) -> Exec {
    let len = u32::from(i2(i)) + 1;
    let (a1, a2) = (c.ss1(i), c.ss2(i));
    if in_block(a1, len)
        && in_block(a2, 256)
        && let (Some(d), Some(t)) = (c.acache.get(a1, true), c.acache.get(a2, false))
    {
        let _ = mem.translate_forward(d, t, u64::from(len));
        c.per_stored.set(true);
        return Ok(());
    }
    c.storage_storage(mem, 0xDC, len, a1, a2)
}

/// TRT: with the first operand and the whole table in one block each that
/// the access cache has, in storage, up to the first byte whose table byte
/// is not zero.
#[inline(always)]
fn trt(c: &mut Cpu, mem: &MainStorage, i: Op) -> Exec {
    let len = u32::from(i2(i)) + 1;
    let (a1, a2) = (c.ss1(i), c.ss2(i));
    if in_block(a1, len)
        && in_block(a2, 256)
        && let (Some(s), Some(t)) = (c.acache.get(a1, false), c.acache.get(a2, false))
    {
        c.psw.cc = match mem.translate_test(s, t, u64::from(len)) {
            Ok(Some((k, fb))) => {
                let addr = a1.wrapping_add(k as u32) & ADDR_MASK;
                c.gpr[1] = (c.gpr[1] & 0xFF00_0000) | addr;
                c.gpr[2] = (c.gpr[2] & 0xFFFF_FF00) | u32::from(fb);
                if k as u32 + 1 == len { 2 } else { 1 }
            }
            _ => 0,
        };
        return Ok(());
    }
    c.storage_storage(mem, 0xDD, len, a1, a2)
}

/// Whether an operand of `len` bytes at `addr` lies in one 2K block.
#[inline(always)]
fn in_block(addr: u32, len: u32) -> bool {
    (addr & 0x7FF) + len <= 0x800
}

/// MVC: with operands in one block each that the access cache has, from
/// storage to storage, as byte by byte left to right.
#[inline(always)]
fn mvc(c: &mut Cpu, mem: &MainStorage, i: Op) -> Exec {
    let len = u32::from(i2(i)) + 1;
    let (a1, a2) = (c.ss1(i), c.ss2(i));
    if in_block(a1, len)
        && in_block(a2, len)
        && let (Some(s), Some(d)) = (c.acache.get(a2, false), c.acache.get(a1, true))
    {
        let _ = mem.copy_forward(d, s, u64::from(len));
        c.per_stored.set(true);
        return Ok(());
    }
    c.storage_storage(mem, 0xD2, len, a1, a2)
}

/// NC, OC, XC, MVN and MVZ: with operands in one block each that the
/// access cache has, from storage to storage, as byte by byte left to
/// right; NC, OC and XC set the condition code. `f` is the operation on
/// each byte, done on the bytes of a doubleword at once.
#[inline(always)]
fn combine(c: &mut Cpu, mem: &MainStorage, i: Op, opcode: u8, f: impl Fn(u64, u64) -> u64) -> Exec {
    let len = u32::from(i2(i)) + 1;
    let (a1, a2) = (c.ss1(i), c.ss2(i));
    if in_block(a1, len)
        && in_block(a2, len)
        && let (Some(s), Some(d)) = (c.acache.get(a2, false), c.acache.get(a1, true))
    {
        let nonzero = mem
            .combine_forward(d, s, u64::from(len), f)
            .unwrap_or(false);
        c.per_stored.set(true);
        if matches!(opcode, 0xD4 | 0xD6 | 0xD7) {
            c.psw.cc = u8::from(nonzero);
        }
        return Ok(());
    }
    c.storage_storage(mem, opcode, len, a1, a2)
}

/// The zones of the bytes of a doubleword, and their numerics.
const ZONES: u64 = 0xF0F0_F0F0_F0F0_F0F0;
const NUMERICS: u64 = !ZONES;

/// MVN
#[inline(always)]
fn mvn(c: &mut Cpu, mem: &MainStorage, i: Op) -> Exec {
    combine(c, mem, i, 0xD1, |b1, b2| (b1 & ZONES) | (b2 & NUMERICS))
}

/// MVZ
#[inline(always)]
fn mvz(c: &mut Cpu, mem: &MainStorage, i: Op) -> Exec {
    combine(c, mem, i, 0xD3, |b1, b2| (b1 & NUMERICS) | (b2 & ZONES))
}

/// NC
#[inline(always)]
fn nc(c: &mut Cpu, mem: &MainStorage, i: Op) -> Exec {
    combine(c, mem, i, 0xD4, |b1, b2| b1 & b2)
}

/// OC
#[inline(always)]
fn oc(c: &mut Cpu, mem: &MainStorage, i: Op) -> Exec {
    combine(c, mem, i, 0xD6, |b1, b2| b1 | b2)
}

/// XC
#[inline(always)]
fn xc(c: &mut Cpu, mem: &MainStorage, i: Op) -> Exec {
    combine(c, mem, i, 0xD7, |b1, b2| b1 ^ b2)
}

/// CLC: with operands in one block each that the access cache has, the
/// bytes in storage up to the first that differ.
#[inline(always)]
fn clc(c: &mut Cpu, mem: &MainStorage, i: Op) -> Exec {
    let len = u32::from(i2(i)) + 1;
    let (a1, a2) = (c.ss1(i), c.ss2(i));
    if in_block(a1, len)
        && in_block(a2, len)
        && let (Some(x), Some(y)) = (c.acache.get(a1, false), c.acache.get(a2, false))
    {
        c.psw.cc = match mem.compare(x, y, u64::from(len)) {
            Ok(std::cmp::Ordering::Less) => 1,
            Ok(std::cmp::Ordering::Greater) => 2,
            _ => 0,
        };
        return Ok(());
    }
    c.storage_storage(mem, 0xD5, len, a1, a2)
}

/// The handlers by opcode, [`HANDLERS`], and [`STEPPERS`]: the same, each
/// beginning with the update of the PSW that precedes the execution of an
/// instruction, the ILC and the address of the next sequential
/// instruction, by the length of its format. As the length is a constant
/// of each, the next instruction address does not wait for the length to
/// be read from the text; and as it is computed from the address given
/// and returned, it does not wait for the PSW of the instruction before
/// either. After an instruction that may branch ([`BRANCHES`]) the address
/// is that of the PSW, by [`Cpu::branched`]. The handler is part of its
/// stepper (the handlers are inlined), which returns after it. [`FORMATS`]
/// has the format in which each takes its fields. The handlers after
/// `@by_opcode` are one for several instructions, and get the opcode.
macro_rules! handlers {
    (
        $($op:literal => $h:ident: $f:ident,)*
        @by_opcode $($gop:literal => $g:ident: $gf:ident,)*
    ) => {
        /// The handlers by opcode.
        pub(crate) static HANDLERS: [Option<Handler>; 256] = {
            let mut t: [Option<Handler>; 256] = [None; 256];
            $(t[$op] = Some($h);)*
            $(t[$gop] = Some($g::<{ $gop }>);)*
            t
        };

        /// The handlers by opcode, with the update of the PSW before the
        /// execution.
        pub(crate) static STEPPERS: [Option<Stepper>; 256] = {
            let mut t: [Option<Stepper>; 256] = [None; 256];
            $(t[$op] = Some(stepper!($op, $h));)*
            $(t[$gop] = Some(stepper!($gop, $g::<{ $gop }>));)*
            let mut k = 0;
            while k < COMMON.len() {
                t[COMMON[k].0] = Some(COMMON[k].1);
                k += 1;
            }
            t
        };

        /// The formats of the instructions with handlers, by opcode.
        static FORMATS: [Format; 256] = {
            let mut t = [Format::Rr; 256];
            $(t[$op] = Format::$f;)*
            $(t[$gop] = Format::$gf;)*
            t
        };
    };
}

/// The stepper of the handler `$h` of the opcode `$op`.
macro_rules! stepper {
    ($op:literal, $h:expr) => {{
        fn step(c: &mut Cpu, mem: &MainStorage, i: Op, ia: u32) -> u32 {
            crate::stats::count_op($op as u8, 0);
            const LEN: u32 = [2, 4, 4, 6][$op >> 6];
            let next = (ia + LEN) & ADDR_MASK;
            c.psw.ilc = (LEN / 2) as u8;
            c.psw.address = next;
            // Where an instruction that may branch went the last time:
            // looked up before it executes (Cpu::branched).
            let last = if BRANCHES[$op] {
                c.icache.target(ia)
            } else {
                0
            };
            match $h(c, mem, i) {
                Ok(()) if BRANCHES[$op] => c.branched(ia, next, last),
                Ok(()) => next,
                Err(stop) => c.stopped(stop),
            }
        }
        step
    }};
}

/// The steppers of the instructions that a system executes most, each a
/// function with a name, and [`dispatch`], which calls a stepper: one of
/// these by a call of its own after a comparison of its address, any
/// other through the pointer. The host predicts the comparisons as
/// conditional branches, and the one call through a pointer goes to
/// fewer places. [`named`] tells whether a stepper is one of them: the
/// instruction cache marks what it keeps of such an instruction, and a
/// run looks at the mark first, so that any other instruction costs one
/// branch before its call. A comparison that fails for the stepper it
/// names (two addresses for one function) only takes the call through
/// the pointer.
macro_rules! common {
    ($($name:ident = $op:literal, $h:ident;)*) => {
        $(
            fn $name(c: &mut Cpu, mem: &MainStorage, i: Op, ia: u32) -> u32 {
                (stepper!($op, $h))(c, mem, i, ia)
            }
        )*

        /// The steppers with a name, by opcode.
        const COMMON: &[(usize, Stepper)] = &[$(($op, $name as Stepper),)*];

        /// Whether the stepper `h` is one with a name.
        pub(crate) fn named(h: Stepper) -> bool {
            $(std::ptr::fn_addr_eq(h, $name as Stepper) ||)* false
        }

        /// Calls the stepper `h`, which is one with a name or not
        /// ([`named`]).
        #[inline(always)]
        pub(crate) fn dispatch(
            named: bool,
            h: Stepper,
            c: &mut Cpu,
            mem: &MainStorage,
            i: Op,
            ia: u32,
        ) -> u32 {
            if named {
                $(
                    if std::ptr::fn_addr_eq(h, $name as Stepper) {
                        return $name(c, mem, i, ia);
                    }
                )*
            }
            h(c, mem, i, ia)
        }
    };
}

common! {
    step_bc = 0x47, bc;
    step_l = 0x58, l;
    step_tm = 0x91, tm;
    step_st = 0x50, st;
    step_lr = 0x18, lr;
    step_la = 0x41, la;
    step_bcr = 0x07, bcr;
    step_cli = 0x95, cli;
}

/// The opcodes of the handlers that may branch: BALR, BCTR, BCR, BASR,
/// BAL, BCT, BC, BAS, BXH and BXLE. No other handler changes the
/// instruction address (a test executes each in steps and in a run).
const BRANCHES: [bool; 256] = {
    let mut t = [false; 256];
    let ops = [0x05, 0x06, 0x07, 0x0D, 0x45, 0x46, 0x47, 0x4D, 0x86, 0x87];
    let mut k = 0;
    while k < ops.len() {
        t[ops[k]] = true;
        k += 1;
    }
    t
};

handlers! {
    0x04 => spm: Rr,
    0x05 => balr: Rr,
    0x06 => bctr: Rr,
    0x07 => bcr: Rr,
    0x0D => basr: Rr,
    0x0E => mvcl: Rr,
    0x0F => clcl: Rr,
    0x10 => lpr: Rr,
    0x11 => lnr: Rr,
    0x12 => ltr: Rr,
    0x13 => lcr: Rr,
    0x14 => nr: Rr,
    0x15 => clr: Rr,
    0x16 => or: Rr,
    0x17 => xr: Rr,
    0x18 => lr: Rr,
    0x19 => cr: Rr,
    0x1A => ar: Rr,
    0x1B => sr: Rr,
    0x1C => mr: Rr,
    0x1D => dr: Rr,
    0x1E => alr: Rr,
    0x1F => slr: Rr,
    0x28 => ldr: Rr,
    0x38 => ler: Rr,
    0x40 => sth: Rx,
    0x41 => la: Rx,
    0x42 => stc: Rx,
    0x43 => ic: Rx,
    0x45 => bal: Rx,
    0x46 => bct: Rx,
    0x47 => bc: Rx,
    0x48 => lh: Rx,
    0x49 => ch: Rx,
    0x4A => ah: Rx,
    0x4B => sh: Rx,
    0x4C => mh: Rx,
    0x4D => bas: Rx,
    0x4E => cvd: Rx,
    0x4F => cvb: Rx,
    0x50 => st: Rx,
    0x54 => n: Rx,
    0x55 => cl: Rx,
    0x56 => o: Rx,
    0x57 => x: Rx,
    0x58 => l: Rx,
    0x59 => compare: Rx,
    0x5A => a: Rx,
    0x5B => s: Rx,
    0x5C => m: Rx,
    0x5D => d: Rx,
    0x5E => al: Rx,
    0x5F => sl: Rx,
    0x60 => std: Rx,
    0x68 => ld: Rx,
    0x70 => ste: Rx,
    0x78 => le: Rx,
    0x86 => bxh: Rs,
    0x87 => bxle: Rs,
    0x88 => srl: Rs,
    0x89 => sll: Rs,
    0x8A => sra: Rs,
    0x8B => sla: Rs,
    0x8C => srdl: Rs,
    0x8D => sldl: Rs,
    0x8E => srda: Rs,
    0x8F => slda: Rs,
    0x90 => stm: Rs,
    0x98 => lm: Rs,
    0x91 => tm: Si,
    0x92 => mvi: Si,
    0x93 => ts: Si,
    0x94 => ni: Si,
    0x95 => cli: Si,
    0x96 => oi: Si,
    0x97 => xi: Si,
    0xAF => mc: Si,
    0xBA => cs: Rs,
    0xBB => cds: Rs,
    0xBD => clm: Rs,
    0xBE => stcm: Rs,
    0xBF => icm: Rs,
    0xD1 => mvn: SsL,
    0xD2 => mvc: SsL,
    0xD3 => mvz: SsL,
    0xD4 => nc: SsL,
    0xD5 => clc: SsL,
    0xD6 => oc: SsL,
    0xD7 => xc: SsL,
    0xDC => tr: SsL,
    0xDD => trt: SsL,
    @by_opcode
    0x20 => float_rr: Rr,
    0x21 => float_rr: Rr,
    0x22 => float_rr: Rr,
    0x23 => float_rr: Rr,
    0x24 => float_rr: Rr,
    0x25 => float_rr: Rr,
    0x26 => float_rr: Rr,
    0x27 => float_rr: Rr,
    0x29 => float_rr: Rr,
    0x2A => float_rr: Rr,
    0x2B => float_rr: Rr,
    0x2C => float_rr: Rr,
    0x2D => float_rr: Rr,
    0x2E => float_rr: Rr,
    0x2F => float_rr: Rr,
    0x30 => float_rr: Rr,
    0x31 => float_rr: Rr,
    0x32 => float_rr: Rr,
    0x33 => float_rr: Rr,
    0x34 => float_rr: Rr,
    0x35 => float_rr: Rr,
    0x36 => float_rr: Rr,
    0x37 => float_rr: Rr,
    0x39 => float_rr: Rr,
    0x3A => float_rr: Rr,
    0x3B => float_rr: Rr,
    0x3C => float_rr: Rr,
    0x3D => float_rr: Rr,
    0x3E => float_rr: Rr,
    0x3F => float_rr: Rr,
    0x67 => float_rx: Rx,
    0x69 => float_rx: Rx,
    0x6A => float_rx: Rx,
    0x6B => float_rx: Rx,
    0x6C => float_rx: Rx,
    0x6D => float_rx: Rx,
    0x6E => float_rx: Rx,
    0x6F => float_rx: Rx,
    0x79 => float_rx: Rx,
    0x7A => float_rx: Rx,
    0x7B => float_rx: Rx,
    0x7C => float_rx: Rx,
    0x7D => float_rx: Rx,
    0x7E => float_rx: Rx,
    0x7F => float_rx: Rx,
}

/// The handler of the instruction of the text `insn`, if it has one of
/// its own, and its fields. The text is looked at beyond the opcode only
/// for an instruction with a handler.
#[inline]
pub(crate) fn handler(insn: &[u8; 6]) -> Option<(Handler, Op)> {
    let op = usize::from(insn[0]);
    let h = HANDLERS[op]?;
    let len = ferrite_isa::length(insn[0]) as u32;
    Some((h, Op::decode(FORMATS[op], Text::new(*insn, len))))
}

/// [`handler`], with the update of the PSW before the execution.
pub(crate) fn stepper(text: Text) -> Option<(Stepper, Op)> {
    let op = usize::from(text.byte(0));
    STEPPERS[op].map(|h| (h, Op::decode(FORMATS[op], text)))
}

/// What executes the instruction `text` in a run of instructions, with the
/// update of the PSW: its handler; [`Cpu::operation`] for the others that a
/// run executes ([`RUNNABLE`]); [`execute`] for EXECUTE; and for four
/// instructions of the supervisor what executes them in the supervisor
/// state ([`privileged`], [`stnsm`], [`spka`]). Those of the handlers that
/// serialize the CPU by steppers of their own ([`serializing_cs`] and the
/// others of `serializing!`). None for an instruction that a run executes
/// only as its last, as a step does, or with what it knows of itself
/// (STORE CLOCK).
pub(crate) fn runner(text: Text) -> Option<(Stepper, Op)> {
    let op = usize::from(text.byte(0));
    if serializes(&text.bytes()) {
        let h: Stepper = match op {
            0x07 => serializing_bcr,
            0x93 => serializing_ts,
            0xBA => serializing_cs,
            _ => serializing_cds,
        };
        return Some((h, Op::decode(FORMATS[op], text)));
    }
    stepper(text).or_else(|| {
        let other: Stepper = match op {
            0x44 => execute,
            0xAC => stnsm,
            0xB1 => privileged,
            0xB2 if text.byte(1) == 0x0A => spka,
            0xB2 if text.byte(1) == 0x0B => privileged,
            _ if RUNNABLE[op] => operate,
            _ => return None,
        };
        Some((other, Op(text.word())))
    })
}

/// Whether the instruction `insn`, one with a handler, serializes the CPU
/// (GA22-7000-10 p. 5-33): CS, CDS, TS, and BCR 15,0.
fn serializes(insn: &[u8; 6]) -> bool {
    matches!(insn[0], 0x93 | 0xBA | 0xBB) || insn[..2] == [0x07, 0xF0]
}

/// The steppers of the instructions that serialize the CPU in a run
/// ([`serializes`]), each its handler's stepper called by name, and the
/// run going on after them as [`serialized`] says.
macro_rules! serializing {
    ($($name:ident = $op:literal, $h:ident;)*) => {
        $(
            fn $name(c: &mut Cpu, mem: &MainStorage, i: Op, ia: u32) -> u32 {
                let next = (stepper!($op, $h))(c, mem, i, ia);
                if next == STOPPED {
                    return next;
                }
                serialized(c, mem, next)
            }
        )*
    };
}

/// Where a run goes on after an instruction that serialized the CPU in
/// it, `next` the address of the next instruction. The serialization
/// discards the instructions the CPU fetched ahead (p. 5-27): with other
/// CPUs, the run fetches its next instruction with the storage keys of
/// now where one of them set a key since the run entered its block
/// ([`Stop::Serialized`], D127); where none did, its block is as it would
/// be fetched now, and the run goes on in it at `next`. The stop is
/// nothing but that renewal: the run's look at the other CPUs, for a
/// signal or an interruption, comes after the same count of
/// instructions either way. Alone, no other CPU sets a key while the CPU
/// runs.
#[inline(always)]
fn serialized(c: &Cpu, mem: &MainStorage, next: u32) -> u32 {
    if c.config.cpus() == 1 || c.run_keys.get() == mem.key_generation() {
        return next;
    }
    c.stopped(Stop::Serialized)
}

serializing! {
    serializing_bcr = 0x07, bcr;
    serializing_ts = 0x93, ts;
    serializing_cs = 0xBA, cs;
    serializing_cds = 0xBB, cds;
}

/// EXECUTE in a run, its [`Op`] its text: of an instruction that a run
/// executes; with another target (EXECUTE too), or where the target
/// cannot be fetched, it is left as it is ([`Stop::NotInRun`]) for the
/// run to execute as a step does, which has the exception or what the
/// target changes. A target with a handler is fetched once, here, modified
/// and executed by its handler, as [`Cpu::operation`] does it for the
/// step (GA22-7000-10, "Execute", p. 7-19): the instruction address and
/// the ILC are those of EXECUTE while the target executes.
fn execute(c: &mut Cpu, mem: &MainStorage, i: Op, ia: u32) -> u32 {
    let text = Text::from_word(i.0);
    let b = text.bytes();
    let (r1, x2, b2) = (
        usize::from(b[1] >> 4),
        usize::from(b[1] & 0xF),
        usize::from(b[2] >> 4),
    );
    let addr = c.effective(x2, b2, u32::from(b[2] & 0xF) << 8 | u32::from(b[3]));
    let Ok((mut target, len)) = c.fetch_target(mem, addr) else {
        return c.stopped(Stop::NotInRun);
    };
    let op = usize::from(target[0]);
    let Some(handler) = HANDLERS[op] else {
        // Without a handler of its own: by the general operation, if a
        // run executes it at all (EXECUTE is not among those).
        if !RUNNABLE[op] {
            return c.stopped(Stop::NotInRun);
        }
        return operate(c, mem, i, ia);
    };
    crate::stats::count_op(0x44, b[1]);
    crate::stats::count_insn(&target);
    if r1 != 0 {
        target[1] |= c.gpr[r1] as u8;
    }
    c.psw.ilc = 2;
    c.psw.address = (ia + 4) & ADDR_MASK;
    match handler(c, mem, Op::decode(FORMATS[op], Text::new(target, len))) {
        Ok(()) => {
            // Model choice: after the target completes, the
            // (unarchitected) ILC of the current PSW is the target's, as
            // on the oracle.
            c.psw.ilc = (len / 2) as u8;
            // A target that serializes the CPU, as by its handler in a run
            // ([`serializing!`]).
            if serializes(&target) {
                return serialized(c, mem, c.psw.address);
            }
            c.psw.address
        }
        Err(stop) => c.stopped(stop),
    }
}

/// LOAD REAL ADDRESS and INSERT PSW KEY in a run, their [`Op`] their
/// text. They are privileged, so they have no handler ([`HANDLERS`]) and
/// are not among the instructions that a run executes whatever the state
/// ([`RUNNABLE`]); in the supervisor state a run executes them and goes
/// on, as they change nothing that a run goes by. In the problem state
/// they are left as they are ([`Stop::NotInRun`]) for the run to execute
/// as a step does: that has the exception, the authority that INSERT PSW
/// KEY may have there, or what an assist does in their place.
fn privileged(c: &mut Cpu, mem: &MainStorage, i: Op, ia: u32) -> u32 {
    if c.psw.problem {
        return c.stopped(Stop::NotInRun);
    }
    operate(c, mem, i, ia)
}

/// STORE THEN AND SYSTEM MASK in a run, as [`privileged`]: it takes bits
/// of the system mask away, which makes no interruption due and puts no
/// PER event in effect. Where it would turn DAT off, it is left for the
/// end of the run too, as what the run fetches and accesses by would
/// change.
fn stnsm(c: &mut Cpu, mem: &MainStorage, i: Op, ia: u32) -> u32 {
    let and = Text::from_word(i.0).byte(1);
    if c.psw.problem || (c.psw.dat() && and & crate::Psw::EC_DAT == 0) {
        return c.stopped(Stop::NotInRun);
    }
    operate(c, mem, i, ia)
}

/// SET PSW KEY FROM ADDRESS in a run, as [`privileged`]. The key is part of what
/// operands are accessed by and of what instructions are fetched by:
/// where it changed, the access cache gets the context that is now, and
/// the run enters its block anew ([`Stop::NewContext`]).
fn spka(c: &mut Cpu, mem: &MainStorage, i: Op, ia: u32) -> u32 {
    if c.psw.problem {
        return c.stopped(Stop::NotInRun);
    }
    let key = c.psw.key;
    let next = operate(c, mem, i, ia);
    if c.psw.key == key {
        return next;
    }
    c.acache.enable(mem, &c.access_context(mem));
    c.stopped(Stop::NewContext)
}

/// In the place of a handler, for an instruction that has none.
pub(crate) fn unhandled(_: &mut Cpu, _: &MainStorage, _: Op, _: u32) -> u32 {
    unreachable!("an instruction without a handler")
}

/// An instruction of a run without a handler of its own: its [`Op`] is its
/// text.
fn operate(c: &mut Cpu, mem: &MainStorage, i: Op, ia: u32) -> u32 {
    match c.run_operation(mem, Text::from_word(i.0), ia) {
        Ok(()) => c.psw.address,
        Err(stop) => c.stopped(stop),
    }
}

/// The opcodes of the instructions without a handler of their own that a
/// run of instructions executes ([`Cpu::operation`]) instead of ending:
/// like the handlers, they change no mask, key, control register, prefix
/// or address space, read neither the clock nor the timers, and cause no
/// interruption but a program interruption. Excluded among the instructions
/// that are not privileged: SVC, EXECUTE (its target may be any
/// instruction), STORE CLOCK and those of the dual-address-space facility.
/// Each is still checked for its facility and privilege by
/// [`Cpu::operation`].
pub(crate) static RUNNABLE: [bool; 256] = {
    let mut t = [false; 256];
    let ops: &[u8] = &[
        // ED, EDMK, MVCIN
        0xDE, 0xDF, 0xE8, //
        // SRP, MVO, PACK, UNPK, ZAP, CP, AP, SP, MP, DP
        0xF0, 0xF1, 0xF2, 0xF3, 0xF8, 0xF9, 0xFA, 0xFB, 0xFC, 0xFD,
    ];
    let mut k = 0;
    while k < ops.len() {
        t[ops[k] as usize] = true;
        k += 1;
    }
    t
};

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Psw, Reset, RunState, Step};
    use ferrite_isa::S370_TABLES;

    /// A zero in a base or index field means that no register takes part
    /// in the address (GA22-7000-10, "Address Generation"), whatever
    /// general register 0 holds: in steps and in a run.
    #[test]
    fn register_0_is_neither_base_nor_index() {
        for run in [false, true] {
            let mem = MainStorage::new(64 * 1024);
            let program = [
                0x41, 0x10, 0x01, 0x23, // LA  1,X'123'
                0x41, 0x20, 0x31, 0x23, // LA  2,X'123'(0,3)
                0x41, 0x43, 0x01, 0x23, // LA  4,X'123'(3,0)
                0x41, 0x53, 0x31, 0x23, // LA  5,X'123'(3,3)
                0x89, 0x60, 0x00, 0x04, // SLL 6,4(0)
                0x92, 0xC1, 0x08, 0x00, // MVI X'800'(0),C'A'
                0xD2, 0x00, 0x08, 0x01, 0x08, 0x00, // MVC X'801'(1,0),X'800'(0)
            ];
            mem.write(0x1000, &program).unwrap();
            let mut cpu = Cpu::new();
            cpu.reset(Reset::InitialCpu);
            cpu.state = RunState::Operating;
            cpu.psw = Psw::from_bytes([0, 0, 0, 0, 0, 0, 0x10, 0x00]);
            cpu.gpr[0] = 0x0000_400F;
            cpu.gpr[3] = 0x1000;
            cpu.gpr[6] = 1;
            if run {
                assert_eq!(cpu.run(&mem, 7), (7, Step::Executed));
            } else {
                for _ in 0..7 {
                    assert_eq!(cpu.step(&mem), Step::Executed);
                }
            }
            assert_eq!(cpu.gpr[1], 0x123, "{run}");
            assert_eq!(cpu.gpr[2], 0x1123, "{run}");
            assert_eq!(cpu.gpr[4], 0x1123, "{run}");
            assert_eq!(cpu.gpr[5], 0x2123, "{run}");
            assert_eq!(cpu.gpr[6], 0x10, "{run}");
            assert_eq!(mem.read_u16(0x800).unwrap(), 0xC1C1, "{run}");
        }
    }

    /// CS and CDS (GA22-7000-10 pp. 7-12, 7-13), in steps and in a run.
    /// Operands equal: the third is stored, condition code 0. Unequal: the
    /// second is loaded into the first, condition code 1, and the
    /// location counts as stored into (the change bit; model choice).
    /// An operand not on its boundary, or an odd register of CDS, is a
    /// specification exception; a location protected against stores a
    /// protection exception, also where nothing would be changed.
    #[test]
    fn compare_and_swap() {
        use crate::ProgramException as P;
        use ferrite_mem::StorageKey;

        for run in [false, true] {
            // R12 the base of the operand at X'2008'; R1 and R2 for CS,
            // R2-R3 and R4-R5 for CDS.
            let machine = |program: [u8; 4], operand: u64| {
                let mem = MainStorage::new(64 * 1024);
                mem.write(0x1000, &program).unwrap();
                mem.write(0x2008, &operand.to_be_bytes()).unwrap();
                let mut cpu = Cpu::new();
                cpu.reset(Reset::InitialCpu);
                cpu.state = RunState::Operating;
                cpu.psw = Psw::from_bytes([0, 0, 0, 0, 0, 0, 0x10, 0x00]);
                cpu.gpr[12] = 0x2000;
                (cpu.gpr[1], cpu.gpr[2], cpu.gpr[3]) = (0x1122_3344, 0x1122_3344, 0x5566_7788);
                (cpu.gpr[4], cpu.gpr[5]) = (0xAABB_CCDD, 0xEEFF_0011);
                (cpu, mem)
            };
            let one = |cpu: &mut Cpu, mem: &MainStorage| {
                if run {
                    cpu.run(mem, 1).1
                } else {
                    cpu.step(mem)
                }
            };
            let changed = |mem: &MainStorage| mem.key(0x2008).unwrap().changed();
            let (cs, cds) = ([0xBA, 0x12, 0xC0, 0x08], [0xBB, 0x24, 0xC0, 0x08]);

            // CS 1,2,8(12), equal: R2 stored.
            let (mut cpu, mem) = machine(cs, 0x1122_3344_0000_0000);
            cpu.gpr[2] = 0xAABB_CCDD;
            assert_eq!(one(&mut cpu, &mem), Step::Executed, "{run}");
            assert_eq!((cpu.psw.cc, cpu.gpr[1]), (0, 0x1122_3344), "{run}");
            assert_eq!(mem.read_u32(0x2008).unwrap(), 0xAABB_CCDD, "{run}");
            assert!(changed(&mem), "{run}");
            // Unequal: R1 loaded, R2 and storage as they were.
            let (mut cpu, mem) = machine(cs, 0x1122_3345_0000_0000);
            cpu.gpr[2] = 0xAABB_CCDD;
            assert_eq!(one(&mut cpu, &mem), Step::Executed, "{run}");
            assert_eq!(
                (cpu.psw.cc, cpu.gpr[1], cpu.gpr[2]),
                (1, 0x1122_3345, 0xAABB_CCDD),
                "{run}"
            );
            assert_eq!(mem.read_u32(0x2008).unwrap(), 0x1122_3345, "{run}");
            assert!(changed(&mem), "{run}");

            // CDS 2,4,8(12), equal: R4-R5 stored.
            let (mut cpu, mem) = machine(cds, 0x1122_3344_5566_7788);
            assert_eq!(one(&mut cpu, &mem), Step::Executed, "{run}");
            assert_eq!(
                (cpu.psw.cc, cpu.gpr[2], cpu.gpr[3]),
                (0, 0x1122_3344, 0x5566_7788),
                "{run}"
            );
            assert_eq!(
                mem.read_be::<8>(0x2008).unwrap(),
                0xAABB_CCDD_EEFF_0011,
                "{run}"
            );
            assert!(changed(&mem), "{run}");
            // Unequal in the low word only: R2-R3 loaded.
            let (mut cpu, mem) = machine(cds, 0x1122_3344_5566_7789);
            assert_eq!(one(&mut cpu, &mem), Step::Executed, "{run}");
            assert_eq!(
                (cpu.psw.cc, cpu.gpr[2], cpu.gpr[3]),
                (1, 0x1122_3344, 0x5566_7789),
                "{run}"
            );
            assert_eq!(
                (cpu.gpr[4], cpu.gpr[5]),
                (0xAABB_CCDD, 0xEEFF_0011),
                "{run}"
            );
            assert_eq!(
                mem.read_be::<8>(0x2008).unwrap(),
                0x1122_3344_5566_7789,
                "{run}"
            );
            assert!(changed(&mem), "{run}");
            // Unequal in the high word: both loaded.
            let (mut cpu, mem) = machine(cds, 0x0102_0304_0506_0708);
            assert_eq!(one(&mut cpu, &mem), Step::Executed, "{run}");
            assert_eq!(
                (cpu.psw.cc, cpu.gpr[2], cpu.gpr[3]),
                (1, 0x0102_0304, 0x0506_0708),
                "{run}"
            );

            // Not on the boundary; odd registers.
            for program in [
                [0xBA, 0x12, 0xC0, 0x0A], // CS  1,2,10(12)
                [0xBB, 0x24, 0xC0, 0x0C], // CDS 2,4,12(12)
                [0xBB, 0x34, 0xC0, 0x08], // CDS 3,4,8(12)
                [0xBB, 0x25, 0xC0, 0x08], // CDS 2,5,8(12)
            ] {
                let (mut cpu, mem) = machine(program, 0x1122_3344_5566_7788);
                assert_eq!(
                    one(&mut cpu, &mem),
                    Step::ProgramInterruption(P::Specification),
                    "{run} {program:02X?}"
                );
                assert_eq!(
                    mem.read_be::<8>(0x2008).unwrap(),
                    0x1122_3344_5566_7788,
                    "{run}"
                );
                assert!(!changed(&mem), "{run}");
            }

            // PSW key 1, storage key 2 without fetch protection: fetched,
            // not stored; equal or not.
            for (program, operand) in [
                (cs, 0x1122_3344_0000_0000),
                (cs, 0x1122_3345_0000_0000),
                (cds, 0x1122_3344_5566_7788),
                (cds, 0x1122_3344_5566_7789),
            ] {
                let (mut cpu, mem) = machine(program, operand);
                cpu.psw.key = 1;
                mem.set_key(0x2000, StorageKey::from_byte(0x20)).unwrap();
                assert_eq!(
                    one(&mut cpu, &mem),
                    Step::ProgramInterruption(P::Protection),
                    "{run} {program:02X?}"
                );
                assert_eq!(mem.read_be::<8>(0x2008).unwrap(), operand, "{run}");
                assert_eq!(
                    (cpu.gpr[1], cpu.gpr[3]),
                    (0x1122_3344, 0x5566_7788),
                    "{run}"
                );
                assert!(!changed(&mem), "{run}");
            }
        }
    }

    #[test]
    fn runnable_instructions_are_not_privileged() {
        for op in (0..=255u8).filter(|&op| RUNNABLE[usize::from(op)]) {
            assert!(
                HANDLERS[usize::from(op)].is_none(),
                "{op:02X} has a handler"
            );
            let e = S370_TABLES
                .lookup(op, 0)
                .unwrap_or_else(|| panic!("{op:02X} is no S/370 instruction"));
            assert!(
                !e.privileged && !e.semiprivileged,
                "{op:02X} {}",
                e.mnemonic
            );
            assert!(
                !["direct-control", "dual-address-space"].contains(&e.facility.id),
                "{op:02X} {}",
                e.mnemonic
            );
        }
    }

    /// Each instruction with a handler and the instruction after it, in
    /// two steps and in a run of two: the same registers, PSW and storage.
    /// After one that branches, the instruction after it is the one at
    /// the branch address: a run takes its address from what the handler
    /// returns, which is that of the PSW.
    #[test]
    fn handlers_in_steps_and_in_a_run() {
        let machine = |op: u8| {
            let mem = MainStorage::new(64 * 1024);
            // R1 (or a mask) 4; R2, X2 or R3 5; B2 or B1 3 without a
            // displacement; B2 of SS 3. The second operand of RX and the
            // branch address of RX are at X'1200', the branch address of RR
            // at X'800', the operands and branch addresses of RS, SI and SS
            // at X'A00'. LA 9,2 there, LA 9,1 after the instruction.
            let len = ferrite_isa::length(op);
            mem.write(0x1000, &[op, 0x45, 0x30, 0x00, 0x30, 0x00][..len])
                .unwrap();
            mem.write(0x1000 + len as u64, &[0x41, 0x90, 0x00, 0x01])
                .unwrap();
            for at in [0x800, 0xA00, 0x1200] {
                mem.write(at, &[0x41, 0x90, 0x00, 0x02]).unwrap();
            }
            let mut c = Cpu::new();
            c.reset(Reset::InitialCpu);
            c.state = RunState::Operating;
            // Condition code 1, for the mask 4 of BC and BCR.
            c.psw = Psw::from_bytes([0, 0, 0, 0, 0x50, 0, 0x10, 0x00]);
            for r in 0..16 {
                c.gpr[r] = 0x0101_0101 * r as u32;
            }
            c.gpr[3] = 0xA00;
            // An index below the limit for BXLE, above it for BXH.
            c.gpr[4] = if op == 0x87 { 0xFFFF_FF00 } else { 0x600 };
            c.gpr[5] = 0x800;
            (c, mem)
        };
        for op in (0..=255u8).filter(|&op| HANDLERS[usize::from(op)].is_some()) {
            // As a run of two: a step, and another if that was executed.
            let (mut a, mem_a) = machine(op);
            let steps = match a.step(&mem_a) {
                Step::Executed => (2, a.step(&mem_a)),
                other => (1, other),
            };
            let (mut b, mem_b) = machine(op);
            assert_eq!(b.run(&mem_b, 2), steps, "{op:02X}");
            assert_eq!(*a.gpr, *b.gpr, "{op:02X}: registers");
            assert_eq!(a.psw, b.psw, "{op:02X}: PSW");
            assert_eq!(a.fpr, b.fpr, "{op:02X}: floating-point registers");
            let (mut x, mut y) = (vec![0u8; 64 * 1024], vec![0u8; 64 * 1024]);
            mem_a.read(0, &mut x).unwrap();
            mem_b.read(0, &mut y).unwrap();
            assert!(x == y, "{op:02X}: storage");
            // Those that branch do, here.
            if BRANCHES[usize::from(op)] {
                assert_eq!(a.gpr[9], 2, "{op:02X} branches");
            }
        }
    }

    /// Each instruction with a handler that does not branch, three times
    /// in a row, with the access cache (which the second and the third
    /// use for the blocks of their operands) and without it (PER is in
    /// effect, for branches only, so that there is no event): the same
    /// registers, PSW and storage.
    #[test]
    fn handlers_with_and_without_the_access_cache() {
        let machine = |op: u8, per: bool| {
            let mem = MainStorage::new(64 * 1024);
            // The fields as in `handlers_in_steps_and_in_a_run`; some data
            // at the operands, which are in the blocks at X'800' and
            // X'1000'.
            let len = ferrite_isa::length(op);
            for k in 0..3 {
                mem.write(
                    0x1000 + (k * len) as u64,
                    &[op, 0x45, 0x30, 0x00, 0x30, 0x00][..len],
                )
                .unwrap();
            }
            let data: Vec<u8> = (0..0x100).map(|k| (k * 7 + 3) as u8).collect();
            mem.write(0xA00, &data).unwrap();
            mem.write(0x1200, &data).unwrap();
            let mut c = Cpu::new();
            c.reset(Reset::InitialCpu);
            c.state = RunState::Operating;
            // The EC mode with the PER mask, condition code 1.
            c.psw = Psw::from_bytes([0x40, 0x08, 0x10, 0, 0, 0, 0x10, 0x00]);
            c.cr[9] = if per { 0x8000_0000 } else { 0 };
            for r in 0..16 {
                c.gpr[r] = 0x0101_0101 * r as u32;
            }
            c.gpr[3] = 0xA00;
            c.gpr[4] = 0x600;
            c.gpr[5] = 0x800;
            (c, mem)
        };
        let handled = |op: &u8| HANDLERS[usize::from(*op)].is_some();
        for op in (0..=255u8).filter(handled) {
            if BRANCHES[usize::from(op)] {
                continue;
            }
            let (mut a, mem_a) = machine(op, false);
            let (mut b, mem_b) = machine(op, true);
            for k in 0..3 {
                assert_eq!(a.step(&mem_a), b.step(&mem_b), "{op:02X}: step {k}");
            }
            assert_eq!(*a.gpr, *b.gpr, "{op:02X}: registers");
            assert_eq!(a.psw, b.psw, "{op:02X}: PSW");
            assert_eq!(a.fpr, b.fpr, "{op:02X}: floating-point registers");
            let (mut x, mut y) = (vec![0u8; 64 * 1024], vec![0u8; 64 * 1024]);
            mem_a.read(0, &mut x).unwrap();
            mem_b.read(0, &mut y).unwrap();
            assert!(x == y, "{op:02X}: storage");
        }
    }

    /// STM of registers that wrap from 15 to 0, of one register and of
    /// all, in steps and in a run: the registers in their order. A first
    /// STM into the block makes the entry of the access cache, with which
    /// the second stores from the registers.
    #[test]
    fn store_multiple_registers() {
        for run in [false, true] {
            for (r1, r3) in [(14, 12), (2, 7), (5, 5), (0, 15), (15, 0), (9, 8)] {
                let mem = MainStorage::new(64 * 1024);
                let fields = (r1 << 4 | r3) as u8;
                mem.write(
                    0x1000,
                    &[0x90, fields, 0x02, 0x00, 0x90, fields, 0x01, 0x00],
                )
                .unwrap();
                mem.write(0xF0, &[0xEE; 0x60]).unwrap();
                let mut c = Cpu::new();
                c.reset(Reset::InitialCpu);
                c.state = RunState::Operating;
                c.psw = Psw::from_bytes([0, 0, 0, 0, 0, 0, 0x10, 0x00]);
                for r in 0..16 {
                    c.gpr[r] = 0xA0B0_C000 + r as u32;
                }
                if run {
                    assert_eq!(c.run(&mem, 2), (2, Step::Executed));
                } else {
                    assert_eq!(c.step(&mem), Step::Executed);
                    assert_eq!(c.step(&mem), Step::Executed);
                }
                let n = (r3 + 16 - r1) % 16 + 1;
                for k in 0..n {
                    assert_eq!(
                        mem.read_u32(0x100 + 4 * k as u64).unwrap(),
                        0xA0B0_C000 + ((r1 + k) % 16) as u32,
                        "STM {r1},{r3}: word {k}, {run}"
                    );
                }
                // Nothing before and after them.
                assert_eq!(mem.read_u32(0xFC).unwrap(), 0xEEEE_EEEE);
                if n < 16 {
                    assert_eq!(mem.read_u32(0x100 + 4 * n as u64).unwrap(), 0xEEEE_EEEE);
                }
            }
        }
    }

    /// A branch that goes to another address each time goes there, not
    /// where it went before, in a run.
    #[test]
    fn a_branch_to_changing_addresses() {
        let mem = MainStorage::new(64 * 1024);
        // BCR 15,9; at X'1010': LA 2,1(0,2); LA 9,X'20'(0,11); BCR 15,11;
        // at X'1020': LA 3,1(0,3); LA 9,X'10'(0,11); BCR 15,11.
        mem.write(0x1000, &[0x07, 0xF9]).unwrap();
        let there = [0x41, 0x20, 0x20, 0x01, 0x41, 0x90, 0xB0, 0x20, 0x07, 0xFB];
        let back = [0x41, 0x30, 0x30, 0x01, 0x41, 0x90, 0xB0, 0x10, 0x07, 0xFB];
        mem.write(0x1010, &there).unwrap();
        mem.write(0x1020, &back).unwrap();
        let mut c = Cpu::new();
        c.reset(Reset::InitialCpu);
        c.state = RunState::Operating;
        c.psw = Psw::from_bytes([0, 0, 0, 0, 0, 0, 0x10, 0x00]);
        c.gpr[9] = 0x1010;
        c.gpr[11] = 0x1000;
        assert_eq!(c.run(&mem, 4000), (4000, Step::Executed));
        assert_eq!((c.gpr[2], c.gpr[3]), (500, 500));
        assert_eq!(c.psw.address, 0x1000);
    }

    #[test]
    fn handlers_take_their_fields_in_the_format_of_the_tables() {
        for (op, h) in HANDLERS.iter().enumerate() {
            if h.is_none() {
                continue;
            }
            let e = S370_TABLES.lookup(op as u8, 0).unwrap();
            // TEST AND SET, of the S format, has the fields of SI but I2.
            let format = match e.format {
                Format::S => Format::Si,
                format => format,
            };
            assert_eq!(FORMATS[op], format, "{op:02X} {}", e.mnemonic);
            assert!(
                matches!(
                    format,
                    Format::Rr | Format::Rx | Format::Rs | Format::Si | Format::SsL
                ),
                "{op:02X} {}",
                e.mnemonic
            );
        }
    }

    /// The fields of each format, decoded; a base or index field of zero
    /// is no register.
    #[test]
    fn fields_decoded() {
        let op = |format, bytes| Op::decode(format, Text::new(bytes, 6));
        let rr = op(Format::Rr, [0x18, 0xA5, 0, 0, 0, 0]);
        assert_eq!((r1(rr), r2(rr)), (10, 5));
        let mut c = Cpu::new();
        for r in 0..16 {
            c.gpr[r] = 0x0001_0000 * r as u32 + 0x0010_0000;
        }
        // 123(7,12), 123(0,12), FFF(7,0), FFF(0,0)
        for (text, address) in [
            ([0x58, 0x37, 0xC1, 0x23, 0, 0], c.gpr[7] + c.gpr[12] + 0x123),
            ([0x58, 0x30, 0xC1, 0x23, 0, 0], c.gpr[12] + 0x123),
            ([0x58, 0x37, 0x0F, 0xFF, 0, 0], c.gpr[7] + 0xFFF),
            ([0x58, 0x30, 0x0F, 0xFF, 0, 0], 0xFFF),
        ] {
            let i = op(Format::Rx, text);
            assert_eq!(r1(i), 3);
            assert_eq!(c.rx(i), address & ADDR_MASK, "{text:02X?}");
        }
        let rs = op(Format::Rs, [0x98, 0xEC, 0xD0, 0x0C, 0, 0]);
        assert_eq!((r1(rs), r2(rs), c.rs(rs)), (14, 12, c.gpr[13] + 12));
        assert_eq!(c.rs(op(Format::Rs, [0x89, 0x10, 0x0F, 0xFF, 0, 0])), 0xFFF);
        let si = op(Format::Si, [0x92, 0xC1, 0xBF, 0xFF, 0, 0]);
        assert_eq!((i2(si), c.rs(si)), (0xC1, c.gpr[11] + 0xFFF));
        assert_eq!(c.rs(op(Format::Si, [0x92, 0xC1, 0x08, 0x00, 0, 0])), 0x800);
        let ss = op(Format::SsL, [0xD2, 0xFF, 0x3F, 0xFE, 0x4F, 0xFD]);
        assert_eq!(
            (i2(ss), c.ss1(ss), c.ss2(ss)),
            (0xFF, c.gpr[3] + 0xFFE, c.gpr[4] + 0xFFD)
        );
        let ss = op(Format::SsL, [0xD2, 0x00, 0x0F, 0xFE, 0x0F, 0xFD]);
        assert_eq!((i2(ss), c.ss1(ss), c.ss2(ss)), (0, 0xFFE, 0xFFD));
        // An address is of 24 bits.
        c.gpr[7] = 0xFFFF_FFFF;
        c.gpr[12] = 0x8000_0000;
        assert_eq!(c.rx(op(Format::Rx, [0x41, 0x37, 0xC0, 0x02, 0, 0])), 1);
        assert_eq!(c.rs(op(Format::Rs, [0x89, 0x10, 0x70, 0x02, 0, 0])), 1);
        let ss = op(Format::SsL, [0xD2, 0x00, 0x70, 0x02, 0x70, 0x03]);
        assert_eq!((c.ss1(ss), c.ss2(ss)), (1, 2));
    }

    /// A machine for the tests of the instructions of the supervisor that
    /// a run executes: `program` at X'1000' in a BC-mode PSW of the
    /// supervisor state with key 0, R11 X'1000' and R12 X'2000'. The
    /// space has a segment table at X'10000' and its page table at
    /// X'11000', which maps the first 64K to themselves but the page at
    /// X'1000' to X'3000'. With `dat`, an EC-mode PSW with DAT on, and the
    /// program where that page is.
    fn supervisor(program: &[u8], dat: bool) -> (Cpu, MainStorage) {
        supervisor_with(128 * 1024, program, dat)
    }

    /// [`supervisor`], with storage of `size` bytes.
    fn supervisor_with(size: u64, program: &[u8], dat: bool) -> (Cpu, MainStorage) {
        let mem = MainStorage::new(size);
        let mut cpu = Cpu::new();
        cpu.reset(Reset::InitialCpu);
        cpu.state = RunState::Operating;
        (cpu.gpr[11], cpu.gpr[12]) = (0x1000, 0x2000);
        mem.write(0x10000, &(0xF000_0000u32 | 0x11000).to_be_bytes())
            .unwrap();
        for page in 0..16u16 {
            let frame = if page == 1 { 3 } else { page };
            mem.write(0x11000 + u64::from(page) * 2, &(frame << 4).to_be_bytes())
                .unwrap();
        }
        cpu.cr[0] = (cpu.cr[0] & !0x00F8_0000) | 0x0080_0000;
        cpu.cr[1] = 0x0001_0000;
        if dat {
            mem.write(0x3000, program).unwrap();
            cpu.psw = Psw::from_bytes([0x04, 0x08, 0, 0, 0, 0, 0x10, 0x00]);
        } else {
            mem.write(0x1000, program).unwrap();
            cpu.psw = Psw::from_bytes([0, 0, 0, 0, 0, 0, 0x10, 0x00]);
        }
        (cpu, mem)
    }

    /// Up to `n` steps, in a run or one by one: the steps made and the
    /// last of them.
    fn steps(cpu: &mut Cpu, mem: &MainStorage, n: u64, run: bool) -> (u64, Step) {
        if run {
            return cpu.run(mem, n);
        }
        for k in 1..=n {
            let step = cpu.step(mem);
            if step != Step::Executed {
                return (k, step);
            }
        }
        (n, Step::Executed)
    }

    /// MONITOR CALL (p. 7-23): nothing where the mask of its class in
    /// control register 8 is zero; else a monitor event, the class at
    /// 148-149 and the code at 156-159, the instruction completed. A class
    /// above 15 is a specification exception.
    #[test]
    fn monitor_call() {
        use crate::ProgramException as P;
        for run in [false, true] {
            // MC X'10'(12),3; LA 1,1
            let program = [0xAF, 0x03, 0xC0, 0x10, 0x41, 0x10, 0x00, 0x01];
            let machine = |program: &[u8], cr8: u32| {
                let (mut cpu, mem) = supervisor(program, false);
                cpu.cr[8] = cr8;
                mem.write(148, &[0xEE; 2]).unwrap();
                mem.write(156, &[0xEE; 4]).unwrap();
                (cpu, mem)
            };
            // The masks of all classes but the instruction's.
            let (mut cpu, mem) = machine(&program, 0xFFFF & !(0x8000 >> 3));
            assert_eq!(steps(&mut cpu, &mem, 2, run), (2, Step::Executed), "{run}");
            assert_eq!(cpu.gpr[1], 1, "{run}");
            assert_eq!(mem.read_u32(148).unwrap() >> 16, 0xEEEE, "{run}");
            // The mask of its class alone.
            let (mut cpu, mem) = machine(&program, 0x8000 >> 3);
            assert_eq!(
                steps(&mut cpu, &mem, 2, run),
                (1, Step::ProgramInterruption(P::MonitorEvent)),
                "{run}"
            );
            assert_eq!(mem.read_u32(148).unwrap() >> 16, 0x0003, "{run}");
            assert_eq!(mem.read_u32(156).unwrap(), 0x2010, "{run}");
            // The old PSW (BC mode): the code of the interruption, and
            // the address after the instruction.
            assert_eq!(mem.read_u32(40).unwrap() & 0xFFFF, 0x0040, "{run}");
            assert_eq!(mem.read_u32(44).unwrap() & 0x00FF_FFFF, 0x1004, "{run}");
            assert_eq!(cpu.gpr[1], 0, "{run}");
            // A class above 15, whatever the masks.
            for cr8 in [0, 0xFFFF] {
                let (mut cpu, mem) = machine(&[0xAF, 0x13, 0xC0, 0x10], cr8);
                assert_eq!(
                    steps(&mut cpu, &mem, 1, run),
                    (1, Step::ProgramInterruption(P::Specification)),
                    "{run}"
                );
                assert_eq!(mem.read_u32(148).unwrap() >> 16, 0xEEEE, "{run}");
            }
        }
    }

    /// LOAD REAL ADDRESS in the supervisor state, in steps and in a run:
    /// the real address, or the address of the entry that is invalid,
    /// with its condition code. In the problem state it is a privileged
    /// operation.
    #[test]
    fn load_real_address() {
        use crate::ProgramException as P;
        for run in [false, true] {
            // LA 3,1; LRA 2,X'345'(12); LA 4,2
            let program = |b: u8, d: [u8; 2]| {
                [
                    0x41,
                    0x30,
                    0x00,
                    0x01, //
                    0xB1,
                    0x20,
                    b << 4 | d[0],
                    d[1], //
                    0x41,
                    0x40,
                    0x00,
                    0x02,
                ]
            };
            for dat in [false, true] {
                // A page that is mapped to itself, and the page of the
                // program, which is not.
                let (mut cpu, mem) = supervisor(&program(12, [0x03, 0x45]), dat);
                assert_eq!(steps(&mut cpu, &mem, 3, run), (3, Step::Executed), "{run}");
                assert_eq!((cpu.gpr[2], cpu.psw.cc), (0x2345, 0), "{run}");
                assert_eq!((cpu.gpr[3], cpu.gpr[4]), (1, 2), "{run}");
                // The tables are those of the space, DAT on or off.
                let (mut cpu, mem) = supervisor(&program(11, [0x03, 0x45]), dat);
                assert_eq!(steps(&mut cpu, &mem, 3, run), (3, Step::Executed), "{run}");
                assert_eq!((cpu.gpr[2], cpu.psw.cc), (0x3345, 0), "{run}");
            }
            // The page invalid: the address of its entry.
            let (mut cpu, mem) = supervisor(&program(12, [0x03, 0x45]), true);
            mem.write(0x11004, &[0x00, 0x28]).unwrap();
            assert_eq!(steps(&mut cpu, &mem, 3, run), (3, Step::Executed), "{run}");
            assert_eq!((cpu.gpr[2], cpu.psw.cc), (0x11004, 2), "{run}");
            // The segment invalid: the address of its entry.
            let (mut cpu, mem) = supervisor(&program(12, [0x03, 0x45]), true);
            cpu.gpr[12] = 0x0001_2000;
            mem.write(0x10004, &[0, 0, 0, 1]).unwrap();
            assert_eq!(steps(&mut cpu, &mem, 3, run), (3, Step::Executed), "{run}");
            assert_eq!((cpu.gpr[2], cpu.psw.cc), (0x10004, 1), "{run}");
            // In the problem state.
            let (mut cpu, mem) = supervisor(&program(12, [0x03, 0x45]), false);
            cpu.psw.problem = true;
            cpu.gpr[2] = 0x1234_5678;
            assert_eq!(
                steps(&mut cpu, &mem, 3, run),
                (2, Step::ProgramInterruption(P::PrivilegedOperation)),
                "{run}"
            );
            assert_eq!((cpu.gpr[2], cpu.gpr[3], cpu.gpr[4]), (0x1234_5678, 1, 0));
        }
    }

    /// STORE THEN AND SYSTEM MASK in the supervisor state, in steps and in
    /// a run: the mask stored, then ANDed. Where it turns DAT off, the
    /// next instruction is fetched without it.
    #[test]
    fn store_then_and_system_mask() {
        use crate::ProgramException as P;
        use ferrite_mem::StorageKey;
        for run in [false, true] {
            // STNSM X'100'(12),and; LA 1,X'333'
            let program = |and: u8| [0xAC, and, 0xC1, 0x00, 0x41, 0x10, 0x03, 0x33];
            // BC mode: every bit is a mask.
            let (mut cpu, mem) = supervisor(&program(0x55), false);
            cpu.psw.system_mask = 0xFF;
            assert_eq!(steps(&mut cpu, &mem, 2, run), (2, Step::Executed), "{run}");
            assert_eq!((cpu.psw.system_mask, cpu.gpr[1]), (0x55, 0x333), "{run}");
            assert_eq!(mem.read_u32(0x2100).unwrap() >> 24, 0xFF, "{run}");
            // EC mode, the masks of I/O and external interruptions taken
            // away: the run goes on where it is.
            let (mut cpu, mem) = supervisor(&program(0xFC), true);
            cpu.psw.system_mask = 0x07;
            // What is at the real address of the program's virtual one.
            mem.write(0x1004, &[0x41, 0x10, 0x01, 0x11]).unwrap();
            assert_eq!(steps(&mut cpu, &mem, 2, run), (2, Step::Executed), "{run}");
            assert_eq!((cpu.psw.system_mask, cpu.gpr[1]), (0x04, 0x333), "{run}");
            assert_eq!(mem.read_u32(0x2100).unwrap() >> 24, 0x07, "{run}");
            // DAT taken away: the next instruction is at the real address.
            let (mut cpu, mem) = supervisor(&program(0xFB), true);
            cpu.psw.system_mask = 0x07;
            mem.write(0x1004, &[0x41, 0x10, 0x01, 0x11]).unwrap();
            assert_eq!(steps(&mut cpu, &mem, 2, run), (2, Step::Executed), "{run}");
            assert_eq!((cpu.psw.system_mask, cpu.gpr[1]), (0x03, 0x111), "{run}");
            // Also where the run has the instruction at that address
            // kept, from when it was executed with DAT on.
            let kept = [
                0xAC, 0xFB, 0xC1, 0x00, // +X'10' STNSM X'100'(12),X'FB'
                0x41, 0x10, 0x10, 0x01, // +X'14' LA    1,1(,1)
                0x46, 0x30, 0xB0, 0x10, // +X'18' BCT   3,X'10'(,11)
            ];
            let (mut cpu, mem) = supervisor(&[], true);
            mem.write(0x3010, &kept).unwrap();
            mem.write(0x1014, &[0x41, 0x10, 0x01, 0x11]).unwrap();
            cpu.psw.address = 0x1014;
            cpu.gpr[3] = 2;
            assert_eq!(
                steps(&mut cpu, &mem, 10, run),
                (5, Step::ProgramInterruption(P::Operation)),
                "{run}"
            );
            assert_eq!(cpu.gpr[1], 0x111, "{run}");
            // In the problem state: nothing stored, the mask as it was.
            let (mut cpu, mem) = supervisor(&program(0x00), false);
            cpu.psw.system_mask = 0xFF;
            cpu.psw.problem = true;
            assert_eq!(
                steps(&mut cpu, &mem, 2, run),
                (1, Step::ProgramInterruption(P::PrivilegedOperation)),
                "{run}"
            );
            assert_eq!(mem.read_u32(0x2100).unwrap(), 0, "{run}");
            assert_eq!(mem.read_u32(40).unwrap() >> 24, 0xFF, "{run}");
            // The location protected against stores: the mask as it was.
            let (mut cpu, mem) = supervisor(&program(0x00), false);
            cpu.psw.system_mask = 0xFF;
            cpu.psw.key = 2;
            mem.set_key(0x2000, StorageKey::from_byte(0x10)).unwrap();
            assert_eq!(
                steps(&mut cpu, &mem, 2, run),
                (1, Step::ProgramInterruption(P::Protection)),
                "{run}"
            );
            assert_eq!(mem.read_u32(40).unwrap() >> 24, 0xFF, "{run}");
        }
    }

    /// SET PSW KEY FROM ADDRESS in the supervisor state, in steps and in a
    /// run: what comes after it is accessed and fetched by the new key.
    #[test]
    fn set_psw_key_from_address() {
        use crate::ProgramException as P;
        use ferrite_mem::StorageKey;
        for run in [false, true] {
            // Operands: a location of key 1, stored into with key 0, is
            // protected against the store with key 8.
            let program = [
                0x92, 0x11, 0xC1, 0x00, // MVI  X'100'(12),X'11'
                0xB2, 0x0A, 0x00, 0x80, // SPKA X'80'
                0x92, 0x22, 0xC1, 0x00, // MVI  X'100'(12),X'22'
            ];
            let (mut cpu, mem) = supervisor(&program, false);
            mem.set_key(0x2000, StorageKey::from_byte(0x10)).unwrap();
            assert_eq!(
                steps(&mut cpu, &mem, 3, run),
                (3, Step::ProgramInterruption(P::Protection)),
                "{run}"
            );
            assert_eq!(mem.read_u32(0x2100).unwrap() >> 24, 0x11, "{run}");
            // The old PSW (BC mode) has the new key.
            assert_eq!(mem.read_u32(40).unwrap() >> 16 & 0xF0, 0x80, "{run}");

            // Instructions: a block protected against fetching, of key
            // 2. Round the loop once with key 0, so that its instructions
            // are kept; then with key 3, which SPKA takes from R2.
            let program = [
                0x41, 0x10, 0x10, 0x01, // +0   LA   1,1(,1)
                0xB2, 0x0A, 0x20, 0x00, // +4   SPKA 0(2)
                0x41, 0x20, 0x00, 0x30, // +8   LA   2,X'30'
                0x47, 0xF0, 0xB0, 0x00, // +12  B    0(,11)
            ];
            let (mut cpu, mem) = supervisor(&program, false);
            mem.set_key(0x1000, StorageKey::from_byte(0x28)).unwrap();
            assert_eq!(
                steps(&mut cpu, &mem, 20, run),
                (7, Step::FetchException(P::Protection)),
                "{run}"
            );
            assert_eq!((cpu.gpr[1], cpu.gpr[2]), (2, 0x30), "{run}");
            // The same with the key of the block: the loop goes on.
            let (mut cpu, mem) = supervisor(&program, false);
            mem.set_key(0x1000, StorageKey::from_byte(0x38)).unwrap();
            assert_eq!(
                steps(&mut cpu, &mem, 20, run),
                (20, Step::Executed),
                "{run}"
            );
            assert_eq!(cpu.gpr[1], 5, "{run}");

            // An SPKA across two blocks, which no run keeps: the run that
            // came to it from the second block fetches from that block
            // with the new key.
            let (mut cpu, mem) = supervisor(&[], false);
            mem.write(0x17FE, &[0xB2, 0x0A, 0x20, 0x00]).unwrap(); // SPKA 0(2)
            mem.write(
                0x1802,
                &[
                    0x41, 0x10, 0x10, 0x01, // LA 1,1(,1)
                    0x41, 0x20, 0x00, 0x30, // LA 2,X'30'
                    0x47, 0xF0, 0xB7, 0xFE, // B  X'7FE'(,11)
                ],
            )
            .unwrap();
            mem.set_key(0x1800, StorageKey::from_byte(0x28)).unwrap();
            cpu.psw.address = 0x1802;
            assert_eq!(
                steps(&mut cpu, &mem, 20, run),
                (5, Step::FetchException(P::Protection)),
                "{run}"
            );
            assert_eq!(cpu.gpr[1], 1, "{run}");
            assert_eq!(mem.read_u32(40).unwrap() >> 16 & 0xF0, 0x30, "{run}");

            // An SPKA that the program writes in every round, which no
            // run keeps either (D87), in a block whose other
            // instructions the run has kept: the key is 0 for four
            // rounds, then 3.
            let program = [
                0x41, 0x10, 0x10, 0x01, // +0     LA   1,1(,1)
                0x42, 0x20, 0xB0, 0x13, // +4     STC  2,X'13'(,11)
                0x46, 0x30, 0xB0, 0x10, // +8     BCT  3,X'10'(,11)
                0x41, 0x20, 0x00, 0x30, // +X'C'  LA   2,X'30'
                0xB2, 0x0A, 0x00, 0x00, // +X'10' SPKA 0
                0x47, 0xF0, 0xB0, 0x00, // +X'14' B    0(,11)
            ];
            let (mut cpu, mem) = supervisor(&program, false);
            mem.set_key(0x1000, StorageKey::from_byte(0x28)).unwrap();
            cpu.gpr[3] = 4;
            assert_eq!(
                steps(&mut cpu, &mem, 60, run),
                (26, Step::FetchException(P::Protection)),
                "{run}"
            );
            assert_eq!(cpu.gpr[1], 5, "{run}");
            assert_eq!(mem.read_u32(40).unwrap() >> 16 & 0xF0, 0x30, "{run}");

            // The instruction counts as one of the run's, whichever way
            // the run executes it.
            for at in [0x1004u64, 0x17FE] {
                let (mut cpu, mem) = supervisor(&[], false);
                mem.write(at - 4, &[0x41, 0x10, 0x00, 0x01]).unwrap(); // LA 1,1
                mem.write(at, &[0xB2, 0x0A, 0x00, 0x80]).unwrap(); // SPKA X'80'
                mem.write(at + 4, &[0x41, 0x20, 0x00, 0x02]).unwrap(); // LA 2,2
                cpu.psw.address = at as u32 - 4;
                assert_eq!(steps(&mut cpu, &mem, 2, run), (2, Step::Executed), "{run}");
                assert_eq!((cpu.gpr[1], cpu.gpr[2], cpu.psw.key), (1, 0, 8), "{run}");
            }

            // In the problem state the key must be allowed by the PSW-key
            // mask.
            let (mut cpu, mem) = supervisor(&[0xB2, 0x0A, 0x00, 0x80], false);
            cpu.psw.problem = true;
            assert_eq!(
                steps(&mut cpu, &mem, 1, run),
                (1, Step::ProgramInterruption(P::PrivilegedOperation)),
                "{run}"
            );
            assert_eq!(mem.read_u32(40).unwrap() >> 16 & 0xF0, 0, "{run}");
        }
    }

    /// COMPARE LOGICAL CHARACTERS UNDER MASK (p. 7-17): the bytes of R1
    /// that the mask selects, left to right, with as many bytes of
    /// storage; the first unequal byte decides, unsigned.
    #[test]
    fn compare_logical_characters_under_mask() {
        for run in [false, true] {
            // CLM 2,B'1010',X'100'(11): bytes 0 and 2 of R2 (X'11', X'33').
            for (bytes, cc) in [
                ([0x11, 0x33], 0),
                ([0x11, 0x34], 1),
                ([0x11, 0x32], 2),
                ([0x10, 0xFF], 2),
                ([0x12, 0x00], 1),
            ] {
                let (mut cpu, mem) = supervisor(&[0xBD, 0x2A, 0xB1, 0x00], false);
                mem.write(0x1100, &bytes).unwrap();
                cpu.gpr[2] = 0x1122_3344;
                assert_eq!(steps(&mut cpu, &mem, 1, run), (1, Step::Executed), "{run}");
                assert_eq!(cpu.psw.cc, cc, "{bytes:02X?} {run}");
            }
        }
    }

    /// INSERT, COMPARE LOGICAL and STORE CHARACTERS UNDER MASK (CLM p.
    /// 7-17, STCM p. 7-35) with every mask, in steps and in runs, against
    /// the operand's bytes taken one by one: aligned, not aligned, across
    /// two 2K blocks, and across two pages; with DAT on, the second page
    /// is invalid, and an operand that reaches into it is a page-translation
    /// exception that leaves the register, the condition code and storage
    /// as they were (the operand is fetched or stored by its length, not as
    /// a slice).
    #[test]
    fn characters_under_mask() {
        for run in [false, true] {
            for dat in [false, true] {
                for at in [0x4800, 0x4801, 0x47FE, 0x47FF, 0x5FFE] {
                    for mask in 0..16 {
                        let sel: Vec<u8> = (0..4)
                            .filter(|k| mask & (8 >> k) != 0)
                            .map(|k| UNDER_MASK.to_be_bytes()[k])
                            .collect();
                        let n = sel.len();
                        // The operand: the selected bytes, the last or the
                        // first of them changed, all zeros, all ones.
                        let mut last = sel.clone();
                        let mut first = sel.clone();
                        if n != 0 {
                            last[n - 1] ^= 0x01;
                            first[0] ^= 0x80;
                        }
                        for operand in [sel.clone(), last, first, vec![0; n], vec![0xFF; n]] {
                            for op in [0xBF, 0xBD, 0xBE] {
                                under_mask(op, mask, at, &sel, &operand, dat, run);
                            }
                        }
                    }
                }
            }
        }
    }

    /// The register of [`characters_under_mask`]: bytes with the leftmost
    /// bit one and zero, and a zero byte.
    const UNDER_MASK: u32 = 0x9A00_7F81;

    /// ICM, CLM or STCM 2,`mask`,0(6) with R6 at `at`, R2
    /// [`UNDER_MASK`] (`sel` the bytes that the mask selects) and the
    /// operand's bytes `operand`, beside bytes of X'EE'; with DAT on, page
    /// 6 is invalid.
    fn under_mask(op: u8, mask: u8, at: u32, sel: &[u8], operand: &[u8], dat: bool, run: bool) {
        use crate::ProgramException as P;
        let what = format!("{op:02X} {mask:04b} at {at:X} {operand:02X?} dat {dat} run {run}");
        let (mut cpu, mem) = supervisor(&[op, 0x20 | mask, 0x60, 0x00], dat);
        mem.write(0x11000 + 6 * 2, &0x0008u16.to_be_bytes())
            .unwrap();
        (cpu.gpr[2], cpu.gpr[6], cpu.psw.cc) = (UNDER_MASK, at, 3);
        let n = sel.len();
        let window = u64::from(at) - 4;
        let mut before = [0xEE; 16];
        before[4..4 + n].copy_from_slice(operand);
        if n == 0 {
            // The byte that ICM and CLM fetch.
            before[4] = 0x5A;
        }
        mem.write(window, &before).unwrap();
        let mut after = [0; 16];
        // STCM with mask 0 accesses nothing; ICM and CLM fetch a byte.
        let accessed = if op == 0xBE { n } else { n.max(1) };
        if dat && at + accessed as u32 > 0x6000 {
            assert_eq!(
                steps(&mut cpu, &mem, 1, run),
                (1, Step::ProgramInterruption(P::PageTranslation)),
                "{what}"
            );
            // The condition code of the old PSW, in the EC mode.
            let cc = mem.read_u32(40).unwrap() >> 12 & 3;
            assert_eq!((cpu.gpr[2], cc), (UNDER_MASK, 3), "{what}");
            mem.read(window, &mut after).unwrap();
            assert_eq!(after, before, "{what}");
            return;
        }
        assert_eq!(steps(&mut cpu, &mem, 1, run), (1, Step::Executed), "{what}");
        let mut reg = UNDER_MASK.to_be_bytes();
        let mut stored = before;
        let cc = match op {
            0xBF => {
                let mut bytes = operand.iter();
                for (k, byte) in reg.iter_mut().enumerate() {
                    if mask & (8 >> k) != 0 {
                        *byte = *bytes.next().unwrap();
                    }
                }
                if operand.iter().all(|&b| b == 0) {
                    0
                } else if operand[0] & 0x80 != 0 {
                    1
                } else {
                    2
                }
            }
            0xBD => match sel.cmp(operand) {
                std::cmp::Ordering::Equal => 0,
                std::cmp::Ordering::Less => 1,
                std::cmp::Ordering::Greater => 2,
            },
            _ => {
                stored[4..4 + n].copy_from_slice(sel);
                3
            }
        };
        mem.read(window, &mut after).unwrap();
        assert_eq!(cpu.gpr[2], u32::from_be_bytes(reg), "{what}");
        assert_eq!(cpu.psw.cc, cc, "{what}");
        assert_eq!(after, stored, "{what}");
    }

    /// EXECUTE in steps and in a run (p. 7-19): the target is modified by
    /// the low byte of R1 unless R1 is 0, and executed with the address
    /// and the ILC of EXECUTE; its exceptions are EXECUTE's. A target that
    /// is EXECUTE, at an odd address or not to be fetched is an exception
    /// of EXECUTE itself.
    #[test]
    fn execute() {
        use crate::ProgramException as P;
        use ferrite_mem::StorageKey;
        for run in [false, true] {
            // EX r1,X'40'(,11), then LA 3,1; the target at X'1040'.
            let machine = |r1: u8, target: &[u8]| {
                let (mut cpu, mem) =
                    supervisor(&[0x44, r1 << 4, 0xB0, 0x40, 0x41, 0x30, 0x00, 0x01], false);
                mem.write(0x1040, target).unwrap();
                mem.write(0x2100, &[0xEE; 8]).unwrap();
                mem.write(0x2200, &[1, 2, 3, 4, 5, 6, 7, 8]).unwrap();
                (cpu.gpr[0], cpu.gpr[1]) = (0xFFFF_FFFF, 0x1234_5603);
                (cpu, mem)
            };
            // The length of an MVC from R1: four bytes.
            let (mut cpu, mem) = machine(1, &[0xD2, 0x00, 0xC1, 0x00, 0xC2, 0x00]);
            assert_eq!(steps(&mut cpu, &mem, 2, run), (2, Step::Executed), "{run}");
            assert_eq!(mem.read_u32(0x2100).unwrap(), 0x0102_0304, "{run}");
            assert_eq!(mem.read_u32(0x2104).unwrap(), 0xEEEE_EEEE, "{run}");
            assert_eq!((cpu.gpr[3], cpu.psw.address), (1, 0x1008), "{run}");
            // R1 is 0: the target as it is, whatever R0 has. After it the
            // ILC is the target's (model choice).
            let (mut cpu, mem) = machine(0, &[0x18, 0x45]);
            cpu.gpr[5] = 0x55;
            assert_eq!(steps(&mut cpu, &mem, 1, run), (1, Step::Executed), "{run}");
            assert_eq!((cpu.gpr[4], cpu.gpr[15]), (0x55, 0), "{run}");
            assert_eq!((cpu.psw.address, cpu.psw.ilc), (0x1004, 1), "{run}");
            // The registers of an LR from R1.
            let (mut cpu, mem) = machine(1, &[0x18, 0x40]);
            cpu.gpr[1] = 0x1234_5605;
            cpu.gpr[5] = 0x55;
            assert_eq!(steps(&mut cpu, &mem, 1, run), (1, Step::Executed), "{run}");
            assert_eq!(cpu.gpr[4], 0x55, "{run}");
            // The target's address: index, base and all of the
            // displacement.
            let (mut cpu, mem) = supervisor(&[0x44, 0x0A, 0xB1, 0x40], false);
            mem.write(0x1240, &[0x18, 0x45]).unwrap(); // LR 4,5
            mem.write(0x1140, &[0x18, 0x65]).unwrap(); // LR 6,5
            (cpu.gpr[5], cpu.gpr[10]) = (0x55, 0x100);
            assert_eq!(steps(&mut cpu, &mem, 1, run), (1, Step::Executed), "{run}");
            assert_eq!((cpu.gpr[4], cpu.gpr[6]), (0x55, 0), "{run}");
            // A branch: taken from EXECUTE.
            let (mut cpu, mem) = machine(0, &[0x47, 0xF0, 0xB0, 0x80]);
            mem.write(0x1080, &[0x41, 0x60, 0x00, 0x06]).unwrap(); // LA 6,6
            assert_eq!(steps(&mut cpu, &mem, 2, run), (2, Step::Executed), "{run}");
            assert_eq!((cpu.gpr[3], cpu.gpr[6]), (0, 6), "{run}");
            // A branch and link: the link is to after EXECUTE, with
            // EXECUTE's ILC.
            let (mut cpu, mem) = machine(0, &[0x45, 0x70, 0xB0, 0x80]);
            assert_eq!(steps(&mut cpu, &mem, 1, run), (1, Step::Executed), "{run}");
            assert_eq!(
                (cpu.gpr[7], cpu.psw.address),
                (0x8000_1004, 0x1080),
                "{run}"
            );
            // The target's exception is EXECUTE's: its ILC, and the
            // address after it.
            let (mut cpu, mem) = machine(0, &[0x58, 0x20, 0xC0, 0x00]);
            cpu.gpr[12] = 0x00FF_0000;
            assert_eq!(
                steps(&mut cpu, &mem, 2, run),
                (1, Step::ProgramInterruption(P::Addressing)),
                "{run}"
            );
            assert_eq!(mem.read_u32(44).unwrap(), 0x8000_1004, "{run}");
            // A target that a run executes without a handler of its own
            // (AP), and one that it does not execute (SVC).
            let (mut cpu, mem) = machine(0, &[0xFA, 0x11, 0xC1, 0x00, 0xC2, 0x00]);
            mem.write(0x2100, &[0x01, 0x2C]).unwrap();
            mem.write(0x2200, &[0x03, 0x4C]).unwrap();
            assert_eq!(steps(&mut cpu, &mem, 2, run), (2, Step::Executed), "{run}");
            assert_eq!(mem.read_u32(0x2100).unwrap() >> 16, 0x046C, "{run}");
            let (mut cpu, mem) = machine(1, &[0x0A, 0x00]);
            assert_eq!(
                steps(&mut cpu, &mem, 2, run),
                (1, Step::SupervisorCall(3)),
                "{run}"
            );
            assert_eq!(mem.read_u32(36).unwrap(), 0x8000_1004, "{run}");
            // A target after which an interruption is due (STOSM, which
            // enables for an external call that is pending): taken
            // before the next instruction.
            let (mut cpu, mem) = machine(0, &[0xAD, 0x01, 0xC1, 0x00]);
            cpu.cr[0] = 0x2000;
            assert!(cpu.config.call(0, 0));
            assert_eq!(
                steps(&mut cpu, &mem, 3, run),
                (2, Step::ExternalInterruption(0x1202)),
                "{run}"
            );
            assert_eq!(cpu.gpr[3], 0, "{run}");
            // EXECUTE of EXECUTE.
            let (mut cpu, mem) = machine(0, &[0x44, 0x00, 0xB0, 0x40]);
            assert_eq!(
                steps(&mut cpu, &mem, 2, run),
                (1, Step::ProgramInterruption(P::Execute)),
                "{run}"
            );
            // A target at an odd address.
            let (mut cpu, mem) = machine(0, &[0x18, 0x45]);
            cpu.gpr[11] = 0x1001;
            mem.write(0x1000, &[0x44, 0x00, 0xB0, 0x40]).unwrap();
            assert_eq!(
                steps(&mut cpu, &mem, 2, run),
                (1, Step::ProgramInterruption(P::Specification)),
                "{run}"
            );
            // A target that the key may not fetch.
            let (mut cpu, mem) =
                supervisor(&[0x44, 0x00, 0xC0, 0x40, 0x41, 0x30, 0x00, 0x01], false);
            mem.write(0x2040, &[0x18, 0x45]).unwrap();
            mem.set_key(0x2000, StorageKey::from_byte(0x18)).unwrap();
            cpu.psw.key = 2;
            cpu.gpr[5] = 0x55;
            assert_eq!(
                steps(&mut cpu, &mem, 2, run),
                (1, Step::ProgramInterruption(P::Protection)),
                "{run}"
            );
            assert_eq!(cpu.gpr[4], 0, "{run}");
        }
    }

    /// The target of EXECUTE where the access cache has its block
    /// ([`Cpu::fetch_target`]), in steps and in a run, the block's entry
    /// made by a fetch of an operand before or by an EXECUTE: the target
    /// is fetched from the space of instructions, with the PSW key of
    /// now, at an even address, and a target that runs into the next
    /// block is checked there too.
    #[test]
    fn execute_with_the_access_cache() {
        use crate::ProgramException as P;
        use ferrite_mem::StorageKey;
        const LR_4_5: [u8; 2] = [0x18, 0x45];
        const LR_6_5: [u8; 2] = [0x18, 0x65];
        // L 7,X'40'(,12): the block of X'2000' in the cache.
        const L_7: [u8; 4] = [0x58, 0x70, 0xC0, 0x40];
        // EX 0,X'40'(,12): the target at X'2040'.
        const EX: [u8; 4] = [0x44, 0x00, 0xC0, 0x40];
        for run in [false, true] {
            // In the secondary-space mode: X'2000' is the frame at
            // X'2000' in the primary space and the one at X'5000' in the
            // secondary space (CR7). The target is the primary's, whether
            // the operand came first or EXECUTE did.
            for program in [[EX, L_7], [L_7, EX]] {
                let (mut cpu, mem) = supervisor(program.as_flattened(), true);
                mem.write(0x12000, &(0xF000_0000u32 | 0x13000).to_be_bytes())
                    .unwrap();
                for page in 0..16u16 {
                    let frame = if page == 2 { 5 } else { page };
                    mem.write(0x13000 + u64::from(page) * 2, &(frame << 4).to_be_bytes())
                        .unwrap();
                }
                cpu.cr[7] = 0x0001_2000;
                cpu.psw.space_control = true;
                mem.write(0x2040, &LR_4_5).unwrap();
                mem.write(0x5040, &[LR_6_5, LR_6_5].concat()).unwrap();
                cpu.gpr[5] = 0x55;
                assert_eq!(steps(&mut cpu, &mem, 2, run), (2, Step::Executed), "{run}");
                assert_eq!((cpu.gpr[4], cpu.gpr[6]), (0x55, 0), "{program:02X?} {run}");
                assert_eq!(cpu.gpr[7], 0x1865_1865, "{program:02X?} {run}");
            }
            // Targets of six and four bytes from the cache: an MVC of four
            // bytes from R1, and LA 3,X'123'.
            let ex_48: [u8; 4] = [0x44, 0x00, 0xC0, 0x48];
            let (mut cpu, mem) =
                supervisor(&[L_7, [0x44, 0x10, 0xC0, 0x40], ex_48].concat(), false);
            mem.write(0x2040, &[0xD2, 0x00, 0xC1, 0x00, 0xC2, 0x00, 0, 0])
                .unwrap();
            mem.write(0x2048, &[0x41, 0x30, 0x01, 0x23]).unwrap();
            mem.write(0x2200, &[1, 2, 3, 4, 5]).unwrap();
            cpu.gpr[1] = 3;
            assert_eq!(steps(&mut cpu, &mem, 3, run), (3, Step::Executed), "{run}");
            let mut moved = [0u8; 5];
            mem.read(0x2100, &mut moved).unwrap();
            assert_eq!(moved, [1, 2, 3, 4, 0], "{run}");
            assert_eq!(cpu.gpr[3], 0x123, "{run}");
            // The key of now: the block fetched with key 0, then the PSW
            // key 2 (SPKA X'20'), which may not fetch from it.
            let spka: [u8; 4] = [0xB2, 0x0A, 0x00, 0x20];
            let (mut cpu, mem) = supervisor(&[L_7, spka, EX].concat(), false);
            mem.write(0x2040, &LR_4_5).unwrap();
            mem.set_key(0x2000, StorageKey::from_byte(0x18)).unwrap();
            cpu.gpr[5] = 0x55;
            assert_eq!(
                steps(&mut cpu, &mem, 3, run),
                (3, Step::ProgramInterruption(P::Protection)),
                "{run}"
            );
            assert_eq!(cpu.gpr[4], 0, "{run}");
            // A target at an odd address in a block the cache has.
            let ex_odd: [u8; 4] = [0x44, 0x00, 0xC0, 0x41];
            let (mut cpu, mem) = supervisor(&[L_7, ex_odd].concat(), false);
            mem.write(0x2040, &[0x00, 0x18, 0x45]).unwrap();
            assert_eq!(
                steps(&mut cpu, &mem, 2, run),
                (2, Step::ProgramInterruption(P::Specification)),
                "{run}"
            );
            // An MVC whose last halfword is in the next block, which the
            // key may not fetch from (key 2, the next block key 1 with
            // fetch protection); its operands are in the first block, of
            // key 2, so that it would execute.
            let ex_end: [u8; 4] = [0x44, 0x00, 0xC7, 0xFC];
            let (mut cpu, mem) = supervisor(&[L_7, ex_end].concat(), false);
            mem.write(0x27FC, &[0xD2, 0x00, 0xC1, 0x00, 0xC2, 0x00])
                .unwrap();
            mem.write(0x2200, &[0xAB]).unwrap();
            mem.set_key(0x2000, StorageKey::from_byte(0x20)).unwrap();
            mem.set_key(0x2800, StorageKey::from_byte(0x18)).unwrap();
            cpu.psw.key = 2;
            assert_eq!(
                steps(&mut cpu, &mem, 2, run),
                (2, Step::ProgramInterruption(P::Protection)),
                "{run}"
            );
            assert_eq!(mem.read_u8(0x2100).unwrap(), 0, "{run}");
        }
    }

    /// Two blocks that have one place in the instruction cache, executed
    /// in turn, in steps and in a run: the instructions executed are
    /// those of the block that the program is in. The blocks are 1,024
    /// blocks apart, so that each takes the other's place and its entry
    /// among the blocks remembered; or, with DAT, two virtual blocks next
    /// to each other whose absolute blocks are 1,024 apart, so that each
    /// keeps its entry there and loses its place.
    #[test]
    fn two_blocks_with_one_place() {
        for run in [false, true] {
            for dat in [false, true] {
                let (mut cpu, mem) = supervisor_with(4 << 20, &[], dat);
                // Where the two blocks are for the program, and in storage.
                let (a, b, storage_a, storage_b) = if dat {
                    // The page at X'2000' is at X'203000'.
                    mem.write(0x11004, &[0x20, 0x30]).unwrap();
                    (0x1000, 0x2000, 0x3000, 0x20_3000)
                } else {
                    (0x1000, 0x20_1000, 0x1000, 0x20_1000)
                };
                (cpu.gpr[9], cpu.gpr[11]) = (b, a);
                // LA 1,1(,1); B 0(,9) and LA 2,2(,2); B 0(,11)
                mem.write(storage_a, &[0x41, 0x10, 0x10, 0x01, 0x47, 0xF0, 0x90, 0x00])
                    .unwrap();
                mem.write(storage_b, &[0x41, 0x20, 0x20, 0x02, 0x47, 0xF0, 0xB0, 0x00])
                    .unwrap();
                assert_eq!(
                    steps(&mut cpu, &mem, 40, run),
                    (40, Step::Executed),
                    "{run} {dat}"
                );
                assert_eq!((cpu.gpr[1], cpu.gpr[2]), (10, 20), "{run} {dat}");
            }
        }
    }

    /// A place keeps the instructions of one block, and then those of
    /// another: what it kept of the first is not an instruction of the
    /// second, also for a run that comes to the second from a block of
    /// another place.
    #[test]
    fn what_a_place_kept_of_another_block() {
        for run in [false, true] {
            // LA 1,1(,1); LA 4,4(,4); LA 3,3(,3)
            let first = [
                0x41, 0x10, 0x10, 0x01, 0x41, 0x40, 0x40, 0x04, 0x41, 0x30, 0x30, 0x03,
            ];
            let (mut cpu, mem) = supervisor_with(4 << 20, &first, false);
            // The block 1,024 blocks on has the place of the first:
            // B 0(,12), and at 8 LA 5,5(,5).
            mem.write(0x20_1000, &[0x47, 0xF0, 0xC0, 0x00]).unwrap();
            mem.write(0x20_1008, &[0x41, 0x50, 0x50, 0x05]).unwrap();
            // A block of another place: LA 2,2(,2); B 8(,9)
            mem.write(0x2000, &[0x41, 0x20, 0x20, 0x02, 0x47, 0xF0, 0x90, 0x08])
                .unwrap();
            cpu.gpr[9] = 0x20_1000;
            assert_eq!(steps(&mut cpu, &mem, 3, run), (3, Step::Executed), "{run}");
            cpu.psw.address = 0x20_1000;
            assert_eq!(steps(&mut cpu, &mem, 4, run), (4, Step::Executed), "{run}");
            assert_eq!(
                (cpu.gpr[1], cpu.gpr[2], cpu.gpr[3], cpu.gpr[4], cpu.gpr[5]),
                (1, 2, 3, 4, 5),
                "{run}"
            );
        }
    }

    /// The steppers with a name are those of their opcodes in the table:
    /// a run finds them by their addresses.
    #[test]
    fn the_steppers_with_a_name_are_in_the_table() {
        const _: () = assert!(!COMMON.is_empty());
        for &(op, f) in COMMON {
            let kept = STEPPERS[op].expect("a stepper");
            assert!(std::ptr::fn_addr_eq(kept, f), "{op:02X}");
            assert!(named(kept), "{op:02X}");
        }
        // LPR is not among them, nor what is in the place of a handler.
        assert!(!named(STEPPERS[0x10].expect("a stepper")));
        assert!(!named(unhandled));
    }

    /// A branch to an odd address in a block whose instructions are kept,
    /// in steps and in a run: a specification exception, not the
    /// instruction a byte before.
    #[test]
    fn a_branch_to_an_odd_address() {
        use crate::ProgramException as P;
        for run in [false, true] {
            let (mut cpu, mem) = supervisor(&[0x47, 0xF0, 0xB8, 0x01], false); // B X'801'(,11)
            mem.write(0x1800, &[0x41, 0x10, 0x10, 0x01, 0x47, 0xF0, 0xB0, 0x00])
                .unwrap(); // LA 1,1(,1); B 0(,11)
            cpu.psw.address = 0x1800;
            assert_eq!(
                steps(&mut cpu, &mem, 20, run),
                (4, Step::FetchException(P::Specification)),
                "{run}"
            );
            assert_eq!(cpu.gpr[1], 1, "{run}");
        }
    }

    /// Instructions that the instruction cache does not keep (one across
    /// two blocks; one that the program goes on writing, D87), in steps
    /// and in a run, which executes them from the text it fetched: the
    /// same registers, exceptions and old PSWs.
    #[test]
    fn instructions_that_are_not_kept() {
        use crate::ProgramException as P;
        use ferrite_mem::StorageKey;
        for run in [false, true] {
            // A loop with an LA across the blocks at X'17FE'.
            let across = |first: [u8; 4], crossing: [u8; 4]| {
                let (mut cpu, mem) = supervisor(&[], false);
                mem.write(0x17FA, &first).unwrap();
                mem.write(0x17FE, &crossing).unwrap();
                mem.write(0x1802, &[0x47, 0xF0, 0xB7, 0xFA]).unwrap(); // B X'7FA'(,11)
                cpu.psw.address = 0x17FA;
                (cpu, mem)
            };
            let (la1, la2) = ([0x41, 0x10, 0x10, 0x01], [0x41, 0x20, 0x20, 0x02]);
            let (mut cpu, mem) = across(la1, la2);
            assert_eq!(
                steps(&mut cpu, &mem, 30, run),
                (30, Step::Executed),
                "{run}"
            );
            assert_eq!((cpu.gpr[1], cpu.gpr[2]), (10, 20), "{run}");
            // Its exception: the ILC and the address after it.
            let (mut cpu, mem) = across(la1, [0x58, 0x20, 0xC0, 0x00]); // L 2,0(,12)
            cpu.gpr[12] = 0x00FF_0000;
            assert_eq!(
                steps(&mut cpu, &mem, 30, run),
                (2, Step::ProgramInterruption(P::Addressing)),
                "{run}"
            );
            assert_eq!(mem.read_u32(44).unwrap(), 0x8000_1802, "{run}");
            // Its second half in a block that the key may not fetch.
            let (mut cpu, mem) = across(la1, la2);
            mem.set_key(0x1800, StorageKey::from_byte(0x28)).unwrap();
            cpu.psw.key = 3;
            assert_eq!(
                steps(&mut cpu, &mem, 30, run),
                (2, Step::FetchException(P::Protection)),
                "{run}"
            );
            assert_eq!((cpu.gpr[1], cpu.gpr[2]), (1, 0), "{run}");
            // The same after it was executed once with a key that may:
            // the second round has the key from R3.
            let (mut cpu, mem) = supervisor(&[], false);
            mem.write(0x17F6, &[0xB2, 0x0A, 0x30, 0x00]).unwrap(); // SPKA 0(3)
            mem.write(0x17FA, &la1).unwrap();
            mem.write(0x17FE, &la2).unwrap();
            mem.write(0x1802, &[0x41, 0x30, 0x00, 0x30]).unwrap(); // LA 3,X'30'
            mem.write(0x1806, &[0x47, 0xF0, 0xB7, 0xF6]).unwrap(); // B X'7F6'(,11)
            mem.set_key(0x1800, StorageKey::from_byte(0x28)).unwrap();
            cpu.psw.address = 0x17F6;
            assert_eq!(
                steps(&mut cpu, &mem, 30, run),
                (8, Step::FetchException(P::Protection)),
                "{run}"
            );
            assert_eq!((cpu.gpr[1], cpu.gpr[2]), (2, 2), "{run}");
            assert_eq!(mem.read_u32(40).unwrap() >> 16 & 0xF0, 0x30, "{run}");

            // An L that the loop writes each time round, and that is no
            // more kept when its operand is no more in storage.
            let program = [
                0x92, 0x20, 0xB0, 0x11, // +0     MVI  X'11'(11),X'20'
                0x41, 0x10, 0x10, 0x01, // +4     LA   1,1(,1)
                0x46, 0x30, 0xB0, 0x10, // +8     BCT  3,X'10'(,11)
                0x18, 0xCD, //             +X'C'  LR   12,13
                0x07, 0x00, //             +X'E'  BCR  0,0
                0x58, 0x20, 0xC0, 0x00, // +X'10' L    2,0(,12)
                0x47, 0xF0, 0xB0, 0x00, // +X'14' B    0(,11)
            ];
            let (mut cpu, mem) = supervisor(&program, false);
            mem.write(0x2000, &[0x11, 0x22, 0x33, 0x44]).unwrap();
            (cpu.gpr[3], cpu.gpr[13]) = (6, 0x00FF_0000);
            assert_eq!(
                steps(&mut cpu, &mem, 60, run),
                (31, Step::ProgramInterruption(P::Addressing)),
                "{run}"
            );
            assert_eq!((cpu.gpr[1], cpu.gpr[2]), (6, 0x1122_3344), "{run}");
            assert_eq!(mem.read_u32(44).unwrap(), 0x8000_1014, "{run}");
            // The limit of a run at an instruction that is not kept.
            let (mut cpu, mem) = across(la1, la2);
            assert_eq!(steps(&mut cpu, &mem, 2, run), (2, Step::Executed), "{run}");
            assert_eq!(
                (cpu.gpr[1], cpu.gpr[2], cpu.psw.address),
                (1, 2, 0x1802),
                "{run}"
            );
        }
    }

    /// An instruction in the last bytes of its 2K block: kept like any
    /// other where it ends with the block, not kept where it goes on in
    /// the next one. In steps and in a run: the same registers and
    /// exceptions, and the same instructions kept.
    #[test]
    fn instructions_at_the_end_of_a_block() {
        use crate::ProgramException as P;
        use ferrite_mem::StorageKey;
        for run in [false, true] {
            // A loop: LA 1,1(,1) at X'17F8', `last` at X'17FC', and after
            // it a branch back.
            let ending = |last: &[u8]| {
                let (mut cpu, mem) = supervisor(&[], false);
                mem.write(0x17F8, &[0x41, 0x10, 0x10, 0x01]).unwrap();
                mem.write(0x17FC, last).unwrap();
                let back = 0x17FC + last.len() as u64;
                mem.write(back, &[0x47, 0xF0, 0xB7, 0xF8]).unwrap(); // B X'7F8'(,11)
                cpu.psw.address = 0x17F8;
                (cpu, mem)
            };
            let la2 = [0x41, 0x20, 0x20, 0x02]; // LA 2,2(,2)

            // Four bytes that end with the block.
            let (mut cpu, mem) = ending(&la2);
            assert_eq!(
                steps(&mut cpu, &mem, 30, run),
                (30, Step::Executed),
                "{run}"
            );
            assert_eq!((cpu.gpr[1], cpu.gpr[2]), (10, 20), "{run}");
            assert!(mem.is_code(0x17FC, 4), "{run}");
            // Two bytes and two more: LR 2,1; AR 3,2.
            let (mut cpu, mem) = ending(&[0x18, 0x21, 0x1A, 0x32]);
            assert_eq!(
                steps(&mut cpu, &mem, 40, run),
                (40, Step::Executed),
                "{run}"
            );
            assert_eq!((cpu.gpr[1], cpu.gpr[2], cpu.gpr[3]), (10, 10, 55), "{run}");
            assert!(mem.is_code(0x17FC, 2) && mem.is_code(0x17FE, 2), "{run}");
            // Its exception: the ILC, and the address after it, which is
            // the next block's.
            let (mut cpu, mem) = ending(&[0x58, 0x20, 0xC0, 0x00]); // L 2,0(,12)
            cpu.gpr[12] = 0x00FF_0000;
            assert_eq!(
                steps(&mut cpu, &mem, 30, run),
                (2, Step::ProgramInterruption(P::Addressing)),
                "{run}"
            );
            assert_eq!(mem.read_u32(44).unwrap(), 0x8000_1800, "{run}");
            // The next block may not be fetched from: the instruction
            // before it is executed, and kept.
            let (mut cpu, mem) = ending(&la2);
            mem.set_key(0x1800, StorageKey::from_byte(0x28)).unwrap();
            cpu.psw.key = 3;
            assert_eq!(
                steps(&mut cpu, &mem, 30, run),
                (3, Step::FetchException(P::Protection)),
                "{run}"
            );
            assert_eq!((cpu.gpr[1], cpu.gpr[2]), (1, 2), "{run}");
            assert!(mem.is_code(0x17FC, 4), "{run}");
            // A store into its last byte, the last of the block, is seen.
            let (mut cpu, mem) = ending(&[0x41, 0x20, 0x00, 0x01]); // LA 2,1
            mem.write(0x1800, &[0x92, 0x05, 0xB7, 0xFF]).unwrap(); // MVI X'7FF'(11),5
            mem.write(0x1804, &[0x47, 0xF0, 0xB7, 0xF8]).unwrap();
            assert_eq!(steps(&mut cpu, &mem, 2, run), (2, Step::Executed), "{run}");
            assert_eq!(cpu.gpr[2], 1, "{run}");
            assert_eq!(steps(&mut cpu, &mem, 4, run), (4, Step::Executed), "{run}");
            assert_eq!(cpu.gpr[2], 5, "{run}");

            // Not kept: four bytes from X'17FE', after LR 2,1 which is.
            let (mut cpu, mem) = ending(&[0x18, 0x21, 0x41, 0x30, 0x30, 0x03]); // LA 3,3(,3)
            assert_eq!(
                steps(&mut cpu, &mem, 40, run),
                (40, Step::Executed),
                "{run}"
            );
            assert_eq!((cpu.gpr[1], cpu.gpr[2], cpu.gpr[3]), (10, 10, 30), "{run}");
            assert!(mem.is_code(0x17FC, 2) && !mem.is_code(0x17FE, 2), "{run}");
            // And six bytes from X'17FC': MVC 0(4,12),X'10'(12).
            let (mut cpu, mem) = ending(&[0xD2, 0x03, 0xC0, 0x00, 0xC0, 0x10]);
            mem.write(0x2010, &[1, 2, 3, 4]).unwrap();
            assert_eq!(
                steps(&mut cpu, &mem, 30, run),
                (30, Step::Executed),
                "{run}"
            );
            assert_eq!(mem.read_u32(0x2000).unwrap(), 0x0102_0304, "{run}");
            assert!(!mem.is_code(0x17FC, 2), "{run}");

            // With DAT, at the end of the page at X'1000', which is at
            // X'3000' while the next page is where its address says: what
            // follows the page's frame is not the instruction's text.
            let paged = |at: u64, last: &[u8]| {
                let (mut cpu, mem) = supervisor(&[], true);
                mem.write(at + 0x2000 - 4, &[0x41, 0x10, 0x10, 0x01])
                    .unwrap();
                let here = last.len().min((0x2000 - at) as usize);
                mem.write(at + 0x2000, &last[..here]).unwrap();
                mem.write(0x2000, &last[here..]).unwrap();
                mem.write(0x4000, &[0x20, 0x07]).unwrap();
                let back = (at + last.len() as u64) & 0xFFF;
                let to = ((at - 4) as u16 & 0xFFF).to_be_bytes();
                mem.write(0x2000 + back, &[0x47, 0xF0, 0xB0 | to[0], to[1]])
                    .unwrap();
                cpu.psw.address = at as u32 - 4;
                (cpu, mem)
            };
            let (mut cpu, mem) = paged(0x1FFC, &la2);
            assert_eq!(
                steps(&mut cpu, &mem, 30, run),
                (30, Step::Executed),
                "{run}"
            );
            assert_eq!((cpu.gpr[1], cpu.gpr[2]), (10, 20), "{run}");
            assert!(mem.is_code(0x3FFC, 4), "{run}");
            let (mut cpu, mem) = paged(0x1FFE, &la2);
            assert_eq!(
                steps(&mut cpu, &mem, 30, run),
                (30, Step::Executed),
                "{run}"
            );
            assert_eq!((cpu.gpr[1], cpu.gpr[2]), (10, 20), "{run}");
            assert!(!mem.is_code(0x3FFE, 2), "{run}");
        }
    }

    /// INSERT PSW KEY in the supervisor state, in steps and in a run that
    /// goes on after it: the key in bits 24-27 of register 2. In the
    /// problem state it is a privileged operation, unless control
    /// register 0 gives the authority.
    #[test]
    fn insert_psw_key() {
        use crate::ProgramException as P;
        for run in [false, true] {
            // LA 3,1; IPK; LA 4,2
            let program = [
                0x41, 0x30, 0x00, 0x01, 0xB2, 0x0B, 0x00, 0x00, 0x41, 0x40, 0x00, 0x02,
            ];
            let (mut cpu, mem) = supervisor(&program, false);
            cpu.psw.key = 5;
            cpu.gpr[2] = 0x1234_56FF;
            assert_eq!(steps(&mut cpu, &mem, 3, run), (3, Step::Executed), "{run}");
            assert_eq!(cpu.gpr[2], 0x1234_5650, "{run}");
            assert_eq!((cpu.gpr[3], cpu.gpr[4]), (1, 2), "{run}");
            // In the problem state.
            let (mut cpu, mem) = supervisor(&program, false);
            cpu.psw.problem = true;
            cpu.gpr[2] = 0x1234_56FF;
            assert_eq!(
                steps(&mut cpu, &mem, 3, run),
                (2, Step::ProgramInterruption(P::PrivilegedOperation)),
                "{run}"
            );
            assert_eq!(cpu.gpr[2], 0x1234_56FF, "{run}");
            // With the extraction authority.
            let (mut cpu, mem) = supervisor(&program, false);
            cpu.psw.problem = true;
            cpu.psw.key = 9;
            cpu.cr[0] |= 0x0800_0000;
            assert_eq!(steps(&mut cpu, &mem, 3, run), (3, Step::Executed), "{run}");
            assert_eq!((cpu.gpr[2], cpu.gpr[4]), (0x90, 2), "{run}");
        }
    }

    /// What a program can tell of a CPU and of the first 64K of storage.
    fn told(cpu: &Cpu, mem: &MainStorage) -> (impl PartialEq + std::fmt::Debug, Vec<u8>) {
        let mut storage = vec![0u8; 0x10000];
        mem.read(0, &mut storage).unwrap();
        let cpu = (
            cpu.psw,
            (0..16).map(|r| cpu.gpr[r]).collect::<Vec<_>>(),
            cpu.cr,
            (cpu.tod.value, cpu.cpu_timer, cpu.clock_comparator),
            (cpu.interrupt_key_pending, cpu.interval_timer_pending),
        );
        (cpu, storage)
    }

    /// A run executes the instruction that ends it as a step does, and
    /// what that instruction made due is taken before the next: after
    /// steps and after a run the machine is the same, with as many steps
    /// made and the same last one.
    #[test]
    fn the_instruction_that_ends_a_run() {
        use crate::ProgramException as P;
        const LA_1: [u8; 4] = [0x41, 0x10, 0x00, 0x01];
        const LA_2: [u8; 4] = [0x41, 0x20, 0x00, 0x02];
        // STOSM X'100'(12),X'01': the external mask.
        const STOSM: [u8; 4] = [0xAD, 0x01, 0xC1, 0x00];
        // EXRL 0,*+X'10'.
        const EXRL: [u8; 6] = [0xC6, 0x00, 0x00, 0x00, 0x00, 0x08];
        fn execute_extensions() -> u8 {
            let facility = crate::S370_FACILITIES
                .iter()
                .find(|f| f.id == "execute-extensions");
            facility.unwrap().index
        }
        const LPSW: [u8; 4] = [0x82, 0x00, 0xC2, 0x00];
        // Where the PSWs that are loaded go: LA 3,3.
        const ON: [u8; 8] = [0, 0, 0, 0, 0, 0, 0x18, 0x00];
        let invalid = [0x80, 0x08, 0, 0, 0, 0, 0x18, 0x00];
        type Prepare = fn(&mut Cpu, &MainStorage);
        // What it is, the program, what is prepared, the steps asked for,
        // the steps made and the last of them.
        type Case = (&'static str, Vec<u8>, Prepare, u64, (u64, Step));
        let key: Prepare = |cpu, _| cpu.press_interrupt_key();
        let none: Prepare = |_, _| ();
        let cases: Vec<Case> = vec![
            (
                "STOSM enables the CPU for what is pending",
                [LA_1, STOSM, LA_2].concat(),
                key,
                5,
                (3, Step::ExternalInterruption(0x0040)),
            ),
            (
                "and the steps end with it",
                [LA_1, STOSM, LA_2].concat(),
                key,
                2,
                (2, Step::Executed),
            ),
            (
                "STOSM with nothing pending",
                [LA_1, STOSM, LA_2].concat(),
                none,
                3,
                (3, Step::Executed),
            ),
            (
                "the CPU timer is due once STOSM has enabled the CPU",
                [LA_1, STOSM, LA_2].concat(),
                |cpu, _| {
                    cpu.cpu_timer = u64::MAX;
                    cpu.cr[0] |= 0x0000_0400;
                },
                5,
                (3, Step::ExternalInterruption(0x1005)),
            ),
            (
                // EX 0,X'10'(11), its target STOSM.
                "EXECUTE of STOSM",
                [[0x44, 0x00, 0xB0, 0x10], LA_2, LA_2, LA_2, STOSM].concat(),
                key,
                5,
                (2, Step::ExternalInterruption(0x0040)),
            ),
            (
                "LPSW with another key",
                [LA_1, LPSW].concat(),
                |_, mem| mem.write(0x2200, &[0, 0x30, 0, 0, 0, 0, 0x18, 0]).unwrap(),
                3,
                (3, Step::Executed),
            ),
            (
                "LPSW into the wait state",
                [LA_1, LPSW].concat(),
                |_, mem| mem.write(0x2200, &[0, 0x02, 0, 0, 0, 0, 0x18, 0]).unwrap(),
                5,
                (3, Step::Wait),
            ),
            (
                "LPSW of a PSW that is not valid",
                [LA_1, LPSW].concat(),
                |_, mem| {
                    mem.write(0x2200, &[0x80, 0x08, 0, 0, 0, 0, 0x18, 0])
                        .unwrap()
                },
                5,
                (2, Step::ProgramInterruption(P::Specification)),
            ),
            (
                "LPSW in the problem state",
                [LA_1, LPSW].concat(),
                |cpu, mem| {
                    mem.write(0x2200, &ON).unwrap();
                    cpu.psw.problem = true;
                },
                5,
                (2, Step::ProgramInterruption(P::PrivilegedOperation)),
            ),
            (
                "SVC",
                [&LA_1[..], &[0x0A, 0x05]].concat(),
                none,
                5,
                (2, Step::SupervisorCall(5)),
            ),
            (
                // TIO X'00E': no such device, condition code 3.
                "an I/O instruction, which is the step's",
                [LA_1, [0x9D, 0x00, 0x00, 0x0E], LA_2].concat(),
                none,
                3,
                (3, Step::Executed),
            ),
            (
                // EX 0,X'10'(11), its target TIO X'00E'.
                "EXECUTE of an I/O instruction",
                [
                    [0x44, 0x00, 0xB0, 0x10],
                    LA_2,
                    LA_2,
                    LA_2,
                    [0x9D, 0x00, 0x00, 0x0E],
                ]
                .concat(),
                none,
                2,
                (2, Step::Executed),
            ),
            (
                // EXRL 0,*+X'10', its target STOSM.
                "EXECUTE RELATIVE LONG of STOSM",
                [&EXRL[..], &[0x07, 0x00], &LA_2, &LA_2, &STOSM].concat(),
                |cpu, _| {
                    cpu.facilities.insert(execute_extensions());
                    cpu.press_interrupt_key();
                },
                5,
                (2, Step::ExternalInterruption(0x0040)),
            ),
            (
                // EXRL 0,*+X'10', its target TIO X'00E'.
                "EXECUTE RELATIVE LONG of an I/O instruction",
                [
                    &EXRL[..],
                    &[0x07, 0x00],
                    &LA_2,
                    &LA_2,
                    &[0x9D, 0x00, 0x00, 0x0E],
                ]
                .concat(),
                |cpu, _| {
                    cpu.facilities.insert(execute_extensions());
                },
                2,
                (2, Step::Executed),
            ),
            (
                // STPT X'100'(12)
                "STPT stores the timer after the instructions before it",
                [LA_1, LA_2, [0xB2, 0x09, 0xC1, 0x00], LA_2].concat(),
                |cpu, _| cpu.cpu_timer = 0x1000_0000,
                4,
                (4, Step::Executed),
            ),
        ];
        // In the BC mode, and in the EC mode with DAT on.
        for (what, program, prepare, n, expected) in cases {
            for dat in [false, true] {
                let machine = || {
                    let (mut cpu, mem) = supervisor(&program, dat);
                    mem.write(0x1800, &[0x41, 0x30, 0x00, 0x03]).unwrap();
                    for new in [88, 96, 104] {
                        mem.write(new, &ON).unwrap();
                    }
                    prepare(&mut cpu, &mem);
                    (cpu, mem)
                };
                let (mut one, mem_one) = machine();
                let (mut all, mem_all) = machine();
                let what = format!("{what}, DAT {dat}");
                assert_eq!(steps(&mut one, &mem_one, n, false), expected, "{what}");
                assert_eq!(steps(&mut all, &mem_all, n, true), expected, "{what}");
                let (a, b) = (told(&one, &mem_one), told(&all, &mem_all));
                assert_eq!(a.0, b.0, "{what}");
                assert_eq!(one.instructions(), all.instructions(), "{what}");
                assert!(a.1 == b.1, "{what}: storage");
            }
        }
        // An interruption that cannot be taken: nothing executed, and no
        // time for it.
        for run in [false, true] {
            let (mut cpu, mem) = supervisor(&[&LA_1[..], &[0x0A, 0x05]].concat(), false);
            mem.write(96, &invalid).unwrap();
            mem.write(104, &invalid).unwrap();
            let tod = cpu.tod.value;
            let (n, step) = steps(&mut cpu, &mem, 5, run);
            assert!(
                matches!((n, &step), (2, Step::Unimplemented(_))),
                "{step:?}"
            );
            assert_eq!(cpu.psw.address, 0x1004, "{run}");
            assert_eq!(cpu.tod.value, tod + cpu.instruction_time(), "{run}");
            assert_eq!(cpu.instructions(), 1, "{run}");
        }
        // What the access cache has of the key before LPSW does not serve
        // the step after the run: ST 1,X'104'(12); LPSW; STCK X'100'(12),
        // the block protected against the key that LPSW loads.
        for run in [false, true] {
            let program = [[0x50, 0x10, 0xC1, 0x04], LPSW, [0, 0, 0, 0]].concat();
            let (mut cpu, mem) = supervisor(&program, false);
            mem.write(0x1800, &[0xB2, 0x05, 0xC1, 0x00]).unwrap();
            mem.write(0x2200, &[0, 0x30, 0, 0, 0, 0, 0x18, 0]).unwrap();
            mem.set_key(0x2000, ferrite_mem::StorageKey::from_byte(0x10))
                .unwrap();
            assert_eq!(steps(&mut cpu, &mem, 2, run), (2, Step::Executed), "{run}");
            assert_eq!(
                cpu.step(&mem),
                Step::ProgramInterruption(P::Protection),
                "{run}"
            );
        }
    }

    /// The instruction that ends a run is the one in storage, also where
    /// the instruction before it has just written it and the run's block
    /// kept it as it was: an SVC with another code, and an EXECUTE with
    /// another target.
    #[test]
    fn the_instruction_that_ends_a_run_written_just_before() {
        for run in [false, true] {
            // +4: MVI X'009'(11),X'09'; +8: SVC 5, whose new PSW leads to
            // the MVI.
            let program = [0, 0, 0, 0, 0x92, 0x09, 0xB0, 0x09, 0x0A, 0x05];
            let (mut cpu, mem) = supervisor(&program, false);
            mem.write(96, &[0, 0, 0, 0, 0, 0, 0x10, 0x04]).unwrap();
            cpu.psw.address = 0x1008;
            assert_eq!(
                steps(&mut cpu, &mem, 5, run),
                (1, Step::SupervisorCall(5)),
                "{run}"
            );
            assert_eq!(
                steps(&mut cpu, &mem, 5, run),
                (2, Step::SupervisorCall(9)),
                "{run}"
            );
            // +0: MVI X'007'(11),X'24'; +4: EX 0,X'020'(11); +8: LA 2,2;
            // +X'20': STOSM X'100'(12),X'01'; +X'24': STOSM ...,X'02'.
            let mut program = vec![0u8; 0x28];
            program[0..4].copy_from_slice(&[0x92, 0x24, 0xB0, 0x07]);
            program[4..8].copy_from_slice(&[0x44, 0x00, 0xB0, 0x20]);
            program[8..12].copy_from_slice(&[0x41, 0x20, 0x00, 0x02]);
            program[0x20..0x24].copy_from_slice(&[0xAD, 0x01, 0xC1, 0x00]);
            program[0x24..0x28].copy_from_slice(&[0xAD, 0x02, 0xC1, 0x00]);
            let (mut cpu, mem) = supervisor(&program, false);
            cpu.psw.address = 0x1004;
            assert_eq!(steps(&mut cpu, &mem, 2, run), (2, Step::Executed), "{run}");
            assert_eq!((cpu.psw.system_mask, cpu.gpr[2]), (0x01, 2), "{run}");
            cpu.psw.address = 0x1000;
            cpu.psw.system_mask = 0;
            assert_eq!(steps(&mut cpu, &mem, 3, run), (3, Step::Executed), "{run}");
            assert_eq!(cpu.psw.system_mask, 0x02, "{run}");
        }
    }

    /// The instructions of the supervisor that a run executes in the
    /// supervisor state and goes on after (LRA, STNSM, SPKA, IPK) have no
    /// handler and are not among those that a run executes whatever the
    /// state: [`Cpu::operation`] checks them.
    #[test]
    fn the_supervisor_instructions_of_a_run() {
        for (b0, b1) in [(0xACu8, 0u8), (0xB1, 0), (0xB2, 0x0A), (0xB2, 0x0B)] {
            let e = S370_TABLES.lookup(b0, b1).unwrap();
            assert!(e.privileged || e.semiprivileged, "{}", e.mnemonic);
            assert!(!RUNNABLE[usize::from(b0)], "{}", e.mnemonic);
            let mut bytes = [0u8; 6];
            (bytes[0], bytes[1]) = (b0, b1);
            assert!(runner(Text::new(bytes, 4)).is_some(), "{}", e.mnemonic);
            assert!(stepper(Text::new(bytes, 4)).is_none(), "{}", e.mnemonic);
        }
        // Of X'B2', SPKA and IPK alone.
        for b1 in (0..=255u8).filter(|&b| b != 0x0A && b != 0x0B) {
            assert!(runner(Text::new([0xB2, b1, 0, 0, 0, 0], 4)).is_none());
        }
    }

    /// A handler (and its stepper) runs without the checks of
    /// [`Cpu::operation`]: only for instructions that are not privileged,
    /// of a facility that every configuration has (D56: a standard one
    /// that cannot be removed). A facility that becomes removable needs
    /// its handlers checked against the configuration first.
    #[test]
    fn handlers_only_for_unprivileged_instructions_of_facilities_always_installed() {
        use ferrite_isa::FacilityState;
        for (op, h) in HANDLERS.iter().enumerate() {
            if h.is_none() {
                continue;
            }
            for b1 in 0..=255u8 {
                let e = S370_TABLES
                    .lookup(op as u8, b1)
                    .unwrap_or_else(|| panic!("{op:02X} is no S/370 instruction"));
                assert!(!e.privileged, "{op:02X} {} is privileged", e.mnemonic);
                assert!(
                    e.facility.state == FacilityState::Standard && !e.facility.removable,
                    "{op:02X} {}: facility {}",
                    e.mnemonic,
                    e.facility.id
                );
            }
        }
    }
}
