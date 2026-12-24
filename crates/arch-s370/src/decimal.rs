//! S/370 decimal instructions (GA22-7000-10, chapter 8): ZERO AND ADD,
//! COMPARE, ADD, SUBTRACT, MULTIPLY and DIVIDE DECIMAL, SHIFT AND ROUND
//! DECIMAL, EDIT and EDIT AND MARK.
//!
//! A packed decimal operand has 1 to 16 bytes: up to 31 digits and a sign
//! in the rightmost four bits ("Decimal Codes", p. 8-2). Operands are
//! validated and processed as integers; results always get the preferred
//! sign codes.
//!
//! The arithmetic instructions check all operands before anything is
//! stored, so that an exception leaves storage unchanged.
//!
//! Model choices, as observed on the oracle:
//! - the operands are fetched and validated in turn, first operand first;
//!   the first operand is checked for store access only when the result
//!   is stored (access and data exceptions have no defined order,
//!   p. 6-31);
//! - EDIT checks each result byte for store access and stores it as it is
//!   produced, so that an exception for the source leaves the result bytes
//!   stored so far; but when the source may extend over a 2K block
//!   boundary (it is at most as long as the pattern), the result is stored
//!   only on completion. A pattern that extends over a 2K block boundary
//!   is checked for store access before it is processed. EDIT AND MARK
//!   sets GR1 when a byte is marked.

use ferrite_mem::MainStorage;

use crate::compare::Used;
use crate::cpu::{ADDR_MASK, Cpu, Exec, Extent, ProgramException as P, Stop, exc};
use crate::psw::Psw;

/// Preferred plus sign.
const PLUS: u8 = 0xC;
/// Preferred minus sign.
const MINUS: u8 = 0xD;

/// EDIT pattern characters (p. 8-6).
const DIGIT_SELECTOR: u8 = 0x20;
const SIGNIFICANCE_STARTER: u8 = 0x21;
const FIELD_SEPARATOR: u8 = 0x22;

/// A validated packed decimal number.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Packed {
    magnitude: u128,
    negative: bool,
}

impl Packed {
    /// The signed value. A negative zero is zero.
    pub(crate) fn value(self) -> i128 {
        let v = self.magnitude as i128;
        if self.negative { -v } else { v }
    }
}

/// Validates and decodes a packed decimal operand. Digits are 0-9; signs
/// are 1010-1111, of which 1011 and 1101 are minus (p. 8-2). An invalid
/// sign or digit is a data exception (p. 6-18).
pub(crate) fn decode(bytes: &[u8]) -> Exec<Packed> {
    let (last, digits) = bytes.split_last().expect("operand of at least one byte");
    let sign = last & 0x0F;
    if sign < 0xA {
        return Err(exc(P::Data));
    }
    let mut magnitude = 0u128;
    for &b in digits {
        let (hi, lo) = (b >> 4, b & 0x0F);
        if hi > 9 || lo > 9 {
            return Err(exc(P::Data));
        }
        magnitude = magnitude * 100 + u128::from(hi * 10 + lo);
    }
    if last >> 4 > 9 {
        return Err(exc(P::Data));
    }
    magnitude = magnitude * 10 + u128::from(last >> 4);
    Ok(Packed {
        magnitude,
        negative: sign == 0xB || sign == 0xD,
    })
}

/// The powers of ten up to 10^32 (SRP shifts right by up to 32 digits).
const POW10: [u128; 33] = {
    let mut t = [1u128; 33];
    let mut k = 1;
    while k < 33 {
        t[k] = t[k - 1] * 10;
        k += 1;
    }
    t
};

