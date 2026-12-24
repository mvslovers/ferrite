//! ESA/390's binary floating point: what its instructions mean, as
//! functions of their operands as a register or storage has them,
//! without the CPU's type (SA22-7201-08, chapter 19).
//!
//! A number is a sign, a biased exponent and a fraction: 1, 8 and 23
//! bits in the short format, 1, 11 and 52 in the long, 1, 15 and 112 in
//! the extended (p. 19-4). The functions take and give every format as
//! the rightmost bits of a `u128`.
//!
//! An instruction's effect beside its result is an [`Outcome`]: the
//! IEEE flags that it sets in the floating-point-control register, the
//! data-exception code of the interruption that it ends with, and its
//! condition code. Which of an exception's two actions is taken is in
//! the register's mask bits, which the functions get with it.

mod arith;
mod wide;

pub use arith::{
    Method, Rounding, add, convert_from_fixed, convert_from_logical, convert_to_fixed,
    convert_to_logical, divide, divide_to_integer, load_fp_integer, load_rounded, multiply,
    multiply_add, square_root,
};

/// The three formats.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Format {
    /// 32 bits.
    Short,
    /// 64 bits.
    Long,
    /// 128 bits.
    Extended,
}

impl Format {
    /// The bits of the biased exponent.
    #[must_use]
    pub const fn exponent_bits(self) -> u32 {
        match self {
            Self::Short => 8,
            Self::Long => 11,
            Self::Extended => 15,
        }
    }

    /// The bits of the fraction.
    #[must_use]
    pub const fn fraction_bits(self) -> u32 {
        match self {
            Self::Short => 23,
            Self::Long => 52,
            Self::Extended => 112,
        }
    }

    /// The sign bit.
    #[must_use]
    pub const fn sign(self) -> u128 {
        1 << (self.exponent_bits() + self.fraction_bits())
    }

    /// The exponent of all ones, in its place: an infinity's bits
    /// without the sign.
    #[must_use]
    pub const fn infinity(self) -> u128 {
        ((1 << self.exponent_bits()) - 1) << self.fraction_bits()
    }

    /// The fraction's bits.
    const fn fraction(self) -> u128 {
        (1 << self.fraction_bits()) - 1
    }

    /// The leftmost fraction bit, which tells a quiet NaN from a
    /// signaling one.
    const fn quiet_bit(self) -> u128 {
        1 << (self.fraction_bits() - 1)
    }

    /// "A special QNaN is supplied as the default result for an
    /// IEEE-invalid-operation condition; it has a plus sign and a
    /// leftmost fraction bit of one, with the remaining fraction bits
    /// being set to zeros" (p. 19-6).
    #[must_use]
    pub const fn default_nan(self) -> u128 {
        self.infinity() | self.quiet_bit()
    }

    /// The exponent's bias.
    const fn bias(self) -> i32 {
        (1 << (self.exponent_bits() - 1)) - 1
    }
}

/// The floating-point-control register's bits (p. 19-2): the masks in
/// byte 0, the flags in byte 1, the data-exception code in byte 2, the
/// rounding mode in the last two bits.
pub mod fpc {
    /// The IEEE-invalid-operation mask.
    pub const MASK_INVALID: u32 = 0x8000_0000;
    /// The IEEE-division-by-zero mask.
    pub const MASK_DIVISION: u32 = 0x4000_0000;
    /// The IEEE-overflow mask.
    pub const MASK_OVERFLOW: u32 = 0x2000_0000;
    /// The IEEE-underflow mask.
    pub const MASK_UNDERFLOW: u32 = 0x1000_0000;
    /// The IEEE-inexact mask.
    pub const MASK_INEXACT: u32 = 0x0800_0000;
    /// The IEEE-invalid-operation flag.
    pub const FLAG_INVALID: u32 = 0x0080_0000;
    /// The IEEE-division-by-zero flag.
    pub const FLAG_DIVISION: u32 = 0x0040_0000;
    /// The IEEE-overflow flag.
    pub const FLAG_OVERFLOW: u32 = 0x0020_0000;
    /// The IEEE-underflow flag.
    pub const FLAG_UNDERFLOW: u32 = 0x0010_0000;
    /// The IEEE-inexact flag.
    pub const FLAG_INEXACT: u32 = 0x0008_0000;
    /// The five IEEE flags.
    pub const FLAGS: u32 = 0x00F8_0000;
    /// The data-exception code.
    pub const DXC: u32 = 0x0000_FF00;
    /// The rounding mode.
    pub const ROUNDING: u32 = 0x0000_0003;
    /// The bits that are assigned: "bits corresponding to unassigned
    /// bit positions in the FPC register must be zero; otherwise, a
    /// specification exception is recognized" (LOAD FPC, SET FPC).
    pub const ASSIGNED: u32 = 0xF8F8_FF03;

