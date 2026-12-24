//! The binary floating point's instructions that round (SA22-7201-08,
//! chapter 19): the arithmetic, the square root, the conversions.
//!
//! Each computes its result as the manual defines it: "the result is
//! first computed exactly (to infinite precision), then rounded to the
//! precision of the target format" by Figure 19-17's action R(v). The
//! exact value is kept as an integer of 256 bits with an exponent of
//! two, and where that cannot hold it (a quotient, a root, a sum of
//! numbers far apart) with the knowledge that there is more below its
//! last bit, which is all that a rounding asks of what it drops.

use std::cmp::Ordering;

use super::wide::U256;
use super::{Class, Format, Outcome, classify, fpc, invalid};

/// How a value is rounded.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Rounding {
    /// To the nearest, a tie to the one with an even last bit.
    NearestEven,
    /// Toward zero.
    TowardZero,
    /// Toward +infinity.
    Up,
    /// Toward -infinity.
    Down,
    /// To the nearest, a tie away from zero: "biased round to nearest".
    NearestAway,
    /// To prepare for a shorter precision, the floating-point
    /// extension's: where the value is not exact, "the candidate
    /// selected is the one whose voting digit has an odd value"
    /// (SA22-7832-12, p. 9-15), the voting digit being the last bit
    /// that is kept. A second rounding of such a result to fewer bits
    /// gives what one rounding of the value would have given.
    Prepare,
}

impl Rounding {
    /// The current rounding mode, bits 30-31 of the
    /// floating-point-control register: "00 round to nearest, 01 round
    /// toward 0, 10 round toward +infinity, 11 round toward -infinity"
    /// (p. 19-3). With the floating-point extension the mode has bit 29
    /// too, and 111 is the rounding to prepare for a shorter precision;
    /// a register without the extension has a zero there, and 100 to
    /// 110 no register has.
    #[must_use]
    pub const fn of_control(control: u32) -> Self {
        match control & fpc::ROUNDING_EXTENDED {
            0 => Self::NearestEven,
            1 => Self::TowardZero,
            2 => Self::Up,
            3 => Self::Down,
            _ => Self::Prepare,
        }
    }

    /// A rounding modifier, the M3 field of LOAD FP INTEGER and CONVERT
    /// TO FIXED and the M4 field of DIVIDE TO INTEGER: "0 use the
    /// current rounding mode, 1 biased round to nearest, 4 round to
    /// nearest, 5 round toward 0, 6 round toward +infinity, 7 round
    /// toward -infinity"; another is no modifier (a specification
    /// exception; p. 19-36). With the floating-point extension
    /// (`extension`) "3 round to prepare for shorter precision" is one
    /// too.
    #[must_use]
    pub const fn of_modifier(modifier: u8, control: u32, extension: bool) -> Option<Self> {
        match modifier {
            0 => Some(Self::of_control(control)),
            1 => Some(Self::NearestAway),
            3 if extension => Some(Self::Prepare),
            4 => Some(Self::NearestEven),
            5 => Some(Self::TowardZero),
            6 => Some(Self::Up),
            7 => Some(Self::Down),
            _ => None,
        }
    }
}

/// How an instruction with a modifier field rounds, and what it makes
/// of a result that is not exact. The floating-point extension gives
/// such instructions the IEEE-inexact-exception control: "if XxC is
/// one, recognition of IEEE-inexact exception is suppressed", which is
/// no flag and no interruption for it, and nothing else: "the DXC for
/// IEEE-overflow or IEEE-underflow exceptions along with the detail for
/// exact, inexact and truncated, or inexact and incremented, is
/// reported according to the actual condition" (SA22-7832-12, p. 9-23).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Method {
    /// The rounding: the current mode's, or the modifier's.
    pub rounding: Rounding,
    /// The IEEE-inexact-exception control.
    pub inexact_suppressed: bool,
}

impl Method {
    /// A rounding with which an inexact result is recognized.
    #[must_use]
    pub const fn of(rounding: Rounding) -> Self {
        Self {
            rounding,
            inexact_suppressed: false,
        }
    }

    /// The current rounding mode.
    #[must_use]
    pub const fn current(control: u32) -> Self {
        Self::of(Rounding::of_control(control))
    }
}

impl Format {
    /// The precision: the fraction's bits and the unit bit.
    const fn precision(self) -> u32 {
        self.fraction_bits() + 1
    }

    /// The least exponent of a normalized number.
    const fn emin(self) -> i32 {
        1 - self.bias()
    }

    /// The exponent adjustment of a wrapped result: "192 for short,
    /// 1536 for long, and 24576 for extended" (Figure 19-17).
    const fn wrap(self) -> i32 {
        match self {
            Self::Short => 192,
            Self::Long => 1536,
            Self::Extended => 24576,
        }
    }
}

/// What a rounding dropped: nothing, or something, and then whether the
/// result is the lesser or the greater neighbour in magnitude. The
/// data-exception code of an inexact result has it in its last bits:
/// "08 inexact and truncated, 0C inexact and incremented".
#[derive(Clone, Copy, PartialEq, Eq)]
enum Lost {
    Nothing,
    Truncated,
    Incremented,
}

impl Lost {
    const fn code(self) -> u8 {
        match self {
            Self::Nothing => 0x00,
            Self::Truncated => 0x08,
            Self::Incremented => 0x0C,
        }
    }
}

/// A magnitude that is neither zero nor infinite, with its sign:
/// (mantissa + t) times two to the power `exponent`, where t is zero
/// unless `more`, and then more than zero and less than one. A value
/// with `more` has at least two bits more than the greatest precision.
#[derive(Clone, Copy)]
struct Value {
    negative: bool,
    mantissa: U256,
    exponent: i32,
    more: bool,
}

impl Value {
    /// The exponent of the leftmost bit.
    const fn lead(self) -> i32 {
        self.exponent + self.mantissa.bits() as i32 - 1
    }
}

/// The value of a number that is neither zero nor an infinity nor a
/// NaN: "the biased exponent of a denormalized number is treated as if
/// it had the value one", and it has no unit bit (p. 19-5).
fn value(bits: u128, format: Format) -> Value {
    let field = ((bits & format.infinity()) >> format.fraction_bits()) as i32;
    let fraction = bits & format.fraction();
    let (mantissa, exponent) = if field == 0 {
        (fraction, format.emin())
    } else {
        (
            fraction | 1 << format.fraction_bits(),
            field - format.bias(),
        )
    };
    Value {
        negative: bits & format.sign() != 0,
        mantissa: U256::from(mantissa),
        exponent: exponent - format.fraction_bits() as i32,
        more: false,
    }
}

/// A mantissa without its `drop` rightmost bits, rounded.
fn rounded(
    mantissa: U256,
    more: bool,
    drop: u32,
    rounding: Rounding,
    negative: bool,
) -> (U256, Lost) {
    if drop == 0 {
        debug_assert!(!more);
        return (mantissa, Lost::Nothing);
    }
    let kept = mantissa.shr(drop);
    let half = mantissa.bit(drop - 1);
    let rest = more || !mantissa.low_bits_zero(drop - 1);
    if !half && !rest {
        return (kept, Lost::Nothing);
    }
    let up = match rounding {
        Rounding::NearestEven => half && (rest || kept.bit(0)),
        Rounding::NearestAway => half,
        Rounding::TowardZero => false,
        Rounding::Up => !negative,
        Rounding::Down => negative,
        // The one of the two neighbours whose last bit is a one.
        Rounding::Prepare => !kept.bit(0),
    };
    if up {
        (kept.add(U256::from(1)), Lost::Incremented)
    } else {
        (kept, Lost::Truncated)
    }
}

/// A value rounded to `precision` bits, whatever its exponent: the
/// bits, the leftmost a one; the exponent of that bit; what was lost.
fn to_precision(v: Value, precision: u32, rounding: Rounding) -> (u128, i32, Lost) {
    let bits = v.mantissa.bits();
    if bits <= precision {
        debug_assert!(!v.more);
        return (
            v.mantissa.low() << (precision - bits),
            v.lead(),
            Lost::Nothing,
        );
    }
    let (kept, lost) = rounded(v.mantissa, v.more, bits - precision, rounding, v.negative);
    if kept.bits() > precision {
        // The carry went through all the bits.
        (kept.shr(1).low(), v.lead() + 1, lost)
    } else {
        (kept.low(), v.lead(), lost)
    }
}

/// A result that is not exact: the flags given and the IEEE-inexact
/// flag; or, with the IEEE-inexact mask, the flags given and the
/// interruption with the data-exception code 08 or 0C, the result
/// placed (p. 19-12). With the IEEE-inexact-exception control
/// (`suppressed`) the flags given alone.
const fn inexact<T: Copy>(
    result: T,
    flags: u32,
    lost: Lost,
    suppressed: bool,
    control: u32,
    cc: Option<u8>,
) -> Outcome<T> {
    if suppressed {
        Outcome {
            result: Some(result),
            flags,
            dxc: None,
            cc,
        }
    } else if control & fpc::MASK_INEXACT != 0 {
        Outcome {
            result: Some(result),
            flags,
            dxc: Some(lost.code()),
            cc,
        }
    } else {
        Outcome {
            result: Some(result),
            flags: flags | fpc::FLAG_INEXACT,
            dxc: None,
            cc,
        }
    }
}

/// Figure 19-17's action R(v) for a value that is not zero, with the
/// result in `format` and a wrapped result in the same format.
fn round(v: Value, format: Format, control: u32, sets_cc: bool) -> Outcome<u128> {
    let method = Method::current(control);
    round_in(v, format, (format, format.wrap()), method, control, sets_cc)
}

