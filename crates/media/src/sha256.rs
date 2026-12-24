//! SHA-256 of a file or a stream (FIPS 180-4), for the release files of a
//! recipe (D234): the block digest of the CPU's message-security assist
//! ([`ferrite_arch::msa::sha256`]), fed in parts, with the padding and the
//! message's length in bits at its end (FIPS 180-4, 5.1.1).
//!
//! This is the one place that computes a file's SHA-256: a later move to
//! another implementation changes this module and nothing that calls it.

use std::io::{self, Read};
use std::path::Path;

use ferrite_arch::msa::sha256::{INITIAL, block, pad};

/// A digest of 32 bytes.
pub type Digest = [u8; 32];

/// A message hashed in parts: [`Sha256::update`] with each part, in order,
/// then [`Sha256::finish`].
#[derive(Clone, Debug)]
pub struct Sha256 {
    /// The chaining value after the full blocks so far.
    h: [u32; 8],
    /// The bytes of a block not yet full.
    partial: [u8; 64],
    /// How many bytes of `partial` are taken.
    taken: usize,
    /// The message's length so far, in bytes.
    length: u64,
}

impl Default for Sha256 {
    fn default() -> Self {
        Self::new()
    }
}

impl Sha256 {
    /// An empty message.
    pub fn new() -> Self {
        Self {
            h: INITIAL,
            partial: [0; 64],
            taken: 0,
            length: 0,
        }
    }

    /// The message goes on with `data`.
    pub fn update(&mut self, mut data: &[u8]) {
        self.length += data.len() as u64;
        if self.taken > 0 {
            let n = data.len().min(64 - self.taken);
            self.partial[self.taken..self.taken + n].copy_from_slice(&data[..n]);
            self.taken += n;
            data = &data[n..];
            if self.taken < 64 {
                return;
            }
            block(&mut self.h, &self.partial);
            self.taken = 0;
        }
        let (blocks, rest) = data.as_chunks::<64>();
        for b in blocks {
            block(&mut self.h, b);
        }
        self.partial[..rest.len()].copy_from_slice(rest);
        self.taken = rest.len();
    }

    /// The digest of the message: the padding and the length in bits
    /// after the last part.
    pub fn finish(mut self) -> Digest {
        pad(
            &mut self.h,
            &self.partial[..self.taken],
            self.length.wrapping_mul(8),
        );
        let mut out = [0u8; 32];
        for (o, w) in out.as_chunks_mut::<4>().0.iter_mut().zip(self.h) {
            *o = w.to_be_bytes();
        }
        out
    }
}

/// The digest of `data` in one part.
pub fn digest(data: &[u8]) -> Digest {
    let mut s = Sha256::new();
    s.update(data);
    s.finish()
}

/// The digest in lower-case hexadecimal, as `sha256sum` prints it.
pub fn hex(d: &Digest) -> String {
    d.iter().map(|b| format!("{b:02x}")).collect()
}

/// The digest of 64 hexadecimal digits, of either case; `None` for any
/// other text.
pub fn parse_hex(text: &str) -> Option<Digest> {
    if text.len() != 64 || !text.is_ascii() {
        return None;
    }
    let mut out = [0u8; 32];
    for (o, pair) in out.iter_mut().zip(text.as_bytes().as_chunks::<2>().0) {
        *o = u8::from_str_radix(std::str::from_utf8(pair).ok()?, 16).ok()?;
    }
    Some(out)
}

/// The digest of what `reader` gives to its end, and its length; after
/// each part read, `progress` gets the bytes read so far.
pub fn read(mut reader: impl Read, progress: &mut dyn FnMut(u64)) -> io::Result<(Digest, u64)> {
    let mut s = Sha256::new();
    let mut buffer = vec![0u8; 1 << 20];
    loop {
        let n = match reader.read(&mut buffer) {
            Ok(0) => break,
            Ok(n) => n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        };
        s.update(&buffer[..n]);
        progress(s.length);
    }
    let length = s.length;
    Ok((s.finish(), length))
}

/// The digest of the file `path` and its length, `progress` as for
/// [`read`].
pub fn file(path: &Path, progress: &mut dyn FnMut(u64)) -> io::Result<(Digest, u64)> {
    read(std::fs::File::open(path)?, progress)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn of(data: &[u8]) -> String {
        hex(&digest(data))
    }

    #[test]
    fn the_standards_examples() {
        // FIPS 180-4's examples (NIST's "SHA256.pdf" of the example
        // values): one block, the empty message, and 448 bits, whose
        // padding takes a second block.
        assert_eq!(
            of(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert_eq!(
            of(b""),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        assert_eq!(
            of(b"abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq"),
            "248d6a61d20638b8e5c026930c3e6039a33ce45964ff2167f6ecedd419db06c1"
        );
    }

    #[test]
    fn a_million_as_in_parts() {
        // FIPS 180-4's long example, a million 'a', fed in parts of 1000
        // bytes, which no block boundary divides.
        let part = [b'a'; 1000];
        let mut s = Sha256::new();
        for _ in 0..1000 {
            s.update(&part);
        }
        assert_eq!(
            hex(&s.finish()),
            "cdc76e5c9914fb9281a1c7e284d73e67f1809a48a497200e046d39ccc7112cd0"
        );
    }

    #[test]
    fn any_split_gives_the_same_digest() {
        // Every length from 0 to 200 bytes, split at every place: a part
        // that fills a block, one that ends inside it and one that spans
        // two all give the digest of the whole.
        let data: Vec<u8> = (0..200u32).map(|i| (i * 37 + 11) as u8).collect();
        for len in 0..=data.len() {
            let whole = digest(&data[..len]);
            for at in 0..=len {
                let mut s = Sha256::new();
                s.update(&data[..at]);
                s.update(&data[at..len]);
                assert_eq!(s.finish(), whole, "{len} bytes split at {at}");
            }
        }
    }

    #[test]
    fn a_file_as_sha256sum_gives_it() {
        // 3 MiB and 5 bytes of a pattern, read in parts of 1 MiB: the
        // digest `sha256sum` gave for the same file, and the progress at
        // each part.
        let dir = std::env::temp_dir().join(format!("ferrite-sha256-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("pattern.bin");
        let data: Vec<u8> = (0..(3u32 << 20) + 5).map(|i| (i % 251) as u8).collect();
        std::fs::write(&path, &data).unwrap();
        let mut seen = Vec::new();
        let (d, len) = file(&path, &mut |n| seen.push(n)).unwrap();
        std::fs::remove_dir_all(&dir).unwrap();
        assert_eq!(len, data.len() as u64);
        assert_eq!(
            hex(&d),
            "b01669d77761c4dfdfc8fb927821087bcf5c9ef1f917c4f1f8504e529f19edab"
        );
        assert_eq!(seen.last(), Some(&len));
        assert!(seen.windows(2).all(|w| w[0] < w[1]), "{seen:?}");
    }

    #[test]
    fn hex_and_back() {
        let d = digest(b"abc");
        assert_eq!(parse_hex(&hex(&d)), Some(d));
        assert_eq!(parse_hex(&hex(&d).to_uppercase()), Some(d));
        assert_eq!(parse_hex("abc"), None);
        assert_eq!(parse_hex(&"g".repeat(64)), None);
        assert_eq!(parse_hex(&"ä".repeat(32)), None);
    }
}
