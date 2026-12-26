//! Hercules' uncompressed CKD DASD image format (`CKD_P370`), from the
//! published Hercules documentation ("Compressed DASD File Structure",
//! the device and track headers) and black-box examination of images
//! made by `dasdinit`:
//!
//! - A 512-byte device header: the eye-catcher `CKD_P370`, the number of
//!   heads and the track size (4 bytes each, little endian), the device
//!   type (one byte, the last two hexadecimal digits, X'30' for a 3330),
//!   the file sequence number and the highest cylinder of the file (for
//!   images split over several files; both zero for a single file), a
//!   serial number, and reserved bytes.
//! - Then each track in order of cylinder and head, `track_size` bytes:
//!   a 5-byte header (zero, then the home address CC HH, big endian), the
//!   records from R0, each a count field (CC HH R KL DL, big endian), key
//!   and data, the end-of-track marker of eight X'FF' bytes, and zeros.
//!   The record-overflow bit of a record's flag byte (bit 4, not part of
//!   the count the program sees) is the high bit of CC: Hercules reads
//!   such a record as an overflow segment.
//!
//! The compressed formats CCKD and CCKD64 are in `crate::cckd`; an
//! image is opened in whichever format it has. Images split over several
//! files are not supported. A compressed image can have shadow files
//! (`CKD_S370`, `CKD_S064`, D133): a base and up to eight shadows, read
//! from the highest file that has a track, written only in the highest
//! ([`CkdImage::open_with_shadows`]).
//!
//! An open image keeps the track images used last in storage,
//! uncompressed (D58): reads of them do not go to the file, and writes
//! go to storage. The file has a changed track when the track leaves the
//! cache, when it is written back ([`CkdImage::write_back`],
//! [`CkdImage::flush`]), and when it is written through
//! ([`CkdImage::write_through`]). An image must not be open in two
//! processes at once: the other one would not see the tracks still in
//! storage.
//!
//! Writing through is for a device at the end of a channel program: the
//! file then has what the program takes for written, in the program's
//! order, before the program's ending is presented. What takes time is
//! packing a compressed image's track, so that is left for later: the
//! track goes to the file unpacked (the format has unpacked track
//! images), and is packed when it was not written for a while
//! ([`CkdImage::write_back`] before a time), by the image itself or,
//! while the image is in use, by a [`Compactor`] on another thread. A
//! program that writes one block of a track after the other thus has
//! the track packed once, not once per block. Until then the file is
//! larger, and never behind.
//!
//! The file and a compressed image's tables are the image's store, behind
//! a lock of its own, which the image and its compactor share. The store
//! knows the tracks it has unpacked, each with the version of the change
//! it holds: a compactor reads such a track with the store locked, packs
//! it with nothing locked, and places it with the store locked again
//! unless the track was written anew meanwhile.
//!
//! Writing through takes long where the file is synchronized with the
//! host's disk each time ([`Fsync::Always`]). An image can then hand the
//! write to whoever serves its compactor ([`CkdImage::write_through_later`],
//! [`Compactor::serve`]): the caller goes on, the compactor writes and
//! synchronizes ([`Compactor::write_through`]), and the image takes how it
//! ended ([`CkdImage::written_through`]). Until then the image's user must
//! not take the tracks for written. Whatever else is done with the image
//! meanwhile first waits for that write, or does it itself if the compactor
//! has not begun.

use std::collections::BTreeMap;
use std::fmt;
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

pub use crate::cckd::Compression;
use crate::cckd::{Cckd, Packed, Packing, Staged, write_again};

/// The track images an image keeps in storage: the 32 used last. A
/// track whose write failed stays beyond them.
pub const CACHED_TRACKS: usize = 32;

/// The eye-catcher of an uncompressed CKD image.
pub const EYECATCHER: &[u8; 8] = b"CKD_P370";

/// The format of an image file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Format {
    /// Uncompressed: `CKD_P370`, or `CKD_P064` of the same layout.
    Plain,
    /// Compressed with 32-bit offsets: `CKD_C370`.
    Compressed,
    /// Compressed with 64-bit offsets: `CKD_C064`.
    Compressed64,
}

impl Format {
    fn eyecatcher(self) -> &'static [u8; 8] {
        match self {
            Self::Plain => EYECATCHER,
            Self::Compressed => b"CKD_C370",
            Self::Compressed64 => b"CKD_C064",
        }
    }
}

/// The size of the device header.
pub const HEADER_SIZE: usize = 512;

/// The end-of-track marker.
pub const END_OF_TRACK: [u8; 8] = [0xFF; 8];

/// The size of the track header (the home address).
pub const TRACK_HEADER_SIZE: usize = 5;

/// The size of a count field.
pub const COUNT_SIZE: usize = 8;

pub(crate) fn invalid(what: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, what.into())
}

/// The device header.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Header {
    /// Tracks per cylinder.
    pub heads: u32,
    /// Bytes per track image in the file.
    pub track_size: u32,
    /// The device type: the last two hexadecimal digits (X'30' for a
    /// 3330, X'50' for a 3350).
    pub device_type: u8,
    /// The serial number (12 characters).
    pub serial: [u8; 12],
}

impl Header {
    /// Parses a device header, with the format of the image.
    pub fn parse(bytes: &[u8]) -> io::Result<(Self, Format)> {
        if bytes.len() < HEADER_SIZE {
            return Err(invalid("not a CKD image"));
        }
        let format = match &bytes[..8] {
            b"CKD_P370" | b"CKD_P064" => Format::Plain,
            b"CKD_C370" => Format::Compressed,
            b"CKD_C064" => Format::Compressed64,
            b"CKD_S370" | b"CKD_S064" => {
                return Err(invalid(
                    "a CKD shadow file, to be opened with its base (shadow in emio.toml)",
                ));
            }
            _ => return Err(invalid("not a CKD image")),
        };
        let le = |at: usize| u32::from_le_bytes(bytes[at..at + 4].try_into().unwrap());
        let (file_sequence, high_cylinder) =
            (bytes[17], u16::from_le_bytes([bytes[18], bytes[19]]));
        if file_sequence != 0 || high_cylinder != 0 {
            return Err(invalid(
                "CKD images split over several files are not supported",
            ));
        }
        let header = Self {
            heads: le(8),
            track_size: le(12),
            device_type: bytes[16],
            serial: bytes[20..32].try_into().unwrap(),
        };
        if header.heads == 0 || (header.track_size as usize) < TRACK_HEADER_SIZE + 2 * COUNT_SIZE {
            return Err(invalid("invalid heads or track size"));
        }
        Ok((header, format))
    }

    /// Parses the device header of an image or of a shadow file: the
    /// format, and whether it is a shadow (D133).
    pub fn parse_shadow(bytes: &[u8]) -> io::Result<(Self, Format, bool)> {
        let shadow = match bytes.get(..8) {
            Some(b"CKD_S370") => Some(Format::Compressed),
            Some(b"CKD_S064") => Some(Format::Compressed64),
            _ => None,
        };
        let Some(format) = shadow else {
            return Self::parse(bytes).map(|(h, f)| (h, f, false));
        };
        let mut base = bytes.to_vec();
        base[..8].copy_from_slice(format.eyecatcher());
        Self::parse(&base).map(|(h, _)| (h, format, true))
    }

    /// The header as stored in a shadow file of a compressed format.
    pub fn to_bytes_shadow(&self, format: Format) -> [u8; HEADER_SIZE] {
        let mut b = self.to_bytes_as(format);
        b[..8].copy_from_slice(match format {
            Format::Compressed64 => b"CKD_S064",
            _ => b"CKD_S370",
        });
        b
    }

    /// The header as stored in an uncompressed image.
    pub fn to_bytes(&self) -> [u8; HEADER_SIZE] {
        self.to_bytes_as(Format::Plain)
    }

    /// The header as stored in an image of a format.
    pub fn to_bytes_as(&self, format: Format) -> [u8; HEADER_SIZE] {
        let mut b = [0u8; HEADER_SIZE];
        b[..8].copy_from_slice(format.eyecatcher());
        b[8..12].copy_from_slice(&self.heads.to_le_bytes());
        b[12..16].copy_from_slice(&self.track_size.to_le_bytes());
        b[16] = self.device_type;
        b[20..32].copy_from_slice(&self.serial);
        b
    }
}

/// A record: its count field, key and data.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Record {
    /// An overflow segment: the record continues on the next track (bit
    /// 4 of the flag byte).
    pub overflow: bool,
    /// The cylinder in the count field.
    pub cylinder: u16,
    /// The head in the count field.
    pub head: u16,
    /// The record number.
    pub record: u8,
    /// The key (0 to 255 bytes).
    pub key: Vec<u8>,
    /// The data (0 to 65535 bytes).
    pub data: Vec<u8>,
}

impl Record {
    /// The count field the program sees: CC HH R KL DL.
    pub fn count(&self) -> [u8; COUNT_SIZE] {
        let [c0, c1] = self.cylinder.to_be_bytes();
        let [h0, h1] = self.head.to_be_bytes();
        let [d0, d1] = (self.data.len() as u16).to_be_bytes();
        [c0, c1, h0, h1, self.record, self.key.len() as u8, d0, d1]
    }
}

/// A track: the home address and the records, R0 first.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Track {
    /// The cylinder of the home address.
    pub cylinder: u16,
    /// The head of the home address.
    pub head: u16,
    /// The records in order on the track.
    pub records: Vec<Record>,
}

impl Track {
    /// A track with the home address and a standard R0 (no key, eight
    /// bytes of zero data), as `dasdinit` writes it.
    pub fn empty(cylinder: u16, head: u16) -> Self {
        Self {
            cylinder,
            head,
            records: vec![Record {
                overflow: false,
                cylinder,
                head,
                record: 0,
                key: Vec::new(),
                data: vec![0; 8],
            }],
        }
    }

    /// Parses a track image.
    pub fn parse(image: &[u8]) -> io::Result<Self> {
        let mut track = Self {
            cylinder: 0,
            head: 0,
            records: Vec::new(),
        };
        track.parse_into(image, &mut Vec::new())?;
        Ok(track)
    }

    /// [`Self::parse`] into this track, which keeps the storage of its
    /// records: they, and then those of `spare`, lend their key and data
    /// areas to the records of the image, and the records left over go to
    /// `spare`. A track parsed into again allocates only for a record more
    /// or a key or data area longer than before. After an error the track
    /// has the records parsed so far.
    pub fn parse_into(&mut self, image: &[u8], spare: &mut Vec<Record>) -> io::Result<()> {
        // R0's storage on the top, so that each record takes back that of
        // the record in its place before.
        spare.extend(self.records.drain(..).rev());
        if image.len() < TRACK_HEADER_SIZE || image[0] != 0 {
            return Err(invalid("invalid track header"));
        }
        let be = |at: usize| u16::from_be_bytes([image[at], image[at + 1]]);
        self.cylinder = be(1);
        self.head = be(3);
        let mut at = TRACK_HEADER_SIZE;
        loop {
            let count = image
                .get(at..at + COUNT_SIZE)
                .ok_or_else(|| invalid("no end-of-track marker"))?;
            if count == END_OF_TRACK {
                return Ok(());
            }
            let (kl, dl) = (usize::from(count[5]), usize::from(be(at + 6)));
            let key_at = at + COUNT_SIZE;
            let data_at = key_at + kl;
            let end = data_at + dl;
            if end > image.len() {
                return Err(invalid("record beyond the track"));
            }
            let mut r = spare.pop().unwrap_or_default();
            r.overflow = be(at) & 0x8000 != 0;
            r.cylinder = be(at) & 0x7FFF;
            r.head = be(at + 2);
            r.record = count[4];
            r.key.clear();
            r.key.extend_from_slice(&image[key_at..data_at]);
            r.data.clear();
            r.data.extend_from_slice(&image[data_at..end]);
            self.records.push(r);
            at = end;
        }
    }

    /// The track image of `size` bytes; an error if the records do not
    /// fit.
    pub fn to_bytes(&self, size: usize) -> io::Result<Vec<u8>> {
        let mut b = Vec::with_capacity(size);
        self.to_bytes_into(&mut b, size)?;
        Ok(b)
    }

    /// [`Self::to_bytes`] into `b`, whose storage is kept.
    pub fn to_bytes_into(&self, b: &mut Vec<u8>, size: usize) -> io::Result<()> {
        b.clear();
        b.push(0);
        b.extend_from_slice(&self.cylinder.to_be_bytes());
        b.extend_from_slice(&self.head.to_be_bytes());
        for r in &self.records {
            if r.key.len() > 255 || r.data.len() > 0xFFFF {
                return Err(invalid("key or data too long"));
            }
            let mut count = r.count();
            if r.overflow {
                count[0] |= 0x80;
            }
            b.extend_from_slice(&count);
            b.extend_from_slice(&r.key);
            b.extend_from_slice(&r.data);
        }
        b.extend_from_slice(&END_OF_TRACK);
        if b.len() > size {
            return Err(invalid("the records do not fit on the track"));
        }
        b.resize(size, 0);
        Ok(())
    }
}

/// A track image kept in storage.
struct Cached {
    /// The track's number: cylinder × heads + head.
    track: u32,
    image: Vec<u8>,
    /// When it was used last, for the least recently used.
    used: u64,
    /// When it was changed first since it was last written: the file
    /// does not have it yet.
    changed: Option<Instant>,
    /// The version of its last change ([`CkdImage::versions`]); zero as
    /// read from the file.
    version: u64,
    /// Its last write to the file failed.
    failed: bool,
}

impl fmt::Debug for Cached {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Cached")
            .field("track", &self.track)
            .field("changed", &self.changed)
            .field("failed", &self.failed)
            .finish_non_exhaustive()
    }
}

/// The file of an image and, for a compressed image, its tables: what
/// tracks are read from and placed in.
#[derive(Debug)]
struct Store<F> {
    /// The file; taken only by `into_inner`.
    file: Option<F>,
    compressed: Option<Cckd>,
    /// The files below a shadow file, from the one just below it down to
    /// the base, each with its tables: read, never written (D133).
    lower: Vec<(F, Cckd)>,
    /// The tracks of a compressed image that the file has unpacked
    /// ([`CkdImage::write_through`]), to be packed later: each with the
    /// version of the change the file holds, and when it was written.
    loose: BTreeMap<u32, (u64, Instant)>,
    /// The image is closed: nothing is packed any more.
    ended: bool,
    /// What synchronizes the file with the host's disk, if anything.
    syncer: Option<Syncer>,
    /// When it does.
    fsync: Fsync,
    /// Told when that fails before the first write ([`Fsync::Never`]).
    tell: Option<Tell>,
    /// When the first write came that no synchronization covers yet.
    unsynced: Option<Instant>,
    /// The tracks of an uncompressed image written since the last
    /// synchronization that worked, if there are any ([`Fsync::Within`]):
    /// their offsets and lengths in the file.
    since: BTreeMap<u64, usize>,
    /// A synchronization failed, and those tracks, which may be lost in
    /// the host's system, are not written again yet.
    lost: bool,
    /// A synchronization failed, and what it may have lost is not known,
    /// as nothing notes it with [`Fsync::Never`]: its error, which every
    /// later one has as well.
    unknown: Option<String>,
    /// Counts the synchronizations that worked.
    synced: u64,
    /// The tracks a compactor packed into new space of a synchronized
    /// image, their entries to be set once a synchronization has put the
    /// data on the disk: the version packed, the space, and the count of
    /// synchronizations when it was written.
    packed: BTreeMap<u32, (u64, Staged, u64)>,
    /// With more than this many bytes of space given up and waiting for
    /// a synchronization, one is made before its interval.
    bound: u64,
}

/// The space given up in a compressed image that makes a synchronization
/// due before its interval ([`Fsync::Within`]): a track written again and
/// again gives up its space each time, and that space is free only after
/// a synchronization.
const GIVEN_UP_BOUND: u64 = 64 << 20;

/// When an image's file is synchronized with the host's disk (D81). What
/// a channel program wrote is in the file at its end in any case, which
/// a failure of the emulator cannot take away; a failure of the host
/// can, until the file is synchronized.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Fsync {
    /// When the image is closed, and a compressed one once before its
    /// first write, so that the disk does not say "closed" of an image
    /// being written. If that one fails, or the one that covers the run's
    /// writes, no later close works: what the host's system lost is not
    /// known. The image is written all the same
    /// ([`CkdImage::tell_unsynced`]). One that fails after them, of the
    /// free space chain or the header alone, is made good by the next
    /// close, which writes both anew.
    #[default]
    Never,
    /// At most this long after a write, by [`Compactor::compact`] or
    /// [`CkdImage::write_back`]. A failure of the host then harms no
    /// track but those written since the last synchronization. Such a
    /// track of an uncompressed image is as before or as written. One of
    /// a compressed image can also have its entry on the disk without
    /// its data: it then cannot be read, which is told, or reads as an
    /// earlier version of itself; never as another track.
    Within(Duration),
    /// With every [`CkdImage::write_through`], before it returns, a
    /// compressed image's data before its entries: after a failure of
    /// the host every track is as a write that returned left it, or as
    /// one that had not returned yet would have.
    Always,
}

/// Synchronizes an image's file with the host's disk: `File::sync_data`
/// on a handle of the same file.
pub type SyncFile = Arc<dyn Fn() -> io::Result<()> + Send + Sync>;

struct Syncer(SyncFile);

/// Told the error of a synchronization that failed.
pub type TellUnsynced = Arc<dyn Fn(&str) + Send + Sync>;

struct Tell(TellUnsynced);

impl fmt::Debug for Tell {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Tell")
    }
}

impl fmt::Debug for Syncer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Syncer")
    }
}

impl<F: Read + Write + Seek> Store<F> {
    fn file(&mut self) -> &mut F {
        self.file.as_mut().expect("the file of an image")
    }

    /// Reads a track image of the track size from the file, or from the
    /// highest file below a shadow file that has the track (D133).
    fn read(&mut self, layout: Layout, cylinder: u16, head: u16) -> io::Result<Vec<u8>> {
        let size = layout.track_size as usize;
        if let Some(c) = self.compressed.take() {
            let track = c.track(cylinder, head);
            let image = if c.has(track) {
                c.read_track(self.file(), cylinder, head, size)
            } else {
                match self.lower.iter_mut().find(|(_, l)| l.has(track)) {
                    Some((file, l)) => l.read_track(file, cylinder, head, size),
                    None => Err(invalid(format!(
                        "the track at cylinder {cylinder}, head {head} is in no file of the image"
                    ))),
                }
            };
            self.compressed = Some(c);
            return image;
        }
        let mut image = vec![0u8; size];
        let file = self.file();
        file.seek(SeekFrom::Start(layout.offset(cylinder, head)))?;
        file.read_exact(&mut image)?;
        Ok(image)
    }

    /// Whether the file is synchronized while the image is in use
    /// ([`Fsync::Within`], [`Fsync::Always`]). A compressed image is then
    /// kept so that a failure of the host harms no track but those
    /// written since the last synchronization: the space an entry gives
    /// up is reused only after one, what is packed gets its entry after
    /// one, a new table is on the disk before its level 1 entry, and the
    /// option "opened" before everything.
    fn synchronizes(&self) -> bool {
        self.fsync != Fsync::Never && self.syncer.is_some()
    }

    /// Something was written to the file.
    fn wrote(&mut self) {
        self.unsynced.get_or_insert_with(Instant::now);
    }

    /// Runs `f` on the compressed layout and the file.
    fn layout<T>(&mut self, f: impl FnOnce(&mut Cckd, &mut F) -> T) -> Option<T> {
        let mut c = self.compressed.take()?;
        let out = f(&mut c, self.file());
        self.compressed = Some(c);
        Some(out)
    }