    /// The quantum-exception mask, bit 5, which z/Architecture's
    /// floating-point extension assigns (SA22-7832-12, p. 1-14).
    pub const MASK_QUANTUM: u32 = 0x0400_0000;
    /// The quantum-exception flag, bit 13, the extension's too.
    pub const FLAG_QUANTUM: u32 = 0x0004_0000;
    /// The rounding mode with the extension: "the BFP-rounding-mode
    /// field in the FPC register is changed to 3 bits to support one
    /// additional BFP rounding mode, round to prepare for shorter
    /// precision".
    pub const ROUNDING_EXTENDED: u32 = 0x0000_0007;
    /// The mode that the extension adds; 4, 5 and 6 are none (Figure
    /// 9-8: "reserved, invalid").
    pub const PREPARE: u32 = 0x0000_0007;
    /// The bits that are assigned with the extension, in a
    /// configuration without the decimal floating point, whose rounding
    /// mode in bits 25-27 is then not supported.
    pub const ASSIGNED_EXTENDED: u32 = 0xFCFC_FF07;

    /// Whether a source may be placed in the register: no one in a bit
    /// that is not assigned, and with the extension a rounding mode
    /// that there is.
    #[must_use]
    pub const fn valid(source: u32, extension: bool) -> bool {
        if extension {
            source & !ASSIGNED_EXTENDED == 0 && !matches!(source & ROUNDING_EXTENDED, 4..=6)
        } else {
            source & !ASSIGNED == 0
        }
    }
}

/// The data-exception code of an IEEE-invalid-operation interruption.
pub const DXC_INVALID: u8 = 0x80;

/// What LOAD FPC AND SIGNAL and SET FPC AND SIGNAL make of the
/// floating-point-control register `register` with the source operand
/// `source` (z/Architecture's IEEE-exception simulation, SA22-7832-12,
/// pp. 9-32 and 9-48): "First, flags ... of the floating-point-control
/// (FPC) register at the beginning of the operation are preserved to be
/// used as signaling flags. Next, the contents of the source operand
/// are placed in the FPC register; then the flags in the FPC register
/// are set to the logical OR of the signaling flags and the source
/// flags. Finally, the conditions for simulated-IEEE-exception trap
/// action are examined": "if any signaling flag is one and the
/// corresponding source mask is also one", the instruction ends with a
/// data exception. Its code is by the leftmost such flag (Figure
/// 9-21): 83 for an invalid operation, 43 for a division by zero, 23
/// for an overflow, 13 for an underflow and 0B for an inexact result;
/// an overflow and an underflow have 2B and 1B when the inexact flag is
/// a signaling one. A flag that the source alone has is none of them,
/// and the masks that the register had do not count. The quantum flag
/// is the sixth and last, with the code 07: only a register of the
/// floating-point extension's form can have it.
///
/// Returns the register, with the code's byte as the source has it,
/// and the code of the interruption if there is one. The source's bits
/// are the caller's to check.
pub const fn signal(register: u32, source: u32) -> (u32, Option<u8>) {
    let signaling = register & (fpc::FLAGS | fpc::FLAG_QUANTUM);
    let enabled = signaling << 8 & source;
    let w = if signaling & fpc::FLAG_INEXACT != 0 {
        0x08
    } else {
        0
    };
    let code = if enabled & fpc::MASK_INVALID != 0 {
        Some(0x83)
    } else if enabled & fpc::MASK_DIVISION != 0 {
        Some(0x43)
    } else if enabled & fpc::MASK_OVERFLOW != 0 {
        Some(0x23 | w)
    } else if enabled & fpc::MASK_UNDERFLOW != 0 {
        Some(0x13 | w)
    } else if enabled & fpc::MASK_INEXACT != 0 {
        Some(0x0B)
    } else if enabled & fpc::MASK_QUANTUM != 0 {
        Some(0x07)
    } else {
        None
    };
    (source | signaling, code)
}