/// Encodes a magnitude of at most 2n-1 digits into the first `n` bytes
/// of an operand, with the preferred sign. The digits come from words of
/// 19 digits, whose divisions by ten are multiplications.
fn encode(magnitude: u128, negative: bool, n: usize) -> [u8; 16] {
    let (mut low, mut high) = match u64::try_from(magnitude) {
        Ok(m) if m < 10_000_000_000_000_000_000 => (m, 0),
        _ => (
            (magnitude % POW10[19]) as u64,
            (magnitude / POW10[19]) as u64,
        ),
    };
    let mut k = 0;
    let mut digit = || {
        let d = if k < 19 {
            let d = low % 10;
            low /= 10;
            d
        } else {
            let d = high % 10;
            high /= 10;
            d
        };
        k += 1;
        d as u8
    };
    let mut out = [0u8; 16];
    let sign = if negative { MINUS } else { PLUS };
    out[n - 1] = digit() << 4 | sign;
    for b in out[..n - 1].iter_mut().rev() {
        let right = digit();
        *b = digit() << 4 | right;
    }
    out
}

/// 10 to the power of the number of digits in `n` bytes (2n-1).
fn capacity(n: usize) -> u128 {
    POW10[2 * n - 1]
}

/// Whether the operands of a decimal arithmetic instruction overlap in a
/// way that is not permitted: they may overlap only with coincident
/// rightmost bytes, and for ZERO AND ADD also when the first operand's
/// rightmost byte is at or to the right of the second's (p. 8-3).
fn improper_overlap(a1: u32, n1: u32, a2: u32, n2: u32, zap: bool) -> bool {
    let overlap = a2.wrapping_sub(a1) & ADDR_MASK < n1 || a1.wrapping_sub(a2) & ADDR_MASK < n2;
    if !overlap {
        return false;
    }
    let right1 = a1.wrapping_add(n1 - 1) & ADDR_MASK;
    let right2 = a2.wrapping_add(n2 - 1) & ADDR_MASK;
    // The operands are at most 16 bytes apart, so a small difference
    // modulo 2^24 means "at or to the right".
    let at_or_right = right1.wrapping_sub(right2) & ADDR_MASK < 16;
    right1 != right2 && !(zap && at_or_right)
}

impl Cpu {
    /// Writes checked absolute locations.
    fn write_all(&self, mem: &MainStorage, abs: &Extent, data: &[u8]) {
        for (a, &b) in abs.addresses().zip(data) {
            self.wr(mem, a, b);
        }
    }

    /// Condition code and decimal-overflow interruption of AP, SP, ZAP and
    /// SRP. The operation is completed in either case (p. 8-3).
    fn decimal_result(&mut self, magnitude: u128, negative: bool, overflow: bool) -> Exec {
        if overflow {
            self.psw.cc = 3;
            if self.psw.program_mask & Psw::DECIMAL_OVERFLOW != 0 {
                return Err(exc(P::DecimalOverflow));
            }
            return Ok(());
        }
        self.psw.cc = match (magnitude, negative) {
            (0, _) => 0,
            (_, true) => 1,
            _ => 2,
        };
        Ok(())
    }

    /// Stores a decimal result at `addr`.
    fn store_decimal(&self, mem: &MainStorage, addr: u32, data: &[u8]) -> Exec {
        self.store(mem, addr, data)
    }

    /// Fetches a decimal operand of `n` bytes at `addr` (1 to 16).
    fn fetch_decimal(&self, mem: &MainStorage, addr: u32, n: u32) -> Exec<[u8; 16]> {
        let mut b = [0u8; 16];
        self.fetch(mem, addr, &mut b[..n as usize])?;
        Ok(b)
    }

    /// Stores the result of AP, SP or ZAP in the `n1` bytes at `a1`. Digits
    /// beyond the first operand are lost with decimal overflow. A zero
    /// result is positive, unless overflow occurred: then it gets the sign
    /// of the correct result (pp. 8-5, 8-11, 8-12).
    fn store_sum(&mut self, mem: &MainStorage, a1: u32, n1: u32, value: i128) -> Exec {
        let n1 = n1 as usize;
        let cap = capacity(n1);
        let all = value.unsigned_abs();
        let (magnitude, overflow) = if all < cap {
            (all, false)
        } else {
            (all % cap, true)
        };
        let negative = value < 0 && (magnitude != 0 || overflow);
        self.store_decimal(mem, a1, &encode(magnitude, negative, n1)[..n1])?;
        self.decimal_result(magnitude, negative, overflow)
    }

