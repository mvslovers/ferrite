//! S/370 floating-point instructions (GA22-7000-10, chapter 9):
//! hexadecimal floating point in the short, long and extended formats.
//!
//! A number has a sign, a 7-bit characteristic (the exponent of 16, excess
//! 64) and a fraction of 6, 14 or 28 hexadecimal digits. The floating-point
//! registers are 0, 2, 4 and 6; an extended operand occupies the pair 0/2
//! or 4/6 ("Floating-Point Number Representation", pp. 9-1 to 9-3). With
//! ESA/390's basic floating-point extensions installed there are sixteen
//! registers (`Cpu::fp_registers`).
//!
//! Intermediate results carry one guard digit on the right. Results are
//! truncated, except by LOAD ROUNDED. Exponent overflow, exponent underflow
//! and significance complete the operation; floating-point divide
//! suppresses it (p. 6-19, 6-20, 6-25).
//!
//! The arithmetic of the short and long formats works in 64-bit integers,
//! that of the extended format in 128-bit ones ([`Work`]); the results
//! are the same, the narrower integer is faster. The path of the RR
//! instructions is inlined into each opcode's handler
//! (`general/fast.rs`), which then has only its own case and no calls.

use std::ops::{Add, Shl, Shr, Sub};

use ferrite_arch::hfp;
use ferrite_mem::MainStorage;

use crate::cpu::{Cpu, Exec, ProgramException as P, exc};
use crate::psw::Psw;
use crate::x370::bfpe;

/// Mask of the 56 fraction bits of a long number.
const FRACTION_56: u64 = 0x00FF_FFFF_FFFF_FFFF;

/// Operand formats.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Format {
    Short,
    Long,
    Extended,
}

impl Format {
    /// Number of hexadecimal fraction digits.
    const fn digits(self) -> u32 {
        match self {
            Self::Short => 6,
            Self::Long => 14,
            Self::Extended => 28,
        }
    }
}

/// An unpacked floating-point number. Intermediate results may have a
/// characteristic outside 0-127.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Hfp {
    negative: bool,
    characteristic: i32,
    fraction: u128,
}

/// The true zero: characteristic, fraction and sign zero (p. 9-2).
const TRUE_ZERO: Hfp = Hfp {
    negative: false,
    characteristic: 0,
    fraction: 0,
};

/// The integer that an operation works in: a fraction with its guard
/// digit and a carry digit. The short and long formats' (8 and 16 digits)
/// fit 64 bits, the extended format's 128. The arithmetic is the same in
/// both.
trait Work:
    Copy
    + Ord
    + Add<Output = Self>
    + Sub<Output = Self>
    + Shl<u32, Output = Self>
    + Shr<u32, Output = Self>
{
    const ZERO: Self;
    /// The fraction of an unpacked number, which must fit.
    fn of(fraction: u128) -> Self;
    /// The fraction of an unpacked number.
    fn fraction(self) -> u128;
}

impl Work for u64 {
    const ZERO: Self = 0;
    #[inline(always)]
    fn of(fraction: u128) -> Self {
        fraction as u64
    }
    #[inline(always)]
    fn fraction(self) -> u128 {
        u128::from(self)
    }
}

impl Work for u128 {
    const ZERO: Self = 0;
    #[inline(always)]
    fn of(fraction: u128) -> Self {
        fraction
    }
    #[inline(always)]
    fn fraction(self) -> u128 {
        self
    }
}

/// A fraction shifted left until the leftmost of its `digits` digits is
/// nonzero, and the number of digits shifted. The fraction must not be
/// zero. A digit at a time: most numbers need none or one.
#[inline(always)]
fn normalized<W: Work>(mut fraction: W, digits: u32) -> (W, u32) {
    let mut shift = 0;
    while fraction >> (4 * (digits - 1)) == W::ZERO {
        fraction = fraction << 4;
        shift += 1;
    }
    (fraction, shift)
}

impl Hfp {
    /// Unpacks a short number (bits 0-31) or a long number.
    fn unpack(v: u64, format: Format) -> Self {
        match format {
            Format::Short => {
                let w = (v >> 32) as u32;
                Self {
                    negative: w >> 31 != 0,
                    characteristic: ((w >> 24) & 0x7F) as i32,
                    fraction: u128::from(w & 0x00FF_FFFF),
                }
            }
            _ => Self {
                negative: v >> 63 != 0,
                characteristic: ((v >> 56) & 0x7F) as i32,
                fraction: u128::from(v & FRACTION_56),
            },
        }
    }

    /// Packs into the leftmost 32 bits (short) or all 64 bits (long); the
    /// characteristic must be in range.
    fn pack(self, format: Format) -> u64 {
        let sign = u64::from(self.negative);
        let characteristic = self.characteristic as u64 & 0x7F;
        match format {
            Format::Short => {
                ((sign << 31) | (characteristic << 24) | (self.fraction as u64 & 0x00FF_FFFF)) << 32
            }
            _ => (sign << 63) | (characteristic << 56) | (self.fraction as u64 & FRACTION_56),
        }
    }

