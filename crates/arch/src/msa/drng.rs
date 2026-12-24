//! The deterministic random-number generator of the
//! message-security-assist extension 5: PRNO-SHA-512-DRNG's seed and
//! generate operations by SA22-7832-12's text and figures (pp. 7-356 to
//! 7-362). They are NIST SP 800-90A's Hash_DRBG with SHA-512 and a seed
//! length of 888 bits, as the manual's chapter 1 says ("conforms to ...
//! 800-90A") and its programming note 3.b names its sections: the
//! instantiation, the reseeding, and steps 3 to 7 of the generation.
//!
//! The state is the parameter block of 240 bytes: bytes 0-3 reserved, the
//! reseed counter in 4-7, the stream bytes in 8-15, byte 16 reserved, the
//! value V in 17-127, byte 128 reserved, the constant C in 129-239
//! (Figure 7-354).

use super::sha512;

/// The bytes of V and of C: 888 bits.
pub const SEED_BYTES: usize = 111;

/// The bytes of the parameter block.
pub const BLOCK_BYTES: usize = 240;

/// The bytes of one output block of the generate operation.
pub const OUTPUT_BYTES: usize = 64;

/// SHA-512 of a whole message.
pub fn digest(message: &[u8]) -> [u8; 64] {
    let mut h = sha512::INITIAL;
    let (blocks, rest) = message.as_chunks::<128>();
    for b in blocks {
        sha512::block(&mut h, b);
    }
    sha512::pad(&mut h, rest, message.len() as u128 * 8);
    let mut out = [0u8; 64];
    for (o, w) in out.as_chunks_mut::<8>().0.iter_mut().zip(h) {
        *o = w.to_be_bytes();
    }
    out
}

/// The hash-derivation function of the seed operation (figures 7-356 and
/// 7-357): the leftmost 111 bytes of SHA-512(1 || 888 || input) ||
/// SHA-512(2 || 888 || input), the bit count a word of 4 bytes.
fn derive(input: &[&[u8]]) -> [u8; SEED_BYTES] {
    let mut out = [0u8; 2 * 64];
    for (counter, half) in out.as_chunks_mut::<64>().0.iter_mut().enumerate() {
        let mut message = vec![counter as u8 + 1];
        message.extend_from_slice(&(SEED_BYTES as u32 * 8).to_be_bytes());
        for part in input {
            message.extend_from_slice(part);
        }
        *half = digest(&message);
    }
    out[..SEED_BYTES].try_into().unwrap()
}

/// The sum of 111-byte unsigned integers and smaller ones, each aligned
/// on the right, modulo 2^888.
fn add(into: &mut [u8; SEED_BYTES], value: &[u8]) {
    let mut carry = 0u16;
    for i in 0..SEED_BYTES {
        let a = SEED_BYTES - 1 - i;
        let b = value.len().checked_sub(1 + i).map_or(0, |j| value[j]);
        let sum = u16::from(into[a]) + u16::from(b) + carry;
        into[a] = sum as u8;
        carry = sum >> 8;
    }
}

/// The parameter block's fields that the operations use.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct State {
    /// The reseed counter, bytes 4-7: zero when the block is not
    /// instantiated.
    pub counter: u32,
    /// The stream bytes, bytes 8-15: the bytes generated since the
    /// instantiation.
    pub stream: u64,
    /// The value V, bytes 17-127.
    pub v: [u8; SEED_BYTES],
    /// The constant C, bytes 129-239.
    pub c: [u8; SEED_BYTES],
}

impl State {
    /// The fields of a parameter block.
    pub fn from_block(block: &[u8; BLOCK_BYTES]) -> Self {
        Self {
            counter: u32::from_be_bytes(block[4..8].try_into().unwrap()),
            stream: u64::from_be_bytes(block[8..16].try_into().unwrap()),
            v: block[17..128].try_into().unwrap(),
            c: block[129..240].try_into().unwrap(),
        }
    }