/// Figure 19-17's action R(v): "the value v is rounded to the precision
/// of the target and to the exponent range". A result beyond the range
/// is an IEEE overflow: an infinity or the greatest number by the
/// rounding mode, with the flag; or with the mask the rounded value
/// with its exponent less by `wrapped.1`, in the format `wrapped.0`,
/// and the interruption (codes 20, 28, 2C). A value below the least
/// normalized number, before it is rounded, is tiny: it is denormalized
/// and rounded, and an IEEE underflow if that is not exact; or with the
/// mask the value rounded to the precision with its exponent greater by
/// `wrapped.1`, and the interruption (codes 10, 18, 1C). With `sets_cc`
/// the condition code is 1 for a value less than zero and 2 for one
/// greater: the instructions that set it are the sums, and a sum that
/// is tiny is exact, so that none of them is rounded to a zero. The
/// rounding to prepare for a shorter precision never gives an infinity
/// (z/Architecture's Figure 19-8).
fn round_in(
    v: Value,
    format: Format,
    wrapped: (Format, i32),
    method: Method,
    control: u32,
    sets_cc: bool,
) -> Outcome<u128> {
    let Method {
        rounding,
        inexact_suppressed: suppressed,
    } = method;
    let sign = if v.negative { format.sign() } else { 0 };
    let cc = match (sets_cc, v.negative) {
        (false, _) => None,
        (true, true) => Some(1),
        (true, false) => Some(2),
    };
    let (g, lead, lost) = to_precision(v, format.precision(), rounding);
    // The value rounded to the precision, with another exponent, in
    // the format of a wrapped result.
    let wrap = |lead: i32, code: u8| {
        let (to, _) = wrapped;
        let sign = if v.negative { to.sign() } else { 0 };
        let exponent = ((lead + to.bias()) as u128) << to.fraction_bits();
        let fraction = (g << (to.fraction_bits() - format.fraction_bits())) & to.fraction();
        Outcome {
            result: Some(sign | exponent | fraction),
            flags: 0,
            dxc: Some(code | lost.code()),
            cc,
        }
    };
    if lead > format.bias() {
        if control & fpc::MASK_OVERFLOW != 0 {
            return wrap(lead - wrapped.1, 0x20);
        }
        let infinity = match rounding {
            Rounding::NearestEven | Rounding::NearestAway => true,
            Rounding::TowardZero | Rounding::Prepare => false,
            Rounding::Up => !v.negative,
            Rounding::Down => v.negative,
        };
        // The greatest number is one less than an infinity's bits.
        let (bits, lost) = if infinity {
            (format.infinity(), Lost::Incremented)
        } else {
            (format.infinity() - 1, Lost::Truncated)
        };
        return inexact(
            sign | bits,
            fpc::FLAG_OVERFLOW,
            lost,
            suppressed,
            control,
            cc,
        );
    }
    if v.lead() < format.emin() {
        if control & fpc::MASK_UNDERFLOW != 0 {
            return wrap(lead + wrapped.1, 0x10);
        }
        // In units of the least denormalized number.
        let unit = format.emin() - format.fraction_bits() as i32;
        let (number, lost) = if v.exponent >= unit {
            (v.mantissa.shl((v.exponent - unit) as u32), Lost::Nothing)
        } else {
            let drop = (unit - v.exponent).min(1 << 16) as u32;
            rounded(v.mantissa, v.more, drop, rounding, v.negative)
        };
        let bits = sign | number.low();
        return match lost {
            Lost::Nothing => Outcome::of(bits, cc),
            _ => inexact(bits, fpc::FLAG_UNDERFLOW, lost, suppressed, control, cc),
        };
    }
    let exponent = ((lead + format.bias()) as u128) << format.fraction_bits();
    let bits = sign | exponent | g & format.fraction();
    match lost {
        Lost::Nothing => Outcome::of(bits, cc),
        _ => inexact(bits, 0, lost, suppressed, control, cc),
    }
}

/// The sum of two exact values; `None` for zero.
fn sum(x: Value, y: Value) -> Option<Value> {
    debug_assert!(!x.more && !y.more);
    // `x` has the greater unit: it is shifted left as far as there is
    // room, and `y` right by the rest, which leaves what is below.
    let (x, y) = if x.exponent >= y.exponent {
        (x, y)
    } else {
        (y, x)
    };
    let apart = (i64::from(x.exponent) - i64::from(y.exponent)) as u32;
    let shift = apart.min(254 - x.mantissa.bits());
    let high = x.mantissa.shl(shift);
    let low = y.mantissa.shr(apart - shift);
    let more = !y.mantissa.low_bits_zero(apart - shift);
    let exponent = x.exponent - shift as i32;
    if x.negative == y.negative {
        return Some(Value {
            negative: x.negative,
            mantissa: high.add(low),
            exponent,
            more,
        });
    }
    match high.cmp(&low) {
        Ordering::Equal => None,
        Ordering::Greater => Some(Value {
            negative: x.negative,
            // With more below, one less and the rest of that one.
            mantissa: high.sub(low).sub(U256::from(u128::from(more))),
            exponent,
            more,
        }),
        Ordering::Less => Some(Value {
            negative: y.negative,
            mantissa: low.sub(high),
            exponent,
            more: false,
        }),
    }
}

/// The quotient of two exact values, to three bits more than the
/// precision at the least.
fn quotient(x: Value, y: Value, precision: u32) -> Value {
    let shift = (precision + 3 + y.mantissa.bits()).saturating_sub(x.mantissa.bits());
    let (mantissa, rest) = x.mantissa.shl(shift).div_rem(y.mantissa.low());
    Value {
        negative: x.negative != y.negative,
        mantissa,
        exponent: x.exponent - y.exponent - shift as i32,
        more: rest != 0,
    }
}

/// The NaN that is the result when one of two operands is one: "if
/// either or both operands are SNaNs, an IEEE-invalid-operation
/// condition is recognized", and the result is the first's quiet form
/// before the second's; else a quiet NaN is the result, the first
/// operand's before the second's (Figure 19-18 and its like).
fn nan_of_two(
    first: u128,
    second: u128,
    format: Format,
    control: u32,
    cc: Option<u8>,
) -> Option<Outcome<u128>> {
    let quiet = format.quiet_bit();
    match (classify(first, format).1, classify(second, format).1) {
        (Class::SignalingNan, _) => Some(invalid(control, first | quiet, cc)),
        (_, Class::SignalingNan) => Some(invalid(control, second | quiet, cc)),
        (Class::QuietNan, _) => Some(Outcome::of(first, cc)),
        (_, Class::QuietNan) => Some(Outcome::of(second, cc)),
        _ => None,
    }
}

/// "The sign of a difference of zero" of two numbers that are not both
/// zeros of one sign: "plus zero, except when the rounding mode is
/// round toward -infinity, when it is minus zero" (Rezd).
const fn zero_difference(format: Format, control: u32) -> u128 {
    match Rounding::of_control(control) {
        Rounding::Down => format.sign(),
        _ => 0,
    }
}

/// ADD (AEBR, ADBR, AXBR, AEB, ADB) and with `subtract` SUBTRACT (SEBR,
/// SDBR, SXBR, SEB, SDB): "the second operand is added to the first
/// operand", for SUBTRACT "with the second operand participating in
/// the operation with its sign bit inverted" (pp. 19-18, 19-45). The
/// condition code is 0 for a result of zero, 1 for one less than zero,
/// 2 for one greater, 3 for a NaN. Infinities of opposite signs are an
/// IEEE-invalid-operation condition.
#[must_use]
pub fn add(
    first: u128,
    second: u128,
    format: Format,
    control: u32,
    subtract: bool,
) -> Outcome<u128> {
    if let Some(nan) = nan_of_two(first, second, format, control, Some(3)) {
        return nan;
    }
    let second = if subtract {
        second ^ format.sign()
    } else {
        second
    };
    let ((negative_a, a), (negative_b, b)) = (classify(first, format), classify(second, format));
    let code = |negative: bool| Some(if negative { 1 } else { 2 });
    match (a, b) {
        (Class::Infinity, Class::Infinity) if negative_a != negative_b => {
            invalid(control, format.default_nan(), Some(3))
        }
        (Class::Infinity, _) => Outcome::of(first, code(negative_a)),
        (_, Class::Infinity) => Outcome::of(second, code(negative_b)),
        (Class::Zero, Class::Zero) if negative_a == negative_b => Outcome::of(first, Some(0)),
        (Class::Zero, Class::Zero) => Outcome::of(zero_difference(format, control), Some(0)),
        (Class::Zero, _) => round(value(second, format), format, control, true),
        (_, Class::Zero) => round(value(first, format), format, control, true),
        _ => match sum(value(first, format), value(second, format)) {
            None => Outcome::of(zero_difference(format, control), Some(0)),
            Some(v) => round(v, format, control, true),
        },
    }
}

/// A NaN or an infinity of `from` in the wider format `to`, "extended
/// to the longer format by appending zeros on the right".
const fn widened(bits: u128, from: Format, to: Format) -> u128 {
    let sign = if bits & from.sign() != 0 {
        to.sign()
    } else {
        0
    };
    sign | to.infinity() | (bits & from.fraction()) << (to.fraction_bits() - from.fraction_bits())
}

/// MULTIPLY: the product of two numbers of the format `from` in the
/// format `to`, which is the same (MEEBR, MDBR, MXBR, MEEB, MDB) or the
/// next wider one (MDEBR, MXDBR, MDEB, MXDB), for which the product is
/// exact (p. 19-40). "The sign of the product is the exclusive or of
/// the operand signs"; a zero times an infinity is an
/// IEEE-invalid-operation condition. The condition code stays.
#[must_use]
pub fn multiply(
    first: u128,
    second: u128,
    from: Format,
    to: Format,
    control: u32,
) -> Outcome<u128> {
    if let Some(nan) = nan_of_two(first, second, from, control, None) {
        return Outcome {
            result: nan.result.map(|bits| widened(bits, from, to)),
            ..nan
        };
    }
    let ((negative_a, a), (negative_b, b)) = (classify(first, from), classify(second, from));
    let negative = negative_a != negative_b;
    let sign = if negative { to.sign() } else { 0 };
    match (a, b) {
        (Class::Infinity, Class::Zero) | (Class::Zero, Class::Infinity) => {
            invalid(control, to.default_nan(), None)
        }
        (Class::Infinity, _) | (_, Class::Infinity) => Outcome::of(sign | to.infinity(), None),
        (Class::Zero, _) | (_, Class::Zero) => Outcome::of(sign, None),
        _ => {
            let (x, y) = (value(first, from), value(second, from));
            let product = Value {
                negative,
                mantissa: U256::product(x.mantissa.low(), y.mantissa.low()),
                exponent: x.exponent + y.exponent,
                more: false,
            };
            round(product, to, control, false)
        }
    }
}

/// DIVIDE (DEBR, DDBR, DXBR, DEB, DDB): "the first operand (the
/// dividend) is divided by the second operand (the divisor)" (p.
/// 19-29). A zero by a zero and an infinity by an infinity are
/// IEEE-invalid-operation conditions; a number by a zero is an IEEE
/// division by zero: an infinity with the flag, or with the mask the
/// interruption with the code 40 and nothing placed. The condition code
/// stays.
#[must_use]
pub fn divide(first: u128, second: u128, format: Format, control: u32) -> Outcome<u128> {
    if let Some(nan) = nan_of_two(first, second, format, control, None) {
        return nan;
    }
    let ((negative_a, a), (negative_b, b)) = (classify(first, format), classify(second, format));
    let sign = if negative_a != negative_b {
        format.sign()
    } else {
        0
    };
    match (a, b) {
        (Class::Infinity, Class::Infinity) | (Class::Zero, Class::Zero) => {
            invalid(control, format.default_nan(), None)
        }
        (Class::Infinity, _) => Outcome::of(sign | format.infinity(), None),
        (_, Class::Infinity) | (Class::Zero, _) => Outcome::of(sign, None),
        (_, Class::Zero) if control & fpc::MASK_DIVISION != 0 => Outcome {
            result: None,
            flags: 0,
            dxc: Some(0x40),
            cc: None,
        },
        (_, Class::Zero) => Outcome {
            result: Some(sign | format.infinity()),
            flags: fpc::FLAG_DIVISION,
            dxc: None,
            cc: None,
        },
        _ => {
            let q = quotient(
                value(first, format),
                value(second, format),
                format.precision(),
            );
            round(q, format, control, false)
        }
    }
}