    /// Synchronizes the file with the host's disk. After a failure the
    /// host's system may have dropped what was written: it is written
    /// again as the file has it, and what a compactor packed
    /// into new space is given up.
    fn sync(&mut self) -> io::Result<()> {
        let Some(sync) = self.syncer.as_ref().map(|s| Arc::clone(&s.0)) else {
            return Ok(());
        };
        let again = self.rewrite();
        let done = sync().and(again).and(match &self.unknown {
            Some(e) => Err(io::Error::other(e.clone())),
            None => Ok(()),
        });
        match &done {
            Ok(()) => {
                self.layout(|c, _| c.synced());
                self.unsynced = None;
                self.since.clear();
                self.synced += 1;
            }
            Err(e) => {
                if !self.synchronizes() {
                    self.unknown.get_or_insert_with(|| e.to_string());
                }
                self.lost = true;
                let packed = std::mem::take(&mut self.packed);
                self.layout(|c, _| {
                    for (_, staged, _) in packed.into_values() {
                        c.abandon(staged);
                    }
                    c.sync_failed();
                });
                // At once, while the host's system still has the tracks.
                // If this fails, it is done before the next one.
                let _ = self.rewrite();
            }
        }
        done
    }

    /// Writes again what a synchronization that failed may have lost, as
    /// the file has it: nothing if it was done since ([`Cckd::rewrite`]).
    fn rewrite(&mut self) -> io::Result<()> {
        let data = self.fsync != Fsync::Always;
        if let Some(done) = self.layout(|c, file| c.rewrite(file, data)) {
            return done;
        }
        let mut done = Ok(());
        if self.lost {
            let file = self.file.as_mut().expect("the file");
            for (&at, &length) in &self.since {
                done = done.and(write_again(file, at, length));
            }
            self.lost = done.is_err();
        }
        done
    }

    /// Before the first write to a compressed image since it was opened or
    /// closed: its option "opened" is on the host's disk first, whatever
    /// the setting, if there is something that synchronizes. From then on
    /// its tables and free space chain do not hold, and whoever opens the
    /// image after a failure of the host must know.
    fn open_for_writes(&mut self) -> io::Result<()> {
        let Some(sync) = self.syncer.as_ref().map(|s| Arc::clone(&s.0)) else {
            return Ok(());
        };
        match self.layout(|c, file| c.mark_opened(file)) {
            Some(Ok(true)) => {
                self.wrote();
                if self.synchronizes() {
                    return self.sync();
                }
                // With [`Fsync::Never`] a failure is told and keeps the
                // image from being closed, as any does, but not from being
                // written: there are hosts and file systems that cannot
                // synchronize a file, and a system runs there as well.
                if let Err(e) = sync() {
                    let e = e.to_string();
                    if let Some(Tell(tell)) = &self.tell {
                        tell(&e);
                    }
                    self.unknown.get_or_insert(e);
                }
                Ok(())
            }
            Some(Err(e)) => Err(e),
            _ => Ok(()),
        }
    }

    /// A track is in the file as `loose` says: unpacked in that version,
    /// or as it stays.
    fn placed(&mut self, track: u32, loose: Option<u64>) {
        match loose {
            Some(version) => {
                self.loose.insert(track, (version, Instant::now()));
            }
            None => {
                self.loose.remove(&track);
            }
        }
    }

    /// Writes tracks to a file that is synchronized with every write
    /// ([`Fsync::Always`]): the tracks' data, to new space of a
    /// compressed image; a synchronization; then a compressed image's
    /// entries, and a second synchronization. So the disk never has an
    /// entry without its data, and after a failure of the host a track is
    /// as before or as written. Each track with what [`Self::place`]
    /// takes as `loose`.
    fn write_synced(&mut self, layout: Layout, tracks: Tracks) -> io::Result<()> {
        self.open_for_writes()?;
        let mut staged = Vec::new();
        let done = self.write_staged(layout, tracks, &mut staged);
        if done.is_err() {
            // Their entries were not set: nothing points to their data.
            self.layout(|c, _| {
                for (_, s, _) in staged {
                    c.abandon(s);
                }
            });
        }
        done
    }

    /// The steps of [`Self::write_synced`]; `staged` has the tracks whose
    /// entries are still to be set.
    fn write_staged(
        &mut self,
        layout: Layout,
        tracks: Tracks,
        staged: &mut Vec<(u32, Staged, Option<u64>)>,
    ) -> io::Result<()> {
        for (track, ready, loose) in tracks {
            let (cylinder, head) = layout.address(track);
            match ready {
                Ready::Plain(image) => {
                    let file = self.file();
                    file.seek(SeekFrom::Start(layout.offset(cylinder, head)))?;
                    file.write_all(&image)?;
                }
                Ready::Packed(packed) => {
                    let s = self
                        .layout(|c, file| c.stage(file, cylinder, head, packed))
                        .expect("a compressed image")?;
                    match s {
                        Some(s) => staged.push((track, s, loose)),
                        None => self.placed(track, loose),
                    }
                }
            }
            self.wrote();
        }
        if self.unsynced.is_none() {
            return Ok(());
        }
        self.sync()?;
        if staged.is_empty() {
            return Ok(());
        }
        while !staged.is_empty() {
            let (track, s, loose) = staged.remove(0);
            self.layout(|c, file| c.apply(file, s))
                .expect("a compressed image")?;
            self.placed(track, loose);
            self.wrote();
        }
        self.sync()
    }

    /// After a compactor's pass over a file that is synchronized: the
    /// synchronization that is due, and the entries of the tracks packed
    /// into new space that a synchronization has put on the disk. A pass
    /// that was `paused` for a write handed over leaves the
    /// synchronization for packed tracks to that write, which makes one.
    fn upkeep(&mut self, now: Instant, paused: bool) -> io::Result<()> {
        let due = match self.fsync {
            Fsync::Never => false,
            // At its time, or earlier when much space waits for it.
            Fsync::Within(interval) => {
                self.unsynced
                    .is_some_and(|t| now.saturating_duration_since(t) >= interval)
                    || self
                        .compressed
                        .as_ref()
                        .is_some_and(|c| c.given_up() > self.bound)
            }
            // For packed tracks that wait while no program writes.
            Fsync::Always => !paused && self.packed.values().any(|&(_, _, at)| at == self.synced),
        };
        if due {
            self.sync()?;
        }
        self.apply_packed()
    }

    /// Sets the entries of the tracks packed into new space whose data a
    /// synchronization has put on the disk. One written anew meanwhile
    /// keeps its entry, and the packed image's space is free.
    fn apply_packed(&mut self) -> io::Result<()> {
        let covered: Vec<u32> = self
            .packed
            .iter()
            .filter(|&(_, &(_, _, at))| at < self.synced)
            .map(|(&track, _)| track)
            .collect();
        for track in covered {
            let (version, staged, _) = self.packed.remove(&track).expect("a packed track");
            let current = self.loose.get(&track).is_some_and(|&(v, _)| v == version);
            if !current || self.ended {
                self.layout(|c, _| c.abandon(staged));
                continue;
            }
            self.layout(|c, file| c.apply(file, staged))
                .expect("a compressed image")?;
            self.loose.remove(&track);
            self.wrote();
        }
        Ok(())
    }

    /// Closes the image's file: what is still to be synchronized, then a
    /// compressed image's free space chain and header (with `repair`
    /// whether anything was written or not). With something that
    /// synchronizes, whatever the setting, the header goes to the disk
    /// after the chain it vouches for, and the file is synchronized at
    /// the end: an orderly end leaves nothing to a failure of the host.
    fn close(&mut self, repair: bool) -> io::Result<()> {
        let sync = self.syncer.as_ref().map(|s| Arc::clone(&s.0));
        if repair {
            // What a run left that did not close the image may not be on
            // the disk yet, and the chain is written over space that
            // entries there may still point to.
            self.open_for_writes()?;
        }
        if self.layout(|c, file| c.settle(file)).unwrap_or(Ok(false))? {
            self.wrote();
        }
        // An image whose entries may not be on the disk is not closed: its
        // header would say that the free space chain holds.
        if sync.is_some() && (self.unsynced.is_some() || !self.packed.is_empty()) {
            self.sync()?;
            self.apply_packed()?;
            if self.unsynced.is_some() {
                self.sync()?;
            }
        }
        let closed = self
            .layout(|c, file| {
                if repair {
                    c.mark_repair();
                }
                if !c.dirty() {
                    return Ok(false);
                }
                c.close_with(file, |_| sync.as_ref().map_or(Ok(()), |s| s()))
                    .map(|()| true)
            })
            .unwrap_or(Ok(false));
        let flushed = self.file().flush();
        let last = match (&closed, sync) {
            (Ok(true), Some(sync)) => sync(),
            _ => Ok(()),
        };
        if last.is_err() {
            // The header may not be on the disk: the next close writes it.
            self.layout(|c, _| c.mark_repair());
        }
        closed.map(|_| ()).and(flushed).and(last)
    }

    /// Places a track in the file. `loose` is the version of its change
    /// if it is placed unpacked, to be packed later; none if it is as it
    /// stays.
    fn place(
        &mut self,
        layout: Layout,
        track: u32,
        ready: Ready,
        loose: Option<u64>,
    ) -> io::Result<()> {
        self.open_for_writes()?;
        let (cylinder, head) = layout.address(track);
        if self.synchronizes()
            && let Ready::Packed(packed) = &ready
        {
            // A new table is on the disk before its level 1 entry.
            let staged = self
                .layout(|c, file| c.table_for(file, cylinder, head, packed))
                .expect("a compressed image")?;
            if staged {
                self.wrote();
                self.sync()?;
                self.layout(|c, file| c.adopt_table(file, c.track(cylinder, head)))
                    .expect("a compressed image")?;
            }
        }
        // After that synchronization: what follows is not on the disk.
        self.wrote();
        match ready {
            Ready::Plain(image) => {
                let at = layout.offset(cylinder, head);
                if self.synchronizes() {
                    self.since.insert(at, image.len());
                }
                let file = self.file();
                file.seek(SeekFrom::Start(at))?;
                file.write_all(&image)?;
            }
            Ready::Packed(packed) => {
                let mut c = self.compressed.take().expect("a compressed image");
                let placed = c.place(self.file(), cylinder, head, packed);
                self.compressed = Some(c);
                placed?;
            }
        }
        self.placed(track, loose);
        Ok(())
    }
}

/// What wakes whoever serves an image's compactor ([`Compactor::serve`]).
pub type Wake = Arc<dyn Fn() + Send + Sync>;

/// A track of a write through as it goes to the file, with what
/// [`Store::place`] takes as `loose`.
type Readied = (u32, Ready, Option<u64>);

/// The tracks of a write through.
type Tracks = Vec<Readied>;

/// The write through that an image hands to whoever serves its compactor
/// ([`CkdImage::write_through_later`]). It is in one of three states:
/// handed over and not taken, being written, or ended with its outcome
/// not taken yet.
#[derive(Default)]
struct Handover {
    /// Whoever serves the compactor: what the image sets when it hands a
    /// write over, and what wakes them. None: the image writes through
    /// itself.
    service: Option<(Arc<AtomicBool>, Wake)>,
    /// The write handed over, until the compactor takes it.
    request: Option<(Layout, Tracks)>,
    /// The compactor took it and writes.
    writing: bool,
    /// How it ended, until the image takes that.
    outcome: Option<Result<(), String>>,
}

impl fmt::Debug for Handover {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Handover")
            .field("served", &self.service.is_some())
            .field("handed", &self.request.is_some())
            .field("writing", &self.writing)
            .field("outcome", &self.outcome)
            .finish()
    }
}

/// An image's handover and what tells the image that a write ended.
type Handed = Arc<(Mutex<Handover>, Condvar)>;

/// Locks a handover; its states are whole between any two steps.
fn hand(handover: &Mutex<Handover>) -> MutexGuard<'_, Handover> {
    handover.lock().unwrap_or_else(PoisonError::into_inner)
}

/// A compactor writes what was handed over: when this ends, however it
/// does, the handover has an outcome and the image is told.
struct Writing<'a>(&'a (Mutex<Handover>, Condvar), Option<Result<(), String>>);

impl Drop for Writing<'_> {
    fn drop(&mut self) {
        let (handover, ended) = self.0;
        let mut h = hand(handover);
        h.writing = false;
        h.outcome = Some(
            self.1
                .take()
                .unwrap_or_else(|| Err("the write did not end".to_owned())),
        );
        ended.notify_all();
    }
}

/// Locks a store. A thread that panicked with it locked leaves it as it
/// was between two writes, which is a state of the file as any other.
fn lock<F>(store: &Mutex<Store<F>>) -> MutexGuard<'_, Store<F>> {
    store.lock().unwrap_or_else(PoisonError::into_inner)
}

/// What addresses a track in the file: the heads of a cylinder and the
/// size of a track image.
#[derive(Clone, Copy, Debug)]
struct Layout {
    heads: u32,
    track_size: u32,
}

impl Layout {
    /// The cylinder and head of a track's number.
    fn address(self, track: u32) -> (u16, u16) {
        ((track / self.heads) as u16, (track % self.heads) as u16)
    }

    /// The file offset of a track of an uncompressed image.
    fn offset(self, cylinder: u16, head: u16) -> u64 {
        let track = u64::from(cylinder) * u64::from(self.heads) + u64::from(head);
        HEADER_SIZE as u64 + track * u64::from(self.track_size)
    }
}

/// A track image as it goes to the file.
#[derive(Debug)]
enum Ready {
    /// Of an uncompressed image: the image itself.
    Plain(Vec<u8>),
    /// Of a compressed image.
    Packed(Packed),
}

/// Makes a track image ready for the file: packs it for a compressed
/// image. Needs no lock.
fn ready(packing: Option<Packing>, cylinder: u16, head: u16, image: &[u8]) -> io::Result<Ready> {
    Ok(match packing {
        Some(p) => Ready::Packed(p.pack(cylinder, head, image)?),
        None => Ready::Plain(image.to_vec()),
    })
}

/// An image file, read and written track by track, the tracks used last
/// kept in storage. The changed ones are written to the file when they
/// leave the cache, by [`CkdImage::write_through`] (a compressed image's
/// unpacked, to be packed later), by [`CkdImage::write_back`], and by
/// [`CkdImage::flush`], which also closes a compressed image: its free
/// space and header written. A drop or [`CkdImage::into_inner`] flushes;
/// the drop cannot report an error, so callers that must know flush
/// first.
#[derive(Debug)]
pub struct CkdImage<F: Read + Write + Seek> {
    /// The file and the tables, behind their lock.
    store: Arc<Mutex<Store<F>>>,
    header: Header,
    cylinders: u32,
    /// How a compressed image's tracks are packed.
    packing: Option<Packing>,
    cache: Vec<Cached>,
    /// Counts the uses of cached tracks.
    uses: u64,
    /// Counts the changes of tracks: each has its number as its version.
    versions: u64,
    /// The error of the last write that failed, while a track whose write
    /// failed is still not written.
    failure: Option<String>,
    /// The version of the last change when a flush failed: its caller has
    /// the error, and a drop does not try the same changes again.
    given_up: Option<u64>,
    /// The image packs its unpacked tracks itself at a write-back before
    /// a time; not once a [`Compactor`] was taken for it.
    compacts: bool,
    /// When the file is synchronized with the host's disk.
    fsync: Fsync,
    /// What the image hands to its compactor, shared with it.
    handover: Handed,
    /// The tracks of the write handed over; empty when none is.
    handed: Vec<u32>,
    /// How the last write handed over ended, until it is asked for
    /// ([`Self::written_through`]).
    outcome: Option<Result<(), String>>,
}

/// Packs the tracks of a compressed image that were written through
/// unpacked, while the image is in use, as on a thread of their
/// storage control: each is read with the image's store locked, packed
/// with nothing locked, and placed with the store locked again, unless
/// the track was written anew meanwhile.
///
/// It also writes through what its image hands over
/// ([`CkdImage::write_through_later`]) once somebody serves it
/// ([`Self::serve`], [`Self::write_through`]); that goes before packing.
#[derive(Debug)]
pub struct Compactor<F> {
    store: Arc<Mutex<Store<F>>>,
    layout: Layout,
    /// None for an uncompressed image, whose file it only synchronizes.
    packing: Option<Packing>,
    handover: Handed,
}

/// What a pass of a [`Compactor`] did.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Compacted {
    /// The tracks it packed.
    pub packed: usize,
    /// When the track unpacked longest was written, of those left.
    pub oldest: Option<Instant>,
    /// The first error; the track stays unpacked and is tried again.
    pub error: Option<String>,
    /// The error of a synchronization of the file that failed
    /// ([`Fsync`]); it is tried again at the next pass.
    pub unsynced: Option<String>,
    /// The pass stopped before it had packed all that was due, for a
    /// write handed over to whoever serves the compactor
    /// ([`Compactor::serve`]): another pass is due right after it.
    pub paused: bool,
}

impl<F: Read + Write + Seek> Compactor<F> {
    /// Packs the tracks written through before `before`, or all, in the
    /// order of their numbers. Nothing once the image is closed.
    ///
    /// With a file that is synchronized ([`Fsync`]) a packed track goes
    /// to new space, and its entry is set once a synchronization has put
    /// it on the disk: the one of its interval, one of a write, or with
    /// [`Fsync::Always`] one of this pass when nothing else synchronizes.
    /// The pass also makes the synchronization the interval asks for.
    ///
    /// A pass stops after a track when a write was handed to whoever
    /// serves the compactor ([`Self::serve`]), which goes first
    /// ([`Compacted::paused`]).
    pub fn compact(&self, before: Option<Instant>) -> Compacted {
        self.pass(before, true)
    }

    /// A pass of [`Self::compact`]; `pausing`, it stops for a write
    /// handed over. The image's own pass packs all that is due.
    fn pass(&self, before: Option<Instant>, pausing: bool) -> Compacted {
        let (due, ordered): (Vec<(u32, u64)>, bool) = {
            let store = lock(&self.store);
            if store.ended {
                return Compacted::default();
            }
            // Not what is packed already and waits for its entry.
            let waits =
                |track: &u32, version: u64| store.packed.get(track).is_some_and(|p| p.0 == version);
            let due = store
                .loose
                .iter()
                .filter(|(_, (_, at))| before.is_none_or(|b| *at < b))
                .filter(|&(track, &(version, _))| !waits(track, version))
                .map(|(&track, &(version, _))| (track, version))
                .collect();
            (due, store.synchronizes())
        };
        let mut out = Compacted::default();
        // What is set when a write is handed over to whoever serves this
        // compactor, be it another image's.
        let waiting = hand(&self.handover.0)
            .service
            .as_ref()
            .filter(|_| pausing)
            .map(|(waiting, _)| Arc::clone(waiting));
        for (n, (track, version)) in due.into_iter().enumerate() {
            // A write handed over goes first: the pass packs one track,
            // so that it gets on, and leaves the rest to the next one.
            if n > 0 && waiting.as_ref().is_some_and(|w| w.load(Ordering::Acquire)) {
                out.paused = true;
                break;
            }
            match self.pack(track, version, ordered) {
                Ok(true) => out.packed += 1,
                Ok(false) => {}
                Err(e) => {
                    out.error.get_or_insert_with(|| e.to_string());
                }
            }
        }
        let mut store = lock(&self.store);
        if let Err(e) = store.upkeep(Instant::now(), out.paused) {
            out.unsynced = Some(e.to_string());
        }
        out.oldest = store.loose.values().map(|&(_, at)| at).min();
        out
    }

    /// Somebody serves the compactor from now on: when the image hands a
    /// write over ([`CkdImage::write_through_later`]) it sets `waiting`
    /// and calls `wake`, and they call [`Self::write_through`]. Several
    /// compactors can share both; a pass of [`Self::compact`] stops for
    /// `waiting`. With none, nobody does any more: the image writes
    /// through itself, and takes back what it handed over and nobody
    /// took.
    pub fn serve(&self, service: Option<(Arc<AtomicBool>, Wake)>) {
        hand(&self.handover.0).service = service;
    }