    /// The fields into a parameter block: the reserved bytes 0-3 as they
    /// are, 16 and 128 zero ("byte 16 will contain zero when the
    /// instruction completes with condition code 0", "byte 128 will
    /// contain zero at the completion of the seed operation", p. 7-356).
    pub fn to_block(&self, block: &mut [u8; BLOCK_BYTES]) {
        block[4..8].copy_from_slice(&self.counter.to_be_bytes());
        block[8..16].copy_from_slice(&self.stream.to_be_bytes());
        block[16] = 0;
        block[17..128].copy_from_slice(&self.v);
        block[128] = 0;
        block[129..240].copy_from_slice(&self.c);
    }

    /// The seed operation with the second operand `material`: the
    /// instantiation when the reseed counter is zero (the seed material
    /// the operand alone, the stream bytes zero), the reseeding otherwise
    /// (the seed material 01 || V || the operand, the stream bytes kept);
    /// either way V and C new and the reseed counter one (figures 7-355
    /// to 7-357).
    pub fn seed(&mut self, material: &[u8]) {
        self.v = if self.counter == 0 {
            self.stream = 0;
            derive(&[material])
        } else {
            derive(&[&[1], &self.v, material])
        };
        self.c = derive(&[&[0], &self.v]);
        self.counter = 1;
    }

    /// Block `k` of the generate operation's first operand: SHA-512 of
    /// (V + k) modulo 2^888 (Figure 7-358).
    pub fn output(&self, k: u64) -> [u8; OUTPUT_BYTES] {
        let mut v = self.v;
        add(&mut v, &k.to_be_bytes());
        digest(&v)
    }