/// SQUARE ROOT (SQEBR, SQDBR, SQXBR, SQEB, SQDB): the root of a zero is
/// that zero, of +infinity +infinity; of a number less than zero or of
/// -infinity it is an IEEE-invalid-operation condition (p. 19-45). The
/// condition code stays.
#[must_use]
pub fn square_root(bits: u128, format: Format, control: u32) -> Outcome<u128> {
    let (negative, class) = classify(bits, format);
    match class {
        Class::SignalingNan => invalid(control, bits | format.quiet_bit(), None),
        Class::QuietNan | Class::Zero => Outcome::of(bits, None),
        _ if negative => invalid(control, format.default_nan(), None),
        Class::Infinity => Outcome::of(bits, None),
        _ => {
            // The number as twice the precision's bits and four or five
            // more, with an even exponent: its root has two or three
            // bits more than the precision.
            let v = value(bits, format);
            let mut shift = 2 * (format.precision() + 2) - v.mantissa.bits();
            if (v.exponent - shift as i32) & 1 != 0 {
                shift += 1;
            }
            let (root, exact) = v.mantissa.shl(shift).sqrt();
            let root = Value {
                negative: false,
                mantissa: U256::from(root),
                exponent: (v.exponent - shift as i32) / 2,
                more: !exact,
            };
            round(root, format, control, false)
        }
    }
}

/// MULTIPLY AND ADD (MAEBR, MADBR, MAEB, MADB) and with `subtract`
/// MULTIPLY AND SUBTRACT (MSEBR, MSDBR, MSEB, MSDB): "the third operand
/// is multiplied by the second operand, and then the first operand is
/// added to or subtracted from the product ... The exact product is
/// used in the addition or subtraction: there is no rounding, and no
/// IEEE exception, of the product alone" (p. 19-42). The NaNs in the
/// order of Figure 19-26: a signaling third or second operand; a
/// product of a zero and an infinity; a signaling first operand; a
/// quiet third, second, first operand. The condition code stays.
#[must_use]
pub fn multiply_add(
    first: u128,
    second: u128,
    third: u128,
    format: Format,
    control: u32,
    subtract: bool,
) -> Outcome<u128> {
    let quiet = format.quiet_bit();
    let ((negative_3, c3), (negative_2, c2)) = (classify(third, format), classify(second, format));
    let c1 = classify(first, format).1;
    if c3 == Class::SignalingNan {
        return invalid(control, third | quiet, None);
    }
    if c2 == Class::SignalingNan {
        return invalid(control, second | quiet, None);
    }
    let product_nan = match (c3, c2) {
        (Class::QuietNan, _) => Some(third),
        (_, Class::QuietNan) => Some(second),
        (Class::Infinity, Class::Zero) | (Class::Zero, Class::Infinity) => {
            return invalid(control, format.default_nan(), None);
        }
        _ => None,
    };
    if c1 == Class::SignalingNan {
        return invalid(control, first | quiet, None);
    }
    if let Some(nan) = product_nan {
        return Outcome::of(nan, None);
    }
    if c1 == Class::QuietNan {
        return Outcome::of(first, None);
    }
    let first = if subtract {
        first ^ format.sign()
    } else {
        first
    };
    let (negative_1, c1) = classify(first, format);
    let negative = negative_3 != negative_2;
    let sign = if negative { format.sign() } else { 0 };
    let product_infinite = c3 == Class::Infinity || c2 == Class::Infinity;
    let product_zero = c3 == Class::Zero || c2 == Class::Zero;
    match c1 {
        Class::Infinity if product_infinite && negative != negative_1 => {
            invalid(control, format.default_nan(), None)
        }
        _ if product_infinite => Outcome::of(sign | format.infinity(), None),
        Class::Infinity => Outcome::of(first, None),
        Class::Zero if product_zero && negative == negative_1 => Outcome::of(first, None),
        Class::Zero if product_zero => Outcome::of(zero_difference(format, control), None),
        _ if product_zero => round(value(first, format), format, control, false),
        _ => {
            let (x, y) = (value(third, format), value(second, format));
            let product = Value {
                negative,
                mantissa: U256::product(x.mantissa.low(), y.mantissa.low()),
                exponent: x.exponent + y.exponent,
                more: false,
            };
            let v = match c1 {
                Class::Zero => Some(product),
                _ => sum(product, value(first, format)),
            };
            match v {
                None => Outcome::of(zero_difference(format, control), None),
                Some(v) => round(v, format, control, false),
            }
        }
    }
}

/// LOAD ROUNDED (LEDBR, LDXBR, LEXBR): "the second operand, in the
/// format of the source, is rounded to the precision of the target ...
/// Normally, the result is in the format and length of the target.
/// However, when an IEEE overflow or an IEEE underflow occurs and the
/// corresponding mask bit is one, the operation is completed by
/// producing a wrapped result in the same format and length as the
/// source but rounded to the precision of the target" (p. 19-39), with
/// the exponent adjusted by 512 for a long source and 8192 for an
/// extended one ([`Outcome::wrapped`] tells which it is). A NaN "is
/// shortened to the target format by truncating the rightmost bits".
/// The condition code stays. The rounding is the current mode's; with
/// the floating-point extension it is the modifier's, and the
/// instruction has the IEEE-inexact-exception control.
#[must_use]
pub fn load_rounded(
    bits: u128,
    from: Format,
    to: Format,
    method: Method,
    control: u32,
) -> Outcome<u128> {
    let (negative, class) = classify(bits, from);
    let sign = if negative { to.sign() } else { 0 };
    let nan = sign
        | to.infinity()
        | (bits & from.fraction()) >> (from.fraction_bits() - to.fraction_bits());
    match class {
        Class::Zero => Outcome::of(sign, None),
        Class::Infinity => Outcome::of(sign | to.infinity(), None),
        Class::QuietNan => Outcome::of(nan, None),
        Class::SignalingNan => invalid(control, nan | to.quiet_bit(), None),
        _ => {
            let scale = match from {
                Format::Extended => 8192,
                _ => 512,
            };
            round_in(value(bits, from), to, (from, scale), method, control, false)
        }
    }
}

/// A nonnegative integer of no more bits than the precision, or the
/// power of two beyond them, as a number of the format without a sign.
fn integer_bits(n: U256, format: Format) -> u128 {
    if n.is_zero() {
        return 0;
    }
    let (bits, precision) = (n.bits(), format.precision());
    debug_assert!(bits <= precision || n == U256::from(1).shl(precision));
    // The power of two beyond the precision has a fraction of zeros.
    let g = if bits > precision {
        0
    } else {
        n.low() << (precision - bits)
    };
    let exponent = (bits as i32 - 1 + format.bias()) as u128;
    exponent << format.fraction_bits() | g & format.fraction()
}

/// LOAD FP INTEGER (FIEBR, FIDBR, FIXBR): "the second operand is
/// rounded to an integer value in the same floating-point format"
/// by the rounding of the modifier, with the operand's sign, of a zero
/// too. An infinity, a zero and a quiet NaN stay as they are. A result
/// that differs from the operand is inexact (p. 19-36). The condition
/// code stays.
#[must_use]
pub fn load_fp_integer(bits: u128, format: Format, method: Method, control: u32) -> Outcome<u128> {
    let (negative, class) = classify(bits, format);
    match class {
        Class::SignalingNan => invalid(control, bits | format.quiet_bit(), None),
        Class::QuietNan | Class::Infinity | Class::Zero => Outcome::of(bits, None),
        _ => {
            let v = value(bits, format);
            if v.exponent >= 0 {
                return Outcome::of(bits, None);
            }
            let drop = v.exponent.unsigned_abs();
            let (n, lost) = rounded(v.mantissa, false, drop, method.rounding, negative);
            let result = bits & format.sign() | integer_bits(n, format);
            match lost {
                Lost::Nothing => Outcome::of(result, None),
                _ => inexact(result, 0, lost, method.inexact_suppressed, control, None),
            }
        }
    }
}

/// CONVERT FROM FIXED (CEFBR, CDFBR, CXFBR): "the fixed-point second
/// operand is converted to the BFP format" and rounded by the current
/// rounding mode where the format has too few bits, the short one (p.
/// 19-26). A zero is +0. The condition code stays. With the
/// floating-point extension the rounding is the modifier's, and the
/// instruction has the IEEE-inexact-exception control.
#[must_use]
pub fn convert_from_fixed(n: i32, format: Format, method: Method, control: u32) -> Outcome<u128> {
    from_integer(n < 0, n.unsigned_abs(), format, method, control)
}

/// CONVERT FROM LOGICAL (CELFBR, CDLFBR, CXLFBR), the floating-point
/// extension's: "the second operand is an unsigned binary integer ...
/// The result always has a plus sign" (SA22-7832-12, p. 19-21).
#[must_use]
pub fn convert_from_logical(n: u32, format: Format, method: Method, control: u32) -> Outcome<u128> {
    from_integer(false, n, format, method, control)
}

/// An integer's magnitude with a sign as a number of the format.
fn from_integer(
    negative: bool,
    magnitude: u32,
    format: Format,
    method: Method,
    control: u32,
) -> Outcome<u128> {
    if magnitude == 0 {
        return Outcome::of(0, None);
    }
    let v = Value {
        negative,
        mantissa: U256::from(u128::from(magnitude)),
        exponent: 0,
        more: false,
    };
    round_in(v, format, (format, format.wrap()), method, control, false)
}

/// What CONVERT TO FIXED does for a NaN, an infinity or a rounded value
/// beyond the 32 bits: an IEEE-invalid-operation condition, and without
/// its mask the greatest or the least integer with the condition code
/// 3, which is inexact (Figure 19-23). CONVERT TO LOGICAL has the same
/// for a value that is no unsigned integer of 32 bits.
const fn beyond_fixed<T: Copy>(result: T, suppressed: bool, control: u32) -> Outcome<T> {
    if control & fpc::MASK_INVALID != 0 {
        return invalid(control, result, None);
    }
    let lost = Lost::Truncated;
    inexact(
        result,
        fpc::FLAG_INVALID,
        lost,
        suppressed,
        control,
        Some(3),
    )
}

/// CONVERT TO FIXED (CFEBR, CFDBR, CFXBR): "the BFP second operand is
/// rounded to an integer value and then converted to the fixed-point
/// format" by the rounding of the modifier (p. 19-27). The condition
/// code is 0 for a zero, 1 for a number less than zero, 2 for one
/// greater, and 3 for the special case: a NaN gives the least integer,
/// an infinity or a number whose rounded value does not fit the
/// greatest or the least by its sign.
#[must_use]
pub fn convert_to_fixed(bits: u128, format: Format, method: Method, control: u32) -> Outcome<i32> {
    let suppressed = method.inexact_suppressed;
    let (negative, class) = classify(bits, format);
    let limit = if negative { i32::MIN } else { i32::MAX };
    match class {
        Class::QuietNan | Class::SignalingNan => beyond_fixed(i32::MIN, suppressed, control),
        Class::Infinity => beyond_fixed(limit, suppressed, control),
        Class::Zero => Outcome::of(0, Some(0)),
        _ => {
            let v = value(bits, format);
            if v.lead() >= 32 {
                return beyond_fixed(limit, suppressed, control);
            }
            let (n, lost) = integer(v, method.rounding);
            let n = n.low() as i64;
            let result = if negative { -n } else { n };
            let Ok(result) = i32::try_from(result) else {
                return beyond_fixed(limit, suppressed, control);
            };
            let cc = Some(if negative { 1 } else { 2 });
            match lost {
                Lost::Nothing => Outcome::of(result, cc),
                _ => inexact(result, 0, lost, suppressed, control, cc),
            }
        }
    }
}

