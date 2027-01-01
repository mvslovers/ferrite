//! `ferrite dasd` (D46): tools for CKD images, as Hercules' `dasdinit`,
//! `dasdcopy` and `cckdcdsk` are for its images.
//!
//! - `init` writes a new volume: every track with its home address and a
//!   standard R0 and, unless `--raw`, the volume label and an empty VTOC
//!   as OS/VS data management finds them (GC26-3875-1 App. A; GC28-0709-1
//!   pp. 375-384; GC35-0033-6 pp. 52-58, 92-94; GC28-3830-4 pp. 148-152):
//!   on cylinder 0, head 0 the records IPL1, IPL2 and VOL1, and from head
//!   1 on the VTOC, a format-4 DSCB, a format-5 DSCB with the free space,
//!   and format-0 DSCBs.
//! - `copy` copies a volume track by track into a new image, in another
//!   format or compression.
//! - `check` reads every track of an image and the label and VTOC of the
//!   volume, if it has them, and reports what is wrong.
//!
//! Model choices, where the manuals are silent: R1 of a volume without an
//! IPL program is a disabled-wait PSW in BC mode (00020000 00000000) with
//! a no-operation command that ends the IPL, R2 144 zero bytes; the owner
//! field of VOL1 is left blank; DS4IDFMT is C'4', DS5KEYID X'05050505' and
//! DS5FMTID C'5'; DS4HPCHR of an empty VTOC is the address of the
//! format-4 DSCB; the VTOC extent is of type X'01'. A volume of the
//! device's full size has the device's alternate cylinders at its end,
//! and DS4DEVSZ counts them (GC35-0033-6 p. 157); a volume of another size
//! has none, and DS4DEVSZ its cylinders. DS4DEVDB, the directory blocks a
//! track, is worked out by the capacity formula, as DS4DEVDT is (whose
//! values GC28-3830-4 p. 152 prints).
//!
//! FBA volumes (D140, D142): the 3370's and the 0671's, plain images or
//! CFBA. `init` writes
//! zeros and, unless `--raw`, the volume label in block 1 (N56); `copy`
//! copies the blocks, group by group, and `check` reads every block and
//! the label. A file that is neither a CKD image nor a CFBA image, and is
//! whole blocks of 512 bytes, is taken for a plain FBA image, as an FBA
//! image has no header. A plain image does not tell its device: `copy`
//! makes a CFBA image of it a 3370's.
//!
//! Each tool takes a typed request, [`InitRequest`], [`CopyRequest`] and
//! [`CheckRequest`], and reports its lines to the caller ([`Report`]), so
//! that the Support Element runs them as jobs (D231): `ferrite dasd`
//! parses its arguments into the requests and prints the lines.

