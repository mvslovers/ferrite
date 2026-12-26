//! The medium of a disk beyond its image (D199): the flag bits 6 and 7 of
//! each track's home address, which Write Home Address and Write Special
//! Home Address write, and the 3370's defective blocks, which Locate's
//! Format Defective Block assigns. An image file has no place for them, so
//! they are kept in a file beside it, the sidecar, `<image
//! file>.ferrite.toml`, written by the drive alone ([`Store`]):
//!
//! ```text
//! # Ferrite: home address flags of this image. Not part of the image.
//! version = 1
//! tracks = [
//!   { cylinder = 0, head = 1, flag = "10" },
//!   { cylinder = 404, head = 0, flag = "01" },
//! ]
//! ```
//!
//! A 3370's has `blocks = [ ... ]` instead, the block numbers of the file
//! (the device's origin plus its block), in the order of assignment (D199
//! A2). A sidecar is created at the first track whose bits are not '00'
//! and removed when the last such track is written '00', unless a lower
//! layer of shadow files has one: then it is written empty, and hides the
//! lower ones (D199 A1).

use std::collections::BTreeMap;
use std::io::Write as _;
use std::path::{Path, PathBuf};

use serde::Deserialize;

/// The version of the sidecar's text.
pub const VERSION: u32 = 1;

/// The heading line of a sidecar.
const HEADING: &str = "# Ferrite: home address flags of this image. Not part of the image.";

/// The sidecar of an image file: its name with `.ferrite.toml` appended.
pub fn sidecar_of(image: &Path) -> PathBuf {
    let mut name = image.as_os_str().to_owned();
    name.push(".ferrite.toml");
    PathBuf::from(name)
}

/// What a sidecar holds.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Flags {
    /// The flag bits 6 and 7 of the tracks whose bits are not '00', by
    /// cylinder and head (1 to 3: '01', '10', '11').
    pub tracks: BTreeMap<(u16, u16), u8>,
    /// The 3370's defective blocks, by their block number in the file, in
    /// the order of assignment.
    pub blocks: Vec<u64>,
}

/// Which kind of disk a sidecar belongs to, for the checks of
/// [`Flags::parse`] (D199 N2).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// A CKD disk: tracks, no blocks.
    Ckd,
    /// An FBA disk: blocks, no tracks.
    Fba,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Text {
    version: u32,
    #[serde(default)]
    tracks: Vec<TrackText>,
    #[serde(default)]
    blocks: Vec<u64>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct TrackText {
    cylinder: u16,
    head: u16,
    flag: String,
}

/// The flag bits 6 and 7 as the sidecar spells them.
fn spelled(bits: u8) -> &'static str {
    ["00", "01", "10", "11"][usize::from(bits & 3)]
}

impl Flags {
    /// Whether nothing is flagged.
    pub fn is_empty(&self) -> bool {
        self.tracks.is_empty() && self.blocks.is_empty()
    }

    /// The flag bits 6 and 7 of a track (0 for '00').
    pub fn track(&self, cylinder: u16, head: u16) -> u8 {
        self.tracks.get(&(cylinder, head)).copied().unwrap_or(0)
    }

    /// Sets the flag bits 6 and 7 of a track; whether they changed.
    pub fn set_track(&mut self, cylinder: u16, head: u16, bits: u8) -> bool {
        let bits = bits & 3;
        let was = if bits == 0 {
            self.tracks.remove(&(cylinder, head))
        } else {
            self.tracks.insert((cylinder, head), bits)
        };
        was.unwrap_or(0) != bits
    }