    /// Shifts the fraction of at most `digits` digits left until its
    /// leftmost digit of those is nonzero, decreasing the characteristic.
    /// The fraction must not be zero.
    #[inline(always)]
    fn normalize(self, digits: u32) -> Self {
        let (fraction, shift) = if digits <= 16 {
            let (f, shift) = normalized(self.fraction as u64, digits);
            (u128::from(f), shift)
        } else {
            normalized(self.fraction, digits)
        };
        Self {
            fraction,
            characteristic: self.characteristic - shift as i32,
            ..self
        }
    }
}

/// Right shift of a fraction by `n` digits, `n` not negative; everything
/// is shifted out when `n` reaches `digits`.
#[inline(always)]
fn shift_right<W: Work>(fraction: W, n: i32, digits: u32) -> W {
    if n as u32 >= digits {
        W::ZERO
    } else {
        fraction >> (4 * n as u32)
    }
}

/// The 256-bit product of two 128-bit numbers, as (high, low).
fn multiply_wide(a: u128, b: u128) -> (u128, u128) {
    const M: u128 = u64::MAX as u128;
    let (a1, a0) = (a >> 64, a & M);
    let (b1, b0) = (b >> 64, b & M);
    let p00 = a0 * b0;
    let p01 = a0 * b1;
    let p10 = a1 * b0;
    let middle = (p00 >> 64) + (p01 & M) + (p10 & M);
    let low = (p00 & M) | (middle << 64);
    let high = a1 * b1 + (p01 >> 64) + (p10 >> 64) + (middle >> 64);
    (high, low)
}

/// The quotient of two numbers with fractions of `digits` digits, before
/// its characteristic is checked: the operands are normalized, the
/// characteristic is the difference of theirs plus 64, all digits of both
/// fractions take part, and the fraction is truncated to `digits` digits.
/// A dividend fraction not less than the divisor's gives a quotient digit
/// left of the fraction: the characteristic is one more. `None` for a
/// zero divisor fraction; a zero dividend fraction gives the true zero.
/// No CPU: the caller applies the program mask (GA22-7000-10, p. 9-9;
/// for the extended format SA22-7085-1, p. 9-9).
#[inline(always)]
fn quotient(a: Hfp, b: Hfp, digits: u32) -> Option<Hfp> {
    if b.fraction == 0 {
        return None;
    }
    if a.fraction == 0 {
        return Some(TRUE_ZERO);
    }
    let (a, b) = (a.normalize(digits), b.normalize(digits));
    let mut characteristic = a.characteristic - b.characteristic + 64;
    let whole = a.fraction >= b.fraction;
    if whole {
        characteristic += 1;
    }
    let mut more = digits - u32::from(whole);
    let fraction = if digits <= 6 {
        // A short dividend with 6 more digits fits 64 bits.
        u128::from(((a.fraction as u64) << (4 * more)) / b.fraction as u64)
    } else if digits <= 14 {
        (a.fraction << (4 * more)) / b.fraction
    } else {
        // An extended dividend with 28 more digits does not fit 128 bits:
        // four digits at a time. A remainder is less than the divisor, of
        // 112 bits, so with four more digits it fits.
        let mut fraction = a.fraction / b.fraction;
        let mut remainder = a.fraction - fraction * b.fraction;
        while more > 0 {
            let bits = 4 * more.min(4);
            remainder <<= bits;
            let next = remainder / b.fraction;
            remainder -= next * b.fraction;
            fraction = (fraction << bits) | next;
            more -= bits / 4;
        }
        fraction
    };
    Some(Hfp {
        negative: a.negative != b.negative,
        characteristic,
        fraction,
    })
}

impl Cpu {
    // ----------------------------------------------------------------
    // Registers and operands
    // ----------------------------------------------------------------

    /// The floating-point registers that an instruction names, each
    /// with the format of its operand. S/370 has the registers 0, 2, 4
    /// and 6, and an extended operand in the pair 0 and 2, or 4 and 6
    /// (p. 9-2). With ESA/390's basic floating-point extensions there
    /// are sixteen, and "An instruction specifying a floating-point
    /// operand in the extended format must designate register 0 or 4,
    /// if only registers 0, 2, 4, and 6 are installed, or register 0, 1,
    /// 4, 5, 8, 9, 12, or 13 if all registers are installed; otherwise,
    /// a specification exception is recognized" (SA22-7201-08, p. 9-3):
    /// a pair is the registers n and n + 2. An additional register
    /// needs the AFP-register-control bit ([`Cpu::additional_register`]).
    ///
    /// "If the conditions for both a data exception and a specification
    /// exception exist, it is unpredictable which exception is reported"
    /// (p. 9-3). Model choice: the specification exception, for every
    /// operand, before the data exception. The oracle has the one order
    /// for some instructions and the other for others.
    #[inline(always)]
    pub(crate) fn fp_registers<const N: usize>(&self, operands: [(usize, Format); N]) -> Exec {
        let mut additional = false;
        for (r, format) in operands {
            if format == Format::Extended && r & 0x2 != 0 {
                return Err(exc(P::Specification));
            }
            additional |= bfpe::additional(r);
        }
        if additional {
            self.additional_register()?;
        }
        Ok(())
    }

