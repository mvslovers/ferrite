//! The protection of cryptographic keys of the message-security-assist
//! extension 3: the machine's two wrapping keys with their
//! verification patterns, and a user's key enciphered under a wrapping
//! key and back (SA22-7832-12, "Protection of Cryptographic Keys",
//! pp. 7-431 to 7-436, figures 7-374 to 7-377).
//!
//! - **DEA and TDEA keys** of 8, 16 or 24 bytes, under the DEA wrapping
//!   key of 24 bytes: each 8-byte part of the key, exclusive-ored with
//!   the result of the part before it, enciphered by TDEA with the three
//!   parts of the wrapping key (DEA-encipher with the first, decipher with
//!   the second, encipher with the third): cipher-block chaining with an
//!   initial value of zeros. Unwrapped, each part is deciphered and
//!   exclusive-ored with the wrapped part before it.
//! - **AES keys** of 16 or 32 bytes, under the AES wrapping key of 32
//!   bytes, likewise with AES-256 and parts of 16 bytes. A key of 24
//!   bytes is K1 of 16 and K2 of 8: of E1 = AES(K1) the left 8 bytes are
//!   the first part of the result, and AES((K2 || 8 bytes of zeros) xor
//!   E1) the second, 24 bytes in all. Unwrapped, D = AES⁻¹ of the second
//!   part gives K2 = D's left half xor the first part, and, since the pad
//!   is zeros, E1's right half in D's right half: K1 = AES⁻¹(first part
//!   || D's right half). Nothing checks the pad.
//!
//! The figures 7-376 and 7-377 are captioned "Using WKd" and label the
//! result of a 128-bit key "WKd(K)", where they draw the AES wrapping key
//! of 32 bytes, which the section's text names; their legend has K1 ||
//! K2 || K3 for a 256-bit key, where they draw K1 || K2 of 16 bytes
//! each. Ferrite follows the drawings and the text.

use super::{aes, dea, sha512};

/// The wrapping keys of a configuration and their verification patterns
/// (p. 7-431): a DEA wrapping key of 192 bits, an AES wrapping key of 256,
/// and a pattern of each length that identifies the key's version.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Keys {
    /// The DEA wrapping key (WKd).
    pub dea: [u8; 24],
    /// Its verification pattern (WKdVP).
    pub dea_pattern: [u8; 24],
    /// The AES wrapping key (WKa).
    pub aes: [u8; 32],
    /// Its verification pattern (WKaVP).
    pub aes_pattern: [u8; 32],
}

impl Keys {
    /// The keys and patterns of the generation `generation` from `seed`,
    /// a model choice: the manual has "a new set of wrapping keys and
    /// their associated verification patterns" at each clear reset and
    /// says neither how they are made nor how a pattern relates to its
    /// key (pp. 7-431, 4-80). Here they are the 128 bytes SHA-512(seed ||
    /// generation || 0) || SHA-512(seed || generation || 1), the
    /// generation as 8 bytes, in the order WKd, WKdVP, WKa, WKaVP; a new
    /// generation changes keys and patterns alike, and one seed gives
    /// the same keys again, for a run that is to be repeated.
    pub fn derive(seed: &[u8; 32], generation: u64) -> Self {
        let mut bytes = [0u8; 128];
        for (half, out) in bytes.as_chunks_mut::<64>().0.iter_mut().enumerate() {
            let mut message = [0u8; 41];
            message[..32].copy_from_slice(seed);
            message[32..40].copy_from_slice(&generation.to_be_bytes());
            message[40] = half as u8;
            let mut h = sha512::INITIAL;
            sha512::pad(&mut h, &message, 41 * 8);
            for (o, w) in out.as_chunks_mut::<8>().0.iter_mut().zip(h) {
                *o = w.to_be_bytes();
            }
        }
        let mut keys = Self {
            dea: [0; 24],
            dea_pattern: [0; 24],
            aes: [0; 32],
            aes_pattern: [0; 32],
        };
        keys.dea.copy_from_slice(&bytes[..24]);
        keys.dea_pattern.copy_from_slice(&bytes[24..48]);
        keys.aes.copy_from_slice(&bytes[48..80]);
        keys.aes_pattern.copy_from_slice(&bytes[80..112]);
        keys
    }
}

/// The DEA or TDEA key in `key` (8, 16 or 24 bytes) enciphered in place
/// under the DEA wrapping key `wk` (figure 7-374).
///
/// # Panics
///
/// If `key` has another length.
pub fn wrap_dea(wk: &[u8; 24], key: &mut [u8]) {
    assert!(
        matches!(key.len(), 8 | 16 | 24),
        "a DEA key of {} bytes",
        key.len()
    );
    let t = dea::Cipher::new(wk);
    let mut chain = 0u64;
    for part in key.as_chunks_mut::<8>().0 {
        chain = t.encipher(u64::from_be_bytes(*part) ^ chain);
        *part = chain.to_be_bytes();
    }
}