/// The magnitude of a value below two to the power 33 as an integer, by
/// the rounding, and what was lost.
fn integer(v: Value, rounding: Rounding) -> (U256, Lost) {
    if v.exponent >= 0 {
        (v.mantissa.shl(v.exponent as u32), Lost::Nothing)
    } else {
        let drop = v.exponent.unsigned_abs();
        rounded(v.mantissa, false, drop, rounding, v.negative)
    }
}

/// CONVERT TO LOGICAL (CLFEBR, CLFDBR, CLFXBR), the floating-point
/// extension's: "the BFP second operand is rounded to an integer value
/// and then converted to the fixed-point format ... The result is an
/// unsigned binary integer" (SA22-7832-12, p. 19-25, Figure 19-19). The
/// condition code is 0 for a zero, 1 for a number less than zero, 2 for
/// one greater, and 3 for the special case. A number below zero whose
/// integer is zero gives zero, which is inexact; one whose integer is
/// below zero, a NaN and minus infinity give zero as the special case,
/// an IEEE-invalid-operation condition; a number whose integer is
/// beyond the 32 bits and plus infinity give the greatest integer so.
#[must_use]
pub fn convert_to_logical(
    bits: u128,
    format: Format,
    method: Method,
    control: u32,
) -> Outcome<u32> {
    let suppressed = method.inexact_suppressed;
    let (negative, class) = classify(bits, format);
    let limit = if negative { 0 } else { u32::MAX };
    match class {
        Class::QuietNan | Class::SignalingNan => beyond_fixed(0, suppressed, control),
        Class::Infinity => beyond_fixed(limit, suppressed, control),
        Class::Zero => Outcome::of(0, Some(0)),
        _ => {
            let v = value(bits, format);
            if v.lead() >= 32 {
                return beyond_fixed(limit, suppressed, control);
            }
            let (n, lost) = integer(v, method.rounding);
            let cc = Some(if negative { 1 } else { 2 });
            let result = match u32::try_from(n.low()) {
                // Below zero, only the integer zero is an unsigned one.
                Ok(n) if !negative || n == 0 => n,
                _ => return beyond_fixed(limit, suppressed, control),
            };
            match lost {
                Lost::Nothing => Outcome::of(result, cc),
                _ => inexact(result, 0, lost, suppressed, control, cc),
            }
        }
    }
}

/// DIVIDE TO INTEGER (DIEBR, DIDBR): the remainder and the quotient, in
/// this order. "The remainder result is r = a-bn where a is the
/// dividend, b the divisor, and n an integer obtained by rounding the
/// precise quotient q = a/b" by `rounding`, the modifier's (p. 19-30).
/// Where the precise quotient is no integer and has more bits than the
/// precision, n is "a partial quotient", rounded toward zero, and the
/// remainder a partial one, which is exact. A quotient whose exponent
/// is beyond the format's has "the exponent reduced by 192 or 1536".
/// The condition code: 0 remainder complete, 1 remainder complete with
/// the quotient's exponent reduced, or a NaN; 2 remainder incomplete; 3
/// remainder incomplete with the exponent reduced. A final remainder
/// that is not zero is rounded by the current rounding mode, and has
/// the IEEE underflow and inexact of Figure 19-17.
#[must_use]
pub fn divide_to_integer(
    first: u128,
    second: u128,
    format: Format,
    rounding: Rounding,
    control: u32,
) -> Outcome<(u128, u128)> {
    let both = |o: Outcome<u128>| Outcome {
        result: o.result.map(|bits| (bits, bits)),
        flags: o.flags,
        dxc: o.dxc,
        cc: o.cc,
    };
    if let Some(nan) = nan_of_two(first, second, format, control, Some(1)) {
        return both(nan);
    }
    let ((negative_a, a), (negative_b, b)) = (classify(first, format), classify(second, format));
    if a == Class::Infinity || b == Class::Zero {
        return both(invalid(control, format.default_nan(), Some(1)));
    }
    let negative = negative_a != negative_b;
    let quotient_sign = if negative { format.sign() } else { 0 };
    let dividend_sign = first & format.sign();
    if b == Class::Infinity || a == Class::Zero {
        return Outcome::of((first, quotient_sign), Some(0));
    }
    let (x, y) = (value(first, format), value(second, format));
    let precision = format.precision();
    let q = quotient(x, y, precision);
    if q.lead() < precision as i32 {
        // The final quotient, and the remainder a - bn.
        let drop = q.exponent.unsigned_abs();
        let (n, _) = rounded(q.mantissa, q.more, drop, rounding, negative);
        let quotient = quotient_sign | integer_bits(n, format);
        let remainder = if n.is_zero() {
            Some(x)
        } else {
            let product = Value {
                negative: !negative_a,
                mantissa: U256::product(y.mantissa.low(), n.low()),
                exponent: y.exponent,
                more: false,
            };
            sum(x, product)
        };
        return match remainder {
            None => Outcome::of((dividend_sign, quotient), Some(0)),
            Some(r) => {
                let o = round(r, format, control, false);
                Outcome {
                    result: o.result.map(|r| (r, quotient)),
                    flags: o.flags,
                    dxc: o.dxc,
                    cc: Some(0),
                }
            }
        };
    }
    // The quotient's leftmost bits, as many as the precision, and its
    // number with the exponent reduced where it is beyond the format's.
    let g = q.mantissa.shr(q.mantissa.bits() - precision).low();
    let over = q.lead() > format.bias();
    let lead = q.lead() - if over { format.wrap() } else { 0 };
    let exponent = ((lead + format.bias()) as u128) << format.fraction_bits();
    let quotient = quotient_sign | exponent | g & format.fraction();
    let integer =
        !q.more && (q.exponent >= 0 || q.mantissa.low_bits_zero(q.exponent.unsigned_abs()));
    if integer {
        return Outcome::of((dividend_sign, quotient), Some(u8::from(over)));
    }
    let product = Value {
        negative: !negative_a,
        mantissa: U256::product(y.mantissa.low(), g),
        exponent: y.exponent + q.lead() - precision as i32 + 1,
        more: false,
    };
    // "A partial remainder is always exact; no rounding is necessary",
    // and "underflow is not recognized for a partial remainder".
    let remainder = match sum(x, product) {
        Some(r) => round(r, format, 0, false).result.unwrap_or(dividend_sign),
        None => dividend_sign,
    };
    Outcome::of((remainder, quotient), Some(if over { 3 } else { 2 }))
}

#[cfg(test)]
mod tests {
    use super::super::Format::{Extended as X, Long as D, Short as E};
    use super::*;

    type Parts<T> = (Option<T>, u32, Option<u8>, Option<u8>);

    fn parts<T>(o: Outcome<T>) -> Parts<T> {
        (o.result, o.flags, o.dxc, o.cc)
    }

    const ONE: u128 = 0x3F80_0000;
    const TWO: u128 = 0x4000_0000;
    const THREE: u128 = 0x4040_0000;
    const NMAX: u128 = 0x7F7F_FFFF;
    const NMIN: u128 = 0x0080_0000;
    const DMIN: u128 = 1;
    const INF: u128 = 0x7F80_0000;
    const QNAN: u128 = 0xFFC1_2345;
    const SNAN: u128 = 0x7F81_2345;
    const MINUS: u128 = 0x8000_0000;
    const ONE_D: u128 = 0x3FF0_0000_0000_0000;
    const ONE_X: u128 = 0x3FFF << 112;
    /// The masks.
    const IM: u32 = fpc::MASK_INVALID;
    const ZM: u32 = fpc::MASK_DIVISION;
    const OM: u32 = fpc::MASK_OVERFLOW;
    const UM: u32 = fpc::MASK_UNDERFLOW;
    const XM: u32 = fpc::MASK_INEXACT;
    /// The flags.
    const SI: u32 = fpc::FLAG_INVALID;
    const SO: u32 = fpc::FLAG_OVERFLOW;
    const SU: u32 = fpc::FLAG_UNDERFLOW;
    const SX: u32 = fpc::FLAG_INEXACT;

    // The instructions with a modifier field as they are without the
    // floating-point extension, for the tests of ESA/390's rules: an
    // inexact result is recognized, and CONVERT FROM FIXED and LOAD
    // ROUNDED round by the current mode.
    fn load_rounded(bits: u128, from: Format, to: Format, control: u32) -> Outcome<u128> {
        super::load_rounded(bits, from, to, Method::current(control), control)
    }

    fn load_fp_integer(bits: u128, f: Format, rounding: Rounding, control: u32) -> Outcome<u128> {
        super::load_fp_integer(bits, f, Method::of(rounding), control)
    }

    fn convert_from_fixed(n: i32, f: Format, control: u32) -> Outcome<u128> {
        super::convert_from_fixed(n, f, Method::current(control), control)
    }

    fn convert_to_fixed(bits: u128, f: Format, rounding: Rounding, control: u32) -> Outcome<i32> {
        super::convert_to_fixed(bits, f, Method::of(rounding), control)
    }

