//! SHA-512's block digest of the message-security-assist extension 2:
//! the chaining value H0-H7 of 512 bits and one message block of 1024
//! bits give the next chaining value (FIPS 180-4, section 6.4.2).
//!
//! The constants are the standard's definitions, computed when the
//! crate is compiled: the first 64 bits of the fractional parts of the
//! cube roots of the first 80 primes, and for the initial value of the
//! square roots of the first 8 (FIPS 180-4, 4.2.3 and 5.3.5). They need
//! integers of more than 128 bits, which `Wide` has.

/// The first 80 primes.
const PRIMES: [u64; 80] = {
    let mut p = [0u64; 80];
    let (mut n, mut found) = (2u64, 0);
    while found < 80 {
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

/// An integer of 256 bits, its words of 64 from the right.
type Wide = [u64; 4];

/// The product of two integers, its low 256 bits.
const fn multiply(a: Wide, b: Wide) -> Wide {
    let mut r = [0u64; 4];
    let mut i = 0;
    while i < 4 {
        let mut carry = 0u128;
        let mut j = 0;
        while i + j < 4 {
            let t = r[i + j] as u128 + (a[i] as u128) * (b[j] as u128) + carry;
            r[i + j] = t as u64;
            carry = t >> 64;
            j += 1;
        }
        i += 1;
    }
    r
}

/// Whether `a` is not above `b`.
const fn not_above(a: Wide, b: Wide) -> bool {
    let mut i = 4;
    while i > 0 {
        i -= 1;
        if a[i] != b[i] {
            return a[i] < b[i];
        }
    }
    true
}

/// The fractional part, to 64 bits, of the `e`-th root (2 or 3) of `p`:
/// the largest x with x to the power `e` not above p times 2 to the
/// power 64e, without its integral part.
const fn root(p: u64, e: u32) -> u64 {
    let mut v = [0u64; 4];
    v[e as usize] = p;
    let (mut lo, mut hi) = (0u128, 1u128 << 72);
    while lo < hi {
        let mid = (lo + hi).div_ceil(2);
        let m = [mid as u64, (mid >> 64) as u64, 0, 0];
        let mut power = m;
        let mut k = 1;
        while k < e {
            power = multiply(power, m);
            k += 1;
        }
        if not_above(power, v) {
            lo = mid;
        } else {
            hi = mid - 1;
        }
    }
    lo as u64
}

/// The constants K0-K79.
const K: [u64; 80] = {
    let mut k = [0u64; 80];
    let mut i = 0;
    while i < 80 {
        k[i] = root(PRIMES[i], 3);
        i += 1;
    }
    k
};

/// The initial chaining value, which a program sets before a message's
/// first part (SA22-7832-12, p. 7-199, programming note 6).
pub const INITIAL: [u64; 8] = {
    let mut h = [0u64; 8];
    let mut i = 0;
    while i < 8 {
        h[i] = root(PRIMES[i], 2);
        i += 1;
    }
    h
};

/// The chaining value after one block of 128 bytes.
pub fn block(h: &mut [u64; 8], block: &[u8; 128]) {
    let mut w = [0u64; 80];
    for (t, word) in w.iter_mut().take(16).enumerate() {
        *word = u64::from_be_bytes(block[8 * t..8 * t + 8].try_into().unwrap());
    }
    for t in 16..80 {
        let s0 = w[t - 15].rotate_right(1) ^ w[t - 15].rotate_right(8) ^ w[t - 15] >> 7;
        let s1 = w[t - 2].rotate_right(19) ^ w[t - 2].rotate_right(61) ^ w[t - 2] >> 6;
        w[t] = w[t - 16]
            .wrapping_add(s0)
            .wrapping_add(w[t - 7])
            .wrapping_add(s1);
    }
    let mut v = *h;
    for t in 0..80 {
        let [a, b, c, d, e, f, g, hh] = v;
        let s1 = e.rotate_right(14) ^ e.rotate_right(18) ^ e.rotate_right(41);
        let ch = (e & f) ^ (!e & g);
        let t1 = hh
            .wrapping_add(s1)
            .wrapping_add(ch)
            .wrapping_add(K[t])
            .wrapping_add(w[t]);
        let s0 = a.rotate_right(28) ^ a.rotate_right(34) ^ a.rotate_right(39);
        let maj = (a & b) ^ (a & c) ^ (b & c);
        let t2 = s0.wrapping_add(maj);
        v = [t1.wrapping_add(t2), a, b, c, d.wrapping_add(t1), e, f, g];
    }
    for (x, y) in h.iter_mut().zip(v) {
        *x = x.wrapping_add(y);
    }
}

/// The last part of a message, of fewer than 128 bytes, with the
/// padding of a message whose length in bits is `bits`, the 16 bytes of
/// the parameter block's message bit length as they stand: one block
/// when the part has 111 bytes or fewer, two otherwise (SA22-7832-12,
/// figures 7-248 to 7-250).
///
/// # Panics
///
/// If `last` has 128 bytes or more.
pub fn pad(h: &mut [u64; 8], last: &[u8], bits: u128) {
    assert!(last.len() < 128, "a last part of {} bytes", last.len());
    let mut b = [0u8; 128];
    b[..last.len()].copy_from_slice(last);
    b[last.len()] = 0x80;
    if last.len() > 111 {
        block(h, &b);
        b = [0u8; 128];
    }
    b[112..].copy_from_slice(&bits.to_be_bytes());
    block(h, &b);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn digest(initial: [u64; 8], message: &[u8]) -> [u64; 8] {
        let mut h = initial;
        let (blocks, rest) = message.as_chunks::<128>();
        for b in blocks {
            block(&mut h, b);
        }
        pad(&mut h, rest, message.len() as u128 * 8);
        h
    }

    fn words(s: &str) -> Vec<u64> {
        (0..s.len() / 16)
            .map(|i| u64::from_str_radix(&s[16 * i..16 * i + 16], 16).unwrap())
            .collect()
    }

    #[test]
    fn the_constants() {
        // The manual's initial values (SA22-7832-12, p. 7-199) and FIPS
        // 180-4's first and last constants.
        assert_eq!(
            INITIAL.to_vec(),
            words(
                "6A09E667F3BCC908BB67AE8584CAA73B3C6EF372FE94F82BA54FF53A5F1D36F1\
                 510E527FADE682D19B05688C2B3E6C1F1F83D9ABFB41BD6B5BE0CD19137E2179"
            )
        );
        assert_eq!(
            (K[0], K[1], K[78], K[79]),
            (
                0x428A_2F98_D728_AE22,
                0x7137_4491_23EF_65CD,
                0x5FCB_6FAB_3AD6_FAEC,
                0x6C44_198C_4A47_5817
            )
        );
    }

    #[test]
    fn fips_180_examples() {
        assert_eq!(
            digest(INITIAL, b"abc").to_vec(),
            words(
                "DDAF35A193617ABACC417349AE20413112E6FA4E89A97EA20A9EEEE64B55D39A\
                 2192992A274FC1A836BA3C23A3FEEBBD454D4423643CE80E2A9AC94FA54CA49F"
            )
        );
        assert_eq!(
            digest(INITIAL, b"").to_vec(),
            words(
                "CF83E1357EEFB8BDF1542850D66D8007D620E4050B5715DC83F4A921D36CE9CE\
                 47D0D13C5D85F2B0FF8318D2877EEC2F63B931BD47417A81A538327AF927DA3E"
            )
        );
        // The message of 112 bytes, whose padding takes two blocks.
        let m = b"abcdefghbcdefghicdefghijdefghijkefghijklfghijklmghijklmnhijklmno\
                  ijklmnopjklmnopqklmnopqrlmnopqrsmnopqrstnopqrstu";
        assert_eq!(
            digest(INITIAL, m).to_vec(),
            words(
                "8E959B75DAE313DA8CF4F72814FC143F8F7779C6EB9F7FA17299AEADB6889018\
                 501D289E4900F7E4331B99DEC4B5433AC7D329EEB6DD26545E96E55B874BE909"
            )
        );
        // SHA-384 by its initial values, truncated (programming note 9).
        let sha384 = words(
            "CBBB9D5DC1059ED8629A292A367CD5079159015A3070DD17152FECD8F70E5939\
             67332667FFC00B318EB44A8768581511DB0C2E0D64F98FA747B5481DBEFA4FA4",
        );
        assert_eq!(
            digest(sha384.try_into().unwrap(), b"abc")[..6].to_vec(),
            words(
                "CB00753F45A35E8BB5A03D699AC65007272C32AB0EDED1631A8B605A43FF5BED8086072BA1E7CC2358BAECA134C825A7"
            )
        );
    }

    #[test]
    #[should_panic(expected = "a last part of 128 bytes")]
    fn the_last_part_is_less_than_a_block() {
        pad(&mut INITIAL.clone(), &[0; 128], 1024);
    }

    #[test]
    fn the_padding_in_one_block_or_two() {
        // The padding of 111 bytes in one block, of 112 and 127 in two,
        // of 128 and 239 after a whole block (the host's SHA-512 of so
        // many "a").
        for (n, d) in [
            (
                111,
                "FA9121C7B32B9E01733D034CFC78CBF67F926C7ED83E82200EF86818196921760B4BEFF48404DF811B953828274461673C68D04E297B0EB7B2B4D60FC6B566A2",
            ),
            (
                112,
                "C01D080EFD492776A1C43BD23DD99D0A2E626D481E16782E75D54C2503B5DC32BD05F0F1BA33E568B88FD2D970929B719ECBB152F58F130A407C8830604B70CA",
            ),
            (
                127,
                "828613968B501DC00A97E08C73B118AA8876C26B8AAC93DF128502AB360F91BAB50A51E088769A5C1EFF4782ACE147DCE3642554199876374291F5D921629502",
            ),
            (
                128,
                "B73D1929AA615934E61A871596B3F3B33359F42B8175602E89F7E06E5F658A243667807ED300314B95CACDD579F3E33ABDFBE351909519A846D465C59582F321",
            ),
            (
                239,
                "52C853CB8D907F3D4D6B889BEB027985D7C273486D75F8BAF26F80D24E90C74C6C3DE3E22131582380A7D14D43F2941A31385439CD6DDC469F628015E50BF286",
            ),
        ] {
            assert_eq!(digest(INITIAL, &vec![b'a'; n]).to_vec(), words(d), "{n}");
        }
    }

    #[test]
    fn the_wide_comparison() {
        // Equal is not above; the words compare from the left.
        assert!(not_above([1, 2, 3, 4], [1, 2, 3, 4]));
        assert!(not_above([9, 9, 9, 3], [0, 0, 0, 4]));
        assert!(!not_above([0, 0, 0, 5], [9, 9, 9, 4]));
        assert_eq!(
            multiply([u64::MAX, 0, 0, 0], [2, 0, 0, 0]),
            [u64::MAX - 1, 1, 0, 0]
        );
    }
}
