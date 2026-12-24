//! ESA/390's HFP-extensions facility: what its instructions mean, as
//! functions of their operands as they are in a register or in
//! storage, without the CPU's type (SA22-7201-08, chapter 18;
//! SA22-7832-12, pp. 18-10 to 18-24, the same in substance).
//!
//! An extended HFP number is in two parts of 64 bits. The high-order
//! part has the sign, the characteristic and the first fourteen of the
//! fraction's 28 hexadecimal digits; the low-order part has the other
//! fourteen. Of an operand, "the sign and characteristic of the
//! low-order part ... are ignored"; in a result, "the sign of the
//! low-order part is made the same as that of the high-order part,
//! and, unless the result is a true zero, the low-order characteristic
//! is made 14 less than the high-order characteristic" modulo 128
//! (SA22-7832-12, p. 18-4).

use crate::hfp::{Exponent, exponent};

/// The fraction's bits in a long number and in each part of an
/// extended one.
const FRACTION: u64 = 0x00FF_FFFF_FFFF_FFFF;

/// An extended HFP number as a register pair has it: the high-order
/// and the low-order part.
pub type Extended = (u64, u64);

/// The sign, the characteristic and the fraction of 28 digits of an
/// extended operand.
fn extended_parts(x: Extended) -> (bool, i32, u128) {
    (
        x.0 >> 63 != 0,
        (x.0 >> 56 & 0x7F) as i32,
        u128::from(x.0 & FRACTION) << 56 | u128::from(x.1 & FRACTION),
    )
}

/// The sign, the characteristic and the fraction of fourteen digits of
/// a long operand.
fn long_parts(x: u64) -> (bool, i32, u128) {
    (
        x >> 63 != 0,
        (x >> 56 & 0x7F) as i32,
        u128::from(x & FRACTION),
    )
}

/// The same of a short operand, with six digits.
fn short_parts(x: u32) -> (bool, i32, u128) {
    (
        x >> 31 != 0,
        (x >> 24 & 0x7F) as i32,
        u128::from(x & 0x00FF_FFFF),
    )
}

/// An extended result. With a fraction of zero it is a true zero with
/// the sign given, in both parts; the instruction says which sign that
/// is.
fn extended(negative: bool, characteristic: i32, fraction: u128) -> Extended {
    let sign = u64::from(negative) << 63;
    if fraction == 0 {
        return (sign, sign);
    }
    (
        sign | (characteristic.rem_euclid(128) as u64) << 56 | (fraction >> 56) as u64,
        sign | ((characteristic - 14).rem_euclid(128) as u64) << 56 | fraction as u64 & FRACTION,
    )
}

/// A long result of sign, characteristic in 0 to 127 and fraction.
fn long(negative: bool, characteristic: i32, fraction: u128) -> u64 {
    u64::from(negative) << 63 | (characteristic as u64 & 0x7F) << 56 | fraction as u64
}

/// A short result likewise.
fn short(negative: bool, characteristic: i32, fraction: u128) -> u32 {
    u32::from(negative) << 31 | (characteristic as u32 & 0x7F) << 24 | fraction as u32
}

/// A number with its first digit not zero, the characteristic less by
/// the digits shifted; the fraction is not zero.
fn normalized(mut characteristic: i32, mut fraction: u128, digits: u32) -> (i32, u128) {
    while fraction >> (4 * (digits - 1)) == 0 {
        fraction <<= 4;
        characteristic -= 1;
    }
    (characteristic, fraction)
}

/// The extended operand with the sign given, and the condition code:
/// 0 for a fraction of zero, 1 for a result less than zero, 2 for one
/// greater.
fn with_sign(x: Extended, negative: bool) -> (Extended, u8) {
    let (_, characteristic, fraction) = extended_parts(x);
    let cc = match (fraction == 0, negative) {
        (true, _) => 0,
        (false, true) => 1,
        (false, false) => 2,
    };
    (extended(negative, characteristic, fraction), cc)
}

/// LOAD AND TEST of an extended number (LTXR): "the high-order sign and
/// the entire fraction of the source are placed unchanged in the
/// result, and the low-order sign is set equal to the high-order sign";
/// the low-order characteristic is made 14 less than the high-order
/// one; "if the extended-operand fraction is zero, the result is made a
/// true zero with the same sign as the source". The condition code is
/// "the same as for a comparison of the second operand with zero".
pub fn load_and_test_extended(x: Extended) -> (Extended, u8) {
    with_sign(x, x.0 >> 63 != 0)
}

/// LOAD COMPLEMENT of an extended number (LCXR): the same "with the
/// sign bit inverted. The sign bit is inverted even if the operand is
/// zero".
pub fn load_complement_extended(x: Extended) -> (Extended, u8) {
    with_sign(x, x.0 >> 63 == 0)
}

/// LOAD NEGATIVE of an extended number (LNXR): "with the sign bit made
/// one", of a zero too. The condition code is 0 or 1.
pub fn load_negative_extended(x: Extended) -> (Extended, u8) {
    with_sign(x, true)
}

/// LOAD POSITIVE of an extended number (LPXR): "with the sign bit made
/// zero". The condition code is 0 or 2.
pub fn load_positive_extended(x: Extended) -> (Extended, u8) {
    with_sign(x, false)
}

/// LOAD ROUNDED from extended to short (LEXR): "rounding consists in
/// adding a one to the leftmost bit position of the second operand that
/// is to be dropped and propagating any carry through the fraction ...
/// If rounding causes a carry out of the leftmost hexadecimal digit
/// position of the fraction, the fraction is shifted right one digit
/// position so that the carry becomes the leftmost digit of the
/// fraction, and the characteristic is increased by one. The
/// intermediate fraction is then truncated". "There is no normalization
/// to eliminate leading zeros", and a zero keeps its sign and
/// characteristic. The overflow is the carry at the characteristic
/// 127: the result then has a characteristic 128 too small.
pub fn load_rounded_extended_to_short(x: Extended) -> (u32, Exponent) {
    let (negative, mut characteristic, fraction) = extended_parts(x);
    // The fraction has 112 bits; the short one is its first 24, and the
    // 25th is the leftmost that is dropped.
    let mut rounded = fraction + (1 << 87);
    if rounded >> 112 != 0 {
        rounded >>= 4;
        characteristic += 1;
    }
    let range = if characteristic > 127 {
        Exponent::Overflow
    } else {
        Exponent::InRange
    };
    (short(negative, characteristic, rounded >> 88), range)
}

