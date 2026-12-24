//! The data-encryption algorithm (DEA, FIPS 46-3) and the triple DEA
//! of the message-security assist: a block of 64 bits enciphered or
//! deciphered with a key of 64 bits, whose parity bits (the
//! rightmost bit of each byte) are ignored.
//!
//! Bits are numbered as the standard numbers them: bit 1 is the leftmost
//! bit of a block, the most significant bit of the `u64` that holds it.
//! The permutations are the standard's tables; the eight selection
//! functions are joined with the permutation P into eight tables of 64
//! words, made when the crate is compiled.

/// The initial permutation IP.
const IP: [u8; 64] = [
    58, 50, 42, 34, 26, 18, 10, 2, 60, 52, 44, 36, 28, 20, 12, 4, 62, 54, 46, 38, 30, 22, 14, 6,
    64, 56, 48, 40, 32, 24, 16, 8, 57, 49, 41, 33, 25, 17, 9, 1, 59, 51, 43, 35, 27, 19, 11, 3, 61,
    53, 45, 37, 29, 21, 13, 5, 63, 55, 47, 39, 31, 23, 15, 7,
];

/// The inverse of the initial permutation, IP⁻¹.
const FP: [u8; 64] = [
    40, 8, 48, 16, 56, 24, 64, 32, 39, 7, 47, 15, 55, 23, 63, 31, 38, 6, 46, 14, 54, 22, 62, 30,
    37, 5, 45, 13, 53, 21, 61, 29, 36, 4, 44, 12, 52, 20, 60, 28, 35, 3, 43, 11, 51, 19, 59, 27,
    34, 2, 42, 10, 50, 18, 58, 26, 33, 1, 41, 9, 49, 17, 57, 25,
];

/// The permutation P of the cipher function's 32 bits.
const P: [u8; 32] = [
    16, 7, 20, 21, 29, 12, 28, 17, 1, 15, 23, 26, 5, 18, 31, 10, 2, 8, 24, 14, 32, 27, 3, 9, 19,
    13, 30, 6, 22, 11, 4, 25,
];

/// Permuted choice 1: the 56 bits of the key that count, as C₀ and D₀.
const PC1: [u8; 56] = [
    57, 49, 41, 33, 25, 17, 9, 1, 58, 50, 42, 34, 26, 18, 10, 2, 59, 51, 43, 35, 27, 19, 11, 3, 60,
    52, 44, 36, 63, 55, 47, 39, 31, 23, 15, 7, 62, 54, 46, 38, 30, 22, 14, 6, 61, 53, 45, 37, 29,
    21, 13, 5, 28, 20, 12, 4,
];

/// Permuted choice 2: the 48 bits of a round's key from Cₙ and Dₙ.
const PC2: [u8; 48] = [
    14, 17, 11, 24, 1, 5, 3, 28, 15, 6, 21, 10, 23, 19, 12, 4, 26, 8, 16, 7, 27, 20, 13, 2, 41, 52,
    31, 37, 47, 55, 30, 40, 51, 45, 33, 48, 44, 49, 39, 56, 34, 53, 46, 42, 50, 36, 29, 32,
];

/// The left shifts of C and D before each of the sixteen rounds.
const SHIFTS: [u8; 16] = [1, 1, 2, 2, 2, 2, 2, 2, 1, 2, 2, 2, 2, 2, 2, 1];

