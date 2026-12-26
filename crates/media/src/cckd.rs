//! Hercules' compressed CKD image formats, CCKD (`CKD_C370`) and CCKD64
//! (`CKD_C064`), from the published Hercules documentation ("Compressed
//! Dasd Emulation", the file structure) and black-box examination of
//! images made and updated by Hercules and its utilities:
//!
//! - The 512-byte device header of an uncompressed image with its own
//!   eye-catcher, always little endian.
//! - The compressed device header at offset 512 (512 bytes): version,
//!   options, the number of level 1 entries, of level 2 entries per table
//!   (256), the file size and the bytes in use, the free space (offset,
//!   total, largest, number, imbedded), the cylinders, the null track
//!   format, the compression algorithm and its parameter. The numbers
//!   are little endian unless option X'02' is set (big endian), except
//!   the cylinders: they stay little endian, as `cckdswap` leaves them.
//!   Option X'80' is set while the file is open for writing and its
//!   header and free space may not be current.
//! - The level 1 table at offset 1024: the offset of a level 2 table per
//!   256 tracks; 0 (or all ones) for none.
//! - Level 2 tables: per track the offset, the length and the size of
//!   its image. Offset 0 (or all ones) is a null track whose format is in
//!   the length field: 0 the home address, R0 and an end-of-file R1; 1
//!   the home address and R0; 2 R0 and twelve 4096-byte records of zeros
//!   (Linux). Tracks without a level 2 table have the null format of the
//!   header.
//! - Track images: the compression (0 none, 1 zlib, 2 bzip2) and the
//!   home address CC HH, then the records from R0 to the end-of-track
//!   marker, compressed or not.
//! - Free space: a chain of free blocks, each with the offset of the next
//!   and its length, or a table that starts with the literal `FREE_BLK`.
//!
//! Ferrite does not take the free space from the file: it is what lies
//! between the tables and track images, worked out when the image is
//! opened, so a file that was not closed is opened as well. A track image
//! is written to new space, the first free space it fits in or the end
//! of the file, before the level 2 entry that points to it; its old space
//! is freed only after. A null track is stored as a null entry. On closing, the free space is written as a chain and the
//! header is brought up to date.
//!
//! A CFBA image (D140, [`crate::fba`]) has the same layout with groups
//! of 120 blocks for tracks: a group's image has the group's number for
//! the home address and the blocks for the records, and a null group is
//! zeros whatever its format.
//!
//! A shadow file (`CKD_S370`, `CKD_S064`, D133) has the same layout. In
//! it all ones in a level 1 entry, and an offset, length and size of all
//! ones in a level 2 entry, mean that the track is not in this file but
//! in one below it (black box: MTS D6.0A's `mts600_1.dsk`, written by
//! Hercules); offset 0 is a null track as in a base. A new table of a
//! shadow has its tracks not in it.

use std::collections::{BTreeMap, BTreeSet};
use std::io::{self, Read, Seek, SeekFrom, Write};

use crate::ckd::{COUNT_SIZE, END_OF_TRACK, HEADER_SIZE, TRACK_HEADER_SIZE, invalid};
use crate::fba::{GROUP_BLOCKS, GROUP_SIZE};

/// The offset of the compressed device header.
const CDH_OFFSET: u64 = HEADER_SIZE as u64;

/// The size of the compressed device header.
const CDH_SIZE: usize = 512;

/// The offset of the level 1 table.
const L1_OFFSET: u64 = CDH_OFFSET + CDH_SIZE as u64;

/// Tracks per level 2 table.
const L2_ENTRIES: usize = 256;

/// Option: the numbers are big endian.
const OPT_BIG_ENDIAN: u8 = 0x02;

/// Option: open for writing, the header may not be current.
const OPT_OPENED: u8 = 0x80;

/// The options of a new image, as Hercules writes them.
const OPT_NEW: u8 = 0x40;

/// The version of a new image, as Hercules writes it.
const VRM_NEW: [u8; 3] = [0, 3, 1];

/// The track compression of a compressed image.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Compression {
    /// Tracks are stored uncompressed.
    None,
    /// zlib.
    Zlib,
    /// bzip2.
    Bzip2,
}

impl Compression {
    fn code(self) -> u8 {
        match self {
            Self::None => 0,
            Self::Zlib => 1,
            Self::Bzip2 => 2,
        }
    }

    fn from_code(code: u8) -> io::Result<Self> {
        match code {
            0 => Ok(Self::None),
            1 => Ok(Self::Zlib),
            2 => Ok(Self::Bzip2),
            c => Err(invalid(format!("unknown compression {c}"))),
        }
    }
}

/// A level 2 entry.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Entry {
    offset: u64,
    length: u16,
    size: u16,
}

impl Entry {
    fn null(format: u8) -> Self {
        Self {
            offset: 0,
            length: u16::from(format),
            size: u16::from(format),
        }
    }
}

/// Whether an offset in a table means none.
fn none(offset: u64, wide: bool) -> bool {
    offset == 0 || offset == ones(wide)
}

/// An offset of all ones: in a shadow file, a track that is not in it.
fn ones(wide: bool) -> u64 {
    if wide { u64::MAX } else { u64::from(u32::MAX) }
}

/// The units of an image: its tracks, or a CFBA's groups of
/// [`GROUP_BLOCKS`] blocks, the last one short if the blocks end in it.
fn units(fba: bool, cylinders: u32, heads: u32) -> usize {
    if fba {
        cylinders.div_ceil(GROUP_BLOCKS) as usize
    } else {
        cylinders as usize * heads as usize
    }
}

/// The compressed layout of an open image.
#[derive(Debug)]
#[cfg_attr(test, derive(Clone))]
pub(crate) struct Cckd {
    wide: bool,
    /// A shadow file: tracks of all ones are in a file below it.
    shadow: bool,
    /// A CFBA image (D140): its units are groups of
    /// [`GROUP_BLOCKS`] blocks, not tracks, and `cylinders` holds its
    /// blocks.
    fba: bool,
    big_endian: bool,
    vrm: [u8; 3],
    options: u8,
    cylinders: u32,
    heads: u32,
    null_format: u8,
    compression: Compression,
    parameter: i16,
    l1: Vec<u64>,
    l2: Vec<Option<Vec<Entry>>>,
    /// The free spaces, by offset, none adjacent to another.
    free: Vec<(u64, u64)>,
    /// The end of the file.
    end: u64,
    /// Written since opened or closed: the header and free space are not
    /// current in the file.
    dirty: bool,
    /// The option "opened" is on in the file since `dirty`: not while the
    /// header, which has it off, may be there from a close that failed.
    marked: bool,
    /// The tracks whose entries point beyond the end of the file, in an
    /// image that was not closed: a failure of the host left the entry on
    /// the disk without its data. They cannot be read until they are
    /// written.
    damaged: BTreeSet<usize>,
    /// The file is synchronized with the host's disk: space an entry gave
    /// up is reused only after a synchronization, and the entries written
    /// since the last one are kept to be written again after one that
    /// failed.
    synchronized: Option<Unsynced>,
    /// The spaces of entries whose write failed, by the entry's offset in
    /// the file: the entry there may be the one that failed, so its space
    /// is free only once another is written in its place.
    doubted: BTreeMap<u64, Vec<(u64, u64)>>,
}

/// What a synchronization of an image's file has still to cover.
#[derive(Clone, Debug, Default)]
struct Unsynced {
    /// The spaces given up by entries that may not be on the disk: an
    /// entry there can still point to them.
    given_up: Vec<(u64, u64)>,
    /// The entries written, by their offset in the file.
    entries: BTreeMap<u64, Vec<u8>>,
    /// A synchronization failed, and the entries, which may be lost in the
    /// host's system, are not written again yet ([`Cckd::rewrite`]).
    lost: bool,
    /// Level 2 tables written to new space that no level 1 entry points
    /// to yet, by their index.
    tables: BTreeMap<usize, u64>,
}

/// A track's packed image in new space of the file, its entry not yet
/// set ([`Cckd::stage`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Staged {
    track: usize,
    entry: Entry,
}

impl Cckd {
    /// Bytes of an offset, a level 1 entry, a free block field.
    fn width(&self) -> usize {
        if self.wide { 8 } else { 4 }
    }

    /// Bytes of a level 2 entry.
    fn entry_size(&self) -> usize {
        if self.wide { 16 } else { 8 }
    }

    /// Bytes of a level 2 table.
    fn table_size(&self) -> u64 {
        (L2_ENTRIES * self.entry_size()) as u64
    }

    /// The smallest free space: a free block's two fields.
    fn min_free(&self) -> u64 {
        2 * self.width() as u64
    }

    fn get(&self, b: &[u8]) -> u64 {
        let mut v = 0u64;
        for i in 0..b.len() {
            let byte = if self.big_endian {
                b[i]
            } else {
                b[b.len() - 1 - i]
            };
            v = v << 8 | u64::from(byte);
        }
        v
    }

    fn put(&self, b: &mut [u8], v: u64) {
        let n = b.len();
        for i in 0..n {
            let byte = (v >> (8 * i)) as u8;
            if self.big_endian {
                b[n - 1 - i] = byte;
            } else {
                b[i] = byte;
            }
        }
    }

    fn entry_bytes(&self, e: Entry) -> Vec<u8> {
        let w = self.width();
        let mut b = vec![0u8; self.entry_size()];
        self.put(&mut b[..w], e.offset);
        self.put(&mut b[w..w + 2], u64::from(e.length));
        self.put(&mut b[w + 2..w + 4], u64::from(e.size));
        b
    }

    /// A new image of `cylinders` null tracks of format 1 (home address
    /// and R0), as `dasdinit -z -r` makes it but without any track
    /// written: the device header must already be in the file. Its option
    /// "opened" is on until the first close, as [`Self::create_as`] says.
    pub(crate) fn create<F: Write + Seek>(
        file: &mut F,
        wide: bool,
        heads: u32,
        cylinders: u32,
        compression: Compression,
    ) -> io::Result<Self> {
        Self::create_as(file, wide, heads, cylinders, false, compression)
    }

    /// A new CFBA image of `blocks` blocks, every group null (D140), as
    /// Hercules' `dasdinit -z` makes it but without its volume label:
    /// the null format 0, as Hercules writes it. The device header must
    /// already be in the file.
    pub(crate) fn create_fba<F: Write + Seek>(
        file: &mut F,
        blocks: u32,
        compression: Compression,
    ) -> io::Result<Self> {
        Self::create_as(file, false, 0, blocks, true, compression)
    }

    /// A new image, not closed: its header has the option "opened" from the
    /// first, and never said "closed" before the first close. So it needs
    /// no synchronization before the first write for a failure of the host
    /// to leave no image that says "closed" and is not whole.
    fn create_as<F: Write + Seek>(
        file: &mut F,
        wide: bool,
        heads: u32,
        cylinders: u32,
        fba: bool,
        compression: Compression,
    ) -> io::Result<Self> {
        let units = units(fba, cylinders, heads);
        let mut c = Self {
            wide,
            shadow: false,
            fba,
            big_endian: false,
            vrm: VRM_NEW,
            options: OPT_NEW,
            cylinders,
            heads,
            null_format: if fba { 0 } else { 1 },
            compression,
            parameter: -1,
            l1: vec![0; units.div_ceil(L2_ENTRIES)],
            l2: vec![None; units.div_ceil(L2_ENTRIES)],
            free: Vec::new(),
            end: 0,
            dirty: true,
            marked: false,
            damaged: BTreeSet::new(),
            synchronized: None,
            doubted: BTreeMap::new(),
        };
        c.end = L1_OFFSET + (c.l1.len() * c.width()) as u64;
        file.seek(SeekFrom::Start(L1_OFFSET))?;
        file.write_all(&vec![0u8; c.l1.len() * c.width()])?;
        c.write_header(file, &[], true)?;
        file.flush()?;
        c.marked = true;
        Ok(c)
    }