    #[inline(always)]
    fn read_fpr(&self, r: usize, format: Format) -> Hfp {
        let high = self.fp_reg(r);
        match format {
            Format::Extended => {
                // The sign and characteristic of the low-order part are
                // ignored.
                let low = self.fp_reg(r + 2);
                let mut x = Hfp::unpack(high, Format::Long);
                x.fraction = (x.fraction << 56) | u128::from(low & FRACTION_56);
                x
            }
            _ => Hfp::unpack(high, format),
        }
    }

    /// Writes a result whose characteristic is in range. A short result
    /// replaces bits 0-31 only. An extended result gets a low-order part
    /// with the same sign and a characteristic 14 smaller, modulo 128
    /// (p. 9-3); `true_zero` makes both parts zero.
    #[inline(always)]
    fn write_fpr(&mut self, r: usize, format: Format, x: Hfp, true_zero: bool) {
        match format {
            Format::Short => {
                let right = self.fp_reg(r) & 0xFFFF_FFFF;
                self.set_fp_reg(r, right | x.pack(Format::Short));
            }
            Format::Long => self.set_fp_reg(r, x.pack(Format::Long)),
            Format::Extended => {
                let high = Hfp {
                    fraction: x.fraction >> 56,
                    ..x
                };
                self.set_fp_reg(r, high.pack(Format::Long));
                let low = if true_zero {
                    0
                } else {
                    Hfp {
                        characteristic: (x.characteristic + 128 - 14) & 0x7F,
                        fraction: x.fraction & u128::from(FRACTION_56),
                        ..x
                    }
                    .pack(Format::Long)
                };
                self.set_fp_reg(r + 2, low);
            }
        }
    }

    /// Fetches a short or long storage operand.
    fn fetch_fp(&self, mem: &MainStorage, addr: u32, format: Format) -> Exec<Hfp> {
        let v = match format {
            Format::Short => self.fetch_be::<4>(mem, addr)? << 32,
            _ => self.fetch_be::<8>(mem, addr)?,
        };
        Ok(Hfp::unpack(v, format))
    }

    // ----------------------------------------------------------------
    // Arithmetic
    // ----------------------------------------------------------------

    /// Exponent overflow and underflow of a nonzero result. Overflow: the
    /// characteristic is 128 too small, interruption. Underflow: with the
    /// exponent-underflow mask, the characteristic is 128 too large and an
    /// interruption follows; without it, the result is a true zero
    /// (pp. 9-1, 9-2).
    #[inline(always)]
    fn exponent_range(&self, mut x: Hfp) -> (Hfp, Option<P>) {
        if x.characteristic > 127 {
            x.characteristic -= 128;
            (x, Some(P::ExponentOverflow))
        } else if x.characteristic < 0 {
            if self.psw.program_mask & Psw::EXPONENT_UNDERFLOW != 0 {
                x.characteristic += 128;
                (x, Some(P::ExponentUnderflow))
            } else {
                (TRUE_ZERO, None)
            }
        } else {
            (x, None)
        }
    }

    /// ADD and SUBTRACT, normalized or unnormalized (pp. 9-6 to 9-8,
    /// 9-14, 9-15). The operand with the smaller characteristic is shifted
    /// right; the leftmost digit shifted out is the guard digit. A carry
    /// shifts the sum right by one digit. A normalized result is shifted
    /// left including the guard digit. A zero result is a true zero unless
    /// the significance mask is one: then the fraction is zero, the
    /// characteristic is that of the intermediate result and a
    /// significance exception follows. For unnormalized addition the zero
    /// test excludes the guard digit (programming note 3, p. 9-8).
    #[inline(always)]
    fn add(&self, a: Hfp, b: Hfp, format: Format, normalized: bool) -> (Hfp, Option<P>) {
        match format {
            Format::Extended => self.add_in::<u128>(a, b, format, normalized),
            _ => self.add_in::<u64>(a, b, format, normalized),
        }
    }

    /// [`Cpu::add`] in the integer `W`.
    #[inline(always)]
    fn add_in<W: Work>(&self, a: Hfp, b: Hfp, format: Format, normal: bool) -> (Hfp, Option<P>) {
        let n = format.digits();
        let (mut fa, mut fb) = (W::of(a.fraction) << 4, W::of(b.fraction) << 4);
        let mut characteristic = a.characteristic.max(b.characteristic);
        if a.characteristic < b.characteristic {
            fa = shift_right(fa, b.characteristic - a.characteristic, n + 1);
        } else {
            fb = shift_right(fb, a.characteristic - b.characteristic, n + 1);
        }
        let (negative, mut f) = if a.negative == b.negative {
            (a.negative, fa + fb)
        } else if fa >= fb {
            (a.negative, fa - fb)
        } else {
            (b.negative, fb - fa)
        };
        if f >> (4 * (n + 1)) != W::ZERO {
            f = f >> 4;
            characteristic += 1;
        }
        let zero = if normal {
            f == W::ZERO
        } else {
            f >> 4 == W::ZERO
        };
        if zero {
            return if self.psw.program_mask & Psw::SIGNIFICANCE != 0 {
                let x = Hfp {
                    characteristic,
                    ..TRUE_ZERO
                };
                (x, Some(P::Significance))
            } else {
                (TRUE_ZERO, None)
            };
        }
        if normal {
            let shift;
            (f, shift) = normalized(f, n + 1);
            characteristic -= shift as i32;
        }
        let x = Hfp {
            negative,
            characteristic,
            fraction: (f >> 4).fraction(),
        };
        self.exponent_range(x)
    }