    /// ZAP, CP, AP, SP, MP and DP with operands of `n1` and `n2` bytes.
    pub(crate) fn decimal(
        &mut self,
        mem: &MainStorage,
        op: u8,
        a1: u32,
        n1: u32,
        a2: u32,
        n2: u32,
    ) -> Exec {
        // MP, DP: L2 at most 7 and less than L1 (pp. 8-5, 8-10).
        if matches!(op, 0xFC | 0xFD) && (n2 > 8 || n2 >= n1) {
            return Err(exc(P::Specification));
        }
        // ZAP does not fetch the first operand.
        let (b1, x1) = if op == 0xF8 {
            let zero = Packed {
                magnitude: 0,
                negative: false,
            };
            ([0u8; 16], zero)
        } else {
            let b1 = self.fetch_decimal(mem, a1, n1)?;
            let x1 = decode(&b1[..n1 as usize])?;
            (b1, x1)
        };
        let x2 = decode(&self.fetch_decimal(mem, a2, n2)?[..n2 as usize])?;
        if improper_overlap(a1, n1, a2, n2, op == 0xF8) {
            return Err(exc(P::Data));
        }
        match op {
            // ZAP (p. 8-12)
            0xF8 => self.store_sum(mem, a1, n1, x2.value()),
            // CP (p. 8-5): a negative zero equals a positive zero.
            0xF9 => {
                self.psw.cc = match x1.value().cmp(&x2.value()) {
                    std::cmp::Ordering::Equal => 0,
                    std::cmp::Ordering::Less => 1,
                    std::cmp::Ordering::Greater => 2,
                };
                Ok(())
            }
            // AP, SP (pp. 8-5, 8-11)
            0xFA => self.store_sum(mem, a1, n1, x1.value() + x2.value()),
            0xFB => self.store_sum(mem, a1, n1, x1.value() - x2.value()),
            // MP (p. 8-10): the multiplicand needs at least L2+1 bytes of
            // leftmost zeros, so the product cannot overflow. Its sign
            // follows the rules of algebra, also for a zero product. The
            // condition code is unchanged.
            0xFC => {
                if b1[..n2 as usize].iter().any(|&b| b != 0) {
                    return Err(exc(P::Data));
                }
                let product = x1.magnitude * x2.magnitude;
                let negative = x1.negative != x2.negative;
                let n1 = n1 as usize;
                self.store_decimal(mem, a1, &encode(product, negative, n1)[..n1])
            }
            // DP (pp. 8-5, 8-6): quotient in the leftmost L1-L2 bytes,
            // remainder in the rightmost L2+1 bytes. Decimal divide, with
            // the operation suppressed, for a zero divisor or a quotient
            // that does not fit. The quotient sign is algebraic, the
            // remainder has the dividend's sign, also when zero.
            _ => {
                let (q_len, r_len) = ((n1 - n2) as usize, n2 as usize);
                if x2.magnitude == 0 || x1.magnitude / x2.magnitude >= capacity(q_len) {
                    return Err(exc(P::DecimalDivide));
                }
                // The remainder is put after the quotient as a number, by
                // a shift: a copy of a length that the compiler does not
                // know would be a call of the C library's memcpy. Each is
                // in the leftmost bytes of its 16, the others zero; the
                // quotient has 1 to 15 bytes.
                let quotient = u128::from_be_bytes(encode(
                    x1.magnitude / x2.magnitude,
                    x1.negative != x2.negative,
                    q_len,
                ));
                let remainder =
                    u128::from_be_bytes(encode(x1.magnitude % x2.magnitude, x1.negative, r_len));
                let result = (quotient | remainder >> (8 * q_len)).to_be_bytes();
                self.store_decimal(mem, a1, &result[..q_len + r_len])
            }
        }
    }

