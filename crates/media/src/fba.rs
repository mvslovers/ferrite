//! Hercules' FBA DASD images, plain and compressed (CFBA), from the
//! published Hercules documentation ("FBA DASD devices" in its
//! configuration reference, and "Compressed DASD File Structure") and
//! black-box examination of images made by its `dasdinit` (D140):
//!
//! - A plain image is the device's blocks of 512 bytes in order, block 0
//!   at offset 0, with no header. A file whose size is not a multiple of
//!   512 bytes is not an image. Hercules' `origin` and `numblks` make a
//!   part of the file the device: the blocks from `origin` on, `numblks`
//!   of them or all to the end of the file (a minidisk of a larger file).
//! - A CFBA image (`FBA_C370`) has the layout of a CCKD image
//!   ([`crate::ckd`]) with its units groups of [`GROUP_BLOCKS`] blocks
//!   instead of tracks. Its 512-byte device header has the eye-catcher,
//!   the blocks (little endian) where a CKD header has its heads, the
//!   block size 512 where it has the track size, the device type's last
//!   byte (X'70' for the 3370) and the serial. The compressed device
//!   header follows at 512, with the blocks again where a CCKD header has
//!   its cylinders. A group's image begins with the compression and the
//!   group's number (big endian, 4 bytes), then its blocks, compressed or
//!   not. A null group (offset 0) is zeros: `dasdinit -z` makes every
//!   group null but group 0, which holds the volume label in block 1.
//! - A CFBA shadow file (`FBA_S370`) has the same layout, as a CCKD
//!   shadow file has (D133): a group of all ones is in a file below it.
//!
//! CFBA64 (`FBA_C064`) is not read. An image must not be open in two
//! processes at once; [`crate::lock`] keeps that.

use std::io::{self, Read, Seek, SeekFrom, Write};
use std::sync::Arc;

use crate::ckd::TellUnsynced;

pub use crate::cckd::Compression;
use crate::cckd::{Cckd, Packing};
use crate::ckd::invalid;

/// The size of a block: the 3370's, and every FBA image's.
pub const BLOCK: usize = 512;

/// The blocks of a CFBA image's group.
pub const GROUP_BLOCKS: u32 = 120;

/// The bytes of a CFBA image's group.
pub const GROUP_SIZE: usize = GROUP_BLOCKS as usize * BLOCK;

/// The size of a CFBA image's device header.
pub const HEADER_SIZE: usize = 512;

/// The eye-catcher of a CFBA image.
pub const EYECATCHER: &[u8; 8] = b"FBA_C370";

/// The eye-catcher of a CFBA shadow file.
pub const SHADOW_EYECATCHER: &[u8; 8] = b"FBA_S370";

/// The groups kept in storage, the most recently used ones.
const CACHED_GROUPS: usize = 8;

/// What synchronizes the file with the host's disk.
pub type Sync = Arc<dyn Fn() -> io::Result<()> + Send + std::marker::Sync>;

/// Synchronizes a file with `sync`, if there is one. Once that failed it
/// always does, with the first error, which `unknown` keeps. The error
/// says that the synchronization failed, and no write.
fn synchronize(sync: Option<&Sync>, unknown: &mut Option<String>) -> io::Result<()> {
    let Some(sync) = sync else {
        return Ok(());
    };
    if let Err(e) = sync() {
        unknown.get_or_insert(e.to_string());
    }
    match unknown {
        None => Ok(()),
        Some(e) => Err(io::Error::other(format!(
            "the file could not be synchronized with the host's disk: {e}; it has what was \
             written, the host's disk may not"
        ))),
    }
}

/// The device header of a CFBA image or shadow file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Header {
    /// The device's blocks.
    pub blocks: u32,
    /// The device type's last byte: X'70' for the 3370.
    pub device_type: u8,
    /// The serial number, as Hercules' `dasdinit` makes it: 12 digits.
    pub serial: [u8; 12],
}