    /// COMPARE: like normalized subtraction, guard digit included; zero
    /// fractions are equal whatever their sign and characteristic (p. 9-8).
    /// Short and long only.
    #[inline(always)]
    fn compare_fp(a: Hfp, b: Hfp, format: Format) -> u8 {
        use std::cmp::Ordering::{Equal, Greater, Less};
        let n = format.digits();
        let (mut fa, mut fb) = ((a.fraction as u64) << 4, (b.fraction as u64) << 4);
        if a.characteristic < b.characteristic {
            fa = shift_right(fa, b.characteristic - a.characteristic, n + 1);
        } else {
            fb = shift_right(fb, a.characteristic - b.characteristic, n + 1);
        }
        // The fractions with their signs: of different signs, the negative
        // one is less unless both are zero.
        let order = if a.negative == b.negative {
            let order = fa.cmp(&fb);
            if a.negative { order.reverse() } else { order }
        } else if fa == 0 && fb == 0 {
            Equal
        } else if a.negative {
            Less
        } else {
            Greater
        };
        match order {
            Equal => 0,
            Less => 1,
            Greater => 2,
        }
    }

    /// MULTIPLY (pp. 9-13, 9-14): the operands are normalized first, the
    /// product is exact, a leading zero digit is shifted out, and the
    /// result is truncated to the result format (MER and MXD: exact). A
    /// zero fraction gives a true zero.
    #[inline(always)]
    fn multiply_fp(&self, a: Hfp, b: Hfp, operands: Format, result: Format) -> (Hfp, Option<P>) {
        if a.fraction == 0 || b.fraction == 0 {
            return (TRUE_ZERO, None);
        }
        let n = operands.digits();
        let (a, b) = (a.normalize(n), b.normalize(n));
        let mut characteristic = a.characteristic + b.characteristic - 64;
        let (mut high, mut low) = match operands {
            // A product of short or long fractions, 48 or 112 bits.
            Format::Short | Format::Long => (
                0,
                u128::from(a.fraction as u64) * u128::from(b.fraction as u64),
            ),
            Format::Extended => multiply_wide(a.fraction, b.fraction),
        };
        // Product digits: 2n; shift out one leading zero digit.
        let bits = 8 * n;
        let top = if bits > 128 {
            high >> (bits - 128 - 4)
        } else {
            low >> (bits - 4)
        };
        if top & 0xF == 0 {
            high = (high << 4) | (low >> 124);
            low <<= 4;
            characteristic -= 1;
        }
        let keep = 4 * result.digits();
        let fraction = if bits <= keep {
            low << (keep - bits)
        } else {
            let s = bits - keep;
            (high << (128 - s)) | (low >> s)
        };
        let x = Hfp {
            negative: a.negative != b.negative,
            characteristic,
            fraction,
        };
        self.exponent_range(x)
    }

    /// DIVIDE (p. 9-9): the operands are normalized, a quotient overflow
    /// digit shifts the quotient right by one digit, and the quotient is
    /// truncated. A zero divisor is a floating-point divide exception; a
    /// zero dividend gives a true zero.
    #[inline(always)]
    fn divide_fp(&self, a: Hfp, b: Hfp, format: Format) -> Exec<(Hfp, Option<P>)> {
        // A true zero is in the range of the characteristic.
        match quotient(a, b, format.digits()) {
            None => Err(exc(P::FloatingPointDivide)),
            Some(x) => Ok(self.exponent_range(x)),
        }
    }

    /// DIVIDE, extended (DXR; SA22-7085-1, p. 9-9), an instruction of
    /// 370-XA (`crate::x370`). R1 and R2 must be 0 or 4, or with the
    /// basic floating-point extensions the first of any pair
    /// ([`Cpu::fp_registers`]), else a specification exception before
    /// anything else. A zero divisor
    /// suppresses the operation; a zero dividend gives a true zero. An
    /// exponent overflow and, with its mask, an exponent underflow
    /// complete the operation with the characteristic off by 128 (the
    /// low-order part's is 14 less, modulo 128); an underflow without
    /// the mask gives a true zero, and it is one only when the high-order
    /// characteristic underflows. The condition code stays.
    pub(crate) fn divide_extended(&mut self, r1: usize, r2: usize) -> Exec {
        let extended = Format::Extended;
        self.fp_registers([(r1, extended), (r2, extended)])?;
        let (a, b) = (self.read_fpr(r1, extended), self.read_fpr(r2, extended));
        let r = self.divide_fp(a, b, extended)?;
        self.complete(r1, extended, r, false)
    }

    /// SQUARE ROOT of ESA/390's square-root facility (SQDR, X'B244';
    /// SQER, X'B245'; SA22-7201-08, pp. 18-21 and 18-22): the
    /// normalized and rounded root of the second operand
    /// (`ferrite_arch::hfp`). An operand less than zero is the
    /// HFP-square-root exception, which suppresses the operation. A
    /// short root leaves the register's right half. The condition code
    /// stays. Without the basic-floating-point-extensions facility the
    /// registers are 0, 2, 4 and 6, and another is a specification
    /// exception (p. 18-22); with it they are any of the sixteen
    /// ([`Cpu::fp_registers`]).
    pub(crate) fn square_root(&mut self, long: bool, r1: usize, r2: usize) -> Exec {
        let format = if long { Format::Long } else { Format::Short };
        self.fp_registers([(r1, format), (r2, format)])?;
        let operand = self.fp_reg(r2);
        let root = if long {
            hfp::square_root_long(operand).ok_or(exc(P::SquareRoot))?
        } else {
            let root = hfp::square_root_short((operand >> 32) as u32).ok_or(exc(P::SquareRoot))?;
            (self.fp_reg(r1) & 0xFFFF_FFFF) | u64::from(root) << 32
        };
        self.set_fp_reg(r1, root);
        Ok(())
    }

