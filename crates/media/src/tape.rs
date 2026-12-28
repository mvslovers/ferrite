//! Tape images in the AWSTAPE format and its compressed variant HET, from
//! the published Hercules documentation ("AWSTAPE files consist of
//! variable length EBCDIC blocks. Each block is preceded by a 6-byte
//! header. Filemarks are represented by a 6-byte header with no data.")
//! and black-box examination of tapes made by `hetinit`, `maketape` and
//! `hetupd`:
//!
//! - Each chunk has a 6-byte header: the length of this chunk and of the
//!   chunk before it (2 bytes each, little endian), and two flag bytes.
//! - Flags in the first byte: X'80' first chunk of a block, X'20' last
//!   chunk of a block, X'40' tape mark; in HET, X'01' zlib and X'02'
//!   bzip2 compression of the block's data.
//! - A block longer than a chunk is split into several chunks; a
//!   compressed block is compressed as a whole and then split, with the
//!   compression flag in every chunk.
//! - A block that compression does not make shorter is kept
//!   uncompressed.
//!
//! The writing options follow Hercules' HET options and their defaults
//! (COMPRESS=1, METHOD=1 zlib, LEVEL=4, CHUNKSIZE=65535); an AWSTAPE image
//! is never compressed.

use std::io::{self, Read, Seek, SeekFrom, Write};

/// The size of a chunk header.
pub const HEADER_SIZE: u64 = 6;

/// Chunk flags.
mod flag {
    pub const FIRST: u8 = 0x80;
    pub const TAPE_MARK: u8 = 0x40;
    pub const LAST: u8 = 0x20;
    pub const ZLIB: u8 = 0x01;
    pub const BZIP2: u8 = 0x02;
}

/// A compression method of HET.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Method {
    /// zlib (METHOD=1).
    Zlib,
    /// bzip2 (METHOD=2).
    Bzip2,
}

/// How blocks are written.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Options {
    /// The compression method and level (1 to 9); `None` writes
    /// uncompressed.
    pub compression: Option<(Method, u32)>,
    /// The longest chunk, 4,096 to 65,535 bytes.
    pub chunk_size: u16,
}

impl Options {
    /// An AWSTAPE image: uncompressed, chunks of up to 65,535 bytes.
    pub const AWS: Self = Self {
        compression: None,
        chunk_size: 0xFFFF,
    };

    /// A HET image with Hercules' defaults: zlib at level 4, chunks of up
    /// to 65,535 bytes.
    pub const HET: Self = Self {
        compression: Some((Method::Zlib, 4)),
        chunk_size: 0xFFFF,
    };
}

fn invalid(what: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, what.to_string())
}

/// What is recorded on the tape.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Block {
    /// A data block.
    Data(Vec<u8>),
    /// A tape mark.
    TapeMark,
}

/// A medium that can be cut off, as writing on tape erases what follows.
pub trait Medium: Read + Write + Seek {
    /// Cuts the medium off at `length` bytes.
    fn truncate(&mut self, length: u64) -> io::Result<()>;
}

impl Medium for std::fs::File {
    fn truncate(&mut self, length: u64) -> io::Result<()> {
        self.set_len(length)
    }
}

impl Medium for io::Cursor<Vec<u8>> {
    fn truncate(&mut self, length: u64) -> io::Result<()> {
        self.get_mut().truncate(length as usize);
        Ok(())
    }
}

/// A chunk header.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Header {
    length: u16,
    previous: u16,
    flags: u8,
}

impl Header {
    fn parse(b: [u8; 6]) -> Self {
        Self {
            length: u16::from_le_bytes([b[0], b[1]]),
            previous: u16::from_le_bytes([b[2], b[3]]),
            flags: b[4],
        }
    }

    fn bytes(self) -> [u8; 6] {
        let [l0, l1] = self.length.to_le_bytes();
        let [p0, p1] = self.previous.to_le_bytes();
        [l0, l1, p0, p1, self.flags, 0]
    }
}

/// A tape image and the position of the tape in it: between blocks.
#[derive(Debug)]
pub struct TapeImage<F> {
    file: F,
    /// The file offset of the next chunk header.
    position: u64,
    /// The length of the chunk before the position.
    previous: u16,
    /// The number of blocks and tape marks before the position.
    blocks: u64,
    options: Options,
    /// What the operator knows the image by, its file; empty without one.
    name: String,
}