use std::fs::{File, OpenOptions};
use std::io::{Read, Seek, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::{Arc, OnceLock};

use ferrite_devices::dasd::chart;
use ferrite_devices::dasd::medium::{self, Flags, Kind};
use ferrite_devices::dasd::{
    Geometry, IBM_2314, IBM_3330, IBM_3330_11, IBM_3340_35, IBM_3340_70, IBM_3344, IBM_3350,
    IBM_3375, IBM_3380, IBM_3380_D, IBM_3380_E, IBM_3380_J, IBM_3380_K, IBM_3390, IBM_3390_2,
    IBM_3390_3, IBM_3390_9, MODELS_3340, MODELS_3344, MODELS_3380, MODELS_3390, model_of,
};
use ferrite_devices::fba::Model;
use ferrite_media::ckd::{CkdImage, Compression, Format, Fsync, Header, Record, SyncFile, Track};
use ferrite_media::ebcdic;
use ferrite_media::fba::{self, BLOCK, FbaImage, GROUP_BLOCKS};
use ferrite_media::lock::{self, Lock, LockError};

/// The files that belong to an image or shadow file, beside it: its
/// sidecar, `<file>.ferrite.toml`, with its home address flags (D199 Q1),
/// and its tracks file, `<file>.ferrite.tracks`, with its CE and SA
/// tracks beyond the image (D219). `init` and `copy` refuse a target that
/// has either (D199 N1), and the SE's media library removes them with
/// their file, at a delete and at an upload over it (D231).
pub fn companions(path: &Path) -> [PathBuf; 2] {
    [medium::sidecar_of(path), chart::tracks_of(path)]
}

/// The usage of `ferrite dasd`.
pub const USAGE: &str = "\
usage: ferrite dasd init <file> <type> [<cylinders>|<blocks>] [--volser <volser>] [--vtoc <tracks>]
                         [--raw] [--format ckd|cckd|cckd64|fba|cfba] [--compress zlib|bzip2|none]
       ferrite dasd copy <from> <to> [--shadow <template>] [--format ckd|cckd|cckd64|fba|cfba]
                         [--compress zlib|bzip2|none]
       ferrite dasd check <file> [--shadow <template>] [--repair]
types: 2314, 3330, 3330-11, 3340-35, 3340-70, 3350, 3375, 3380, 3380-D, 3380-E, 3380-J, 3380-K, 3390, 3390-2, 3390-3, 3390-9
       (and Hercules' names 3340, 3340-1, 3340-2, 3380-1, 3380-2, 3380-3 and 3390-1 for the 3340-35,
       3340-35, 3340-70, 3380, 3380-E, 3380-K and 3390);
       FBA, in blocks: 3370 (the A1), 3370-A1, 3370-A2, 3370-B1, 3370-B2
       (and Hercules' names 3370-1 and 3370-2 for the A1 and the A2);
       0671, 0671-04, 0671-08 (and Hercules' 0671-1 for the 0671);
       9332 (the -400), 9332-400, 9332-600, 9335 (and 9335-1), 9336 (the -10), 9336-10, 9336-20
       (and Hercules' 9336-25 for the -20); 3310 (and 3310-1)";

/// A device type of CKD volumes.
#[derive(Clone, Copy, Debug)]
pub struct DeviceType {
    /// The geometry of the device.
    pub geometry: Geometry,
    /// The bytes of a track in a Hercules image of the device, as the
    /// images its utilities write have them.
    pub track_image: u32,
    /// The alternate cylinders of the device, after the primary ones.
    pub alternates: u16,
    /// Words 2 to 4 of DEVTYPE (GC28-3830-4 pp. 106-109), the fields
    /// DS4DEVSZ to DS4DEVTL of the format-4 DSCB.
    pub devtype: [u8; 12],
}

/// The device types `init` knows.
pub fn device_type(name: &str) -> Option<DeviceType> {
    // A model of the 3380 or the 3390 (D131): the family's words with the
    // model's full size in DS4DEVSZ and its alternate cylinders, as the
    // manual's tables give them ([3990] Tables 159, 162).
    let model = |family: &str, geometry: Geometry| -> Option<DeviceType> {
        let mut t = device_type(family)?;
        t.devtype[0..2].copy_from_slice(&geometry.cylinders.to_be_bytes());
        let primary = u16::from_be_bytes(geometry.characteristics?[12..14].try_into().ok()?);
        t.alternates = geometry.cylinders - primary;
        t.geometry = geometry;
        Some(t)
    };
    let hex = |s: &str| -> [u8; 12] {
        let mut b = [0u8; 12];
        for (i, byte) in b.iter_mut().enumerate() {
            *byte = u8::from_str_radix(&s[2 * i..2 * i + 2], 16).unwrap_or(0);
        }
        b
    };
    Some(match name {
        // DEVTYPE as in the format-4 DSCB of MVS/CE's SORTW1; Hercules
        // images of the 2314 have tracks of 7,680 bytes.
        "2314" => DeviceType {
            geometry: IBM_2314,
            track_image: 7_680,
            alternates: 3,
            devtype: hex("00CB00141C7E922D2D010216"),
        },
        "3330" => DeviceType {
            geometry: IBM_3330,
            track_image: 13_312,
            alternates: 7,
            devtype: hex("019B0013336DBFBF38000200"),
        },
        "3330-11" => DeviceType {
            geometry: IBM_3330_11,
            track_image: 13_312,
            alternates: 7,
            devtype: hex("032F0013336DBFBF38000200"),
        },
        // The 3340 (D132): DEVTYPE of the 35 as GC28-3830-4 p. 109 prints
        // it; that row's DEVTAB for the 70 is the 3350's, a misprint
        // against its own maximum block of 8,368, and the 70's words are
        // those MVS 3.8 wrote on TK4-'s page volumes (the 35's with 698
        // cylinders and X'01' in word 4 byte 1). Hercules names the
        // modules 3340-1 and 3340-2.
        "3340-35" | "3340" | "3340-1" => DeviceType {
            geometry: IBM_3340_35,
            track_image: 8_704,
            alternates: 1,
            devtype: hex("015D000C2157F2F24B000200"),
        },
        "3340-70" | "3340-2" => DeviceType {
            geometry: IBM_3340_70,
            track_image: 8_704,
            alternates: 2,
            devtype: hex("02BA000C2157F2F24B010200"),
        },
        "3350" => DeviceType {
            geometry: IBM_3350,
            track_image: 19_456,
            alternates: 5,
            devtype: hex("0230001E4B36010B52080200"),
        },
        // The 3375 (D134): DEVTYPE as GC28-3830-4 p. 109 prints it, but for
        // DS4DEVSZ, which counts the alternate cylinder here (960) where
        // the book prints the 959 data cylinders; TK4-'s volumes have 960
        // too, with other device fields than the book's.
        "3375" => DeviceType {
            geometry: IBM_3375,
            track_image: 35_840,
            alternates: 1,
            devtype: hex("03C0000C8CA000E0201000BF"),
        },
        "3380" | "3380-1" => DeviceType {
            geometry: IBM_3380,
            track_image: 47_616,
            alternates: 1,
            devtype: hex("0376000FBB6001002010010B"),
        },
        // The other models of the 3380 (D131): the A's words but for their
        // cylinders; Hercules names the E and the K 3380-2 and 3380-3.
        "3380-D" => model("3380", IBM_3380_D)?,
        "3380-J" => model("3380", IBM_3380_J)?,
        "3380-E" | "3380-2" => model("3380", IBM_3380_E)?,
        "3380-K" | "3380-3" => model("3380", IBM_3380_K)?,
        // No manual prints DEVTYPE of the 3390 (SC26-4674-0 p. 36: it
        // "does not return sufficient information"). Derived, a model
        // choice: one alternate cylinder, the track length of 1,729 cells
        // of 34 bytes (58,786, p. 22), and the fields of a modulo device
        // read as for the 3380 (GC28-3830-4 pp. 106, 107; count overhead
        // 256, modulo 32, key and data overhead 267): a record takes 10
        // cells and an area of L bytes 9 + ⌈(L + 12) / 34⌉ cells while L
        // is below 226, that is a count overhead of 340, modulo 34 and an
        // area overhead of 351 bytes.
        "3390" | "3390-1" => DeviceType {
            geometry: IBM_3390,
            track_image: 56_832,
            alternates: 1,
            devtype: hex("045A000FE5A201542210015F"),
        },
        "3390-2" => model("3390", IBM_3390_2)?,
        "3390-3" => model("3390", IBM_3390_3)?,
        "3390-9" => model("3390", IBM_3390_9)?,
        _ => return None,
    })
}

/// The device type of an image's header, by its type byte and cylinders.
fn type_of(header: &Header, cylinders: u32) -> Option<DeviceType> {
    match header.device_type {
        0x14 => device_type("2314"),
        0x30 if cylinders > u32::from(IBM_3330.cylinders) => device_type("3330-11"),
        0x30 => device_type("3330"),
        // Beyond any 3340, a 3344's logical volume with its CE and SA
        // cylinders: a 3340-70's tracks (D207).
        0x40 if model_of(&MODELS_3340, None, cylinders).is_err() => {
            model_of(&MODELS_3344, None, cylinders).ok()?;
            device_type("3340-70")
        }
        0x40 => device_type(model_of(&MODELS_3340, None, cylinders).ok()?.geometry.name),
        0x50 => device_type("3350"),
        0x75 => device_type("3375"),
        // The model by the image's size (D131).
        0x80 => device_type(model_of(&MODELS_3380, None, cylinders).ok()?.geometry.name),
        0x90 => device_type(model_of(&MODELS_3390, None, cylinders).ok()?.geometry.name),
        _ => None,
    }
}

/// What `init` writes besides empty tracks.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Label {
    /// The volume serial, up to six characters.
    pub volser: String,
    /// The tracks of the VTOC, from cylinder 0, head 1.
    pub vtoc_tracks: u16,
}

/// Tracks by their cylinder and head.
pub type Tracks = Vec<((u16, u16), Track)>;

/// Arguments in order, and options by name with their values.
type Arguments<'a> = (Vec<&'a str>, Vec<(&'a str, Option<&'a str>)>);

const DSCB_KEY: u32 = 44;
const DSCB_DATA: u32 = 96;

fn record(c: u16, h: u16, r: u8, key: &[u8], data: Vec<u8>) -> Record {
    Record {
        overflow: false,
        cylinder: c,
        head: h,
        record: r,
        key: key.to_vec(),
        data,
    }
}

/// CCHHR.
fn cchhr(c: u16, h: u16, r: u8) -> [u8; 5] {
    let [c0, c1] = c.to_be_bytes();
    let [h0, h1] = h.to_be_bytes();
    [c0, c1, h0, h1, r]
}

/// A free extent of a format-5 DSCB (SY26-3828-2 p. 151): the relative
/// track, the full cylinders and the tracks more.
fn extent(track: u32, tracks: u32, heads: u32) -> [u8; 5] {
    let [t0, t1] = (track as u16).to_be_bytes();
    let [c0, c1] = ((tracks / heads) as u16).to_be_bytes();
    [t0, t1, c0, c1, (tracks % heads) as u8]
}

/// A volume serial in upper case: one to six letters, digits, @, # or $.
pub fn volume_serial(volser: &str) -> Result<String, String> {
    let upper = volser.to_ascii_uppercase();
    if upper.is_empty()
        || upper.len() > 6
        || !upper
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "@#$".contains(c))
    {
        return Err(format!(
            "volume serial {volser:?}: one to six letters, digits, @, # or $"
        ));
    }
    Ok(upper)
}

/// The tracks of the label and the VTOC of a new volume of `cylinders`
/// cylinders, with their cylinder and head.
pub fn label_tracks(t: &DeviceType, cylinders: u16, label: &Label) -> Result<Tracks, String> {
    let g = &t.geometry;
    let heads = g.heads;
    let volser = volume_serial(&label.volser)?;
    let full = cylinders == g.cylinders;
    let alternates = if full { t.alternates } else { 0 };
    let primary = u32::from(cylinders - alternates) * u32::from(heads);
    let vtoc = u32::from(label.vtoc_tracks);
    if vtoc == 0 || 1 + vtoc > primary {
        return Err(format!(
            "a VTOC of {vtoc} tracks does not fit on {cylinders} cylinders"
        ));
    }
    let at = |track: u32| {
        (
            (track / u32::from(heads)) as u16,
            (track % u32::from(heads)) as u16,
        )
    };
    let per_track = g.records_per_track(DSCB_KEY, DSCB_DATA);
    let dscbs = per_track * vtoc;
    let (first, last) = (at(1), at(vtoc));
    let f4_address = cchhr(first.0, first.1, 1);

    // Cylinder 0, head 0: IPL1, IPL2, VOL1.
    let key = |s: &str| ebcdic::encode(s);
    let mut ipl1 = vec![0u8; 24];
    ipl1[..8].copy_from_slice(&[0x00, 0x02, 0, 0, 0, 0, 0, 0]);
    ipl1[8..16].copy_from_slice(&[0x03, 0, 0, 0, 0, 0, 0, 1]);
    let mut vol1 = vec![0x40u8; 80];
    vol1[..4].copy_from_slice(&key("VOL1"));
    vol1[4..4 + volser.len()].copy_from_slice(&key(&volser));
    vol1[10] = ebcdic::encode("0")[0];
    vol1[11..16].copy_from_slice(&f4_address);
    let mut labels = Track::empty(0, 0);
    labels.records.extend([
        record(0, 0, 1, &key("IPL1"), ipl1),
        record(0, 0, 2, &key("IPL2"), vec![0; 144]),
        record(0, 0, 3, &key("VOL1"), vol1),
    ]);

    // The format-4 DSCB.
    let mut f4 = vec![0u8; DSCB_DATA as usize];
    f4[0] = ebcdic::encode("4")[0];
    f4[1..6].copy_from_slice(&f4_address);
    f4[6..8].copy_from_slice(&((dscbs - 2) as u16).to_be_bytes());
    if alternates > 0 {
        f4[8..12].copy_from_slice(&cchhr(cylinders - alternates, 0, 0)[..4]);
        f4[12..14].copy_from_slice(&(alternates * heads).to_be_bytes());
    }
    f4[15] = 1;
    f4[18..30].copy_from_slice(&t.devtype);
    if !full {
        f4[18..20].copy_from_slice(&cylinders.to_be_bytes());
    }
    f4[30] = per_track as u8;
    f4[31] = g.records_per_track(8, 256) as u8;
    f4[61] = 0x01;
    f4[63..67].copy_from_slice(&cchhr(first.0, first.1, 0)[..4]);
    f4[67..71].copy_from_slice(&cchhr(last.0, last.1, 0)[..4]);

    // The format-5 DSCB: the free space after the VTOC.
    let mut f5_key = vec![0u8; DSCB_KEY as usize];
    f5_key[..4].copy_from_slice(&[0x05; 4]);
    let free = primary - 1 - vtoc;
    if free > 0 {
        f5_key[4..9].copy_from_slice(&extent(1 + vtoc, free, u32::from(heads)));
    }
    let mut f5 = vec![0u8; DSCB_DATA as usize];
    f5[0] = ebcdic::encode("5")[0];

    let mut tracks = vec![((0, 0), labels)];
    for n in 0..vtoc {
        let (c, h) = at(1 + n);
        let mut track = Track::empty(c, h);
        for r in 1..=per_track as u8 {
            let (k, d) = match (n, r) {
                (0, 1) => (vec![0x04; DSCB_KEY as usize], f4.clone()),
                (0, 2) => (f5_key.clone(), f5.clone()),
                _ => (vec![0; DSCB_KEY as usize], vec![0; DSCB_DATA as usize]),
            };
            track.records.push(record(c, h, r, &k, d));
        }
        tracks.push(((c, h), track));
    }
    Ok(tracks)
}

/// The format of a new image, `--format`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ImageFormat {
    /// A plain CKD image.
    Ckd,
    /// A compressed CKD image (CCKD).
    Cckd,
    /// A compressed CKD image with 64-bit offsets (CCKD64).
    Cckd64,
    /// A plain FBA image.
    Fba,
    /// A compressed FBA image (CFBA).
    Cfba,
}

impl ImageFormat {
    /// The format of its name, as `--format` takes it.
    pub fn parse(name: &str) -> Option<Self> {
        Some(match name {
            "ckd" => Self::Ckd,
            "cckd" => Self::Cckd,
            "cckd64" => Self::Cckd64,
            "fba" => Self::Fba,
            "cfba" => Self::Cfba,
            _ => return None,
        })
    }

    /// Its name, as `--format` takes it.
    pub fn name(self) -> &'static str {
        match self {
            Self::Ckd => "ckd",
            Self::Cckd => "cckd",
            Self::Cckd64 => "cckd64",
            Self::Fba => "fba",
            Self::Cfba => "cfba",
        }
    }
}

/// The format and compression of a new CKD image: CCKD and zlib unless
/// asked otherwise.
fn output(
    format: Option<ImageFormat>,
    compress: Option<Compression>,
) -> Result<(Format, Compression), String> {
    let format = match format.unwrap_or(ImageFormat::Cckd) {
        ImageFormat::Ckd => Format::Plain,
        ImageFormat::Cckd => Format::Compressed,
        ImageFormat::Cckd64 => Format::Compressed64,
        f => return Err(format!("format {:?}: ckd, cckd or cckd64", f.name())),
    };
    Ok((format, compress.unwrap_or(Compression::Zlib)))
}

/// The compression of its name, as `--compress` takes it.
pub fn compression(name: &str) -> Result<Compression, String> {
    Ok(match name {
        "zlib" => Compression::Zlib,
        "bzip2" => Compression::Bzip2,
        "none" => Compression::None,
        c => return Err(format!("compression {c:?}: zlib, bzip2 or none")),
    })
}