    /// SHIFT AND ROUND DECIMAL (pp. 8-10, 8-11). The shift is the 6-bit
    /// signed number in bits 26-31 of the second-operand address: positive
    /// shifts left, negative shifts right with the rounding digit added to
    /// the leftmost digit shifted out. A zero result is positive unless
    /// overflow occurred; otherwise the original sign is kept.
    pub(crate) fn shift_and_round(
        &mut self,
        mem: &MainStorage,
        a1: u32,
        n1: u32,
        round: u8,
        shift: u32,
    ) -> Exec {
        let x = decode(&self.fetch_decimal(mem, a1, n1)?[..n1 as usize])?;
        // The rounding digit is checked even when it is not used.
        if round > 9 {
            return Err(exc(P::Data));
        }
        let shift = ((shift & 0x3F) as i32 ^ 0x20) - 0x20;
        let digits = 2 * n1 - 1;
        let (magnitude, overflow) = if shift >= 0 {
            // Digits shifted out on the left are lost (decimal overflow
            // if any of them is nonzero).
            let n = shift as u32;
            if n >= digits {
                (0, x.magnitude != 0)
            } else {
                let keep = POW10[(digits - n) as usize];
                (
                    (x.magnitude % keep) * POW10[n as usize],
                    x.magnitude >= keep,
                )
            }
        } else {
            let n = shift.unsigned_abs();
            let rounded = x.magnitude + u128::from(round) * POW10[n as usize - 1];
            (rounded / POW10[n as usize], false)
        };
        let negative = x.negative && (magnitude != 0 || overflow);
        let n1 = n1 as usize;
        self.store_decimal(mem, a1, &encode(magnitude, negative, n1)[..n1])?;
        self.decimal_result(magnitude, negative, overflow)
    }