    /// Runs the vectors of a model of the manual's rules in exact
    /// rational arithmetic, which was compared with the oracle, and
    /// counts them: an operation, the format, the
    /// floating-point-control register, three operands and a modifier;
    /// then the result, the flags, the data-exception code and the
    /// condition code, `-` for none. With `extension` they are the
    /// floating-point extension's: the modifier 3 is one, 16 added to a
    /// modifier is the IEEE-inexact-exception control, and LOAD
    /// ROUNDED's format is the source's and the target's with `>`
    /// between them.
    fn vectors(text: &str, extension: bool) -> usize {
        let show = |o: Outcome<u128>| {
            let hex = |x: Option<u128>| x.map_or("-".to_string(), |x| format!("{x:X}"));
            format!(
                "{} {:08X} {} {}",
                hex(o.result),
                o.flags,
                hex(o.dxc.map(u128::from)),
                hex(o.cc.map(u128::from))
            )
        };
        let integer = |o: Outcome<u32>| {
            show(Outcome {
                result: o.result.map(u128::from),
                flags: o.flags,
                dxc: o.dxc,
                cc: o.cc,
            })
        };
        let format = |name: &str| match name {
            "short" => E,
            "long" => D,
            _ => X,
        };
        let mut count = 0;
        for line in text.lines() {
            let t: Vec<&str> = line.split_whitespace().collect();
            let (from, f) = match t[1].split_once('>') {
                Some((from, to)) => (format(from), format(to)),
                None => (format(t[1]), format(t[1])),
            };
            let wider = if f == E { D } else { X };
            let control = u32::from_str_radix(t[2], 16).unwrap();
            let hex = |i: usize| u128::from_str_radix(t[i], 16).unwrap();
            let (a, b, c) = (hex(3), hex(4), hex(5));
            let modifier: u8 = t[6].parse().unwrap();
            let rounding = Rounding::of_modifier(modifier & 15, control, extension).unwrap();
            let method = Method {
                rounding,
                inexact_suppressed: modifier & 16 != 0,
            };
            let got = match t[0] {
                "add" => show(add(a, b, f, control, false)),
                "sub" => show(add(a, b, f, control, true)),
                "mul" => show(multiply(a, b, f, f, control)),
                "mulw" => show(multiply(a, b, f, wider, control)),
                "div" => show(divide(a, b, f, control)),
                "sqrt" => show(square_root(a, f, control)),
                "ma" => show(multiply_add(a, b, c, f, control, false)),
                "ms" => show(multiply_add(a, b, c, f, control, true)),
                "fi" => show(super::load_fp_integer(a, f, method, control)),
                "cff" => show(super::convert_from_fixed(
                    a as u32 as i32,
                    f,
                    method,
                    control,
                )),
                "cfl" => show(convert_from_logical(a as u32, f, method, control)),
                "lr" => show(super::load_rounded(a, from, f, method, control)),
                "cf" => {
                    let o = super::convert_to_fixed(a, f, method, control);
                    integer(Outcome {
                        result: o.result.map(|n| n as u32),
                        flags: o.flags,
                        dxc: o.dxc,
                        cc: o.cc,
                    })
                }
                "ctl" => integer(convert_to_logical(a, f, method, control)),
                "di" => {
                    let o = divide_to_integer(a, b, f, rounding, control);
                    let quotient = o.result.map_or("-".to_string(), |r| format!("{:X}", r.1));
                    let rest = show(Outcome {
                        result: o.result.map(|r| r.0),
                        flags: o.flags,
                        dxc: o.dxc,
                        cc: o.cc,
                    });
                    let (remainder, rest) = rest.split_once(' ').unwrap();
                    format!("{remainder} {quotient} {rest}")
                }
                other => panic!("{other}"),
            };
            assert_eq!(got, t[8..].join(" "), "{line}");
            count += 1;
        }
        count
    }

    #[test]
    fn the_vectors_of_the_model() {
        assert_eq!(vectors(include_str!("vectors.txt"), false), 2960);
    }

    /// The same model with the floating-point extension's rules
    /// (SA22-7832-12): the rounding mode 7 and the modifier 3, the
    /// modifiers of CONVERT FROM FIXED and LOAD ROUNDED, the
    /// IEEE-inexact-exception control, and the conversions of an
    /// unsigned integer.
    #[test]
    fn the_vectors_of_the_model_with_the_extension() {
        assert_eq!(vectors(include_str!("vectors-fpx.txt"), true), 2760);
    }

    #[test]
    fn the_rounding_modes_and_the_modifiers() {
        use Rounding::{Down, NearestAway, NearestEven, TowardZero, Up};
        for (mode, rounding) in [(0, NearestEven), (1, TowardZero), (2, Up), (3, Down)] {
            assert_eq!(Rounding::of_control(0xF8F8_FF00 | mode), rounding);
            assert_eq!(Rounding::of_modifier(0, mode, false), Some(rounding));
        }
        let modifiers = [(1, NearestAway), (4, NearestEven), (5, TowardZero)];
        for (modifier, rounding) in modifiers.into_iter().chain([(6, Up), (7, Down)]) {
            assert_eq!(Rounding::of_modifier(modifier, 3, false), Some(rounding));
        }
        for modifier in [2, 3, 8, 9, 15] {
            assert_eq!(Rounding::of_modifier(modifier, 0, false), None);
        }
    }

    #[test]
    fn sums_and_differences() {
        let a = |x, y, control| parts(add(x, y, E, control, false));
        let s = |x, y, control| parts(add(x, y, E, control, true));
        // Exact.
        assert_eq!(a(ONE, ONE, 0), (Some(TWO), 0, None, Some(2)));
        assert_eq!(s(ONE, THREE, XM), (Some(TWO | MINUS), 0, None, Some(1)));
        // A half of the last place: to the even one, or by the mode.
        let half = 0x3380_0000;
        assert_eq!(a(ONE, half, 0), (Some(ONE), SX, None, Some(2)));
        assert_eq!(a(ONE, half, 1), (Some(ONE), SX, None, Some(2)));
        assert_eq!(a(ONE, half, 2), (Some(ONE + 1), SX, None, Some(2)));
        assert_eq!(a(ONE, half, 3), (Some(ONE), SX, None, Some(2)));
        assert_eq!(a(ONE + 1, half, 0), (Some(ONE + 2), SX, None, Some(2)));
        // With the mask the interruption: truncated 08, incremented 0C.
        assert_eq!(a(ONE, half, XM), (Some(ONE), 0, Some(0x08), Some(2)));
        assert_eq!(
            a(ONE, half, XM | 2),
            (Some(ONE + 1), 0, Some(0x0C), Some(2))
        );
        // Three quarters of the last place.
        assert_eq!(a(ONE, 0x33C0_0000, 0), (Some(ONE + 1), SX, None, Some(2)));
        assert_eq!(
            a(ONE, 0x33C0_0000, XM),
            (Some(ONE + 1), 0, Some(0x0C), Some(2))
        );
        assert_eq!(
            a(ONE, 0x33C0_0000, XM | 1),
            (Some(ONE), 0, Some(0x08), Some(2))
        );
        // Overflow: an infinity or the greatest number by the mode, and
        // with the inexact mask 0C for the infinity, 08 for the number.
        let (p, n) = (NMAX, NMAX | MINUS);
        assert_eq!(a(p, p, 0), (Some(INF), SO | SX, None, Some(2)));
        assert_eq!(a(n, n, 0), (Some(INF | MINUS), SO | SX, None, Some(1)));
        assert_eq!(a(p, p, 1), (Some(NMAX), SO | SX, None, Some(2)));
        assert_eq!(a(n, n, 1), (Some(n), SO | SX, None, Some(1)));
        assert_eq!(a(p, p, 2), (Some(INF), SO | SX, None, Some(2)));
        assert_eq!(a(n, n, 2), (Some(n), SO | SX, None, Some(1)));
        assert_eq!(a(p, p, 3), (Some(NMAX), SO | SX, None, Some(2)));
        assert_eq!(a(n, n, 3), (Some(INF | MINUS), SO | SX, None, Some(1)));
        assert_eq!(a(p, p, XM), (Some(INF), SO, Some(0x0C), Some(2)));
        assert_eq!(a(p, p, XM | 1), (Some(NMAX), SO, Some(0x08), Some(2)));
        // With the overflow mask the value with the exponent 192 less.
        assert_eq!(a(p, p, OM), (Some(0x1FFF_FFFF), 0, Some(0x20), Some(2)));
        assert_eq!(
            a(n, n, OM | XM),
            (Some(0x9FFF_FFFF), 0, Some(0x20), Some(1))
        );
        assert_eq!(
            a(p, 0x7300_0000, OM),
            (Some(0x1F80_0000), 0, Some(0x2C), Some(2))
        );
        // Tiny and exact: no flag; with the mask 192 more.
        assert_eq!(a(DMIN, DMIN, 0), (Some(2), 0, None, Some(2)));
        assert_eq!(
            a(DMIN, DMIN, UM),
            (Some(0x5580_0000), 0, Some(0x10), Some(2))
        );
        assert_eq!(s(NMIN, DMIN, 0), (Some(0x007F_FFFF), 0, None, Some(2)));
        assert_eq!(
            s(NMIN, DMIN, UM),
            (Some(0x607F_FFFE), 0, Some(0x10), Some(2))
        );
        // A denormalized number and a zero: the number, tiny.
        assert_eq!(a(DMIN, 0, UM), (Some(0x5500_0000), 0, Some(0x10), Some(2)));
        assert_eq!(a(MINUS, 3, 0), (Some(3), 0, None, Some(2)));
        // A difference of zero, and the zeros.
        assert_eq!(s(ONE, ONE, 0), (Some(0), 0, None, Some(0)));
        assert_eq!(s(ONE, ONE, 3), (Some(MINUS), 0, None, Some(0)));
        assert_eq!(a(0, MINUS, 2), (Some(0), 0, None, Some(0)));
        assert_eq!(a(MINUS, 0, 3), (Some(MINUS), 0, None, Some(0)));
        assert_eq!(a(MINUS, MINUS, 0), (Some(MINUS), 0, None, Some(0)));
        assert_eq!(s(0, MINUS, 3), (Some(0), 0, None, Some(0)));
        // Infinities.
        assert_eq!(a(INF, NMAX | MINUS, 0), (Some(INF), 0, None, Some(2)));
        assert_eq!(s(ONE, INF, 0), (Some(INF | MINUS), 0, None, Some(1)));
        assert_eq!(a(INF, INF, 0), (Some(INF), 0, None, Some(2)));
        assert_eq!(
            a(INF, INF | MINUS, 0),
            (Some(0x7FC0_0000), SI, None, Some(3))
        );
        assert_eq!(s(INF, INF, IM), (None, 0, Some(0x80), None));
        // NaNs: a signaling one first, the first operand's first.
        assert_eq!(a(QNAN, ONE, IM), (Some(QNAN), 0, None, Some(3)));
        assert_eq!(a(ONE, QNAN, 0), (Some(QNAN), 0, None, Some(3)));
        assert_eq!(a(QNAN, 0x7FC0_0001, 0), (Some(QNAN), 0, None, Some(3)));
        assert_eq!(a(QNAN, SNAN, 0), (Some(0x7FC1_2345), SI, None, Some(3)));
        assert_eq!(
            a(SNAN, 0xFF80_0001, 0),
            (Some(0x7FC1_2345), SI, None, Some(3))
        );
        assert_eq!(s(ONE, SNAN, IM), (None, 0, Some(0x80), None));
        // SUBTRACT does not invert a NaN's sign.
        assert_eq!(s(ONE, QNAN, 0), (Some(QNAN), 0, None, Some(3)));
        // Long and extended, and numbers far apart.
        let l = |x, y, control, subtract| parts(add(x, y, D, control, subtract));
        let far = 0x0170_0000_0000_0000;
        assert_eq!(
            l(ONE_D, 0x3CA0 << 48, 0, false),
            (Some(ONE_D), SX, None, Some(2))
        );
        assert_eq!(
            l(ONE_D, 0x3CA0 << 48, 2, false),
            (Some(ONE_D + 1), SX, None, Some(2))
        );
        assert_eq!(
            l(ONE_D, far, 2, false),
            (Some(ONE_D + 1), SX, None, Some(2))
        );
        assert_eq!(
            l(far, ONE_D, 2, false),
            (Some(ONE_D + 1), SX, None, Some(2))
        );
        assert_eq!(l(ONE_D, far, 1, true), (Some(ONE_D - 1), SX, None, Some(2)));
        assert_eq!(l(ONE_D, far, 0, true), (Some(ONE_D), SX, None, Some(2)));
        assert_eq!(l(far, ONE_D, 1, true).0, Some((ONE_D - 1) | 1 << 63));
        let x = |y, control, subtract| parts(add(ONE_X, y, X, control, subtract));
        assert_eq!(x(0x3F8E << 112, 0, false), (Some(ONE_X), SX, None, Some(2)));
        assert_eq!(
            x(0x3F8E << 112, 2, false),
            (Some(ONE_X + 1), SX, None, Some(2))
        );
        assert_eq!(
            x(0x017F << 112, 3, true),
            (Some(ONE_X - 1), SX, None, Some(2))
        );
    }

