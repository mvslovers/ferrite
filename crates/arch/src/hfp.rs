//! Hexadecimal floating point beyond S/370's own instructions: what an
//! instruction means, as a function of its operands as they are in a
//! register or in storage, without the CPU's type.
//!
//! An HFP number has a sign bit, a characteristic of seven bits (the
//! exponent of 16 in excess-64 notation) and a fraction of six (short)
//! or fourteen (long) hexadecimal digits with the radix point to its
//! left (GA22-7000-10, pp. 9-1 and 9-2).

/// SQUARE ROOT (ESA/390's square-root facility; SA22-7201-08, pp. 18-21
/// and 18-22) on a fraction of `digits` hexadecimal digits: the
/// characteristic and the fraction of the normalized and rounded root,
/// or `None` for an operand less than zero, the HFP-square-root
/// exception.
fn square_root(
    negative: bool,
    characteristic: u32,
    fraction: u64,
    digits: u32,
) -> Option<(u32, u64)> {
    // "When the fraction of the second operand is zero, the sign and
    // characteristic of the second operand are ignored, and the
    // operation is completed by placing a positive true zero": a
    // negative zero is no negative operand.
    if fraction == 0 {
        return Some((0, 0));
    }
    if negative {
        return None;
    }
    // "If the second operand is unnormalized and greater than zero, the
    // operand is first normalized." The characteristic may go below
    // zero on the way; the result's is in the range 26 to 96
    // (programming note 3).
    let (mut characteristic, mut fraction) = (characteristic as i32, fraction);
    while fraction >> (4 * (digits - 1)) == 0 {
        fraction <<= 4;
        characteristic -= 1;
    }
    // "The result characteristic is one-half of the sum of the operand
    // characteristic and either 64, if the operand characteristic is
    // even, or 65, if it is odd. If the operand characteristic is odd,
    // the operand fraction is shifted right one digit position."
    let odd = characteristic.rem_euclid(2) == 1;
    let characteristic = (characteristic + 64 + i32::from(odd)) / 2;
    // The intermediate result has one digit more than the format, a
    // guard digit on the right, and is not rounded: of the root of the
    // fraction F = fraction / 16^digits, or of F / 16 when the
    // characteristic is odd, the first digits + 1 digits, which are the
    // whole part of the root of fraction * 16^(digits + 2), or of
    // fraction * 16^(digits + 1).
    let shift = 4 * (digits + 2 - u32::from(odd));
    let root = (u128::from(fraction) << shift).isqrt() as u64;
    // "A one is added to the leftmost bit of the guard digit of the
    // intermediate result, any carry is propagated to the left, and the
    // guard digit is dropped." The carry cannot leave the leftmost
    // digit (programming note 2).
    Some((characteristic as u32, (root + 8) >> 4))
}

/// SQUARE ROOT of a long HFP number (SQDR, SQD): the root, or `None`
/// for an operand less than zero.
pub fn square_root_long(operand: u64) -> Option<u64> {
    let fraction = operand & 0x00FF_FFFF_FFFF_FFFF;
    let characteristic = (operand >> 56) as u32 & 0x7F;
    let (characteristic, fraction) = square_root(operand >> 63 != 0, characteristic, fraction, 14)?;
    Some(u64::from(characteristic) << 56 | fraction)
}

/// SQUARE ROOT of a short HFP number (SQER, SQE): the root, or `None`
/// for an operand less than zero.
pub fn square_root_short(operand: u32) -> Option<u32> {
    let fraction = u64::from(operand & 0x00FF_FFFF);
    let characteristic = operand >> 24 & 0x7F;
    let (characteristic, fraction) = square_root(operand >> 31 != 0, characteristic, fraction, 6)?;
    Some(characteristic << 24 | fraction as u32)
}

/// Where the characteristic of a normalized result lies (SA22-7201-08,
/// p. 9-1; the instructions' own paragraphs on the two exceptions).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Exponent {
    /// 0 to 127: the result is as it stands.
    InRange,
    /// "The characteristic of the normalized result would exceed 127 and
    /// the fraction is not zero": the result that comes with this has a
    /// characteristic "128 less than the correct value", and the
    /// HFP-exponent-overflow exception follows.
    Overflow,
    /// "The characteristic of the normalized result would be less than
    /// zero and the fraction is not zero": the result that comes with
    /// this has a characteristic "128 greater than the correct value".
    /// Whether it is placed, with the HFP-exponent-underflow exception,
    /// or a positive true zero without one, is the PSW's mask bit, which
    /// the caller has.
    Underflow,
}

/// A number in the window of [`multiply_add`]: `digits` / 16^31 times
/// 16^(`characteristic` - 64). The window has 32 hexadecimal digits; a
/// term has its first digit zero, so that a sum of two has room, and
/// its second digit not zero (it is normalized).
#[derive(Clone, Copy)]
struct Term {
    negative: bool,
    characteristic: i32,
    digits: u128,
}

impl Term {
    /// A number with digits behind the radix point in the window's
    /// places 2 and after, normalized, or `None` for a zero.
    fn normalized(negative: bool, characteristic: i32, digits: u128) -> Option<Self> {
        debug_assert!(digits >> 124 == 0);
        if digits == 0 {
            return None;
        }
        let zeros = digits.leading_zeros() / 4 - 1;
        Some(Self {
            negative,
            characteristic: characteristic - zeros as i32,
            digits: digits << (4 * zeros),
        })
    }
}