    /// A new shadow file of `base`, with no track in it: the level 1
    /// table all ones (D133). The device header must already be in the
    /// file.
    pub(crate) fn create_shadow<F: Write + Seek>(file: &mut F, base: &Self) -> io::Result<Self> {
        let groups = base.l1.len();
        let mut c = Self {
            wide: base.wide,
            shadow: true,
            fba: base.fba,
            big_endian: false,
            vrm: VRM_NEW,
            options: OPT_NEW,
            cylinders: base.cylinders,
            heads: base.heads,
            null_format: base.null_format,
            compression: base.compression,
            parameter: base.parameter,
            l1: vec![ones(base.wide); groups],
            l2: vec![None; groups],
            free: Vec::new(),
            end: 0,
            dirty: true,
            marked: false,
            damaged: BTreeSet::new(),
            synchronized: None,
            doubted: BTreeMap::new(),
        };
        c.end = L1_OFFSET + (groups * c.width()) as u64;
        file.seek(SeekFrom::Start(L1_OFFSET))?;
        file.write_all(&vec![0xFFu8; groups * c.width()])?;
        c.close(file)?;
        Ok(c)
    }

    /// Reads the layout of an image with `heads` tracks per cylinder.
    pub(crate) fn open<F: Read + Seek>(file: &mut F, wide: bool, heads: u32) -> io::Result<Self> {
        Self::open_as(file, wide, heads, false)
    }

    /// Reads the layout of an image, or of a shadow file if `shadow`.
    pub(crate) fn open_as<F: Read + Seek>(
        file: &mut F,
        wide: bool,
        heads: u32,
        shadow: bool,
    ) -> io::Result<Self> {
        Self::read_layout(file, wide, heads, shadow, false)
    }

    /// Reads the layout of a CFBA image, or of its shadow file if
    /// `shadow` (D140).
    pub(crate) fn open_fba<F: Read + Seek>(file: &mut F, shadow: bool) -> io::Result<Self> {
        Self::read_layout(file, false, 0, shadow, true)
    }

    fn read_layout<F: Read + Seek>(
        file: &mut F,
        wide: bool,
        heads: u32,
        shadow: bool,
        fba: bool,
    ) -> io::Result<Self> {
        let mut h = [0u8; CDH_SIZE];
        file.seek(SeekFrom::Start(CDH_OFFSET))?;
        file.read_exact(&mut h)?;
        let options = h[3];
        let mut c = Self {
            wide,
            shadow,
            fba,
            big_endian: options & OPT_BIG_ENDIAN != 0,
            vrm: [h[0], h[1], h[2]],
            options,
            cylinders: 0,
            heads,
            null_format: 0,
            compression: Compression::None,
            parameter: -1,
            l1: Vec::new(),
            l2: Vec::new(),
            free: Vec::new(),
            end: 0,
            dirty: false,
            marked: false,
            damaged: BTreeSet::new(),
            synchronized: None,
            doubted: BTreeMap::new(),
        };
        let l1_entries = c.get(&h[4..8]) as usize;
        let l2_entries = c.get(&h[8..12]) as usize;
        let (at, tail) = if wide { (12, 72) } else { (40, 44) };
        c.cylinders = u32::from_le_bytes(h[at..at + 4].try_into().unwrap());
        c.null_format = h[tail];
        c.compression = Compression::from_code(h[tail + 1])?;
        c.parameter = c.get(&h[tail + 2..tail + 4]) as u16 as i16;
        let tracks = units(fba, c.cylinders, heads);
        if l2_entries != L2_ENTRIES || c.cylinders == 0 || l1_entries < tracks.div_ceil(L2_ENTRIES)
        {
            return Err(invalid("invalid compressed device header"));
        }
        if c.null_format > 2 {
            return Err(invalid(format!(
                "unknown null track format {}",
                c.null_format
            )));
        }
        c.end = file.seek(SeekFrom::End(0))?;
        let w = c.width();
        let mut l1 = vec![0u8; l1_entries * w];
        file.seek(SeekFrom::Start(L1_OFFSET))?;
        file.read_exact(&mut l1)?;
        c.l1 = l1.chunks(w).map(|b| c.get(b)).collect();
        // The spaces in use: the headers and level 1 table, the level 2
        // tables, the track images.
        let mut used = vec![(0, L1_OFFSET + l1.len() as u64)];
        let table = c.table_size();
        for i in 0..c.l1.len() {
            let at = c.l1[i];
            if none(at, wide) {
                c.l2.push(None);
                continue;
            }
            if at + table > c.end {
                return Err(invalid("a level 2 table beyond the end of the file"));
            }
            used.push((at, table));
            let mut b = vec![0u8; table as usize];
            file.seek(SeekFrom::Start(at))?;
            file.read_exact(&mut b)?;
            let mut entries: Vec<Entry> = b
                .chunks(c.entry_size())
                .map(|e| Entry {
                    offset: c.get(&e[..w]),
                    length: c.get(&e[w..w + 2]) as u16,
                    size: c.get(&e[w + 2..w + 4]) as u16,
                })
                .collect();
            for (j, e) in entries.iter_mut().enumerate() {
                if none(e.offset, wide) {
                    continue;
                }
                if e.size < e.length || usize::from(e.length) < TRACK_HEADER_SIZE {
                    return Err(invalid("an invalid level 2 entry"));
                }
                if e.offset + u64::from(e.size) > c.end {
                    if !c.not_closed() {
                        return Err(invalid("an invalid level 2 entry"));
                    }
                    // The entry without its data: the track is damaged,
                    // and its entry takes no space.
                    c.damaged.insert(i * L2_ENTRIES + j);
                    *e = Entry::null(c.null_format);
                    continue;
                }
                used.push((e.offset, u64::from(e.size)));
            }
            c.l2.push(Some(entries));
        }
        used.sort_unstable();
        let mut at = 0;
        for (offset, size) in used {
            if offset < at {
                return Err(invalid(
                    "spaces of the image overlap (check it with cckdcdsk)",
                ));
            }
            if offset > at {
                c.free.push((at, offset - at));
            }
            at = offset + size;
        }
        if c.end > at {
            c.free.push((at, c.end - at));
        }
        Ok(c)
    }

    /// The cylinders of the image.
    pub(crate) fn cylinders(&self) -> u32 {
        self.cylinders
    }

    /// Whether the image is CCKD64.
    pub(crate) fn wide(&self) -> bool {
        self.wide
    }

    /// Whether the file has the track: a base has every track, a shadow
    /// those not marked with all ones (D133).
    pub(crate) fn has(&self, track: usize) -> bool {
        let i = track / L2_ENTRIES;
        if !self.shadow {
            return true;
        }
        match &self.l2[i] {
            Some(t) => t[track % L2_ENTRIES].offset != ones(self.wide),
            None => self.l1[i] != ones(self.wide),
        }
    }

    /// The geometry of the image, to compare a shadow with its base.
    pub(crate) fn geometry(&self) -> (bool, u32, u32, usize) {
        (self.wide, self.cylinders, self.heads, self.l1.len())
    }

    /// The entry of a track in a new level 2 table: a null track of the
    /// header's format, or in a shadow a track not in the file.
    fn fresh(&self) -> Entry {
        if self.shadow {
            Entry {
                offset: ones(self.wide),
                length: u16::MAX,
                size: u16::MAX,
            }
        } else {
            Entry::null(self.null_format)
        }
    }

    /// Whether a part of the image without a table has null tracks of
    /// the header's format: not in a shadow, where it has no tracks.
    fn nulls(&self, i: usize) -> bool {
        self.l2[i].is_none() && !(self.shadow && self.l1[i] == ones(self.wide))
    }

    /// The level 2 entry of a track.
    fn entry(&self, track: usize) -> Entry {
        match &self.l2[track / L2_ENTRIES] {
            Some(t) => t[track % L2_ENTRIES],
            None => Entry::null(self.null_format),
        }
    }

    /// The track image of a track of `track_size` bytes, with a zero
    /// first byte as in an uncompressed image.
    pub(crate) fn read_track<F: Read + Seek>(
        &self,
        file: &mut F,
        cylinder: u16,
        head: u16,
        track_size: usize,
    ) -> io::Result<Vec<u8>> {
        let track = cylinder as usize * self.heads as usize + head as usize;
        if self.damaged.contains(&track) {
            return Err(invalid(format!(
                "the track at cylinder {cylinder}, head {head} is damaged: \
                 its image is beyond the end of the file"
            )));
        }
        let e = self.entry(track);
        let mut image = vec![0u8];
        image.extend_from_slice(&cylinder.to_be_bytes());
        image.extend_from_slice(&head.to_be_bytes());
        if none(e.offset, self.wide) {
            image.extend(null_track(cylinder, head, e.length)?);
        } else {
            let mut b = vec![0u8; usize::from(e.length)];
            file.seek(SeekFrom::Start(e.offset))?;
            file.read_exact(&mut b)?;
            if b[1..5] != image[1..5] {
                return Err(invalid(format!(
                    "the image at cylinder {cylinder}, head {head} is of another track"
                )));
            }
            unpack(b[0], &b[TRACK_HEADER_SIZE..], track_size, &mut image)?;
        }
        if image.len() > track_size {
            return Err(invalid(format!(
                "the track at cylinder {cylinder}, head {head} is longer than a track"
            )));
        }
        image.resize(track_size, 0);
        Ok(image)
    }

    /// The blocks of a CFBA image's group (D140), [`GROUP_SIZE`] bytes:
    /// zeros for a null group, whatever its format. A short group, as
    /// the last one of the image can be, is filled with zeros.
    pub(crate) fn read_group<F: Read + Seek>(
        &self,
        file: &mut F,
        group: u32,
    ) -> io::Result<Vec<u8>> {
        let unit = group as usize;
        if self.damaged.contains(&unit) {
            return Err(invalid(format!(
                "block group {group} is damaged: its image is beyond the end of the file"
            )));
        }
        let e = self.entry(unit);
        let mut data = Vec::with_capacity(GROUP_SIZE);
        if !none(e.offset, self.wide) {
            let mut b = vec![0u8; usize::from(e.length)];
            file.seek(SeekFrom::Start(e.offset))?;
            file.read_exact(&mut b)?;
            if b[1..TRACK_HEADER_SIZE] != group.to_be_bytes() {
                return Err(invalid(format!(
                    "the image of block group {group} is of another group"
                )));
            }
            unpack(b[0], &b[TRACK_HEADER_SIZE..], GROUP_SIZE, &mut data)?;
            if data.len() > GROUP_SIZE {
                return Err(invalid(format!(
                    "block group {group} is longer than {GROUP_BLOCKS} blocks"
                )));
            }
        }
        data.resize(GROUP_SIZE, 0);
        Ok(data)
    }

    /// How this image's tracks are packed.
    pub(crate) fn packing(&self) -> Packing {
        Packing {
            compression: self.compression,
            parameter: self.parameter,
        }
    }

    /// Puts a packed track image in its place: a null track of the
    /// header's format in a part of the image that has no table yet takes
    /// nothing; else the table is made if there is none, the data go to
    /// new space of the file, the table's entry is written, and the
    /// track's old space is free.
    pub(crate) fn place<F: Read + Write + Seek>(
        &mut self,
        file: &mut F,
        cylinder: u16,
        head: u16,
        packed: Packed,
    ) -> io::Result<()> {
        let track = self.track(cylinder, head);
        self.place_unit(file, track, packed)
    }