/// A number "truncated (rounded toward zero) to an integer value in the
/// same floating-point format", normalized: the sign, the
/// characteristic and the fraction, or `None` for a result of zero,
/// which "is made a positive true zero". The characteristic less 64 is
/// the number of the fraction's digits that are the integer.
fn integer(
    (negative, characteristic, fraction): (bool, i32, u128),
    digits: u32,
) -> Option<(bool, i32, u128)> {
    let whole = characteristic - 64;
    if whole <= 0 {
        return None;
    }
    let fraction = if whole >= digits as i32 {
        fraction
    } else {
        let dropped = 4 * (digits - whole as u32);
        fraction >> dropped << dropped
    };
    if fraction == 0 {
        return None;
    }
    let (characteristic, fraction) = normalized(characteristic, fraction, digits);
    Some((negative, characteristic, fraction))
}

/// LOAD FP INTEGER of a short number (FIER).
pub fn load_fp_integer_short(x: u32) -> u32 {
    integer(short_parts(x), 6).map_or(0, |(n, c, f)| short(n, c, f))
}

/// LOAD FP INTEGER of a long number (FIDR).
pub fn load_fp_integer_long(x: u64) -> u64 {
    integer(long_parts(x), 14).map_or(0, |(n, c, f)| long(n, c, f))
}

/// LOAD FP INTEGER of an extended number (FIXR).
pub fn load_fp_integer_extended(x: Extended) -> Extended {
    integer(extended_parts(x), 28).map_or((0, 0), |(n, c, f)| extended(n, c, f))
}

/// COMPARE of extended numbers (CXR): the condition code, 0 for equal,
/// 1 for the first operand low, 2 for it high. "The comparison is
/// algebraic and follows the procedure for normalized subtraction":
/// the fraction of the operand with the smaller characteristic is
/// shifted right by the difference, of the digits shifted out the
/// first is kept as a guard digit, and "when the difference, including
/// the guard digit, is zero, the operands are equal". So "numbers with
/// zero fractions compare equal even when they differ in sign or
/// characteristic", and so do numbers that differ beyond the guard
/// digit.
pub fn compare_extended(first: Extended, second: Extended) -> u8 {
    let (a, b) = (extended_parts(first), extended_parts(second));
    // 28 digits and the guard digit.
    let aligned = |fraction: u128, by: i32| {
        if by >= 29 {
            0
        } else {
            (fraction << 4) >> (4 * by)
        }
    };
    let (fa, fb) = (
        aligned(a.2, (b.1 - a.1).max(0)),
        aligned(b.2, (a.1 - b.1).max(0)),
    );
    let signed = |negative: bool, fraction: u128| {
        if negative {
            -(fraction as i128)
        } else {
            fraction as i128
        }
    };
    match signed(a.0, fa).cmp(&signed(b.0, fb)) {
        core::cmp::Ordering::Equal => 0,
        core::cmp::Ordering::Less => 1,
        core::cmp::Ordering::Greater => 2,
    }
}

/// LOAD LENGTHENED from short to long (LDER, LDE): "the source fraction
/// is extended with zeros", and "for long results, the source
/// characteristic is placed unchanged in the result", of a zero too.
pub const fn load_lengthened_short_to_long(x: u32) -> u64 {
    (x as u64) << 32
}

/// LOAD LENGTHENED from long to extended (LXDR, LXD): the fraction
/// extended with zeros, the low-order characteristic 14 less than the
/// source's; "if the fraction is zero, the result is made a true zero
/// with the same sign as the source".
pub fn load_lengthened_long_to_extended(x: u64) -> Extended {
    let (negative, characteristic, fraction) = long_parts(x);
    extended(negative, characteristic, fraction << 56)
}

/// LOAD LENGTHENED from short to extended (LXER, LXE).
pub fn load_lengthened_short_to_extended(x: u32) -> Extended {
    load_lengthened_long_to_extended(load_lengthened_short_to_long(x))
}

/// The 256-bit product of two numbers of 128 bits, as its high and its
/// low half.
fn wide_product(a: u128, b: u128) -> (u128, u128) {
    const HALF: u128 = (1 << 64) - 1;
    let (a1, a0, b1, b0) = (a >> 64, a & HALF, b >> 64, b & HALF);
    let (low, mid1, mid2, high) = (a0 * b0, a0 * b1, a1 * b0, a1 * b1);
    let mid = (low >> 64) + (mid1 & HALF) + (mid2 & HALF);
    (
        high + (mid1 >> 64) + (mid2 >> 64) + (mid >> 64),
        mid << 64 | low & HALF,
    )
}

/// The whole part of the square root of a number of 256 bits whose
/// root has no more than `bits` bits.
fn wide_root(square: (u128, u128), bits: u32) -> u128 {
    let mut root = 0u128;
    for bit in (0..bits).rev() {
        let candidate = root | 1 << bit;
        if wide_product(candidate, candidate) <= square {
            root = candidate;
        }
    }
    root
}

/// SQUARE ROOT of an extended number (SQXR): the root, or `None` for
/// an operand less than zero, the HFP-square-root exception. The rules
/// are those of [`crate::hfp::square_root_long`] with "the 29 most
/// significant hexadecimal digits of the square-root result" as the
/// intermediate result: a zero fraction gives a positive true zero
/// whatever the sign; the operand is normalized first; the result's
/// characteristic is half the operand's plus 64, or plus 65 with the
/// fraction shifted right one digit when it is odd; a one is added to
/// the leftmost bit of the guard digit, which is then dropped.
pub fn square_root_extended(x: Extended) -> Option<Extended> {
    let (negative, characteristic, fraction) = extended_parts(x);
    if fraction == 0 {
        return Some((0, 0));
    }
    if negative {
        return None;
    }
    let (characteristic, fraction) = normalized(characteristic, fraction, 28);
    let odd = characteristic.rem_euclid(2) == 1;
    let characteristic = (characteristic + 64 + i32::from(odd)) / 2;
    // The root's first 29 digits are the whole part of the root of the
    // fraction times 16^30, or times 16^29: a number of up to 232
    // bits.
    let shift = 120 - 4 * u32::from(odd);
    let root = wide_root((fraction >> (128 - shift), fraction << shift), 116);
    Some(extended(false, characteristic, (root + 8) >> 4))
}

/// MULTIPLY of short numbers to a short product (MEER, MEE): "the
/// multiplier and multiplicand fractions have six digits, and the final
/// product fraction is truncated to six digits". As every HFP
/// multiplication it normalizes both operands first, has the sum of
/// the characteristics less 64, shifts the product left one digit when
/// its first is zero, and gives a positive true zero when an operand's
/// fraction is zero. The result has its characteristic modulo 128, and
/// where the characteristic lies.
pub fn multiply_short(first: u32, second: u32) -> (u32, Exponent) {
    let (a, b) = (short_parts(first), short_parts(second));
    if a.2 == 0 || b.2 == 0 {
        return (0, Exponent::InRange);
    }
    let ((ca, fa), (cb, fb)) = (normalized(a.1, a.2, 6), normalized(b.1, b.2, 6));
    // Twelve digits, of which the first may be zero.
    let (characteristic, product) = normalized(ca + cb - 64, fa * fb, 12);
    (
        short(a.0 != b.0, characteristic, product >> 24),
        exponent(characteristic),
    )
}