impl<F: Medium> TapeImage<F> {
    /// An AWSTAPE image, positioned at the load point.
    pub fn open(file: F) -> Self {
        Self::with_options(file, Options::AWS)
    }

    /// An image written with `options`, positioned at the load point.
    /// Reading handles every format.
    pub fn with_options(file: F, options: Options) -> Self {
        Self {
            file,
            position: 0,
            previous: 0,
            blocks: 0,
            options: Options {
                chunk_size: options.chunk_size.max(4096),
                ..options
            },
            name: String::new(),
        }
    }

    /// The image with the name the operator knows it by, its file.
    #[must_use]
    pub fn named(mut self, name: String) -> Self {
        self.name = name;
        self
    }

    /// The image's name ([`TapeImage::named`]); empty if it has none.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// The image.
    pub fn into_inner(self) -> F {
        self.file
    }

    /// Whether the tape is at the load point.
    pub fn at_load_point(&self) -> bool {
        self.position == 0
    }

    /// The number of blocks and tape marks before the position.
    pub fn block_number(&self) -> u64 {
        self.blocks
    }

    /// The file offset of the position: how much tape has been used.
    pub fn offset(&self) -> u64 {
        self.position
    }

    /// Rewinds to the load point.
    pub fn rewind(&mut self) {
        self.position = 0;
        self.previous = 0;
        self.blocks = 0;
    }

    fn header_at(&mut self, at: u64) -> io::Result<Option<Header>> {
        let mut b = [0u8; 6];
        self.file.seek(SeekFrom::Start(at))?;
        let mut got = 0;
        while got < 6 {
            match self.file.read(&mut b[got..])? {
                0 if got == 0 => return Ok(None),
                0 => return Err(invalid("truncated chunk header")),
                n => got += n,
            }
        }
        Ok(Some(Header::parse(b)))
    }

    /// Reads the next block forward; `None` past the end of the recorded
    /// data.
    pub fn read_forward(&mut self) -> io::Result<Option<Block>> {
        let mut at = self.position;
        let mut data = Vec::new();
        let mut compression = 0;
        loop {
            let Some(h) = self.header_at(at)? else {
                return if data.is_empty() {
                    Ok(None)
                } else {
                    Err(invalid("block without its last chunk"))
                };
            };
            if h.flags & flag::TAPE_MARK != 0 {
                self.position = at + HEADER_SIZE;
                self.previous = 0;
                self.blocks += 1;
                return Ok(Some(Block::TapeMark));
            }
            let mut chunk = vec![0u8; usize::from(h.length)];
            self.file.read_exact(&mut chunk)?;
            data.extend_from_slice(&chunk);
            compression |= h.flags & (flag::ZLIB | flag::BZIP2);
            at += HEADER_SIZE + u64::from(h.length);
            if h.flags & flag::LAST != 0 {
                let data = decompress(compression, data)?;
                self.position = at;
                self.previous = h.length;
                self.blocks += 1;
                return Ok(Some(Block::Data(data)));
            }
        }
    }

    /// Reads the block before the position, moving back over it; `None`
    /// at the load point.
    pub fn read_backward(&mut self) -> io::Result<Option<Block>> {
        if self.position == 0 {
            return Ok(None);
        }
        let mut chunks = Vec::new();
        let mut at = self.position;
        let mut previous = self.previous;
        loop {
            let start = at
                .checked_sub(HEADER_SIZE + u64::from(previous))
                .ok_or_else(|| invalid("chunk before the load point"))?;
            let h = self
                .header_at(start)?
                .ok_or_else(|| invalid("missing chunk"))?;
            at = start;
            previous = h.previous;
            if h.flags & flag::TAPE_MARK != 0 {
                self.position = at;
                self.previous = previous;
                self.blocks -= 1;
                return Ok(Some(Block::TapeMark));
            }
            let mut chunk = vec![0u8; usize::from(h.length)];
            self.file.read_exact(&mut chunk)?;
            chunks.push((h.flags, chunk));
            if h.flags & flag::FIRST != 0 {
                break;
            }
        }
        let compression = chunks.iter().fold(0, |c, (f, _)| c | f) & (flag::ZLIB | flag::BZIP2);
        let data = decompress(
            compression,
            chunks.into_iter().rev().flat_map(|(_, c)| c).collect(),
        )?;
        self.position = at;
        self.previous = previous;
        self.blocks -= 1;
        Ok(Some(Block::Data(data)))
    }