/// MULTIPLY AND ADD of ESA/390's HFP multiply-add/subtract facility
/// (SA22-7201-08, p. 18-20; SA22-7832-12, pp. 18-19 and 18-20) on
/// numbers with a sign, a characteristic and a fraction of fourteen
/// digits: "The third and second HFP operands are multiplied, forming
/// an intermediate product, and the first operand is then added
/// algebraically to the intermediate product, forming an intermediate
/// result. The exponent and fraction of the intermediate product and
/// intermediate result are maintained exactly. The intermediate result,
/// if nonzero, is normalized and truncated to the operand format."
///
/// The result is the sign, the characteristic, which may be outside 0
/// to 127, and the first `digits` digits of the fraction; `None` is a
/// zero ("the result is made a positive true zero").
///
/// The product has 28 digits and the first operand 14, and their
/// characteristics may be far apart, so the exact sum can have some
/// hundred digits. Only its first fourteen are wanted. Both terms are
/// normalized first, which changes no value, and added in a window of
/// 32 digits that begins one digit before the term with the greater
/// characteristic. What the other term has to the right of the window
/// is kept as the one fact that it is not zero. That is enough: a term
/// loses digits there only when it begins three or more digits after
/// the other one, so it is the smaller one, the sum begins in the
/// window's first three digits, and of the digits it lost the window's
/// digits see a borrow when the signs differ and nothing when they are
/// the same.
fn multiply_add(
    first: (bool, i32, u64),
    second: (bool, i32, u64),
    third: (bool, i32, u64),
    digits: u32,
) -> Option<(bool, i32, u64)> {
    // "The sum of the characteristics of the second and third operands,
    // less 64", for a product fraction of 28 digits: the exact product
    // of the fractions, in the window's places 2 to 29. The first
    // operand's fourteen digits are in the places 2 to 15.
    let product = Term::normalized(
        second.0 != third.0,
        second.1 + third.1 - 64,
        (u128::from(second.2) * u128::from(third.2)) << 12,
    );
    let addend = Term::normalized(first.0, first.1, u128::from(first.2) << 68);
    let sum = match (product, addend) {
        (None, None) => return None,
        (Some(term), None) | (None, Some(term)) => term,
        (Some(product), Some(addend)) => {
            let (greater, smaller) = if product.characteristic >= addend.characteristic {
                (product, addend)
            } else {
                (addend, product)
            };
            // The smaller characteristic's term, shifted right to the
            // greater one's places, and whether digits left the window.
            let shift = 4 * (greater.characteristic - smaller.characteristic) as u32;
            let (aligned, lost) = if shift >= 128 {
                (0, true)
            } else {
                (
                    smaller.digits >> shift,
                    smaller.digits & ((1 << shift) - 1) != 0,
                )
            };
            let (negative, digits) = if greater.negative == smaller.negative {
                (greater.negative, greater.digits + aligned)
            } else if lost {
                (greater.negative, greater.digits - aligned - 1)
            } else if greater.digits >= aligned {
                (greater.negative, greater.digits - aligned)
            } else {
                (smaller.negative, aligned - greater.digits)
            };
            if digits == 0 {
                return None;
            }
            Term {
                negative,
                characteristic: greater.characteristic,
                digits,
            }
        }
    };
    // "Normalized and truncated to the operand format": the sum begins
    // in the window's first digit after a carry, in the second, or
    // further right after a difference.
    let zeros = sum.digits.leading_zeros() / 4;
    let fraction = ((sum.digits << (4 * zeros)) >> (128 - 4 * digits)) as u64;
    Some((
        sum.negative,
        sum.characteristic + 1 - zeros as i32,
        fraction,
    ))
}

/// The sign, the characteristic and the fraction of a long HFP number.
const fn long_parts(operand: u64) -> (bool, i32, u64) {
    (
        operand >> 63 != 0,
        (operand >> 56 & 0x7F) as i32,
        operand & 0x00FF_FFFF_FFFF_FFFF,
    )
}

/// The same of a short HFP number, its fraction as the first six of
/// fourteen digits.
const fn short_parts(operand: u32) -> (bool, i32, u64) {
    (
        operand >> 31 != 0,
        (operand >> 24 & 0x7F) as i32,
        ((operand & 0x00FF_FFFF) as u64) << 32,
    )
}

/// Where a characteristic lies, for a result that is not zero.
pub(crate) const fn exponent(characteristic: i32) -> Exponent {
    if characteristic > 127 {
        Exponent::Overflow
    } else if characteristic < 0 {
        Exponent::Underflow
    } else {
        Exponent::InRange
    }
}

/// MULTIPLY AND ADD of long HFP numbers (MADR, MAD): the third operand
/// times the second, plus the first; the normalized and truncated
/// result with its characteristic modulo 128, and where the
/// characteristic lies. A zero is the positive true zero.
pub fn multiply_add_long(first: u64, second: u64, third: u64) -> (u64, Exponent) {
    match multiply_add(long_parts(first), long_parts(second), long_parts(third), 14) {
        None => (0, Exponent::InRange),
        Some((negative, characteristic, fraction)) => (
            u64::from(negative) << 63 | ((characteristic & 0x7F) as u64) << 56 | fraction,
            exponent(characteristic),
        ),
    }
}

/// MULTIPLY AND SUBTRACT of long HFP numbers (MSDR, MSD): the third
/// operand times the second, minus the first ("the first operand is ...
/// subtracted from the product").
pub fn multiply_subtract_long(first: u64, second: u64, third: u64) -> (u64, Exponent) {
    multiply_add_long(first ^ 1 << 63, second, third)
}

/// MULTIPLY AND ADD of short HFP numbers (MAER, MAE).
pub fn multiply_add_short(first: u32, second: u32, third: u32) -> (u32, Exponent) {
    match multiply_add(
        short_parts(first),
        short_parts(second),
        short_parts(third),
        6,
    ) {
        None => (0, Exponent::InRange),
        Some((negative, characteristic, fraction)) => (
            u32::from(negative) << 31 | ((characteristic & 0x7F) as u32) << 24 | fraction as u32,
            exponent(characteristic),
        ),
    }
}

/// MULTIPLY AND SUBTRACT of short HFP numbers (MSER, MSE).
pub fn multiply_subtract_short(first: u32, second: u32, third: u32) -> (u32, Exponent) {
    multiply_add_short(first ^ 1 << 31, second, third)
}

/// The 28 digits of an extended result that is not normalized, as the
/// two parts that a register pair gets: "The high-order characteristic
/// of the intermediate extended result is set to the characteristic of
/// the intermediate product, modulo 128. The low-order characteristic
/// ... is set to 14 less than the high-order characteristic, modulo
/// 128. Wrap-around of the characteristic is independent of whether the
/// result fraction is zero" (SA22-7832-12, pp. 18-21 and 18-22). The
/// low-order part has the sign of the high-order part (p. 18-4).
fn unnormalized(negative: bool, characteristic: i32, digits: u128) -> (u64, u64) {
    const FRACTION: u64 = 0x00FF_FFFF_FFFF_FFFF;
    let sign = u64::from(negative) << 63;
    (
        sign | (characteristic.rem_euclid(128) as u64) << 56 | (digits >> 56) as u64 & FRACTION,
        sign | ((characteristic - 14).rem_euclid(128) as u64) << 56 | digits as u64 & FRACTION,
    )
}