    /// Writes through what the image handed over, if it did, as
    /// [`CkdImage::write_through`] would have, and leaves how that ended
    /// for the image ([`CkdImage::written_through`]). Whether there was
    /// something: whoever uses the image is then to be told.
    pub fn write_through(&self) -> bool {
        let taken = {
            let mut h = hand(&self.handover.0);
            let taken = h.request.take();
            h.writing = taken.is_some();
            taken
        };
        let Some((layout, tracks)) = taken else {
            return false;
        };
        let mut writing = Writing(&self.handover, None);
        let written = lock(&self.store).write_synced(layout, tracks);
        writing.1 = Some(written.map_err(|e| e.to_string()));
        true
    }

    /// Packs a track if the file still has `version` of it unpacked;
    /// `ordered`, into new space, its entry to be set later.
    fn pack(&self, track: u32, version: u64, ordered: bool) -> io::Result<bool> {
        match self.take(track, version)? {
            Some(image) => self.put(track, version, &image, ordered),
            None => Ok(false),
        }
    }

    /// Whether the store still has `version` of a track unpacked, and is
    /// open.
    fn has(store: &Store<F>, track: u32, version: u64) -> bool {
        !store.ended && store.loose.get(&track).is_some_and(|&(v, _)| v == version)
    }

    /// The image of a track the file has unpacked in `version`, read
    /// with the store locked; none if it no longer has that.
    fn take(&self, track: u32, version: u64) -> io::Result<Option<Vec<u8>>> {
        let (cylinder, head) = self.layout.address(track);
        let mut store = lock(&self.store);
        if !Self::has(&store, track, version) {
            return Ok(None);
        }
        store.read(self.layout, cylinder, head).map(Some)
    }

    /// Packs `image`, with nothing locked, and places it with the store
    /// locked, unless the track was written anew since it was taken in
    /// `version`: whether it was placed.
    fn put(&self, track: u32, version: u64, image: &[u8], ordered: bool) -> io::Result<bool> {
        let (cylinder, head) = self.layout.address(track);
        let Some(packing) = self.packing else {
            return Ok(false);
        };
        let packed = packing.pack(cylinder, head, image)?;
        let mut store = lock(&self.store);
        if !Self::has(&store, track, version) {
            return Ok(false);
        }
        if packed.stored() {
            // Packing does not make it shorter: it stays as the file
            // has it, and is not written again.
            store.placed(track, None);
            return Ok(false);
        }
        if !ordered {
            store.place(self.layout, track, Ready::Packed(packed), None)?;
            return Ok(true);
        }
        // The entry follows a synchronization ([`Store::upkeep`]).
        store.open_for_writes()?;
        let staged = store
            .layout(|c, file| c.stage(file, cylinder, head, packed))
            .expect("a compressed image")?;
        store.wrote();
        match staged {
            Some(staged) => {
                let at = store.synced;
                if let Some((_, old, _)) = store.packed.insert(track, (version, staged, at)) {
                    store.layout(|c, _| c.abandon(old));
                }
            }
            None => store.placed(track, None),
        }
        Ok(true)
    }
}

/// What an image file is, by its headers and tables alone, read without
/// writing anything (`ferrite import`): its device header, format and
/// cylinders. [`CkdImage::open`] takes the file for use, and closing it
/// writes a compressed image's header; this only reads.
pub fn inspect<F: Read + Seek>(file: &mut F) -> io::Result<(Header, Format, u32)> {
    let mut bytes = [0u8; HEADER_SIZE];
    file.seek(SeekFrom::Start(0))?;
    file.read_exact(&mut bytes)?;
    let (header, format) = Header::parse(&bytes)?;
    let cylinders = match format {
        Format::Plain => {
            let length = file.seek(SeekFrom::End(0))?;
            let cylinder = u64::from(header.heads) * u64::from(header.track_size);
            let tracks = length.saturating_sub(HEADER_SIZE as u64);
            if tracks % cylinder != 0 {
                return Err(invalid("the file does not hold whole cylinders"));
            }
            u32::try_from(tracks / cylinder).map_err(|_| invalid("too many cylinders"))?
        }
        Format::Compressed | Format::Compressed64 => {
            Cckd::open(file, format == Format::Compressed64, header.heads)?.cylinders()
        }
    };
    Ok((header, format, cylinders))
}

impl<F: Read + Write + Seek> CkdImage<F> {
    /// Opens an image of any format: reads and checks its headers.
    pub fn open(mut file: F) -> io::Result<Self> {
        let mut bytes = [0u8; HEADER_SIZE];
        file.seek(SeekFrom::Start(0))?;
        file.read_exact(&mut bytes)?;
        let (header, format) = Header::parse(&bytes)?;
        let (cylinders, compressed) = match format {
            Format::Plain => {
                let length = file.seek(SeekFrom::End(0))?;
                let cylinder = u64::from(header.heads) * u64::from(header.track_size);
                let tracks = length.saturating_sub(HEADER_SIZE as u64);
                if tracks % cylinder != 0 {
                    return Err(invalid("the file does not hold whole cylinders"));
                }
                let cylinders =
                    u32::try_from(tracks / cylinder).map_err(|_| invalid("too many cylinders"))?;
                (cylinders, None)
            }
            Format::Compressed | Format::Compressed64 => {
                let c = Cckd::open(&mut file, format == Format::Compressed64, header.heads)?;
                (c.cylinders(), Some(c))
            }
        };
        Ok(Self::with(file, header, cylinders, compressed))
    }

    /// Opens a compressed image with shadow files (D133): `base` and the
    /// existing `shadows` in their order, all read; the highest of them
    /// is written, unless `new` is given, an empty file that becomes a
    /// new shadow file above them and is written instead. The shadows
    /// must be of the base: the same device header, format and tables'
    /// size. Only the file written is ever written to.
    pub fn open_with_shadows(base: F, shadows: Vec<F>, new: Option<F>) -> io::Result<Self> {
        let mut files = Vec::new();
        let mut first: Option<(Header, Format)> = None;
        for (n, mut file) in std::iter::once(base).chain(shadows).enumerate() {
            let mut bytes = [0u8; HEADER_SIZE];
            file.seek(SeekFrom::Start(0))?;
            file.read_exact(&mut bytes)?;
            let (header, format, shadow) = Header::parse_shadow(&bytes)?;
            let what = if n == 0 { "the base" } else { "a shadow file" };
            if format == Format::Plain {
                return Err(invalid(
                    "shadow files need a compressed base (CCKD or CCKD64)",
                ));
            }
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
            if let Some((h, f)) = &first
                && (h.heads != header.heads
                    || h.track_size != header.track_size
                    || h.device_type != header.device_type
                    || *f != format)
            {
                return Err(invalid("a shadow file of another device than its base"));
            }
            let c = Cckd::open_as(
                &mut file,
                format == Format::Compressed64,
                header.heads,
                shadow,
            )?;
            if let Some((_, base)) = files.first()
                && Cckd::geometry(base) != c.geometry()
            {
                return Err(invalid("a shadow file of another size than its base"));
            }
            first.get_or_insert((header, format));
            files.push((file, c));
        }
        let (header, format) = first.expect("a base");
        let (file, compressed) = match new {
            Some(mut file) => {
                file.seek(SeekFrom::Start(0))?;
                file.write_all(&header.to_bytes_shadow(format))?;
                let c = Cckd::create_shadow(&mut file, &files[0].1)?;
                (file, c)
            }
            None => files.pop().expect("a base"),
        };
        let cylinders = compressed.cylinders();
        let image = Self::with(file, header, cylinders, Some(compressed));
        files.reverse();
        lock(&image.store).lower = files;
        Ok(image)
    }

    /// Checks the tables of a shadow file on its own, without its base
    /// (D133): its headers, its level 1 and 2 tables and the spaces they
    /// point to. Its cylinders, if they are in order.
    pub fn check_shadow(mut file: F) -> io::Result<u32> {
        let mut bytes = [0u8; HEADER_SIZE];
        file.seek(SeekFrom::Start(0))?;
        file.read_exact(&mut bytes)?;
        let (header, format, shadow) = Header::parse_shadow(&bytes)?;
        if !shadow {
            return Err(invalid("no shadow file"));
        }
        let c = Cckd::open_as(
            &mut file,
            format == Format::Compressed64,
            header.heads,
            true,
        )?;
        Ok(c.cylinders())
    }

    /// The number of files below the one written: its shadow files and
    /// base (D133).
    pub fn files_below(&self) -> usize {
        lock(&self.store).lower.len()
    }

    /// An image of `file`, nothing cached yet.
    fn with(file: F, header: Header, cylinders: u32, compressed: Option<Cckd>) -> Self {
        Self {
            packing: compressed.as_ref().map(Cckd::packing),
            store: Arc::new(Mutex::new(Store {
                file: Some(file),
                compressed,
                lower: Vec::new(),
                loose: BTreeMap::new(),
                ended: false,
                syncer: None,
                fsync: Fsync::Never,
                tell: None,
                unsynced: None,
                since: BTreeMap::new(),
                lost: false,
                unknown: None,
                synced: 0,
                packed: BTreeMap::new(),
                bound: GIVEN_UP_BOUND,
            })),
            header,
            cylinders,
            cache: Vec::new(),
            uses: 0,
            versions: 0,
            failure: None,
            given_up: None,
            compacts: true,
            fsync: Fsync::Never,
            handover: Handed::default(),
            handed: Vec::new(),
            outcome: None,
        }
    }

    /// Has the image's file synchronized with the host's disk by `sync`,
    /// as `fsync` says, and in any case when the image is closed.
    pub fn set_fsync(&mut self, fsync: Fsync, sync: SyncFile) {
        let mut store = lock(&self.store);
        store.fsync = fsync;
        store.syncer = Some(Syncer(sync));
        if fsync != Fsync::Never
            && let Some(c) = &mut store.compressed
        {
            c.synchronize();
        }
        self.fsync = fsync;
    }

    /// Has `tell` told, at once, that with [`Fsync::Never`] the option
    /// "opened" of a compressed image could not be synchronized before the
    /// first write: the image is written, but after a failure of the host
    /// it can say that it was closed and be damaged. Once, as the image is
    /// not closed any more. Called with the image locked.
    pub fn tell_unsynced(&mut self, tell: TellUnsynced) {
        lock(&self.store).tell = Some(Tell(tell));
    }

    /// Notes the tracks that the file of an image that packs its tracks
    /// has unpacked, to be packed as those written through are
    /// ([`Self::write_back`], [`Self::compactor`]): what a run that ended
    /// without closing the image wrote through and did not pack any more.
    /// For an image opened to be written; how many they are. One that
    /// packing does not make shorter stays as it is.
    pub fn pack_unpacked(&mut self) -> io::Result<usize> {
        if !self.packing.is_some_and(Packing::compresses) {
            return Ok(0);
        }
        let mut store = lock(&self.store);
        let tracks = store
            .layout(|c, file| c.unpacked(file))
            .expect("a compressed image")?;
        let now = Instant::now();
        for &track in &tracks {
            store.loose.entry(track as u32).or_insert((0, now));
        }
        Ok(tracks.len())
    }

    /// The tracks of a compressed image that cannot be read, by cylinder
    /// and head: the image was not closed, and their entries point
    /// beyond the end of its file, as a failure of the host can leave
    /// them. They can be written.
    pub fn damaged(&self) -> Vec<(u16, u16)> {
        let layout = self.layout();
        lock(&self.store)
            .compressed
            .as_ref()
            .map(|c| c.damaged().map(|t| layout.address(t as u32)).collect())
            .unwrap_or_default()
    }

    /// Creates an uncompressed image of `cylinders` empty tracks (home
    /// address and R0), as `dasdinit -r` does.
    pub fn create(file: F, header: Header, cylinders: u16) -> io::Result<Self> {
        let size = header.track_size as usize;
        Self::create_with(file, header, cylinders, |c, h| {
            Track::empty(c, h).to_bytes(size)
        })
    }

    /// Creates an uncompressed image of `cylinders` cylinders whose track
    /// images `track` gives, in order of cylinder and head.
    pub fn create_with(
        mut file: F,
        header: Header,
        cylinders: u16,
        mut track: impl FnMut(u16, u16) -> io::Result<Vec<u8>>,
    ) -> io::Result<Self> {
        file.seek(SeekFrom::Start(0))?;
        file.write_all(&header.to_bytes())?;
        let heads = u16::try_from(header.heads).map_err(|_| invalid("too many heads"))?;
        for c in 0..cylinders {
            for h in 0..heads {
                let image = track(c, h)?;
                if image.len() != header.track_size as usize {
                    return Err(invalid("a track image must have the track size"));
                }
                file.write_all(&image)?;
            }
        }
        file.flush()?;
        Ok(Self::with(file, header, u32::from(cylinders), None))
    }

    /// Creates a compressed image (`format` CCKD or CCKD64) of
    /// `cylinders` empty tracks (home address and R0), as `dasdinit -z
    /// -r` does; tracks written are compressed with `compression`.
    pub fn create_compressed(
        mut file: F,
        header: Header,
        cylinders: u32,
        format: Format,
        compression: Compression,
    ) -> io::Result<Self> {
        if format == Format::Plain {
            return Err(invalid("not a compressed format"));
        }
        file.seek(SeekFrom::Start(0))?;
        file.write_all(&header.to_bytes_as(format))?;
        let c = Cckd::create(
            &mut file,
            format == Format::Compressed64,
            header.heads,
            cylinders,
            compression,
        )?;
        let image = Self::with(file, header, cylinders, Some(c));
        // What is in the file now waits for a synchronization as any write
        // does, so that one that fails is remembered though nothing else is
        // written: a second try can work without what the first one lost.
        lock(&image.store).wrote();
        Ok(image)
    }

    /// A compressed image's tables as they are now, for the tests of
    /// [`crate::cckd`].
    #[cfg(test)]
    pub(crate) fn tables(&self) -> Cckd {
        lock(&self.store)
            .compressed
            .clone()
            .expect("a compressed image")
    }

    /// What addresses a track in the file.
    fn layout(&self) -> Layout {
        Layout {
            heads: self.header.heads,
            track_size: self.header.track_size,
        }
    }

    /// The device header.
    pub fn header(&self) -> &Header {
        &self.header
    }

    /// The format of the image.
    pub fn format(&self) -> Format {
        match &lock(&self.store).compressed {
            None => Format::Plain,
            Some(c) if c.wide() => Format::Compressed64,
            Some(_) => Format::Compressed,
        }
    }

    /// The number of cylinders.
    pub fn cylinders(&self) -> u32 {
        self.cylinders
    }