    /// The sidecar's text, read back: a version other than 1, a flag other
    /// than the four, a track named twice, a block named twice, and blocks
    /// beside CKD or tracks beside FBA are refused (D199 N2). The checks
    /// against the drive's geometry are its own.
    pub fn parse(text: &str, kind: Kind) -> Result<Self, String> {
        let t: Text = toml::from_str(text).map_err(|e| e.message().to_string())?;
        if t.version != VERSION {
            return Err(format!("version {} (Ferrite knows {VERSION})", t.version));
        }
        match kind {
            Kind::Ckd if !t.blocks.is_empty() => {
                return Err("blocks are named, but the image is a CKD image".into());
            }
            Kind::Fba if !t.tracks.is_empty() => {
                return Err("tracks are named, but the image is an FBA image".into());
            }
            _ => {}
        }
        let mut flags = Flags::default();
        let mut named = std::collections::BTreeSet::new();
        for track in &t.tracks {
            let Some(bits) = ["00", "01", "10", "11"]
                .iter()
                .position(|s| *s == track.flag)
            else {
                return Err(format!(
                    "cylinder {} head {}: flag \"{}\" is none of 00, 01, 10 and 11",
                    track.cylinder, track.head, track.flag
                ));
            };
            if !named.insert((track.cylinder, track.head)) {
                return Err(format!(
                    "cylinder {} head {} is named twice",
                    track.cylinder, track.head
                ));
            }
            if bits != 0 {
                flags
                    .tracks
                    .insert((track.cylinder, track.head), bits as u8);
            }
        }
        for (i, block) in t.blocks.iter().enumerate() {
            if t.blocks[..i].contains(block) {
                return Err(format!("block {block} is named twice"));
            }
        }
        flags.blocks = t.blocks;
        Ok(flags)
    }

    /// The sidecar's text: the heading, the version, and the tracks (CKD)
    /// or the blocks (FBA), one to a line.
    pub fn text(&self, kind: Kind) -> String {
        let mut s = format!("{HEADING}\nversion = {VERSION}\n");
        match kind {
            Kind::Ckd if self.tracks.is_empty() => s.push_str("tracks = []\n"),
            Kind::Ckd => {
                s.push_str("tracks = [\n");
                for (&(cylinder, head), &bits) in &self.tracks {
                    s.push_str(&format!(
                        "  {{ cylinder = {cylinder}, head = {head}, flag = \"{}\" }},\n",
                        spelled(bits)
                    ));
                }
                s.push_str("]\n");
            }
            Kind::Fba if self.blocks.is_empty() => s.push_str("blocks = []\n"),
            Kind::Fba => {
                s.push_str("# The defective blocks of the file, in the order of assignment.\n");
                s.push_str("blocks = [\n");
                for block in &self.blocks {
                    s.push_str(&format!("  {block},\n"));
                }
                s.push_str("]\n");
            }
        }
        s
    }
}

/// Where a drive keeps its sidecar (D199 Q1, A1): beside the file its
/// writes go to.
#[derive(Clone, Debug)]
pub struct Store {
    /// The sidecar written.
    pub path: PathBuf,
    /// Whether a lower layer of shadow files has a sidecar: then an empty
    /// set is written, not removed, so that it hides the lower one.
    pub lower: bool,
    /// Whether the file is synchronized with the host's disk, as the
    /// image's `fsync` is set.
    pub fsync: bool,
}

impl Store {
    /// Writes `flags` to the sidecar: a new file renamed over it, or, for
    /// an empty set with no lower sidecar, removes it.
    pub fn save(&self, flags: &Flags, kind: Kind) -> std::io::Result<()> {
        if flags.is_empty() && !self.lower {
            return match std::fs::remove_file(&self.path) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
                _ if self.fsync => sync_directory(&self.path),
                _ => Ok(()),
            };
        }
        replace(&self.path, flags.text(kind).as_bytes(), self.fsync)
    }
}

/// Writes `bytes` to the file at `path`: a new file, `<path>.new`, renamed
/// over it, synchronized with the host's disk, and its directory's entry,
/// where `fsync` asks for it. The sidecar and the tracks file (D219) are
/// written so.
pub(crate) fn replace(path: &Path, bytes: &[u8], fsync: bool) -> std::io::Result<()> {
    let mut new = path.as_os_str().to_owned();
    new.push(".new");
    let new = PathBuf::from(new);
    let mut file = std::fs::File::create(&new)?;
    file.write_all(bytes)?;
    if fsync {
        file.sync_all()?;
    }
    drop(file);
    std::fs::rename(&new, path)?;
    if fsync {
        sync_directory(path)?;
    }
    Ok(())
}

/// The directory's entry of the file at `path`, synchronized with the
/// host's disk. Not on Windows: a directory there opens as no file (std's
/// `File::open` of one is refused with "Access is denied"), and NTFS keeps
/// a new name in its own log; the file itself is synchronized before.
pub fn sync_directory(path: &Path) -> std::io::Result<()> {
    if cfg!(windows) {
        return Ok(());
    }
    let directory = match path.parent() {
        Some(d) if !d.as_os_str().is_empty() => d,
        _ => Path::new("."),
    };
    std::fs::File::open(directory)?.sync_all()
}

