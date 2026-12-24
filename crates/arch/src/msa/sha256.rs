//! SHA-256's block digest of the message-security-assist extension 1:
//! the chaining value H0-H7 of 256 bits and one message block of 512
//! bits give the next chaining value (FIPS 180-4, section 6.2.2).
//!
//! The constants are the standard's definitions, computed when the
//! crate is compiled: the first 32 bits of the fractional parts of the
//! cube roots of the first 64 primes, and for the initial value of the
//! square roots of the first 8 (FIPS 180-4, 4.2.2 and 5.3.3).

/// The first 64 primes.
const PRIMES: [u64; 64] = {
    let mut p = [0u64; 64];
    let (mut n, mut found) = (2u64, 0);
    while found < 64 {
        let mut d = 2;
        let mut prime = true;
        while d * d <= n {
            if n % d == 0 {
                prime = false;
            }
            d += 1;
        }
        if prime {
            p[found] = n;
            found += 1;
        }
        n += 1;
    }
    p
};

/// The largest x with x to the power `e` (2 or 3) not above `v`.
const fn root(v: u128, e: u32) -> u128 {
    let (mut lo, mut hi) = (0u128, 1u128 << (127 / e));
    while lo < hi {
        let mid = (lo + hi).div_ceil(2);
        if mid.pow(e) <= v {
            lo = mid;
        } else {
            hi = mid - 1;
        }
    }
    lo
}

/// The constants K0-K63: the fractional parts of the primes' cube
/// roots, to 32 bits.
const K: [u32; 64] = {
    let mut k = [0u32; 64];
    let mut i = 0;
    while i < 64 {
        k[i] = root((PRIMES[i] as u128) << 96, 3) as u32;
        i += 1;
    }
    k
};

/// The initial chaining value, which a program sets before a message's
/// first part (SA22-7832-12, p. 7-199, programming note 6): the
/// fractional parts of the square roots of the first 8 primes.
pub const INITIAL: [u32; 8] = {
    let mut h = [0u32; 8];
    let mut i = 0;
    while i < 8 {
        h[i] = root((PRIMES[i] as u128) << 64, 2) as u32;
        i += 1;
    }
    h
};

/// The chaining value after one block of 64 bytes.
pub fn block(h: &mut [u32; 8], block: &[u8; 64]) {
    let mut w = [0u32; 64];
    for (t, word) in w.iter_mut().take(16).enumerate() {
        *word = u32::from_be_bytes([
            block[4 * t],
            block[4 * t + 1],
            block[4 * t + 2],
            block[4 * t + 3],
        ]);
    }
    for t in 16..64 {
        let s0 = w[t - 15].rotate_right(7) ^ w[t - 15].rotate_right(18) ^ w[t - 15] >> 3;
        let s1 = w[t - 2].rotate_right(17) ^ w[t - 2].rotate_right(19) ^ w[t - 2] >> 10;
        w[t] = w[t - 16]
            .wrapping_add(s0)
            .wrapping_add(w[t - 7])
            .wrapping_add(s1);
    }
    let mut v = *h;
    for t in 0..64 {
        let [a, b, c, d, e, f, g, hh] = v;
        let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
        let ch = (e & f) ^ (!e & g);
        let t1 = hh
            .wrapping_add(s1)
            .wrapping_add(ch)
            .wrapping_add(K[t])
            .wrapping_add(w[t]);
        let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
        let maj = (a & b) ^ (a & c) ^ (b & c);
        let t2 = s0.wrapping_add(maj);
        v = [t1.wrapping_add(t2), a, b, c, d.wrapping_add(t1), e, f, g];
    }
    for (x, y) in h.iter_mut().zip(v) {
        *x = x.wrapping_add(y);
    }
}

