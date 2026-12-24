//! Multiplication in GF(2^128) for the message-security-assist extension
//! 4: GHASH's of KIMD (the code 65) and XTS's of KM and PCC, with the
//! field polynomial x^128 + x^7 + x^2 + x + 1 of both.
//!
//! The manual has "The XTS multiplication operation is the same as the
//! GCM (Galois/counter mode) multiplication operation" and refers to NIST
//! SP 800-38D for it (SA22-7832-12, Reference [17.]); it says nothing of
//! how an element lies in its 16 bytes. GHASH has SP 800-38D's order: the
//! leftmost bit of the leftmost byte is the coefficient of x^0
//! ([`gcm_multiply`]). XTS has the order that the oracle has, IEEE 1619's:
//! the 16 bytes are a little-endian integer whose bit n is the
//! coefficient of x^n, so that "the value of 2" is 01 00 .. 00 times x and
//! a doubling is a shift to the left with the carry into the next byte
//! and X'87' into the first ([`xts_multiply`], [`xts_double`]; a model
//! choice, N23). Both are one field; the two orders are each other's
//! reflection.

/// The product of `x` and `y` in GCM's order (SP 800-38D, Algorithm 1).
pub fn gcm_multiply(x: [u8; 16], y: [u8; 16]) -> [u8; 16] {
    let x = u128::from_be_bytes(x);
    let mut v = u128::from_be_bytes(y);
    let mut z = 0u128;
    for i in 0..128 {
        if x >> (127 - i) & 1 != 0 {
            z ^= v;
        }
        v = if v & 1 != 0 {
            v >> 1 ^ 0xE1 << 120
        } else {
            v >> 1
        };
    }
    z.to_be_bytes()
}

/// The product of `x` and `y` in XTS's order.
pub fn xts_multiply(x: [u8; 16], y: [u8; 16]) -> [u8; 16] {
    let x = u128::from_le_bytes(x);
    let mut v = u128::from_le_bytes(y);
    let mut z = 0u128;
    for i in 0..128 {
        if x >> i & 1 != 0 {
            z ^= v;
        }
        v = double(v);
    }
    z.to_le_bytes()
}

/// An element in XTS's order times x.
const fn double(v: u128) -> u128 {
    v << 1 ^ if v >> 127 != 0 { 0x87 } else { 0 }
}

/// `x` times the value of 2, in XTS's order.
pub fn xts_double(x: [u8; 16]) -> [u8; 16] {
    double(u128::from_le_bytes(x)).to_le_bytes()
}

/// The value of 2 raised to the power `e`, in XTS's order.
pub fn xts_power(e: u128) -> [u8; 16] {
    let mut r = 1u128.to_le_bytes();
    for i in (0..128).rev() {
        r = xts_multiply(r, r);
        if e >> i & 1 != 0 {
            r = xts_double(r);
        }
    }
    r
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hex16(s: &str) -> [u8; 16] {
        let s: Vec<char> = s.chars().filter(|c| !c.is_whitespace()).collect();
        core::array::from_fn(|i| {
            u8::from_str_radix(&s[2 * i..2 * i + 2].iter().collect::<String>(), 16).unwrap()
        })
    }

    #[test]
    fn gcm_test_case_2() {
        // GHASH of GCM's test case 2: H = AES(0, 0), the ciphertext block
        // and the length block (SP 800-38D's order).
        let h = hex16("66E94BD4EF8A2C3B884CFA59CA342B2E");
        let c = hex16("0388DACE60B6A392F328C2B971B2FE78");
        let l = hex16("00000000000000000000000000000080");
        let mut y = gcm_multiply(c, h);
        for (a, b) in y.iter_mut().zip(l) {
            *a ^= b;
        }
        y = gcm_multiply(y, h);
        assert_eq!(y, hex16("F38CBB1AD69223DCC3457AE5B6B0F885"));
        // The one is 80 00 .. 00, x is 40 00 .. 00.
        let one = hex16("80000000000000000000000000000000");
        let x = hex16("40000000000000000000000000000000");
        assert_eq!(gcm_multiply(one, h), h);
        assert_eq!(gcm_multiply(x, one), x);
    }

    #[test]
    fn xts_order() {
        // The oracle's answers: AES(0, 0) times 2; 01 00 .. times 2^4;
        // the carry into the next byte and the reduction; 2 to the power
        // 2^128 - 1 is one.
        let t = hex16("66E94BD4EF8A2C3B884CFA59CA342B2E");
        assert_eq!(xts_double(t), hex16("CCD297A8DF1559761099F4B39469565C"));
        assert_eq!(
            xts_multiply(hex16("01000000000000000000000000000000"), xts_power(4)),
            hex16("10000000000000000000000000000000")
        );
        assert_eq!(
            xts_double(hex16("80000000000000000000000000000000")),
            hex16("00010000000000000000000000000000")
        );
        assert_eq!(
            xts_double(hex16("00000000000000000000000000000080")),
            hex16("87000000000000000000000000000000")
        );
        assert_eq!(xts_power(u128::MAX), 1u128.to_le_bytes());
        assert_eq!(xts_power(0), 1u128.to_le_bytes());
        assert_eq!(xts_power(1), 2u128.to_le_bytes());
        assert_eq!(
            xts_multiply(t, xts_power(2)),
            hex16("98A52F51BF2BB2EC2032E96729D3ACB8")
        );
        assert_eq!(
            xts_multiply(t, xts_power(1 << 127)),
            hex16("FCEE4AFE0CD4F87D3A95094EEB500B41")
        );
        // The two orders are reflections of one field.
        let a = hex16("0123456789ABCDEF0123456789ABCDEF");
        let b = hex16("FEDCBA9876543210FEDCBA9876543210");
        let rev = |v: [u8; 16]| u128::from_le_bytes(v).reverse_bits().to_be_bytes();
        assert_eq!(rev(xts_multiply(a, b)), gcm_multiply(rev(a), rev(b)));
    }
}