    /// Puts a CFBA group packed by [`Packing::pack_group`] in its place,
    /// as [`Self::place`] a track.
    pub(crate) fn place_group<F: Read + Write + Seek>(
        &mut self,
        file: &mut F,
        group: u32,
        packed: Packed,
    ) -> io::Result<()> {
        self.place_unit(file, group as usize, packed)
    }

    fn place_unit<F: Read + Write + Seek>(
        &mut self,
        file: &mut F,
        track: usize,
        packed: Packed,
    ) -> io::Result<()> {
        let old = self.entry(track);
        let new = match packed {
            Packed::Null(f) if self.nulls(track / L2_ENTRIES) && f == self.null_format => {
                return Ok(());
            }
            Packed::Null(f) => {
                self.ensure_table(file, track)?;
                Entry::null(f)
            }
            Packed::Data(b) => {
                self.ensure_table(file, track)?;
                let length =
                    u16::try_from(b.len()).map_err(|_| invalid("a track image too long"))?;
                // Always to new space, as Hercules does: the old image
                // stays intact until the new one is in place.
                let (offset, size) = self.write_new(file, &b, false)?;
                Entry {
                    offset,
                    length,
                    size,
                }
            }
        };
        // In a shadow a track not in the file is never as it is to be.
        if new == old && self.settled(track) {
            return Ok(());
        }
        self.set_entry(file, track, new)?;
        if !none(old.offset, self.wide) && old.offset != new.offset {
            self.give_up(old.offset, u64::from(old.size));
        }
        Ok(())
    }

    /// The tracks whose images the file has unpacked, their records
    /// stored as they are: in an image that packs its tracks, what was
    /// written through and not packed since, and what packing does not
    /// make shorter.
    pub(crate) fn unpacked<F: Read + Seek>(&self, file: &mut F) -> io::Result<Vec<usize>> {
        let mut tracks = Vec::new();
        for (i, table) in self.l2.iter().enumerate() {
            for (j, e) in table.iter().flatten().enumerate() {
                if none(e.offset, self.wide) {
                    continue;
                }
                let mut code = [0u8];
                file.seek(SeekFrom::Start(e.offset))?;
                file.read_exact(&mut code)?;
                if code[0] == Compression::None.code() {
                    tracks.push(i * L2_ENTRIES + j);
                }
            }
        }
        Ok(tracks)
    }