/// The format of a new FBA image: plain (none) or CFBA with its
/// compression, CFBA and zlib unless asked otherwise.
fn fba_output(
    format: Option<ImageFormat>,
    compress: Option<Compression>,
) -> Result<Option<Compression>, String> {
    match format.unwrap_or(ImageFormat::Cfba) {
        ImageFormat::Fba => Ok(None),
        ImageFormat::Cfba => Ok(Some(compress.unwrap_or(Compression::Zlib))),
        f => Err(format!(
            "format {:?}: fba or cfba for an FBA volume",
            f.name()
        )),
    }
}

/// A new image file with the tracks `track` gives, on the host's disk
/// when this ends.
fn write_image(
    path: &Path,
    header: Header,
    cylinders: u16,
    format: (Format, Compression),
    track: impl FnMut(u16, u16) -> Result<Option<Vec<u8>>, String>,
) -> Result<(), String> {
    let (file, sync) = new_file(path)?;
    let failed = |e: std::io::Error| format!("{}: {e}", path.display());
    fill_ckd(file, sync, header, cylinders, format, track, failed)?;
    sync_name(path)
}

/// Writes a new CKD image into `file`: the tracks `track` gives, empty
/// tracks for the others; compressed images keep empty tracks as null
/// tracks. The image is on the host's disk when this ends, by `sync`, and
/// a compressed one says that it is closed only once all else is there. If
/// it cannot be synchronized, that is an error, as the source of a copy may
/// be deleted next; the file has the whole image all the same, a compressed
/// one marked "opened".
fn fill_ckd<F: Read + Write + Seek>(
    file: F,
    sync: SyncFile,
    header: Header,
    cylinders: u16,
    (format, compression): (Format, Compression),
    mut track: impl FnMut(u16, u16) -> Result<Option<Vec<u8>>, String>,
    failed: impl Fn(std::io::Error) -> String,
) -> Result<(), String> {
    let size = header.track_size as usize;
    let heads = header.heads as u16;
    match format {
        Format::Plain => {
            let mut error = None;
            let image = CkdImage::create_with(file, header, cylinders, |c, h| match track(c, h) {
                Ok(Some(t)) => Ok(t),
                Ok(None) => Track::empty(c, h).to_bytes(size),
                Err(e) => {
                    error = Some(e);
                    Err(std::io::Error::other("track"))
                }
            });
            if let Some(e) = error {
                return Err(e);
            }
            image.map_err(&failed)?.into_inner().map_err(&failed)?;
            // Nothing is written after the creation, so that the image
            // itself has nothing to synchronize.
            sync().map_err(&failed)?;
        }
        _ => {
            let mut image = CkdImage::create_compressed(
                file,
                header,
                u32::from(cylinders),
                format,
                compression,
            )
            .map_err(&failed)?;
            image.set_fsync(Fsync::Never, sync);
            for c in 0..cylinders {
                for h in 0..heads {
                    if let Some(t) = track(c, h)? {
                        image.write_track(c, h, &t).map_err(&failed)?;
                    }
                }
            }
            image.into_inner().map_err(&failed)?;
        }
    }
    Ok(())
}

/// A new file for an image, locked exclusively at once, and what
/// synchronizes it with the host's disk, by a second handle of it; an
/// existing file is never taken.
fn new_file(path: &Path) -> Result<(File, SyncFile), String> {
    let failed = |e: std::io::Error| format!("{}: {e}", path.display());
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create_new(true)
        .open(path)
        .map_err(failed)?;
    let exclusive = Lock::Exclusive;
    lock::lock(&file, exclusive).map_err(|e| lock::message(path, exclusive, &e))?;
    let handle = file.try_clone().map_err(failed)?;
    let sync = move || {
        #[cfg(test)]
        tests::synced("file");
        handle.sync_data().map_err(|e| {
            std::io::Error::other(format!(
                "the new image is written, but cannot be synchronized with the host's \
                 disk: a failure of the host can damage it: {e}"
            ))
        })
    };
    Ok((file, Arc::new(sync)))
}

/// Synchronizes the name of a new image or directory, the entry in the
/// directory above it, with the host's disk. Where a directory cannot be
/// synchronized at all, as on some network file systems, or not be read,
/// the image itself is on the disk, and its name is left to the file
/// system.
pub fn sync_name(path: &Path) -> Result<(), String> {
    #[cfg(test)]
    tests::synced("name");
    use std::io::ErrorKind::{InvalidInput, PermissionDenied, Unsupported};
    match medium::sync_directory(path) {
        Err(e) if !matches!(e.kind(), InvalidInput | PermissionDenied | Unsupported) => {
            Err(format!(
                "{}: its directory cannot be synchronized with the host's disk: {e}",
                path.display()
            ))
        }
        _ => Ok(()),
    }
}

/// The model of an FBA device type of `init`: the 3370's (D140), the
/// 0671's (D142), the 9332's, 9335's, 9336's or 3310's (D146 Q8), by Hercules'
/// `dasdinit` names too.
pub fn fba_type(name: &str) -> Option<Model> {
    match name {
        "3370" | "3370-A1" | "3370-B1" | "3370-1" => Some(Model::A1),
        "3370-A2" | "3370-B2" | "3370-2" => Some(Model::A2),
        "0671" | "0671-1" => Some(Model::Ibm0671),
        "0671-04" => Some(Model::Ibm0671M04),
        "0671-08" => Some(Model::Ibm0671M08),
        "9332" | "9332-400" => Some(Model::Ibm9332M400),
        "9332-600" => Some(Model::Ibm9332M600),
        "9335" | "9335-1" => Some(Model::Ibm9335),
        "9336" | "9336-10" => Some(Model::Ibm9336M10),
        "9336-20" | "9336-25" => Some(Model::Ibm9336M20),
        // 126,016 blocks, where Hercules' `dasdinit` makes 125,664 (H207).
        "3310" | "3310-1" => Some(Model::Ibm3310),
        _ => None,
    }
}

/// `n` blocks, in words.
fn blocks(n: impl Into<u64>) -> String {
    match n.into() {
        1 => "1 block".to_string(),
        n => format!("{n} blocks"),
    }
}

/// The device type byte of a CFBA image of the 3370.
const IBM_3370_TYPE: u8 = 0x70;

/// The device of a CFBA image's device type byte, as `dasdinit -z` writes
/// it ([`Model::image_type`]): its largest model and its name.
fn fba_image_device(device_type: u8) -> Option<(Model, &'static str)> {
    match device_type {
        0x70 => Some((Model::A2, "a 3370")),
        0x71 => Some((Model::Ibm0671M04, "an 0671")),
        0x32 => Some((Model::Ibm9332M600, "a 9332")),
        0x35 => Some((Model::Ibm9335, "a 9335")),
        0x36 => Some((Model::Ibm9336M20, "a 9336")),
        0x10 => Some((Model::Ibm3310, "a 3310")),
        _ => None,
    }
}

/// Block 1 of a new FBA volume (N56): the label identifier VOL1 and the
/// volume serial, padded with blanks, in EBCDIC, the rest zeros.
pub fn fba_label(volser: &str) -> Result<[u8; BLOCK], String> {
    let volser = volume_serial(volser)?;
    let mut block = [0u8; BLOCK];
    block[..4].copy_from_slice(&ebcdic::encode("VOL1"));
    block[4..10].copy_from_slice(&ebcdic::encode(&format!("{volser:<6}")));
    Ok(block)
}

/// A new FBA image at `path` with the blocks `fill` gives, on the host's
/// disk when this ends.
fn write_fba(
    path: &Path,
    header: fba::Header,
    compression: Option<Compression>,
    fill: impl FnMut(u32, &mut [u8]) -> Result<(), String>,
) -> Result<(), String> {
    let (file, sync) = new_file(path)?;
    let failed = |e: std::io::Error| format!("{}: {e}", path.display());
    let image = match compression {
        None => {
            file.set_len(u64::from(header.blocks) * BLOCK as u64)
                .map_err(failed)?;
            FbaImage::open(file, 0, None).map_err(|e| format!("{}: {e}", path.display()))?
        }
        Some(c) => FbaImage::create_compressed(file, header, c).map_err(failed)?,
    };
    fill_fba(image, sync, fill, failed)?;
    sync_name(path)
}

/// Writes a new FBA image, plain or CFBA. `fill` gives the blocks of a
/// group from the block it is given on, into zeros; a group it leaves zeros
/// is not written, a null group of a CFBA image, zeros of a plain one. The
/// image is synchronized by `sync` as in [`fill_ckd`].
fn fill_fba<F: Read + Write + Seek>(
    mut image: FbaImage<F>,
    sync: SyncFile,
    mut fill: impl FnMut(u32, &mut [u8]) -> Result<(), String>,
    failed: impl Fn(std::io::Error) -> String,
) -> Result<(), String> {
    // The image's own error of a synchronization that failed is worded for
    // the disk of a run; here the error of `sync` says all.
    let unsynced = Arc::new(OnceLock::new());
    let first = Arc::clone(&unsynced);
    image.set_sync(Arc::new(move || {
        sync().inspect_err(|e| {
            let _ = first.set(e.to_string());
        })
    }));
    let blocks = image.blocks();
    let mut buf = Vec::new();
    for first in (0..blocks).step_by(GROUP_BLOCKS as usize) {
        let n = GROUP_BLOCKS.min(blocks - first) as usize;
        buf.clear();
        buf.resize(n * BLOCK, 0);
        fill(first, &mut buf)?;
        if buf.iter().any(|&b| b != 0) {
            image.write(first, &buf).map_err(&failed)?;
        }
    }
    image.close().map_err(|e| match unsynced.get() {
        Some(e) => failed(std::io::Error::other(e.clone())),
        None => failed(e),
    })
}

/// `init` of an FBA volume of `model` (D140, D142, D146): the model's
/// blocks or `req.size` of them.
fn init_fba(req: &InitRequest, model: Model, out: Report) -> Result<(), String> {
    let path = &req.path;
    if req.vtoc.is_some() {
        return Err(format!(
            "init: --vtoc is for a CKD volume, not for a {}",
            req.device
        ));
    }
    let blocks = match req.size {
        None => model.blocks(),
        Some(0) => return Err("0 blocks: a volume has 1 at least".into()),
        Some(b) => b,
    };
    // As `ferrite run` refuses an image larger than its model (H139).
    if blocks > model.blocks() {
        return Err(format!(
            "{blocks} blocks, more than the {}'s {}",
            model.name(),
            model.blocks()
        ));
    }
    let raw = req.raw;
    let volser = req.volser.as_deref().unwrap_or("FERRIT");
    let label = if raw {
        None
    } else if blocks < 2 {
        return Err("a volume label is in block 1: 2 blocks at least, or --raw".into());
    } else {
        Some(fba_label(volser)?)
    };
    let header = fba::Header {
        blocks,
        device_type: model.image_type(),
        serial: serial(),
    };
    let compression = fba_output(req.format, req.compress)?;
    write_fba(path, header, compression, |first, buf| {
        if let (0, Some(label)) = (first, &label) {
            buf[BLOCK..2 * BLOCK].copy_from_slice(label);
        }
        Ok(())
    })?;
    out(format!(
        "{}: {} volume {}, {}",
        path.display(),
        model.unit(),
        if raw {
            "without a label".to_string()
        } else {
            volser.to_ascii_uppercase()
        },
        self::blocks(blocks)
    ));
    Ok(())
}