/// The classes of Figure 19-9.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Class {
    /// Exponent and fraction zero.
    Zero,
    /// Exponent zero, fraction not.
    Denormalized,
    /// An exponent that is neither zero nor all ones.
    Normalized,
    /// Exponent all ones, fraction zero.
    Infinity,
    /// Exponent all ones, the leftmost fraction bit one.
    QuietNan,
    /// Exponent all ones, the leftmost fraction bit zero, the fraction
    /// not zero.
    SignalingNan,
}

impl Class {
    /// A NaN of either kind.
    #[must_use]
    pub const fn is_nan(self) -> bool {
        matches!(self, Self::QuietNan | Self::SignalingNan)
    }
}

/// Whether the sign bit is one, and the class.
#[must_use]
pub const fn classify(bits: u128, format: Format) -> (bool, Class) {
    let negative = bits & format.sign() != 0;
    let exponent = bits & format.infinity();
    let fraction = bits & format.fraction();
    let class = if exponent == format.infinity() {
        if fraction == 0 {
            Class::Infinity
        } else if fraction & format.quiet_bit() != 0 {
            Class::QuietNan
        } else {
            Class::SignalingNan
        }
    } else if exponent == 0 {
        if fraction == 0 {
            Class::Zero
        } else {
            Class::Denormalized
        }
    } else {
        Class::Normalized
    };
    (negative, class)
}

/// What an instruction does beside placing its result.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Outcome<T> {
    /// What is placed; `None` when the operation is suppressed.
    pub result: Option<T>,
    /// The IEEE flags that are set to one.
    pub flags: u32,
    /// The data-exception code of the program interruption that ends
    /// the instruction, after the result is placed and the flags are
    /// set.
    pub dxc: Option<u8>,
    /// The condition code; `None` when it stays.
    pub cc: Option<u8>,
}

impl<T> Outcome<T> {
    /// A result, and nothing else.
    const fn of(result: T, cc: Option<u8>) -> Self {
        Self {
            result: Some(result),
            flags: 0,
            dxc: None,
            cc,
        }
    }

    /// Whether the result is a wrapped one, of an IEEE overflow or
    /// underflow with its mask: the data-exception codes 10, 18, 1C
    /// and 20, 28, 2C. LOAD ROUNDED has such a result in its source's
    /// format.
    #[must_use]
    pub const fn wrapped(&self) -> bool {
        matches!(self.dxc, Some(0x10 | 0x18 | 0x1C | 0x20 | 0x28 | 0x2C))
    }
}

/// The IEEE-invalid-operation condition: "if the IEEE-invalid-operation
/// mask bit in the FPC register is one, the operation is suppressed,
/// and the condition is reported as a program interruption for a data
/// exception with DXC 80 hex"; else the flag is set and the result
/// given is placed (p. 19-10).
const fn invalid<T: Copy>(control: u32, result: T, cc: Option<u8>) -> Outcome<T> {
    if control & fpc::MASK_INVALID != 0 {
        Outcome {
            result: None,
            flags: 0,
            dxc: Some(DXC_INVALID),
            cc: None,
        }
    } else {
        Outcome {
            result: Some(result),
            flags: fpc::FLAG_INVALID,
            dxc: None,
            cc,
        }
    }
}

/// "The condition code is set the same as for a comparison of the
/// second operand with zero": 0 for a zero of either sign, 1 for a
/// number less than zero, 2 for one greater, 3 for a NaN.
#[must_use]
pub const fn sign_code(bits: u128, format: Format) -> u8 {
    match classify(bits, format) {
        (_, Class::Zero) => 0,
        (_, Class::QuietNan | Class::SignalingNan) => 3,
        (true, _) => 1,
        (false, _) => 2,
    }
}

/// LOAD AND TEST (LTEBR, LTDBR, LTXBR): "the second operand is placed
/// unchanged at the first-operand location. If the second operand is
/// an SNaN, an IEEE-invalid-operation condition is recognized; if there
/// is no interruption, the result is the corresponding QNaN" (p.
/// 19-35), which "is produced by setting the leftmost fraction bit to
/// one" (p. 19-6).
#[must_use]
pub const fn load_and_test(bits: u128, format: Format, control: u32) -> Outcome<u128> {
    match classify(bits, format).1 {
        Class::SignalingNan => invalid(control, bits | format.quiet_bit(), Some(3)),
        _ => Outcome::of(bits, Some(sign_code(bits, format))),
    }
}