    /// EDIT and EDIT AND MARK (pp. 8-6 to 8-9). The pattern of `len` bytes
    /// at `a1` is replaced by the edited result, left to right. Source
    /// digits are fetched from `a2` as the digit selectors and significance
    /// starters need them.
    pub(crate) fn edit(
        &mut self,
        mem: &MainStorage,
        mark: bool,
        len: u32,
        a1: u32,
        a2: u32,
    ) -> Exec {
        // A pattern over a 2K block boundary is checked for store access
        // first (see the model choices above); it is fetched (D218).
        let crosses = (a1 & 0x7FF) + len > 0x800;
        let p1 = if crosses {
            let p1 = self.extent_as(mem, a1, len, Used::Check(true))?;
            self.extent_referenced(a1 & ADDR_MASK, &p1, Used::Fetch);
            p1
        } else {
            self.extent(mem, a1, len, false)?
        };
        let in_place = (a2 & 0x7FF) + len <= 0x800;
        // The first pattern byte is the fill byte; its control function
        // still applies.
        let fill = Self::rd(mem, p1.first());
        let mut significance = false;
        // Whether a nonzero digit occurred in the current field.
        let mut nonzero = false;
        // The right digit of the current source byte, if still to be used.
        let mut pending: Option<u8> = None;
        let mut source = a2;
        // EDMK: the address of the last byte marked.
        let mut marked = None;
        // The result bytes produced: at most 256, as the length code has
        // eight bits.
        let mut result = [0u8; 256];
        let mut produced = 0;
        let outcome: Exec = 'edit: {
            for (i, at) in p1.addresses().enumerate() {
                let byte = Self::rd(mem, at);
                // EDMK: this byte is marked if it is stored.
                let mut this_mark = None;
                let out = match byte {
                    DIGIT_SELECTOR | SIGNIFICANCE_STARTER => {
                        let (digit, plus) = match pending.take() {
                            Some(d) => (d, false),
                            None => {
                                let b = match self.fetch_byte(mem, source) {
                                    Ok(b) => b,
                                    Err(e) => break 'edit Err(e),
                                };
                                source = (source + 1) & ADDR_MASK;
                                let (hi, lo) = (b >> 4, b & 0x0F);
                                // A left digit with a sign code is invalid.
                                if hi > 9 {
                                    break 'edit Err(exc(P::Data));
                                }
                                // A sign code on the right is not a digit;
                                // a plus code turns significance off.
                                if lo <= 9 {
                                    pending = Some(lo);
                                    (hi, false)
                                } else {
                                    (hi, !matches!(lo, 0xB | 0xD))
                                }
                            }
                        };
                        nonzero |= digit != 0;
                        let out = if significance || digit != 0 {
                            if !significance {
                                // EDMK: a digit stored with significance off.
                                this_mark = Some(a1.wrapping_add(i as u32) & ADDR_MASK);
                            }
                            significance = true;
                            0xF0 | digit
                        } else {
                            significance = byte == SIGNIFICANCE_STARTER;
                            fill
                        };
                        if plus {
                            significance = false;
                        }
                        out
                    }
                    FIELD_SEPARATOR => {
                        significance = false;
                        nonzero = false;
                        fill
                    }
                    // Message byte
                    _ if significance => byte,
                    _ => fill,
                };
                // Each result byte is checked for store access when it is
                // produced (see the model choices above).
                if let Err(e) = self.access(mem, a1.wrapping_add(i as u32), true) {
                    break 'edit Err(e);
                }
                result[i] = out;
                produced = i + 1;
                marked = this_mark.or(marked);
            }
            Ok(())
        };
        // A nullifying exception (DAT) leaves everything unchanged; other
        // exceptions terminate the operation with the result bytes and the
        // mark produced so far (see the model choices above).
        if matches!(&outcome, Err(Stop::Exception(e, _)) if e.nullifies()) {
            return outcome;
        }
        if in_place || outcome.is_ok() {
            let stored = self.extent(mem, a1, produced as u32, true)?;
            self.write_all(mem, &stored, &result[..produced]);
        }
        if let (true, Some(addr), true) = (mark, marked, in_place || outcome.is_ok()) {
            self.gpr[1] = (self.gpr[1] & !ADDR_MASK) | addr;
        }
        outcome?;
        // The condition code refers to the last field.
        self.psw.cc = match (nonzero, significance) {
            (false, _) => 0,
            (true, true) => 1,
            (true, false) => 2,
        };
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn packed_codes() {
        let p = |b: &[u8]| decode(b).ok().map(Packed::value);
        assert_eq!(p(&[0x12, 0x3C]), Some(123));
        assert_eq!(p(&[0x12, 0x3B]), Some(-123));
        assert_eq!(p(&[0x0D]), Some(0));
        assert_eq!(p(&[0x12, 0x39]), None);
        assert_eq!(p(&[0x1A, 0x3C]), None);
        assert_eq!(p(&[0xA2, 0x3C]), None);
        assert_eq!(p(&[0x99; 16]), None);
        let mut max = [0x99u8; 16];
        max[15] = 0x9F;
        assert_eq!(p(&max), Some(10i128.pow(31) - 1));
        assert_eq!(encode(123, true, 3)[..3], [0x00, 0x12, 0x3D]);
        assert_eq!(encode(0, false, 1)[..1], [0x0C]);
        // More than 19 digits: from two words.
        let mut big = [0x12u8; 16];
        big[15] = 0x3C;
        let Ok(x) = decode(&big) else { panic!("valid") };
        assert_eq!(encode(x.magnitude, false, 16), big);
    }

    #[test]
    fn overlap() {
        // Coincident rightmost bytes, and disjoint operands.
        assert!(!improper_overlap(100, 4, 102, 2, false));
        assert!(!improper_overlap(100, 4, 104, 2, false));
        assert!(improper_overlap(100, 4, 101, 2, false));
        // ZAP: op1's rightmost byte to the right of op2's.
        assert!(!improper_overlap(100, 4, 101, 2, true));
        assert!(improper_overlap(101, 2, 100, 4, true));
        // Wraparound at 2^24.
        assert!(improper_overlap(0xFF_FFFE, 4, 0, 1, false));
        assert!(!improper_overlap(0xFF_FFFE, 4, 0, 2, false));
    }
}