/// The selection functions S1 to S8: four rows of sixteen columns each.
const S: [[u8; 64]; 8] = [
    [
        14, 4, 13, 1, 2, 15, 11, 8, 3, 10, 6, 12, 5, 9, 0, 7, 0, 15, 7, 4, 14, 2, 13, 1, 10, 6, 12,
        11, 9, 5, 3, 8, 4, 1, 14, 8, 13, 6, 2, 11, 15, 12, 9, 7, 3, 10, 5, 0, 15, 12, 8, 2, 4, 9,
        1, 7, 5, 11, 3, 14, 10, 0, 6, 13,
    ],
    [
        15, 1, 8, 14, 6, 11, 3, 4, 9, 7, 2, 13, 12, 0, 5, 10, 3, 13, 4, 7, 15, 2, 8, 14, 12, 0, 1,
        10, 6, 9, 11, 5, 0, 14, 7, 11, 10, 4, 13, 1, 5, 8, 12, 6, 9, 3, 2, 15, 13, 8, 10, 1, 3, 15,
        4, 2, 11, 6, 7, 12, 0, 5, 14, 9,
    ],
    [
        10, 0, 9, 14, 6, 3, 15, 5, 1, 13, 12, 7, 11, 4, 2, 8, 13, 7, 0, 9, 3, 4, 6, 10, 2, 8, 5,
        14, 12, 11, 15, 1, 13, 6, 4, 9, 8, 15, 3, 0, 11, 1, 2, 12, 5, 10, 14, 7, 1, 10, 13, 0, 6,
        9, 8, 7, 4, 15, 14, 3, 11, 5, 2, 12,
    ],
    [
        7, 13, 14, 3, 0, 6, 9, 10, 1, 2, 8, 5, 11, 12, 4, 15, 13, 8, 11, 5, 6, 15, 0, 3, 4, 7, 2,
        12, 1, 10, 14, 9, 10, 6, 9, 0, 12, 11, 7, 13, 15, 1, 3, 14, 5, 2, 8, 4, 3, 15, 0, 6, 10, 1,
        13, 8, 9, 4, 5, 11, 12, 7, 2, 14,
    ],
    [
        2, 12, 4, 1, 7, 10, 11, 6, 8, 5, 3, 15, 13, 0, 14, 9, 14, 11, 2, 12, 4, 7, 13, 1, 5, 0, 15,
        10, 3, 9, 8, 6, 4, 2, 1, 11, 10, 13, 7, 8, 15, 9, 12, 5, 6, 3, 0, 14, 11, 8, 12, 7, 1, 14,
        2, 13, 6, 15, 0, 9, 10, 4, 5, 3,
    ],
    [
        12, 1, 10, 15, 9, 2, 6, 8, 0, 13, 3, 4, 14, 7, 5, 11, 10, 15, 4, 2, 7, 12, 9, 5, 6, 1, 13,
        14, 0, 11, 3, 8, 9, 14, 15, 5, 2, 8, 12, 3, 7, 0, 4, 10, 1, 13, 11, 6, 4, 3, 2, 12, 9, 5,
        15, 10, 11, 14, 1, 7, 6, 0, 8, 13,
    ],
    [
        4, 11, 2, 14, 15, 0, 8, 13, 3, 12, 9, 7, 5, 10, 6, 1, 13, 0, 11, 7, 4, 9, 1, 10, 14, 3, 5,
        12, 2, 15, 8, 6, 1, 4, 11, 13, 12, 3, 7, 14, 10, 15, 6, 8, 0, 5, 9, 2, 6, 11, 13, 8, 1, 4,
        10, 7, 9, 5, 0, 15, 14, 2, 3, 12,
    ],
    [
        13, 2, 8, 4, 6, 15, 11, 1, 10, 9, 3, 14, 5, 0, 12, 7, 1, 15, 13, 8, 10, 3, 7, 4, 12, 5, 6,
        11, 0, 14, 9, 2, 7, 11, 4, 1, 9, 12, 14, 2, 0, 6, 10, 13, 15, 3, 5, 8, 2, 1, 14, 7, 4, 10,
        8, 13, 15, 12, 9, 0, 3, 5, 6, 11,
    ],
];

/// The bits of `input`, `width` bits wide (bit 1 the leftmost), in the
/// order that `table` names them: the result has `table.len()` bits.
const fn permute(input: u64, width: u32, table: &[u8]) -> u64 {
    let mut out = 0;
    let mut i = 0;
    while i < table.len() {
        out = out << 1 | (input >> (width - table[i] as u32)) & 1;
        i += 1;
    }
    out
}

/// The selection function `n` (0 to 7) and P together: for each value
/// of the six bits that enter it, its four bits at their places in the
/// 32 bits of the cipher function's output, permuted by P.
const SP: [[u32; 64]; 8] = {
    let mut t = [[0u32; 64]; 8];
    let mut n = 0;
    while n < 8 {
        let mut v = 0;
        while v < 64 {
            // The outer bits choose the row, the inner four the column.
            let row = (v >> 4 & 2) | (v & 1);
            let column = v >> 1 & 0xF;
            let s = S[n][row * 16 + column] as u64;
            t[n][v] = permute(s << (28 - 4 * n), 32, &P) as u32;
            v += 1;
        }
        n += 1;
    }
    t
};