    /// The tracks that cannot be read: their entries point beyond the
    /// end of the file ([`Self::open`] of an image that was not closed).
    pub(crate) fn damaged(&self) -> impl Iterator<Item = usize> + '_ {
        self.damaged.iter().copied()
    }

    /// The bytes of the spaces that entries gave up and that wait for a
    /// synchronization to be free.
    pub(crate) fn given_up(&self) -> u64 {
        self.synchronized
            .as_ref()
            .map_or(0, |u| u.given_up.iter().map(|g| g.1).sum())
    }

    /// Before [`Self::place`] in a synchronized image: if the track's
    /// part of the image needs a level 2 table, the table is written to
    /// new space, where nothing points to it yet. Whether it was; the
    /// caller then synchronizes the file and has the table adopted
    /// ([`Self::adopt_table`]), so that the level 1 entry never reaches
    /// the disk before its table.
    pub(crate) fn table_for<F: Write + Seek>(
        &mut self,
        file: &mut F,
        cylinder: u16,
        head: u16,
        packed: &Packed,
    ) -> io::Result<bool> {
        let track = cylinder as usize * self.heads as usize + head as usize;
        let i = track / L2_ENTRIES;
        if self.l2[i].is_some()
            || (self.nulls(i) && matches!(packed, Packed::Null(f) if *f == self.null_format))
        {
            return Ok(false);
        }
        self.stage_table(file, i)?;
        Ok(true)
    }

    /// Writes a level 2 table of null tracks to new space, for the part
    /// `i` of the image, unless one is staged already.
    fn stage_table<F: Write + Seek>(&mut self, file: &mut F, i: usize) -> io::Result<()> {
        let u = self.synchronized.as_ref().expect("a synchronized image");
        if u.tables.contains_key(&i) {
            return Ok(());
        }
        let entries = vec![self.fresh(); L2_ENTRIES];
        self.mark_opened(file)?;
        let offset = self.allocate_table()?;
        let bytes: Vec<u8> = entries.iter().flat_map(|e| self.entry_bytes(*e)).collect();
        if let Err(e) = write_at(file, offset, &bytes) {
            self.release(offset, self.table_size());
            return Err(e);
        }
        self.synchronized
            .as_mut()
            .expect("a synchronized image")
            .tables
            .insert(i, offset);
        Ok(())
    }

    /// Space for a level 2 table of a synchronized image, at an offset
    /// that is a multiple of the entry size: every entry then lies
    /// within one sector of the disk, and a disk that writes a sector
    /// whole or not at all writes an entry so. The first free space that
    /// has such a place, with none or at least the smallest free space
    /// left before and after it; else the end of the file.
    fn allocate_table(&mut self) -> io::Result<u64> {
        let (size, align, min) = (self.table_size(), self.entry_size() as u64, self.min_free());
        // From `from`, where what is left before is none or free space
        // on its own.
        let aligned = |from: u64| {
            let at = from.next_multiple_of(align);
            if at == from || at - from >= min {
                at
            } else {
                at + align
            }
        };
        let found = self.free.iter().enumerate().find_map(|(i, &(o, l))| {
            let end = aligned(o) + size;
            (end <= o + l && (end == o + l || o + l - end >= min)).then_some((i, aligned(o)))
        });
        match found {
            Some((i, at)) => {
                let (o, l) = self.free.remove(i);
                if o + l > at + size {
                    self.free.insert(i, (at + size, o + l - (at + size)));
                }
                if at > o {
                    self.free.insert(i, (o, at - o));
                }
                Ok(at)
            }
            None => {
                let (end, at) = (self.end, aligned(self.end));
                self.named(at + size)?;
                self.end = at + size;
                if at > end {
                    self.release(end, at - end);
                }
                Ok(at)
            }
        }
    }

    /// Sets the level 1 entry of the table staged for the part of the
    /// image that has `track`, if it has none: the table is on the disk.
    pub(crate) fn adopt_table<F: Write + Seek>(
        &mut self,
        file: &mut F,
        track: usize,
    ) -> io::Result<()> {
        let i = track / L2_ENTRIES;
        if self.l2[i].is_some() {
            return Ok(());
        }
        let offset = self
            .synchronized
            .as_mut()
            .and_then(|u| u.tables.remove(&i))
            .expect("a table staged for the track");
        let mut b = vec![0u8; self.width()];
        self.put(&mut b, offset);
        let at = L1_OFFSET + (i * self.width()) as u64;
        self.write_entry(file, at, &b, Some((offset, self.table_size())))?;
        self.l1[i] = offset;
        self.l2[i] = Some(vec![self.fresh(); L2_ENTRIES]);
        Ok(())
    }

    /// The bytes of the free spaces that a close puts in the chain.
    #[cfg(test)]
    pub(crate) fn free_bytes(&self) -> u64 {
        let min = self.min_free();
        self.free.iter().map(|f| f.1).filter(|&l| l >= min).sum()
    }

    /// Whether the tables, as they were opened from a file of `length`
    /// bytes, agree with `header`, the file's compressed device header:
    /// the size and the free space.
    #[cfg(test)]
    pub(crate) fn agrees(&self, header: &[u8], length: u64, what: &str) {
        let field = |at: usize, wide: usize| {
            let at = if self.wide { wide } else { at };
            self.get(&header[at..at + self.width()])
        };
        assert_eq!(field(12, 16), length, "{what}: the size in the header");
        assert_eq!(field(24, 40), self.free_bytes(), "{what}: the free space");
    }

    /// The free spaces too short for the chain: lost to it.
    #[cfg(test)]
    pub(crate) fn fragments(&self) -> usize {
        let min = self.min_free();
        self.free.iter().filter(|f| f.1 < min).count()
    }

    /// The number of a track.
    pub(crate) fn track(&self, cylinder: u16, head: u16) -> usize {
        cylinder as usize * self.heads as usize + head as usize
    }

    /// From now on the image's file is synchronized with the host's disk
    /// ([`Self::synced`]): the space an entry gives up is reused only
    /// after a synchronization, since until then the entry on the disk
    /// can still point to it.
    pub(crate) fn synchronize(&mut self) {
        self.synchronized.get_or_insert_with(Unsynced::default);
    }

    /// The space of an entry that was replaced: free at once, or after
    /// the next synchronization of a synchronized image.
    fn give_up(&mut self, offset: u64, size: u64) {
        match &mut self.synchronized {
            Some(u) => u.given_up.push((offset, size)),
            None => self.release(offset, size),
        }
    }

    /// Writes the entry `bytes` of a table at `at` of the file, which
    /// points to `space`, if to any. If that fails, the file may have it
    /// or not: its space stays taken until another entry is written there.
    fn write_entry<F: Write + Seek>(
        &mut self,
        file: &mut F,
        at: u64,
        bytes: &[u8],
        space: Option<(u64, u64)>,
    ) -> io::Result<()> {
        if let Err(e) = write_at(file, at, bytes) {
            // Of one without space too: the file may have it.
            self.doubted.entry(at).or_default().extend(space);
            return Err(e);
        }
        if let Some(u) = &mut self.synchronized {
            u.entries.insert(at, bytes.to_vec());
        }
        for (offset, size) in self.doubted.remove(&at).unwrap_or_default() {
            self.give_up(offset, size);
        }
        Ok(())
    }

    /// Before a close: writes the entries again whose last write failed,
    /// as the image knows them, so that the spaces of the failed ones are
    /// free, and frees the tables staged for tracks that were not written.
    /// Whether anything was written.
    pub(crate) fn settle<F: Write + Seek>(&mut self, file: &mut F) -> io::Result<bool> {
        let table = self.table_size();
        if let Some(u) = &mut self.synchronized {
            for (_, offset) in std::mem::take(&mut u.tables) {
                self.release(offset, table);
            }
        }
        let doubted: Vec<u64> = self.doubted.keys().copied().collect();
        for &at in &doubted {
            let l1 = (at - L1_OFFSET) as usize / self.width();
            let bytes = if l1 < self.l1.len() {
                let mut b = vec![0u8; self.width()];
                self.put(&mut b, self.l1[l1]);
                b
            } else {
                let i = (0..self.l1.len())
                    .find(|&i| {
                        self.l2[i].is_some() && (self.l1[i]..self.l1[i] + table).contains(&at)
                    })
                    .expect("the table of an entry");
                let j = (at - self.l1[i]) as usize / self.entry_size();
                self.entry_bytes(self.entry(i * L2_ENTRIES + j))
            };
            self.mark_opened(file)?;
            self.write_entry(file, at, &bytes, None)?;
        }
        Ok(!doubted.is_empty())
    }

    /// Writes a packed track image to new space of the file: its offset
    /// and size. The space of a write that fails is free: nothing points
    /// to it. `exact` as in [`Self::allocate`].
    fn write_new<F: Write + Seek>(
        &mut self,
        file: &mut F,
        b: &[u8],
        exact: bool,
    ) -> io::Result<(u64, u16)> {
        self.mark_opened(file)?;
        let (offset, size) = self.allocate(b.len() as u64, exact)?;
        // With the rest taken with it: free space that a failed write
        // left can lie beyond the end of the file, and an entry whose
        // space the file does not have to its end is none.
        let mut b = b.to_vec();
        b.resize(usize::from(size), 0);
        if let Err(e) = write_at(file, offset, &b) {
            self.release(offset, u64::from(size));
            return Err(e);
        }
        Ok((offset, size))
    }

    /// Whether the file has the track's entry as the image knows it, so
    /// that the same one need not be written: not of a track that is not
    /// in a shadow or is damaged, nor after a write of its entry failed,
    /// which the file may have all the same.
    fn settled(&self, track: usize) -> bool {
        self.has(track)
            && !self.damaged.contains(&track)
            && !self.doubted.contains_key(&self.entry_at(track))
    }

    /// Where the file has the level 2 entry of a track that has a table.
    fn entry_at(&self, track: usize) -> u64 {
        self.l1[track / L2_ENTRIES] + (track % L2_ENTRIES * self.entry_size()) as u64
    }

    /// Whether the image's entries can name every offset of a file that
    /// ends at `end`: those of a CCKD or CFBA image have 32 bits, and all
    /// ones is no offset.
    fn named(&self, end: u64) -> io::Result<()> {
        if !self.wide && end > u64::from(u32::MAX) {
            return Err(io::Error::new(
                io::ErrorKind::StorageFull,
                "the image is full: its format, unlike cckd64, holds less than 4 GiB",
            ));
        }
        Ok(())
    }

    /// The file was synchronized with the host's disk: the entries
    /// written are there, and the spaces they gave up are free.
    pub(crate) fn synced(&mut self) {
        let Some(u) = &mut self.synchronized else {
            return;
        };
        u.entries.clear();
        u.lost = false;
        for (offset, size) in std::mem::take(&mut u.given_up) {
            self.release(offset, size);
        }
    }

    /// A synchronization failed. The host's system may have dropped what
    /// was written since the last one, so the entries are written again
    /// ([`Self::rewrite`]).
    pub(crate) fn sync_failed(&mut self) {
        let table = self.table_size();
        let Some(u) = &mut self.synchronized else {
            return;
        };
        u.lost = true;
        // The option "opened" may be lost as well.
        self.marked = false;
        // A table that nothing points to yet may be lost as well: it is
        // made anew when a track needs it.
        for (_, offset) in std::mem::take(&mut u.tables) {
            self.release(offset, table);
        }
    }

    /// Whether anything was written since the image was opened or closed.
    pub(crate) fn dirty(&self) -> bool {
        self.dirty
    }

    /// After a synchronization that failed: writes the entries again that
    /// it may have lost, and the track images they point to, which may be
    /// as new ([`Fsync::Within`](crate::ckd::Fsync::Within)) and are read
    /// from the file: right after the failure the host's system still has
    /// them in storage, as a rule. A table is on the disk before the entry
    /// that points to it, and so is a track image without `data`, with
    /// [`Fsync::Always`](crate::ckd::Fsync::Always): the entries alone are
    /// written then. If this fails, it is done before the next
    /// synchronization.
    pub(crate) fn rewrite<F: Read + Write + Seek>(
        &mut self,
        file: &mut F,
        data: bool,
    ) -> io::Result<()> {
        let Some(u) = self.synchronized.as_ref().filter(|u| u.lost) else {
            return Ok(());
        };
        let (w, tables) = (
            self.width(),
            L1_OFFSET + (self.l1.len() * self.width()) as u64,
        );
        // One that fails, as a track that cannot be read, keeps no other
        // from the disk; the first error is told.
        let mut done = Ok(());
        for (&at, bytes) in &u.entries {
            let offset = self.get(&bytes[..w]);
            let data = if data && at >= tables && !none(offset, self.wide) {
                write_again(file, offset, self.get(&bytes[w..w + 2]) as usize)
            } else {
                Ok(())
            };
            done = done.and(data).and(write_at(file, at, bytes));
        }
        if let Some(u) = &mut self.synchronized {
            u.lost = done.is_err();
        }
        done
    }

    /// Writes a packed track image to new space of the file without
    /// setting its entry: the first half of [`Self::place`], for a
    /// synchronized image, whose entry may only point to data that are on
    /// the disk ([`Self::apply`] after a synchronization). A part of the
    /// image without a table gets one in new space, which nothing points
    /// to yet either. None if the track is as it is to be.
    pub(crate) fn stage<F: Read + Write + Seek>(
        &mut self,
        file: &mut F,
        cylinder: u16,
        head: u16,
        packed: Packed,
    ) -> io::Result<Option<Staged>> {
        let track = cylinder as usize * self.heads as usize + head as usize;
        let i = track / L2_ENTRIES;
        let old = self.entry(track);
        let entry = match packed {
            Packed::Null(f) if self.nulls(i) && f == self.null_format => {
                return Ok(None);
            }
            Packed::Null(f) => Entry::null(f),
            Packed::Data(b) => {
                let length =
                    u16::try_from(b.len()).map_err(|_| invalid("a track image too long"))?;
                let (offset, size) = self.write_new(file, &b, false)?;
                Entry {
                    offset,
                    length,
                    size,
                }
            }
        };
        if entry == old && self.settled(track) {
            return Ok(None);
        }
        let staged = Staged { track, entry };
        if self.l2[i].is_none()
            && let Err(e) = self.stage_table(file, i)
        {
            self.abandon(staged);
            return Err(e);
        }
        Ok(Some(staged))
    }

    /// Sets the entry of a staged track, whose data are on the disk: the
    /// second half of [`Self::place`]. A table staged for its part of the
    /// image gets its level 1 entry first. The track's old space is given
    /// up. After a failure the staged track is gone, its space seen to:
    /// it is not to be abandoned.
    pub(crate) fn apply<F: Write + Seek>(
        &mut self,
        file: &mut F,
        staged: Staged,
    ) -> io::Result<()> {
        if let Err(e) = self.adopt_table(file, staged.track) {
            self.abandon(staged);
            return Err(e);
        }
        let old = self.entry(staged.track);
        self.set_entry(file, staged.track, staged.entry)?;
        if !none(old.offset, self.wide) && old.offset != staged.entry.offset {
            self.give_up(old.offset, u64::from(old.size));
        }
        Ok(())
    }

    /// A staged track is not to be: its space, which no entry points to,
    /// is free.
    pub(crate) fn abandon(&mut self, staged: Staged) {
        if !none(staged.entry.offset, self.wide) {
            self.release(staged.entry.offset, u64::from(staged.entry.size));
        }
    }

    /// Makes sure the track has a level 2 table: a new one has null
    /// tracks of the header's format.
    fn ensure_table<F: Write + Seek>(&mut self, file: &mut F, track: usize) -> io::Result<()> {
        let i = track / L2_ENTRIES;
        if self.l2[i].is_some() {
            return Ok(());
        }
        let entries = vec![self.fresh(); L2_ENTRIES];
        let bytes: Vec<u8> = entries.iter().flat_map(|e| self.entry_bytes(*e)).collect();
        // Exactly: an entry of level 1 has no size to tell of a rest.
        let (offset, size) = self.write_new(file, &bytes, true)?;
        let mut b = vec![0u8; self.width()];
        self.put(&mut b, offset);
        let at = L1_OFFSET + (i * self.width()) as u64;
        self.write_entry(file, at, &b, Some((offset, u64::from(size))))?;
        self.l1[i] = offset;
        self.l2[i] = Some(entries);
        Ok(())
    }

    /// Sets the level 2 entry of a track that has a table. If that fails,
    /// the track keeps its entry, and the space of `e` is seen to
    /// ([`Self::write_entry`]).
    fn set_entry<F: Write + Seek>(
        &mut self,
        file: &mut F,
        track: usize,
        e: Entry,
    ) -> io::Result<()> {
        let (i, j) = (track / L2_ENTRIES, track % L2_ENTRIES);
        let space = (!none(e.offset, self.wide)).then_some((e.offset, u64::from(e.size)));
        if let Err(error) = self.mark_opened(file) {
            if let Some((offset, size)) = space {
                self.release(offset, size);
            }
            return Err(error);
        }
        let (at, bytes) = (self.entry_at(track), self.entry_bytes(e));
        self.write_entry(file, at, &bytes, space)?;
        self.l2[i].as_mut().expect("a level 2 table")[j] = e;
        self.damaged.remove(&track);
        Ok(())
    }

    /// Space of `length` bytes: the first free space it fits in, or at
    /// the end of the file; with its size. Unless `exact`, a rest of a
    /// free space too short to be free space on its own is taken with it
    /// (as imbedded free space of a track image). Not in a CCKD64 image:
    /// Hercules' `cckdcdsk64` reports a track image with imbedded free
    /// space as a free space error (black box, SDL 4.9.1), so there a
    /// free space is taken only if what is left of it is none or free
    /// space on its own.
    fn allocate(&mut self, length: u64, exact: bool) -> io::Result<(u64, u16)> {
        let min = self.min_free();
        let exact = exact || self.wide;
        let fits = |l: u64| l == length || l >= length + min || (!exact && l >= length);
        let found = self
            .free
            .iter()
            .position(|&(_, l)| fits(l) && (l - length >= min || l <= 0xFFFF));
        let (offset, size) = match found {
            Some(i) => {
                let (o, l) = self.free[i];
                if l - length >= min {
                    self.free[i] = (o + length, l - length);
                    (o, length)
                } else {
                    self.free.remove(i);
                    (o, l)
                }
            }
            None => {
                // At the end of the file, from a free space at its end too
                // short for it.
                let last = self.free.last().copied();
                let last = last.filter(|&(o, l)| o + l == self.end && l < length);
                let o = last.map_or(self.end, |(o, _)| o);
                self.named(o + length)?;
                if last.is_some() {
                    self.free.pop();
                }
                self.end = o + length;
                (o, length)
            }
        };
        let size = u16::try_from(size).map_err(|_| invalid("a space too large"))?;
        Ok((offset, size))
    }

    /// Frees space, merging it with adjacent free space.
    fn release(&mut self, offset: u64, size: u64) {
        let i = self.free.partition_point(|&(o, _)| o < offset);
        self.free.insert(i, (offset, size));
        if i + 1 < self.free.len() && offset + size == self.free[i + 1].0 {
            self.free[i].1 += self.free[i + 1].1;
            self.free.remove(i + 1);
        }
        if i > 0 && self.free[i - 1].0 + self.free[i - 1].1 == offset {
            self.free[i - 1].1 += self.free[i].1;
            self.free.remove(i);
        }
    }

    /// Whether the image was not closed when it was opened, and not closed
    /// since: the option "opened" was on in the file (a run that ended
    /// without closing it, or one that has it open).
    pub(crate) fn not_closed(&self) -> bool {
        self.options & OPT_OPENED != 0
    }

    /// The next close writes the free space and the header whether
    /// anything was written or not: the option "opened" goes off.
    pub(crate) fn mark_repair(&mut self) {
        self.dirty = true;
    }

    /// Before the first write: the option "opened" in the file. Whether
    /// it was written now.
    pub(crate) fn mark_opened<F: Write + Seek>(&mut self, file: &mut F) -> io::Result<bool> {
        if self.dirty && self.marked {
            return Ok(false);
        }
        // The file may have it although the write fails: a close is due.
        self.dirty = true;
        write_at(file, CDH_OFFSET + 3, &[self.options | OPT_OPENED])?;
        self.marked = true;
        Ok(true)
    }

    /// Before a close: the free space at the image's end that the file
    /// does not have, left by writes that failed, is none.
    fn trim<F: Seek>(&mut self, file: &mut F) -> io::Result<()> {
        let file_end = file.seek(SeekFrom::End(0))?;
        if let Some(&(offset, length)) = self.free.last()
            && offset + length == self.end
            && self.end > file_end
        {
            self.free.pop();
            self.end = file_end.max(offset);
            if self.end > offset {
                self.free.push((offset, self.end - offset));
            }
        }
        Ok(())
    }

    /// Writes the free space chain and the header if anything was
    /// written, after [`Self::settle`].
    pub(crate) fn close<F: Write + Seek>(&mut self, file: &mut F) -> io::Result<()> {
        self.settle(file)?;
        self.close_with(file, |_| Ok(()))
    }

    /// As [`Self::close`], with `between` called after the free space
    /// chain is written and before the header: a synchronized image's
    /// header, which says that the chain holds, goes to the disk after
    /// the chain.
    pub(crate) fn close_with<F: Write + Seek>(
        &mut self,
        file: &mut F,
        between: impl FnOnce(&mut F) -> io::Result<()>,
    ) -> io::Result<()> {
        if !self.dirty {
            return Ok(());
        }
        self.trim(file)?;
        let w = self.width();
        let min = self.min_free();
        let chain: Vec<(u64, u64)> = self.free.iter().copied().filter(|f| f.1 >= min).collect();
        for (k, &(offset, length)) in chain.iter().enumerate() {
            let next = chain.get(k + 1).map_or(0, |f| f.0);
            let mut b = vec![0u8; 2 * w];
            self.put(&mut b[..w], next);
            self.put(&mut b[w..], length);
            file.seek(SeekFrom::Start(offset))?;
            file.write_all(&b)?;
        }
        between(file)?;
        self.options &= !OPT_OPENED;
        self.marked = false;
        self.write_header(file, &chain, false)?;
        file.flush()?;
        self.dirty = false;
        Ok(())
    }

    /// Writes the compressed device header with the free space `chain`, its
    /// option "opened" on or as the image has it.
    fn write_header<F: Write + Seek>(
        &self,
        file: &mut F,
        chain: &[(u64, u64)],
        opened: bool,
    ) -> io::Result<()> {
        let total: u64 = chain.iter().map(|f| f.1).sum();
        let largest = chain.iter().map(|f| f.1).max().unwrap_or(0);
        let imbedded: u64 = self
            .l2
            .iter()
            .flatten()
            .flatten()
            .filter(|e| !none(e.offset, self.wide))
            .map(|e| u64::from(e.size - e.length))
            .sum();
        let mut h = [0u8; CDH_SIZE];
        h[..3].copy_from_slice(&self.vrm);
        h[3] = self.options | if opened { OPT_OPENED } else { 0 };
        self.put(&mut h[4..8], self.l1.len() as u64);
        self.put(&mut h[8..12], L2_ENTRIES as u64);
        let fields = [
            self.end,
            self.end - total,
            chain.first().map_or(0, |f| f.0),
            total,
            largest,
            chain.len() as u64,
            imbedded,
        ];
        let cylinders = self.cylinders.to_le_bytes();
        let tail = if self.wide {
            h[12..16].copy_from_slice(&cylinders);
            for (k, v) in fields.iter().enumerate() {
                self.put(&mut h[16 + 8 * k..24 + 8 * k], *v);
            }
            72
        } else {
            for (k, v) in fields.iter().enumerate() {
                self.put(&mut h[12 + 4 * k..16 + 4 * k], *v);
            }
            h[40..44].copy_from_slice(&cylinders);
            44
        };
        h[tail] = self.null_format;
        h[tail + 1] = self.compression.code();
        self.put(&mut h[tail + 2..tail + 4], self.parameter as u16 as u64);
        write_at(file, CDH_OFFSET, &h)
    }
}