/// Whether a file is an FBA image (D140), by its first bytes and its
/// size: a CFBA image or shadow file by its eye-catcher, or no CKD image
/// and whole blocks.
fn is_fba(file: &File) -> std::io::Result<bool> {
    use std::io::{Read, Seek, SeekFrom};
    let mut f = file;
    let mut first = Vec::with_capacity(8);
    f.seek(SeekFrom::Start(0))?;
    f.take(8).read_to_end(&mut first)?;
    let size = f.seek(SeekFrom::End(0))?;
    f.seek(SeekFrom::Start(0))?;
    Ok(first.starts_with(b"FBA_")
        || (!first.starts_with(b"CKD_") && size > 0 && size % BLOCK as u64 == 0))
}

/// An FBA image to read, its file locked shared, with the shadow files
/// that `shadow` names (D133), all read and none written.
fn open_fba(file: File, path: &Path, shadow: Option<&Path>) -> Result<FbaImage<File>, String> {
    let failed = |e| format!("{}: {e}", path.display());
    let Some(template) = shadow else {
        return FbaImage::open(file, 0, None).map_err(failed);
    };
    let mut shadows = Vec::new();
    for p in (1..=8)
        .map(|n| ferrite_media::name::shadow_name(template, n))
        .take_while(|p| p.exists())
    {
        shadows.push(lock::open_source(&p)?);
    }
    FbaImage::open_with_shadows(file, shadows, None).map_err(failed)
}

/// `copy` of an FBA volume: group by group, its shadow files merged.
fn copy_fba(file: File, req: &CopyRequest, out: Report) -> Result<(), String> {
    let (from, to) = (&req.from, &req.to);
    let mut image = open_fba(file, from, req.shadow.as_deref())?;
    let blocks = image.blocks();
    // A plain image's device: the 3370.
    let header = image.header().unwrap_or(fba::Header {
        blocks,
        device_type: IBM_3370_TYPE,
        serial: serial(),
    });
    let compression = fba_output(req.format, req.compress)?;
    write_fba(to, header, compression, |first, buf| {
        image.read(first, buf).map_err(|e| {
            let last = first + (buf.len() / BLOCK) as u32 - 1;
            format!("{}: blocks {first} to {last}: {e}", from.display())
        })
    })?;
    out(format!("{} copied to {}", from.display(), to.display()));
    copy_sidecar(req, Kind::Fba, |_, _| true, out)
}

/// A serial for a new image: twelve digits of the time.
fn serial() -> [u8; 12] {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    let mut s = [b'0'; 12];
    s.copy_from_slice(format!("{:012}", now % 1_000_000_000_000).as_bytes());
    s
}

/// The options of a command: `--name value` pairs and flags, and the
/// other arguments in order.
fn options<'a>(args: &'a [String], flags: &[&str]) -> Result<Arguments<'a>, String> {
    let mut plain = Vec::new();
    let mut named = Vec::new();
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.strip_prefix("--") {
            Some(name) if flags.contains(&name) => named.push((name, None)),
            Some(name) => named.push((name, Some(it.next().ok_or(USAGE)?.as_str()))),
            None => plain.push(a.as_str()),
        }
    }
    Ok((plain, named))
}

fn named<'a>(named: &[(&str, Option<&'a str>)], name: &str) -> Option<&'a str> {
    named.iter().find(|(n, _)| *n == name).and_then(|(_, v)| *v)
}

/// `--format`'s value; how a known format that does not fit the volume
/// is refused is the tool's.
fn format_arg(name: Option<&str>) -> Result<Option<ImageFormat>, String> {
    name.map(|f| {
        ImageFormat::parse(f).ok_or_else(|| format!("format {f:?}: ckd, cckd, cckd64, fba or cfba"))
    })
    .transpose()
}

/// A line of what a tool did, for the user: `ferrite dasd` prints it.
pub type Report<'a> = &'a mut dyn FnMut(String);

/// What `init` makes (D46): a new volume, never over a file that is there.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InitRequest {
    /// The new image's file.
    pub path: PathBuf,
    /// The device type, by a name that [`USAGE`] lists.
    pub device: String,
    /// The cylinders of a CKD volume, its alternates included, or the
    /// blocks of an FBA volume; the model's unless given.
    pub size: Option<u32>,
    /// The volume serial; FERRIT unless given.
    pub volser: Option<String>,
    /// The tracks of the VTOC, of a CKD volume; 1 unless given.
    pub vtoc: Option<u16>,
    /// No label and no VTOC.
    pub raw: bool,
    /// The image's format; CCKD or CFBA unless given.
    pub format: Option<ImageFormat>,
    /// The compression of a CCKD or CFBA image; zlib unless given.
    pub compress: Option<Compression>,
}

/// `ferrite dasd init <file> <type> [<cylinders>|<blocks>] ...`.
fn init_args(args: &[String]) -> Result<ExitCode, String> {
    let (plain, opts) = options(args, &["raw"])?;
    for (n, _) in &opts {
        if !["volser", "vtoc", "raw", "format", "compress"].contains(n) {
            return Err(format!("init: unknown option --{n}\n{USAGE}"));
        }
    }
    let (path, name, size) = match plain[..] {
        [p, t] => (p, t, None),
        [p, t, s] => (p, t, Some(s)),
        _ => return Err(USAGE.into()),
    };
    // A size the device type does not take is refused as one; an unknown
    // device type is refused by `init`.
    let size = match size {
        Some(b) if fba_type(name).is_some() => Some(
            b.parse::<u32>()
                .ok()
                .filter(|&b| b > 0)
                .ok_or_else(|| format!("{b:?} blocks"))?,
        ),
        Some(c) if device_type(name).is_some() => Some(u32::from(
            c.parse::<u16>()
                .ok()
                .filter(|&c| c > 0)
                .ok_or_else(|| format!("{c:?} cylinders"))?,
        )),
        _ => None,
    };
    let req = InitRequest {
        path: PathBuf::from(path),
        device: name.to_string(),
        size,
        volser: named(&opts, "volser").map(str::to_string),
        vtoc: named(&opts, "vtoc")
            .map(|v| v.parse().map_err(|_| format!("--vtoc {v:?}")))
            .transpose()?,
        raw: opts.iter().any(|(n, _)| *n == "raw"),
        format: format_arg(named(&opts, "format"))?,
        compress: named(&opts, "compress").map(compression).transpose()?,
    };
    init(&req, &mut |line| println!("{line}"))?;
    Ok(ExitCode::SUCCESS)
}

/// `init`: a new volume of `req`, never over a file that is there (D46).
pub fn init(req: &InitRequest, out: Report) -> Result<(), String> {
    let path = &req.path;
    let name = req.device.as_str();
    no_sidecar(path)?;
    if let Some(model) = fba_type(name) {
        return init_fba(req, model, out);
    }
    let t = device_type(name).ok_or_else(|| format!("device type {name:?}\n{USAGE}"))?;
    let g = &t.geometry;
    let cylinders = match req.size {
        None => g.cylinders,
        Some(c) => u16::try_from(c)
            .ok()
            .filter(|&c| c > 0)
            .ok_or_else(|| format!("{c} cylinders: 1 to 65535"))?,
    };
    let raw = req.raw;
    let label = Label {
        volser: req.volser.as_deref().unwrap_or("FERRIT").into(),
        vtoc_tracks: req.vtoc.unwrap_or(1),
    };
    let tracks = if raw {
        Vec::new()
    } else {
        label_tracks(&t, cylinders, &label)?
    };
    let header = Header {
        heads: u32::from(g.heads),
        track_size: t.track_image,
        device_type: g.image_type,
        serial: serial(),
    };
    let size = t.track_image as usize;
    let format = output(req.format, req.compress)?;
    write_image(path, header, cylinders, format, |c, h| {
        tracks
            .iter()
            .find(|(at, _)| *at == (c, h))
            .map(|(_, t)| t.to_bytes(size).map_err(|e| e.to_string()))
            .transpose()
    })?;
    out(format!(
        "{}: {} volume {}, {cylinders} cylinders{}",
        path.display(),
        g.name,
        if raw {
            "without a label".to_string()
        } else {
            label.volser.to_ascii_uppercase()
        },
        if raw {
            String::new()
        } else {
            match label.vtoc_tracks {
                1 => ", a VTOC of 1 track".to_string(),
                n => format!(", a VTOC of {n} tracks"),
            }
        }
    ));
    Ok(())
}

/// An image to read, its file locked shared; with the shadow files that
/// `shadow` names, as `ferrite run` takes them (D133), all read and none
/// written.
fn open(file: File, path: &Path, shadow: Option<&Path>) -> Result<CkdImage<File>, String> {
    let failed = |e| format!("{}: {e}", path.display());
    let Some(template) = shadow else {
        return CkdImage::open(file).map_err(failed);
    };
    let mut shadows = Vec::new();
    for p in (1..=8)
        .map(|n| ferrite_media::name::shadow_name(template, n))
        .take_while(|p| p.exists())
    {
        shadows.push(lock::open_source(&p)?);
    }
    CkdImage::open_with_shadows(file, shadows, None).map_err(failed)
}

/// What `copy` copies: a volume, with the shadow files of a template
/// merged (D133), into a new image, never over a file that is there.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CopyRequest {
    /// The volume's image.
    pub from: PathBuf,
    /// The new image's file.
    pub to: PathBuf,
    /// The template of `from`'s shadow files, as `shadow` in emio.toml.
    pub shadow: Option<PathBuf>,
    /// The new image's format; CCKD or CFBA unless given.
    pub format: Option<ImageFormat>,
    /// The compression of a CCKD or CFBA image; zlib unless given.
    pub compress: Option<Compression>,
}

