//! The CE and SA tracks that lie beyond the image (D219, N125): the
//! cylinders of the Seek's chart ([3880] p. 4-6) that a drive always has
//! and an image file has no place for. A program on the 3880 reaches them
//! with Set File Mask bit 5, or with feature 3005 under authorization '10'
//! (D203, D204), as ICKDSF's INSPECT PRESERVE does for its backup
//! location: the recovery and the preserve track on "the CE cylinder of
//! the volume, if there is a uniquely addressable CE cylinder", else the
//! SA cylinder (GC35-0033-32 topic 2.9.9). The tracks it writes there are
//! kept in a file beside the image, the tracks file,
//! `<image file>.ferrite.tracks`, written by the drive alone:
//!
//! - 16 bytes: `FERRITE TRACKS` in ASCII, and the version, 1, in two
//!   bytes;
//! - then each track written: its cylinder and its head (two bytes each),
//!   the length of its image (four bytes), and the image: the home address
//!   and the records in the image's own track format, up to and including
//!   the end-of-track marker. The numbers are big-endian; the tracks are
//!   in the order of their cylinder and head.
//!
//! A track never written reads as `ferrite dasd init` formats one: the
//! home address and a standard R0 (N125). Each layer of shadow files has
//! its own tracks file: a write goes to the file of the layer written, a
//! read takes the track from the highest layer that has it. No command
//! returns a track to the state of one never written, so nothing below
//! needs hiding (unlike D199 A1's empty sidecar, which hides the flags
//! below it, since a set of flags must be able to shrink).

use std::collections::BTreeMap;
use std::ops::RangeInclusive;
use std::path::{Path, PathBuf};

use ferrite_media::ckd::Track;

/// The version of the tracks file.
pub const VERSION: u16 = 1;

/// The first 14 bytes of a tracks file.
const MAGIC: &[u8; 14] = b"FERRITE TRACKS";

/// The tracks file of an image file: its name with `.ferrite.tracks`
/// appended.
pub fn tracks_of(image: &Path) -> PathBuf {
    let mut name = image.as_os_str().to_owned();
    name.push(".ferrite.tracks");
    PathBuf::from(name)
}

/// The CE and the SA cylinders of a device type on the 3880, by the
/// Seek's chart ([3880] p. 4-6, read from the page image; D204), by its
/// geometry's name. Some lie beyond every image: the 3350's 1,024 and
/// 1,025, and X'FFFD' (-3), the SA cylinder of the 3380 A, D and J.
pub fn cylinders(name: &str) -> Option<(RangeInclusive<u16>, RangeInclusive<u16>)> {
    Some(match name {
        "3340-35" => (349..=349, 350..=350),
        "3340-70" | "3340-70F" => (698..=699, 700..=700),
        // The 3344's, the image's cylinders 698-703 (D207).
        "3344" | "3344-B2F" => (2800..=2804, 2805..=2805),
        "3350" => (1024..=1024, 1025..=1025),
        "3375" => (960..=960, 961..=961),
        "3380" | "3380-D" | "3380-J" => (886..=886, 0xFFFD..=0xFFFD),
        "3380-E" => (1771..=1771, 1780..=1781),
        "3380-K" => (2658..=2658, 2667..=2669),
        _ => return None,
    })
}

/// Whether `cylinder` is a CE or SA cylinder of the device type `name`.
pub fn on_chart(name: &str, cylinder: u16) -> bool {
    cylinders(name).is_some_and(|(ce, sa)| ce.contains(&cylinder) || sa.contains(&cylinder))
}

/// Whether `cylinder` is a CE or SA cylinder of any drive whose images
/// have type `image_type`: for the checks of `ferrite dasd`, which know
/// an image's type and size but not the model a run makes of it.
pub fn on_chart_of_type(image_type: u8, cylinder: u16) -> bool {
    let names: &[&str] = match image_type {
        0x40 => &["3340-35", "3340-70", "3344"],
        0x50 => &["3350"],
        0x75 => &["3375"],
        0x80 => &["3380", "3380-E", "3380-K"],
        _ => &[],
    };
    names.iter().any(|name| on_chart(name, cylinder))
}

