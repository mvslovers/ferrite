//! The meaning of the instructions of extended-translation facility 2
//! that deal with packed decimal numbers (D101): PACK ASCII and PACK
//! UNICODE, UNPACK ASCII and UNPACK UNICODE, and TEST DECIMAL. Functions
//! of the operands' bytes, without a CPU type: the CPU of a family
//! fetches the operands, checks the lengths the instruction allows and
//! stores the result.
//!
//! A packed number of 16 bytes has 31 digits and, in the rightmost four
//! bits, its sign. The digits are not checked for valid codes by the
//! conversions.
//!
//! Source: SA22-7201-08 (ESA/390 Principles of Operation), pp. 7-101 to
//! 7-103 (PKA, PKU), 7-139 to 7-141 (UNPKA, UNPKU) and 8-14 (TP).

/// The sign that PACK ASCII and PACK UNICODE give their result: plus.
const PLUS: u8 = 0xC;

/// The digits of a packed number of 16 bytes.
const DIGITS: usize = 31;

/// The packed number of the digits that `digits` yields from the right:
/// the first is the last digit, next to the sign. Digits beyond the 31
/// that the result holds are ignored, and where the source ends the
/// result is extended on the left with zeros.
fn pack(digits: impl Iterator<Item = u8>) -> [u8; 16] {
    let mut result = [0u8; 16];
    result[15] = PLUS;
    for (i, digit) in digits.take(DIGITS).enumerate() {
        // The half bytes from the right: 0 is the sign.
        let half = i + 1;
        result[15 - half / 2] |= if half % 2 == 1 { digit << 4 } else { digit };
    }
    result
}

/// The digit of a packed number of 16 bytes that is `i` places from its
/// last; zero beyond its 31 digits.
const fn digit(packed: &[u8; 16], i: usize) -> u8 {
    if i >= DIGITS {
        return 0;
    }
    let half = i + 1;
    let byte = packed[15 - half / 2];
    if half % 2 == 1 { byte >> 4 } else { byte & 0xF }
}

/// The condition code for the sign of a number that is unpacked: 0 for
/// plus (1010, 1100, 1110, 1111), 1 for minus (1011, 1101), 3 for a code
/// that is no sign.
const fn sign_code(packed: &[u8; 16]) -> u8 {
    match packed[15] & 0xF {
        0xA | 0xC | 0xE | 0xF => 0,
        0xB | 0xD => 1,
        _ => 3,
    }
}

/// PACK ASCII: the rightmost four bits of each byte of `source` are a
/// digit, its leftmost four are ignored; the result is the positive
/// packed number of them. `source` has at most 32 bytes, and of 32 the
/// leftmost is ignored (p. 7-101).
pub fn pack_ascii(source: &[u8]) -> [u8; 16] {
    pack(source.iter().rev().map(|b| b & 0xF))
}

/// PACK UNICODE: as [`pack_ascii`] for characters of two bytes, whose
/// rightmost four bits are a digit and whose other twelve are ignored.
/// `source` has at most 32 characters (p. 7-102).
pub fn pack_unicode(source: &[u8]) -> [u8; 16] {
    pack(source.as_chunks::<2>().0.iter().rev().map(|c| c[1] & 0xF))
}

/// UNPACK ASCII: the digits of `packed` become the bytes of `result`,
/// each extended on the left with 0011, the last digit rightmost. A
/// result too short for the 31 digits leaves out the leftmost, and a
/// result of 32 bytes begins with a zero digit. The sign is not
/// transferred; the return value is the condition code for it (p. 7-139).
pub fn unpack_ascii(packed: &[u8; 16], result: &mut [u8]) -> u8 {
    for (i, byte) in result.iter_mut().rev().enumerate() {
        *byte = 0x30 | digit(packed, i);
    }
    sign_code(packed)
}

/// UNPACK UNICODE: as [`unpack_ascii`] for characters of two bytes, each
/// digit extended on the left with X'003'. `result` is a whole number
/// of characters (p. 7-140).
pub fn unpack_unicode(packed: &[u8; 16], result: &mut [u8]) -> u8 {
    for (i, character) in result.as_chunks_mut::<2>().0.iter_mut().rev().enumerate() {
        *character = [0, 0x30 | digit(packed, i)];
    }
    sign_code(packed)
}