impl Header {
    /// The header of a file's first bytes, and whether it is of a shadow
    /// file; none if the file is no CFBA image (a plain one).
    pub fn parse(bytes: &[u8]) -> io::Result<Option<(Self, bool)>> {
        let shadow = match bytes.get(..8) {
            Some(e) if e == EYECATCHER => false,
            Some(e) if e == SHADOW_EYECATCHER => true,
            Some(b"FBA_C064" | b"FBA_S064") => {
                return Err(invalid("a CFBA64 image, which is not read"));
            }
            _ => return Ok(None),
        };
        let word = |at: usize| u32::from_le_bytes(bytes[at..at + 4].try_into().unwrap());
        if bytes.len() < HEADER_SIZE {
            return Err(invalid("a CFBA device header cut short"));
        }
        if word(12) != BLOCK as u32 {
            return Err(invalid(format!(
                "a CFBA image of {}-byte blocks, not {BLOCK}",
                word(12)
            )));
        }
        let header = Self {
            blocks: word(8),
            device_type: bytes[16],
            serial: bytes[20..32].try_into().unwrap(),
        };
        Ok(Some((header, shadow)))
    }

    /// The header as stored, in an image or (`shadow`) in a shadow file.
    pub fn to_bytes(&self, shadow: bool) -> [u8; HEADER_SIZE] {
        let mut b = [0u8; HEADER_SIZE];
        b[..8].copy_from_slice(if shadow {
            SHADOW_EYECATCHER
        } else {
            EYECATCHER
        });
        b[8..12].copy_from_slice(&self.blocks.to_le_bytes());
        b[12..16].copy_from_slice(&(BLOCK as u32).to_le_bytes());
        b[16] = self.device_type;
        b[20..32].copy_from_slice(&self.serial);
        b
    }
}

/// An open FBA image, plain or compressed.
pub struct FbaImage<F> {
    store: Store<F>,
    /// The device's blocks.
    blocks: u32,
    sync: Option<Sync>,
    /// Told when a synchronization fails before the first write.
    tell: Option<TellUnsynced>,
    /// A synchronization failed, and nothing notes what it may have lost:
    /// its error, which every later one has as well.
    unknown: Option<String>,
    /// Opened to be read only (D141): never written, not even at close.
    read_only: bool,
}

/// Where the blocks are.
enum Store<F> {
    /// A plain image, the device's block 0 at block `origin` of the file.
    Plain {
        file: F,
        origin: u64,
    },
    Compressed(Box<Cfba<F>>),
}

/// A CFBA image with its shadow files, if any.
struct Cfba<F> {
    /// The header of the base.
    header: Header,
    /// The file written: the base, or the highest shadow file.
    file: F,
    tables: Cckd,
    /// The files below a shadow file, from the one just below it down to
    /// the base, each with its tables: read, never written (D133).
    lower: Vec<(F, Cckd)>,
    packing: Packing,
    /// Groups read or written lately, the latest last: their blocks.
    cache: Vec<(u32, Vec<u8>)>,
}

impl<F> std::fmt::Debug for FbaImage<F> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let mut d = f.debug_struct("FbaImage");
        match &self.store {
            Store::Plain { origin, .. } => d.field("origin", origin),
            Store::Compressed(c) => d.field("files_below", &c.lower.len()),
        };
        d.field("blocks", &self.blocks).finish_non_exhaustive()
    }
}

/// The first bytes of a file, as many as it has up to a device header.
fn first_bytes<F: Read + Seek>(file: &mut F) -> io::Result<Vec<u8>> {
    let mut b = Vec::with_capacity(HEADER_SIZE);
    file.seek(SeekFrom::Start(0))?;
    file.take(HEADER_SIZE as u64).read_to_end(&mut b)?;
    Ok(b)
}