/// Reads `length` bytes at `at` of the file and writes them there again,
/// for the next synchronization with the host's disk.
pub(crate) fn write_again<F: Read + Write + Seek>(
    file: &mut F,
    at: u64,
    length: usize,
) -> io::Result<()> {
    let mut b = vec![0; length];
    file.seek(SeekFrom::Start(at))?;
    file.read_exact(&mut b)?;
    write_at(file, at, &b)
}

/// Writes `bytes` at `at` of the file.
fn write_at<F: Write + Seek>(file: &mut F, at: u64, bytes: &[u8]) -> io::Result<()> {
    file.seek(SeekFrom::Start(at))?;
    file.write_all(bytes)
}

/// How the tracks of a compressed image are packed: its compression and
/// the compression's parameter. Packing needs neither the file nor the
/// image's tables, so that a track can be packed while the image is in
/// use.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Packing {
    compression: Compression,
    parameter: i16,
}

impl Packed {
    /// Whether the track's records are stored as they are: there is
    /// nothing to pack, or packing did not make them shorter.
    pub(crate) fn stored(&self) -> bool {
        matches!(self, Self::Data(b) if b[0] == Compression::None.code())
    }
}

/// A track image packed for the file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Packed {
    /// A null track of this format: it takes no space.
    Null(u8),
    /// The track header with the compression code, and the records,
    /// compressed or not.
    Data(Vec<u8>),
}

impl Packing {
    /// Whether this packing compresses.
    pub(crate) fn compresses(self) -> bool {
        self.compression != Compression::None
    }

    /// The packing that leaves the records as they are: a track image
    /// unpacked, as a track is written through.
    pub(crate) fn plain(self) -> Self {
        Self {
            compression: Compression::None,
            ..self
        }
    }

    /// Packs a CFBA group's blocks, [`GROUP_SIZE`] bytes (D140): the
    /// 5-byte header of the compression and the group's number (big
    /// endian), then the blocks, compressed or not; a group of zeros is
    /// null, as the groups of a new image are.
    pub(crate) fn pack_group(self, group: u32, blocks: &[u8]) -> io::Result<Packed> {
        if blocks.iter().all(|&b| b == 0) {
            return Ok(Packed::Null(0));
        }
        let (code, data) = self.compress(blocks)?;
        let mut b = Vec::with_capacity(TRACK_HEADER_SIZE + data.len());
        b.push(code);
        b.extend_from_slice(&group.to_be_bytes());
        b.extend_from_slice(&data);
        Ok(Packed::Data(b))
    }

    /// Packs a track image (of the track size, with its home address).
    pub(crate) fn pack(self, cylinder: u16, head: u16, image: &[u8]) -> io::Result<Packed> {
        let records = &image[TRACK_HEADER_SIZE..TRACK_HEADER_SIZE + records_length(image)?];
        if let Some(f) = null_format(cylinder, head, records) {
            return Ok(Packed::Null(f));
        }
        let (code, data) = self.compress(records)?;
        let mut b = Vec::with_capacity(TRACK_HEADER_SIZE + data.len());
        b.push(code);
        b.extend_from_slice(&image[1..TRACK_HEADER_SIZE]);
        b.extend_from_slice(&data);
        if u16::try_from(b.len()).is_err() {
            return Err(invalid("a track image too long"));
        }
        Ok(Packed::Data(b))
    }

    /// The track's records compressed, with the compression code; stored
    /// uncompressed if compression does not make them shorter.
    fn compress(self, records: &[u8]) -> io::Result<(u8, Vec<u8>)> {
        let data = match self.compression {
            Compression::None => None,
            Compression::Zlib => {
                let level = match self.parameter {
                    p @ 0..=9 => flate2::Compression::new(p as u32),
                    _ => flate2::Compression::default(),
                };
                let mut z = flate2::write::ZlibEncoder::new(Vec::new(), level);
                z.write_all(records)?;
                Some(z.finish()?)
            }
            Compression::Bzip2 => {
                let level = match self.parameter {
                    p @ 1..=9 => bzip2::Compression::new(p as u32),
                    _ => bzip2::Compression::default(),
                };
                let mut z = bzip2::write::BzEncoder::new(Vec::new(), level);
                z.write_all(records)?;
                Some(z.finish()?)
            }
        };
        Ok(match data {
            Some(d) if d.len() < records.len() => (self.compression.code(), d),
            _ => (0, records.to_vec()),
        })
    }
}

/// Appends the data of a unit's image to `out`, uncompressed by `code`:
/// at most `limit` bytes and one more, so that a longer one is told
/// without unpacking all of it.
fn unpack(code: u8, data: &[u8], limit: usize, out: &mut Vec<u8>) -> io::Result<()> {
    let limit = limit as u64 + 1;
    match Compression::from_code(code)? {
        Compression::None => out.extend_from_slice(data),
        Compression::Zlib => {
            flate2::read::ZlibDecoder::new(data)
                .take(limit)
                .read_to_end(out)?;
        }
        Compression::Bzip2 => {
            bzip2::read::BzDecoder::new(data)
                .take(limit)
                .read_to_end(out)?;
        }
    }
    Ok(())
}

/// The length of the records of a track image, from R0 to the end of
/// the end-of-track marker.
fn records_length(image: &[u8]) -> io::Result<usize> {
    let mut at = TRACK_HEADER_SIZE;
    loop {
        let count = image
            .get(at..at + COUNT_SIZE)
            .ok_or_else(|| invalid("no end-of-track marker"))?;
        if count == END_OF_TRACK {
            return Ok(at + COUNT_SIZE - TRACK_HEADER_SIZE);
        }
        at += COUNT_SIZE
            + usize::from(count[5])
            + usize::from(u16::from_be_bytes([count[6], count[7]]));
    }
}

/// A count field.
fn count(cylinder: u16, head: u16, record: u8, key: u8, data: u16) -> [u8; COUNT_SIZE] {
    let [c0, c1] = cylinder.to_be_bytes();
    let [h0, h1] = head.to_be_bytes();
    let [d0, d1] = data.to_be_bytes();
    [c0, c1, h0, h1, record, key, d0, d1]
}

/// The records of a null track of a format, without the home address.
fn null_track(cylinder: u16, head: u16, format: u16) -> io::Result<Vec<u8>> {
    let mut b = count(cylinder, head, 0, 0, 8).to_vec();
    b.extend_from_slice(&[0; 8]);
    match format {
        0 => b.extend_from_slice(&count(cylinder, head, 1, 0, 0)),
        1 => {}
        2 => {
            for r in 1..=12 {
                b.extend_from_slice(&count(cylinder, head, r, 0, 4096));
                b.extend_from_slice(&[0; 4096]);
            }
        }
        f => return Err(invalid(format!("unknown null track format {f}"))),
    }
    b.extend_from_slice(&END_OF_TRACK);
    Ok(b)
}