/// The track images of a tracks file, by cylinder and head.
pub type Images = BTreeMap<(u16, u16), Vec<u8>>;

/// A tracks file read back: a heading other than Ferrite's, a version
/// other than 1, a track cut short, a track named twice and a track image
/// that does not parse are refused. The checks against the drive's chart
/// are the drive's own ([`super::Dasd::with_chart`]).
pub fn parse(bytes: &[u8]) -> Result<Images, String> {
    if bytes.len() < 16 || &bytes[..14] != MAGIC {
        return Err("not a tracks file of Ferrite".into());
    }
    let version = u16::from_be_bytes([bytes[14], bytes[15]]);
    if version != VERSION {
        return Err(format!("version {version} (Ferrite knows {VERSION})"));
    }
    let mut images = Images::new();
    let mut at = 16;
    while at < bytes.len() {
        let Some(head) = bytes.get(at..at + 8) else {
            return Err(format!("a track cut short at byte {at}"));
        };
        let cylinder = u16::from_be_bytes([head[0], head[1]]);
        let track = u16::from_be_bytes([head[2], head[3]]);
        let length = u32::from_be_bytes([head[4], head[5], head[6], head[7]]) as usize;
        let Some(image) = bytes.get(at + 8..at + 8 + length) else {
            return Err(format!(
                "cylinder {cylinder} head {track}: the track is cut short"
            ));
        };
        if let Err(e) = Track::parse(image) {
            return Err(format!("cylinder {cylinder} head {track}: {e}"));
        }
        if images.insert((cylinder, track), image.to_vec()).is_some() {
            return Err(format!("cylinder {cylinder} head {track} is named twice"));
        }
        at += 8 + length;
    }
    Ok(images)
}

/// The tracks file of `images`.
pub fn to_bytes(images: &Images) -> Vec<u8> {
    let mut b = Vec::with_capacity(16 + images.values().map(|i| 8 + i.len()).sum::<usize>());
    b.extend_from_slice(MAGIC);
    b.extend_from_slice(&VERSION.to_be_bytes());
    for (&(cylinder, head), image) in images {
        b.extend_from_slice(&cylinder.to_be_bytes());
        b.extend_from_slice(&head.to_be_bytes());
        b.extend_from_slice(&(image.len() as u32).to_be_bytes());
        b.extend_from_slice(image);
    }
    b
}

/// A track image as the tracks file keeps it: the image's track format
/// up to and including the end-of-track marker, without the rest of the
/// track's size.
pub fn trimmed(image: &[u8]) -> &[u8] {
    match Track::parse(image) {
        Ok(t) => {
            let used = 5
                + t.records
                    .iter()
                    .map(|r| 8 + r.key.len() + r.data.len())
                    .sum::<usize>()
                + 8;
            &image[..used.min(image.len())]
        }
        Err(_) => image,
    }
}

/// Where a drive keeps its tracks file: beside the file its writes go to.
#[derive(Clone, Debug)]
pub struct Store {
    /// The tracks file written.
    pub path: PathBuf,
    /// Whether the file is synchronized with the host's disk, as the
    /// image's `fsync` is set.
    pub fsync: bool,
}

impl Store {
    /// Writes `images` to the tracks file: a new file renamed over it, so
    /// that a run that ends while it is written leaves the file as it was.
    pub fn save(&self, images: &Images) -> std::io::Result<()> {
        super::medium::replace(&self.path, &to_bytes(images), self.fsync)
    }
}