/// The defective blocks of an FBA image file and its sidecar, which the
/// 3370s that write parts of one plain file share (D199 Q3, A2): each
/// adds its own, and the entries of the others stay as they are, in
/// their order. Its lock is a leaf: held only while the sidecar is
/// written, never with another lock taken inside it.
#[derive(Debug)]
pub struct BlockFile {
    blocks: std::sync::Mutex<Vec<u64>>,
    store: Option<Store>,
}

impl BlockFile {
    /// The file's defective blocks as its sidecar was read at the
    /// power-on reset, and the sidecar its drives write (none for a
    /// read-only drive).
    pub fn new(blocks: Vec<u64>, store: Option<Store>) -> std::sync::Arc<Self> {
        std::sync::Arc::new(Self {
            blocks: std::sync::Mutex::new(blocks),
            store,
        })
    }

    fn blocks(&self) -> std::sync::MutexGuard<'_, Vec<u64>> {
        self.blocks
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// The file's defective blocks from `from` to before `to`, in the
    /// order of assignment.
    pub fn within(&self, from: u64, to: u64) -> Vec<u64> {
        self.blocks()
            .iter()
            .copied()
            .filter(|b| (from..to).contains(b))
            .collect()
    }

    /// Adds `block`, the file's number, after the others, and writes the
    /// sidecar; a sidecar that cannot be written leaves the block out.
    pub fn add(&self, block: u64) -> std::io::Result<()> {
        let mut blocks = self.blocks();
        blocks.push(block);
        if let Some(store) = &self.store {
            let flags = Flags {
                tracks: BTreeMap::new(),
                blocks: blocks.clone(),
            };
            if let Err(e) = store.save(&flags, Kind::Fba) {
                blocks.pop();
                return Err(e);
            }
        }
        Ok(())
    }
}

/// The medium of a drive: its flags, and where they are kept (none for a
/// read-only drive or another CPC's).
#[derive(Clone, Debug, Default)]
pub struct Medium {
    pub(crate) flags: Flags,
    pub(crate) store: Option<Store>,
}

impl Medium {
    /// A drive's medium: the flags read at the power-on reset and the
    /// sidecar it writes.
    pub fn new(flags: Flags, store: Option<Store>) -> Self {
        Self { flags, store }
    }

    /// The flags.
    pub fn flags(&self) -> &Flags {
        &self.flags
    }

    /// The sidecar the drive writes, if it writes one.
    pub fn store(&self) -> Option<&Store> {
        self.store.as_ref()
    }