/// The null track format of records, if they are a null track of
/// format 0 or 1.
fn null_format(cylinder: u16, head: u16, records: &[u8]) -> Option<u8> {
    (0..=1).find(|&f| null_track(cylinder, head, u16::from(f)).is_ok_and(|n| n == records))
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;
    use std::sync::{Arc, Mutex};

    use super::*;
    use crate::ckd::{CkdImage, Format, Header, Record, Track};

    const SIZE: usize = 13312;

    fn header() -> Header {
        Header {
            heads: 19,
            track_size: SIZE as u32,
            device_type: 0x30,
            serial: *b"000000000001",
        }
    }

    fn track(c: u16, h: u16, data: &[&[u8]]) -> Vec<u8> {
        let mut t = Track::empty(c, h);
        for (r, d) in data.iter().enumerate() {
            t.records.push(Record {
                overflow: false,
                cylinder: c,
                head: h,
                record: r as u8 + 1,
                key: Vec::new(),
                data: d.to_vec(),
            });
        }
        t.to_bytes(SIZE).unwrap()
    }

    fn noise(n: usize) -> Vec<u8> {
        let mut x = 0x2545_F491_4F6C_DD1Du64;
        (0..n)
            .map(|_| {
                x ^= x << 13;
                x ^= x >> 7;
                x ^= x << 17;
                x as u8
            })
            .collect()
    }

    fn bytes(image: CkdImage<Cursor<Vec<u8>>>) -> Vec<u8> {
        image.into_inner().unwrap().into_inner()
    }

    /// Writes a track through the cache to the file at once.
    fn put(image: &mut CkdImage<Cursor<Vec<u8>>>, c: u16, h: u16, t: &[u8]) {
        image.write_track(c, h, t).unwrap();
        image.write_back(None).unwrap();
    }

    /// A null track of the image's own format, where the image has no
    /// table yet, takes nothing of the file; one of the other format gets
    /// a table and is read back as it was written.
    #[test]
    fn null_tracks_are_placed_by_their_format() {
        let mut image = CkdImage::create_compressed(
            Cursor::new(Vec::new()),
            header(),
            3,
            Format::Compressed,
            Compression::Zlib,
        )
        .unwrap();
        // The image's format is 1: home address and R0 alone.
        put(&mut image, 2, 3, &track(2, 3, &[]));
        let before = bytes(image).len();
        let image = CkdImage::create_compressed(
            Cursor::new(Vec::new()),
            header(),
            3,
            Format::Compressed,
            Compression::Zlib,
        )
        .unwrap();
        let untouched = bytes(image).len();
        assert_eq!(before, untouched);
        // Format 0, with an empty R1: a table, and the track as written.
        let mut image = CkdImage::create_compressed(
            Cursor::new(Vec::new()),
            header(),
            3,
            Format::Compressed,
            Compression::Zlib,
        )
        .unwrap();
        let with_r1 = track(2, 3, &[&[]]);
        put(&mut image, 2, 3, &with_r1);
        let file = bytes(image);
        assert!(file.len() > untouched);
        let mut image = CkdImage::open(Cursor::new(file)).unwrap();
        assert_eq!(image.read_track(2, 3).unwrap(), with_r1);
        assert_eq!(image.read_track(2, 4).unwrap(), track(2, 4, &[]));
    }

    /// Packing needs neither the file nor the tables: a null track is
    /// its format, records that compress get the compression's code, and
    /// records that do not are kept as they are, with code 0.
    #[test]
    fn a_track_is_packed_without_the_image() {
        let zlib = Packing {
            compression: Compression::Zlib,
            parameter: -1,
        };
        // Home address and R0 alone are format 1, with an empty R1 format 0.
        assert_eq!(zlib.pack(2, 3, &track(2, 3, &[])).unwrap(), Packed::Null(1));
        assert_eq!(
            zlib.pack(2, 3, &track(2, 3, &[&[]])).unwrap(),
            Packed::Null(0)
        );
        let zeros = track(2, 3, &[&[0u8; 4000]]);
        let Packed::Data(b) = zlib.pack(2, 3, &zeros).unwrap() else {
            panic!("not a null track");
        };
        assert_eq!(b[0], Compression::Zlib.code());
        assert_eq!(b[1..TRACK_HEADER_SIZE], zeros[1..TRACK_HEADER_SIZE]);
        assert!(b.len() < 200);
        let random = track(2, 3, &[&noise(4000)]);
        let length = TRACK_HEADER_SIZE + records_length(&random).unwrap();
        for packing in [
            zlib,
            Packing {
                compression: Compression::None,
                parameter: 0,
            },
        ] {
            let Packed::Data(b) = packing.pack(2, 3, &random).unwrap() else {
                panic!("not a null track");
            };
            assert_eq!(b[0], 0);
            assert_eq!(b[1..], random[1..length]);
        }
        // What is placed is what a write of the track places.
        let mut direct = CkdImage::create_compressed(
            Cursor::new(Vec::new()),
            header(),
            3,
            Format::Compressed,
            Compression::Zlib,
        )
        .unwrap();
        put(&mut direct, 2, 3, &zeros);
        assert_eq!(direct.read_track(2, 3).unwrap(), zeros);
    }

    #[test]
    fn writes_and_reads_tracks() {
        for (format, compression) in [
            (Format::Compressed, Compression::Zlib),
            (Format::Compressed, Compression::Bzip2),
            (Format::Compressed64, Compression::None),
            (Format::Compressed64, Compression::Zlib),
        ] {
            let cursor = Cursor::new(Vec::new());
            let mut image =
                CkdImage::create_compressed(cursor, header(), 30, format, compression).unwrap();
            assert_eq!(image.format(), format);
            assert_eq!(image.cylinders(), 30);
            assert_eq!(
                Track::parse(&image.read_track(29, 18).unwrap()).unwrap(),
                Track::empty(29, 18)
            );
            let a = track(0, 1, &[&[0x40; 4000], b"IPL"]);
            let b = track(20, 3, &[&noise(3000)]);
            image.write_track(0, 1, &a).unwrap();
            image.write_track(20, 3, &b).unwrap();
            assert_eq!(image.read_track(0, 1).unwrap(), a);
            let bytes = bytes(image);
            let mut image = CkdImage::open(Cursor::new(bytes)).unwrap();
            assert_eq!(image.format(), format);
            assert_eq!(image.read_track(0, 1).unwrap(), a);
            assert_eq!(image.read_track(20, 3).unwrap(), b);
            assert_eq!(
                image.read_track(0, 2).unwrap(),
                Track::empty(0, 2).to_bytes(SIZE).unwrap()
            );
            // The compressible track is compressed, the noise is not.
            let c = image.tables();
            let e = c.entry(1);
            assert!(usize::from(e.length) < 1000 || compression == Compression::None);
            assert!(usize::from(c.entry(20 * 19 + 3).length) > 3000);
        }
    }

    #[test]
    fn free_space_is_reused_and_kept() {
        let cursor = Cursor::new(Vec::new());
        let mut image =
            CkdImage::create_compressed(cursor, header(), 2, Format::Compressed, Compression::None)
                .unwrap();
        let small = track(0, 5, &[&[1; 100]]);
        let large = track(0, 5, &[&[2; 400]]);
        let other = track(0, 6, &[&[3; 50]]);
        put(&mut image, 0, 5, &small);
        put(&mut image, 0, 6, &other);
        // The track grows: its old space is free; a shorter track takes it.
        put(&mut image, 0, 5, &large);
        let c = image.tables();
        let first = c.entry(5);
        assert_eq!(c.free.len(), 1);
        let (free_at, free_length) = c.free[0];
        assert_eq!(free_length, 5 + 8 + 8 + 8 + 100 + 8);
        let shorter = track(0, 7, &[&[4; 60]]);
        put(&mut image, 0, 7, &shorter);
        let c = image.tables();
        assert_eq!(c.entry(7).offset, free_at);
        assert_eq!(c.free, vec![(free_at + 5 + 8 + 8 + 8 + 60 + 8, 40)]);
        assert!(first.offset > free_at);
        // Closed and opened again: the same free space, and the header
        // agrees with it.
        let bytes = bytes(image);
        let h = &bytes[512..1024];
        let le = |at: usize| u32::from_le_bytes(h[at..at + 4].try_into().unwrap());
        assert_eq!(h[3], OPT_NEW);
        assert_eq!(le(12) as usize, bytes.len());
        assert_eq!(le(16) as usize, bytes.len() - 40);
        assert_eq!((le(24), le(28), le(32)), (40, 40, 1));
        let next = le(20) as usize;
        assert_eq!(&bytes[next..next + 8], &[0, 0, 0, 0, 40, 0, 0, 0]);
        let mut image = CkdImage::open(Cursor::new(bytes)).unwrap();
        assert_eq!(image.tables().free, vec![(next as u64, 40)]);
        assert_eq!(image.read_track(0, 5).unwrap(), large);
        assert_eq!(image.read_track(0, 7).unwrap(), shorter);
        // A null track written: no image, its space is free.
        put(
            &mut image,
            0,
            5,
            &Track::empty(0, 5).to_bytes(SIZE).unwrap(),
        );
        let c = image.tables();
        assert_eq!(c.entry(5), Entry::null(1));
        assert_eq!(c.free.len(), 2);
        assert_eq!(c.free[1], (first.offset, u64::from(first.size)));
        assert_eq!(c.free[1].0 + c.free[1].1, c.end);
    }

    /// A file in storage whose writes fail one by one: `next` says of each
    /// write from now on whether it works (none left: it does), and
    /// `written` whether one that fails is in the file all the same.
    #[derive(Clone, Default)]
    struct Failing(Arc<Mutex<FailingState>>);

    #[derive(Default)]
    struct FailingState {
        data: Cursor<Vec<u8>>,
        next: std::collections::VecDeque<bool>,
        written: bool,
    }

    impl Read for Failing {
        fn read(&mut self, b: &mut [u8]) -> io::Result<usize> {
            self.0.lock().unwrap().data.read(b)
        }
    }

    impl Seek for Failing {
        fn seek(&mut self, p: SeekFrom) -> io::Result<u64> {
            self.0.lock().unwrap().data.seek(p)
        }
    }

    impl Write for Failing {
        fn write(&mut self, b: &[u8]) -> io::Result<usize> {
            let mut s = self.0.lock().unwrap();
            let works = s.next.pop_front().unwrap_or(true);
            if !works && !s.written {
                return Err(io::Error::other("disk full"));
            }
            s.data.write_all(b)?;
            if works {
                Ok(b.len())
            } else {
                Err(io::Error::other("an error late"))
            }
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    impl Failing {
        fn content(&self) -> Vec<u8> {
            self.0.lock().unwrap().data.get_ref().clone()
        }

        /// The write after `works` more fails, and `fails` in all.
        fn fail(&self, works: usize, fails: usize) {
            let next = std::iter::repeat_n(true, works).chain(std::iter::repeat_n(false, fails));
            self.0.lock().unwrap().next = next.collect();
        }
    }

    /// Whichever write to an image fails, once or many times, and whether
    /// it reached the file or not: every track in the file is as before or
    /// as written, the image goes on with the file it has, and the space
    /// of what failed is not lost.
    #[test]
    fn a_write_that_fails_loses_no_track_and_no_space() {
        // Tracks of two level 2 tables, one of which is made by the write.
        let tracks = [(0u16, 1u16), (0, 2), (13, 8)];
        for format in [Format::Compressed, Format::Compressed64] {
            for (always, written) in [(false, false), (false, true), (true, false), (true, true)] {
                for works in 0..24 {
                    for fails in [1, 9] {
                        let what = format!(
                            "{format:?}, always {always}, written {written}, {works} and {fails}"
                        );
                        let disk = Failing::default();
                        disk.0.lock().unwrap().written = written;
                        let mut image = CkdImage::create_compressed(
                            disk.clone(),
                            header(),
                            20,
                            format,
                            Compression::None,
                        )
                        .unwrap();
                        if always {
                            image.set_fsync(crate::ckd::Fsync::Always, Arc::new(|| Ok(())));
                        }
                        let of = |n: u8, (c, h): (u16, u16)| {
                            track(c, h, &[&[n; 900][..300 * usize::from(n)]])
                        };
                        image.write_track(0, 1, &of(1, (0, 1))).unwrap();
                        image.write_track(0, 2, &of(1, (0, 2))).unwrap();
                        image.write_through().unwrap();
                        image.flush().unwrap();
                        // What the file may have of each track.
                        let null = Track::empty(13, 8).to_bytes(SIZE).unwrap();
                        let mut may =
                            vec![vec![of(1, tracks[0])], vec![of(1, tracks[1])], vec![null]];
                        let check = |may: &[Vec<Vec<u8>>], bytes: Vec<u8>, when: &str| {
                            let mut i = CkdImage::open(Cursor::new(bytes)).unwrap();
                            for (&(c, h), may) in tracks.iter().zip(may) {
                                let t = i.read_track(c, h).unwrap();
                                assert!(may.contains(&t), "{what}, {when}: {c} {h}");
                            }
                        };
                        for n in [2, 3] {
                            disk.fail(works, fails);
                            for (t, may) in tracks.iter().zip(&mut may) {
                                image.write_track(t.0, t.1, &of(n, *t)).unwrap();
                                may.push(of(n, *t));
                            }
                            for _ in 0..12 {
                                let _ = image.write_through();
                                check(&may, disk.content(), "failing");
                                let _ = image.flush();
                                check(&may, disk.content(), "failing, closed");
                            }
                            for (t, may) in tracks.iter().zip(&mut may) {
                                *may = vec![of(n, *t)];
                                assert_eq!(image.read_track(t.0, t.1).unwrap(), may[0], "{what}");
                            }
                            check(&may, disk.content(), "written");
                        }
                        drop(image);
                        let bytes = disk.content();
                        let i = CkdImage::open(Cursor::new(bytes.clone())).unwrap();
                        assert!(!i.not_closed(), "{what}");
                        let c = i.tables();
                        assert_eq!(c.end, bytes.len() as u64, "{what}");
                        let field = |at: usize, wide: usize| {
                            let n = if c.wide { 8 } else { 4 };
                            let at = 512 + if c.wide { wide } else { at };
                            c.get(&bytes[at..at + n])
                        };
                        assert_eq!(field(12, 16), c.end, "{what}: the size in the header");
                        assert_eq!(field(24, 40), c.free_bytes(), "{what}: free in the header");
                        // Two copies of each track and a table or two at
                        // the most, however often a write failed.
                        assert!(c.end < 24 << 10, "{what}: {} bytes", c.end);
                    }
                }
            }
        }
    }

    fn failing(disk: &Failing, format: Format) -> CkdImage<Failing> {
        let mut image =
            CkdImage::create_compressed(disk.clone(), header(), 20, format, Compression::None)
                .unwrap();
        image.write_track(0, 1, &track(0, 1, &[&[1; 300]])).unwrap();
        image.write_through().unwrap();
        image
    }

    /// The space of a write that failed lies beyond the end of the file.
    /// A track image a little shorter takes it whole, the rest with it:
    /// the file then ends where the entry's space does, or the image
    /// could not be opened again.
    #[test]
    fn a_shorter_track_after_a_write_that_failed() {
        for format in [Format::Compressed, Format::Compressed64] {
            for less in 0..20 {
                let disk = Failing::default();
                let mut image = failing(&disk, format);
                disk.fail(0, 1);
                image.write_track(0, 2, &track(0, 2, &[&[2; 900]])).unwrap();
                assert!(image.write_through().is_err());
                let last = track(0, 2, &[&[3; 900][less..]]);
                image.write_track(0, 2, &last).unwrap();
                image.write_through().unwrap();
                let i = CkdImage::open(Cursor::new(disk.content())).unwrap();
                assert_eq!(i.tables().damaged().count(), 0, "{format:?} {less}");
                image.flush().unwrap();
                drop(image);
                let mut i = CkdImage::open(Cursor::new(disk.content())).unwrap();
                assert_eq!(i.read_track(0, 2).unwrap(), last, "{format:?} {less}");
            }
        }
    }

    /// The write of a track's entry fails but is in the file, and the
    /// track is then written null, as the image has it still: the file
    /// gets the null track.
    #[test]
    fn a_null_track_after_an_entry_that_failed() {
        for always in [false, true] {
            for works in 0..6 {
                let disk = Failing::default();
                disk.0.lock().unwrap().written = true;
                let mut image = failing(&disk, Format::Compressed);
                if always {
                    image.set_fsync(crate::ckd::Fsync::Always, Arc::new(|| Ok(())));
                }
                let null = image.read_track(0, 2).unwrap();
                disk.fail(works, 1);
                image.write_track(0, 2, &track(0, 2, &[&[2; 900]])).unwrap();
                let _ = image.write_through();
                disk.fail(0, 0);
                image.write_track(0, 2, &null).unwrap();
                image.write_through().unwrap();
                image.flush().unwrap();
                let mut i = CkdImage::open(Cursor::new(disk.content())).unwrap();
                assert!(i.read_track(0, 2).unwrap() == null, "{always} {works}");
            }
        }
    }

    /// The write of the header fails at a close but is in the file, and
    /// the image goes on: the option "opened" is on again before anything
    /// is written.
    #[test]
    fn opened_again_after_a_close_that_failed() {
        for written in [false, true] {
            let disk = Failing::default();
            disk.0.lock().unwrap().written = written;
            let mut image = failing(&disk, Format::Compressed);
            disk.fail(0, 1);
            assert!(image.flush().is_err());
            image.write_track(0, 2, &track(0, 2, &[&[2; 900]])).unwrap();
            image.write_through().unwrap();
            let i = CkdImage::open(Cursor::new(disk.content())).unwrap();
            assert!(i.not_closed(), "{written}");
            image.flush().unwrap();
            let i = CkdImage::open(Cursor::new(disk.content())).unwrap();
            assert!(!i.not_closed(), "{written}");
        }
    }

    /// The write of the option "opened" fails but is in the file, and
    /// nothing else is written: the next close takes it off.
    #[test]
    fn closed_after_opened_failed() {
        let disk = Failing::default();
        disk.0.lock().unwrap().written = true;
        let mut image = failing(&disk, Format::Compressed);
        let before = image.read_track(0, 1).unwrap();
        image.flush().unwrap();
        disk.fail(0, 1);
        image.write_track(0, 1, &track(0, 1, &[&[2; 900]])).unwrap();
        assert!(image.write_through().is_err());
        let i = CkdImage::open(Cursor::new(disk.content())).unwrap();
        assert!(i.not_closed());
        assert!(image.flush().is_ok());
        let mut i = CkdImage::open(Cursor::new(disk.content())).unwrap();
        assert!(!i.not_closed());
        assert_ne!(i.read_track(0, 1).unwrap(), before);
        // As well if the track is to be null again, as it is in the file.
        disk.fail(0, 1);
        image.write_track(1, 1, &track(1, 1, &[&[2; 900]])).unwrap();
        assert!(image.write_through().is_err());
        image.write_track(1, 1, &track(1, 1, &[])).unwrap();
        image.flush().unwrap();
        let i = CkdImage::open(Cursor::new(disk.content())).unwrap();
        assert!(!i.not_closed());
    }

    /// The offsets of a CCKD image have 32 bits: what would lie beyond is
    /// refused, and nothing of the image changes. A CCKD64 image goes on.
    #[test]
    fn a_cckd_image_ends_before_4_gib() {
        for wide in [false, true] {
            let mut file = Cursor::new(vec![0u8; 512]);
            let mut c = Cckd::create(&mut file, wide, 30, 20, Compression::None).unwrap();
            let most = u64::from(u32::MAX);
            c.end = most - 100;
            assert_eq!(c.allocate(60, false).unwrap(), (most - 100, 60));
            c.free = vec![(most - 40, 30)];
            c.end = most - 10;
            let before = (c.end, c.free.clone());
            if wide {
                c.allocate(41, false).unwrap();
                c.allocate_table().unwrap();
                assert!(c.end > most);
                continue;
            }
            let e = c.allocate(41, false).unwrap_err();
            assert_eq!(e.kind(), io::ErrorKind::StorageFull);
            assert!(c.allocate_table().is_err());
            assert_eq!((c.end, c.free.clone()), before);
            // What still fits is taken.
            assert_eq!(c.allocate(40, false).unwrap(), (most - 40, 40));
            assert_eq!(c.end, most);
        }
    }

    #[test]
    fn an_image_not_closed_is_found_and_repaired() {
        let cursor = Cursor::new(Vec::new());
        let mut image =
            CkdImage::create_compressed(cursor, header(), 2, Format::Compressed, Compression::Zlib)
                .unwrap();
        let a = track(0, 1, &[&[0x40; 4000]]);
        image.write_track(0, 1, &a).unwrap();
        let mut bytes = bytes(image);
        assert_eq!(bytes[512 + 3] & OPT_OPENED, 0);
        let clean = CkdImage::open(Cursor::new(bytes.clone())).unwrap();
        assert!(!clean.not_closed());
        // The option "opened" on, as a run that ended without closing
        // leaves it: found; the image reads as before.
        bytes[512 + 3] |= OPT_OPENED;
        let mut image = CkdImage::open(Cursor::new(bytes)).unwrap();
        assert!(image.not_closed());
        assert_eq!(image.read_track(0, 1).unwrap(), a);
        // Repaired: the header and free space written, the option off.
        image.repair().unwrap();
        assert!(!image.not_closed());
        let bytes = image.into_inner().unwrap().into_inner();
        assert_eq!(bytes[512 + 3] & OPT_OPENED, 0);
        let mut image = CkdImage::open(Cursor::new(bytes)).unwrap();
        assert!(!image.not_closed());
        assert_eq!(image.read_track(0, 1).unwrap(), a);
        // An uncompressed image is never "not closed".
        let plain = CkdImage::create(Cursor::new(Vec::new()), header(), 1).unwrap();
        assert!(!plain.not_closed());
    }

    #[test]
    fn null_tracks_and_byte_order() {
        // A CCKD image as dasdinit -z -r makes it, but big endian (as
        // cckdswap makes it): two level 2 entries of the null formats 0
        // and 1, no table for the second 256 tracks (header: format 0).
        let mut b = vec![0u8; 1024 + 8 + 2048];
        b[..512].copy_from_slice(&header().to_bytes_as(Format::Compressed));
        let h = &mut b[512..1024];
        h[..4].copy_from_slice(&[0, 3, 1, OPT_NEW | OPT_BIG_ENDIAN]);
        h[4..8].copy_from_slice(&2u32.to_be_bytes());
        h[8..12].copy_from_slice(&256u32.to_be_bytes());
        h[40..44].copy_from_slice(&20u32.to_le_bytes());
        h[44..48].copy_from_slice(&[0, 1, 0xFF, 0xFF]);
        b[1024..1028].copy_from_slice(&1032u32.to_be_bytes());
        // Track 2: null format 1.
        b[1032 + 2 * 8 + 4..1032 + 2 * 8 + 8].copy_from_slice(&[0, 1, 0, 1]);
        let mut image = CkdImage::open(Cursor::new(b)).unwrap();
        let t = |image: &mut CkdImage<Cursor<Vec<u8>>>, c: u16, h: u16| {
            Track::parse(&image.read_track(c, h).unwrap()).unwrap()
        };
        let mut eof = Track::empty(0, 3);
        eof.records.push(Record {
            overflow: false,
            cylinder: 0,
            head: 3,
            record: 1,
            key: Vec::new(),
            data: Vec::new(),
        });
        assert_eq!(t(&mut image, 0, 3), eof);
        assert_eq!(t(&mut image, 0, 2), Track::empty(0, 2));
        assert_eq!(t(&mut image, 19, 0).records.len(), 2);
        // A write keeps the byte order and makes the table for the
        // second 256 tracks, of null tracks of format 0.
        let a = track(19, 0, &[b"BIG"]);
        image.write_track(19, 0, &a).unwrap();
        let bytes = bytes(image);
        assert_eq!(bytes[512 + 3], OPT_NEW | OPT_BIG_ENDIAN);
        let l1 = u32::from_be_bytes(bytes[1028..1032].try_into().unwrap()) as usize;
        assert_eq!(&bytes[l1 + 8..l1 + 16], &[0; 8]);
        let mut image = CkdImage::open(Cursor::new(bytes)).unwrap();
        assert_eq!(image.read_track(19, 0).unwrap(), a);
        assert_eq!(t(&mut image, 19, 1).records.len(), 2);
    }

    /// A level 2 table of a synchronized image is at a multiple of its
    /// entry size, so that no entry crosses a sector: in the first free
    /// space with such a place that leaves no free space shorter than
    /// the smallest, else at the end of the file.
    #[test]
    fn a_synchronized_image_s_tables_are_aligned() {
        for wide in [false, true] {
            let mut file = Cursor::new(vec![0u8; 1024]);
            let mut c = Cckd::create(&mut file, wide, 19, 30, Compression::Zlib).unwrap();
            c.synchronize();
            let (entry, table, min) = (c.entry_size() as u64, c.table_size(), c.min_free());
            assert_eq!((entry, min), if wide { (16, 16) } else { (8, 8) });
            // No free space: at the end, the next multiple; the few
            // bytes before it would be too short to be free space, so
            // one entry further.
            c.end = 5 * entry + 3;
            c.free.clear();
            let at = c.allocate_table().unwrap();
            assert_eq!(at, 7 * entry, "{wide}");
            assert_eq!(c.end, at + table);
            assert_eq!(c.free, [(5 * entry + 3, 2 * entry - 3)]);
            // At a multiple already: there, and nothing is left before.
            c.free.clear();
            let end = c.end;
            assert_eq!(c.allocate_table().unwrap(), end);
            assert!(c.free.is_empty());
            // Free spaces: too short; long enough but for the place;
            // one that leaves a rest too short after the table; one
            // that fits, with free space before and after.
            let base = 1000 * entry;
            c.end = base + 100 * table;
            c.free = vec![
                (base, table - entry),
                (base + 2 * table + 1, table + entry - 2),
                (base + 5 * table, table + min - 1),
                (base + 8 * table + 1, 3 * table),
            ];
            let at = c.allocate_table().unwrap();
            assert_eq!(at, base + 8 * table + 2 * entry, "{wide}");
            assert_eq!(
                c.free,
                [
                    (base, table - entry),
                    (base + 2 * table + 1, table + entry - 2),
                    (base + 5 * table, table + min - 1),
                    (base + 8 * table + 1, 2 * entry - 1),
                    (at + table, 2 * table + 1 - 2 * entry),
                ]
            );
            // A free space the table fills, or begins: no rest before.
            c.free = vec![(base, table), (base + 4 * table, table + min)];
            assert_eq!(c.allocate_table().unwrap(), base);
            assert_eq!(c.free, [(base + 4 * table, table + min)]);
            assert_eq!(c.allocate_table().unwrap(), base + 4 * table);
            assert_eq!(c.free, [(base + 5 * table, min)]);
        }
    }

    #[test]
    fn rejects_bad_images() {
        let cursor = Cursor::new(Vec::new());
        let image =
            CkdImage::create_compressed(cursor, header(), 2, Format::Compressed, Compression::Zlib)
                .unwrap();
        let good = bytes(image);
        let mut b = good.clone();
        b[..8].copy_from_slice(b"CKD_S370");
        assert!(CkdImage::open(Cursor::new(b)).is_err());
        let mut b = good.clone();
        b[512 + 8] = 1; // 1 level 2 entry per table.
        assert!(CkdImage::open(Cursor::new(b)).is_err());
        // A level 2 table beyond the end of the file.
        let mut b = good;
        b[1024..1028].copy_from_slice(&0x10000u32.to_le_bytes());
        assert!(CkdImage::open(Cursor::new(b)).is_err());
    }

    /// A file of a chain for the shadow tests: one that may not be
    /// written fails every write, so a test sees a write to a file below
    /// the current one.
    #[derive(Debug)]
    struct Probe {
        data: Cursor<Vec<u8>>,
        writable: bool,
    }

    impl Probe {
        fn new(data: Vec<u8>, writable: bool) -> Self {
            Self {
                data: Cursor::new(data),
                writable,
            }
        }
    }

    impl Read for Probe {
        fn read(&mut self, b: &mut [u8]) -> io::Result<usize> {
            self.data.read(b)
        }
    }

    impl Seek for Probe {
        fn seek(&mut self, p: SeekFrom) -> io::Result<u64> {
            self.data.seek(p)
        }
    }

    impl Write for Probe {
        fn write(&mut self, b: &[u8]) -> io::Result<usize> {
            assert!(self.writable, "a write to a file below the current one");
            self.data.write(b)
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    /// The bytes of a chain's current file.
    fn current(image: CkdImage<Probe>) -> Vec<u8> {
        image.into_inner().unwrap().data.into_inner()
    }

    /// A base, a shadow on it, and a second shadow on both (D133): each
    /// session writes its own file only; a track is read from the highest
    /// file that has it; a null track in a shadow hides the base's track;
    /// a shadow alone is no image.
    #[test]
    fn shadow_files_form_a_chain() {
        let (a, b, c) = (
            track(0, 1, &[b"BASE A"]),
            track(5, 0, &[b"BASE B"]),
            track(300, 2, &[b"BASE C"]),
        );
        let mut base = CkdImage::create_compressed(
            Cursor::new(Vec::new()),
            header(),
            411,
            Format::Compressed,
            Compression::Zlib,
        )
        .unwrap();
        for (cy, h, t) in [(0, 1, &a), (5, 0, &b), (300, 2, &c)] {
            put(&mut base, cy, h, t);
        }
        let base = bytes(base);

        // Shadow 1: A and B written again.
        let (a1, b1) = (track(0, 1, &[b"SHADOW 1 A"]), track(5, 0, &[b"SHADOW 1 B"]));
        let mut image = CkdImage::open_with_shadows(
            Probe::new(base.clone(), false),
            Vec::new(),
            Some(Probe::new(Vec::new(), true)),
        )
        .unwrap();
        assert_eq!(image.files_below(), 1);
        assert_eq!(image.read_track(0, 1).unwrap(), a);
        image.write_track(0, 1, &a1).unwrap();
        image.write_track(5, 0, &b1).unwrap();
        image.flush().unwrap();
        let shadow1 = current(image);
        assert_eq!(&shadow1[..8], b"CKD_S370");
        assert_eq!(shadow1[8..512], base[8..512]);

        // Shadow 2 on both: B again, and a null track for C.
        let b2 = track(5, 0, &[b"SHADOW 2 B"]);
        let null = Track::empty(300, 2).to_bytes(SIZE).unwrap();
        let mut image = CkdImage::open_with_shadows(
            Probe::new(base.clone(), false),
            vec![Probe::new(shadow1.clone(), false)],
            Some(Probe::new(Vec::new(), true)),
        )
        .unwrap();
        image.write_track(5, 0, &b2).unwrap();
        image.write_track(300, 2, &null).unwrap();
        image.flush().unwrap();
        let shadow2 = current(image);

        // All three, the second shadow current: each track from the
        // highest file that has it.
        let mut image = CkdImage::open_with_shadows(
            Probe::new(base.clone(), false),
            vec![
                Probe::new(shadow1.clone(), false),
                Probe::new(shadow2.clone(), true),
            ],
            None,
        )
        .unwrap();
        assert_eq!(image.files_below(), 2);
        assert_eq!(image.read_track(0, 1).unwrap(), a1);
        assert_eq!(image.read_track(5, 0).unwrap(), b2);
        assert_eq!(image.read_track(300, 2).unwrap(), null);
        assert_eq!(
            image.read_track(10, 3).unwrap(),
            Track::empty(10, 3).to_bytes(SIZE).unwrap()
        );
        // Without the second shadow, C is the base's again.
        let mut image = CkdImage::open_with_shadows(
            Probe::new(base.clone(), false),
            vec![Probe::new(shadow1.clone(), true)],
            None,
        )
        .unwrap();
        assert_eq!(image.read_track(300, 2).unwrap(), c);
        assert_eq!(image.read_track(5, 0).unwrap(), b1);

        // A shadow alone, a shadow as the base, an uncompressed base.
        let e = CkdImage::open(Cursor::new(shadow1.clone())).unwrap_err();
        assert!(
            e.to_string()
                .contains("shadow file, to be opened with its base"),
            "{e}"
        );
        let e = CkdImage::open_with_shadows(Probe::new(shadow1.clone(), false), Vec::new(), None)
            .unwrap_err();
        assert!(e.to_string().contains("the base is a shadow file"), "{e}");
        let mut plain = Vec::new();
        drop(CkdImage::create(Cursor::new(&mut plain), header(), 3).unwrap());
        let e =
            CkdImage::open_with_shadows(Probe::new(plain, false), Vec::new(), None).unwrap_err();
        assert!(e.to_string().contains("need a compressed base"), "{e}");
    }

    /// A shadow file as Hercules writes it (D133; MTS D6.0A's
    /// `mts600_1.dsk`): all ones in the level 1 entries of the parts
    /// without tracks in it, and in the level 2 entries of the tracks not
    /// in it; a track image where it has one.
    #[test]
    fn a_shadow_by_hercules_layout() {
        let mut base = CkdImage::create_compressed(
            Cursor::new(Vec::new()),
            header(),
            411,
            Format::Compressed,
            Compression::None,
        )
        .unwrap();
        let (one, two) = (track(0, 1, &[b"BASE ONE"]), track(0, 2, &[b"BASE TWO"]));
        put(&mut base, 0, 1, &one);
        put(&mut base, 0, 2, &two);
        let base = bytes(base);
        // The shadow: the base's headers with CKD_S370; 31 level 1
        // entries, the first a table at 1148, the rest all ones; in the
        // table track 2's image at 3196 uncompressed, the rest all ones.
        let groups = (411usize * 19).div_ceil(256);
        let mut s = base[..1024].to_vec();
        s[..8].copy_from_slice(b"CKD_S370");
        let table = 1024 + 4 * groups as u32;
        s.extend_from_slice(&table.to_le_bytes());
        for _ in 1..groups {
            s.extend_from_slice(&[0xFF; 4]);
        }
        let two_new = track(0, 2, &[b"SHADOW TWO"]);
        let records = &two_new[5..][..records_length(&two_new).unwrap()];
        let image_at = table + 256 * 8;
        let mut entries = Vec::new();
        for t in 0..256 {
            if t == 2 {
                entries.extend_from_slice(&image_at.to_le_bytes());
                let length = (5 + records.len()) as u16;
                entries.extend_from_slice(&length.to_le_bytes());
                entries.extend_from_slice(&length.to_le_bytes());
            } else {
                entries.extend_from_slice(&[0xFF; 8]);
            }
        }
        s.extend_from_slice(&entries);
        s.extend_from_slice(&[0, 0, 0, 0, 2]);
        s.extend_from_slice(records);
        // The compressed header's size and use as the file has them.
        let end = s.len() as u32;
        s[512 + 12..512 + 16].copy_from_slice(&end.to_le_bytes());
        s[512 + 16..512 + 20].copy_from_slice(&end.to_le_bytes());
        let mut image =
            CkdImage::open_with_shadows(Probe::new(base, false), vec![Probe::new(s, false)], None)
                .unwrap();
        assert_eq!(image.read_track(0, 1).unwrap(), one);
        assert_eq!(image.read_track(0, 2).unwrap(), two_new);
        assert_eq!(
            image.read_track(400, 18).unwrap(),
            Track::empty(400, 18).to_bytes(SIZE).unwrap()
        );
    }
}