/// MULTIPLY UNNORMALIZED of z/Architecture's HFP-unnormalized-extensions
/// facility (MY, MYR, MYH, MYHR, MYL, MYLR; SA22-7832-12, pp. 18-22 and
/// 18-23): the high-order and the low-order part of the extended
/// product of two long numbers. "The intermediate-product fraction is
/// not inspected for leading hexadecimal zero digits and is used
/// without shifting"; its characteristic is the sum of the operands'
/// less 64, and "the sign of the result is the exclusive or of the
/// operand signs, including the case when the result fraction is zero".
pub fn multiply_unnormalized(second: u64, third: u64) -> (u64, u64) {
    let (a, b) = (long_parts(second), long_parts(third));
    unnormalized(
        a.0 != b.0,
        a.1 + b.1 - 64,
        u128::from(a.2) * u128::from(b.2),
    )
}

/// MULTIPLY AND ADD UNNORMALIZED of the same facility (MAY, MAYR, MAYH,
/// MAYHR, MAYL, MAYLR; pp. 18-20 to 18-22): the third operand times
/// the second, plus the first, as the two parts of an extended result.
///
/// The product's 28 digits are a window. The first operand is aligned
/// with it by its characteristic, to the left or to the right, and
/// "all hexadecimal digits shifted out are preserved and participate in
/// the subsequent addition"; the sum "is maintained exactly", and
/// "only those 28 hexadecimal digits of the intermediate-sum fraction
/// which are aligned with the 28 hexadecimal digits of the
/// intermediate-product fraction are used". So a carry out of the
/// window and digits to its left are lost, and digits to its right are
/// dropped, but both count for which term is the greater and for the
/// borrow. "The sign of the result is determined by the rules of
/// algebra, unless the entire intermediate-sum fraction is zero, in
/// which case the sign of the result is made positive": a sum whose
/// digits are all outside the window keeps its sign over a fraction of
/// zeros. The characteristic is the product's, which is compared with
/// the first operand's before it wraps.
pub fn multiply_add_unnormalized(first: u64, second: u64, third: u64) -> (u64, u64) {
    const WINDOW: u128 = (1 << 112) - 1;
    let (addend, a, b) = (long_parts(first), long_parts(second), long_parts(third));
    let product = u128::from(a.2) * u128::from(b.2);
    let (product_negative, characteristic) = (a.0 != b.0, a.1 + b.1 - 64);
    // The first operand in the window's units is its fraction times
    // 16^shift: whether it has digits to the left of the window, its
    // digits in the window, and whether it has digits to the right.
    let fraction = u128::from(addend.2);
    let shift = addend.1 - characteristic + 14;
    let (left, within, right) = if shift >= 28 {
        (fraction != 0, 0, false)
    } else if shift >= 0 {
        (
            fraction >> (4 * (28 - shift)) != 0,
            fraction << (4 * shift) & WINDOW,
            false,
        )
    } else if shift > -14 {
        (
            false,
            fraction >> (-4 * shift),
            fraction & ((1 << (-4 * shift)) - 1) != 0,
        )
    } else {
        (false, 0, fraction != 0)
    };
    let (negative, digits) = if product_negative == addend.0 {
        // A carry out of the window is lost.
        (
            product_negative && (product != 0 || fraction != 0),
            (product + within) & WINDOW,
        )
    } else if left {
        // The first operand is the greater, by its digits to the left.
        (addend.0, within.wrapping_sub(product) & WINDOW)
    } else if right {
        // The first operand is its digits in the window and something
        // less than one unit more.
        if product > within {
            (product_negative, product - within - 1)
        } else {
            (addend.0, within - product)
        }
    } else {
        match product.cmp(&within) {
            core::cmp::Ordering::Greater => (product_negative, product - within),
            core::cmp::Ordering::Less => (addend.0, within - product),
            core::cmp::Ordering::Equal => (false, 0),
        }
    };
    unnormalized(negative, characteristic, digits)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_manuals_examples_of_a_short_root() {
        // SA22-7832-12, p. 18-24, programming note 1.
        assert_eq!(square_root_short(0x4219_0000), Some(0x4150_0000));
        assert_eq!(square_root_short(0x4040_0000), Some(0x4080_0000));
        assert_eq!(square_root_short(0x4080_0000), Some(0x40B5_04F3));
        assert_eq!(square_root_short(0x4180_0000), Some(0x412D_413D));
    }

    #[test]
    fn a_root_is_rounded_by_its_guard_digit() {
        // The root of 2 is 1.6A09E667F3BCC 908...: the guard digit 9
        // rounds up. Of 3 it is 1.BB67AE8584CAA 73...: it does not. Of
        // 5 it is 2.3C6EF372FE94F 82...: the 8 rounds up, with a carry.
        assert_eq!(
            square_root_long(0x4120_0000_0000_0000),
            Some(0x4116_A09E_667F_3BCD)
        );
        assert_eq!(
            square_root_long(0x4130_0000_0000_0000),
            Some(0x411B_B67A_E858_4CAA)
        );
        assert_eq!(
            square_root_long(0x4150_0000_0000_0000),
            Some(0x4123_C6EF_372F_E950)
        );
        // Short: of 3 it is 1.BB67A E8...: up; of 2 1.6A09E 66...: not.
        assert_eq!(square_root_short(0x4130_0000), Some(0x411B_B67B));
        assert_eq!(square_root_short(0x4120_0000), Some(0x4116_A09E));
    }

    #[test]
    fn the_characteristic_is_halved_with_a_shift_when_it_is_odd() {
        assert_eq!(
            square_root_long(0x4140_0000_0000_0000),
            Some(0x4120_0000_0000_0000)
        );
        assert_eq!(
            square_root_long(0x4210_0000_0000_0000),
            Some(0x4140_0000_0000_0000)
        );
        assert_eq!(
            square_root_long(0x4010_0000_0000_0000),
            Some(0x4040_0000_0000_0000)
        );
        assert_eq!(
            square_root_long(0x3F10_0000_0000_0000),
            Some(0x4010_0000_0000_0000)
        );
        assert_eq!(square_root_short(0x4210_0000), Some(0x4140_0000));
        assert_eq!(square_root_short(0x3F10_0000), Some(0x4010_0000));
    }

    #[test]
    fn a_zero_fraction_gives_a_positive_true_zero_whatever_the_rest() {
        for zero in [
            0,
            0x4500_0000_0000_0000,
            0x8000_0000_0000_0000,
            0xC500_0000_0000_0000,
        ] {
            assert_eq!(square_root_long(zero), Some(0), "{zero:016X}");
            assert_eq!(
                square_root_short((zero >> 32) as u32),
                Some(0),
                "{zero:016X}"
            );
        }
    }

    #[test]
    fn an_operand_less_than_zero_has_no_root() {
        assert_eq!(square_root_long(0xC140_0000_0000_0000), None);
        assert_eq!(square_root_long(0xC100_0000_0000_0001), None);
        assert_eq!(square_root_long(0x8000_0000_0000_0001), None);
        assert_eq!(square_root_short(0xC140_0000), None);
        assert_eq!(square_root_short(0x8000_0001), None);
    }

    #[test]
    fn an_unnormalized_operand_is_normalized_first() {
        assert_eq!(
            square_root_long(0x4204_0000_0000_0000),
            Some(0x4120_0000_0000_0000)
        );
        assert_eq!(
            square_root_long(0x4E00_0000_0000_0004),
            Some(0x4120_0000_0000_0000)
        );
        assert_eq!(square_root_short(0x4204_0000), Some(0x4120_0000));
        assert_eq!(square_root_short(0x4600_0004), Some(0x4120_0000));
        // An odd number of digits to shift changes the characteristic's
        // parity: 2 as X'42020000...'.
        assert_eq!(
            square_root_long(0x4202_0000_0000_0000),
            Some(0x4116_A09E_667F_3BCD)
        );
    }

    #[test]
    fn the_ends_of_the_range() {
        // The largest number: the root's fraction is 3.FFFFFFFFFFFFF F...
        // and rounds up to 4 (characteristic 96, programming note 3).
        assert_eq!(
            square_root_long(0x7FFF_FFFF_FFFF_FFFF),
            Some(0x6040_0000_0000_0000)
        );
        assert_eq!(square_root_short(0x7FFF_FFFF), Some(0x6040_0000));
        // The smallest: 16^-78, whose root is 16^-39 (characteristic 26).
        assert_eq!(
            square_root_long(0x0000_0000_0000_0001),
            Some(0x1A10_0000_0000_0000)
        );
        // The smallest normalized: 16^-65, the root 4 * 16^-33.
        assert_eq!(
            square_root_long(0x0010_0000_0000_0000),
            Some(0x2040_0000_0000_0000)
        );
        // The smallest short: 16^-70, the root 16^-35 (characteristic 30).
        assert_eq!(square_root_short(0x0000_0001), Some(0x1E10_0000));
        // All ones with an odd characteristic round up to 4, with an
        // even one they stay below 1.
        assert_eq!(
            square_root_long(0x41FF_FFFF_FFFF_FFFF),
            Some(0x4140_0000_0000_0000)
        );
        assert_eq!(
            square_root_long(0x40FF_FFFF_FFFF_FFFF),
            Some(0x40FF_FFFF_FFFF_FFFF)
        );
        assert_eq!(square_root_short(0x41FF_FFFF), Some(0x4140_0000));
        assert_eq!(square_root_short(0x40FF_FFFF), Some(0x40FF_FFFF));
    }

    #[test]
    fn the_square_of_a_root_brackets_its_operand() {
        // For fractions with an even characteristic of 64: the root r
        // (of 14 digits) is the nearest to the true root, so
        // (r - 1/2)^2 <= x < (r + 1/2)^2 in units of the last digit.
        let mut seed = 0x9E37_79B9_7F4A_7C15u64;
        for _ in 0..2000 {
            seed = seed
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            let fraction = (seed >> 8) | 0x0010_0000_0000_0000;
            let x = 0x4000_0000_0000_0000 | (fraction & 0x00FF_FFFF_FFFF_FFFF);
            let root = square_root_long(x).unwrap();
            assert_eq!(root >> 56, 0x40);
            // r in units of 16^-14, x in units of 16^-14: r^2 against
            // x * 16^14, both doubled once to have the halves whole.
            let r = u128::from(root & 0x00FF_FFFF_FFFF_FFFF);
            let x = u128::from(x & 0x00FF_FFFF_FFFF_FFFF) << 56;
            assert!((2 * r - 1).pow(2) <= 4 * x, "{root:016X}");
            assert!(4 * x < (2 * r + 1).pow(2), "{root:016X}");
        }
    }

    /// MULTIPLY AND ADD by another way, for the tests: the product and
    /// the first operand as rows of hexadecimal digits, one row long
    /// enough for both, added or subtracted digit by digit. The result
    /// as [`multiply_add`] gives it.
    fn by_digits(
        first: (bool, i32, u64),
        second: (bool, i32, u64),
        third: (bool, i32, u64),
        digits: u32,
    ) -> Option<(bool, i32, u64)> {
        // A term: its sign, the exponent of 16 of its radix point, and
        // its digits behind the point.
        let row = |value: u128, count: u32| -> Vec<u8> {
            (0..count)
                .map(|i| (value >> (4 * (count - 1 - i)) & 0xF) as u8)
                .collect()
        };
        let product = (
            second.0 != third.0,
            second.1 + third.1 - 128,
            row(u128::from(second.2) * u128::from(third.2), 28),
        );
        let addend = (first.0, first.1 - 64, row(u128::from(first.2), 14));
        // One row for both: its place 0 is for a carry, its place 1 has
        // the weight 16^(top - 1).
        let top = product.1.max(addend.1);
        let low = (product.1 - 28).min(addend.1 - 14);
        let length = (top - low + 1) as usize;
        let place = |term: &(bool, i32, Vec<u8>)| -> Vec<u8> {
            let mut out = vec![0u8; length];
            for (m, &digit) in term.2.iter().enumerate() {
                out[(top - term.1) as usize + m + 1] = digit;
            }
            out
        };
        let (p, a) = (place(&product), place(&addend));
        let (negative, sum) = if product.0 == addend.0 {
            let mut sum = vec![0u8; length];
            let mut carry = 0;
            for j in (0..length).rev() {
                let digit = p[j] + a[j] + carry;
                sum[j] = digit & 0xF;
                carry = digit >> 4;
            }
            assert_eq!(carry, 0);
            (product.0, sum)
        } else {
            // The greater magnitude minus the smaller; rows compare as
            // their numbers do.
            let (negative, greater, smaller) = if p >= a {
                (product.0, &p, &a)
            } else {
                (addend.0, &a, &p)
            };
            let mut difference = vec![0u8; length];
            let mut borrow = 0;
            for j in (0..length).rev() {
                let digit = 16 + greater[j] - smaller[j] - borrow;
                difference[j] = digit & 0xF;
                borrow = 1 - (digit >> 4);
            }
            assert_eq!(borrow, 0);
            (negative, difference)
        };
        let begin = sum.iter().position(|&digit| digit != 0)?;
        let fraction = (0..digits as usize).fold(0u64, |fraction, i| {
            fraction << 4 | u64::from(sum.get(begin + i).copied().unwrap_or(0))
        });
        Some((negative, top - begin as i32 + 1 + 64, fraction))
    }

    #[test]
    fn a_product_plus_and_minus_the_first_operand() {
        // 2 * 3 + 1 = 7, 2 * 3 - 1 = 5, 2 * 3 - 7 = -1, 2 * 3 - 6 = 0.
        let (one, two, three) = (
            0x4110_0000_0000_0000u64,
            0x4120_0000_0000_0000u64,
            0x4130_0000_0000_0000u64,
        );
        let range = Exponent::InRange;
        assert_eq!(
            multiply_add_long(one, two, three),
            (0x4170_0000_0000_0000, range)
        );
        assert_eq!(
            multiply_subtract_long(one, two, three),
            (0x4150_0000_0000_0000, range)
        );
        assert_eq!(
            multiply_subtract_long(0x4170_0000_0000_0000, two, three),
            (0xC110_0000_0000_0000, range)
        );
        // "Unless the intermediate-result fraction is zero, in which
        // case the result is made a positive true zero": whatever the
        // signs and the characteristics.
        assert_eq!(
            multiply_subtract_long(0x4160_0000_0000_0000, two, three),
            (0, range)
        );
        assert_eq!(
            multiply_add_long(0x4160_0000_0000_0000, two ^ 1 << 63, three),
            (0, range)
        );
        assert_eq!(
            multiply_add_long(0xFF00_0000_0000_0000, 0x8000_0000_0000_0000, three),
            (0, range)
        );
        // The short ones, with the same numbers.
        assert_eq!(
            multiply_add_short(0x4110_0000, 0x4120_0000, 0x4130_0000),
            (0x4170_0000, range)
        );
        assert_eq!(
            multiply_subtract_short(0x4110_0000, 0x4120_0000, 0x4130_0000),
            (0x4150_0000, range)
        );
        assert_eq!(
            multiply_subtract_short(0x4160_0000, 0x4120_0000, 0x4130_0000),
            (0, range)
        );
        // The second operand and the third are the factors, either way
        // round; the first is the one that is added.
        assert_eq!(
            multiply_add_long(three, one, two),
            (0x4150_0000_0000_0000, range)
        );
        assert_eq!(
            multiply_add_long(three, two, one),
            (0x4150_0000_0000_0000, range)
        );
    }

    #[test]
    fn the_product_is_kept_exactly_and_the_result_is_truncated() {
        let range = Exponent::InRange;
        // 0.FFFFFFFFFFFFFF squared is 0.FFFFFFFFFFFFFE 00000000000001:
        // truncated, not rounded.
        let most = 0x40FF_FFFF_FFFF_FFFFu64;
        assert_eq!(
            multiply_add_long(0, most, most),
            (0x40FF_FFFF_FFFF_FFFE, range)
        );
        // Minus 0.FFFFFFFFFFFFFE, the digits of the product that a
        // MULTIPLY would have dropped are the result: 16^-28.
        assert_eq!(
            multiply_subtract_long(0x40FF_FFFF_FFFF_FFFE, most, most),
            (0x2510_0000_0000_0000, range)
        );
        // An operand that is not normalized loses nothing: 0.00000000000001
        // (16^-14) times 16^13 * 0.1 (16^12) is 16^-2, as with the
        // normalized 0x3310... for the first factor.
        assert_eq!(
            multiply_add_long(0, 0x4000_0000_0000_0001, 0x4D10_0000_0000_0000),
            (0x3F10_0000_0000_0000, range)
        );
        assert_eq!(
            multiply_add_long(0, 0x3310_0000_0000_0000, 0x4D10_0000_0000_0000),
            (0x3F10_0000_0000_0000, range)
        );
        // A first operand far below the product: added, it changes
        // nothing; subtracted from a product whose other digits are
        // zero, it borrows through all of them.
        let (one, tiny) = (0x4110_0000_0000_0000u64, 0x0110_0000_0000_0000u64);
        assert_eq!(multiply_add_long(tiny, one, one), (one, range));
        assert_eq!(
            multiply_subtract_long(tiny, one, one),
            (0x40FF_FFFF_FFFF_FFFF, range)
        );
        // And a product far below the first operand, the same.
        assert_eq!(
            multiply_add_long(one, tiny, 0x4010_0000_0000_0000),
            (one, range)
        );
        assert_eq!(
            multiply_subtract_long(one, tiny, 0x4010_0000_0000_0000),
            (0xC0FF_FFFF_FFFF_FFFF, range)
        );
        // The borrow of what a term has beyond the window is one unit
        // of the window's last digit, no more. The factors
        // 0.00002FFFFFFFFD and 0.00005000000005 have the product 15 *
        // 16^-10 - 15 * 16^-28, whose digits are an E, seventeen F and
        // a 1; under 16^3 the F fill the window to its end and the 1
        // is beyond it. 16^3 minus that product is 0.FFFFFFFFFFFF10...
        // times 16^3.
        let (a, b) = (0x4000_002F_FFFF_FFFDu64, 0x4000_0050_0000_0005u64);
        assert_eq!(
            multiply_subtract_long(0x4410_0000_0000_0000, a, b),
            (0xC3FF_FFFF_FFFF_FF10, range)
        );
        assert_eq!(
            by_digits(
                (true, 0x44, 0x0010_0000_0000_0000),
                long_parts(a),
                long_parts(b),
                14
            ),
            Some((true, 0x43, 0x00FF_FFFF_FFFF_FF10))
        );
        // Short: six digits of the result, the others dropped.
        assert_eq!(
            multiply_add_short(0, 0x40FF_FFFF, 0x40FF_FFFF),
            (0x40FF_FFFE, range)
        );
        assert_eq!(
            multiply_subtract_short(0x40FF_FFFE, 0x40FF_FFFF, 0x40FF_FFFF),
            (0x3510_0000, range)
        );
    }

    #[test]
    fn the_exponent_of_the_result_alone_is_judged() {
        // 16^62 * 16^62 = 16^124 has the characteristic 189.
        let big = 0x7F10_0000_0000_0000u64;
        assert_eq!(
            multiply_add_long(0, big, big),
            (0x3D10_0000_0000_0000, Exponent::Overflow)
        );
        // "HFP exponent overflow is not recognized on intermediate
        // values, provided the normalized result can be represented":
        // the product's fraction has leading zeros that bring it back.
        assert_eq!(
            multiply_add_long(0, 0x7F00_0000_0000_0001, 0x4E10_0000_0000_0000),
            (0x7F10_0000_0000_0000, Exponent::InRange)
        );
        // 16^-65 * 16^-65 = 16^-130 has the characteristic -65.
        let small = 0x0010_0000_0000_0000u64;
        assert_eq!(
            multiply_add_long(0, small, small),
            (0x3F10_0000_0000_0000, Exponent::Underflow)
        );
        assert_eq!(
            multiply_add_long(0, small ^ 1 << 63, small),
            (0xBF10_0000_0000_0000, Exponent::Underflow)
        );
        // The characteristics 0 and 127 are in the range.
        assert_eq!(
            multiply_add_long(0, 0x4110_0000_0000_0000, small),
            (small, Exponent::InRange)
        );
        assert_eq!(
            multiply_add_short(0, 0x4110_0000, 0x7FFF_FFFF),
            (0x7FFF_FFFF, Exponent::InRange)
        );
        // A product out of range that the first operand brings back.
        assert_eq!(
            multiply_add_long(0x4110_0000_0000_0000, small, small),
            (0x4110_0000_0000_0000, Exponent::InRange)
        );
        // A difference that leaves the range downwards: 16^-65, the
        // smallest normalized number, minus 15 * 16^-66 is 16^-66.
        assert_eq!(
            multiply_subtract_long(0x000F_0000_0000_0000, 0x4110_0000_0000_0000, small),
            (0x7F10_0000_0000_0000, Exponent::Underflow)
        );
        // A sum whose carry leaves it upwards.
        assert_eq!(
            multiply_add_short(0x7FF0_0000, 0x4110_0000, 0x7FF0_0000),
            (0x001E_0000, Exponent::Overflow)
        );
        assert_eq!(
            multiply_add_short(0, 0x0010_0000, 0x0010_0000),
            (0x3F10_0000, Exponent::Underflow)
        );
    }

    #[test]
    fn as_by_digits_for_many_operands() {
        let range = |characteristic: i32| {
            if characteristic > 127 {
                Exponent::Overflow
            } else if characteristic < 0 {
                Exponent::Underflow
            } else {
                Exponent::InRange
            }
        };
        let mut seed = 0x2545_F491_4F6C_DD1Du64;
        let mut next = || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed
        };
        for round in 0..400_000u32 {
            // Fractions with leading and trailing zeros among them, and
            // characteristics that are near each other more often than
            // chance would have them.
            let mut number = |near: i32| -> (bool, i32, u64) {
                let bits = next();
                let fraction = match bits & 7 {
                    0 => 0,
                    1 => next() >> 8 >> (4 * (next() % 14)),
                    2 => (next() >> 8 >> (4 * (next() % 14))) << (4 * (next() % 14)),
                    3 => 0x00FF_FFFF_FFFF_FFFF << (4 * (next() % 14)),
                    4 => 1 << (next() % 56),
                    _ => next() >> 8,
                } & 0x00FF_FFFF_FFFF_FFFF;
                let characteristic = match bits >> 3 & 3 {
                    0 => (bits >> 8 & 0x7F) as i32,
                    _ => (near + (bits >> 8 & 0x1F) as i32 - 16).clamp(0, 127),
                };
                (bits >> 16 & 1 != 0, characteristic, fraction)
            };
            let second = number(64);
            let third = number(64);
            let first = number(second.1 + third.1 - 64);
            let pack = |n: (bool, i32, u64)| u64::from(n.0) << 63 | (n.1 as u64) << 56 | n.2;
            let (a, b, c) = (pack(first), pack(second), pack(third));
            if round % 2 == 0 {
                let expected = by_digits(first, second, third, 14).map_or(
                    (0, Exponent::InRange),
                    |(negative, characteristic, fraction)| {
                        (
                            u64::from(negative) << 63
                                | ((characteristic & 0x7F) as u64) << 56
                                | fraction,
                            range(characteristic),
                        )
                    },
                );
                assert_eq!(
                    multiply_add_long(a, b, c),
                    expected,
                    "{a:016X} {b:016X} {c:016X}"
                );
                // Subtracting is adding the first operand with its
                // sign inverted.
                let (minus, _) = multiply_subtract_long(a ^ 1 << 63, b, c);
                assert_eq!(minus, expected.0);
            } else {
                let short = |n: (bool, i32, u64)| (n.0, n.1, n.2 & 0x00FF_FFFF_0000_0000);
                let (first, second, third) = (short(first), short(second), short(third));
                let (a, b, c) = (
                    (pack(first) >> 32) as u32,
                    (pack(second) >> 32) as u32,
                    (pack(third) >> 32) as u32,
                );
                let expected = by_digits(first, second, third, 6).map_or(
                    (0, Exponent::InRange),
                    |(negative, characteristic, fraction)| {
                        (
                            u32::from(negative) << 31
                                | ((characteristic & 0x7F) as u32) << 24
                                | fraction as u32,
                            range(characteristic),
                        )
                    },
                );
                assert_eq!(
                    multiply_add_short(a, b, c),
                    expected,
                    "{a:08X} {b:08X} {c:08X}"
                );
                let (minus, _) = multiply_subtract_short(a ^ 1 << 31, b, c);
                assert_eq!(minus, expected.0);
            }
        }
    }

    /// MULTIPLY AND ADD UNNORMALIZED by another way, for the tests: the
    /// product and the first operand as rows of hexadecimal digits in
    /// one row long enough for both, the exact sum, and of it the 28
    /// digits under the product.
    fn window_by_digits(first: u64, second: u64, third: u64) -> (u64, u64) {
        let (addend, a, b) = (long_parts(first), long_parts(second), long_parts(third));
        let row = |value: u128, count: u32| -> Vec<u8> {
            (0..count)
                .map(|i| (value >> (4 * (count - 1 - i)) & 0xF) as u8)
                .collect()
        };
        let characteristic = a.1 + b.1 - 64;
        let product = (
            a.0 != b.0,
            characteristic,
            row(u128::from(a.2) * u128::from(b.2), 28),
        );
        let addend = (addend.0, addend.1, row(u128::from(addend.2), 14));
        // Place 0 of the row has the weight 16^(top - 1), with a place
        // to the left of both terms for a carry.
        let top = product.1.max(addend.1) + 1;
        let low = (product.1 - 28).min(addend.1 - 14);
        let length = (top - low) as usize;
        let place = |term: &(bool, i32, Vec<u8>)| -> Vec<u8> {
            let mut out = vec![0u8; length];
            for (m, &digit) in term.2.iter().enumerate() {
                out[(top - term.1) as usize + m] = digit;
            }
            out
        };
        let (p, q) = (place(&product), place(&addend));
        let (negative, sum) = if product.0 == addend.0 {
            let mut sum = vec![0u8; length];
            let mut carry = 0;
            for j in (0..length).rev() {
                let digit = p[j] + q[j] + carry;
                sum[j] = digit & 0xF;
                carry = digit >> 4;
            }
            (product.0, sum)
        } else {
            let (negative, greater, smaller) = if p >= q {
                (product.0, &p, &q)
            } else {
                (addend.0, &q, &p)
            };
            let mut difference = vec![0u8; length];
            let mut borrow = 0;
            for j in (0..length).rev() {
                let digit = 16 + greater[j] - smaller[j] - borrow;
                difference[j] = digit & 0xF;
                borrow = 1 - (digit >> 4);
            }
            (negative, difference)
        };
        let negative = negative && sum.iter().any(|&digit| digit != 0);
        let at = (top - characteristic) as usize;
        let digits = sum[at..at + 28]
            .iter()
            .fold(0u128, |digits, &digit| digits << 4 | u128::from(digit));
        unnormalized(negative, characteristic, digits)
    }

    #[test]
    fn a_product_that_is_not_normalized() {
        // 2 * 3: the fraction 06 and 26 zeros, the characteristics 42
        // and 34.
        let (two, three) = (0x4120_0000_0000_0000u64, 0x4130_0000_0000_0000u64);
        assert_eq!(
            multiply_unnormalized(two, three),
            (0x4206_0000_0000_0000, 0x3400_0000_0000_0000)
        );
        let most = 0x40FF_FFFF_FFFF_FFFFu64;
        assert_eq!(
            multiply_unnormalized(most, most),
            (0x40FF_FFFF_FFFF_FFFE, 0x3200_0000_0000_0001)
        );
        // The sign is the exclusive or, of a zero too, and both parts
        // have it; a zero keeps its characteristics.
        assert_eq!(
            multiply_unnormalized(two | 1 << 63, three),
            (0xC206_0000_0000_0000, 0xB400_0000_0000_0000)
        );
        assert_eq!(
            multiply_unnormalized(1 << 63, three),
            (0x8100_0000_0000_0000, 0xF300_0000_0000_0000)
        );
        assert_eq!(
            multiply_unnormalized(0, three),
            (0x0100_0000_0000_0000, 0x7300_0000_0000_0000)
        );
        // The characteristics wrap, each by itself: 190 is 62, and 48
        // below it; -64 is 64, and 50; -1 is 127, and 113; 10 is 10,
        // and 124.
        let (big, small) = (0x7F10_0000_0000_0000u64, 0x0010_0000_0000_0000u64);
        assert_eq!(
            multiply_unnormalized(big, big),
            (0x3E01_0000_0000_0000, 0x3000_0000_0000_0000)
        );
        assert_eq!(
            multiply_unnormalized(small, small),
            (0x4001_0000_0000_0000, 0x3200_0000_0000_0000)
        );
        assert_eq!(
            multiply_unnormalized(small, 0x3F10_0000_0000_0000),
            (0x7F01_0000_0000_0000, 0x7100_0000_0000_0000)
        );
        assert_eq!(
            multiply_unnormalized(0, 0x4A30_0000_0000_0000),
            (0x0A00_0000_0000_0000, 0x7C00_0000_0000_0000)
        );
        // Factors that are not normalized: nothing is shifted.
        assert_eq!(
            multiply_unnormalized(0x4000_0000_0000_0001, 0x4D10_0000_0000_0000),
            (0x4D00_0000_0000_0000, 0x3F10_0000_0000_0000)
        );
    }

    #[test]
    fn a_sum_in_the_window_of_the_product() {
        let (two, three) = (0x4120_0000_0000_0000u64, 0x4130_0000_0000_0000u64);
        let sum = |first: u64| multiply_add_unnormalized(first, two, three);
        // 2 * 3 + 1, - 7, and - 6, whose zero is positive and keeps the
        // characteristics.
        assert_eq!(
            sum(0x4110_0000_0000_0000),
            (0x4207_0000_0000_0000, 0x3400_0000_0000_0000)
        );
        assert_eq!(
            sum(0xC170_0000_0000_0000),
            (0xC201_0000_0000_0000, 0xB400_0000_0000_0000)
        );
        assert_eq!(
            sum(0xC160_0000_0000_0000),
            (0x4200_0000_0000_0000, 0x3400_0000_0000_0000)
        );
        // A first operand to the left of the window: added, it leaves
        // the product; subtracted, the window has what a borrow from
        // it leaves, and the sign is its own.
        assert_eq!(
            sum(0x4F10_0000_0000_0000),
            (0x4206_0000_0000_0000, 0x3400_0000_0000_0000)
        );
        assert_eq!(
            sum(0xCF10_0000_0000_0000),
            (0xC2FA_0000_0000_0000, 0xB400_0000_0000_0000)
        );
        assert_eq!(
            sum(0xC310_0000_0000_0000),
            (0xC2FA_0000_0000_0000, 0xB400_0000_0000_0000)
        );
        // Partly to the left.
        assert_eq!(
            sum(0x4612_3456_789A_BCDE),
            (0x425C_789A_BCDE_0000, 0x3400_0000_0000_0000)
        );
        assert_eq!(
            sum(0xC612_3456_789A_BCDE),
            (0xC250_789A_BCDE_0000, 0xB400_0000_0000_0000)
        );
        // To the right of the window: added, nothing; subtracted, a
        // borrow through all the digits.
        assert_eq!(
            sum(0x2010_0000_0000_0000),
            (0x4206_0000_0000_0000, 0x3400_0000_0000_0000)
        );
        assert_eq!(
            sum(0xA010_0000_0000_0000),
            (0x4205_FFFF_FFFF_FFFF, 0x34FF_FFFF_FFFF_FFFF)
        );
        // One digit beyond the window's end.
        assert_eq!(
            sum(0x33FF_FFFF_FFFF_FFFF),
            (0x4206_0000_0000_0000, 0x340F_FFFF_FFFF_FFFF)
        );
        assert_eq!(
            sum(0xB3FF_FFFF_FFFF_FFFF),
            (0x4205_FFFF_FFFF_FFFF, 0x34F0_0000_0000_0000)
        );
        // A carry out of the window is lost.
        let most = 0x40FF_FFFF_FFFF_FFFFu64;
        assert_eq!(
            multiply_add_unnormalized(most, most, most),
            (0x40FF_FFFF_FFFF_FFFD, 0x3200_0000_0000_0001)
        );
        assert_eq!(
            multiply_add_unnormalized(most | 1 << 63, most, most),
            (0xC000_0000_0000_0000, 0xB2FF_FFFF_FFFF_FFFF)
        );
    }

    #[test]
    fn the_sign_of_a_sum_whose_digits_are_outside_the_window() {
        // The product 1 in the window's last digit, and a first
        // operand of 1.5, 2.5, 1.0 and 0.5 of that digit, subtracted.
        let unit = 0x4000_0000_0000_0001u64;
        let sum = |first: u64| multiply_add_unnormalized(first, unit, unit);
        assert_eq!(
            sum(0xB100_0000_0000_0025),
            (0xC000_0000_0000_0000, 0xB200_0000_0000_0001)
        );
        // 1 - 1.5 is -0.5: no digit in the window, and the sign stays,
        // since not "the entire intermediate-sum fraction is zero".
        assert_eq!(
            sum(0xB100_0000_0000_0015),
            (0xC000_0000_0000_0000, 0xB200_0000_0000_0000)
        );
        assert_eq!(
            sum(0xB100_0000_0000_0010),
            (0x4000_0000_0000_0000, 0x3200_0000_0000_0000)
        );
        assert_eq!(
            sum(0xB100_0000_0000_0005),
            (0x4000_0000_0000_0000, 0x3200_0000_0000_0000)
        );
        assert_eq!(
            sum(0x3100_0000_0000_0015),
            (0x4000_0000_0000_0000, 0x3200_0000_0000_0002)
        );
        // A product of zero and a first operand wholly to the right.
        assert_eq!(
            multiply_add_unnormalized(0x9010_0000_0000_0000, 0x4100_0000_0000_0000, unit),
            (0xC100_0000_0000_0000, 0xB300_0000_0000_0000)
        );
        // Zeros of either sign are a positive zero.
        assert_eq!(
            multiply_add_unnormalized(1 << 63, 0x4100_0000_0000_0000, unit),
            (0x4100_0000_0000_0000, 0x3300_0000_0000_0000)
        );
        assert_eq!(
            multiply_add_unnormalized(0, 0xC100_0000_0000_0000, unit),
            (0x4100_0000_0000_0000, 0x3300_0000_0000_0000)
        );
        // The characteristic is compared before it wraps: 16^62 times
        // 16^3 has the characteristic 131, and 15 * 16^62 lies four
        // digits into its window.
        assert_eq!(
            multiply_add_unnormalized(
                0x7FF0_0000_0000_0000,
                0x7F10_0000_0000_0000,
                0x4410_0000_0000_0000
            ),
            (0x0301_00F0_0000_0000, 0x7500_0000_0000_0000)
        );
    }

    #[test]
    fn the_window_as_by_digits_for_many_operands() {
        let mut seed = 0x9E37_79B9_7F4A_7C15u64;
        let mut next = || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed
        };
        for _ in 0..300_000 {
            let mut number = |near: i32| -> u64 {
                let bits = next();
                let fraction = match bits & 7 {
                    0 => 0,
                    1 => next() >> 8 >> (4 * (next() % 14)),
                    2 => (next() >> 8 >> (4 * (next() % 14))) << (4 * (next() % 14)),
                    3 => 0x00FF_FFFF_FFFF_FFFF << (4 * (next() % 14)),
                    4 => 1 << (next() % 56),
                    _ => next() >> 8,
                } & 0x00FF_FFFF_FFFF_FFFF;
                let characteristic = match bits >> 3 & 3 {
                    0 => bits >> 8 & 0x7F,
                    _ => (near + (bits >> 8 & 0x3F) as i32 - 32).clamp(0, 127) as u64,
                };
                (bits >> 16 & 1) << 63 | characteristic << 56 | fraction
            };
            let (second, third) = (number(64), number(64));
            let near = (second >> 56 & 0x7F) as i32 + (third >> 56 & 0x7F) as i32 - 64;
            let first = number(near);
            assert_eq!(
                multiply_add_unnormalized(first, second, third),
                window_by_digits(first, second, third),
                "{first:016X} {second:016X} {third:016X}"
            );
            // With a first operand of zero it is the product, but
            // for the sign of a product of zero, which the sum makes
            // positive and the product alone does not.
            let product = multiply_unnormalized(second, third);
            let zero = (product.0 | product.1) & 0x00FF_FFFF_FFFF_FFFF == 0;
            let positive = (product.0 & !(1 << 63), product.1 & !(1 << 63));
            for sign in [0, 1 << 63] {
                assert_eq!(
                    multiply_add_unnormalized(sign, second, third),
                    if zero { positive } else { product }
                );
            }
        }
    }
}