    #[test]
    fn products() {
        let m = |x, y, control| parts(multiply(x, y, E, E, control));
        assert_eq!(m(THREE, THREE, 0), (Some(0x4110_0000), 0, None, None));
        assert_eq!(m(THREE, THREE | MINUS, 0).0, Some(0xC110_0000));
        // Tiny and inexact: the underflow flag too; with the inexact
        // mask the flag and the interruption; with the underflow mask
        // the product rounded to the precision, 192 more.
        let (x, y) = (0x0080_0001, 0x3F00_0000);
        assert_eq!(m(x, y, 0), (Some(0x0040_0000), SU | SX, None, None));
        assert_eq!(m(x, y, 2), (Some(0x0040_0001), SU | SX, None, None));
        assert_eq!(m(x, y, XM), (Some(0x0040_0000), SU, Some(0x08), None));
        assert_eq!(m(x, y, UM), (Some(0x6000_0001), 0, Some(0x10), None));
        assert_eq!(m(x, y, UM | XM), (Some(0x6000_0001), 0, Some(0x10), None));
        assert_eq!(m(DMIN, DMIN, 0), (Some(0), SU | SX, None, None));
        assert_eq!(m(DMIN, DMIN, 2), (Some(1), SU | SX, None, None));
        assert_eq!(m(DMIN, DMIN | MINUS, 2), (Some(MINUS), SU | SX, None, None));
        assert_eq!(m(DMIN, DMIN, UM), (Some(0x0A80_0000), 0, Some(0x10), None));
        assert_eq!(m(NMAX, TWO, OM), (Some(0x1FFF_FFFF), 0, Some(0x20), None));
        assert_eq!(
            m(NMAX, NMAX, OM | XM),
            (Some(0x5F7F_FFFE), 0, Some(0x28), None)
        );
        // Zeros, infinities, NaNs.
        assert_eq!(m(0, THREE | MINUS, 0), (Some(MINUS), 0, None, None));
        assert_eq!(m(INF, THREE | MINUS, 0), (Some(INF | MINUS), 0, None, None));
        assert_eq!(m(MINUS, INF, 0), (Some(0x7FC0_0000), SI, None, None));
        assert_eq!(m(INF, 0, IM), (None, 0, Some(0x80), None));
        assert_eq!(m(SNAN, QNAN, 0), (Some(0x7FC1_2345), SI, None, None));
        assert_eq!(m(ONE, QNAN, 0), (Some(QNAN), 0, None, None));
        // To the next wider format: exact, a NaN lengthened.
        let w = |x, y| parts(multiply(x, y, E, D, UM | OM | XM));
        assert_eq!(w(NMAX, NMAX), (Some(0x4FEF_FFFF_C000_0020), 0, None, None));
        assert_eq!(w(DMIN, DMIN | MINUS), (Some(0xAD50 << 48), 0, None, None));
        assert_eq!(w(ONE, QNAN), (Some(0xFFF8_2468_A000_0000), 0, None, None));
        assert_eq!(w(0, MINUS).0, Some(1 << 63));
        assert_eq!(w(INF, MINUS | ONE).0, Some(0xFFF0 << 48));
        assert_eq!(
            parts(multiply(SNAN, ONE, E, D, 0)),
            (Some(0x7FF8_2468_A000_0000), SI, None, None)
        );
        assert_eq!(parts(multiply(SNAN, ONE, E, D, IM)).2, Some(0x80));
        assert_eq!(parts(multiply(INF, 0, E, D, 0)).0, Some(0x7FF8 << 48));
        let nmax = 0x7FEF_FFFF_FFFF_FFFF;
        assert_eq!(
            multiply(nmax, nmax, D, X, 0).result,
            Some((0x47FE_FFFF_FFFF_FFFF << 64) | (0xE << 60) | 0x80)
        );
    }

    #[test]
    fn quotients() {
        let d = |x, y, control| parts(divide(x, y, E, control));
        assert_eq!(d(ONE, THREE, 0), (Some(0x3EAA_AAAB), SX, None, None));
        assert_eq!(d(ONE, THREE, 1), (Some(0x3EAA_AAAA), SX, None, None));
        assert_eq!(d(ONE, THREE, 2), (Some(0x3EAA_AAAB), SX, None, None));
        assert_eq!(d(ONE, THREE, 3), (Some(0x3EAA_AAAA), SX, None, None));
        assert_eq!(d(ONE, THREE | MINUS, 3).0, Some(0xBEAA_AAAB));
        assert_eq!(d(ONE, THREE, XM), (Some(0x3EAA_AAAB), 0, Some(0x0C), None));
        assert_eq!(
            d(ONE, THREE, XM | 1),
            (Some(0x3EAA_AAAA), 0, Some(0x08), None)
        );
        assert_eq!(d(THREE, TWO, XM), (Some(0x3FC0_0000), 0, None, None));
        // Tiny: by the denormalized result, or 192 more by the
        // precision's.
        assert_eq!(d(NMIN, THREE, 0), (Some(0x002A_AAAB), SU | SX, None, None));
        assert_eq!(
            d(NMIN, THREE, XM),
            (Some(0x002A_AAAB), SU, Some(0x0C), None)
        );
        assert_eq!(d(NMIN, THREE, UM), (Some(0x5FAA_AAAB), 0, Some(0x1C), None));
        assert_eq!(d(DMIN, TWO, 0), (Some(0), SU | SX, None, None));
        assert_eq!(d(3, TWO, 0), (Some(2), SU | SX, None, None));
        assert_eq!(d(NMAX, 0x3F00_0000, 0), (Some(INF), SO | SX, None, None));
        // By zero, of zeros and infinities.
        assert_eq!(
            d(ONE, MINUS, 0),
            (Some(INF | MINUS), fpc::FLAG_DIVISION, None, None)
        );
        assert_eq!(d(ONE, 0, ZM), (None, 0, Some(0x40), None));
        assert_eq!(d(0, MINUS, ZM), (Some(0x7FC0_0000), SI, None, None));
        assert_eq!(d(INF, INF, IM), (None, 0, Some(0x80), None));
        assert_eq!(d(INF, 0, ZM), (Some(INF), 0, None, None));
        assert_eq!(d(MINUS, THREE, 0), (Some(MINUS), 0, None, None));
        assert_eq!(d(THREE, INF | MINUS, 0), (Some(MINUS), 0, None, None));
        assert_eq!(d(QNAN, 0, ZM), (Some(QNAN), 0, None, None));
        assert_eq!(d(0, SNAN, 0), (Some(0x7FC1_2345), SI, None, None));
        // Long and extended.
        assert_eq!(
            parts(divide(ONE_D, 0x4008 << 48, D, 0)),
            (Some(0x3FD5_5555_5555_5555), SX, None, None)
        );
        let three = (0x4000 << 112) | (1 << 111);
        let thirds = 0x5555_5555_5555_5555_5555_5555_5555;
        assert_eq!(
            divide(ONE_X, three, X, 0).result,
            Some((0x3FFD << 112) | thirds)
        );
        assert_eq!(
            divide(0x4000 << 112, three, X, 0).result,
            Some((0x3FFE << 112) | thirds)
        );
    }

    #[test]
    fn roots() {
        let r = |x, control| parts(square_root(x, E, control));
        assert_eq!(r(0x4080_0000, XM), (Some(TWO), 0, None, None));
        assert_eq!(r(TWO, 0), (Some(0x3FB5_04F3), SX, None, None));
        assert_eq!(r(TWO, 2), (Some(0x3FB5_04F4), SX, None, None));
        assert_eq!(r(TWO, XM), (Some(0x3FB5_04F3), 0, Some(0x08), None));
        assert_eq!(r(0x3F00_0000, 0), (Some(0x3F35_04F3), SX, None, None));
        assert_eq!(r(NMAX, 0), (Some(0x5F7F_FFFF), SX, None, None));
        assert_eq!(r(DMIN, UM), (Some(0x1A35_04F3), SX, None, None));
        assert_eq!(r(NMIN, 0), (Some(0x2000_0000), 0, None, None));
        assert_eq!(r(0x4049_0FDB, 0), (Some(0x3FE2_DFC5), SX, None, None));
        assert_eq!(r(0, 0), (Some(0), 0, None, None));
        assert_eq!(r(MINUS, IM), (Some(MINUS), 0, None, None));
        assert_eq!(r(INF, 0), (Some(INF), 0, None, None));
        assert_eq!(r(INF | MINUS, 0), (Some(0x7FC0_0000), SI, None, None));
        assert_eq!(r(ONE | MINUS, 0), (Some(0x7FC0_0000), SI, None, None));
        assert_eq!(r(DMIN | MINUS, IM), (None, 0, Some(0x80), None));
        assert_eq!(r(QNAN, IM), (Some(QNAN), 0, None, None));
        assert_eq!(r(SNAN | MINUS, 0), (Some(0xFFC1_2345), SI, None, None));
        assert_eq!(
            square_root(0x4000 << 48, D, 0).result,
            Some(0x3FF6_A09E_667F_3BCD)
        );
        assert_eq!(
            square_root(0x4000 << 112, X, 0).result,
            Some(0x3FFF_6A09_E667_F3BC_C908_B2FB_1366_EA95)
        );
        assert_eq!(
            square_root((0x4000 << 112) | (1 << 111), X, 1).result,
            Some(0x3FFF_BB67_AE85_84CA_A73B_2574_2D70_78B8)
        );
        assert_eq!(
            parts(square_root(1, X, 0)),
            (Some(0x1FC8 << 112), 0, None, None)
        );
    }