/// LOAD COMPLEMENT (LCEBR, LCDBR, LCXBR): "the sign bit is inverted
/// even if the operand is zero ... The sign is inverted for any
/// operand, including a QNaN or SNaN, without causing an arithmetic
/// exception" (p. 19-35). The result and the condition code.
#[must_use]
pub const fn load_complement(bits: u128, format: Format) -> (u128, u8) {
    let result = bits ^ format.sign();
    (result, sign_code(result, format))
}

/// LOAD NEGATIVE (LNEBR, LNDBR, LNXBR): "with the sign bit made one".
#[must_use]
pub const fn load_negative(bits: u128, format: Format) -> (u128, u8) {
    let result = bits | format.sign();
    (result, sign_code(result, format))
}

/// LOAD POSITIVE (LPEBR, LPDBR, LPXBR): "with the sign bit made zero".
#[must_use]
pub const fn load_positive(bits: u128, format: Format) -> (u128, u8) {
    let result = bits & !format.sign();
    (result, sign_code(result, format))
}

/// COMPARE (`signal` false) and COMPARE AND SIGNAL (true): the
/// condition code 0 for equal, 1 for the first operand low, 2 for it
/// high, 3 for unordered. "Comparison ignores the sign of zero ...
/// Infinities with like sign compare equal ... A NaN compares as
/// unordered with any other operand, ... including itself" (p. 19-8).
/// "If either or both operands are SNaNs, an IEEE-invalid-operation
/// condition is recognized", and for COMPARE AND SIGNAL "QNaN operands
/// are treated as if they were SNaNs"; without the interruption the
/// code is 3. "Numeric comparison is exact."
#[must_use]
pub const fn compare(
    first: u128,
    second: u128,
    format: Format,
    signal: bool,
    control: u32,
) -> Outcome<()> {
    let ((negative_a, a), (negative_b, b)) = (classify(first, format), classify(second, format));
    if matches!(a, Class::SignalingNan)
        || matches!(b, Class::SignalingNan)
        || signal && (a.is_nan() || b.is_nan())
    {
        return invalid(control, (), Some(3));
    }
    if a.is_nan() || b.is_nan() {
        return Outcome::of((), Some(3));
    }
    // A greater magnitude has the greater bits beside the sign, a
    // denormalized number and an infinity too.
    let (magnitude_a, magnitude_b) = (first & !format.sign(), second & !format.sign());
    let zero = magnitude_a == 0 && magnitude_b == 0;
    let cc = if zero || negative_a == negative_b && magnitude_a == magnitude_b {
        0
    } else if negative_a != negative_b {
        if negative_a { 1 } else { 2 }
    } else if (magnitude_a < magnitude_b) != negative_a {
        1
    } else {
        2
    };
    Outcome::of((), Some(cc))
}

/// TEST DATA CLASS (TCEB, TCDB, TCXB): "the class and sign of the first
/// operand are examined to select one bit from the second-operand
/// address. Condition code 0 or 1 is set according to whether the
/// selected bit is zero or one" (p. 19-46). The bits 20-31 of the
/// address are, for a plus and a minus sign: zero 20 and 21, a
/// normalized number 22 and 23, a denormalized one 24 and 25, an
/// infinity 26 and 27, a quiet NaN 28 and 29, a signaling one 30 and 31
/// (Figure 19-28).
#[must_use]
pub const fn test_data_class(bits: u128, format: Format, address: u32) -> u8 {
    let (negative, class) = classify(bits, format);
    let plus = match class {
        Class::Zero => 0x800,
        Class::Normalized => 0x200,
        Class::Denormalized => 0x080,
        Class::Infinity => 0x020,
        Class::QuietNan => 0x008,
        Class::SignalingNan => 0x002,
    };
    (address & (plus >> negative as u32) != 0) as u8
}