/// A binary integer as an HFP number of `digits` digits: "the
/// normalized result", "rounded toward zero (truncated)"; `None` for
/// zero, which "is made a positive true zero". Eight hexadecimal
/// digits have the characteristic 72.
fn from_fixed(value: i32, digits: u32) -> Option<(bool, i32, u128)> {
    if value == 0 {
        return None;
    }
    let (characteristic, fraction) = normalized(72, u128::from(value.unsigned_abs()) << 80, 28);
    Some((value < 0, characteristic, fraction >> (4 * (28 - digits))))
}

/// CONVERT FROM FIXED to a short number (CEFR).
pub fn convert_from_fixed_short(value: i32) -> u32 {
    from_fixed(value, 6).map_or(0, |(n, c, f)| short(n, c, f))
}

/// CONVERT FROM FIXED to a long number (CDFR).
pub fn convert_from_fixed_long(value: i32) -> u64 {
    from_fixed(value, 14).map_or(0, |(n, c, f)| long(n, c, f))
}

/// CONVERT FROM FIXED to an extended number (CXFR).
pub fn convert_from_fixed_extended(value: i32) -> Extended {
    from_fixed(value, 28).map_or((0, 0), |(n, c, f)| extended(n, c, f))
}

/// How CONVERT TO FIXED rounds, by the modifier in its M3 field.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Rounding {
    /// 0 and 5: "round toward 0".
    TowardZero,
    /// 1: "round to nearest with ties away from 0" (SA22-7201-08:
    /// "biased round to nearest").
    NearestAway,
    /// 4: "round to nearest with ties to even" (SA22-7201-08: "round
    /// to nearest").
    NearestEven,
    /// 6: "round toward +infinity".
    Up,
    /// 7: "round toward -infinity".
    Down,
}

impl Rounding {
    /// The method of a modifier; "a modifier other than 0, 1, or 4-7
    /// is invalid", a specification exception.
    pub const fn of_modifier(m3: u8) -> Option<Self> {
        match m3 {
            0 | 5 => Some(Self::TowardZero),
            1 => Some(Self::NearestAway),
            4 => Some(Self::NearestEven),
            6 => Some(Self::Up),
            7 => Some(Self::Down),
            _ => None,
        }
    }
}

/// What of a number is not in its whole part.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Dropped {
    Nothing,
    BelowHalf,
    Half,
    AboveHalf,
}

/// An HFP number of `digits` digits "rounded to an integer value and
/// then converted to the fixed-point format": the integer of 32 bits
/// and the condition code. The code is 0 for a source of zero, 1 for
/// one less than zero and 2 for one greater, whatever the integer is;
/// "if the rounded result would have a value exceeding the range that
/// can be represented in the result format, the largest (in magnitude)
/// representable number of the same sign as the source is placed at the
/// target location, and condition code 3 is set". An operand that is
/// not normalized is the value it has, and there is no exponent
/// underflow.
fn to_fixed(
    (negative, characteristic, fraction): (bool, i32, u128),
    digits: u32,
    rounding: Rounding,
) -> (i32, u8) {
    if fraction == 0 {
        return (0, 0);
    }
    // The value is the fraction, as an integer, times 16^scale: its
    // whole part, and what of it is dropped.
    let scale = characteristic - 64 - digits as i32;
    let (whole, dropped) = if scale >= 0 {
        // Nine digits or more are out of the range anyway.
        if scale > 8 || fraction >> 40 != 0 {
            (u128::MAX, Dropped::Nothing)
        } else {
            (fraction << (4 * scale), Dropped::Nothing)
        }
    } else if -scale > digits as i32 {
        // All of a fraction that is not zero, and less than a
        // sixteenth.
        (0, Dropped::BelowHalf)
    } else {
        let bits = 4 * (-scale) as u32;
        let (rest, half) = (fraction & ((1 << bits) - 1), 1 << (bits - 1));
        let dropped = match rest.cmp(&half) {
            _ if rest == 0 => Dropped::Nothing,
            core::cmp::Ordering::Less => Dropped::BelowHalf,
            core::cmp::Ordering::Equal => Dropped::Half,
            core::cmp::Ordering::Greater => Dropped::AboveHalf,
        };
        (fraction >> bits, dropped)
    };
    let up = match rounding {
        Rounding::TowardZero => false,
        Rounding::NearestAway => matches!(dropped, Dropped::Half | Dropped::AboveHalf),
        Rounding::NearestEven => {
            dropped == Dropped::AboveHalf || dropped == Dropped::Half && whole & 1 != 0
        }
        Rounding::Up => !negative && dropped != Dropped::Nothing,
        Rounding::Down => negative && dropped != Dropped::Nothing,
    };
    let magnitude = whole.saturating_add(u128::from(up));
    let limit = if negative { 1 << 31 } else { (1 << 31) - 1 };
    if magnitude > limit {
        return (if negative { i32::MIN } else { i32::MAX }, 3);
    }
    let value = magnitude as i64;
    (
        (if negative { -value } else { value }) as i32,
        if negative { 1 } else { 2 },
    )
}

/// CONVERT TO FIXED of a short number (CFER).
pub fn convert_to_fixed_short(x: u32, rounding: Rounding) -> (i32, u8) {
    to_fixed(short_parts(x), 6, rounding)
}

/// CONVERT TO FIXED of a long number (CFDR).
pub fn convert_to_fixed_long(x: u64, rounding: Rounding) -> (i32, u8) {
    to_fixed(long_parts(x), 14, rounding)
}

/// CONVERT TO FIXED of an extended number (CFXR).
pub fn convert_to_fixed_extended(x: Extended, rounding: Rounding) -> (i32, u8) {
    to_fixed(extended_parts(x), 28, rounding)
}

#[cfg(test)]
mod tests {
    use super::*;

    const ONE: u64 = 0x4110_0000_0000_0000;

