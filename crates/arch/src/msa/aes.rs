//! The advanced encryption standard (AES, FIPS 197) of the
//! message-security assist's extensions: a block of 16 bytes
//! enciphered or deciphered with a key of 16, 24 or 32 bytes.
//!
//! The state is the standard's: the 16 bytes of a block in the order
//! of the input, column by column. The substitution table is made when
//! the crate is compiled from its definition, the multiplicative
//! inverse in GF(2⁸) and the affine transformation (FIPS 197, 5.1.1),
//! and the inverse table from it.

/// The product of two elements of GF(2⁸) with the standard's
/// polynomial x⁸ + x⁴ + x³ + x + 1.
const fn multiply(a: u8, b: u8) -> u8 {
    let (mut a, mut b, mut p) = (a, b, 0u8);
    while b != 0 {
        if b & 1 != 0 {
            p ^= a;
        }
        let high = a & 0x80;
        a <<= 1;
        if high != 0 {
            a ^= 0x1B;
        }
        b >>= 1;
    }
    p
}

/// The substitution table S-box (FIPS 197, figure 7).
const SBOX: [u8; 256] = {
    let mut t = [0u8; 256];
    let mut x = 0;
    while x < 256 {
        // The inverse is x to the power 254; zero has none and is zero.
        let mut inverse = 1u8;
        let mut k = 0;
        while k < 254 {
            inverse = multiply(inverse, x as u8);
            k += 1;
        }
        let b = if x == 0 { 0 } else { inverse };
        t[x] = b ^ b.rotate_left(1) ^ b.rotate_left(2) ^ b.rotate_left(3) ^ b.rotate_left(4) ^ 0x63;
        x += 1;
    }
    t
};

/// The inverse substitution table (FIPS 197, figure 14).
const INVERSE_SBOX: [u8; 256] = {
    let mut t = [0u8; 256];
    let mut x = 0;
    while x < 256 {
        t[SBOX[x] as usize] = x as u8;
        x += 1;
    }
    t
};

/// A key's expansion: the round keys of its Nr + 1 rounds.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Cipher {
    rounds: usize,
    keys: [[u8; 16]; 15],
}

impl Cipher {
    /// The expansion of a key of 16, 24 or 32 bytes (FIPS 197, 5.2).
    ///
    /// # Panics
    ///
    /// If `key` has another length.
    pub fn new(key: &[u8]) -> Self {
        assert!(
            matches!(key.len(), 16 | 24 | 32),
            "an AES key of {} bytes",
            key.len()
        );
        let nk = key.len() / 4;
        let rounds = nk + 6;
        let mut w = [[0u8; 4]; 60];
        for (i, word) in w.iter_mut().take(nk).enumerate() {
            word.copy_from_slice(&key[4 * i..4 * i + 4]);
        }
        let mut rcon = 1u8;
        for i in nk..4 * (rounds + 1) {
            let mut t = w[i - 1];
            if i % nk == 0 {
                t = [
                    SBOX[t[1] as usize] ^ rcon,
                    SBOX[t[2] as usize],
                    SBOX[t[3] as usize],
                    SBOX[t[0] as usize],
                ];
                rcon = multiply(rcon, 2);
            } else if nk > 6 && i % nk == 4 {
                t = t.map(|b| SBOX[b as usize]);
            }
            let back = w[i - nk];
            w[i] = std::array::from_fn(|j| back[j] ^ t[j]);
        }
        let mut keys = [[0u8; 16]; 15];
        for (r, k) in keys.iter_mut().take(rounds + 1).enumerate() {
            for c in 0..4 {
                k[4 * c..4 * c + 4].copy_from_slice(&w[4 * r + c]);
            }
        }
        Self { rounds, keys }
    }

    /// The block enciphered (FIPS 197, 5.1).
    pub fn encipher(&self, block: &mut [u8; 16]) {
        add(block, &self.keys[0]);
        for r in 1..=self.rounds {
            for b in block.iter_mut() {
                *b = SBOX[*b as usize];
            }
            shift_rows(block);
            if r != self.rounds {
                mix_columns(block);
            }
            add(block, &self.keys[r]);
        }
    }

    /// The block deciphered (FIPS 197, 5.3).
    pub fn decipher(&self, block: &mut [u8; 16]) {
        add(block, &self.keys[self.rounds]);
        for r in (0..self.rounds).rev() {
            inverse_shift_rows(block);
            for b in block.iter_mut() {
                *b = INVERSE_SBOX[*b as usize];
            }
            add(block, &self.keys[r]);
            if r != 0 {
                inverse_mix_columns(block);
            }
        }
    }
}

/// AddRoundKey.
fn add(block: &mut [u8; 16], key: &[u8; 16]) {
    for (b, k) in block.iter_mut().zip(key) {
        *b ^= k;
    }
}