    /// Checks a track address.
    fn check(&self, cylinder: u16, head: u16) -> io::Result<()> {
        if u32::from(cylinder) >= self.cylinders || u32::from(head) >= self.header.heads {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("no track at cylinder {cylinder}, head {head}"),
            ));
        }
        Ok(())
    }

    /// Reads a track image of the track size: from storage if it is
    /// cached, else from the file, and then cached.
    pub fn read_track(&mut self, cylinder: u16, head: u16) -> io::Result<Vec<u8>> {
        self.read_track_with(cylinder, head, <[u8]>::to_vec)
    }

    /// [`Self::read_track`] lent to `f` rather than copied: a cached track
    /// is read without a copy.
    pub fn read_track_with<R>(
        &mut self,
        cylinder: u16,
        head: u16,
        f: impl FnOnce(&[u8]) -> R,
    ) -> io::Result<R> {
        self.collect(true);
        self.check(cylinder, head)?;
        let track = self.number(cylinder, head);
        let i = match self.position(track) {
            Some(i) => {
                self.touch(i);
                i
            }
            None => {
                let image = self.read_file(cylinder, head)?;
                self.insert(track, image, None);
                self.cache.len() - 1
            }
        };
        Ok(f(&self.cache[i].image))
    }

    /// Writes a track image of exactly the track size, to storage; the
    /// file has it when the track leaves the cache, is written through or
    /// is written back. An image equal to the cached one changes nothing.
    pub fn write_track(&mut self, cylinder: u16, head: u16, image: &[u8]) -> io::Result<()> {
        self.write_track_owned(cylinder, head, image.to_vec())
    }

    /// [`Self::write_track`] with an image that is given away: where it
    /// differs from the cached one it takes its place, without a copy.
    pub fn write_track_owned(
        &mut self,
        cylinder: u16,
        head: u16,
        mut image: Vec<u8>,
    ) -> io::Result<()> {
        self.write_track_swap(cylinder, head, &mut image)
    }

    /// [`Self::write_track_owned`] that gives storage back: where `image`
    /// differs from the cached one the two change places, so that `image`
    /// has the old one's storage for the next write; a track not cached
    /// takes `image` and leaves it empty.
    pub fn write_track_swap(
        &mut self,
        cylinder: u16,
        head: u16,
        image: &mut Vec<u8>,
    ) -> io::Result<()> {
        if image.len() != self.header.track_size as usize {
            return Err(invalid("a track image must have the track size"));
        }
        self.collect(true);
        self.check(cylinder, head)?;
        let track = self.number(cylinder, head);
        match self.position(track) {
            Some(i) => {
                self.touch(i);
                let e = &mut self.cache[i];
                if e.image != *image {
                    std::mem::swap(&mut e.image, image);
                    e.changed.get_or_insert_with(Instant::now);
                    self.versions += 1;
                    e.version = self.versions;
                }
            }
            None => self.insert(track, std::mem::take(image), Some(Instant::now())),
        }
        Ok(())
    }

    /// Writes the changed tracks to the file at once, so that the file
    /// has what a program takes for written: in the order of their
    /// numbers, a compressed image's tracks unpacked, to be packed later
    /// ([`Self::write_back`], [`Self::compactor`]). A track whose write
    /// fails stays changed and cached; the error is the first one.
    pub fn write_through(&mut self) -> io::Result<()> {
        self.collect(true);
        let due = self.changed();
        self.write(due, true)
    }

    /// The cached tracks that are changed, in the order of their numbers.
    fn changed(&self) -> Vec<usize> {
        let mut due: Vec<usize> = (0..self.cache.len())
            .filter(|&i| self.cache[i].changed.is_some())
            .collect();
        due.sort_by_key(|&i| self.cache[i].track);
        due
    }

    /// As [`Self::write_through`], but handed to whoever serves the
    /// image's compactor ([`Compactor::serve`]) where writing through
    /// takes long, which is where the file is synchronized each time
    /// ([`Fsync::Always`]). Whether it was handed over: then the caller
    /// goes on, the tracks are not to be taken for written until
    /// [`Self::written_through`] says how the write ended, and whatever
    /// else is done with the image meanwhile waits for it. If not
    /// (nothing is changed, nobody serves, or writing through is
    /// short), nothing was done, and [`Self::write_through`] is to be
    /// called.
    pub fn write_through_later(&mut self) -> bool {
        if self.fsync != Fsync::Always || hand(&self.handover.0).service.is_none() {
            return false;
        }
        self.collect(true);
        let due = self.changed();
        if due.is_empty() {
            return false;
        }
        let mut tracks = Vec::with_capacity(due.len());
        for (_, ready) in self.readied(&due, true) {
            match ready {
                Ok(track) => tracks.push(track),
                // Writing through tells that error.
                Err(_) => return false,
            }
        }
        let mut h = hand(&self.handover.0);
        let Some((waiting, wake)) = h.service.clone() else {
            return false;
        };
        h.request = Some((self.layout(), tracks));
        drop(h);
        self.handed = due.iter().map(|&i| self.cache[i].track).collect();
        waiting.store(true, Ordering::Release);
        wake();
        true
    }

    /// How the write handed over ([`Self::write_through_later`]) ended:
    /// none while the compactor has not written it. A track whose write
    /// failed stays changed and cached, as after [`Self::write_through`].
    /// Without a write handed over, it is done.
    pub fn written_through(&mut self) -> Option<io::Result<()>> {
        if !self.collect(false) {
            return None;
        }
        Some(
            self.outcome
                .take()
                .unwrap_or(Ok(()))
                .map_err(io::Error::other),
        )
    }

    /// Takes how the write handed over ended, if it has: its tracks are
    /// then written or failed, and the outcome is kept for
    /// [`Self::written_through`]. To `wait` is to have it ended on
    /// return: the image waits for the compactor that writes it, or
    /// writes it itself if the compactor has not taken it. The image
    /// does that as well when nobody serves the compactor any more.
    /// Whether no write is handed over any more.
    fn collect(&mut self, wait: bool) -> bool {
        if self.handed.is_empty() {
            return true;
        }
        let handover = Arc::clone(&self.handover);
        let (handover, ended) = &*handover;
        let mut h = hand(handover);
        if (wait || h.service.is_none())
            && let Some((layout, tracks)) = h.request.take()
        {
            drop(h);
            let written = lock(&self.store).write_synced(layout, tracks);
            self.settle_handed(written.map_err(|e| e.to_string()));
            return true;
        }
        while wait && h.writing {
            h = ended.wait(h).unwrap_or_else(PoisonError::into_inner);
        }
        let Some(outcome) = h.outcome.take() else {
            return false;
        };
        drop(h);
        self.settle_handed(outcome);
        true
    }

    /// The write handed over ended with `outcome`: its tracks are not
    /// changed any more, or are marked failed. None of them was changed
    /// or left the cache meanwhile, as whatever does that waits for the
    /// write first.
    fn settle_handed(&mut self, outcome: Result<(), String>) {
        for track in std::mem::take(&mut self.handed) {
            if let Some(i) = self.position(track) {
                self.settle(i, outcome.as_ref().err().cloned());
            }
        }
        self.outcome = Some(outcome);
    }

    /// The cached tracks at `due` as they go to a file that is
    /// synchronized with every write: `through`, a compressed image's
    /// unpacked. For each its index, and the track as
    /// [`Store::write_synced`] takes it or the error of making it.
    fn readied(&self, due: &[usize], through: bool) -> Vec<(usize, io::Result<Readied>)> {
        let layout = self.layout();
        let later = through && self.packing.is_some_and(Packing::compresses);
        let packing = if later {
            self.packing.map(Packing::plain)
        } else {
            self.packing
        };
        due.iter()
            .map(|&i| {
                let (track, version) = (self.cache[i].track, self.cache[i].version);
                let (cylinder, head) = layout.address(track);
                let ready = ready(packing, cylinder, head, &self.cache[i].image).map(|r| {
                    // A null track takes no space: there is nothing to pack.
                    let loose =
                        (later && !matches!(r, Ready::Packed(Packed::Null(_)))).then_some(version);
                    (track, r, loose)
                });
                (i, ready)
            })
            .collect()
    }

    /// Writes the cached tracks at `due` to the file: `through`, a
    /// compressed image's unpacked, to be packed later; else as they
    /// stay. The error is the first one.
    fn write(&mut self, due: Vec<usize>, through: bool) -> io::Result<()> {
        if self.fsync == Fsync::Always {
            return self.write_synced(due, through);
        }
        let mut first = Ok(());
        for i in due {
            if let Err(e) = self.store_as(i, through)
                && first.is_ok()
            {
                first = Err(e);
            }
        }
        first
    }

    /// As [`Self::write`] for a file that is synchronized with every
    /// write ([`Fsync::Always`]): the tracks are not changed any more
    /// only once the file is synchronized with them in it; after a
    /// failure they are written again, not only synchronized again, as
    /// the host's system may have dropped them.
    fn write_synced(&mut self, due: Vec<usize>, through: bool) -> io::Result<()> {
        let layout = self.layout();
        let (mut first, mut written, mut tracks) = (Ok(()), Vec::new(), Vec::new());
        for (i, ready) in self.readied(&due, through) {
            match ready {
                Ok(track) => {
                    tracks.push(track);
                    written.push(i);
                }
                Err(e) => {
                    self.settle(i, Some(e.to_string()));
                    if first.is_ok() {
                        first = Err(e);
                    }
                }
            }
        }
        if written.is_empty() {
            return first;
        }
        let done = lock(&self.store).write_synced(layout, tracks);
        let error = done.as_ref().err().map(ToString::to_string);
        for i in written {
            self.settle(i, error.clone());
        }
        first.and(done)
    }

    /// Writes the changed tracks to the file as they stay, a compressed
    /// image's packed, in the order of their numbers: those changed
    /// before `before`, or all. Then packs the tracks that were written
    /// through unpacked before `before`, or all; before a time only if
    /// no compactor was taken for the image ([`Self::compactor`]). A
    /// track whose write fails stays changed and cached; the error is the
    /// first one.
    pub fn write_back(&mut self, before: Option<Instant>) -> io::Result<()> {
        // A write handed over is waited for only where everything is to
        // be in the file; before a time its tracks are left to it.
        self.collect(before.is_none());
        let mut due: Vec<usize> = (0..self.cache.len())
            .filter(|&i| {
                self.cache[i]
                    .changed
                    .is_some_and(|t| before.is_none_or(|b| t < b))
                    && !self.is_handed(self.cache[i].track)
            })
            .collect();
        due.sort_by_key(|&i| self.cache[i].track);
        let mut first = self.write(due, false);
        if (self.compacts || before.is_none())
            && let Some(c) = self.packs()
        {
            let c = c.pass(before, false);
            if let Some(e) = c.error.or(c.unsynced)
                && first.is_ok()
            {
                first = Err(io::Error::other(e));
            }
        }
        first
    }

    /// What packs this image's unpacked tracks, if it is compressed,
    /// synchronizes its file, if that is done at an interval, and can
    /// write through for it, if that synchronizes the file each time.
    fn packs(&self) -> Option<Compactor<F>> {
        let packing = self.packing.filter(|p| p.compresses());
        if packing.is_none() && self.fsync == Fsync::Never {
            return None;
        }
        Some(Compactor {
            store: Arc::clone(&self.store),
            layout: self.layout(),
            packing,
            handover: Arc::clone(&self.handover),
        })
    }

    /// Whether the track is of the write handed over.
    fn is_handed(&self, track: u32) -> bool {
        self.handed.contains(&track)
    }

    /// A compactor for the image, to pack its unpacked tracks on another
    /// thread while the image is in use, to synchronize its file at its
    /// interval ([`Fsync::Within`]), and to write through for it
    /// ([`Fsync::Always`], [`Self::write_through_later`]); none for an
    /// image with none of these to do. From then on a write-back before a
    /// time leaves the first two to it; a write-back of everything still
    /// packs all.
    pub fn compactor(&mut self) -> Option<Compactor<F>> {
        let c = self.packs()?;
        self.compacts = false;
        Some(c)
    }

    /// When the oldest of what a write-back has to do came up: the change
    /// of a track that the file does not have, or, while the image packs
    /// its tracks itself, the writing through of a track still unpacked.
    pub fn oldest_change(&self) -> Option<Instant> {
        // A write handed over is not the write-back's to do.
        let changed = self
            .cache
            .iter()
            .filter(|e| !self.is_handed(e.track))
            .filter_map(|e| e.changed)
            .min();
        let unpacked = if self.compacts {
            let store = lock(&self.store);
            let unsynced = match store.fsync {
                Fsync::Within(_) => store.unsynced,
                _ => None,
            };
            [store.loose.values().map(|&(_, at)| at).min(), unsynced]
                .into_iter()
                .flatten()
                .min()
        } else {
            None
        };
        [changed, unpacked].into_iter().flatten().min()
    }

    /// The error of the last write to the file that failed, while a track
    /// whose write failed is not written yet.
    pub fn failure(&self) -> Option<&str> {
        self.failure.as_deref()
    }

    /// Writes the changed tracks to the file ([`Self::write_back`]) and
    /// flushes it; a compressed image is closed: its free space and header
    /// are written. It can be written to again. The error is the first
    /// one; what could not be written then is tried again by the next
    /// write-back or flush, not when the image is dropped, unless a track
    /// was changed in between.
    pub fn flush(&mut self) -> io::Result<()> {
        let written = self.write_all();
        self.close(false, written)
    }

    /// Whether a compressed image was not closed when it was opened (its
    /// option "opened" on): a run ended without closing it, or still has
    /// it open. Ferrite works out its free space from the tables as it
    /// opens it.
    pub fn not_closed(&self) -> bool {
        lock(&self.store)
            .compressed
            .as_ref()
            .is_some_and(Cckd::not_closed)
    }

    /// Writes what is changed, then the free space and the header of a
    /// compressed image as a close does, whether anything was written or
    /// not, so that the option "opened" goes off; flushes the file. For an
    /// uncompressed image, a flush.
    pub fn repair(&mut self) -> io::Result<()> {
        let written = self.write_all();
        self.close(true, written)
    }

    /// Closes the file after [`Self::write_all`], which ended with
    /// `written`. Meanwhile a synchronization of the compactor's pass may
    /// have failed, and the track it had packed is unpacked again: packed
    /// after the close it would open the image, which its caller takes for
    /// closed. So it is packed first. A pass that fails so each time
    /// leaves it at that: the file has the track, unpacked.
    fn close(&mut self, repair: bool, mut written: io::Result<()>) -> io::Result<()> {
        let packs = self.packing.is_some_and(Packing::compresses);
        let mut tries = 3;
        loop {
            // Held from the look to the close: no pass comes between.
            let mut store = lock(&self.store);
            if tries == 0 || written.is_err() || !packs || store.loose.is_empty() {
                return written.and(store.close(repair));
            }
            drop(store);
            tries -= 1;
            written = self.write_all();
        }
    }

    /// Writes all that is changed, before a close; if that fails, the
    /// drop gives it up.
    fn write_all(&mut self) -> io::Result<()> {
        let written = self.write_back(None);
        self.given_up = written.is_err().then_some(self.versions);
        written
    }

    /// The number of a track: cylinder × heads + head.
    fn number(&self, cylinder: u16, head: u16) -> u32 {
        u32::from(cylinder) * self.header.heads + u32::from(head)
    }

    /// The index of a track in the cache.
    fn position(&self, track: u32) -> Option<usize> {
        self.cache.iter().position(|e| e.track == track)
    }

    /// The cached track at `i` is used.
    fn touch(&mut self, i: usize) {
        self.uses += 1;
        self.cache[i].used = self.uses;
    }

    /// Caches a track image, changed at `changed` or as in the file.
    fn insert(&mut self, track: u32, image: Vec<u8>, changed: Option<Instant>) {
        self.make_room();
        self.uses += 1;
        let version = match changed {
            Some(_) => {
                self.versions += 1;
                self.versions
            }
            None => 0,
        };
        self.cache.push(Cached {
            track,
            image,
            used: self.uses,
            changed,
            version,
            failed: false,
        });
    }

    /// Makes room for one more track: the one used longest ago leaves the
    /// cache, written first if changed. A track whose write fails stays,
    /// and another one leaves; if none is left but such tracks, the cache
    /// grows past its size.
    fn make_room(&mut self) {
        while self.cache.len() >= CACHED_TRACKS {
            let Some(i) = (0..self.cache.len())
                .filter(|&i| !self.cache[i].failed)
                .min_by_key(|&i| self.cache[i].used)
            else {
                return;
            };
            if self.cache[i].changed.is_some() && self.store(i).is_err() {
                continue;
            }
            self.cache.swap_remove(i);
        }
    }

    /// Writes the cached track at `i` to the file as it stays: then it is
    /// not changed; if the write fails, it is marked failed and the error
    /// kept.
    fn store(&mut self, i: usize) -> io::Result<()> {
        self.store_as(i, false)
    }

    /// Writes the cached track at `i` to the file: `through`, a
    /// compressed image's track unpacked, to be packed later; else as it
    /// stays.
    fn store_as(&mut self, i: usize, through: bool) -> io::Result<()> {
        let (track, version) = (self.cache[i].track, self.cache[i].version);
        let layout = self.layout();
        let (cylinder, head) = layout.address(track);
        let later = through && self.packing.is_some_and(Packing::compresses);
        let packing = if later {
            self.packing.map(Packing::plain)
        } else {
            self.packing
        };
        let written = ready(packing, cylinder, head, &self.cache[i].image).and_then(|r| {
            // A null track takes no space: there is nothing to pack.
            let loose = (later && !matches!(r, Ready::Packed(Packed::Null(_)))).then_some(version);
            lock(&self.store).place(layout, track, r, loose)
        });
        self.settle(i, written.as_ref().err().map(ToString::to_string));
        written
    }

    /// The write of the cached track at `i` ended, with `error` if it
    /// failed: the track is then not changed, or marked failed and the
    /// error kept.
    fn settle(&mut self, i: usize, error: Option<String>) {
        let e = &mut self.cache[i];
        match error {
            None => {
                e.changed = None;
                e.failed = false;
                if !self.cache.iter().any(|e| e.failed) {
                    self.failure = None;
                }
            }
            Some(error) => {
                e.failed = true;
                self.failure = Some(error);
            }
        }
    }

    /// Reads a track image of the track size from the file.
    fn read_file(&mut self, cylinder: u16, head: u16) -> io::Result<Vec<u8>> {
        lock(&self.store).read(self.layout(), cylinder, head)
    }

    /// The file, after a flush. A compactor of the image packs nothing
    /// from then on.
    pub fn into_inner(mut self) -> io::Result<F> {
        self.flush()?;
        let mut store = lock(&self.store);
        store.ended = true;
        Ok(store.file.take().expect("the file of an image"))
    }
}

impl<F: Read + Write + Seek> Drop for CkdImage<F> {
    fn drop(&mut self) {
        if lock(&self.store).file.is_some() {
            // What a flush could not write is lost and its caller knows.
            // To try it again would open a compressed image that was just
            // closed, and leave it so where the process ends meanwhile.
            let _ = if self.given_up == Some(self.versions) {
                lock(&self.store).close(false)
            } else {
                self.flush()
            };
        }
        lock(&self.store).ended = true;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;
    use std::io::Cursor;

    fn header() -> Header {
        Header {
            heads: 19,
            track_size: 13312,
            device_type: 0x30,
            serial: *b"000000000001",
        }
    }

    #[test]
    fn creates_reads_and_writes_tracks() {
        let mut image = CkdImage::create(Cursor::new(Vec::new()), header(), 2).unwrap();
        assert_eq!(image.cylinders(), 2);
        let t = Track::parse(&image.read_track(1, 18).unwrap()).unwrap();
        assert_eq!(t, Track::empty(1, 18));
        // A track with a keyed record.
        let mut t = Track::empty(0, 0);
        t.records.push(Record {
            overflow: false,
            cylinder: 0,
            head: 0,
            record: 1,
            key: b"IPL1".to_vec(),
            data: vec![1; 24],
        });
        image
            .write_track(0, 0, &t.to_bytes(13312).unwrap())
            .unwrap();
        let bytes = image.into_inner().unwrap().into_inner();
        assert_eq!(bytes.len(), HEADER_SIZE + 2 * 19 * 13312);
        // Header, home address, R0 count, R1 count (black-box layout).
        assert_eq!(&bytes[..8], b"CKD_P370");
        assert_eq!(&bytes[8..17], &[19, 0, 0, 0, 0x00, 0x34, 0, 0, 0x30]);
        assert_eq!(&bytes[512..525], &[0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 8]);
        assert_eq!(&bytes[533..541], &[0, 0, 0, 0, 1, 4, 0, 24]);
        let mut image = CkdImage::open(Cursor::new(bytes)).unwrap();
        assert_eq!(image.header(), &header());
        assert_eq!(image.format(), Format::Plain);
        assert_eq!(Track::parse(&image.read_track(0, 0).unwrap()).unwrap(), t);
        assert!(image.read_track(2, 0).is_err());
    }

    #[test]
    fn inspect_reads_the_headers_and_writes_nothing() {
        let [(a, plain), (b, compressed)] = images();
        drop((a, b));
        for (disk, format) in [(plain, Format::Plain), (compressed, Format::Compressed)] {
            let before = disk.data.borrow().get_ref().clone();
            disk.writes.set(0);
            let mut d = disk.clone();
            let (h, f, cylinders) = inspect(&mut d).unwrap();
            assert_eq!((h, f, cylinders), (header(), format, 3));
            assert_eq!(disk.writes.get(), 0);
            assert_eq!(disk.data.borrow().get_ref(), &before);
        }
        let mut shadow = Cursor::new([b"CKD_S370".as_slice(), &[0; 504]].concat());
        assert!(inspect(&mut shadow).is_err());
    }

    /// A file in storage that counts its writes and fails them while
    /// `fail` is set.
    #[derive(Clone, Default)]
    struct Disk {
        data: std::rc::Rc<std::cell::RefCell<Cursor<Vec<u8>>>>,
        writes: std::rc::Rc<std::cell::Cell<usize>>,
        fail: std::rc::Rc<std::cell::Cell<bool>>,
    }

    impl Read for Disk {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            self.data.borrow_mut().read(buf)
        }
    }

    impl Write for Disk {
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            if self.fail.get() {
                return Err(io::Error::other("disk full"));
            }
            self.writes.set(self.writes.get() + 1);
            self.data.borrow_mut().write(buf)
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    impl Seek for Disk {
        fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
            self.data.borrow_mut().seek(to)
        }
    }

    /// A track whose R1 holds `fill`.
    fn track(c: u16, h: u16, fill: u8) -> Vec<u8> {
        let mut t = Track::empty(c, h);
        t.records.push(Record {
            overflow: false,
            cylinder: c,
            head: h,
            record: 1,
            key: Vec::new(),
            data: vec![fill; 1000],
        });
        t.to_bytes(13312).unwrap()
    }

    /// An uncompressed image of 3 cylinders on a counting disk, the
    /// writes of its creation not counted; and a compressed one.
    fn images() -> [(CkdImage<Disk>, Disk); 2] {
        let plain = Disk::default();
        let a = CkdImage::create(plain.clone(), header(), 3).unwrap();
        let compressed = Disk::default();
        let b = CkdImage::create_compressed(
            compressed.clone(),
            header(),
            3,
            Format::Compressed,
            Compression::Zlib,
        )
        .unwrap();
        plain.writes.set(0);
        compressed.writes.set(0);
        [(a, plain), (b, compressed)]
    }

    /// The track as the file has it, read by a new image of the file.
    fn on_disk(disk: &Disk, c: u16, h: u16) -> Vec<u8> {
        let copy = Cursor::new(disk.data.borrow().get_ref().clone());
        CkdImage::open(copy).unwrap().read_track(c, h).unwrap()
    }

    #[test]
    fn a_track_goes_to_the_file_once_when_written_back() {
        for (mut image, disk) in images() {
            let empty = image.read_track(0, 1).unwrap();
            for fill in 1..=10 {
                image.write_track(0, 1, &track(0, 1, fill)).unwrap();
            }
            assert_eq!(disk.writes.get(), 0);
            assert_eq!(image.read_track(0, 1).unwrap(), track(0, 1, 10));
            assert_eq!(on_disk(&disk, 0, 1), empty);
            assert!(image.oldest_change().is_some());
            image.write_back(None).unwrap();
            assert!(disk.writes.get() > 0);
            assert_eq!(image.oldest_change(), None);
            assert_eq!(on_disk(&disk, 0, 1), track(0, 1, 10));
            // Nothing changed: nothing written.
            let writes = disk.writes.get();
            image.write_back(None).unwrap();
            assert_eq!(disk.writes.get(), writes);
            // An equal image changes nothing.
            image.write_track(0, 1, &track(0, 1, 10)).unwrap();
            assert_eq!(image.oldest_change(), None);
        }
    }