    #[test]
    fn the_sign_of_an_extended_number() {
        // The low-order part's sign and characteristic are made anew:
        // the sign of the high-order part, and 14 less.
        let x = (0xC112_3456_789A_BCDE, 0x7AFE_DCBA_9876_5432);
        let (negative, positive) = (
            (0xC112_3456_789A_BCDE, 0xB3FE_DCBA_9876_5432),
            (0x4112_3456_789A_BCDE, 0x33FE_DCBA_9876_5432),
        );
        assert_eq!(load_and_test_extended(x), (negative, 1));
        assert_eq!(load_complement_extended(x), (positive, 2));
        assert_eq!(load_negative_extended(x), (negative, 1));
        assert_eq!(load_positive_extended(x), (positive, 2));
        assert_eq!(load_and_test_extended(positive), (positive, 2));
        assert_eq!(load_complement_extended(positive), (negative, 1));
        assert_eq!(load_negative_extended(positive), (negative, 1));
        // The low-order characteristic wraps: 5 - 14 is 119.
        let small = (0x0510_0000_0000_0000, 0x1200_0000_0000_0001);
        assert_eq!(
            load_and_test_extended(small),
            ((0x0510_0000_0000_0000, 0x7700_0000_0000_0001), 2)
        );
        assert_eq!(
            load_negative_extended(small),
            ((0x8510_0000_0000_0000, 0xF700_0000_0000_0001), 1)
        );
        // A fraction of zero is a true zero, with the sign that the
        // instruction gives it.
        let (plus, minus) = ((0, 0), (1 << 63, 1 << 63));
        for zero in [
            (0xC100_0000_0000_0000, 0x7F00_0000_0000_0000),
            (0x4100_0000_0000_0000, 0xFF00_0000_0000_0000),
        ] {
            let negative = zero.0 >> 63 != 0;
            assert_eq!(
                load_and_test_extended(zero),
                (if negative { minus } else { plus }, 0)
            );
            assert_eq!(
                load_complement_extended(zero),
                (if negative { plus } else { minus }, 0)
            );
            assert_eq!(load_negative_extended(zero), (minus, 0));
            assert_eq!(load_positive_extended(zero), (plus, 0));
        }
        // Only low-order digits: not zero.
        assert_eq!(
            load_positive_extended((0xC100_0000_0000_0000, 1)),
            ((0x4100_0000_0000_0000, 0x3300_0000_0000_0001), 2)
        );
    }

    #[test]
    fn an_extended_number_rounded_to_a_short_one() {
        use Exponent::{InRange, Overflow};
        let round = load_rounded_extended_to_short;
        // The 25th bit of the fraction decides, and nothing to its
        // right.
        assert_eq!(round((0x4112_3456_8000_0000, 0)), (0x4112_3457, InRange));
        assert_eq!(
            round((0x4112_3456_7FFF_FFFF, 0x00FF_FFFF_FFFF_FFFF)),
            (0x4112_3456, InRange)
        );
        assert_eq!(round((0xC112_3456_8000_0000, 0)), (0xC112_3457, InRange));
        // A carry out of the fraction is its first digit, and at the
        // characteristic 127 the overflow.
        assert_eq!(round((0x41FF_FFFF_8000_0000, 0)), (0x4210_0000, InRange));
        assert_eq!(round((0x7FFF_FFFF_8000_0000, 0)), (0x0010_0000, Overflow));
        assert_eq!(round((0xFFFF_FFFF_F000_0000, 0)), (0x8010_0000, Overflow));
        assert_eq!(round((0x7FFF_FFFF_7FFF_FFFF, 0)), (0x7FFF_FFFF, InRange));
        // Nothing is normalized, and a zero keeps what it has.
        assert_eq!(round((0x4100_1234_8000_0000, 0)), (0x4100_1235, InRange));
        assert_eq!(
            round((0xC100_0000_0000_0000, 0x7F00_0000_0000_0000)),
            (0xC100_0000, InRange)
        );
        assert_eq!(
            round((0x4100_0000_0000_0000, 0x33FF_FFFF_FFFF_FFFF)),
            (0x4100_0000, InRange)
        );
        // The low-order part's sign and characteristic are no digits.
        assert_eq!(
            round((0x4112_3456_0000_0000, 0xFF00_0000_0000_0000)),
            (0x4112_3456, InRange)
        );
    }

    #[test]
    fn the_integer_of_a_number() {
        // 1.5 is 1; what is less than 1 is a positive true zero.
        assert_eq!(load_fp_integer_long(0x4118_0000_0000_0000), ONE);
        assert_eq!(load_fp_integer_long(0xC118_0000_0000_0000), ONE | 1 << 63);
        assert_eq!(load_fp_integer_long(0xC080_0000_0000_0000), 0);
        assert_eq!(load_fp_integer_long(0x40FF_FFFF_FFFF_FFFF), 0);
        assert_eq!(load_fp_integer_long(0xC500_0000_0000_0000), 0);
        assert_eq!(load_fp_integer_long(0x0010_0000_0000_0000), 0);
        // 123456.789, either sign.
        assert_eq!(
            load_fp_integer_long(0x451E_240C_9FBE_76C9),
            0x451E_2400_0000_0000
        );
        assert_eq!(
            load_fp_integer_long(0xC51E_240C_9FBE_76C9),
            0xC51E_2400_0000_0000
        );
        // An integer already stays, but that it is normalized.
        assert_eq!(
            load_fp_integer_long(0x4F12_3456_789A_BCDE),
            0x4F12_3456_789A_BCDE
        );
        assert_eq!(
            load_fp_integer_long(0x4E12_3456_789A_BCDE),
            0x4E12_3456_789A_BCDE
        );
        assert_eq!(
            load_fp_integer_long(0x4F00_1234_5678_9ABC),
            0x4D12_3456_789A_BC00
        );
        assert_eq!(load_fp_integer_long(0x4300_1800_0000_0000), ONE);
        // Thirteen of the fourteen digits.
        assert_eq!(
            load_fp_integer_long(0x4D12_3456_789A_BCDE),
            0x4D12_3456_789A_BCD0
        );
        // The short ones.
        assert_eq!(load_fp_integer_short(0x4118_0000), 0x4110_0000);
        assert_eq!(load_fp_integer_short(0xC51E_240C), 0xC51E_2400);
        assert_eq!(load_fp_integer_short(0x4612_3456), 0x4612_3456);
        assert_eq!(load_fp_integer_short(0x4700_1234), 0x4512_3400);
        assert_eq!(load_fp_integer_short(0xC080_0000), 0);
        assert_eq!(load_fp_integer_short(0x4012_3456), 0);
        // The extended ones: the integer may end in the low-order
        // part, whose characteristic is made anew.
        assert_eq!(
            load_fp_integer_extended((0x4118_0000_0000_0000, 0x7A00_0000_0000_0001)),
            (ONE, 0x3300_0000_0000_0000)
        );
        assert_eq!(
            load_fp_integer_extended((0x4F12_3456_789A_BCDE, 0x41F0_0000_0000_0008)),
            (0x4F12_3456_789A_BCDE, 0x41F0_0000_0000_0000)
        );
        assert_eq!(
            load_fp_integer_extended((0x4E12_3456_789A_BCDE, 0x0000_0000_0000_0008)),
            (0x4E12_3456_789A_BCDE, 0x4000_0000_0000_0000)
        );
        assert_eq!(
            load_fp_integer_extended((0x5E00_0000_0000_0000, 0x0000_0000_0012_3456)),
            (0x4812_3456_0000_0000, 0x3A00_0000_0000_0000)
        );
        assert_eq!(
            load_fp_integer_extended((0xC080_0000_0000_0000, 0x7F00_0000_0000_0000)),
            (0, 0)
        );
        assert_eq!(load_fp_integer_extended((0xC500_0000_0000_0000, 0)), (0, 0));
    }