/// The CE and SA tracks of a drive beyond its image: those its tracks
/// files hold, and where it writes them (none for a read-only drive or
/// another CPC's).
#[derive(Clone, Debug, Default)]
pub struct Chart {
    /// The tracks of the lower layers, each from the highest layer that
    /// has it.
    lower: Images,
    /// The tracks of the layer written, as its file holds them and as the
    /// drive wrote them since.
    own: Images,
    /// The files read, with their tracks, for the messages of the checks.
    read: Vec<(PathBuf, Vec<(u16, u16)>)>,
    store: Option<Store>,
    /// Tracks were written that the file does not hold yet.
    changed: bool,
}

impl Chart {
    /// A drive's chart tracks: those of the lower layers, from the base
    /// up (a higher layer's track replaces a lower one's), those of the
    /// layer written, the files read, and the tracks file it writes.
    pub fn new(
        lower: Vec<(PathBuf, Images)>,
        own: Option<(PathBuf, Images)>,
        store: Option<Store>,
    ) -> Self {
        let mut chart = Self {
            store,
            ..Self::default()
        };
        for (path, images) in lower {
            chart.read.push((path, images.keys().copied().collect()));
            chart.lower.extend(images);
        }
        if let Some((path, images)) = own {
            chart.read.push((path, images.keys().copied().collect()));
            chart.own = images;
        }
        chart
    }

    /// The image of the track at `cylinder`, `head`, if a layer has it.
    pub fn get(&self, cylinder: u16, head: u16) -> Option<&[u8]> {
        self.own
            .get(&(cylinder, head))
            .or_else(|| self.lower.get(&(cylinder, head)))
            .map(Vec::as_slice)
    }

    /// Writes the track at `cylinder`, `head` to the layer written; the
    /// file takes it at [`Self::save`].
    pub fn put(&mut self, cylinder: u16, head: u16, image: &[u8]) {
        let image = trimmed(image);
        if self.own.get(&(cylinder, head)).map(Vec::as_slice) != Some(image) {
            self.own.insert((cylinder, head), image.to_vec());
            self.changed = true;
        }
    }

    /// Whether tracks were written that the file does not hold yet.
    pub fn changed(&self) -> bool {
        self.changed
    }

    /// Writes the tracks written to the tracks file, if any were; they
    /// are kept and written again at the next save if it fails.
    pub fn save(&mut self) -> std::io::Result<()> {
        if !self.changed {
            return Ok(());
        }
        if let Some(store) = &self.store {
            store.save(&self.own)?;
        }
        self.changed = false;
        Ok(())
    }

    /// The tracks file the drive writes, if it writes one.
    pub fn store(&self) -> Option<&Store> {
        self.store.as_ref()
    }

    /// The files read and their tracks.
    pub fn files(&self) -> &[(PathBuf, Vec<(u16, u16)>)] {
        &self.read
    }

    /// The tracks the layers hold, by cylinder and head.
    pub fn tracks(&self) -> impl Iterator<Item = (u16, u16)> + '_ {
        self.own
            .keys()
            .chain(self.lower.keys().filter(|k| !self.own.contains_key(k)))
            .copied()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn image(cylinder: u16, head: u16, data: &[u8]) -> Vec<u8> {
        let mut t = Track::empty(cylinder, head);
        t.records.push(ferrite_media::ckd::Record {
            overflow: false,
            cylinder,
            head,
            record: 1,
            key: Vec::new(),
            data: data.to_vec(),
        });
        t.to_bytes(1000).unwrap()
    }

    #[test]
    fn the_file_round_trips_trimmed() {
        let mut images = Images::new();
        images.insert((886, 13), trimmed(&image(886, 13, b"AB")).to_vec());
        images.insert((0xFFFD, 11), trimmed(&image(0xFFFD, 11, b"")).to_vec());
        let bytes = to_bytes(&images);
        assert_eq!(&bytes[..16], b"FERRITE TRACKS\x00\x01");
        // In the order of cylinder and head: 886 before X'FFFD'.
        assert_eq!(&bytes[16..20], &[0x03, 0x76, 0x00, 0x0D]);
        // HA, R0 (8 + 8), R1 (8 + 2), end of track.
        assert_eq!(
            u32::from_be_bytes(bytes[20..24].try_into().unwrap()),
            5 + 16 + 10 + 8
        );
        assert_eq!(parse(&bytes), Ok(images));
        assert_eq!(parse(&bytes[..16]), Ok(Images::new()));
    }