impl<F: Read + Write + Seek> FbaImage<F> {
    /// The image in `file`. A plain one from block `origin` on, `blocks`
    /// of them or (`None`) all to the end of the file; a CFBA image
    /// whole, so with neither.
    pub fn open(file: F, origin: u32, blocks: Option<u32>) -> Result<Self, String> {
        Self::open_as(file, origin, blocks, false)
    }

    /// As [`Self::open`], for reading only (D141): the file is never
    /// written, a CFBA image left open by a run that did not close it is
    /// read as it is and not repaired, and a write is an error.
    pub fn open_read_only(file: F, origin: u32, blocks: Option<u32>) -> Result<Self, String> {
        Self::open_as(file, origin, blocks, true)
    }

    fn open_as(
        mut file: F,
        origin: u32,
        blocks: Option<u32>,
        read_only: bool,
    ) -> Result<Self, String> {
        let bytes = first_bytes(&mut file).map_err(|e| e.to_string())?;
        match Header::parse(&bytes).map_err(|e| e.to_string())? {
            Some((_, true)) => {
                Err("a CFBA shadow file, to be opened with its base (shadow in emio.toml)".into())
            }
            Some((header, false)) => {
                if origin != 0 || blocks.is_some() {
                    return Err(
                        "origin and blocks are for a plain FBA image, not for a CFBA image".into(),
                    );
                }
                Self::compressed(header, file, Vec::new(), read_only).map_err(|e| e.to_string())
            }
            None => Self::plain(file, origin, blocks, read_only),
        }
    }

    fn plain(
        mut file: F,
        origin: u32,
        blocks: Option<u32>,
        read_only: bool,
    ) -> Result<Self, String> {
        let size = file.seek(SeekFrom::End(0)).map_err(|e| e.to_string())?;
        if size % BLOCK as u64 != 0 {
            return Err(format!(
                "{size} bytes, not a multiple of {BLOCK}: not an FBA image"
            ));
        }
        let in_file = size / BLOCK as u64;
        let origin = u64::from(origin);
        if origin >= in_file {
            return Err(format!(
                "origin {origin} is not within the file's {in_file} blocks"
            ));
        }
        let after = in_file - origin;
        let blocks = match blocks {
            Some(0) => return Err("blocks 0: the image has no block".into()),
            Some(n) if u64::from(n) > after => {
                return Err(format!(
                    "blocks {n}: the file has {after} blocks from origin {origin}"
                ));
            }
            Some(n) => n,
            None => u32::try_from(after)
                .map_err(|_| format!("{after} blocks: more than an FBA device has"))?,
        };
        Ok(Self {
            store: Store::Plain { file, origin },
            blocks,
            sync: None,
            tell: None,
            unknown: None,
            read_only,
        })
    }

    /// A CFBA image whose header is read: `file` is written, `lower` (its
    /// files below, highest first) are read.
    fn compressed(
        header: Header,
        mut file: F,
        lower: Vec<(F, Cckd)>,
        read_only: bool,
    ) -> io::Result<Self> {
        let tables = Cckd::open_fba(&mut file, !lower.is_empty())?;
        Self::with_tables(header, file, tables, lower, read_only)
    }

    fn with_tables(
        header: Header,
        file: F,
        mut tables: Cckd,
        lower: Vec<(F, Cckd)>,
        read_only: bool,
    ) -> io::Result<Self> {
        let blocks = tables.cylinders();
        if blocks != header.blocks {
            return Err(invalid(format!(
                "the device header has {} blocks, the compressed header {blocks}",
                header.blocks
            )));
        }
        // A file a run left open is closed by this one: its free space
        // and header are written anew at the end; not by a run that reads
        // it only (D141).
        if tables.not_closed() && !read_only {
            tables.mark_repair();
        }
        Ok(Self {
            store: Store::Compressed(Box::new(Cfba {
                header,
                packing: tables.packing(),
                file,
                tables,
                lower,
                cache: Vec::new(),
            })),
            blocks,
            sync: None,
            tell: None,
            unknown: None,
            read_only,
        })
    }