    /// The defective blocks of an FBA image file, for its 3370s (D199
    /// Q3, A2).
    pub fn into_block_file(self) -> std::sync::Arc<BlockFile> {
        BlockFile::new(self.flags.blocks, self.store)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_text_round_trips() {
        let mut f = Flags::default();
        assert!(f.set_track(404, 0, 1));
        assert!(f.set_track(0, 1, 2));
        assert!(!f.set_track(0, 1, 2));
        assert!(!f.set_track(5, 5, 0));
        let text = f.text(Kind::Ckd);
        assert_eq!(
            text,
            "# Ferrite: home address flags of this image. Not part of the image.\n\
             version = 1\n\
             tracks = [\n  { cylinder = 0, head = 1, flag = \"10\" },\n  \
             { cylinder = 404, head = 0, flag = \"01\" },\n]\n"
        );
        assert_eq!(Flags::parse(&text, Kind::Ckd), Ok(f.clone()));
        assert!(f.set_track(0, 1, 0));
        assert_eq!(f.track(0, 1), 0);
        assert_eq!(f.track(404, 0), 1);
        let empty = Flags::default();
        assert!(empty.text(Kind::Ckd).ends_with("tracks = []\n"));
        assert_eq!(
            Flags::parse(&empty.text(Kind::Ckd), Kind::Ckd),
            Ok(empty.clone())
        );
        let blocks = Flags {
            blocks: vec![5678, 1234],
            ..Flags::default()
        };
        assert_eq!(
            Flags::parse(&blocks.text(Kind::Fba), Kind::Fba),
            Ok(blocks.clone())
        );
        assert!(empty.text(Kind::Fba).ends_with("blocks = []\n"));
    }

    #[test]
    fn a_text_ferrite_cannot_read_is_refused() {
        let bad = [
            ("version = 2\n", Kind::Ckd, "version 2"),
            (
                "version = 1\ntracks = [ { cylinder = 0, head = 1, flag = \"12\" } ]\n",
                Kind::Ckd,
                "flag \"12\"",
            ),
            (
                "version = 1\ntracks = [ { cylinder = 0, head = 1, flag = \"10\" }, \
                 { cylinder = 0, head = 1, flag = \"01\" } ]\n",
                Kind::Ckd,
                "named twice",
            ),
            ("version = 1\nblocks = [ 7 ]\n", Kind::Ckd, "CKD image"),
            (
                "version = 1\ntracks = [ { cylinder = 0, head = 1, flag = \"10\" } ]\n",
                Kind::Fba,
                "FBA image",
            ),
            ("version = 1\nblocks = [ 7, 7 ]\n", Kind::Fba, "named twice"),
            ("version = 1\ncolour = 1\n", Kind::Ckd, "colour"),
            ("tracks = []\n", Kind::Ckd, "version"),
        ];
        for (text, kind, says) in bad {
            let e = Flags::parse(text, kind).unwrap_err();
            assert!(e.contains(says), "{text}: {e}");
        }
        // '00' is one of the four, and not kept.
        let f = Flags::parse(
            "version = 1\ntracks = [ { cylinder = 3, head = 4, flag = \"00\" } ]\n",
            Kind::Ckd,
        )
        .unwrap();
        assert!(f.is_empty());
    }

    #[test]
    fn the_store_writes_renames_and_removes() {
        let dir = std::env::temp_dir().join(format!("ferrite-medium-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let image = dir.join("3350.cckd");
        let path = sidecar_of(&image);
        assert_eq!(path, dir.join("3350.cckd.ferrite.toml"));
        let store = Store {
            path: path.clone(),
            lower: false,
            fsync: true,
        };
        let mut f = Flags::default();
        f.set_track(1, 2, 2);
        store.save(&f, Kind::Ckd).unwrap();
        let read = std::fs::read_to_string(&path).unwrap();
        assert_eq!(Flags::parse(&read, Kind::Ckd), Ok(f.clone()));
        assert!(!dir.join("3350.cckd.ferrite.toml.new").exists());
        // The last flag written '00': removed.
        f.set_track(1, 2, 0);
        store.save(&f, Kind::Ckd).unwrap();
        assert!(!path.exists());
        // With a lower sidecar: written empty (D199 A1).
        let over = Store {
            lower: true,
            ..store.clone()
        };
        over.save(&f, Kind::Ckd).unwrap();
        let read = std::fs::read_to_string(&path).unwrap();
        assert!(read.contains("tracks = []"));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_block_file_keeps_the_other_drives_blocks() {
        let dir = std::env::temp_dir().join(format!("ferrite-blocks-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = sidecar_of(&dir.join("3370.fba"));
        let file = BlockFile::new(
            vec![900, 5, 120],
            Some(Store {
                path: path.clone(),
                lower: false,
                fsync: false,
            }),
        );
        assert_eq!(file.within(0, 200), [5, 120]);
        assert_eq!(file.within(120, 121), [120]);
        assert!(file.within(6, 120).is_empty());
        file.add(7).unwrap();
        let read = std::fs::read_to_string(&path).unwrap();
        assert_eq!(
            Flags::parse(&read, Kind::Fba).unwrap().blocks,
            [900, 5, 120, 7]
        );
        assert_eq!(file.within(0, 200), [5, 120, 7]);
        // A sidecar that cannot be written: the block is left out.
        std::fs::remove_dir_all(&dir).unwrap();
        assert!(file.add(8).is_err());
        assert_eq!(file.within(0, 200), [5, 120, 7]);
        // No sidecar: kept by the drive alone.
        let alone = BlockFile::new(Vec::new(), None);
        alone.add(3).unwrap();
        assert_eq!(alone.within(0, 10), [3]);
    }

    /// A file replaced with `fsync`, and one removed so: on every host,
    /// Windows too, where a directory opens as no file.
    #[test]
    fn a_synchronized_replace_and_remove() {
        let dir = std::env::temp_dir().join(format!("ferrite-replace-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("vol.cckd.flags");
        replace(&path, b"first", true).unwrap();
        replace(&path, b"second", true).unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"second");
        let mut new = path.as_os_str().to_owned();
        new.push(".new");
        assert!(!PathBuf::from(new).exists());
        std::fs::remove_file(&path).unwrap();
        sync_directory(&path).unwrap();
        let _ = std::fs::remove_dir_all(dir);
    }
}