    #[test]
    fn extended_numbers_compared() {
        let (one, two) = ((ONE, 0), (0x4120_0000_0000_0000, 0));
        let minus = |x: Extended| (x.0 | 1 << 63, x.1);
        assert_eq!(compare_extended(one, one), 0);
        assert_eq!(compare_extended(one, two), 1);
        assert_eq!(compare_extended(two, one), 2);
        assert_eq!(compare_extended(minus(one), one), 1);
        assert_eq!(compare_extended(one, minus(one)), 2);
        assert_eq!(compare_extended(minus(two), minus(one)), 1);
        // Zeros are equal whatever they have.
        assert_eq!(
            compare_extended((0xC500_0000_0000_0000, 0x7F00_0000_0000_0000), (0, 0)),
            0
        );
        // The low-order part's sign and characteristic are ignored,
        // its digits are not.
        assert_eq!(compare_extended((ONE, 0xFF00_0000_0000_0001), (ONE, 1)), 0);
        assert_eq!(compare_extended((ONE, 1), (ONE, 2)), 1);
        // A number that is not normalized is the value it has.
        assert_eq!(compare_extended((0x4201_0000_0000_0000, 0), one), 0);
        assert_eq!(compare_extended(one, (0x2310_0000_0000_0000, 0)), 2);
        // 16 and 16 - 16^-27: the difference is a one in the guard
        // digit.
        assert_eq!(
            compare_extended(
                (0x4210_0000_0000_0000, 0),
                (0x41FF_FFFF_FFFF_FFFF, 0x33FF_FFFF_FFFF_FFFF)
            ),
            2
        );
        // A difference beyond the guard digit is none: 16 - 16^-25,
        // not normalized, and that plus 5 * 16^-27.
        assert_eq!(
            compare_extended(
                (0x4300_FFFF_FFFF_FFFF, 0x35FF_FFFF_FFFF_FFFF),
                (0x41FF_FFFF_FFFF_FFFF, 0x33FF_FFFF_FFFF_FF05)
            ),
            0
        );
        // The characteristics may be as far apart as they can.
        assert_eq!(
            compare_extended((0x7F10_0000_0000_0000, 0), (0x0010_0000_0000_0000, 0)),
            2
        );
        assert_eq!(
            compare_extended((0x0010_0000_0000_0000, 0), (0xFF10_0000_0000_0000, 0)),
            2
        );
        // Shifted out whole, a number counts as zero: a zero with the
        // greater characteristic is equal to it, by the procedure.
        assert_eq!(
            compare_extended((0x7F00_0000_0000_0000, 0), (0x2010_0000_0000_0000, 0)),
            0
        );
        // The guard digit alone decides: a number of 27 digits, and
        // the same digits with a 28th behind them, one place to the
        // right.
        let (low, high) = (
            (0x4101_2345_6789_ABCD, 0x33EF_0123_4567_89AB),
            (0x4012_3456_789A_BCDE, 0x32F0_1234_5678_9ABC),
        );
        assert_eq!(compare_extended(low, high), 1);
        assert_eq!(compare_extended(high, low), 2);
        // Shifted 28 digits, a number's first digit is the guard
        // digit; shifted 29, nothing of it is left.
        let half = (0x4080_0000_0000_0000, 0);
        assert_eq!(compare_extended((0x5C00_0000_0000_0000, 0), half), 1);
        assert_eq!(compare_extended(half, (0x5C00_0000_0000_0000, 0)), 2);
        assert_eq!(compare_extended((0x5D00_0000_0000_0000, 0), half), 0);
        // And 33 digits apart.
        assert_eq!(compare_extended((0x6210_0000_0000_0000, 0), one), 2);
        assert_eq!(compare_extended(one, (0x6210_0000_0000_0000, 0)), 1);
    }

    #[test]
    fn a_number_lengthened() {
        // Short to long: zeros to the right, and nothing else, of a
        // zero too.
        assert_eq!(
            load_lengthened_short_to_long(0xC112_3456),
            0xC112_3456_0000_0000
        );
        assert_eq!(
            load_lengthened_short_to_long(0xC100_0000),
            0xC100_0000_0000_0000
        );
        // To extended: the low-order part has the sign and a
        // characteristic 14 less.
        assert_eq!(
            load_lengthened_long_to_extended(0xC112_3456_789A_BCDE),
            (0xC112_3456_789A_BCDE, 0xB300_0000_0000_0000)
        );
        assert_eq!(
            load_lengthened_short_to_extended(0xC112_3456),
            (0xC112_3456_0000_0000, 0xB300_0000_0000_0000)
        );
        assert_eq!(
            load_lengthened_long_to_extended(0x0510_0000_0000_0001),
            (0x0510_0000_0000_0001, 0x7700_0000_0000_0000)
        );
        assert_eq!(
            load_lengthened_short_to_extended(0x0510_0000),
            (0x0510_0000_0000_0000, 0x7700_0000_0000_0000)
        );
        // Not normalized: as it is.
        assert_eq!(
            load_lengthened_long_to_extended(0x4100_0000_0000_0123),
            (0x4100_0000_0000_0123, 0x3300_0000_0000_0000)
        );
        // A fraction of zero: a true zero with the source's sign.
        assert_eq!(
            load_lengthened_long_to_extended(0xC100_0000_0000_0000),
            (1 << 63, 1 << 63)
        );
        assert_eq!(
            load_lengthened_long_to_extended(0x4100_0000_0000_0000),
            (0, 0)
        );
        assert_eq!(
            load_lengthened_short_to_extended(0xC100_0000),
            (1 << 63, 1 << 63)
        );
        assert_eq!(load_lengthened_short_to_extended(0x7F00_0000), (0, 0));
    }