/// LOAD LENGTHENED (LDEBR, LXDBR, LXEBR and their forms with storage):
/// "the exponent of the second operand is converted to the
/// corresponding exponent in the result format, and the fraction is
/// extended by appending zeros on the right. If the second operand is
/// an infinity, the result is an infinity of the same sign. If the
/// second operand is an SNaN, an IEEE-invalid-operation condition is
/// recognized; if there is no interruption, the result is the
/// corresponding QNaN with the fraction extended" (p. 19-38). "When a
/// denormalized number is converted to a wider format, the biased
/// exponent of the source operand is treated as if it had the value
/// one. The result is normalized" (p. 19-7). It is exact; the
/// condition code stays.
#[must_use]
pub const fn load_lengthened(bits: u128, from: Format, to: Format, control: u32) -> Outcome<u128> {
    let (negative, class) = classify(bits, from);
    let sign = if negative { to.sign() } else { 0 };
    let widen = to.fraction_bits() - from.fraction_bits();
    let fraction = (bits & from.fraction()) << widen;
    match class {
        Class::Zero => Outcome::of(sign, None),
        Class::Infinity => Outcome::of(sign | to.infinity(), None),
        Class::QuietNan => Outcome::of(sign | to.infinity() | fraction, None),
        Class::SignalingNan => invalid(
            control,
            sign | to.infinity() | fraction | to.quiet_bit(),
            None,
        ),
        Class::Normalized => {
            let exponent = ((bits & from.infinity()) >> from.fraction_bits()) as i32;
            let biased = (exponent - from.bias() + to.bias()) as u128;
            Outcome::of(sign | biased << to.fraction_bits() | fraction, None)
        }
        Class::Denormalized => {
            // The fraction's leading one becomes the unit bit.
            let places = to.fraction_bits() + 1 - (128 - fraction.leading_zeros());
            let biased = (1 - from.bias() - places as i32 + to.bias()) as u128;
            Outcome::of(
                sign | biased << to.fraction_bits() | (fraction << places) & to.fraction(),
                None,
            )
        }
    }
}

#[cfg(test)]
mod tests {
    use super::Format::{Extended, Long, Short};
    use super::*;

    /// The numbers of the tests, by format: -inf, -1.5, a negative
    /// denormalized number, -0, +0, the least number, 1, the greatest,
    /// +inf, a quiet NaN, a negative one with a payload, a signaling
    /// NaN.
    fn numbers(format: Format) -> [u128; 12] {
        match format {
            Short => [
                0xFF80_0000,
                0xBFC0_0000,
                0x8040_0000,
                0x8000_0000,
                0,
                1,
                0x3F80_0000,
                0x7F7F_FFFF,
                0x7F80_0000,
                0x7FC0_0000,
                0xFFC1_2345,
                0x7F81_2345,
            ],
            Long => [
                0xFFF0_0000_0000_0000,
                0xBFF8_0000_0000_0000,
                0x8008_0000_0000_0000,
                0x8000_0000_0000_0000,
                0,
                1,
                0x3FF0_0000_0000_0000,
                0x7FEF_FFFF_FFFF_FFFF,
                0x7FF0_0000_0000_0000,
                0x7FF8_0000_0000_0000,
                0xFFF8_1234_5678_9ABC,
                0x7FF4_0000_0000_0000,
            ],
            Extended => [
                0xFFFF << 112,
                0xBFFF_8000 << 96,
                0x8000_8000 << 96,
                0x8000 << 112,
                0,
                1,
                0x3FFF << 112,
                (0x7FFE << 112) | ((1 << 112) - 1),
                0x7FFF << 112,
                0x7FFF_8000 << 96,
                (0xFFFF_8123_4567_89AB << 64) | 0xCDEF_0123_4567_89AB,
                0x7FFF_4000 << 96,
            ],
        }
    }

    const CLASSES: [(bool, Class); 12] = [
        (true, Class::Infinity),
        (true, Class::Normalized),
        (true, Class::Denormalized),
        (true, Class::Zero),
        (false, Class::Zero),
        (false, Class::Denormalized),
        (false, Class::Normalized),
        (false, Class::Normalized),
        (false, Class::Infinity),
        (false, Class::QuietNan),
        (true, Class::QuietNan),
        (false, Class::SignalingNan),
    ];

