use std::io::{Cursor, Read, Seek, SeekFrom, Write};

use super::*;

fn image(blocks: usize) -> Cursor<Vec<u8>> {
    let mut v = vec![0u8; blocks * BLOCK];
    for (n, b) in v.chunks_mut(BLOCK).enumerate() {
        b[0] = n as u8;
    }
    Cursor::new(v)
}

/// A file in storage that may be read only: a write to it fails the
/// test.
#[derive(Debug)]
struct Probe {
    data: Cursor<Vec<u8>>,
    writable: bool,
    /// Writes fail, as on a full disk.
    full: bool,
}

impl Probe {
    fn new(data: Vec<u8>, writable: bool) -> Self {
        Self {
            data: Cursor::new(data),
            writable,
            full: false,
        }
    }
}

impl Read for Probe {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        self.data.read(buf)
    }
}

impl Write for Probe {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        assert!(self.writable, "a file read only was written");
        if self.full {
            return Err(std::io::Error::other("the disk is full"));
        }
        self.data.write(buf)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl Seek for Probe {
    fn seek(&mut self, pos: SeekFrom) -> std::io::Result<u64> {
        self.data.seek(pos)
    }
}

/// The bytes of an image's file written, closed.
fn closed(mut image: FbaImage<Probe>) -> Vec<u8> {
    image.close().unwrap();
    image.into_file().data.into_inner()
}

/// A 3370's header of `blocks` blocks.
fn header(blocks: u32) -> Header {
    Header {
        blocks,
        device_type: 0x70,
        serial: *b"000000000001",
    }
}

/// A block of `byte` with its number in its first four bytes.
fn block(n: u32, byte: u8) -> Vec<u8> {
    let mut b = vec![byte; BLOCK];
    b[..4].copy_from_slice(&n.to_be_bytes());
    b
}

fn read(image: &mut FbaImage<Probe>, n: u32) -> Vec<u8> {
    let mut b = vec![0u8; BLOCK];
    image.read(n, &mut b).unwrap();
    b
}

fn new_image(blocks: u32, compression: Compression) -> FbaImage<Probe> {
    FbaImage::create_compressed(Probe::new(Vec::new(), true), header(blocks), compression).unwrap()
}

fn word(file: &[u8], at: usize) -> u32 {
    u32::from_le_bytes(file[at..at + 4].try_into().unwrap())
}

#[test]
fn the_whole_file_or_a_part_of_it() {
    let whole = FbaImage::open(image(10), 0, None).unwrap();
    assert_eq!(whole.blocks(), 10);
    assert_eq!(whole.header(), None);
    let mut part = FbaImage::open(image(10), 4, Some(3)).unwrap();
    assert_eq!(part.blocks(), 3);
    let mut b = [0u8; BLOCK];
    part.read(0, &mut b).unwrap();
    assert_eq!(b[0], 4, "the device's block 0 is the file's block origin");
    part.read(2, &mut b).unwrap();
    assert_eq!(b[0], 6);
    assert!(part.read(3, &mut b).is_err(), "beyond the device");
    let mut two = [0u8; 2 * BLOCK];
    assert!(
        part.read(2, &mut two).is_err(),
        "the second block beyond the device"
    );
}

#[test]
fn what_is_not_an_image() {
    let odd = Cursor::new(vec![0u8; BLOCK + 1]);
    assert!(
        FbaImage::open(odd, 0, None)
            .unwrap_err()
            .contains("not a multiple")
    );
    assert!(
        FbaImage::open(image(4), 4, None).is_err(),
        "origin at the end"
    );
    assert!(
        FbaImage::open(image(4), 1, Some(4)).is_err(),
        "more blocks than after origin"
    );
    assert!(FbaImage::open(image(4), 0, Some(0)).is_err());

    // A CFBA image is whole; a shadow file is opened with its base; a
    // CFBA64 image and other block sizes are not read.
    let cfba = closed(new_image(1000, Compression::Zlib));
    let e = FbaImage::open(Cursor::new(cfba.clone()), 10, None).unwrap_err();
    assert!(
        e.contains("origin and blocks are for a plain FBA image"),
        "{e}"
    );
    let e = FbaImage::open(Cursor::new(cfba.clone()), 0, Some(10)).unwrap_err();
    assert!(
        e.contains("origin and blocks are for a plain FBA image"),
        "{e}"
    );
    let mut shadow = cfba.clone();
    shadow[..8].copy_from_slice(SHADOW_EYECATCHER);
    let e = FbaImage::open(Cursor::new(shadow), 0, None).unwrap_err();
    assert!(e.contains("shadow file, to be opened with its base"), "{e}");
    let mut wide = cfba.clone();
    wide[..8].copy_from_slice(b"FBA_C064");
    let e = FbaImage::open(Cursor::new(wide), 0, None).unwrap_err();
    assert!(e.contains("CFBA64"), "{e}");
    let mut large = cfba.clone();
    large[12..16].copy_from_slice(&1024u32.to_le_bytes());
    let e = FbaImage::open(Cursor::new(large), 0, None).unwrap_err();
    assert!(e.contains("1024-byte blocks"), "{e}");
    let mut other = cfba;
    other[8..12].copy_from_slice(&999u32.to_le_bytes());
    let e = FbaImage::open(Cursor::new(other), 0, None).unwrap_err();
    assert!(e.contains("999 blocks, the compressed header 1000"), "{e}");
}

#[test]
fn writes_go_to_their_blocks() {
    let mut i = FbaImage::open(image(8), 2, None).unwrap();
    i.write(1, &[0xA5; 2 * BLOCK]).unwrap();
    let file = match i.store {
        Store::Plain { file, .. } => file.into_inner(),
        Store::Compressed(_) => unreachable!(),
    };
    assert_eq!(
        file[3 * BLOCK],
        0xA5,
        "the device's block 1 is the file's block 3"
    );
    assert_eq!(file[5 * BLOCK - 1], 0xA5);
    assert_eq!(file[5 * BLOCK], 5, "block 5 of the file untouched");
    assert_eq!(file[2 * BLOCK], 2, "block 2 of the file untouched");
}

/// A CFBA image laid out as Hercules' `dasdinit -z` makes one for a
/// 3370 of 307,200 blocks (black box, 4.9.1-SDL, 2026-12-02): the
/// headers, 11 level 1 entries, the first a table right after them, in
/// it group 0 packed by zlib with the volume label in block 1, every
/// other group null.
fn as_dasdinit_makes_it() -> (Vec<u8>, Vec<u8>) {
    let mut label = vec![0u8; BLOCK];
    label[..4].copy_from_slice(&[0xE5, 0xD6, 0xD3, 0xF1]); // VOL1 in EBCDIC
    label[4..10].copy_from_slice(&[0xD4, 0xE4, 0xE2, 0xC9, 0xC3, 0xE7]); // MUSICX
    let mut group = vec![0u8; GROUP_SIZE];
    group[BLOCK..2 * BLOCK].copy_from_slice(&label);
    let mut z = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
    z.write_all(&group).unwrap();
    let packed = z.finish().unwrap();

    let blocks = 307_200u32;
    let mut f = vec![0u8; 1024];
    f[..8].copy_from_slice(b"FBA_C370");
    f[8..12].copy_from_slice(&blocks.to_le_bytes());
    f[12..16].copy_from_slice(&512u32.to_le_bytes());
    f[16] = 0x70;
    f[20..32].copy_from_slice(b"925841582741");
    f[512..516].copy_from_slice(&[0, 3, 1, 0x40]);
    f[516..520].copy_from_slice(&11u32.to_le_bytes());
    f[520..524].copy_from_slice(&256u32.to_le_bytes());
    f[552..556].copy_from_slice(&blocks.to_le_bytes());
    f[556..560].copy_from_slice(&[0, 1, 0xFF, 0xFF]);
    let table = 1024 + 11 * 4;
    f.extend_from_slice(&(table as u32).to_le_bytes());
    f.extend_from_slice(&[0; 40]);
    let at = table + 256 * 8;
    let length = (5 + packed.len()) as u16;
    f.extend_from_slice(&(at as u32).to_le_bytes());
    f.extend_from_slice(&length.to_le_bytes());
    f.extend_from_slice(&length.to_le_bytes());
    f.extend_from_slice(&[0; 255 * 8]);
    f.extend_from_slice(&[1, 0, 0, 0, 0]);
    f.extend_from_slice(&packed);
    let end = f.len() as u32;
    f[524..528].copy_from_slice(&end.to_le_bytes());
    f[528..532].copy_from_slice(&end.to_le_bytes());
    (f, label)
}

/// An image as `dasdinit -z` makes it opens and reads: the label in
/// block 1, zeros in a null group; a block written lands in the file
/// and reads back after the image is closed and opened again, with the
/// header current and the option "opened" off.
#[test]
fn a_cfba_image_as_dasdinit_makes_it() {
    let (f, label) = as_dasdinit_makes_it();
    let mut image = FbaImage::open(Probe::new(f, true), 0, None).unwrap();
    assert_eq!(image.blocks(), 307_200);
    assert_eq!(image.header().unwrap().serial, *b"925841582741");
    assert_eq!(read(&mut image, 1), label);
    assert_eq!(read(&mut image, 0), vec![0; BLOCK]);
    assert_eq!(read(&mut image, 200_000), vec![0; BLOCK], "a null group");
    image.write(200_001, &block(200_001, 0x5A)).unwrap();
    let f = closed(image);
    assert_eq!(f[515], 0x40, "the option opened off");
    assert_eq!(word(&f, 524) as usize, f.len(), "the file's size");
    let mut image = FbaImage::open(Probe::new(f, false), 0, None).unwrap();
    assert_eq!(read(&mut image, 200_001), block(200_001, 0x5A));
    assert_eq!(read(&mut image, 200_000), vec![0; BLOCK]);
    assert_eq!(read(&mut image, 1), label);
}

/// A new image of 1,000 blocks, its last group short (40 blocks): blocks
/// across groups, the last block, and a group written back to zeros,
/// which is null again and takes no space; by each compression.
#[test]
fn a_new_cfba_image_writes_and_reads() {
    for compression in [Compression::None, Compression::Zlib, Compression::Bzip2] {
        let mut image = new_image(1000, compression);
        assert_eq!(image.blocks(), 1000);
        let across: Vec<u8> = (118..123).flat_map(|n| block(n, 0xC1)).collect();
        image.write(118, &across).unwrap();
        image.write(999, &block(999, 0xC2)).unwrap();
        image.write(500, &block(500, 0xC3)).unwrap();
        assert!(image.read(999, &mut [0u8; 2 * BLOCK]).is_err());
        assert!(image.write(1000, &[0u8; BLOCK]).is_err());
        // Group 4, blocks 480 to 599, back to zeros: null again.
        let before = closed_size(&mut image);
        image.write(500, &[0u8; BLOCK]).unwrap();
        let f = closed(image);
        assert!(
            word(&f, 528) < before,
            "{compression:?}: the group's space free"
        );

        let mut image = FbaImage::open(Probe::new(f, true), 0, None).unwrap();
        let mut b = vec![0u8; 5 * BLOCK];
        image.read(118, &mut b).unwrap();
        assert_eq!(b, across, "{compression:?}");
        assert_eq!(read(&mut image, 999), block(999, 0xC2));
        assert_eq!(read(&mut image, 500), vec![0; BLOCK]);
        assert_eq!(read(&mut image, 960), vec![0; BLOCK]);
    }
}

/// The bytes in use of an image's file after it is closed.
fn closed_size(image: &mut FbaImage<Probe>) -> u32 {
    image.close().unwrap();
    let Store::Compressed(c) = &image.store else {
        unreachable!()
    };
    word(c.file.data.get_ref(), 528)
}

/// Group images are stored by their compression; one of another group is
/// refused.
#[test]
fn group_images_in_the_file() {
    let mut image = new_image(1000, Compression::None);
    image.write(121, &block(121, 0xD1)).unwrap();
    let mut f = closed(image);
    // The table after 1024 and one level 1 entry, group 1's entry in it.
    let table = word(&f, 1024) as usize;
    let at = word(&f, table + 8) as usize;
    assert_eq!(&f[at..at + 5], &[0, 0, 0, 0, 1], "uncompressed, group 1");
    assert_eq!(
        &f[at + 5 + BLOCK..at + 5 + 2 * BLOCK],
        &block(121, 0xD1)[..]
    );
    f[at + 4] = 2;
    let mut image = FbaImage::open(Probe::new(f, false), 0, None).unwrap();
    let e = image.read(121, &mut [0u8; BLOCK]).unwrap_err();
    assert!(e.to_string().contains("of another group"), "{e}");
}

/// A write the file does not take fails, and the group reads as the file
/// has it, not as it was to be.
#[test]
fn a_write_the_file_does_not_take() {
    let mut image = new_image(1000, Compression::Zlib);
    image.write(7, &block(7, 0xF1)).unwrap();
    let full = |image: &mut FbaImage<Probe>, full: bool| match &mut image.store {
        Store::Compressed(c) => c.file.full = full,
        Store::Plain { .. } => unreachable!(),
    };
    full(&mut image, true);
    assert!(image.write(7, &block(7, 0xF2)).is_err());
    full(&mut image, false);
    assert_eq!(read(&mut image, 7), block(7, 0xF1));
}

/// A file a run left open (the option "opened" on) is opened, and closed
/// by the next run even if it writes nothing.
#[test]
fn an_image_left_open_is_closed() {
    let mut f = closed(new_image(1000, Compression::Zlib));
    assert!(
        !FbaImage::open(Probe::new(f.clone(), true), 0, None)
            .unwrap()
            .not_closed()
    );
    f[515] |= 0x80;
    let image = FbaImage::open(Probe::new(f, true), 0, None).unwrap();
    assert!(image.not_closed());
    let f = closed(image);
    assert_eq!(f[515], 0x40);
    let plain = FbaImage::open(Probe::new(image_bytes(8), true), 0, None).unwrap();
    assert!(!plain.not_closed());
}

fn image_bytes(blocks: usize) -> Vec<u8> {
    image(blocks).into_inner()
}

/// A base, a shadow file on it, and a second on both (D140 as D133): each
/// writes its own file only, with the base's header and `FBA_S370`; a
/// group is read from the highest file that has it; a group of zeros in
/// a shadow hides the base's blocks.
#[test]
fn shadow_files_form_a_chain() {
    let mut base = new_image(2000, Compression::Zlib);
    base.write(5, &block(5, 0xB0)).unwrap();
    base.write(130, &block(130, 0xB0)).unwrap();
    base.write(1500, &block(1500, 0xB0)).unwrap();
    let base = closed(base);

    // Shadow 1: block 5 written again, and block 6 in the same group.
    let mut image = FbaImage::open_with_shadows(
        Probe::new(base.clone(), false),
        Vec::new(),
        Some(Probe::new(Vec::new(), true)),
    )
    .unwrap();
    assert_eq!(image.files_below(), 1);
    assert_eq!(read(&mut image, 5), block(5, 0xB0));
    image.write(5, &block(5, 0xB1)).unwrap();
    image.write(6, &block(6, 0xB1)).unwrap();
    let shadow1 = closed(image);
    assert_eq!(&shadow1[..8], b"FBA_S370");
    assert_eq!(shadow1[8..512], base[8..512]);
    // Its tables on their own; neither the base nor a shadow file whose
    // headers disagree is one.
    assert_eq!(
        FbaImage::check_shadow(Probe::new(shadow1.clone(), false)).unwrap(),
        2000
    );
    let e = FbaImage::check_shadow(Probe::new(base.clone(), false)).unwrap_err();
    assert!(e.to_string().contains("no CFBA shadow file"), "{e}");
    let mut other = shadow1.clone();
    other[8..12].copy_from_slice(&1999u32.to_le_bytes());
    let e = FbaImage::check_shadow(Probe::new(other, false)).unwrap_err();
    assert!(e.to_string().contains("1999 blocks"), "{e}");

    // Shadow 2 on both: block 130 again, and group 12 (block 1500) zeros.
    let mut image = FbaImage::open_with_shadows(
        Probe::new(base.clone(), false),
        vec![Probe::new(shadow1.clone(), false)],
        Some(Probe::new(Vec::new(), true)),
    )
    .unwrap();
    image.write(130, &block(130, 0xB2)).unwrap();
    let zeros = vec![0u8; GROUP_SIZE];
    image.write(1440, &zeros).unwrap();
    let shadow2 = closed(image);

    // All three, the second shadow written: each group from the highest
    // file that has it.
    let mut image = FbaImage::open_with_shadows(
        Probe::new(base.clone(), false),
        vec![
            Probe::new(shadow1.clone(), false),
            Probe::new(shadow2.clone(), true),
        ],
        None,
    )
    .unwrap();
    assert_eq!(image.files_below(), 2);
    assert_eq!(read(&mut image, 5), block(5, 0xB1));
    assert_eq!(read(&mut image, 6), block(6, 0xB1));
    assert_eq!(read(&mut image, 130), block(130, 0xB2));
    assert_eq!(read(&mut image, 1500), vec![0; BLOCK]);
    assert_eq!(read(&mut image, 1999), vec![0; BLOCK]);
    // Without the second shadow, block 1500 is the base's again.
    let mut image = FbaImage::open_with_shadows(
        Probe::new(base.clone(), false),
        vec![Probe::new(shadow1.clone(), true)],
        None,
    )
    .unwrap();
    assert_eq!(read(&mut image, 1500), block(1500, 0xB0));
    assert_eq!(read(&mut image, 130), block(130, 0xB0));
    assert_eq!(read(&mut image, 5), block(5, 0xB1));
}

/// A shadow file as Hercules lays one out (D133): all ones in the level
/// 1 entries of the parts without groups in it, and in the level 2
/// entries of the groups not in it; a group image where it has one.
#[test]
fn a_shadow_by_hercules_layout() {
    let mut base = new_image(2000, Compression::None);
    base.write(1, &block(1, 0xE1)).unwrap();
    base.write(121, &block(121, 0xE1)).unwrap();
    let base = closed(base);
    // One level 1 entry (17 groups): a table after it; group 1's image
    // uncompressed after the table, every other entry all ones.
    let mut s = base[..1024].to_vec();
    s[..8].copy_from_slice(b"FBA_S370");
    let table = 1024 + 4u32;
    s.extend_from_slice(&table.to_le_bytes());
    let at = table + 256 * 8;
    for g in 0..256 {
        if g == 1 {
            let length = (5 + GROUP_SIZE) as u16;
            s.extend_from_slice(&at.to_le_bytes());
            s.extend_from_slice(&length.to_le_bytes());
            s.extend_from_slice(&length.to_le_bytes());
        } else {
            s.extend_from_slice(&[0xFF; 8]);
        }
    }
    s.extend_from_slice(&[0, 0, 0, 0, 1]);
    let mut group = vec![0u8; GROUP_SIZE];
    group[BLOCK..2 * BLOCK].copy_from_slice(&block(121, 0xE2));
    s.extend_from_slice(&group);
    let end = s.len() as u32;
    s[524..528].copy_from_slice(&end.to_le_bytes());
    s[528..532].copy_from_slice(&end.to_le_bytes());
    let mut image =
        FbaImage::open_with_shadows(Probe::new(base, false), vec![Probe::new(s, false)], None)
            .unwrap();
    assert_eq!(read(&mut image, 1), block(1, 0xE1));
    assert_eq!(read(&mut image, 121), block(121, 0xE2));
    assert_eq!(read(&mut image, 1999), vec![0; BLOCK]);
}

/// What does not make a chain: a plain base, a shadow file as the base,
/// an image as a shadow file, a shadow file of another device.
#[test]
fn what_is_no_chain() {
    let shadows = |base: Vec<u8>, shadows: Vec<Vec<u8>>| {
        FbaImage::open_with_shadows(
            Probe::new(base, false),
            shadows.into_iter().map(|s| Probe::new(s, false)).collect(),
            None,
        )
        .unwrap_err()
    };
    let e = shadows(image(8).into_inner(), Vec::new());
    assert!(e.contains("need a compressed base (CFBA)"), "{e}");
    let base = closed(new_image(1000, Compression::Zlib));
    let chain = FbaImage::open_with_shadows(
        Probe::new(base.clone(), false),
        Vec::new(),
        Some(Probe::new(Vec::new(), true)),
    )
    .unwrap();
    let shadow = closed(chain);
    let e = shadows(shadow.clone(), Vec::new());
    assert!(e.contains("the base is a shadow file"), "{e}");
    let e = shadows(base.clone(), vec![base.clone()]);
    assert!(e.contains("a shadow file is no shadow file"), "{e}");
    let e = shadows(base.clone(), vec![image(8).into_inner()]);
    assert!(e.contains("a shadow file is no CFBA shadow file"), "{e}");
    let other = closed(new_image(2000, Compression::Zlib));
    let e = shadows(other, vec![shadow]);
    assert!(e.contains("another device than its base"), "{e}");
}