    /// Opens a CFBA image with shadow files (D140, as D133 for CCKD):
    /// `base` and the existing `shadows` in their order, all read; the
    /// highest of them is written, unless `new` is given, an empty file
    /// that becomes a new shadow file above them and is written instead.
    /// The shadows must be of the base: the same device header but the
    /// eye-catcher. Only the file written is ever written to.
    pub fn open_with_shadows(base: F, shadows: Vec<F>, new: Option<F>) -> Result<Self, String> {
        Self::chain(base, shadows, new).map_err(|e| e.to_string())
    }

    fn chain(base: F, shadows: Vec<F>, new: Option<F>) -> io::Result<Self> {
        let mut files: Vec<(F, Cckd)> = Vec::new();
        let mut first: Option<Header> = None;
        for (n, mut file) in std::iter::once(base).chain(shadows).enumerate() {
            let what = if n == 0 { "the base" } else { "a shadow file" };
            let Some((header, shadow)) = Header::parse(&first_bytes(&mut file)?)? else {
                return Err(invalid(if n == 0 {
                    "shadow files need a compressed base (CFBA)".to_owned()
                } else {
                    format!("{what} is no CFBA shadow file")
                }));
            };
            if shadow != (n > 0) {
                return Err(invalid(format!(
                    "{what} is {}",
                    if shadow {
                        "a shadow file"
                    } else {
                        "no shadow file"
                    }
                )));
            }
            if let Some(h) = &first
                && (h.blocks != header.blocks || h.device_type != header.device_type)
            {
                return Err(invalid("a shadow file of another device than its base"));
            }
            let c = Cckd::open_fba(&mut file, shadow)?;
            if let Some((_, base)) = files.first()
                && base.geometry() != c.geometry()
            {
                return Err(invalid("a shadow file of another size than its base"));
            }
            first.get_or_insert(header);
            files.push((file, c));
        }
        let header = first.expect("a base");
        let (file, tables) = match new {
            Some(mut file) => {
                file.seek(SeekFrom::Start(0))?;
                file.write_all(&header.to_bytes(true))?;
                let c = Cckd::create_shadow(&mut file, &files[0].1)?;
                (file, c)
            }
            None => files.pop().expect("a base"),
        };
        files.reverse();
        Self::with_tables(header, file, tables, files, false)
    }

    /// A new CFBA image in `file` of the header's blocks, every group
    /// null, its groups to be packed by `compression`.
    pub fn create_compressed(
        mut file: F,
        header: Header,
        compression: Compression,
    ) -> io::Result<Self> {
        if header.blocks == 0 {
            return Err(invalid("a CFBA image of no block"));
        }
        file.seek(SeekFrom::Start(0))?;
        file.write_all(&header.to_bytes(false))?;
        let tables = Cckd::create_fba(&mut file, header.blocks, compression)?;
        Self::with_tables(header, file, tables, Vec::new(), false)
    }

    /// Checks the tables of a CFBA shadow file on its own, without its
    /// base (D133, D140): its headers, its level 1 and 2 tables and the
    /// spaces they point to. Its blocks, if they are in order.
    pub fn check_shadow(mut file: F) -> io::Result<u32> {
        let Some((header, true)) = Header::parse(&first_bytes(&mut file)?)? else {
            return Err(invalid("no CFBA shadow file"));
        };
        let blocks = Cckd::open_fba(&mut file, true)?.cylinders();
        if blocks != header.blocks {
            return Err(invalid(format!(
                "the device header has {} blocks, the compressed header {blocks}",
                header.blocks
            )));
        }
        Ok(blocks)
    }

    /// Whether the file written, a CFBA image's, was not closed when it
    /// was opened: its option "opened" is on (a run that ended without
    /// closing it, or a program that has it open). [`Self::close`]
    /// writes its free space and header.
    pub fn not_closed(&self) -> bool {
        match &self.store {
            Store::Plain { .. } => false,
            Store::Compressed(c) => c.tables.not_closed(),
        }
    }