    #[test]
    fn a_product_and_a_sum_in_one() {
        let ma = |x, y, z, control| parts(multiply_add(x, y, z, E, control, false));
        let ms = |x, y, z, control| parts(multiply_add(x, y, z, E, control, true));
        // (1 + u)^2 - (1 + 2u) = u^2: the product is not rounded.
        let a = ONE + 1;
        assert_eq!(ms(ONE + 2, a, a, 0), (Some(0x2880_0000), 0, None, None));
        assert_eq!(ma(ONE, a, a, 0), (Some(TWO + 1), SX, None, None));
        assert_eq!(ma(ONE, a, a, 2), (Some(TWO + 2), SX, None, None));
        assert_eq!(ma(NMAX | MINUS, TWO, NMAX, OM), (Some(NMAX), 0, None, None));
        assert_eq!(ms(ONE, ONE, ONE, 3), (Some(MINUS), 0, None, None));
        assert_eq!(ms(ONE, ONE, ONE, 0), (Some(0), 0, None, None));
        // A product of zero: the first operand, by R(v); two zeros.
        assert_eq!(ma(DMIN, ONE, 0, 0), (Some(DMIN), 0, None, None));
        assert_eq!(
            ma(DMIN, ONE, 0, UM),
            (Some(0x5500_0000), 0, Some(0x10), None)
        );
        assert_eq!(ms(DMIN, 0, ONE, 0), (Some(DMIN | MINUS), 0, None, None));
        assert_eq!(ma(MINUS, ONE, 0, 0), (Some(0), 0, None, None));
        assert_eq!(ma(MINUS, ONE, 0, 3), (Some(MINUS), 0, None, None));
        assert_eq!(ma(MINUS, ONE, MINUS, 0), (Some(MINUS), 0, None, None));
        assert_eq!(ms(MINUS, ONE, 0, 0), (Some(0), 0, None, None));
        // A first operand of zero: the product, rounded.
        assert_eq!(ma(0, a, a, 0), (Some(ONE + 2), SX, None, None));
        // An exact product is exact, and one in the middle of two
        // numbers goes to the even one.
        assert_eq!(ma(0, THREE, TWO, 0), (Some(0x40C0_0000), 0, None, None));
        assert_eq!(ma(0, THREE, TWO, XM), (Some(0x40C0_0000), 0, None, None));
        assert_eq!(
            ma(0, ONE + 3, 0x3FC0_0000, 0),
            (Some(0x3FC0_0004), SX, None, None)
        );
        assert_eq!(
            ma(0, ONE + 1, 0x3FC0_0000, 0),
            (Some(0x3FC0_0002), SX, None, None)
        );
        // Infinities.
        assert_eq!(ms(INF, NMAX, NMAX, 0), (Some(INF | MINUS), 0, None, None));
        assert_eq!(
            ma(ONE, INF, ONE | MINUS, 0),
            (Some(INF | MINUS), 0, None, None)
        );
        assert_eq!(ma(INF, INF, ONE, 0), (Some(INF), 0, None, None));
        assert_eq!(
            ma(INF | MINUS, INF, ONE, 0),
            (Some(0x7FC0_0000), SI, None, None)
        );
        assert_eq!(ms(INF, INF, ONE, IM), (None, 0, Some(0x80), None));
        assert_eq!(ma(ONE, INF, 0, 0), (Some(0x7FC0_0000), SI, None, None));
        // NaNs: the third and the second operand's signaling ones, the
        // product of a zero and an infinity, the first operand's
        // signaling one; then the quiet ones in the same order.
        let (q1, q2, q3) = (0x7FC0_0001, 0x7FC0_0002, 0x7FC0_0003);
        let (s1, s2, s3) = (0x7F80_0001, 0x7F80_0002, 0x7F80_0003);
        assert_eq!(ma(s1, s2, s3, 0), (Some(q3), SI, None, None));
        assert_eq!(ma(s1, s2, q3, 0), (Some(q2), SI, None, None));
        assert_eq!(ma(s1, q2, q3, 0), (Some(q1), SI, None, None));
        assert_eq!(ma(s1, INF, 0, 0), (Some(0x7FC0_0000), SI, None, None));
        assert_eq!(ma(q1, 0, INF, 0), (Some(0x7FC0_0000), SI, None, None));
        assert_eq!(ma(q1, q2, q3, IM), (Some(q3), 0, None, None));
        assert_eq!(ma(q1, q2, ONE, 0), (Some(q2), 0, None, None));
        assert_eq!(ms(q1, ONE, ONE, 0), (Some(q1), 0, None, None));
        assert_eq!(ma(s1, ONE, ONE, IM), (None, 0, Some(0x80), None));
        // Long: a product far below the first operand.
        let l = |control, subtract| parts(multiply_add(ONE_D, 1, 1, D, control, subtract));
        assert_eq!(l(2, false), (Some(ONE_D + 1), SX, None, None));
        assert_eq!(l(1, true), (Some((ONE_D - 1) | 1 << 63), SX, None, None));
    }

    #[test]
    fn a_number_rounded_to_a_shorter_format() {
        let r = |x, control| parts(load_rounded(x, D, E, control));
        assert_eq!(r(ONE_D, XM), (Some(ONE), 0, None, None));
        assert_eq!(r(ONE_D | 1 << 28, 0), (Some(ONE), SX, None, None));
        assert_eq!(r(ONE_D | 3 << 28, 0), (Some(ONE + 2), SX, None, None));
        assert_eq!(
            r(ONE_D | 1 << 28, XM | 2),
            (Some(ONE + 1), 0, Some(0x0C), None)
        );
        assert_eq!(r(1 << 63, 0), (Some(MINUS), 0, None, None));
        assert_eq!(r(0xFFF0 << 48, 0), (Some(INF | MINUS), 0, None, None));
        // Beyond the short format: an overflow; with the mask the value
        // in the long format, the exponent 512 less.
        let big = 0x47F0 << 48;
        assert_eq!(r(big, 0), (Some(INF), SO | SX, None, None));
        assert_eq!(r(big, 1), (Some(NMAX), SO | SX, None, None));
        assert_eq!(r(big, OM), (Some(0x27F0 << 48), 0, Some(0x20), None));
        assert!(load_rounded(big, D, E, OM).wrapped());
        assert!(!load_rounded(big, D, E, 0).wrapped());
        assert!(!load_rounded(ONE_D | 1, D, E, XM).wrapped());
        // The fraction of a wrapped result is the short one's, on the
        // left of the long one's.
        assert_eq!(
            r(0x47F8 << 48, OM),
            (Some(0x27F8 << 48), 0, Some(0x20), None)
        );
        assert_eq!(
            r(0x47F1_2345_6789_ABCD, OM),
            (Some(0x27F1_2345_6000_0000), 0, Some(0x28), None)
        );
        assert_eq!(
            r(0x47F1_2345_7FFF_FFFF, OM),
            (Some(0x27F1_2345_8000_0000), 0, Some(0x2C), None)
        );
        assert_eq!(
            r(0x3808 << 48, UM),
            (Some(0x5808 << 48), 0, Some(0x10), None)
        );
        assert_eq!(
            r(0x380F_EDCB_A987_6543, UM),
            (Some(0x580F_EDCB_A000_0000), 0, Some(0x18), None)
        );
        // The greatest short number and a half of its last place.
        let o = r(0x47EF_FFFF_F000_0000, OM);
        assert_eq!(o, (Some(0x27F0 << 48), 0, Some(0x2C), None));
        // Tiny: denormalized, or 512 more with the precision's bits.
        let tiny = 0x3800_0000_0000_0000; // 2^-127
        assert_eq!(r(tiny, 0), (Some(0x0040_0000), 0, None, None));
        assert_eq!(r(tiny, UM), (Some(0x5800 << 48), 0, Some(0x10), None));
        assert_eq!(r(0x3690 << 48, 0), (Some(0), SU | SX, None, None));
        assert_eq!(r(0x3690 << 48, 2), (Some(1), SU | SX, None, None));
        let o = r(0x380F_FFFF_FFFF_FFFF, UM);
        assert_eq!(o, (Some(0x5810 << 48), 0, Some(0x1C), None));
        // A NaN is truncated, a signaling one made quiet.
        assert_eq!(r(0xFFF8_2468_A123_4567, IM), (Some(QNAN), 0, None, None));
        assert_eq!(
            r(0x7FF0_2468_A000_0001, 0),
            (Some(0x7FC1_2345), SI, None, None)
        );
        assert_eq!(
            r(0x7FF0_0000_0000_0001, 0),
            (Some(0x7FC0_0000), SI, None, None)
        );
        assert_eq!(r(0x7FF0_0000_0000_0001, IM), (None, 0, Some(0x80), None));
        // From the extended format: 8192.
        let x = |x, to, control| parts(load_rounded(x, X, to, control));
        assert_eq!(x(ONE_X | 1, D, 0), (Some(ONE_D), SX, None, None));
        assert_eq!(x(ONE_X | 1, E, 2), (Some(ONE + 1), SX, None, None));
        assert_eq!(
            x(0x43FF << 112, D, OM),
            (Some(0x23FF << 112), 0, Some(0x20), None)
        );
        assert_eq!(
            x(0x3F00 << 112, E, UM),
            (Some(0x5F00 << 112), 0, Some(0x10), None)
        );
        assert_eq!(
            x((0xFFFF_8123_4567_89AB << 64) | (0xCDEF << 48), D, 0).0,
            Some(0xFFF8_1234_5678_9ABC)
        );
    }

    #[test]
    fn a_number_as_an_integer_of_its_format() {
        let f = |x, modifier, control| {
            let rounding = Rounding::of_modifier(modifier, control, false).unwrap();
            parts(load_fp_integer(x, E, rounding, control))
        };
        let (p, n) = (0x4020_0000, 0xC020_0000); // 2.5 and -2.5
        let (two, three) = (TWO, THREE);
        for (modifier, plus, minus) in [
            (0, two, two),
            (1, three, three),
            (4, two, two),
            (5, two, two),
            (6, three, two),
            (7, two, three),
        ] {
            assert_eq!(
                f(p, modifier, 0),
                (Some(plus), SX, None, None),
                "{modifier}"
            );
            assert_eq!(f(n, modifier, 0), (Some(minus | MINUS), SX, None, None));
        }
        assert_eq!(f(p, 0, 2).0, Some(three));
        // A zero keeps the number's sign.
        assert_eq!(f(0xBE99_999A, 4, 0), (Some(MINUS), SX, None, None));
        assert_eq!(f(0xBE99_999A, 7, 0), (Some(ONE | MINUS), SX, None, None));
        assert_eq!(f(0x3F00_0000, 4, 0), (Some(0), SX, None, None));
        assert_eq!(f(0x3F00_0000, 1, 0), (Some(ONE), SX, None, None));
        assert_eq!(f(DMIN, 6, UM), (Some(ONE), SX, None, None));
        assert_eq!(f(DMIN | MINUS, 6, 0), (Some(MINUS), SX, None, None));
        assert_eq!(f(p, 4, XM), (Some(two), 0, Some(0x08), None));
        assert_eq!(
            f(0x4060_0000, 4, XM),
            (Some(0x4080_0000), 0, Some(0x0C), None)
        );
        // Integers, infinities, zeros and quiet NaNs stay.
        for x in [THREE, 0x4B00_0001, NMAX, INF | MINUS, 0, MINUS, QNAN] {
            assert_eq!(f(x, 6, XM | IM), (Some(x), 0, None, None), "{x:X}");
        }
        assert_eq!(f(SNAN, 5, 0), (Some(0x7FC1_2345), SI, None, None));
        assert_eq!(f(SNAN, 5, IM), (None, 0, Some(0x80), None));
        let rounding = Rounding::NearestAway;
        assert_eq!(
            load_fp_integer(0x416F_FFFF_F000_0000, D, rounding, 0).result,
            Some(0x4170 << 48)
        );
        assert_eq!(
            load_fp_integer(ONE_X | 1 << 111, X, Rounding::NearestEven, 0).result,
            Some(0x4000 << 112)
        );
    }

