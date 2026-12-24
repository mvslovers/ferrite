//! The floating-point-support instructions that work on a number's sign
//! (z/Architecture's floating-point-support sign-handling facility,
//! SA22-7832-12, pp. 9-30 to 9-34): what an instruction means, as a
//! function of its operands as they are in a register, without the
//! CPU's type.
//!
//! The four are radix independent: "Since the sign is in the same bit
//! position (the leftmost bit) in all widths for all radixes", they
//! serve hexadecimal, binary and decimal floating-point numbers alike
//! (p. 9-30). An operand is the 64 bits of a floating-point register.

/// The sign bit of a floating-point number, bit 0.
const SIGN: u64 = 1 << 63;

/// LOAD POSITIVE (LPDFR): "The second operand is placed at the
/// first-operand location with the sign bit set to zero" (p. 9-34).
pub const fn load_positive(second: u64) -> u64 {
    second & !SIGN
}

/// LOAD NEGATIVE (LNDFR): the second operand "with the sign bit set to
/// one" (p. 9-34).
pub const fn load_negative(second: u64) -> u64 {
    second | SIGN
}

/// LOAD COMPLEMENT (LCDFR): the second operand "with the sign bit
/// inverted" (p. 9-31).
pub const fn load_complement(second: u64) -> u64 {
    second ^ SIGN
}

/// COPY SIGN (CPSDR): "The second operand is placed at the
/// first-operand location with the sign bit set to the sign of the
/// third operand. ... The sign bit of the second operand and bits 1-63
/// of the third operand are ignored" (p. 9-30).
pub const fn copy_sign(second: u64, third: u64) -> u64 {
    (second & !SIGN) | (third & SIGN)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A number, its negative, the zeros, all ones, and a pattern that
    /// is a NaN of the binary floating point.
    const NUMBERS: [u64; 6] = [
        0x4212_3456_789A_BCDE,
        0xC212_3456_789A_BCDE,
        0,
        0x8000_0000_0000_0000,
        0xFFFF_FFFF_FFFF_FFFF,
        0x7FF8_0000_0000_0001,
    ];

    #[test]
    fn the_sign_is_set_to_zero_to_one_or_inverted() {
        for n in NUMBERS {
            let rest = n & 0x7FFF_FFFF_FFFF_FFFF;
            assert_eq!(load_positive(n), rest, "{n:016X}");
            assert_eq!(load_negative(n), rest | 0x8000_0000_0000_0000, "{n:016X}");
            assert_eq!(load_complement(n) & 0x7FFF_FFFF_FFFF_FFFF, rest);
            assert_ne!(load_complement(n) >> 63, n >> 63, "{n:016X}");
            assert_eq!(load_complement(load_complement(n)), n);
        }
        // As the oracle has them.
        assert_eq!(load_positive(0xC212_3456_789A_BCDE), 0x4212_3456_789A_BCDE);
        assert_eq!(load_negative(0), 0x8000_0000_0000_0000);
        assert_eq!(
            load_complement(0xFFFF_FFFF_FFFF_FFFF),
            0x7FFF_FFFF_FFFF_FFFF
        );
        assert_eq!(load_negative(0x7FF8_0000_0000_0001), 0xFFF8_0000_0000_0001);
    }

    #[test]
    fn copy_sign_takes_the_sign_of_the_third_and_the_rest_of_the_second() {
        for second in NUMBERS {
            for third in NUMBERS {
                let result = copy_sign(second, third);
                assert_eq!(result >> 63, third >> 63, "{second:016X} {third:016X}");
                assert_eq!(
                    result & 0x7FFF_FFFF_FFFF_FFFF,
                    second & 0x7FFF_FFFF_FFFF_FFFF,
                    "{second:016X} {third:016X}"
                );
            }
        }
        assert_eq!(
            copy_sign(0x4212_3456_789A_BCDE, 0x8000_0000_0000_0000),
            0xC212_3456_789A_BCDE
        );
        assert_eq!(
            copy_sign(0xFFFF_FFFF_FFFF_FFFF, 0x7FF8_0000_0000_0001),
            0x7FFF_FFFF_FFFF_FFFF
        );
    }
}