/// `ferrite dasd copy <from> <to> ...`.
fn copy_args(args: &[String]) -> Result<ExitCode, String> {
    let (plain, opts) = options(args, &[])?;
    let [from, to] = plain[..] else {
        return Err(USAGE.into());
    };
    let req = CopyRequest {
        from: PathBuf::from(from),
        to: PathBuf::from(to),
        shadow: named(&opts, "shadow").map(PathBuf::from),
        format: format_arg(named(&opts, "format"))?,
        compress: named(&opts, "compress").map(compression).transpose()?,
    };
    copy(&req, &mut |line| println!("{line}"))?;
    Ok(ExitCode::SUCCESS)
}

/// `copy`: the volume of `req.from`, its shadow files merged, into a new
/// image, track by track or group by group of blocks.
pub fn copy(req: &CopyRequest, out: Report) -> Result<(), String> {
    let (from, to) = (&req.from, &req.to);
    let file = lock::open_source(from)?;
    no_sidecar(to)?;
    if is_fba(&file).map_err(|e| format!("{}: {e}", from.display()))? {
        return copy_fba(file, req, out);
    }
    // A base and its shadow files are merged into one image, as
    // Hercules' `dasdcopy ... sf=` does (D133).
    let mut image = open(file, from, req.shadow.as_deref())?;
    let header = image.header().clone();
    let inside = ckd_inside(&header, image.cylinders());
    let cylinders = u16::try_from(image.cylinders())
        .map_err(|_| format!("{}: too many cylinders", from.display()))?;
    let format = output(req.format, req.compress)?;
    write_image(to, header, cylinders, format, |c, h| {
        let bytes = image
            .read_track(c, h)
            .map_err(|e| format!("{}: track {c}/{h}: {e}", from.display()))?;
        // An empty track stays a null track of a compressed image.
        let empty = Track::parse(&bytes).is_ok_and(|t| t == Track::empty(c, h));
        Ok((!empty).then_some(bytes))
    })?;
    out(format!("{} copied to {}", from.display(), to.display()));
    copy_sidecar(req, Kind::Ckd, inside, out)
}

/// A target of `init` or `copy` with a sidecar or a tracks file is
/// refused, as an image that is there is (D199 N1, D219): its flags or
/// its CE and SA tracks would be taken for the new image's.
fn no_sidecar(path: &Path) -> Result<(), String> {
    let sidecar = medium::sidecar_of(path);
    if sidecar.exists() {
        return Err(format!(
            "{}: the sidecar of an earlier image is there; remove it first",
            sidecar.display()
        ));
    }
    let tracks = chart::tracks_of(path);
    if tracks.exists() {
        return Err(format!(
            "{}: the tracks file of an earlier image is there; remove it first",
            tracks.display()
        ));
    }
    Ok(())
}

/// The sidecar `ferrite run` reads for an image and the shadow files of
/// `shadow`: the highest layer's that has one, else the base's (D199 Q1,
/// A1).
fn sidecar_read(base: &Path, shadow: Option<&Path>) -> Option<PathBuf> {
    let mut layers = vec![base.to_path_buf()];
    if let Some(template) = shadow {
        layers.extend(
            (1..=8)
                .map(|n| ferrite_media::name::shadow_name(template, n))
                .take_while(|p| p.exists()),
        );
    }
    layers
        .iter()
        .rev()
        .map(|p| medium::sidecar_of(p))
        .find(|p| p.exists())
}

/// A sidecar's flags, or why they cannot be read (D199 N2).
fn read_sidecar(path: &Path, kind: Kind) -> Result<Flags, String> {
    let text = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
    Flags::parse(&text, kind).map_err(|e| format!("{}: {e}", path.display()))
}

/// `copy`: the flags of the image copied, as `ferrite run` reads them, in
/// the copy's sidecar (D199 Q1); none for none. The flags of the CE and
/// SA tracks beyond the image, which are not `inside`, are left out: the
/// copy has no tracks file (D219).
fn copy_sidecar(
    req: &CopyRequest,
    kind: Kind,
    inside: impl Fn(u16, u16) -> bool,
    out: Report,
) -> Result<(), String> {
    let Some(read) = sidecar_read(&req.from, req.shadow.as_deref()) else {
        return Ok(());
    };
    let mut flags = read_sidecar(&read, kind)?;
    let before = flags.tracks.len();
    flags.tracks.retain(|&(c, h), _| inside(c, h));
    let left = before - flags.tracks.len();
    if left > 0 {
        out(format!(
            "{}: the flags of {left} CE and SA tracks beyond the image are left out: \
             the copy has no tracks file",
            read.display()
        ));
    }
    if flags.is_empty() {
        return Ok(());
    }
    let store = medium::Store {
        path: medium::sidecar_of(&req.to),
        lower: false,
        fsync: true,
    };
    store
        .save(&flags, kind)
        .map_err(|e| format!("{}: {e}", store.path.display()))?;
    out(format!(
        "{} copied to {}",
        read.display(),
        store.path.display()
    ));
    Ok(())
}

/// `check`: the sidecar `ferrite run` would read, by its rules (D199 N2),
/// with `outside` naming a track or block outside the image; and, with
/// shadow files, a sidecar of the next shadow file, which is not there
/// (N1).
fn check_sidecar(
    base: &Path,
    shadow: Option<&Path>,
    kind: Kind,
    outside: impl Fn(&Flags) -> Option<String>,
    f: &mut Findings,
) {
    if let Some(template) = shadow
        && let Some(next) = (1..=8)
            .map(|n| ferrite_media::name::shadow_name(template, n))
            .find(|p| !p.exists())
    {
        let stale = medium::sidecar_of(&next);
        if stale.exists() {
            f.errors.push(format!(
                "{}: the sidecar of shadow file {}, which is not there",
                stale.display(),
                next.display()
            ));
        }
    }
    let Some(path) = sidecar_read(base, shadow) else {
        return;
    };
    match read_sidecar(&path, kind) {
        Err(e) => f.errors.push(e),
        Ok(flags) => match outside(&flags) {
            Some(e) => f.errors.push(format!("{}: {e}", path.display())),
            None => f.notes.push(format!(
                "{}: {}",
                path.display(),
                match kind {
                    Kind::Ckd => format!("{} tracks flagged", flags.tracks.len()),
                    Kind::Fba => format!("{} defective blocks", flags.blocks.len()),
                }
            )),
        },
    }
}

/// Whether a track is one of a CKD image of `cylinders` cylinders of
/// `heads` tracks (the 3344's CE and SA cylinders from 2800 on after its
/// others).
fn ckd_inside(header: &Header, cylinders: u32) -> impl Fn(u16, u16) -> bool + use<> {
    let (heads, device_type) = (header.heads, header.device_type);
    move |c, h| {
        let c = u32::from(c);
        let image = if device_type == IBM_3344.image_type && c >= 2800 {
            c - 2800 + u32::from(IBM_3344.cylinders)
        } else {
            c
        };
        u32::from(h) < heads && image < cylinders
    }
}

/// Whether a track is a CE or SA track beyond a CKD image of `cylinders`
/// cylinders of `heads` tracks, of a drive the image's type may be
/// (D219 Q1): one the tracks file holds, and a flag of the sidecar
/// may name.
fn ckd_beyond(header: &Header, cylinders: u32) -> impl Fn(u16, u16) -> bool + use<> {
    let (heads, device_type) = (header.heads, header.device_type);
    let inside = ckd_inside(header, cylinders);
    move |c, h| u32::from(h) < heads && !inside(c, 0) && chart::on_chart_of_type(device_type, c)
}

/// A flagged track outside a CKD image of `cylinders` cylinders of
/// `heads` tracks, and not a CE or SA track beyond it (D219 Q1), for
/// [`check_sidecar`].
fn ckd_outside(header: &Header, cylinders: u32) -> impl Fn(&Flags) -> Option<String> + use<> {
    let inside = ckd_inside(header, cylinders);
    let beyond = ckd_beyond(header, cylinders);
    move |flags| {
        flags
            .tracks
            .keys()
            .find(|&&(c, h)| !inside(c, h) && !beyond(c, h))
            .map(|(c, h)| format!("cylinder {c} head {h} is not a track of the image"))
    }
}

/// `check`: the tracks files `ferrite run` would read for a CKD image and
/// the shadow files of `shadow` (D219 N1): each read, and each of its
/// tracks a CE or SA track beyond the image, named by its cylinder and
/// head on the chart; and, with shadow files, a tracks file of the next
/// shadow file, which is not there.
fn check_tracks(
    base: &Path,
    shadow: Option<&Path>,
    header: &Header,
    cylinders: u32,
    f: &mut Findings,
) {
    let mut layers = vec![base.to_path_buf()];
    if let Some(template) = shadow {
        let mut shadows = (1..=8).map(|n| ferrite_media::name::shadow_name(template, n));
        for p in shadows.by_ref() {
            if !p.exists() {
                let stale = chart::tracks_of(&p);
                if stale.exists() {
                    f.errors.push(format!(
                        "{}: the tracks file of shadow file {}, which is not there",
                        stale.display(),
                        p.display()
                    ));
                }
                break;
            }
            layers.push(p);
        }
    }
    let beyond = ckd_beyond(header, cylinders);
    for layer in layers {
        let path = chart::tracks_of(&layer);
        let bytes = match std::fs::read(&path) {
            Ok(bytes) => bytes,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
            Err(e) => {
                f.errors.push(format!("{}: {e}", path.display()));
                continue;
            }
        };
        match chart::parse(&bytes) {
            Err(e) => f.errors.push(format!("{}: {e}", path.display())),
            Ok(images) => match images.keys().find(|&&(c, h)| !beyond(c, h)) {
                Some((c, h)) => f.errors.push(format!(
                    "{}: cylinder {c} head {h} is not a CE or SA track beyond the image",
                    path.display()
                )),
                None => f.notes.push(format!(
                    "{}: {} CE and SA tracks beyond the image",
                    path.display(),
                    images.len()
                )),
            },
        }
    }
}

/// A defective block outside an FBA image of `blocks` blocks, for
/// [`check_sidecar`].
fn fba_outside(blocks: u32) -> impl Fn(&Flags) -> Option<String> {
    move |flags| {
        flags
            .blocks
            .iter()
            .find(|&&b| b >= u64::from(blocks))
            .map(|b| format!("block {b} is not a block of the image"))
    }
}