    /// Writes a block at the position; everything after it is erased.
    pub fn write(&mut self, block: &Block) -> io::Result<()> {
        self.file.seek(SeekFrom::Start(self.position))?;
        match block {
            Block::TapeMark => {
                let h = Header {
                    length: 0,
                    previous: self.previous,
                    flags: flag::TAPE_MARK,
                };
                self.file.write_all(&h.bytes())?;
                self.position += HEADER_SIZE;
                self.previous = 0;
            }
            Block::Data(data) => {
                let (bytes, method) = match self.options.compression {
                    Some((method, level)) => match compress(method, level, data)? {
                        packed if packed.len() < data.len() => {
                            let flag = match method {
                                Method::Zlib => flag::ZLIB,
                                Method::Bzip2 => flag::BZIP2,
                            };
                            (packed, flag)
                        }
                        _ => (data.clone(), 0),
                    },
                    None => (data.clone(), 0),
                };
                let chunks: Vec<&[u8]> = if bytes.is_empty() {
                    vec![&[]]
                } else {
                    bytes.chunks(usize::from(self.options.chunk_size)).collect()
                };
                let last = chunks.len() - 1;
                for (i, chunk) in chunks.into_iter().enumerate() {
                    let mut flags = method;
                    if i == 0 {
                        flags |= flag::FIRST;
                    }
                    if i == last {
                        flags |= flag::LAST;
                    }
                    let h = Header {
                        length: chunk.len() as u16,
                        previous: self.previous,
                        flags,
                    };
                    self.file.write_all(&h.bytes())?;
                    self.file.write_all(chunk)?;
                    self.position += HEADER_SIZE + chunk.len() as u64;
                    self.previous = chunk.len() as u16;
                }
            }
        }
        self.blocks += 1;
        self.file.flush()?;
        self.file.truncate(self.position)
    }

    /// Erases the tape from the position on.
    pub fn erase(&mut self) -> io::Result<()> {
        self.file.truncate(self.position)
    }
}

fn decompress(compression: u8, data: Vec<u8>) -> io::Result<Vec<u8>> {
    let mut out = Vec::new();
    match compression {
        0 => return Ok(data),
        flag::ZLIB => {
            flate2::read::ZlibDecoder::new(&data[..]).read_to_end(&mut out)?;
        }
        flag::BZIP2 => {
            bzip2::read::BzDecoder::new(&data[..]).read_to_end(&mut out)?;
        }
        _ => return Err(invalid("both zlib and bzip2 in one block")),
    }
    Ok(out)
}