    /// A track parsed into one parsed before keeps the storage of its
    /// records: each record takes that of the record in its place, and the
    /// records left over wait in `spare` for the next parse; a track's
    /// image built into storage keeps it too.
    #[test]
    fn a_track_parsed_into_another_keeps_its_storage() {
        let record = |record: u8, key: &[u8], data: Vec<u8>| Record {
            overflow: false,
            cylinder: 0,
            head: 1,
            record,
            key: key.to_vec(),
            data,
        };
        let mut long = Track::empty(0, 1);
        long.records.push(record(1, b"KEY1", vec![1; 3000]));
        long.records.push(record(2, b"", vec![2; 2000]));
        long.records[2].overflow = true;
        let mut short = Track::empty(0, 2);
        short.records.push(record(1, b"K", vec![3; 10]));
        let long_image = long.to_bytes(13312).unwrap();
        let short_image = short.to_bytes(13312).unwrap();
        let data = |r: &Record| (r.data.as_ptr(), r.data.capacity());
        let mut t = Track::parse(&long_image).unwrap();
        assert_eq!(t, long);
        let (r1, r2) = (data(&t.records[1]), data(&t.records[2]));
        let mut spare = Vec::new();
        t.parse_into(&short_image, &mut spare).unwrap();
        assert_eq!(t, short);
        assert_eq!(data(&t.records[1]), r1);
        assert_eq!(spare.len(), 1);
        assert_eq!(data(&spare[0]), r2);
        t.parse_into(&long_image, &mut spare).unwrap();
        assert_eq!(t, long);
        assert_eq!((data(&t.records[1]), data(&t.records[2])), (r1, r2));
        assert!(spare.is_empty());
        // Not a track (a bad header, too short, a record beyond the image,
        // no end-of-track marker): the error of a parse, and the next
        // parse takes the storage back.
        let mut no_end = long_image.clone();
        no_end.truncate(5 + 16 + 12 + 3000 + 8 + 2000);
        for bad in [
            &[1u8; 13312][..],
            &long_image[..4],
            &long_image[..40],
            &no_end[..],
        ] {
            assert!(Track::parse(bad).is_err());
            assert!(t.parse_into(bad, &mut spare).is_err());
            t.parse_into(&long_image, &mut spare).unwrap();
            assert_eq!(t, long);
            assert_eq!((data(&t.records[1]), data(&t.records[2])), (r1, r2));
            assert!(spare.is_empty());
        }
        // The image built into storage: the same bytes, the same storage;
        // records that do not fit are an error, as for `to_bytes`.
        let mut b = Vec::new();
        long.to_bytes_into(&mut b, 13312).unwrap();
        assert_eq!(b, long_image);
        let at = b.as_ptr();
        short.to_bytes_into(&mut b, 13312).unwrap();
        assert_eq!((b.as_ptr(), &b[..]), (at, &short_image[..]));
        assert!(long.to_bytes_into(&mut b, 5000).is_err());
        assert!(long.to_bytes(5000).is_err());
    }

    /// A track is lent where the cache has it, read from the file and
    /// cached first if it is not; a track written takes the place of the
    /// cached one and gives its storage back, an equal one changes nothing,
    /// a track not cached is taken.
    #[test]
    fn tracks_are_lent_and_their_storage_traded() {
        for (mut image, disk) in images() {
            let cached = |image: &CkdImage<Disk>, track: u32| {
                image.cache[image.position(track).unwrap()].image.as_ptr()
            };
            let empty = on_disk(&disk, 0, 1);
            let lent = image
                .read_track_with(0, 1, |b| (b.as_ptr(), b.to_vec()))
                .unwrap();
            assert_eq!(lent, (cached(&image, 1), empty.clone()));
            let mut b = track(0, 1, 1);
            let new = b.as_ptr();
            image.write_track_swap(0, 1, &mut b).unwrap();
            assert_eq!((b.as_ptr(), &b[..]), (lent.0, &empty[..]));
            assert_eq!(cached(&image, 1), new);
            assert!(image.oldest_change().is_some());
            let lent = image.read_track_with(0, 1, |b| (b.as_ptr(), b.to_vec()));
            assert_eq!(lent.unwrap(), (new, track(0, 1, 1)));
            // An equal image: nothing changes, and it keeps its storage.
            image.write_back(None).unwrap();
            let versions = image.versions;
            let mut same = track(0, 1, 1);
            let at = same.as_ptr();
            image.write_track_swap(0, 1, &mut same).unwrap();
            assert_eq!((same.as_ptr(), image.versions), (at, versions));
            assert_eq!(image.oldest_change(), None);
            // A track not cached takes the image, which is left empty.
            let mut other = track(1, 2, 3);
            let at = other.as_ptr();
            image.write_track_swap(1, 2, &mut other).unwrap();
            assert!(other.is_empty());
            assert_eq!(cached(&image, 21), at);
            assert_eq!(image.versions, versions + 1);
            // An image of another size, a track beyond the volume: errors,
            // and the image stays.
            let mut short = vec![0; 10];
            assert!(image.write_track_swap(0, 1, &mut short).is_err());
            assert_eq!(short, [0; 10]);
            let mut beyond = track(3, 0, 1);
            assert!(image.write_track_swap(3, 0, &mut beyond).is_err());
            assert_eq!(beyond, track(3, 0, 1));
            assert!(image.read_track_with(3, 0, |_| ()).is_err());
            // A track read from the file is lent from the cache.
            let lent = image.read_track_with(2, 18, |b| (b.as_ptr(), b.to_vec()));
            let (at, bytes) = lent.unwrap();
            assert_eq!(
                (at, bytes),
                (cached(&image, 2 * 19 + 18), on_disk(&disk, 2, 18))
            );
            assert_eq!(image.read_track(2, 18).unwrap(), on_disk(&disk, 2, 18));
        }
    }

    #[test]
    fn the_track_used_longest_ago_leaves_the_cache() {
        for (mut image, disk) in images() {
            // Tracks 0 to 31 cached and changed; track 0 used again.
            for k in 0..CACHED_TRACKS as u16 {
                image
                    .write_track(k / 19, k % 19, &track(k / 19, k % 19, 1))
                    .unwrap();
            }
            image.read_track(0, 0).unwrap();
            assert_eq!(disk.writes.get(), 0);
            // The 33rd: track 1 leaves, written, track 0 stays.
            image.write_track(2, 0, &track(2, 0, 2)).unwrap();
            assert_eq!(image.cache.len(), CACHED_TRACKS);
            assert!(image.position(1).is_none());
            assert!(image.position(0).is_some());
            assert_eq!(on_disk(&disk, 0, 1), track(0, 1, 1));
            assert_ne!(on_disk(&disk, 0, 0), track(0, 0, 1));
            // A read caches the track too; a clean track leaves unwritten.
            let writes = disk.writes.get();
            image.flush().unwrap();
            assert!(disk.writes.get() > writes);
            let writes = disk.writes.get();
            for k in 0..CACHED_TRACKS as u16 + 5 {
                image.read_track(k / 19, k % 19).unwrap();
            }
            assert_eq!(disk.writes.get(), writes);
            let last = CACHED_TRACKS as u32 + 4;
            assert!(image.position(last).is_some());
            assert!(image.position(0).is_none());
            assert_eq!(image.read_track(2, 0).unwrap(), track(2, 0, 2));
        }
    }

    #[test]
    fn a_write_back_before_a_time_leaves_the_later_changes() {
        use std::time::{Duration, Instant};
        for (mut image, disk) in images() {
            image.write_track(0, 1, &track(0, 1, 1)).unwrap();
            let first = image.oldest_change().unwrap();
            std::thread::sleep(Duration::from_millis(2));
            let between = Instant::now();
            std::thread::sleep(Duration::from_millis(2));
            image.write_track(0, 2, &track(0, 2, 2)).unwrap();
            // Changed again: still changed since the first change.
            image.write_track(0, 1, &track(0, 1, 3)).unwrap();
            assert_eq!(image.oldest_change(), Some(first));
            image.write_back(Some(between)).unwrap();
            assert_eq!(on_disk(&disk, 0, 1), track(0, 1, 3));
            assert_ne!(on_disk(&disk, 0, 2), track(0, 2, 2));
            assert!(image.oldest_change().unwrap() > between);
            image.write_back(None).unwrap();
            assert_eq!(on_disk(&disk, 0, 2), track(0, 2, 2));
        }
    }

    /// A drop does not try again what a flush could not write, so that a
    /// compressed image stays closed; a change after the flush it writes,
    /// with the rest.
    #[test]
    fn a_drop_gives_up_what_a_flush_could_not_write() {
        for again in [false, true] {
            for (mut image, disk) in images() {
                let before = on_disk(&disk, 0, 1);
                image.write_track(0, 1, &track(0, 1, 1)).unwrap();
                disk.fail.set(true);
                assert!(image.flush().is_err());
                disk.fail.set(false);
                if again {
                    image.write_track(0, 2, &track(0, 2, 2)).unwrap();
                }
                drop(image);
                if again {
                    assert_eq!(on_disk(&disk, 0, 1), track(0, 1, 1));
                    assert_eq!(on_disk(&disk, 0, 2), track(0, 2, 2));
                } else {
                    assert_eq!(on_disk(&disk, 0, 1), before);
                }
                assert!(!CkdImage::open(disk.clone()).unwrap().not_closed());
            }
        }
    }

    #[test]
    fn a_track_whose_write_failed_stays_until_it_is_written() {
        for (mut image, disk) in images() {
            image.write_track(0, 1, &track(0, 1, 1)).unwrap();
            disk.fail.set(true);
            assert!(image.write_back(None).is_err());
            assert_eq!(image.failure(), Some("disk full"));
            assert!(image.oldest_change().is_some());
            // More tracks than the cache holds, while writes fail: none is
            // dropped, the cache grows.
            for k in 2..=40u16 {
                image
                    .write_track(k / 19, k % 19, &track(k / 19, k % 19, 2))
                    .unwrap();
            }
            assert_eq!(image.cache.len(), 40);
            assert_eq!(image.read_track(0, 1).unwrap(), track(0, 1, 1));
            assert!(image.failure().is_some());
            // The disk works again: the next write-back writes them all.
            disk.fail.set(false);
            image.write_back(None).unwrap();
            assert_eq!(image.failure(), None);
            assert_eq!(image.oldest_change(), None);
            assert_eq!(on_disk(&disk, 0, 1), track(0, 1, 1));
            assert_eq!(on_disk(&disk, 2, 2), track(2, 2, 2));
            // A flush that fails reports it.
            image.write_track(0, 3, &track(0, 3, 3)).unwrap();
            disk.fail.set(true);
            assert!(image.flush().is_err());
            disk.fail.set(false);
            image.flush().unwrap();
            assert_eq!(on_disk(&disk, 0, 3), track(0, 3, 3));
        }
    }

    /// The tracks the file has unpacked, by number.
    fn loose<F: Read + Write + Seek>(image: &CkdImage<F>) -> Vec<u32> {
        lock(&image.store).loose.keys().copied().collect()
    }

    /// The length of the file.
    fn length(disk: &Disk) -> usize {
        disk.data.borrow().get_ref().len()
    }

    /// Written through, the file has the changed tracks at once: an
    /// uncompressed image's in their places, a compressed image's
    /// unpacked, to be packed later.
    #[test]
    fn a_track_written_through_is_in_the_file_at_once() {
        for (k, (mut image, disk)) in images().into_iter().enumerate() {
            let compressed = k == 1;
            image.write_through().unwrap();
            assert_eq!(disk.writes.get(), 0);
            image.write_track(1, 2, &track(1, 2, 7)).unwrap();
            image.write_track(0, 3, &track(0, 3, 9)).unwrap();
            assert_eq!(
                on_disk(&disk, 1, 2),
                Track::empty(1, 2).to_bytes(13312).unwrap()
            );
            image.write_through().unwrap();
            assert_eq!(on_disk(&disk, 1, 2), track(1, 2, 7));
            assert_eq!(on_disk(&disk, 0, 3), track(0, 3, 9));
            // Not changed any more: nothing is written again.
            let writes = disk.writes.get();
            image.write_through().unwrap();
            assert_eq!(disk.writes.get(), writes);
            assert_eq!(image.failure(), None);
            // Tracks 3 and 21 of 19 heads: unpacked in the compressed
            // image, and a write-back has them to pack.
            if compressed {
                assert_eq!(loose(&image), [3, 21]);
                assert!(image.oldest_change().is_some());
            } else {
                assert!(loose(&image).is_empty());
                assert_eq!(image.oldest_change(), None);
            }
            // Packed, the tracks read the same and take less of the file:
            // a track written after that fits in what they gave back.
            image.write_back(None).unwrap();
            assert!(loose(&image).is_empty());
            assert_eq!(image.oldest_change(), None);
            assert_eq!(on_disk(&disk, 1, 2), track(1, 2, 7));
            assert_eq!(on_disk(&disk, 0, 3), track(0, 3, 9));
            let packed = length(&disk);
            image.write_track(2, 0, &track(2, 0, 1)).unwrap();
            image.write_through().unwrap();
            if compressed {
                assert_eq!(length(&disk), packed);
            }
            // A null track written through takes no space and is not to
            // be packed.
            image
                .write_track(1, 2, &Track::empty(1, 2).to_bytes(13312).unwrap())
                .unwrap();
            image.write_through().unwrap();
            assert_eq!(loose(&image), if compressed { vec![38] } else { vec![] });
            // Closed, everything is packed, and the image opens as closed.
            image.flush().unwrap();
            assert!(loose(&image).is_empty());
            let copy = Cursor::new(disk.data.borrow().get_ref().clone());
            let mut again = CkdImage::open(copy).unwrap();
            assert!(!again.not_closed());
            assert_eq!(again.read_track(2, 0).unwrap(), track(2, 0, 1));
        }
    }

    /// A write-back before a time packs the tracks written through
    /// before it: a track written again and again stays unpacked while
    /// it is written.
    #[test]
    fn tracks_are_packed_when_they_were_not_written_for_a_while() {
        let [_, (mut image, disk)] = images();
        image.write_track(0, 1, &track(0, 1, 1)).unwrap();
        image.write_through().unwrap();
        let first = image.oldest_change().unwrap();
        std::thread::sleep(std::time::Duration::from_millis(5));
        let between = Instant::now();
        image.write_track(0, 2, &track(0, 2, 2)).unwrap();
        image.write_through().unwrap();
        assert_eq!(image.oldest_change(), Some(first));
        image.write_back(Some(between)).unwrap();
        assert_eq!(loose(&image), [2]);
        assert!(image.oldest_change().unwrap() > between);
        // Written through again, a track's time begins anew.
        image.write_track(0, 2, &track(0, 2, 3)).unwrap();
        image.write_through().unwrap();
        let later = image.oldest_change().unwrap();
        image.write_back(Some(later)).unwrap();
        assert_eq!(loose(&image), [2]);
        image.write_back(Some(Instant::now())).unwrap();
        assert!(loose(&image).is_empty());
        assert_eq!(on_disk(&disk, 0, 2), track(0, 2, 3));
        // A track changed and not written through is written packed by
        // the write-back, as when it leaves the cache.
        image.write_track(0, 4, &track(0, 4, 4)).unwrap();
        image.write_back(None).unwrap();
        assert!(loose(&image).is_empty());
        assert_eq!(on_disk(&disk, 0, 4), track(0, 4, 4));
        // Packing that fails is the write-back's error. The file has the
        // track, unpacked: no write of the image failed, and the track is
        // packed the next time.
        image.write_track(0, 5, &track(0, 5, 5)).unwrap();
        image.write_through().unwrap();
        disk.fail.set(true);
        assert!(image.write_back(None).is_err());
        assert_eq!(loose(&image), [5]);
        assert_eq!(image.failure(), None);
        assert_eq!(on_disk(&disk, 0, 5), track(0, 5, 5));
        disk.fail.set(false);
        image.write_back(None).unwrap();
        assert!(loose(&image).is_empty());
    }

    /// With a compactor taken, the image leaves the packing to it at a
    /// write-back before a time; a write-back of everything packs all.
    #[test]
    fn a_compactor_packs_for_the_image() {
        let [(mut plain, _), (mut image, disk)] = images();
        // An image that packs nothing has none.
        assert!(plain.compactor().is_none());
        let compactor = image.compactor().unwrap();
        assert_eq!(compactor.compact(None), Compacted::default());
        image.write_track(0, 1, &track(0, 1, 1)).unwrap();
        image.write_track(0, 2, &track(0, 2, 2)).unwrap();
        image.write_through().unwrap();
        // The image's own write-back before a time packs nothing now,
        // and has nothing of its own to do.
        assert_eq!(image.oldest_change(), None);
        image.write_back(Some(Instant::now())).unwrap();
        assert_eq!(loose(&image), [1, 2]);
        // The compactor: before a time, then all.
        let since = lock(&image.store).loose[&1].1;
        let none = compactor.compact(Some(since));
        assert_eq!(
            (none.packed, none.oldest, none.error),
            (0, Some(since), None)
        );
        let all = compactor.compact(Some(Instant::now()));
        assert_eq!((all.packed, all.oldest, all.error), (2, None, None));
        assert!(loose(&image).is_empty());
        assert_eq!(on_disk(&disk, 0, 1), track(0, 1, 1));
        // A track written through anew while its packing was under way
        // stays unpacked: the file has the later change.
        image.write_track(0, 1, &track(0, 1, 5)).unwrap();
        image.write_through().unwrap();
        let old = lock(&image.store).loose[&1].0;
        let taken = compactor.take(1, old).unwrap().unwrap();
        assert_eq!(taken, track(0, 1, 5));
        image.write_track(0, 1, &track(0, 1, 6)).unwrap();
        image.write_through().unwrap();
        assert!(!compactor.put(1, old, &taken, false).unwrap());
        assert_eq!(compactor.take(1, old).unwrap(), None);
        assert!(!compactor.pack(1, old, false).unwrap());
        assert_eq!(loose(&image), [1]);
        assert_eq!(on_disk(&disk, 0, 1), track(0, 1, 6));
        // A write that fails leaves the track unpacked and is told; the
        // next pass packs it.
        disk.fail.set(true);
        let failed = compactor.compact(None);
        assert_eq!(failed.packed, 0);
        assert_eq!(failed.error.as_deref(), Some("disk full"));
        assert!(failed.oldest.is_some());
        assert_eq!(on_disk(&disk, 0, 1), track(0, 1, 6));
        disk.fail.set(false);
        // A write-back of everything packs all, compactor or not.
        image.write_back(None).unwrap();
        assert!(loose(&image).is_empty());
        // The image closed, here with a track it could not pack: the
        // compactor does nothing more.
        image.write_track(0, 3, &track(0, 3, 3)).unwrap();
        image.write_through().unwrap();
        disk.fail.set(true);
        drop(image);
        disk.fail.set(false);
        assert_eq!(compactor.compact(None), Compacted::default());
        let version = lock(&compactor.store).loose[&3].0;
        assert_eq!(compactor.take(3, version).unwrap(), None);
        assert_eq!(lock(&compactor.store).loose.len(), 1);
        // A compressed image whose compression is none packs nothing.
        let mut unpacked = CkdImage::create_compressed(
            Disk::default(),
            header(),
            3,
            Format::Compressed,
            Compression::None,
        )
        .unwrap();
        assert!(unpacked.compactor().is_none());
        unpacked.write_track(0, 1, &track(0, 1, 1)).unwrap();
        unpacked.write_through().unwrap();
        assert!(loose(&unpacked).is_empty());
    }

    /// A track whose writing through fails stays changed and is told; it
    /// is written when writes work again.
    #[test]
    fn a_track_whose_writing_through_failed() {
        for (mut image, disk) in images() {
            image.write_track(0, 3, &track(0, 3, 3)).unwrap();
            disk.fail.set(true);
            assert!(image.write_through().is_err());
            assert_eq!(image.failure(), Some("disk full"));
            assert!(image.oldest_change().is_some());
            assert!(loose(&image).is_empty());
            disk.fail.set(false);
            image.write_through().unwrap();
            assert_eq!(image.failure(), None);
            assert_eq!(on_disk(&disk, 0, 3), track(0, 3, 3));
        }
    }