    #[test]
    fn the_wide_product_and_root() {
        assert_eq!(wide_product(0, u128::MAX), (0, 0));
        assert_eq!(wide_product(u128::MAX, 1), (0, u128::MAX));
        assert_eq!(wide_product(u128::MAX, u128::MAX), (u128::MAX - 1, 1));
        assert_eq!(wide_product(1 << 64, 1 << 64), (1, 0));
        assert_eq!(
            wide_product(0x1234_5678_9ABC_DEF0_0FED_CBA9_8765_4321, 1 << 100),
            (
                0x0001_2345_6789_ABCD_EF00_FEDC_BA98,
                0x7654_3210_0000_0000_0000_0000_0000_0000
            )
        );
        assert_eq!(wide_root((0, 0), 116), 0);
        assert_eq!(wide_root((0, 15), 116), 3);
        assert_eq!(wide_root((0, 16), 116), 4);
        assert_eq!(wide_root((1, 0), 116), 1 << 64);
        let root = (1u128 << 116) - 1;
        let square = wide_product(root, root);
        assert_eq!(wide_root(square, 116), root);
        assert_eq!(wide_root((square.0, square.1 - 1), 116), root - 1);
        assert_eq!(wide_root((square.0, square.1 + 1), 116), root);
    }

    #[test]
    fn the_square_root_of_an_extended_number() {
        let root = |x| square_root_extended(x);
        assert_eq!(
            root((0x4140_0000_0000_0000, 0)),
            Some((0x4120_0000_0000_0000, 0x3300_0000_0000_0000))
        );
        // An odd and an even characteristic: 16 and 256.
        assert_eq!(
            root((0x4210_0000_0000_0000, 0)),
            Some((0x4140_0000_0000_0000, 0x3300_0000_0000_0000))
        );
        assert_eq!(
            root((0x4310_0000_0000_0000, 0)),
            Some((0x4210_0000_0000_0000, 0x3400_0000_0000_0000))
        );
        // The root of 2 is 1.6A09E667F3BCC908B2FB1366EA957D3E..., and
        // the 29th digit, 5, rounds down; that of 3 is
        // 1.BB67AE8584CAA73B25742D7078B83B89..., whose 8 rounds up.
        assert_eq!(
            root((0x4120_0000_0000_0000, 0)),
            Some((0x4116_A09E_667F_3BCC, 0x3390_8B2F_B136_6EA9))
        );
        assert_eq!(
            root((0x4130_0000_0000_0000, 0xFF00_0000_0000_0000)),
            Some((0x411B_B67A_E858_4CAA, 0x3373_B257_42D7_078C))
        );
        // The root of 1 - 16^-28 is a little less than 1 - 16^-28 / 2:
        // 28 digits F and a guard digit of 7, which is dropped.
        assert_eq!(
            root((0x40FF_FFFF_FFFF_FFFF, 0x32FF_FFFF_FFFF_FFFF)),
            Some((0x40FF_FFFF_FFFF_FFFF, 0x32FF_FFFF_FFFF_FFFF))
        );
        // Not normalized, and with digits in the low-order part alone.
        assert_eq!(
            root((0x4300_4000_0000_0000, 0)),
            Some((0x4120_0000_0000_0000, 0x3300_0000_0000_0000))
        );
        assert_eq!(
            root((0x4100_0000_0000_0000, 0x3300_0000_0000_0004)),
            Some((0x3380_0000_0000_0000, 0x2500_0000_0000_0000))
        );
        // The least and the greatest.
        assert_eq!(
            root((0x0010_0000_0000_0000, 0)),
            Some((0x2040_0000_0000_0000, 0x1200_0000_0000_0000))
        );
        assert_eq!(
            root((0x7FFF_FFFF_FFFF_FFFF, 0x71FF_FFFF_FFFF_FFFF)),
            Some((0x6040_0000_0000_0000, 0x5200_0000_0000_0000))
        );
        // A zero of either sign is the positive true zero; a number
        // less than zero has no root.
        assert_eq!(
            root((0xC100_0000_0000_0000, 0x7F00_0000_0000_0000)),
            Some((0, 0))
        );
        assert_eq!(root((0xC140_0000_0000_0000, 0)), None);
        assert_eq!(root((0x8000_0000_0000_0000, 1)), None);
    }