/// ShiftRows: row r of the state turned left by r columns.
fn shift_rows(s: &mut [u8; 16]) {
    let t = *s;
    for c in 0..4 {
        for r in 1..4 {
            s[r + 4 * c] = t[r + 4 * ((c + r) % 4)];
        }
    }
}

/// InvShiftRows.
fn inverse_shift_rows(s: &mut [u8; 16]) {
    let t = *s;
    for c in 0..4 {
        for r in 1..4 {
            s[r + 4 * ((c + r) % 4)] = t[r + 4 * c];
        }
    }
}

/// The columns of the state each multiplied by a matrix of the
/// polynomial's coefficients, a column `[a, b, c, d]` of it.
fn mix(s: &mut [u8; 16], m: [u8; 4]) {
    for c in 0..4 {
        let col = [s[4 * c], s[4 * c + 1], s[4 * c + 2], s[4 * c + 3]];
        for r in 0..4 {
            s[4 * c + r] = (0..4).fold(0, |x, k| x ^ multiply(m[(k + 4 - r) % 4], col[k]));
        }
    }
}

/// MixColumns: {02}, {03}, {01}, {01} (FIPS 197, 5.1.3).
fn mix_columns(s: &mut [u8; 16]) {
    mix(s, [2, 3, 1, 1]);
}

/// InvMixColumns: {0e}, {0b}, {0d}, {09} (FIPS 197, 5.3.3).
fn inverse_mix_columns(s: &mut [u8; 16]) {
    mix(s, [0x0E, 0x0B, 0x0D, 0x09]);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bytes<const N: usize>(s: &str) -> [u8; N] {
        let s: Vec<char> = s.chars().filter(|c| !c.is_whitespace()).collect();
        core::array::from_fn(|i| {
            u8::from_str_radix(&s[2 * i..2 * i + 2].iter().collect::<String>(), 16).unwrap()
        })
    }

    #[test]
    fn the_tables() {
        // FIPS 197, figures 7 and 14: a few entries.
        assert_eq!(
            (SBOX[0x00], SBOX[0x01], SBOX[0x53], SBOX[0xFF]),
            (0x63, 0x7C, 0xED, 0x16)
        );
        assert_eq!((INVERSE_SBOX[0x63], INVERSE_SBOX[0x00]), (0x00, 0x52));
        assert_eq!(multiply(0x57, 0x83), 0xC1);
        assert_eq!(multiply(0x57, 0x13), 0xFE);
    }

    #[test]
    fn fips_197_examples() {
        // Appendix C: the three key lengths with the same plaintext.
        let p: [u8; 16] = bytes("00112233445566778899aabbccddeeff");
        for (key, c) in [
            (
                "000102030405060708090a0b0c0d0e0f",
                "69c4e0d86a7b0430d8cdb78070b4c55a",
            ),
            (
                "000102030405060708090a0b0c0d0e0f1011121314151617",
                "dda97ca4864cdfe06eaf70a0ec0d7191",
            ),
            (
                "000102030405060708090a0b0c0d0e0f101112131415161718191a1b1c1d1e1f",
                "8ea2b7ca516745bfeafc49904b496089",
            ),
        ] {
            let key: Vec<u8> = (0..key.len() / 2)
                .map(|i| u8::from_str_radix(&key[2 * i..2 * i + 2], 16).unwrap())
                .collect();
            let cipher = Cipher::new(&key);
            let mut b = p;
            cipher.encipher(&mut b);
            assert_eq!(b, bytes::<16>(c), "{} bytes", key.len());
            cipher.decipher(&mut b);
            assert_eq!(b, p);
        }
        // Appendix A.1: the last round key of the 128-bit expansion.
        let cipher = Cipher::new(&bytes::<16>("2b7e151628aed2a6abf7158809cf4f3c"));
        assert_eq!(
            cipher.keys[10],
            bytes::<16>("d014f9a8c9ee2589e13f0cc8b6630ca6")
        );
    }

    #[test]
    fn sp_800_38a_ecb() {
        // F.1.1, ECB-AES128.
        let cipher = Cipher::new(&bytes::<16>("2b7e151628aed2a6abf7158809cf4f3c"));
        for (p, c) in [
            (
                "6bc1bee22e409f96e93d7e117393172a",
                "3ad77bb40d7a3660a89ecaf32466ef97",
            ),
            (
                "ae2d8a571e03ac9c9eb76fac45af8e51",
                "f5d3d58503b9699de785895a96fdbaaf",
            ),
            (
                "30c81c46a35ce411e5fbc1191a0a52ef",
                "43b1cd7f598ece23881b00e3ed030688",
            ),
            (
                "f69f2445df4f9b17ad2b417be66c3710",
                "7b0c785e27e8ad3f8223207104725dd4",
            ),
        ] {
            let mut b = bytes::<16>(p);
            cipher.encipher(&mut b);
            assert_eq!(b, bytes::<16>(c));
            cipher.decipher(&mut b);
            assert_eq!(b, bytes::<16>(p));
        }
    }
}