    /// A compactor packs on another thread while the image is read,
    /// written and written through.
    #[test]
    fn a_compactor_on_another_thread() {
        let file = Cursor::new(Vec::new());
        let mut image =
            CkdImage::create_compressed(file, header(), 3, Format::Compressed, Compression::Zlib)
                .unwrap();
        let compactor = image.compactor().unwrap();
        let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let packer = std::thread::spawn({
            let stop = Arc::clone(&stop);
            move || {
                let mut packed = 0;
                while !stop.load(std::sync::atomic::Ordering::Acquire) {
                    let pass = compactor.compact(None);
                    assert_eq!(pass.error, None);
                    packed += pass.packed;
                }
                packed + compactor.compact(None).packed
            }
        });
        for round in 0..20u8 {
            for k in 0..19u16 {
                image.write_track(1, k, &track(1, k, round)).unwrap();
                image.write_through().unwrap();
                assert_eq!(image.read_track(2, k).unwrap().len(), 13312);
            }
        }
        stop.store(true, std::sync::atomic::Ordering::Release);
        assert!(packer.join().unwrap() >= 19);
        assert!(lock(&image.store).loose.is_empty());
        let file = image.into_inner().unwrap();
        let mut image = CkdImage::open(file).unwrap();
        for k in 0..19u16 {
            assert_eq!(image.read_track(1, k).unwrap(), track(1, k, 19));
        }
    }

    /// A file whose writes reach the disk only when it is synchronized:
    /// it keeps what the disk has apart from what was written since. A
    /// synchronization that fails loses those writes: the image still
    /// reads them, but they never reach the disk unless written again.
    #[derive(Clone, Default)]
    struct Volatile(Arc<Mutex<VolatileState>>);

    /// Writes to a file: where, and what.
    type Writes = Vec<(u64, Vec<u8>)>;

    #[derive(Default)]
    struct VolatileState {
        /// What the image reads: everything written.
        file: Cursor<Vec<u8>>,
        /// What the disk has.
        disk: Vec<u8>,
        /// The writes since the last synchronization that worked.
        unsynced: Writes,
        /// At each synchronization asked for: the disk, and the writes
        /// it was to put there.
        asked: Vec<(Vec<u8>, Writes)>,
        /// Whether the next synchronizations fail, in their order; then
        /// they work.
        fails: std::collections::VecDeque<bool>,
        /// The synchronizations that worked.
        synced: usize,
    }