/// What `check` found.
#[derive(Debug, Default)]
pub struct Findings {
    /// Lines for the user: what the image and the volume are.
    pub notes: Vec<String>,
    /// What leaves the image usable but is worth knowing (exit code 4).
    pub warnings: Vec<String>,
    /// What is wrong (exit code 8).
    pub errors: Vec<String>,
}

/// The warning for a compressed image whose option "opened" is on: a run
/// ended without closing it, or a program that takes no lock has it open
/// (Hercules takes none).
pub const NOT_CLOSED: &str = "not closed cleanly, or open in a program that does not lock it, \
                              such as Hercules (its option \"opened\" is on): Ferrite works out \
                              the free space from the tables, Hercules' cckdcdsk wants -f; \
                              --repair writes the free space and the header";

/// What [`NOT_CLOSED`] advises, and what it does for a base with its
/// shadow files, which `--repair` does not take.
const REPAIR: &str = "--repair writes the free space and the header";
const REPAIR_CHAIN: &str =
    "the next run of the CPC writes the free space and the header as it ends";

/// Checks an image: every track, then the label and the VTOC.
pub fn check_image(image: &mut CkdImage<File>) -> Findings {
    let mut f = Findings::default();
    let header = image.header().clone();
    let cylinders = image.cylinders();
    let t = type_of(&header, cylinders);
    f.notes.push(format!(
        "{} image of a {}, {cylinders} cylinders of {} tracks, {} bytes a track image",
        match image.format() {
            Format::Plain => "CKD",
            Format::Compressed => "CCKD",
            Format::Compressed64 => "CCKD64",
        },
        t.map_or(format!("device of type {:02X}", header.device_type), |t| {
            t.geometry.name.to_string()
        }),
        header.heads,
        header.track_size
    ));
    if image.not_closed() {
        f.warnings.push(NOT_CLOSED.to_string());
    }
    let mut used = 0;
    let mut first = None;
    // The first track behind the label's that holds data.
    let mut data = None;
    for c in 0..cylinders as u16 {
        for h in 0..header.heads as u16 {
            let track = image.read_track(c, h).and_then(|b| Track::parse(&b));
            let track = match track {
                Ok(t) => t,
                Err(e) => {
                    f.errors.push(format!("track {c}/{h}: {e}"));
                    continue;
                }
            };
            if (track.cylinder, track.head) != (c, h) {
                f.errors.push(format!(
                    "track {c}/{h}: home address {}/{}",
                    track.cylinder, track.head
                ));
            }
            match track.records.first() {
                Some(r0) if r0.record == 0 => {}
                _ => f.errors.push(format!("track {c}/{h}: no R0")),
            }
            if let Some(g) = t.map(|t| t.geometry) {
                let lengths = track
                    .records
                    .iter()
                    .skip(1)
                    .map(|r| (r.key.len() as u32, r.data.len() as u32));
                if !g.fit(lengths) {
                    f.errors
                        .push(format!("track {c}/{h}: more records than fit on a track"));
                }
            }
            if track.records.len() > 1 {
                used += 1;
            }
            let holds = |r: &Record| !r.key.is_empty() || !r.data.is_empty();
            if data.is_none() && (c, h) != (0, 0) && track.records.iter().skip(1).any(holds) {
                data = Some((c, h));
            }
            if (c, h) == (0, 0) {
                first = Some(track);
            }
        }
    }
    f.notes.push(format!("{used} tracks with records after R0"));
    volume(image, first.as_ref(), data, &mut f);
    f
}

/// The label and VTOC of the volume, if it has them; `data` is the first
/// track behind the label's that holds data.
fn volume(
    image: &mut CkdImage<File>,
    first: Option<&Track>,
    data: Option<(u16, u16)>,
    f: &mut Findings,
) {
    let vol1_key = ebcdic::encode("VOL1");
    let Some(vol1) = first.and_then(|t| {
        t.records
            .iter()
            .find(|r| r.record == 3 && r.key == vol1_key)
    }) else {
        f.notes.push("no volume label".into());
        return;
    };
    if vol1.data.len() != 80 {
        f.errors
            .push(format!("VOL1: {} bytes of data", vol1.data.len()));
        return;
    }
    let volser = ebcdic::decode(&vol1.data[4..10]);
    let (c, h, r) = (
        u16::from_be_bytes([vol1.data[11], vol1.data[12]]),
        u16::from_be_bytes([vol1.data[13], vol1.data[14]]),
        vol1.data[15],
    );
    f.notes.push(format!(
        "volume {}, VTOC at {c}/{h} record {r}",
        volser.trim_end()
    ));
    let track = match image.read_track(c, h).and_then(|b| Track::parse(&b)) {
        Ok(t) => t,
        Err(e) => {
            f.errors.push(format!("VTOC track {c}/{h}: {e}"));
            return;
        }
    };
    let Some(f4) = track.records.iter().find(|x| x.record == r) else {
        let missing = format!("VTOC: no record {r} on track {c}/{h}");
        // Hercules' `dasdinit` writes the label and no VTOC. That is so
        // of a volume without anything else; where a track holds data, a
        // VTOC was there.
        match data {
            _ if track.records.len() > 1 => f.errors.push(missing),
            Some((c, h)) => f.errors.push(format!(
                "{missing}, which is empty, though track {c}/{h} holds data"
            )),
            None => f.warnings.push(format!(
                "{missing}: the volume is empty and has no VTOC yet, as Hercules' dasdinit \
                 leaves it; ICKDSF or IBCDASDI writes one"
            )),
        }
        return;
    };
    if f4.key != [0x04; 44] || f4.data.len() != 96 {
        f.errors
            .push("VTOC: the record VOL1 points to is no format-4 DSCB".into());
        return;
    }
    let d = &f4.data;
    let extent = &d[61..71];
    let (lc, lh) = (
        u16::from_be_bytes([extent[2], extent[3]]),
        u16::from_be_bytes([extent[4], extent[5]]),
    );
    let (hc, hh) = (
        u16::from_be_bytes([extent[6], extent[7]]),
        u16::from_be_bytes([extent[8], extent[9]]),
    );
    let heads = image.header().heads as u16;
    let mut counts = [0usize; 256];
    let mut f0 = 0;
    let (mut vc, mut vh) = (lc, lh);
    loop {
        match image.read_track(vc, vh).and_then(|b| Track::parse(&b)) {
            Ok(t) => {
                for x in t.records.iter().skip(1) {
                    if x.key == [0; 44] {
                        f0 += 1;
                    } else if let Some(&id) = x.data.first() {
                        counts[usize::from(id)] += 1;
                    }
                }
            }
            Err(e) => f.errors.push(format!("VTOC track {vc}/{vh}: {e}")),
        }
        if (vc, vh) >= (hc, hh) || u32::from(vc) >= image.cylinders() {
            break;
        }
        vh += 1;
        if vh == heads {
            (vc, vh) = (vc + 1, 0);
        }
    }
    let format = |c: char| counts[usize::from(ebcdic::encode(&c.to_string())[0])];
    f.notes.push(format!(
        "VTOC {lc}/{lh} to {hc}/{hh}: {} DSCBs a track, {} data sets (format 1), {f0} format 0",
        d[30],
        format('1')
    ));
    let free = usize::from(u16::from_be_bytes([d[6], d[7]]));
    if free != f0 {
        f.errors.push(format!(
            "VTOC: DS4DSREC says {free} format-0 DSCBs, {f0} found"
        ));
    }
    if format('4') != 1 {
        f.errors
            .push(format!("VTOC: {} format-4 DSCBs", format('4')));
    }
    if format('5') == 0 && d[14] & 0x80 == 0 {
        f.errors.push("VTOC: no format-5 DSCB".into());
    }
}

/// Checks an FBA image (D140): every block, group by group, and the
/// volume label in block 1.
pub fn check_fba(image: &mut FbaImage<File>) -> Findings {
    let mut f = Findings::default();
    let count = image.blocks();
    let header = image.header();
    f.notes.push(match header {
        None => format!("FBA image of {}", blocks(count)),
        Some(h) => format!(
            "CFBA image of {}, {} in groups of {GROUP_BLOCKS}",
            match fba_image_device(h.device_type) {
                Some((_, device)) => device.to_string(),
                None => format!("a device of type {:02X}", h.device_type),
            },
            blocks(count)
        ),
    });
    // The largest model of the device of a CFBA image's type, else the
    // 9336-20, which no FBA device exceeds.
    let (largest, device) = header
        .and_then(|h| fba_image_device(h.device_type))
        .unwrap_or((Model::Ibm9336M20, "any FBA device"));
    if count > largest.blocks() {
        f.warnings.push(format!(
            "more blocks than {device} has ({}, the {}): `ferrite run` {}",
            largest.blocks(),
            largest.name(),
            if header.is_some() {
                "does not attach it"
            } else {
                "attaches a part of it, by `blocks` in emio.toml"
            }
        ));
    }
    if image.not_closed() {
        f.warnings.push(NOT_CLOSED.to_string());
    }
    let mut used = 0u64;
    let mut label = None;
    let mut buf = Vec::new();
    for first in (0..count).step_by(GROUP_BLOCKS as usize) {
        let n = GROUP_BLOCKS.min(count - first);
        buf.resize(n as usize * BLOCK, 0);
        if let Err(e) = image.read(first, &mut buf) {
            f.errors
                .push(format!("blocks {first} to {}: {e}", first + n - 1));
            continue;
        }
        used += buf
            .chunks(BLOCK)
            .filter(|b| b.iter().any(|&x| x != 0))
            .count() as u64;
        if first == 0 && n > 1 {
            label = Some(buf[BLOCK..2 * BLOCK].to_vec());
        }
    }
    f.notes.push(format!("{} not all zeros", blocks(used)));
    match label {
        Some(l) if l[..4] == ebcdic::encode("VOL1")[..] => f
            .notes
            .push(format!("volume {}", ebcdic::decode(&l[4..10]).trim_end())),
        _ => f.notes.push("no volume label".into()),
    }
    f
}

impl Findings {
    /// The findings of a base with its shadow files: the file written, if
    /// it was not closed, is for the next run, not for `--repair`.
    fn of_chain(mut self) -> Self {
        for w in &mut self.warnings {
            if w == NOT_CLOSED {
                *w = w.replace(REPAIR, REPAIR_CHAIN);
            }
        }
        self
    }
}

/// Reports what a check found, `first` before the notes.
fn tell(path: &Path, first: Option<String>, f: &Findings, out: Report) {
    let path = path.display();
    for n in first.iter().chain(&f.notes) {
        out(format!("{path}: {n}"));
    }
    for w in &f.warnings {
        out(format!("{path}: warning: {w}"));
    }
    for e in &f.errors {
        out(format!("{path}: error: {e}"));
    }
}

