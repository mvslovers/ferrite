//! CKD direct-access storage: the IBM 3330 disk storage on the 3830
//! storage control (GA26-1592-5, "Reference Manual for 3830 Storage
//! Control Model 1 and 3330 Disk Storage", cited as [1592]; GA26-1615-3,
//! 3330 series and model 11, [1615]; GA26-1617-3, 3830 model 2,
//! [1617]) or on the 3880 ([3880]; D206), and the IBM 3350 in native mode on the 3880 storage control
//! (GA26-1661-9, "3880 Storage Control Description", [3880]; GX20-1983-0,
//! 3350 reference summary, [CARD]; GA26-1638-0), the IBM 3380 on the
//! 3880 (GA26-1664-3, "3380 Direct Access Storage Description and User's
//! Guide", [1664]; its D, E, J and K with the 3880's attachment features,
//! D203), and the IBM 3390 on the 3990 (GX26-4577-0, the 3390
//! reference summary; GA32-0098-1 and GA32-0100-1, the 3990
//! introduction and planning guide; GA32-0099-06, "IBM 3990 Storage
//! Control Reference (Models 1, 2, and 3)", [3990], a BookManager book
//! cited by topic number, for Read Device Characteristics, Sense ID and
//! the 3390's sectors, D130; and for Define Extent, Locate Record,
//! Locate Record Extended and the commands of their domain on the 3380
//! and the 3390 behind it, D144, tested in the module `eckd`; for Read
//! Configuration Data, Sense Subsystem Status and Reset Allegiance,
//! D144 step 2, and Perform Subsystem Function, Read Subsystem Data and
//! Read Message ID, D145, in the module `subsystem`; the rest of the 3990
//! is a model choice, marked as such), and
//! the IBM 2314 on its storage control (GA26-3599-6, "IBM 2314 Direct
//! Access Storage Facility and 2844 Auxiliary Storage Control", [3599]),
//! and the IBM 3340 with the 3348 data modules 35 and 70 on the 3830
//! model 2 or the 3880 (GA26-1619-4, "Reference Manual for IBM 3340/3344
//! Disk Storage", [1619]; [1617]; [3880]; D132), its data module 70F and
//! the IBM 3344 (GX20-1979-0, the 3340/3344 reference summary, [1979];
//! [1619]; [3880]; D207), and the IBM 3375 on the
//! 3880 (GA26-1666-2, "IBM 3375 Direct Access Storage Description and
//! User's Guide", [1666], cited by folio; [3880]; D134).
//! Where the 3880 manual
//! describes the 3330 device, it also applies to the 3330 on the 3830. The volume is a Hercules CKD image (`ferrite_media::ckd`).
//!
//! Model choices, where the device has a mechanical position that a
//! program cannot rely on:
//! - Unless the channel gives the drive the time base of its programs, the
//!   rotation is not modelled in time: a command without orientation
//!   starts at the index point, and Set Sector does not wait. But Set
//!   Sector leaves the heads where the track would have turned to: before
//!   the first record whose sector is the one set or a later one, so
//!   that the search of that record is satisfied at once and not after
//!   all the records before it (D89). Searches still pass the index
//!   point as on the device, so a record that is not on the track ends a
//!   search loop with no record found. With the time base the disk turns
//!   in virtual time: an unoriented command meets the area under the
//!   heads, Set Sector and Locate Record's sector wait for the sector,
//!   and the searches, reads and writes take their bytes' time (D232,
//!   the module `rotation`; off until the configuration asks for it).
//! - Seeks take time: channel end after the argument, device end after a
//!   seek time that grows linearly from 10 ms for one cylinder to 55 ms
//!   for the full stroke ([1592] p. 3); on the 2314 A series from 25 to
//!   130 ms, a line close to the curve of [3599] Fig. 15 (p. 13), 60 ms
//!   near a third of the stroke; on the 2314 model 1 a broken line
//!   through that figure's curve, which rises steeply to 67 ms at 26
//!   cylinders (D64). Data transfer takes no time without the rotation
//!   (D232).
//!
//! - Record overflow, a standard feature of both ([1592] pp. 58, 67, 68;
//!   [3880] pp. 5-3 to 5-7): Write Special Count, Key and Data writes an
//!   overflow segment; Read Data, Read Key and Data, Read Count, Key and
//!   Data, Write Data and Write Key and Data go on in the data area of R1
//!   of the next track while the segment is one. The head switch at index
//!   takes no time (D232 Q8); a next track without R1 is no
//!   record found, with operation incomplete (the manuals do not say).
//!
//! - Space Count (the 2314, 3830 and 3880) spaces over the next count
//!   area and takes the key and data length of that record from the
//!   program, for a Read Key and Data or Read Data that follows ([3599]
//!   pp. 38, 39; [1592] p. 27; [3880] p. 4-11).
//! - Search Key and Data on the 2314, its file scan ([3599] pp. 27,
//!   36-38, 49): the argument against key and data, X'FF' a mask byte,
//!   through the overflow segments of the record.
//! - Device Reserve and Device Release only with a channel-switch feature
//!   of the control unit (`features` in `cpc.toml`, D64), and
//!   Unconditional Reserve on the 3880 for the 3350, 3375 and 3380
//!   ([3880] p. 4-66). Ferrite gives a device one channel path, so a reservation
//!   changes nothing another path could see. The 2314's other way to
//!   them, the 2314/2844 configuration ([3599] p. 66), is the same two
//!   commands, and `two-channel-switch` stands for it (D202).
//! - Continue Scan on the 2314 ([3599] pp. 27, 49-51, 66; D202), which
//!   resumes a Search Key and Data cut off by overflow incomplete: at the
//!   end of the cylinder, at a file-mask boundary, before a missing R1, or
//!   after a data check in a segment before the last (D199).
//!
//! Against the manuals, as Hercules does (D74): Set Sector with an
//! argument beyond the last sector is accepted like X'FF', the
//! orientation lost, where the 3830 and 3880 reject it ([3880] p. 4-16).
//! MVS/CE 4.1's catalog sends such sectors to a 3380.
//!
//! The diagnostic commands of the 3830 and the 3880 run no microdiagnostics,
//! and Diagnostic Control's Inhibit Write and Enable Write keep the storage
//! director's inhibit-write state (D194, `diagnostic`).
//!
//! The usage and error counts are D195's and D199 Q8's (`usage`). The
//! home address flags, defective and alternate tracks, the errors of the
//! medium the operator sets with `fault`, their sense formats 4 and 5, and
//! command retry are D199's ([`medium`], [`faults`], `errors`): the
//! storage control's retries happen inside the drive, and a correctable
//! data check ends the command oriented to its first CCW
//! ([`ferrite_ccw::DataTransfer::orient`]). Not modelled (N122): error
//! logging mode, overruns, seek checks, the no-sync and offset messages,
//! the real correction code, and the 3390's data checks.

use std::io::{Read, Seek, Write};

use ferrite_ccw::{
    Compact, Compacted, DataTransfer, Device, Due, Effect, Failure, Flushed, Interface, LOCAL,
    Paths, unit,
};
use ferrite_media::ckd::{CkdImage, Compactor, Record, Track};

use crate::MILLISECOND;

pub mod chart;
pub(crate) mod connection;
mod diagnostic;
mod eckd;
mod errors;
pub mod faults;
pub(crate) mod holders;
pub mod medium;
pub(crate) mod paths;
mod rotation;
mod subsystem;
pub(crate) mod usage;

pub use diagnostic::{Director, Tells, Writes};
use holders::Holders;

/// The drives made so far, for each one's [`Dasd::token`].
pub(crate) static DRIVES: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
use errors::{Outcome, Segment};
use faults::Area;
pub use paths::{Channel, PathGroupIds, Route};
pub use rotation::{LAYOUT_2314, Layout, Rotation};
use usage::{Counter, Counts, Limits, Usage};
pub use usage::{Places, Standing, UsageCounts};

/// The geometry and the capacity formula of a device type.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Geometry {
    /// The device type, for messages.
    pub name: &'static str,
    /// The type byte of a Hercules image of the device.
    pub image_type: u8,
    /// Cylinders, including the alternates: those of an image of the
    /// device's full size.
    pub cylinders: u16,
    /// The cylinders a program reaches, from cylinder 0 on: those of normal
    /// access authorization ([3990] Tables 161 and 164 for the 3380 and the
    /// 3390, whose alternate cylinders are outside it; D131), all for the
    /// other devices. Ferrite has no other authorization.
    pub normal: u16,
    /// Tracks per cylinder.
    pub heads: u16,
    /// The capacity formula: the records after R0 of a track fit when
    /// `capacity - Σ(overhead + key overhead + KL + DL) ≥ 0`, with the key
    /// overhead for records with a key only; see [`Formula`] for how the
    /// lengths are counted.
    pub capacity: u32,
    /// The overhead of a record.
    pub overhead: u32,
    /// The additional overhead of a record with a key.
    pub key_overhead: u32,
    /// How key and data lengths are counted.
    pub formula: Formula,
    /// The data area the storage control writes for a record of data
    /// length 0, an end-of-file record, which the capacity formula charges
    /// in place of the 0 ([3880] pp. 5-6, 5-7; D201): one byte of zeros
    /// on the 3330, the 3340 and the 3350, on the 3830 as on the 3880
    /// ([1592] p. 68), whose formulas count the DL of the count, 0; 32 on
    /// the 3375; 20 on the 3380, whose formula charges the same cell for 0
    /// (its 12 bytes of ECC). Zero on the 2314, which writes only its check
    /// bytes ([3599] p. 13), and on the 3390, by its formula. Nothing of it
    /// is stored or transferred: the sector formulas do not count it.
    pub eof: u32,
    /// The number of high cylinder bits in sense byte 6 from bit 1 on
    /// (cylinder 256 in the last of them); the head is in the bits after
    /// them, at most five.
    pub cylinder_bits: u8,
    /// The sector formula: sector of record n =
    /// `(base + Σ_{i<n}(KL + DL + overhead)) / divisor`, with the
    /// overhead for records without and with a key; with `cell` nonzero,
    /// KL (if nonzero) and DL are first rounded as `cell · ⌈(length +
    /// ecc) / cell⌉`.
    pub sector: (u32, u32, u32, u32),
    /// The sectors of a track: Set Sector takes 0 to `sectors - 1`; 255
    /// and, as on Hercules, an argument beyond the last sector lose the
    /// orientation (D74).
    pub sectors: u8,
    /// Record overflow is a feature of the device.
    pub overflow: bool,
    /// The length of the home address written by Write Home Address.
    pub home_address: usize,
    /// The cylinders of alternate tracks: the last ones of `cylinders`
    /// (D199): the 2314's 3, the 3330's 7, the 3340's 1 (module 35) or 2
    /// (module 70), the 3350's 5, the 3375's, the 3380's and the 3390's
    /// as their tables say.
    pub alternates: u16,
    /// Read Sector after a Set Sector, before a record was processed:
    /// the sector set minus this value, or zero if `None` ([1592] p. 48;
    /// [1617]; [3880] p. 4-57).
    pub sector_after_set: Option<u8>,
    /// A seek after a record was processed, and a system reset, clear
    /// the sector Read Sector gives, which is then zero: the 3330 on the
    /// 3830 model 2, behind a 3333 ([1617] p. 40: "If a drive power-on
    /// sequence or system reset occurred, or a Seek or Set Sector command
    /// was executed after a record was processed, this byte is zero";
    /// D233). The 3880 and the 3990 clear it by a system reset alone
    /// ([3880] p. 4-57), the 3830 model 1 by neither ([1592] p. 48).
    pub sector_cleared_by_seek: bool,
    /// The bytes of Sense ID, a command of the 3880 and the 3990 ([3880]
    /// p. 4-59; [3990] 4.10.2).
    pub sense_id: Option<[u8; 7]>,
    /// The 64 bytes of Read Device Characteristics, a command of the 3990
    /// here ([3990] 4.6.12, Appendix A; D130). On the 3880 it comes with
    /// feature 3005 or the extended attachment only, so `None` there: a
    /// command reject.
    pub characteristics: Option<[u8; 64]>,
    /// The seek time over one cylinder and over the full stroke, in
    /// milliseconds; between them it grows linearly.
    pub seek_ms: (u32, u32),
    /// Where the straight line of `seek_ms` is far from the manual's
    /// curve: a broken line through the points of the curve, distance in
    /// cylinders and time in milliseconds, from one cylinder to the full
    /// stroke.
    pub seek_curve: Option<&'static [(u16, u32)]>,
    /// The revolution and the bytes of a track in it, for the drive that
    /// rotates in virtual time (D232).
    pub rotation: Rotation,
    /// The storage control.
    pub control: StorageControl,
}

impl Geometry {
    /// Whether `cylinder` is one of alternate tracks (D199).
    pub fn alternate(&self, cylinder: u16) -> bool {
        (self.cylinders - self.alternates..self.cylinders).contains(&cylinder)
    }

    /// The room a record of key length `kl` and data length `dl` takes on
    /// a track after R0, in the units of [`Self::capacity`], unless it is
    /// the last of the track ([`Self::room_last`]).
    pub fn room(&self, kl: u32, dl: u32) -> u32 {
        let key = if kl == 0 { 0 } else { self.key_overhead };
        let dl = if dl == 0 { self.eof } else { dl };
        match self.formula {
            Formula::Tolerance(factor) => self.overhead + key + (kl + dl) * factor / 512,
            f => {
                let key = if kl == 0 { 0 } else { key + f.area(kl) };
                self.overhead + key + f.area(dl)
            }
        }
    }

    /// The room of the last record of a track: without the tolerance and
    /// the overhead of the gap after it, for a formula with a tolerance.
    pub fn room_last(&self, kl: u32, dl: u32) -> u32 {
        match self.formula {
            Formula::Tolerance(_) => {
                let key = if kl == 0 { 0 } else { self.key_overhead + kl };
                key + dl
            }
            _ => self.room(kl, dl),
        }
    }

    /// Whether records of these key and data lengths, in this order, fit
    /// on a track after R0.
    pub fn fit(&self, lengths: impl IntoIterator<Item = (u32, u32)>) -> bool {
        let mut used = 0u64;
        let mut last = None;
        for (kl, dl) in lengths {
            if let Some((k, d)) = last.replace((kl, dl)) {
                used += u64::from(self.room(k, d));
            }
        }
        if let Some((k, d)) = last {
            used += u64::from(self.room_last(k, d));
        }
        used <= u64::from(self.capacity)
    }

    /// The records of key length `kl` and data length `dl` that fit on a
    /// track after R0, by the capacity formula.
    pub fn records_per_track(&self, kl: u32, dl: u32) -> u32 {
        let last = self.room_last(kl, dl);
        if last > self.capacity {
            return 0;
        }
        1 + (self.capacity - last) / self.room(kl, dl)
    }
}

/// How the capacity and sector formulas count a key or data area.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Formula {
    /// In bytes (the 3330, the 3350).
    Bytes,
    /// In cells: a key (if any) or data area of length L takes
    /// `⌈(L + ecc) / cell⌉` cells (the 3380).
    Cells {
        /// The cell size.
        cell: u32,
        /// The ECC bytes added to an area.
        ecc: u32,
    },
    /// The 3390 in 3390 mode (GX26-4577-0, PDF pp. 10, 11): an area of
    /// length L takes `9 + ⌈(L + 6·⌈(L + 6) / 232⌉ + 6) / 34⌉` cells.
    Ibm3390,
    /// In bytes, with a tolerance of `factor`/512 on the key and data of
    /// every record but the last, which takes its key overhead and lengths
    /// alone (the 2314, [3599] p. 13, Fig. 14: `101 + 534/512·DL`,
    /// `146 + 534/512·(KL + DL)`, the last `DL` or `45 + KL + DL`).
    /// Model choice: the tolerance of each record is truncated to whole
    /// bytes. The table of Fig. 14 agrees with no rounding of the formula;
    /// truncated, every record count of the table fits (with the exact
    /// formula 13 of its 40 do not), at most a byte a record more.
    Tolerance(u32),
}

impl Formula {
    /// The cells or bytes of an area of `length` bytes (a key area of
    /// length 0 takes nothing).
    fn area(self, length: u32) -> u32 {
        match self {
            Self::Bytes => length,
            Self::Cells { cell, ecc } => (length + ecc).div_ceil(cell),
            Self::Ibm3390 => 9 + (length + 6 * (length + 6).div_ceil(232) + 6).div_ceil(34),
            Self::Tolerance(factor) => length * factor / 512,
        }
    }
}

/// The storage control a drive is attached to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StorageControl {
    /// The 3830 models 1 and 2 ([1592], [1617]).
    S3830,
    /// The 3880 ([3880]): a seek ends at once and the arm moves later,
    /// Sense ID, Read Multiple Count, Key and Data; more commands reset
    /// the orientation.
    S3880,
    /// The 3990 model 2, synchronous (D130), with the CKD command set of
    /// the 3880 (GA32-0098-1 p. 44; GA32-0100-1 pp. 110, 111) and Read
    /// Device Characteristics ([3990] 4.6.12): each channel program must
    /// address a cylinder (Seek, Seek Cylinder, Recalibrate or Read IPL)
    /// before a Seek Head or an access to the track, and sense is 32
    /// bytes in the 24-byte compatibility format (D190). Its own commands
    /// (Define Extent, Locate Record, Read Configuration Data, Reset
    /// Allegiance and the others of D144 and D145) are in the modules
    /// `eckd` and `subsystem`.
    S3990,
    /// The storage control of the 2314 ([3599] pp. 19, 66): the commands
    /// of the 3830 without rotational position sensing (Set Sector, Read
    /// Sector), and six sense bytes of its own (p. 25).
    S2314,
}

impl StorageControl {
    /// Behaves as the 3880 does where it differs from the 3830.
    fn like_3880(self) -> bool {
        matches!(self, Self::S3880 | Self::S3990)
    }
}

/// The 3330 models 1 and 2: 404 cylinders and 7 alternates, 19 heads
/// ([1592] pp. 3, 6, 8).
pub const IBM_3330: Geometry = Geometry {
    name: "3330",
    image_type: 0x30,
    cylinders: 411,
    normal: 411,
    heads: 19,
    capacity: 13_165,
    overhead: 135,
    key_overhead: 56,
    formula: Formula::Bytes,
    eof: 1,
    cylinder_bits: 1,
    sector: (237, 105, 135, 191),
    sectors: 128,
    overflow: true,
    home_address: 5,
    alternates: 7,
    sector_after_set: Some(3),
    sector_cleared_by_seek: false,
    sense_id: None,
    characteristics: None,
    seek_ms: (10, 55),
    seek_curve: None,
    // 16.7 ms a revolution ([1592]); 128 sectors of 105 bytes (D232 Q2).
    rotation: Rotation {
        micros: 16_700,
        bytes: 128 * 105,
        halves: false,
        layout: None,
    },
    control: StorageControl::S3830,
};

/// The 3330 model 11: 808 cylinders and 7 alternates ([1615] pp. 1, 6,
/// 7).
pub const IBM_3330_11: Geometry = Geometry {
    name: "3330-11",
    cylinders: 815,
    normal: 815,
    cylinder_bits: 2,
    // On the 3830 model 2, behind a 3333 model 11 ([1615] pp. 1, 2;
    // [1617] p. 40; D233).
    sector_after_set: None,
    sector_cleared_by_seek: true,
    ..IBM_3330
};

/// A 3330 on the 3830 model 2, behind a 3333 ([1615] pp. 1, 2: "3330
/// Models 1 or 2" on a 3333 model 1, the 3330 model 11 on a 3333 model
/// 11), as the control unit's `model` in `cpc.toml` says (D233): Read
/// Sector gives zero after Set Sector, and after a seek or a system reset
/// that follows a processed record ([1617] p. 40). The 3330 model 11 is
/// one already; another drive is unchanged, as the 3340 and the 3344 have
/// the model 2's rules of their own (minus 3 after Set Sector, [1617] p.
/// 40).
pub const fn on_3830_model_2(g: Geometry) -> Geometry {
    if g.image_type != 0x30 {
        return g;
    }
    Geometry {
        sector_after_set: None,
        sector_cleared_by_seek: true,
        ..g
    }
}

/// The 3350 in native mode on the 3880: 555 cylinders and 5 alternates,
/// 30 heads, 19,069 bytes per track ([CARD] panel 2 of GX20-1983-0;
/// GA26-1638-0 p. 4; [3880] pp. 4-5, 4-6, 5-10, 4-72).
pub const IBM_3350: Geometry = Geometry {
    name: "3350",
    image_type: 0x50,
    cylinders: 560,
    normal: 560,
    heads: 30,
    capacity: 19_254,
    overhead: 185,
    key_overhead: 82,
    formula: Formula::Bytes,
    eof: 1,
    cylinder_bits: 2,
    sector: (389, 156, 187, 267),
    sectors: 128,
    overflow: true,
    home_address: 11,
    alternates: 5,
    sector_after_set: Some(4),
    sector_cleared_by_seek: false,
    // Storage control 3880 model 1, 2 or 4, device 3350.
    sense_id: Some([0xFF, 0x38, 0x80, 0x01, 0x33, 0x50, 0x00]),
    characteristics: None,
    seek_ms: (10, 55),
    seek_curve: None,
    // 16.7 ms a revolution (GX20-1983-0); 128 sectors of 156 bytes (D232
    // Q2).
    rotation: Rotation {
        micros: 16_700,
        bytes: 128 * 156,
        halves: false,
        layout: None,
    },
    control: StorageControl::S3880,
};

/// The 3340 with the 3348 data module 35 on the 3830 model 2: 348
/// cylinders of data and one of alternate tracks, which a program reaches
/// ([1617] pp. 16-18: cylinders 0-348, heads 0-11; [1619] pp. 6, 16), 12
/// heads, 8,535 bytes per track after a standard R0 with an overhead of
/// 167 bytes a record and 242 with a key ([1619] p. 9); record overflow
/// (p. 8); Write Home Address of seven bytes, two of skip displacement
/// first ([1617] p. 46); 64 sectors, the sector of record n
/// `(353 + Σ(KL + DL + C)) / 140` ([1617] p. 63; [3880] p. 5-9); Read
/// Sector after Set Sector with no record processed the sector set minus
/// 3 ([1617] p. 40; [3880] p. 4-57); access from 10 ms for one cylinder to
/// 50 ms for the full stroke ([1619] p. 16). The CE and SA cylinders
/// (349, 350) are reached on the 3880 with Set File Mask bit 5, as far as
/// the image has them ([3880] p. 4-6; D204), and not on the 3830 model 2
/// (D132). Model choices: the RPS feature is installed (optional on the 3340, [1617]
/// p. 63; sense byte 2 bit 0 one); the sector of Read Sector after a Set
/// Sector 0 to 2 wraps around the 64 sectors.
pub const IBM_3340_35: Geometry = Geometry {
    name: "3340-35",
    image_type: 0x40,
    cylinders: 349,
    normal: 349,
    heads: 12,
    capacity: 8535,
    overhead: 167,
    key_overhead: 75,
    formula: Formula::Bytes,
    eof: 1,
    cylinder_bits: 2,
    sector: (353, 140, 167, 242),
    sectors: 64,
    overflow: true,
    home_address: 7,
    alternates: 1,
    sector_after_set: Some(3),
    sector_cleared_by_seek: false,
    sense_id: None,
    characteristics: None,
    seek_ms: (10, 50),
    seek_curve: None,
    // 20.24 ms a revolution, two logical tracks of 64 sectors of 140
    // bytes in it ([1619] pp. 6, 17; D232 Q2, Q9).
    rotation: Rotation {
        micros: 20_240,
        bytes: 64 * 140,
        halves: true,
        layout: None,
    },
    control: StorageControl::S3830,
};

/// The 3340 with the 3348 data module 70: 696 cylinders of data and two of
/// alternate tracks ([1617] pp. 16-18: cylinders 0-697; [1619] p. 6), the
/// CE and SA cylinders 698 to 700 as for [`IBM_3340_35`]; otherwise as
/// [`IBM_3340_35`].
pub const IBM_3340_70: Geometry = Geometry {
    name: "3340-70",
    cylinders: 698,
    normal: 698,
    alternates: 2,
    ..IBM_3340_35
};

/// The 3340 with the 3348 data module 70F (D207): "the same
/// characteristics as the 3348-70 except that cylinders 1 through 5 are
/// accessed by the fixed heads" ([1619] p. 6; [1979] p. 2), with zero
/// access time ([1619] pp. 3, 16; `Dasd::fixed_heads`); sense byte 2
/// bits 5-7 110 ([1619] p. 35; [3880] p. 10-5). Model choice: the drive
/// that holds it has the fixed head feature.
pub const IBM_3340_70F: Geometry = Geometry {
    name: "3340-70F",
    ..IBM_3340_70
};

/// One logical volume of a 3344 drive (D207): "equivalent in capacity and
/// format to four logical 3348 Model 70 volumes" ([1619] p. 2; [1979] p.
/// 2: "The 3344 always operates in 3340 compatibility mode"), each with an
/// address of its own ([`ibm_3344_address`]); RPS standard ([1619] pp. 3,
/// 27). The image is a 3340-70 image. On the 3830 model 2 and the 3880
/// ([1619] pp. 4, 16; [3880] pp. 1-2, 1-7); the CE and SA cylinders
/// 2,800-2,805 on the 3880 after the image's 698 (`Dasd::image_cylinder`).
pub const IBM_3344: Geometry = Geometry {
    name: "3344",
    ..IBM_3340_70
};

/// The primary address of a 3344 model B2F (D207): "The 3344 Model B2F
/// has 10 logical cylinders (numbers 1-10) with zero access time. The
/// fixed head capacity is associated with the first of the four logical
/// 3348 Model 70 volumes on each drive" ([1979] p. 2; [1619] p. 3). Its
/// secondary addresses are [`IBM_3344`]'s.
pub const IBM_3344_B2F: Geometry = Geometry {
    name: "3344-B2F",
    ..IBM_3344
};

/// Whether `g` is a 3344's logical volume (D207).
const fn is_3344(g: &Geometry) -> bool {
    let name = g.name.as_bytes();
    name.len() >= 4 && name[0] == b'3' && name[1] == b'3' && name[2] == b'4' && name[3] == b'4'
}

/// A 3344's logical address on its storage director (D207).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Address3344 {
    /// The string, 0 or 2.
    pub string: u8,
    /// The physical drive on the string, as the drive address of the
    /// primary address.
    pub drive: u8,
    /// The first of the drive's four logical volumes.
    pub primary: bool,
}

/// The 3344's logical address `unit`, the unit address's bits 2-7 ("Bits
/// 2 through 7 of byte 3 specify the logical device (a maximum of 64) and
/// bits 0 and 1 the storage control address", [1619] p. 16), by [3880]
/// Fig. A-3 (p. A-5) and [1619] Fig. 3 (p. 5), the 64 addresses of a 3830
/// model 2 or a 3880's storage director (D207):
/// - primaries: string 0's drives 2-7 at X'02'-X'07'; string 2's drives
///   0 and 1 at X'10' and X'11' ([1619] prints the string's drives "2 3 0
///   1 4 5 6 7"), its drives 4-7 at X'14'-X'17';
/// - secondaries ("Bit 2, the secondary address bit, is used to indicate a
///   second or subsequent logical address on a physical drive", [3880] p.
///   A-2): X'20', X'28' and X'30' plus the drive for string 0's drives and
///   string 2's drives 0 and 1; X'1C'-X'1F', X'38'-X'3B' and X'3C'-X'3F'
///   for string 2's drives 4-7.
///
/// `None` for an address no 3344 has: a 3340's (the 3340-A2s at X'00',
/// X'01', X'12', X'13', string 1 at X'08'-X'0F', string 3 at X'18'-X'1B').
pub const fn ibm_3344_address(unit: u8) -> Option<Address3344> {
    let a = unit & 0x3F;
    let (string, drive, primary) = match a {
        0x02..=0x07 => (0, a, true),
        0x10 | 0x11 | 0x14..=0x17 => (2, a & 7, true),
        0x20..=0x37 if a & 7 >= 2 => (0, a & 7, false),
        0x20..=0x37 => (2, a & 7, false),
        0x1C..=0x1F | 0x38..=0x3F => (2, 4 + (a & 3), false),
        _ => return None,
    };
    Some(Address3344 {
        string,
        drive,
        primary,
    })
}

/// A 3340 or a 3330 on the 3880 instead of the 3830 ([3880] pp. 1-7, 4-58,
/// 4-59, Fig. 4-3), with the 3880's command set:
/// - the 3340 (D132): Sense ID FF 3880 01 3340 and the data module, 01
///   for the 35, 02 for the 70 and the 70F (Fig. 4-3 has rows for the 35
///   and the 70 MB data module only; D207);
/// - the 3344 (D207): FF 3880 01 3344 00;
/// - the 3330 and the 3333 (D206): Sense ID FF 3880 01 3330 and the
///   model, 01 for the models 1 and 2, 11 for the model 11 (the 3333 has
///   no row of its own); Read Sector after a Set Sector with no record
///   processed gives the sector set minus four ([3880] p. 4-57).
///
/// Byte 3 is X'01', as on each 3880 model that attaches these, the models
/// 1, 2 and 4 (Fig. 4-3, note 1); the model in `cpc.toml` (D209) changes
/// nothing a program sees.
pub const fn on_3880(g: Geometry) -> Geometry {
    let (device, model, sector_after_set) = match g.image_type {
        0x30 if g.cylinders > 500 => (0x30, 0x11, Some(4)),
        0x30 => (0x30, 0x01, Some(4)),
        _ if is_3344(&g) => (0x44, 0x00, g.sector_after_set),
        _ if g.cylinders > 400 => (0x40, 0x02, g.sector_after_set),
        _ => (0x40, 0x01, g.sector_after_set),
    };
    Geometry {
        sense_id: Some([0xFF, 0x38, 0x80, 0x01, 0x33, device, model]),
        sector_after_set,
        sector_cleared_by_seek: false,
        control: StorageControl::S3880,
        ..g
    }
}

/// The 3375 on the 3880 (D134): one access mechanism of the two of an
/// HDA, each a device with its own address ([1666] folios 26, 27; [3880]
/// p. A-6); 959 data cylinders and the alternate cylinder 959, which a
/// program reaches ([1666] folios 22, 27; [3880] p. 4-6: up to 959), and
/// which are a full image; 12 heads; 35,616 bytes per track in 1,125
/// segments of 32 bytes after a standard R0, a record taking 12 segments
/// and 17 with a key, its key and data rounded up to segments ([1666]
/// folios 7, 8); an end-of-file record's data area of 32 bytes of zeros
/// ([3880] pp. 5-6, 5-7); no record overflow ([1666] folios 14, 18);
/// Write Home Address of five bytes; 196 sectors, the sector of record n
/// `(832 + Σ(KL* + DL* + C)) / 192`, KL* and DL* rounded up to 32 and C
/// 384 or 544 ([3880] pp. 4-16, 5-10); Sense ID FF 3880 01 3375 00, without
/// the speed matching buffer ([3880] Fig. 4-3). The CE and SA cylinders
/// (960, 961) are reached with Set File Mask bit 5, as far as the image
/// has them ([3880] p. 4-6; D204). Model choices: Read
/// Sector after a Set Sector with no record processed gives 0
/// (unpredictable, [3880] p. 4-57); the seek time grows linearly from 10
/// ms for one cylinder to 37 ms for the full stroke, 19 ms at a third of
/// it, the average of [1666] folio 1.
pub const IBM_3375: Geometry = Geometry {
    name: "3375",
    image_type: 0x75,
    cylinders: 960,
    normal: 960,
    heads: 12,
    capacity: 1125,
    overhead: 12,
    key_overhead: 5,
    formula: Formula::Cells { cell: 32, ecc: 0 },
    eof: 32,
    cylinder_bits: 2,
    sector: (832, 192, 384, 544),
    sectors: 196,
    overflow: false,
    home_address: 5,
    alternates: 1,
    sector_after_set: None,
    sector_cleared_by_seek: false,
    sense_id: Some([0xFF, 0x38, 0x80, 0x01, 0x33, 0x75, 0x00]),
    characteristics: None,
    seek_ms: (10, 37),
    seek_curve: None,
    // 20.2 ms a revolution ([1666]); 196 sectors of 192 bytes (D232 Q2).
    rotation: Rotation {
        micros: 20_200,
        bytes: 196 * 192,
        halves: false,
        layout: None,
    },
    control: StorageControl::S3880,
};

/// The 3375's images (D134): up to the SA cylinder, 962 cylinders
/// (Hercules' `dasdinit -a`); a larger one is refused (D131).
pub const MODELS_3375: [Model; 1] = [Model {
    id: "1",
    geometry: IBM_3375,
    span: 962,
    by_size: true,
}];

/// The 3380 models A04, AA4 and B04 on the 3880: 885 cylinders and 1
/// alternate, 15 heads, 47,476 bytes per track in 1,499 cells of 32 bytes
/// after a standard R0 ([1664] pp. 20, 38, 72, 73; GC26-4491-2 pp. 21, 100;
/// [3880] pp. 4-6, 4-16, 4-59, 5-10). No record overflow ([1664] p. 23).
/// Sense ID byte 3 is X'03', as on a 3880 model 3 and a model 2's
/// director of 3380s alike (Fig. 4-3, note 1; D209). Model choices: the
/// 3380 is an AA4 (byte 6 X'02'); Read Sector after Set Sector without a
/// record processed gives 0 (unpredictable, [3880] p. 4-57).
pub const IBM_3380: Geometry = Geometry {
    name: "3380",
    image_type: 0x80,
    cylinders: 886,
    normal: 886,
    heads: 15,
    capacity: 1499,
    overhead: 15,
    key_overhead: 7,
    formula: Formula::Cells { cell: 32, ecc: 12 },
    eof: 20,
    cylinder_bits: 3,
    sector: (1248, 224, 480, 704),
    sectors: 222,
    overflow: false,
    home_address: 5,
    alternates: 1,
    sector_after_set: None,
    sector_cleared_by_seek: false,
    sense_id: Some([0xFF, 0x38, 0x80, 0x03, 0x33, 0x80, 0x02]),
    characteristics: None,
    seek_ms: (10, 55),
    seek_curve: None,
    // 16.7 ms a revolution ([1664] p. 20); 222 sectors of 224 bytes
    // (D232 Q2).
    rotation: Rotation {
        micros: 16_700,
        bytes: 222 * 224,
        halves: false,
        layout: None,
    },
    control: StorageControl::S3880,
};

/// The 3390 model 1 in 3390 mode on the 3990 model 2: 1,113 primary
/// cylinders, which a program reaches, and one of alternate tracks, which
/// it does not (1,114 in a full image; [3990] Table 164; D131), 15 heads,
/// 56,664 bytes per track in 1,729 cells of 34 bytes after a standard R0
/// (GX26-4577-0, PDF pp. 8, 10, 11; [3990] Tables 162, 163); a record
/// takes 10 cells and its areas by [`Formula::Ibm3390`], which is the
/// manual's formula X'02' with the factors of Table 162. No record
/// overflow. 224 sectors, the sector of a record
/// `(C0 + 2·F7 + bytes of the records before it after R0) / (F1·F8)` =
/// `(1428 + 238 + 34 · cells) / 272` ([3990] 4.6.12.1, Table 162; D130).
/// Sense ID FF 3990 C2 3390 02 ([3990] 4.10.2, Table 34: a 3990 model 2,
/// synchronous; the device model of GC23-0549-0 p. 27), seven of its
/// twelve bytes (N40). 32 sense bytes in the 24-byte compatibility format
/// ([3990] 5.0, 5.2; D131, D190).
pub const IBM_3390: Geometry = Geometry {
    name: "3390",
    image_type: 0x90,
    cylinders: 1114,
    normal: 1113,
    heads: 15,
    capacity: 1729,
    overhead: 10,
    key_overhead: 0,
    formula: Formula::Ibm3390,
    eof: 0,
    cylinder_bits: 3,
    sector: (1428 + 2 * 119, 34 * 8, 10 * 34, 10 * 34),
    sectors: 224,
    overflow: false,
    home_address: 5,
    alternates: 1,
    sector_after_set: None,
    sector_cleared_by_seek: false,
    sense_id: Some([0xFF, 0x39, 0x90, 0xC2, 0x33, 0x90, 0x02]),
    characteristics: Some(RDC_3390_1),
    seek_ms: (10, 55),
    seek_curve: None,
    // 14.1 ms a revolution (GX26-4577-0); 224 sectors of 272 bytes, a
    // byte time 2.9 % above the printed rate (D232 Q2, Q3 (a)).
    rotation: Rotation {
        micros: 14_100,
        bytes: 224 * 272,
        halves: false,
        layout: None,
    },
    control: StorageControl::S3990,
};

/// The fields of a column of [3990] Appendix A in which the models of the
/// 3380 (Table 159) or of the 3390 in 3390 mode (Table 162) differ. Their
/// other bytes are the family's, with the rows of a 3990 model 2,
/// synchronous (D130). The first alternate cylinder (bytes 28-29) is the
/// number of primary cylinders in every column.
struct Column {
    /// Byte 5: the device model.
    model: u8,
    /// Byte 6: the facilities of the device (bytes 7-9 are the family's).
    facilities: u8,
    /// Byte 11: the device type code.
    type_code: u8,
    /// Bytes 12-13: the primary cylinders.
    primary: u16,
    /// Bytes 30-31: the alternate tracks.
    alternate_tracks: u16,
    /// Bytes 32-33 and 34-35: the first diagnostic cylinder, its tracks.
    diagnostic: (u16, u16),
    /// Bytes 36-37 and 38-39: the first device-support cylinder, its
    /// tracks (X'FFFD' for the 3380 A, D and J).
    support: (u16, u16),
    /// Bytes 40 and 41: the MDR and the OBR record IDs.
    records: (u8, u8),
}

impl Column {
    /// The 64 bytes of the column for a 3990 model 2, synchronous.
    const fn rdc(&self, family: &[u8; 64]) -> [u8; 64] {
        const fn put(b: &mut [u8; 64], at: usize, v: u16) {
            let [h, l] = v.to_be_bytes();
            b[at] = h;
            b[at + 1] = l;
        }
        let mut b = *family;
        b[5] = self.model;
        b[6] = self.facilities;
        b[11] = self.type_code;
        put(&mut b, 12, self.primary);
        put(&mut b, 28, self.primary);
        put(&mut b, 30, self.alternate_tracks);
        put(&mut b, 32, self.diagnostic.0);
        put(&mut b, 34, self.diagnostic.1);
        put(&mut b, 36, self.support.0);
        put(&mut b, 38, self.support.1);
        b[40] = self.records.0;
        b[41] = self.records.1;
        b
    }

    /// The cylinders through the last alternate, diagnostic or
    /// device-support cylinder of the model ([3990] Tables 160 and 163;
    /// X'FFFD' left aside): the largest image the model takes (D131).
    const fn span(&self) -> u16 {
        const fn end(first: u16, tracks: u16) -> u16 {
            first + tracks.div_ceil(15)
        }
        let mut span = end(self.primary, self.alternate_tracks);
        let d = end(self.diagnostic.0, self.diagnostic.1);
        if d > span {
            span = d;
        }
        if self.support.0 != 0xFFFD {
            let s = end(self.support.0, self.support.1);
            if s > span {
                span = s;
            }
        }
        span
    }
}

/// The bytes of Read Device Characteristics that the 3390 models in 3390
/// mode share on a 3990 model 2, synchronous: [3990] Appendix A, Table 162,
/// the rows "Mod 1 and 2 sync" (byte 2, printed a row above its label;
/// read by Table 159 and Table 34), "Model 2" (bytes 6-9 and 42) and
/// "Model 1 & 2 sync" (bytes 43 and 47); bytes 5, 6, 11-13, 28-41 are the
/// model's ([`Column`]). Byte 6 announces reads in a Locate Record
/// domain, which Ferrite's 3990 has (D144 step 1); byte 9 announces Reset
/// Allegiance, which it has too (D144 step 2).
const RDC_3390: [u8; 64] = [
    0x39, 0x90, // 0-1: storage control type 3990
    0xC2, // 2: model 1 and 2, synchronous
    0x33, 0x90, // 3-4: device type 3390
    0x00, // 5: the device model
    0xD0, 0x00, 0x00, 0x02, // 6-9: facilities, "Model 2"
    0x20, // 10: device class code
    0x00, // 11: the device type code
    0x00, 0x00, // 12-13: the primary cylinders
    0x00, 0x0F, // 14-15: 15 tracks per cylinder
    0xE0, // 16: 224 sectors
    0x00, 0xE5, 0xA2, // 17-19: track length 58,786
    0x05, 0x94, // 20-21: HA and R0, 1,428
    0x02, // 22: track capacity formula X'02'
    0x22, // 23: F1, 34
    0x13, 0x09, // 24-25: F2 19, F3 9
    0x06, 0x74, // 26-27: F4 6, F5 116
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, // 28-39: the model's
    0x00, 0x00, // 40-41: the model's
    0x05, // 42: control unit type code, model 2
    0x00, // 43: Read Trackset parameter length, synchronous
    0xDF, 0xEE, // 44-45: maximum record zero length 57,326
    0x00, // 46: reserved
    0x00, // 47: track set size, synchronous
    0x06, // 48: F6
    0x77, 0x08, // 49-50: F7 119, F8 8
    0, 0, 0, 0, 0, 0,    // 51-56: reserved
    0x00, // 57: Read Device OBR code (RAMAC only)
    0, 0, 0, 0, 0, 0, // 58-63: reserved
];

/// The bytes of Read Device Characteristics that the 3380 models share on
/// a 3990 model 2, synchronous: [3990] Appendix A, Table 159, the rows
/// "Model 1 and 2 sync", "3990 Models 1 and 2" (bytes 7-9), "Model 2" and
/// "Model 1 & 2 sync"; bytes 5, 6, 11-13, 28-41 are the model's
/// ([`Column`]; byte 41 of the 3380A is printed "OE", read X'0E'). Bytes
/// 6 and 9 as for the 3390: the domain's reads and Reset Allegiance are
/// there.
const RDC_3380: [u8; 64] = [
    0x39, 0x90, // 0-1: storage control type 3990
    0xC2, // 2: model 1 and 2, synchronous
    0x33, 0x80, // 3-4: device type 3380
    0x00, // 5: the device model
    0x00, 0x00, 0x00, 0x03, // 6-9: facilities, "3990 Models 1 and 2"
    0x20, // 10: device class code
    0x0E, // 11: device type code
    0x00, 0x00, // 12-13: the primary cylinders
    0x00, 0x0F, // 14-15: 15 tracks per cylinder
    0xDE, // 16: 222 sectors
    0x00, 0xBB, 0x60, // 17-19: track length 47,968
    0x04, 0x40, // 20-21: HA and R0, 1,088
    0x01, // 22: track capacity formula X'01'
    0x20, // 23: F1, 32
    0x01, 0xEC, // 24-25: F2, 492
    0x00, 0xEC, // 26-27: F3, 236
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, // 28-39: the model's
    0x00, 0x00, // 40-41: the model's
    0x05, // 42: control unit type code, model 2
    0x00, // 43: Read Trackset parameter length, synchronous
    0xBB, 0x74, // 44-45: maximum record zero length 47,988
    0x00, // 46: reserved
    0x00, // 47: track set size, synchronous
    0x00, // 48: F6
    0x50, 0x07, // 49-50: F7 80, F8 7
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, // 51-63: reserved
];

/// The columns of Table 159: the 3380 A (A04, AA4, B04), D, E, J and K.
const C3380_A: Column = Column {
    model: 0x02,
    facilities: 0x50,
    type_code: 0x0E,
    primary: 885,
    alternate_tracks: 15,
    diagnostic: (886, 15),
    support: (0xFFFD, 15),
    records: (0x14, 0x0E),
};
const C3380_D: Column = Column {
    model: 0x06,
    records: (0x1C, 0x1E),
    ..C3380_A
};
const C3380_E: Column = Column {
    model: 0x0A,
    primary: 1770,
    diagnostic: (1771, 15),
    support: (1780, 30),
    records: (0x1B, 0x2E),
    ..C3380_A
};
const C3380_J: Column = Column {
    model: 0x16,
    facilities: 0xD0,
    records: (0x21, 0x21),
    ..C3380_A
};
const C3380_K: Column = Column {
    model: 0x1E,
    facilities: 0xD0,
    primary: 2655,
    diagnostic: (2658, 15),
    support: (2667, 45),
    records: (0x23, 0x23),
    ..C3380_A
};

/// The columns of Table 162 in 3390 mode: the 3390 models 1, 2, 3 and 9.
const C3390_1: Column = Column {
    model: 0x02,
    facilities: 0xD0,
    type_code: 0x26,
    primary: 1113,
    alternate_tracks: 15,
    diagnostic: (1115, 15),
    support: (1153, 30),
    records: (0x26, 0x26),
};
const C3390_2: Column = Column {
    model: 0x06,
    type_code: 0x27,
    primary: 2226,
    diagnostic: (2228, 15),
    support: (2265, 30),
    records: (0x27, 0x27),
    ..C3390_1
};
const C3390_3: Column = Column {
    model: 0x0A,
    type_code: 0x24,
    primary: 3339,
    diagnostic: (3341, 15),
    support: (3353, 30),
    records: (0x24, 0x24),
    ..C3390_1
};
const C3390_9: Column = Column {
    model: 0x0C,
    type_code: 0x32,
    primary: 10017,
    alternate_tracks: 45,
    diagnostic: (10023, 180),
    support: (10059, 90),
    records: (0x32, 0x32),
    ..C3390_1
};

const RDC_3390_1: [u8; 64] = C3390_1.rdc(&RDC_3390);
const RDC_3380_A: [u8; 64] = C3380_A.rdc(&RDC_3380);

/// A model of the 3380 or the 3390 on the 3990 model 2 ([3990] Tables
/// 159-164; D131): Sense ID byte 6 and the column of Read Device
/// Characteristics; the cylinders of a full image are the primary and the
/// alternate cylinders, those a program reaches the normal access
/// authorization's (Table 161: through the alternate cylinder; Table 164:
/// the primary cylinders only).
const fn model_3990(
    base: Geometry,
    name: &'static str,
    column: &Column,
    family: &[u8; 64],
) -> Geometry {
    let full = column.primary + column.alternate_tracks.div_ceil(15);
    let normal = if base.image_type == 0x90 {
        column.primary
    } else {
        full
    };
    let mut id = [0xFF, 0x39, 0x90, 0xC2, 0, 0, 0];
    id[4] = family[3];
    id[5] = family[4];
    id[6] = column.model;
    Geometry {
        name,
        cylinders: full,
        normal,
        alternates: column.alternate_tracks.div_ceil(15),
        sense_id: Some(id),
        characteristics: Some(column.rdc(family)),
        control: StorageControl::S3990,
        ..base
    }
}

/// The 3380 D (AD4, BD4) on the 3990: the A's geometry.
pub const IBM_3380_D: Geometry = model_3990(IBM_3380, "3380-D", &C3380_D, &RDC_3380);
/// The 3380 E (AE4, BE4) on the 3990: 1,770 primary cylinders.
pub const IBM_3380_E: Geometry = model_3990(IBM_3380, "3380-E", &C3380_E, &RDC_3380);
/// The 3380 J (AJ4, BJ4) on the 3990: the A's geometry.
pub const IBM_3380_J: Geometry = model_3990(IBM_3380, "3380-J", &C3380_J, &RDC_3380);
/// The 3380 K (AK4, BK4) on the 3990: 2,655 primary cylinders.
pub const IBM_3380_K: Geometry = model_3990(IBM_3380, "3380-K", &C3380_K, &RDC_3380);
/// The 3390 model 2 in 3390 mode: 2,226 primary cylinders.
pub const IBM_3390_2: Geometry = model_3990(IBM_3390, "3390-2", &C3390_2, &RDC_3390);
/// The 3390 model 3 in 3390 mode: 3,339 primary cylinders.
pub const IBM_3390_3: Geometry = model_3990(IBM_3390, "3390-3", &C3390_3, &RDC_3390);
/// The 3390 model 9 in 3390 mode: 10,017 primary cylinders and three of
/// alternate tracks.
pub const IBM_3390_9: Geometry = model_3990(IBM_3390, "3390-9", &C3390_9, &RDC_3390);

/// The 2314 (A series): 200 cylinders and 3 alternates, 20 heads, 7,294
/// bytes per track after a standard R0, the capacity with the tolerance
/// 534/512 ([3599] pp. 2, 3, 13, Fig. 14; DEVTYPE `00CB0014 1C7E922D
/// 2D010216`, as the format-4 DSCB of MVS/CE's SORTW1 has it); record
/// overflow ([3599] p. 49); access from 25 ms for one cylinder to 130 ms
/// for the full stroke (p. 13, Fig. 15, the A series). Model choice: the
/// time grows linearly between them (the figure gives a curve, 60 ms on
/// the average).
pub const IBM_2314: Geometry = Geometry {
    name: "2314",
    image_type: 0x14,
    cylinders: 203,
    normal: 203,
    heads: 20,
    capacity: 7294,
    overhead: 101,
    key_overhead: 45,
    formula: Formula::Tolerance(534),
    eof: 0,
    cylinder_bits: 1,
    sector: (0, 1, 0, 0),
    sectors: 1,
    overflow: true,
    home_address: 5,
    alternates: 3,
    sector_after_set: None,
    sector_cleared_by_seek: false,
    sense_id: None,
    characteristics: None,
    seek_ms: (25, 130),
    seek_curve: None,
    // 25 ms a revolution, 7,800 bytes at 312,000 a second ([3599]); its
    // own layout (D232 Q2, Q4).
    rotation: Rotation {
        micros: 25_000,
        bytes: 7_800,
        halves: false,
        layout: Some(LAYOUT_2314),
    },
    control: StorageControl::S2314,
};

/// The 2314 model 1 ([3599] pp. 1, 13): a fixed configuration of eight
/// modules and a spare, functionally the same as the A series, with
/// another access curve: 25 ms for one cylinder, 75 ms on the average,
/// 135 ms for the full stroke. The seek time is a broken line through
/// the curve of Fig. 15 (p. 13) as read from the scan, about 2 ms and 2
/// cylinders either way: 67 ms at 26 cylinders, 75 ms at 80; the small
/// wave below 10 cylinders is left out.
pub const IBM_2314_MODEL_1: Geometry = Geometry {
    seek_ms: (25, 135),
    seek_curve: Some(&[(1, 25), (26, 67), (80, 75), (202, 135)]),
    ..IBM_2314
};

/// A geometry on the 3990 instead of its own storage control: Sense ID
/// bytes 1 to 3 are those of a 3990 model 2, synchronous ([3990] 4.10.2,
/// Table 34), and Read Device Characteristics that of the 3990's table
/// for the device: the 3380 A04, AA4 and B04 by Table 159 (D130).
pub const fn on_3990(g: Geometry) -> Geometry {
    let mut id = match g.sense_id {
        Some(id) => id,
        None => [0xFF, 0, 0, 0, 0, 0, 0],
    };
    id[1] = 0x39;
    id[2] = 0x90;
    id[3] = 0xC2;
    let characteristics = match g.image_type {
        0x80 => Some(RDC_3380_A),
        _ => g.characteristics,
    };
    Geometry {
        control: StorageControl::S3990,
        sense_id: Some(id),
        characteristics,
        ..g
    }
}

/// How a 3380 attaches to a 3880 model 3 ([3880] pp. 1-8, 1-9; D203).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Attachment3380 {
    /// The 3380 Attachment: the A04, AA4 and B04 only.
    Base,
    /// The 3380 Extended Attachment (#8173 with #9208): the AA4/B04, the
    /// AD4/BD4 and the AE4/BE4, with Read Device Characteristics.
    Extended,
    /// The 3380 AJ4/AK4 Attachment, feature 3005: the AD4/BD4, AE4/BE4,
    /// AJ4/BJ4 and AK4/BK4, with Read Device Characteristics and the
    /// authorization modes of Set File Mask's bits 5 and 6.
    Feature3005,
}

/// A 3380 model on a 3880 model 3 with `attachment` (D203; [3880] pp.
/// 1-8, 1-9, 4-58, 4-59, 4-69 to 4-71). Sense ID FF 3880 03 3380 and the
/// model's byte 6, byte 3 X'05' with feature 3005 (note 3). Read Device
/// Characteristics by Fig. 4-4 with either feature: bytes 3-5 and 10-41
/// are those of the 3990's Table 159 (D131) in every column; byte 6 is
/// X'80' for the J and K and zero for the others; byte 2 is the model 3's
/// X'03', with feature 3005 X'05' and byte 42 X'09' and bytes 44-45
/// X'BB74'; the rest is zero. Model choices: Sense ID byte 6 and RDC byte
/// 5 of the J and K are X'16' and X'1E', as Fig. 4-4 and the 3990's Table
/// 34 have them, where Fig. 4-3's note 5 prints X'12' and X'1A'; and the
/// A does not attach with feature 3005, for which Fig. 4-4 gives it no
/// values ("N/A") and p. 1-9 continues the AD4 and AE4 only.
pub fn on_3880_3380(model: &Model, attachment: Attachment3380) -> Result<Geometry, String> {
    let name = model.geometry.name;
    let attaches = match attachment {
        Attachment3380::Base => model.id == "A",
        Attachment3380::Extended => matches!(model.id, "A" | "D" | "E"),
        Attachment3380::Feature3005 => model.id != "A",
    };
    if !attaches {
        return Err(match attachment {
            Attachment3380::Feature3005 => "the 3380 A (A04, AA4, B04) does not attach to a \
                3880 with 3380-aj4-ak4-attachment (feature 3005): GA26-1661-9 gives it no \
                values with the feature (Fig. 4-4) and continues the AD4 and AE4 only (p. \
                1-9)"
                .to_string(),
            Attachment3380::Extended => {
                format!("the {name} attaches to a 3990, or to a 3880 with 3380-aj4-ak4-attachment")
            }
            Attachment3380::Base => format!(
                "the {name} attaches to a 3990, or to a 3880 with 3380-extended-attachment \
                 or 3380-aj4-ak4-attachment"
            ),
        });
    }
    let feature_3005 = attachment == Attachment3380::Feature3005;
    let unit_model = if feature_3005 { 0x05 } else { 0x03 };
    let byte6 = model.geometry.sense_id.map_or(0x02, |id| id[6]);
    let characteristics = match (attachment, model.geometry.characteristics) {
        (Attachment3380::Base, _) | (_, None) => None,
        (_, Some(table_159)) => Some(rdc_on_3880(&table_159, unit_model)),
    };
    let base = if model.id == "A" {
        IBM_3380
    } else {
        model.geometry
    };
    Ok(Geometry {
        sense_id: Some([0xFF, 0x38, 0x80, unit_model, 0x33, 0x80, byte6]),
        characteristics,
        control: StorageControl::S3880,
        ..base
    })
}

/// Read Device Characteristics of a 3380 on a 3880 by Fig. 4-4 ([3880]
/// pp. 4-70, 4-71; D203): bytes 3-5 and 10-41 those of the 3990's Table
/// 159 (`table_159`, D131); byte 6 its bit 0, X'80' for the J and K; byte
/// 2 the control unit model `unit_model`, with feature 3005 (X'05') byte
/// 42 X'09' and bytes 44-45 X'BB74'; the rest zero.
fn rdc_on_3880(table_159: &[u8; 64], unit_model: u8) -> [u8; 64] {
    let mut b = [0u8; 64];
    b[0] = 0x38;
    b[1] = 0x80;
    b[2] = unit_model;
    b[3..6].copy_from_slice(&table_159[3..6]);
    b[6] = table_159[6] & 0x80;
    b[10..42].copy_from_slice(&table_159[10..42]);
    if unit_model == 0x05 {
        b[42] = 0x09;
        b[44] = 0xBB;
        b[45] = 0x74;
    }
    b
}

/// A 3375, or a 3380 A (A04, AA4, B04), on a 3880 with the speed matching
/// buffer (D210; [3880] pp. 1-5, 1-6, 4-23, 4-26, Fig. 4-3 notes 2 and 3,
/// Fig. 4-4): Sense ID byte 3 X'C1' for the 3375 and X'C3' for the 3380,
/// with which the drive takes Define Extent and Locate Record; the 3380
/// answers Read Device Characteristics with Fig. 4-4's column of the
/// A04/AA4/B04 "With SMB", byte 2 X'C3'. The 3375 keeps command reject:
/// Fig. 4-4 has no 3375. Model choices: the Channel Speed Control switch
/// at high speed (data streaming); at low speed the notes give X'E1' and
/// X'E3', which a channel of a 158 or a 168 would see, and Ferrite's
/// channels have no data rate. Read Device Characteristics by the figure,
/// where p. 4-69's text has the command "supported only by the 3380
/// Extended Attachment feature and the 3880 Model 3 with the 3380 AJ4/AK4
/// Attachment (Feature 3005)"; the alternative is command reject, as
/// without the buffer.
pub fn with_speed_matching_buffer(g: Geometry) -> Geometry {
    let byte3 = if g.image_type == 0x75 { 0xC1 } else { 0xC3 };
    let sense_id = g.sense_id.map(|mut id| {
        id[3] = byte3;
        id
    });
    let characteristics = if g.image_type == 0x80 {
        Some(rdc_on_3880(&RDC_3380_A, 0xC3))
    } else {
        g.characteristics
    };
    Geometry {
        sense_id,
        characteristics,
        ..g
    }
}

/// A model of the 3380 or the 3390 and the images it takes (D131).
#[derive(Clone, Copy, Debug)]
pub struct Model {
    /// The model as IODEVICE's `MODEL=` names it: A, D, E, J, K for the
    /// 3380, 1, 2, 3, 9 for the 3390, 35, 70 for the 3340 (GC28-1027-7 p.
    /// 2-18: "IOCP does not validate the model value"); for the 3375,
    /// which has one, `MODEL=` is not looked at (D134).
    pub id: &'static str,
    /// Its geometry: on the 3990 for the 3380 and the 3390 (the 3380 A's
    /// on the 3880 is [`IBM_3380`]), on the 3830 model 2 for the 3340, on
    /// the 3880 for the 3375.
    pub geometry: Geometry,
    /// The largest image of the model: its cylinders through the last
    /// alternate, diagnostic or device-support cylinder ([3990] Tables
    /// 160, 163).
    pub span: u16,
    /// Chosen by an image's size. The D and the J have the A's size and
    /// are chosen by `MODEL=` only.
    pub by_size: bool,
}

/// The 3380 models, by size.
pub const MODELS_3380: [Model; 5] = [
    Model {
        id: "A",
        geometry: on_3990(IBM_3380),
        span: C3380_A.span(),
        by_size: true,
    },
    Model {
        id: "D",
        geometry: IBM_3380_D,
        span: C3380_D.span(),
        by_size: false,
    },
    Model {
        id: "J",
        geometry: IBM_3380_J,
        span: C3380_J.span(),
        by_size: false,
    },
    Model {
        id: "E",
        geometry: IBM_3380_E,
        span: C3380_E.span(),
        by_size: true,
    },
    Model {
        id: "K",
        geometry: IBM_3380_K,
        span: C3380_K.span(),
        by_size: true,
    },
];

/// The 3390 models in 3390 mode, by size.
pub const MODELS_3390: [Model; 4] = [
    Model {
        id: "1",
        geometry: IBM_3390,
        span: C3390_1.span(),
        by_size: true,
    },
    Model {
        id: "2",
        geometry: IBM_3390_2,
        span: C3390_2.span(),
        by_size: true,
    },
    Model {
        id: "3",
        geometry: IBM_3390_3,
        span: C3390_3.span(),
        by_size: true,
    },
    Model {
        id: "9",
        geometry: IBM_3390_9,
        span: C3390_9.span(),
        by_size: true,
    },
];

/// The 3340's data modules, by size (D132): IODEVICE's `MODEL=` 35 or 70,
/// or else up to the module's SA cylinder ([3880] pp. 4-6, 4-8, 4-10:
/// 350 for the 35, 700 for the 70); the 70F only by name, `model =
/// "70F"` of the device's `[device."nnn"]` in cpc.toml, as IOCP's MODEL=
/// has two characters, its image a 70's (D207, Q10). On the 3830 model 2;
/// [`on_3880`] for the 3880.
pub const MODELS_3340: [Model; 3] = [
    Model {
        id: "35",
        geometry: IBM_3340_35,
        span: 351,
        by_size: true,
    },
    Model {
        id: "70",
        geometry: IBM_3340_70,
        span: 701,
        by_size: true,
    },
    Model {
        id: "70F",
        geometry: IBM_3340_70F,
        span: 701,
        by_size: false,
    },
];

/// The 3344's models (D207): B2 (the default) or B2F, by `model` of the
/// device's `[device."nnn"]` in cpc.toml (IODEVICE's `MODEL=` B2 too;
/// Q10); an image up to the SA cylinder 2,805, the 704th of the image ([3880]
/// pp. 4-6, 4-8, 4-10; `Dasd::image_cylinder`). The B2F's fixed heads
/// are its primary address's ([`IBM_3344_B2F`]). On the 3830 model 2;
/// [`on_3880`] for the 3880.
pub const MODELS_3344: [Model; 2] = [
    Model {
        id: "B2",
        geometry: IBM_3344,
        span: 704,
        by_size: true,
    },
    Model {
        id: "B2F",
        geometry: IBM_3344_B2F,
        span: 704,
        by_size: false,
    },
];

/// The model of `models` for an image of `cylinders` (D131): the one that
/// `model` (IODEVICE's `MODEL=`) names, or else the first, by size, whose
/// span holds the image. An image larger than the model is refused, also
/// one larger than every model, where Ferrite once cut it to the device's
/// cylinders without a word.
pub fn model_of<'m>(
    models: &'m [Model],
    model: Option<&str>,
    cylinders: u32,
) -> Result<&'m Model, String> {
    let family = &models[0].geometry.name[..4];
    let ids = models.iter().map(|m| m.id).collect::<Vec<_>>().join(", ");
    let chosen = match model {
        Some(id) => models
            .iter()
            .find(|m| m.id.eq_ignore_ascii_case(id))
            .ok_or_else(|| format!("{family} model {id:?}: {ids}"))?,
        None => models
            .iter()
            .filter(|m| m.by_size)
            .find(|m| cylinders <= u32::from(m.span))
            .ok_or_else(|| {
                let last = models.iter().map(|m| m.span).max().unwrap_or(0);
                format!(
                    "a {family} image of {cylinders} cylinders is larger than any {family} model ({last})"
                )
            })?,
    };
    if cylinders > u32::from(chosen.span) {
        return Err(format!(
            "a {family} image of {cylinders} cylinders is larger than a {} ({})",
            chosen.geometry.name, chosen.span
        ));
    }
    Ok(chosen)
}

/// Sense byte 0 (p. 86): command reject.
pub const COMMAND_REJECT: u8 = 0x80;
/// Sense byte 0: data check.
pub const DATA_CHECK: u8 = 0x08;
/// Sense byte 0: intervention required.
pub const INTERVENTION_REQUIRED: u8 = 0x40;
/// Sense byte 0: equipment check.
pub const EQUIPMENT_CHECK: u8 = 0x10;
/// Sense byte 0, bit 7, of the 2314: seek check ([3599] p. 25).
pub const SEEK_CHECK: u8 = 0x01;
/// Sense byte 1: invalid track format.
pub const INVALID_TRACK_FORMAT: u8 = 0x40;
/// Sense byte 1: end of cylinder.
pub const END_OF_CYLINDER: u8 = 0x20;
/// Sense byte 1: no record found.
pub const NO_RECORD_FOUND: u8 = 0x08;
/// Sense byte 1: file protected.
pub const FILE_PROTECTED: u8 = 0x04;
/// Sense byte 1 bit 6: write inhibited ([1617] pp. 75, 83; [3880] pp.
/// 8-4, 9-4, 10-4, 11-4, 12-4; [3990] 5.2.1).
pub const WRITE_INHIBITED: u8 = 0x02;
/// Sense byte 1, bit 7: operation incomplete, during record overflow
/// ([3880] pp. 9-3, 9-4).
pub const OPERATION_INCOMPLETE: u8 = 0x01;
/// Sense byte 0, bit 6: track condition check, a defective or alternate
/// track the program is to follow ([1617] folio 82; [3880] p. 10-2;
/// [3599] folio 25; D199 Q2 (b)).
pub const TRACK_CONDITION_CHECK: u8 = 0x02;
/// Sense byte 2, bit 3, on the 3880: environmental data present, bytes 8
/// to 23 hold usage or error statistics, in the format byte 7 gives
/// ([3880] pp. 9-5, 12-5).
pub const ENVIRONMENTAL_DATA_PRESENT: u8 = 0x10;
/// Sense byte 2, bit 4, on the 3880 with the speed matching buffer:
/// intent violation ([3880] pp. 11-5, 12-5; D210).
pub const INTENT_VIOLATION: u8 = 0x08;
/// Sense byte 7 of the 3880's usage statistics: format 6 in bits 0-3, and
/// message 8 in bits 4-7 (the 3350: "3880 offload", p. 9-24; the 3380:
/// the overrun counts of channel A, p. 12-31).
const FORMAT_6_MESSAGE_8: u8 = 0x68;
/// Sense byte 7: format 6, usage and error statistics, message 0.
const FORMAT_6: u8 = 0x60;
/// Sense byte 27 of the 3990, bit 0: the sense bytes are in the 24-byte
/// compatibility format ([3990] 5.2.10, Table 80; D190).
const COMPATIBILITY_FORMAT: u8 = 0x80;
/// Sense byte 27 of the 3990, bit 1: the device address in byte 4 is
/// valid (Table 80).
const DEVICE_ADDRESS_VALID: u8 = 0x40;
/// Sense byte 27 of the 3990, bit 2: the cylinder and head in bytes 29-31
/// are valid (Table 80).
const TRACK_ADDRESS_VALID: u8 = 0x20;

/// Format 0 messages of sense byte 7 (p. 89).
mod message {
    /// "No message": no record found, end of cylinder, file protected and
    /// invalid track format, which the manuals present in sense byte 1
    /// alone, also with operation incomplete (D196). Every format 0 table
    /// prints message 0 as no message ([3880] pp. 8-9, 9-9, 10-8, 11-9;
    /// [1592] Fig. 26) but the 3380's with byte 1 bit 3 off (p. 12-12),
    /// read as misprinted (N111).
    pub const NONE: u8 = 0x00;
    pub const INVALID_COMMAND: u8 = 0x01;
    pub const INVALID_SEQUENCE: u8 = 0x02;
    pub const COUNT_TOO_SHORT: u8 = 0x03;
    pub const INVALID_ARGUMENT: u8 = 0x04;
    /// "Diagnostic read or write command not permitted by the file mask"
    /// (the 3380, [3880] pp. 12-11, 12-12; the 3375, p. 11-9; D204).
    pub const DIAGNOSTIC_NOT_PERMITTED: u8 = 0x05;
    /// "Track Pointer Incorrect": a defective or alternate track whose R0
    /// points to itself, or elsewhere than it may ([1592] Fig. 26; [3880]
    /// pp. 8-9, 9-9, 11-9, 12-12; [3990] 4.4.1; D199 Q2).
    pub const TRACK_POINTER: u8 = 0x0B;
    /// "Defective track" and "Alternate track" ([1617] folio 86; [3880]
    /// pp. 10-8, 10-9): the 3340 and 3344, where the program follows R0
    /// (D199 Q2 (b)).
    pub const DEFECTIVE_TRACK: u8 = 0x0D;
    pub const ALTERNATE_TRACK: u8 = 0x0E;
}

const END: u8 = unit::CHANNEL_END | unit::DEVICE_END;

/// Where the heads are on the track: the area last passed. Without
/// orientation the heads are at the index point.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Position {
    Index,
    HomeAddress,
    Count(usize),
    Key(usize),
    Data(usize),
}

impl Position {
    /// Orientation lost while the track turns on: the record of a search
    /// or Read Count no longer counts, a later command takes the next
    /// record ([3880] p. 4-3 for a No-op between Read Count and Read Data).
    fn passed(self) -> Self {
        match self {
            Self::Count(n) | Self::Key(n) => Self::Data(n),
            p => p,
        }
    }

    /// The record whose count, key or data was passed last.
    fn record(self) -> Option<usize> {
        match self {
            Self::Count(n) | Self::Key(n) | Self::Data(n) => Some(n),
            _ => None,
        }
    }
}

/// The last command, as far as later commands of the chain depend on it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Last {
    Other,
    /// Write HA, or a satisfied Search HA Equal (`searched`, with four
    /// bytes or more): Write R0 may follow.
    HomeAddress {
        searched: bool,
    },
    /// Write R0 or Write CKD: Write CKD and Erase may follow.
    Format,
    /// A satisfied Search ID Equal (`id`) or Search Key Equal on all
    /// bytes; `read` once a Read Data or Read Key and Data followed.
    Equal {
        id: bool,
        read: bool,
    },
    /// Write Data or Write Key and Data after such a search, where Write
    /// CKD and Erase may still follow (`Dasd::update_then_format`).
    Updated,
}

/// The file mask (p. 28).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct FileMask {
    value: u8,
    set: bool,
}

impl FileMask {
    /// Bits 0-1: the write commands permitted.
    fn writes(self) -> u8 {
        self.value >> 6
    }
    /// Bits 3-4: the seeks permitted.
    fn seeks(self) -> u8 {
        (self.value >> 3) & 3
    }
}

/// How a read-only drive rejects a write (D141).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ReadOnly {
    /// The Write Inhibit switch: any write command, before its other
    /// checks, command reject and write inhibited.
    Switch,
    /// The 2314: as a write the file mask inhibits, command reject and
    /// file protected (N58).
    FileMask,
    /// The 3380 and 3390: a valid write command, equipment check and
    /// write inhibited (N59).
    Path,
}

/// The kind of a write, for the file mask.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum WriteKind {
    HomeAddressOrR0,
    Format,
    Update,
}

/// A CKD drive on its storage control.
#[derive(Debug)]
pub struct Dasd<F: Read + Write + Seek> {
    image: CkdImage<F>,
    geometry: Geometry,
    /// The drive address on the storage control (0 to 7).
    drive: u8,
    /// The device number, the unit address and the subsystem identifier
    /// of the 3990's Read Configuration Data and Sense Subsystem Status
    /// (N67).
    number: u16,
    unit: u8,
    ssid: u16,
    /// The allegiance a Reset Allegiance from a served interface reset,
    /// for its byte 0 (N69).
    reset_bits: Option<u8>,
    /// The data a Perform Subsystem Function prepared for the Read
    /// Subsystem Data chained to it (D145); lost with the chain.
    prepared: Option<Vec<u8>>,
    /// The 3375's controller of its string (0 to 3), the device address's
    /// bits 3-4, for sense byte 4 (D134); the 3344's string (D207).
    controller: u8,
    /// The cylinders of the volume: those of the image, at most those of
    /// the device's normal access.
    cylinders: u16,
    /// The cylinder of the last seek argument and the head.
    cylinder: u16,
    head: u16,
    /// The cylinder of the access mechanism: `cylinder`, except after a
    /// seek to a cylinder under fixed heads, which leaves it where it was
    /// (model choice, D207).
    arm: u16,
    /// The track under the heads.
    track: Option<Track>,
    /// The storage the device keeps for the tracks, so that a track read
    /// or written allocates only where the records grow: the track left
    /// last, whose storage the next one read takes, and the records left
    /// over, for the next records parsed or written.
    left: Track,
    spare: Vec<Record>,
    /// The storage of the image of the track written last, which the
    /// image cache gave back for the next one ([`CkdImage::write_track_swap`]).
    written: Vec<u8>,
    /// The storage of the argument of a Search Key and Data or Continue
    /// Scan.
    argument: Vec<u8>,
    position: Position,
    last: Last,
    mask: FileMask,
    /// Index points passed since a read of the home address or data, a
    /// write, a sense or a control command (p. 89).
    indexes: u8,
    /// The record processed last, for Read Sector.
    processed: Option<usize>,
    /// The sector of the last Set Sector, for Read Sector.
    set_sector: Option<u8>,
    sense: [u8; 32],
    later: Option<(u64, u8)>,
    /// The home address flags of the tracks and the sidecar that keeps
    /// them (D199 Q1).
    medium: medium::Medium,
    /// The CE and SA tracks beyond the image and the tracks file that
    /// keeps them (D219).
    chart: chart::Chart,
    /// The alternate of the defective track under the heads, the track
    /// the drive operates on and whose records `track` holds, if it does
    /// (D199 Q2 (a)): the storage control seeks to it itself.
    alternate: Option<(u16, u16)>,
    /// The command in execution goes to the alternate of a defective
    /// track: any command but the seven of the addressed track, on a
    /// storage control that seeks to the alternate itself.
    redirect: bool,
    /// The command in execution is one of the seven of the addressed
    /// track (D199 Q2).
    exempt: bool,
    /// The 2314's knowledge of the track under the heads: bits 6-7 of the
    /// home address flag it passed last, reset by Set File Mask ([3599]
    /// folio 31; D199 Q2 (b)).
    latched: u8,
    /// A cylinder was addressed in the channel program: the 3990's rule,
    /// and Read Special Home Address with feature 3005 (D204).
    addressed: bool,
    /// A channel-switch feature of the storage control is installed:
    /// Device Reserve and Device Release are accepted (D64).
    switch: bool,
    /// The drive is read-only (D141): its Write Inhibit switch, or what
    /// stands for it, in the read-only position.
    read_only: bool,
    /// Who holds the drive among the interfaces it is reached through
    /// (D135): its own channel path ([`LOCAL`]), its further paths (D211)
    /// and the CPCs it is served to. Without another interface the drive's
    /// own channel runs the path it had before D135.
    holders: Holders,
    /// What a Reset Allegiance left for an interface (D144 step 2, N69).
    reset_left: std::collections::BTreeMap<Interface, subsystem::Left>,
    /// The interfaces whose Reset Allegiance found the drive reserved to
    /// another, until their program ends: a command chained to it is
    /// rejected.
    refused: std::collections::BTreeSet<Interface>,
    /// The interfaces whose program ran a Set or Sense Path Group ID
    /// beside another interface's hold, until it ends (D212 Q6): it holds
    /// nothing, a command chained to it is rejected, and its end commits
    /// nothing.
    beside: std::collections::BTreeSet<Interface>,
    /// The interfaces whose program another interface's Unconditional
    /// Reserve ended between its commands, until it ends: its interruption
    /// is lost, and its next command gets no status (D215 Q1).
    unanswered: std::collections::BTreeSet<Interface>,
    /// The interface whose command runs.
    current: Interface,
    /// Read IPL came earlier in the chain (the 3390's Device Release).
    ipl_read: bool,
    /// The channel program changed a track of the image: at its end the
    /// drive commits ([`Device::commit`]).
    wrote: bool,
    /// The command before this one in the chain, 0 for none.
    previous: u8,
    /// A Space Count came earlier in the chain.
    space_counted: bool,
    /// The 3990: the extent of the chain's Define Extent (D144).
    extent: Option<eckd::Extent>,
    /// The 3990: the domain of a Locate Record in the chain (D144).
    domain: Option<eckd::Domain>,
    /// The key and data lengths the program gave a Space Count for the
    /// record whose count it passed, for a Read Key and Data or Read Data
    /// that follows at once (and so takes that record).
    spaced: Option<(u8, u16)>,
    /// The drive's storage director: its inhibit-write state, shared with
    /// the other drives of its control unit (D194 Q4).
    director: std::sync::Arc<Director>,
    /// Who learns what Diagnostic Control did to the storage director's
    /// writes (D194).
    notices: Option<diagnostic::Notices>,
    /// Diagnostic Control's Locate Data Checks came earlier in the chain
    /// (D194 Q5).
    data_checks: bool,
    /// The path group IDs of the drive's storage control (D212 Q2).
    path_ids: std::sync::Arc<PathGroupIds>,
    /// How the CPC's own interfaces reach the drive: their storage
    /// directors and channels (D198 Q5).
    routes: Vec<Route>,
    /// The drive among the drives of the run: what its storage director
    /// keeps another CPC's connection to it under, as each drive numbers
    /// its served clients from one (D198, N119).
    token: u32,
    /// The drive's path groups (D212 Q3).
    groups: paths::Groups,
    /// A Suspend Multipath Reconnection was the chain's first command
    /// (D212 Q6).
    suspended: bool,
    /// The usage counts of the 3830's and the 3880's storage director
    /// (D195); none on the 2314 and the 3990.
    usage: Option<Usage>,
    /// The interface whose set of counts is in the sense bytes, which a
    /// counter's overflow put there (D195 Q3, D197 Q1): the set is reset
    /// when they are transferred.
    offloading: Option<Interface>,
    /// The drive's channel paths in its CPC (D211) and the channels the
    /// channel-switch feature attaches to, for the channel letters (D195
    /// Q1, N113).
    channels: (u16, u8),
    /// On more than one control unit, the channel letters of the CPC's
    /// own interfaces by storage director (D198 Q7).
    places: Places,
    /// Who learns the highest counts at the end of the run
    /// (`FERRITE_DASD_USAGE`).
    report: Option<usage::Report>,
    /// The errors of the medium the operator set (D199 Q4); none on the
    /// 3390.
    faults: Option<faults::Faults>,
    /// Whether a fault was set when the command began: the drive looks
    /// for one only then.
    faulty: bool,
    /// The rotation in virtual time of the program running (D232).
    spin: rotation::Spin,
}

/// A failed command: the status to present, the sense already set.
type Failed = u8;

/// The time in microseconds over `distance` cylinders on the broken line
/// through `points` (cylinders, milliseconds), rising from point to
/// point; before the first point its time, after the last the last's.
fn on_curve(points: &[(u16, u32)], distance: u16) -> u64 {
    let micros = |ms: u32| u64::from(ms) * 1000;
    let mut last = points[0];
    if distance <= last.0 {
        return micros(last.1);
    }
    for &(c, t) in &points[1..] {
        if distance <= c {
            let (c0, t0) = last;
            let into = u64::from(distance - c0);
            return micros(t0) + (micros(t) - micros(t0)) * into / u64::from(c - c0);
        }
        last = (c, t);
    }
    micros(last.1)
}

impl<F: Read + Write + Seek> Dasd<F> {
    /// The drive with a channel-switch feature of its storage control
    /// installed (D64): Device Reserve and Device Release, and on the 3880
    /// Unconditional Reserve, are accepted instead of rejected. None is
    /// modelled for the 3990, whose reference is not at hand: there it
    /// changes nothing. A drive on more than one control unit is given it
    /// too: its string switch or second controller makes the commands
    /// valid without the feature ("Valid only with channel switch or string
    /// switch feature", GA26-1657-1 pp. 6, 8; [3880] p. 3-21; D198 Q4).
    pub fn with_channel_switch(mut self) -> Self {
        self.switch = self.geometry.control != StorageControl::S3990;
        self
    }

    /// The drive read-only (D141, `readonly` without shadow files): its
    /// Write Inhibit switch (the 3340's Read Only function, the 3375's
    /// R/W - Read Only switch) in the read-only position; for the 2314,
    /// which has none, a file mask that inhibits every write (N58); for
    /// the 3380 and 3390, which have none either, the inhibit-write state
    /// of every path of their storage control (N59).
    pub fn with_read_only(mut self) -> Self {
        self.read_only = true;
        self
    }

    /// The drive with the home address flags read from its sidecar at the
    /// power-on reset and the sidecar it writes (D199 Q1): refused when a
    /// track is outside the drive and its CE and SA tracks (D199 N2, D219:
    /// a Write Home Address there writes its flags to the sidecar too).
    pub fn with_medium(mut self, medium: medium::Medium) -> Result<Self, String> {
        if let Some(&(cylinder, head)) = medium.flags.tracks.keys().find(|&&(c, h)| {
            !(self.reaches(c) || self.chart_cylinder(c)) || h >= self.geometry.heads
        }) {
            return Err(format!(
                "cylinder {cylinder} head {head} is not a track of the {}",
                self.geometry.name
            ));
        }
        self.medium = medium;
        Ok(self)
    }

    /// The home address flags of the tracks (D199 Q1).
    pub fn medium(&self) -> &medium::Medium {
        &self.medium
    }

    /// The drive with the CE and SA tracks beyond its image read from its
    /// tracks files at the power-on reset and the tracks file it writes
    /// (D219 Q3, N125): refused, naming the file, when a track is not a CE
    /// or SA track of the device type that the image lacks.
    pub fn with_chart(mut self, chart: chart::Chart) -> Result<Self, String> {
        for (path, tracks) in chart.files() {
            if let Some(&(cylinder, head)) = tracks
                .iter()
                .find(|&&(c, h)| !self.beyond_image(c) || h >= self.geometry.heads)
            {
                return Err(format!(
                    "{}: cylinder {cylinder} head {head} is not a CE or SA track of the {} \
                     beyond its image",
                    path.display(),
                    self.geometry.name
                ));
            }
        }
        self.chart = chart;
        Ok(self)
    }

    /// The CE and SA tracks beyond the image (D219).
    pub fn chart(&self) -> &chart::Chart {
        &self.chart
    }

    /// How a read-only drive rejects a write (D141).
    fn read_only_kind(&self) -> ReadOnly {
        match (self.geometry.control, self.geometry.image_type) {
            (StorageControl::S2314, _) => ReadOnly::FileMask,
            (_, 0x80 | 0x90) => ReadOnly::Path,
            _ => ReadOnly::Switch,
        }
    }

    /// The 3375 on controller `controller` (0 to 3) of a string of its
    /// storage director: the device address's bits 3-4 ([1666] folio 26),
    /// which sense byte 4 gives in its bits 3-4 ([3880] chapter 11; D134).
    /// The 3344 on string `controller` (0 or 2), which sense byte 4 gives in
    /// its bits 0-1 on the 3880 ([3880] p. 10-6; D207). Other devices do
    /// not report it.
    pub fn with_controller(mut self, controller: u8) -> Self {
        self.controller = controller & 3;
        self
    }

    /// The device number `number`, the unit address `unit` and the
    /// subsystem identifier `ssid` the 3990's Read Configuration Data and
    /// Sense Subsystem Status give (N67): the identifier is the lowest
    /// device number of the drive's control unit. Without, the drive
    /// address stands for both, and the identifier is zero.
    pub fn with_identity(mut self, number: u16, unit: u8, ssid: u16) -> Self {
        self.number = number;
        self.unit = unit;
        self.ssid = ssid;
        self
    }

    /// The unit address `unit` of a 3380 on the 3880, whose sense byte 4
    /// gives its string and its spindle and actuator (D212 Q8). Without,
    /// the drive address stands for it.
    pub fn with_unit(mut self, unit: u8) -> Self {
        self.unit = unit;
        self
    }

    /// The drive's channel paths in its CPC, its own and the further ones
    /// (D211), and the channels its storage control's channel-switch
    /// feature attaches to (one without), for the channel letters of its
    /// usage counts (D195 Q1, N113). Without, one path and eight channels.
    pub fn with_channels(mut self, paths: u16, switch: u8) -> Self {
        self.channels = (paths.max(1), switch.max(1));
        self
    }

    /// The drive on more than one control unit: the channel letters of
    /// the CPC's own interfaces by the control unit each comes through
    /// (D198 Q7, [`Places`]); [`Self::with_channels`] then gives the paths
    /// and the switch of the control unit of its own channel path, after
    /// whose paths the other CPCs' connections are lettered.
    pub fn with_places(mut self, places: Places) -> Self {
        self.places = places;
        self
    }

    /// `report` learns the drive's highest usage counts and the offloads
    /// presented when the drive is closed (`FERRITE_DASD_USAGE`, a
    /// diagnostic aid; D195). A drive without usage counts (the 2314, the
    /// 3990) reports nothing.
    pub fn with_usage_report(mut self, report: Box<dyn Fn(String) + Send>) -> Self {
        self.report = Some(usage::Report(report));
        self
    }

    /// The drive's usage counts as the operator reaches them (D197): none
    /// on the 2314 and the 3990, whose storage controls keep none.
    pub fn usage_counts(&self) -> Option<UsageCounts> {
        self.usage.clone().map(UsageCounts)
    }

    /// Whether the device is reserved, to any interface.
    pub fn reserved(&self) -> bool {
        !self.holders.reserved.is_empty()
    }

    /// Whether the storage control takes Device Reserve, Device Release
    /// and Unconditional Reserve: the 2314, 3830 and 3880 with a
    /// channel-switch feature (D64; GA26-1592-5 pp. 51, 52; GA26-1661-9 p.
    /// 5-13), the 3990 always, as its reference has no such feature
    /// (GA32-0099-06 4.12.1 to 4.12.3; D135).
    fn reserves(&self) -> bool {
        self.switch || self.geometry.control == StorageControl::S3990
    }

    /// The state of one channel program: it ends with the program, or with
    /// a reset of the interface whose program it is.
    fn end_chain(&mut self) {
        self.spin_stop();
        self.addressed = false;
        self.previous = 0;
        self.space_counted = false;
        self.spaced = None;
        self.ipl_read = false;
        self.extent = None;
        self.domain = None;
        self.mask = FileMask::default();
        self.position = Position::Index;
        self.last = Last::Other;
        self.indexes = 0;
        self.prepared = None;
        self.data_checks = false;
        self.suspended = false;
        // The 3380's counts of the program (D195 Q1; [3880] p. 4-64).
        let interface = self.usage_interface();
        if let Some(usage) = &mut self.usage {
            usage.end_chain(interface);
        }
    }

    /// A drive with the volume `image`, of the device type `geometry`, at
    /// drive address `drive` (0 to 7) of its storage control. The image
    /// must be of that device type.
    pub fn new(image: CkdImage<F>, geometry: Geometry, drive: u8) -> std::io::Result<Self> {
        let header = image.header();
        if header.device_type != geometry.image_type || header.heads != u32::from(geometry.heads) {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                format!("not a {} image", geometry.name),
            ));
        }
        // An image larger than its model is refused where the model is
        // chosen (D131); one of the model's size has cylinders beyond
        // normal access (the 3390's alternate cylinder), which no
        // program reaches here.
        let cylinders = image.cylinders().min(u32::from(geometry.normal)) as u16;
        Ok(Self {
            image,
            geometry,
            drive: drive & 7,
            number: u16::from(drive & 7),
            unit: drive & 7,
            ssid: 0,
            reset_bits: None,
            prepared: None,
            controller: 0,
            cylinders,
            cylinder: 0,
            head: 0,
            arm: 0,
            track: None,
            left: no_track(),
            spare: Vec::new(),
            written: Vec::new(),
            argument: Vec::new(),
            position: Position::Index,
            last: Last::Other,
            mask: FileMask::default(),
            indexes: 0,
            processed: None,
            set_sector: None,
            sense: [0; 32],
            later: None,
            addressed: false,
            medium: medium::Medium::default(),
            chart: chart::Chart::default(),
            alternate: None,
            redirect: false,
            exempt: false,
            latched: 0,
            read_only: false,
            switch: false,
            holders: Holders::default(),
            reset_left: std::collections::BTreeMap::new(),
            refused: std::collections::BTreeSet::new(),
            beside: std::collections::BTreeSet::new(),
            unanswered: std::collections::BTreeSet::new(),
            current: LOCAL,
            ipl_read: false,
            wrote: false,
            previous: 0,
            space_counted: false,
            spaced: None,
            extent: None,
            domain: None,
            director: Director::new(),
            notices: None,
            data_checks: false,
            path_ids: PathGroupIds::new(),
            routes: Vec::new(),
            token: DRIVES.fetch_add(1, std::sync::atomic::Ordering::Relaxed),
            groups: paths::Groups::default(),
            suspended: false,
            usage: match geometry.control {
                StorageControl::S3830 => Some(Usage::new(Limits::CKD, false, false)),
                // The 3380 adds the counts at the end of the chain
                // ([3880] p. 4-64).
                StorageControl::S3880 => {
                    Some(Usage::new(Limits::CKD, geometry.image_type == 0x80, true))
                }
                StorageControl::S2314 | StorageControl::S3990 => None,
            },
            offloading: None,
            channels: (1, 8),
            places: Places::new(),
            report: None,
            faults: None,
            faulty: false,
            spin: rotation::Spin::default(),
        }
        .with_faults())
    }

    /// The drive's faults within its scope (D199 Q4): its cylinders as the
    /// image has them, and the reach of its error correction code. None
    /// on the 3390.
    fn with_faults(mut self) -> Self {
        let g = &self.geometry;
        let (reach, corrects_ids) = match g.image_type {
            0x14 => (0, false),
            0x30 => (3, true),
            0x40 | 0x50 => (3, false),
            0x75 => (2, true),
            0x80 => (4, true),
            _ => return self,
        };
        let cylinders = (0..g.cylinders)
            .find(|&c| u32::from(self.image_cylinder(c)) >= self.image.cylinders())
            .unwrap_or(g.cylinders);
        self.faults = Some(faults::Faults::new(faults::Scope {
            bounds: faults::Bounds::Tracks {
                cylinders,
                heads: g.heads,
            },
            reach,
            corrects_ids,
        }));
        self
    }

    /// The drive's faults as the operator reaches them (D199 Q4); refused
    /// on the 3390, with the reason.
    pub fn faults(&self) -> Result<faults::Faults, String> {
        self.faults
            .clone()
            .ok_or_else(|| "the 3390's data checks are not modelled".into())
    }

    /// The image of the volume.
    pub fn into_image(self) -> CkdImage<F> {
        self.image
    }

    /// The cylinder and head the access mechanism is at.
    pub fn position(&self) -> (u16, u16) {
        (self.cylinder, self.head)
    }

    // ------------------------------------------------------------------
    // Status and sense
    // ------------------------------------------------------------------

    /// Sets the sense bytes 0, 1 and 7 for a unit check.
    fn check(&mut self, byte0: u8, byte1: u8, message: u8) {
        self.sense = [0; 32];
        self.offloading = None;
        self.sense[0] = byte0;
        self.sense[1] = byte1;
        self.sense[7] = message;
    }

    /// Command reject in initial status.
    fn reject(&mut self, message: u8) -> Failed {
        self.check(COMMAND_REJECT, 0, message);
        unit::UNIT_CHECK
    }

    /// A write a read-only drive does not take (D141): unit check in
    /// initial status, no data moved, the sense bytes `byte0` and
    /// `byte1`, no message.
    fn inhibited(&mut self, byte0: u8, byte1: u8) -> Failed {
        self.check(byte0, byte1, message::NONE);
        unit::UNIT_CHECK
    }

    /// Command reject after the data transfer.
    fn reject_after(&mut self, message: u8) -> Failed {
        self.check(COMMAND_REJECT, 0, message);
        END | unit::UNIT_CHECK
    }

    /// Operation incomplete during record overflow: the condition in
    /// sense byte 1, the command to restart with in byte 3.
    fn incomplete(&mut self, byte1: u8, restart: u8) -> Failed {
        self.check(0, byte1 | OPERATION_INCOMPLETE, 0);
        self.sense[3] = restart;
        END | unit::UNIT_CHECK
    }

    /// At the end of the data area of an overflow segment: at index the
    /// head address is incremented and the operation goes on in the data
    /// area of R1 of the next track, whatever the multitrack bit ([1592]
    /// p. 68; [3880] pp. 5-5, 5-6). Not past the end of the cylinder or
    /// where the file mask permits no head switch ([1592] folio 28:
    /// overflow operations violating it end with file protected); model
    /// choice where the
    /// manuals say nothing: a next track without R1 is no record found.
    /// Returns R1's index; `restart` is the command to restart with.
    fn overflow_next(&mut self, restart: u8) -> Result<usize, Failed> {
        if self.mask.seeks() == 3 {
            return Err(self.incomplete(FILE_PROTECTED, restart));
        }
        if self.head + 1 >= self.geometry.heads {
            return Err(self.incomplete(END_OF_CYLINDER, restart));
        }
        let (c, h) = (self.cylinder, self.head + 1);
        // "Head switching will not occur ... to a defective or alternate
        // track" ([1592] folio 67; [3880] p. 5-6): where the storage
        // control seeks to the alternate itself, a switch to a defective
        // track or from its alternate ends with operation incomplete, the
        // heads at the track to go on at, the defective track or the one
        // after it, for sense byte 6 ([1592] Fig. 24 item 6, Fig. 25;
        // [3880] pp. 8-4, 9-4; D199 Q2 (a)).
        if self.transparent() {
            let leaves = self.alternate.is_some() || self.defective(c, h);
            self.move_to(c, h);
            if leaves {
                return Err(self.incomplete(0, restart));
            }
        } else if self.medium.flags.tracks.is_empty() {
            self.move_to(c, h);
        } else if let Some(message) = self.switch_visible(c, h, true) {
            // Where the program follows R0: track condition check with
            // operation incomplete ([1617] folio 83 item 4; [3599] folios
            // 26, 49; [3880] p. 10-8; D199 Q2 (b)).
            let status = self.incomplete(0, restart);
            self.sense[0] = TRACK_CONDITION_CHECK;
            self.sense[7] = message;
            return Err(status);
        }
        // The next track's index point, at once (D232 Q8).
        self.spin_to_index();
        if self.track()?.records.len() < 2 {
            return Err(self.incomplete(NO_RECORD_FOUND, restart));
        }
        // The counts of R0 and R1 on the way to R1's data area, read in a
        // segment after the first, without retry (D199 Q5).
        let segment = Segment {
            first: false,
            last: true,
            restart,
        };
        for r in 0..2 {
            self.meet(Area::Count, r, 0, false, segment).ended()?;
        }
        self.position = Position::Data(1);
        self.processed = Some(1);
        Ok(1)
    }

    /// Reads the data areas of the overflow segments after record `n`, if
    /// it is one, `before` the bytes the command transferred so far;
    /// returns the last segment. No command retry after the first segment
    /// ([3880] p. 5-5; D199 Q5).
    fn read_overflow(
        &mut self,
        n: usize,
        before: &mut usize,
        data: &mut dyn DataTransfer,
    ) -> Result<usize, Failed> {
        let mut last = n;
        while self.geometry.overflow && self.track()?.records[last].overflow {
            last = self.overflow_next(0x06)?;
            let segment = self.segment_of(last, false, 0x06);
            let start = *before;
            self.transfer(Area::Data, last, before, false, segment, data)?;
            self.count(Counter::Read, *before - start);
        }
        Ok(last)
    }

    /// File protected, in initial status.
    fn protected(&mut self) -> Failed {
        self.check(0, FILE_PROTECTED, 0);
        unit::UNIT_CHECK
    }

    /// An error of the image file: equipment check.
    fn equipment(&mut self) -> Failed {
        self.check(EQUIPMENT_CHECK, 0, 0x10);
        END | unit::UNIT_CHECK
    }

    /// A track of the image could not be written to its file: equipment
    /// check in initial status, until a write succeeds (model choice:
    /// the 3330 and 3350 have no cache whose state they could report).
    fn unwritten(&mut self) -> Failed {
        self.check(EQUIPMENT_CHECK, 0, 0x10);
        unit::UNIT_CHECK
    }

    /// Sense byte 4: the drive (p. 87), on the 3990 its device address.
    fn drive_byte(&self) -> u8 {
        const DRIVE_CODES: [u8; 8] = [0x38, 0x31, 0x2A, 0x23, 0x1C, 0x15, 0x0E, 0x07];
        match self.geometry.control {
            // The 3340: one bit per drive, A to H, on both storage controls
            // ([1617] p. 84; [3880] p. 10-6). The 3344 on the 3830 model 2
            // too: [1619] p. 35 prints only "PHYSICAL DRIVE
            // IDENTIFICATION" A-H (model choice, D207).
            StorageControl::S3830 if self.geometry.image_type == 0x40 => 0x80 >> self.drive,
            // The 3330: the drive's code in bits 2-7 on both storage
            // controls ([3880] p. 8-6: A 111000 to H 000111; D206).
            // Model choice: bits 0-1, "the physical controller selected",
            // zero.
            StorageControl::S3830 => DRIVE_CODES[usize::from(self.drive)],
            StorageControl::S3880 if self.geometry.image_type == 0x30 => {
                DRIVE_CODES[usize::from(self.drive)]
            }
            // The 3375: the controller in bits 3-4 and the actuator in bits
            // 5-7, bit 0 (the dual controller, model D1) zero ([3880]
            // chapter 11; D134).
            StorageControl::S3880 if self.geometry.image_type == 0x75 => {
                self.controller << 3 | self.drive
            }
            // The 3344 on the 3880: "Bits 0-1 = String address", bits 2-4
            // not used, "Bits 5-7 = Drive address" ([3880] p. 10-6; D207).
            StorageControl::S3880 if self.is_3344() => self.controller << 6 | self.drive,
            // The 3380 on the 3880 ([3880] pp. 12-7, 12-8; D212 Q8): the A,
            // D and E with bit 0 one, "the controller has the dynamic path
            // selection function", bit 1 one for the D and E, bits 2-3 zero
            // (no format 7 sense); the J and K with the controller path
            // (zero) in bits 0-1 and the string address in bit 2, the unit
            // address's X'10' bit; both with the spindle and the actuator in
            // bits 4-7, the unit address's low four bits (model choices,
            // N116).
            StorageControl::S3880 if self.geometry.image_type == 0x80 => {
                let (j_or_k, d_or_e) = self.model_3380();
                if j_or_k {
                    (self.unit & 0x10) << 1 | (self.unit & 0x0F)
                } else {
                    0x80 | if d_or_e { 0x40 } else { 0 } | (self.unit & 0x0F)
                }
            }
            // The 3880: one bit per drive ([3880] chapter 9). The 2314's
            // module is in its own layout ([`Self::sense_2314`]).
            StorageControl::S3880 | StorageControl::S2314 => 0x80 >> self.drive,
            // The 3990 ([3990] 5.2.3, Tables 75-77; D190, N107): on the
            // 3390 and the 3380 J and K the controller (or storage path)
            // in bits 0-1, zero, and the string and device address in bits
            // 2-7, the unit address's low six bits; on the 3380 A, D and E
            // bit 0 one ("always '1'"), bit 1 one for the D and E, the
            // unit address's low four bits in bits 4-7.
            StorageControl::S3990 => {
                let (j_or_k, d_or_e) = self.model_3380();
                if self.geometry.image_type == 0x90 || j_or_k {
                    self.unit & 0x3F
                } else {
                    0x80 | if d_or_e { 0x40 } else { 0 } | (self.unit & 0x0F)
                }
            }
        }
    }

    /// Whether a 3380 is a J or K, and whether a D or E, by its Read Device
    /// Characteristics: byte 6 bit 0, multiple burst ECC, the J and K's
    /// ([3990] Table 27); byte 5, the model, X'06' or X'0A' for the D and
    /// E. Without the command (the A on the 3880 without the extended
    /// attachment), an A.
    fn model_3380(&self) -> (bool, bool) {
        let (model, facilities) = self
            .geometry
            .characteristics
            .map_or((0x02, 0x50), |c| (c[5], c[6]));
        (facilities & 0x80 != 0, matches!(model, 0x06 | 0x0A))
    }

    /// The sense bytes with the drive and its position (bytes 4-6, p. 87).
    fn sense_bytes(&self) -> [u8; 32] {
        match self.geometry.control {
            StorageControl::S2314 => return self.sense_2314(),
            StorageControl::S3990 => return self.sense_3990(),
            _ => {}
        }
        let mut s = self.sense;
        s[4] = self.drive_byte();
        s[5] = self.cylinder as u8;
        if self.geometry.control == StorageControl::S3880 {
            s[21] = self.director_byte(&s);
        }
        // The 3340: byte 2 has the RPS feature (bit 0) and the data module
        // in bits 5-7, 001 for the 35, 010 for the 70 ([1617] p. 84;
        // [3880] pp. 10-4, 10-5; [1619] p. 35; D132).
        if self.geometry.image_type == 0x40 {
            // In format 1, byte 9 bit 4 is Write Enabled ([1619] pp. 44,
            // 47; D141). Ferrite presents no format-1 sense (no errors of
            // the medium), so it shows nowhere yet.
            if s[7] >> 4 == 1 && !self.read_only {
                s[9] |= 0x08;
            }
            // Fixed heads, the 70F and a 3344-B2F's primary address: 110
            // ([1619] p. 35; [3880] p. 10-5: "Presented only on this
            // primary logical volume of the 3344"; D207). Model choice:
            // [1617] p. 84 prints 101; 110 is a 70 MB module (bit 6) with
            // fixed heads (bit 5), by format 1 byte 9's weights ([3880] p.
            // 10-10; [1619] p. 37).
            let storage = match self.geometry.name {
                "3340-70F" | "3344-B2F" => 0x06,
                _ if self.geometry.cylinders > 400 => 0x02,
                _ => 0x01,
            };
            // The 3344: RPS always ("always on for the 3344") and bit 4,
            // "Drive Type ... 1 = 3344" on the 3880 ([3880] p. 10-5). On
            // the 3830 [1619] p. 35 names bit 4 "Compatibility Mode";
            // model choice: on, as "The 3344 always operates in 3340
            // compatibility mode" ([1979] p. 2; D207).
            let drive_type = if self.is_3344() { 0x08 } else { 0 };
            s[2] |= 0x80 | drive_type | storage;
        }
        // The 3375: the cylinder's 512 and 256 in bits 0 and 1, bits 2 and
        // 3 zero, the head in bits 4-7 ([3880] p. 11-7; D134).
        if self.geometry.image_type == 0x75 {
            s[6] = (((self.cylinder >> 8) & 3) << 6) as u8 | (self.head & 0x0F) as u8;
            return s;
        }
        let n = self.geometry.cylinder_bits;
        let high = ((self.cylinder >> 8) & ((1 << n) - 1)) << (7 - n);
        let head_mask = if n >= 3 { 0x0F } else { 0x1F };
        s[6] = high as u8 | (self.head & head_mask) as u8;
        // The 3344 on the 3880: the seek cylinder's 1024 in bit 0 and its
        // 2048 in bit 3 ([3880] p. 10-7), for the CE and SA cylinders
        // 2,800-2,805 (D207).
        if self.is_3344() && self.geometry.control == StorageControl::S3880 {
            s[6] |=
                (((self.cylinder >> 10) & 1) << 7) as u8 | (((self.cylinder >> 11) & 1) << 4) as u8;
        }
        s
    }

    /// Byte 21 of the 3880's sense bytes `s` (D221 Q3): the ID of the
    /// storage director the Sense came through ([`Self::director_id`]) in
    /// the formats where the drive's chapter has it there, else as it is.
    /// Format 0 on every drive ([3880] pp. 8-9, 9-9, 10-8, 11-9, 12-11),
    /// the 3350 only "If a Sense command is not chained from a Read Home
    /// Address and a contingent connection exists" (p. 9-9), which is the
    /// sense of a unit check (D217): a Read Home Address that a Sense is
    /// chained from ended without one. Format 1 on the 3350, the 3375 and
    /// the 3380 (pp. 9-15, 11-14, 12-16, 12-18), not the 3330 ("Bytes 20
    /// and 21 are not used", p. 8-12) or the 3340 and 3344 (p. 10-13).
    /// Format 2 on every drive (pp. 8-14, 9-17, 10-15, 11-16, 12-19).
    /// Format 4 on the 3375 and the 3380 (pp. 11-20, 12-25). Format 5 has
    /// it nowhere there: the 3375's and the 3380's byte 16 only with byte 2
    /// bit 3 (pp. 11-22, 12-28), which Ferrite's format 5 never sets.
    fn director_byte(&self, s: &[u8; 32]) -> u8 {
        let image_type = self.geometry.image_type;
        let there = match s[7] >> 4 {
            0 => image_type != 0x50 || self.sense != [0; 32],
            1 => matches!(image_type, 0x50 | 0x75 | 0x80),
            2 => true,
            4 => matches!(image_type, 0x75 | 0x80),
            _ => false,
        };
        if there {
            self.director_id(self.current)
        } else {
            s[21]
        }
    }

    /// The ID of the storage director `interface` comes through (D221 Q2):
    /// its route's on a drive told its routes, each path its own control
    /// unit's (D198 Q5); else the drive's own storage director's, also for
    /// another CPC's connection, which reaches the served drive through
    /// that drive's control unit (D135).
    fn director_id(&self, interface: Interface) -> u8 {
        self.director_of(interface).0.id()
    }

    /// The 3990's 32 sense bytes (D190). Every condition Ferrite's 3990
    /// presents is one the 24-byte compatibility format reports: the
    /// program checks of format 0 on every device address, the storage
    /// control's checks, and here also the 3390's own equipment checks
    /// (N108), which the real 3990 sends in the ECKD 32-byte format
    /// ([3990] 5.0, 6.0). Ferrite's 3990 is synchronous (D130), so the
    /// nonsynchronous exceptions of the 32-byte format do not arise.
    fn sense_3990(&self) -> [u8; 32] {
        let mut s = self.sense;
        let [ssid_high, ssid_low] = self.ssid.to_be_bytes();
        // No unit check before the Sense: format 0, message 0, "the
        // remaining bytes contain zero, except for bytes 20-21 (the
        // subsystem identifier) and bytes 26-27 (configuration data)"
        // ([3990] 4.10.1). Byte 27 has the format; nothing is in byte 4
        // or bytes 29-31 that its bits 1 and 2 could call valid.
        if s == [0; 32] {
            s[20] = ssid_high;
            s[21] = ssid_low;
            s[27] = COMPATIBILITY_FORMAT;
            return s;
        }
        s[4] = self.drive_byte();
        // Bytes 5 and 6 ([3990] 5.2.4, 5.2.5, Tables 78, 79): the cylinder
        // and its bits 2048 to 256 in byte 6 with the head, and X'FF' in
        // both for the 3390 model 9, whose cylinders do not fit (D131).
        s[5] = self.cylinder as u8;
        s[6] = (((self.cylinder >> 8) & 0x0F) << 4) as u8 | (self.head & 0x0F) as u8;
        if self.geometry.cylinders > 4096 {
            s[5] = 0xFF;
            s[6] = 0xFF;
        }
        // Format 0's bytes 15-21 (5.3.1.1, Table 83; N107): the storage
        // control's serial number and plant in the form of Table 123
        // (6.2.9), manufacturer '000001' (IBM), plant 0 and the sequence
        // number, which is the subsystem identifier as in Read
        // Configuration Data (N67); the controller ID, zero on the 3380
        // (one controller) and X'FF' on the 3390; the identifier's low
        // byte. Bytes 9-14 and the symptom code in bytes 22-23 are zero;
        // byte 8 has the reason code where the message gives one.
        if s[7] >> 4 == 0 {
            s[15..20].copy_from_slice(&self.serial_3990());
            s[20] = if self.geometry.image_type == 0x90 {
                0xFF
            } else {
                0
            };
            s[21] = ssid_low;
        }
        // Byte 26 zero: one frame, DLS mode, no duplex pair, synchronous,
        // a parallel channel, no permanent path error (Table 80). Byte 27:
        // the format, byte 4 and bytes 29-31 valid, storage path 0. Bytes
        // 24, 25 and 28 zero: no program action code applies (5.2.9), and
        // no message to the operator is set (Table 81).
        s[27] = COMPATIBILITY_FORMAT | DEVICE_ADDRESS_VALID | TRACK_ADDRESS_VALID;
        // Bytes 29-31: the cylinder and the head for every model. [3990]
        // 5.2.12, Table 82, prints bits 0-3 of byte 29 as reserved, which
        // leaves no room for the model 9's cylinders that 5.2.4 says are
        // there; the later references give bits 2 and 3 of byte 29 the
        // cylinder's 8192 and 4096 (GA32-0274-05 4.2.1.12; SC26-7298-01 p.
        // 179).
        s[29] = ((self.cylinder >> 8) & 0x3F) as u8;
        s[30] = self.cylinder as u8;
        s[31] = (self.head & 0x0F) as u8;
        s
    }

    /// The 3990's plant of manufacture and serial number, bytes 15-19 of
    /// its format 0 and format 6 ([3990] Tables 83, 97): in the form of
    /// Table 123 (6.2.9), plant 0 and the sequence number, which is the
    /// subsystem identifier as in Read Configuration Data (N67, N107).
    fn serial_3990(&self) -> [u8; 5] {
        let [high, low] = self.ssid.to_be_bytes();
        [0x04, 0, 0, high, low]
    }

    /// The 3990's Read and Reset Buffered Log (D195 Q6, D221 Q4): format 6
    /// with Table 97's identifying bytes ([3990] 5.3.7.1), the plant and
    /// serial number in bytes 15-19 ([`Self::serial_3990`]), the subsystem
    /// identifier in bytes 20-21 and X'6F' in byte 22; byte 7 X'60',
    /// message 0, channel A (Table 98: each Ferrite interface comes in as
    /// channel A of storage path 0, N91); byte 23 X'00', its "0x" with x
    /// that channel. No counts: the overrun bytes 5 and 6 and the usage
    /// counts in bytes 8-13 zero.
    fn subsystem_log(&self) -> [u8; 24] {
        let mut log = [0u8; 24];
        log[2] = ENVIRONMENTAL_DATA_PRESENT;
        log[4] = self.drive_byte();
        log[7] = FORMAT_6;
        log[15..20].copy_from_slice(&self.serial_3990());
        log[20..22].copy_from_slice(&self.ssid.to_be_bytes());
        log[22] = 0x6F;
        log
    }

    /// Read and Reset Buffered Log (X'A4'): the 24 bytes of the usage
    /// counts of the interface it came on (on the 3830 of the drive), in
    /// the format of the sense bytes after a counter overflowed ([3880] p.
    /// 4-64; [1592] folio 50; [`Self::usage_record`]), then channel end and
    /// device end; that set is reset to zero after the transfer (D195 Q2).
    /// The 3380's counts of the program in which it runs are not in them:
    /// they are added at its end ([3880] p. 4-64). On the 3880 the storage
    /// director's track orientation is lost ([3880] p. 4-64, "Statistical
    /// Usage and/or Error Recording" p. 5-15; model choice for the 3830,
    /// which keeps it, as after its Sense). No chaining requirements; a
    /// shorter count takes the first bytes. The 3990: no counts, its
    /// identifying bytes ([`Self::subsystem_log`]). The oracle transfers 24
    /// zero bytes.
    fn buffered_log(&mut self, data: &mut dyn DataTransfer) -> u8 {
        self.indexes = 0;
        if self.geometry.control.like_3880() {
            self.position = self.position.passed();
        }
        self.last = Last::Other;
        let interface = self.usage_interface();
        let log = match &self.usage {
            Some(usage) => self.usage_record(interface, usage.counts(interface)),
            None => self.subsystem_log(),
        };
        data.store(&log);
        if let Some(usage) = &mut self.usage {
            usage.reset(interface, false);
        }
        END
    }

    /// The interface whose set of usage counts a command counts in: on the
    /// 3880 the one it came on ("for each channel that has access to the
    /// attached devices", [3880] p. 5-15), on the 3830 the drive's one set
    /// ("for each logical device", [1592] folio 73; D195 Q1).
    fn usage_interface(&self) -> Interface {
        if self.geometry.control == StorageControl::S3880 {
            self.current
        } else {
            LOCAL
        }
    }

    /// Adds `n` to a usage counter (D195 Q1).
    fn count(&mut self, counter: Counter, n: usize) {
        let interface = self.usage_interface();
        if let Some(usage) = &mut self.usage {
            usage.add(interface, counter, n as u32);
        }
    }

    /// The drive counts access moves, "the number of access moves
    /// processed": the 3330, the 3375 and the 3380 on the 3880 ([3880] pp.
    /// 8-23, 11-24, 12-30). The 3350 and the 3340 and 3344 on the 3880
    /// count "the number of seek commands processed" (pp. 9-24, 10-23),
    /// and so do the drives of the 3830 ([1592] Fig. 32).
    fn counts_access_moves(&self) -> bool {
        self.geometry.control == StorageControl::S3880
            && matches!(self.geometry.image_type, 0x30 | 0x75 | 0x80)
    }

    /// The error counts a drive's format 6 has (D199 Q8): the correctable
    /// data checks in bytes 12-13 and the uncorrectable ones retried in
    /// bytes 14-15 on the 3330 ([1592] Fig. 32: "Initial ECC uncorrectable
    /// data errors successfully retried"; [3880] pp. 8-22, 8-23); on the
    /// 3350 the retried ones alone, bytes 12-13 not used (pp. 9-23,
    /// 9-24). The 3340 and 3344, the 3375 and the 3380 have none (pp.
    /// 10-22, 11-24, 12-30).
    fn counts_errors(&self, counter: Counter) -> bool {
        match self.geometry.image_type {
            0x30 => true,
            0x50 => counter == Counter::Retried,
            _ => false,
        }
    }

    /// A data check of an error count (D199 Q8), where the drive's format
    /// 6 has it.
    pub(super) fn count_error(&mut self, counter: Counter) {
        if self.counts_errors(counter) {
            self.count(counter, 1);
        }
    }

    /// The 24 bytes of `interface`'s usage counts `counts` in format 6
    /// (D195 Q2): byte 2 bit 3, environmental data present; the drive in
    /// byte 4, as in its other sense bytes; byte 7 format 6 and its
    /// message; the bytes read or searched in bytes 8-11, the error counts
    /// in bytes 12-13 and 14-15 ([`Self::counts_errors`]), the access
    /// moves or seek commands in bytes 16-17, big-endian; the overrun
    /// counts zero ([3880] pp. 8-22, 8-23, 9-23, 9-24, 10-22, 10-23, 11-24,
    /// 12-30, 12-31; [1592] Fig. 32). On the 3880 the message is 8, "3880
    /// offload", with the channel pair in byte 18 bits 0-1 (A-B 0, C-D 1,
    /// E-F 2, G-H 3, our reading) on the 3330, the 3340, the 3344 and the
    /// 3350; on the 3375 and the 3380 8 and the channel letter, A-D and
    /// A-H ([`Usage::letter`]). The 3830's message is 0 ([1592] gives
    /// none). On the 3880 the ID of the storage director `interface` comes
    /// through in byte 6, "With sense Format 6, byte 6 identifies the
    /// storage director" ([3880] pp. 8-7, 9-7, 10-7, 11-7, 12-9), and on
    /// the 3375 and the 3380 in byte 21 too (pp. 11-24, 12-30; D221 Q3).
    /// Byte 5, the diskette checks after an IML (pp. 8-6, 9-6, 10-6, 11-7,
    /// 12-8), zero. A model choice where the manuals give no value: the
    /// controller ID in the 3375's and the 3380's byte 3 zero (pp. 11-6,
    /// 12-6; N113, N118).
    fn usage_record(&self, interface: Interface, counts: Counts) -> [u8; 24] {
        let mut log = [0u8; 24];
        log[2] = ENVIRONMENTAL_DATA_PRESENT;
        log[4] = self.drive_byte();
        log[7] = FORMAT_6;
        log[8..12].copy_from_slice(&counts.read.to_be_bytes());
        log[12..14].copy_from_slice(&(counts.correctable as u16).to_be_bytes());
        log[14..16].copy_from_slice(&(counts.retried as u16).to_be_bytes());
        log[16..18].copy_from_slice(&(counts.seeks as u16).to_be_bytes());
        if self.geometry.control == StorageControl::S3880 {
            let table = if self.geometry.image_type == 0x75 {
                4
            } else {
                8
            };
            let letter = self.usage.as_ref().map_or(0, |u| {
                u.letter_of(interface, self.channels, &self.places, table)
            });
            let director = self.director_id(interface);
            log[6] = director;
            if matches!(self.geometry.image_type, 0x75 | 0x80) {
                log[7] = FORMAT_6 | (8 + letter);
                log[21] = director;
            } else {
                log[7] = FORMAT_6_MESSAGE_8;
                log[18] = (letter / 2) << 6;
            }
        }
        log
    }

    /// The offload a set of usage counts owes when a counter overflowed
    /// (D195 Q3, D197 Q1): at the first command of a program on the
    /// interface whose set overflowed or the operator made owe one
    /// (`offload`; on the 3830 on any, as it keeps one set), unit check
    /// in initial status, and the set's record of Read and Reset Buffered
    /// Log in the sense bytes ([1592] folio 73: "The unit check is
    /// presented to the channel when the next Start I/O instruction is
    /// addressed to the storage control"; [3880] p. 10-23, "to the next
    /// initial selection sequence received"). The set is reset when the
    /// sense bytes are transferred ([`Self::store_sense`]). Model choices
    /// (N113): a Sense as that command transfers the record at once,
    /// without the unit check; a command that reads sense bytes not yet
    /// read (Sense, and Device Reserve and Device Release as Sense, with
    /// the record of this offload or of an earlier unit check) transfers
    /// those, as `reads_pending`, and an offload not yet presented waits;
    /// a program that does not read the sense bytes meets the unit check
    /// again at its next Start I/O.
    fn offload(
        &mut self,
        base: u8,
        reads_pending: bool,
        data: &mut dyn DataTransfer,
    ) -> Option<u8> {
        let interface = self.usage_interface();
        let usage = self.usage.as_ref()?;
        usage.owed(interface)?;
        if reads_pending {
            return None;
        }
        let record = self.usage_record(interface, usage.counts(interface));
        self.sense = [0; 32];
        self.sense[..24].copy_from_slice(&record);
        self.offloading = Some(interface);
        if base == 0x04 {
            self.previous = base;
            self.store_sense(data);
            return Some(END);
        }
        Some(unit::UNIT_CHECK)
    }

    /// The six sense bytes of the 2314 ([3599] pp. 24-27): byte 0 as on
    /// the 3830; byte 1 with track overrun, end of cylinder, invalid
    /// sequence (bit 3), no record found, file protected and overflow
    /// incomplete; byte 3 the drive's state, on line (the heads extended
    /// and ready), and with end of cylinder bit 5, as "the head select
    /// register has advanced from 19 to 20" (folio 27); byte 4 the module
    /// (bits 4-7); byte 5 the command to restart an incomplete overflow
    /// with. Model choice: drive n is module n (A for the first; the plug
    /// may assign any).
    fn sense_2314(&self) -> [u8; 32] {
        let s = self.sense;
        let mut b = [0u8; 32];
        b[0] = s[0];
        b[1] = s[1];
        if s[7] == message::INVALID_SEQUENCE {
            b[1] |= 0x10;
        }
        b[3] = 0x40;
        // Every end of cylinder, of a multitrack operation and of record
        // overflow alike, sets byte 1 bit 2 here.
        if s[1] & END_OF_CYLINDER != 0 {
            b[3] |= 0x04;
        }
        b[4] = self.drive;
        if s[1] & OPERATION_INCOMPLETE != 0 {
            b[5] = s[3];
        }
        b
    }

    // ------------------------------------------------------------------
    // The track
    // ------------------------------------------------------------------

    /// The track under the heads, read from the image when needed.
    fn track(&mut self) -> Result<&mut Track, Failed> {
        // The 3380 J and K on a 3880 with feature 3005 under diagnostic
        // authorization: the CE tracks only, "regardless of whether the
        // seek precedes or follows the Set File Mask" ([3880] Fig. 4-2;
        // D203). Model choice: file protected, as a seek the mask
        // inhibits.
        if self.feature_3005()
            && self.mask.authorization() == 2
            && matches!(self.geometry.name, "3380-J" | "3380-K")
            && !self.diagnostic_cylinder(self.cylinder)
        {
            return Err(self.protected());
        }
        if self.track.is_none() {
            // A defective track's alternate, where the storage control
            // seeks to it itself (D199 Q2 (a)).
            self.alternate = None;
            if self.redirect && self.defective(self.cylinder, self.head) {
                self.alternate = Some(self.alternate_of(self.cylinder, self.head)?);
            }
            let (cylinder, head) = self.alternate.unwrap_or((self.cylinder, self.head));
            // Parsed from the cached image, into the storage of the track
            // left last.
            let mut t = std::mem::replace(&mut self.left, no_track());
            let mut spare = std::mem::take(&mut self.spare);
            let parsed = self.parse_track(cylinder, head, &mut t, &mut spare);
            self.spare = spare;
            match parsed {
                Ok(()) => self.track = Some(t),
                Err(_) => {
                    self.left = t;
                    return Err(self.equipment());
                }
            }
        }
        Ok(self.track.as_mut().unwrap())
    }

    /// Writes the track under the heads back to the image, its image built
    /// in the storage of the one written before. A CE or SA track beyond
    /// the image goes to the tracks file (D219).
    fn store_track(&mut self) -> Result<(), Failed> {
        let size = self.image.header().track_size as usize;
        let (cylinder, head) = self.alternate.unwrap_or((self.cylinder, self.head));
        let beyond = self.beyond_image(cylinder);
        let at = self.image_cylinder(cylinder);
        let Some(track) = &self.track else {
            return Ok(());
        };
        let image = &mut self.written;
        let written = if beyond {
            track.to_bytes_into(image, size).map(|()| {
                self.chart.put(cylinder, head, image);
            })
        } else {
            track
                .to_bytes_into(image, size)
                .and_then(|()| self.image.write_track_swap(at, head, image))
        };
        self.wrote |= written.is_ok();
        written.map_err(|_| self.equipment())
    }

    /// Parses the track at the seek's `cylinder`, `head` into `t`, its
    /// records' storage from `spare`: from the image, or a CE or SA track
    /// beyond it from the tracks files, one never written as `ferrite dasd
    /// init` formats a track (D219 Q2). A drive without record overflow
    /// (the 3375, the 3380) takes a count's first bit there for its
    /// cylinder's, which the image's track format gives the overflow flag:
    /// so a record on X'FFFD' keeps its cylinder (N125).
    fn parse_track(
        &mut self,
        cylinder: u16,
        head: u16,
        t: &mut Track,
        spare: &mut Vec<Record>,
    ) -> std::io::Result<()> {
        if !self.beyond_image(cylinder) {
            let cylinder = self.image_cylinder(cylinder);
            return self
                .image
                .read_track_with(cylinder, head, |image| t.parse_into(image, spare))
                .and_then(|parsed| parsed);
        }
        match self.chart.get(cylinder, head) {
            Some(image) => t.parse_into(image, spare)?,
            None => {
                let size = self.image.header().track_size as usize;
                let empty = Track::empty(cylinder, head).to_bytes(size)?;
                t.parse_into(&empty, spare)?;
            }
        }
        if !self.geometry.overflow {
            for r in t.records.iter_mut().filter(|r| r.overflow) {
                r.overflow = false;
                r.cylinder |= 0x8000;
            }
        }
        Ok(())
    }

    /// Erases the records of the track under the heads from record `n` on;
    /// their storage is kept for the records to come.
    fn erase_from(&mut self, n: usize) -> Result<(), Failed> {
        self.track()?;
        let records = &mut self.track.as_mut().unwrap().records;
        let n = n.min(records.len());
        self.spare.extend(records.drain(n..));
        Ok(())
    }

    /// The sector of record `n` on the current track ([1617] p. 63).
    fn sector(&mut self, n: usize) -> u8 {
        let (base, divisor, plain, keyed) = self.geometry.sector;
        let (formula, sectors) = (self.geometry.formula, self.geometry.sectors);
        let Ok(track) = self.track() else {
            return 0;
        };
        if n == 0 {
            return 0;
        }
        // The 3380's and the 3390's sector formulas count the areas
        // rounded to cells in bytes ([3990] 4.6.12.1: the space values of
        // the capacity formula; the 3390's cells are 34 bytes, F1).
        let rounded = |n: u32| match formula {
            // The 2314 has no sectors; its Set Sector is rejected.
            Formula::Bytes | Formula::Tolerance(_) => n,
            Formula::Cells { cell, .. } => formula.area(n) * cell,
            Formula::Ibm3390 => formula.area(n) * 34,
        };
        let bytes: u32 = track.records[1..n.min(track.records.len())]
            .iter()
            .map(|r| {
                let key = if r.key.is_empty() {
                    0
                } else {
                    rounded(r.key.len() as u32)
                };
                key + rounded(r.data.len() as u32) + if r.key.is_empty() { plain } else { keyed }
            })
            .sum();
        ((base + bytes) / divisor).min(u32::from(sectors) - 1) as u8
    }

    /// Where the heads are when the track has turned to `sector`: before
    /// the count area of the first record after R0 whose sector, as
    /// [`Self::sector`] gives it, is `sector` or a later one; after the
    /// last record if there is none; at the index point for sector 0, or
    /// while the track cannot be read.
    ///
    /// The sector of a record is the one a program sets to reach it
    /// (what Read Sector gives after it): the search that follows then
    /// takes that record's count area first. A program that sets a
    /// later sector finds its record after the index point, as on the
    /// device, where that costs a revolution.
    fn at_sector(&mut self, sector: u8) -> Position {
        let (base, divisor, plain, keyed) = self.geometry.sector;
        let (formula, sectors) = (self.geometry.formula, self.geometry.sectors);
        if sector == 0 {
            return Position::Index;
        }
        let Ok(track) = self.track() else {
            return Position::Index;
        };
        let rounded = |n: u32| match formula {
            Formula::Bytes | Formula::Tolerance(_) => n,
            Formula::Cells { cell, .. } => formula.area(n) * cell,
            Formula::Ibm3390 => formula.area(n) * 34,
        };
        // The bytes of the records before the one looked at, as the
        // sector formula counts them.
        let mut bytes = 0u32;
        for (n, r) in track.records.iter().enumerate().skip(1) {
            let of = ((base + bytes) / divisor).min(u32::from(sectors) - 1);
            if of >= u32::from(sector) {
                return Position::Data(n - 1);
            }
            let key = if r.key.is_empty() {
                0
            } else {
                rounded(r.key.len() as u32)
            };
            bytes +=
                key + rounded(r.data.len() as u32) + if r.key.is_empty() { plain } else { keyed };
        }
        match track.records.len() {
            0 => Position::Index,
            n => Position::Data(n - 1),
        }
    }

    /// Moves the access mechanism; the track under the heads changes. A
    /// cylinder under fixed heads leaves the arm where it was.
    fn move_to(&mut self, cylinder: u16, head: u16) {
        self.move_counted(cylinder, head, true);
    }

    /// [`Self::move_to`]; a move of the access mechanism to another
    /// cylinder is an access move of the usage counts if `counted` and the
    /// drive counts access moves (D195 Q1).
    fn move_counted(&mut self, cylinder: u16, head: u16, counted: bool) {
        if (cylinder, head) != (self.cylinder, self.head)
            && let Some(t) = self.track.take()
        {
            self.left = t;
            self.alternate = None;
        }
        self.cylinder = cylinder;
        self.head = head;
        if !self.fixed_heads(cylinder) {
            if counted && cylinder != self.arm && self.counts_access_moves() {
                self.count(Counter::Seeks, 1);
            }
            self.arm = cylinder;
        }
        self.position = Position::Index;
    }

    /// Whether `cylinder` is under fixed heads, read "with zero access
    /// time" (D207): cylinders 1-5 of the 3348-70F ([1619] p. 6; [1979]
    /// p. 2), 1-10 of the primary address of a 3344-B2F ([1979] p. 2;
    /// [1619] p. 3).
    fn fixed_heads(&self, cylinder: u16) -> bool {
        let last = match self.geometry.name {
            "3340-70F" => 5,
            "3344-B2F" => 10,
            _ => return false,
        };
        (1..=last).contains(&cylinder)
    }

    /// Whether the drive is a 3344's logical volume (D207).
    fn is_3344(&self) -> bool {
        is_3344(&self.geometry)
    }

    /// The image's cylinder of the seek cylinder `cylinder`: the 3344's CE
    /// and SA cylinders 2,800-2,805 ([3880] pp. 4-6, 4-8, 4-10) are the
    /// image's cylinders after its 698, 698-703 (model choice, D207);
    /// every other cylinder is its own.
    fn image_cylinder(&self, cylinder: u16) -> u16 {
        if self.is_3344() && cylinder >= 2800 {
            cylinder - 2800 + IBM_3344.cylinders
        } else {
            cylinder
        }
    }

    /// The seek time over `distance` cylinders.
    fn seek_time(&self, distance: u16) -> u64 {
        if distance == 0 {
            return 0;
        }
        let full = u64::from(self.geometry.cylinders.saturating_sub(2).max(1));
        let (one, stroke) = self.geometry.seek_ms;
        let (one, stroke) = (u64::from(one) * 1000, u64::from(stroke) * 1000);
        let d = u64::from(distance - 1);
        let micros = match self.geometry.seek_curve {
            None => one + (stroke - one) * d / full,
            Some(points) => on_curve(points, distance),
        };
        micros * MILLISECOND / 1000
    }

    /// Passes the index point: the second time without a qualifying
    /// command is no record found; with multitrack the heads switch to
    /// the next track of the cylinder (p. 66).
    fn pass_index(&mut self, multitrack: bool) -> Result<(), Failed> {
        if multitrack {
            return self.switch_track();
        }
        self.spin_to_index();
        self.indexes = self.indexes.saturating_add(1);
        if self.indexes >= 2 {
            // The heads at the index point, whatever the position says.
            self.spin_hold();
            self.check(0, NO_RECORD_FOUND, 0);
            return Err(END | unit::UNIT_CHECK);
        }
        self.position = Position::Index;
        Ok(())
    }

    /// Moves to the next count area and returns its record, R0 included
    /// unless `skip_r0`. The counts passed are read, that of the record
    /// too (D199 Q5).
    fn next_count(&mut self, multitrack: bool, skip_r0: bool) -> Result<usize, Failed> {
        let n = self.count_ahead(multitrack, skip_r0)?;
        self.pass_count(n)?;
        Ok(n)
    }

    /// [`Self::next_count`] for a command that transfers the record's
    /// count: its errors are met as it is transferred.
    fn count_ahead(&mut self, multitrack: bool, skip_r0: bool) -> Result<usize, Failed> {
        // Without orientation, the next count area to come under the heads
        // (D232 Q5).
        self.track()?;
        self.spin_orient();
        loop {
            if let Some(n) = self.count_on_track(skip_r0)? {
                return Ok(n);
            }
            self.pass_index(multitrack)?;
        }
    }

    /// The next count area before the end of the track, R0 included unless
    /// `skip_r0`; `None` if the index point comes first.
    fn count_on_track(&mut self, skip_r0: bool) -> Result<Option<usize>, Failed> {
        loop {
            let records = self.track()?.records.len();
            let next = match self.position {
                Position::Index | Position::HomeAddress => 0,
                p => p.record().unwrap() + 1,
            };
            if next >= records {
                return Ok(None);
            }
            self.position = Position::Count(next);
            if next == 0 && skip_r0 {
                self.pass_count(0)?;
                continue;
            }
            return Ok(Some(next));
        }
    }

    /// Moves to the home address, through the index point; from where the
    /// static model has the heads at the index point, the rotating disk
    /// waits for it if they are past the home address's start (D232 Q5).
    fn orient_home_address(&mut self, multitrack: bool) -> Result<(), Failed> {
        if self.position != Position::Index {
            self.pass_index(multitrack)?;
        } else {
            self.track()?;
            if self.spin_past_index() {
                self.spin_to_index();
            }
        }
        self.track()?;
        self.position = Position::HomeAddress;
        Ok(())
    }

    /// The record of a Read Data, Read Key and Data, Write Data or Write
    /// Key and Data: the one of the preceding search or Read Count,
    /// otherwise the next one after R0.
    fn current_record(&mut self, multitrack: bool) -> Result<usize, Failed> {
        match self.position {
            Position::Count(n) | Position::Key(n) => Ok(n),
            _ => self.next_count(multitrack, true),
        }
    }

    // ------------------------------------------------------------------
    // Commands
    // ------------------------------------------------------------------

    fn seek(&mut self, command: u8, data: &mut dyn DataTransfer) -> u8 {
        // The file mask (p. 28): 00 all seeks, 01 Seek Cylinder and Seek
        // Head, 10 Seek Head, 11 none.
        let permitted = match command {
            0x07 | 0x13 => self.mask.seeks() == 0,
            0x0B => self.mask.seeks() <= 1,
            _ => self.mask.seeks() <= 2,
        };
        if !permitted {
            return self.protected();
        }
        let (cylinder, head) = if command == 0x13 {
            (0, 0)
        } else {
            let mut arg = [0u8; 6];
            let short = data.fetch(&mut arg) < 6;
            let c = u16::from_be_bytes([arg[2], arg[3]]);
            let h = u16::from_be_bytes([arg[4], arg[5]]);
            let invalid =
                arg[0] != 0 || arg[1] != 0 || !self.reaches(c) || h >= self.geometry.heads;
            if (short || invalid) && self.geometry.control == StorageControl::S2314 {
                // The 2314: seek check with command reject ([3599] p. 31).
                self.check(COMMAND_REJECT | SEEK_CHECK, 0, 0);
                return END | unit::UNIT_CHECK;
            }
            if short {
                return self.reject_after(message::COUNT_TOO_SHORT);
            }
            if invalid {
                return self.reject_after(message::INVALID_ARGUMENT);
            }
            if command == 0x1B {
                (self.cylinder, h)
            } else {
                (c, h)
            }
        };
        // The 3990: a track outside the chain's extent (D144; [3880] p.
        // 4-24).
        if !self.in_extent((cylinder, head)) {
            self.check(0, FILE_PROTECTED, 0);
            return END | unit::UNIT_CHECK;
        }
        // The 3330 on the 3830 model 2: "If ... a Seek or Set Sector
        // command was executed after a record was processed, this byte is
        // zero" ([1617] p. 40; D233 Q2). Model choice: each of the seek
        // commands, Recalibrate a seek to cylinder 0, head 0.
        if self.geometry.sector_cleared_by_seek {
            self.forget_sector();
        }
        // A cylinder under fixed heads needs no access motion ([1619] pp.
        // 3, 6, 16: "Access time is also zero for data stored under fixed
        // heads"; D207); others are reached from the arm's cylinder.
        let distance = if self.fixed_heads(cylinder) {
            0
        } else {
            cylinder.abs_diff(self.arm)
        };
        // The usage counts (D195 Q1): an access move, but not the 3380's
        // recalibrate ([3880] p. 12-30: "do not include recalibrated or
        // retried seeks"); or a seek command that ends normally, which
        // Recalibrate is not.
        let recalibrate = command == 0x13;
        self.move_counted(
            cylinder,
            head,
            !(recalibrate && self.geometry.image_type == 0x80),
        );
        if !recalibrate && !self.counts_access_moves() {
            self.count(Counter::Seeks, 1);
        }
        // The 3880 ends a seek at once and moves the arm when a later
        // command needs it ([3880] pp. 4-5 to 4-8); that time is not
        // modelled.
        if distance == 0 || self.geometry.control.like_3880() {
            return END;
        }
        self.later = Some((self.seek_time(distance), unit::DEVICE_END));
        unit::CHANNEL_END
    }

    fn set_file_mask(&mut self, data: &mut dyn DataTransfer) -> u8 {
        if self.mask.set {
            return self.reject(message::INVALID_SEQUENCE);
        }
        let mut mask = [0u8];
        if data.fetch(&mut mask) < 1 {
            return self.reject_after(message::COUNT_TOO_SHORT);
        }
        // Bit 6 "must be zero" but with feature 3005, where bits 5 and 6
        // are the access authorization ([3880] Fig. 4-2; D203).
        let reserved = if self.feature_3005() { 0x20 } else { 0x22 };
        if mask[0] & reserved != 0 {
            return self.reject_after(message::INVALID_ARGUMENT);
        }
        self.mask = FileMask {
            value: mask[0],
            set: true,
        };
        END
    }

    /// Read Sector gives zero until a record is processed or a Set
    /// Sector is executed (D233).
    fn forget_sector(&mut self) {
        self.processed = None;
        self.set_sector = None;
    }

    fn set_sector(&mut self, data: &mut dyn DataTransfer) -> u8 {
        let mut sector = [0u8];
        if data.fetch(&mut sector) < 1 {
            return self.reject_after(message::COUNT_TOO_SHORT);
        }
        match sector[0] {
            s if s < self.geometry.sectors => {
                self.position = self.at_sector(s);
                self.processed = None;
                self.set_sector = Some(sector[0]);
                // On the rotating disk, device end when the sector comes
                // round (D232 Q6).
                self.spin_hold();
                match self.spin_sector_wait(s, 0) {
                    0 => END,
                    wait => {
                        self.later = Some((wait, unit::DEVICE_END));
                        unit::CHANNEL_END
                    }
                }
            }
            // X'FF', and an argument beyond the last sector: accepted, the
            // orientation lost. The manual rejects an argument beyond the
            // last sector but X'FF' (command reject, [3880] p. 4-16);
            // Ferrite accepts it as Hercules does, for MVS/CE 4.1, whose
            // catalog sends sectors 238 and 240 to a 3380 (D74). By the
            // manual, the arms were:
            //
            //     255 => {
            //         self.position = self.position.passed();
            //         END
            //     }
            //     _ => self.reject_after(message::INVALID_ARGUMENT),
            _ => {
                self.position = self.position.passed();
                END
            }
        }
    }

    /// The searches (pp. 34-40): Equal (X'31', X'29'), High (X'51',
    /// X'49'), Equal or High (X'71', X'69'), Home Address Equal (X'39').
    /// A short count compares only the bytes received.
    fn search(&mut self, command: u8, multitrack: bool, data: &mut dyn DataTransfer) -> u8 {
        let (equal, high) = (command & 0x20 != 0, command & 0x40 != 0);
        let result = match command {
            0x39 => self.search_home_address(multitrack, data),
            0x31 | 0x51 | 0x71 => self.search_id(multitrack, data, equal, high),
            0x2D | 0x4D | 0x6D => self.search_key_and_data(multitrack, data, equal, high),
            _ => self.search_key(multitrack, data, equal, high),
        };
        match result {
            Ok(true) => END | unit::STATUS_MODIFIER,
            Ok(false) => END,
            Err(status) => status,
        }
    }

    fn search_home_address(
        &mut self,
        multitrack: bool,
        data: &mut dyn DataTransfer,
    ) -> Result<bool, Failed> {
        let mut arg = [0u8; 4];
        let n = data.fetch(&mut arg);
        let arg = &arg[..n];
        self.last = Last::Other;
        self.orient_home_address(multitrack)?;
        self.pass_home_address()?;
        let t = self.track()?;
        let mut ha = [0u8; 4];
        ha[..2].copy_from_slice(&t.cylinder.to_be_bytes());
        ha[2..].copy_from_slice(&t.head.to_be_bytes());
        let found = arg == &ha[..arg.len()];
        if found {
            self.last = Last::HomeAddress {
                searched: arg.len() >= 4,
            };
        }
        Ok(found)
    }

    fn search_id(
        &mut self,
        multitrack: bool,
        data: &mut dyn DataTransfer,
        equal: bool,
        high: bool,
    ) -> Result<bool, Failed> {
        let mut arg = [0u8; 5];
        let n = data.fetch(&mut arg);
        let arg = &arg[..n];
        self.last = Last::Other;
        let n = self.next_count(multitrack, false)?;
        let id = self.track()?.records[n].count();
        let id = &id[..arg.len()];
        let found = (equal && id == arg) || (high && id > arg);
        // Search ID Equal on all five bytes permits the writes (p. 54).
        if found && !high && arg.len() == 5 {
            self.last = Last::Equal {
                id: true,
                read: false,
            };
        }
        self.processed = Some(n);
        Ok(found)
    }

    fn search_key(
        &mut self,
        multitrack: bool,
        data: &mut dyn DataTransfer,
        equal: bool,
        high: bool,
    ) -> Result<bool, Failed> {
        // The same record after a Search ID or Read Count, otherwise the
        // next one after R0 (p. 37).
        let n = match self.position {
            Position::Count(n) => n,
            _ => self.next_count(multitrack, true)?,
        };
        self.last = Last::Other;
        self.processed = Some(n);
        let length = self.track()?.records[n].key.len();
        if length == 0 {
            // Without a key: never satisfied; a Read Data reads the next
            // record (p. 38). Model choice, as on the oracle: the
            // argument is taken without a comparison (not stated).
            data.fetch_up_to(&mut [0u8; 255]);
            self.position = Position::Data(n);
            return Ok(false);
        }
        // A key has at most 255 bytes: its argument is taken on the stack
        // and compared with the key in the track.
        let mut arg = [0u8; 255];
        let received = data.fetch(&mut arg[..length]);
        let complete = received == length;
        // The key area searched (D199 Q5).
        self.meet(Area::Key, n, 0, true, Segment::WHOLE).ended()?;
        let key = &self.track()?.records[n].key;
        let (key, arg) = (&key[..received], &arg[..received]);
        let found = (equal && key == arg) || (high && key > arg);
        self.position = Position::Key(n);
        // Searched: the key area, at its length on the track (D195 Q1).
        self.count(Counter::Read, length);
        if found && !high && complete {
            self.last = Last::Equal {
                id: false,
                read: false,
            };
        }
        Ok(found)
    }

    /// Search Key and Data, the 2314's file scan ([3599] pp. 36-38, Fig.
    /// 32): the argument against the key area and then the data area of
    /// the record, through its overflow segments (p. 49); a byte X'FF' of
    /// the argument is not compared. Equal: every compared byte; high: the
    /// record's byte is higher at the first that differs. A record without
    /// a key compares its data; no more bytes are compared than the CCW
    /// count gives (a truncated search, p. 37). The record is the one
    /// Search Key takes. Overflow incomplete names in sense byte 5 the
    /// Continue Scan command for the comparison so far (p. 27). Model
    /// choice: afterwards the data area is passed, as the comparison went
    /// through it, so that a Read takes the next record (the manual's
    /// file-scan program reorients with Search ID after a hit, p. 38).
    fn search_key_and_data(
        &mut self,
        multitrack: bool,
        data: &mut dyn DataTransfer,
        equal: bool,
        high: bool,
    ) -> Result<bool, Failed> {
        let n = match self.position {
            Position::Count(n) => n,
            _ => self.next_count(multitrack, true)?,
        };
        self.last = Last::Other;
        self.processed = Some(n);
        self.scan(n, true, std::cmp::Ordering::Equal, data, equal, high)
    }

    /// Continue Scan, the 2314's (D202; [3599] pp. 27, 49-51, 66): "search
    /// data commands that operate like a read data command, except that
    /// data is searched rather than read" (p. 50). The data area of the
    /// record Read Data would take, and of its overflow segments, against
    /// the argument, as Search Key and Data compares; no key. X'25' Search
    /// Equal, X'45' Search High and X'65' Search High or Equal compare;
    /// X'55' Not Set Status Modifier and X'75' Set Status Modifier continue
    /// a search already decided (p. 27). No chaining requirements (p. 50).
    /// Model choices: X'35', which App. B also names Set Status Modifier
    /// and sense byte 5 never gives, as X'75'; Fig. 44's "If CCW count
    /// equals key length, command is effectively a 'Search Key'" taken as
    /// said of the Search Key and Data being continued; the multitrack
    /// forms (X'A5' to X'F5') as the multitrack Read Data.
    fn continue_scan(&mut self, command: u8, multitrack: bool, data: &mut dyn DataTransfer) -> u8 {
        use std::cmp::Ordering;
        let (order, equal, high) = match command {
            0x25 => (Ordering::Equal, true, false),
            0x45 => (Ordering::Equal, false, true),
            0x65 => (Ordering::Equal, true, true),
            0x55 => (Ordering::Less, false, false),
            _ => (Ordering::Greater, false, true),
        };
        let result = (|| {
            let n = self.current_record(multitrack)?;
            self.last = Last::Other;
            self.processed = Some(n);
            self.scan(n, false, order, data, equal, high)
        })();
        match result {
            Ok(true) => END | unit::STATUS_MODIFIER,
            Ok(false) => END,
            Err(status) => status,
        }
    }

    /// The comparison of a Search Key and Data or a Continue Scan from
    /// record `n` on, its key and data area if `key`, else its data area,
    /// through its overflow segments, with the comparison so far `order`;
    /// whether the search is satisfied. The orientation after the data
    /// area of the last segment. The areas are compared where they are in
    /// the track, the argument in storage the device keeps.
    fn scan(
        &mut self,
        n: usize,
        key: bool,
        order: std::cmp::Ordering,
        data: &mut dyn DataTransfer,
        equal: bool,
        high: bool,
    ) -> Result<bool, Failed> {
        let mut argument = std::mem::take(&mut self.argument);
        let found = self.scan_with(n, key, order, data, equal, high, &mut argument);
        self.argument = argument;
        found
    }

    /// [`Self::scan`] with the storage for the argument.
    #[allow(clippy::too_many_arguments)]
    fn scan_with(
        &mut self,
        n: usize,
        mut key: bool,
        mut order: std::cmp::Ordering,
        data: &mut dyn DataTransfer,
        equal: bool,
        high: bool,
        argument: &mut Vec<u8>,
    ) -> Result<bool, Failed> {
        use std::cmp::Ordering;
        // Continue Scan: X'25', X'45', X'65' for equal so far; X'75' for a
        // high search with the record high; X'55' otherwise.
        let restart_of = |order: Ordering| match order {
            Ordering::Equal if high && equal => 0x65,
            Ordering::Equal if high => 0x45,
            Ordering::Equal => 0x25,
            Ordering::Greater if high => 0x75,
            _ => 0x55,
        };
        let mut last = n;
        loop {
            // The key and data areas searched (D199 Q5). Only the 2314
            // has these commands, and it does not retry. A check ends the
            // search after its area: the argument's bytes up to there
            // were taken.
            let segment = Segment {
                first: last == n,
                ..self.segment_of(last, false, restart_of(order))
            };
            let key_check = if key {
                self.meet(Area::Key, last, 0, false, segment)
            } else {
                Outcome::Clean
            };
            let in_key = !matches!(key_check, Outcome::Clean);
            let data_check = if in_key {
                Outcome::Clean
            } else {
                self.meet(Area::Data, last, 0, false, segment)
            };
            let r = &self.track()?.records[last];
            let segment_key: &[u8] = if key { &r.key } else { &[] };
            argument.clear();
            let taken = if in_key { 0 } else { r.data.len() };
            argument.resize(segment_key.len() + taken, 0);
            let received = data.fetch(argument);
            key_check.ended()?;
            data_check.ended()?;
            if order.is_eq() {
                let segment = segment_key.iter().chain(&r.data);
                for (&device, &program) in segment.zip(&argument[..received]) {
                    if program != 0xFF && device != program {
                        order = device.cmp(&program);
                        break;
                    }
                }
            }
            key = false;
            let overflow = r.overflow;
            if !(self.geometry.overflow && overflow) {
                break;
            }
            last = self.overflow_next(restart_of(order))?;
        }
        self.position = Position::Data(last);
        Ok((equal && order.is_eq()) || (high && order.is_gt()))
    }

    /// Space Count ([3599] pp. 38, 39, Fig. 33; [1592] p. 27; [3880] p.
    /// 4-11): spaces over the next count area, as for a defective one, and
    /// takes the key length (byte 0) and data length (bytes 1-2) of that
    /// record from the program, bytes not sent zero. Chained from a read,
    /// write, search or Space Count it takes the next count; otherwise it
    /// starts at the index point and takes R0's. CE and DE at the end
    /// (the 3830 and 3880; model choice for the 2314, which does not say).
    /// The 3830 and the 3880 refuse it after a format write or Erase.
    fn space_count(&mut self, previous: u8, data: &mut dyn DataTransfer) -> u8 {
        const READS: [u8; 7] = [0x1A, 0x12, 0x16, 0x06, 0x0E, 0x1E, 0x5E];
        const SEARCHES: [u8; 16] = [
            0x39, 0x31, 0x51, 0x71, 0x29, 0x49, 0x69, 0x2D, 0x4D, 0x6D, 0x25, 0x35, 0x45, 0x55,
            0x65, 0x75,
        ];
        const WRITES: [u8; 7] = [0x19, 0x15, 0x1D, 0x01, 0x11, 0x05, 0x0D];
        let control = self.geometry.control;
        if control != StorageControl::S2314 && matches!(previous, 0x19 | 0x15 | 0x1D | 0x01 | 0x11)
        {
            return self.reject(message::INVALID_SEQUENCE);
        }
        let mut arg = [0u8; 3];
        data.fetch(&mut arg);
        let (kl, dl) = (arg[0], u16::from_be_bytes([arg[1], arg[2]]));
        let chained = previous == 0x0F
            || READS.contains(&previous)
            || SEARCHES.contains(&previous)
            || WRITES.contains(&previous);
        let records = match self.track() {
            Ok(track) => track.records.len(),
            Err(status) => return status,
        };
        let next = match self.position {
            _ if !chained => 0,
            Position::Index | Position::HomeAddress => 0,
            p => p.record().map_or(0, |n| n + 1),
        };
        if next >= records {
            // The index point comes before the count: no record found on
            // the 2314 ([3599] p. 39), invalid track format on the 3830
            // and 3880 ([1592] p. 27).
            let byte1 = if control == StorageControl::S2314 {
                NO_RECORD_FOUND
            } else {
                INVALID_TRACK_FORMAT
            };
            self.check(0, byte1, 0);
            return END | unit::UNIT_CHECK;
        }
        self.indexes = 0;
        self.last = Last::Other;
        self.space_counted = true;
        self.position = Position::Count(next);
        self.processed = Some(next);
        self.spaced = Some((kl, dl));
        END
    }

    /// Device Reserve or Device Release with a channel-switch feature
    /// ([3599] pp. 52-54; [1592] pp. 51, 52; [3880] pp. 4-65, 4-68): the
    /// sense bytes are read as Sense reads them, and the device is
    /// reserved to its channel path or released. Not after a Set File Mask
    /// in the chain (nor, on the 3830 and 3880, a Space Count, refused
    /// before).
    fn reserve(&mut self, reserve: bool, previous: u8, data: &mut dyn DataTransfer) -> u8 {
        if self.mask.set {
            return self.reject(message::INVALID_SEQUENCE);
        }
        // The 3990: Device Reserve first in the program; Device Release not
        // after Read IPL on the 3390 (GA32-0099-06 4.12.1, 4.12.2: command
        // reject, format 0 message 2, invalid sequence).
        if self.geometry.control == StorageControl::S3990
            && ((reserve && previous != 0)
                || (!reserve && self.ipl_read && self.geometry.image_type == 0x90))
        {
            return self.reject(message::INVALID_SEQUENCE);
        }
        // To the interface that issues it, or to its path group; a release
        // ends only its own reservation, or its group's (D135, D212 Q4;
        // [0274] 2.12.1, 2.12.2).
        if reserve {
            self.holders.reserved = self.group_of(self.current);
        } else if self.holders.reserved.contains(&self.current) {
            self.holders.reserved.clear();
        }
        self.store_sense(data);
        END
    }

    /// Unconditional Reserve ([3880] p. 4-66): as Device Reserve, also
    /// taking the device from another path's reservation, and only as the
    /// first command of the chain; otherwise unit check with channel end
    /// and device end, command reject (model choice: invalid sequence).
    fn unconditional_reserve(&mut self, previous: u8, data: &mut dyn DataTransfer) -> u8 {
        if previous != 0 {
            return self.reject_after(message::INVALID_SEQUENCE);
        }
        // It takes the drive from the interface that held it (D135), for
        // its path group (D212 Q4; [0274] 2.12.3); another interface's
        // program between its commands lost its interruption
        // ([`Paths::execute_from`], D215 Q1). On the 3990 the interfaces
        // whose reservation or contingent allegiance it resets are owed
        // unit check, equipment check, format 3, message F ([3990] 4.12.3;
        // D215 Q2), and another interface's unread sense is not this one's:
        // it reads its own. The 3880 gives the other interface no unit
        // check, and its Unconditional Reserve reads the storage
        // director's sense bytes as they are (N41).
        let group = self.group_of(self.current);
        if self.geometry.control == StorageControl::S3990 {
            let reset: Vec<Interface> = self
                .holders
                .reserved
                .iter()
                .copied()
                .filter(|i| !group.contains(i))
                .chain(self.holders.contingent.filter(|&i| i != self.current))
                .collect();
            if self.holders.contingent.is_some_and(|i| i != self.current) {
                self.sense = [0; 32];
            }
            for i in reset {
                self.reset_left.insert(i, subsystem::Left::ChainUrEd);
            }
        }
        self.holders.reserved = group;
        self.holders.contingent = None;
        self.store_sense(data);
        END
    }

    /// The sense bytes to the program, then reset, as Sense does.
    fn store_sense(&mut self, data: &mut dyn DataTransfer) {
        self.indexes = 0;
        if self.geometry.control.like_3880() {
            self.position = self.position.passed();
        }
        // A set of usage counts that overflowed (D195 Q3, D197 Q1): its
        // record as it was made, then the set is reset. Another
        // interface's command that reads the sense bytes, its
        // Unconditional Reserve, reads those of no unit check, and the set
        // stays owed to its own interface ([3880] p. 2-8: "on that
        // interface"; D213, N113). A plain unit check's sense bytes are
        // read as they are (N41).
        match self.offloading.take() {
            Some(interface) if interface == self.usage_interface() => {
                data.store(&self.sense[..24]);
                self.sense = [0; 32];
                if let Some(usage) = &mut self.usage {
                    usage.reset(interface, true);
                }
                return;
            }
            Some(_) => self.sense = [0; 32],
            None => {}
        }
        let n = match self.geometry.control {
            StorageControl::S3990 => 32,
            StorageControl::S2314 => 6,
            _ => 24,
        };
        data.store(&self.sense_bytes()[..n]);
        self.sense = [0; 32];
    }

    /// End of file: unit exception for a record with data length zero.
    fn end_of_file(record: &Record) -> u8 {
        if record.data.is_empty() {
            END | unit::UNIT_EXCEPTION
        } else {
            END
        }
    }

    fn read(&mut self, command: u8, multitrack: bool, data: &mut dyn DataTransfer) -> u8 {
        let result = (|| -> Result<u8, Failed> {
            match command {
                // Read Home Address: flag, CC, HH (p. 46).
                0x1A => {
                    self.last = Last::Other;
                    self.orient_home_address(multitrack)?;
                    self.indexes = 0;
                    let outcome = self.meet(Area::HomeAddress, 0, 0, true, Segment::WHOLE);
                    // Bits 0-5 of the flag are the storage director's,
                    // zero; bits 6-7 as written (D199 Q1).
                    let flag = self.flag();
                    let t = self.track()?;
                    let mut ha = [flag, 0, 0, 0, 0];
                    ha[1..3].copy_from_slice(&t.cylinder.to_be_bytes());
                    ha[3..].copy_from_slice(&t.head.to_be_bytes());
                    outcome.store(data, &ha);
                    outcome.end(data)?;
                    Ok(END)
                }
                // Read Count: the next count after R0.
                0x12 => {
                    self.last = Last::Other;
                    let n = self.count_ahead(multitrack, true)?;
                    self.processed = Some(n);
                    self.transfer(Area::Count, n, &mut 0, true, Segment::WHOLE, data)?;
                    Ok(END)
                }
                // Read R0: from the index point unless the home address
                // was just passed.
                0x16 => {
                    self.last = Last::Other;
                    if self.position != Position::HomeAddress {
                        self.orient_home_address(multitrack)?;
                        self.pass_home_address()?;
                    }
                    // A track erased after its home address (Write Home
                    // Address, Write Special Home Address) has no R0: the
                    // heads come round to the index point, and the second
                    // time is no record found.
                    while self.track()?.records.is_empty() {
                        self.pass_index(multitrack)?;
                        self.orient_home_address(multitrack)?;
                        self.pass_home_address()?;
                    }
                    self.indexes = 0;
                    self.position = Position::Data(0);
                    self.processed = Some(0);
                    let mut before = 0;
                    for area in [Area::Count, Area::Key, Area::Data] {
                        self.transfer(area, 0, &mut before, true, Segment::WHOLE, data)?;
                    }
                    let r = &self.track()?.records[0];
                    let (status, areas) = (Self::end_of_file(r), r.key.len() + r.data.len());
                    self.count(Counter::Read, areas);
                    Ok(status)
                }
                // Read Count, Key and Data: the next record after R0.
                0x1E => {
                    self.last = Last::Other;
                    let n = self.count_ahead(multitrack, true)?;
                    self.indexes = 0;
                    self.position = Position::Data(n);
                    self.processed = Some(n);
                    let mut before = 0;
                    self.transfer(Area::Count, n, &mut before, true, Segment::WHOLE, data)?;
                    self.transfer(Area::Key, n, &mut before, true, Segment::WHOLE, data)?;
                    let segment = self.segment_of(n, true, 0x06);
                    self.transfer(Area::Data, n, &mut before, true, segment, data)?;
                    let r = &self.track()?.records[n];
                    let (status, areas) = (Self::end_of_file(r), r.key.len() + r.data.len());
                    self.count(Counter::Read, areas);
                    self.read_overflow(n, &mut before, data)?;
                    Ok(status)
                }
                // Read Data, Read Key and Data.
                _ => {
                    let n = self.current_record(multitrack)?;
                    self.indexes = 0;
                    self.position = Position::Data(n);
                    self.processed = Some(n);
                    if let Last::Equal { read, .. } = &mut self.last {
                        *read = true;
                    } else {
                        self.last = Last::Other;
                    }
                    let lengths = {
                        let r = &self.track()?.records[n];
                        (r.key.len(), r.data.len())
                    };
                    // Right after a Space Count, with the lengths it was
                    // given, when they are not the record's: on the 3830
                    // none given is as a record without data, unit
                    // exception ([1592] p. 27), others a data check (model
                    // choice); on the 3880 a data check ([3880] p. 4-11).
                    // The 2314 as the 3830 (model choice: [3599] p. 39
                    // says only that they are used).
                    if let Some((kl, dl)) = self.spaced.take()
                        && (usize::from(kl), usize::from(dl)) != lengths
                    {
                        if (kl, dl) == (0, 0) && !self.geometry.control.like_3880() {
                            return Ok(END | unit::UNIT_EXCEPTION);
                        }
                        self.check(DATA_CHECK, 0, 0);
                        return Err(END | unit::UNIT_CHECK);
                    }
                    let mut before = 0;
                    if command == 0x0E {
                        self.transfer(Area::Key, n, &mut before, true, Segment::WHOLE, data)?;
                    }
                    let segment = self.segment_of(n, true, 0x06);
                    self.transfer(Area::Data, n, &mut before, true, segment, data)?;
                    let r = &self.track()?.records[n];
                    let status = Self::end_of_file(r);
                    self.count(Counter::Read, before);
                    self.read_overflow(n, &mut before, data)?;
                    Ok(status)
                }
            }
        })();
        result.unwrap_or_else(|status| status)
    }

    /// Read Multiple Count, Key and Data: the records from the next count
    /// after R0 to the end of the track. If the index point comes first,
    /// "channel end and device end status are presented and no data is
    /// transferred" ([3880] p. 4-54; [3990] 4.7.8: "does not report an
    /// exception condition"). Neither manual makes that depend on the
    /// track orientation: an unoriented command, too, starts at the next
    /// count under the heads and ends at the index point. That index point
    /// counts towards no record found of the commands after it, as no home
    /// address or data area was read ([3880] p. 9-3), but is no error of
    /// this command, even as the second of the chain.
    fn read_multiple(&mut self, data: &mut dyn DataTransfer) -> u8 {
        self.last = Last::Other;
        let result = (|| -> Result<u8, Failed> {
            self.track()?;
            self.spin_orient();
            let Some(first) = self.count_on_track(true)? else {
                self.spin_to_track_end();
                self.indexes = self.indexes.saturating_add(1);
                self.position = Position::Index;
                return Ok(END);
            };
            self.indexes = 0;
            let records = self.track()?.records.len();
            let mut areas = 0;
            let mut before = 0;
            for n in first..records {
                self.position = Position::Data(n);
                self.processed = Some(n);
                // "Command retry is used only on the first record
                // processed by the command" ([3880] p. 4-55; D199 Q5).
                let retry = n == first;
                for area in [Area::Count, Area::Key, Area::Data] {
                    self.transfer(area, n, &mut before, retry, Segment::WHOLE, data)?;
                }
                let r = &self.track()?.records[n];
                areas += r.key.len() + r.data.len();
            }
            self.count(Counter::Read, areas);
            Ok(END)
        })();
        result.unwrap_or_else(|status| status)
    }

    fn read_ipl(&mut self, data: &mut dyn DataTransfer) -> u8 {
        if self.mask.set {
            return self.reject(message::INVALID_SEQUENCE);
        }
        self.move_to(0, 0);
        self.spin_to_index();
        self.indexes = 0;
        let result = (|| -> Result<u8, Failed> {
            let n = self.next_count(false, true)?;
            self.position = Position::Data(n);
            self.processed = Some(n);
            self.transfer(Area::Data, n, &mut 0, true, Segment::WHOLE, data)?;
            let r = &self.track()?.records[n];
            let (status, areas) = (Self::end_of_file(r), r.data.len());
            self.count(Counter::Read, areas);
            Ok(status)
        })();
        result.unwrap_or_else(|status| status)
    }

    /// Whether the file mask permits a write; the prerequisites of the
    /// command in the chain (pp. 54-60).
    fn may_write(&mut self, kind: WriteKind) -> Result<(), Failed> {
        let permitted = match self.mask.writes() {
            0 => kind != WriteKind::HomeAddressOrR0,
            1 => false,
            2 => kind == WriteKind::Update,
            _ => true,
        };
        if permitted {
            return Ok(());
        }
        // Not executed, unit check in initial status (D143): command reject
        // and file protected on the 2314 ([3599] pp. 25, 26, 29, 59);
        // command reject alone on the 3830 and 3880, whose format 0
        // messages have none for it ([1592] folios 28, 88, 89; [1617]
        // folios 20, 74, 75, 82, 83; [3880] pp. 4-13, 8-1 to 12-4); on the
        // 3990 command reject with format 0, message 2 ([3990] 4.9.2 to
        // 4.9.7).
        Err(match self.geometry.control {
            StorageControl::S2314 => self.inhibited(COMMAND_REJECT, FILE_PROTECTED),
            StorageControl::S3990 => self.reject(message::INVALID_SEQUENCE),
            StorageControl::S3830 | StorageControl::S3880 => self.reject(message::NONE),
        })
    }

    fn write(&mut self, command: u8, previous: u8, data: &mut dyn DataTransfer) -> u8 {
        // Write Special Count, Key and Data needs record overflow: not
        // valid for the 3380 ([3880] p. 4-81).
        if command == 0x01 && !self.geometry.overflow {
            return self.reject(message::INVALID_COMMAND);
        }
        // A read-only drive with a switch rejects any write command
        // ("When the switch is set to Read Only, any write command is
        // rejected", [1666] p. 43): before the command's sequence and file
        // mask are checked (D141); the 2314 as a write its file mask
        // inhibits (N58).
        if self.read_only {
            match self.read_only_kind() {
                ReadOnly::Switch => return self.inhibited(COMMAND_REJECT, WRITE_INHIBITED),
                ReadOnly::FileMask => return self.inhibited(COMMAND_REJECT, FILE_PROTECTED),
                ReadOnly::Path => {}
            }
        }
        // Write Special Home Address: a Set File Mask "allowing execution
        // of Diagnostic commands" before the write mask is looked at
        // ([3880] p. 4-74; D204).
        if command == 0x09 && !self.diagnostic_permitted() {
            return self.reject(message::DIAGNOSTIC_NOT_PERMITTED);
        }
        let kind = match command {
            0x19 | 0x09 | 0x15 => WriteKind::HomeAddressOrR0,
            0x1D | 0x01 | 0x11 => WriteKind::Format,
            _ => WriteKind::Update,
        };
        if let Err(status) = self.may_write(kind) {
            return status;
        }
        let sequence = match command {
            // Write Special Home Address: no search before it; the manual
            // advises one (p. 4-75).
            0x19 | 0x09 => true,
            0x15 => matches!(self.last, Last::HomeAddress { .. }),
            // Write CKD and Erase, after an update write where
            // `update_then_format` says so.
            0x1D | 0x11 => matches!(self.last, Last::Format | Last::Equal { .. } | Last::Updated),
            // Write Special Count, Key and Data: its Note names only Read
            // Data and Read Key and Data (and the drives that reach
            // `Last::Updated` have no record overflow, so reject it above).
            0x01 => matches!(self.last, Last::Format | Last::Equal { .. }),
            0x05 => matches!(self.last, Last::Equal { read: false, .. }),
            // Write Key and Data: after Search ID Equal only.
            _ => {
                self.last
                    == Last::Equal {
                        id: true,
                        read: false,
                    }
            }
        };
        if !sequence {
            return self.reject(message::INVALID_SEQUENCE);
        }
        // A format write other than Write Home Address and Write R0 on a
        // defective track: command reject on the 3880 ([3880] pp. 8-1,
        // 9-1, 10-1, 11-1, 12-1, "Attempting a format write command
        // (other than Write Home Address or Write R0) on a defective
        // track"; no message names it, N111), and on the 3830 Write CKD or
        // Write Special CKD after Write R0 there ([1592] folios 57, 58;
        // [1617] folio 82 item 7); the 3990 writes the alternate (D199
        // Q2). On the 3880 only where the write would act on the defective
        // track itself: after a command that stays on the addressed track
        // (Write R0, or any on the 3340 and 3344, whose storage control
        // does not seek to the alternate). Where the storage control has
        // gone to the alternate, as after a Search ID Equal there, the
        // write is on the alternate, which it writes (D199 Q2 (a):
        // MVS/SP's IEBGENER writes through an assigned alternate).
        if kind == WriteKind::Format
            && self.defective(self.cylinder, self.head)
            && match self.geometry.control {
                StorageControl::S3880 => self.alternate.is_none(),
                StorageControl::S3830 => command != 0x11 && previous == 0x15,
                _ => false,
            }
        {
            return self.reject(message::NONE);
        }
        // Where the program follows R0, any other write but Write Home
        // Address and Write R0 on a defective track: track condition check
        // ([3599] folio 25: "or any write command"; [3880] p. 10-8, message
        // D; D199 Q2 (b)).
        if !self.medium.flags.tracks.is_empty()
            && !self.transparent()
            && !self.exempt
            && self.known() & 2 != 0
        {
            return self.defective_track();
        }
        // "A valid write command" on a path in the inhibit-write state
        // ([3990] 5.2.1, 6.2.2; [3880] pp. 4-92, 12-4): after its checks, a
        // read-only 3380 or 3390 (N59), or a path Diagnostic Control
        // inhibited (D194 Q4).
        if let Some(status) = self.write_inhibited() {
            return status;
        }
        self.indexes = 0;
        let result = (|| -> Result<u8, Failed> {
            match command {
                0x19 => self.write_home_address(data, false),
                0x09 => self.write_special_home_address(data),
                0x15 => self.write_record(data, 0, false),
                // Write Special Count, Key and Data: as Write Count, Key
                // and Data, with the overflow bit in the flag byte ([1592]
                // p. 58).
                0x1D | 0x01 => {
                    let n = self.position.record().unwrap_or(0);
                    self.write_record(data, n + 1, command == 0x01)
                }
                0x11 => {
                    let n = self.position.record().unwrap_or(0);
                    let mut count = [0u8; 8];
                    data.fetch_up_to(&mut count);
                    self.track()?.records.truncate(n + 1);
                    self.store_track()?;
                    self.last = Last::Other;
                    // Erase takes the rest of the revolution (D232 Q7).
                    self.spin_to_index();
                    self.spin_hold();
                    Ok(END)
                }
                _ => self.write_update(command, data),
            }
        })();
        result.unwrap_or_else(|status| status)
    }

    /// Whether Write CKD and Erase may follow a Write Data or Write Key and
    /// Data between them and their search: on the 3375 and the 3380 on the
    /// 3880 ("On 3375 and 3380 devices, a Write Data, or Write Key and Data
    /// command may be inserted between a Search ID and Write CKD command;
    /// or a Write Data command may be inserted between a Search Key and
    /// Write CKD command", [3880] p. 4-79, Note; Erase's Note on p. 4-78
    /// the same), and on every drive on the 3990 ([3990] 4.9.5 and 4.9.7,
    /// Notes). The 2314, 3330, 3340 and 3350 keep the rule without it:
    /// only Read Data or Read Key and Data in between.
    fn update_then_format(&self) -> bool {
        match self.geometry.control {
            StorageControl::S3990 => true,
            StorageControl::S3880 => matches!(self.geometry.image_type, 0x75 | 0x80),
            StorageControl::S2314 | StorageControl::S3830 => false,
        }
    }

    /// Whether the drive has Read Special Home Address and Write Special
    /// Home Address: the 3375, and the 3380 on the 3880 ("This command is
    /// valid for 3375s, and 3380s only", [3880] p. 4-48; D204).
    fn special_home_address(&self) -> bool {
        self.geometry.image_type == 0x75
            || (self.geometry.image_type == 0x80 && self.geometry.control == StorageControl::S3880)
    }

    /// Whether the chain's file mask allows the diagnostic commands (D204):
    /// bit 5 ([3880] Fig. 4-2); with feature 3005 any access authorization
    /// but normal, '01', '10' or '11' (model choice: Fig. 4-2 names none;
    /// '10' is the diagnostic authorization, '01' the one under which the
    /// Device Support Facilities program reaches the data tracks whose
    /// surface defects Write Special Home Address defines, and '11' acts
    /// as '01', D203). Without feature 3005 bit 6 is rejected, so bits
    /// 5-6 are '10' exactly when bit 5 is on.
    fn diagnostic_permitted(&self) -> bool {
        self.mask.authorization() != 0
    }

    /// The length of the special home address area: 27 bytes on the 3375,
    /// 28 on the 3380 ([3880] pp. 4-48, 4-74, 4-75).
    fn special_home_address_length(&self) -> usize {
        if self.geometry.image_type == 0x75 {
            27
        } else {
            28
        }
    }

    /// Read Special Home Address ([3880] p. 4-48; D204): with the file mask's
    /// diagnostic permission, and with feature 3005 after a Seek, Seek
    /// Cylinder, Read IPL or Recalibrate earlier in the chain (model
    /// choice: not necessarily just before it). The area in the layout of
    /// p. 4-75: the skip control, segment number, physical address and
    /// flag, then the cylinder and head, four bytes not used. Model choice:
    /// all zero but the cylinder and head and the flag's bits 6-7, as the
    /// image records no surface defects, skips or physical addresses; the
    /// flag's bits 6-7 are those written (D199 Q1). From the index point,
    /// as Read Home Address; the heads are after the home address.
    fn read_special_home_address(&mut self, data: &mut dyn DataTransfer) -> u8 {
        if !self.diagnostic_permitted() {
            return self.reject(message::DIAGNOSTIC_NOT_PERMITTED);
        }
        if self.feature_3005() && !self.addressed {
            return self.reject(message::INVALID_SEQUENCE);
        }
        self.last = Last::Other;
        let length = self.special_home_address_length();
        let flag = self.flag();
        let result = (|| -> Result<u8, Failed> {
            self.orient_home_address(false)?;
            self.indexes = 0;
            let t = self.track()?;
            let mut area = [0u8; 28];
            let area = &mut area[..length];
            let at = length - 8;
            area[at..at + 2].copy_from_slice(&t.cylinder.to_be_bytes());
            area[at + 2..at + 4].copy_from_slice(&t.head.to_be_bytes());
            area[at - 1] = flag;
            data.store(area);
            Ok(END)
        })();
        result.unwrap_or_else(|status| status)
    }

    /// Write Special Home Address ([3880] pp. 4-74, 4-75; D204), after the
    /// checks of [`Self::write`]: the area of [`Self::read_special_home_address`].
    /// "The skip control, segment number, physical address, cylinder
    /// number, and head number are checked for validity. Any invalid
    /// value causes the command to be rejected and no home address is
    /// written." Model choice: valid are zeros, which Read Special Home
    /// Address gives (Ferrite records no surface defects, so a defect
    /// definition is refused rather than lost), and the track's own
    /// cylinder and head, as for Write Home Address on the 3375 and 3380
    /// (p. 4-72). The flag's bits 0-5 are reset; bits 6-7 are kept in the
    /// sidecar (D199 Q1). The rest of the track is erased; Write
    /// R0 may follow (any other command finds the heads at the index
    /// point, [`Self::command`]).
    fn write_special_home_address(&mut self, data: &mut dyn DataTransfer) -> Result<u8, Failed> {
        let length = self.special_home_address_length();
        let mut area = [0u8; 28];
        let area = &mut area[..length];
        if data.fetch(area) < length {
            return Err(self.reject_after(message::COUNT_TOO_SHORT));
        }
        let flag = length - 9;
        let (cylinder, head) = (
            u16::from_be_bytes([area[flag + 1], area[flag + 2]]),
            u16::from_be_bytes([area[flag + 3], area[flag + 4]]),
        );
        if area[..flag].iter().any(|&b| b != 0) || (cylinder, head) != (self.cylinder, self.head) {
            return Err(self.reject_after(message::INVALID_ARGUMENT));
        }
        self.erase_from(0)?;
        self.store_track()?;
        self.keep_flag(area[flag])?;
        self.position = Position::HomeAddress;
        self.last = Last::HomeAddress { searched: false };
        Ok(END)
    }

    /// Write Home Address: flag, CC, HH; on the 3350 after a 6-byte skip
    /// displacement, 7 to 10 bytes padded with zeros ([3880] pp. 4-72,
    /// 4-73); on the 3340 after a 2-byte one, 3 to 6 bytes padded ([1617]
    /// p. 46). The flag's bits 6-7 are kept in the sidecar (D199 Q1);
    /// `in_domain`: in a Locate Record's domain (the 3990).
    fn write_home_address(
        &mut self,
        data: &mut dyn DataTransfer,
        in_domain: bool,
    ) -> Result<u8, Failed> {
        let length = self.geometry.home_address;
        let searched = matches!(self.last, Last::HomeAddress { searched: true });
        let s3990 = self.geometry.control == StorageControl::S3990;
        // The 3990 ([3990] 4.9.3; D199 Q2): outside a Locate Record's
        // domain, only after a Search Home Address Equal "that compared
        // equal on all 4 bytes of the track address field", or command
        // reject, format 0 message 2.
        if s3990 && !in_domain && !searched {
            return Err(self.reject(message::INVALID_SEQUENCE));
        }
        // At most 11 bytes, the 3350's.
        let mut area = [0u8; 11];
        let bytes = &mut area[..length];
        let fetched = data.fetch(bytes);
        // The 3990: "If the channel sends fewer than a 5-byte home
        // address, the command is rejected", message 3 (4.9.3).
        if fetched < length - 4 || (s3990 && fetched < length) {
            return Err(self.reject_after(message::COUNT_TOO_SHORT));
        }
        let ha = &bytes[length - 5..];
        let flag = ha[0];
        if flag & 0x04 != 0 {
            return Err(self.reject_after(message::INVALID_ARGUMENT));
        }
        let (cylinder, head) = (
            u16::from_be_bytes([ha[1], ha[2]]),
            u16::from_be_bytes([ha[3], ha[4]]),
        );
        // The 3990 verifies the home address (4.9.3): "Bits 0 through 5 of
        // the flag byte must be zero"; "The track address must equal the
        // address of the currently accessed track"; "if the addressed
        // track is in the alternate track address space, flag byte bits 6
        // and 7 must be '01' or '11'. If the track is not an alternate
        // track, bits 6 and 7 must be '00' or '10'", or message 4.
        if s3990 {
            let alternate = self.geometry.alternate(self.cylinder);
            if flag & 0xFC != 0
                || (cylinder, head) != (self.cylinder, self.head)
                || (flag & 1 != 0) != alternate
            {
                return Err(self.reject_after(message::INVALID_ARGUMENT));
            }
        }
        // The 3340 and the 3350: chained from a satisfied Search HA Equal
        // of four bytes or more, "unless the command is used by a 3340,
        // 3344, or 3350 to flag the track as defective" (flag bit 6;
        // [1617] p. 46; [3880] p. 4-72). Model choice: the check is made
        // when the flag byte has come, since only it tells the exception.
        if matches!(self.geometry.image_type, 0x40 | 0x50) && !searched && flag & 0x02 == 0 {
            return Err(self.reject_after(message::INVALID_SEQUENCE));
        }
        // The 3330 on the 3880: chained from a satisfied Search HA Equal
        // of four bytes or more, with no exception (p. 4-72 names it for
        // the 3340, 3344 and 3350 only); the address is not checked (D206).
        // The 3330 on the 3830 is left as it was.
        if self.geometry.image_type == 0x30
            && self.geometry.control == StorageControl::S3880
            && !searched
        {
            return Err(self.reject_after(message::INVALID_SEQUENCE));
        }
        // The 3375, and the 3380 on the 3880: chained from a satisfied
        // Search HA Equal of four bytes or more, with no exception, and
        // "For 3375s and 3380s, the cylinder and head number must be the
        // address of the track" ([3880] pp. 4-71, 4-72; D134).
        if self.geometry.image_type == 0x75
            || (self.geometry.image_type == 0x80 && self.geometry.control == StorageControl::S3880)
        {
            if !searched {
                return Err(self.reject_after(message::INVALID_SEQUENCE));
            }
            if (cylinder, head) != (self.cylinder, self.head) {
                return Err(self.reject_after(message::INVALID_ARGUMENT));
            }
        }
        // On the rotating disk the home address comes after the index
        // point: right after a search of it, the heads are there; otherwise
        // the disk turns to the index (D232 Q5). In a domain the Locate
        // Record's orientation placed them.
        if !in_domain {
            self.track()?;
            if !matches!(self.position, Position::Index | Position::HomeAddress)
                || self.spin_past_index()
            {
                self.spin_to_index();
            }
        }
        let t = self.track()?;
        t.cylinder = cylinder;
        t.head = head;
        self.erase_from(0)?;
        self.store_track()?;
        self.keep_flag(flag)?;
        self.position = Position::HomeAddress;
        self.last = Last::HomeAddress { searched: false };
        Ok(END)
    }

    /// The flag bits 6-7 of the track under the heads (D199 Q1).
    fn flag(&self) -> u8 {
        self.medium.flags.track(self.cylinder, self.head)
    }

    /// Keeps the flag bits 6-7 of `flag` for the track under the heads,
    /// in the sidecar if they changed (D199 Q1): a sidecar that cannot be
    /// written is an equipment check, as an image's track is, and the
    /// bits are as before.
    fn keep_flag(&mut self, flag: u8) -> Result<(), Failed> {
        let (cylinder, head) = (self.cylinder, self.head);
        let was = self.medium.flags.track(cylinder, head);
        if !self.medium.flags.set_track(cylinder, head, flag & 3) {
            return Ok(());
        }
        let saved = match &self.medium.store {
            Some(store) => store.save(&self.medium.flags, medium::Kind::Ckd),
            None => Ok(()),
        };
        if saved.is_err() {
            self.medium.flags.set_track(cylinder, head, was);
            return Err(self.equipment());
        }
        Ok(())
    }

    /// Whether the storage control seeks to the alternate of a defective
    /// track itself (D199 Q2 (a)): the 3330 on the 3830 ([1592] folio
    /// 72), the 3330, 3350, 3375 and 3380 on the 3880 ([3880] p. 6-10),
    /// the 3990 ([3990] 2.5.2.2, 4.4.1). The 3340 and 3344 and the 2314
    /// leave it to the program, by track condition check (Q2 (b)).
    fn transparent(&self) -> bool {
        match self.geometry.control {
            StorageControl::S3990 => true,
            StorageControl::S3830 | StorageControl::S3880 => self.geometry.image_type != 0x40,
            StorageControl::S2314 => false,
        }
    }

    /// Whether the track at `cylinder`, `head` is flagged defective: flag
    /// bit 6 ('10' or '11', [1592] folio 6; [1619] folio 10; [3599] folio
    /// 6), on the 3990 '10' ([3990] 4.4.1; D199 Q2).
    fn defective(&self, cylinder: u16, head: u16) -> bool {
        let flag = self.medium.flags.track(cylinder, head);
        match self.geometry.control {
            StorageControl::S3990 => flag == 2,
            _ => flag & 2 != 0,
        }
    }

    /// The track address in the count of R0 of the image's track at
    /// `cylinder`, `head`: a defective track's alternate, an alternate's
    /// defective track ([3880] p. 4-76; [1592] folio 4); none without R0.
    fn r0_pointer(&mut self, cylinder: u16, head: u16) -> Result<Option<(u16, u16)>, Failed> {
        let mut t = no_track();
        let mut spare = Vec::new();
        let parsed = self.parse_track(cylinder, head, &mut t, &mut spare);
        if parsed.is_err() {
            return Err(self.equipment());
        }
        Ok(t.records
            .first()
            .filter(|r| r.record == 0)
            .map(|r| (r.cylinder, r.head)))
    }

    /// The alternate of the defective track at `cylinder`, `head`, from
    /// its R0, with the storage control's checks (D199 Q2): a pointer to
    /// itself, a track the image does not have (our reading), and, by
    /// storage control, a pointer outside the alternate cylinders (the
    /// 3330 on the 3830, [1592] Fig. 23 item 6; the 3380 AE4, AJ4 and AK4
    /// on the 3880, p. 12-12; the 3990's invalid alternate address, 4.4.1),
    /// the alternate's R0 pointing to itself (the 3375 and 3380 on the
    /// 3880, pp. 11-9, 12-12), and the alternate's flag other than '01' or
    /// its R0 not naming the defective track (the 3990, 4.4.1): command
    /// reject, format 0, message B. Model choice: a track without R0
    /// points nowhere, the same.
    fn alternate_of(&mut self, cylinder: u16, head: u16) -> Result<(u16, u16), Failed> {
        let improper = |d: &mut Self| Err(d.reject(message::TRACK_POINTER));
        let Some((c, h)) = self.r0_pointer(cylinder, head)? else {
            return improper(self);
        };
        let in_image =
            h < self.geometry.heads && u32::from(self.image_cylinder(c)) < self.image.cylinders();
        if (c, h) == (cylinder, head) || !in_image {
            return improper(self);
        }
        let g = &self.geometry;
        let alternate_cylinders = match g.control {
            StorageControl::S3990 => true,
            StorageControl::S3830 => g.image_type == 0x30,
            StorageControl::S3880 => matches!(g.name, "3380-E" | "3380-J" | "3380-K"),
            StorageControl::S2314 => false,
        };
        if alternate_cylinders && !g.alternate(c) {
            return improper(self);
        }
        let back = match g.control {
            StorageControl::S3990 => true,
            StorageControl::S3880 => matches!(g.image_type, 0x75 | 0x80),
            _ => false,
        };
        if back {
            let pointer = self.r0_pointer(c, h)?;
            if pointer == Some((c, h)) {
                return improper(self);
            }
            if self.geometry.control == StorageControl::S3990
                && (self.medium.flags.track(c, h) != 1 || pointer != Some((cylinder, head)))
            {
                return improper(self);
            }
        }
        Ok((c, h))
    }

    /// The flag bits 6-7 of the track under the heads as the storage
    /// control knows them: the 2314's from the home address it passed
    /// last (D199 Q2 (b)).
    fn known(&self) -> u8 {
        if self.geometry.control == StorageControl::S2314 {
            self.latched
        } else {
            self.medium.flags.track(self.cylinder, self.head)
        }
    }

    /// Where the program follows R0 (D199 Q2 (b)): track condition check
    /// for a search other than Search Home Address or a read other than
    /// Read Home Address and Read R0 on a defective track ([1617] folio 82
    /// bit 6; [3880] pp. 10-2, 10-8; [3599] folios 25, 59). The 2314
    /// learns the flag when a command starts at the index point (model
    /// choice: a search that comes round to the index does not learn it).
    fn on_defective_track(&mut self, base: u8) -> Option<u8> {
        let s2314 = self.geometry.control == StorageControl::S2314;
        let track_command = match base {
            0x39 | 0x31 | 0x51 | 0x71 | 0x29 | 0x49 | 0x69 | 0x1A | 0x12 | 0x16 | 0x06 | 0x0E
            | 0x1E => true,
            0x2D | 0x4D | 0x6D | 0x25 | 0x35 | 0x45 | 0x55 | 0x65 | 0x75 => s2314,
            0x5E => !s2314,
            _ => false,
        };
        if !track_command {
            return None;
        }
        if s2314 && self.position == Position::Index {
            self.latched = self.medium.flags.track(self.cylinder, self.head);
        }
        if self.exempt || self.known() & 2 == 0 {
            return None;
        }
        Some(self.defective_track())
    }

    /// A defective track where the program follows R0: track condition
    /// check, message D on the 3340 and 3344; on the 3880 a defective
    /// track whose R0 points to itself is command reject, message 0
    /// ([3880] p. 10-1; D199 Q2: when the director meets the track, our
    /// reading).
    fn defective_track(&mut self) -> u8 {
        if self.geometry.control == StorageControl::S3880 {
            match self.r0_pointer(self.cylinder, self.head) {
                Ok(Some(p)) if p == (self.cylinder, self.head) => {
                    return self.reject(message::NONE);
                }
                Err(status) => return status,
                _ => {}
            }
        }
        self.track_condition(message::DEFECTIVE_TRACK)
    }

    /// Track condition check in ending status, with `message`, which the
    /// 2314's six sense bytes do not show (D199 Q2 (b)).
    fn track_condition(&mut self, message: u8) -> u8 {
        self.check(TRACK_CONDITION_CHECK, 0, message);
        END | unit::UNIT_CHECK
    }

    /// A switch of the heads to `cylinder`, `head` by a multitrack command
    /// or record overflow where the program follows R0 (D199 Q2 (b)):
    /// from a defective track or an alternate the heads do not switch
    /// (message D or E); to a defective track they do, and but for Read
    /// Home Address, Search Home Address and Read R0 multitrack the
    /// command ends there (message D) ([3880] p. 10-8; [1617] folio 82;
    /// [3599] folios 25, 49). The message, or None when the heads switched
    /// without one.
    fn switch_visible(&mut self, cylinder: u16, head: u16, overflow: bool) -> Option<u8> {
        let here = self.known();
        if here & 2 != 0 {
            return Some(message::DEFECTIVE_TRACK);
        }
        if here & 1 != 0 {
            return Some(message::ALTERNATE_TRACK);
        }
        self.move_to(cylinder, head);
        self.latched = self.medium.flags.track(cylinder, head);
        (self.latched & 2 != 0 && (overflow || !self.exempt)).then_some(message::DEFECTIVE_TRACK)
    }

    /// Write R0 (`n` = 0) or Write (Special) Count, Key and Data: the
    /// record, an overflow segment if `overflow`, replaces record `n` and
    /// everything after it; a short count pads with zeros.
    fn write_record(
        &mut self,
        data: &mut dyn DataTransfer,
        n: usize,
        overflow: bool,
    ) -> Result<u8, Failed> {
        let mut count = [0u8; 8];
        data.fetch(&mut count);
        let (kl, dl) = (
            usize::from(count[5]),
            usize::from(u16::from_be_bytes([count[6], count[7]])),
        );
        // In the storage of a record left over.
        let mut record = self.spare.pop().unwrap_or_default();
        record.overflow = overflow;
        record.cylinder = u16::from_be_bytes([count[0], count[1]]);
        record.head = u16::from_be_bytes([count[2], count[3]]);
        record.record = count[4];
        record.key.resize(kl, 0);
        fetch_into(data, &mut record.key);
        record.data.resize(dl, 0);
        fetch_into(data, &mut record.data);
        // The records before it stay, those from `n` on go: whether the
        // new one fits after those that stay ([1592] p. 8) is told by
        // their lengths, before the track is changed.
        let geometry = self.geometry;
        let records = &mut self.track()?.records;
        // Fewer than `n` records would be a track without the record
        // that the write follows, an invalid track format: no sequence of
        // commands leads here with one (the write follows a search that
        // found its record, or another write), so this only keeps the
        // range below within the track. R0 itself takes none of the
        // capacity.
        let fits = records.len() >= n
            && geometry.fit(
                records[..n]
                    .iter()
                    .chain(std::iter::once(&record))
                    .skip(1)
                    .map(|r| (r.key.len() as u32, r.data.len() as u32)),
            );
        if !fits {
            self.spare.push(record);
            self.check(0, INVALID_TRACK_FORMAT, 0);
            return Err(END | unit::UNIT_CHECK);
        }
        self.erase_from(n)?;
        self.track()?.records.push(record);
        self.store_track()?;
        self.position = Position::Data(n);
        self.processed = Some(n);
        self.last = Last::Format;
        Ok(END)
    }

    /// Write Data and Write Key and Data: the record of the search, its
    /// lengths unchanged; a short count pads with zeros.
    fn write_update(&mut self, command: u8, data: &mut dyn DataTransfer) -> Result<u8, Failed> {
        let n = self.current_record(false)?;
        // Into the record's own storage.
        let r = &mut self.track()?.records[n];
        if command == 0x0D {
            fetch_into(data, &mut r.key);
        }
        fetch_into(data, &mut r.data);
        let eof = r.data.is_empty();
        self.store_track()?;
        self.position = Position::Data(n);
        self.processed = Some(n);
        // The write follows a satisfied Search ID Equal, or for Write
        // Data a Search Key Equal, as its sequence requires.
        self.last = if self.update_then_format() {
            Last::Updated
        } else {
            Last::Other
        };
        // The data areas of the overflow segments, as one with the first.
        let mut last = n;
        while self.geometry.overflow && self.track()?.records[last].overflow {
            last = self.overflow_next(0x05)?;
            fetch_into(data, &mut self.track()?.records[last].data);
            self.store_track()?;
        }
        Ok(if eof { END | unit::UNIT_EXCEPTION } else { END })
    }
}

/// A track without records, whose storage is yet to come.
fn no_track() -> Track {
    Track {
        cylinder: 0,
        head: 0,
        records: Vec::new(),
    }
}

/// Fetches a key or data area into the storage it has, of its length:
/// what the program does not send is zeros, as a short count pads.
fn fetch_into(data: &mut dyn DataTransfer, area: &mut [u8]) {
    let fetched = data.fetch(area);
    area[fetched..].fill(0);
}

impl<F: Read + Write + Seek + Send + 'static> Device for Dasd<F> {
    /// A drive no other CPC reaches runs the command as before D135: no
    /// other interface can hold it.
    /// The storage director's contingent connection answers a program's
    /// first command first, the holder's every command but No-op ends it,
    /// and a unit check opens it (D217).
    fn execute(&mut self, command: u8, data: &mut dyn DataTransfer) -> u8 {
        if !self.holders.shared() {
            if let Some(status) = self.selected(LOCAL, command, self.previous == 0) {
                return status;
            }
            let status = self.command(command, data);
            self.held(LOCAL, status);
            return status;
        }
        self.execute_from(LOCAL, command, data)
    }

    fn deferred(&mut self) -> Option<(u64, u8)> {
        self.later.take()
    }

    /// The disk turns in virtual time from `now` on, if the channel gives
    /// it (D232 Q10).
    fn started(&mut self, now: Option<u64>) {
        self.spin_start(now);
    }

    /// The rotation the command took (D232 Q7).
    fn elapsed(&mut self) -> u64 {
        self.spin_elapsed()
    }

    fn chain_end(&mut self) {
        if !self.holders.shared() {
            self.end_chain();
            return;
        }
        self.chain_end_from(LOCAL);
    }

    /// A device end owed to the drive's own channel, which was presented
    /// busy while another interface held the drive (D135), or a
    /// control-unit end, presented busy and status modifier while its
    /// storage director held another (D217).
    fn status(&mut self) -> Option<u8> {
        let owed = if self.holders.shared() {
            self.owed_from(LOCAL)
        } else {
            self.control_unit_end(LOCAL)
        };
        (owed != 0).then_some(owed)
    }

    /// The drive's own channel waits at a command of a program another
    /// interface's Unconditional Reserve ended: its interruption is lost,
    /// until HALT I/O, CLEAR I/O or a system reset (D215 Q1).
    fn waiting(&mut self) -> bool {
        self.unanswered.contains(&LOCAL)
    }

    fn reset(&mut self) {
        self.reset_from(LOCAL);
    }

    fn busy_elsewhere(&mut self) -> u8 {
        if self.holders.shared() {
            self.busy_from(LOCAL)
        } else {
            self.control_unit_busy(LOCAL)
        }
    }

    fn paths(&mut self) -> Option<&mut dyn Paths> {
        Some(self)
    }

    /// Writes the image's changed tracks to its file, and packs those
    /// that were written through unpacked ([`Self::commit`]) unless the
    /// image's compactor was taken for that.
    fn flush(&mut self, before: Option<std::time::Instant>) -> Flushed {
        let _ = self.image.write_back(before);
        // The tracks file follows the image (D219): what a commit could
        // not write is tried again.
        let _ = self.chart.save();
        Flushed {
            oldest: self.image.oldest_change(),
            failure: self.image.failure().map(|e| Failure {
                error: e.to_owned(),
                effect: Effect::EquipmentCheck,
            }),
            ready: false,
            again: false,
        }
    }

    /// The image is written and closed as when it is dropped: a compressed
    /// image's free space and header, its option "opened" off. A file a
    /// run left open (the option on: the run was killed) is closed by
    /// this one even if it wrote nothing, as a CFBA image is (D140): its
    /// free space, worked out from the tables when it was opened, and its
    /// header are written anew. Not by a read-only drive (D141), whose
    /// file is never written.
    fn close(&mut self) -> Option<String> {
        if let (Some(usage::Report(report)), Some(usage)) = (&self.report, &self.usage) {
            report(usage.report());
        }
        let chart = self.chart.save().err().map(|e| match self.chart.store() {
            Some(s) => format!("{}: {e}", s.path.display()),
            None => e.to_string(),
        });
        let closed = if self.image.not_closed() && !self.read_only {
            self.image.repair()
        } else {
            self.image.flush()
        };
        closed.err().map(|e| e.to_string()).or(chart)
    }

    /// The channel program ended: the tracks it changed go to the image
    /// file before its ending is made, as a storage control without
    /// nonvolatile storage writes to the drive before it presents the
    /// ending (GA32-0098-1 pp. 42-43: a write goes to the DASD, on a hit
    /// to the cache as well). A compressed image's tracks go there
    /// unpacked; they are packed later. If the file cannot take them:
    /// unit check in the ending, equipment check in the sense, and the
    /// tracks are kept and tried again.
    ///
    /// A program that changed no track commits nothing. So a track whose
    /// write failed is tried again by the write-back ([`Self::flush`]),
    /// not at the end of the Sense that reads the failure: that Sense
    /// ends with channel end and device end, as on a real drive, and the
    /// sense bytes it read are of the failure it was issued for.
    fn commit(&mut self) -> Option<u8> {
        self.commit_from(LOCAL)
    }

    /// Where the image is synchronized with the host's disk at each
    /// program's end (`fsync = "always"`), that takes milliseconds: the
    /// drive leaves the commit to the writer of its storage control, if
    /// one serves it, and the program's ending is owed until the writer
    /// has written and synchronized. The drive is busy meanwhile; its
    /// storage control is not. Any other commit is done by
    /// [`Self::commit`]; it is short, but for the first of a compressed
    /// image since it was opened or closed, which synchronizes once.
    fn commit_later(&mut self) -> bool {
        self.commit_later_from(LOCAL)
    }

    fn committed(&mut self) -> Option<Option<u8>> {
        let written = self.image.written_through()?;
        let status = self.written(written);
        if self.holders.committing.take().is_some() {
            self.holders.release();
        }
        Some(status)
    }

    fn compactor(&mut self) -> Option<std::sync::Arc<dyn Compact>> {
        let compactor = self.image.compactor()?;
        Some(std::sync::Arc::new(Packs(compactor)))
    }
}

impl<F: Read + Write + Seek + Send + 'static> Dasd<F> {
    /// The command of `interface` on the drive, past the storage
    /// director's contingent connection ([`Paths::execute_from`]).
    fn run_from(&mut self, interface: Interface, command: u8, data: &mut dyn DataTransfer) -> u8 {
        if self.unanswered.contains(&interface) {
            return 0;
        }
        let own_contingent = self.holders.contingent == Some(interface);
        if own_contingent && command != 0x03 {
            self.holders.contingent = None;
        }
        // The 3990's Reset Allegiance (D144 step 2, N69): a command chained
        // to one that found the drive reserved to another is rejected; as
        // the first command of a program it runs although another
        // interface holds the drive.
        if let Some(status) = self.refused_from(interface) {
            return status;
        }
        // Set and Sense Path Group ID run although another interface holds
        // the drive, and do not take it (D212 Q6); a command chained to
        // one that did so is rejected.
        if self.beside.contains(&interface) {
            return self.path_chained(interface);
        }
        if matches!(
            command,
            paths::SET_PATH_GROUP_ID | paths::SENSE_PATH_GROUP_ID
        ) && self.dynamic_path_selection()
            && self.holders.allegiance != Some(interface)
            && self.holders.held_from(interface)
        {
            return self.path_beside(interface, command, data);
        }
        if command == subsystem::RESET_ALLEGIANCE
            && self.geometry.control == StorageControl::S3990
            && self.holders.allegiance != Some(interface)
        {
            return self.reset_allegiance_from(interface, own_contingent, data);
        }
        // Unconditional Reserve takes the drive from another interface, but
        // waits for a writer's commit of another's program, an asynchronous
        // operation it does not end ([3990] 4.12.3; D215 Q4).
        let takes = command == 0x14
            && self.reserves()
            && self
                .holders
                .committing
                .is_none_or(|holder| holder == interface);
        if !takes && self.holders.busy_to(interface) {
            return unit::BUSY;
        }
        // Unconditional Reserve from another interface ends its program
        // between two of its commands, "disconnected between chained
        // commands": its interruption is lost ([3880] pp. 3-23, 4-67;
        // [3990] 4.12.3; D215 Q1), and on the 3990 it is owed the unit check
        // of Chain UR-ed (2.3.5; D215 Q2).
        if let Some(other) = self
            .holders
            .allegiance
            .filter(|&holder| holder != interface)
        {
            self.later = None;
            self.end_chain();
            self.unanswered.insert(other);
            if self.geometry.control == StorageControl::S3990 {
                self.reset_left.insert(other, subsystem::Left::ChainUrEd);
            }
        }
        self.holders.allegiance = Some(interface);
        self.current = interface;
        // What another interface's Reset Allegiance left for this one.
        let status = match self.left_for(interface, command) {
            Some(status) => status,
            None => self.command(command, data),
        };
        if status & unit::UNIT_CHECK != 0 {
            self.holders.contingent = Some(interface);
        }
        status
    }
}

impl<F: Read + Write + Seek + Send + 'static> Paths for Dasd<F> {
    /// While another interface holds the drive, busy alone and a device
    /// end owed (GA26-1661-9 p. 2-8: "the busy bit appears alone ... if the
    /// device is reserved by another interface"; GA32-0099-06 2.3.2.3);
    /// only Unconditional Reserve takes it nonetheless (Table 7).
    /// Otherwise the command runs for `interface`, which then holds the
    /// drive until its program ends; a unit check holds it until the
    /// interface's next command but a No-op (GA32-0099-06 2.4). A drive
    /// not served to another CPC does not come here: its own channel runs
    /// the command directly ([`Device::execute`]), as before D135.
    ///
    /// No status (zero) to a program another interface's Unconditional
    /// Reserve ended between its commands: its interruption is lost, and
    /// its channel waits at the command until it is halted or its
    /// interface reset (D215 Q1).
    ///
    /// Before all, at a program's first command, the storage director's
    /// contingent connection: busy and status modifier while it is busy to
    /// `interface`, a control-unit end due presented as status pending;
    /// the holder's every command but No-op ends it, and a unit check
    /// opens it (D217).
    fn execute_from(
        &mut self,
        interface: Interface,
        command: u8,
        data: &mut dyn DataTransfer,
    ) -> u8 {
        // A program's first command: not of the program that holds the
        // drive, of one beside it, or of one whose interruption is lost.
        let first = self.holders.allegiance != Some(interface)
            && !self.beside.contains(&interface)
            && !self.unanswered.contains(&interface);
        if let Some(status) = self.selected(interface, command, first) {
            return status;
        }
        let status = self.run_from(interface, command, data);
        self.held(interface, status);
        status
    }

    fn chain_end_from(&mut self, interface: Interface) {
        if interface == LOCAL {
            self.spin_stop();
        }
        if self.holders.allegiance == Some(interface) {
            self.end_chain();
            self.holders.allegiance = None;
        }
        self.beside.remove(&interface);
        self.unanswered.remove(&interface);
        self.left_at_end(interface);
        self.holders.release();
    }

    /// The program of `interface` ended: the tracks it changed go to the
    /// image file ([`Device::commit`]). One that was presented busy, or
    /// ran a path command beside another interface's hold, changed none;
    /// the tracks changed are the holder's, committed at its program's end
    /// (D212 Q6).
    fn commit_from(&mut self, interface: Interface) -> Option<u8> {
        if self.others_program(interface) || !std::mem::take(&mut self.wrote) {
            return None;
        }
        // The tracks written beyond the image go to the tracks file with
        // the image's (D219).
        let written = self.image.write_through().and_then(|()| self.chart.save());
        self.written(written)
    }

    /// [`Device::commit_later`] for `interface`.
    fn commit_later_from(&mut self, interface: Interface) -> bool {
        if self.others_program(interface) {
            return false;
        }
        // A program that wrote CE or SA tracks beyond the image commits at
        // once, the tracks file with the image (D219).
        let later = self.wrote && !self.chart.changed() && self.image.write_through_later();
        self.wrote &= !later;
        // Busy to the other interfaces until the commit is made (D135).
        if later {
            self.holders.committing = Some(interface);
        }
        later
    }

    /// Busy and status modifier while the storage director's contingent
    /// connection is busy to `interface` (D217), before the drive's own
    /// busy.
    fn busy_from(&mut self, interface: Interface) -> u8 {
        match self.control_unit_busy(interface) {
            0 if self.holders.busy_to(interface) => unit::BUSY,
            status => status,
        }
    }

    /// A system reset of an interface releases its reservation and ends
    /// its program, and nothing of another's ([3599] p. 54; [1592] p. 74:
    /// "Reservations, status, and device interrupts for the other channels
    /// ... are not affected"; [3880] p. 4-65; GA32-0099-06 2.7.1). Its
    /// path group ID is zero and it is in no group; a reservation of its
    /// group stays with the other members, and ends with the last (D212
    /// Q5; GA32-0099-06 2.7.1: "If interface B receives a system reset,
    /// the device remains reserved to interfaces A and C").
    fn reset_from(&mut self, interface: Interface) -> bool {
        if self
            .holders
            .allegiance
            .is_none_or(|holder| holder == interface)
        {
            self.later = None;
            self.end_chain();
            self.holders.allegiance = None;
            // "A system reset or power-on sequence causes the sector value
            // to be reset" ([3880] p. 4-57), the 3990's with it (model
            // choice), and the 3830 model 2's 3330 ([1617] p. 40); not
            // while another interface's program holds the drive (D233
            // Q3).
            if self.geometry.sector_cleared_by_seek || self.geometry.control.like_3880() {
                self.forget_sector();
            }
        }
        // The sense bytes of its unit check, or of its offload, are lost
        // with it, not read by another interface; an offload not yet
        // transferred is still owed (D197 Q2), as on the 3370.
        if self.holders.contingent == Some(interface) || self.offloading == Some(interface) {
            self.sense = [0; 32];
            self.offloading = None;
        }
        let reserved = self.holders.reset(interface);
        self.reset_path_group(interface);
        self.reset_left.remove(&interface);
        self.refused.remove(&interface);
        self.beside.remove(&interface);
        self.unanswered.remove(&interface);
        self.holders.release();
        self.reset_connection(interface);
        reserved
    }

    fn owed_from(&mut self, interface: Interface) -> u8 {
        let device_end = if self.holders.take_due(interface) {
            unit::DEVICE_END
        } else {
            0
        };
        device_end | self.control_unit_end(interface)
    }

    /// Also the storage directors the drive comes through learn it, for
    /// the control-unit ends due to its interfaces (D217).
    fn on_due(&mut self, due: Due) {
        self.tell_directors(&due);
        self.holders.on_due(due);
    }
}

impl<F: Read + Write + Seek + Send + 'static> Dasd<F> {
    /// Whether `interface`'s program did not run on the drive: it was
    /// presented busy, or it ran beside another interface's hold (D212
    /// Q6). Its end commits nothing; what the drive wrote is the other
    /// program's.
    fn others_program(&self, interface: Interface) -> bool {
        self.beside.contains(&interface)
            || self
                .holders
                .allegiance
                .is_some_and(|holder| holder != interface)
    }

    /// A command on the drive, for the interface that holds it, as the
    /// static model runs it; [`Self::command`] times it in the rotation.
    fn dispatch(&mut self, command: u8, data: &mut dyn DataTransfer) -> u8 {
        // The multitrack bit of the search and read commands (p. 21).
        let (multitrack, base) = match command {
            0xB9 | 0xB1 | 0xD1 | 0xF1 | 0xA9 | 0xC9 | 0xE9 | 0x9A | 0x92 | 0x96 | 0x86 | 0x8E
            | 0x9E => (true, command & 0x7F),
            // Search Key and Data and Continue Scan, multitrack (the 2314,
            // [3599] pp. 51, 66).
            0xAD | 0xCD | 0xED | 0xA5 | 0xB5 | 0xC5 | 0xD5 | 0xE5 | 0xF5
                if self.geometry.control == StorageControl::S2314 =>
            {
                (true, command & 0x7F)
            }
            c => (false, c),
        };
        // Device Reserve, Device Release and Unconditional Reserve read the
        // sense bytes as Sense does ([3599] p. 52; [1592] p. 51; [3880] pp.
        // 4-65, 4-66, 4-68).
        let reads_sense = base == 0x04 || (self.reserves() && matches!(base, 0xB4 | 0x94 | 0x14));
        // Sense its channel has not read: the contingent allegiance a
        // Reset Allegiance resets on a drive no other CPC reaches.
        let pending = self.sense != [0; 32];
        // A set of usage counts that overflowed, at the program's first
        // command (D197 Q1): unit check as initial status, unless the
        // command is Sense ([3880] p. 2-8). Set Path Group ID and Sense
        // Path Group ID, "executed without testing the status of the
        // addressed device" ([3880] pp. 4-20, 4-60), neither present it
        // nor take it, as they transfer no sense; it waits for the next
        // Start I/O (a model choice, N113). Suspend Multipath Reconnection
        // is not exempt. Beside another interface's hold they do not come
        // here ([`Self::path_beside`]).
        if self.previous == 0
            && !(self.is_path_command(base) && base != paths::SUSPEND_MULTIPATH_RECONNECTION)
            && let Some(status) = self.offload(base, reads_sense && pending, data)
        {
            return status;
        }
        if !reads_sense {
            // A sense command keeps the sense bytes until it has read them.
            self.sense = [0; 32];
            self.offloading = None;
        }
        // The errors of the medium are looked at only while one is set
        // (D199 Q4).
        self.faulty = self.faults.as_ref().is_some_and(faults::Faults::armed);
        // The path commands are the storage director's, done without
        // testing the drive (D212 Q6).
        let path = self.is_path_command(base);
        // While a track could not be written to the image, every command
        // but the sense commands ends with equipment check.
        if !reads_sense && base != 0xE4 && !path && self.image.failure().is_some() {
            return self.unwritten();
        }
        // The command before this one in the chain; the lengths of a Space
        // Count go to the command right after it only.
        let previous = std::mem::replace(&mut self.previous, base);
        // Set and Sense Path Group ID: the only command in the chain, or
        // chained from a first Suspend Multipath Reconnection; a command
        // chained to one is rejected ([3880] pp. 4-20, 4-60; [3990] 4.12.5,
        // 4.12.6: command reject, format 0, message 2; D212 Q6).
        if self.dynamic_path_selection()
            && (matches!(
                previous,
                paths::SET_PATH_GROUP_ID | paths::SENSE_PATH_GROUP_ID
            ) || (path
                && base != paths::SUSPEND_MULTIPATH_RECONNECTION
                && !self.path_sequence(previous)))
        {
            return self.reject(message::INVALID_SEQUENCE);
        }
        if !matches!(base, 0x06 | 0x0E) {
            self.spaced = None;
        }
        // After a Space Count in the chain, the 3830 and the 3880 take no
        // write or Erase, Set File Mask or Read IPL ([1592] p. 27; [3880]
        // p. 4-11), and no Device Reserve or Device Release ([1592] pp. 51,
        // 52; [3880] pp. 4-11, 4-65, 4-68). Model choice: command reject,
        // invalid sequence (the manuals say only "not followed").
        if self.space_counted
            && self.geometry.control != StorageControl::S2314
            && (matches!(
                base,
                0x19 | 0x09 | 0x15 | 0x1D | 0x01 | 0x11 | 0x05 | 0x0D | 0x1F | 0x02
            ) || (self.switch && matches!(base, 0xB4 | 0x94)))
        {
            return self.reject(message::INVALID_SEQUENCE);
        }
        // Any command chained from the 3990's Sense Subsystem Status is
        // rejected ([3990] 4.13.3).
        if previous == subsystem::SENSE_SUBSYSTEM_STATUS
            && self.geometry.control == StorageControl::S3990
        {
            return self.reject(message::INVALID_SEQUENCE);
        }
        // Perform Subsystem Function and Read Subsystem Data chained to
        // each other ([3990] 4.13.2.7, 4.13.4; D145).
        if self.geometry.control == StorageControl::S3990
            && let Some(status) = self.subsystem_sequence(previous, base)
        {
            return status;
        }
        // A defective track's alternate (D199 Q2 (a)): Read Home Address,
        // Read Special Home Address, Search Home Address, Write Home
        // Address, Write Special Home Address, Read R0 and Write R0 use
        // the addressed track; all other search and data transfer
        // commands operate on the alternate ([3990] 4.4.1). The drive
        // orients on index when it goes from one to the other ([1592]
        // folio 72, item 4: "initiates a Seek to this track, orients on
        // index, and reissues the command").
        self.exempt = matches!(base, 0x1A | 0x0A | 0x39 | 0x19 | 0x09 | 0x16 | 0x15);
        self.redirect = self.transparent() && !self.exempt;
        if (self.alternate.is_some() || !self.medium.flags.tracks.is_empty())
            && self.track.is_some()
            && self.alternate.is_some()
                != (self.redirect && self.defective(self.cylinder, self.head))
        {
            if let Some(t) = self.track.take() {
                self.left = t;
            }
            self.alternate = None;
            self.position = Position::Index;
            self.spin_to_index();
        }
        // The 3990's Define Extent, Locate Record and Locate Record
        // Extended, and the commands of their domain (D144); the 3880's
        // Define Extent and Locate Record with the speed matching buffer
        // (D210).
        if (self.geometry.control == StorageControl::S3990 || self.speed_matching_buffer())
            && let Some(status) = self.eckd(command, base, multitrack, data)
        {
            return status;
        }
        if matches!(base, 0x07 | 0x0B | 0x13 | 0x02) {
            self.addressed = true;
        }
        // After Write Special Home Address any command but Write R0 finds
        // the heads at the index point: "Since reconnection may not occur
        // until some time after index, the next command will not be
        // oriented" ([3880] p. 4-75; D204).
        if previous == 0x09 && base != 0x15 && self.special_home_address() {
            self.position = Position::Index;
        }
        // The 3990: a cylinder addressed in the chain before Seek Head and
        // any access to the track (GA32-0100-1 p. 111). Model choice where
        // the manuals at hand say nothing: command reject, invalid
        // sequence.
        if self.geometry.control == StorageControl::S3990 {
            match base {
                0x1B | 0x39 | 0x31 | 0x51 | 0x71 | 0x29 | 0x49 | 0x69 | 0x1A | 0x12 | 0x16
                | 0x06 | 0x0E | 0x1E | 0x5E | 0x19 | 0x15 | 0x11 | 0x1D | 0x05 | 0x0D
                    if !self.addressed =>
                {
                    return self.reject(message::INVALID_SEQUENCE);
                }
                _ => {}
            }
        }
        // Where the program follows R0, a search or read on a defective
        // track (D199 Q2 (b)); the writes after their own checks.
        if !self.medium.flags.tracks.is_empty()
            && !self.transparent()
            && let Some(status) = self.on_defective_track(base)
        {
            return status;
        }
        match base {
            // Sense I/O: 24 bytes, then reset (p. 49).
            0x04 => {
                self.store_sense(data);
                END
            }
            // No-op and Restore: immediate; orientation is lost.
            0x03 | 0x17 => {
                self.indexes = 0;
                self.position = self.position.passed();
                self.last = Last::Other;
                END
            }
            0x07 | 0x0B | 0x1B | 0x13 => {
                self.indexes = 0;
                self.last = Last::Other;
                self.seek(base, data)
            }
            0x1F => {
                self.indexes = 0;
                // "The set file mask command resets the defective and
                // alternate track bit indications in the 2314" ([3599]
                // folio 31; D199 Q2 (b)).
                self.latched = 0;
                if self.geometry.control.like_3880() {
                    self.position = self.position.passed();
                }
                self.set_file_mask(data)
            }
            // No rotational position sensing on the 2314 ([3599] p. 66).
            0x23 | 0x22 if self.geometry.control == StorageControl::S2314 => {
                self.reject(message::INVALID_COMMAND)
            }
            0x23 => {
                self.indexes = 0;
                self.last = Last::Other;
                self.set_sector(data)
            }
            // Read Sector: the sector of the record processed last.
            0x22 => {
                self.indexes = 0;
                self.last = Last::Other;
                let sector = match (
                    self.processed,
                    self.set_sector,
                    self.geometry.sector_after_set,
                ) {
                    (Some(n), _, _) => self.sector(n),
                    (None, Some(set), Some(minus)) => {
                        let sectors = self.geometry.sectors;
                        (set % sectors + sectors - minus) % sectors
                    }
                    _ => 0,
                };
                self.position = self.position.passed();
                data.store(&[sector]);
                END
            }
            0x39 | 0x31 | 0x51 | 0x71 | 0x29 | 0x49 | 0x69 => self.search(base, multitrack, data),
            // Search Key and Data, the 2314's file scan ([3599] pp. 36-38).
            0x2D | 0x4D | 0x6D if self.geometry.control == StorageControl::S2314 => {
                self.search(base, multitrack, data)
            }
            // Continue Scan, which resumes it after overflow incomplete
            // ([3599] pp. 50, 51; D202).
            0x25 | 0x35 | 0x45 | 0x55 | 0x65 | 0x75
                if self.geometry.control == StorageControl::S2314 =>
            {
                self.continue_scan(base, multitrack, data)
            }
            // Space Count ([3599] pp. 38, 39; [1592] p. 27; [3880] p.
            // 4-11); not on the 3990, whose reference is not at hand.
            0x0F if self.geometry.control != StorageControl::S3990 => {
                self.space_count(previous, data)
            }
            // Device Reserve and Device Release, with a channel-switch
            // feature ([3599] pp. 52-54; [1592] pp. 51, 52; [3880] pp.
            // 4-65, 4-68), on the 3990 always (GA32-0099-06 4.12.1, 4.12.2;
            // D135).
            0xB4 | 0x94 if self.reserves() => self.reserve(base == 0xB4, previous, data),
            // Unconditional Reserve: the 3880, for the 3350, 3375 and 3380
            // ([3880] p. 4-66); the 3990 (GA32-0099-06 4.12.3; D135).
            0x14 if self.reserves()
                && (self.geometry.control == StorageControl::S3990
                    || matches!(self.geometry.image_type, 0x50 | 0x75 | 0x80)) =>
            {
                self.unconditional_reserve(previous, data)
            }
            0x1A | 0x12 | 0x16 | 0x06 | 0x0E | 0x1E => self.read(base, multitrack, data),
            // Read Special Home Address and Write Special Home Address: the
            // 3375 and the 3380 on the 3880 ([3880] pp. 4-48, 4-74; D204).
            0x0A if self.special_home_address() => self.read_special_home_address(data),
            0x09 if self.special_home_address() => self.write(base, previous, data),
            0x02 => {
                self.ipl_read = true;
                self.read_ipl(data)
            }
            // Read Multiple Count, Key and Data (the 3880): the records
            // from the next count to the end of the track, never
            // multitrack ([3880] p. 4-54).
            // The 3830 model 2 has it for the 3340 ([1619] p. 30: "supported on
            // 3830-2, IFA, and ISC with 3340/3344 configurations"; [1617] of
            // 1974 does not list it; D132).
            0x5E if self.geometry.control.like_3880() || self.geometry.image_type == 0x40 => {
                self.read_multiple(data)
            }
            0xE4 => match self.geometry.sense_id {
                Some(id) => {
                    self.indexes = 0;
                    self.position = self.position.passed();
                    if self.geometry.control == StorageControl::S3990 {
                        data.store(&self.sense_id_3990(id));
                    } else {
                        data.store(&id);
                    }
                    END
                }
                None => self.reject(message::INVALID_COMMAND),
            },
            // The 3990's Read Configuration Data, Sense Subsystem Status and
            // Reset Allegiance (D144 step 2).
            subsystem::READ_CONFIGURATION_DATA
                if self.geometry.control == StorageControl::S3990 =>
            {
                data.store(&self.configuration());
                END
            }
            subsystem::SENSE_SUBSYSTEM_STATUS if self.geometry.control == StorageControl::S3990 => {
                self.subsystem_status(previous, data)
            }
            subsystem::RESET_ALLEGIANCE if self.geometry.control == StorageControl::S3990 => {
                self.reset_allegiance(previous, pending, data)
            }
            // Perform Subsystem Function, Read Subsystem Data and Read
            // Message ID (D145). No command can ask a model 2 for a
            // message, so Read Message ID is never chained as it must be
            // ([3990] 4.13.5; N94).
            subsystem::PERFORM_SUBSYSTEM_FUNCTION
                if self.geometry.control == StorageControl::S3990 =>
            {
                self.perform_subsystem_function(previous, data)
            }
            subsystem::READ_SUBSYSTEM_DATA if self.geometry.control == StorageControl::S3990 => {
                self.read_subsystem_data(previous, data)
            }
            subsystem::READ_MESSAGE_ID if self.geometry.control == StorageControl::S3990 => {
                self.reject(message::INVALID_SEQUENCE)
            }
            // Read Device Characteristics ([3990] 4.6.12): the 64 bytes,
            // channel end and device end; it resets the orientation (D130).
            0x64 => match self.geometry.characteristics {
                Some(rdc) => {
                    self.indexes = 0;
                    self.position = self.position.passed();
                    self.last = Last::Other;
                    data.store(&rdc);
                    END
                }
                None => self.reject(message::INVALID_COMMAND),
            },
            0x19 | 0x15 | 0x11 | 0x1D | 0x01 | 0x05 | 0x0D => self.write(base, previous, data),
            // Read and Reset Buffered Log: the 3830 and the 3880 (the 2314
            // does not have it, [3599]).
            0xA4 if self.geometry.control != StorageControl::S2314 => self.buffered_log(data),
            // The diagnostic commands of the 3830 and the 3880 (D194).
            0x44 | 0x53 | 0x73 | 0xF3 | 0xC4 if self.diagnostic_valid(base) => {
                self.diagnostic(base, previous, data)
            }
            // Set Path Group ID, Sense Path Group ID and Suspend Multipath
            // Reconnection on a drive with dynamic path selection (D212);
            // on any other drive invalid commands ([3880] p. 12-1).
            paths::SET_PATH_GROUP_ID
            | paths::SENSE_PATH_GROUP_ID
            | paths::SUSPEND_MULTIPATH_RECONNECTION
                if path =>
            {
                self.path_command(self.current, base, previous, data)
            }
            // Reserve and Release without a channel-switch feature ([3599]
            // p. 25: "a command associated with a special feature that is
            // not installed"), the diagnostic commands a drive does not
            // take, and all others.
            _ => self.reject(message::INVALID_COMMAND),
        }
    }
}

impl<F: Read + Write + Seek> Dasd<F> {
    /// The status for a program's ending after its tracks were written
    /// to the image file, or could not be: then unit check, with
    /// equipment check in the sense.
    fn written(&mut self, written: std::io::Result<()>) -> Option<u8> {
        match written {
            Ok(()) => None,
            Err(_) => {
                self.check(EQUIPMENT_CHECK, 0, 0x10);
                Some(unit::UNIT_CHECK)
            }
        }
    }
}

/// The compactor of a drive's image, for the writer of its storage
/// control.
struct Packs<F>(Compactor<F>);

impl<F: Read + Write + Seek + Send> Compact for Packs<F> {
    fn compact(&self, before: Option<std::time::Instant>) -> Compacted {
        let c = self.0.compact(before);
        Compacted {
            packing: c.error,
            unsynced: c.unsynced,
            paused: c.paused,
        }
    }

    fn serve(
        &self,
        waiting: std::sync::Arc<std::sync::atomic::AtomicBool>,
        wake: ferrite_ccw::Wake,
    ) {
        self.0.serve(Some((waiting, wake)));
    }

    fn leave(&self) {
        self.0.serve(None);
    }

    fn commit(&self) -> bool {
        self.0.write_through()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ferrite_ccw::{Ccw, Start, channel, initial_program_load, start};
    use ferrite_media::ckd::Header;
    use ferrite_mem::MainStorage;
    use std::io::Cursor;

    type Drive = Dasd<Cursor<Vec<u8>>>;

    mod alternates;
    mod beyond;
    mod conditions;
    mod connection;
    mod diagnostic;
    mod director;
    mod eckd;
    mod errors;
    mod paths;
    mod read_sector;
    mod rotation;
    mod sense;
    mod subsystem;
    mod track_end;
    mod unconditional;
    mod update_then_format;
    mod usage;

    const CC: u8 = Ccw::CC;
    const SLI: u8 = Ccw::SLI;

    /// A 3330 volume of three cylinders with empty tracks, at drive 1.
    fn drive() -> Drive {
        let header = Header {
            heads: 19,
            track_size: 13312,
            device_type: 0x30,
            serial: *b"000000000001",
        };
        let image = CkdImage::create(Cursor::new(Vec::new()), header, 3).unwrap();
        Dasd::new(image, IBM_3330, 1).unwrap()
    }

    fn ccw(command: u8, address: u32, flags: u8, count: u16) -> [u8; 8] {
        let [_, a1, a2, a3] = address.to_be_bytes();
        let [c0, c1] = count.to_be_bytes();
        [command, a1, a2, a3, flags, 0, c0, c1]
    }

    /// Runs the CCWs at X'100' with `data` in storage; the storage after.
    fn run(d: &mut dyn Device, ccws: &[[u8; 8]], data: &[(u64, &[u8])]) -> (Start, MainStorage) {
        let mem = MainStorage::new(64 * 1024);
        mem.write(0x100, &ccws.concat()).unwrap();
        for (a, b) in data {
            mem.write(*a, b).unwrap();
        }
        (start(&mem, 0x100, d), mem)
    }

    fn csw(s: Start) -> (u32, u8, u8) {
        match s {
            Start::Completed(c) => (c.ccw_address, c.unit, c.channel),
            other => panic!("{other:?}"),
        }
    }

    fn bytes(mem: &MainStorage, at: u64, n: usize) -> Vec<u8> {
        let mut b = vec![0; n];
        mem.read(at, &mut b).unwrap();
        b
    }

    fn sense(d: &mut dyn Device) -> Vec<u8> {
        let (s, mem) = run(d, &[ccw(0x04, 0x2000, 0, 24)], &[]);
        csw(s);
        bytes(&mem, 0x2000, 24)
    }

    /// Seek argument at X'1000' for cylinder `c`, head `h`; search
    /// argument X'1008'.
    fn seek_arg(c: u16, h: u16) -> Vec<u8> {
        let [c0, c1] = c.to_be_bytes();
        let [h0, h1] = h.to_be_bytes();
        vec![0, 0, c0, c1, h0, h1]
    }

    /// Formats cylinder 0, head `h` with R1 (no key, "HELLO") and R2
    /// (key "KEY2", data "ABC").
    fn format(d: &mut dyn Device, h: u8) {
        assert_eq!(formatted(d, h), (0x128, END, 0));
    }

    /// Formats a track with two records: the program's ending.
    fn formatted(d: &mut dyn Device, h: u8) -> (u32, u8, u8) {
        csw(formatting(d, h))
    }

    /// Formats a track with two records: what became of the program.
    fn formatting(d: &mut dyn Device, h: u8) -> Start {
        let r1 = [0, 0, 0, h, 1, 0, 0, 5, 0xC8, 0xC5, 0xD3, 0xD3, 0xD6];
        let r2 = [
            0, 0, 0, h, 2, 4, 0, 3, 0xD2, 0xC5, 0xE8, 0xF2, 0xC1, 0xC2, 0xC3,
        ];
        let (s, _) = run(
            d,
            &[
                ccw(0x07, 0x1000, CC, 6),
                ccw(0x31, 0x1008, CC, 5),
                ccw(0x08, 0x108, 0, 0),
                ccw(0x1D, 0x1100, CC, 13),
                ccw(0x1D, 0x1200, 0, 15),
            ],
            &[
                (0x1000, &seek_arg(0, u16::from(h))),
                (0x1008, &[0, 0, 0, h, 0]),
                (0x1100, &r1),
                (0x1200, &r2),
            ],
        );
        s
    }

    /// Set Sector leaves the heads where the track has turned to the
    /// sector (D89): a Read Count reads the count of the first record
    /// whose sector is the one set or a later one, the search of the
    /// record whose sector was set is satisfied the first time, and one
    /// of a record before the sector finds it after the index point.
    #[test]
    fn set_sector_orients_at_the_sector() {
        let mut d = drive();
        // R1 to R6 of 1,000 bytes on cylinder 0, head 2. By the 3330's
        // formula, (237 + 1135 for each record before it) / 105, their
        // sectors are 2, 13, 23, 34, 45 and 56.
        let records: Vec<Vec<u8>> = (1..=6u8)
            .map(|r| {
                let mut v = vec![0, 0, 0, 2, r, 0, 0x03, 0xE8];
                v.resize(1008, r);
                v
            })
            .collect();
        let mut ccws = vec![
            ccw(0x07, 0x1000, CC, 6),
            ccw(0x31, 0x1008, CC, 5),
            ccw(0x08, 0x108, 0, 0),
        ];
        let mut data: Vec<(u64, &[u8])> = vec![(0x1008, &[0, 0, 0, 2, 0])];
        let seek = seek_arg(0, 2);
        data.push((0x1000, &seek));
        for (k, r) in records.iter().enumerate() {
            let at = 0x4000 + 0x800 * k as u32;
            let flags = if k == 5 { 0 } else { CC };
            ccws.push(ccw(0x1D, at, flags, 1008));
            data.push((u64::from(at), r));
        }
        let (s, _) = run(&mut d, &ccws, &data);
        assert_eq!(csw(s).1, END);
        let sectors = [2u8, 13, 23, 34, 45, 56];

        // Read Sector after a record gives the record's sector.
        for (r, sector) in (1..=6u8).zip(sectors) {
            let (s, mem) = run(
                &mut d,
                &[
                    ccw(0x07, 0x1000, CC, 6),
                    ccw(0x31, 0x1008, CC, 5),
                    ccw(0x08, 0x108, 0, 0),
                    ccw(0x22, 0x3000, 0, 1),
                ],
                &[(0x1000, &seek), (0x1008, &[0, 0, 0, 2, r])],
            );
            assert_eq!(csw(s).1, END);
            assert_eq!(mem.read_u8(0x3000).unwrap(), sector, "record {r}");
        }

        // Set Sector, Read Count: the record at the sector. After the
        // last record the index point comes, and R1 after R0.
        for (sector, record) in [
            (0u8, 1u8),
            (1, 1),
            (2, 1),
            (3, 2),
            (13, 2),
            (14, 3),
            (34, 4),
            (35, 5),
            (56, 6),
            (57, 1),
            (127, 1),
        ] {
            let (s, mem) = run(
                &mut d,
                &[
                    ccw(0x07, 0x1000, CC, 6),
                    ccw(0x23, 0x1010, CC, 1),
                    ccw(0x12, 0x3000, 0, 8),
                ],
                &[(0x1000, &seek), (0x1010, &[sector])],
            );
            assert_eq!(csw(s).1, END, "sector {sector}");
            assert_eq!(mem.read_u8(0x3004).unwrap(), record, "sector {sector}");
        }

        // The search of the record whose sector is set is satisfied the
        // first time: the Read Count in the place of the TIC is skipped.
        for (r, sector) in (1..=6u8).zip(sectors) {
            let (s, mem) = run(
                &mut d,
                &[
                    ccw(0x07, 0x1000, CC, 6),
                    ccw(0x23, 0x1010, CC, 1),
                    ccw(0x31, 0x1008, CC, 5),
                    ccw(0x12, 0x3000, 0, 8),
                    ccw(0x06, 0x3100, SLI, 4),
                ],
                &[
                    (0x1000, &seek),
                    (0x1010, &[sector]),
                    (0x1008, &[0, 0, 0, 2, r]),
                ],
            );
            assert_eq!(csw(s).1, END, "record {r}");
            assert_eq!(bytes(&mem, 0x3100, 4), [r; 4], "record {r}");
            assert_eq!(bytes(&mem, 0x3000, 8), [0; 8], "record {r}");
        }

        // Sector 0 is the index point: R0 is the first record to come,
        // not R1 as after R0.
        let (s, mem) = run(
            &mut d,
            &[
                ccw(0x07, 0x1000, CC, 6),
                ccw(0x23, 0x1010, CC, 1),
                ccw(0x31, 0x1008, CC, 5),
                ccw(0x12, 0x3000, 0, 8),
                ccw(0x06, 0x3100, SLI, 4),
            ],
            &[(0x1000, &seek), (0x1010, &[0]), (0x1008, &[0, 0, 0, 2, 0])],
        );
        assert_eq!(csw(s).1, END);
        assert_eq!(bytes(&mem, 0x3000, 8), [0; 8]);

        // A sector after the last record: the index point comes next,
        // where a multitrack command goes on with the next head, whose
        // track has the records of `format`.
        format(&mut d, 3);
        for (sector, head) in [(56u8, 2u8), (57, 3)] {
            let (s, mem) = run(
                &mut d,
                &[
                    ccw(0x07, 0x1000, CC, 6),
                    ccw(0x23, 0x1010, CC, 1),
                    ccw(0x92, 0x3000, 0, 8),
                ],
                &[(0x1000, &seek), (0x1010, &[sector])],
            );
            assert_eq!(csw(s).1, END, "sector {sector}");
            assert_eq!(mem.read_u8(0x3003).unwrap(), head, "sector {sector}");
        }

        // A sector after the record's: the search loop finds the record
        // once round the track.
        for (r, sector) in [(1u8, 40u8), (3, 24), (6, 100)] {
            let (s, mem) = run(
                &mut d,
                &[
                    ccw(0x07, 0x1000, CC, 6),
                    ccw(0x23, 0x1010, CC, 1),
                    ccw(0x31, 0x1008, CC, 5),
                    ccw(0x08, 0x110, 0, 0),
                    ccw(0x06, 0x3100, SLI, 4),
                ],
                &[
                    (0x1000, &seek),
                    (0x1010, &[sector]),
                    (0x1008, &[0, 0, 0, 2, r]),
                ],
            );
            assert_eq!(csw(s).1, END, "record {r}");
            assert_eq!(bytes(&mem, 0x3100, 4), [r; 4], "record {r}");
        }
        // A record that is not on the track: no record found, as from
        // the index point.
        let (s, _) = run(
            &mut d,
            &[
                ccw(0x07, 0x1000, CC, 6),
                ccw(0x23, 0x1010, CC, 1),
                ccw(0x31, 0x1008, CC, 5),
                ccw(0x08, 0x110, 0, 0),
                ccw(0x06, 0x3100, SLI, 4),
            ],
            &[(0x1000, &seek), (0x1010, &[30]), (0x1008, &[0, 0, 0, 2, 9])],
        );
        assert_eq!(csw(s).1, END | unit::UNIT_CHECK);
        assert_eq!(sense(&mut d)[1] & 0x08, 0x08, "no record found");
    }

    #[test]
    fn formats_searches_and_reads() {
        let mut d = drive();
        format(&mut d, 1);
        // Search ID Equal R2 in a loop, then Read Key and Data.
        // A key search passes R1, which has no key, without incorrect
        // length.
        let search = |command: u8, arg: u32, count: u16, read: u8| {
            vec![
                ccw(0x07, 0x1000, CC, 6),
                ccw(command, arg, CC, count),
                ccw(0x08, 0x108, 0, 0),
                ccw(read, 0x3000, 0, 7),
            ]
        };
        let args: &[(u64, &[u8])] = &[
            (0x1000, &[0, 0, 0, 0, 0, 1]),
            (0x1008, &[0, 0, 0, 1, 2]),
            (0x1010, &[0xD2, 0xC5, 0xE8, 0xF2]),
        ];
        let (s, mem) = run(&mut d, &search(0x31, 0x1008, 5, 0x0E), args);
        assert_eq!(csw(s), (0x120, END, 0));
        assert_eq!(
            bytes(&mem, 0x3000, 7),
            [0xD2, 0xC5, 0xE8, 0xF2, 0xC1, 0xC2, 0xC3]
        );
        // Search Key Equal, then Read Data: three bytes, incorrect length
        // without SLI.
        let (s, mem) = run(&mut d, &search(0x29, 0x1010, 4, 0x06), args);
        assert_eq!(csw(s), (0x120, END, channel::INCORRECT_LENGTH));
        assert_eq!(bytes(&mem, 0x3000, 3), [0xC1, 0xC2, 0xC3]);
        // Read Count twice: R1 and R2, not R0.
        let (s, mem) = run(
            &mut d,
            &[
                ccw(0x07, 0x1000, CC, 6),
                ccw(0x12, 0x3000, CC, 8),
                ccw(0x12, 0x3008, 0, 8),
            ],
            args,
        );
        csw(s);
        assert_eq!(bytes(&mem, 0x3000, 5), [0, 0, 0, 1, 1]);
        assert_eq!(bytes(&mem, 0x3008, 8), [0, 0, 0, 1, 2, 4, 0, 3]);
        // Read Home Address and Read R0.
        let (s, mem) = run(
            &mut d,
            &[
                ccw(0x07, 0x1000, CC, 6),
                ccw(0x1A, 0x3000, CC, 5),
                ccw(0x16, 0x3008, 0, 16),
            ],
            args,
        );
        csw(s);
        assert_eq!(bytes(&mem, 0x3000, 5), [0, 0, 0, 0, 1]);
        assert_eq!(bytes(&mem, 0x3008, 8), [0, 0, 0, 1, 0, 0, 0, 8]);
    }

    /// A drive of `g` with three cylinders of empty tracks of `track`
    /// bytes, track 0/1 formatted with R1 and R2 ([`format`]), then
    /// read-only (D141).
    fn read_only_drive(g: Geometry, track: u32) -> Drive {
        formatted_drive(g, track).with_read_only()
    }

    /// A drive of `g` with three cylinders of empty tracks of `track`
    /// bytes, track 0/1 formatted with R1 and R2 ([`format`]).
    fn formatted_drive(g: Geometry, track: u32) -> Drive {
        let header = Header {
            heads: u32::from(g.heads),
            track_size: track,
            device_type: g.image_type,
            serial: *b"000000000001",
        };
        let image = CkdImage::create(Cursor::new(Vec::new()), header, 3).unwrap();
        let mut d = Dasd::new(image, g, 1).unwrap();
        format(&mut d, 1);
        d
    }

    /// A read-only drive (D141): any write ends with unit check and
    /// writes nothing, with the sense of its device: command reject and
    /// write inhibited for a drive with a Write Inhibit switch, before the
    /// command's sequence is checked; command reject and file protected
    /// for the 2314 (N58); equipment check and write inhibited for a
    /// valid write on the 3380 and 3390, whose storage control checks the
    /// command first (N59). Reads are as before.
    #[test]
    fn read_only_drives() {
        let search_r1 = [0, 0, 0, 1, 1];
        let search_r2 = [0, 0, 0, 1, 2];
        let r3 = [0, 0, 0, 1, 3, 0, 0, 2, 0xC1, 0xC2];
        let searched = |write: [u8; 8]| {
            vec![
                ccw(0x07, 0x1000, CC, 6),
                ccw(0x31, 0x1008, CC, 5),
                ccw(0x08, 0x108, 0, 0),
                write,
            ]
        };
        for (g, track, byte0, byte1) in [
            (IBM_3330, 13_312, COMMAND_REJECT, WRITE_INHIBITED),
            (IBM_3340_35, 8_704, COMMAND_REJECT, WRITE_INHIBITED),
            (IBM_3350, 19_456, COMMAND_REJECT, WRITE_INHIBITED),
            (IBM_3375, 35_840, COMMAND_REJECT, WRITE_INHIBITED),
            (IBM_2314, 7_680, COMMAND_REJECT, FILE_PROTECTED),
            (IBM_3380, 47_616, EQUIPMENT_CHECK, WRITE_INHIBITED),
            (IBM_3390, 56_832, EQUIPMENT_CHECK, WRITE_INHIBITED),
        ] {
            let name = g.name;
            let mut d = read_only_drive(g, track);
            // Write Data of R1 and a format write after R2.
            for (write, search, data) in [
                (ccw(0x05, 0x1100, 0, 5), search_r1, &b"WORLD"[..]),
                (ccw(0x1D, 0x1100, 0, 10), search_r2, &r3[..]),
            ] {
                let (s, _) = run(
                    &mut d,
                    &searched(write),
                    &[(0x1000, &seek_arg(0, 1)), (0x1008, &search), (0x1100, data)],
                );
                let (at, unit, _) = csw(s);
                assert_eq!(
                    (at, unit & unit::UNIT_CHECK),
                    (0x120, unit::UNIT_CHECK),
                    "{name}"
                );
                let s = sense(&mut d);
                assert_eq!((s[0], s[1]), (byte0, byte1), "{name} {:02X}", write[0]);
            }
            // R1 reads as it was, and there is no R3.
            let (s, mem) = run(
                &mut d,
                &searched(ccw(0x06, 0x3000, 0, 5)),
                &[(0x1000, &seek_arg(0, 1)), (0x1008, &search_r1)],
            );
            assert_eq!(csw(s), (0x120, END, 0), "{name}");
            assert_eq!(bytes(&mem, 0x3000, 5), [0xC8, 0xC5, 0xD3, 0xD3, 0xD6]);
            let (s, _) = run(
                &mut d,
                &searched(ccw(0x06, 0x3000, SLI, 5)),
                &[(0x1000, &seek_arg(0, 1)), (0x1008, &[0, 0, 0, 1, 3])],
            );
            assert_ne!(csw(s).1 & unit::UNIT_CHECK, 0, "{name}: no R3");
            // A Write Data out of sequence, right after the Seek: the
            // switch rejects it as any write; the 3380's and 3390's
            // storage control rejects the sequence first.
            let (s, _) = run(
                &mut d,
                &[ccw(0x07, 0x1000, CC, 6), ccw(0x05, 0x1100, 0, 5)],
                &[(0x1000, &seek_arg(0, 1)), (0x1100, b"WORLD")],
            );
            assert_ne!(csw(s).1 & unit::UNIT_CHECK, 0, "{name}");
            let s = sense(&mut d);
            if byte0 == EQUIPMENT_CHECK {
                assert_eq!(
                    (s[0], s[1] & WRITE_INHIBITED),
                    (COMMAND_REJECT, 0),
                    "{name}"
                );
            } else {
                assert_eq!((s[0], s[1]), (byte0, byte1), "{name}");
            }
        }
    }

    /// A write the file mask inhibits (D143) is not executed: unit check
    /// in initial status, with the sense of its storage control: command
    /// reject and file protected on the 2314, command reject alone on
    /// the 3830 and 3880, command reject with message 2 on the
    /// 3990. A seek the mask inhibits is file protected alone on all.
    /// Every sense byte read is compared: bytes 0, 1 and 7 as the case
    /// has them, the others the drive's state (its address, the head).
    #[test]
    fn writes_the_file_mask_inhibits() {
        // The sense: the drive's state `at`, then bytes 0, 1 and 7.
        let expected = |at: &[(usize, u8)], byte0: u8, byte1: u8, msg: u8| {
            let mut s = vec![0; 24];
            for &(i, b) in at {
                s[i] = b;
            }
            (s[0], s[1], s[7]) = (byte0, byte1, msg);
            s
        };
        const NONE: u8 = message::NONE;
        const SEQUENCE: u8 = message::INVALID_SEQUENCE;
        let r3 = [0, 0, 0, 1, 3, 0, 0, 2, 0xC1, 0xC2];
        // Set File Mask, Seek to 0/1, and `rest`.
        let masked = |rest: &[[u8; 8]]| {
            let mut ccws = vec![ccw(0x1F, 0x1010, CC, 1), ccw(0x07, 0x1000, CC, 6)];
            ccws.extend_from_slice(rest);
            ccws
        };
        let searched =
            |write: [u8; 8]| masked(&[ccw(0x31, 0x1008, CC, 5), ccw(0x08, 0x110, 0, 0), write]);
        // The 2314 sends its six bytes; the others 24.
        let head_1: &[(usize, u8)] = &[(4, 0x40), (6, 0x01)];
        let the_3340: &[(usize, u8)] = &[(2, 0x81), (4, 0x40), (6, 0x01)];
        // The 3380 on the 3880: the dynamic path selection bit and actuator
        // 1 (D212 Q8).
        let the_3380: &[(usize, u8)] = &[(4, 0x81), (6, 0x01)];
        // The 3990 (D190): byte 4 the device address of Tables 75 and 77,
        // and in format 0 the serial number's first byte in byte 15 and
        // the controller ID in byte 20 (zero on the 3380).
        let the_3380_on_the_3990: &[(usize, u8)] = &[(4, 0x81), (6, 0x01), (15, 0x04)];
        let the_3390: &[(usize, u8)] = &[(4, 0x01), (6, 0x01), (15, 0x04), (20, 0xFF)];
        for (g, track, at, byte1, msg) in [
            (
                IBM_2314,
                7_680,
                &[(3, 0x40), (4, 0x01)][..],
                FILE_PROTECTED,
                NONE,
            ),
            (IBM_3330, 13_312, &[(4, 0x31), (6, 0x01)][..], 0, NONE),
            (IBM_3340_35, 8_704, the_3340, 0, NONE),
            (on_3880(IBM_3340_35), 8_704, the_3340, 0, NONE),
            (IBM_3350, 19_456, head_1, 0, NONE),
            (IBM_3375, 35_840, &[(4, 0x01), (6, 0x01)][..], 0, NONE),
            (IBM_3380, 47_616, the_3380, 0, NONE),
            (on_3990(IBM_3380), 47_616, the_3380_on_the_3990, 0, SEQUENCE),
            (IBM_3390, 56_832, the_3390, 0, SEQUENCE),
        ] {
            let name = format!("{} on the {:?}", g.name, g.control);
            let mut d = formatted_drive(g, track);
            // X'40' inhibits all writes: Write Data of R1. X'80' inhibits
            // format writes: Write Count, Key and Data after R2. X'00'
            // inhibits Write Home Address and Write R0.
            for (mask, ccws, data, ends) in [
                (
                    0x40,
                    searched(ccw(0x05, 0x1100, 0, 5)),
                    &b"WORLD"[..],
                    0x128,
                ),
                (0x80, searched(ccw(0x1D, 0x1100, 0, 10)), &r3[..], 0x128),
                (
                    0x00,
                    masked(&[ccw(0x19, 0x1100, 0, 5)]),
                    &[0, 0, 0, 0, 1][..],
                    0x118,
                ),
            ] {
                let search: &[u8] = if mask == 0x80 {
                    &[0, 0, 0, 1, 2]
                } else {
                    &[0, 0, 0, 1, 1]
                };
                let (s, _) = run(
                    &mut d,
                    &ccws,
                    &[
                        (0x1000, &seek_arg(0, 1)),
                        (0x1008, search),
                        (0x1010, &[mask]),
                        (0x1100, data),
                    ],
                );
                let (ended, unit, _) = csw(s);
                assert_eq!(
                    (ended, unit),
                    (ends, unit::UNIT_CHECK),
                    "{name}: mask {mask:02X}"
                );
                assert_eq!(
                    sense(&mut d),
                    expected(at, COMMAND_REJECT, byte1, msg),
                    "{name}: mask {mask:02X}"
                );
            }
            // Nothing was written: R1 reads as it was.
            let (s, mem) = run(
                &mut d,
                &[
                    ccw(0x07, 0x1000, CC, 6),
                    ccw(0x31, 0x1008, CC, 5),
                    ccw(0x08, 0x108, 0, 0),
                    ccw(0x06, 0x3000, 0, 5),
                ],
                &[(0x1000, &seek_arg(0, 1)), (0x1008, &[0, 0, 0, 1, 1])],
            );
            assert_eq!(csw(s), (0x120, END, 0), "{name}");
            assert_eq!(bytes(&mem, 0x3000, 5), [0xC8, 0xC5, 0xD3, 0xD3, 0xD6]);
            // X'18' inhibits all seeks: the Seek is file protected alone.
            let (s, _) = run(
                &mut d,
                &masked(&[]),
                &[(0x1000, &seek_arg(0, 1)), (0x1010, &[0x18])],
            );
            assert_eq!(csw(s).1, unit::UNIT_CHECK, "{name}: seek");
            assert_eq!(
                sense(&mut d),
                expected(at, 0, FILE_PROTECTED, NONE),
                "{name}: seek"
            );
        }
    }

    #[test]
    fn no_record_found_and_multitrack() {
        let mut d = drive();
        format(&mut d, 2);
        let loop_for = |command: u8, id: u8| {
            (
                vec![
                    ccw(0x07, 0x1000, CC, 6),
                    ccw(command, 0x1008, CC, 5),
                    ccw(0x08, 0x108, 0, 0),
                    ccw(0x06, 0x3000, SLI, 80),
                ],
                [0, 0, 0, 2, id],
            )
        };
        // R9 is not on head 1: no record found at the second index point.
        let (ccws, id) = loop_for(0x31, 9);
        let (s, _) = run(&mut d, &ccws, &[(0x1000, &seek_arg(0, 1)), (0x1008, &id)]);
        assert_eq!(csw(s), (0x110, END | unit::UNIT_CHECK, 0));
        assert_eq!(sense(&mut d)[..2], [0, NO_RECORD_FOUND]);
        // Multitrack from head 1 finds R1 of head 2.
        let (ccws, id) = loop_for(0xB1, 1);
        let (s, mem) = run(&mut d, &ccws, &[(0x1000, &seek_arg(0, 1)), (0x1008, &id)]);
        assert_eq!(csw(s), (0x120, END, 0));
        assert_eq!(bytes(&mem, 0x3000, 5), [0xC8, 0xC5, 0xD3, 0xD3, 0xD6]);
        assert_eq!(d.position(), (0, 2));
        // From the last head: end of cylinder.
        let (ccws, id) = loop_for(0xB1, 9);
        let (s, _) = run(&mut d, &ccws, &[(0x1000, &seek_arg(0, 18)), (0x1008, &id)]);
        assert_eq!(csw(s).1, END | unit::UNIT_CHECK);
        let s = sense(&mut d);
        assert_eq!(s[1], END_OF_CYLINDER);
        // Sense bytes 4-6: drive B, cylinder 0, head 18.
        assert_eq!(s[4..7], [0x31, 0, 18]);
    }

    #[test]
    fn file_mask_and_sequence() {
        let mut d = drive();
        // Write Data without a search: command reject, invalid sequence.
        let (s, _) = run(&mut d, &[ccw(0x05, 0x1000, 0, 1)], &[]);
        assert_eq!(
            s,
            Start::Rejected {
                unit: unit::UNIT_CHECK,
                channel: 0
            }
        );
        let s = sense(&mut d);
        assert_eq!((s[0], s[7]), (COMMAND_REJECT, message::INVALID_SEQUENCE));
        // Write Home Address with the default mask: rejected.
        let (s, _) = run(&mut d, &[ccw(0x19, 0x1000, 0, 5)], &[]);
        assert!(matches!(s, Start::Rejected { .. }));
        // A mask inhibiting all seeks: file protected.
        let (s, _) = run(
            &mut d,
            &[ccw(0x1F, 0x1000, CC, 1), ccw(0x07, 0x1008, 0, 6)],
            &[(0x1000, &[0x18])],
        );
        assert_eq!(csw(s), (0x110, unit::UNIT_CHECK, 0));
        assert_eq!(sense(&mut d)[1], FILE_PROTECTED);
        // Reserved mask bits; a second Set File Mask in the chain.
        let (s, _) = run(&mut d, &[ccw(0x1F, 0x1000, 0, 1)], &[(0x1000, &[0x20])]);
        assert_eq!(csw(s).1, END | unit::UNIT_CHECK);
        let (s, _) = run(
            &mut d,
            &[ccw(0x1F, 0x1000, CC, 1), ccw(0x1F, 0x1000, 0, 1)],
            &[(0x1000, &[0xC0])],
        );
        assert_eq!(csw(s), (0x110, unit::UNIT_CHECK, 0));
        // The mask ends with the chain: a seek is permitted again.
        let (s, _) = run(
            &mut d,
            &[ccw(0x07, 0x1000, 0, 6)],
            &[(0x1000, &seek_arg(0, 3))],
        );
        assert_eq!(csw(s), (0x108, END, 0));
        // An invalid seek argument: command reject after the transfer.
        let (s, _) = run(
            &mut d,
            &[ccw(0x07, 0x1000, 0, 6)],
            &[(0x1000, &seek_arg(3, 0))],
        );
        assert_eq!(csw(s).1, END | unit::UNIT_CHECK);
    }

    #[test]
    fn no_op_loses_orientation() {
        let mut d = drive();
        format(&mut d, 1);
        // Read Count, No-op, Read Data: the data of the next record.
        let (s, mem) = run(
            &mut d,
            &[
                ccw(0x07, 0x1000, CC, 6),
                ccw(0x12, 0x3000, CC, 8),
                ccw(0x03, 0, CC, 1),
                ccw(0x06, 0x3010, SLI, 80),
            ],
            &[(0x1000, &seek_arg(0, 1))],
        );
        assert_eq!(csw(s), (0x120, END, 0));
        assert_eq!(bytes(&mem, 0x3010, 3), [0xC1, 0xC2, 0xC3]);
    }

    /// A 3350 volume of three cylinders at drive 1 of a 3880.
    fn drive_3350() -> Drive {
        let header = Header {
            heads: 30,
            track_size: 19456,
            device_type: 0x50,
            serial: *b"000000000002",
        };
        let image = CkdImage::create(Cursor::new(Vec::new()), header, 3).unwrap();
        Dasd::new(image, IBM_3350, 1).unwrap()
    }

    fn drive_2314() -> Drive {
        let header = Header {
            heads: 20,
            track_size: 7680,
            device_type: 0x14,
            serial: *b"000000000003",
        };
        let image = CkdImage::create(Cursor::new(Vec::new()), header, 203).unwrap();
        Dasd::new(image, IBM_2314, 2).unwrap()
    }

    /// The records per track of [3599] Fig. 14, p. 13, 1 to 20 records:
    /// the data length without key, the key and data length with one.
    const FIG_14: [[u32; 20]; 2] = [
        [
            7294, 3521, 2298, 1693, 1332, 1092, 921, 793, 694, 615, 550, 496, 450, 411, 377, 347,
            321, 298, 276, 258,
        ],
        [
            7249, 3476, 2254, 1649, 1288, 1049, 878, 750, 650, 571, 506, 452, 407, 368, 333, 304,
            277, 254, 233, 215,
        ],
    ];

    #[test]
    fn the_2314_capacity() {
        // Every count of the table fits, and two bytes more a record no
        // longer: the truncated tolerance gives at most one more.
        for (keyed, table) in [(false, FIG_14[0]), (true, FIG_14[1])] {
            for (i, &length) in table.iter().enumerate() {
                let records =
                    |l: u32| (0..=i).map(move |_| if keyed { (4, l - 4) } else { (0, l) });
                assert!(IBM_2314.fit(records(length)), "{} of {length}", i + 1);
                assert!(!IBM_2314.fit(records(length + 2)), "{} of {length}", i + 1);
            }
        }
        // DSCBs and directory blocks, as DS4DEVDT and DS4DEVDB of SORTW1.
        assert_eq!(IBM_2314.records_per_track(44, 96), 25);
        assert_eq!(IBM_2314.records_per_track(8, 256), 17);
        // The last record counts without its tolerance and gap.
        assert!(IBM_2314.fit([(0, 7294)]) && !IBM_2314.fit([(0, 7295)]));
        assert!(IBM_2314.fit([(8, 7241)]) && !IBM_2314.fit([(8, 7242)]));
    }

    #[test]
    fn the_2314_on_its_storage_control() {
        let mut d = drive_2314();
        let sense6 = |d: &mut Drive| {
            let (s, mem) = run(d, &[ccw(0x04, 0x2000, 0, 6)], &[]);
            assert_eq!(csw(s), (0x108, END, 0));
            bytes(&mem, 0x2000, 6)
        };
        // Six sense bytes: the drive on line (byte 3 bit 1), module C.
        assert_eq!(sense6(&mut d), [0, 0, 0, 0x40, 2, 0]);
        // No rotational position sensing, no Sense ID, no Read and Reset
        // Buffered Log: command reject.
        for command in [0x23, 0x22, 0xE4, 0xA4] {
            let (s, _) = run(&mut d, &[ccw(command, 0x2000, 0, 1)], &[]);
            assert_eq!(
                s,
                Start::Rejected {
                    unit: unit::UNIT_CHECK,
                    channel: 0
                },
                "{command:02X}"
            );
            assert_eq!(sense6(&mut d)[..2], [COMMAND_REJECT, 0]);
        }
        // A seek beyond the last cylinder: seek check and command reject.
        let (s, _) = run(
            &mut d,
            &[ccw(0x07, 0x1000, 0, 6)],
            &[(0x1000, &seek_arg(203, 0))],
        );
        assert_eq!(csw(s).1, END | unit::UNIT_CHECK);
        assert_eq!(
            sense6(&mut d),
            [COMMAND_REJECT | SEEK_CHECK, 0, 0, 0x40, 2, 0]
        );
        // Device end 25 ms after one cylinder, 130 ms after the full
        // stroke.
        for (c, ms) in [(1, 25), (0, 25), (202, 130)] {
            let (s, _) = run(
                &mut d,
                &[ccw(0x07, 0x1000, 0, 6)],
                &[(0x1000, &seek_arg(c, 0))],
            );
            match s {
                Start::Completed(e) => assert_eq!(
                    (e.unit, e.deferred),
                    (
                        unit::CHANNEL_END,
                        Some((ms * MILLISECOND, unit::DEVICE_END))
                    )
                ),
                other => panic!("{other:?}"),
            }
        }
        // A second Set File Mask: command reject, invalid sequence (byte 1
        // bit 3).
        let (s, _) = run(
            &mut d,
            &[ccw(0x1F, 0x1000, CC, 1), ccw(0x1F, 0x1000, 0, 1)],
            &[(0x1000, &[0])],
        );
        assert_eq!(csw(s), (0x110, unit::UNIT_CHECK, 0));
        assert_eq!(sense6(&mut d)[..2], [COMMAND_REJECT, 0x10]);
        // Formatted with three records of 2,298 bytes, a fourth of one
        // byte does not fit: track overrun (byte 1 bit 1).
        let r0 = [0, 0, 0, 4, 0, 0, 0, 8, 0, 0, 0, 0, 0, 0, 0, 0];
        let record = |r: u8, dl: u16| {
            let mut c = vec![0, 0, 0, 4, r, 0];
            c.extend(dl.to_be_bytes());
            c.resize(8 + usize::from(dl), 0x40);
            c
        };
        let (r1, r2, r3, r4) = (
            record(1, 2298),
            record(2, 2298),
            record(3, 2298),
            record(4, 1),
        );
        let (s, _) = run(
            &mut d,
            &[
                ccw(0x1F, 0x1000, CC, 1),
                ccw(0x07, 0x1008, CC, 6),
                ccw(0x19, 0x1010, CC, 5),
                ccw(0x15, 0x1020, CC, 16),
                ccw(0x1D, 0x4000, CC, r1.len() as u16),
                ccw(0x1D, 0x5000, CC, r2.len() as u16),
                ccw(0x1D, 0x6000, CC, r3.len() as u16),
                ccw(0x1D, 0x7000, 0, r4.len() as u16),
            ],
            &[
                (0x1000, &[0xC0]),
                (0x1008, &seek_arg(0, 4)),
                (0x1010, &[0, 0, 0, 0, 4]),
                (0x1020, &r0),
                (0x4000, &r1),
                (0x5000, &r2),
                (0x6000, &r3),
                (0x7000, &r4),
            ],
        );
        assert_eq!(csw(s), (0x140, END | unit::UNIT_CHECK, 0));
        assert_eq!(sense6(&mut d)[..2], [0, 0x40]);
    }

    /// End of cylinder on the 2314 sets sense byte 3 bit 5 beside byte 1
    /// bit 2, as "the head select register has advanced from 19 to 20"
    /// ([3599] folio 27), in a multitrack operation and in record
    /// overflow alike; a head switch the file mask inhibits is file
    /// protected alone ([3599] folios 29, 59, Fig. 47). Hercules gives
    /// the same six bytes for the first two (a probe of 2026-12-11).
    #[test]
    fn the_2314_end_of_cylinder() {
        let mut d = drive_2314();
        let sense6 = |d: &mut Drive| {
            let (s, mem) = run(d, &[ccw(0x04, 0x2000, 0, 6)], &[]);
            assert_eq!(csw(s), (0x108, END, 0));
            bytes(&mem, 0x2000, 6)
        };
        // Seek head 17, Set File Mask `mask`, Search ID Equal multitrack
        // for R9, which no track has, TIC back, Read Data.
        let search = |d: &mut Drive, mask: u8| {
            let (s, _) = run(
                d,
                &[
                    ccw(0x07, 0x1000, CC, 6),
                    ccw(0x1F, 0x1010, CC, 1),
                    ccw(0xB1, 0x1008, CC, 5),
                    ccw(0x08, 0x110, 0, 0),
                    ccw(0x06, 0x3000, SLI, 80),
                ],
                &[
                    (0x1000, &seek_arg(0, 17)),
                    (0x1008, &[0, 0, 0, 17, 9]),
                    (0x1010, &[mask]),
                ],
            );
            csw(s)
        };
        let failed = (0x118, END | unit::UNIT_CHECK, 0);
        // X'C0': the heads switch to 18 and 19, and then end the cylinder.
        assert_eq!(search(&mut d, 0xC0), failed);
        assert_eq!(d.position(), (0, 19));
        assert_eq!(sense6(&mut d), [0, END_OF_CYLINDER, 0, 0x44, 2, 0]);
        // X'D8', bits 3-4 '11': the first head switch is file protected,
        // and byte 3 has no bit 5.
        assert_eq!(search(&mut d, 0xD8), failed);
        assert_eq!(d.position(), (0, 17));
        assert_eq!(sense6(&mut d), [0, FILE_PROTECTED, 0, 0x40, 2, 0]);
        // R1 on head 19 with the overflow flag: its Read Data ends the
        // cylinder with operation incomplete, Read Data in byte 5.
        let segment: Vec<u8> = [&[0u8, 0, 0, 19, 1, 0, 0, 10][..], &[3u8; 10]].concat();
        let (s, _) = run(
            &mut d,
            &[
                ccw(0x07, 0x1000, CC, 6),
                ccw(0x31, 0x1008, CC, 5),
                ccw(0x08, 0x108, 0, 0),
                ccw(0x01, 0x1100, 0, 18),
            ],
            &[
                (0x1000, &seek_arg(0, 19)),
                (0x1008, &[0, 0, 0, 19, 0]),
                (0x1100, &segment),
            ],
        );
        assert_eq!(csw(s), (0x120, END, 0));
        let (s, _) = run(
            &mut d,
            &[
                ccw(0x07, 0x1000, CC, 6),
                ccw(0x31, 0x1008, CC, 5),
                ccw(0x08, 0x108, 0, 0),
                ccw(0x06, 0x3000, SLI, 10),
            ],
            &[(0x1000, &seek_arg(0, 19)), (0x1008, &[0, 0, 0, 19, 1])],
        );
        assert_eq!(csw(s), (0x120, END | unit::UNIT_CHECK, 0));
        assert_eq!(
            sense6(&mut d),
            [0, END_OF_CYLINDER | OPERATION_INCOMPLETE, 0, 0x44, 2, 0x06]
        );
    }

    /// The end-of-file record's byte (D201; [3880] pp. 5-6, 5-7; [1592]
    /// p. 68): a record and an end-of-file record that fill a track to
    /// the byte with it; one byte more of data does not fit. Not on the
    /// 2314, which writes only its check bytes ([3599] p. 13).
    #[test]
    fn an_end_of_file_record_takes_its_byte() {
        for g in [
            IBM_3330,
            IBM_3330_11,
            IBM_3340_35,
            IBM_3340_70,
            on_3880(IBM_3340_35),
            on_3880(IBM_3340_70),
            IBM_3350,
        ] {
            assert_eq!(g.eof, 1, "{}", g.name);
            let d = g.capacity - 2 * g.overhead - 1;
            assert!(g.fit([(0, d), (0, 0)]), "{}", g.name);
            assert!(!g.fit([(0, d + 1), (0, 0)]), "{}", g.name);
            assert!(g.fit([(0, d + 1)]), "{}", g.name);
        }
        // 19,254 bytes in records of 186: 103 end-of-file records, not
        // 104 of 185.
        assert_eq!(IBM_3350.records_per_track(0, 0), 103);
        assert_eq!(IBM_2314.eof, 0);
        assert_eq!(IBM_2314.room(0, 0), IBM_2314.overhead);

        // On the 3350: R1 of 18,883 bytes and an end-of-file R2 fill the
        // track; after an R1 of 18,884 bytes R2 is an invalid track format.
        let r0 = [0, 0, 0, 1, 0, 0, 0, 8, 0, 0, 0, 0, 0, 0, 0, 0];
        let eof = [0, 0, 0, 1, 2, 0, 0, 0];
        for (dl, fits) in [(18_883u16, true), (18_884, false)] {
            let mut d = drive_3350();
            let mut r1 = vec![0, 0, 0, 1, 1, 0];
            r1.extend(dl.to_be_bytes());
            r1.resize(8 + usize::from(dl), 0x40);
            let (s, _) = run(
                &mut d,
                &[
                    ccw(0x1F, 0x1000, CC, 1),
                    ccw(0x07, 0x1008, CC, 6),
                    ccw(0x39, 0x1018, CC, 4),
                    ccw(0x08, 0x110, 0, 0),
                    ccw(0x19, 0x1010, CC, 11),
                    ccw(0x15, 0x1020, CC, 16),
                    ccw(0x1D, 0x4000, CC, r1.len() as u16),
                    ccw(0x1D, 0x1030, 0, 8),
                ],
                &[
                    (0x1000, &[0xC0]),
                    (0x1008, &seek_arg(0, 1)),
                    (0x1010, &[0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1]),
                    (0x1018, &[0, 0, 0, 1]),
                    (0x1020, &r0),
                    (0x4000, &r1),
                    (0x1030, &eof),
                ],
            );
            if fits {
                assert_eq!(csw(s), (0x140, END, 0), "{dl}");
            } else {
                assert_eq!(csw(s), (0x140, END | unit::UNIT_CHECK, 0), "{dl}");
                assert_eq!(sense(&mut d)[1], INVALID_TRACK_FORMAT, "{dl}");
            }
        }
    }

    #[test]
    fn the_3350_on_the_3880() {
        let mut d = drive_3350();
        // Sense ID; a seek ends at once.
        let (s, mem) = run(&mut d, &[ccw(0xE4, 0x3000, 0, 7)], &[]);
        assert_eq!(csw(s).1, END);
        assert_eq!(
            bytes(&mem, 0x3000, 7),
            [0xFF, 0x38, 0x80, 0x01, 0x33, 0x50, 0x00]
        );
        let (s, _) = run(
            &mut d,
            &[ccw(0x07, 0x1000, 0, 6)],
            &[(0x1000, &seek_arg(2, 29))],
        );
        assert_eq!(csw(s), (0x108, END, 0));
        // Write Home Address of 11 bytes after a satisfied Search HA
        // Equal, R0, a full-track record and one more, which does not fit.
        let mut big = vec![0, 0, 0, 3, 1, 0, 0x4A, 0x7D];
        big.resize(8 + 19_069, 0x40);
        let (s, _) = run(
            &mut d,
            &[
                ccw(0x1F, 0x1000, CC, 1),
                ccw(0x07, 0x1008, CC, 6),
                ccw(0x39, 0x1018, CC, 4),
                ccw(0x08, 0x110, 0, 0),
                ccw(0x19, 0x1010, CC, 11),
                ccw(0x15, 0x1020, CC, 16),
                ccw(0x1D, 0x4000, CC, big.len() as u16),
                ccw(0x1D, 0x1030, 0, 9),
            ],
            &[
                (0x1000, &[0xC0]),
                (0x1008, &seek_arg(0, 3)),
                (0x1010, &[0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 3]),
                (0x1018, &[0, 0, 0, 3]),
                (0x1020, &[0, 0, 0, 3, 0, 0, 0, 8, 0, 0, 0, 0, 0, 0, 0, 0]),
                (0x4000, &big),
                (0x1030, &[0, 0, 0, 3, 2, 0, 0, 1, 0]),
            ],
        );
        assert_eq!(csw(s), (0x140, END | unit::UNIT_CHECK, 0));
        let sense = sense(&mut d);
        assert_eq!(sense[1], INVALID_TRACK_FORMAT);
        // Drive 1 as a bit; head 3.
        assert_eq!(sense[4..7], [0x40, 0, 3]);
        // Read Multiple Count, Key and Data of a formatted track.
        format(&mut d, 1);
        let (s, mem) = run(
            &mut d,
            &[ccw(0x07, 0x1000, CC, 6), ccw(0x5E, 0x3000, SLI, 100)],
            &[(0x1000, &seek_arg(0, 1))],
        );
        assert_eq!(csw(s).1, END);
        assert_eq!(bytes(&mem, 0x3000, 8), [0, 0, 0, 1, 1, 0, 0, 5]);
        assert_eq!(bytes(&mem, 0x300D, 8), [0, 0, 0, 1, 2, 4, 0, 3]);
        // Read Sector after Set Sector: the sector minus 4.
        let (_, mem) = run(
            &mut d,
            &[ccw(0x23, 0x1000, CC, 1), ccw(0x22, 0x3000, 0, 1)],
            &[(0x1000, &[10])],
        );
        assert_eq!(mem.read_u8(0x3000).unwrap(), 6);
        // Set Sector 128 to 254 as on Hercules (D74; the manual rejects
        // them): the orientation lost, Read Sector after it as after
        // X'FF'.
        for sector in [127u8, 128, 200, 254, 255] {
            let (s, _) = run(&mut d, &[ccw(0x23, 0x1000, 0, 1)], &[(0x1000, &[sector])]);
            assert_eq!(csw(s).1, END, "sector {sector}");
        }
        let read_sector_after = |d: &mut Drive, sector: u8| {
            let (_, mem) = run(
                d,
                &[ccw(0x23, 0x1000, CC, 1), ccw(0x22, 0x3000, 0, 1)],
                &[(0x1000, &[sector])],
            );
            mem.read_u8(0x3000).unwrap()
        };
        assert_eq!(
            read_sector_after(&mut d, 200),
            read_sector_after(&mut d, 255)
        );
        // The 3330 on the 3830 model 1: minus 3; no Sense ID.
        let mut d = drive();
        for sector in [128u8, 254] {
            let (s, _) = run(&mut d, &[ccw(0x23, 0x1000, 0, 1)], &[(0x1000, &[sector])]);
            assert_eq!(csw(s).1, END, "sector {sector}");
        }
        let (_, mem) = run(
            &mut d,
            &[ccw(0x23, 0x1000, CC, 1), ccw(0x22, 0x3000, 0, 1)],
            &[(0x1000, &[10])],
        );
        assert_eq!(mem.read_u8(0x3000).unwrap(), 7);
        let (s, _) = run(&mut d, &[ccw(0xE4, 0x3000, 0, 7)], &[]);
        assert!(matches!(s, Start::Rejected { .. }));
    }

    /// The 3330 and the 3330-11 on the 3880 (D206; [3880] pp. 4-6, 4-9,
    /// 4-57, 4-59 Fig. 4-3, 4-72, 8-6, 8-7).
    #[test]
    fn the_3330_on_the_3880() {
        // A compressed image of `cylinders` for the 3330 `g` on the 3880,
        // at `drive`: empty tracks take no space.
        let attached = |g: Geometry, cylinders: u32, drive: u8| -> Drive {
            let header = Header {
                heads: 19,
                track_size: 13312,
                device_type: 0x30,
                serial: *b"000000000010",
            };
            let image = CkdImage::create_compressed(
                Cursor::new(Vec::new()),
                header,
                cylinders,
                ferrite_media::ckd::Format::Compressed,
                ferrite_media::ckd::Compression::None,
            )
            .unwrap();
            Dasd::new(image, on_3880(g), drive).unwrap()
        };
        // Sense ID by the model (Fig. 4-3).
        for (g, model) in [(IBM_3330, 0x01), (IBM_3330_11, 0x11)] {
            let mut d = attached(g, 3, 0);
            let (s, mem) = run(&mut d, &[ccw(0xE4, 0x3000, 0, 7)], &[]);
            assert_eq!(csw(s).1, END);
            assert_eq!(
                bytes(&mem, 0x3000, 7),
                [0xFF, 0x38, 0x80, 0x01, 0x33, 0x30, model],
                "{}",
                g.name
            );
        }
        // The seek ends with channel end and device end together; on the
        // 3830 device end comes after the arm has moved.
        let mut d = attached(IBM_3330, 413, 1);
        let (s, _) = run(
            &mut d,
            &[ccw(0x07, 0x1000, 0, 6)],
            &[(0x1000, &seek_arg(2, 18))],
        );
        assert_eq!(csw(s), (0x108, END, 0));
        let (s, _) = run(
            &mut drive(),
            &[ccw(0x07, 0x1000, 0, 6)],
            &[(0x1000, &seek_arg(2, 18))],
        );
        assert_eq!(csw(s).1, unit::CHANNEL_END);
        // Cylinder 410 and head 18 are the last, with the file mask's bit
        // 5 too: the 3330 has no CE or SA cylinder (pp. 4-6, 4-9).
        for (mask, cylinder, head, ok) in [
            (0x00, 410, 18, true),
            (0x00, 411, 0, false),
            (0x00, 0, 19, false),
            (0x04, 410, 0, true),
            (0x04, 411, 0, false),
            (0x04, 412, 0, false),
        ] {
            let (s, _) = run(
                &mut d,
                &[ccw(0x1F, 0x1000, CC, 1), ccw(0x07, 0x1008, 0, 6)],
                &[(0x1000, &[mask]), (0x1008, &seek_arg(cylinder, head))],
            );
            if ok {
                assert_eq!(csw(s), (0x110, END, 0), "{mask:02X} {cylinder} {head}");
            } else {
                assert_eq!(
                    csw(s),
                    (0x110, END | unit::UNIT_CHECK, 0),
                    "{mask:02X} {cylinder} {head}"
                );
                let sense = sense(&mut d);
                assert_eq!((sense[0], sense[7]), (COMMAND_REJECT, 0x04));
            }
        }
        let mut d11 = attached(IBM_3330_11, 817, 0);
        for (cylinder, ok) in [(814, true), (815, false), (816, false)] {
            let (s, _) = run(
                &mut d11,
                &[ccw(0x1F, 0x1000, CC, 1), ccw(0x07, 0x1008, 0, 6)],
                &[(0x1000, &[0x04]), (0x1008, &seek_arg(cylinder, 0))],
            );
            let status = if ok { END } else { END | unit::UNIT_CHECK };
            assert_eq!(csw(s), (0x110, status, 0), "{cylinder}");
        }
        // Sense: the drive's code in byte 4 (p. 8-6), the 3330-11's
        // cylinder 512 and 256 in byte 6 bits 1 and 2, the head in bits
        // 3-7 (p. 8-7). Read Device Characteristics is rejected.
        let (s, _) = run(
            &mut d11,
            &[ccw(0x07, 0x1000, CC, 6), ccw(0x64, 0x3000, 0, 64)],
            &[(0x1000, &seek_arg(800, 18))],
        );
        assert_eq!(csw(s), (0x110, unit::UNIT_CHECK, 0));
        let got = sense(&mut d11);
        assert_eq!(got[0], COMMAND_REJECT);
        assert_eq!(got[4..8], [0x38, 0x20, 0x60 | 18, 0x01]);
        for (drive, code) in [0x38u8, 0x31, 0x2A, 0x23, 0x1C, 0x15, 0x0E, 0x07]
            .into_iter()
            .enumerate()
        {
            let mut d = attached(IBM_3330, 3, drive as u8);
            let (s, mem) = run(&mut d, &[ccw(0xA4, 0x2000, 0, 24)], &[]);
            assert_eq!(csw(s), (0x108, END, 0));
            assert_eq!(bytes(&mem, 0x2000, 8), [0, 0, 0x10, 0, code, 0, 0, 0x68]);
        }
        // Read Sector after Set Sector, no record processed: the sector
        // minus 4 on both models (p. 4-57).
        for mut d in [attached(IBM_3330, 3, 0), attached(IBM_3330_11, 3, 0)] {
            let (_, mem) = run(
                &mut d,
                &[ccw(0x23, 0x1000, CC, 1), ccw(0x22, 0x3000, 0, 1)],
                &[(0x1000, &[10])],
            );
            assert_eq!(mem.read_u8(0x3000).unwrap(), 6);
        }
        // Read Multiple Count, Key and Data (p. 4-54); the 3830 rejects
        // it.
        let mut d = attached(IBM_3330, 3, 1);
        format(&mut d, 1);
        let (s, mem) = run(
            &mut d,
            &[ccw(0x07, 0x1000, CC, 6), ccw(0x5E, 0x3000, SLI, 100)],
            &[(0x1000, &seek_arg(0, 1))],
        );
        assert_eq!(csw(s).1, END);
        assert_eq!(bytes(&mem, 0x3000, 8), [0, 0, 0, 1, 1, 0, 0, 5]);
        let mut old = drive();
        format(&mut old, 1);
        let (s, _) = run(
            &mut old,
            &[ccw(0x07, 0x1000, CC, 6), ccw(0x5E, 0x3000, SLI, 100)],
            &[(0x1000, &seek_arg(0, 1))],
        );
        assert_eq!(csw(s).1 & unit::UNIT_CHECK, unit::UNIT_CHECK);
        // Write Home Address: chained from a satisfied Search Home Address
        // Equal of four bytes, else invalid sequence and nothing written,
        // a defective flag no exception (p. 4-72). The address is not
        // checked against the track's.
        let write_home_address = |d: &mut Drive, search: bool, ha: &[u8]| {
            let mut ccws = vec![ccw(0x1F, 0x1000, CC, 1), ccw(0x07, 0x1008, CC, 6)];
            if search {
                ccws.push(ccw(0x39, 0x1018, CC, 4));
                ccws.push(ccw(0x08, 0x110, 0, 0));
            }
            ccws.push(ccw(0x19, 0x1020, CC, 5));
            ccws.push(ccw(0x1A, 0x3000, 0, 5));
            let (s, mem) = run(
                d,
                &ccws,
                &[
                    (0x1000, &[0xC0]),
                    (0x1008, &seek_arg(0, 2)),
                    (0x1018, &[0, 0, 0, 2]),
                    (0x1020, ha),
                ],
            );
            (csw(s), bytes(&mem, 0x3000, 5))
        };
        let mut d = attached(IBM_3330, 3, 0);
        for flag in [0x00, 0x02] {
            let ((at, status, _), _) = write_home_address(&mut d, false, &[flag, 0, 0, 0, 2]);
            assert_eq!((at, status), (0x118, END | unit::UNIT_CHECK), "{flag:02X}");
            let sense = sense(&mut d);
            assert_eq!((sense[0], sense[7]), (COMMAND_REJECT, 0x02));
            // The track is unchanged.
            let (s, mem) = run(
                &mut d,
                &[ccw(0x07, 0x1000, CC, 6), ccw(0x1A, 0x3000, 0, 5)],
                &[(0x1000, &seek_arg(0, 2))],
            );
            assert_eq!(csw(s), (0x110, END, 0));
            assert_eq!(bytes(&mem, 0x3000, 5), [0, 0, 0, 0, 2]);
        }
        let ((at, status, _), ha) = write_home_address(&mut d, true, &[0, 0, 1, 0, 7]);
        assert_eq!((at, status), (0x130, END));
        assert_eq!(ha, [0, 0, 1, 0, 7]);
        // The 3330 on the 3830 as before: no search needed.
        let ((at, status, _), ha) = write_home_address(&mut drive(), false, &[0, 0, 0, 0, 2]);
        assert_eq!((at, status), (0x120, END));
        assert_eq!(ha, [0, 0, 0, 0, 2]);
    }

    #[test]
    fn read_and_reset_buffered_log() {
        // The 3350 on the 3880 (drive 1): format 6, environmental data
        // present, the drive in byte 4, no counts; channel end and device
        // end ([3880] p. 4-64, pp. 9-23, 9-24).
        let mut d = drive_3350();
        let (s, mem) = run(
            &mut d,
            &[ccw(0xA4, 0x2000, 0, 24)],
            &[(0x2000, &[0xFF; 32])],
        );
        assert_eq!(csw(s), (0x108, END, 0));
        let mut log = [0u8; 24];
        log[2] = 0x10;
        log[4] = 0x40;
        log[7] = 0x68;
        assert_eq!(bytes(&mem, 0x2000, 24), log);
        assert_eq!(bytes(&mem, 0x2018, 8), [0xFF; 8]);
        // A shorter count, with SLI: the first bytes.
        let (s, mem) = run(
            &mut d,
            &[ccw(0xA4, 0x2000, SLI, 8)],
            &[(0x2000, &[0xFF; 32])],
        );
        assert_eq!(csw(s), (0x108, END, 0));
        assert_eq!(
            bytes(&mem, 0x2000, 9),
            [0, 0, 0x10, 0, 0x40, 0, 0, 0x68, 0xFF]
        );
        // Track orientation is lost: Read Count of R1, Read and Reset
        // Buffered Log, Read Data reads R2's data.
        format(&mut d, 1);
        let (s, mem) = run(
            &mut d,
            &[
                ccw(0x07, 0x1000, CC, 6),
                ccw(0x12, 0x3000, CC, 8),
                ccw(0xA4, 0x2000, CC, 24),
                ccw(0x06, 0x3010, SLI, 80),
            ],
            &[(0x1000, &seek_arg(0, 1))],
        );
        assert_eq!(csw(s), (0x120, END, 0));
        assert_eq!(bytes(&mem, 0x3010, 3), [0xC1, 0xC2, 0xC3]);
        // The 3330 on the 3830 (drive 1): the drive's code in byte 4
        // ([1592] p. 50), format 6 with environmental data present, no
        // counts yet (D195 Q2).
        let mut d = drive();
        let (s, mem) = run(
            &mut d,
            &[ccw(0xA4, 0x2000, 0, 24)],
            &[(0x2000, &[0xFF; 32])],
        );
        assert_eq!(csw(s), (0x108, END, 0));
        let mut log = [0u8; 24];
        log[2] = 0x10;
        log[4] = 0x31;
        log[7] = 0x60;
        assert_eq!(bytes(&mem, 0x2000, 24), log);
    }

    #[test]
    fn seek_time() {
        let mut d = drive();
        let (s, _) = run(
            &mut d,
            &[ccw(0x07, 0x1000, 0, 6)],
            &[(0x1000, &seek_arg(2, 0))],
        );
        match s {
            Start::Completed(c) => {
                assert_eq!(c.unit, unit::CHANNEL_END);
                let (time, status) = c.deferred.unwrap();
                assert_eq!(status, unit::DEVICE_END);
                assert!(time > 10 * MILLISECOND && time < 11 * MILLISECOND);
            }
            other => panic!("{other:?}"),
        }
        assert_eq!(d.position(), (2, 0));
    }

    #[test]
    fn writes_and_capacity() {
        let mut d = drive();
        // Write Home Address and Write R0 with a mask permitting them, a
        // full track record, then one more: invalid track format.
        let r0 = [0, 0, 0, 4, 0, 0, 0, 8, 0, 0, 0, 0, 0, 0, 0, 0];
        let mut big = vec![0, 0, 0, 4, 1, 0, 0x32, 0xE6];
        big.resize(8 + 13030, 0x40);
        let (s, _) = run(
            &mut d,
            &[
                ccw(0x1F, 0x1000, CC, 1),
                ccw(0x07, 0x1008, CC, 6),
                ccw(0x19, 0x1010, CC, 5),
                ccw(0x15, 0x1020, CC, 16),
                ccw(0x1D, 0x4000, CC, big.len() as u16),
                ccw(0x1D, 0x1030, 0, 9),
            ],
            &[
                (0x1000, &[0xC0]),
                (0x1008, &seek_arg(0, 4)),
                (0x1010, &[0, 0, 0, 0, 4]),
                (0x1020, &r0),
                (0x4000, &big),
                (0x1030, &[0, 0, 0, 4, 2, 0, 0, 1, 0]),
            ],
        );
        let status = csw(s);
        let s = sense(&mut d);
        assert_eq!(status, (0x130, END | unit::UNIT_CHECK, 0), "sense {s:02X?}");
        assert_eq!(s[1], INVALID_TRACK_FORMAT);
        // An end-of-file record: unit exception on Read Data. Write
        // Data updates R1 in place.
        format(&mut d, 5);
        let (s, _) = run(
            &mut d,
            &[
                ccw(0x07, 0x1000, CC, 6),
                ccw(0x31, 0x1008, CC, 5),
                ccw(0x08, 0x108, 0, 0),
                ccw(0x05, 0x1010, CC, 5),
                ccw(0x1D, 0x1020, 0, 8),
            ],
            &[
                (0x1000, &seek_arg(0, 5)),
                (0x1008, &[0, 0, 0, 5, 1]),
                (0x1010, b"WORLD"),
                (0x1020, &[0, 0, 0, 5, 2, 0, 0, 0]),
            ],
        );
        // On the 3330 Write Data ends the permission of Write CKD; the
        // drives where it does not, `tests/update_then_format.rs`.
        assert_eq!(csw(s), (0x128, unit::UNIT_CHECK, 0));
        let (s, mem) = run(
            &mut d,
            &[
                ccw(0x07, 0x1000, CC, 6),
                ccw(0x31, 0x1008, CC, 5),
                ccw(0x08, 0x108, 0, 0),
                ccw(0x06, 0x3000, CC | SLI, 80),
                ccw(0x1D, 0x1020, 0, 8),
            ],
            &[
                (0x1000, &seek_arg(0, 5)),
                (0x1008, &[0, 0, 0, 5, 1]),
                (0x1020, &[0, 0, 0, 5, 2, 0, 0, 0]),
            ],
        );
        assert_eq!(csw(s), (0x128, END, 0));
        assert_eq!(bytes(&mem, 0x3000, 5), b"WORLD");
        let (s, _) = run(
            &mut d,
            &[
                ccw(0x07, 0x1000, CC, 6),
                ccw(0x31, 0x1008, CC, 5),
                ccw(0x08, 0x108, 0, 0),
                ccw(0x06, 0x3000, SLI, 80),
            ],
            &[(0x1000, &seek_arg(0, 5)), (0x1008, &[0, 0, 0, 5, 2])],
        );
        assert_eq!(csw(s), (0x120, END | unit::UNIT_EXCEPTION, 0));
    }

    /// Write Count, Key and Data replaces its record and everything after
    /// it: whether it fits is a matter of the records before it alone.
    #[test]
    fn a_format_write_replaces_what_follows() {
        let mut d = drive();
        // Head 6 with a record that fills the track.
        let r0 = [0, 0, 0, 6, 0, 0, 0, 8, 0, 0, 0, 0, 0, 0, 0, 0];
        let mut big = vec![0, 0, 0, 6, 1, 0, 0x32, 0xE6];
        big.resize(8 + 13030, 0x40);
        let (s, _) = run(
            &mut d,
            &[
                ccw(0x1F, 0x1000, CC, 1),
                ccw(0x07, 0x1008, CC, 6),
                ccw(0x19, 0x1010, CC, 5),
                ccw(0x15, 0x1020, CC, 16),
                ccw(0x1D, 0x4000, 0, big.len() as u16),
            ],
            &[
                (0x1000, &[0xC0]),
                (0x1008, &seek_arg(0, 6)),
                (0x1010, &[0, 0, 0, 0, 6]),
                (0x1020, &r0),
                (0x4000, &big),
            ],
        );
        assert_eq!(csw(s), (0x128, END, 0));
        // A short R1 written after R0 takes the long one's place, and
        // another fits after it.
        let (s, _) = run(
            &mut d,
            &[
                ccw(0x07, 0x1000, CC, 6),
                ccw(0x31, 0x1008, CC, 5),
                ccw(0x08, 0x108, 0, 0),
                ccw(0x1D, 0x1100, CC, 13),
                ccw(0x1D, 0x1200, 0, 13),
            ],
            &[
                (0x1000, &seek_arg(0, 6)),
                (0x1008, &[0, 0, 0, 6, 0]),
                (
                    0x1100,
                    &[0, 0, 0, 6, 1, 0, 0, 5, 0xC8, 0xC5, 0xD3, 0xD3, 0xD6],
                ),
                (
                    0x1200,
                    &[0, 0, 0, 6, 2, 0, 0, 5, 0xE6, 0xD6, 0xD9, 0xD3, 0xC4],
                ),
            ],
        );
        assert_eq!(csw(s), (0x128, END, 0));
        let (s, mem) = run(
            &mut d,
            &[
                ccw(0x07, 0x1000, CC, 6),
                ccw(0x31, 0x1008, CC, 5),
                ccw(0x08, 0x108, 0, 0),
                ccw(0x06, 0x3000, CC, 5),
                ccw(0x1E, 0x3100, 0, 13),
            ],
            &[(0x1000, &seek_arg(0, 6)), (0x1008, &[0, 0, 0, 6, 1])],
        );
        assert_eq!(csw(s), (0x128, END, 0));
        assert_eq!(bytes(&mem, 0x3000, 5), [0xC8, 0xC5, 0xD3, 0xD3, 0xD6]);
        assert_eq!(
            bytes(&mem, 0x3100, 13),
            [0, 0, 0, 6, 2, 0, 0, 5, 0xE6, 0xD6, 0xD9, 0xD3, 0xC4]
        );
    }

    #[test]
    fn initial_program_load_reads_r1_and_chains() {
        let mut d = drive();
        // R1 of cylinder 0, head 0: a PSW and a CCW reading R2's data to
        // X'2000'; R2: the program.
        let mut r1 = vec![0, 0, 0, 0, 1, 0, 0, 24];
        r1.extend_from_slice(&[0, 0, 0, 0, 0, 0, 0x20, 0]);
        r1.extend_from_slice(&ccw(0x06, 0x2000, SLI, 100));
        r1.extend_from_slice(&[0; 8]);
        let r2 = [0, 0, 0, 0, 2, 0, 0, 4, 0x82, 0, 0, 0];
        let (s, _) = run(
            &mut d,
            &[
                ccw(0x07, 0x1000, CC, 6),
                ccw(0x31, 0x1008, CC, 5),
                ccw(0x08, 0x108, 0, 0),
                ccw(0x1D, 0x1100, CC, 32),
                ccw(0x1D, 0x1200, 0, 12),
            ],
            &[
                (0x1000, &seek_arg(0, 0)),
                (0x1008, &[0, 0, 0, 0, 0]),
                (0x1100, &r1),
                (0x1200, &r2),
            ],
        );
        csw(s);
        // Move the heads away first.
        run(
            &mut d,
            &[ccw(0x07, 0x1000, 0, 6)],
            &[(0x1000, &seek_arg(2, 7))],
        );
        let mem = MainStorage::new(64 * 1024);
        match initial_program_load(&mem, &mut d) {
            Start::Completed(c) => assert_eq!((c.unit, c.channel), (END, 0)),
            other => panic!("{other:?}"),
        }
        assert_eq!(mem.read_u64(0).unwrap(), 0x2000);
        assert_eq!(mem.read_u32(0x2000).unwrap(), 0x8200_0000);
        assert_eq!(d.position(), (0, 0));
    }

    /// A record of 300 bytes in two overflow segments, formatted as the
    /// program does it ([1592] p. 67): on cylinder 0, head 3, R1 by Write
    /// Special Count, Key and Data (key "KY", 100 bytes); on head 4, R1 by
    /// Write Count, Key and Data (200 bytes). Read Data, Read Key and Data
    /// and Write Data go through both ([1592] p. 68); searches and Read
    /// Count see one segment, without the flag.
    #[test]
    fn record_overflow() {
        let mut d = drive();
        // Seek, Search ID Equal R0, TIC, Write Special CKD.
        let first: Vec<u8> = [&[0u8, 0, 0, 3, 1, 2, 0, 100][..], b"KY", &[1u8; 100]].concat();
        let second: Vec<u8> = [&[0u8, 0, 0, 4, 1, 0, 0, 200][..], &[2u8; 200]].concat();
        for (h, command, rec) in [(3u8, 0x01, &first), (4, 0x1D, &second)] {
            let (s, _) = run(
                &mut d,
                &[
                    ccw(0x07, 0x1000, CC, 6),
                    ccw(0x31, 0x1008, CC, 5),
                    ccw(0x08, 0x108, 0, 0),
                    ccw(command, 0x1100, 0, rec.len() as u16),
                ],
                &[
                    (0x1000, &seek_arg(0, u16::from(h))),
                    (0x1008, &[0, 0, 0, h, 0]),
                    (0x1100, rec),
                ],
            );
            assert_eq!(csw(s).1, END, "head {h}");
        }
        let stored = Track::parse(&d.image.read_track(0, 3).unwrap()).unwrap();
        assert!(stored.records[1].overflow && stored.records[1].count()[0] == 0);
        // Search ID Equal R1 on head 3, Read Data: 300 bytes at once.
        let search = |command: u8, count: u16| {
            [
                ccw(0x07, 0x1000, CC, 6),
                ccw(0x31, 0x1008, CC, 5),
                ccw(0x08, 0x108, 0, 0),
                ccw(command, 0x2000, 0, count),
            ]
        };
        let args = [
            (0x1000u64, &seek_arg(0, 3)[..]),
            (0x1008, &[0, 0, 0, 3, 1][..]),
        ];
        let (s, mem) = run(&mut d, &search(0x06, 300), &args);
        assert_eq!(csw(s).1, END);
        assert_eq!(
            bytes(&mem, 0x2000, 300),
            [vec![1; 100], vec![2; 200]].concat()
        );
        // Read Key and Data: the first segment's key, then both data areas.
        let (s, mem) = run(&mut d, &search(0x0E, 302), &args);
        assert_eq!(csw(s).1, END);
        assert_eq!(&bytes(&mem, 0x2000, 3), b"KY\x01");
        // A short count: the record is still read to its end (IL).
        let (s, _) = run(&mut d, &search(0x06, 150), &args);
        assert_eq!(csw(s).2, channel::INCORRECT_LENGTH);
        // Write Data: both segments, then read back.
        let (s, _) = run(
            &mut d,
            &search(0x05, 300),
            &[args[0], args[1], (0x2000, &[7u8; 300])],
        );
        assert_eq!(csw(s).1, END);
        let (_, mem) = run(&mut d, &search(0x06, 300), &args);
        assert_eq!(bytes(&mem, 0x2000, 300), vec![7; 300]);
        // Read Count of the first segment: no flag in the count.
        let (s, mem) = run(
            &mut d,
            &[ccw(0x07, 0x1000, CC, 6), ccw(0x12, 0x2000, 0, 8)],
            &[args[0]],
        );
        assert_eq!(csw(s).1, END);
        assert_eq!(bytes(&mem, 0x2000, 8), [0, 0, 0, 3, 1, 2, 0, 100]);
    }

    /// An overflow segment on the last track of a cylinder: end of
    /// cylinder, operation incomplete, restart with Read Data ([3880] pp.
    /// 5-5, 9-3, 9-4).
    #[test]
    fn record_overflow_at_the_end_of_the_cylinder() {
        let mut d = drive();
        let rec: Vec<u8> = [&[0u8, 0, 0, 18, 1, 0, 0, 10][..], &[3u8; 10]].concat();
        let (s, _) = run(
            &mut d,
            &[
                ccw(0x07, 0x1000, CC, 6),
                ccw(0x31, 0x1008, CC, 5),
                ccw(0x08, 0x108, 0, 0),
                ccw(0x01, 0x1100, 0, 18),
            ],
            &[
                (0x1000, &seek_arg(0, 18)),
                (0x1008, &[0, 0, 0, 18, 0]),
                (0x1100, &rec),
            ],
        );
        assert_eq!(csw(s).1, END);
        let (s, _) = run(
            &mut d,
            &[
                ccw(0x07, 0x1000, CC, 6),
                ccw(0x31, 0x1008, CC, 5),
                ccw(0x08, 0x108, 0, 0),
                ccw(0x06, 0x2000, SLI, 10),
            ],
            &[(0x1000, &seek_arg(0, 18)), (0x1008, &[0, 0, 0, 18, 1])],
        );
        assert_eq!(csw(s).1, END | unit::UNIT_CHECK);
        let s = sense(&mut d);
        assert_eq!((s[1], s[3]), (END_OF_CYLINDER | OPERATION_INCOMPLETE, 0x06));
    }

    /// The 3380 on the 3880 ([1664] pp. 72, 76; [3880] pp. 4-16, 4-59,
    /// 4-81, 5-10): records counted in 32-byte cells, 222 sectors, no
    /// record overflow, its Sense ID and cylinder bits in sense byte 6.
    #[test]
    fn the_3380() {
        let header = Header {
            heads: 15,
            track_size: 47616,
            device_type: 0x80,
            serial: *b"000000000001",
        };
        // A compressed image: the empty tracks take no space.
        let image = CkdImage::create_compressed(
            Cursor::new(Vec::new()),
            header,
            886,
            ferrite_media::ckd::Format::Compressed,
            ferrite_media::ckd::Compression::None,
        )
        .unwrap();
        let mut d = Dasd::new(image, IBM_3380, 0).unwrap();
        let write =
            |d: &mut Dasd<Cursor<Vec<u8>>>, h: u8, records: &[(u8, Vec<u8>)], command: u8| {
                let mut ccws = vec![
                    ccw(0x07, 0x1000, CC, 6),
                    ccw(0x31, 0x1008, CC, 5),
                    ccw(0x08, 0x108, 0, 0),
                ];
                let mut data: Vec<(u64, Vec<u8>)> = vec![
                    (0x1000, seek_arg(0, u16::from(h))),
                    (0x1008, vec![0, 0, 0, h, 0]),
                ];
                let mut at = 0x4000u64;
                for (i, (kl, rec)) in records.iter().enumerate() {
                    let r = (i + 1) as u8;
                    let dl = (rec.len() as u16).to_be_bytes();
                    let bytes = [
                        &[0, 0, 0, h, r, *kl, dl[0], dl[1]][..],
                        &vec![0xC1; usize::from(*kl)],
                        rec,
                    ]
                    .concat();
                    let flags = if i + 1 < records.len() { CC } else { 0 };
                    ccws.push(ccw(command, at as u32, flags, bytes.len() as u16));
                    data.push((at, bytes.clone()));
                    at += bytes.len() as u64 + 8;
                }
                let data: Vec<(u64, &[u8])> = data.iter().map(|(a, b)| (*a, &b[..])).collect();
                csw(run(d, &ccws, &data).0).1
            };
        // One record of the full track fits; a byte more does not.
        assert_eq!(write(&mut d, 1, &[(0, vec![1; 47476])], 0x1D), END);
        assert_eq!(
            write(&mut d, 2, &[(0, vec![1; 47477])], 0x1D),
            END | unit::UNIT_CHECK
        );
        // 46 records with an 8-byte key and 256 bytes of data, not 47.
        let rec = (8u8, vec![2u8; 256]);
        assert_eq!(write(&mut d, 3, &vec![rec.clone(); 46], 0x1D), END);
        assert_eq!(
            write(&mut d, 4, &vec![rec; 47], 0x1D) & unit::UNIT_CHECK,
            unit::UNIT_CHECK
        );
        // Write Special Count, Key and Data is no command of the 3380.
        assert_eq!(
            write(&mut d, 5, &[(0, vec![3; 10])], 0x01),
            unit::UNIT_CHECK
        );
        assert_eq!(sense(&mut d)[0], COMMAND_REJECT);
        // Set Sector: 0 to 221; 255 and, as on Hercules, 222 to 254 too
        // (D74; the manual rejects 222 to 254).
        for sector in [0u8, 221, 222, 238, 240, 254, 255] {
            let (s, _) = run(&mut d, &[ccw(0x23, 0x1000, 0, 1)], &[(0x1000, &[sector])]);
            assert_eq!(csw(s).1, END, "sector {sector}");
        }
        // MVS/CE 4.1's catalog: Set Sector 240 for record 25 of 512
        // bytes, whose sector is 115; the search loop after it finds the
        // record.
        let records: Vec<(u8, Vec<u8>)> = (1..=26).map(|r| (0, vec![r; 512])).collect();
        assert_eq!(write(&mut d, 6, &records, 0x1D), END);
        let (s, mem) = run(
            &mut d,
            &[
                ccw(0x07, 0x1000, CC, 6),
                ccw(0x23, 0x1010, CC, 1),
                ccw(0x31, 0x1018, CC, 5),
                ccw(0x08, 0x110, 0, 0),
                ccw(0x06, 0x3000, 0, 512),
            ],
            &[
                (0x1000, &seek_arg(0, 6)),
                (0x1010, &[240]),
                (0x1018, &[0, 0, 0, 6, 25]),
            ],
        );
        assert_eq!(csw(s), (0x128, END, 0));
        assert_eq!(bytes(&mem, 0x3000, 512), vec![25; 512]);
        // The orientation lost as with X'FF': Read Data after Read Count
        // of R1 and Set Sector reads R2 ([3880] p. 4-3).
        for sector in [240u8, 255] {
            let (s, mem) = run(
                &mut d,
                &[
                    ccw(0x07, 0x1000, CC, 6),
                    ccw(0x12, 0x2000, CC, 8),
                    ccw(0x23, 0x1010, CC, 1),
                    ccw(0x06, 0x3000, 0, 512),
                ],
                &[(0x1000, &seek_arg(0, 6)), (0x1010, &[sector])],
            );
            assert_eq!(csw(s).1, END, "sector {sector}");
            assert_eq!(bytes(&mem, 0x3000, 512), vec![2; 512], "sector {sector}");
        }
        // Sense ID, and cylinder 885, head 14 in sense bytes 5 and 6.
        let (s, mem) = run(&mut d, &[ccw(0xE4, 0x2000, 0, 7)], &[]);
        csw(s);
        assert_eq!(
            bytes(&mem, 0x2000, 7),
            [0xFF, 0x38, 0x80, 0x03, 0x33, 0x80, 0x02]
        );
        let (s, _) = run(
            &mut d,
            &[ccw(0x07, 0x1000, 0, 6)],
            &[(0x1000, &seek_arg(885, 14))],
        );
        csw(s);
        let (s, _) = run(
            &mut d,
            &[ccw(0x1F, 0x1000, CC, 1), ccw(0x07, 0x1008, 0, 6)],
            &[(0x1000, &[0xC0]), (0x1008, &seek_arg(886, 0))],
        );
        assert_eq!(csw(s).1 & unit::UNIT_CHECK, unit::UNIT_CHECK);
        let sense = sense(&mut d);
        assert_eq!((sense[5], sense[6]), (0x75, 0x3E));
    }

    /// The 3390 on the 3990 (GX26-4577-0; GA32-0100-1 p. 111): its
    /// capacity formula, the cylinder addressed first in each channel
    /// program, 32 sense bytes.
    #[test]
    fn the_3390() {
        let header = Header {
            heads: 15,
            track_size: 56832,
            device_type: 0x90,
            serial: *b"000000000001",
        };
        let image = CkdImage::create_compressed(
            Cursor::new(Vec::new()),
            header,
            1114,
            ferrite_media::ckd::Format::Compressed,
            ferrite_media::ckd::Compression::None,
        )
        .unwrap();
        let mut d = Dasd::new(image, IBM_3390, 0).unwrap();
        // Records per track by the formula (GX26-4577-0 tables 1, 3).
        let per_track = |kl: u32, dl: u32| {
            (1..200)
                .take_while(|&n| IBM_3390.fit(std::iter::repeat_n((kl, dl), n)))
                .count()
        };
        assert_eq!(per_track(0, 56664), 1);
        assert_eq!(per_track(0, 56665), 0);
        assert_eq!(per_track(0, 4096), 12);
        assert_eq!(per_track(0, 22), 86);
        assert_eq!(per_track(32, 1024), 27);
        // A search without a seek in the chain: rejected.
        let (s, _) = run(
            &mut d,
            &[ccw(0x31, 0x1008, 0, 5)],
            &[(0x1008, &[0, 0, 0, 0, 0])],
        );
        assert!(matches!(
            s,
            Start::Rejected {
                unit: unit::UNIT_CHECK,
                ..
            }
        ));
        let sense = sense(&mut d);
        assert_eq!(
            (sense[0], sense[7]),
            (COMMAND_REJECT, message::INVALID_SEQUENCE)
        );
        // With a seek first: the search goes on (R0 of an empty track),
        // on the last primary cylinder.
        let (s, _) = run(
            &mut d,
            &[ccw(0x07, 0x1000, CC, 6), ccw(0x31, 0x1008, 0, 5)],
            &[
                (0x1000, &seek_arg(1112, 14)),
                (0x1008, &[0x04, 0x58, 0, 14, 0]),
            ],
        );
        assert_eq!(csw(s).1, END | unit::STATUS_MODIFIER);
        // The alternate cylinder is outside normal access ([3990] Table
        // 164; D131): the seek is rejected, though the image has it.
        let (s, _) = run(
            &mut d,
            &[ccw(0x07, 0x1000, 0, 6)],
            &[(0x1000, &seek_arg(1113, 0))],
        );
        assert_eq!(csw(s).1, END | unit::UNIT_CHECK);
        let (_, mem) = run(&mut d, &[ccw(0x04, 0x2000, 0, 32)], &[]);
        let b = bytes(&mem, 0x2000, 8);
        assert_eq!((b[0], b[7]), (COMMAND_REJECT, message::INVALID_ARGUMENT));
        // 32 sense bytes; Sense ID.
        let (s, _) = run(&mut d, &[ccw(0x04, 0x2000, 0, 32)], &[]);
        assert_eq!(csw(s).2, 0);
        // Sense ID of a 3990 model 2, synchronous ([3990] Table 34): twelve
        // bytes, the CIW of Read Configuration Data last (D144 step 2).
        let (s, mem) = run(&mut d, &[ccw(0xE4, 0x2000, 0, 12)], &[]);
        assert_eq!(csw(s), (0x108, END, 0));
        assert_eq!(
            bytes(&mem, 0x2000, 12),
            [
                0xFF, 0x39, 0x90, 0xC2, 0x33, 0x90, 0x02, 0x00, 0x40, 0xFA, 0x01, 0x00
            ]
        );
        // The 3380 on the 3990: its Sense ID with the 3990's bytes.
        assert_eq!(
            on_3990(IBM_3380).sense_id.unwrap(),
            [0xFF, 0x39, 0x90, 0xC2, 0x33, 0x80, 0x02]
        );
    }

    /// The bytes of a column of [3990] Appendix A, as the table prints
    /// them from byte 0 on (hexadecimal, blanks between fields).
    fn column(text: &str) -> Vec<u8> {
        let digits: String = text.split_whitespace().collect();
        let mut b: Vec<u8> = (0..digits.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&digits[i..i + 2], 16).unwrap())
            .collect();
        b.resize(64, 0);
        b
    }

    /// The 3390's track and the 3380's on the 3990, empty, on cylinder 0.
    fn on_the_3990(g: Geometry) -> Drive {
        let (heads, track_size) = match g.image_type {
            0x90 => (15, 56832),
            _ => (15, 47616),
        };
        let header = Header {
            heads,
            track_size,
            device_type: g.image_type,
            serial: *b"000000000007",
        };
        let image = CkdImage::create(Cursor::new(Vec::new()), header, 3).unwrap();
        Dasd::new(image, g, 0).unwrap()
    }

    /// Read Device Characteristics ([3990] 4.6.12; D130): the 64 bytes of
    /// Table 162 (the 3390-1) and Table 159 (the 3380 A) for a 3990 model
    /// 2, synchronous; channel end and device end; incorrect length by the
    /// count; the orientation reset; rejected off the 3990.
    #[test]
    fn read_device_characteristics() {
        // Table 162, column 3390-1, byte 2 "Mod 1 and 2 sync", bytes 6-9
        // and 42 "Model 2", bytes 43 and 47 "Model 1 & 2 sync".
        let the_3390 = column(
            "3990 C2 3390 02 D0000002 20 26 0459 000F E0 00E5A2 0594 02 22 1309 0674 \
             0459 000F 045B 000F 0481 001E 26 26 05 00 DFEE 00 00 06 7708",
        );
        // Table 159, column 3380A, the same rows.
        let the_3380 = column(
            "3990 C2 3380 02 50000003 20 0E 0375 000F DE 00BB60 0440 01 20 01EC 00EC \
             0375 000F 0376 000F FFFD 000F 14 0E 05 00 BB74 00 00 00 5007",
        );
        for (g, table) in [(IBM_3390, the_3390), (on_3990(IBM_3380), the_3380)] {
            let mut d = on_the_3990(g);
            let (s, mem) = run(&mut d, &[ccw(0x64, 0x2000, 0, 64)], &[]);
            let s = match s {
                Start::Completed(c) => c,
                other => panic!("{other:?}"),
            };
            assert_eq!((s.unit, s.channel, s.count), (END, 0, 0), "{}", g.name);
            assert_eq!(bytes(&mem, 0x2000, 64), table, "{}", g.name);
            // Sense ID bytes 1-6 are RDC bytes 0-5 (4.10.2).
            assert_eq!(g.sense_id.unwrap()[1..7], table[0..6], "{}", g.name);
            // A shorter count: incorrect length, or none with SLI.
            for (flags, channel) in [(0, channel::INCORRECT_LENGTH), (SLI, 0)] {
                let (s, mem) = run(&mut d, &[ccw(0x64, 0x2000, flags, 16)], &[]);
                assert_eq!(csw(s).2, channel, "{}", g.name);
                assert_eq!(bytes(&mem, 0x2000, 17)[..16], table[..16]);
                assert_eq!(mem.read_u8(0x2010).unwrap(), 0);
            }
        }

        // The orientation is reset: between a search of R0 and Read Data,
        // RDC does what a No-op does (Read Data takes R1's data), where
        // without either Read Data takes R0's.
        let mut d = on_the_3990(IBM_3390);
        let seek = seek_arg(0, 1);
        let r1 = [0, 0, 0, 1, 1, 0, 0, 4, b'D', b'A', b'T', b'A'];
        let (s, _) = run(
            &mut d,
            &[
                ccw(0x07, 0x1000, CC, 6),
                ccw(0x31, 0x1008, CC, 5),
                ccw(0x08, 0x108, 0, 0),
                ccw(0x1D, 0x1100, 0, 12),
            ],
            &[(0x1000, &seek), (0x1008, &[0, 0, 0, 1, 0]), (0x1100, &r1)],
        );
        assert_eq!(csw(s).1, END);
        let between = |d: &mut Drive, command: Option<u8>| {
            let mut ccws = vec![
                ccw(0x07, 0x1000, CC, 6),
                ccw(0x31, 0x1008, CC, 5),
                ccw(0x08, 0x108, 0, 0),
            ];
            if let Some(c) = command {
                ccws.push(ccw(c, 0x2000, CC | SLI, 64));
            }
            ccws.push(ccw(0x06, 0x3000, SLI, 8));
            let (s, mem) = run(d, &ccws, &[(0x1000, &seek), (0x1008, &[0, 0, 0, 1, 0])]);
            (csw(s).1, bytes(&mem, 0x3000, 8))
        };
        assert_eq!(between(&mut d, None), (END, vec![0; 8]));
        let no_op = between(&mut d, Some(0x03));
        assert_eq!(no_op, (END, b"DATA\0\0\0\0".to_vec()));
        assert_eq!(between(&mut d, Some(0x64)), no_op);

        // Not on the 3830, the 3880 or the 2314: command reject.
        for g in [IBM_3330, IBM_3350, IBM_3380, IBM_2314] {
            assert_eq!(g.characteristics, None, "{}", g.name);
        }
        let mut d = drive_3350();
        let (s, _) = run(&mut d, &[ccw(0x64, 0x2000, 0, 64)], &[]);
        assert!(matches!(
            s,
            Start::Rejected {
                unit: unit::UNIT_CHECK,
                ..
            }
        ));
        let sense = sense(&mut d);
        assert_eq!(
            (sense[0], sense[7]),
            (COMMAND_REJECT, message::INVALID_COMMAND)
        );
    }

    /// The bytes of Read Device Characteristics agree with the geometry
    /// Ferrite uses: cylinders, heads, sectors, the track length and the
    /// capacity formula, each record's space by the manual's formula X'01'
    /// or X'02' from the factors in the bytes ([3990] 4.6.12.1).
    #[test]
    fn characteristics_agree_with_the_geometry() {
        for m in MODELS_3380.iter().chain(&MODELS_3390) {
            let g = m.geometry;
            let c = g.characteristics.unwrap();
            let half = |i: usize| u32::from(u16::from_be_bytes([c[i], c[i + 1]]));
            let f1 = u32::from(c[23]);
            // A full image: the primary and the alternate cylinders; normal
            // access through the alternates on the 3380 (Table 161), the
            // primary cylinders only on the 3390 (Table 164; D131).
            assert_eq!(half(28), half(12), "{}", g.name);
            assert_eq!(
                half(12) + half(30) / half(14),
                u32::from(g.cylinders),
                "{}",
                g.name
            );
            let normal = if g.image_type == 0x90 {
                half(12)
            } else {
                u32::from(g.cylinders)
            };
            assert_eq!(u32::from(g.normal), normal, "{}", g.name);
            // The span: through the last alternate, diagnostic or
            // device-support cylinder.
            let end = |at: usize| half(at) + half(at + 2).div_ceil(15);
            let mut span = end(28).max(end(32));
            if half(36) != 0xFFFD {
                span = span.max(end(36));
            }
            assert_eq!(u32::from(m.span), span, "{}", g.name);
            // Sense ID bytes 1-6 are RDC bytes 0-5 (4.10.2).
            assert_eq!(g.sense_id.unwrap()[1..7], c[0..6], "{}", g.name);
            assert_eq!(half(14), u32::from(g.heads));
            assert_eq!(c[16], g.sectors);
            let track = u32::from_be_bytes([0, c[17], c[18], c[19]]);
            assert_eq!(track, g.capacity * f1, "{}", g.name);
            // The space of a record by the manual's formula, in bytes.
            let space = |kl: u32, dl: u32| -> u32 {
                let up = |n: u32| n.div_ceil(f1) * f1;
                match c[22] {
                    0x01 => {
                        let fl2 = if kl == 0 { 0 } else { up(half(26) + kl) };
                        up(half(24) + dl) + fl2
                    }
                    0x02 => {
                        let (f2, f3, f4, f5, f6) = (
                            u32::from(c[24]),
                            u32::from(c[25]),
                            u32::from(c[26]),
                            u32::from(c[27]),
                            u32::from(c[48]),
                        );
                        let fl =
                            |f: u32, l: u32| up(f1 * f + l + f6 + f4 * (l + f6).div_ceil(f5 * 2));
                        let fl2 = if kl == 0 { 0 } else { fl(f3, kl) };
                        fl(f2, dl) + fl2
                    }
                    other => panic!("formula {other:02X}"),
                }
            };
            for kl in [0, 1, 8, 44, 255] {
                for dl in (0..=60_000).step_by(37).chain([56_664, 47_476]) {
                    assert_eq!(g.room(kl, dl) * f1, space(kl, dl), "{} {kl} {dl}", g.name);
                }
            }
            // The largest R1 fills the track (Table 163, 160).
            let max_r1 = if g.image_type == 0x90 { 56_664 } else { 47_476 };
            assert!(space(0, max_r1) <= track && space(0, max_r1 + 1) > track);
        }
    }

    /// Every model's Read Device Characteristics against its column of
    /// [3990] Table 159 or 162 as printed (D131), and Sense ID byte 6 by
    /// Table 34; the command on a drive of each model.
    #[test]
    fn the_models_characteristics() {
        let columns = [
            (
                IBM_3380_D,
                "3990 C2 3380 06 50000003 20 0E 0375 000F DE 00BB60 0440 01 20 01EC 00EC \
                          0375 000F 0376 000F FFFD 000F 1C 1E 05 00 BB74 00 00 00 5007",
                0x06,
            ),
            (
                IBM_3380_E,
                "3990 C2 3380 0A 50000003 20 0E 06EA 000F DE 00BB60 0440 01 20 01EC 00EC \
                          06EA 000F 06EB 000F 06F4 001E 1B 2E 05 00 BB74 00 00 00 5007",
                0x0A,
            ),
            (
                IBM_3380_J,
                "3990 C2 3380 16 D0000003 20 0E 0375 000F DE 00BB60 0440 01 20 01EC 00EC \
                          0375 000F 0376 000F FFFD 000F 21 21 05 00 BB74 00 00 00 5007",
                0x16,
            ),
            (
                IBM_3380_K,
                "3990 C2 3380 1E D0000003 20 0E 0A5F 000F DE 00BB60 0440 01 20 01EC 00EC \
                          0A5F 000F 0A62 000F 0A6B 002D 23 23 05 00 BB74 00 00 00 5007",
                0x1E,
            ),
            (
                IBM_3390_2,
                "3990 C2 3390 06 D0000002 20 27 08B2 000F E0 00E5A2 0594 02 22 1309 0674 \
                          08B2 000F 08B4 000F 08D9 001E 27 27 05 00 DFEE 00 00 06 7708",
                0x06,
            ),
            (
                IBM_3390_3,
                "3990 C2 3390 0A D0000002 20 24 0D0B 000F E0 00E5A2 0594 02 22 1309 0674 \
                          0D0B 000F 0D0D 000F 0D19 001E 24 24 05 00 DFEE 00 00 06 7708",
                0x0A,
            ),
            (
                IBM_3390_9,
                "3990 C2 3390 0C D0000002 20 32 2721 000F E0 00E5A2 0594 02 22 1309 0674 \
                          2721 002D 2727 00B4 274B 005A 32 32 05 00 DFEE 00 00 06 7708",
                0x0C,
            ),
        ];
        for (g, table, model) in columns {
            let table = column(table);
            assert_eq!(g.characteristics.unwrap().to_vec(), table, "{}", g.name);
            assert_eq!(g.sense_id.unwrap()[6], model, "{}", g.name);
            let mut d = on_the_3990(g);
            let (s, mem) = run(&mut d, &[ccw(0x64, 0x2000, 0, 64)], &[]);
            assert_eq!(csw(s).1, END, "{}", g.name);
            assert_eq!(bytes(&mem, 0x2000, 64), table, "{}", g.name);
            let (s, mem) = run(&mut d, &[ccw(0xE4, 0x2000, 0, 12)], &[]);
            assert_eq!(csw(s), (0x108, END, 0), "{}", g.name);
            assert_eq!(bytes(&mem, 0x2000, 7), g.sense_id.unwrap(), "{}", g.name);
            assert_eq!(
                bytes(&mem, 0x2000, 12)[7..],
                [0x00, 0x40, 0xFA, 0x01, 0x00],
                "{}",
                g.name
            );
        }
        // The A and the model 1 as D130 has them; the A on the 3880 keeps
        // its Sense ID of the 3880 model 3.
        assert_eq!(MODELS_3380[0].geometry.sense_id.unwrap()[6], 0x02);
        assert_eq!(MODELS_3390[0].geometry.sense_id.unwrap()[6], 0x02);
        assert_eq!(
            IBM_3380.sense_id.unwrap(),
            [0xFF, 0x38, 0x80, 0x03, 0x33, 0x80, 0x02]
        );
    }

    /// The 3380 on a 3880 model 3 with its attachments (D203): Read Device
    /// Characteristics against Fig. 4-4's columns as printed ([3880] pp.
    /// 4-69 to 4-71), Sense ID by Fig. 4-3, the models each attachment
    /// carries, and Set File Mask's authorization modes with feature 3005
    /// (Fig. 4-2).
    #[test]
    fn the_3380_on_the_3880() {
        // Fig. 4-4, the columns AA4/B04, AD4/BD4, AJ4/BJ4, AE4/BE4 and
        // AK4/BK4 with the 3380 Extended Attachment, bytes 0-45; feature
        // 3005 has byte 2 X'05', byte 42 X'09' and bytes 44-45 X'BB74'.
        // Byte 5 of the J and K is X'16' and X'1E' as printed here, and
        // Sense ID byte 6 follows it (model choice: Fig. 4-3's note 5
        // prints X'12' and X'1A').
        let columns = [
            (
                "A",
                "3880 03 3380 02 00000000 20 0E 0375 000F DE 00BB60 0440 01 20 01EC 00EC \
                 0375 000F 0376 000F FFFD 000F 14 0E 00 00 0000",
            ),
            (
                "D",
                "3880 03 3380 06 00000000 20 0E 0375 000F DE 00BB60 0440 01 20 01EC 00EC \
                 0375 000F 0376 000F FFFD 000F 1C 1E 00 00 0000",
            ),
            (
                "J",
                "3880 03 3380 16 80000000 20 0E 0375 000F DE 00BB60 0440 01 20 01EC 00EC \
                 0375 000F 0376 000F FFFD 000F 21 21 00 00 0000",
            ),
            (
                "E",
                "3880 03 3380 0A 00000000 20 0E 06EA 000F DE 00BB60 0440 01 20 01EC 00EC \
                 06EA 000F 06EB 000F 06F4 001E 1B 2E 00 00 0000",
            ),
            (
                "K",
                "3880 03 3380 1E 80000000 20 0E 0A5F 000F DE 00BB60 0440 01 20 01EC 00EC \
                 0A5F 000F 0A62 000F 0A6B 002D 23 23 00 00 0000",
            ),
        ];
        let model = |id: &str| MODELS_3380.iter().find(|m| m.id == id).unwrap();
        // A drive of the model's span, compressed: the empty tracks take
        // no space.
        let drive = |m: &Model, attachment: Attachment3380| -> Drive {
            let header = Header {
                heads: 15,
                track_size: 47616,
                device_type: 0x80,
                serial: *b"000000000008",
            };
            let image = CkdImage::create_compressed(
                Cursor::new(Vec::new()),
                header,
                u32::from(m.span),
                ferrite_media::ckd::Format::Compressed,
                ferrite_media::ckd::Compression::None,
            )
            .unwrap();
            Dasd::new(image, on_3880_3380(m, attachment).unwrap(), 0).unwrap()
        };
        for (id, text) in columns {
            let extended = column(text);
            let mut f3005 = extended.clone();
            f3005[2] = 0x05;
            f3005[42] = 0x09;
            f3005[44..46].copy_from_slice(&[0xBB, 0x74]);
            let mut attachments = vec![(Attachment3380::Feature3005, f3005)];
            if matches!(id, "A" | "D" | "E") {
                attachments.push((Attachment3380::Extended, extended));
            }
            for (attachment, table) in attachments {
                if id == "A" && attachment == Attachment3380::Feature3005 {
                    continue;
                }
                let m = model(id);
                let g = on_3880_3380(m, attachment).unwrap();
                assert_eq!(g.control, StorageControl::S3880, "{id} {attachment:?}");
                assert_eq!(
                    g.characteristics.unwrap().to_vec(),
                    table,
                    "{id} {attachment:?}"
                );
                let mut d = drive(m, attachment);
                let (s, mem) = run(&mut d, &[ccw(0x64, 0x2000, 0, 64)], &[]);
                assert_eq!(csw(s), (0x108, END, 0), "{id} {attachment:?}");
                assert_eq!(bytes(&mem, 0x2000, 64), table, "{id} {attachment:?}");
                // Sense ID: X'FF' and RDC bytes 0-5 (Fig. 4-3).
                let (s, mem) = run(&mut d, &[ccw(0xE4, 0x2000, 0, 7)], &[]);
                assert_eq!(csw(s), (0x108, END, 0), "{id} {attachment:?}");
                assert_eq!(bytes(&mem, 0x2000, 1), [0xFF], "{id} {attachment:?}");
                assert_eq!(bytes(&mem, 0x2001, 6), table[..6], "{id} {attachment:?}");
            }
        }
        // The 3380 Attachment: the A as before, its other models refused;
        // the Extended Attachment without the J and K; feature 3005
        // without the A (model choice).
        let base = on_3880_3380(model("A"), Attachment3380::Base).unwrap();
        assert_eq!(base.sense_id, IBM_3380.sense_id);
        assert_eq!(base.characteristics, None);
        assert_eq!(base.cylinders, IBM_3380.cylinders);
        for (attachment, refused) in [
            (Attachment3380::Base, &["D", "J", "E", "K"][..]),
            (Attachment3380::Extended, &["J", "K"]),
            (Attachment3380::Feature3005, &["A"]),
        ] {
            for id in refused {
                assert!(
                    on_3880_3380(model(id), attachment).is_err(),
                    "{id} {attachment:?}"
                );
            }
        }

        // Set File Mask's bits 5 and 6 with feature 3005: '00' normal
        // access through the alternate cylinder, '01' and '11' every
        // cylinder, '10' the D's and E's diagnostic and device-support
        // cylinders, the J's and K's diagnostic (CE) cylinder only. A seek
        // the mode does not permit: unit check, as a seek beyond the
        // normal cylinders.
        let seeks = |d: &mut Drive, mask: u8, c: u16| {
            let (s, _) = run(
                d,
                &[ccw(0x1F, 0x1000, CC, 1), ccw(0x07, 0x1008, 0, 6)],
                &[(0x1000, &[mask]), (0x1008, &seek_arg(c, 0))],
            );
            csw(s).1 & unit::UNIT_CHECK == 0
        };
        for (id, reached, refused) in [
            (
                "D",
                &[(0x00, 885), (0x02, 886), (0x06, 886), (0x04, 886)][..],
                &[(0x00, 886), (0x04, 0), (0x04, 885)][..],
            ),
            (
                "E",
                &[
                    (0x00, 1770),
                    (0x02, 1781),
                    (0x04, 1771),
                    (0x04, 1780),
                    (0x04, 1781),
                ],
                &[(0x00, 1771), (0x04, 0), (0x04, 1772)],
            ),
            (
                "J",
                &[(0x00, 885), (0x02, 886), (0x04, 886)],
                &[(0x00, 886), (0x04, 0)],
            ),
            (
                "K",
                &[(0x00, 2655), (0x06, 2669), (0x04, 2658)],
                &[(0x00, 2656), (0x04, 0), (0x04, 2667)],
            ),
        ] {
            let mut d = drive(model(id), Attachment3380::Feature3005);
            for &(mask, c) in reached {
                assert!(seeks(&mut d, mask, c), "{id} {mask:02X} {c}");
            }
            for &(mask, c) in refused {
                assert!(!seeks(&mut d, mask, c), "{id} {mask:02X} {c}");
            }
            // Bit 2 is still reserved.
            let (s, _) = run(&mut d, &[ccw(0x1F, 0x1000, 0, 1)], &[(0x1000, &[0x20])]);
            assert_eq!(csw(s).1 & unit::UNIT_CHECK, unit::UNIT_CHECK, "{id}");
            // A track sought before a diagnostic mask: the D and E transfer
            // its data (note 1, read for both: only the seeks are
            // restricted; model choice), the J and K do not, "regardless of
            // whether the seek precedes or follows the Set File Mask": file
            // protected (model choice). The CE cylinder reads.
            assert!(seeks(&mut d, 0x00, 0), "{id}");
            let (s, _) = run(
                &mut d,
                &[ccw(0x1F, 0x1000, CC, 1), ccw(0x1A, 0x2000, 0, 5)],
                &[(0x1000, &[0x04])],
            );
            if matches!(id, "J" | "K") {
                assert_eq!(csw(s).1 & unit::UNIT_CHECK, unit::UNIT_CHECK, "{id}");
                assert_eq!(sense(&mut d)[1] & FILE_PROTECTED, FILE_PROTECTED, "{id}");
            } else {
                assert_eq!(csw(s).1, END, "{id}");
            }
            let ce = u16::from_be_bytes(
                model(id).geometry.characteristics.unwrap()[32..34]
                    .try_into()
                    .unwrap(),
            );
            let (s, _) = run(
                &mut d,
                &[
                    ccw(0x1F, 0x1000, CC, 1),
                    ccw(0x07, 0x1008, CC, 6),
                    ccw(0x1A, 0x2000, 0, 5),
                ],
                &[(0x1000, &[0x04]), (0x1008, &seek_arg(ce, 0))],
            );
            assert_eq!(csw(s).1, END, "{id}");
        }
        // Without feature 3005, bit 6 is rejected as before (D131; H212:
        // Hercules accepts it); bit 5 reaches the CE cylinder (D204).
        let mut d = drive(model("D"), Attachment3380::Extended);
        let (s, _) = run(&mut d, &[ccw(0x1F, 0x1000, 0, 1)], &[(0x1000, &[0x02])]);
        assert_eq!(csw(s).1 & unit::UNIT_CHECK, unit::UNIT_CHECK);
        assert!(!seeks(&mut d, 0x00, 886));
        assert!(seeks(&mut d, 0x04, 886));
    }

    /// Read Special Home Address and Write Special Home Address on the
    /// 3375 and the 3380 on the 3880, and Set File Mask's bit 5 (D204;
    /// [3880] pp. 4-6, 4-48, 4-74, 4-75, Fig. 4-2; the message tables pp.
    /// 11-9, 12-11, 12-12).
    #[test]
    fn special_home_address() {
        // A compressed image of `cylinders` for `g`: empty tracks take no
        // space.
        let drive = |g: Geometry, cylinders: u32| -> Drive {
            let (heads, track_size) = match g.image_type {
                0x40 => (12, 8704),
                0x50 => (30, 19456),
                0x75 => (12, 35840),
                _ => (15, 47616),
            };
            let header = Header {
                heads,
                track_size,
                device_type: g.image_type,
                serial: *b"000000000009",
            };
            let image = CkdImage::create_compressed(
                Cursor::new(Vec::new()),
                header,
                cylinders,
                ferrite_media::ckd::Format::Compressed,
                ferrite_media::ckd::Compression::None,
            )
            .unwrap();
            Dasd::new(image, g, 0).unwrap()
        };
        let model = |id: &str| MODELS_3380.iter().find(|m| m.id == id).unwrap();
        let attached =
            |id: &str, attachment: Attachment3380| on_3880_3380(model(id), attachment).unwrap();
        let a = attached("A", Attachment3380::Base);
        let d_extended = attached("D", Attachment3380::Extended);
        let e_extended = attached("E", Attachment3380::Extended);
        let d_3005 = attached("D", Attachment3380::Feature3005);
        let k_3005 = attached("K", Attachment3380::Feature3005);
        /// A chain of Set File Mask `mask` (none: no Set File Mask), Seek
        /// to `cylinder`, head 1, and `ccws` after them (the last without
        /// command chaining).
        fn chain(
            d: &mut Drive,
            mask: Option<u8>,
            cylinder: u16,
            ccws: &[[u8; 8]],
            data: &[(u64, &[u8])],
        ) -> (Start, MainStorage) {
            let mut program = Vec::new();
            if mask.is_some() {
                program.push(ccw(0x1F, 0x1000, CC, 1));
            }
            let flags = if ccws.is_empty() { 0 } else { CC };
            program.push(ccw(0x07, 0x1008, flags, 6));
            program.extend_from_slice(ccws);
            let seek = seek_arg(cylinder, 1);
            let byte = [mask.unwrap_or(0)];
            let mut all: Vec<(u64, &[u8])> = vec![(0x1008, &seek)];
            if mask.is_some() {
                all.push((0x1000, &byte));
            }
            all.extend_from_slice(data);
            run(d, &program, &all)
        }

        // Read Special Home Address: the area of p. 4-75, zero but the
        // cylinder and head (model choice), 27 bytes on the 3375 and 28 on
        // the 3380; Hercules gives the same.
        for (name, g, cylinders, length, mask, cylinder) in [
            ("3375", IBM_3375, 962, 27, 0x04, 0),
            ("3380 A", a, 887, 28, 0x04, 0),
            ("3380 D extended", d_extended, 887, 28, 0x04, 0),
            ("3380 E extended", e_extended, 1782, 28, 0x04, 1771),
            // Feature 3005: any authorization but normal (model choice);
            // '10' on the D reaches its diagnostic cylinder only (D203).
            ("3380 D 3005 '01'", d_3005, 887, 28, 0x02, 0),
            ("3380 D 3005 '10'", d_3005, 887, 28, 0x04, 886),
            ("3380 D 3005 '11'", d_3005, 887, 28, 0x06, 5),
            ("3380 K 3005 '10'", k_3005, 2670, 28, 0x04, 2658),
        ] {
            let mut d = drive(g, cylinders);
            let read = [ccw(0x0A, 0x2000, CC, length), ccw(0x16, 0x3000, SLI, 8)];
            let (s, mem) = chain(&mut d, Some(mask), cylinder, &read, &[]);
            assert_eq!(csw(s), (0x120, END, 0), "{name}");
            let mut expected = vec![0u8; usize::from(length)];
            let at = usize::from(length) - 8;
            expected[at..at + 2].copy_from_slice(&cylinder.to_be_bytes());
            expected[at + 3] = 1;
            assert_eq!(bytes(&mem, 0x2000, usize::from(length)), expected, "{name}");
            // R0 follows the home address: the heads are after it.
            assert_eq!(
                bytes(&mem, 0x3000, 5),
                [expected[at], expected[at + 1], 0, 1, 0],
                "{name}"
            );
            // Without the permission (normal authorization): command
            // reject, message 5; Hercules gives the same.
            let (s, _) = chain(&mut d, Some(0x00), 0, &[ccw(0x0A, 0x2000, 0, length)], &[]);
            assert_eq!(csw(s).1, unit::UNIT_CHECK, "{name}");
            let b = sense(&mut d);
            assert_eq!((b[0], b[7]), (COMMAND_REJECT, 0x05), "{name}");
        }
        // A count of 28 on the 3375: incorrect length, the 27 bytes read.
        let mut d = drive(IBM_3375, 962);
        let (s, _) = chain(&mut d, Some(0x04), 0, &[ccw(0x0A, 0x2000, 0, 28)], &[]);
        assert_eq!(csw(s).2, channel::INCORRECT_LENGTH);
        // Feature 3005: a Seek, Seek Cylinder, Read IPL or Recalibrate
        // earlier in the chain, not necessarily just before (model choice);
        // without one, message 2.
        let mut d = drive(d_3005, 887);
        let (s, _) = run(
            &mut d,
            &[ccw(0x1F, 0x1000, CC, 1), ccw(0x0A, 0x2000, 0, 28)],
            &[(0x1000, &[0x02])],
        );
        assert_eq!(csw(s).1, unit::UNIT_CHECK);
        assert_eq!(sense(&mut d)[7], message::INVALID_SEQUENCE);
        let (s, _) = run(
            &mut d,
            &[
                ccw(0x07, 0x1008, CC, 6),
                ccw(0x1F, 0x1000, CC, 1),
                ccw(0x0A, 0x2000, 0, 28),
            ],
            &[(0x1000, &[0x02]), (0x1008, &seek_arg(0, 1))],
        );
        assert_eq!(csw(s).1, END);
        // Without feature 3005 no seek is needed.
        let mut d = drive(a, 887);
        let (s, _) = run(
            &mut d,
            &[ccw(0x1F, 0x1000, CC, 1), ccw(0x0A, 0x2000, 0, 28)],
            &[(0x1000, &[0x04])],
        );
        assert_eq!(csw(s).1, END);
        // Not on the 3350, nor on the 3380 on the 3990: invalid command.
        for (g, cylinders) in [(IBM_3350, 560), (on_3990(IBM_3380), 887)] {
            let mut d = drive(g, cylinders);
            for code in [0x0A, 0x09] {
                let (s, _) = chain(&mut d, Some(0xC0), 0, &[ccw(code, 0x2000, 0, 28)], &[]);
                assert_eq!(csw(s).1, unit::UNIT_CHECK, "{} {code:02X}", g.name);
                let b = sense(&mut d);
                assert_eq!(
                    (b[0], b[7]),
                    (COMMAND_REJECT, message::INVALID_COMMAND),
                    "{}",
                    g.name
                );
            }
        }

        // Write Special Home Address (H211: Hercules rejects it as an
        // invalid command): the area with zero skip control, segment
        // number and physical address and the track's own cylinder and
        // head (model choice), else message 4 and nothing written.
        let area = |length: usize, cylinder: u16, head: u16| {
            let mut b = vec![0u8; length];
            let at = length - 8;
            b[at..at + 2].copy_from_slice(&cylinder.to_be_bytes());
            b[at + 2..at + 4].copy_from_slice(&head.to_be_bytes());
            // The flag's bits 0-5 are reset by the storage director.
            b[at - 1] = 0xFC;
            b
        };
        let r0 = [0u8, 0, 0, 1, 0, 0, 0, 8, 1, 2, 3, 4, 5, 6, 7, 8];
        for (name, g, cylinders, length, mask) in [
            ("3375", IBM_3375, 962, 27u16, 0xC4),
            ("3380 A", a, 887, 28, 0xC4),
            ("3380 D 3005", d_3005, 887, 28, 0xC2),
        ] {
            let mut d = drive(g, cylinders);
            let count = length;
            let length = usize::from(length);
            let good = area(length, 0, 1);
            // Read R0 of track 0/1: still there?
            let r0_there = |d: &mut Drive| {
                let (s, _) = chain(d, None, 0, &[ccw(0x16, 0x3000, SLI, 8)], &[]);
                csw(s).1 == END
            };
            // Without the diagnostic permission: message 5 in initial status.
            let (s, _) = chain(
                &mut d,
                Some(mask & 0xC0),
                0,
                &[ccw(0x09, 0x1100, 0, count)],
                &[(0x1100, &good)],
            );
            assert_eq!(csw(s).1, unit::UNIT_CHECK, "{name}");
            assert_eq!(sense(&mut d)[7], 0x05, "{name}");
            // Without write mask '11': a write the file mask inhibits,
            // command reject alone (D143).
            let (s, _) = chain(
                &mut d,
                Some(mask & 0x3F),
                0,
                &[ccw(0x09, 0x1100, 0, count)],
                &[(0x1100, &good)],
            );
            assert_eq!(csw(s).1, unit::UNIT_CHECK, "{name}");
            let b = sense(&mut d);
            assert_eq!((b[0], b[7]), (COMMAND_REJECT, message::NONE), "{name}");
            // Invalid values: message 4 in ending status, nothing written.
            let mut skip = good.clone();
            skip[3] = 0x40;
            let mut physical = good.clone();
            physical[length - 10] = 1;
            for (what, bad) in [
                ("skip control", skip),
                ("physical address", physical),
                ("cylinder", area(length, 1, 1)),
                ("head", area(length, 0, 2)),
            ] {
                let (s, _) = chain(
                    &mut d,
                    Some(mask),
                    0,
                    &[ccw(0x09, 0x1100, 0, count)],
                    &[(0x1100, &bad)],
                );
                assert_eq!(csw(s).1, END | unit::UNIT_CHECK, "{name} {what}");
                assert_eq!(sense(&mut d)[7], message::INVALID_ARGUMENT, "{name} {what}");
                assert!(r0_there(&mut d), "{name} {what}");
            }
            // A short count: message 3.
            let (s, _) = chain(
                &mut d,
                Some(mask),
                0,
                &[ccw(0x09, 0x1100, SLI, count - 1)],
                &[(0x1100, &good)],
            );
            assert_eq!(csw(s).1, END | unit::UNIT_CHECK, "{name}");
            assert_eq!(sense(&mut d)[7], message::COUNT_TOO_SHORT, "{name}");
            // Valid: the track is erased, its home address kept.
            let (s, _) = chain(
                &mut d,
                Some(mask),
                0,
                &[ccw(0x09, 0x1100, 0, count)],
                &[(0x1100, &good)],
            );
            assert_eq!(csw(s).1, END, "{name}");
            // Read R0 finds none: no record found.
            assert!(!r0_there(&mut d), "{name}");
            assert_eq!(sense(&mut d)[1], NO_RECORD_FOUND, "{name}");
            let (s, mem) = chain(&mut d, None, 0, &[ccw(0x1A, 0x3000, 0, 5)], &[]);
            assert_eq!(csw(s).1, END, "{name}");
            assert_eq!(bytes(&mem, 0x3000, 5), [0, 0, 0, 0, 1], "{name}");
            // Write R0 chained from it formats the track on.
            let (s, _) = chain(
                &mut d,
                Some(mask),
                0,
                &[ccw(0x09, 0x1100, CC, count), ccw(0x15, 0x1200, 0, 16)],
                &[(0x1100, &good), (0x1200, &r0)],
            );
            assert_eq!(csw(s).1, END, "{name}");
            assert!(r0_there(&mut d), "{name}");
            // Any other command chained from it finds the heads at the
            // index point: Read Home Address multitrack reads this track's
            // address, with no index point to pass to the next track.
            let (s, mem) = chain(
                &mut d,
                Some(mask),
                0,
                &[ccw(0x09, 0x1100, CC, count), ccw(0x9A, 0x3000, 0, 5)],
                &[(0x1100, &good)],
            );
            assert_eq!(csw(s).1, END, "{name}");
            assert_eq!(bytes(&mem, 0x3000, 5), [0, 0, 0, 0, 1], "{name}");
            // The flag's bits 6-7 are kept (D199 Q1): Read Home Address
            // and Read Special Home Address give them back.
            let mut flagged = good.clone();
            flagged[length - 9] = 0xFE;
            let (s, _) = chain(
                &mut d,
                Some(mask),
                0,
                &[ccw(0x09, 0x1100, 0, count)],
                &[(0x1100, &flagged)],
            );
            assert_eq!(csw(s).1, END, "{name}");
            let (s, mem) = chain(&mut d, None, 0, &[ccw(0x1A, 0x3000, 0, 5)], &[]);
            assert_eq!(csw(s).1, END, "{name}");
            assert_eq!(bytes(&mem, 0x3000, 5), [0x02, 0, 0, 0, 1], "{name}");
            let (s, mem) = chain(&mut d, Some(mask), 0, &[ccw(0x0A, 0x3000, 0, count)], &[]);
            assert_eq!(csw(s).1, END, "{name}");
            let mut expected = area(length, 0, 1);
            expected[length - 9] = 0x02;
            assert_eq!(bytes(&mem, 0x3000, length), expected, "{name}");
        }

        // Bit 5 without feature 3005: seeks to the CE and SA cylinders by
        // p. 4-6's chart, those the image lacks the tracks file's (D219);
        // a cylinder beyond the image off the chart is rejected as any
        // seek beyond the image, command reject and message 4.
        let seeks = |d: &mut Drive, mask: u8, c: u16| {
            let (s, _) = chain(d, Some(mask), c, &[], &[]);
            csw(s).1 & unit::UNIT_CHECK == 0
        };
        for (name, g, cylinders, reached, refused) in [
            (
                "3340-35",
                on_3880(IBM_3340_35),
                351,
                &[348, 349, 350][..],
                &[351][..],
            ),
            (
                "3340-70",
                on_3880(IBM_3340_70),
                701,
                &[697, 698, 699, 700],
                &[],
            ),
            (
                "3350",
                IBM_3350,
                560,
                &[559, 1024, 1025],
                &[560, 1023, 1026],
            ),
            ("3375", IBM_3375, 962, &[959, 960, 961], &[962]),
            (
                "3380 A",
                a,
                887,
                &[885, 886, 0xFFFD],
                &[887, 0xFFFC, 0xFFFE],
            ),
            (
                "3380 E extended",
                e_extended,
                1782,
                &[1770, 1771, 1780, 1781],
                &[1772, 1779],
            ),
        ] {
            let mut d = drive(g, cylinders);
            for &c in reached {
                assert!(seeks(&mut d, 0x04, c), "{name} {c}");
            }
            for &c in refused {
                assert!(!seeks(&mut d, 0x04, c), "{name} {c}");
                let b = sense(&mut d);
                assert_eq!(
                    (b[0], b[7]),
                    (COMMAND_REJECT, message::INVALID_ARGUMENT),
                    "{name} {c}"
                );
            }
            // Without bit 5 only normal access: the last reached cylinder
            // of normal access, and not the first CE cylinder.
            let normal = reached[0];
            assert!(seeks(&mut d, 0x00, normal), "{name}");
            assert!(!seeks(&mut d, 0x00, normal + 1), "{name}");
        }
        // The 3340 on the 3830 model 2 keeps its rules (D132).
        let mut d = drive(IBM_3340_35, 351);
        assert!(!seeks(&mut d, 0x04, 349));
    }

    /// The model of an image (D131): by MODEL= or by its size, the
    /// smallest model whose span holds it; larger images refused.
    #[test]
    fn the_model_of_an_image() {
        let of = |models: &[Model], model: Option<&str>, cylinders: u32| {
            model_of(models, model, cylinders).map(|m| m.geometry.name)
        };
        for (cylinders, name) in [
            (3, "3380"),
            (885, "3380"),
            (886, "3380"),
            (887, "3380"),
            (888, "3380-E"),
            (1771, "3380-E"),
            (1772, "3380-E"),
            (1782, "3380-E"),
            (1783, "3380-K"),
            (2656, "3380-K"),
            (2658, "3380-K"),
            (2670, "3380-K"),
        ] {
            assert_eq!(of(&MODELS_3380, None, cylinders), Ok(name), "{cylinders}");
        }
        for (cylinders, name) in [
            (1113, "3390"),
            (1114, "3390"),
            (1155, "3390"),
            (1156, "3390-2"),
            (2047, "3390-2"),
            (2227, "3390-2"),
            (2267, "3390-2"),
            (2268, "3390-3"),
            (3340, "3390-3"),
            (3355, "3390-3"),
            (3356, "3390-9"),
            (10020, "3390-9"),
            (10065, "3390-9"),
        ] {
            assert_eq!(of(&MODELS_3390, None, cylinders), Ok(name), "{cylinders}");
        }
        let e = of(&MODELS_3380, None, 2671).unwrap_err();
        assert!(e.contains("larger than any 3380 model (2670)"), "{e}");
        let e = of(&MODELS_3390, None, 10066).unwrap_err();
        assert!(e.contains("larger than any 3390 model (10065)"), "{e}");
        // MODEL=: the D and the J only so; a smaller image is a smaller
        // volume of the model, a larger one is refused.
        assert_eq!(of(&MODELS_3380, Some("D"), 886), Ok("3380-D"));
        assert_eq!(of(&MODELS_3380, Some("j"), 886), Ok("3380-J"));
        assert_eq!(of(&MODELS_3380, Some("K"), 886), Ok("3380-K"));
        assert_eq!(of(&MODELS_3390, Some("9"), 1114), Ok("3390-9"));
        let e = of(&MODELS_3380, Some("D"), 1772).unwrap_err();
        assert!(e.contains("larger than a 3380-D (887)"), "{e}");
        let e = of(&MODELS_3390, Some("4"), 1114).unwrap_err();
        assert!(e.contains("3390 model \"4\": 1, 2, 3, 9"), "{e}");
        let e = of(&MODELS_3380, Some("B"), 886).unwrap_err();
        assert!(e.contains("3380 model \"B\": A, D, J, E, K"), "{e}");
    }

    /// Sense bytes 5, 6 and 29-31 on the 3990 after a unit check ([3990]
    /// 5.2.4, 5.2.5, 5.2.12; GA32-0274-05 4.2.1.12; D131): the cylinder's
    /// bits 2048 to 256 in byte 6 with the head, X'FF' for the 3390 model
    /// 9, and the cylinder and head in bytes 29-31 for every model. Without
    /// a unit check before it a Sense gives zeros there (D190 Q4).
    #[test]
    fn the_3990s_sense_of_large_cylinders() {
        for (g, cylinder, head, five_six, thirty) in [
            (IBM_3390_3, 3000u16, 7u16, [0xB8, 0xB7], [0x0B, 0xB8, 0x07]),
            (IBM_3380_K, 2654, 14, [0x5E, 0xAE], [0x0A, 0x5E, 0x0E]),
            (IBM_3390, 1112, 3, [0x58, 0x43], [0x04, 0x58, 0x03]),
            (IBM_3390_9, 9000, 12, [0xFF, 0xFF], [0x23, 0x28, 0x0C]),
        ] {
            let header = Header {
                heads: 15,
                track_size: if g.image_type == 0x90 { 56832 } else { 47616 },
                device_type: g.image_type,
                serial: *b"000000000008",
            };
            let image = CkdImage::create_compressed(
                Cursor::new(Vec::new()),
                header,
                u32::from(g.cylinders),
                ferrite_media::ckd::Format::Compressed,
                ferrite_media::ckd::Compression::None,
            )
            .unwrap();
            let mut d = Dasd::new(image, g, 0).unwrap();
            let (s, mem) = run(
                &mut d,
                &[ccw(0x07, 0x1000, CC, 6), ccw(0x04, 0x2000, 0, 32)],
                &[(0x1000, &seek_arg(cylinder, head))],
            );
            assert_eq!(csw(s).1, END, "{}", g.name);
            let b = bytes(&mem, 0x2000, 32);
            assert_eq!([b[5], b[6], b[29], b[30], b[31]], [0; 5], "{}", g.name);
            // A seek beyond the volume: rejected, the access mechanism
            // where it was.
            let (s, _) = run(
                &mut d,
                &[ccw(0x07, 0x1000, 0, 6)],
                &[(0x1000, &seek_arg(0xFFFF, 0))],
            );
            assert_eq!(csw(s).1, END | unit::UNIT_CHECK, "{}", g.name);
            let (s, mem) = run(&mut d, &[ccw(0x04, 0x2000, 0, 32)], &[]);
            assert_eq!(csw(s).1, END, "{}", g.name);
            let b = bytes(&mem, 0x2000, 32);
            assert_eq!([b[5], b[6]], five_six, "{}", g.name);
            assert_eq!([b[29], b[30], b[31]], thirty, "{}", g.name);
        }
    }

    /// The 3390's sectors by the manual's formula ([3990] 4.6.12.1;
    /// D130): Read Sector after each record gives
    /// `(C0 + 2·F7 + space of the records before it) / (F1·F8)` from the
    /// bytes of Table 162; and a search after Set Sector finds its record
    /// from every sector, a revolution later at worst, never not at all.
    #[test]
    fn the_3390s_sectors_by_the_manual() {
        let mut d = on_the_3990(IBM_3390);
        let c = IBM_3390.characteristics.unwrap();
        let (c0, f7, f1, f8) = (
            u32::from(u16::from_be_bytes([c[20], c[21]])),
            u32::from(c[49]),
            u32::from(c[23]),
            u32::from(c[50]),
        );
        // R1 to R8 on cylinder 0, head 3: keys and data of several lengths.
        let lengths: [(u8, u16); 8] = [
            (0, 4096),
            (8, 800),
            (0, 22),
            (44, 96),
            (0, 1),
            (12, 6000),
            (0, 3000),
            (4, 232),
        ];
        let seek = seek_arg(0, 3);
        let records: Vec<Vec<u8>> = lengths
            .iter()
            .zip(1u8..)
            .map(|(&(kl, dl), r)| {
                let [d0, d1] = dl.to_be_bytes();
                let mut v = vec![0, 0, 0, 3, r, kl, d0, d1];
                v.resize(8 + usize::from(kl) + usize::from(dl), r);
                v
            })
            .collect();
        let mut ccws = vec![
            ccw(0x07, 0x1000, CC, 6),
            ccw(0x31, 0x1008, CC, 5),
            ccw(0x08, 0x108, 0, 0),
        ];
        let mut data: Vec<(u64, &[u8])> = vec![(0x1000, &seek), (0x1008, &[0, 0, 0, 3, 0])];
        let mut at = 0x4000u32;
        for (k, r) in records.iter().enumerate() {
            let flags = if k + 1 == records.len() { 0 } else { CC };
            ccws.push(ccw(0x1D, at, flags, r.len() as u16));
            data.push((u64::from(at), r));
            at += r.len() as u32;
        }
        let (s, _) = run(&mut d, &ccws, &data);
        assert_eq!(csw(s).1, END);

        // The sectors by the manual, from the bytes of Table 162.
        let mut before = 0u32;
        let mut sectors = Vec::new();
        for &(kl, dl) in &lengths {
            sectors.push(((c0 + 2 * f7 + before) / (f1 * f8)) as u8);
            before += IBM_3390.room(u32::from(kl), u32::from(dl)) * f1;
        }
        assert_eq!(sectors[0], 6);
        for (r, &sector) in (1u8..).zip(&sectors) {
            let (s, mem) = run(
                &mut d,
                &[
                    ccw(0x07, 0x1000, CC, 6),
                    ccw(0x31, 0x1008, CC, 5),
                    ccw(0x08, 0x108, 0, 0),
                    ccw(0x22, 0x3000, 0, 1),
                ],
                &[(0x1000, &seek), (0x1008, &[0, 0, 0, 3, r])],
            );
            assert_eq!(csw(s).1, END);
            assert_eq!(mem.read_u8(0x3000).unwrap(), sector, "record {r}");
        }

        // Set Sector to any sector, then Search ID Equal and TIC back: the
        // record is found, and Read Data reads it.
        for r in 1..=records.len() as u8 {
            for sector in (0..224u16).chain([255]) {
                let (s, mem) = run(
                    &mut d,
                    &[
                        ccw(0x07, 0x1000, CC, 6),
                        ccw(0x23, 0x1010, CC, 1),
                        ccw(0x31, 0x1008, CC, 5),
                        ccw(0x08, 0x110, 0, 0),
                        ccw(0x06, 0x3100, SLI, 1),
                    ],
                    &[
                        (0x1000, &seek),
                        (0x1010, &[sector as u8]),
                        (0x1008, &[0, 0, 0, 3, r]),
                    ],
                );
                assert_eq!(csw(s).1, END, "record {r}, sector {sector}");
                assert_eq!(
                    mem.read_u8(0x3100).unwrap(),
                    r,
                    "record {r}, sector {sector}"
                );
            }
        }
    }

    /// A 3340 volume of `cylinders` cylinders with empty tracks, the data
    /// module by `g`.
    fn drive_3340(g: Geometry, cylinders: u16) -> Drive {
        let header = Header {
            heads: 12,
            track_size: 8704,
            device_type: 0x40,
            serial: *b"000000000009",
        };
        let image = CkdImage::create(Cursor::new(Vec::new()), header, cylinders).unwrap();
        Dasd::new(image, g, 2).unwrap()
    }

    /// The 3340's capacity formula against [1619] Figs. 7 and 9: the
    /// largest record of n equal records on a track, without and with a
    /// key, for every n of the charts (D132).
    #[test]
    fn the_3340s_capacity() {
        for g in [IBM_3340_35, IBM_3340_70] {
            for (c, key, ns) in [(167u32, 0u32, 1..=50u32), (242, 44, 1..=34)] {
                for n in ns {
                    // The chart's length: 8,535 / n - C (KL + DL with a key),
                    // with a byte of data at least: the charts are of data
                    // records, not of end-of-file records (D201).
                    let length = 8535 / n - c;
                    let (kl, dl) = (key.min(length - 1), length - key.min(length - 1));
                    assert!(g.records_per_track(kl, dl) >= n, "{} n {n}", g.name);
                    assert!(
                        g.records_per_track(kl, dl + 1) < n,
                        "{} n {n} length {length}",
                        g.name
                    );
                }
            }
            // Full-track records, and the VTOC's DSCBs and the directory
            // blocks a track as MVS 3.8 wrote them on TK4-'s page volumes.
            assert_eq!(g.records_per_track(0, 8368), 1);
            assert_eq!(g.records_per_track(0, 8369), 0);
            assert_eq!(g.records_per_track(8, 8285), 1);
            assert_eq!(g.records_per_track(44, 96), 22);
            assert_eq!(g.records_per_track(8, 256), 16);
        }
    }

    /// The 3340 on the 3830 model 2 and on the 3880 (D132): the seek
    /// limits, the sectors, Read Sector after Set Sector, Sense ID, the
    /// sense bytes, Read Multiple Count, Key and Data, Write Home Address.
    #[test]
    fn the_3340() {
        for (g, last) in [(IBM_3340_35, 348u16), (IBM_3340_70, 697)] {
            let mut d = drive_3340(g, g.cylinders + 2);
            // The alternate cylinders are reached, the CE cylinder not
            // ([1617] pp. 16-18), nor head 12.
            for (c, h, ok) in [(last, 11u16, true), (last + 1, 0, false), (0, 12, false)] {
                let (s, _) = run(
                    &mut d,
                    &[ccw(0x07, 0x1000, 0, 6)],
                    &[(0x1000, &seek_arg(c, h))],
                );
                assert_eq!(csw(s).1 & unit::UNIT_CHECK != 0, !ok, "{} {c}/{h}", g.name);
            }
            // Sense: RPS present and the data module in byte 2, drive 2's
            // bit in byte 4, the cylinder and head in bytes 5 and 6
            // ([1617] pp. 84, 85).
            let (s, mem) = run(
                &mut d,
                &[ccw(0x07, 0x1000, CC, 6), ccw(0x04, 0x2000, 0, 24)],
                &[(0x1000, &seek_arg(last, 11))],
            );
            assert_eq!(csw(s).1, END);
            let b = bytes(&mem, 0x2000, 24);
            let module = if g.cylinders > 400 { 0x02 } else { 0x01 };
            let [high, low] = last.to_be_bytes();
            assert_eq!(
                [b[2], b[4], b[5], b[6]],
                [0x80 | module, 0x20, low, (high << 5) | 11],
                "{}",
                g.name
            );
            // No Sense ID on the 3830 model 2 ([1617] p. 13).
            let (s, _) = run(&mut d, &[ccw(0xE4, 0x2000, 0, 7)], &[]);
            assert!(matches!(
                s,
                Start::Rejected {
                    unit: unit::UNIT_CHECK,
                    ..
                }
            ));
            // On the 3880: FF 3880 01 3340 and the module ([3880] Fig. 4-3).
            let mut d3880 = drive_3340(on_3880(g), g.cylinders);
            let (s, mem) = run(&mut d3880, &[ccw(0xE4, 0x2000, 0, 7)], &[]);
            csw(s);
            assert_eq!(
                bytes(&mem, 0x2000, 7),
                [0xFF, 0x38, 0x80, 0x01, 0x33, 0x40, module]
            );
        }

        // Records R1 to R4 on cylinder 0, head 1 of a 3340-70.
        let mut d = drive_3340(IBM_3340_70, 698);
        let seek = seek_arg(0, 1);
        let lengths: [(u8, u16); 4] = [(0, 1000), (8, 400), (0, 80), (4, 2000)];
        let records: Vec<Vec<u8>> = lengths
            .iter()
            .zip(1u8..)
            .map(|(&(kl, dl), r)| {
                let [d0, d1] = dl.to_be_bytes();
                let mut v = vec![0, 0, 0, 1, r, kl, d0, d1];
                v.resize(8 + usize::from(kl) + usize::from(dl), r);
                v
            })
            .collect();
        let mut ccws = vec![
            ccw(0x07, 0x1000, CC, 6),
            ccw(0x31, 0x1008, CC, 5),
            ccw(0x08, 0x108, 0, 0),
        ];
        let mut data: Vec<(u64, &[u8])> = vec![(0x1000, &seek), (0x1008, &[0, 0, 0, 1, 0])];
        let mut at = 0x4000u32;
        for (k, r) in records.iter().enumerate() {
            let flags = if k + 1 == records.len() { 0 } else { CC };
            ccws.push(ccw(0x1D, at, flags, r.len() as u16));
            data.push((u64::from(at), r));
            at += r.len() as u32;
        }
        let (s, _) = run(&mut d, &ccws, &data);
        assert_eq!(csw(s).1, END);
        // Read Sector after each record: (353 + Σ(KL + DL + C)) / 140
        // ([1617] p. 63).
        let mut before = 0u32;
        for (r, &(kl, dl)) in (1u8..).zip(&lengths) {
            let sector = ((353 + before) / 140) as u8;
            let c = if kl == 0 { 167 } else { 242 };
            before += u32::from(kl) + u32::from(dl) + c;
            let (s, mem) = run(
                &mut d,
                &[
                    ccw(0x07, 0x1000, CC, 6),
                    ccw(0x31, 0x1008, CC, 5),
                    ccw(0x08, 0x108, 0, 0),
                    ccw(0x22, 0x3000, 0, 1),
                ],
                &[(0x1000, &seek), (0x1008, &[0, 0, 0, 1, r])],
            );
            assert_eq!(csw(s).1, END);
            assert_eq!(mem.read_u8(0x3000).unwrap(), sector, "record {r}");
        }
        // Read Sector after Set Sector with no record processed: the
        // sector set minus 3 ([1617] p. 40), wrapping around the 64.
        for (set, read) in [(10u8, 7u8), (63, 60), (3, 0), (1, 62)] {
            let (s, mem) = run(
                &mut d,
                &[
                    ccw(0x07, 0x1000, CC, 6),
                    ccw(0x23, 0x1010, CC, 1),
                    ccw(0x22, 0x3000, 0, 1),
                ],
                &[(0x1000, &seek), (0x1010, &[set])],
            );
            assert_eq!(csw(s).1, END, "{set}");
            assert_eq!(mem.read_u8(0x3000).unwrap(), read, "{set}");
        }
        // Read Multiple Count, Key and Data on the 3830 model 2 for the
        // 3340 ([1619] p. 30): the four records.
        let (s, mem) = run(
            &mut d,
            &[
                ccw(0x07, 0x1000, CC, 6),
                ccw(0x1A, 0x3000, CC | SLI, 5),
                ccw(0x5E, 0x5000, SLI, 9000),
            ],
            &[(0x1000, &seek)],
        );
        assert_eq!(csw(s).1, END);
        assert_eq!(bytes(&mem, 0x5000, 8), records[0][..8]);
        // Write Home Address: after a satisfied Search HA Equal of four
        // bytes, seven bytes; without it only a defective track's flag
        // ([1617] p. 46).
        let ha = [0, 0, 0x00, 0, 0, 0, 1];
        let search_ha = [0u8, 0, 0, 1];
        let (s, _) = run(
            &mut d,
            &[
                ccw(0x07, 0x1000, CC, 6),
                ccw(0x1F, 0x1010, CC, 1),
                ccw(0x39, 0x1018, CC, 4),
                ccw(0x08, 0x110, 0, 0),
                ccw(0x19, 0x1020, 0, 7),
            ],
            &[
                (0x1000, &seek),
                (0x1010, &[0xC0]),
                (0x1018, &search_ha),
                (0x1020, &ha),
            ],
        );
        assert_eq!(csw(s).1, END);
        let unchained = |d: &mut Drive, flag: u8| {
            let ha = [0, 0, flag, 0, 0, 0, 1];
            let (s, _) = run(
                d,
                &[
                    ccw(0x07, 0x1000, CC, 6),
                    ccw(0x1F, 0x1010, CC, 1),
                    ccw(0x19, 0x1020, 0, 7),
                ],
                &[(0x1000, &seek), (0x1010, &[0xC0]), (0x1020, &ha)],
            );
            csw(s).1
        };
        assert_eq!(unchained(&mut d, 0x00), END | unit::UNIT_CHECK);
        assert_eq!(sense(&mut d)[7], message::INVALID_SEQUENCE);
        assert_eq!(unchained(&mut d, 0x02), END);
    }

    /// The 3340's data module by size or MODEL= (D132).
    #[test]
    fn the_3340s_module() {
        let of = |model: Option<&str>, cylinders: u32| {
            model_of(&MODELS_3340, model, cylinders).map(|m| m.geometry.name)
        };
        for (cylinders, name) in [
            (348, "3340-35"),
            (349, "3340-35"),
            (351, "3340-35"),
            (352, "3340-70"),
            (696, "3340-70"),
            (698, "3340-70"),
            (701, "3340-70"),
        ] {
            assert_eq!(of(None, cylinders), Ok(name), "{cylinders}");
        }
        assert_eq!(of(Some("70"), 349), Ok("3340-70"));
        assert!(
            of(None, 702)
                .unwrap_err()
                .contains("larger than any 3340 model (701)")
        );
        assert!(
            of(Some("35"), 698)
                .unwrap_err()
                .contains("larger than a 3340-35 (351)")
        );
    }

    /// A compressed 3340 image of `cylinders` for the geometry `g`, at
    /// `drive` and `string` (D207).
    fn drive_3344(g: Geometry, cylinders: u32, drive: u8, string: u8) -> Drive {
        let header = Header {
            heads: 12,
            track_size: 8704,
            device_type: 0x40,
            serial: *b"000000000011",
        };
        let image = CkdImage::create_compressed(
            Cursor::new(Vec::new()),
            header,
            cylinders,
            ferrite_media::ckd::Format::Compressed,
            ferrite_media::ckd::Compression::None,
        )
        .unwrap();
        Dasd::new(image, g, drive).unwrap().with_controller(string)
    }

    /// The 3340's data module 70F and the 3344 (D207; [1619] pp. 3, 6,
    /// 16, 35; [1979] p. 2; [3880] pp. 4-6, 4-59, 10-5 to 10-7, A-5).
    #[test]
    fn the_70f_and_the_3344() {
        // The models: the 70F and the B2F by name only (`model` of
        // cpc.toml, Q10).
        let of = |models: &[Model], model: Option<&str>, cylinders: u32| {
            model_of(models, model, cylinders).map(|m| m.geometry.name)
        };
        assert_eq!(of(&MODELS_3340, None, 698), Ok("3340-70"));
        assert_eq!(of(&MODELS_3340, Some("70F"), 698), Ok("3340-70F"));
        assert_eq!(of(&MODELS_3344, None, 704), Ok("3344"));
        assert_eq!(of(&MODELS_3344, Some("B2F"), 698), Ok("3344-B2F"));
        assert!(of(&MODELS_3344, None, 705).is_err());

        // The 3344's addresses, Fig. A-3: twelve primaries, three
        // secondaries for each, and the 3340s' sixteen; bits 0-1 the
        // storage director's.
        let place = |a: u8| ibm_3344_address(a).map(|p| (p.string, p.drive, p.primary));
        let mut secondaries = [[0u8; 8]; 3];
        let mut primaries = 0;
        let mut none = 0;
        for a in 0..64u8 {
            match place(a) {
                Some((s, d, true)) => {
                    primaries += 1;
                    assert_eq!((s, d), ((a >> 3) & 3, a & 7), "{a:02X}");
                }
                Some((s, d, false)) => secondaries[usize::from(s)][usize::from(d)] += 1,
                None => none += 1,
            }
            assert_eq!(place(a), place(a | 0xC0), "{a:02X}");
        }
        assert_eq!((primaries, none), (12, 16));
        assert_eq!(secondaries[0], [0, 0, 3, 3, 3, 3, 3, 3]);
        assert_eq!(secondaries[2], [3, 3, 0, 0, 3, 3, 3, 3]);
        for (a, p) in [
            (0x22, (0, 2, false)),
            (0x2F, (0, 7, false)),
            (0x20, (2, 0, false)),
            (0x31, (2, 1, false)),
            (0x1C, (2, 4, false)),
            (0x39, (2, 5, false)),
            (0x3E, (2, 6, false)),
            (0x3B, (2, 7, false)),
        ] {
            assert_eq!(place(a), Some(p), "{a:02X}");
        }
        for a in [0x00, 0x01, 0x08, 0x0F, 0x12, 0x13, 0x18, 0x1B] {
            assert_eq!(place(a), None, "{a:02X}");
        }

        // Sense ID on the 3880: the 70F as the 70, the 3344 FF 3880 01
        // 3344 00 (Fig. 4-3).
        for (g, id) in [
            (IBM_3340_70F, [0x33, 0x40, 0x02]),
            (IBM_3344, [0x33, 0x44, 0x00]),
            (IBM_3344_B2F, [0x33, 0x44, 0x00]),
        ] {
            let mut d = drive_3344(on_3880(g), 3, 2, 0);
            let (s, mem) = run(&mut d, &[ccw(0xE4, 0x2000, 0, 7)], &[]);
            assert_eq!(csw(s).1, END);
            assert_eq!(bytes(&mem, 0x2000, 7)[4..], id, "{}", g.name);
        }

        // Sense bytes 2 and 4 (pp. 10-5, 10-6; [1619] p. 35): RPS, the
        // 3344's drive type, 110 for fixed heads; on the 3880 the 3344's
        // string and drive, on the 3830 the drive's bit.
        for (g, on, string, drive, byte_2, byte_4) in [
            (IBM_3340_70, false, 0, 2, 0x82, 0x20),
            (IBM_3340_70F, false, 0, 2, 0x86, 0x20),
            (IBM_3340_70F, true, 0, 2, 0x86, 0x20),
            (IBM_3344, false, 2, 5, 0x8A, 0x04),
            (IBM_3344, true, 2, 5, 0x8A, 0x85),
            (IBM_3344_B2F, true, 2, 5, 0x8E, 0x85),
            (IBM_3344_B2F, false, 0, 3, 0x8E, 0x10),
            (IBM_3344, true, 0, 3, 0x8A, 0x03),
        ] {
            let g3880 = if on { on_3880(g) } else { g };
            let mut d = drive_3344(g3880, 3, drive, string);
            let s = sense(&mut d);
            assert_eq!([s[2], s[4]], [byte_2, byte_4], "{} {on}", g.name);
        }

        // The fixed heads on the 3830: a seek to cylinders 1-5 of the 70F
        // ends with channel end and device end, and leaves the arm where
        // it was; the next seek is timed from there.
        let seek = |d: &mut Drive, c: u16| -> (u8, Option<(u64, u8)>) {
            let (s, _) = run(d, &[ccw(0x07, 0x1000, 0, 6)], &[(0x1000, &seek_arg(c, 0))]);
            match s {
                Start::Completed(c) => (c.unit, c.deferred),
                other => panic!("{other:?}"),
            }
        };
        for (g, fixed) in [(IBM_3340_70F, 5u16), (IBM_3344_B2F, 10)] {
            let mut d = drive_3344(g, 698, 2, 0);
            assert_eq!(seek(&mut d, 100).0, unit::CHANNEL_END, "{}", g.name);
            for c in [1, fixed] {
                assert_eq!(seek(&mut d, c), (END, None), "{} {c}", g.name);
            }
            assert_eq!(d.position(), (fixed, 0));
            assert_eq!(seek(&mut d, 100), (END, None), "{}", g.name);
            seek(&mut d, fixed);
            let (status, later) = seek(&mut d, 160);
            assert_eq!(status, unit::CHANNEL_END);
            assert_eq!(
                later,
                Some((d.seek_time(60), unit::DEVICE_END)),
                "{}",
                g.name
            );
            // Cylinders 0 and the one after the last are under the moving
            // heads.
            for c in [0, fixed + 1] {
                assert_eq!(seek(&mut d, c).0, unit::CHANNEL_END, "{} {c}", g.name);
            }
        }
        // Without fixed heads, the 70 and a B2F's secondary address.
        for g in [IBM_3340_70, IBM_3344] {
            let mut d = drive_3344(g, 698, 2, 0);
            assert_eq!(seek(&mut d, 3).0, unit::CHANNEL_END, "{}", g.name);
        }

        // The 3344's CE and SA cylinders on the 3880 with file mask bit
        // 5: 2,800-2,805, the image's 698-703 (pp. 4-6, 4-8, 4-10);
        // sense byte 6 with their 2048 in bit 3 (p. 10-7).
        let mut d = drive_3344(on_3880(IBM_3344), 704, 5, 2);
        format(&mut d, 1);
        let r1 = d.image.read_track(0, 1).unwrap();
        d.image.write_track(700, 1, &r1).unwrap();
        let read = |d: &mut Drive, mask: u8, c: u16| {
            let (s, mem) = run(
                d,
                &[
                    ccw(0x1F, 0x1000, CC, 1),
                    ccw(0x07, 0x1008, CC, 6),
                    ccw(0x5E, 0x3000, SLI, 100),
                ],
                &[(0x1000, &[mask]), (0x1008, &seek_arg(c, 1))],
            );
            (csw(s), bytes(&mem, 0x3000, 8))
        };
        let (status, count) = read(&mut d, 0x04, 2802);
        assert_eq!(status, (0x118, END, 0));
        assert_eq!(count, [0, 0, 0, 1, 1, 0, 0, 5]);
        let s = sense(&mut d);
        assert_eq!(s[5..7], [0xF2, 0x50 | 1]);
        let seek_with = |d: &mut Drive, mask: u8, c: u16| {
            let (s, _) = run(
                d,
                &[ccw(0x1F, 0x1000, CC, 1), ccw(0x07, 0x1008, 0, 6)],
                &[(0x1000, &[mask]), (0x1008, &seek_arg(c, 11))],
            );
            csw(s)
        };
        for (mask, c, ok) in [
            (0x04, 2800, true),
            (0x04, 2804, true),
            (0x04, 2805, true),
            (0x04, 2806, false),
            (0x04, 2799, false),
            (0x04, 698, false),
            (0x04, 697, true),
            (0x00, 2800, false),
        ] {
            let status = if ok { END } else { END | unit::UNIT_CHECK };
            assert_eq!(
                seek_with(&mut d, mask, c),
                (0x110, status, 0),
                "{mask:02X} {c}"
            );
        }
        // An image without them: those it lacks are the tracks file's
        // (D219), the others the image's; one off the chart is an invalid
        // argument.
        let mut short = drive_3344(on_3880(IBM_3344), 700, 5, 2);
        assert_eq!(seek_with(&mut short, 0x04, 2802), (0x110, END, 0));
        assert_eq!(seek_with(&mut short, 0x04, 2801), (0x110, END, 0));
        assert_eq!(
            seek_with(&mut short, 0x04, 2806),
            (0x110, END | unit::UNIT_CHECK, 0)
        );
        assert_eq!(sense(&mut short)[7], message::INVALID_ARGUMENT);
        // On the 3830 model 2 none.
        let mut d = drive_3344(IBM_3344, 704, 5, 2);
        let (_, status, _) = seek_with(&mut d, 0x04, 2800);
        assert_ne!(status & unit::UNIT_CHECK, 0);
    }

    /// A 3375 volume of `cylinders` cylinders with empty tracks, at
    /// controller 1, actuator 5 of its string.
    fn drive_3375(cylinders: u16) -> Drive {
        let header = Header {
            heads: 12,
            track_size: 35_840,
            device_type: 0x75,
            serial: *b"000000000010",
        };
        let image = CkdImage::create_compressed(
            Cursor::new(Vec::new()),
            header,
            u32::from(cylinders),
            ferrite_media::ckd::Format::Compressed,
            ferrite_media::ckd::Compression::None,
        )
        .unwrap();
        Dasd::new(image, IBM_3375, 5).unwrap().with_controller(1)
    }

    /// The 3375's capacity formula ([1666] folios 7, 8; [3880] pp. 5-6,
    /// 5-7; D134): 1,125 segments of 32 bytes, a record 12 of them and 17
    /// with a key, its areas rounded up to segments, which is folio 7's
    /// "easy way" in bytes; an end-of-file record takes a segment of data.
    #[test]
    fn the_3375s_capacity() {
        let g = IBM_3375;
        let up = |n: u32| n.div_ceil(32) * 32;
        for dl in (1..=35_616).step_by(13) {
            assert_eq!(g.room(0, dl) * 32, up(dl) + 384, "{dl}");
            for kl in [1, 8, 44, 255] {
                assert_eq!(g.room(kl, dl) * 32, up(kl) + up(dl) + 544, "{kl} {dl}");
            }
        }
        assert_eq!(g.records_per_track(0, 35_616), 1);
        assert_eq!(g.records_per_track(0, 35_617), 0);
        // DSCBs and directory blocks a track, as on TK4-'s 3375 volumes
        // (DS4DEVDT 51, DS4DEVDB 43) and folio 7's directory example.
        assert_eq!(g.records_per_track(44, 96), 51);
        assert_eq!(g.records_per_track(8, 256), 43);
        // An end-of-file record takes 13 segments: it fits after 1,112
        // and not after 1,113, where 12 would fit.
        assert!(g.fit([(0, 1100 * 32), (0, 0)]));
        assert!(!g.fit([(0, 1101 * 32), (0, 0)]));
        assert!(g.fit([(0, 1101 * 32)]));
        // The 3380's end-of-file record: 15 cells and one of data, as its
        // formula gives for a data length of 0.
        assert_eq!(IBM_3380.room(0, 0), 16);
    }

    /// The 3375 on the 3880 (D134): the seek limits, Sense ID, the sense
    /// bytes, the sectors, Read Sector after Set Sector, Read Multiple
    /// Count, Key and Data, no record overflow, the end-of-file record's
    /// segment, Write Home Address.
    #[test]
    fn the_3375() {
        let mut d = drive_3375(962);
        // The alternate cylinder 959 is reached, the CE cylinder 960 not
        // ([3880] p. 4-6), nor head 12.
        for (c, h, ok) in [(959u16, 11u16, true), (960, 0, false), (0, 12, false)] {
            let (s, _) = run(
                &mut d,
                &[ccw(0x07, 0x1000, 0, 6)],
                &[(0x1000, &seek_arg(c, h))],
            );
            assert_eq!(csw(s).1 & unit::UNIT_CHECK != 0, !ok, "{c}/{h}");
        }
        // Sense: no device bits in byte 2; controller 1 and actuator 5 in
        // byte 4; cylinder 959 (X'3BF') and head 11 in bytes 5 and 6, its
        // 512 and 256 in bits 0 and 1 ([3880] chapter 11).
        let (s, mem) = run(
            &mut d,
            &[ccw(0x07, 0x1000, CC, 6), ccw(0x04, 0x2000, 0, 24)],
            &[(0x1000, &seek_arg(959, 11))],
        );
        assert_eq!(csw(s).1, END);
        let b = bytes(&mem, 0x2000, 24);
        assert_eq!([b[2], b[4], b[5], b[6]], [0x00, 0x0D, 0xBF, 0xCB]);
        // Sense ID: FF 3880 01 3375 00 ([3880] Fig. 4-3).
        let (s, mem) = run(&mut d, &[ccw(0xE4, 0x2000, 0, 7)], &[]);
        csw(s);
        assert_eq!(
            bytes(&mem, 0x2000, 7),
            [0xFF, 0x38, 0x80, 0x01, 0x33, 0x75, 0x00]
        );

        // Records R1 to R4 on cylinder 0, head 1.
        let seek = seek_arg(0, 1);
        let lengths: [(u8, u16); 4] = [(0, 1000), (8, 400), (0, 80), (44, 2000)];
        let records: Vec<Vec<u8>> = lengths
            .iter()
            .zip(1u8..)
            .map(|(&(kl, dl), r)| {
                let [d0, d1] = dl.to_be_bytes();
                let mut v = vec![0, 0, 0, 1, r, kl, d0, d1];
                v.resize(8 + usize::from(kl) + usize::from(dl), r);
                v
            })
            .collect();
        let mut ccws = vec![
            ccw(0x07, 0x1000, CC, 6),
            ccw(0x31, 0x1008, CC, 5),
            ccw(0x08, 0x108, 0, 0),
        ];
        let mut data: Vec<(u64, &[u8])> = vec![(0x1000, &seek), (0x1008, &[0, 0, 0, 1, 0])];
        let mut at = 0x4000u32;
        for (k, r) in records.iter().enumerate() {
            let flags = if k + 1 == records.len() { 0 } else { CC };
            ccws.push(ccw(0x1D, at, flags, r.len() as u16));
            data.push((u64::from(at), r));
            at += r.len() as u32;
        }
        let (s, _) = run(&mut d, &ccws, &data);
        assert_eq!(csw(s).1, END);
        // Read Sector after each record: (832 + Σ(KL* + DL* + C)) / 192,
        // the lengths rounded up to 32, C 384 or 544 ([3880] p. 5-10).
        let up = |n: u32| n.div_ceil(32) * 32;
        let mut before = 0u32;
        for (r, &(kl, dl)) in (1u8..).zip(&lengths) {
            let sector = ((832 + before) / 192) as u8;
            let c = if kl == 0 { 384 } else { 544 };
            before += up(u32::from(kl)) + up(u32::from(dl)) + c;
            let (s, mem) = run(
                &mut d,
                &[
                    ccw(0x07, 0x1000, CC, 6),
                    ccw(0x31, 0x1008, CC, 5),
                    ccw(0x08, 0x108, 0, 0),
                    ccw(0x22, 0x3000, 0, 1),
                ],
                &[(0x1000, &seek), (0x1008, &[0, 0, 0, 1, r])],
            );
            assert_eq!(csw(s).1, END);
            assert_eq!(mem.read_u8(0x3000).unwrap(), sector, "record {r}");
        }
        // Read Sector after Set Sector with no record processed: 0, a
        // model choice (unpredictable, [3880] p. 4-57).
        for set in [10u8, 195] {
            let (s, mem) = run(
                &mut d,
                &[
                    ccw(0x07, 0x1000, CC, 6),
                    ccw(0x23, 0x1010, CC, 1),
                    ccw(0x22, 0x3000, 0, 1),
                ],
                &[(0x1000, &seek), (0x1010, &[set])],
            );
            assert_eq!(csw(s).1, END, "{set}");
            assert_eq!(mem.read_u8(0x3000).unwrap(), 0, "{set}");
        }
        // Read Multiple Count, Key and Data: the four records.
        let (s, mem) = run(
            &mut d,
            &[
                ccw(0x07, 0x1000, CC, 6),
                ccw(0x1A, 0x3000, CC | SLI, 5),
                ccw(0x5E, 0x5000, SLI, 9000),
            ],
            &[(0x1000, &seek)],
        );
        assert_eq!(csw(s).1, END);
        assert_eq!(bytes(&mem, 0x5000, 8), records[0][..8]);
        // No record overflow: Write Special Count, Key and Data is
        // rejected ([3880] "not valid for 3375s").
        let (s, _) = run(
            &mut d,
            &[
                ccw(0x07, 0x1000, CC, 6),
                ccw(0x31, 0x1008, CC, 5),
                ccw(0x08, 0x108, CC, 0),
                ccw(0x01, 0x4000, 0, 8),
            ],
            &[
                (0x1000, &seek),
                (0x1008, &[0, 0, 0, 1, 4]),
                (0x4000, &[0; 8]),
            ],
        );
        assert_eq!(csw(s).1 & unit::UNIT_CHECK, unit::UNIT_CHECK);
        let b = sense(&mut d);
        assert_eq!((b[0], b[7]), (COMMAND_REJECT, message::INVALID_COMMAND));

        // The end-of-file record's segment: after an R1 of 1,101 segments
        // of data it does not fit, after one of 1,100 it does.
        for (segments, fits) in [(1100u16, true), (1101, false)] {
            let [d0, d1] = (segments * 32).to_be_bytes();
            let r1 = [0, 0, 0, 2, 1, 0, d0, d1];
            let eof = [0u8, 0, 0, 2, 2, 0, 0, 0];
            let (s, _) = run(
                &mut d,
                &[
                    ccw(0x07, 0x1000, CC, 6),
                    ccw(0x31, 0x1008, CC, 5),
                    ccw(0x08, 0x108, CC, 0),
                    ccw(0x1D, 0x4000, CC, 8 + segments * 32),
                    ccw(0x1D, 0x1018, 0, 8),
                ],
                &[
                    (0x1000, &seek_arg(0, 2)),
                    (0x1008, &[0, 0, 0, 2, 0]),
                    (0x1018, &eof),
                    (0x4000, &r1),
                ],
            );
            if fits {
                assert_eq!(csw(s).1, END, "{segments}");
            } else {
                assert_eq!(csw(s).1 & unit::UNIT_CHECK, unit::UNIT_CHECK, "{segments}");
                assert_eq!(sense(&mut d)[1], INVALID_TRACK_FORMAT, "{segments}");
            }
        }

        // Write Home Address: after a satisfied Search HA Equal of four
        // bytes, five bytes with the track's own address; without the
        // search not even for a defective track's flag; another address is
        // an invalid argument ([3880] pp. 4-71, 4-72).
        let search_ha = [0u8, 0, 0, 1];
        let searched = |d: &mut Drive, ha: [u8; 5]| {
            let (s, _) = run(
                d,
                &[
                    ccw(0x07, 0x1000, CC, 6),
                    ccw(0x1F, 0x1010, CC, 1),
                    ccw(0x39, 0x1018, CC, 4),
                    ccw(0x08, 0x110, 0, 0),
                    ccw(0x19, 0x1020, 0, 5),
                ],
                &[
                    (0x1000, &seek),
                    (0x1010, &[0xC0]),
                    (0x1018, &search_ha),
                    (0x1020, &ha),
                ],
            );
            csw(s).1
        };
        let unchained = |d: &mut Drive, flag: u8| {
            let ha = [flag, 0, 0, 0, 1];
            let (s, _) = run(
                d,
                &[
                    ccw(0x07, 0x1000, CC, 6),
                    ccw(0x1F, 0x1010, CC, 1),
                    ccw(0x19, 0x1020, 0, 5),
                ],
                &[(0x1000, &seek), (0x1010, &[0xC0]), (0x1020, &ha)],
            );
            csw(s).1
        };
        for flag in [0x00, 0x02] {
            assert_eq!(unchained(&mut d, flag), END | unit::UNIT_CHECK, "{flag}");
            assert_eq!(sense(&mut d)[7], message::INVALID_SEQUENCE, "{flag}");
        }
        for ha in [[0, 0, 1, 0, 1], [0, 0, 0, 0, 2]] {
            assert_eq!(searched(&mut d, ha), END | unit::UNIT_CHECK, "{ha:?}");
            assert_eq!(sense(&mut d)[7], message::INVALID_ARGUMENT, "{ha:?}");
        }
        assert_eq!(searched(&mut d, [0, 0, 0, 0, 1]), END);
    }

    /// Write Home Address on the 3350 and on the 3380 ([3880] pp. 4-71,
    /// 4-72), at cylinder 0, head 1: chained from a satisfied Search HA
    /// Equal of four bytes or more; on the 3350 unchained only to flag
    /// the track defective; on the 3380 with no exception and the track's
    /// own address. The 3990's rules are [`write_home_address_on_the_3990`]'s.
    #[test]
    fn write_home_address_on_the_3350_and_the_3380() {
        let image = |heads: u32, track_size: u32, device_type: u8| {
            let header = Header {
                heads,
                track_size,
                device_type,
                serial: *b"000000000003",
            };
            CkdImage::create(Cursor::new(Vec::new()), header, 3).unwrap()
        };
        // The home address of `length` bytes: the skip displacement (on
        // the 3350), then the flag, the cylinder and the head.
        let ha = |length: usize, flag: u8, cylinder: u8, head: u8| {
            let mut b = vec![0u8; length - 5];
            b.extend([flag, 0, cylinder, 0, head]);
            b
        };
        // Write Home Address after a satisfied Search HA Equal of
        // `search` bytes (none: unchained); its unit status and sense.
        let write = |d: &mut Drive, search: Option<u16>, ha: &[u8]| {
            let seek = seek_arg(0, 1);
            let mut ccws = vec![ccw(0x07, 0x1000, CC, 6), ccw(0x1F, 0x1010, CC, 1)];
            if let Some(n) = search {
                ccws.push(ccw(0x39, 0x1018, CC | SLI, n));
                ccws.push(ccw(0x08, 0x110, 0, 0));
            }
            ccws.push(ccw(0x19, 0x1020, 0, ha.len() as u16));
            let (s, _) = run(
                d,
                &ccws,
                &[
                    (0x1000, &seek),
                    (0x1010, &[0xC0]),
                    (0x1018, &[0, 0, 0, 1]),
                    (0x1020, ha),
                ],
            );
            let status = csw(s).1;
            (status, sense(d)[7])
        };
        let check = (END | unit::UNIT_CHECK, message::INVALID_SEQUENCE);

        let mut d = Dasd::new(image(30, 19_456, 0x50), IBM_3350, 1).unwrap();
        assert_eq!(write(&mut d, None, &ha(11, 0x00, 0, 1)), check);
        assert_eq!(write(&mut d, Some(3), &ha(11, 0x00, 0, 1)), check);
        assert_eq!(write(&mut d, Some(4), &ha(11, 0x00, 0, 1)).0, END);
        // A defective track's flag needs no search.
        assert_eq!(write(&mut d, None, &ha(11, 0x02, 0, 1)).0, END);

        let mut d = Dasd::new(image(15, 47_616, 0x80), IBM_3380, 0).unwrap();
        for flag in [0x00, 0x02] {
            assert_eq!(write(&mut d, None, &ha(5, flag, 0, 1)), check, "{flag}");
        }
        for (cylinder, head) in [(1, 1), (0, 2)] {
            assert_eq!(
                write(&mut d, Some(4), &ha(5, 0, cylinder, head)),
                (END | unit::UNIT_CHECK, message::INVALID_ARGUMENT),
                "{cylinder} {head}"
            );
        }
        assert_eq!(write(&mut d, Some(4), &ha(5, 0, 0, 1)).0, END);
    }

    /// Write Home Address on the 3990 ([3990] 4.9.3; D199 Q2): outside a
    /// Locate Record's domain chained from a Search HA Equal on all four
    /// bytes (message 2, in initial status); five bytes (message 3); flag
    /// bits 0-5 zero, the track's own address, bits 6-7 '01' or '11' on
    /// an alternate track and '00' or '10' on any other (message 4). The
    /// flag's bits 6-7 are kept and read back (D199 Q1). A geometry of
    /// three cylinders, the last one of alternate tracks, stands for the
    /// 3380's.
    #[test]
    fn write_home_address_on_the_3990() {
        let header = Header {
            heads: 15,
            track_size: 47_616,
            device_type: 0x80,
            serial: *b"000000000003",
        };
        let image = CkdImage::create(Cursor::new(Vec::new()), header, 3).unwrap();
        let g = Geometry {
            cylinders: 3,
            normal: 3,
            alternates: 1,
            ..on_3990(IBM_3380)
        };
        let mut d = Dasd::new(image, g, 0).unwrap();
        // Write Home Address at (`c`, 1) after a Search HA Equal of
        // `search` bytes (none: unchained): the unit status and byte 7.
        let write = |d: &mut Drive, c: u8, search: Option<u16>, ha: &[u8]| {
            let seek = seek_arg(u16::from(c), 1);
            let mut ccws = vec![ccw(0x07, 0x1000, CC, 6), ccw(0x1F, 0x1010, CC, 1)];
            if let Some(n) = search {
                ccws.push(ccw(0x39, 0x1018, CC | SLI, n));
                ccws.push(ccw(0x08, 0x110, 0, 0));
            }
            ccws.push(ccw(0x19, 0x1020, 0, ha.len() as u16));
            let (s, _) = run(
                d,
                &ccws,
                &[
                    (0x1000, &seek),
                    (0x1010, &[0xC0]),
                    (0x1018, &[0, c, 0, 1]),
                    (0x1020, ha),
                ],
            );
            (csw(s).1, sense(d)[7])
        };
        let read_flag = |d: &mut Drive, c: u8| {
            let seek = seek_arg(u16::from(c), 1);
            let (s, mem) = run(
                d,
                &[ccw(0x07, 0x1000, CC, 6), ccw(0x1A, 0x2000, 0, 5)],
                &[(0x1000, &seek)],
            );
            assert_eq!(csw(s).1, END);
            bytes(&mem, 0x2000, 5)
        };
        let invalid = (END | unit::UNIT_CHECK, message::INVALID_ARGUMENT);
        assert_eq!(
            write(&mut d, 0, None, &[0, 0, 0, 0, 1]),
            (unit::UNIT_CHECK, message::INVALID_SEQUENCE)
        );
        assert_eq!(
            write(&mut d, 0, Some(3), &[0, 0, 0, 0, 1]),
            (unit::UNIT_CHECK, message::INVALID_SEQUENCE)
        );
        assert_eq!(
            write(&mut d, 0, Some(4), &[0, 0, 0, 0]),
            (END | unit::UNIT_CHECK, message::COUNT_TOO_SHORT)
        );
        for flag in [0x80, 0x40, 0x08, 0x04, 0x01, 0x03] {
            assert_eq!(
                write(&mut d, 0, Some(4), &[flag, 0, 0, 0, 1]),
                invalid,
                "{flag:02X}"
            );
        }
        assert_eq!(write(&mut d, 0, Some(4), &[0, 0, 1, 0, 1]), invalid);
        assert_eq!(write(&mut d, 0, Some(4), &[0, 0, 0, 0, 2]), invalid);
        assert_eq!(read_flag(&mut d, 0), [0, 0, 0, 0, 1]);
        assert_eq!(write(&mut d, 0, Some(4), &[0x02, 0, 0, 0, 1]).0, END);
        assert_eq!(read_flag(&mut d, 0), [0x02, 0, 0, 0, 1]);
        // The alternate cylinder.
        for flag in [0x00, 0x02] {
            assert_eq!(
                write(&mut d, 2, Some(4), &[flag, 0, 2, 0, 1]),
                invalid,
                "{flag:02X}"
            );
        }
        assert_eq!(write(&mut d, 2, Some(4), &[0x01, 0, 2, 0, 1]).0, END);
        assert_eq!(read_flag(&mut d, 2), [0x01, 0, 2, 0, 1]);
        assert_eq!(write(&mut d, 2, Some(4), &[0x03, 0, 2, 0, 1]).0, END);
        assert_eq!(read_flag(&mut d, 2), [0x03, 0, 2, 0, 1]);
        assert_eq!(
            d.medium().flags().tracks.iter().collect::<Vec<_>>(),
            [(&(0, 1), &2), (&(2, 1), &3)]
        );
        // Written '00' again: forgotten.
        assert_eq!(write(&mut d, 0, Some(4), &[0, 0, 0, 0, 1]).0, END);
        assert_eq!(read_flag(&mut d, 0), [0, 0, 0, 0, 1]);
        assert_eq!(d.medium().flags().tracks.len(), 1);
    }

    /// The flag's bits 6-7 on the 3350 (D199 Q1): kept by Write Home
    /// Address and given back by Read Home Address, in the sidecar; a
    /// sidecar
    /// that cannot be written is an equipment check, the bits as before;
    /// a sidecar's track outside the drive is refused.
    #[test]
    fn the_flags_are_kept_beside_the_image() {
        let new = || {
            let header = Header {
                heads: 30,
                track_size: 19_456,
                device_type: 0x50,
                serial: *b"000000000003",
            };
            let image = CkdImage::create(Cursor::new(Vec::new()), header, 3).unwrap();
            Dasd::new(image, IBM_3350, 1).unwrap()
        };
        let dir = std::env::temp_dir().join(format!("ferrite-flags-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = medium::sidecar_of(&dir.join("3350.cckd"));
        let store = |path: &std::path::Path| medium::Store {
            path: path.to_path_buf(),
            lower: false,
            fsync: false,
        };
        let mut d = new()
            .with_medium(medium::Medium::new(
                medium::Flags::default(),
                Some(store(&path)),
            ))
            .unwrap();
        // Write Home Address of a defective track, unchained (the 3350's
        // exception), with its 6-byte skip displacement.
        let seek = seek_arg(0, 1);
        let mut ha = [0u8; 11];
        ha[6..].copy_from_slice(&[0x02, 0, 0, 0, 1]);
        let (s, _) = run(
            &mut d,
            &[
                ccw(0x07, 0x1000, CC, 6),
                ccw(0x1F, 0x1010, CC, 1),
                ccw(0x19, 0x1020, 0, 11),
            ],
            &[(0x1000, &seek), (0x1010, &[0xC0]), (0x1020, &ha)],
        );
        assert_eq!(csw(s).1, END);
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(
            text.contains("{ cylinder = 0, head = 1, flag = \"10\" }"),
            "{text}"
        );
        let (s, mem) = run(
            &mut d,
            &[ccw(0x07, 0x1000, CC, 6), ccw(0x1A, 0x2000, 0, 5)],
            &[(0x1000, &seek)],
        );
        assert_eq!(csw(s).1, END);
        assert_eq!(bytes(&mem, 0x2000, 5), [0x02, 0, 0, 0, 1]);
        // Read back at the next power-on.
        let text = std::fs::read_to_string(&path).unwrap();
        let flags = medium::Flags::parse(&text, medium::Kind::Ckd).unwrap();
        let d2 = new().with_medium(medium::Medium::new(flags, None)).unwrap();
        assert_eq!(d2.medium().flags().track(0, 1), 2);
        // Written '00': the sidecar is removed.
        ha[6] = 0;
        let (s, _) = run(
            &mut d,
            &[
                ccw(0x07, 0x1000, CC, 6),
                ccw(0x1F, 0x1010, CC, 1),
                ccw(0x39, 0x1030, CC | SLI, 4),
                ccw(0x08, 0x110, 0, 0),
                ccw(0x19, 0x1020, 0, 11),
            ],
            &[
                (0x1000, &seek),
                (0x1010, &[0xC0]),
                (0x1020, &ha),
                (0x1030, &[0, 0, 0, 1]),
            ],
        );
        assert_eq!(csw(s).1, END);
        assert!(!path.exists());
        // A sidecar that cannot be written: equipment check, as before.
        let mut d = new()
            .with_medium(medium::Medium::new(
                medium::Flags::default(),
                Some(store(&dir.join("missing").join("x.ferrite.toml"))),
            ))
            .unwrap();
        ha[6] = 0x02;
        let (s, _) = run(
            &mut d,
            &[
                ccw(0x07, 0x1000, CC, 6),
                ccw(0x1F, 0x1010, CC, 1),
                ccw(0x19, 0x1020, 0, 11),
            ],
            &[(0x1000, &seek), (0x1010, &[0xC0]), (0x1020, &ha)],
        );
        assert_eq!(csw(s).1, END | unit::UNIT_CHECK);
        assert_eq!(sense(&mut d)[0], EQUIPMENT_CHECK);
        assert_eq!(d.medium().flags().track(0, 1), 0);
        // A track outside the drive.
        let mut flags = medium::Flags::default();
        flags.set_track(0, 30, 2);
        let e = new()
            .with_medium(medium::Medium::new(flags, None))
            .unwrap_err();
        assert!(e.contains("cylinder 0 head 30"), "{e}");
        let mut flags = medium::Flags::default();
        flags.set_track(3, 0, 2);
        assert!(new().with_medium(medium::Medium::new(flags, None)).is_err());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// The 3375's images (D134): up to 962 cylinders, its SA cylinder.
    #[test]
    fn the_3375s_images() {
        let of = |cylinders: u32| model_of(&MODELS_3375, None, cylinders).map(|m| m.geometry.name);
        for cylinders in [959, 960, 962] {
            assert_eq!(of(cylinders), Ok("3375"), "{cylinders}");
        }
        assert!(
            of(963)
                .unwrap_err()
                .contains("larger than any 3375 model (962)")
        );
    }

    #[test]
    fn dscbs_per_track() {
        // DSCBs (key 44, data 96) per track as GC35-0033-6 Fig. 16 and
        // GC28-3830-4 p. 152 give them; the 3390's by its formula; the
        // 3340's as MVS 3.8 wrote it on TK4-'s volumes, where p. 152 prints
        // 27 against the formula (D132).
        for (g, dscbs) in [
            (IBM_3330, 39),
            (IBM_3340_70, 22),
            (IBM_3350, 47),
            (IBM_3380, 53),
            (IBM_3390, 50),
        ] {
            assert_eq!(g.records_per_track(44, 96), dscbs, "{}", g.name);
        }
        // Full-track records.
        assert_eq!(IBM_3330.records_per_track(0, 13_030), 1);
        assert_eq!(IBM_3380.records_per_track(0, 47_476), 1);
        assert_eq!(IBM_3390.records_per_track(0, 56_664), 1);
    }

    /// A file in storage whose writes fail while `fail` is set.
    #[derive(Clone, Default)]
    struct Disk {
        data: std::sync::Arc<std::sync::Mutex<Cursor<Vec<u8>>>>,
        fail: std::sync::Arc<std::sync::atomic::AtomicBool>,
    }

    impl Read for Disk {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            self.data.lock().unwrap().read(buf)
        }
    }

    impl Write for Disk {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            if self.fail.load(std::sync::atomic::Ordering::Relaxed) {
                return Err(std::io::Error::other("disk full"));
            }
            self.data.lock().unwrap().write(buf)
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    impl Seek for Disk {
        fn seek(&mut self, to: std::io::SeekFrom) -> std::io::Result<u64> {
            self.data.lock().unwrap().seek(to)
        }
    }

    #[test]
    fn a_track_not_written_to_the_image_gives_equipment_check() {
        use std::sync::atomic::Ordering;
        let header = Header {
            heads: 19,
            track_size: 13312,
            device_type: 0x30,
            serial: *b"000000000001",
        };
        let disk = Disk::default();
        let image = CkdImage::create(disk.clone(), header, 3).unwrap();
        let mut d = Dasd::new(image, IBM_3330, 1).unwrap();
        // The file has the track at the end of the program that wrote
        // it: nothing is left for a flush.
        format(&mut d, 1);
        let on_disk = |disk: &Disk, head: u16| {
            let copy = Cursor::new(disk.data.lock().unwrap().get_ref().clone());
            let image = CkdImage::open(copy).unwrap().read_track(0, head).unwrap();
            Track::parse(&image).unwrap().records.len()
        };
        assert_eq!(on_disk(&disk, 1), 3);
        let f = d.flush(None);
        assert_eq!(f, Flushed::default());
        // Writes fail: the program that changed the track ends with unit
        // check, equipment check in the sense; the track stays in
        // storage, and the flush reports the failure.
        disk.fail.store(true, Ordering::Relaxed);
        assert_eq!(formatted(&mut d, 2), (0x128, END | unit::UNIT_CHECK, 0));
        // The Sense that reads the failure ends as a Sense does: the
        // track is not tried again at its end, which would fail anew.
        let (s, mem) = run(&mut d, &[ccw(0x04, 0x2000, 0, 24)], &[]);
        assert_eq!(csw(s), (0x108, END, 0));
        assert_eq!(bytes(&mem, 0x2000, 1), [EQUIPMENT_CHECK]);
        // The bytes were read: a second Sense has none of it.
        assert_eq!(sense(&mut d)[0], 0);
        assert_eq!(on_disk(&disk, 2), 1);
        let f = d.flush(None);
        assert!(f.oldest.is_some());
        assert_eq!(f.failure.unwrap().error, "disk full");
        // Every command but sense ends with equipment check in initial
        // status; sense reads the equipment check.
        let (s, _) = run(
            &mut d,
            &[ccw(0x07, 0x1000, 0, 6)],
            &[(0x1000, &seek_arg(0, 1))],
        );
        assert!(matches!(
            s,
            Start::Rejected {
                unit: unit::UNIT_CHECK,
                channel: 0
            }
        ));
        assert_eq!(sense(&mut d)[0], EQUIPMENT_CHECK);
        // The disk works again: the next flush writes the track; the
        // commands work again.
        disk.fail.store(false, Ordering::Relaxed);
        assert_eq!(d.flush(None), Flushed::default());
        let (s, _) = run(
            &mut d,
            &[ccw(0x07, 0x1000, 0, 6)],
            &[(0x1000, &seek_arg(0, 1))],
        );
        assert_eq!(csw(s), (0x108, END, 0));
        let mut image = d.into_image();
        let t = Track::parse(&image.read_track(0, 2).unwrap()).unwrap();
        assert_eq!(t.records.len(), 3);
    }

    /// A drive whose image is synchronized with the host's disk at an
    /// interval gives the writer of its storage control what does that,
    /// also for an uncompressed image, and a synchronization that fails
    /// is told (D82).
    #[test]
    fn a_drive_s_compactor_synchronizes_its_image() {
        use ferrite_media::ckd::Fsync;
        use std::sync::Arc;
        use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
        let header = Header {
            heads: 19,
            track_size: 13312,
            device_type: 0x30,
            serial: *b"000000000001",
        };
        let (synced, fails) = (
            Arc::new(AtomicUsize::new(0)),
            Arc::new(AtomicBool::new(false)),
        );
        let mut image = CkdImage::create(Disk::default(), header, 3).unwrap();
        let (count, fail) = (Arc::clone(&synced), Arc::clone(&fails));
        image.set_fsync(
            Fsync::Within(std::time::Duration::ZERO),
            Arc::new(move || {
                if fail.load(Ordering::SeqCst) {
                    return Err(std::io::Error::other("no sync"));
                }
                count.fetch_add(1, Ordering::SeqCst);
                Ok(())
            }),
        );
        let mut d = Dasd::new(image, IBM_3330, 1).unwrap();
        let keeps = d.compactor().expect("an image with an interval");
        // Nothing written: nothing to synchronize.
        assert_eq!(keeps.compact(None), Compacted::default());
        assert_eq!(synced.load(Ordering::SeqCst), 0);
        format(&mut d, 1);
        fails.store(true, Ordering::SeqCst);
        assert_eq!(keeps.compact(None).unsynced.as_deref(), Some("no sync"));
        fails.store(false, Ordering::SeqCst);
        assert_eq!(keeps.compact(None), Compacted::default());
        assert_eq!(synced.load(Ordering::SeqCst), 1);
    }

    /// A drive whose image is synchronized with the host's disk at each
    /// program's end leaves that commit to the writer of its storage
    /// control, once one serves it: the program's ending is owed until
    /// the writer has written and synchronized, and has unit check, with
    /// equipment check in the sense, if it could not. A program that
    /// wrote nothing owes nothing, and without a writer the drive
    /// commits itself.
    #[test]
    fn a_drive_leaves_a_synchronized_commit_to_its_writer() {
        use ferrite_media::ckd::Fsync;
        use std::sync::Arc;
        use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
        let header = Header {
            heads: 19,
            track_size: 13312,
            device_type: 0x30,
            serial: *b"000000000001",
        };
        let (synced, fails) = (
            Arc::new(AtomicUsize::new(0)),
            Arc::new(AtomicBool::new(false)),
        );
        let mut image = CkdImage::create(Disk::default(), header, 3).unwrap();
        let (count, fail) = (Arc::clone(&synced), Arc::clone(&fails));
        image.set_fsync(
            Fsync::Always,
            Arc::new(move || {
                if fail.load(Ordering::SeqCst) {
                    return Err(std::io::Error::other("no sync"));
                }
                count.fetch_add(1, Ordering::SeqCst);
                Ok(())
            }),
        );
        let mut d = Dasd::new(image, IBM_3330, 1).unwrap();
        let writer = d.compactor().expect("an image synchronized always");
        // No writer serves the drive: it commits itself.
        format(&mut d, 1);
        assert_eq!(synced.load(Ordering::SeqCst), 1);
        assert!(!writer.commit());
        assert_eq!(d.committed(), Some(None));
        // One does: woken once for the program, whose ending is owed.
        let (waiting, woken) = (
            Arc::new(AtomicBool::new(false)),
            Arc::new(AtomicUsize::new(0)),
        );
        let count = Arc::clone(&woken);
        writer.serve(
            Arc::clone(&waiting),
            Arc::new(move || {
                count.fetch_add(1, Ordering::SeqCst);
            }),
        );
        let Start::Owed(c) = formatting(&mut d, 2) else {
            panic!("the ending is owed");
        };
        assert_eq!((c.ccw_address, c.unit, c.channel), (0x128, END, 0));
        assert!(waiting.load(Ordering::SeqCst));
        assert_eq!(woken.load(Ordering::SeqCst), 1);
        assert_eq!(synced.load(Ordering::SeqCst), 1);
        assert_eq!(d.committed(), None);
        // The writer commits: the outcome is the drive's to give, once.
        assert!(writer.commit());
        assert_eq!(synced.load(Ordering::SeqCst), 2);
        assert_eq!(d.committed(), Some(None));
        assert!(!writer.commit());
        // A program that wrote nothing has nothing to leave.
        let (s, _) = run(
            &mut d,
            &[ccw(0x07, 0x1000, 0, 6)],
            &[(0x1000, &seek_arg(0, 2))],
        );
        assert_eq!(csw(s), (0x108, END, 0));
        assert_eq!(woken.load(Ordering::SeqCst), 1);
        // The synchronization fails at the writer: unit check for the
        // ending, equipment check in the sense, and the track is kept.
        fails.store(true, Ordering::SeqCst);
        assert!(matches!(formatting(&mut d, 3), Start::Owed(_)));
        assert!(writer.commit());
        assert_eq!(d.committed(), Some(Some(unit::UNIT_CHECK)));
        assert!(d.flush(Some(std::time::Instant::now())).failure.is_some());
        // The Sense that reads it changed no track: it ends at once, as
        // a Sense does, and leaves nothing to the writer. The track is
        // tried again by the write-back.
        let woken_before = woken.load(Ordering::SeqCst);
        let (s, mem) = run(&mut d, &[ccw(0x04, 0x2000, 0, 24)], &[]);
        assert_eq!(csw(s), (0x108, END, 0));
        assert_eq!(bytes(&mem, 0x2000, 1), [EQUIPMENT_CHECK]);
        assert_eq!(woken.load(Ordering::SeqCst), woken_before);
        assert!(!writer.commit());
        assert!(d.flush(Some(std::time::Instant::now())).failure.is_some());
        fails.store(false, Ordering::SeqCst);
        assert!(d.flush(Some(std::time::Instant::now())).failure.is_none());
        // The writer leaves: the drive commits itself again.
        writer.leave();
        let woken_before = woken.load(Ordering::SeqCst);
        format(&mut d, 4);
        assert_eq!(woken.load(Ordering::SeqCst), woken_before);
        assert_eq!(d.committed(), Some(None));
        // An image synchronized at an interval, or never, is written
        // through by the drive: that is short.
        for fsync in [
            Fsync::Within(std::time::Duration::from_secs(5)),
            Fsync::Never,
        ] {
            let header = Header {
                heads: 19,
                track_size: 13312,
                device_type: 0x30,
                serial: *b"000000000001",
            };
            let mut image = CkdImage::create_compressed(
                Disk::default(),
                header,
                3,
                ferrite_media::ckd::Format::Compressed,
                ferrite_media::ckd::Compression::Zlib,
            )
            .unwrap();
            image.set_fsync(fsync, Arc::new(|| Ok(())));
            let mut d = Dasd::new(image, IBM_3330, 1).unwrap();
            let writer = d.compactor().expect("a compressed image");
            let waiting = Arc::new(AtomicBool::new(false));
            writer.serve(
                Arc::clone(&waiting),
                Arc::new(|| panic!("nothing is handed over")),
            );
            format(&mut d, 1);
            assert!(!writer.commit());
            assert!(!waiting.load(Ordering::SeqCst));
            // The writer's pass over the drive stops after a track for
            // a commit that waits, another drive's, and says so.
            format(&mut d, 2);
            waiting.store(true, Ordering::SeqCst);
            assert!(writer.compact(None).paused);
            waiting.store(false, Ordering::SeqCst);
            assert!(!writer.compact(None).paused);
        }
    }

    /// A drive with a compressed image gives the writer of its storage
    /// control what packs the image: the tracks its programs wrote, which
    /// are in the file unpacked at each program's end (D81). An
    /// uncompressed image has nothing to pack.
    #[test]
    fn a_drive_s_compactor_packs_what_its_programs_wrote() {
        use std::sync::atomic::Ordering;
        let header = Header {
            heads: 19,
            track_size: 13312,
            device_type: 0x30,
            serial: *b"000000000001",
        };
        let plain = CkdImage::create(Disk::default(), header.clone(), 3).unwrap();
        let mut d = Dasd::new(plain, IBM_3330, 1).unwrap();
        assert!(d.compactor().is_none());
        let disk = Disk::default();
        let image = CkdImage::create_compressed(
            disk.clone(),
            header,
            3,
            ferrite_media::ckd::Format::Compressed,
            ferrite_media::ckd::Compression::Zlib,
        )
        .unwrap();
        let mut d = Dasd::new(image, IBM_3330, 1).unwrap();
        let packs = d.compactor().expect("a compressed image is packed");
        // Nothing written: nothing to pack, and no write is tried.
        disk.fail.store(true, Ordering::Relaxed);
        assert_eq!(packs.compact(None), Compacted::default());
        disk.fail.store(false, Ordering::Relaxed);
        let before = std::time::Instant::now();
        // A record of 400 equal bytes on head 1, which packs well.
        let mut record = vec![0, 0, 0, 1, 1, 0, 0x01, 0x90];
        record.extend([0xC1; 400]);
        let (s, _) = run(
            &mut d,
            &[
                ccw(0x07, 0x1000, CC, 6),
                ccw(0x31, 0x1008, CC, 5),
                ccw(0x08, 0x108, 0, 0),
                ccw(0x1D, 0x1100, 0, 408),
            ],
            &[
                (0x1000, &seek_arg(0, 1)),
                (0x1008, &[0, 0, 0, 1, 0]),
                (0x1100, &record),
            ],
        );
        assert_eq!(csw(s), (0x120, END, 0));
        // The track is in the file, unpacked. What was written after a
        // time is not packed for it; packing fails with the host's error.
        disk.fail.store(true, Ordering::Relaxed);
        assert_eq!(packs.compact(Some(before)), Compacted::default());
        assert_eq!(packs.compact(None).packing.as_deref(), Some("disk full"));
        // The disk works again: the track is packed, and nothing is left.
        disk.fail.store(false, Ordering::Relaxed);
        assert_eq!(packs.compact(None), Compacted::default());
        disk.fail.store(true, Ordering::Relaxed);
        assert_eq!(packs.compact(None), Compacted::default());
        disk.fail.store(false, Ordering::Relaxed);
        // The drive reads what the writer packed.
        let (s, _) = run(
            &mut d,
            &[ccw(0x07, 0x1000, 0, 6)],
            &[(0x1000, &seek_arg(0, 1))],
        );
        assert_eq!(csw(s), (0x108, END, 0));
        let mut image = d.into_image();
        let t = Track::parse(&image.read_track(0, 1).unwrap()).unwrap();
        assert_eq!(t.records.len(), 2);
        assert_eq!(t.records[1].data, [0xC1; 400]);
    }

    /// A compressed image that a run left open (its option "opened" on:
    /// the run was killed) is closed by the next run's drive even if that
    /// writes nothing, as a CFBA image is (D140); a read-only drive (D141)
    /// leaves the file as it is.
    #[test]
    fn a_compressed_image_left_open_is_closed() {
        let header = Header {
            heads: 19,
            track_size: 13312,
            device_type: 0x30,
            serial: *b"000000000001",
        };
        let disk = Disk::default();
        let image = CkdImage::create_compressed(
            disk.clone(),
            header,
            3,
            ferrite_media::ckd::Format::Compressed,
            ferrite_media::ckd::Compression::Zlib,
        )
        .unwrap();
        let mut d = Dasd::new(image, IBM_3330, 1).unwrap();
        format(&mut d, 1);
        assert_eq!(d.close(), None);
        drop(d);
        // The option "opened": byte 3 of the compressed device header,
        // after the device header's 512 bytes.
        let bytes = || disk.data.lock().unwrap().get_ref().clone();
        let opened = |b: &[u8]| b[515] & 0x80 != 0;
        assert!(!opened(&bytes()));
        // The file as a killed run leaves it.
        disk.data.lock().unwrap().get_mut()[515] |= 0x80;
        let left = bytes();
        // A read-only drive reads it and writes nothing.
        let image = CkdImage::open(disk.clone()).unwrap();
        assert!(image.not_closed());
        let mut d = Dasd::new(image, IBM_3330, 1).unwrap().with_read_only();
        let (s, _) = run(
            &mut d,
            &[ccw(0x07, 0x1000, 0, 6)],
            &[(0x1000, &seek_arg(0, 1))],
        );
        assert_eq!(csw(s), (0x108, END, 0));
        assert_eq!(d.close(), None);
        drop(d);
        assert_eq!(bytes(), left);
        // A drive that may write closes it, though its program writes
        // nothing; the track is still there.
        let image = CkdImage::open(disk.clone()).unwrap();
        let mut d = Dasd::new(image, IBM_3330, 1).unwrap();
        let (s, _) = run(
            &mut d,
            &[ccw(0x07, 0x1000, 0, 6)],
            &[(0x1000, &seek_arg(0, 1))],
        );
        assert_eq!(csw(s), (0x108, END, 0));
        assert_eq!(d.close(), None);
        drop(d);
        assert!(!opened(&bytes()));
        let mut again = CkdImage::open(disk.clone()).unwrap();
        assert!(!again.not_closed());
        let t = Track::parse(&again.read_track(0, 1).unwrap()).unwrap();
        assert_eq!(t.records.len(), 3);
    }

    /// Space Count ([3599] pp. 38, 39; [1592] p. 27; [3880] p. 4-11): the
    /// next count is spaced over and the program's lengths go to the Read
    /// Key and Data or Read Data right after it; R0's count when not
    /// chained from a read, write or search; on the 3830 not after a
    /// format write, and no write or Set File Mask after it; none on the
    /// 3990.
    #[test]
    fn space_count() {
        let mut d = drive();
        format(&mut d, 1);
        format(&mut d, 2);
        // Search ID Equal R`r` on head `h`, `space` and `next`.
        let after = |d: &mut Drive, h: u8, r: u8, space: [u8; 8], next: [u8; 8], arg: &[u8]| {
            run(
                d,
                &[
                    ccw(0x07, 0x1000, CC, 6),
                    ccw(0x31, 0x1008, CC, 5),
                    ccw(0x08, 0x108, 0, 0),
                    space,
                    next,
                ],
                &[
                    (0x1000, &seek_arg(0, u16::from(h))),
                    (0x1008, &[0, 0, 0, h, r]),
                    (0x1010, arg),
                ],
            )
        };
        let space = ccw(0x0F, 0x1010, CC, 3);
        let read_kd = ccw(0x0E, 0x3000, SLI, 7);
        // R2's count, its lengths given: Read Key and Data reads it.
        let (s, mem) = after(&mut d, 1, 1, space, read_kd, &[4, 0, 3]);
        assert_eq!(csw(s), (0x128, END, 0));
        assert_eq!(
            bytes(&mem, 0x3000, 7),
            [0xD2, 0xC5, 0xE8, 0xF2, 0xC1, 0xC2, 0xC3]
        );
        // No lengths sent (one byte, zero): unit exception, as for a
        // record without data.
        let short = ccw(0x0F, 0x1010, CC | SLI, 1);
        let (s, _) = after(&mut d, 1, 1, short, read_kd, &[0]);
        assert_eq!(csw(s).1, END | unit::UNIT_EXCEPTION);
        // Other lengths than the record's: data check.
        let (s, _) = after(&mut d, 1, 1, space, read_kd, &[4, 0, 9]);
        assert_eq!(csw(s).1, END | unit::UNIT_CHECK);
        assert_eq!(sense(&mut d)[0], DATA_CHECK);
        // Chained from Read Count and from Write Data: the next count.
        for (first, arg) in [
            (ccw(0x12, 0x3100, CC, 8), &[0u8; 0][..]),
            (
                ccw(0x05, 0x1018, CC, 5),
                &[0xC8, 0xC5, 0xD3, 0xD3, 0xD6][..],
            ),
        ] {
            let (s, mem) = run(
                &mut d,
                &[
                    ccw(0x07, 0x1000, CC, 6),
                    ccw(0x31, 0x1008, CC, 5),
                    ccw(0x08, 0x108, 0, 0),
                    first,
                    space,
                    read_kd,
                ],
                &[
                    (0x1000, &seek_arg(0, 1)),
                    (0x1008, &[0, 0, 0, 1, if first[0] == 0x12 { 0 } else { 1 }]),
                    (0x1010, &[4, 0, 3]),
                    (0x1018, arg),
                ],
            );
            assert_eq!(csw(s), (0x130, END, 0), "{:02X}", first[0]);
            assert_eq!(bytes(&mem, 0x3000, 4), [0xD2, 0xC5, 0xE8, 0xF2]);
        }
        // After a No-op, not chained: R0's count again (chained after R2,
        // it would find none).
        let (s, mem) = run(
            &mut d,
            &[
                ccw(0x07, 0x1000, CC, 6),
                ccw(0x31, 0x1008, CC, 5),
                ccw(0x08, 0x108, 0, 0),
                ccw(0x03, 0, CC, 1),
                ccw(0x0F, 0x1010, CC, 3),
                ccw(0x12, 0x3000, 0, 8),
            ],
            &[
                (0x1000, &seek_arg(0, 1)),
                (0x1008, &[0, 0, 0, 1, 2]),
                (0x1010, &[0, 0, 8]),
            ],
        );
        assert_eq!(csw(s), (0x130, END, 0));
        assert_eq!(bytes(&mem, 0x3000, 8), [0, 0, 0, 1, 1, 0, 0, 5]);
        // The lengths go to the next command only: after a Read Sector,
        // Read Data takes R1 as it is.
        let (s, mem) = run(
            &mut d,
            &[
                ccw(0x07, 0x1000, CC, 6),
                ccw(0x31, 0x1008, CC, 5),
                ccw(0x08, 0x108, 0, 0),
                ccw(0x0F, 0x1010, CC | SLI, 1),
                ccw(0x22, 0x3100, CC, 1),
                ccw(0x06, 0x3000, 0, 5),
            ],
            &[
                (0x1000, &seek_arg(0, 1)),
                (0x1008, &[0, 0, 0, 1, 1]),
                (0x1010, &[0]),
            ],
        );
        assert_eq!(csw(s), (0x130, END, 0));
        assert_eq!(bytes(&mem, 0x3000, 5), [0xC8, 0xC5, 0xD3, 0xD3, 0xD6]);
        // Nor into the next chain: a chain that ends with the Space
        // Count, then Read Data alone reads R1.
        let (s, _) = after(&mut d, 1, 1, ccw(0x0F, 0x1010, SLI, 1), read_kd, &[0]);
        assert_eq!(csw(s), (0x120, END, 0));
        let (s, mem) = run(&mut d, &[ccw(0x06, 0x3000, 0, 5)], &[]);
        assert_eq!(csw(s), (0x108, END, 0));
        assert_eq!(bytes(&mem, 0x3000, 5), [0xC8, 0xC5, 0xD3, 0xD3, 0xD6]);
        // Space Count ends with channel end and device end.
        let (s, _) = after(&mut d, 1, 1, ccw(0x0F, 0x1010, 0, 3), read_kd, &[4, 0, 3]);
        assert_eq!(csw(s), (0x120, END, 0));
        // Not chained from a read, write or search: R0's count, so that a
        // Read Count reads R1's.
        let (s, mem) = run(
            &mut d,
            &[
                ccw(0x07, 0x1000, CC, 6),
                ccw(0x0F, 0x1010, CC, 3),
                ccw(0x12, 0x3000, 0, 8),
            ],
            &[(0x1000, &seek_arg(0, 1)), (0x1010, &[0, 0, 8])],
        );
        assert_eq!(csw(s), (0x118, END, 0));
        assert_eq!(bytes(&mem, 0x3000, 8), [0, 0, 0, 1, 1, 0, 0, 5]);
        // After the last record: invalid track format.
        let (s, _) = after(&mut d, 1, 2, ccw(0x0F, 0x1010, 0, 3), read_kd, &[0, 0, 8]);
        assert_eq!(csw(s), (0x120, END | unit::UNIT_CHECK, 0));
        assert_eq!(sense(&mut d)[1], INVALID_TRACK_FORMAT);
        // No write and no Set File Mask after a Space Count.
        for next in [ccw(0x05, 0x3000, 0, 3), ccw(0x1F, 0x3000, 0, 1)] {
            let (s, _) = after(&mut d, 1, 1, space, next, &[4, 0, 3]);
            assert_eq!(csw(s), (0x128, unit::UNIT_CHECK, 0), "{:02X}", next[0]);
            let s = sense(&mut d);
            assert_eq!((s[0], s[7]), (COMMAND_REJECT, message::INVALID_SEQUENCE));
        }
        // Not after a format write (here Write CKD of R1 on head 2).
        let r1 = [0, 0, 0, 2, 1, 0, 0, 5, 0xC8, 0xC5, 0xD3, 0xD3, 0xD6];
        let (s, _) = run(
            &mut d,
            &[
                ccw(0x07, 0x1000, CC, 6),
                ccw(0x31, 0x1008, CC, 5),
                ccw(0x08, 0x108, 0, 0),
                ccw(0x1D, 0x1100, CC, 13),
                ccw(0x0F, 0x1010, 0, 3),
            ],
            &[
                (0x1000, &seek_arg(0, 2)),
                (0x1008, &[0, 0, 0, 2, 0]),
                (0x1010, &[0, 0, 5]),
                (0x1100, &r1),
            ],
        );
        assert_eq!(csw(s), (0x128, unit::UNIT_CHECK, 0));
        let s = sense(&mut d);
        assert_eq!((s[0], s[7]), (COMMAND_REJECT, message::INVALID_SEQUENCE));
        // The 3880: no lengths sent is a data check too.
        let mut d = drive_3350();
        format(&mut d, 1);
        let (s, _) = after(&mut d, 1, 1, short, read_kd, &[0]);
        assert_eq!(csw(s).1, END | unit::UNIT_CHECK);
        assert_eq!(sense(&mut d)[0], DATA_CHECK);
        // The 3990: command reject.
        let header = Header {
            heads: 15,
            track_size: 56832,
            device_type: 0x90,
            serial: *b"000000000004",
        };
        let image = CkdImage::create(Cursor::new(Vec::new()), header, 3).unwrap();
        let mut d = Dasd::new(image, IBM_3390, 0).unwrap();
        let (s, _) = run(&mut d, &[ccw(0x0F, 0x1010, 0, 3)], &[(0x1010, &[0, 0, 8])]);
        assert!(matches!(
            s,
            Start::Rejected {
                unit: unit::UNIT_CHECK,
                ..
            }
        ));
        let mut b = [0u8; 32];
        let (_, mem) = run(&mut d, &[ccw(0x04, 0x2000, 0, 32)], &[]);
        mem.read(0x2000, &mut b).unwrap();
        assert_eq!((b[0], b[7]), (COMMAND_REJECT, message::INVALID_COMMAND));
        // Device Reserve and Unconditional Reserve on the 3380 on the 3990:
        // taken, with or without the switch asked for, as the 3990's
        // reference has them (GA32-0099-06 4.12.1, 4.12.3; D135).
        let header = Header {
            heads: 15,
            track_size: 47616,
            device_type: 0x80,
            serial: *b"000000000006",
        };
        let image = CkdImage::create(Cursor::new(Vec::new()), header, 3).unwrap();
        let mut d = Dasd::new(image, on_3990(IBM_3380), 0)
            .unwrap()
            .with_channel_switch();
        for command in [0xB4, 0x14] {
            let (s, _) = run(&mut d, &[ccw(command, 0x2000, 0, 32)], &[]);
            assert_eq!(csw(s), (0x108, END, 0), "{command:02X}");
            assert!(d.reserved());
            csw(run(&mut d, &[ccw(0x94, 0x2000, 0, 32)], &[]).0);
            assert!(!d.reserved());
        }
    }

    /// Space Count on the 2314 ([3599] pp. 38, 39): also after a format
    /// write; after the last record no record found.
    #[test]
    fn space_count_on_the_2314() {
        let mut d = drive_2314();
        format(&mut d, 1);
        let r1 = [0, 0, 0, 1, 1, 0, 0, 5, 0xC8, 0xC5, 0xD3, 0xD3, 0xD6];
        // Write CKD of R1 after R0, Space Count: R2 is gone with the
        // format write, so no record found (byte 1 bit 4).
        let (s, _) = run(
            &mut d,
            &[
                ccw(0x07, 0x1000, CC, 6),
                ccw(0x31, 0x1008, CC, 5),
                ccw(0x08, 0x108, 0, 0),
                ccw(0x1D, 0x1100, CC, 13),
                ccw(0x0F, 0x1010, 0, 3),
            ],
            &[
                (0x1000, &seek_arg(0, 1)),
                (0x1008, &[0, 0, 0, 1, 0]),
                (0x1010, &[0, 0, 5]),
                (0x1100, &r1),
            ],
        );
        assert_eq!(csw(s), (0x128, END | unit::UNIT_CHECK, 0));
        assert_eq!(sense(&mut d)[..2], [0, NO_RECORD_FOUND]);
        // Not chained from a search: R0, then Read Data of R1 with its
        // lengths after a second Space Count.
        let (s, mem) = run(
            &mut d,
            &[
                ccw(0x07, 0x1000, CC, 6),
                ccw(0x0F, 0x1010, CC, 3),
                ccw(0x0F, 0x1018, CC, 3),
                ccw(0x06, 0x3000, 0, 5),
            ],
            &[
                (0x1000, &seek_arg(0, 1)),
                (0x1010, &[0, 0, 8]),
                (0x1018, &[0, 0, 5]),
            ],
        );
        assert_eq!(csw(s), (0x120, END, 0));
        assert_eq!(bytes(&mem, 0x3000, 5), [0xC8, 0xC5, 0xD3, 0xD3, 0xD6]);
        // Set File Mask after it: not refused on the 2314.
        let (s, _) = run(
            &mut d,
            &[
                ccw(0x07, 0x1000, CC, 6),
                ccw(0x0F, 0x1010, CC, 3),
                ccw(0x1F, 0x1018, 0, 1),
            ],
            &[
                (0x1000, &seek_arg(0, 1)),
                (0x1010, &[0, 0, 8]),
                (0x1018, &[0]),
            ],
        );
        assert_eq!(csw(s), (0x118, END, 0));
    }

    /// Search Key and Data, the 2314's file scan ([3599] pp. 36-38, 49,
    /// 66): key and data against the argument, X'FF' not compared; equal,
    /// high, high or equal; multitrack; through the overflow segments;
    /// afterwards the data area is passed. Not on the 3830.
    #[test]
    fn search_key_and_data() {
        let mut d = drive_2314();
        format(&mut d, 1);
        // Seek head `h`, the search in a loop, a No-op: the CSW's address
        // and unit status. SLI, as records differ in length.
        let search = |d: &mut Drive, command: u8, h: u16, arg: &[u8]| {
            let (s, _) = run(
                d,
                &[
                    ccw(0x07, 0x1000, CC, 6),
                    ccw(command, 0x1100, CC | SLI, arg.len() as u16),
                    ccw(0x08, 0x108, 0, 0),
                    ccw(0x03, 0, 0, 1),
                ],
                &[(0x1000, &seek_arg(0, h)), (0x1100, arg)],
            );
            let (address, unit, _) = csw(s);
            (address, unit)
        };
        let found = (0x120, END);
        let missed = (0x110, END | unit::UNIT_CHECK);
        let key_data = [0xD2, 0xC5, 0xE8, 0xF2, 0xC1, 0xC2, 0xC3];
        assert_eq!(search(&mut d, 0x2D, 1, &key_data), found);
        let mut other = key_data;
        other[6] = 0xC4;
        assert_eq!(search(&mut d, 0x2D, 1, &other), missed);
        assert_eq!(sense(&mut d)[1], NO_RECORD_FOUND);
        // X'FF' in the argument is not compared.
        let masked = [0xD2, 0xC5, 0xE8, 0xF2, 0xFF, 0xC2, 0xFF];
        assert_eq!(search(&mut d, 0x2D, 1, &masked), found);
        // R1 has no key: its data.
        let hello = [0xC8, 0xC5, 0xD3, 0xD3, 0xD6];
        assert_eq!(search(&mut d, 0x2D, 1, &hello), found);
        // High: R2 is higher than "KEY1ABC", not than itself; high or
        // equal takes it; a masked byte is not the first that differs.
        let mut lower = key_data;
        lower[3] = 0xF1;
        assert_eq!(search(&mut d, 0x4D, 1, &lower), found);
        assert_eq!(search(&mut d, 0x4D, 1, &key_data), missed);
        assert_eq!(search(&mut d, 0x6D, 1, &key_data), found);
        let mut skipped = key_data;
        skipped[3] = 0xFF;
        skipped[6] = 0xC2;
        assert_eq!(search(&mut d, 0x4D, 1, &skipped), found);
        // Multitrack from head 0 (R0 only) to head 1.
        assert_eq!(search(&mut d, 0x2D, 0, &key_data), missed);
        assert_eq!(search(&mut d, 0xAD, 0, &key_data), found);
        assert_eq!(d.position(), (0, 1));
        assert_eq!(search(&mut d, 0xCD, 0, &lower), found);
        assert_eq!(search(&mut d, 0xED, 0, &key_data), found);
        // After R1's data area: Read Data reads R2's.
        let (s, mem) = run(
            &mut d,
            &[
                ccw(0x07, 0x1000, CC, 6),
                ccw(0x2D, 0x1100, CC | SLI, 5),
                ccw(0x08, 0x108, 0, 0),
                ccw(0x06, 0x3000, 0, 3),
            ],
            &[(0x1000, &seek_arg(0, 1)), (0x1100, &hello)],
        );
        assert_eq!(csw(s), (0x120, END, 0));
        assert_eq!(bytes(&mem, 0x3000, 3), [0xC1, 0xC2, 0xC3]);
        // An overflow record over heads 3 and 4: key, first and second
        // data area.
        let first: Vec<u8> = [&[0u8, 0, 0, 3, 1, 2, 0, 100][..], b"KY", &[1u8; 100]].concat();
        let second: Vec<u8> = [&[0u8, 0, 0, 4, 1, 0, 0, 200][..], &[2u8; 200]].concat();
        for (h, command, rec) in [(3u8, 0x01, &first), (4, 0x1D, &second)] {
            let (s, _) = run(
                &mut d,
                &[
                    ccw(0x07, 0x1000, CC, 6),
                    ccw(0x31, 0x1008, CC, 5),
                    ccw(0x08, 0x108, 0, 0),
                    ccw(command, 0x1200, 0, rec.len() as u16),
                ],
                &[
                    (0x1000, &seek_arg(0, u16::from(h))),
                    (0x1008, &[0, 0, 0, h, 0]),
                    (0x1200, rec),
                ],
            );
            assert_eq!(csw(s).1, END, "head {h}");
        }
        let whole: Vec<u8> = [&b"KY"[..], &[1u8; 100], &[2u8; 200]].concat();
        assert_eq!(search(&mut d, 0x2D, 3, &whole), found);
        assert_eq!(d.position(), (0, 4));
        let mut last = whole.clone();
        last[301] = 3;
        assert_eq!(search(&mut d, 0x4D, 3, &last), missed);
        assert_eq!(search(&mut d, 0x2D, 3, &last), missed);
        // The first difference decides, here in the first segment (the
        // record high), not one in the second (the record low).
        let mixed: Vec<u8> = [&b"KY"[..], &[0u8; 100], &[3u8; 200]].concat();
        assert_eq!(search(&mut d, 0x4D, 3, &mixed), found);
        // Of an overflow segment only the data area is compared, even
        // where it has a key (heads 5 and 6).
        let first: Vec<u8> = [&[0u8, 0, 0, 5, 1, 2, 0, 100][..], b"KY", &[1u8; 100]].concat();
        let second: Vec<u8> = [&[0u8, 0, 0, 6, 1, 2, 0, 200][..], b"QQ", &[2u8; 200]].concat();
        for (h, command, rec) in [(5u8, 0x01, &first), (6, 0x1D, &second)] {
            let (s, _) = run(
                &mut d,
                &[
                    ccw(0x07, 0x1000, CC, 6),
                    ccw(0x31, 0x1008, CC, 5),
                    ccw(0x08, 0x108, 0, 0),
                    ccw(command, 0x1200, 0, rec.len() as u16),
                ],
                &[
                    (0x1000, &seek_arg(0, u16::from(h))),
                    (0x1008, &[0, 0, 0, h, 0]),
                    (0x1200, rec),
                ],
            );
            assert_eq!(csw(s).1, END, "head {h}");
        }
        assert_eq!(search(&mut d, 0x2D, 5, &whole), found);
        assert_eq!(d.position(), (0, 6));
        // An overflow segment on the last track (head 19): end of
        // cylinder, overflow incomplete, and in sense byte 5 the Continue
        // Scan command for the comparison so far ([3599] p. 27).
        let segment: Vec<u8> = [&[0u8, 0, 0, 19, 1, 2, 0, 100][..], b"KY", &[1u8; 100]].concat();
        let (s, _) = run(
            &mut d,
            &[
                ccw(0x07, 0x1000, CC, 6),
                ccw(0x31, 0x1008, CC, 5),
                ccw(0x08, 0x108, 0, 0),
                ccw(0x01, 0x1200, 0, segment.len() as u16),
            ],
            &[
                (0x1000, &seek_arg(0, 19)),
                (0x1008, &[0, 0, 0, 19, 0]),
                (0x1200, &segment),
            ],
        );
        assert_eq!(csw(s).1, END);
        let arg = |b: u8| [&b"KY"[..], &[b; 100]].concat();
        for (command, arg, restart) in [
            (0x2D, arg(1), 0x25),
            (0x4D, arg(1), 0x45),
            (0x6D, arg(1), 0x65),
            (0xAD, arg(0), 0x55),
            (0x4D, arg(0), 0x75),
            (0x6D, arg(2), 0x55),
        ] {
            assert_eq!(search(&mut d, command, 19, &arg), missed, "{command:02X}");
            let s = sense(&mut d);
            assert_eq!(
                (s[1], s[3], s[5]),
                (END_OF_CYLINDER | OPERATION_INCOMPLETE, 0x44, restart),
                "{command:02X}"
            );
        }
        // The 3830 does not have it.
        let mut d = drive();
        let (s, _) = run(&mut d, &[ccw(0x2D, 0x1100, 0, 5)], &[(0x1100, &hello)]);
        assert!(matches!(
            s,
            Start::Rejected {
                unit: unit::UNIT_CHECK,
                ..
            }
        ));
        let s = sense(&mut d);
        assert_eq!((s[0], s[7]), (COMMAND_REJECT, message::INVALID_COMMAND));
    }

    /// Continue Scan on the 2314 (D202; [3599] pp. 27, 49-51, 66): a
    /// Search Key and Data that a file mask stops at the head switch, and
    /// its restart by Continue Scan with the rest of the argument; each
    /// code's status, X'FF' not compared, a short count, the multitrack
    /// forms, no chaining requirements, sense byte 5 when a Continue Scan
    /// is stopped in turn. Not on the 3830. Hercules rejects them (H210).
    #[test]
    fn continue_scan() {
        let mut d = drive_2314();
        // An overflow record over heads 3 and 4: key "KY", first data area
        // of 100 bytes of 1, second of 200 bytes of 2 (p. 49).
        let first: Vec<u8> = [&[0u8, 0, 0, 3, 1, 2, 0, 100][..], b"KY", &[1u8; 100]].concat();
        let second: Vec<u8> = [&[0u8, 0, 0, 4, 1, 0, 0, 200][..], &[2u8; 200]].concat();
        for (h, command, rec) in [(3u8, 0x01, &first), (4, 0x1D, &second)] {
            let (s, _) = run(
                &mut d,
                &[
                    ccw(0x07, 0x1000, CC, 6),
                    ccw(0x31, 0x1008, CC, 5),
                    ccw(0x08, 0x108, 0, 0),
                    ccw(command, 0x1200, 0, rec.len() as u16),
                ],
                &[
                    (0x1000, &seek_arg(0, u16::from(h))),
                    (0x1008, &[0, 0, 0, h, 0]),
                    (0x1200, rec),
                ],
            );
            assert_eq!(csw(s).1, END, "head {h}");
        }
        // Seek head `h`, Set File Mask `mask` (X'18' permits no head
        // switch, p. 28), the command in a search loop, a No-op: the CSW's
        // address, unit status and residual count.
        let scan = |d: &mut Drive, h: u16, mask: u8, command: u8, arg: &[u8]| {
            let (s, _) = run(
                d,
                &[
                    ccw(0x07, 0x1000, CC, 6),
                    ccw(0x1F, 0x1008, CC, 1),
                    ccw(command, 0x1100, CC | SLI, arg.len() as u16),
                    ccw(0x08, 0x110, 0, 0),
                    ccw(0x03, 0, 0, 1),
                ],
                &[(0x1000, &seek_arg(0, h)), (0x1008, &[mask]), (0x1100, arg)],
            );
            match s {
                Start::Completed(c) => (c.ccw_address, c.unit, c.count),
                other => panic!("{other:?}"),
            }
        };
        let ends = |d: &mut Drive, h: u16, mask: u8, command: u8, arg: &[u8]| {
            let (address, unit, _) = scan(d, h, mask, command, arg);
            (address, unit)
        };
        let found = (0x128, END);
        let missed = (0x118, END | unit::UNIT_CHECK);
        let stopped = |d: &mut Drive, restart: u8| {
            let s = sense(d);
            assert_eq!(
                (s[1], s[5]),
                (FILE_PROTECTED | OPERATION_INCOMPLETE, restart),
                "{restart:02X}"
            );
        };
        // The Search Key and Data stops at the head switch with 200 bytes
        // of its argument left, Continue Scan X'25' in sense byte 5 (p. 27).
        let whole: Vec<u8> = [&b"KY"[..], &[1u8; 100], &[2u8; 200]].concat();
        assert_eq!(
            scan(&mut d, 3, 0x18, 0x2D, &whole),
            (0x118, END | unit::UNIT_CHECK, 200)
        );
        stopped(&mut d, 0x25);
        // The program goes on at the next head with the rest: R1's data
        // area there, the record's last segment.
        let rest = &whole[102..];
        assert_eq!(ends(&mut d, 4, 0, 0x25, rest), found);
        assert_eq!(d.position(), (0, 4));
        // Each code against the rest (p. 66; p. 27 for what each continues).
        let mut low = rest.to_vec();
        low[199] = 1;
        let mut high = rest.to_vec();
        high[199] = 3;
        for (command, arg, satisfied) in [
            (0x25, rest, true),
            (0x25, &high[..], false),
            (0x45, &low[..], true),
            (0x45, rest, false),
            (0x65, rest, true),
            (0x65, &low[..], true),
            (0x65, &high[..], false),
            // Not Set Status Modifier: decided unsatisfied before.
            (0x55, rest, false),
            (0x55, &low[..], false),
            // Set Status Modifier: decided satisfied before; X'35' as X'75'
            // (model choice, D202 Q3).
            (0x75, &high[..], true),
            (0x75, rest, true),
            (0x35, &high[..], true),
        ] {
            if satisfied {
                assert_eq!(ends(&mut d, 4, 0, command, arg), found, "{command:02X}");
            } else {
                assert_eq!(ends(&mut d, 4, 0, command, arg), missed, "{command:02X}");
                assert_eq!(sense(&mut d)[1], NO_RECORD_FOUND, "{command:02X}");
            }
        }
        // X'FF' is not compared, and no more bytes than the count gives
        // (Fig. 44).
        let mut masked = high.clone();
        masked[199] = 0xFF;
        assert_eq!(ends(&mut d, 4, 0, 0x25, &masked), found);
        assert_eq!(ends(&mut d, 4, 0, 0x25, &high[..10]), found);
        // No key is compared: the data area of head 3's R1, and through
        // the overflow segment (pp. 49, 50).
        assert_eq!(ends(&mut d, 3, 0, 0x25, &whole[2..]), found);
        assert_eq!(d.position(), (0, 4));
        assert_eq!(ends(&mut d, 3, 0, 0x25, &whole[..300]), missed);
        // Multitrack, as the multitrack Read Data (model choice, D202
        // Q4): from head 2, which has R0 only, to head 3's R1.
        let unit_check = |e: (u32, u8)| e.1 == END | unit::UNIT_CHECK;
        assert!(unit_check(ends(&mut d, 2, 0, 0x25, &whole[2..])));
        let lower: Vec<u8> = [&[1u8; 100][..], &low].concat();
        for (command, arg) in [
            (0xA5, &whole[2..]),
            (0xC5, &lower[..]),
            (0xE5, &whole[2..]),
            (0xF5, &whole[2..]),
            (0xB5, &whole[2..]),
        ] {
            assert_eq!(ends(&mut d, 2, 0, command, arg), found, "{command:02X}");
            assert_eq!(d.position(), (0, 4), "{command:02X}");
        }
        assert!(unit_check(ends(&mut d, 2, 0, 0xD5, &whole[2..])));
        // Stopped at the head switch in turn: sense byte 5 for the
        // comparison so far (D202 Q6).
        for (command, first, restart) in [
            (0x25, 1u8, 0x25),
            (0x45, 1, 0x45),
            (0x65, 1, 0x65),
            (0x45, 0, 0x75),
            (0x25, 0, 0x55),
            (0x55, 1, 0x55),
            (0x75, 1, 0x75),
            (0x35, 1, 0x75),
        ] {
            let arg = [&[first; 100][..], rest].concat();
            let ending = scan(&mut d, 3, 0x18, command, &arg);
            assert_eq!(
                ending,
                (0x118, END | unit::UNIT_CHECK, 200),
                "{command:02X}"
            );
            stopped(&mut d, restart);
        }
        // No chaining requirements (p. 50): first in the chain.
        let (s, _) = run(
            &mut d,
            &[
                ccw(0x25, 0x1100, CC | SLI, 1),
                ccw(0x08, 0x100, 0, 0),
                ccw(0x03, 0, 0, 1),
            ],
            &[(0x1100, &[0xFF])],
        );
        assert_eq!(csw(s), (0x118, END, 0));
        // The 3830 does not have it.
        let mut d = drive();
        for command in [0x25, 0x35, 0x45, 0x55, 0x65, 0x75, 0xA5, 0xF5] {
            let (s, _) = run(&mut d, &[ccw(command, 0x1100, 0, 1)], &[(0x1100, &[0])]);
            assert!(
                matches!(
                    s,
                    Start::Rejected {
                        unit: unit::UNIT_CHECK,
                        ..
                    }
                ),
                "{command:02X}"
            );
            let s = sense(&mut d);
            assert_eq!((s[0], s[7]), (COMMAND_REJECT, message::INVALID_COMMAND));
        }
    }

    /// Device Reserve and Device Release with a channel-switch feature
    /// ([3599] pp. 52-54; [1592] pp. 51, 52; [3880] pp. 4-65, 4-68): the
    /// sense bytes as Sense reads them, then reset; not after Set File Mask or,
    /// on the 3830, Space Count; the reservation lasts over chains until
    /// Device Release or a system reset. Unconditional Reserve on the 3880
    /// as the first command only. Without the feature: command reject.
    #[test]
    fn reserve_and_release() {
        let rejected = |s: Start| {
            assert!(matches!(
                s,
                Start::Rejected {
                    unit: unit::UNIT_CHECK,
                    ..
                }
            ))
        };
        // The 2314 without the feature: invalid command.
        let mut d = drive_2314();
        rejected(run(&mut d, &[ccw(0xB4, 0x2000, 0, 6)], &[]).0);
        assert_eq!(sense(&mut d)[..2], [COMMAND_REJECT, 0]);
        // With it: six sense bytes, those of a command reject before.
        let mut d = drive_2314().with_channel_switch();
        rejected(run(&mut d, &[ccw(0x23, 0x2000, 0, 1)], &[]).0);
        let (s, mem) = run(&mut d, &[ccw(0xB4, 0x2000, 0, 6)], &[]);
        assert_eq!(csw(s), (0x108, END, 0));
        assert_eq!(bytes(&mem, 0x2000, 6), [COMMAND_REJECT, 0, 0, 0x40, 2, 0]);
        assert!(d.reserved());
        assert_eq!(sense(&mut d)[0], 0);
        let (s, _) = run(
            &mut d,
            &[ccw(0x07, 0x1000, 0, 6)],
            &[(0x1000, &seek_arg(0, 1))],
        );
        csw(s);
        assert!(d.reserved());
        let (s, mem) = run(&mut d, &[ccw(0x94, 0x2000, 0, 6)], &[]);
        assert_eq!(csw(s), (0x108, END, 0));
        assert_eq!(bytes(&mem, 0x2000, 6), [0, 0, 0, 0x40, 2, 0]);
        assert!(!d.reserved());
        // Not after Set File Mask: invalid sequence (byte 1 bit 3).
        let (s, _) = run(
            &mut d,
            &[ccw(0x1F, 0x1000, CC, 1), ccw(0xB4, 0x2000, 0, 6)],
            &[(0x1000, &[0])],
        );
        assert_eq!(csw(s), (0x110, unit::UNIT_CHECK, 0));
        assert_eq!(sense(&mut d)[..2], [COMMAND_REJECT, 0x10]);
        assert!(!d.reserved());
        // A system reset releases the device.
        csw(run(&mut d, &[ccw(0xB4, 0x2000, 0, 6)], &[]).0);
        assert!(d.reserved());
        Device::reset(&mut d);
        assert!(!d.reserved());
        // Unconditional Reserve is the 3880's.
        rejected(run(&mut d, &[ccw(0x14, 0x2000, 0, 6)], &[]).0);
        assert_eq!(sense(&mut d)[..2], [COMMAND_REJECT, 0]);
        // The 3830: 24 bytes; not after a Space Count.
        let mut d = drive().with_channel_switch();
        format(&mut d, 1);
        let (s, mem) = run(&mut d, &[ccw(0xB4, 0x2000, 0, 24)], &[]);
        assert_eq!(csw(s), (0x108, END, 0));
        assert_eq!(bytes(&mem, 0x2000, 24), sense(&mut d));
        assert!(d.reserved());
        let (s, _) = run(
            &mut d,
            &[
                ccw(0x07, 0x1000, CC, 6),
                ccw(0x0F, 0x1010, CC, 3),
                ccw(0x94, 0x2000, 0, 24),
            ],
            &[(0x1000, &seek_arg(0, 1)), (0x1010, &[0, 0, 8])],
        );
        assert_eq!(csw(s), (0x118, unit::UNIT_CHECK, 0));
        let s = sense(&mut d);
        assert_eq!((s[0], s[7]), (COMMAND_REJECT, message::INVALID_SEQUENCE));
        assert!(d.reserved());
        rejected(run(&mut d, &[ccw(0x14, 0x2000, 0, 24)], &[]).0);
        assert_eq!(sense(&mut d)[7], message::INVALID_COMMAND);
        // The 3880 with the 3350: Unconditional Reserve first in the
        // chain; later, unit check with channel end and device end.
        let mut d = drive_3350();
        rejected(run(&mut d, &[ccw(0x14, 0x2000, 0, 24)], &[]).0);
        let mut d = drive_3350().with_channel_switch();
        let (s, mem) = run(&mut d, &[ccw(0x14, 0x2000, 0, 24)], &[]);
        assert_eq!(csw(s), (0x108, END, 0));
        assert_eq!(bytes(&mem, 0x2000, 24), sense(&mut d));
        assert!(d.reserved());
        csw(run(&mut d, &[ccw(0x94, 0x2000, 0, 24)], &[]).0);
        assert!(!d.reserved());
        // First in a later chain too.
        let (s, _) = run(&mut d, &[ccw(0x14, 0x2000, 0, 24)], &[]);
        assert_eq!(csw(s), (0x108, END, 0));
        csw(run(&mut d, &[ccw(0x94, 0x2000, 0, 24)], &[]).0);
        assert!(!d.reserved());
        let (s, _) = run(
            &mut d,
            &[ccw(0x07, 0x1000, CC, 6), ccw(0x14, 0x2000, 0, 24)],
            &[(0x1000, &seek_arg(0, 1))],
        );
        // No byte transferred: incorrect length besides.
        assert_eq!(
            csw(s),
            (0x110, END | unit::UNIT_CHECK, channel::INCORRECT_LENGTH)
        );
        let s = sense(&mut d);
        assert_eq!((s[0], s[7]), (COMMAND_REJECT, message::INVALID_SEQUENCE));
        assert!(!d.reserved());
    }

    /// A drive as another interface reaches it (D135): the channel program
    /// runs for `1`.
    struct Other<'a>(&'a mut Drive, Interface);

    impl Device for Other<'_> {
        fn execute(&mut self, command: u8, data: &mut dyn DataTransfer) -> u8 {
            self.0.execute_from(self.1, command, data)
        }

        fn deferred(&mut self) -> Option<(u64, u8)> {
            self.0.deferred()
        }

        fn chain_end(&mut self) {
            self.0.chain_end_from(self.1);
        }

        fn status(&mut self) -> Option<u8> {
            let owed = self.0.owed_from(self.1);
            (owed != 0).then_some(owed)
        }

        fn busy_elsewhere(&mut self) -> u8 {
            self.0.busy_from(self.1)
        }

        fn reset(&mut self) {
            self.0.reset_from(self.1);
        }

        fn waiting(&mut self) -> bool {
            self.0.unanswered.contains(&self.1)
        }
    }

    /// A drive reached through two interfaces (D135; GA26-1592-5 p. 74;
    /// GA26-1617-3 p. 67; GA26-1661-9 pp. 2-8, 2-9; GA32-0099-06 2.3.2.3,
    /// 2.3.3.2, 2.7.1): busy alone to the one while the other's program
    /// runs or the drive is reserved to it, a device end owed to each
    /// interface presented busy and told when it is due, a reset releasing
    /// only its own interface's reservation, Unconditional Reserve taking
    /// the drive, and a unit check holding it until the next command.
    #[test]
    fn a_drive_of_two_interfaces() {
        let due = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let told = std::sync::Arc::clone(&due);
        let mut d = drive_3350().with_channel_switch();
        d.on_due(std::sync::Arc::new(move |i| told.lock().unwrap().push(i)));
        let rejected_busy = |s: Start| {
            assert!(matches!(
                s,
                Start::Rejected {
                    unit: unit::BUSY,
                    channel: 0
                }
            ))
        };
        // The other interface reserves the drive: busy alone here, for any
        // command, Device Reserve and Release too; TIO's question as well.
        csw(run(&mut Other(&mut d, 1), &[ccw(0xB4, 0x2000, 0, 24)], &[]).0);
        assert!(d.reserved());
        let seek = seek_arg(0, 1);
        for command in [0x07, 0xB4, 0x94, 0x04] {
            let (s, _) = run(&mut d, &[ccw(command, 0x1000, 0, 6)], &[(0x1000, &seek)]);
            rejected_busy(s);
        }
        assert_eq!(d.busy_elsewhere(), unit::BUSY);
        assert_eq!(Device::status(&mut d), None);
        assert!(due.lock().unwrap().is_empty());
        // Its release frees the drive: the device end owed here is due,
        // once.
        csw(run(&mut Other(&mut d, 1), &[ccw(0x94, 0x2000, 0, 24)], &[]).0);
        assert!(!d.reserved());
        assert_eq!(*due.lock().unwrap(), [LOCAL]);
        assert_eq!(Device::status(&mut d), Some(unit::DEVICE_END));
        assert_eq!(Device::status(&mut d), None);
        assert_eq!(d.busy_elsewhere(), 0);
        csw(run(&mut d, &[ccw(0x07, 0x1000, 0, 6)], &[(0x1000, &seek)]).0);
        // A program of the other interface in progress holds the drive
        // between its commands; its end frees it.
        due.lock().unwrap().clear();
        let mut arg = [0u8; 6];
        arg.copy_from_slice(&seek);
        let status = d.execute_from(1, 0x07, &mut Bytes(arg.to_vec()));
        assert_ne!(status & unit::CHANNEL_END, 0);
        rejected_busy(run(&mut d, &[ccw(0x07, 0x1000, 0, 6)], &[(0x1000, &seek)]).0);
        let _ = d.deferred();
        d.chain_end_from(1);
        assert_eq!(*due.lock().unwrap(), [LOCAL]);
        assert_eq!(d.owed_from(LOCAL), unit::DEVICE_END);
        // The other way round: a reservation here makes the drive busy to
        // the other interface, whose device end is due at the release.
        due.lock().unwrap().clear();
        csw(run(&mut d, &[ccw(0xB4, 0x2000, 0, 24)], &[]).0);
        rejected_busy(
            run(
                &mut Other(&mut d, 1),
                &[ccw(0x07, 0x1000, 0, 6)],
                &[(0x1000, &seek)],
            )
            .0,
        );
        // A reset of the other interface leaves this one's reservation.
        d.reset_from(1);
        assert!(d.reserved());
        rejected_busy(
            run(
                &mut Other(&mut d, 1),
                &[ccw(0x07, 0x1000, 0, 6)],
                &[(0x1000, &seek)],
            )
            .0,
        );
        csw(run(&mut d, &[ccw(0x94, 0x2000, 0, 24)], &[]).0);
        assert_eq!(*due.lock().unwrap(), [1]);
        assert_eq!(d.owed_from(1), unit::DEVICE_END);
        // A reset of the interface that holds the reservation releases it.
        due.lock().unwrap().clear();
        csw(run(&mut Other(&mut d, 1), &[ccw(0xB4, 0x2000, 0, 24)], &[]).0);
        rejected_busy(run(&mut d, &[ccw(0x07, 0x1000, 0, 6)], &[(0x1000, &seek)]).0);
        d.reset_from(1);
        assert!(!d.reserved());
        assert_eq!(*due.lock().unwrap(), [LOCAL]);
        assert_eq!(d.owed_from(LOCAL), unit::DEVICE_END);
        // Unconditional Reserve takes the drive from the other interface.
        csw(run(&mut Other(&mut d, 1), &[ccw(0xB4, 0x2000, 0, 24)], &[]).0);
        csw(run(&mut d, &[ccw(0x14, 0x2000, 0, 24)], &[]).0);
        assert!(d.reserved());
        rejected_busy(
            run(
                &mut Other(&mut d, 1),
                &[ccw(0x07, 0x1000, 0, 6)],
                &[(0x1000, &seek)],
            )
            .0,
        );
        csw(run(&mut d, &[ccw(0x94, 0x2000, 0, 24)], &[]).0);
        // A unit check of the other interface holds the drive until that
        // interface's next command (here its Sense), and with it the
        // 3880's storage director (D217): busy and status modifier here,
        // then control-unit end alone.
        due.lock().unwrap().clear();
        let (s, _) = run(&mut Other(&mut d, 1), &[ccw(0xFF, 0x2000, 0, 1)], &[]);
        assert!(matches!(
            s,
            Start::Rejected {
                unit: unit::UNIT_CHECK,
                ..
            }
        ));
        let (s, _) = run(&mut d, &[ccw(0x07, 0x1000, 0, 6)], &[(0x1000, &seek)]);
        assert!(matches!(
            s,
            Start::Rejected {
                unit: 0x50,
                channel: 0
            }
        ));
        assert_eq!(d.busy_elsewhere(), unit::BUSY | unit::STATUS_MODIFIER);
        assert!(due.lock().unwrap().is_empty());
        let (s, mem) = run(&mut Other(&mut d, 1), &[ccw(0x04, 0x2000, 0, 24)], &[]);
        csw(s);
        assert_eq!(bytes(&mem, 0x2000, 1), [COMMAND_REJECT]);
        assert_eq!(*due.lock().unwrap(), [LOCAL]);
        assert_eq!(Device::status(&mut d), Some(unit::CONTROL_UNIT_END));
        assert_eq!(Device::status(&mut d), None);
    }

    /// Bytes to fetch, for a command executed directly.
    struct Bytes(Vec<u8>);

    impl DataTransfer for Bytes {
        fn fetch(&mut self, buf: &mut [u8]) -> usize {
            let n = buf.len().min(self.0.len());
            buf[..n].copy_from_slice(&self.0[..n]);
            self.0.drain(..n);
            n
        }

        fn store(&mut self, data: &[u8]) -> usize {
            data.len()
        }
    }

    /// The 3990 takes Device Reserve, Device Release and Unconditional
    /// Reserve without a feature (GA32-0099-06 4.12.1 to 4.12.3; D135):
    /// Device Reserve and Unconditional Reserve as the first command only,
    /// Device Release not after Read IPL on the 3390; command reject,
    /// invalid sequence, otherwise. The 3880 without a feature still
    /// rejects them (D64).
    #[test]
    fn the_3990_reserves_without_a_feature() {
        let header = Header {
            heads: 15,
            track_size: 56832,
            device_type: 0x90,
            serial: *b"000000000001",
        };
        let image = CkdImage::create_compressed(
            Cursor::new(Vec::new()),
            header,
            3,
            ferrite_media::ckd::Format::Compressed,
            ferrite_media::ckd::Compression::None,
        )
        .unwrap();
        let mut d = Dasd::new(image, IBM_3390, 0).unwrap();
        let seek = seek_arg(0, 1);
        let (s, mem) = run(&mut d, &[ccw(0xB4, 0x2000, 0, 32)], &[]);
        assert_eq!(csw(s), (0x108, END, 0));
        assert_eq!(bytes(&mem, 0x2000, 1), [0]);
        assert!(d.reserved());
        csw(run(&mut d, &[ccw(0x94, 0x2000, 0, 32)], &[]).0);
        assert!(!d.reserved());
        // Not first: rejected.
        let (s, _) = run(
            &mut d,
            &[ccw(0x07, 0x1000, CC, 6), ccw(0xB4, 0x2000, 0, 32)],
            &[(0x1000, &seek)],
        );
        assert_eq!(csw(s).1 & unit::UNIT_CHECK, unit::UNIT_CHECK);
        assert_eq!(sense(&mut d)[7], message::INVALID_SEQUENCE);
        assert!(!d.reserved());
        // Unconditional Reserve, first.
        csw(run(&mut d, &[ccw(0x14, 0x2000, 0, 32)], &[]).0);
        assert!(d.reserved());
        // Device Release after Read IPL on the 3390: rejected.
        let (s, _) = run(
            &mut d,
            &[ccw(0x02, 0x3000, CC | SLI, 24), ccw(0x94, 0x2000, 0, 32)],
            &[],
        );
        assert_eq!(csw(s).1 & unit::UNIT_CHECK, unit::UNIT_CHECK);
        assert!(d.reserved());
        csw(run(&mut d, &[ccw(0x94, 0x2000, 0, 32)], &[]).0);
        assert!(!d.reserved());
        // The 3880 without a feature: command reject, as before.
        let mut d = drive_3350();
        let (s, _) = run(&mut d, &[ccw(0x94, 0x2000, 0, 24)], &[]);
        assert!(matches!(
            s,
            Start::Rejected {
                unit: unit::UNIT_CHECK,
                ..
            }
        ));
    }

    /// The 2314 model 1 ([3599] pp. 1, 13): the broken line through Fig.
    /// 15, 25 ms for one cylinder, 67 ms for 26, 75 ms for 80, 135 ms for
    /// the full stroke, and straight between them.
    #[test]
    fn the_2314_model_1() {
        let header = Header {
            heads: 20,
            track_size: 7680,
            device_type: 0x14,
            serial: *b"000000000005",
        };
        let image = CkdImage::create(Cursor::new(Vec::new()), header, 203).unwrap();
        let mut d = Dasd::new(image, IBM_2314_MODEL_1, 2).unwrap();
        // From cylinder 0: 1, 26, 80, 53, 141, 2, 9 and 202 cylinders, in
        // microseconds.
        for (c, us) in [
            (1, 25_000),
            (27, 67_000),
            (107, 75_000),
            (54, 71_000),
            (195, 105_000),
            (193, 26_680),
            (202, 38_440),
            (0, 135_000),
        ] {
            let (s, _) = run(
                &mut d,
                &[ccw(0x07, 0x1000, 0, 6)],
                &[(0x1000, &seek_arg(c, 0))],
            );
            match s {
                Start::Completed(e) => assert_eq!(
                    e.deferred,
                    Some((us * MILLISECOND / 1000, unit::DEVICE_END)),
                    "{c}"
                ),
                other => panic!("{other:?}"),
            }
        }
    }

    /// A transfer that notes the drive's areas it fetches into and stores
    /// from: their addresses and lengths.
    #[derive(Default)]
    struct Watched {
        fetch: Vec<u8>,
        stored: Vec<u8>,
        into: Vec<(*const u8, usize)>,
        from: Vec<(*const u8, usize)>,
    }

    impl DataTransfer for Watched {
        fn fetch(&mut self, buf: &mut [u8]) -> usize {
            self.into.push((buf.as_ptr(), buf.len()));
            let n = buf.len().min(self.fetch.len());
            buf[..n].copy_from_slice(&self.fetch[..n]);
            self.fetch.drain(..n);
            n
        }

        fn store(&mut self, data: &[u8]) -> usize {
            self.from.push((data.as_ptr(), data.len()));
            self.stored.extend_from_slice(data);
            data.len()
        }
    }

    /// Runs `command` on `d` with the program's bytes `fetch`, as the next
    /// command in the chain: its status and the transfer.
    fn watched(d: &mut Drive, command: u8, fetch: &[u8]) -> (u8, Watched) {
        let mut w = Watched {
            fetch: fetch.to_vec(),
            ..Watched::default()
        };
        (d.execute(command, &mut w), w)
    }

    /// The key and data areas of record `n` of the track under the heads.
    fn areas(d: &Drive, n: usize) -> ((*const u8, usize), (*const u8, usize)) {
        let r = &d.track.as_ref().expect("a track").records[n];
        (
            (r.key.as_ptr(), r.key.len()),
            (r.data.as_ptr(), r.data.len()),
        )
    }

    /// The storage the drive keeps: reads store from the records' own
    /// areas, update writes fetch into them, a record written anew takes
    /// the storage of one erased, a track read again takes that of the
    /// track before, and a track's image is built in the storage the image
    /// cache gave back at the write before. Short counts still pad with
    /// zeros, whatever the storage held.
    #[test]
    fn storage_is_kept() {
        // The 3350 on the 3880, which has Read Multiple Count, Key and
        // Data.
        let mut d = drive_3350();
        format(&mut d, 0);
        format(&mut d, 1);
        let modifier = END | unit::STATUS_MODIFIER;
        let seek = |d: &mut Drive, h: u8| watched(d, 0x07, &[0, 0, 0, 0, 0, h]).0;
        // Search ID Equal again until it is satisfied, as a TIC back to it
        // would.
        let search = |d: &mut Drive, h: u8, r: u8| {
            let mut status = 0;
            for _ in 0..4 {
                status = watched(d, 0x31, &[0, 0, 0, h, r]).0;
                if status != END {
                    break;
                }
            }
            status
        };
        // Reads: Read Data, Read Key and Data, Read Count Key and Data, Read
        // R0, Read Multiple Count Key and Data, Read IPL.
        assert_eq!(seek(&mut d, 1), END);
        assert_eq!(search(&mut d, 1, 1), modifier);
        let (status, w) = watched(&mut d, 0x06, &[]);
        let hello = [0xC8, 0xC5, 0xD3, 0xD3, 0xD6];
        assert_eq!((status, &w.stored[..]), (END, &hello[..]));
        assert_eq!(w.from, [areas(&d, 1).1]);
        assert_eq!(search(&mut d, 1, 2), modifier);
        let (status, w) = watched(&mut d, 0x0E, &[]);
        assert_eq!(status, END);
        assert_eq!(w.from, [areas(&d, 2).0, areas(&d, 2).1]);
        assert_eq!(seek(&mut d, 1), END);
        let (status, w) = watched(&mut d, 0x1E, &[]);
        assert_eq!(status, END);
        assert_eq!(w.from[2], areas(&d, 1).1);
        let (status, w) = watched(&mut d, 0x16, &[]);
        assert_eq!(status, END);
        assert_eq!(w.from[2], areas(&d, 0).1);
        assert_eq!(seek(&mut d, 1), END);
        let (status, w) = watched(&mut d, 0x5E, &[]);
        assert_eq!(status, END);
        assert_eq!(w.from.len(), 6);
        assert_eq!(w.from[2], areas(&d, 1).1);
        assert_eq!(w.from[4..], [areas(&d, 2).0, areas(&d, 2).1]);
        let (status, w) = watched(&mut d, 0x02, &[]);
        assert_eq!((status, d.position()), (END, (0, 0)));
        assert_eq!(w.from, [areas(&d, 1).1]);
        // Update writes: Write Data and Write Key and Data fetch into the
        // record's areas; a short count pads with zeros.
        assert_eq!(seek(&mut d, 1), END);
        assert_eq!(search(&mut d, 1, 1), modifier);
        let data = areas(&d, 1).1;
        let (status, w) = watched(&mut d, 0x05, b"XY");
        assert_eq!((status, &w.into[..]), (END, &[data][..]));
        assert_eq!(d.track.as_ref().unwrap().records[1].data, b"XY\0\0\0");
        assert_eq!(search(&mut d, 1, 2), modifier);
        let (key, data) = areas(&d, 2);
        let (status, w) = watched(&mut d, 0x0D, b"KEYZXYZ");
        assert_eq!((status, &w.into[..]), (END, &[key, data][..]));
        let r2 = &d.track.as_ref().unwrap().records[2];
        assert_eq!((&r2.key[..], &r2.data[..]), (&b"KEYZ"[..], &b"XYZ"[..]));
        // R1 written anew with 200 bytes of data, then twice with two of
        // which the program sends one. A record written takes the storage
        // of the last record erased (the one it replaces is erased only
        // once the new one is known to fit): the first that of R1 before,
        // which held "XY", the second that of R1 of 200 bytes. Each has a
        // zero where the storage had a byte.
        let r1 = |dl: u8, data: &[u8]| [&[0, 0, 0, 1, 1, 0, 0, dl][..], data].concat();
        assert_eq!(search(&mut d, 1, 0), modifier);
        assert_eq!(watched(&mut d, 0x1D, &r1(200, &[0xC1; 200])).0, END);
        let (_, long) = areas(&d, 1);
        assert_eq!(d.track.as_ref().unwrap().records.len(), 2);
        assert_eq!(search(&mut d, 1, 0), modifier);
        assert_eq!(watched(&mut d, 0x1D, &r1(2, &[0xC2])).0, END);
        assert_eq!(d.track.as_ref().unwrap().records[1].data, [0xC2, 0]);
        assert_eq!(search(&mut d, 1, 0), modifier);
        assert_eq!(watched(&mut d, 0x1D, &r1(2, &[0xC3])).0, END);
        let r = &d.track.as_ref().unwrap().records[1];
        assert_eq!((r.data.as_ptr(), &r.data[..]), (long.0, &[0xC3, 0][..]));
        assert!(r.data.capacity() >= 200);
        // A record that does not fit: refused, and its storage kept.
        let spare = d.spare.len();
        assert_eq!(search(&mut d, 1, 0), modifier);
        let (status, _) = watched(&mut d, 0x1D, &[0, 0, 0, 1, 1, 0, 0xFF, 0xFF]);
        assert_eq!(status, END | unit::UNIT_CHECK);
        assert_eq!(d.spare.len(), spare);
        assert_eq!(d.track.as_ref().unwrap().records.len(), 2);
        // The track read again after another one: the same storage for
        // the same records.
        let before = (areas(&d, 0), areas(&d, 1));
        assert_eq!(seek(&mut d, 0), END);
        assert_eq!(watched(&mut d, 0x16, &[]).0, END);
        assert_eq!(seek(&mut d, 1), END);
        assert_eq!(watched(&mut d, 0x16, &[]).0, END);
        assert_eq!((areas(&d, 0), areas(&d, 1)), before);
        assert!(d.track.as_ref().unwrap().records[1].data.capacity() >= 200);
        // Three writes that change the track: the image cache and the
        // drive trade the storage of the image each time; a write that
        // changes nothing keeps it.
        let mut written = Vec::new();
        for data in [b"A1", b"B2", b"C3", b"C3"] {
            assert_eq!(search(&mut d, 1, 1), modifier);
            assert_eq!(watched(&mut d, 0x05, data).0, END);
            assert_eq!(d.written.len(), 19456);
            written.push(d.written.as_ptr());
        }
        assert_ne!(written[0], written[1]);
        assert_eq!(written[0], written[2]);
        assert_eq!(written[2], written[3]);
        // Read back from the image after another track.
        assert_eq!(seek(&mut d, 0), END);
        assert_eq!(watched(&mut d, 0x16, &[]).0, END);
        assert_eq!(seek(&mut d, 1), END);
        let (status, w) = watched(&mut d, 0x5E, &[]);
        assert_eq!(status, END);
        assert_eq!(&w.stored[..10], &[0, 0, 0, 1, 1, 0, 0, 2, b'C', b'3']);
        // Write Home Address alone erases the records, and their storage is
        // kept.
        let (records, spare) = (d.track.as_ref().unwrap().records.len(), d.spare.len());
        assert_eq!(watched(&mut d, 0x1F, &[0xC0]).0, END);
        assert_eq!(seek(&mut d, 1), END);
        assert_eq!(watched(&mut d, 0x39, &[0, 0, 0, 1]).0, modifier);
        let ha = [0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1];
        assert_eq!(watched(&mut d, 0x19, &ha).0, END);
        assert!(d.track.as_ref().unwrap().records.is_empty());
        assert_eq!(d.spare.len(), spare + records);
        // The 2314's Search Key and Data, and Continue Scan: the argument
        // in storage the drive keeps.
        let mut d = drive_2314();
        format(&mut d, 1);
        let mut argument = None;
        for command in [0x2D, 0x25] {
            assert_eq!(seek(&mut d, 1), END);
            let (status, w) = watched(&mut d, command, &hello);
            assert_eq!(status, modifier);
            assert_eq!(w.into.len(), 1);
            assert_eq!(w.into[0].0, d.argument.as_ptr());
            assert!(d.argument.capacity() >= 5);
            assert_eq!(*argument.get_or_insert(w.into[0].0), w.into[0].0);
        }
    }
}