/// The last part of a message, of fewer than 64 bytes, with the padding
/// of a message whose length in bits is `bits`: one block when the part
/// has 55 bytes or fewer, two otherwise (SA22-7832-12, figures 7-243 to
/// 7-245).
///
/// # Panics
///
/// If `last` has 64 bytes or more.
pub fn pad(h: &mut [u32; 8], last: &[u8], bits: u64) {
    assert!(last.len() < 64, "a last part of {} bytes", last.len());
    let mut b = [0u8; 64];
    b[..last.len()].copy_from_slice(last);
    b[last.len()] = 0x80;
    if last.len() > 55 {
        block(h, &b);
        b = [0u8; 64];
    }
    b[56..].copy_from_slice(&bits.to_be_bytes());
    block(h, &b);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn digest(initial: [u32; 8], message: &[u8]) -> [u32; 8] {
        let mut h = initial;
        let (blocks, rest) = message.as_chunks::<64>();
        for b in blocks {
            block(&mut h, b);
        }
        pad(&mut h, rest, message.len() as u64 * 8);
        h
    }

    #[test]
    fn the_constants() {
        // The manual's initial values (SA22-7832-12, p. 7-199) and FIPS
        // 180-4's first and last constants.
        assert_eq!(
            INITIAL,
            [
                0x6A09_E667,
                0xBB67_AE85,
                0x3C6E_F372,
                0xA54F_F53A,
                0x510E_527F,
                0x9B05_688C,
                0x1F83_D9AB,
                0x5BE0_CD19
            ]
        );
        assert_eq!(
            (K[0], K[1], K[62], K[63]),
            (0x428A_2F98, 0x7137_4491, 0xBEF9_A3F7, 0xC671_78F2)
        );
    }

    #[test]
    fn fips_180_examples() {
        assert_eq!(
            digest(INITIAL, b"abc"),
            [
                0xBA78_16BF,
                0x8F01_CFEA,
                0x4141_40DE,
                0x5DAE_2223,
                0xB003_61A3,
                0x9617_7A9C,
                0xB410_FF61,
                0xF200_15AD
            ]
        );
        assert_eq!(
            digest(
                INITIAL,
                b"abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq"
            ),
            [
                0x248D_6A61,
                0xD206_38B8,
                0xE5C0_2693,
                0x0C3E_6039,
                0xA33C_E459,
                0x64FF_2167,
                0xF6EC_EDD4,
                0x19DB_06C1
            ]
        );
        assert_eq!(
            digest(INITIAL, b""),
            [
                0xE3B0_C442,
                0x98FC_1C14,
                0x9AFB_F4C8,
                0x996F_B924,
                0x27AE_41E4,
                0x649B_934C,
                0xA495_991B,
                0x7852_B855
            ]
        );
        // SHA-224 by its initial values, truncated (programming note 8).
        let sha224 = [
            0xC105_9ED8,
            0x367C_D507,
            0x3070_DD17,
            0xF70E_5939,
            0xFFC0_0B31,
            0x6858_1511,
            0x64F9_8FA7,
            0xBEFA_4FA4,
        ];
        assert_eq!(
            digest(sha224, b"abc")[..7],
            [
                0x2309_7D22,
                0x3405_D822,
                0x8642_A477,
                0xBDA2_55B3,
                0x2AAD_BCE4,
                0xBDA0_B3F7,
                0xE36C_9DA7
            ]
        );
    }

    #[test]
    #[should_panic(expected = "a last part of 64 bytes")]
    fn the_last_part_is_less_than_a_block() {
        pad(&mut INITIAL.clone(), &[0; 64], 512);
    }

    #[test]
    fn the_padding_in_one_block_or_two() {
        // The padding of 55 bytes in one block, of 56 and 63 in two, of 64
        // and 119 after a whole block (the host's SHA-256 of so many "a").
        for (n, d) in [
            (
                55,
                [
                    0x9F43_90F8,
                    0xD30C_2DD9,
                    0x2EC9_F095,
                    0xB65E_2B9A,
                    0xE9B0_A925,
                    0xA525_8E24,
                    0x1C9F_1E91,
                    0x0F73_4318,
                ],
            ),
            (
                56,
                [
                    0xB354_39A4,
                    0xAC6F_0948,
                    0xB6D6_F9E3,
                    0xC6AF_0F5F,
                    0x590C_E20F,
                    0x1BDE_7090,
                    0xEF79_7068,
                    0x6EC6_738A,
                ],
            ),
            (
                63,
                [
                    0x7D3E_74A0,
                    0x5D7D_B15B,
                    0xCE4A_D9EC,
                    0x0658_EA98,
                    0xE3F0_6EEE,
                    0xCF16_B4C6,
                    0xFFF2_DA45,
                    0x7DDC_2F34,
                ],
            ),
            (
                64,
                [
                    0xFFE0_54FE,
                    0x7AE0_CB6D,
                    0xC65C_3AF9,
                    0xB61D_5209,
                    0xF439_851D,
                    0xB43D_0BA5,
                    0x9973_37DF,
                    0x1546_68EB,
                ],
            ),
            (
                119,
                [
                    0x31EB_A51C,
                    0x313A_5C08,
                    0x226A_DF18,
                    0xD4A3_59CF,
                    0xDFD8_D2E8,
                    0x16B1_3F4A,
                    0xF952_F7EA,
                    0x6584_DCFB,
                ],
            ),
        ] {
            assert_eq!(digest(INITIAL, &vec![b'a'; n]), d, "{n}");
        }
    }
}