/// The wrapped DEA or TDEA key in `key` deciphered in place (figure
/// 7-375).
///
/// # Panics
///
/// If `key` has a length other than 8, 16 or 24 bytes.
pub fn unwrap_dea(wk: &[u8; 24], key: &mut [u8]) {
    assert!(
        matches!(key.len(), 8 | 16 | 24),
        "a DEA key of {} bytes",
        key.len()
    );
    let t = dea::Cipher::new(wk);
    let mut chain = 0u64;
    for part in key.as_chunks_mut::<8>().0 {
        let c = u64::from_be_bytes(*part);
        *part = (t.decipher(c) ^ chain).to_be_bytes();
        chain = c;
    }
}

/// The exclusive or of `b` into `a`.
fn xor(a: &mut [u8; 16], b: &[u8; 16]) {
    for (x, y) in a.iter_mut().zip(b) {
        *x ^= y;
    }
}

/// The AES key in `key` (16, 24 or 32 bytes) enciphered in place under
/// the AES wrapping key `wk` (figure 7-376).
///
/// # Panics
///
/// If `key` has another length.
pub fn wrap_aes(wk: &[u8; 32], key: &mut [u8]) {
    let c = aes::Cipher::new(wk);
    match key.len() {
        16 | 32 => {
            let mut chain = [0u8; 16];
            for part in key.as_chunks_mut::<16>().0 {
                xor(part, &chain);
                c.encipher(part);
                chain = *part;
            }
        }
        24 => {
            let mut e1: [u8; 16] = key[..16].try_into().unwrap();
            c.encipher(&mut e1);
            let mut c2 = [0u8; 16];
            c2[..8].copy_from_slice(&key[16..]);
            xor(&mut c2, &e1);
            c.encipher(&mut c2);
            key[..8].copy_from_slice(&e1[..8]);
            key[8..].copy_from_slice(&c2);
        }
        n => panic!("an AES key of {n} bytes"),
    }
}