    #[test]
    fn the_square_of_a_root_brackets_the_number() {
        // For many numbers: with the normalized fraction as an integer
        // f of 28 digits, the root's 28 digits r are the nearest
        // integer to the root X of f * 16^28, or of f * 16^27 when the
        // characteristic is odd, the halves upwards: (2r - 1)^2 <=
        // 4 X^2 < (2r + 1)^2.
        let mut seed = 0x1234_5678_9ABC_DEF1u64;
        let mut next = || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed
        };
        for _ in 0..3000 {
            let high = next() & 0x7FFF_FFFF_FFFF_FFFF | 0x0010_0000_0000_0000;
            let low = next();
            let (root, _) = square_root_extended((high, low)).unwrap();
            let (_, c, f) = extended_parts((high, low));
            let (_, cr, r) = extended_parts(square_root_extended((high, low)).unwrap());
            let (c, f) = normalized(c, f, 28);
            let odd = c.rem_euclid(2) == 1;
            assert_eq!(cr, (c + 64 + i32::from(odd)) / 2, "{high:016X}");
            assert!(root >> 52 & 0xF != 0, "{high:016X}: not normalized");
            let shift = 114 - 4 * u32::from(odd);
            let four_f = (f >> (128 - shift), f << shift);
            assert!(wide_product(2 * r - 1, 2 * r - 1) <= four_f, "{high:016X}");
            assert!(four_f < wide_product(2 * r + 1, 2 * r + 1), "{high:016X}");
        }
    }

    #[test]
    fn short_numbers_multiplied() {
        use Exponent::{InRange, Overflow, Underflow};
        assert_eq!(
            multiply_short(0x4120_0000, 0x4130_0000),
            (0x4160_0000, InRange)
        );
        assert_eq!(
            multiply_short(0xC120_0000, 0x4130_0000),
            (0xC160_0000, InRange)
        );
        assert_eq!(
            multiply_short(0xC120_0000, 0xC130_0000),
            (0x4160_0000, InRange)
        );
        // Truncated, not rounded: 0.FFFFFE000001 and 1.0000200001.
        assert_eq!(
            multiply_short(0x40FF_FFFF, 0x40FF_FFFF),
            (0x40FF_FFFE, InRange)
        );
        assert_eq!(
            multiply_short(0x4110_0001, 0x4110_0001),
            (0x4110_0002, InRange)
        );
        // 4 * 4 is 16: the product's first digit is not zero.
        assert_eq!(
            multiply_short(0x4140_0000, 0x4140_0000),
            (0x4210_0000, InRange)
        );
        // Operands that are not normalized.
        assert_eq!(
            multiply_short(0x4300_0200, 0x4100_0003),
            (0x3B60_0000, InRange)
        );
        // A zero is the positive true zero.
        assert_eq!(multiply_short(0xC100_0000, 0x4130_0000), (0, InRange));
        assert_eq!(multiply_short(0x4130_0000, 0xFF00_0000), (0, InRange));
        // The exponent's range.
        assert_eq!(
            multiply_short(0x7F10_0000, 0x7F10_0000),
            (0x3D10_0000, Overflow)
        );
        assert_eq!(
            multiply_short(0x7F10_0000, 0x4210_0000),
            (0x0010_0000, Overflow)
        );
        assert_eq!(
            multiply_short(0x7FF0_0000, 0x4110_0000),
            (0x7FF0_0000, InRange)
        );
        assert_eq!(
            multiply_short(0x0010_0000, 0x0010_0000),
            (0x3F10_0000, Underflow)
        );
        assert_eq!(
            multiply_short(0x8010_0000, 0x4010_0000),
            (0xFF10_0000, Underflow)
        );
        assert_eq!(
            multiply_short(0x0010_0000, 0x4110_0000),
            (0x0010_0000, InRange)
        );
        // By the normalizing of an operand alone.
        assert_eq!(
            multiply_short(0x0000_0001, 0x4110_0000),
            (0x7B10_0000, Underflow)
        );
    }

    #[test]
    fn a_binary_integer_as_an_hfp_number() {
        assert_eq!(convert_from_fixed_long(0), 0);
        assert_eq!(convert_from_fixed_long(1), ONE);
        assert_eq!(convert_from_fixed_long(-1), ONE | 1 << 63);
        assert_eq!(convert_from_fixed_long(i32::MAX), 0x487F_FFFF_FF00_0000);
        assert_eq!(convert_from_fixed_long(i32::MIN), 0xC880_0000_0000_0000);
        assert_eq!(convert_from_fixed_long(0x00FF_FFFF), 0x46FF_FFFF_0000_0000);
        assert_eq!(convert_from_fixed_long(0x1234_5678), 0x4812_3456_7800_0000);
        assert_eq!(
            convert_from_fixed_long(0xFEDC_BA98u32 as i32),
            0xC712_3456_8000_0000
        );
        // A short result is truncated after it is normalized.
        assert_eq!(convert_from_fixed_short(0), 0);
        assert_eq!(convert_from_fixed_short(1), 0x4110_0000);
        assert_eq!(convert_from_fixed_short(i32::MAX), 0x487F_FFFF);
        assert_eq!(convert_from_fixed_short(i32::MIN), 0xC880_0000);
        assert_eq!(convert_from_fixed_short(i32::MIN + 1), 0xC87F_FFFF);
        assert_eq!(convert_from_fixed_short(0x0100_0001), 0x4710_0000);
        assert_eq!(convert_from_fixed_short(0x00FF_FFFF), 0x46FF_FFFF);
        assert_eq!(convert_from_fixed_short(0x1234_5678), 0x4812_3456);
        // An extended one has its low-order part.
        assert_eq!(convert_from_fixed_extended(0), (0, 0));
        assert_eq!(convert_from_fixed_extended(1), (ONE, 0x3300_0000_0000_0000));
        assert_eq!(
            convert_from_fixed_extended(-1),
            (ONE | 1 << 63, 0xB300_0000_0000_0000)
        );
        assert_eq!(
            convert_from_fixed_extended(i32::MAX),
            (0x487F_FFFF_FF00_0000, 0x3A00_0000_0000_0000)
        );
        assert_eq!(
            convert_from_fixed_extended(i32::MIN),
            (0xC880_0000_0000_0000, 0xBA00_0000_0000_0000)
        );
    }

    #[test]
    fn the_modifiers_of_convert_to_fixed() {
        use Rounding::*;
        assert_eq!(
            [0u8, 1, 4, 5, 6, 7].map(Rounding::of_modifier),
            [
                Some(TowardZero),
                Some(NearestAway),
                Some(NearestEven),
                Some(TowardZero),
                Some(Up),
                Some(Down)
            ]
        );
        for m3 in [2u8, 3, 8, 9, 10, 11, 12, 13, 14, 15] {
            assert_eq!(Rounding::of_modifier(m3), None);
        }
    }

    #[test]
    fn an_hfp_number_as_a_binary_integer() {
        use Rounding::*;
        const ALL: [Rounding; 5] = [TowardZero, NearestAway, NearestEven, Up, Down];
        let all = |x: u64| ALL.map(|r| convert_to_fixed_long(x, r));
        // The integer by each method, and the code of the source's
        // sign whatever the integer is.
        assert_eq!(
            all(0x404C_CCCC_CCCC_CCCC),
            [(0, 2), (0, 2), (0, 2), (1, 2), (0, 2)]
        );
        assert_eq!(
            all(0xC04C_CCCC_CCCC_CCCC),
            [(0, 1), (0, 1), (0, 1), (0, 1), (-1, 1)]
        );
        assert_eq!(
            all(0x4080_0000_0000_0000),
            [(0, 2), (1, 2), (0, 2), (1, 2), (0, 2)]
        );
        assert_eq!(
            all(0xC080_0000_0000_0000),
            [(0, 1), (-1, 1), (0, 1), (0, 1), (-1, 1)]
        );
        assert_eq!(
            all(0x4118_0000_0000_0000),
            [(1, 2), (2, 2), (2, 2), (2, 2), (1, 2)]
        );
        assert_eq!(
            all(0xC118_0000_0000_0000),
            [(-1, 1), (-2, 1), (-2, 1), (-1, 1), (-2, 1)]
        );
        assert_eq!(
            all(0x4128_0000_0000_0000),
            [(2, 2), (3, 2), (2, 2), (3, 2), (2, 2)]
        );
        assert_eq!(
            all(0xC128_0000_0000_0000),
            [(-2, 1), (-3, 1), (-2, 1), (-2, 1), (-3, 1)]
        );
        assert_eq!(
            all(0x40C0_0000_0000_0000),
            [(0, 2), (1, 2), (1, 2), (1, 2), (0, 2)]
        );
        assert_eq!(all(0x4130_0000_0000_0000), [(3, 2); 5]);
        assert_eq!(all(0xC130_0000_0000_0000), [(-3, 1); 5]);
        // Just above and just below a half.
        assert_eq!(
            all(0x4128_0000_0000_0001),
            [(2, 2), (3, 2), (3, 2), (3, 2), (2, 2)]
        );
        assert_eq!(
            all(0x4127_FFFF_FFFF_FFFF),
            [(2, 2), (2, 2), (2, 2), (3, 2), (2, 2)]
        );
        // The least numbers are not an underflow.
        assert_eq!(
            all(0x0010_0000_0000_0000),
            [(0, 2), (0, 2), (0, 2), (1, 2), (0, 2)]
        );
        assert_eq!(
            all(0x8000_0000_0000_0001),
            [(0, 1), (0, 1), (0, 1), (0, 1), (-1, 1)]
        );
        // Not normalized: the value.
        assert_eq!(
            all(0x4300_1800_0000_0000),
            [(1, 2), (2, 2), (2, 2), (2, 2), (1, 2)]
        );
        assert_eq!(all(0x4F00_0000_0000_0005), [(80, 2); 5]);
        // With all its digits in the integer: X'12345678', the ends of
        // the range, and one digit more.
        assert_eq!(all(0x4E00_0000_1234_5678), [(0x1234_5678, 2); 5]);
        assert_eq!(all(0xCE00_0000_1234_5678), [(-0x1234_5678, 1); 5]);
        assert_eq!(all(0x4E00_0000_7FFF_FFFF), [(i32::MAX, 2); 5]);
        assert_eq!(all(0xCE00_0000_8000_0000), [(i32::MIN, 1); 5]);
        assert_eq!(all(0x4E00_0000_8000_0000), [(i32::MAX, 3); 5]);
        assert_eq!(all(0x4F00_0000_1234_5678), [(i32::MAX, 3); 5]);
        // A fraction of zero is zero, with the code 0.
        assert_eq!(all(0), [(0, 0); 5]);
        assert_eq!(all(0xC500_0000_0000_0000), [(0, 0); 5]);
        // The range.
        let (max, min) = (i32::MAX, i32::MIN);
        assert_eq!(all(0x487F_FFFF_FF00_0000), [(max, 2); 5]);
        assert_eq!(all(0x4880_0000_0000_0000), [(max, 3); 5]);
        assert_eq!(all(0xC880_0000_0000_0000), [(min, 1); 5]);
        assert_eq!(all(0xC880_0000_0100_0000), [(min, 3); 5]);
        // -2^31 - 0.5: to the even -2^31, or out of the range.
        assert_eq!(
            all(0xC880_0000_0080_0000),
            [(min, 1), (min, 3), (min, 1), (min, 1), (min, 3)]
        );
        // 2^31 - 0.5: the even one is 2^31.
        assert_eq!(
            all(0x487F_FFFF_FF80_0000),
            [(max, 2), (max, 3), (max, 3), (max, 3), (max, 2)]
        );
        assert_eq!(all(0x7FFF_FFFF_FFFF_FFFF), [(max, 3); 5]);
        assert_eq!(all(0xFFFF_FFFF_FFFF_FFFF), [(min, 3); 5]);
        assert_eq!(all(0x4910_0000_0000_0000), [(max, 3); 5]);
        // One digit at the fraction's end, the characteristic by the
        // range's end: 16^2, 16^7, and 16^8 and 16^9, which are beyond.
        assert_eq!(all(0x5000_0000_0000_0001), [(256, 2); 5]);
        assert_eq!(all(0x5500_0000_0000_0001), [(1 << 28, 2); 5]);
        assert_eq!(all(0x5600_0000_0000_0001), [(max, 3); 5]);
        assert_eq!(all(0x5700_0000_0000_0001), [(max, 3); 5]);
        assert_eq!(all(0xD700_0000_0000_0001), [(min, 3); 5]);
        // The short ones.
        let short = |x: u32| ALL.map(|r| convert_to_fixed_short(x, r));
        assert_eq!(short(0x4118_0000), [(1, 2), (2, 2), (2, 2), (2, 2), (1, 2)]);
        assert_eq!(
            short(0xC128_0000),
            [(-2, 1), (-3, 1), (-2, 1), (-2, 1), (-3, 1)]
        );
        assert_eq!(short(0x487F_FFFF), [(0x7FFF_FF00, 2); 5]);
        assert_eq!(short(0x4880_0000), [(max, 3); 5]);
        assert_eq!(short(0xC880_0000), [(min, 1); 5]);
        assert_eq!(short(0xC500_0000), [(0, 0); 5]);
        assert_eq!(short(0x4612_3456), [(0x0012_3456, 2); 5]);
        assert_eq!(short(0x4712_3456), [(0x0123_4560, 2); 5]);
        // The greatest characteristics, and 16^38 and 16^37.
        assert_eq!(short(0x7F10_0000), [(max, 3); 5]);
        assert_eq!(short(0xFF10_0000), [(min, 3); 5]);
        assert_eq!(short(0x6710_0000), [(max, 3); 5]);
        assert_eq!(short(0x6701_0000), [(max, 3); 5]);
        // The extended ones: the low-order part's digits count, its
        // sign and characteristic do not.
        let extended = |x: Extended| ALL.map(|r| convert_to_fixed_extended(x, r));
        assert_eq!(
            extended((0x4118_0000_0000_0000, 0)),
            [(1, 2), (2, 2), (2, 2), (2, 2), (1, 2)]
        );
        assert_eq!(
            extended((0x4128_0000_0000_0000, 0xFF00_0000_0000_0000)),
            [(2, 2), (3, 2), (2, 2), (3, 2), (2, 2)]
        );
        assert_eq!(
            extended((0xC128_0000_0000_0000, 1)),
            [(-2, 1), (-3, 1), (-3, 1), (-2, 1), (-3, 1)]
        );
        assert_eq!(
            extended((0x4120_0000_0000_0000, 1)),
            [(2, 2), (2, 2), (2, 2), (3, 2), (2, 2)]
        );
        assert_eq!(
            extended((0x487F_FFFF_FFFF_FFFF, 0x3AFF_FFFF_FFFF_FFFF)),
            [(max, 2), (max, 3), (max, 3), (max, 3), (max, 2)]
        );
        assert_eq!(
            extended((0xC880_0000_0000_0000, 1)),
            [(min, 1), (min, 1), (min, 1), (min, 1), (min, 3)]
        );
        assert_eq!(
            extended((0xC100_0000_0000_0000, 0x7F00_0000_0000_0000)),
            [(0, 0); 5]
        );
        assert_eq!(
            extended((0x4100_0000_0000_0000, 1)),
            [(0, 2), (0, 2), (0, 2), (1, 2), (0, 2)]
        );
        // Not normalized, with all its digits in the integer, and with
        // one behind the point: X'12345678.8'.
        assert_eq!(
            extended((0x5C00_0000_0000_0000, 0x1234_5678)),
            [(0x1234_5678, 2); 5]
        );
        assert_eq!(
            extended((0xDC00_0000_0000_0000, 0x1234_5678)),
            [(-0x1234_5678, 1); 5]
        );
        assert_eq!(
            extended((0x5C00_0000_0000_0000, 0x8000_0000)),
            [(max, 3); 5]
        );
        assert_eq!(
            extended((0x5B00_0000_0000_0000, 0x1_2345_6788)),
            [
                (0x1234_5678, 2),
                (0x1234_5679, 2),
                (0x1234_5678, 2),
                (0x1234_5679, 2),
                (0x1234_5678, 2)
            ]
        );
    }
}