    /// The device's blocks.
    pub fn blocks(&self) -> u32 {
        self.blocks
    }

    /// The header of a CFBA image; none for a plain one.
    pub fn header(&self) -> Option<Header> {
        match &self.store {
            Store::Plain { .. } => None,
            Store::Compressed(c) => Some(c.header),
        }
    }

    /// The number of files below the one written: a CFBA image's shadow
    /// files and base (D133).
    pub fn files_below(&self) -> usize {
        match &self.store {
            Store::Plain { .. } => 0,
            Store::Compressed(c) => c.lower.len(),
        }
    }

    /// Sets what synchronizes the file written with the host's disk, at
    /// [`Self::flush`] and [`Self::close`], and a CFBA image's before the
    /// first write that follows its opening or a close.
    pub fn set_sync(&mut self, sync: Sync) {
        self.sync = Some(sync);
    }

    /// Has `tell` told, at once, that the option "opened" of a CFBA image
    /// could not be synchronized before the first write, as
    /// [`CkdImage::tell_unsynced`](crate::ckd::CkdImage::tell_unsynced).
    pub fn tell_unsynced(&mut self, tell: TellUnsynced) {
        self.tell = Some(tell);
    }

    fn check(&self, block: u32, count: usize) -> io::Result<()> {
        let blocks = count.div_ceil(BLOCK) as u64;
        if u64::from(block) + blocks > u64::from(self.blocks) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("block {block} and {blocks} after it: beyond the image"),
            ));
        }
        Ok(())
    }

    /// Reads the blocks from `block` on into `buf`, whose length is a
    /// multiple of [`BLOCK`].
    pub fn read(&mut self, block: u32, buf: &mut [u8]) -> io::Result<()> {
        self.check(block, buf.len())?;
        match &mut self.store {
            Store::Plain { file, origin } => {
                file.seek(SeekFrom::Start((*origin + u64::from(block)) * BLOCK as u64))?;
                file.read_exact(buf)
            }
            Store::Compressed(c) => c.transfer(block, Transfer::Read(buf)),
        }
    }

    /// Writes `data`, whose length is a multiple of [`BLOCK`], to the
    /// blocks from `block` on. A CFBA image's groups go to its file
    /// packed at once.
    pub fn write(&mut self, block: u32, data: &[u8]) -> io::Result<()> {
        if self.read_only {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "an image opened to be read only",
            ));
        }
        self.check(block, data.len())?;
        match &mut self.store {
            Store::Plain { file, origin } => {
                file.seek(SeekFrom::Start((*origin + u64::from(block)) * BLOCK as u64))?;
                file.write_all(data)
            }
            Store::Compressed(c) => {
                // Its option "opened" is on the host's disk before the
                // first write: whoever opens the image after a failure of
                // the host must know. If that fails, it is told and keeps
                // the image from being closed, but not from being written,
                // as with a CKD image.
                if let Some(sync) = &self.sync
                    && c.tables.mark_opened(&mut c.file)?
                    && let Err(e) = sync()
                {
                    let e = e.to_string();
                    if let Some(tell) = &self.tell {
                        tell(&e);
                    }
                    self.unknown.get_or_insert(e);
                }
                c.transfer(block, Transfer::Write(data))
            }
        }
    }

    fn file(&mut self) -> &mut F {
        match &mut self.store {
            Store::Plain { file, .. } => file,
            Store::Compressed(c) => &mut c.file,
        }
    }

    /// Writes what the file keeps in storage, and synchronizes it with
    /// the host's disk if [`Self::set_sync`] said how. Once that failed
    /// it always does: what was lost is not known.
    pub fn flush(&mut self) -> io::Result<()> {
        self.file().flush()?;
        synchronize(self.sync.as_ref(), &mut self.unknown)
    }

    /// Closes the image as the end of its use does: a CFBA image's free
    /// space and header are written, its option "opened" off, if it was
    /// written; then [`Self::flush`]. Writes after open it again.
    pub fn close(&mut self) -> io::Result<()> {
        if self.read_only {
            return Ok(());
        }
        if let Store::Compressed(c) = &mut self.store {
            c.tables.settle(&mut c.file)?;
            if c.tables.dirty() {
                // The free space chain is written over what entries on the
                // disk may still point to: the new ones are there first. The
                // header says that the image is closed: it is written once
                // all else is on the disk.
                let mut on_disk = || synchronize(self.sync.as_ref(), &mut self.unknown);
                on_disk()?;
                c.tables.close_with(&mut c.file, |_| on_disk())?;
            }
        }
        self.flush()
    }

    /// Whether the image was opened to be read only.
    pub fn read_only(&self) -> bool {
        self.read_only
    }

    /// The tables of the file written, for tests.
    #[cfg(test)]
    pub(crate) fn tables(&self) -> &Cckd {
        match &self.store {
            Store::Plain { .. } => panic!("a plain image"),
            Store::Compressed(c) => &c.tables,
        }
    }

    /// The file written, for tests.
    #[cfg(test)]
    fn into_file(self) -> F {
        match self.store {
            Store::Plain { file, .. } => file,
            Store::Compressed(c) => c.file,
        }
    }
}