    #[test]
    fn the_register_and_a_signal() {
        // No signaling flag: the source.
        for source in [0, 0xF800_0000, 0x00F8_0000, 0xF8F8_FF03, 0x8080_5501] {
            assert_eq!(signal(0, source), (source, None));
            assert_eq!(signal(0xF800_AA02, source), (source, None));
        }
        // Signaling flags without their masks in the source: ORed, and
        // the rest the source's. The masks of before do not count, and
        // a flag of the source's own with its mask is no signal.
        assert_eq!(signal(0x00F8_0000, 0), (0x00F8_0000, None));
        assert_eq!(signal(0x0080_0000, 0x0040_AA01), (0x00C0_AA01, None));
        assert_eq!(signal(0xF828_5503, 0), (0x0028_0000, None));
        assert_eq!(signal(0xF828_5503, 0x0040_AA01), (0x0068_AA01, None));
        assert_eq!(signal(0x0040_0000, 0x8080_0000), (0x80C0_0000, None));
        assert_eq!(signal(0x0008_0000, 0x3000_0000), (0x3008_0000, None));
        // One signaling flag with its mask: the code; the register has
        // the source's masks, mode and code, and the flags ORed.
        for (bit, code) in [(0, 0x83), (1, 0x43), (2, 0x23), (3, 0x13), (4, 0x0B)] {
            let (flag, mask) = (0x0080_0000 >> bit, 0x8000_0000u32 >> bit);
            assert_eq!(signal(flag, mask), (mask | flag, Some(code)));
            assert_eq!(
                signal(flag, mask | 0x5502),
                (mask | flag | 0x5502, Some(code))
            );
            assert_eq!(signal(flag, 0xF800_0000), (0xF800_0000 | flag, Some(code)));
            assert_eq!(signal(0xF800_0000 | flag, mask), (mask | flag, Some(code)));
            // The mask of another flag alone.
            let other = 0x8000_0000u32 >> ((bit + 1) % 5);
            assert_eq!(signal(flag, other), (other | flag, None));
        }
        // More than one: the leftmost.
        for (masks, code) in [
            (0xF800_0000u32, 0x83),
            (0x7800_0000, 0x43),
            (0x3800_0000, 0x2B),
            (0x1800_0000, 0x1B),
            (0x0800_0000, 0x0B),
            (0x4800_0000, 0x43),
            (0x3000_0000, 0x2B),
        ] {
            assert_eq!(
                signal(0x00F8_0000, masks),
                (masks | 0x00F8_0000, Some(code))
            );
        }
        // An overflow and an underflow with the signaling inexact flag,
        // whatever its mask is; the source's inexact flag is not it.
        assert_eq!(signal(0x0030_0000, 0x3000_0000).1, Some(0x23));
        assert_eq!(signal(0x0028_0000, 0x2000_0000).1, Some(0x2B));
        assert_eq!(signal(0x0020_0000, 0x2800_0000).1, Some(0x23));
        assert_eq!(signal(0x0020_0000, 0x2008_0000), (0x2028_0000, Some(0x23)));
        assert_eq!(signal(0x0018_0000, 0x1000_0000).1, Some(0x1B));
        assert_eq!(signal(0x0010_0000, 0x1800_0000).1, Some(0x13));
        assert_eq!(signal(0x0010_0000, 0x1008_0000), (0x1018_0000, Some(0x13)));
        assert_eq!(signal(0x00C8_0000, 0x4800_0000).1, Some(0x43));
    }

    #[test]
    fn the_classes_of_the_three_formats() {
        for format in [Short, Long, Extended] {
            for (bits, class) in numbers(format).into_iter().zip(CLASSES) {
                assert_eq!(classify(bits, format), class, "{format:?} {bits:X}");
            }
        }
        assert_eq!(Short.default_nan(), 0x7FC0_0000);
        assert_eq!(Long.default_nan(), 0x7FF8_0000_0000_0000);
        assert_eq!(Extended.default_nan(), 0x7FFF_8000 << 96);
        // A signaling NaN's fraction may be its last bit alone.
        assert_eq!(classify(0xFF80_0001, Short), (true, Class::SignalingNan));
        assert_eq!(
            classify((0x7FFF << 112) | 1, Extended),
            (false, Class::SignalingNan)
        );
    }