    /// HALVE (p. 9-10): the fraction is shifted right one bit into the
    /// guard digit, normalized and truncated. Short and long only.
    #[inline(always)]
    fn halve(&self, b: Hfp, format: Format) -> (Hfp, Option<P>) {
        if b.fraction == 0 {
            return (TRUE_ZERO, None);
        }
        let n = format.digits();
        let (f, shift) = normalized(((b.fraction as u64) << 4) >> 1, n + 1);
        let x = Hfp {
            characteristic: b.characteristic - shift as i32,
            fraction: u128::from(f >> 4),
            ..b
        };
        self.exponent_range(x)
    }

    /// LOAD ROUNDED (p. 9-12): a one is added in the leftmost digit
    /// position dropped, the fraction treated as positive. A carry shifts
    /// the fraction right by one digit. No normalization.
    #[inline(always)]
    fn load_rounded(b: Hfp, from: Format) -> (Hfp, Option<P>) {
        match from {
            Format::Long => Self::load_rounded_in::<u64>(b, 32, 14),
            _ => Self::load_rounded_in::<u128>(b, 56, 28),
        }
    }

    /// [`Cpu::load_rounded`] in the integer `W`, of a fraction of `digits`
    /// digits of which the rightmost `drop` bits are dropped.
    #[inline(always)]
    fn load_rounded_in<W: Work>(b: Hfp, drop: u32, digits: u32) -> (Hfp, Option<P>) {
        let mut x = b;
        let mut f = W::of(b.fraction) + W::of(1 << (drop - 1));
        if f >> (4 * digits) != W::ZERO {
            f = f >> 4;
            x.characteristic += 1;
        }
        x.fraction = (f >> drop).fraction();
        if x.characteristic > 127 {
            x.characteristic -= 128;
            return (x, Some(P::ExponentOverflow));
        }
        (x, None)
    }

    /// Writes an arithmetic result and sets the condition code by the
    /// fraction and sign if `cc` (0 zero, 1 less than zero, 2 greater
    /// than zero). An interruption that completes the operation follows.
    ///
    /// A result with a zero fraction and characteristic is a true zero,
    /// except after a significance exception, when the characteristic of
    /// the intermediate result happens to be zero. Model choice, as
    /// observed on the oracle (pp. 9-1 and 9-3 do not settle this case): an
    /// extended result then still gets the low-order characteristic.
    #[inline(always)]
    fn complete(&mut self, r: usize, format: Format, (x, e): (Hfp, Option<P>), cc: bool) -> Exec {
        let true_zero = x == TRUE_ZERO && e != Some(P::Significance);
        self.write_fpr(r, format, x, true_zero);
        if cc {
            self.psw.cc = match (x.fraction, x.negative) {
                (0, _) => 0,
                (_, true) => 1,
                _ => 2,
            };
        }
        e.map_or(Ok(()), |e| Err(exc(e)))
    }

    // ----------------------------------------------------------------
    // Instructions
    // ----------------------------------------------------------------

    /// LOAD POSITIVE, NEGATIVE, AND TEST, COMPLEMENT and LOAD, short and
    /// long (pp. 9-10 to 9-12): no normalization; the condition code
    /// depends on the fraction and the resulting sign only.
    #[inline(always)]
    fn load_fp(&mut self, op: u8, r1: usize, b: Hfp, format: Format) {
        let x = match op & 0x0F {
            0x0 => Hfp {
                negative: false,
                ..b
            },
            0x1 => Hfp {
                negative: true,
                ..b
            },
            0x3 => Hfp {
                negative: !b.negative,
                ..b
            },
            _ => b,
        };
        self.write_fpr(r1, format, x, false);
        if op & 0x0F != 0x8 {
            self.psw.cc = match (x.fraction, x.negative) {
                (0, _) => 0,
                (_, true) => 1,
                _ => 2,
            };
        }
    }