fn compress(method: Method, level: u32, data: &[u8]) -> io::Result<Vec<u8>> {
    let level = level.clamp(1, 9);
    match method {
        Method::Zlib => {
            let mut z =
                flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::new(level));
            z.write_all(data)?;
            z.finish()
        }
        Method::Bzip2 => {
            let mut b = bzip2::write::BzEncoder::new(Vec::new(), bzip2::Compression::new(level));
            b.write_all(data)?;
            b.finish()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use io::Cursor;

    #[test]
    fn writes_and_reads_both_ways() {
        let mut t = TapeImage::open(Cursor::new(Vec::new()));
        let big = vec![0x5A; 70_000];
        for b in [
            Block::Data(vec![1; 80]),
            Block::Data(vec![2; 80]),
            Block::TapeMark,
            Block::Data(big.clone()),
            Block::TapeMark,
        ] {
            t.write(&b).unwrap();
        }
        let image = t.into_inner().into_inner();
        // VOL1-like block: header 80, previous 0, first and last; the
        // tape mark after the second block.
        assert_eq!(image[..6], [0x50, 0, 0, 0, 0xA0, 0]);
        assert_eq!(image[172..178], [0, 0, 0x50, 0, 0x40, 0]);
        // The long block in two chunks.
        assert_eq!(image[178..184], [0xFF, 0xFF, 0, 0, 0x80, 0]);
        let mut t = TapeImage::open(Cursor::new(image));
        assert_eq!(t.read_forward().unwrap(), Some(Block::Data(vec![1; 80])));
        assert_eq!(t.read_forward().unwrap(), Some(Block::Data(vec![2; 80])));
        assert_eq!(t.read_forward().unwrap(), Some(Block::TapeMark));
        assert_eq!(t.read_forward().unwrap(), Some(Block::Data(big.clone())));
        assert_eq!(t.read_forward().unwrap(), Some(Block::TapeMark));
        assert_eq!(t.read_forward().unwrap(), None);
        assert_eq!(t.block_number(), 5);
        // Backward to the load point.
        assert_eq!(t.read_backward().unwrap(), Some(Block::TapeMark));
        assert_eq!(t.read_backward().unwrap(), Some(Block::Data(big)));
        assert_eq!(t.read_backward().unwrap(), Some(Block::TapeMark));
        assert_eq!(t.read_backward().unwrap(), Some(Block::Data(vec![2; 80])));
        assert_eq!(t.read_backward().unwrap(), Some(Block::Data(vec![1; 80])));
        assert_eq!(t.read_backward().unwrap(), None);
        assert!(t.at_load_point());
        // Writing after the first block erases the rest.
        t.read_forward().unwrap();
        t.write(&Block::Data(vec![3; 10])).unwrap();
        assert_eq!(t.read_forward().unwrap(), None);
        t.rewind();
        t.read_forward().unwrap();
        assert_eq!(t.read_forward().unwrap(), Some(Block::Data(vec![3; 10])));
    }

    #[test]
    fn reads_zlib_compressed_het() {
        // A block compressed as hetinit writes it (zlib, flag X'01').
        let mut z = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
        z.write_all(&[0xE5, 0xD6, 0xD3, 0xF1]).unwrap();
        let data = z.finish().unwrap();
        let mut image = vec![data.len() as u8, 0, 0, 0, 0xA1, 0];
        image.extend_from_slice(&data);
        image.extend_from_slice(&[0, 0, data.len() as u8, 0, 0x40, 0]);
        let mut t = TapeImage::open(Cursor::new(image));
        assert_eq!(
            t.read_forward().unwrap(),
            Some(Block::Data(vec![0xE5, 0xD6, 0xD3, 0xF1]))
        );
        assert_eq!(t.read_forward().unwrap(), Some(Block::TapeMark));
        assert_eq!(t.read_backward().unwrap(), Some(Block::TapeMark));
        assert_eq!(
            t.read_backward().unwrap(),
            Some(Block::Data(vec![0xE5, 0xD6, 0xD3, 0xF1]))
        );
        // A damaged bzip2 block: an error, and the tape does not move.
        let mut t = TapeImage::open(Cursor::new(vec![1, 0, 0, 0, 0xA2, 0, 0x42]));
        assert!(t.read_forward().is_err());
        assert!(t.at_load_point());
    }

    #[test]
    fn writes_compressed_het() {
        for (method, flag) in [(Method::Zlib, 0x01), (Method::Bzip2, 0x02)] {
            let options = Options {
                compression: Some((method, 4)),
                chunk_size: 4096,
            };
            let mut t = TapeImage::with_options(Cursor::new(Vec::new()), options);
            // Hexadecimal text: about half its size compressed, so more
            // than one chunk; random-like bytes stay as they are.
            let mut x = 0x2545_F491_4F6C_DD1Du64;
            let mut random = move || {
                x ^= x << 13;
                x ^= x >> 7;
                x ^= x << 17;
                x
            };
            let text: Vec<u8> = (0..20_000)
                .map(|_| b"0123456789ABCDEF"[(random() >> 60) as usize])
                .collect();
            let noise: Vec<u8> = (0..300).map(|_| (random() >> 56) as u8).collect();
            t.write(&Block::Data(text.clone())).unwrap();
            t.write(&Block::Data(noise.clone())).unwrap();
            t.write(&Block::TapeMark).unwrap();
            let image = t.into_inner().into_inner();
            // Every chunk of the compressed block has the flag.
            let mut at = 0;
            let mut flags = Vec::new();
            while at < image.len() {
                let len = usize::from(u16::from_le_bytes([image[at], image[at + 1]]));
                flags.push(image[at + 4]);
                at += 6 + len;
            }
            assert!(flags.len() >= 4, "{flags:02X?}");
            assert_eq!(flags[0], 0x80 | flag);
            assert!(flags[1..flags.len() - 2].iter().all(|f| f & flag == flag));
            assert_eq!(flags[flags.len() - 2], 0xA0, "kept uncompressed");
            let mut t = TapeImage::open(Cursor::new(image));
            assert_eq!(t.read_forward().unwrap(), Some(Block::Data(text.clone())));
            assert_eq!(t.read_forward().unwrap(), Some(Block::Data(noise)));
            t.read_backward().unwrap();
            assert_eq!(t.read_backward().unwrap(), Some(Block::Data(text)));
        }
    }
}