/// TEST DECIMAL: the condition code for a packed operand of 1 to 16
/// bytes. 0: all digit codes and the sign are valid; 1: the sign is
/// invalid; 2: at least one digit code is invalid; 3: both. A digit is
/// valid from 0 to 9, a sign from 1010 to 1111 (p. 8-14).
pub fn test_decimal(operand: &[u8]) -> u8 {
    let Some((last, others)) = operand.split_last() else {
        return 0;
    };
    let sign_invalid = last & 0xF < 0xA;
    let digit_invalid = last >> 4 > 9 || others.iter().any(|b| b >> 4 > 9 || b & 0xF > 9);
    u8::from(digit_invalid) << 1 | u8::from(sign_invalid)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ascii_digits_are_packed_with_a_plus_sign() {
        // "12345": zeros on the left, the sign C on the right.
        let mut expect = [0u8; 16];
        expect[13..].copy_from_slice(&[0x12, 0x34, 0x5C]);
        assert_eq!(pack_ascii(b"12345"), expect);
        // The leftmost four bits of a byte are ignored, and the digits
        // are not checked: X'FA' gives the digit A.
        expect[13..].copy_from_slice(&[0x00, 0x7A, 0x9C]);
        assert_eq!(pack_ascii(&[0xC7, 0xFA, 0x09]), expect);
        // One byte: one digit.
        expect[13..].copy_from_slice(&[0x00, 0x00, 0x8C]);
        assert_eq!(pack_ascii(b"8"), expect);
        // 31 bytes fill the result; of 32 the leftmost is ignored.
        let source: Vec<u8> = (0..32).map(|i| 0x30 | (i % 10) as u8).collect();
        let full = pack_ascii(&source[1..]);
        assert_eq!(full[0], 0x12);
        assert_eq!(full[15], 0x1C);
        assert_eq!(pack_ascii(&source), full);
        let mut other = source.clone();
        other[0] = 0x39;
        assert_eq!(pack_ascii(&other), full);
        other[1] = 0x39;
        assert_eq!(pack_ascii(&other)[0], 0x92);
    }

    #[test]
    fn unicode_digits_are_packed_from_their_last_four_bits() {
        let mut expect = [0u8; 16];
        expect[14..].copy_from_slice(&[0x12, 0x3C]);
        assert_eq!(pack_unicode(&[0x00, 0x31, 0x00, 0x32, 0x00, 0x33]), expect);
        // The other twelve bits of a character are ignored.
        assert_eq!(pack_unicode(&[0xFF, 0xF1, 0x12, 0x02, 0xAB, 0xC3]), expect);
        // 32 characters: the leftmost is ignored.
        let mut source = Vec::new();
        for i in 0..32u8 {
            source.extend([0x00, 0x30 | (i % 10)]);
        }
        let full = pack_unicode(&source[2..]);
        assert_eq!((full[0], full[15]), (0x12, 0x1C));
        assert_eq!(pack_unicode(&source), full);
        source[1] = 0x39;
        assert_eq!(pack_unicode(&source), full);
    }

    /// The packed number 1234567890123456789012345678901 with a sign.
    fn number(sign: u8) -> [u8; 16] {
        let mut packed = [0u8; 16];
        for (i, byte) in packed.iter_mut().enumerate() {
            let d = |k: usize| ((k % 10 + 1) % 10) as u8;
            *byte = d(2 * i) << 4 | d(2 * i + 1);
        }
        packed[15] = packed[15] & 0xF0 | sign;
        packed
    }

    #[test]
    fn a_packed_number_is_unpacked_to_ascii() {
        let packed = number(0xC);
        let mut all = [0u8; 31];
        assert_eq!(unpack_ascii(&packed, &mut all), 0);
        assert_eq!(&all, b"1234567890123456789012345678901");
        // A result of 32 bytes begins with a zero.
        let mut longest = [0xFFu8; 32];
        unpack_ascii(&packed, &mut longest);
        assert_eq!(&longest, b"01234567890123456789012345678901");
        // A short result has the rightmost digits.
        let mut short = [0u8; 3];
        unpack_ascii(&packed, &mut short);
        assert_eq!(&short, b"901");
        let mut one = [0u8; 1];
        unpack_ascii(&packed, &mut one);
        assert_eq!(&one, b"1");
        // The digits are not checked: A becomes X'3A'.
        let mut odd = [0u8; 16];
        odd[15] = 0xAC;
        odd[14] = 0xBF;
        let mut out = [0u8; 3];
        unpack_ascii(&odd, &mut out);
        assert_eq!(out, [0x3B, 0x3F, 0x3A]);
    }

    #[test]
    fn the_sign_of_an_unpacked_number_is_the_condition_code() {
        let mut out = [0u8; 4];
        for (sign, cc) in [
            (0xA, 0),
            (0xB, 1),
            (0xC, 0),
            (0xD, 1),
            (0xE, 0),
            (0xF, 0),
            (0x0, 3),
            (0x9, 3),
        ] {
            assert_eq!(unpack_ascii(&number(sign), &mut out), cc, "sign {sign:X}");
            assert_eq!(unpack_unicode(&number(sign), &mut out), cc, "sign {sign:X}");
        }
    }

    #[test]
    fn a_packed_number_is_unpacked_to_unicode() {
        let packed = number(0xD);
        let mut out = [0xFFu8; 6];
        assert_eq!(unpack_unicode(&packed, &mut out), 1);
        assert_eq!(out, [0x00, 0x39, 0x00, 0x30, 0x00, 0x31]);
        // 32 characters: the leftmost is a zero digit.
        let mut longest = [0xFFu8; 64];
        unpack_unicode(&packed, &mut longest);
        assert_eq!(longest[..4], [0x00, 0x30, 0x00, 0x31]);
        assert_eq!(longest[62..], [0x00, 0x31]);
        // 31 characters: all digits.
        let mut all = [0xFFu8; 62];
        unpack_unicode(&packed, &mut all);
        assert_eq!(all[..4], [0x00, 0x31, 0x00, 0x32]);
    }

    #[test]
    fn a_packed_operand_is_tested_for_digits_and_sign() {
        assert_eq!(test_decimal(&[0x12, 0x3C]), 0);
        assert_eq!(test_decimal(&[0x99, 0x9F]), 0);
        assert_eq!(test_decimal(&[0x0A]), 0);
        // The sign is no sign.
        assert_eq!(test_decimal(&[0x12, 0x39]), 1);
        assert_eq!(test_decimal(&[0x00]), 1);
        // A digit is no digit: in the last byte, in the left or the
        // right half of another.
        assert_eq!(test_decimal(&[0x12, 0xAC]), 2);
        assert_eq!(test_decimal(&[0xA2, 0x3C]), 2);
        assert_eq!(test_decimal(&[0x1F, 0x3C]), 2);
        // Both.
        assert_eq!(test_decimal(&[0x1F, 0x35]), 3);
        assert_eq!(test_decimal(&[0xF0]), 3);
        // Sixteen bytes.
        let mut long = [0x99u8; 16];
        long[15] = 0x9C;
        assert_eq!(test_decimal(&long), 0);
        long[0] = 0x9A;
        assert_eq!(test_decimal(&long), 2);
    }
}