/// A key's sixteen round keys, each as the eight groups of six bits
/// that meet the selection functions S1 to S8, S1's in the leftmost
/// byte.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Key {
    rounds: [[u8; 8]; 16],
}

impl Key {
    /// The schedule of a key of 64 bits; its parity bits do not count.
    pub const fn new(key: u64) -> Self {
        let cd = permute(key, 64, &PC1);
        let mut c = (cd >> 28) as u32;
        let mut d = (cd & 0x0FFF_FFFF) as u32;
        let mut rounds = [[0u8; 8]; 16];
        let mut n = 0;
        while n < 16 {
            let s = SHIFTS[n] as u32;
            c = (c << s | c >> (28 - s)) & 0x0FFF_FFFF;
            d = (d << s | d >> (28 - s)) & 0x0FFF_FFFF;
            let k = permute((c as u64) << 28 | d as u64, 56, &PC2);
            let mut j = 0;
            while j < 8 {
                rounds[n][j] = (k >> (42 - 6 * j) & 0x3F) as u8;
                j += 1;
            }
            n += 1;
        }
        Self { rounds }
    }

    /// The cipher function f(R, K) of round `n`.
    fn f(&self, r: u32, n: usize) -> u32 {
        let k = &self.rounds[n];
        let mut out = 0;
        for (j, sp) in SP.iter().enumerate() {
            // E's six bits for S(j+1): the bits 4j to 4j+5 of R, bit 0
            // being bit 32.
            let e = r.rotate_left(4 * j as u32 + 5) & 0x3F;
            out |= sp[(e as u8 ^ k[j]) as usize];
        }
        out
    }

    /// The sixteen rounds, with the round keys in the order that
    /// `order` gives them.
    fn rounds(&self, block: u64, decipher: bool) -> u64 {
        let b = permute(block, 64, &IP);
        let (mut l, mut r) = ((b >> 32) as u32, b as u32);
        for i in 0..16 {
            let n = if decipher { 15 - i } else { i };
            let next = l ^ self.f(r, n);
            l = r;
            r = next;
        }
        // The preoutput is R₁₆L₁₆.
        permute(u64::from(r) << 32 | u64::from(l), 64, &FP)
    }

    /// The block enciphered.
    pub fn encipher(&self, block: u64) -> u64 {
        self.rounds(block, false)
    }

    /// The block deciphered.
    pub fn decipher(&self, block: u64) -> u64 {
        self.rounds(block, true)
    }
}

/// The DEA or the triple DEA (TDEA) of one, two or three keys, as the
/// assist's functions use them: TDEA enciphers with K1, deciphers with
/// K2 and enciphers with K3, K3 being K1 for two keys (SA22-7201-08,
/// figures 7-12 to 7-17).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Cipher {
    keys: [Key; 3],
    triple: bool,
}

impl Cipher {
    /// The cipher of the keys in `keys`: 8 bytes for DEA, 16 for
    /// TDEA-128, 24 for TDEA-192.
    ///
    /// # Panics
    ///
    /// If `keys` has another length.
    pub fn new(keys: &[u8]) -> Self {
        let key = |i: usize| {
            let mut b = [0u8; 8];
            b.copy_from_slice(&keys[8 * i..8 * i + 8]);
            Key::new(u64::from_be_bytes(b))
        };
        match keys.len() {
            8 => Self {
                keys: [key(0); 3],
                triple: false,
            },
            16 => Self {
                keys: [key(0), key(1), key(0)],
                triple: true,
            },
            24 => Self {
                keys: [key(0), key(1), key(2)],
                triple: true,
            },
            n => panic!("a DEA key of {n} bytes"),
        }
    }

    /// The block enciphered.
    pub fn encipher(&self, block: u64) -> u64 {
        if self.triple {
            let [k1, k2, k3] = &self.keys;
            k3.encipher(k2.decipher(k1.encipher(block)))
        } else {
            self.keys[0].encipher(block)
        }
    }