/// The exit code of a check: 8 with errors, 4 with warnings, else 0.
fn code(f: &Findings) -> u8 {
    match (f.errors.is_empty(), f.warnings.is_empty()) {
        (false, _) => 8,
        (true, false) => 4,
        (true, true) => 0,
    }
}

/// What `check` checks: an image, a base with the shadow files of a
/// template (D133), or a shadow file on its own.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CheckRequest {
    /// The image.
    pub path: PathBuf,
    /// The template of its shadow files, as `shadow` in emio.toml; not
    /// with `repair`.
    pub shadow: Option<PathBuf>,
    /// Write the free space and the header of an image not closed, as a
    /// close does, if the check finds no errors.
    pub repair: bool,
}

/// How a check ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Checked {
    /// The exit code of `ferrite dasd check`: 0 for a clean image, 4 with
    /// warnings, 8 with errors, 12 if it could not be checked as another
    /// process has the image locked.
    pub code: u8,
    /// Whether the image was repaired.
    pub repaired: bool,
}

impl Checked {
    fn of(f: &Findings) -> Self {
        Self {
            code: code(f),
            repaired: false,
        }
    }
}

/// Closes a CFBA image that a run did not close, as the end of a run does:
/// its header says that it is closed only once `sync` has put all else on
/// the host's disk. Where that cannot be done nothing is written, and the
/// image stays marked "opened".
fn close_fba<F: Read + Write + Seek>(
    image: &mut FbaImage<F>,
    sync: SyncFile,
) -> Result<(), String> {
    can_synchronize(&sync)?;
    image.set_sync(sync);
    image.close().map_err(not_ended)
}

/// As [`close_fba`] for a CKD image. What the run had written through is
/// packed as well; how many tracks they are.
fn close_ckd<F: Read + Write + Seek>(
    image: &mut CkdImage<F>,
    sync: SyncFile,
) -> Result<usize, String> {
    can_synchronize(&sync)?;
    image.set_fsync(Fsync::Never, sync);
    let unpacked = image.pack_unpacked().map_err(not_ended)?;
    image.repair().map_err(not_ended)?;
    Ok(unpacked)
}

/// Before a repair writes anything.
fn can_synchronize(sync: &SyncFile) -> Result<(), String> {
    sync().map_err(|e| {
        format!(
            "not repaired, and still marked opened: \
             the file cannot be synchronized with the host's disk: {e}"
        )
    })
}

/// A repair that failed on its way: the header may be written or not.
fn not_ended(e: std::io::Error) -> String {
    format!("the repair failed: {e}; check the image again")
}

/// `ferrite dasd check <file> [--shadow <template>] [--repair]`.
fn check_args(args: &[String]) -> Result<ExitCode, String> {
    let mut path = None;
    let mut repair = false;
    let mut shadow = None;
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--repair" => repair = true,
            "--shadow" => shadow = Some(it.next().ok_or(USAGE)?.as_str()),
            other if other.starts_with('-') || path.is_some() => return Err(USAGE.into()),
            other => path = Some(other),
        }
    }
    let Some(path) = path else {
        return Err(USAGE.into());
    };
    let req = CheckRequest {
        path: PathBuf::from(path),
        shadow: shadow.map(PathBuf::from),
        repair,
    };
    let checked = check(&req, &mut |line| println!("{line}"))?;
    Ok(ExitCode::from(checked.code))
}

/// `check`: the exit code 0 for a clean image, 4 with warnings, 8 with
/// errors, 12 if it could not be checked as another process has the image
/// locked. The check takes a shared lock; `repair` an exclusive one, and
/// writes the free space and the header of an image not closed, as a
/// close does, if the check found no errors.
pub fn check(req: &CheckRequest, out: Report) -> Result<Checked, String> {
    let path = req.path.as_path();
    let name = path.display();
    let repair = req.repair;
    // A base with its shadow files (D133): every track as `ferrite run`
    // reads it; nothing is repaired in a chain.
    if let Some(template) = req.shadow.as_deref() {
        if repair {
            return Err(format!("{name}: --repair takes one image, not a chain"));
        }
        let file = lock::open_source(path)?;
        let (below, f) = if is_fba(&file).map_err(|e| format!("{name}: {e}"))? {
            let mut image = open_fba(file, path, Some(template))?;
            let mut f = check_fba(&mut image);
            let outside = fba_outside(image.blocks());
            check_sidecar(path, Some(template), Kind::Fba, outside, &mut f);
            (image.files_below(), f.of_chain())
        } else {
            let mut image = open(file, path, Some(template))?;
            let mut f = check_image(&mut image);
            let outside = ckd_outside(image.header(), image.cylinders());
            check_sidecar(path, Some(template), Kind::Ckd, outside, &mut f);
            let header = image.header().clone();
            check_tracks(path, Some(template), &header, image.cylinders(), &mut f);
            (image.files_below(), f.of_chain())
        };
        tell(
            path,
            Some(format!(
                "with {below} shadow files ({})",
                template.display()
            )),
            &f,
            out,
        );
        return Ok(Checked::of(&f));
    }
    let wanted = if repair {
        Lock::Exclusive
    } else {
        Lock::Shared
    };
    // The file may be a print file that another CPC writes: on Windows its
    // open tells, not its lock.
    let opened = if repair {
        lock::open_within(OpenOptions::new().read(true).write(true), path, lock::WAIT)
    } else {
        lock::open_to_lock(path, lock::WAIT)
    };
    let locked = match opened {
        Err(LockError::Io(e)) => return Err(format!("{name}: {e}")),
        opened => opened.and_then(|file| lock::lock(&file, wanted).map(|()| file)),
    };
    let file = match locked {
        Ok(file) => file,
        Err(e @ LockError::InUse) => {
            out(format!(
                "{name}: not checked: {e} ({} wanted)",
                wanted.describe()
            ));
            return Ok(Checked {
                code: 12,
                repaired: false,
            });
        }
        Err(e) => return Err(lock::message(path, wanted, &e)),
    };
    // A shadow file on its own: its tables (D133). It is not repaired, as
    // its tracks cannot be checked without its base.
    let mut bytes = [0u8; 8];
    let ckd_shadow = std::io::Read::read_exact(&mut &file, &mut bytes).is_ok()
        && matches!(&bytes, b"CKD_S370" | b"CKD_S064");
    if repair && (ckd_shadow || &bytes == fba::SHADOW_EYECATCHER) {
        return Err(format!(
            "{name}: --repair takes an image, not a shadow file: {REPAIR_CHAIN}"
        ));
    }
    if ckd_shadow {
        let cylinders = CkdImage::check_shadow(file).map_err(|e| format!("{name}: {e}"))?;
        out(format!(
            "{name}: a CKD shadow file of {cylinders} cylinders, its tables in order; \
             its tracks are checked with its base (--shadow)"
        ));
        return Ok(Checked::of(&Findings::default()));
    }
    if &bytes == fba::SHADOW_EYECATCHER {
        let count = FbaImage::check_shadow(file).map_err(|e| format!("{name}: {e}"))?;
        out(format!(
            "{name}: a CFBA shadow file of {}, its tables in order; \
             its blocks are checked with its base (--shadow)",
            blocks(count)
        ));
        return Ok(Checked::of(&Findings::default()));
    }
    // A repair synchronizes the file with the host's disk, by a second
    // handle of it.
    let sync: Option<SyncFile> = if repair {
        let handle = file.try_clone().map_err(|e| format!("{name}: {e}"))?;
        Some(Arc::new(move || handle.sync_data()))
    } else {
        None
    };
    if is_fba(&file).map_err(|e| format!("{name}: {e}"))? {
        let mut image = FbaImage::open(file, 0, None).map_err(|e| format!("{name}: {e}"))?;
        let mut f = check_fba(&mut image);
        let outside = fba_outside(image.blocks());
        check_sidecar(path, None, Kind::Fba, outside, &mut f);
        tell(path, None, &f, out);
        let Some(sync) = sync else {
            return Ok(Checked::of(&f));
        };
        if !f.errors.is_empty() {
            out(format!("{name}: not repaired: the check found errors"));
        } else if !image.not_closed() {
            out(format!("{name}: nothing to repair"));
        } else {
            close_fba(&mut image, sync).map_err(|e| format!("{name}: {e}"))?;
            out(format!(
                "{name}: repaired: the free space and the header are written"
            ));
            return Ok(Checked {
                code: 0,
                repaired: true,
            });
        }
        return Ok(Checked::of(&f));
    }
    let mut image = CkdImage::open(file).map_err(|e| format!("{name}: {e}"))?;
    let mut f = check_image(&mut image);
    let outside = ckd_outside(image.header(), image.cylinders());
    check_sidecar(path, None, Kind::Ckd, outside, &mut f);
    let header = image.header().clone();
    check_tracks(path, None, &header, image.cylinders(), &mut f);
    tell(path, None, &f, out);
    let Some(sync) = sync else {
        return Ok(Checked::of(&f));
    };
    if !f.errors.is_empty() {
        out(format!("{name}: not repaired: the check found errors"));
    } else if !image.not_closed() {
        out(format!("{name}: nothing to repair"));
    } else {
        let unpacked = close_ckd(&mut image, sync).map_err(|e| format!("{name}: {e}"))?;
        out(format!(
            "{name}: repaired: the free space and the header are written"
        ));
        if unpacked > 0 {
            out(format!(
                "{name}: tracks left unpacked and now packed: {unpacked}"
            ));
        }
        return Ok(Checked {
            code: 0,
            repaired: true,
        });
    }
    Ok(Checked::of(&f))
}

/// `ferrite dasd <command> ...`.
pub fn command(args: &[String]) -> Result<ExitCode, String> {
    match args.first().map(String::as_str) {
        Some("init") => init_args(&args[1..]),
        Some("copy") => copy_args(&args[1..]),
        Some("check") => check_args(&args[1..]),
        _ => Err(USAGE.into()),
    }
}

#[cfg(test)]
mod tests {
    use std::io::{self, Cursor};
    use std::sync::Mutex;

    use super::*;