/// What [`Cfba::transfer`] does.
enum Transfer<'a> {
    Read(&'a mut [u8]),
    Write(&'a [u8]),
}

impl<F: Read + Write + Seek> Cfba<F> {
    /// The blocks of a group in the cache, read if they are not: from
    /// the file written, or from the highest file below that has it. Its
    /// index in the cache, the last.
    fn group(&mut self, group: u32) -> io::Result<usize> {
        if let Some(i) = self.cache.iter().position(|(g, _)| *g == group) {
            let entry = self.cache.remove(i);
            self.cache.push(entry);
            return Ok(self.cache.len() - 1);
        }
        let unit = group as usize;
        let blocks = if self.tables.has(unit) {
            self.tables.read_group(&mut self.file, group)?
        } else {
            match self.lower.iter_mut().find(|(_, l)| l.has(unit)) {
                Some((file, l)) => l.read_group(file, group)?,
                None => {
                    return Err(invalid(format!(
                        "block group {group} is in no file of the image"
                    )));
                }
            }
        };
        if self.cache.len() == CACHED_GROUPS {
            self.cache.remove(0);
        }
        self.cache.push((group, blocks));
        Ok(self.cache.len() - 1)
    }

    /// Reads or writes the blocks from `block` on, group by group. A
    /// group written is packed and placed in the file written before the
    /// next; if that fails, it leaves the cache, so that it is read again
    /// as the file has it.
    fn transfer(&mut self, block: u32, mut what: Transfer<'_>) -> io::Result<()> {
        let length = match &what {
            Transfer::Read(b) => b.len(),
            Transfer::Write(d) => d.len(),
        };
        let mut done = 0;
        while done < length {
            let at = block as usize * BLOCK + done;
            let group = (at / GROUP_SIZE) as u32;
            let offset = at % GROUP_SIZE;
            let n = (GROUP_SIZE - offset).min(length - done);
            let i = self.group(group)?;
            match &mut what {
                Transfer::Read(buf) => {
                    buf[done..done + n].copy_from_slice(&self.cache[i].1[offset..offset + n]);
                }
                Transfer::Write(data) => {
                    let blocks = &mut self.cache[i].1;
                    blocks[offset..offset + n].copy_from_slice(&data[done..done + n]);
                    let placed = self
                        .packing
                        .pack_group(group, blocks)
                        .and_then(|p| self.tables.place_group(&mut self.file, group, p));
                    if let Err(e) = placed {
                        self.cache.remove(i);
                        return Err(e);
                    }
                }
            }
            done += n;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests;
