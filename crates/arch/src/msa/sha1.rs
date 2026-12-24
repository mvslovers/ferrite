//! SHA-1's block digest of the message-security assist: the chaining
//! value H0-H4 of 160 bits and one message block of 512 bits give the
//! next chaining value (FIPS 180-4, section 6.1.2; the assist calls it
//! the block digest algorithm, SA22-7201-08, figure 7-38).

/// The initial chaining value, which a program sets before a message's
/// first part (SA22-7201-08, p. 7-60, programming note 5).
pub const INITIAL: [u32; 5] = [
    0x6745_2301,
    0xEFCD_AB89,
    0x98BA_DCFE,
    0x1032_5476,
    0xC3D2_E1F0,
];

/// The chaining value after one block of 64 bytes.
pub fn block(h: &mut [u32; 5], block: &[u8; 64]) {
    let mut w = [0u32; 80];
    for (t, word) in w.iter_mut().take(16).enumerate() {
        *word = u32::from_be_bytes([
            block[4 * t],
            block[4 * t + 1],
            block[4 * t + 2],
            block[4 * t + 3],
        ]);
    }
    for t in 16..80 {
        w[t] = (w[t - 3] ^ w[t - 8] ^ w[t - 14] ^ w[t - 16]).rotate_left(1);
    }
    let [mut a, mut b, mut c, mut d, mut e] = *h;
    for (t, &wt) in w.iter().enumerate() {
        let (f, k) = match t {
            0..=19 => ((b & c) | (!b & d), 0x5A82_7999),
            20..=39 => (b ^ c ^ d, 0x6ED9_EBA1),
            40..=59 => ((b & c) | (b & d) | (c & d), 0x8F1B_BCDC),
            _ => (b ^ c ^ d, 0xCA62_C1D6),
        };
        let temp = a
            .rotate_left(5)
            .wrapping_add(f)
            .wrapping_add(e)
            .wrapping_add(k)
            .wrapping_add(wt);
        e = d;
        d = c;
        c = b.rotate_left(30);
        b = a;
        a = temp;
    }
    for (x, y) in h.iter_mut().zip([a, b, c, d, e]) {
        *x = x.wrapping_add(y);
    }
}

/// The last part of a message, of fewer than 64 bytes, with the padding
/// of a message whose length in bits is `bits`: one block when the part
/// has 55 bytes or fewer, two otherwise (SA22-7201-08, figures 7-45 to
/// 7-47).
///
/// # Panics
///
/// If `last` has 64 bytes or more.
pub fn pad(h: &mut [u32; 5], last: &[u8], bits: u64) {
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

    fn digest(message: &[u8]) -> [u32; 5] {
        let mut h = INITIAL;
        let (blocks, rest) = message.as_chunks::<64>();
        for b in blocks {
            block(&mut h, b);
        }
        pad(&mut h, rest, message.len() as u64 * 8);
        h
    }

    #[test]
    fn fips_180_examples() {
        assert_eq!(
            digest(b"abc"),
            [
                0xA999_3E36,
                0x4706_816A,
                0xBA3E_2571,
                0x7850_C26C,
                0x9CD0_D89D
            ]
        );
        assert_eq!(
            digest(b"abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq"),
            [
                0x8498_3E44,
                0x1C3B_D26E,
                0xBAAE_4AA1,
                0xF951_29E5,
                0xE546_70F1
            ]
        );
        assert_eq!(
            digest(b""),
            [
                0xDA39_A3EE,
                0x5E6B_4B0D,
                0x3255_BFEF,
                0x9560_1890,
                0xAFD8_0709
            ]
        );
        // A million times "a".
        assert_eq!(
            digest(&vec![b'a'; 1_000_000]),
            [
                0x34AA_973C,
                0xD4C4_DAA4,
                0xF61E_EB2B,
                0xDBAD_2731,
                0x6534_016F
            ]
        );
    }

    #[test]
    fn the_padding_in_one_block_or_two() {
        // The padding of 55 bytes in one block, of 56 and 63 in two, of 64
        // and 119 after a whole block (the host's SHA-1 of so many "a").
        for (n, d) in [
            (
                55,
                [
                    0xC1C8_BBDC,
                    0x2279_6E28,
                    0xC0E1_5163,
                    0xD208_99B6,
                    0x5621_D65A,
                ],
            ),
            (
                56,
                [
                    0xC2DB_330F,
                    0x6083_854C,
                    0x99D4_B5BF,
                    0xB6E8_F29F,
                    0x201B_E699,
                ],
            ),
            (
                63,
                [
                    0x03F0_9F5B,
                    0x158A_7A8C,
                    0xDAD9_20BD,
                    0xDC29_B81C,
                    0x18A5_51F5,
                ],
            ),
            (
                64,
                [
                    0x0098_BA82,
                    0x4B5C_1642,
                    0x7BD7_A112,
                    0x2A5A_442A,
                    0x25EC_644D,
                ],
            ),
            (
                119,
                [
                    0xEE97_1065,
                    0xAAA0_17E0,
                    0x632A_8CA6,
                    0xC77B_B3BF,
                    0x8B1D_FC56,
                ],
            ),
        ] {
            assert_eq!(digest(&vec![b'a'; n]), d, "{n}");
        }
    }

    #[test]
    #[should_panic(expected = "a last part of 64 bytes")]
    fn the_last_part_is_less_than_a_block() {
        pad(&mut INITIAL.clone(), &[0; 64], 512);
    }
}