    /// Synchronizes a file in storage, but for the call `fails`, from 0;
    /// and how often it was called.
    fn syncer(fails: Option<usize>) -> (SyncFile, Arc<Mutex<usize>>) {
        let count = Arc::new(Mutex::new(0));
        let c = Arc::clone(&count);
        let sync = move || {
            let mut n = c.lock().unwrap();
            *n += 1;
            if fails == Some(*n - 1) {
                return Err(io::Error::other("no sync"));
            }
            Ok(())
        };
        (Arc::new(sync), count)
    }

    /// A repair says that an image is closed only once the host's disk has
    /// all else: before the free space chain, before the header, and after
    /// it. Where the first synchronization fails nothing is written, and
    /// the message says that the image is still marked "opened"; where a
    /// later one does it does not say so, as the header may be written.
    #[test]
    fn a_repair_synchronizes() {
        let header = Header {
            heads: 30,
            track_size: 56832,
            device_type: 0x90,
            serial: *b"000000000001",
        };
        let fba_header = fba::Header {
            blocks: 1000,
            device_type: 0x70,
            serial: *b"000000000001",
        };
        let (format, zlib) = (Format::Compressed, Compression::Zlib);
        let new = Cursor::new(Vec::new());
        let ckd = CkdImage::create_compressed(new, header, 1, format, zlib).unwrap();
        let mut ckd = ckd.into_inner().unwrap().into_inner();
        ckd[515] |= 0x80;
        let mut file = Cursor::new(Vec::new());
        let mut cfba = FbaImage::create_compressed(&mut file, fba_header, zlib).unwrap();
        cfba.close().unwrap();
        drop(cfba);
        let mut cfba = file.into_inner();
        cfba[515] |= 0x80;
        for ckd_image in [true, false] {
            let before = if ckd_image { &ckd } else { &cfba };
            let repair = |fails| {
                let mut file = Cursor::new(before.clone());
                let (sync, count) = syncer(fails);
                let done = if ckd_image {
                    let mut image = CkdImage::open(&mut file).unwrap();
                    close_ckd(&mut image, sync).map(|_| ())
                } else {
                    let mut image = FbaImage::open(&mut file, 0, None).unwrap();
                    close_fba(&mut image, sync)
                };
                let count = *count.lock().unwrap();
                (done, file.into_inner(), count)
            };
            let (done, file, count) = repair(None);
            assert_eq!(done, Ok(()));
            assert!(file[515] & 0x80 == 0, "closed");
            assert!(count >= 4, "{count}");
            let (done, file, tried) = repair(Some(0));
            let e = done.unwrap_err();
            assert!(e.contains("still marked opened") && e.contains("no sync"));
            assert!(file == *before, "nothing is written");
            assert_eq!(tried, 1);
            for n in 1..count {
                let e = repair(Some(n)).0.unwrap_err();
                assert!(e.contains("no sync") && !e.contains("opened"), "{n}: {e}");
            }
        }
    }

    /// A file in storage, which its synchronizations look into.
    #[derive(Clone, Default)]
    struct Shared(Arc<Mutex<Cursor<Vec<u8>>>>);

    impl Read for Shared {
        fn read(&mut self, b: &mut [u8]) -> io::Result<usize> {
            self.0.lock().unwrap().read(b)
        }
    }

    impl Write for Shared {
        fn write(&mut self, b: &[u8]) -> io::Result<usize> {
            self.0.lock().unwrap().write(b)
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    impl Seek for Shared {
        fn seek(&mut self, to: io::SeekFrom) -> io::Result<u64> {
            self.0.lock().unwrap().seek(to)
        }
    }

    /// The option "opened" of a compressed image.
    fn opened(file: &[u8]) -> bool {
        file[515] & 0x80 != 0
    }

    /// Writes a new image of each kind, with `written` or without anything
    /// in it, the synchronization `fails`, from 0, failing, and no other: how it ended, the file
    /// at its end, and the file at each synchronization.
    #[allow(clippy::type_complexity)]
    fn new_image(
        ckd: Option<Format>,
        cfba: bool,
        written: bool,
        fails: Option<usize>,
    ) -> (Result<(), String>, Vec<u8>, Vec<Vec<u8>>) {
        let file = Shared::default();
        let seen = Arc::new(Mutex::new(Vec::new()));
        let (f, s) = (file.clone(), Arc::clone(&seen));
        let sync: SyncFile = Arc::new(move || {
            let mut seen = s.lock().unwrap();
            seen.push(f.0.lock().unwrap().get_ref().clone());
            if fails == Some(seen.len() - 1) {
                return Err(io::Error::other("no sync"));
            }
            Ok(())
        });
        let failed = |e: io::Error| e.to_string();
        let done = if let Some(format) = ckd {
            let header = Header {
                heads: 30,
                track_size: 56832,
                device_type: 0x90,
                serial: *b"000000000001",
            };
            let track = |c, h| {
                let mut t = Track::empty(c, h);
                t.records.push(record(c, h, 1, &[], vec![h as u8; 80]));
                Ok(written.then(|| t.to_bytes(56832).unwrap()))
            };
            let format = (format, Compression::Zlib);
            fill_ckd(file.clone(), sync, header, 2, format, track, failed)
        } else {
            let image = if cfba {
                let header = fba::Header {
                    blocks: 1000,
                    device_type: 0x70,
                    serial: *b"000000000001",
                };
                FbaImage::create_compressed(file.clone(), header, Compression::Zlib).unwrap()
            } else {
                file.0.lock().unwrap().get_mut().resize(1000 * BLOCK, 0);
                FbaImage::open(file.clone(), 0, None).unwrap()
            };
            let fill = |first, buf: &mut [u8]| {
                if written {
                    buf.fill(first as u8 | 1);
                }
                Ok(())
            };
            fill_fba(image, sync, fill, failed)
        };
        let end = file.0.lock().unwrap().get_ref().clone();
        let seen = std::mem::take(&mut *seen.lock().unwrap());
        (done, end, seen)
    }

    /// A new image is synchronized once all of it is written, and a
    /// compressed one, which is marked "opened" until then, before its
    /// header says "closed" as well. Where the first one fails, it is an error,
    /// the file has the whole image, and a compressed one stays marked
    /// "opened", though a later one works: what was lost is not known. Any
    /// other that fails is an error too. The error is the synchronization's
    /// own, with nothing added.
    #[test]
    fn a_new_image_is_synchronized() {
        let kinds = [
            (Some(Format::Plain), false),
            (Some(Format::Compressed), false),
            (Some(Format::Compressed64), false),
            (None, false),
            (None, true),
        ];
        for ((ckd, cfba), written) in kinds.into_iter().flat_map(|k| [(k, false), (k, true)]) {
            let what = format!("{ckd:?}, CFBA {cfba}, written {written}");
            let compressed = cfba || ckd.is_some_and(|f| f != Format::Plain);
            let (done, end, seen) = new_image(ckd, cfba, written, None);
            assert_eq!(done, Ok(()), "{what}");
            let (last, before) = seen.split_last().expect("a synchronization");
            assert!(*last == end, "{what}: nothing is written after it");
            if compressed {
                assert!(!opened(&end), "{what}");
                assert!(before.iter().all(|f| opened(f)), "{what}");
                // All but the compressed device header was on the disk.
                let there = before.last().expect("one before the header");
                assert!(there[..512] == end[..512], "{what}");
                assert!(there[1024..] == end[1024..], "{what}");
            }
            let (done, left, _) = new_image(ckd, cfba, written, Some(0));
            assert_eq!(done, Err("no sync".into()), "{what}");
            for n in 1..seen.len() {
                let done = new_image(ckd, cfba, written, Some(n)).0;
                assert_eq!(done, Err("no sync".into()), "{what}, {n}");
            }
            if compressed {
                assert!(opened(&left), "{what}: not closed");
                let mut file = Cursor::new(left);
                let mut whole = Cursor::new(end);
                if cfba {
                    let mut a = FbaImage::open(&mut file, 0, None).unwrap();
                    let mut b = FbaImage::open(&mut whole, 0, None).unwrap();
                    let (mut x, mut y) = (vec![0; 1000 * BLOCK], vec![0; 1000 * BLOCK]);
                    a.read(0, &mut x).unwrap();
                    b.read(0, &mut y).unwrap();
                    assert!(x == y, "{what}: whole");
                } else {
                    let mut a = CkdImage::open(&mut file).unwrap();
                    let mut b = CkdImage::open(&mut whole).unwrap();
                    for (c, h) in (0..2).flat_map(|c| (0..30).map(move |h| (c, h))) {
                        let (x, y) = (a.read_track(c, h).unwrap(), b.read_track(c, h).unwrap());
                        assert!(x == y, "{what}: track {c}/{h}");
                    }
                }
            } else {
                assert!(left == end, "{what}: whole");
            }
        }
    }

    thread_local! {
        static SYNCED: std::cell::RefCell<Vec<&'static str>> = const {
            std::cell::RefCell::new(Vec::new())
        };
    }

    /// Notes what this thread synchronizes, a new image's file or its name.
    pub(super) fn synced(what: &'static str) {
        SYNCED.with_borrow_mut(|s| s.push(what));
    }

    /// `init` and `copy` synchronize the file they write, then its name, in
    /// every format.
    #[test]
    fn init_and_copy_synchronize_their_files() {
        let dir = std::env::temp_dir().join(format!("ferrite-synced-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        for (device, format) in [
            ("3330", ImageFormat::Ckd),
            ("3330", ImageFormat::Cckd),
            ("3330", ImageFormat::Cckd64),
            ("3370", ImageFormat::Fba),
            ("3370", ImageFormat::Cfba),
        ] {
            let new = InitRequest {
                path: dir.join(format!("new.{}", format.name())),
                device: device.into(),
                size: Some(2),
                volser: None,
                vtoc: None,
                raw: false,
                format: Some(format),
                compress: None,
            };
            let copied = CopyRequest {
                from: new.path.clone(),
                to: dir.join(format!("copy.{}", format.name())),
                shadow: None,
                format: Some(format),
                compress: None,
            };
            for copies in [false, true] {
                SYNCED.take();
                if copies {
                    copy(&copied, &mut |_| {}).unwrap();
                } else {
                    init(&new, &mut |_| {}).unwrap();
                }
                let seen = SYNCED.take();
                let what = format!("{}, a copy: {copies}: {seen:?}", format.name());
                let (name, file) = seen.split_last().expect(&what);
                assert!(*name == "name" && !file.is_empty(), "{what}");
                assert!(file.iter().all(|s| *s == "file"), "{what}");
            }
        }
        std::fs::remove_dir_all(dir).unwrap();
    }
}