    /// The common operations of opcodes X'x8'-X'xF': load, compare, add
    /// and subtract normalized, multiply, divide, add and subtract
    /// unnormalized, with a short or long first operand in R1. Inlined: by a
    /// constant opcode it is its own case only.
    #[inline(always)]
    fn arithmetic_fp(&mut self, op: u8, r1: usize, b: Hfp, format: Format) -> Exec {
        let a = self.read_fpr(r1, format);
        let negate = |x: Hfp| Hfp {
            negative: !x.negative,
            ..x
        };
        match op & 0x0F {
            0x8 => {
                self.load_fp(op, r1, b, format);
                Ok(())
            }
            0x9 => {
                self.psw.cc = Self::compare_fp(a, b, format);
                Ok(())
            }
            0xA => {
                let r = self.add(a, b, format, true);
                self.complete(r1, format, r, true)
            }
            0xB => {
                let r = self.add(a, negate(b), format, true);
                self.complete(r1, format, r, true)
            }
            // MER, ME: short operands, long product.
            0xC if format == Format::Short => {
                let r = self.multiply_fp(a, b, Format::Short, Format::Long);
                self.complete(r1, Format::Long, r, false)
            }
            0xC => {
                let r = self.multiply_fp(a, b, Format::Long, Format::Long);
                self.complete(r1, Format::Long, r, false)
            }
            0xD => {
                let r = self.divide_fp(a, b, format)?;
                self.complete(r1, format, r, false)
            }
            0xE => {
                let r = self.add(a, b, format, false);
                self.complete(r1, format, r, true)
            }
            _ => {
                let r = self.add(a, negate(b), format, false);
                self.complete(r1, format, r, true)
            }
        }
    }

    /// RR-format floating-point instructions, opcodes X'20'-X'3F'.
    /// Inlined into each opcode's handler, which has a constant opcode.
    #[inline(always)]
    pub(crate) fn float_rr(&mut self, op: u8, r1: usize, r2: usize) -> Exec {
        let format = if op & 0x10 != 0 {
            Format::Short
        } else {
            Format::Long
        };
        let (long, extended) = (Format::Long, Format::Extended);
        match op {
            // LPDR, LNDR, LTDR, LCDR; LPER, LNER, LTER, LCER
            0x20..=0x23 | 0x30..=0x33 => {
                self.fp_registers([(r1, format), (r2, format)])?;
                let b = self.read_fpr(r2, format);
                self.load_fp(op, r1, b, format);
                Ok(())
            }
            // HDR, HER
            0x24 | 0x34 => {
                self.fp_registers([(r1, format), (r2, format)])?;
                let r = self.halve(self.read_fpr(r2, format), format);
                self.complete(r1, format, r, false)
            }
            // LRDR: extended to long.
            0x25 => {
                self.fp_registers([(r1, long), (r2, extended)])?;
                let r = Self::load_rounded(self.read_fpr(r2, extended), extended);
                self.complete(r1, long, r, false)
            }
            // LRER: long to short.
            0x35 => {
                self.fp_registers([(r1, long), (r2, long)])?;
                let r = Self::load_rounded(self.read_fpr(r2, long), long);
                self.complete(r1, Format::Short, r, false)
            }
            // MXR: extended product of extended operands.
            0x26 => {
                self.fp_registers([(r1, extended), (r2, extended)])?;
                let (a, b) = (self.read_fpr(r1, extended), self.read_fpr(r2, extended));
                let r = self.multiply_fp(a, b, extended, extended);
                self.complete(r1, extended, r, false)
            }
            // MXDR: extended product of long operands.
            0x27 => {
                self.fp_registers([(r1, extended), (r2, long)])?;
                let (a, b) = (self.read_fpr(r1, long), self.read_fpr(r2, long));
                let r = self.multiply_fp(a, b, long, extended);
                self.complete(r1, extended, r, false)
            }
            // AXR, SXR
            0x36 | 0x37 => {
                self.fp_registers([(r1, extended), (r2, extended)])?;
                let (a, mut b) = (self.read_fpr(r1, extended), self.read_fpr(r2, extended));
                if op == 0x37 {
                    b.negative = !b.negative;
                }
                let r = self.add(a, b, extended, true);
                self.complete(r1, extended, r, true)
            }
            _ => {
                self.fp_registers([(r1, format), (r2, format)])?;
                let b = self.read_fpr(r2, format);
                self.arithmetic_fp(op, r1, b, format)
            }
        }
    }