    /// The block deciphered.
    pub fn decipher(&self, block: u64) -> u64 {
        if self.triple {
            let [k1, k2, k3] = &self.keys;
            k1.decipher(k2.encipher(k3.decipher(block)))
        } else {
            self.keys[0].decipher(block)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dea(key: u64, block: u64) -> u64 {
        Key::new(key).encipher(block)
    }

    #[test]
    fn fips_81_examples() {
        // FIPS 81, the ECB example: "Now is the time for all ".
        let k = Key::new(0x0123_4567_89AB_CDEF);
        for (p, c) in [
            (0x4E6F_7720_6973_2074, 0x3FA4_0E8A_984D_4815),
            (0x6865_2074_696D_6520, 0x6A27_1787_AB88_83F9),
            (0x666F_7220_616C_6C20, 0x893D_51EC_4B56_3B53),
        ] {
            assert_eq!(k.encipher(p), c);
            assert_eq!(k.decipher(c), p);
        }
    }

    #[test]
    fn known_answers() {
        // The variable-plaintext and variable-key tests' first entries
        // (NIST SP 800-17, tables A.1 and A.2), and the zero block.
        assert_eq!(
            dea(0x0101_0101_0101_0101, 0x8000_0000_0000_0000),
            0x95F8_A5E5_DD31_D900
        );
        assert_eq!(
            dea(0x0101_0101_0101_0101, 0x4000_0000_0000_0000),
            0xDD7F_121C_A501_5619
        );
        assert_eq!(dea(0x8001_0101_0101_0101, 0), 0x95A8_D728_13DA_A94D);
        assert_eq!(dea(0x4001_0101_0101_0101, 0), 0x0EEC_1487_DD8C_26D5);
        assert_eq!(dea(0x0123_4567_89AB_CDEF, 0), 0xD5D4_4FF7_2068_3D0D);
    }

    #[test]
    fn each_bit_of_the_key_counts_but_the_parity_bits() {
        // PC-1 takes 56 bits: each of them changes the zero block's
        // ciphertext, and the rightmost bit of each byte does not.
        let zero = dea(0, 0);
        for bit in 0..64 {
            assert_eq!(dea(1 << bit, 0) != zero, bit % 8 != 0, "bit {bit}");
        }
    }

    #[test]
    fn parity_bits_do_not_count() {
        let p = 0x4E6F_7720_6973_2074;
        assert_eq!(dea(0x0123_4567_89AB_CDEF, p), dea(0x0022_4466_88AA_CCEE, p));
        assert_eq!(dea(0, p), dea(0x0101_0101_0101_0101, p));
    }

    #[test]
    fn triple_dea() {
        // SP 800-67, the example of three keys: "The qufck brown fox jump", as
        // the standard spells it.
        let mut keys = Vec::new();
        for k in [
            0x0123_4567_89AB_CDEFu64,
            0x2345_6789_ABCD_EF01,
            0x4567_89AB_CDEF_0123,
        ] {
            keys.extend_from_slice(&k.to_be_bytes());
        }
        let t = Cipher::new(&keys);
        for (p, c) in [
            (0x5468_6520_7175_6663, 0xA826_FD8C_E53B_855F),
            (0x6B20_6272_6F77_6E20, 0xCCE2_1C81_1225_6FE6),
            (0x666F_7820_6A75_6D70, 0x68D5_C05D_D9B6_B900),
        ] {
            assert_eq!(t.encipher(p), c);
            assert_eq!(t.decipher(c), p);
        }
        // Two equal keys are the DEA of one.
        let k = 0x0123_4567_89AB_CDEFu64.to_be_bytes();
        let two = Cipher::new(&[k, k].concat());
        assert_eq!(two.encipher(0x4E6F_7720_6973_2074), 0x3FA4_0E8A_984D_4815);
        let three = Cipher::new(&[k, k, k].concat());
        assert_eq!(three.decipher(0x3FA4_0E8A_984D_4815), 0x4E6F_7720_6973_2074);
    }

    #[test]
    fn tdea_128_is_k1_k2_k1() {
        // The oracle's KM-TDEA-128 of FIPS 81's text.
        let keys = [0x0123_4567_89AB_CDEFu64, 0x2345_6789_ABCD_EF01];
        let t = Cipher::new(&keys.map(u64::to_be_bytes).concat());
        assert_eq!(t.encipher(0x4E6F_7720_6973_2074), 0xB783_5779_EE26_ACB7);
        assert_eq!(t.decipher(0xB783_5779_EE26_ACB7), 0x4E6F_7720_6973_2074);
    }
}