    impl Read for Volatile {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            self.0.lock().unwrap().file.read(buf)
        }
    }

    impl Write for Volatile {
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            let mut s = self.0.lock().unwrap();
            let at = s.file.position();
            s.unsynced.push((at, buf.to_vec()));
            s.file.write(buf)
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    impl Seek for Volatile {
        fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
            self.0.lock().unwrap().file.seek(to)
        }
    }

    impl Volatile {
        /// What synchronizes the file.
        fn syncer(&self) -> SyncFile {
            let v = self.clone();
            Arc::new(move || v.sync())
        }

        fn sync(&self) -> io::Result<()> {
            let mut s = self.0.lock().unwrap();
            let asked = (s.disk.clone(), s.unsynced.clone());
            s.asked.push(asked);
            let writes = std::mem::take(&mut s.unsynced);
            if s.fails.pop_front().unwrap_or(false) {
                return Err(io::Error::other("no sync"));
            }
            for (at, bytes) in writes {
                put(&mut s.disk, at, &bytes);
            }
            s.synced += 1;
            Ok(())
        }

        fn synced(&self) -> usize {
            self.0.lock().unwrap().synced
        }

        fn fail(&self, next: &[bool]) {
            self.0.lock().unwrap().fails = next.iter().copied().collect();
        }

        /// Whether the disk has all that was written.
        fn current(&self) -> bool {
            let s = self.0.lock().unwrap();
            s.disk == *s.file.get_ref()
        }

        /// What the disk has.
        fn disk(&self) -> Vec<u8> {
            self.0.lock().unwrap().disk.clone()
        }

        /// What a failure of the host could have left on the disk since
        /// the last call: at each synchronization asked for, and now, the
        /// disk with any part of the writes not yet synchronized.
        fn failures(&self) -> Vec<Vec<u8>> {
            let mut s = self.0.lock().unwrap();
            let mut points = std::mem::take(&mut s.asked);
            points.push((s.disk.clone(), s.unsynced.clone()));
            let mut out = Vec::new();
            for (disk, writes) in points {
                let n = writes.len();
                // Whether the write `k` is in the part `p`.
                let parts: Vec<Box<dyn Fn(usize) -> bool>> = if n <= 10 {
                    (0..1usize << n)
                        .map(|p| {
                            Box::new(move |k: usize| p >> k & 1 == 1usize)
                                as Box<dyn Fn(usize) -> bool>
                        })
                        .collect()
                } else {
                    // The first p, each alone, all but each.
                    (0..=n)
                        .map(|p| Box::new(move |k| k < p) as Box<dyn Fn(usize) -> bool>)
                        .chain((0..n).map(|p| Box::new(move |k| k == p) as _))
                        .chain((0..n).map(|p| Box::new(move |k| k != p) as _))
                        .collect()
                };
                for part in parts {
                    let mut image = disk.clone();
                    for (k, (at, bytes)) in writes.iter().enumerate() {
                        if part(k) {
                            put(&mut image, *at, bytes);
                        }
                    }
                    out.push(image);
                }
            }
            out.sort();
            out.dedup();
            out
        }
    }

    /// Writes `bytes` at `at` of a file's image.
    fn put(image: &mut Vec<u8>, at: u64, bytes: &[u8]) {
        let end = at as usize + bytes.len();
        if image.len() < end {
            image.resize(end, 0);
        }
        image[at as usize..end].copy_from_slice(bytes);
    }

    /// Whether the free space chain of a compressed image holds as its
    /// header says: the number of its blocks and their total length. A
    /// program that finds the image closed relies on it.
    fn chain_holds(image: &[u8]) -> bool {
        let wide = &image[..8] == b"CKD_C064";
        let (w, at) = if wide { (8, 512 + 16) } else { (4, 512 + 12) };
        let get = |at: usize| {
            image.get(at..at + w).map(|b| {
                b.iter()
                    .rev()
                    .fold(0u64, |v, &byte| v << 8 | u64::from(byte))
            })
        };
        let field = |k: usize| get(at + w * k).unwrap();
        let (mut next, total, count) = (field(2), field(3), field(5));
        let (mut sum, mut blocks) = (0, 0);
        while next != 0 {
            let (Some(n), Some(length)) = (get(next as usize), get(next as usize + w)) else {
                return false;
            };
            sum += length;
            blocks += 1;
            if blocks > count {
                return false;
            }
            next = n;
        }
        sum == total && blocks == count
    }

    /// Whether a closed compressed image's header counts all the space
    /// that no table and no track has as free: none is lost.
    fn no_space_lost(image: &[u8]) -> bool {
        let wide = &image[..8] == b"CKD_C064";
        let (w, at) = if wide { (8, 512 + 16) } else { (4, 512 + 12) };
        let total = image[at + 3 * w..at + 4 * w]
            .iter()
            .rev()
            .fold(0u64, |v, &byte| v << 8 | u64::from(byte));
        let opened = CkdImage::open(Cursor::new(image.to_vec())).unwrap();
        let store = lock(&opened.store);
        let layout = store.compressed.as_ref().unwrap();
        // Nor is any of it too short for the chain.
        total == layout.free_bytes() && layout.fragments() == 0
    }

    /// Whether every level 2 table of a compressed image is at a multiple
    /// of the size of its entries, so that none of them crosses a sector.
    fn tables_aligned(image: &[u8]) -> bool {
        let wide = &image[..8] == b"CKD_C064";
        let (w, entry) = if wide { (8, 16) } else { (4, 8) };
        let tables = u32::from_le_bytes(image[516..520].try_into().unwrap()) as usize;
        (0..tables).all(|i| {
            let at = 1024 + i * w;
            let offset = image[at..at + w]
                .iter()
                .rev()
                .fold(0u64, |v, &byte| v << 8 | u64::from(byte));
            offset % entry == 0
        })
    }

    /// What each track may read as after a failure of the host.
    type Allowed = BTreeMap<(u16, u16), Vec<Vec<u8>>>;

    /// Every state a failure of the host could have left opens as an
    /// image whose tracks read as allowed; those of `lost` may instead
    /// not be readable at all, which is an error and never other data.
    fn survives(
        name: &str,
        step: &str,
        disk: &Volatile,
        allowed: &Allowed,
        lost: &BTreeSet<(u16, u16)>,
    ) {
        for (n, state) in disk.failures().into_iter().enumerate() {
            let chain = chain_holds(&state);
            let mut image = CkdImage::open(Cursor::new(state))
                .unwrap_or_else(|e| panic!("{name}, {step}, state {n}: {e}"));
            assert!(
                image.format() == Format::Plain || image.not_closed() || chain,
                "{name}, {step}, state {n}: closed, and the free space chain does not hold"
            );
            let damaged = image.damaged();
            for (&(c, h), may) in allowed {
                // As the drive reads it: the image, which must be a
                // track's.
                let read = image
                    .read_track(c, h)
                    .and_then(|i| Track::parse(&i).map(|_| i));
                match read {
                    Ok(read) => assert!(
                        may.contains(&read),
                        "{name}, {step}, state {n}: track {c}/{h} is not as allowed"
                    ),
                    Err(e) => assert!(
                        lost.contains(&(c, h)),
                        "{name}, {step}, state {n}, track {c}/{h}: {e}"
                    ),
                }
                // A damaged track is one that may be lost, and is told
                // as such: it does not read as anything.
                if damaged.contains(&(c, h)) {
                    assert!(
                        lost.contains(&(c, h)) && image.read_track(c, h).is_err(),
                        "{name}, {step}, state {n}: track {c}/{h} is damaged"
                    );
                }
            }
        }
    }

    /// Images of 14 cylinders (two level 2 tables) on disks that keep
    /// what was synchronized apart, as they are after their creation.
    fn volatile_images() -> Vec<(&'static str, CkdImage<Volatile>, Volatile)> {
        let mut out = Vec::new();
        for (name, format) in [
            ("plain", None),
            ("compressed", Some(Format::Compressed)),
            ("compressed64", Some(Format::Compressed64)),
        ] {
            let disk = Volatile::default();
            let mut image = match format {
                None => CkdImage::create(disk.clone(), header(), 14).unwrap(),
                Some(f) => {
                    CkdImage::create_compressed(disk.clone(), header(), 14, f, Compression::Zlib)
                        .unwrap()
                }
            };
            image.flush().unwrap();
            disk.sync().unwrap();
            disk.0.lock().unwrap().asked.clear();
            out.push((name, image, disk));
        }
        out
    }

    /// An image on a disk that keeps what was synchronized apart, with
    /// what its tracks are on the disk.
    struct Bed {
        name: &'static str,
        image: CkdImage<Volatile>,
        disk: Volatile,
        /// Each track as the last synchronization that had it left it.
        on_disk: BTreeMap<(u16, u16), Vec<u8>>,
        /// Every image each track ever had.
        versions: BTreeMap<(u16, u16), Vec<Vec<u8>>>,
        /// The tracks written since the last synchronization that
        /// worked, or lost by one that failed and not written since.
        at_risk: BTreeSet<(u16, u16)>,
        /// The image's compactor, served: [`Self::write`] hands its
        /// writes to it. With what is set for a write handed over.
        served: Option<(Compactor<Volatile>, Arc<AtomicBool>)>,
    }

    impl Bed {
        /// The image with its `tracks` as they are after its creation.
        fn new(
            name: &'static str,
            image: CkdImage<Volatile>,
            disk: Volatile,
            tracks: &[(u16, u16)],
        ) -> Self {
            let on_disk: BTreeMap<(u16, u16), Vec<u8>> = tracks
                .iter()
                .map(|&(c, h)| ((c, h), Track::empty(c, h).to_bytes(13312).unwrap()))
                .collect();
            Self {
                name,
                image,
                disk,
                versions: on_disk.iter().map(|(&t, i)| (t, vec![i.clone()])).collect(),
                on_disk,
                at_risk: BTreeSet::new(),
                served: None,
            }
        }

        /// From now on [`Self::write`] hands its writes to the image's
        /// compactor.
        fn serve(&mut self) {
            let compactor = self.image.compactor().expect("a compactor");
            let waiting = Arc::new(AtomicBool::new(false));
            compactor.serve(Some((Arc::clone(&waiting), Arc::new(|| {}))));
            self.served = Some((compactor, waiting));
        }

        /// Writes the changed tracks through: by the image, or handed to
        /// its compactor, which is not written before the compactor
        /// does it.
        fn write_through(&mut self) -> io::Result<()> {
            let Some((compactor, waiting)) = &self.served else {
                return self.image.write_through();
            };
            let before = self.disk.0.lock().unwrap().file.get_ref().clone();
            assert!(self.image.write_through_later(), "{}", self.name);
            assert!(self.image.written_through().is_none(), "{}", self.name);
            assert!(
                self.disk.0.lock().unwrap().file.get_ref() == &before,
                "{}",
                self.name
            );
            // As whoever serves does: the mark off, then the write.
            assert!(waiting.swap(false, Ordering::AcqRel), "{}", self.name);
            assert!(compactor.write_through(), "{}", self.name);
            self.image.written_through().expect("it ended")
        }

        /// Every track as it is on the disk, and nothing else; a track
        /// at risk as it ever was.
        fn allowed(&self) -> Allowed {
            self.on_disk
                .iter()
                .map(|(&t, i)| match self.at_risk.contains(&t) {
                    true => (t, self.versions[&t].clone()),
                    false => (t, vec![i.clone()]),
                })
                .collect()
        }

        /// The tracks that may not be readable after a failure of the
        /// host: those at risk in a compressed image, whose entry can be
        /// on the disk without its data.
        fn lost(&self) -> BTreeSet<(u16, u16)> {
            match self.name {
                "plain" => BTreeSet::new(),
                _ => self.at_risk.clone(),
            }
        }

        /// Writes tracks through, the next synchronizations failing as
        /// `fails` says: whatever the host's failure, the tracks written
        /// are as before or as written, and the others as they were.
        /// Whether the write returned without error.
        fn write(&mut self, step: &str, tracks: &[((u16, u16), u8)], fails: &[bool]) -> bool {
            let name = self.name;
            let mut allowed = self.allowed();
            for &((c, h), fill) in tracks {
                let new = track(c, h, fill);
                self.image.write_track(c, h, &new).unwrap();
                allowed.get_mut(&(c, h)).unwrap().push(new);
            }
            self.disk.fail(fails);
            let written = self.write_through().is_ok();
            assert_eq!(written, !fails.contains(&true), "{name}, {step}");
            survives(name, step, &self.disk, &allowed, &BTreeSet::new());
            if written {
                for &((c, h), fill) in tracks {
                    self.on_disk.insert((c, h), track(c, h, fill));
                }
                // What returned is on the disk.
                self.intact(step);
                assert_eq!(self.image.failure(), None, "{name}, {step}");
            }
            written
        }

        /// Writes tracks through to an image synchronized at an interval:
        /// they are at risk until a synchronization.
        fn write_within(&mut self, step: &str, tracks: &[((u16, u16), u8)]) {
            let synced = self.disk.synced();
            for &((c, h), fill) in tracks {
                let new = track(c, h, fill);
                self.image.write_track(c, h, &new).unwrap();
                self.versions.get_mut(&(c, h)).unwrap().push(new);
                self.at_risk.insert((c, h));
            }
            self.image.write_through().unwrap();
            self.intact(step);
            if self.disk.synced() > synced {
                // A new table had its own synchronization, which had all
                // that was written before.
                self.synchronized();
                self.at_risk.extend(tracks.iter().map(|t| t.0));
            }
        }

        /// A synchronization worked: the tracks at risk are on the disk
        /// as they are.
        fn synchronized(&mut self) {
            for t in std::mem::take(&mut self.at_risk) {
                let last = self.versions[&t].last().unwrap().clone();
                self.on_disk.insert(t, last);
            }
        }

        /// Has the file synchronized now, as when its interval is over,
        /// the tracks written through before `before` packed first.
        /// Whether that worked.
        fn sync(&mut self, step: &str, interval: Fsync, before: Instant) -> bool {
            self.image
                .set_fsync(Fsync::Within(Duration::ZERO), self.disk.syncer());
            let synced = self.image.write_back(Some(before)).is_ok();
            self.image.set_fsync(interval, self.disk.syncer());
            self.intact(step);
            synced
        }

        /// Whatever the host's failure since the last look, no track is
        /// other than allowed.
        fn intact(&self, step: &str) {
            survives(self.name, step, &self.disk, &self.allowed(), &self.lost());
        }
    }

    /// With [`Fsync::Always`] a failure of the host at any moment leaves
    /// every track as the last write through that returned left it, and a
    /// track of one that had not returned as before or as written: the
    /// entries of a compressed image go to the disk after their data, the
    /// space they give up is not used again before that, and what the
    /// image packs later is ordered the same way. It is the same when the
    /// writes are handed to the image's compactor.
    #[test]
    fn synchronized_always_a_failure_of_the_host_loses_nothing() {
        always_loses_nothing(false);
        always_loses_nothing(true);
    }

    /// `served`: the writes through are handed to the image's compactor.
    fn always_loses_nothing(served: bool) {
        // The last three have the second level 2 table; (13, 14) is
        // never written.
        const TRACKS: [(u16, u16); 7] =
            [(0, 0), (0, 1), (0, 2), (1, 0), (13, 13), (13, 14), (13, 15)];
        for (name, mut image, disk) in volatile_images() {
            image.set_fsync(Fsync::Always, disk.syncer());
            let mut bed = Bed::new(name, image, disk, &TRACKS);
            if served {
                bed.serve();
            }
            bed.write("first", &[((0, 1), 1)], &[]);
            bed.write("again and another", &[((0, 1), 2), ((0, 2), 3)], &[]);
            let tracks = [((13, 13), 4), ((13, 15), 16), ((1, 0), 5)];
            if name == "plain" {
                bed.write("another cylinder", &tracks, &[]);
            } else {
                // A new table for two tracks: the synchronization of the
                // data and the table fails, then the one after the
                // entries.
                assert!(!bed.write("second table", &tracks, &[true]));
                assert!(!bed.write("its entries", &tracks, &[false, true]));
                assert!(bed.write("written again", &tracks, &[]));
            }
            // Packed: no track is other than it was.
            bed.image.write_back(None).unwrap();
            bed.intact("packed");
            assert!(loose(&bed.image).is_empty(), "{name}");
            // Into the space given up meanwhile: a track written again
            // and again takes no more space, nor does one whose writes
            // fail.
            let length = |bed: &Bed| bed.disk.0.lock().unwrap().file.get_ref().len();
            bed.write("space used again", &[((0, 1), 6), ((0, 0), 7)], &[]);
            let mut lengths = Vec::new();
            for fill in 20..26 {
                bed.write("and again", &[((0, 1), fill)], &[]);
                lengths.push(length(&bed));
            }
            assert_eq!(
                lengths[2..].iter().min(),
                lengths[2..].iter().max(),
                "{name}"
            );
            let mut lengths = Vec::new();
            for _ in 0..4 {
                assert!(!bed.write("no sync", &[((0, 1), 30)], &[true]));
                lengths.push(length(&bed));
            }
            assert_eq!(
                lengths[1..].iter().min(),
                lengths[1..].iter().max(),
                "{name}"
            );
            assert!(bed.write("written then", &[((0, 1), 30)], &[]));
            // A synchronization fails: the tracks stay changed, and the
            // next write through writes them again.
            assert!(!bed.write("no sync", &[((0, 2), 9)], &[true]));
            assert!(bed.image.failure().is_some(), "{name}");
            assert!(bed.image.oldest_change().is_some(), "{name}");
            assert!(bed.write("written again", &[((0, 2), 9)], &[]));
            assert_eq!(bed.image.failure(), None, "{name}");
            if name != "plain" {
                // The one after the entries fails.
                assert!(!bed.write("no second sync", &[((1, 0), 10)], &[false, true]));
                assert!(bed.write("written again", &[((1, 0), 10)], &[]));
                // While it packs.
                bed.write("to pack", &[((0, 0), 11), ((13, 13), 12)], &[]);
                bed.disk.fail(&[true]);
                assert!(bed.image.write_back(None).is_err(), "{name}");
                bed.intact("not packed");
                bed.image.write_back(None).unwrap();
                bed.intact("packed then");
                assert!(loose(&bed.image).is_empty(), "{name}");
                // A track packed into new space and written anew before
                // its entry is set keeps what was written.
                bed.write("to pack again", &[((0, 2), 13)], &[]);
                let compactor = bed.image.packs().unwrap();
                let version = lock(&bed.image.store).loose[&2].0;
                let taken = compactor.take(2, version).unwrap().unwrap();
                assert!(compactor.put(2, version, &taken, true).unwrap());
                let before = Instant::now();
                bed.write("written anew", &[((0, 2), 14)], &[]);
                let c = compactor.compact(Some(before));
                assert_eq!((c.packed, c.error, c.unsynced), (0, None, None), "{name}");
                bed.intact("the new one stays");
                bed.image.write_back(None).unwrap();
                bed.intact("and is packed");
            }
            // Closed: the header after the free space chain.
            bed.image.flush().unwrap();
            bed.intact("closed");
            let closed = bed.disk.disk();
            assert!(name == "plain" || chain_holds(&closed), "{name}");
            assert!(name == "plain" || tables_aligned(&closed), "{name}");
            assert!(name == "plain" || no_space_lost(&closed), "{name}");
            assert!(!CkdImage::open(Cursor::new(closed)).unwrap().not_closed());
            // Written again: the option "opened" is on the disk before
            // anything goes into the free space the header vouches for.
            bed.write("after the close", &[((0, 1), 40), ((1, 0), 41)], &[]);
        }
    }

    /// With [`Fsync::Within`] a failure of the host at any moment harms
    /// no track but those written since the last synchronization that
    /// worked: such a track is as it ever was, or cannot be read, and
    /// every other one is as it was. The image opens in any case, as one
    /// that was not closed.
    #[test]
    fn synchronized_at_an_interval_a_failure_of_the_host_harms_what_was_written_since() {
        const TRACKS: [(u16, u16); 6] = [(0, 0), (0, 1), (0, 2), (1, 0), (13, 13), (13, 14)];
        let long = Fsync::Within(Duration::from_secs(3600));
        let start = Instant::now();
        for (name, mut image, disk) in volatile_images() {
            image.set_fsync(long, disk.syncer());
            let mut bed = Bed::new(name, image, disk, &TRACKS);
            let now = Instant::now;
            bed.write_within("first", &[((0, 1), 1)]);
            bed.write_within("another", &[((0, 2), 2)]);
            assert_eq!(bed.at_risk.len(), 2, "{name}");
            assert!(bed.sync("synchronized", long, now()), "{name}");
            bed.synchronized();
            bed.intact("on the disk");
            // An empty track in a part of the image without a table
            // needs none, and so no synchronization.
            let synced = bed.disk.synced();
            let empty = Track::empty(13, 14).to_bytes(13312).unwrap();
            bed.image.write_track(13, 14, &empty).unwrap();
            bed.image.write_through().unwrap();
            assert_eq!(bed.disk.synced(), synced, "{name}");
            // The same track again and again, and a second table.
            for fill in 3..6 {
                bed.write_within("again", &[((0, 1), fill)]);
            }
            bed.write_within("second table", &[((13, 13), 6), ((1, 0), 7)]);
            // On the disk, unpacked. Then packed, the entries not set
            // before the next synchronization: no track is at risk.
            assert!(bed.sync("synchronized unpacked", long, start), "{name}");
            bed.synchronized();
            bed.image.write_back(None).unwrap();
            bed.intact("packed");
            assert!(bed.sync("synchronized", long, now()), "{name}");
            bed.intact("the entries set");
            assert!(bed.sync("and on the disk", long, now()), "{name}");
            assert!(loose(&bed.image).is_empty(), "{name}");
            // Into the space given up before.
            bed.write_within(
                "space used again",
                &[((0, 1), 8), ((0, 2), 9), ((0, 0), 10)],
            );
            // A synchronization fails: what was written before it stays
            // at risk until it is written again.
            bed.disk.fail(&[true]);
            assert!(!bed.sync("no sync", long, now()), "{name}");
            let lost = bed.at_risk.clone();
            bed.write_within("after it", &[((1, 0), 11)]);
            assert!(bed.sync("synchronized again", long, now()), "{name}");
            bed.synchronized();
            bed.at_risk = lost;
            bed.intact("the later write is on the disk");
            bed.write_within("written again", &[((0, 1), 12), ((0, 2), 13), ((0, 0), 14)]);
            assert!(bed.sync("synchronized", long, now()), "{name}");
            bed.synchronized();
            bed.intact("all on the disk");
            // Closed.
            bed.write_within("last", &[((13, 13), 15)]);
            bed.image.flush().unwrap();
            bed.intact("closing");
            bed.synchronized();
            bed.intact("closed");
            let closed = bed.disk.disk();
            assert!(name == "plain" || chain_holds(&closed), "{name}");
            assert!(name == "plain" || tables_aligned(&closed), "{name}");
            let reopened = CkdImage::open(Cursor::new(closed)).unwrap();
            assert!(
                !reopened.not_closed() && reopened.damaged().is_empty(),
                "{name}"
            );
        }
    }

    /// A track image put in a free space that it does not fill leaves the
    /// rest as free space, or takes a rest too short for that with it
    /// (imbedded free space). A CCKD64 image has none of the latter,
    /// which Hercules' `cckdcdsk64` reports as an error: the track goes
    /// elsewhere.
    #[test]
    fn a_cckd64_image_has_no_imbedded_free_space() {
        // A track whose R1 has `length` bytes: its image as many more.
        let sized = |c: u16, h: u16, length: usize| {
            let mut t = Track::empty(c, h);
            t.records.push(Record {
                overflow: false,
                cylinder: c,
                head: h,
                record: 1,
                key: Vec::new(),
                data: vec![0x5A; length],
            });
            t.to_bytes(13312).unwrap()
        };
        for (format, w, at) in [
            (Format::Compressed, 4, 512 + 12),
            (Format::Compressed64, 8, 512 + 16),
        ] {
            let disk = Disk::default();
            let mut image =
                CkdImage::create_compressed(disk.clone(), header(), 3, format, Compression::None)
                    .unwrap();
            let mut write = |h: u16, length: usize| {
                image.write_track(0, h, &sized(0, h, length)).unwrap();
                image.write_through().unwrap();
            };
            // The first track's space, between the table and the second
            // track, is free once it is written anew; the third is five
            // bytes shorter than that space.
            write(1, 1000);
            write(2, 1000);
            write(1, 2000);
            write(3, 995);
            image.flush().unwrap();
            let bytes = disk.data.borrow().get_ref().clone();
            let imbedded = bytes[at + 6 * w..at + 7 * w]
                .iter()
                .rev()
                .fold(0u64, |v, &byte| v << 8 | u64::from(byte));
            let expected = if format == Format::Compressed64 { 0 } else { 5 };
            assert_eq!(imbedded, expected, "{format:?}");
            assert!(chain_holds(&bytes) && no_space_lost(&bytes), "{format:?}");
            let mut again = CkdImage::open(Cursor::new(bytes)).unwrap();
            assert_eq!(again.read_track(0, 3).unwrap(), sized(0, 3, 995));
            assert_eq!(again.read_track(0, 1).unwrap(), sized(0, 1, 2000));
        }
    }

    /// A run that was killed leaves the tracks it wrote through in the
    /// file, unpacked, and the image not closed. Opened again to be
    /// written, they are noted and packed as tracks written through are.
    /// A track that packing does not make shorter stays as it is, and is
    /// not written again. An image that packs nothing has none.
    #[test]
    fn tracks_a_killed_run_left_unpacked_are_packed() {
        let [(mut plain, _), (mut image, disk)] = images();
        assert_eq!(plain.pack_unpacked().unwrap(), 0);
        // Nor has a compressed image whose tracks are stored as they
        // are.
        let mut stored = CkdImage::create_compressed(
            Disk::default(),
            header(),
            3,
            Format::Compressed,
            Compression::None,
        )
        .unwrap();
        stored.write_track(0, 1, &track(0, 1, 1)).unwrap();
        stored.write_through().unwrap();
        assert_eq!(stored.pack_unpacked().unwrap(), 0);
        assert!(loose(&stored).is_empty());
        // A track of noise, which no compression makes shorter.
        let noisy = {
            let mut t = Track::empty(0, 3);
            let mut x = 12345u32;
            t.records.push(Record {
                overflow: false,
                cylinder: 0,
                head: 3,
                record: 1,
                key: Vec::new(),
                data: (0..1000)
                    .map(|_| {
                        x = x.wrapping_mul(1_103_515_245).wrapping_add(12345);
                        (x >> 16) as u8
                    })
                    .collect(),
            });
            t.to_bytes(13312).unwrap()
        };
        image.write_track(0, 1, &track(0, 1, 1)).unwrap();
        image.write_track(0, 2, &track(0, 2, 2)).unwrap();
        image.write_track(0, 3, &noisy).unwrap();
        image.write_through().unwrap();
        // The file as the kill leaves it.
        let left = Disk::default();
        *left.data.borrow_mut() = Cursor::new(disk.data.borrow().get_ref().clone());
        let mut again = CkdImage::open(left.clone()).unwrap();
        assert!(again.not_closed());
        assert!(loose(&again).is_empty());
        assert_eq!(again.oldest_change(), None);
        assert_eq!(again.pack_unpacked().unwrap(), 3);
        assert_eq!(loose(&again), [1, 2, 3]);
        assert!(again.oldest_change().is_some());
        let unpacked = length(&left);
        again.write_back(None).unwrap();
        assert!(loose(&again).is_empty());
        assert_eq!(on_disk(&left, 0, 1), track(0, 1, 1));
        assert_eq!(on_disk(&left, 0, 2), track(0, 2, 2));
        assert_eq!(on_disk(&left, 0, 3), noisy);
        // The two are packed (into the file's end; their old space is
        // free); the noise is as it was, and is left alone from now on.
        assert!(
            length(&left) < unpacked + 400,
            "{}",
            length(&left) - unpacked
        );
        assert_eq!(again.pack_unpacked().unwrap(), 1);
        assert_eq!(loose(&again), [3]);
        left.writes.set(0);
        again.write_back(None).unwrap();
        assert!(loose(&again).is_empty());
        assert_eq!(left.writes.get(), 0);
        // A track written since is not noted with its old version.
        again.write_track(0, 3, &track(0, 3, 9)).unwrap();
        again.write_through().unwrap();
        let version = lock(&again.store).loose[&3].0;
        assert_eq!(again.pack_unpacked().unwrap(), 1);
        assert_eq!(lock(&again.store).loose[&3].0, version);
        again.flush().unwrap();
        assert_eq!(on_disk(&left, 0, 3), track(0, 3, 9));
    }

    /// A compressed image that was not closed can have an entry that
    /// points beyond the end of its file: a failure of the host left the
    /// entry on the disk without its data. The image opens, the track
    /// cannot be read and is named, and a write makes it whole. A closed
    /// image with such an entry is refused.
    #[test]
    fn a_track_whose_data_a_failure_of_the_host_lost() {
        for empty in [false, true] {
            let disk = Disk::default();
            let mut image = CkdImage::create_compressed(
                disk.clone(),
                header(),
                3,
                Format::Compressed,
                Compression::Zlib,
            )
            .unwrap();
            image.flush().unwrap();
            image.write_track(0, 1, &track(0, 1, 1)).unwrap();
            image.write_through().unwrap();
            image.write_track(0, 2, &track(0, 2, 2)).unwrap();
            image.write_through().unwrap();
            // The last track's image is not all there.
            let mut bytes = disk.data.borrow().get_ref().clone();
            bytes.truncate(bytes.len() - 100);
            let mut left = CkdImage::open(Cursor::new(bytes.clone())).unwrap();
            assert!(left.not_closed());
            assert_eq!(left.damaged(), [(0, 2)]);
            let e = left.read_track(0, 2).unwrap_err();
            assert!(e.to_string().contains("damaged"), "{e}");
            assert_eq!(left.read_track(0, 1).unwrap(), track(0, 1, 1));
            // Written, also as the empty track it reads as in storage.
            let new = match empty {
                true => Track::empty(0, 2).to_bytes(13312).unwrap(),
                false => track(0, 2, 3),
            };
            left.write_track(0, 2, &new).unwrap();
            left.write_through().unwrap();
            assert!(left.damaged().is_empty());
            let mut again =
                CkdImage::open(Cursor::new(left.into_inner().unwrap().into_inner())).unwrap();
            assert!(again.damaged().is_empty());
            assert_eq!(again.read_track(0, 2).unwrap(), new);
            assert_eq!(again.read_track(0, 1).unwrap(), track(0, 1, 1));
            // Closed, the entry is an error of the image.
            bytes[512 + 3] &= !0x80;
            let e = CkdImage::open(Cursor::new(bytes)).unwrap_err();
            assert!(e.to_string().contains("invalid level 2 entry"), "{e}");
        }
    }

    /// With [`Fsync::Never`] the option "opened" is synchronized before the
    /// first write alone. If that fails, it is told at once and once, and
    /// the image is written all the same, but not closed any more.
    #[test]
    fn written_though_opened_is_not_synchronized() {
        for (name, mut image, disk) in volatile_images() {
            if image.format() == Format::Plain {
                continue;
            }
            let told = Arc::new(Mutex::new(Vec::new()));
            let to = Arc::clone(&told);
            image.set_fsync(Fsync::Never, disk.syncer());
            image.tell_unsynced(Arc::new(move |e| to.lock().unwrap().push(e.to_owned())));
            let start = disk.synced();
            disk.fail(&[true]);
            image.write_track(0, 1, &track(0, 1, 1)).unwrap();
            image.write_through().unwrap();
            assert_eq!(*told.lock().unwrap(), ["no sync"], "{name}: at once");
            image.write_track(0, 2, &track(0, 2, 2)).unwrap();
            image.write_through().unwrap();
            assert_eq!(told.lock().unwrap().len(), 1, "{name}: once");
            assert_eq!(disk.synced(), start, "{name}: no other before the close");
            // The disk synchronizes again, but what it lost is not known.
            for _ in 0..2 {
                let e = image.flush().unwrap_err();
                assert!(e.to_string().contains("no sync"), "{name}: {e}");
            }
            assert_eq!(told.lock().unwrap().len(), 1, "{name}");
            let file = disk.0.lock().unwrap().file.get_ref().clone();
            let mut left = CkdImage::open(Cursor::new(file)).unwrap();
            assert!(left.not_closed(), "{name}");
            assert_eq!(left.read_track(0, 1).unwrap(), track(0, 1, 1), "{name}");
            assert_eq!(left.read_track(0, 2).unwrap(), track(0, 2, 2), "{name}");
        }
    }

    /// With [`Fsync::Never`] a close whose synchronization of the free space
    /// chain, or of the header, fails is told, and the next one works: it
    /// writes both anew, and all else was on the disk before.
    #[test]
    fn closed_again_after_the_chain_or_the_header_failed() {
        for fails in [&[false, true][..], &[false, false, true]] {
            for (name, mut image, disk) in volatile_images() {
                if image.format() == Format::Plain {
                    continue;
                }
                image.set_fsync(Fsync::Never, disk.syncer());
                for fill in 1..4 {
                    image.write_track(0, 1, &track(0, 1, fill)).unwrap();
                    image.write_through().unwrap();
                }
                disk.fail(fails);
                let e = image.flush().unwrap_err();
                assert!(e.to_string().contains("no sync"), "{name}: {e}");
                image.flush().unwrap();
                assert!(disk.current(), "{name}: all is on the disk");
                let on_disk = disk.0.lock().unwrap().disk.clone();
                let mut left = CkdImage::open(Cursor::new(on_disk)).unwrap();
                assert!(!left.not_closed(), "{name}");
                assert_eq!(left.read_track(0, 1).unwrap(), track(0, 1, 3), "{name}");
            }
        }
    }

    /// With an interval, and with a synchronization for each write, one
    /// that fails before the first write fails that write, as the setting
    /// asks for it. So it was before [`Fsync::Never`] synchronized there
    /// too; this keeps the two apart.
    #[test]
    fn not_written_where_the_setting_synchronizes() {
        for fsync in [Fsync::Within(Duration::from_secs(3600)), Fsync::Always] {
            for (name, mut image, disk) in volatile_images() {
                if image.format() == Format::Plain {
                    continue;
                }
                image.set_fsync(fsync, disk.syncer());
                image.write_track(0, 1, &track(0, 1, 1)).unwrap();
                disk.fail(&[true]);
                assert!(image.write_through().is_err(), "{name}, {fsync:?}");
                image.write_through().unwrap();
                image.flush().unwrap();
            }
        }
    }

    /// With [`Fsync::Within`] the file is synchronized when a write is
    /// that old, by the image's compactor or its write-back; with
    /// [`Fsync::Never`] only when it is closed. A synchronization that
    /// fails is told and tried again.
    #[test]
    fn synchronized_at_an_interval_or_when_closed() {
        let long = Fsync::Within(Duration::from_secs(3600));
        let at_once = Fsync::Within(Duration::ZERO);
        for (name, mut image, disk) in volatile_images() {
            let start = disk.synced();
            // Never: no compactor for an image with nothing to pack, and
            // no synchronization before the end but the one that puts a
            // compressed image's option "opened" on the disk.
            image.set_fsync(Fsync::Never, disk.syncer());
            image.write_track(0, 1, &track(0, 1, 1)).unwrap();
            image.write_through().unwrap();
            image.write_back(None).unwrap();
            let marked = usize::from(image.format() != Format::Plain);
            assert_eq!(disk.synced(), start + marked, "{name}");
            let start = disk.synced();
            assert!(!disk.current(), "{name}");
            // Not yet due.
            image.set_fsync(long, disk.syncer());
            image.write_track(0, 2, &track(0, 2, 2)).unwrap();
            image.write_through().unwrap();
            assert!(image.oldest_change().is_some(), "{name}");
            image.write_back(Some(Instant::now())).unwrap();
            assert_eq!(disk.synced(), start, "{name}");
            // Due: the write-back synchronizes, and nothing is left. A
            // compressed image's packed tracks get their entries after
            // that, which the next one has.
            image.set_fsync(at_once, disk.syncer());
            image.write_back(Some(Instant::now())).unwrap();
            assert!(disk.synced() > start, "{name}");
            image.write_back(Some(Instant::now())).unwrap();
            assert!(disk.current(), "{name}");
            assert_eq!(image.oldest_change(), None, "{name}");
            // The compactor does it from then on, not the write-back.
            let compactor = image.compactor().expect("to synchronize");
            image.write_track(1, 0, &track(1, 0, 3)).unwrap();
            image.write_through().unwrap();
            let synced = disk.synced();
            image.write_back(Some(Instant::now())).unwrap();
            assert_eq!(disk.synced(), synced, "{name}");
            assert_eq!(image.oldest_change(), None, "{name}");
            let c = compactor.compact(Some(Instant::now()));
            assert_eq!((c.unsynced, c.error), (None, None), "{name}");
            assert!(disk.synced() > synced, "{name}");
            compactor.compact(Some(Instant::now()));
            assert!(disk.current(), "{name}");
            // One that fails is told; the next pass tries again, with
            // what was written before it, which the disk may not get
            // from the host's system any more.
            image.write_track(1, 1, &track(1, 1, 4)).unwrap();
            image.write_through().unwrap();
            disk.fail(&[true]);
            let c = compactor.compact(Some(Instant::now()));
            assert_eq!(c.unsynced.as_deref(), Some("no sync"), "{name}");
            image.write_track(1, 2, &track(1, 2, 5)).unwrap();
            image.write_through().unwrap();
            let synced = disk.synced();
            let c = compactor.compact(Some(Instant::now()));
            assert_eq!((c.unsynced, c.error), (None, None), "{name}");
            assert_eq!(disk.synced(), synced + 1, "{name}");
            compactor.compact(Some(Instant::now()));
            assert!(disk.current(), "{name}");
            // A track of a compressed image written again and again
            // gives up its space each time, which is free only after a
            // synchronization: with much of it waiting, one is made
            // before the interval is over.
            image.set_fsync(long, disk.syncer());
            for fill in 10..16 {
                image.write_track(2, 0, &track(2, 0, fill)).unwrap();
                image.write_through().unwrap();
            }
            let synced = disk.synced();
            compactor.compact(Some(Instant::now()));
            assert_eq!(disk.synced(), synced, "{name}");
            lock(&image.store).bound = 1000;
            compactor.compact(Some(Instant::now()));
            let early = usize::from(name != "plain");
            assert_eq!(disk.synced(), synced + early, "{name}");
            lock(&image.store).bound = GIVEN_UP_BOUND;
            // A track packed waits for the next synchronization with its
            // entry, and is not packed again meanwhile.
            image.write_track(2, 1, &track(2, 1, 20)).unwrap();
            image.write_through().unwrap();
            assert_eq!(compactor.compact(None).packed, early, "{name}");
            assert_eq!(compactor.compact(None).packed, 0, "{name}");
            assert_eq!(loose(&image).len(), early, "{name}");
            // Closed: synchronized, whatever the setting.
            image.set_fsync(Fsync::Never, disk.syncer());
            let synced = disk.synced();
            image.flush().unwrap();
            assert!(disk.synced() > synced, "{name}");
            assert!(disk.0.lock().unwrap().unsynced.is_empty(), "{name}");
            drop(image);
        }
        // Without a setting nothing synchronizes, and an image with
        // nothing to pack has no compactor.
        let [(mut plain, _), (mut compressed, _)] = images();
        assert!(plain.compactor().is_none());
        assert!(compressed.compactor().is_some());
    }

    /// What whoever serves a compactor is given: what is set when a write
    /// is handed over, what wakes them, and how often they were woken.
    fn service() -> (Arc<AtomicBool>, Wake, Arc<Mutex<usize>>) {
        let woken = Arc::new(Mutex::new(0));
        let count = Arc::clone(&woken);
        let wake: Wake = Arc::new(move || *count.lock().unwrap() += 1);
        (Arc::default(), wake, woken)
    }

    /// The bytes of a volatile disk's file: all that was written.
    fn file_of(disk: &Volatile) -> Vec<u8> {
        disk.0.lock().unwrap().file.get_ref().clone()
    }

    /// A track as the disk has it: what a failure of the host now would
    /// leave of it.
    fn synchronized(disk: &Volatile, c: u16, h: u16) -> Vec<u8> {
        let mut image = CkdImage::open(Cursor::new(disk.disk())).unwrap();
        image.read_track(c, h).unwrap()
    }

    /// An image whose file is synchronized with every write through
    /// hands the write to whoever serves its compactor: the image's user
    /// goes on, the compactor writes and synchronizes, and the image
    /// then has how it ended. Any other image writes through itself, as
    /// one does that nobody serves or that has nothing to write.
    #[test]
    fn a_write_through_is_handed_to_the_compactor() {
        for (name, mut image, disk) in volatile_images() {
            // Synchronized at an interval, or never: writing through is
            // short, and is not handed over.
            for fsync in [Fsync::Within(Duration::from_secs(5)), Fsync::Never] {
                image.set_fsync(fsync, disk.syncer());
                if let Some(compactor) = image.packs() {
                    let (waiting, wake, woken) = service();
                    compactor.serve(Some((waiting, wake)));
                    image.write_track(0, 1, &track(0, 1, 1)).unwrap();
                    assert!(!image.write_through_later(), "{name}");
                    assert_eq!(*woken.lock().unwrap(), 0, "{name}");
                    image.write_through().unwrap();
                    compactor.serve(None);
                }
            }
            image.set_fsync(Fsync::Always, disk.syncer());
            // Such an image has a compactor, compressed or not.
            let compactor = image.compactor().expect("a compactor");
            // Nobody serves it.
            image.write_track(0, 1, &track(0, 1, 2)).unwrap();
            assert!(!image.write_through_later(), "{name}");
            assert!(!compactor.write_through(), "{name}");
            image.write_through().unwrap();
            let (waiting, wake, woken) = service();
            compactor.serve(Some((Arc::clone(&waiting), wake)));
            // Nothing is changed.
            assert!(!image.write_through_later(), "{name}");
            assert!(!waiting.load(Ordering::Acquire), "{name}");
            // Two tracks: handed over, and whoever serves is told once.
            image.write_track(0, 1, &track(0, 1, 3)).unwrap();
            image.write_track(1, 0, &track(1, 0, 4)).unwrap();
            let before = file_of(&disk);
            assert!(image.write_through_later(), "{name}");
            assert!(waiting.load(Ordering::Acquire), "{name}");
            assert_eq!(*woken.lock().unwrap(), 1, "{name}");
            // Not written yet, and not the write-back's to write.
            assert!(image.written_through().is_none(), "{name}");
            assert_eq!(image.oldest_change(), None, "{name}");
            image.write_back(Some(Instant::now())).unwrap();
            assert!(image.written_through().is_none(), "{name}");
            assert!(file_of(&disk) == before, "{name}");
            // The compactor writes and synchronizes, once.
            assert!(compactor.write_through(), "{name}");
            assert!(disk.current(), "{name}");
            assert!(!compactor.write_through(), "{name}");
            assert!(matches!(image.written_through(), Some(Ok(()))), "{name}");
            assert_eq!(image.failure(), None, "{name}");
            // The tracks are not changed any more: nothing to write.
            let written = file_of(&disk);
            image.write_through().unwrap();
            assert!(!image.write_through_later(), "{name}");
            assert!(file_of(&disk) == written, "{name}");
            // Asked again without a write handed over: done.
            assert!(matches!(image.written_through(), Some(Ok(()))), "{name}");
            let file = image.into_inner().unwrap();
            let mut image = CkdImage::open(file).unwrap();
            assert_eq!(image.read_track(0, 1).unwrap(), track(0, 1, 3), "{name}");
            assert_eq!(image.read_track(1, 0).unwrap(), track(1, 0, 4), "{name}");
        }
    }

    /// A write handed over that fails leaves its tracks changed and
    /// failed, as one the image made itself; they are written again.
    #[test]
    fn a_write_through_handed_over_that_fails() {
        for (name, mut image, disk) in volatile_images() {
            image.set_fsync(Fsync::Always, disk.syncer());
            let compactor = image.compactor().expect("a compactor");
            let (waiting, wake, _) = service();
            compactor.serve(Some((waiting, wake)));
            image.write_track(0, 1, &track(0, 1, 1)).unwrap();
            disk.fail(&[true]);
            assert!(image.write_through_later(), "{name}");
            assert!(compactor.write_through(), "{name}");
            let failed = image.written_through().expect("it ended");
            assert_eq!(failed.unwrap_err().to_string(), "no sync", "{name}");
            assert_eq!(image.failure(), Some("no sync"), "{name}");
            assert!(image.oldest_change().is_some(), "{name}");
            // Asked once: the next question is about no write.
            assert!(matches!(image.written_through(), Some(Ok(()))), "{name}");
            // Handed over again, and written.
            assert!(image.write_through_later(), "{name}");
            assert!(compactor.write_through(), "{name}");
            assert!(matches!(image.written_through(), Some(Ok(()))), "{name}");
            assert_eq!(image.failure(), None, "{name}");
            assert_eq!(image.oldest_change(), None, "{name}");
            assert_eq!(synchronized(&disk, 0, 1), track(0, 1, 1), "{name}");
            // The image is used again after the compactor wrote, before
            // it is asked: it does not wait, and keeps how the write
            // ended for the question.
            image.write_track(0, 2, &track(0, 2, 2)).unwrap();
            disk.fail(&[true]);
            assert!(image.write_through_later(), "{name}");
            assert!(compactor.write_through(), "{name}");
            assert_eq!(image.read_track(2, 0).unwrap().len(), 13312, "{name}");
            let failed = image.written_through().expect("it ended");
            assert_eq!(failed.unwrap_err().to_string(), "no sync", "{name}");
            image.write_through().unwrap();
        }
    }

    /// Whatever else is done with the image while a write is handed
    /// over has that write in the file first: the image takes back what
    /// the compactor has not begun and writes it itself; and it does so
    /// when asked how the write ended once nobody serves the compactor
    /// any more.
    #[test]
    fn a_write_through_handed_over_and_taken_back() {
        type Use = fn(&mut CkdImage<Volatile>);
        let uses: [(&str, Use); 6] = [
            // Nothing is changed but what is handed over: the image
            // writes that, and has nothing to hand over again.
            ("hand over again", |i| assert!(!i.write_through_later())),
            ("read", |i| drop(i.read_track(2, 0).unwrap())),
            ("write", |i| i.write_track(2, 0, &track(2, 0, 9)).unwrap()),
            ("write through", |i| i.write_through().unwrap()),
            ("write back", |i| i.write_back(None).unwrap()),
            ("flush", |i| i.flush().unwrap()),
        ];
        for (what, used) in uses {
            for (name, mut image, disk) in volatile_images() {
                image.set_fsync(Fsync::Always, disk.syncer());
                let compactor = image.compactor().expect("a compactor");
                let (waiting, wake, _) = service();
                compactor.serve(Some((waiting, wake)));
                image.write_track(0, 1, &track(0, 1, 1)).unwrap();
                assert!(image.write_through_later(), "{name}, {what}");
                let synced = disk.synced();
                used(&mut image);
                assert!(disk.synced() > synced, "{name}, {what}");
                // Nothing is left for the compactor; the outcome is the
                // image's own.
                assert!(!compactor.write_through(), "{name}, {what}");
                assert!(
                    matches!(image.written_through(), Some(Ok(()))),
                    "{name}, {what}"
                );
                let file = image.into_inner().unwrap();
                let mut image = CkdImage::open(file).unwrap();
                assert_eq!(
                    image.read_track(0, 1).unwrap(),
                    track(0, 1, 1),
                    "{name}, {what}"
                );
            }
        }
        for (name, mut image, disk) in volatile_images() {
            image.set_fsync(Fsync::Always, disk.syncer());
            let compactor = image.compactor().expect("a compactor");
            let (waiting, wake, _) = service();
            compactor.serve(Some((waiting, wake)));
            image.write_track(0, 1, &track(0, 1, 1)).unwrap();
            assert!(image.write_through_later(), "{name}");
            assert!(image.written_through().is_none(), "{name}");
            // Nobody serves any more: the image writes it when asked,
            // with its error if it fails.
            compactor.serve(None);
            disk.fail(&[true]);
            let failed = image.written_through().expect("written by the image");
            assert!(failed.is_err(), "{name}");
            assert!(image.failure().is_some(), "{name}");
            assert!(!compactor.write_through(), "{name}");
            // And writes through itself from then on.
            assert!(!image.write_through_later(), "{name}");
            image.write_through().unwrap();
            assert_eq!(synchronized(&disk, 0, 1), track(0, 1, 1), "{name}");
        }
    }

    /// While the compactor writes what was handed over, the image does
    /// not know how it ends, and whatever else is done with the image
    /// waits until it has.
    #[test]
    fn a_write_through_handed_over_is_waited_for() {
        use std::sync::mpsc::channel;
        for (name, mut image, disk) in volatile_images() {
            // A synchronization that tells when it began and waits to
            // be let go.
            let (began, begun) = channel();
            let (go, gone) = channel::<()>();
            let (gone, held) = (Mutex::new(gone), Arc::new(AtomicBool::new(true)));
            let (d, h) = (disk.clone(), Arc::clone(&held));
            let sync: SyncFile = Arc::new(move || {
                if h.load(Ordering::Acquire) {
                    began.send(()).unwrap();
                    gone.lock().unwrap().recv().unwrap();
                }
                d.sync()
            });
            // The option "opened" of a compressed image, synchronized
            // before its first write, is not what is waited for here.
            held.store(false, Ordering::Release);
            image.set_fsync(Fsync::Always, sync);
            image.write_track(3, 0, &track(3, 0, 1)).unwrap();
            image.write_through().unwrap();
            held.store(true, Ordering::Release);
            let compactor = image.compactor().expect("a compactor");
            let (waiting, wake, _) = service();
            compactor.serve(Some((waiting, wake)));
            image.write_track(0, 1, &track(0, 1, 1)).unwrap();
            assert!(image.write_through_later(), "{name}");
            let (let_go, written) = (AtomicBool::new(false), AtomicBool::new(false));
            std::thread::scope(|s| {
                let writer = s.spawn(|| compactor.write_through());
                begun.recv().unwrap();
                // The compactor writes: no outcome yet, and nothing to
                // take back.
                assert!(image.written_through().is_none(), "{name}");
                s.spawn(|| {
                    std::thread::sleep(Duration::from_millis(50));
                    let_go.store(true, Ordering::Release);
                    // Every synchronization of that write.
                    while !written.load(Ordering::Acquire) {
                        let _ = go.send(());
                        std::thread::sleep(Duration::from_millis(1));
                    }
                });
                // A write of the track handed over, which is cached and
                // needs nothing of the file, waits for the write: the
                // track is then changed anew, not taken for written.
                image.write_track(0, 1, &track(0, 1, 2)).unwrap();
                assert!(let_go.load(Ordering::Acquire), "{name}");
                assert!(writer.join().unwrap(), "{name}");
                held.store(false, Ordering::Release);
                written.store(true, Ordering::Release);
            });
            assert!(matches!(image.written_through(), Some(Ok(()))), "{name}");
            assert_eq!(synchronized(&disk, 0, 1), track(0, 1, 1), "{name}");
            assert!(image.oldest_change().is_some(), "{name}");
            image.write_through().unwrap();
            assert_eq!(synchronized(&disk, 0, 1), track(0, 1, 2), "{name}");
        }
    }

    /// A pass of a compactor that somebody serves stops after a track
    /// when a write was handed to them, be it another image's, and the
    /// next pass goes on. A pass that stopped leaves the synchronization
    /// for what it packed to that write.
    #[test]
    fn a_pass_stops_for_a_write_handed_over() {
        for (name, mut image, disk) in volatile_images() {
            if name == "plain" {
                continue;
            }
            image.set_fsync(Fsync::Always, disk.syncer());
            let compactor = image.compactor().expect("a compactor");
            let (waiting, wake, _) = service();
            compactor.serve(Some((Arc::clone(&waiting), wake)));
            for h in 0..3 {
                image.write_track(0, h, &track(0, h, 1)).unwrap();
            }
            image.write_through().unwrap();
            assert_eq!(loose(&image).len(), 3, "{name}");
            // A write waits for whoever serves: one track, and no
            // synchronization for it.
            waiting.store(true, Ordering::Release);
            let synced = disk.synced();
            let pass = compactor.compact(None);
            assert_eq!((pass.packed, pass.paused), (1, true), "{name}");
            assert_eq!(disk.synced(), synced, "{name}");
            let pass = compactor.compact(None);
            assert_eq!((pass.packed, pass.paused), (1, true), "{name}");
            // The last one due: the pass is through.
            let pass = compactor.compact(None);
            assert_eq!((pass.packed, pass.paused), (1, false), "{name}");
            // None waits: all that is due, and the synchronization.
            for h in 0..3 {
                image.write_track(1, h, &track(1, h, 2)).unwrap();
            }
            image.write_through().unwrap();
            waiting.store(false, Ordering::Release);
            let synced = disk.synced();
            let pass = compactor.compact(None);
            assert_eq!((pass.packed, pass.paused), (3, false), "{name}");
            assert!(disk.synced() > synced, "{name}");
            // The image's own pass, as at its end, does not stop.
            for h in 0..3 {
                image.write_track(3, h, &track(3, h, 4)).unwrap();
            }
            image.write_through().unwrap();
            waiting.store(true, Ordering::Release);
            image.write_back(None).unwrap();
            assert!(loose(&image).is_empty(), "{name}");
            // Nobody serves: a pass does not stop.
            compactor.serve(None);
            for h in 0..3 {
                image.write_track(2, h, &track(2, h, 3)).unwrap();
            }
            image.write_through().unwrap();
            let pass = compactor.compact(None);
            assert_eq!((pass.packed, pass.paused), (3, false), "{name}");
        }
    }

    /// A track that the compactor's pass had packed is unpacked again
    /// when the pass's synchronization fails. Where that comes between
    /// the image's own pass and its close, the close packs it: no later
    /// pass finds anything to do, which would open the image again.
    #[test]
    fn a_close_leaves_nothing_to_pack() {
        for (name, mut image, disk) in volatile_images() {
            if name == "plain" {
                continue;
            }
            image.set_fsync(Fsync::Always, disk.syncer());
            let compactor = image.compactor().expect("a compactor");
            for repair in [false, true] {
                let written = image.write_all();
                // As the failed pass leaves it.
                image
                    .write_track(0, 1, &track(0, 1, 1 + u8::from(repair)))
                    .unwrap();
                image.write_through().unwrap();
                assert_eq!(loose(&image).len(), 1, "{name}");
                image.close(repair, written).unwrap();
                assert!(loose(&image).is_empty(), "{name}");
                assert!(!image.not_closed(), "{name}");
                assert_eq!(compactor.compact(None).packed, 0, "{name}");
            }
        }
    }

    /// With [`Fsync::Never`] nothing notes what was written: after a
    /// synchronization that failed no later close says that all is on the
    /// host's disk.
    #[test]
    fn a_close_after_one_that_lost_writes_fails_too() {
        for (name, mut image, disk) in volatile_images() {
            image.set_fsync(Fsync::Never, disk.syncer());
            image.write_track(0, 1, &track(0, 1, 7)).unwrap();
            disk.0.lock().unwrap().fails = [true].into();
            for repair in [false, false, true] {
                let written = image.write_all();
                let e = image.close(repair, written).expect_err(name);
                assert_eq!(e.to_string(), "no sync", "{name}");
            }
            assert_eq!(image.read_track(0, 1).unwrap(), track(0, 1, 7), "{name}");
        }
    }

    /// Any of the synchronizations of a close fails, the header's as well:
    /// if the next close works, the disk has the image closed.
    #[test]
    fn a_header_that_may_be_lost_is_written_again() {
        for fsync in [Fsync::Never, Fsync::Always] {
            for which in 0.. {
                let mut failed = false;
                for (name, mut image, disk) in volatile_images() {
                    if name == "plain" {
                        continue;
                    }
                    image.set_fsync(fsync, disk.syncer());
                    image.write_track(0, 1, &track(0, 1, 7)).unwrap();
                    image.write_all().unwrap();
                    let mut fails = vec![false; which];
                    fails.push(true);
                    disk.0.lock().unwrap().fails = fails.into();
                    failed |= image.close(false, Ok(())).is_err();
                    disk.0.lock().unwrap().fails.clear();
                    if image.close(false, Ok(())).is_err() {
                        assert_eq!((fsync, which), (Fsync::Never, 0), "{name}");
                        continue;
                    }
                    let bytes = disk.0.lock().unwrap().disk.clone();
                    let mut there = CkdImage::open(Cursor::new(bytes)).unwrap();
                    assert!(!there.not_closed(), "{name}, {fsync:?}, {which}");
                    assert_eq!(there.read_track(0, 1).unwrap(), track(0, 1, 7), "{name}");
                }
                if !failed {
                    assert!(which > 1, "{fsync:?}: a close has two at least");
                    break;
                }
            }
        }
    }

    #[test]
    fn rejects_bad_images() {
        assert!(Header::parse(&[0; HEADER_SIZE]).is_err());
        let mut h = header().to_bytes();
        h[17] = 1; // Second file of a split image.
        assert!(Header::parse(&h).is_err());
        // Records that do not fit.
        let mut t = Track::empty(0, 0);
        t.records[0].data = vec![0; 20000];
        assert!(t.to_bytes(13312).is_err());
        // No end-of-track marker.
        assert!(Track::parse(&[0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]).is_err());
    }
}