    #[test]
    fn load_and_test_and_the_signs() {
        for format in [Short, Long, Extended] {
            let n = numbers(format);
            let codes = [1, 1, 1, 0, 0, 2, 2, 2, 2, 3, 3];
            for (bits, cc) in n.into_iter().zip(codes) {
                let o = load_and_test(bits, format, 0);
                assert_eq!(
                    (o.result, o.flags, o.dxc, o.cc),
                    (Some(bits), 0, None, Some(cc))
                );
                // The masks change nothing for these.
                assert_eq!(load_and_test(bits, format, 0xF800_0000), o);
            }
            // A signaling NaN: the quiet one with its sign and payload,
            // the flag, the code 3; or the interruption, and nothing.
            let snan = n[11];
            let o = load_and_test(snan, format, fpc::MASK_OVERFLOW | 3);
            assert_eq!(o.result, Some(snan | format.quiet_bit()));
            assert_eq!((o.flags, o.dxc, o.cc), (fpc::FLAG_INVALID, None, Some(3)));
            let o = load_and_test(snan | format.sign(), format, fpc::MASK_INVALID);
            assert_eq!(
                (o.result, o.flags, o.dxc, o.cc),
                (None, 0, Some(0x80), None)
            );
            // The signs: only the sign bit, of every class, and the code
            // of the result.
            for bits in n {
                let s = format.sign();
                assert_eq!(load_complement(bits, format).0, bits ^ s);
                assert_eq!(load_negative(bits, format).0, bits | s);
                assert_eq!(load_positive(bits, format).0, bits & !s);
            }
            assert_eq!(load_negative(n[4], format), (n[3], 0));
            assert_eq!(load_complement(n[3], format), (n[4], 0));
            assert_eq!(load_complement(n[1], format).1, 2);
            assert_eq!(load_complement(n[8], format).1, 1);
            assert_eq!(load_negative(n[6], format).1, 1);
            assert_eq!(load_positive(n[0], format).1, 2);
            assert_eq!(load_positive(n[10], format).1, 3);
            assert_eq!(load_negative(n[11], format).1, 3);
        }
    }

    #[test]
    fn comparison() {
        for format in [Short, Long, Extended] {
            let n = numbers(format);
            // The first nine are in ascending order, the two zeros
            // equal.
            for i in 0..9 {
                for j in 0..9 {
                    let expected = if i == j || (i, j) == (3, 4) || (i, j) == (4, 3) {
                        0
                    } else if i < j {
                        1
                    } else {
                        2
                    };
                    for signal in [false, true] {
                        for control in [0, 0xF800_0003] {
                            let o = compare(n[i], n[j], format, signal, control);
                            assert_eq!(
                                (o.result, o.flags, o.dxc, o.cc),
                                (Some(()), 0, None, Some(expected)),
                                "{format:?} {i} {j}"
                            );
                        }
                    }
                }
            }
            for i in 0..12 {
                for (q, s) in [(9, 11), (10, 11)] {
                    // A quiet NaN: unordered, and nothing else for
                    // COMPARE; the condition for COMPARE AND SIGNAL.
                    for (a, b) in [(n[i], n[q]), (n[q], n[i])] {
                        if i == s {
                            continue;
                        }
                        let o = compare(a, b, format, false, fpc::MASK_INVALID);
                        assert_eq!((o.flags, o.dxc, o.cc), (0, None, Some(3)));
                        let o = compare(a, b, format, true, 0);
                        assert_eq!((o.flags, o.dxc, o.cc), (fpc::FLAG_INVALID, None, Some(3)));
                        let o = compare(a, b, format, true, fpc::MASK_INVALID);
                        assert_eq!(
                            (o.result, o.flags, o.dxc, o.cc),
                            (None, 0, Some(0x80), None)
                        );
                    }
                    // A signaling NaN: the condition for both.
                    for (a, b) in [(n[i], n[s]), (n[s], n[i])] {
                        for signal in [false, true] {
                            let o = compare(a, b, format, signal, 0);
                            assert_eq!((o.flags, o.dxc, o.cc), (fpc::FLAG_INVALID, None, Some(3)));
                            let o = compare(a, b, format, signal, fpc::MASK_INVALID);
                            assert_eq!((o.result, o.dxc, o.cc), (None, Some(0x80), None));
                        }
                    }
                }
            }
            // Numbers that differ in the last bit, of both signs.
            let (one, more) = (n[6], n[6] + 1);
            assert_eq!(compare(one, more, format, false, 0).cc, Some(1));
            assert_eq!(compare(more, one, format, false, 0).cc, Some(2));
            let s = format.sign();
            assert_eq!(compare(one | s, more | s, format, false, 0).cc, Some(2));
            assert_eq!(compare(more | s, one | s, format, false, 0).cc, Some(1));
            assert_eq!(compare(more | s, more | s, format, true, 0).cc, Some(0));
        }
    }