/// The wrapped AES key in `key` deciphered in place (figure 7-377).
///
/// # Panics
///
/// If `key` has a length other than 16, 24 or 32 bytes.
pub fn unwrap_aes(wk: &[u8; 32], key: &mut [u8]) {
    let c = aes::Cipher::new(wk);
    match key.len() {
        16 | 32 => {
            let mut chain = [0u8; 16];
            for part in key.as_chunks_mut::<16>().0 {
                let wrapped = *part;
                c.decipher(part);
                xor(part, &chain);
                chain = wrapped;
            }
        }
        24 => {
            let mut d: [u8; 16] = key[8..].try_into().unwrap();
            c.decipher(&mut d);
            let mut k1 = [0u8; 16];
            k1[..8].copy_from_slice(&key[..8]);
            k1[8..].copy_from_slice(&d[8..]);
            c.decipher(&mut k1);
            let mut k2 = [0u8; 8];
            for (i, b) in k2.iter_mut().enumerate() {
                *b = d[i] ^ key[i];
            }
            key[..16].copy_from_slice(&k1);
            key[16..].copy_from_slice(&k2);
        }
        n => panic!("an AES key of {n} bytes"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hex(s: &str) -> Vec<u8> {
        let s: Vec<char> = s.chars().filter(|c| !c.is_whitespace()).collect();
        (0..s.len() / 2)
            .map(|i| {
                u8::from_str_radix(&s[2 * i..2 * i + 2].iter().collect::<String>(), 16).unwrap()
            })
            .collect()
    }

    #[test]
    fn dea_known_answers() {
        // A wrapping key of three equal parts is DEA with that part: the
        // wrap of FIPS 81's plaintext is its ECB ciphertext, and of the
        // first two blocks less the initial value its CBC ciphertext.
        let k = hex("0123456789ABCDEF");
        let wk: [u8; 24] = [k.clone(), k.clone(), k].concat().try_into().unwrap();
        let mut key = hex("4E6F772069732074");
        wrap_dea(&wk, &mut key);
        assert_eq!(key, hex("3FA40E8A984D4815"));
        unwrap_dea(&wk, &mut key);
        assert_eq!(key, hex("4E6F772069732074"));
        // "Now is t" xor the IV 1234567890ABCDEF, then "he time ".
        let mut key = hex("5C5B2158F9D8ED9B 68652074696D6520");
        wrap_dea(&wk, &mut key);
        assert_eq!(key, hex("E5C7CDDE872BF27C 43E934008C389C0F"));
        unwrap_dea(&wk, &mut key);
        assert_eq!(key, hex("5C5B2158F9D8ED9B 68652074696D6520"));
    }

    #[test]
    fn aes_known_answers() {
        // FIPS 197's C.3 for a key of 16 bytes; SP 800-38A's F.2.5 for one
        // of 32, its first block less the initial value.
        let wk: [u8; 32] = hex("000102030405060708090A0B0C0D0E0F101112131415161718191A1B1C1D1E1F")
            .try_into()
            .unwrap();
        let mut key = hex("00112233445566778899AABBCCDDEEFF");
        wrap_aes(&wk, &mut key);
        assert_eq!(key, hex("8EA2B7CA516745BFEAFC49904B496089"));
        let wk: [u8; 32] = hex("603DEB1015CA71BE2B73AEF0857D77811F352C073B6108D72D9810A30914DFF4")
            .try_into()
            .unwrap();
        let clear = hex("6BC0BCE12A459991E134741A7F9E1925 AE2D8A571E03AC9C9EB76FAC45AF8E51");
        let mut key = clear.clone();
        wrap_aes(&wk, &mut key);
        assert_eq!(
            key,
            hex("F58C4C04D6E5F1BA779EABFB5F7BFBD6 9CFC4E967EDB808D679F777BC6702C7D")
        );
        unwrap_aes(&wk, &mut key);
        assert_eq!(key, clear);
    }

    #[test]
    fn the_192_bit_aes_key() {
        // Its first part is the left half of the first 16 bytes' wrap;
        // the second depends on K2 and on E1's right half; it unwraps.
        let wk: [u8; 32] = core::array::from_fn(|i| (i * 7 + 3) as u8);
        let clear = hex("000102030405060708090A0B0C0D0E0F 1011121314151617");
        let mut key = clear.clone();
        wrap_aes(&wk, &mut key);
        let mut e1 = clear[..16].to_vec();
        wrap_aes(&wk, &mut e1);
        assert_eq!(key[..8], e1[..8]);
        let mut c2: [u8; 16] = [&clear[16..], &[0u8; 8][..]].concat().try_into().unwrap();
        xor(&mut c2, &e1.clone().try_into().unwrap());
        aes::Cipher::new(&wk).encipher(&mut c2);
        assert_eq!(key[8..], c2);
        unwrap_aes(&wk, &mut key);
        assert_eq!(key, clear);
        // A changed K2 changes the second part alone.
        let mut other = clear.clone();
        other[23] ^= 1;
        wrap_aes(&wk, &mut other);
        let mut again = clear;
        wrap_aes(&wk, &mut again);
        assert_eq!(other[..8], again[..8]);
        assert_ne!(other[8..], again[8..]);
    }

    #[test]
    fn round_trips_and_chaining() {
        let keys = Keys::derive(&[7; 32], 0);
        for n in [8, 16, 24] {
            let clear: Vec<u8> = (0..n as u8).map(|b| b.wrapping_mul(29)).collect();
            let mut k = clear.clone();
            wrap_dea(&keys.dea, &mut k);
            assert_ne!(k, clear);
            unwrap_dea(&keys.dea, &mut k);
            assert_eq!(k, clear, "{n}");
        }
        for n in [16, 24, 32] {
            let clear: Vec<u8> = (0..n as u8).map(|b| b.wrapping_mul(31)).collect();
            let mut k = clear.clone();
            wrap_aes(&keys.aes, &mut k);
            assert_ne!(k, clear);
            unwrap_aes(&keys.aes, &mut k);
            assert_eq!(k, clear, "{n}");
        }
        // The first part of a longer key wraps as the shorter key does.
        let mut short = hex("0123456789ABCDEF");
        let mut long = hex("0123456789ABCDEF 23456789ABCDEF01 456789ABCDEF0123");
        wrap_dea(&keys.dea, &mut short);
        wrap_dea(&keys.dea, &mut long);
        assert_eq!(short, long[..8]);
        let mut short = hex("000102030405060708090A0B0C0D0E0F");
        let mut long = hex("000102030405060708090A0B0C0D0E0F 101112131415161718191A1B1C1D1E1F");
        wrap_aes(&keys.aes, &mut short);
        wrap_aes(&keys.aes, &mut long);
        assert_eq!(short, long[..16]);
    }

    #[test]
    fn generations() {
        let seed = [0x5A; 32];
        let a = Keys::derive(&seed, 0);
        assert_eq!(a, Keys::derive(&seed, 0));
        let b = Keys::derive(&seed, 1);
        assert_ne!(a.dea, b.dea);
        assert_ne!(a.dea_pattern, b.dea_pattern);
        assert_ne!(a.aes, b.aes);
        assert_ne!(a.aes_pattern, b.aes_pattern);
        assert_ne!(a, Keys::derive(&[0x5B; 32], 0));
        // The bytes are SHA-512 of seed, generation and half, in turn:
        // WKd, WKdVP, WKa and WKaVP from the left.
        let mut bytes = Vec::new();
        for half in 0..2u8 {
            let mut message = [0u8; 41];
            message[..32].copy_from_slice(&seed);
            message[40] = half;
            let mut h = sha512::INITIAL;
            sha512::pad(&mut h, &message, 41 * 8);
            bytes.extend(h.iter().flat_map(|w| w.to_be_bytes()));
        }
        assert_eq!(a.dea[..], bytes[..24]);
        assert_eq!(a.dea_pattern[..], bytes[24..48]);
        assert_eq!(a.aes[..], bytes[48..80]);
        assert_eq!(a.aes_pattern[..], bytes[80..112]);
    }

    #[test]
    #[should_panic(expected = "a DEA key of 12 bytes")]
    fn a_dea_key_is_8_16_or_24_bytes() {
        wrap_dea(&[0; 24], &mut [0; 12]);
    }

    #[test]
    #[should_panic(expected = "an AES key of 8 bytes")]
    fn an_aes_key_is_16_24_or_32_bytes() {
        unwrap_aes(&[0; 32], &mut [0; 8]);
    }
}