    /// The end of a generate operation by normal completion (Figure
    /// 7-359): V + C + the reseed counter + SHA-512(03 || V), modulo
    /// 2^888, the new V; the reseed counter one more, a carry out of it
    /// ignored (programming note 3.c: then the block is not instantiated).
    pub fn finish(&mut self) {
        let mut message = vec![3u8];
        message.extend_from_slice(&self.v);
        let h = digest(&message);
        let mut v = self.v;
        add(&mut v, &self.c);
        add(&mut v, &self.counter.to_be_bytes());
        add(&mut v, &h);
        self.v = v;
        self.counter = self.counter.wrapping_add(1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn h(s: &str) -> Vec<u8> {
        (0..s.len() / 2)
            .map(|i| u8::from_str_radix(&s[2 * i..2 * i + 2], 16).unwrap())
            .collect()
    }

    /// NIST's Hash_DRBG response file for SHA-512 without prediction
    /// resistance (CAVS 14.3, `drbgvectors_pr_false/Hash_DRBG.rsp`): the
    /// first case of the groups without additional input, with no
    /// personalization string and with one of 256 bits. The test
    /// instantiates, reseeds, generates 256 bytes twice and compares the
    /// second.
    const NIST: [(&str, &str, &str, &str, &str); 2] = [
        (
            "3144e17a10c856129764f58fd8e4231020546996c0bf6cff8e91c24ee09be333",
            "b16fcb1cf0c010f31feab733588b8e04",
            "",
            "a0b3584c2c8412f618406834404d1eb0ce999ba28966054d7e497e0db608b967",
            "efa35dd0362adb7626456b36fac74d3c28d01d926420275a28bea9c9dd7547c15e7931852ac1277076567535239c1f429c7f75cf74c2267deb6a3e596cf326156c796941283b8d583f171c2f6e3323f7555e1b181ffda30507210cb1f589b23cd71880fd44370cacf43375b0db7e336f12b309bfd4f610bb8f20e1a15e253a4fe511a027968df0b105a1d73aff7c7a826d39f640dfb8f522259ed402282e2c2e9d3a498f51725fe4141b06da5598a42ac1e0494e997d566a1a39b676b96a6003a4c5db84f246584ee65af70ff2160278166da16d91c9b8f2deb02751a1088ad6be4e80ef966eb73e66bc87cad87c77c0b34a21ba1da0ba6d16ca5046dc4abda0",
        ),
        (
            "83bff60214370ccb1c8f2142b528ef70e71dcf343a42f149737c43c869886901",
            "b7dd677ff8891a3a6b3e63920310bd82",
            "84719a3399ed20d47f5912e888623f8a0929492951d65d8b01376150f13fae1d",
            "aab08d7baa18b6b79e908bd7c48ea5188577988be95c34b6aa952070db27ac4f",
            "ae39d5886dcb734d7eda77bcf0f9492672fe771a4a196bd18e547eff62abc3fdbd426b0690092699a28e49fcb64b036cf4a2e51321214ad742edc099bb5bac098f834d22bd6dacd006f3f9722556d335ff748378ef12c48d1c3ac223554616ec6af318b6357025792dca4ce687534918c8e8c569339fe9282174035c1a74bd453a84a2458fa58e56e265aa10573e248dacfcb0150d89c60182076111a461b5acf0201bd0f2206dc24a6c9a846f7c0773f3deed13447f4b89788e681a6fde808590cec544bc31af29d5164306bb353bc09ca6bc8c95ea14b18189cc4131457ab734fc02b6a39f2defecfcdfa5fe65b2589800edf6eef92d1399bc9281b05083f4",
        ),
    ];

    /// The generate operation's bytes: the blocks right to left, the
    /// rightmost partial block the leftmost bytes of its hash.
    fn generate(s: &mut State, n: usize) -> Vec<u8> {
        let mut out = vec![0u8; n];
        for k in (0..n.div_ceil(64)).rev() {
            let block = s.output(k as u64);
            let end = (64 * k + 64).min(n);
            out[64 * k..end].copy_from_slice(&block[..end - 64 * k]);
        }
        s.stream = s.stream.wrapping_add(n as u64);
        s.finish();
        out
    }

    #[test]
    fn nist_hash_drbg_sha512() {
        for (entropy, nonce, personal, reseed, bits) in NIST {
            let mut s = State::from_block(&[0; BLOCK_BYTES]);
            s.seed(&[h(entropy), h(nonce), h(personal)].concat());
            assert_eq!((s.counter, s.stream), (1, 0));
            s.seed(&h(reseed));
            generate(&mut s, 256);
            assert_eq!(generate(&mut s, 256), h(bits));
            assert_eq!((s.counter, s.stream), (3, 512));
        }
    }

    #[test]
    fn the_block_and_the_counter() {
        // The reserved bytes: 0-3 kept, 16 and 128 zero.
        let mut b = [0xFFu8; BLOCK_BYTES];
        b[4..8].copy_from_slice(&[0, 0, 0, 1]);
        let mut s = State::from_block(&b);
        assert_eq!(s.counter, 1);
        assert_eq!(s.stream, u64::MAX);
        s.seed(b"reseed");
        assert_eq!(s.stream, u64::MAX);
        s.to_block(&mut b);
        assert_eq!((&b[..4], b[16], b[128]), (&[0xFF; 4][..], 0, 0));
        // The instantiation makes the stream bytes zero.
        let mut b = [0u8; BLOCK_BYTES];
        b[8..16].fill(0xFF);
        let mut s = State::from_block(&b);
        s.seed(b"instantiate");
        assert_eq!((s.counter, s.stream), (1, 0));
        // The reseed counter wraps to zero, uninstantiated.
        s.counter = u32::MAX;
        s.finish();
        assert_eq!(s.counter, 0);
        // A partial block: the leftmost bytes of the rightmost hash.
        let mut s = State::from_block(&[0; BLOCK_BYTES]);
        s.seed(&[7; 48]);
        let t = s;
        let out = generate(&mut s, 100);
        assert_eq!(&out[64..], &t.output(1)[..36]);
        assert_eq!(&out[..64], &t.output(0)[..]);
        // V + k carries through the bytes and wraps modulo 2^888.
        let mut v = [0xFFu8; SEED_BYTES];
        add(&mut v, &[1]);
        assert_eq!(v, [0; SEED_BYTES]);
        let mut v = [0u8; SEED_BYTES];
        v[110] = 0xFF;
        add(&mut v, &[1]);
        assert_eq!((v[109], v[110]), (1, 0));
    }
}