    /// RX-format floating-point instructions, opcodes X'60'-X'7F'.
    pub(crate) fn float_rx(&mut self, mem: &MainStorage, op: u8, r1: usize, addr: u32) -> Exec {
        let format = if op & 0x10 != 0 {
            Format::Short
        } else {
            Format::Long
        };
        match op {
            // STD, STE
            0x60 | 0x70 => {
                self.fp_registers([(r1, format)])?;
                let v = self.fp_reg(r1);
                match format {
                    Format::Short => self.store(mem, addr, &((v >> 32) as u32).to_be_bytes()),
                    _ => self.store(mem, addr, &v.to_be_bytes()),
                }
            }
            // MXD: long operands, extended product.
            0x67 => {
                self.fp_registers([(r1, Format::Extended)])?;
                let a = self.read_fpr(r1, Format::Long);
                let b = self.fetch_fp(mem, addr, Format::Long)?;
                let r = self.multiply_fp(a, b, Format::Long, Format::Extended);
                self.complete(r1, Format::Extended, r, false)
            }
            _ => {
                self.fp_registers([(r1, format)])?;
                let b = self.fetch_fp(mem, addr, format)?;
                self.arithmetic_fp(op, r1, b, format)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn short(v: u32) -> Hfp {
        Hfp::unpack(u64::from(v) << 32, Format::Short)
    }

    fn cpu(program_mask: u8) -> Cpu {
        let mut c = Cpu::new();
        c.psw.program_mask = program_mask;
        c
    }

    #[test]
    fn the_stores_by_the_general_path() {
        // STD and STE have handlers of their own (`general/fast.rs`),
        // which are what an instruction reaches; this arm is their
        // meaning, and takes the registers as they do.
        let mem = MainStorage::new(4096);
        let mut c = cpu(0);
        c.set_fp_reg(9, 0x1122_3344_5566_7788);
        c.set_fp_reg(8, 0x99AA_BBCC_DDEE_FF00);
        // Without the basic floating-point extensions: S/370's rule.
        assert!(c.float_rx(&mem, 0x60, 9, 0x100) == Err(exc(P::Specification)));
        let facility = crate::S370_FACILITIES
            .iter()
            .find(|f| f.id == "basic-floating-point-extensions")
            .unwrap();
        c.facilities.insert(facility.index);
        assert!(c.float_rx(&mem, 0x60, 9, 0x100) == Err(exc(P::Data)));
        assert_eq!(c.data_exception_code.replace(0), 1);
        assert_eq!(mem.read_u64(0x100).unwrap(), 0);
        c.cr[0] |= bfpe::CR0_AFP_REGISTER_CONTROL;
        c.float_rx(&mem, 0x60, 9, 0x100).unwrap();
        assert_eq!(mem.read_u64(0x100).unwrap(), 0x1122_3344_5566_7788);
        c.float_rx(&mem, 0x70, 9, 0x108).unwrap();
        assert_eq!(mem.read_u64(0x108).unwrap(), 0x1122_3344_0000_0000);
    }

    #[test]
    fn add_normalizes_with_guard_digit() {
        let c = cpu(0);
        // 1.0 + 1.0 = 2.0
        let (x, e) = c.add(short(0x4110_0000), short(0x4110_0000), Format::Short, true);
        assert_eq!((x.pack(Format::Short) >> 32, e), (0x4120_0000, None));
        // 0.5 - 0.5 = true zero without the significance mask.
        let (x, e) = c.add(short(0x4080_0000), short(0xC080_0000), Format::Short, true);
        assert_eq!((x, e), (TRUE_ZERO, None));
        // With the significance mask: zero fraction, characteristic kept.
        let (x, e) = cpu(1).add(short(0x4080_0000), short(0xC080_0000), Format::Short, true);
        assert_eq!(x.characteristic, 0x40);
        assert_eq!(e, Some(P::Significance));
        // The guard digit takes part: X'41100000' - X'40100001'.
        let (x, _) = c.add(short(0x4110_0000), short(0xC010_0001), Format::Short, true);
        assert_eq!(x.pack(Format::Short) >> 32, 0x40EF_FFFF);
    }

    #[test]
    fn exponent_overflow_and_underflow() {
        let (x, e) = cpu(0).add(short(0x7FF0_0000), short(0x7FF0_0000), Format::Short, true);
        assert_eq!(
            (x.pack(Format::Short) >> 32, e),
            (0x001E_0000, Some(P::ExponentOverflow))
        );
        // X'00100000' / X'41200000' underflows.
        let (x, e) = cpu(0)
            .divide_fp(short(0x0010_0000), short(0x4120_0000), Format::Short)
            .ok()
            .unwrap();
        assert_eq!((x, e), (TRUE_ZERO, None));
        let (x, e) = cpu(2)
            .divide_fp(short(0x0010_0000), short(0x4120_0000), Format::Short)
            .ok()
            .unwrap();
        assert_eq!(
            (x.pack(Format::Short) >> 32, e),
            (0x7F80_0000, Some(P::ExponentUnderflow))
        );
    }

    #[test]
    fn multiply_and_divide() {
        let c = cpu(0);
        // 2.0 * 3.0 = 6.0, short operands, long product.
        let (x, _) = c.multiply_fp(
            short(0x4120_0000),
            short(0x4130_0000),
            Format::Short,
            Format::Long,
        );
        assert_eq!(x.pack(Format::Long), 0x4160_0000_0000_0000);
        // 1/3 truncated.
        let (x, _) = c
            .divide_fp(short(0x4110_0000), short(0x4130_0000), Format::Short)
            .ok()
            .unwrap();
        assert_eq!(x.pack(Format::Short) >> 32, 0x4055_5555);
        assert!(
            c.divide_fp(short(0x4110_0000), short(0x4100_0000), Format::Short)
                .is_err()
        );
    }

    #[test]
    fn halve_and_load_rounded() {
        let c = cpu(0);
        let (x, _) = c.halve(short(0x4110_0000), Format::Short);
        assert_eq!(x.pack(Format::Short) >> 32, 0x4080_0000);
        let long = Hfp::unpack(0x4112_3456_8000_0000, Format::Long);
        let (x, _) = Cpu::load_rounded(long, Format::Long);
        assert_eq!(x.pack(Format::Short) >> 32, 0x4112_3457);
        let long = Hfp::unpack(0x41FF_FFFF_F800_0000, Format::Long);
        let (x, _) = Cpu::load_rounded(long, Format::Long);
        assert_eq!(x.pack(Format::Short) >> 32, 0x4210_0000);
        let long = Hfp::unpack(0x4112_3456_7FFF_FFFF, Format::Long);
        let (x, _) = Cpu::load_rounded(long, Format::Long);
        assert_eq!(x.pack(Format::Short) >> 32, 0x4112_3456);
    }

    fn long(v: u64) -> Hfp {
        Hfp::unpack(v, Format::Long)
    }

    #[test]
    fn compare_by_sign_and_magnitude() {
        let short_cc = |a, b| Cpu::compare_fp(short(a), short(b), Format::Short);
        // Zero fractions are equal whatever their signs and characteristics.
        assert_eq!(short_cc(0x8000_0000, 0x4100_0000), 0);
        assert_eq!(short_cc(0x4110_0000, 0x4110_0000), 0);
        assert_eq!(short_cc(0x4110_0000, 0x4120_0000), 1);
        assert_eq!(short_cc(0xC110_0000, 0xC120_0000), 2);
        assert_eq!(short_cc(0xC110_0000, 0x4000_0001), 1);
        assert_eq!(short_cc(0xC000_0000, 0x4010_0000), 1);
        assert_eq!(short_cc(0x4010_0000, 0xC000_0000), 2);
        // A digit shifted beyond the guard digit takes no part: 1.0 and
        // 1.0 + 16**-6.
        assert_eq!(short_cc(0x4300_1000, 0x4110_0001), 0);
        assert_eq!(short_cc(0x4200_1000, 0x4110_0001), 1);
        let long_cc = |a, b| Cpu::compare_fp(long(a), long(b), Format::Long);
        assert_eq!(long_cc(0x4110_0000_0000_0001, 0x4110_0000_0000_0000), 2);
        assert_eq!(long_cc(0xC110_0000_0000_0001, 0xC110_0000_0000_0000), 1);
        assert_eq!(long_cc(0x8000_0000_0000_0000, 0x0000_0000_0000_0000), 0);
    }

    #[test]
    fn unnormalized_addition_excludes_the_guard_digit_from_zero() {
        // X'41000001' - X'40000018': the difference is in the guard digit.
        let (a, b) = (short(0x4100_0001), short(0xC000_0018));
        assert_eq!(cpu(0).add(a, b, Format::Short, false), (TRUE_ZERO, None));
        let (x, e) = cpu(0).add(a, b, Format::Short, true);
        assert_eq!((x.pack(Format::Short) >> 32, e), (0xBB80_0000, None));
    }

    #[test]
    fn long_and_extended_arithmetic() {
        let c = cpu(0);
        // (1 - 16**-14) squared, truncated.
        let f = long(0x40FF_FFFF_FFFF_FFFF);
        let (x, _) = c.multiply_fp(f, f, Format::Long, Format::Long);
        assert_eq!(x.pack(Format::Long), 0x40FF_FFFF_FFFF_FFFE);
        // The same, exact: an extended product of long operands.
        let (x, _) = c.multiply_fp(f, f, Format::Long, Format::Extended);
        assert_eq!(x.fraction, 0xFFFF_FFFF_FFFF_FE00_0000_0000_0001);
        let (x, _) = c
            .divide_fp(
                long(0x4110_0000_0000_0000),
                long(0x4130_0000_0000_0000),
                Format::Long,
            )
            .ok()
            .unwrap();
        assert_eq!(x.pack(Format::Long), 0x4055_5555_5555_5555);
        // 1.0 + 1.0 in the extended format.
        let one = Hfp {
            negative: false,
            characteristic: 0x41,
            fraction: 1 << 108,
        };
        let (x, e) = c.add(one, one, Format::Extended, true);
        assert_eq!((x.characteristic, x.fraction, e), (0x41, 2 << 108, None));
        // 1.0 * 2.0 and 1.0 / 3.0 in the extended format, the 2.0
        // unnormalized.
        let two = Hfp {
            characteristic: 0x42,
            fraction: 2 << 104,
            ..one
        };
        let (x, _) = c.multiply_fp(one, two, Format::Extended, Format::Extended);
        assert_eq!((x.characteristic, x.fraction), (0x41, 2 << 108));
        let three = Hfp {
            fraction: 3 << 108,
            ..one
        };
        let (x, _) = c.divide_fp(one, three, Format::Extended).ok().unwrap();
        let thirds = 0x5555_5555_5555_5555_5555_5555_5555;
        assert_eq!((x.characteristic, x.fraction), (0x40, thirds));
        // LOAD ROUNDED from the extended format, with and without a carry.
        let (x, _) = Cpu::load_rounded(
            Hfp {
                fraction: (1 << 108) | (8 << 52),
                ..one
            },
            Format::Extended,
        );
        assert_eq!(x.pack(Format::Long), 0x4110_0000_0000_0001);
        let (x, _) = Cpu::load_rounded(
            Hfp {
                fraction: (1 << 108) | ((8 << 52) - 1),
                ..one
            },
            Format::Extended,
        );
        assert_eq!(x.pack(Format::Long), 0x4110_0000_0000_0000);
        let (x, _) = Cpu::load_rounded(
            Hfp {
                fraction: (1 << 112) - 1,
                ..one
            },
            Format::Extended,
        );
        assert_eq!(x.pack(Format::Long), 0x4210_0000_0000_0000);
    }

    #[test]
    fn wide_product() {
        assert_eq!(multiply_wide(u128::MAX, u128::MAX), (u128::MAX - 1, 1));
        assert_eq!(multiply_wide(1 << 100, 1 << 100), (1 << 72, 0));
    }
}