    #[test]
    fn a_file_ferrite_cannot_read_is_refused() {
        let mut images = Images::new();
        images.insert((886, 13), trimmed(&image(886, 13, b"AB")).to_vec());
        let good = to_bytes(&images);
        let mut version = good.clone();
        version[15] = 2;
        let mut twice = good.clone();
        twice.extend_from_slice(&good[16..]);
        let mut bad_track = good.clone();
        bad_track[24] = 1;
        let cases: [(&[u8], &str); 6] = [
            (b"FERRITE", "not a tracks file"),
            (b"FERRITE SIDECAR\x01", "not a tracks file"),
            (&version, "version 2"),
            (&good[..good.len() - 1], "cut short"),
            (&twice, "named twice"),
            (&bad_track, "cylinder 886 head 13: invalid track header"),
        ];
        for (bytes, says) in cases {
            let e = parse(bytes).unwrap_err();
            assert!(e.contains(says), "{says}: {e}");
        }
    }

    #[test]
    fn the_layer_written_and_the_layers_below() {
        let dir = std::env::temp_dir().join(format!("ferrite-chart-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = tracks_of(&dir.join("3380.cckd.1"));
        assert_eq!(path, dir.join("3380.cckd.1.ferrite.tracks"));
        let base: Images = [((886, 13), image(886, 13, b"BASE"))].into();
        let shadow: Images = [
            ((886, 13), image(886, 13, b"SHADOW")),
            ((886, 14), image(886, 14, b"LOW")),
        ]
        .into();
        let mut chart = Chart::new(
            vec![
                (dir.join("3380.cckd.ferrite.tracks"), base),
                (dir.join("3380.cckd.0.ferrite.tracks"), shadow.clone()),
            ],
            None,
            Some(Store {
                path: path.clone(),
                fsync: true,
            }),
        );
        // The highest layer's track.
        assert_eq!(
            chart.get(886, 13),
            Some(image(886, 13, b"SHADOW").as_slice())
        );
        assert_eq!(chart.get(886, 0), None);
        assert!(!chart.changed());
        chart.save().unwrap();
        assert!(!path.exists());
        // A write goes to the layer written; the file holds its tracks
        // alone.
        chart.put(886, 14, &image(886, 14, b"OWN"));
        assert!(chart.changed());
        chart.put(886, 14, &image(886, 14, b"OWN"));
        assert_eq!(chart.get(886, 14), Some(trimmed(&image(886, 14, b"OWN"))));
        chart.save().unwrap();
        assert!(!chart.changed());
        let read = parse(&std::fs::read(&path).unwrap()).unwrap();
        assert_eq!(read.keys().collect::<Vec<_>>(), [&(886, 14)]);
        assert!(!dir.join("3380.cckd.1.ferrite.tracks.new").exists());
        assert_eq!(chart.tracks().collect::<Vec<_>>(), [(886, 14), (886, 13)]);
        assert_eq!(chart.files().len(), 2);
        // A file that cannot be written: the tracks are kept, and written
        // at the next save.
        std::fs::remove_dir_all(&dir).unwrap();
        chart.put(886, 13, &image(886, 13, b"LATER"));
        assert!(chart.save().is_err());
        assert!(chart.changed());
        std::fs::create_dir_all(&dir).unwrap();
        chart.save().unwrap();
        let read = parse(&std::fs::read(&path).unwrap()).unwrap();
        assert_eq!(read.len(), 2);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