    #[test]
    fn a_binary_integer_and_a_number() {
        let from = |n, control| parts(convert_from_fixed(n, E, control));
        assert_eq!(from(0, XM), (Some(0), 0, None, None));
        assert_eq!(from(1, XM), (Some(ONE), 0, None, None));
        assert_eq!(from(-1, XM), (Some(ONE | MINUS), 0, None, None));
        assert_eq!(from(i32::MIN, XM), (Some(0xCF00_0000), 0, None, None));
        assert_eq!(from(i32::MAX, 0), (Some(0x4F00_0000), SX, None, None));
        assert_eq!(from(i32::MAX, XM), (Some(0x4F00_0000), 0, Some(0x0C), None));
        assert_eq!(from(0x0100_0001, 0), (Some(0x4B80_0000), SX, None, None));
        assert_eq!(from(0x0100_0001, 2), (Some(0x4B80_0001), SX, None, None));
        assert_eq!(
            from(0x0100_0001, XM),
            (Some(0x4B80_0000), 0, Some(0x08), None)
        );
        assert_eq!(from(0x0100_0003, 0), (Some(0x4B80_0002), SX, None, None));
        assert_eq!(from(-0x0100_0001, 2), (Some(0xCB80_0000), SX, None, None));
        assert_eq!(
            parts(convert_from_fixed(i32::MAX, D, XM)),
            (Some(0x41DF_FFFF_FFC0_0000), 0, None, None)
        );
        assert_eq!(
            convert_from_fixed(i32::MIN, X, 0).result,
            Some(0xC01E << 112)
        );

        let to = |x, f, modifier, control| {
            let rounding = Rounding::of_modifier(modifier, control, false).unwrap();
            parts(convert_to_fixed(x, f, rounding, control))
        };
        let (p, n) = (0x4020_0000, 0xC020_0000);
        for (modifier, plus, minus) in [(0, 2, -2), (1, 3, -3), (4, 2, -2), (5, 2, -2)] {
            assert_eq!(to(p, E, modifier, 0), (Some(plus), SX, None, Some(2)));
            assert_eq!(to(n, E, modifier, 0), (Some(minus), SX, None, Some(1)));
        }
        assert_eq!(to(p, E, 6, 0).0, Some(3));
        assert_eq!(to(n, E, 6, 0).0, Some(-2));
        assert_eq!(to(p, E, 7, 0).0, Some(2));
        assert_eq!(to(n, E, 7, 0).0, Some(-3));
        assert_eq!(to(THREE, E, 4, XM), (Some(3), 0, None, Some(2)));
        assert_eq!(to(MINUS, E, 5, 0), (Some(0), 0, None, Some(0)));
        // A number that rounds to zero keeps its condition code.
        assert_eq!(to(DMIN, E, 5, 0), (Some(0), SX, None, Some(2)));
        assert_eq!(to(0xBE99_999A, E, 5, XM), (Some(0), 0, Some(0x08), Some(1)));
        assert_eq!(to(0x3F33_3333, E, 6, XM), (Some(1), 0, Some(0x0C), Some(2)));
        // The ends of the range, by what the rounding gives.
        let (high, low) = (0x41DF_FFFF_FFE0_0000, 0xC1E0_0000_0010_0000);
        let (max, min) = (Some(i32::MAX), Some(i32::MIN));
        for (modifier, fits_high, fits_low) in [
            (1, false, false),
            (4, false, true),
            (5, true, true),
            (6, false, true),
            (7, true, false),
        ] {
            let expected = |fits, value, cc| {
                if fits {
                    (value, SX, None, Some(cc))
                } else {
                    (value, SI | SX, None, Some(3))
                }
            };
            assert_eq!(
                to(high, D, modifier, 0),
                expected(fits_high, max, 2),
                "{modifier}"
            );
            assert_eq!(
                to(low, D, modifier, 0),
                expected(fits_low, min, 1),
                "{modifier}"
            );
        }
        assert_eq!(to(0xCF00_0000, E, 5, XM), (min, 0, None, Some(1)));
        // The special case: beyond the range, an infinity, a NaN.
        for (x, value) in [(0x4F00_0000, max), (INF | MINUS, min), (INF, max)] {
            assert_eq!(to(x, E, 5, 0), (value, SI | SX, None, Some(3)));
            assert_eq!(to(x, E, 5, XM), (value, SI, Some(0x08), Some(3)));
            assert_eq!(to(x, E, 5, IM | XM), (None, 0, Some(0x80), None));
        }
        for x in [0x7FC0_0000, QNAN, SNAN, SNAN | MINUS] {
            assert_eq!(to(x, E, 5, 0), (min, SI | SX, None, Some(3)));
            assert_eq!(to(x, E, 5, IM), (None, 0, Some(0x80), None));
        }
        let x = (0x401D << 112) | (0xFFFF_FFFE << 80) | 1 << 79;
        assert_eq!(to(x, X, 5, 0), (max, SX, None, Some(2)));
        assert_eq!(to(x, X, 4, 0), (max, SI | SX, None, Some(3)));
        let greatest = (0x7FFE << 112) | ((1 << 112) - 1);
        assert_eq!(to(greatest, X, 4, 0), (max, SI | SX, None, Some(3)));
        assert_eq!(to(greatest | 1 << 127, X, 4, 0).0, min);
    }

    #[test]
    fn a_quotient_as_an_integer_and_its_remainder() {
        let d = |x, y, modifier, control| {
            let rounding = Rounding::of_modifier(modifier, control, false).unwrap();
            parts(divide_to_integer(x, y, E, rounding, control))
        };
        let (seven, six, four) = (0x40E0_0000, 0x40C0_0000, 0x4080_0000);
        let exact = |r, q| (Some((r, q)), 0, None, Some(0));
        // 7 / 2 = 3.5: the quotient 4 or 3 by the modifier.
        for modifier in [0, 1, 4, 6] {
            assert_eq!(d(seven, TWO, modifier, 0), exact(ONE | MINUS, four));
        }
        for modifier in [5, 7] {
            assert_eq!(d(seven, TWO, modifier, 0), exact(ONE, THREE));
        }
        assert_eq!(d(seven | MINUS, TWO, 4, 0), exact(ONE, four | MINUS));
        assert_eq!(
            d(seven | MINUS, TWO, 6, 0),
            exact(ONE | MINUS, THREE | MINUS)
        );
        assert_eq!(d(seven | MINUS, TWO, 7, 0), exact(ONE, four | MINUS));
        assert_eq!(d(seven, TWO, 0, 3), exact(ONE, THREE));
        // A remainder of zero has the dividend's sign.
        assert_eq!(d(six, TWO | MINUS, 4, 0), exact(0, THREE | MINUS));
        assert_eq!(d(six | MINUS, TWO, 4, 0), exact(MINUS, THREE | MINUS));
        // A quotient of zero has the signs' exclusive or.
        assert_eq!(d(ONE, THREE | MINUS, 5, 0), exact(ONE, MINUS));
        assert_eq!(d(ONE, THREE, 6, 0), exact(TWO | MINUS, ONE));
        // An infinite divisor: the dividend and a quotient of zero, by
        // every rounding.
        for modifier in [0, 1, 4, 5, 6, 7] {
            assert_eq!(d(ONE, INF, modifier, 0), exact(ONE, 0));
            assert_eq!(d(ONE, INF | MINUS, modifier, 0), exact(ONE, MINUS));
            let r = d(ONE | MINUS, INF, modifier, 0);
            assert_eq!(r, exact(ONE | MINUS, MINUS));
        }
        // A quotient with more bits than the precision that is no
        // integer: a partial one, toward zero, and the code 2.
        let big = 0x5D80_0000; // 2^60
        let partial = |r, q| (Some((r, q)), 0, None, Some(2));
        assert_eq!(d(big, THREE, 4, 0), partial(0x5180_0000, 0x5CAA_AAAA));
        assert_eq!(d(big, THREE, 6, 0), partial(0x5180_0000, 0x5CAA_AAAA));
        let r = d(big | MINUS, THREE, 4, 0);
        assert_eq!(r, partial(0xD180_0000, 0xDCAA_AAAA));
        assert_eq!(d(big, TWO, 4, 0), exact(0, 0x5D00_0000));
        // A quotient beyond the format: the exponent 192 less, and the
        // code 1 or 3.
        let over = |r, q, cc| (Some((r, q)), 0, None, Some(cc));
        assert_eq!(d(NMAX, DMIN, 4, 0), over(0, 0x69FF_FFFF, 1));
        assert_eq!(d(NMAX | MINUS, 3, 4, 0), over(MINUS, 0xE92A_AAAA, 1));
        let rounding = Rounding::NearestEven;
        assert_eq!(
            parts(divide_to_integer(0x7FEF_FFFF_FFFF_FFFF, 3, D, rounding, 0)),
            over(0x7CA0 << 48, 0x62F5_5555_5555_5554, 3)
        );
        // A tiny final remainder: exact without a flag, or with the
        // mask 192 more.
        assert_eq!(d(3, 2, 5, 0), exact(1, ONE));
        assert_eq!(
            d(3, 2, 5, UM),
            (Some((0x5500_0000, ONE)), 0, Some(0x10), Some(0))
        );
        // A final remainder that is not exact, by the current mode.
        let r = NMAX | MINUS;
        assert_eq!(d(ONE, NMAX, 6, 0), (Some((r, ONE)), SX, None, Some(0)));
        assert_eq!(
            d(ONE, NMAX, 6, XM),
            (Some((r, ONE)), 0, Some(0x0C), Some(0))
        );
        assert_eq!(
            d(ONE, NMAX, 6, XM | 1),
            (Some((r - 1, ONE)), 0, Some(0x08), Some(0))
        );
        // Zeros, infinities, NaNs.
        assert_eq!(d(seven, INF, 4, 0), exact(seven, 0));
        assert_eq!(d(seven | MINUS, INF, 4, 0), exact(seven | MINUS, MINUS));
        assert_eq!(d(MINUS, TWO | MINUS, 4, 0), exact(MINUS, 0));
        let nan = |x| (Some((x, x)), SI, None, Some(1));
        assert_eq!(d(INF, TWO, 4, 0), nan(0x7FC0_0000));
        assert_eq!(d(seven, MINUS, 4, 0), nan(0x7FC0_0000));
        assert_eq!(d(0, 0, 4, 0), nan(0x7FC0_0000));
        assert_eq!(d(INF, INF, 4, IM), (None, 0, Some(0x80), None));
        assert_eq!(
            d(seven, QNAN, 4, IM),
            (Some((QNAN, QNAN)), 0, None, Some(1))
        );
        assert_eq!(d(SNAN, QNAN, 4, 0), nan(0x7FC1_2345));
        assert_eq!(d(INF, SNAN, 4, IM), (None, 0, Some(0x80), None));
    }
}