    #[test]
    fn the_data_classes() {
        for format in [Short, Long, Extended] {
            let n = numbers(format);
            // The bit of each number's class and sign.
            let bits = [
                0x010, 0x100, 0x040, 0x400, 0x800, 0x080, 0x200, 0x200, 0x020, 0x008, 0x004, 0x002,
            ];
            for (value, own) in n.into_iter().zip(bits) {
                for bit in 0..12 {
                    let mask = 1 << bit;
                    assert_eq!(
                        test_data_class(value, format, mask),
                        u8::from(mask == own),
                        "{format:?} {value:X} {mask:03X}"
                    );
                }
                assert_eq!(test_data_class(value, format, 0xFFF), 1);
                assert_eq!(test_data_class(value, format, 0), 0);
                // The bits to the left of the twelve are ignored.
                assert_eq!(test_data_class(value, format, 0xFFFF_F000), 0);
                assert_eq!(test_data_class(value, format, 0xFFFF_F000 | own), 1);
            }
            // The negative signaling NaN has the last bit.
            assert_eq!(test_data_class(n[11] | format.sign(), format, 0x001), 1);
        }
    }

    #[test]
    fn lengthening() {
        let l = |bits: u128, from, to| {
            let o = load_lengthened(bits, from, to, 0);
            assert_eq!((o.flags, o.dxc, o.cc), (0, None, None), "{bits:X}");
            o.result.unwrap()
        };
        // Short to long: 1, -1.5, the greatest, the zeros, the
        // infinities.
        assert_eq!(l(0x3F80_0000, Short, Long), 0x3FF0_0000_0000_0000);
        assert_eq!(l(0xBFC0_0000, Short, Long), 0xBFF8_0000_0000_0000);
        assert_eq!(l(0x7F7F_FFFF, Short, Long), 0x47EF_FFFF_E000_0000);
        assert_eq!(l(0x0080_0000, Short, Long), 0x3810_0000_0000_0000);
        assert_eq!(l(0, Short, Long), 0);
        assert_eq!(l(0x8000_0000, Short, Long), 0x8000_0000_0000_0000);
        assert_eq!(l(0xFF80_0000, Short, Long), 0xFFF0_0000_0000_0000);
        // Denormalized numbers are normalized: 2^-149, and -2^-127.
        assert_eq!(l(1, Short, Long), 0x36A0_0000_0000_0000);
        assert_eq!(l(0x8040_0000, Short, Long), 0xB800_0000_0000_0000);
        assert_eq!(l(0x007F_FFFF, Short, Long), 0x380F_FFFF_C000_0000);
        // A quiet NaN keeps its sign and its payload, on the left.
        assert_eq!(l(0xFFC1_2345, Short, Long), 0xFFF8_2468_A000_0000);
        // Long to extended, and short to extended.
        assert_eq!(l(0x3FF0_0000_0000_0000, Long, Extended), 0x3FFF << 112);
        assert_eq!(
            l(0x7FEF_FFFF_FFFF_FFFF, Long, Extended),
            (0x43FE_FFFF_FFFF_FFFF << 64) | (0xF << 60)
        );
        assert_eq!(l(1, Long, Extended), 0x3BCD << 112);
        assert_eq!(l(0x8008_0000_0000_0000, Long, Extended), 0xBC00 << 112);
        assert_eq!(l(0x0010_0000_0000_0000, Long, Extended), 0x3C01 << 112);
        assert_eq!(
            l(0xFFF8_1234_5678_9ABC, Long, Extended),
            (0xFFFF_8123_4567_89AB << 64) | (0xC << 60)
        );
        assert_eq!(l(0xBFC0_0000, Short, Extended), 0xBFFF_8000 << 96);
        assert_eq!(l(1, Short, Extended), 0x3F6A << 112);
        assert_eq!(l(0x7F80_0000, Short, Extended), 0x7FFF << 112);
        // A signaling NaN: the quiet one with the fraction extended and
        // the flag, or the interruption.
        let o = load_lengthened(0x7F81_2345, Short, Long, fpc::MASK_INEXACT);
        assert_eq!(o.result, Some(0x7FF8_2468_A000_0000));
        assert_eq!((o.flags, o.dxc, o.cc), (fpc::FLAG_INVALID, None, None));
        let o = load_lengthened(0xFFF0_0000_0000_0001, Long, Extended, 0);
        assert_eq!(o.result, Some((0xFFFF_8000 << 96) | (1 << 60)));
        let o = load_lengthened(0x7F81_2345, Short, Extended, fpc::MASK_INVALID);
        assert_eq!(
            (o.result, o.flags, o.dxc, o.cc),
            (None, 0, Some(0x80), None)
        );
    }
}
