//! FBA direct-access storage: the IBM 3370 on the 3880 storage control
//! (D140), and the 0671 (D142, below). Its command set is the 3880's
//! fixed block command set (GA26-1661-9, "IBM 3880 Storage Control
//! Description", [3880], chapter 3, pp. 3-1 to 3-39), its sense bytes
//! those of chapter 7 (pp. 7-1 to 7-8), the 3370's models and capacities
//! from [3880] pp. 3-17, 3-19, 3-20 and GA26-1657-1, "IBM 3370 Direct
//! Access Storage Description" ([1657]).
//! The volume is a Hercules FBA image, plain or compressed (CFBA), with
//! shadow files ([`ferrite_media::fba`]).
//!
//! A command that breaks a rule of its chain or whose parameters are
//! invalid ends with channel end, device end and unit check, its sense
//! format 0 with command reject and the message of p. 7-7. A Locate
//! outside the Define Extent's extent sets file protected without command
//! reject (p. 7-3; Hercules: command reject alone, H134).
//!
//! Model choices:
//! - The device is as large as its image: Read Device Characteristics
//!   gives the image's blocks, and an extent ends there (N51). An image
//!   larger than the A2's 712,752 blocks is refused (H139).
//! - No CE area (N52): Read Device Characteristics bytes 24-25 are zero,
//!   and a Define Extent of the CE area (byte 0 bit 4) is an invalid
//!   argument, where p. 3-20 has "Number of blocks in the CE area (1488)"
//!   and p. 3-4 bit 4 "CE area" (H136).
//! - The 3370's defective blocks (D199 Q3, N122): Locate's Format
//!   Defective Block flags the block in the sidecar beside the image
//!   ([`crate::dasd::medium`]) and leaves its data, which later references
//!   reach as the alternate's; 62 alternate blocks per cylinder of the
//!   device, then message C. The 0671, the 3310 and the 933x flag nothing
//!   (N53, N117).
//! - The 3370's errors of the medium come from the operator's `fault`
//!   (D199 Q4, Q5): a data field's fault acts on a read, an ID field's on
//!   any data transfer; format 4 or 5, the command oriented to its first
//!   CCW where command retry orients the program (pp. 6-8, 7-17 to 7-19).
//!   No overrun; read replicated data reads the first unit (N53).
//! - Without `model`, the image decides: up to 558,000 blocks an A1,
//!   beyond an A2 (N54). Read Device Characteristics bytes 0 and 1, whose
//!   bits p. 3-19 lists without the 3370's values, are X'30' and X'08',
//!   as Hercules gives them (N54).
//! - Untimed, as Ferrite's CKD drives without seek time: a Locate's
//!   channel end and device end come together, and a Write with write and
//!   check data ends with both after the transfer.
//!
//! Not modelled: the diagnostic commands (command reject). A 3370 on two
//! control units, through its string switch, answers at the paths of both
//! and takes Device Reserve without a channel-switch feature (D198 Q1, Q4;
//! "Valid only with channel switch or string switch feature", pp. 6, 8),
//! its channel letters by the control unit each path comes through (D198
//! Q7).
//!
//! The 0671, the integrated disk of the ES/9371 (D142), is the same
//! device with values of its own; no IBM manual describes its commands or
//! sense bytes, so they are the 3880's (N96). Its models are the 0671,
//! 0671-04 and 0671-08 of 574,560, 624,456 and 513,072 blocks (N95; by
//! the image, the smallest that holds it). Read Device Characteristics
//! and Sense ID bytes 1-3 are as IBM's P/370 device manager AWS3880.EXE
//! (level 93.319) has them in its data area (N98): unit type X'12', 63
//! blocks per cyclical group, 504 per access position, Sense ID FF 9371
//! 00 0671 and the model. Sense bytes 3-5 give the access position and
//! cyclical group of that geometry, and bytes 18-21 the block (N97). Read
//! and Reset Buffered Log gives 32 bytes (N99). It has one path, so no
//! channel-switch feature and no Device Reserve (D142 Q3).
//!
//! The 9332, 9335 and 9336 (D146) attach to the 9221's DASD controller,
//! a control unit `UNIT=6310` (SA24-4355-03's IOCP samples). No IBM manual
//! of their commands or sense was found, so these are the 3880's, as the
//! 0671's (N104). Their models: the 9332-400 and -600, the 9335, the
//! 9336-10 and -20 (N100, SC24-5430-01 Table 18's blocks). Read Device
//! Characteristics gives VM/ESA's unit types (X'07', X'06', X'11'), Table
//! 18's blocks per access position and Hercules' blocks per cyclical
//! group, for which no IBM value was found (N102). Sense ID bytes 1-3 are
//! Hercules' 6310 01, byte 6 the model VM/ESA takes (N103). Sense bytes
//! 3-5 give the access position and cyclical group; bytes 18-21 stay
//! zero, as VM/ESA's CP reads no block there for them (N104). Read and
//! Reset Buffered Log gives 32 bytes, as VM/ESA's DMKDAU reads them (H202).
//! No channel-switch feature and no Device Reserve, which VM/ESA's CP
//! issues only to a device whose RDC byte 1 is X'20' (N101, H200).
//!
//! The 3310 (D146 step 2), the disk of the 4331's DASD adapter, is the
//! same device on a control unit `UNIT=3880`, changed where GA26-1660-1,
//! "IBM 3310 Direct Access Storage Reference Manual" ([3310]), says
//! otherwise (N105, N106): Define Extent's bytes 1-3 must be zero and mask
//! bit 6 allows a further Define Extent in the chain (p. 4-3); a Locate's
//! byte 1 counts only for read replicated data (p. 4-4), and one outside
//! the extent sets file protected with message 5 and the block in sense
//! bytes 18-21 (pp. 6-6, 6-7); the mask and the Read-Only state are
//! checked at the Write (p. 4-8, Fig. 5-1); Read IPL is only the chain's
//! first command (p. 4-7); sense bytes 3-6 are the cylinder, head and
//! sector (p. 6-4); Read and Reset Buffered Log gives format 6 (p. 4-10).
//! Its 126,016 blocks, 32 a track and 352 an access position are p.
//! 1-1's; it has no Device Reserve (p. 4-1).

use std::io::{Read, Seek, Write};

use ferrite_ccw::{
    DataTransfer, Device, Due, Effect, Failure, Flushed, Interface, LOCAL, Paths, unit,
};
use ferrite_media::fba::{BLOCK, FbaImage};

use crate::dasd::connection::{self, Place, Reach};
use crate::dasd::faults::{self, Area, Met};
use crate::dasd::holders::Holders;
use crate::dasd::medium::BlockFile;
use crate::dasd::usage::{self, Counter, Limits, Usage};
use crate::dasd::{Director, Route};

/// The blocks under the access mechanism of the A1 and B1 ([3880] p.
/// 3-20).
pub const A1_BLOCKS: u32 = 558_000;
/// The blocks under the access mechanism of the A2 and B2 ([3880] p.
/// 3-20).
pub const A2_BLOCKS: u32 = 712_752;
/// The blocks of the 0671 (D142, N95: ICKDSF, the R/390 book, VM/ESA's
/// starter directory and SC24-5430's 71,820 pages per spindle).
pub const BLOCKS_0671: u32 = 574_560;
/// The blocks of the 0671-04 (D142, N95: the P/390 and R/390 books, VM/ESA's
/// starter directory and the P/370's own volumes; ICKDSF alone has 615,384).
pub const BLOCKS_0671_04: u32 = 624_456;
/// The blocks of the 0671-08 (D142, N95; every source agrees).
pub const BLOCKS_0671_08: u32 = 513_072;
/// The blocks of the 9332-400 and -402 (D146, N100: SC24-5430-01 Table
/// 18, 1233 access positions of 292).
pub const BLOCKS_9332_400: u32 = 360_036;
/// The blocks of the 9332-600 and -602 (D146, N100: SC24-5430-01 Table
/// 18, 1900 of 292; also VM/ESA's CP and CMS, ICKDSF R13 and R16).
pub const BLOCKS_9332_600: u32 = 554_800;
/// The blocks of the 9335 (D146, N100: SC24-5430-01 Table 18, 1889 of
/// 426).
pub const BLOCKS_9335: u32 = 804_714;
/// The blocks of the 9336-10 (D146, N100: SC24-5430-01 Table 18, 2921 of
/// 315).
pub const BLOCKS_9336_10: u32 = 920_115;
/// The blocks of the 9336-20 (D146, N100: SC24-5430-01 Table 18, 2153 of
/// 777).
pub const BLOCKS_9336_20: u32 = 1_672_881;
/// The blocks of the 3310 (D146, N100: [3310] pp. 1-1, 3-1, 358 access
/// positions of 352; SC24-5430-01 Table 18; ICKDSF's high block 126,015;
/// Hercules' `dasdinit` makes 125,664, H207).
pub const BLOCKS_3310: u32 = 126_016;

/// The control unit type of an FBA device type: the 3880 for the 3370
/// (D140), the 0671 (D142) and the 3310 (D146, N101), the 9221's DASD
/// controller 6310 for the 9332, 9335 and 9336 (D146, N101); none for
/// another type.
pub fn control_unit(unit: &str) -> Option<&'static str> {
    match unit {
        "3370" | "0671" | "3310" => Some("3880"),
        "9332" | "9335" | "9336" => Some("6310"),
        _ => None,
    }
}

/// The model of an FBA device: of the 3370 the A1 (and B1) or A2 (and
/// B2), which differ for the program only by their blocks ([3880] pp.
/// 3-17, 3-20); of the 0671 (D142) the 0671, 0671-04 and 0671-08, which
/// differ by their blocks and Sense ID byte 6; of the 9332, 9335 and 9336
/// (D146) their models of SC24-5430-01 Table 18; the 3310 (D146), whose
/// models A1 to B2 differ only by their drives ([3310] p. 1-2).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Model {
    /// The 3370 A1 or B1: 558,000 blocks.
    A1,
    /// The 3370 A2 or B2: 712,752 blocks.
    A2,
    /// The 0671: 574,560 blocks.
    Ibm0671,
    /// The 0671-04: 624,456 blocks.
    Ibm0671M04,
    /// The 0671-08: 513,072 blocks.
    Ibm0671M08,
    /// The 9332-400 or -402: 360,036 blocks.
    Ibm9332M400,
    /// The 9332-600 or -602: 554,800 blocks.
    Ibm9332M600,
    /// The 9335: 804,714 blocks.
    Ibm9335,
    /// The 9336-10: 920,115 blocks.
    Ibm9336M10,
    /// The 9336-20: 1,672,881 blocks.
    Ibm9336M20,
    /// The 3310: 126,016 blocks.
    Ibm3310,
}

impl Model {
    /// The blocks under the access mechanism.
    pub const fn blocks(self) -> u32 {
        match self {
            Self::A1 => A1_BLOCKS,
            Self::A2 => A2_BLOCKS,
            Self::Ibm0671 => BLOCKS_0671,
            Self::Ibm0671M04 => BLOCKS_0671_04,
            Self::Ibm0671M08 => BLOCKS_0671_08,
            Self::Ibm9332M400 => BLOCKS_9332_400,
            Self::Ibm9332M600 => BLOCKS_9332_600,
            Self::Ibm9335 => BLOCKS_9335,
            Self::Ibm9336M10 => BLOCKS_9336_10,
            Self::Ibm9336M20 => BLOCKS_9336_20,
            Self::Ibm3310 => BLOCKS_3310,
        }
    }

    /// Whether the model is the 3310 (D146 step 2), whose rules differ
    /// from the 3880's where [3310] says so (N105, N106).
    pub const fn is_3310(self) -> bool {
        matches!(self, Self::Ibm3310)
    }

    /// Whether the model is a 3370, the one FBA drive that a channel-switch
    /// feature of its 3880 attaches to more than one channel ([3880] p.
    /// 1-4; D213 Q1).
    pub const fn is_3370(self) -> bool {
        matches!(self, Self::A1 | Self::A2)
    }

    /// Whether the model is one of the 0671 (D142).
    pub const fn is_0671(self) -> bool {
        matches!(self, Self::Ibm0671 | Self::Ibm0671M04 | Self::Ibm0671M08)
    }

    /// The device type: `3370`, `0671`, `9332`, `9335`, `9336` or `3310`.
    pub const fn unit(self) -> &'static str {
        match self {
            Self::A1 | Self::A2 => "3370",
            Self::Ibm0671 | Self::Ibm0671M04 | Self::Ibm0671M08 => "0671",
            Self::Ibm9332M400 | Self::Ibm9332M600 => "9332",
            Self::Ibm9335 => "9335",
            Self::Ibm9336M10 | Self::Ibm9336M20 => "9336",
            Self::Ibm3310 => "3310",
        }
    }

    /// The model's name in messages: `3370 A1`, `3370 A2`, `0671`,
    /// `0671-04`, `0671-08`, `9332-400`, `9332-600`, `9335`, `9336-10`,
    /// `9336-20` or `3310`.
    pub const fn name(self) -> &'static str {
        match self {
            Self::A1 => "3370 A1",
            Self::A2 => "3370 A2",
            Self::Ibm0671 => "0671",
            Self::Ibm0671M04 => "0671-04",
            Self::Ibm0671M08 => "0671-08",
            Self::Ibm9332M400 => "9332-400",
            Self::Ibm9332M600 => "9332-600",
            Self::Ibm9335 => "9335",
            Self::Ibm9336M10 => "9336-10",
            Self::Ibm9336M20 => "9336-20",
            Self::Ibm3310 => "3310",
        }
    }

    /// The device type byte of a CFBA image's header, as Hercules'
    /// `dasdinit -z` writes it: X'70' for the 3370, X'71' for the 0671,
    /// X'32', X'35' and X'36' for the 9332, 9335 and 9336, X'10' for the
    /// 3310 (D146 Q8).
    pub const fn image_type(self) -> u8 {
        match self {
            Self::A1 | Self::A2 => 0x70,
            Self::Ibm0671 | Self::Ibm0671M04 | Self::Ibm0671M08 => 0x71,
            Self::Ibm9332M400 | Self::Ibm9332M600 => 0x32,
            Self::Ibm9335 => 0x35,
            Self::Ibm9336M10 | Self::Ibm9336M20 => 0x36,
            Self::Ibm3310 => 0x10,
        }
    }

    /// Blocks per cyclical group, a track: the 3370's 62 ([3880] p.
    /// 3-19), the 0671's 63 (D142 Q4, the P/370's AWS3880.EXE); the 933x's
    /// Hercules' values, for which no IBM value was found, each a whole
    /// part of the access position (D146 Q4, N102); the 3310's 32 ([3310]
    /// p. 4-11).
    const fn blocks_per_track(self) -> u32 {
        match self {
            Self::A1 | Self::A2 => 62,
            Self::Ibm3310 => 32,
            Self::Ibm9332M400 | Self::Ibm9332M600 => 73,
            Self::Ibm9335 => 71,
            Self::Ibm9336M20 => 111,
            Self::Ibm0671 | Self::Ibm0671M04 | Self::Ibm0671M08 | Self::Ibm9336M10 => 63,
        }
    }

    /// Blocks per access position, a cylinder: the 3370's 744 ([3880] p.
    /// 3-19), the 0671's 504 (D142 Q4); the 933x's by SC24-5430-01 Table
    /// 18, as the 0671's (D146 Q4); the 3310's 352 ([3310] p. 4-11).
    const fn blocks_per_cylinder(self) -> u32 {
        match self {
            Self::Ibm3310 => 352,
            Self::A1 | Self::A2 => 744,
            Self::Ibm0671 | Self::Ibm0671M04 | Self::Ibm0671M08 => 504,
            Self::Ibm9332M400 | Self::Ibm9332M600 => 292,
            Self::Ibm9335 => 426,
            Self::Ibm9336M10 => 315,
            Self::Ibm9336M20 => 777,
        }
    }

    /// The bytes of Read and Reset Buffered Log: 24 on the 3370 ([3880] p.
    /// 3-18) and the 3310 ([3310] p. 4-10); 32 on the 0671 and the 933x,
    /// which VM/ESA's DMKDAU reads for them (D142 Q7, N99; D146 Q7, H202),
    /// the 3370's 24 and 8 zero bytes (D195 Q2).
    const fn buffered_log_length(self) -> usize {
        match self {
            Self::A1 | Self::A2 | Self::Ibm3310 => 24,
            _ => 32,
        }
    }

    /// The 0671 model `id` (0, 4, 8, or 00, 04, 08) for an image of
    /// `blocks`, or by the image's size: the smallest model that holds it
    /// (D142 Q2, N95); an image larger than the model is refused (H139).
    pub fn of_0671(id: Option<&str>, blocks: u32) -> Result<Self, String> {
        let model = match id {
            Some("0" | "00") => Self::Ibm0671,
            Some("4" | "04") => Self::Ibm0671M04,
            Some("8" | "08") => Self::Ibm0671M08,
            Some(other) => {
                return Err(format!("{other} is not a model of the 0671 (0, 4, 8)"));
            }
            None if blocks <= BLOCKS_0671_08 => Self::Ibm0671M08,
            None if blocks <= BLOCKS_0671 => Self::Ibm0671,
            None => Self::Ibm0671M04,
        };
        model.holds(blocks)
    }

    /// The 9332 model `id` (400, 402, 40, 42; 600, 602, 60, 62) for an
    /// image of `blocks`, or by the image's size: the smallest model that
    /// holds it (D146 Q2, N100); an image larger than the model is refused
    /// (H139).
    pub fn of_9332(id: Option<&str>, blocks: u32) -> Result<Self, String> {
        let model = match id {
            Some("400" | "402" | "40" | "42") => Self::Ibm9332M400,
            Some("600" | "602" | "60" | "62") => Self::Ibm9332M600,
            Some(other) => {
                return Err(format!(
                    "{other} is not a model of the 9332 (400, 402, 600, 602)"
                ));
            }
            None if blocks <= BLOCKS_9332_400 => Self::Ibm9332M400,
            None => Self::Ibm9332M600,
        };
        model.holds(blocks)
    }

    /// The 9335 model `id` (1 or B1, or none) for an image of `blocks`
    /// (D146 Q2, N100); an image larger than the 9335 is refused (H139).
    pub fn of_9335(id: Option<&str>, blocks: u32) -> Result<Self, String> {
        match id.map(str::to_ascii_uppercase).as_deref() {
            None | Some("1" | "B1") => Self::Ibm9335.holds(blocks),
            Some(other) => Err(format!("{other} is not a model of the 9335 (1, B1)")),
        }
    }

    /// The 9336 model `id` (10, 010; 20, 020) for an image of `blocks`, or
    /// by the image's size: the smallest model that holds it (D146 Q2,
    /// N100); an image larger than the model is refused (H139).
    pub fn of_9336(id: Option<&str>, blocks: u32) -> Result<Self, String> {
        let model = match id {
            Some("10" | "010") => Self::Ibm9336M10,
            Some("20" | "020") => Self::Ibm9336M20,
            Some(other) => {
                return Err(format!("{other} is not a model of the 9336 (10, 20)"));
            }
            None if blocks <= BLOCKS_9336_10 => Self::Ibm9336M10,
            None => Self::Ibm9336M20,
        };
        model.holds(blocks)
    }

    /// The 3310 model `id` (1, or none) for an image of `blocks` (D146 Q2,
    /// N100); an image larger than the 3310 is refused (H139).
    pub fn of_3310(id: Option<&str>, blocks: u32) -> Result<Self, String> {
        match id {
            None | Some("1") => Self::Ibm3310.holds(blocks),
            Some(other) => Err(format!("{other} is not a model of the 3310 (1)")),
        }
    }

    /// The model of an FBA device type `unit` (3370, 0671, 9332, 9335,
    /// 9336, 3310) and model `id` for an image of `blocks`; `None` for
    /// another type.
    pub fn of_unit(unit: &str, id: Option<&str>, blocks: u32) -> Option<Result<Self, String>> {
        Some(match unit {
            "3370" => Self::of(id, blocks),
            "0671" => Self::of_0671(id, blocks),
            "9332" => Self::of_9332(id, blocks),
            "9335" => Self::of_9335(id, blocks),
            "9336" => Self::of_9336(id, blocks),
            "3310" => Self::of_3310(id, blocks),
            _ => return None,
        })
    }

    /// The model, if an image of `blocks` is not larger than it (H139).
    fn holds(self, blocks: u32) -> Result<Self, String> {
        if blocks > self.blocks() {
            return Err(format!(
                "{blocks} blocks, more than the {}'s {}",
                self.name(),
                self.blocks()
            ));
        }
        Ok(self)
    }

    /// The model `id` (A1, B1, A2, B2) for an image of `blocks`, or by
    /// the image's size (N54); an image larger than the model is refused
    /// (H139).
    pub fn of(id: Option<&str>, blocks: u32) -> Result<Self, String> {
        let model = match id.map(str::to_ascii_uppercase).as_deref() {
            Some("A1" | "B1") => Self::A1,
            Some("A2" | "B2") => Self::A2,
            Some(other) => {
                return Err(format!(
                    "{other} is not a model of the 3370 (A1, A2, B1, B2)"
                ));
            }
            None if blocks <= A1_BLOCKS => Self::A1,
            None => Self::A2,
        };
        model.holds(blocks)
    }

    /// Read Device Characteristics byte 3, the unit type: the 3370's by
    /// [3880] p. 3-19, the 0671's X'12' by D142 Q4; the 9332's X'07',
    /// the 9335's X'06' and the 9336's X'11' by D146, the values VM/ESA's
    /// CP and Hercules use for them (N102); the 3310's X'01' by [3310] p.
    /// 4-11.
    const fn unit_type(self) -> u8 {
        match self {
            Self::A1 => 0x02,
            Self::A2 => 0x05,
            Self::Ibm0671 | Self::Ibm0671M04 | Self::Ibm0671M08 => 0x12,
            Self::Ibm9332M400 | Self::Ibm9332M600 => 0x07,
            Self::Ibm9335 => 0x06,
            Self::Ibm9336M10 | Self::Ibm9336M20 => 0x11,
            Self::Ibm3310 => 0x01,
        }
    }

    /// The Sense ID bytes: the 3370's FF 3880 01 3370 and its model
    /// ([3880] p. 3-17); the 0671's FF 9371 00 0671 and its model 00, 04
    /// or 08 (D142 Q5, N98: bytes 1-3 read from the P/370's AWS3880.EXE,
    /// byte 6 what VM/ESA accepts; Hercules: 6310 01, H197). The 933x's
    /// FF 6310 01, its type and its model (D146, N103: bytes 4-6 what
    /// VM/ESA takes for the model; bytes 1-3 as Hercules gives them, which
    /// no manual on hand settles). The 3310's FF 4331 01 3310 01: bytes 4-6
    /// the device and model VM/ESA takes, bytes 1-3, "storage adapter
    /// number" ([3310] p. 4-9), Hercules' (N103).
    const fn sense_id(self) -> [u8; 7] {
        match self {
            Self::A1 => [0xFF, 0x38, 0x80, 0x01, 0x33, 0x70, 0x00],
            Self::A2 => [0xFF, 0x38, 0x80, 0x01, 0x33, 0x70, 0x04],
            Self::Ibm0671 => [0xFF, 0x93, 0x71, 0x00, 0x06, 0x71, 0x00],
            Self::Ibm0671M04 => [0xFF, 0x93, 0x71, 0x00, 0x06, 0x71, 0x04],
            Self::Ibm0671M08 => [0xFF, 0x93, 0x71, 0x00, 0x06, 0x71, 0x08],
            Self::Ibm9332M400 => [0xFF, 0x63, 0x10, 0x01, 0x93, 0x32, 0x00],
            Self::Ibm9332M600 => [0xFF, 0x63, 0x10, 0x01, 0x93, 0x32, 0x01],
            Self::Ibm9335 => [0xFF, 0x63, 0x10, 0x01, 0x93, 0x35, 0x01],
            Self::Ibm9336M10 => [0xFF, 0x63, 0x10, 0x01, 0x93, 0x36, 0x00],
            Self::Ibm9336M20 => [0xFF, 0x63, 0x10, 0x01, 0x93, 0x36, 0x10],
            Self::Ibm3310 => [0xFF, 0x43, 0x31, 0x01, 0x33, 0x10, 0x01],
        }
    }
}

const END: u8 = unit::CHANNEL_END | unit::DEVICE_END;
const FAILED: u8 = END | unit::UNIT_CHECK;

/// Sense byte 0, bit 0: command reject ([3880] p. 7-1).
const COMMAND_REJECT: u8 = 0x80;
/// Sense byte 0, bit 3: equipment check ([3880] p. 7-2).
const EQUIPMENT_CHECK: u8 = 0x10;
/// Sense byte 0, bit 4: data check ([3880] p. 7-2).
const DATA_CHECK: u8 = 0x08;
/// Sense byte 1, bit 0: permanent error ([3880] p. 7-3).
const PERMANENT_ERROR: u8 = 0x80;
/// Sense byte 1, bit 7: operation incomplete ([3880] pp. 7-3, 7-4).
const OPERATION_INCOMPLETE: u8 = 0x01;
/// Sense byte 2, bit 1: correctable ([3880] p. 7-4).
const CORRECTABLE: u8 = 0x40;
/// Sense byte 7: format 4, a data check without displacement information
/// ([3880] p. 7-17), messages 0 (the ID field) and 1 (the data area, not
/// corrected by the code; p. 7-18).
const FORMAT_4: u8 = 0x40;
/// Sense byte 7: format 5, a correctable data check, message 0 ([3880] p.
/// 7-19).
const FORMAT_5: u8 = 0x50;
/// Sense byte 1, bit 1: block size exception ([3880] p. 7-3).
const BLOCK_SIZE_EXCEPTION: u8 = 0x40;
/// Sense byte 1, bit 5: file protected ([3880] p. 7-3).
const FILE_PROTECTED: u8 = 0x04;
/// Sense byte 2, bit 3: environmental data present, the usage and error
/// counts in format 6 ([3880] p. 7-4; [3310] p. 6-3).
const ENVIRONMENTAL_DATA_PRESENT: u8 = 0x10;
/// Sense byte 1 bit 6: write inhibited, a write Locate with the Write
/// Inhibit switch in the Read-Only position ([3880] pp. 7-3, 7-22).
pub const WRITE_INHIBITED: u8 = 0x02;

/// The messages of sense format 0, byte 7 bits 4-7 ([3880] p. 7-7).
mod message {
    /// "No message": file protected, which the 3370 presents in sense byte
    /// 1 alone (D196), also on the 0671 and the 933x.
    pub const NONE: u8 = 0x00;
    pub const INVALID_COMMAND: u8 = 0x01;
    pub const INVALID_SEQUENCE: u8 = 0x02;
    pub const COUNT_TOO_SHORT: u8 = 0x03;
    pub const INVALID_ARGUMENT: u8 = 0x04;
    /// The 3310's "Block not within the Valid Extent", with file
    /// protected ([3310] p. 6-7).
    pub const OUTSIDE_EXTENT: u8 = 0x05;
    /// "A Locate command with a format defective block specified in the
    /// operation byte was issued when the alternate space was exhausted"
    /// ([3880] p. 7-8).
    pub const ALTERNATES_EXHAUSTED: u8 = 0x0C;
}

/// The blocks a Read or Write moves to or from the image at once.
const CHUNK: u32 = 64;

/// The extent of a Define Extent or a Read IPL, kept to the end of the
/// chain ([3880] pp. 3-3 to 3-5, 3-12).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Extent {
    /// The mask byte.
    mask: u8,
    /// The extent's first block on the device.
    offset: u32,
    /// Its first and last block in the data set's numbering.
    first: u32,
    last: u32,
}

impl Extent {
    /// Bits 0-1 of the mask: 00 inhibits format writes, 01 all writes, 11
    /// permits all writes.
    fn writes(self) -> u8 {
        self.mask >> 6
    }
}

/// The operation of a Locate ([3880] p. 3-7).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Operation {
    FormatDefective,
    Write,
    WriteCheck,
    ReadReplicated,
    Read,
}

/// The blocks a Locate positioned to, for the command chained from it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Located {
    operation: Operation,
    /// The first block on the device.
    block: u32,
    count: u32,
}

/// An FBA device: a 3370 access mechanism on its 3880 storage director, an
/// 0671 (D142), or a 9332, 9335 or 9336 on a 6310 (D146).
pub struct FbaDrive<F> {
    image: FbaImage<F>,
    model: Model,
    /// A channel-switch feature of the storage control is installed:
    /// Device Reserve and Device Release are accepted (D64).
    switch: bool,
    /// The Write Inhibit switch in the Read-Only position (D141).
    read_only: bool,
    /// Who holds the device among the interfaces it is reached through
    /// (D213): its own channel path ([`LOCAL`]), its further paths (D211)
    /// and the CPCs it is served to (D135). Without another interface its
    /// own channel runs the path it had before D213.
    holders: Holders,
    /// The interfaces whose program another interface's Unconditional
    /// Reserve ended between its commands, until it ends: its interruption
    /// is lost, and its next command gets no status (D215 Q1).
    unanswered: std::collections::BTreeSet<Interface>,
    /// The interface whose command runs.
    current: Interface,
    extent: Option<Extent>,
    located: Option<Located>,
    /// The command before this one in the chain, 0 for none.
    previous: u8,
    sense: [u8; 24],
    /// The block positioned to last, for sense bytes 3 to 5.
    position: u32,
    /// The usage counts of the device: a set for each interface on the
    /// 3370, one set on the others, which have one path (D195 Q1, D213
    /// Q3).
    usage: Usage,
    /// The interface whose set of counts is in the sense bytes, which a
    /// counter's overflow put there (D195 Q3, D197 Q1): the set is reset
    /// when the sense bytes are transferred.
    offloading: Option<Interface>,
    /// The device's channel paths in its CPC and the channels its 3880's
    /// channel-switch feature attaches to, for the channel letters of its
    /// usage counts (D195 Q1, N113; D213 Q3).
    channels: (u16, u8),
    /// On two control units, the channel letters of the CPC's own
    /// interfaces by storage director (D198 Q7).
    places: usage::Places,
    /// Who learns the highest counts at the end of the run
    /// (`FERRITE_DASD_USAGE`).
    report: Option<usage::Report>,
    /// The 3370's storage director, shared with the drives of its control
    /// unit, and how each of the CPC's interfaces reaches it (D198 Q5):
    /// the contingent connection after a unit check (D217). Without, the
    /// device has its own.
    director: std::sync::Arc<Director>,
    routes: Vec<Route>,
    /// The device among the drives of the run, for its storage director.
    token: u32,
    /// The 3370's defective blocks, which Format Defective Block flagged
    /// (D199 Q3): the device's numbers.
    defective: std::collections::BTreeSet<u32>,
    /// The defective blocks of the 3370's file, and the file's block of
    /// the device's block 0 (D199 A2).
    sidecar: Option<(std::sync::Arc<BlockFile>, u64)>,
    /// The errors of the medium the operator set (D199 Q4): the 3370's.
    faults: Option<faults::Faults>,
    /// A fault was set when the command began: the blocks are looked at.
    faulty: bool,
    /// Why the file could not be synchronized at the last flush of all.
    unsynchronized: Option<Failure>,
}

/// `block` as the drive read it: with a correctable check, the pattern's
/// bits inverted at its place, moved toward the block's start so that it
/// lies in the block (D199 Q4, Q5).
fn as_read(block: &mut [u8], check: &Option<BlockCheck>) {
    if let Some(BlockCheck {
        met: Met::Correctable { at, pattern },
        ..
    }) = check
    {
        let at = (*at as usize).min(BLOCK - pattern.len());
        for (byte, bits) in block[at..].iter_mut().zip(pattern) {
            *byte ^= bits;
        }
    }
}

/// A fault that ends a command at a block (D199 Q5).
#[derive(Debug)]
struct BlockCheck {
    /// The block on the device.
    block: u32,
    /// The area, and what its fault did.
    area: Area,
    met: Met,
}

impl BlockCheck {
    /// The blocks of the command transferred before it, the block in
    /// error included for a correctable one.
    fn transferred(&self, first: u32) -> u32 {
        let k = self.block - first;
        match self.met {
            Met::Correctable { .. } => k + 1,
            _ => k,
        }
    }
}

impl<F> std::fmt::Debug for FbaDrive<F> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FbaDrive")
            .field("image", &self.image)
            .field("model", &self.model)
            .field("extent", &self.extent)
            .field("located", &self.located)
            .finish_non_exhaustive()
    }
}

impl<F: Read + Write + Seek> FbaDrive<F> {
    /// The access mechanism of `model` on the image.
    pub fn new(image: FbaImage<F>, model: Model) -> Self {
        Self {
            image,
            model,
            switch: false,
            read_only: false,
            holders: Holders::default(),
            unanswered: std::collections::BTreeSet::new(),
            current: LOCAL,
            extent: None,
            located: None,
            previous: 0,
            sense: [0; 24],
            position: 0,
            usage: Usage::new(Limits::FBA, false, model.is_3370()),
            offloading: None,
            channels: (1, 1),
            places: usage::Places::new(),
            report: None,
            director: Director::new(),
            routes: Vec::new(),
            token: crate::dasd::DRIVES.fetch_add(1, std::sync::atomic::Ordering::Relaxed),
            defective: std::collections::BTreeSet::new(),
            sidecar: None,
            faults: None,
            faulty: false,
            unsynchronized: None,
        }
        .with_faults()
    }

    /// The 3370's faults within its blocks (D199 Q4): its code corrects
    /// four bytes of a data area ([3880] p. 7-19), and no ID field.
    fn with_faults(mut self) -> Self {
        if self.model.is_3370() {
            self.faults = Some(faults::Faults::new(faults::Scope {
                bounds: faults::Bounds::Blocks(u64::from(self.blocks())),
                reach: 4,
                corrects_ids: false,
            }));
        }
        self
    }

    /// The device's faults as the operator reaches them (D199 Q4); the
    /// 0671's, the 3310's and the 933x's are refused, with the reason.
    pub fn faults(&self) -> Result<faults::Faults, String> {
        self.faults.clone().ok_or_else(|| {
            format!(
                "the {}'s errors of the medium are not modelled (no page gives its sense \
                 formats for them)",
                self.model.unit()
            )
        })
    }

    /// The 3370's defective blocks from the sidecar of its file, which
    /// it writes when Format Defective Block flags one (D199 Q3, A2):
    /// `origin` is the file's block of the device's block 0. The entries
    /// outside the device's blocks are the file's other parts'. The other
    /// models keep no defective blocks (N53, N117).
    pub fn with_sidecar(mut self, file: std::sync::Arc<BlockFile>, origin: u64) -> Self {
        if self.model.is_3370() {
            let to = origin + u64::from(self.blocks());
            self.defective = file
                .within(origin, to)
                .into_iter()
                .map(|b| (b - origin) as u32)
                .collect();
            self.sidecar = Some((file, origin));
        }
        self
    }

    /// The 3370's defective blocks, by the device's numbers (D199 Q3).
    pub fn defective(&self) -> Vec<u32> {
        self.defective.iter().copied().collect()
    }

    /// The device's storage director, shared with the other drives of its
    /// control unit (D217); without, it has its own.
    pub fn with_director(mut self, director: std::sync::Arc<Director>) -> Self {
        self.director = director;
        self
    }

    /// How each of the CPC's own interfaces reaches the device, its own
    /// channel path first (D198 Q5): the storage director it comes
    /// through and the channel, for the contingent connection (D217).
    pub fn with_routes(mut self, routes: Vec<Route>) -> Self {
        self.routes = routes;
        self
    }

    /// Whether a unit check holds the device's storage director (D217
    /// Q1): the 3370's; its control unit is then busy to other addresses,
    /// which TEST I/O and HALT I/O are to ask
    /// ([`ferrite_ccw::ControlUnit::share`]).
    pub fn holds_its_control_unit(&self) -> bool {
        self.model.is_3370()
    }

    /// `interface` at the storage director it comes through, for its
    /// contingent connection (D217 Q1): the 3370's 3880 storage director
    /// has one; the 0671, the 3310 and the 933x have none.
    fn place(&self, interface: Interface) -> Option<Place<'_>> {
        if !self.model.is_3370() {
            return None;
        }
        let route = usage::own_slot(interface).and_then(|slot| self.routes.get(slot));
        let (director, path) =
            crate::dasd::paths::director_at(route, &self.director, self.token, interface);
        Some(Place::new(
            director,
            self.token,
            interface,
            path,
            Reach::Director,
        ))
    }

    /// Busy and status modifier to `interface`'s TEST I/O, or zero.
    fn control_unit_busy(&self, interface: Interface) -> u8 {
        self.place(interface).map_or(0, Place::busy)
    }

    /// The control-unit end due to `interface`, taken, or zero.
    fn control_unit_end(&self, interface: Interface) -> u8 {
        self.place(interface).map_or(0, Place::end)
    }

    /// `report` learns the device's highest usage counts and the offloads
    /// presented when it is closed (`FERRITE_DASD_USAGE`, a diagnostic
    /// aid; D195).
    pub fn with_usage_report(mut self, report: Box<dyn Fn(String) + Send>) -> Self {
        self.report = Some(usage::Report(report));
        self
    }

    /// The device's usage counts as the operator reaches them (D197).
    pub fn usage_counts(&self) -> usage::UsageCounts {
        usage::UsageCounts(self.usage.clone())
    }

    /// The device with a channel-switch feature of its 3880 installed
    /// (D64): Device Reserve, Device Release and Unconditional Reserve
    /// are accepted instead of rejected. A 3370 on two control units is
    /// given it too, as its string switch makes them valid (D198 Q4).
    pub fn with_channel_switch(mut self) -> Self {
        self.switch = true;
        self
    }

    /// The Write Inhibit switch in the Read-Only position (D141,
    /// `readonly` without shadow files): a Locate to write data, write
    /// and check, or format a defective block ends with unit check,
    /// command reject and write inhibited ([3880] pp. 3-7, 3-8, 7-3;
    /// [1657] "Read/Write or Read Only Switches"); sense byte 14 bit 0
    /// shows it ([3880] p. 7-10).
    pub fn with_read_only(mut self) -> Self {
        self.read_only = true;
        self
    }

    /// The device's channel paths in its CPC, its own and the further ones
    /// (D211), and the channels its 3880's channel-switch feature attaches
    /// to (one without), for the channel letters of its usage counts (D195
    /// Q1, N113; D213 Q3). Without, one path and one channel.
    pub fn with_channels(mut self, paths: u16, switch: u8) -> Self {
        self.channels = (paths.max(1), switch.max(1));
        self
    }

    /// The 3370 on two control units: the channel letters of the CPC's
    /// own interfaces by the control unit each comes through (D198 Q7,
    /// [`usage::Places`]); [`Self::with_channels`] then gives the paths and
    /// the switch of the control unit of its own channel path.
    pub fn with_places(mut self, places: usage::Places) -> Self {
        self.places = places;
        self
    }

    /// Whether the device is reserved, to any interface.
    pub fn reserved(&self) -> bool {
        !self.holders.reserved.is_empty()
    }

    /// The device's blocks: the image's.
    pub fn blocks(&self) -> u32 {
        self.image.blocks()
    }

    /// Sets the sense bytes 0, 1 and 7 (format 0) for a unit check.
    fn check(&mut self, byte0: u8, byte1: u8, message: u8) -> u8 {
        self.sense = [0; 24];
        self.offloading = None;
        self.sense[0] = byte0;
        self.sense[1] = byte1;
        self.sense[7] = message;
        FAILED
    }

    fn reject(&mut self, message: u8) -> u8 {
        self.check(COMMAND_REJECT, 0, message)
    }

    /// The image could not be read or written: equipment check.
    fn equipment_check(&mut self) -> u8 {
        self.check(EQUIPMENT_CHECK, 0, message::NONE)
    }

    /// The ID of the 3880 storage director `interface` comes through (D221
    /// Q2), as for its contingent connection ([`Self::place`]).
    fn director_id(&self, interface: Interface) -> u8 {
        let route = usage::own_slot(interface).and_then(|slot| self.routes.get(slot));
        crate::dasd::paths::director_at(route, &self.director, self.token, interface)
            .0
            .id()
    }

    /// The sense bytes with the cylinder and head of the most recent
    /// positioning in bytes 3 to 5 ([3880] p. 7-5); for the 0671 and the
    /// 933x the access position and cyclical group of their geometry
    /// (N97, N104). For the 0671 also the block in bytes 18 to 21, where
    /// VM/ESA reads the failing block of format 0 (D142 Q6, N97; Hercules:
    /// zeros, H199); the 933x's stay zero, as VM/ESA's DMKDAU reads no
    /// block there for them (D146 Q6, N104).
    ///
    /// The 3310's bytes 3-6 are the physical cylinder, head and sector
    /// ([3310] p. 6-4) by p. 1-1's geometry, our reading, as the manual
    /// gives no formula (N105): the access position is the block / 352,
    /// its cylinder the same below 64 and one more from 64 on, cylinder 64
    /// being the alternate one; the head (the block mod 352) / 32, the
    /// sector the block mod 32. It has no drive status bytes.
    fn sense_bytes(&self) -> [u8; 24] {
        let mut s = self.sense;
        let per_cylinder = self.model.blocks_per_cylinder();
        let mut cylinder = self.position / per_cylinder;
        let head = (self.position % per_cylinder) / self.model.blocks_per_track();
        if self.model.is_3310() {
            if cylinder >= 64 {
                cylinder += 1;
            }
            s[6] = (self.position % self.model.blocks_per_track()) as u8;
        }
        s[3..5].copy_from_slice(&(cylinder as u16).to_be_bytes());
        s[5] = head as u8;
        if self.model.is_0671() {
            s[18..22].copy_from_slice(&self.position.to_be_bytes());
        }
        // The 3370's format 0: the ID of the storage director the Sense came
        // through in byte 21 ([3880] p. 7-7; D221 Q3). Its other formats
        // have none there (pp. 7-12, 7-17, 7-19) or do not arise (format 2,
        // as Diagnostic Control is not modelled).
        if self.model.is_3370() && s[7] >> 4 == 0 {
            s[21] = self.director_id(self.current);
        }
        // Byte 14 bit 0, write inhibit, with byte 11 bit 0 off (p. 7-10;
        // D141); the drive status bytes are otherwise zero. They are
        // format 0's: formats 4 and 5 have the Locate parameters there
        // (pp. 7-17, 7-19).
        if self.read_only && !self.model.is_3310() && s[7] >> 4 == 0 {
            s[14] |= 0x80;
        }
        s
    }

    /// Read Device Characteristics, 32 bytes ([3880] pp. 3-19, 3-20; the
    /// 0671's as the P/370's AWS3880.EXE gives its row, D142 Q4, N98).
    fn characteristics(&self) -> [u8; 32] {
        let mut c = [0u8; 32];
        c[0] = 0x30;
        c[1] = 0x08;
        c[2] = 0x21;
        c[3] = self.model.unit_type();
        c[4..6].copy_from_slice(&(BLOCK as u16).to_be_bytes());
        c[6..10].copy_from_slice(&self.model.blocks_per_track().to_be_bytes());
        c[10..14].copy_from_slice(&self.model.blocks_per_cylinder().to_be_bytes());
        c[14..18].copy_from_slice(&self.blocks().to_be_bytes());
        c
    }

    /// The 24 bytes of the usage counts in format 6 (D195 Q2): byte 2 bit
    /// 3, environmental data present ([3880] p. 7-4; [3310] p. 6-3); byte
    /// 7 format 6 and its message; the blocks read in bytes 8-10, the
    /// blocks written with verify in bytes 15-17 and the seeks in bytes
    /// 19-20, big-endian ([3880] pp. 7-20, 7-21; [3310] Fig. 6-3); the
    /// error counts zero. The message is the channel's letter, 8 to B for
    /// the channels A to D ([3880] p. 7-20): on the 3370 that of the
    /// interface whose set it is, at most as many as its 3880's
    /// channel-switch feature attaches to (D213 Q3; the letters as on the
    /// CKD drives, N113); 8, channel A, on the 0671 and the 933x, which
    /// have one path; on the 3310 0, "Read and Reset Buffered Log", or the
    /// counter whose overflow is offloaded: 1 the blocks read, 4 the blocks
    /// written with verify, 6 the access motions ([3310] p. 6-14). On the
    /// 3370 the ID of the storage director `interface` comes through in
    /// byte 6, "For Format 6, byte 6 identifies the storage director"
    /// ([3880] p. 7-6; D221 Q3); byte 21 "Not used. Set to zero." (p. 7-20).
    fn usage_record(&self, interface: Interface, overflowed: Option<Counter>) -> [u8; 24] {
        let counts = self.usage.counts(interface);
        let mut log = [0u8; 24];
        log[2] = ENVIRONMENTAL_DATA_PRESENT;
        log[7] = if self.model.is_3310() {
            0x60 | match overflowed {
                None => 0,
                Some(Counter::Read) => 1,
                Some(Counter::Verified) => 4,
                Some(Counter::Seeks) => 6,
                // The FBA drives keep no error counts (D199 Q8).
                Some(Counter::Correctable | Counter::Retried) => 0,
            }
        } else {
            0x68 + self
                .usage
                .letter_of(interface, self.channels, &self.places, 4)
        };
        if self.model.is_3370() {
            log[6] = self.director_id(interface);
        }
        log[8..11].copy_from_slice(&counts.read.to_be_bytes()[1..]);
        log[15..18].copy_from_slice(&counts.verified.to_be_bytes()[1..]);
        log[19..21].copy_from_slice(&(counts.seeks as u16).to_be_bytes());
        log
    }

    /// The sense bytes to the program, then reset: Sense, and Device
    /// Reserve, Device Release and Unconditional Reserve. Where a
    /// counter's overflow put the usage counts there, those as they were
    /// made, and the counts are reset (D195 Q3, D197 Q1). The record of
    /// another interface's offload, which only Unconditional Reserve
    /// reaches past that interface's contingent allegiance, is that
    /// interface's: the program reads the sense bytes of no unit check,
    /// and the offload stays owed, presented again at that interface's
    /// next program, so that the system whose counts they are logs them
    /// (model choice, D213, N113).
    fn transfer_sense(&mut self, data: &mut dyn DataTransfer) {
        match self.offloading.take() {
            Some(interface) if interface == self.current => {
                data.store(&self.sense);
                self.usage.reset(interface, true);
            }
            Some(_) => {
                self.sense = [0; 24];
                data.store(&self.sense_bytes());
            }
            None => {
                data.store(&self.sense_bytes());
            }
        }
        self.sense = [0; 24];
    }

    /// Define Extent ([3880] pp. 3-3 to 3-5; the 3310's [3310] pp. 4-2,
    /// 4-3).
    fn define_extent(&mut self, data: &mut dyn DataTransfer) -> u8 {
        // Not after a Define Extent or Read IPL in the chain; on the 3310
        // after a Define Extent whose mask bit 6 allows another one, which
        // then replaces the extent (p. 4-3; Read IPL's mask is zero).
        if let Some(extent) = self.extent
            && !(self.model.is_3310() && extent.mask & 0x02 != 0)
        {
            return self.reject(message::INVALID_SEQUENCE);
        }
        let mut p = [0u8; 16];
        if data.fetch(&mut p) < p.len() {
            return self.reject(message::COUNT_TOO_SHORT);
        }
        let word = |at: usize| u32::from_be_bytes([p[at], p[at + 1], p[at + 2], p[at + 3]]);
        let (mask, offset, first, last) = (p[0], word(4), word(8), word(12));
        if self.model.is_3310() {
            // Bytes 1-3 zero; the mask's code 10 and bits 2-3 and 7 not
            // set; bit 4, the CE area, not modelled (N52, N105).
            if p[1..4] != [0, 0, 0] || mask >> 6 == 0b10 || mask & 0x31 != 0 || mask & 0x08 != 0 {
                return self.reject(message::INVALID_ARGUMENT);
            }
        } else {
            // Bytes 2-3, the block size: 512, or zero for 512.
            let size = u16::from_be_bytes([p[2], p[3]]);
            if size != 0 && usize::from(size) != BLOCK {
                self.reject(message::INVALID_ARGUMENT);
                self.sense[1] = BLOCK_SIZE_EXCEPTION;
                return FAILED;
            }
            // The mask: bits 0-1 not 10 (model choice: invalid, where p.
            // 3-4 has "must not be used"), bits 2-3 and 6-7 zero, bit 4
            // the CE area (N52); byte 1 zero.
            if mask >> 6 == 0b10 || mask & 0x33 != 0 || mask & 0x08 != 0 || p[1] != 0 {
                return self.reject(message::INVALID_ARGUMENT);
            }
        }
        // The extent within the device (p. 3-5).
        if last < first || u64::from(offset) + u64::from(last - first) >= u64::from(self.blocks()) {
            return self.reject(message::INVALID_ARGUMENT);
        }
        self.extent = Some(Extent {
            mask,
            offset,
            first,
            last,
        });
        self.located = None;
        END
    }

    /// Locate ([3880] pp. 3-6 to 3-9).
    fn locate(&mut self, data: &mut dyn DataTransfer) -> u8 {
        self.located = None;
        // After a Read IPL or Define Extent in the chain.
        let Some(extent) = self.extent else {
            return self.reject(message::INVALID_SEQUENCE);
        };
        let mut p = [0u8; 8];
        if data.fetch(&mut p) < p.len() {
            return self.reject(message::COUNT_TOO_SHORT);
        }
        let replication = u32::from(p[1]);
        let count = u32::from(u16::from_be_bytes([p[2], p[3]]));
        let relative = u32::from_be_bytes([p[4], p[5], p[6], p[7]]);
        // Byte 0: bits 0-2 zero, bit 3 not used, bits 4-7 the operation;
        // the 3310's bits 0-3 zero ([3310] p. 4-4).
        let reserved = if self.model.is_3310() { 0xF0 } else { 0xE0 };
        let operation = match (p[0] & reserved, p[0] & 0x0F) {
            (0, 0x4) => Operation::FormatDefective,
            (0, 0x1) => Operation::Write,
            (0, 0x5) => Operation::WriteCheck,
            (0, 0x2) => Operation::ReadReplicated,
            (0, 0x6) => Operation::Read,
            _ => return self.reject(message::INVALID_ARGUMENT),
        };
        if count == 0 {
            return self.reject(message::INVALID_ARGUMENT);
        }
        // The blocks against the extent: the replication count's for read
        // replicated data, one for format defective block (p. 3-9). The
        // 3310 uses byte 1 only for read replicated data ([3310] p. 4-4).
        let span = match operation {
            Operation::FormatDefective => 1,
            Operation::ReadReplicated if replication < count || replication % count != 0 => {
                return self.reject(message::INVALID_ARGUMENT);
            }
            Operation::ReadReplicated => replication,
            _ if replication != 0 && !self.model.is_3310() => {
                return self.reject(message::INVALID_ARGUMENT);
            }
            _ => count,
        };
        if self.model.is_3310() {
            // The mask and the Read-Only state are the Write's to check
            // ([3310] p. 4-8, Fig. 5-1; N106). Format defective block,
            // which no Write follows, is checked here: the mask must permit
            // all writes (message 2, as "Define Extent prerequisites are
            // not satisfied", p. 6-7), and the device must take writes.
            if operation == Operation::FormatDefective {
                if extent.writes() != 0b11 {
                    return self.reject(message::INVALID_SEQUENCE);
                }
                if self.read_only {
                    return self.check(COMMAND_REJECT, WRITE_INHIBITED, message::NONE);
                }
            }
        } else {
            // The Write Inhibit switch in the Read-Only position, checked
            // with the mask (pp. 3-7, 3-8; D141).
            if self.read_only
                && matches!(
                    operation,
                    Operation::FormatDefective | Operation::Write | Operation::WriteCheck
                )
            {
                return self.check(COMMAND_REJECT, WRITE_INHIBITED, message::NONE);
            }
            // The mask: format defective block only where it permits all
            // writes, write data where it permits writes (pp. 3-7, 3-8).
            let inhibited = match operation {
                Operation::FormatDefective => extent.writes() != 0b11,
                Operation::Write | Operation::WriteCheck => extent.writes() == 0b01,
                _ => false,
            };
            if inhibited {
                return self.reject(message::INVALID_ARGUMENT);
            }
        }
        // Every block within the extent, or file protected (pp. 3-9, 7-3);
        // the 3310's with message 5 and, in bytes 18-21, the Locate's first
        // block in the data set's numbering ([3310] pp. 6-6, 6-7; N105).
        if relative < extent.first
            || u64::from(relative) + u64::from(span) - 1 > u64::from(extent.last)
        {
            if self.model.is_3310() {
                let status = self.check(0, FILE_PROTECTED, message::OUTSIDE_EXTENT);
                self.sense[18..22].copy_from_slice(&relative.to_be_bytes());
                return status;
            }
            return self.check(0, FILE_PROTECTED, message::NONE);
        }
        let block = extent.offset + (relative - extent.first);
        // A seek of the usage counts: the access position moves to another
        // cylinder (D195 Q1).
        let per_cylinder = self.model.blocks_per_cylinder();
        if block / per_cylinder != self.position / per_cylinder {
            self.usage.add(self.current, Counter::Seeks, 1);
        }
        self.position = block;
        if operation == Operation::FormatDefective && self.model.is_3370() {
            let status = self.format_defective(block);
            if status != END {
                return status;
            }
        }
        // A replication count equal to the block count is read data
        // (p. 3-9); either reads the first unit (N53).
        self.located = Some(Located {
            operation,
            block,
            count: if operation == Operation::FormatDefective {
                1
            } else {
                count
            },
        });
        END
    }

    /// The Locate a Read or a Write is chained from, oriented by
    /// `oriented`, or the command is rejected (pp. 3-10, 3-13).
    fn chained_from_locate(
        &mut self,
        previous: u8,
        oriented: fn(Operation) -> bool,
    ) -> Result<Located, u8> {
        match self.located {
            Some(l) if previous == 0x43 && oriented(l.operation) => Ok(l),
            _ => Err(self.reject(message::INVALID_SEQUENCE)),
        }
    }

    /// Format Defective Block on the 3370 (D199 Q3; [3880] pp. 3-7, 3-8):
    /// the block is flagged and an alternate assigned, kept in the
    /// sidecar; the data stays at the block's place, as the alternate is
    /// not addressable (N122). The alternate area holds 62 blocks a
    /// cylinder, one track's (N122); when it is used up, unit check,
    /// command reject and operation incomplete, format 0 message C (pp.
    /// 7-1, 7-4, 7-8). A block flagged already stays as it is. A sidecar
    /// that cannot be written is an equipment check, and the block is not
    /// flagged.
    fn format_defective(&mut self, block: u32) -> u8 {
        if self.defective.contains(&block) {
            return END;
        }
        let cylinders = self.blocks().div_ceil(self.model.blocks_per_cylinder());
        let alternates = u64::from(cylinders) * u64::from(self.model.blocks_per_track());
        if self.defective.len() as u64 >= alternates {
            return self.check(
                COMMAND_REJECT,
                OPERATION_INCOMPLETE,
                message::ALTERNATES_EXHAUSTED,
            );
        }
        if let Some((file, origin)) = &self.sidecar
            && file.add(origin + u64::from(block)).is_err()
        {
            return self.equipment_check();
        }
        self.defective.insert(block);
        END
    }

    /// Read ([3880] pp. 3-10, 3-11): the Locate's blocks; a CCW count
    /// that ends sooner stops the transfer, and the storage director reads
    /// on to the last block. A fault the operator set ends the read at
    /// its block (D199 Q5, [`Self::meet_blocks`]).
    fn read(&mut self, previous: u8, data: &mut dyn DataTransfer) -> u8 {
        let located = match self.chained_from_locate(previous, |o| {
            matches!(o, Operation::Read | Operation::ReadReplicated)
        }) {
            Ok(l) => l,
            Err(status) => return status,
        };
        self.read_blocks(located, data)
    }

    /// Reads `located`'s blocks to the channel.
    fn read_blocks(&mut self, located: Located, data: &mut dyn DataTransfer) -> u8 {
        let end = located.block + located.count;
        let mut buf = vec![0u8; Self::buffer(located)];
        let mut block = located.block;
        // The channel takes the data.
        let mut taken = true;
        while block < end {
            let mut n = CHUNK.min(end - block);
            let check = if self.faulty {
                self.meet_blocks(located, block, n, true)
            } else {
                None
            };
            if let Some(c) = &check {
                n = c.transferred(block);
            }
            if taken && n > 0 {
                let part = &mut buf[..n as usize * BLOCK];
                if self.image.read(block, part).is_err() {
                    self.usage
                        .add(self.current, Counter::Read, block - located.block);
                    self.position = block;
                    return self.equipment_check();
                }
                // A correctable check: the block as the drive read it,
                // with the pattern's bits inverted (D199 Q5).
                as_read(&mut part[(n as usize - 1) * BLOCK..], &check);
                taken = data.store(part) == part.len();
            }
            block += n;
            if let Some(c) = check {
                self.usage
                    .add(self.current, Counter::Read, c.transferred(located.block));
                return self.block_check(located, c, data);
            }
            // The storage director reads on to the last block; only a fault
            // could show it.
            if !taken && !self.faulty {
                break;
            }
        }
        // The blocks read, to the last (D195 Q1).
        self.usage.add(self.current, Counter::Read, located.count);
        self.position = end - 1;
        END
    }

    /// Write ([3880] pp. 3-13 to 3-15): the Locate's blocks; a CCW count
    /// that ends sooner leaves zeros to the last block. A fault the
    /// operator set in a block's ID field ends the write before that
    /// block (D199 Q5): the data of the blocks before it is written.
    fn write(&mut self, previous: u8, data: &mut dyn DataTransfer) -> u8 {
        let located = match self.chained_from_locate(previous, |o| {
            matches!(o, Operation::Write | Operation::WriteCheck)
        }) {
            Ok(l) => l,
            Err(status) => return status,
        };
        // The 3310 checks the mask and its Read-Only state here: a mask
        // that inhibits all writes is a Define Extent prerequisite the Write
        // does not satisfy, message 2 ([3310] pp. 4-8, 6-7; Fig. 5-1 note
        // 1d); writing on the Read-Only device command reject and write
        // inhibited (Fig. 5-1; N106).
        if self.model.is_3310() {
            if self.extent.is_some_and(|e| e.writes() == 0b01) {
                return self.reject(message::INVALID_SEQUENCE);
            }
            if self.read_only {
                return self.check(COMMAND_REJECT, WRITE_INHIBITED, message::NONE);
            }
        }
        let end = located.block + located.count;
        let mut buf = vec![0u8; Self::buffer(located)];
        let mut block = located.block;
        let mut exhausted = false;
        while block < end {
            let mut n = CHUNK.min(end - block);
            let check = if self.faulty {
                self.meet_blocks(located, block, n, false)
            } else {
                None
            };
            if let Some(c) = &check {
                n = c.transferred(block);
            }
            if n > 0 {
                let part = &mut buf[..n as usize * BLOCK];
                let got = if exhausted { 0 } else { data.fetch(part) };
                exhausted |= got < part.len();
                part[got..].fill(0);
                if self.image.write(block, part).is_err() {
                    self.verified(located, block - located.block);
                    self.position = block;
                    return self.equipment_check();
                }
            }
            block += n;
            if let Some(c) = check {
                self.verified(located, c.transferred(located.block));
                return self.block_check(located, c, data);
            }
        }
        self.verified(located, located.count);
        self.position = end - 1;
        END
    }

    /// The faults of `n` blocks from `from` on, in their order (D199 Q5):
    /// the first that ends the command. The storage director reads each
    /// block's ID field, then, for a read, its data area. A fault in an ID
    /// field: `temporary` is "reoriented and repeated", invisible;
    /// `permanent` ends the command before the block ([3880] p. 6-9). In a
    /// data area: `temporary` in the command's first block is retried,
    /// invisible ("the command is retried until the error is corrected",
    /// p. 6-8); any other ends the command at the block. A defective block
    /// is not read: its references go to its alternate (D199 Q3).
    #[cold]
    fn meet_blocks(
        &mut self,
        located: Located,
        from: u32,
        n: u32,
        read: bool,
    ) -> Option<BlockCheck> {
        let faults = self.faults.clone()?;
        for block in from..from + n {
            if self.defective.contains(&block) {
                continue;
            }
            let place = faults::Place::Block(u64::from(block));
            match faults.meet(place, None, Area::Id) {
                Some(Met::Permanent) => {
                    return Some(BlockCheck {
                        block,
                        area: Area::Id,
                        met: Met::Permanent,
                    });
                }
                Some(Met::Temporary) => {
                    let _ = faults.meet(place, None, Area::Id);
                }
                _ => {}
            }
            if !read {
                continue;
            }
            match faults.meet(place, None, Area::Data) {
                Some(Met::Temporary) if block == located.block => {
                    let _ = faults.meet(place, None, Area::Data);
                }
                Some(met) => {
                    return Some(BlockCheck {
                        block,
                        area: Area::Data,
                        met,
                    });
                }
                None => {}
            }
        }
        None
    }

    /// The command ends at `c`'s block (D199 Q5): channel end, device end
    /// and unit check, data check, and the sense formats of [3880] pp.
    /// 7-17 to 7-19.
    /// - A correctable data area: format 5 message 0, correctable, the
    ///   blocks transferred with the block in error, the error displacement
    ///   from the end of its data field and the pattern; operation
    ///   incomplete in a block other than the last (p. 7-3). Command retry
    ///   orients the program to the command's first CCW (p. 6-8; D199 Q6
    ///   (b)).
    /// - An uncorrectable data area: format 4 message 1, the blocks
    ///   transferred without the block in error and its offset from the
    ///   beginning of the media. In the command's first block the retries
    ///   failed: permanent error. In a later block, operation incomplete,
    ///   and command retry orients the program, whose restart "begins
    ///   reading from the block that was in error" (p. 6-8).
    /// - An ID field: format 4 message 0, permanent error ("uncorrectable
    ///   block ID", p. 6-9), operation incomplete in a block other than the
    ///   first (p. 7-3).
    ///
    /// With operation incomplete, bytes 8-15 are the Locate parameters
    /// that continue the operation at the block to go on at (p. 7-17; our
    /// reading of their values, N122): read data for a read, the write's
    /// operation for a write, as p. 6-3 reads byte 8 bit 7 for the restart's
    /// command.
    fn block_check(&mut self, located: Located, c: BlockCheck, data: &mut dyn DataTransfer) -> u8 {
        let first = c.block == located.block;
        let last = c.block + 1 == located.block + located.count;
        self.position = c.block;
        let (byte1, byte7, go_on, orient) = match (&c.area, &c.met) {
            (Area::Data, Met::Correctable { .. }) => {
                (0, FORMAT_5, (!last).then_some(c.block + 1), true)
            }
            (Area::Data, Met::Permanent) if first => (PERMANENT_ERROR, FORMAT_4 | 1, None, false),
            (Area::Data, _) => (0, FORMAT_4 | 1, Some(c.block), true),
            _ => (
                PERMANENT_ERROR,
                FORMAT_4,
                (!first).then_some(c.block),
                false,
            ),
        };
        let status = self.check(DATA_CHECK, byte1, byte7);
        if let Some(block) = go_on {
            self.sense[1] |= OPERATION_INCOMPLETE;
            let p = self.locate_parameters(located, block);
            self.sense[8..16].copy_from_slice(&p);
        }
        let transferred = c.transferred(located.block) as u16;
        self.sense[16..18].copy_from_slice(&transferred.to_be_bytes());
        match c.met {
            Met::Correctable { at, pattern } => {
                self.sense[2] = CORRECTABLE;
                let at = (at as usize).min(BLOCK - pattern.len());
                self.sense[18..20].copy_from_slice(&((BLOCK - at) as u16).to_be_bytes());
                self.sense[20..20 + pattern.len()].copy_from_slice(&pattern);
            }
            _ => self.sense[18..22].copy_from_slice(&c.block.to_be_bytes()),
        }
        if orient {
            data.orient();
        }
        status
    }

    /// The Locate parameters that continue `located`'s operation at
    /// `block` to its last block (D199 Q5): read data for a read, the
    /// operation of the write; the block in the data set's numbering.
    fn locate_parameters(&self, located: Located, block: u32) -> [u8; 8] {
        let operation = match located.operation {
            Operation::Write => 0x01,
            Operation::WriteCheck => 0x05,
            _ => 0x06,
        };
        let extent = self.extent.expect("a Locate's extent");
        let count = (located.block + located.count - block) as u16;
        let relative = extent.first + (block - extent.offset);
        let mut p = [operation, 0, 0, 0, 0, 0, 0, 0];
        p[2..4].copy_from_slice(&count.to_be_bytes());
        p[4..8].copy_from_slice(&relative.to_be_bytes());
        p
    }

    /// The bytes of the buffer a Read or a Write moves its blocks through:
    /// the Locate's blocks, at most [`CHUNK`] at a time, so that a program
    /// of a few blocks does not clear a buffer of 64.
    fn buffer(located: Located) -> usize {
        CHUNK.min(located.count) as usize * BLOCK
    }

    /// The blocks written with verify, by a Write in the domain of a
    /// Locate whose operation is write and check (D195 Q1).
    fn verified(&mut self, located: Located, blocks: u32) {
        if located.operation == Operation::WriteCheck {
            self.usage.add(self.current, Counter::Verified, blocks);
        }
    }

    /// Read IPL ([3880] p. 3-12): the extent of the whole device with the
    /// mask zero, and block 0. The 3310's only as the chain's first
    /// command ([3310] p. 4-7; data chaining is not a new command).
    fn read_ipl(&mut self, previous: u8, data: &mut dyn DataTransfer) -> u8 {
        if previous != 0 && (previous != 0x02 || self.model.is_3310()) {
            return self.reject(message::INVALID_SEQUENCE);
        }
        self.extent = Some(Extent {
            mask: 0,
            offset: 0,
            first: 0,
            last: self.blocks() - 1,
        });
        self.located = None;
        self.position = 0;
        // Block 0's faults, as a Read's (D199 Q5).
        let located = Located {
            operation: Operation::Read,
            block: 0,
            count: 1,
        };
        let check = if self.faulty {
            self.meet_blocks(located, 0, 1, true)
        } else {
            None
        };
        if check.as_ref().is_none_or(|c| c.transferred(0) == 1) {
            let mut block = [0u8; BLOCK];
            if self.image.read(0, &mut block).is_err() {
                return self.equipment_check();
            }
            as_read(&mut block, &check);
            data.store(&block);
        }
        match check {
            Some(c) => self.block_check(located, c, data),
            None => END,
        }
    }

    /// Device Reserve, Device Release and Unconditional Reserve ([3880]
    /// pp. 3-21 to 3-24): the sense bytes as Sense, and the reservation of
    /// the interface that issues it ("reserves the addressed device to the
    /// channel that issued the command"); a release ends only its own.
    /// Device Reserve and Device Release not after Define Extent or Read
    /// IPL, which sets an extent; Unconditional Reserve only as the first
    /// command. Unconditional Reserve also takes the device from another
    /// interface's reservation or program ([`Paths::execute_from`]), whose
    /// interruption is lost between its commands (p. 3-23; D215 Q1); the
    /// other interface gets no unit check, as the book gives none (D215
    /// Q3), and the sense bytes are read as they are, as on the CKD drives
    /// (N41).
    fn reserve(&mut self, command: u8, previous: u8, data: &mut dyn DataTransfer) -> u8 {
        let out_of_sequence = match command {
            0x14 => previous != 0,
            _ => self.extent.is_some(),
        };
        if out_of_sequence {
            return self.reject(message::INVALID_SEQUENCE);
        }
        self.transfer_sense(data);
        match command {
            0x94 => {
                self.holders.reserved.remove(&self.current);
            }
            _ => {
                self.holders.reserved = std::collections::BTreeSet::from([self.current]);
                if command == 0x14 {
                    self.holders.contingent = None;
                }
            }
        }
        END
    }

    /// The state of one channel program: it ends with the program, with
    /// an Unconditional Reserve from another interface, or with a reset of
    /// the interface whose program it is. The next program starts without
    /// an extent, whichever interface it comes from (D213 Q3).
    fn end_chain(&mut self) {
        self.extent = None;
        self.located = None;
        self.previous = 0;
    }
}

impl<F: Read + Write + Seek> FbaDrive<F> {
    /// A command on the device, for the interface that holds it.
    fn command(&mut self, command: u8, data: &mut dyn DataTransfer) -> u8 {
        // Device Reserve, Device Release and Unconditional Reserve read
        // the sense bytes as Sense does.
        let reads_sense = command == 0x04 || (self.switch && matches!(command, 0xB4 | 0x94 | 0x14));
        // A set of usage counts that overflowed, or that the operator made
        // owe an offload (D195 Q3, D197 Q1): at the program's first command
        // unit check in initial status, the counts in the sense bytes; a
        // Sense as that command reads them at once, and a command that reads
        // the sense bytes of an earlier unit check reads those (as the CKD
        // drives, `Dasd::offload`; N113).
        if self.previous == 0
            && let Some(overflowed) = self.usage.owed(self.current)
            && !(reads_sense && self.sense != [0; 24])
        {
            self.sense = self.usage_record(self.current, Some(overflowed));
            self.offloading = Some(self.current);
            if command != 0x04 {
                return unit::UNIT_CHECK;
            }
        }
        // The sense bytes are reset by zero initial status for any command
        // but No-op ([3880] p. 3-16).
        if !reads_sense && command != 0x03 {
            self.sense = [0; 24];
            self.offloading = None;
        }
        // The errors of the medium are looked at only while one is set
        // (D199 Q4).
        self.faulty = self.faults.as_ref().is_some_and(faults::Faults::armed);
        let previous = std::mem::replace(&mut self.previous, command);
        match command {
            0x03 => END,
            0x63 => self.define_extent(data),
            0x43 => self.locate(data),
            0x42 => self.read(previous, data),
            0x41 => self.write(previous, data),
            0x02 => self.read_ipl(previous, data),
            0x04 => {
                self.transfer_sense(data);
                END
            }
            // Sense ID ([3880] p. 3-17; the 0671's by D142 Q5, the 933x's
            // and the 3310's by D146 Q5).
            0xE4 => {
                data.store(&self.model.sense_id());
                END
            }
            // Read and Reset Buffered Log: the usage counts, then they are
            // reset (D195 Q2; [3880] p. 3-18; [3310] p. 4-10).
            0xA4 => {
                let mut log = [0u8; 32];
                log[..24].copy_from_slice(&self.usage_record(self.current, None));
                data.store(&log[..self.model.buffered_log_length()]);
                self.usage.reset(self.current, false);
                END
            }
            0x64 => {
                data.store(&self.characteristics());
                END
            }
            0xB4 | 0x94 | 0x14 if self.switch => self.reserve(command, previous, data),
            // The diagnostic commands (X'F3', X'C4') are not modelled.
            _ => self.reject(message::INVALID_COMMAND),
        }
    }
}

impl<F: Read + Write + Seek + Send + 'static> Device for FbaDrive<F> {
    /// A device no other interface reaches runs the command as before
    /// D213: no other interface can hold it.
    /// The storage director's contingent connection answers a program's
    /// first command first, the holder's every command but No-op ends it,
    /// and a unit check opens it (D217).
    fn execute(&mut self, command: u8, data: &mut dyn DataTransfer) -> u8 {
        if !self.holders.shared() {
            let first = self.previous == 0;
            if let Some(status) = self.place(LOCAL).and_then(|p| p.select(command, first)) {
                return status;
            }
            let status = self.command(command, data);
            if let Some(place) = self.place(LOCAL) {
                place.ended(status);
            }
            return status;
        }
        self.execute_from(LOCAL, command, data)
    }

    fn chain_end(&mut self) {
        if !self.holders.shared() {
            self.end_chain();
            return;
        }
        self.chain_end_from(LOCAL);
    }

    /// A device end owed to the device's own channel, which was presented
    /// busy while another interface held the device (D213), or a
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

    /// The device's own channel waits at a command of a program another
    /// interface's Unconditional Reserve ended: its interruption is lost,
    /// until HALT I/O, CLEAR I/O or a system reset (D215 Q1).
    fn waiting(&mut self) -> bool {
        self.unanswered.contains(&LOCAL)
    }

    /// A system reset ends the reservation to the resetting channel only
    /// ([3880] p. 3-21).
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

    /// The 3370 takes more than one interface (D213 Q1); the 0671, the
    /// 3310 and the 933x have one path, and take none.
    fn paths(&mut self) -> Option<&mut dyn Paths> {
        if self.model.is_3370() {
            Some(self)
        } else {
            None
        }
    }

    /// The image's writes go to its file as they are made; a flush of all
    /// (`before` none) also synchronizes the file with the host's disk. One
    /// of what is old does not try that, and leaves a failure as it was.
    fn flush(&mut self, before: Option<std::time::Instant>) -> Flushed {
        if before.is_none() {
            self.unsynchronized = self.image.flush().err().map(|e| Failure {
                error: e.to_string(),
                effect: Effect::EquipmentCheck,
            });
        }
        Flushed {
            oldest: None,
            failure: self.unsynchronized.clone(),
            ready: false,
        }
    }

    /// The image is closed as the end of its use does: a CFBA image's
    /// free space and header, its option "opened" off (D140).
    fn close(&mut self) -> Option<String> {
        if let Some(usage::Report(report)) = &self.report {
            report(self.usage.report());
        }
        self.image.close().err().map(|e| e.to_string())
    }
}

impl<F: Read + Write + Seek + Send + 'static> FbaDrive<F> {
    /// The command of `interface` on the device, past the storage
    /// director's contingent connection ([`Paths::execute_from`]).
    fn run_from(&mut self, interface: Interface, command: u8, data: &mut dyn DataTransfer) -> u8 {
        if self.holders.contingent == Some(interface) && command != 0x03 {
            self.holders.contingent = None;
        }
        if !(command == 0x14 && self.switch) && self.holders.busy_to(interface) {
            return unit::BUSY;
        }
        // Unconditional Reserve from another interface takes over the
        // device; that interface's program loses its state, and between
        // its commands, "disconnected between chained commands", its
        // interruption ([3880] pp. 3-23, 3-24; D215 Q1).
        if let Some(other) = self
            .holders
            .allegiance
            .filter(|&holder| holder != interface)
        {
            self.end_chain();
            self.unanswered.insert(other);
        }
        self.holders.allegiance = Some(interface);
        self.current = interface;
        let status = self.command(command, data);
        if status & unit::UNIT_CHECK != 0 {
            self.holders.contingent = Some(interface);
        }
        status
    }
}

impl<F: Read + Write + Seek + Send + 'static> Paths for FbaDrive<F> {
    /// While another interface holds the device, busy alone and a device
    /// end owed ([3880] p. 2-8: "the busy bit appears alone ... if the
    /// device is reserved by another interface"); only Unconditional
    /// Reserve takes it nonetheless ([3880] p. 3-23: it "reserves the
    /// device to the alternate path even when the device was reserved or
    /// in use through the primary path"). Otherwise the command runs for
    /// `interface`, which then holds the device until its program ends; a
    /// unit check holds it until the interface's next command but a No-op
    /// (as on the CKD drives, D135; N41). No status (zero) to a program
    /// another interface's Unconditional Reserve ended between its
    /// commands: its interruption is lost (D215 Q1).
    ///
    /// Before all, at a program's first command, the storage director's
    /// contingent connection; the holder's every command but No-op ends
    /// it, and a unit check opens it (D217).
    fn execute_from(
        &mut self,
        interface: Interface,
        command: u8,
        data: &mut dyn DataTransfer,
    ) -> u8 {
        if self.unanswered.contains(&interface) {
            return 0;
        }
        let first = self.holders.allegiance != Some(interface);
        if let Some(status) = self.place(interface).and_then(|p| p.select(command, first)) {
            return status;
        }
        let status = self.run_from(interface, command, data);
        if let Some(place) = self.place(interface) {
            place.ended(status);
        }
        status
    }

    fn chain_end_from(&mut self, interface: Interface) {
        if self.holders.allegiance == Some(interface) {
            self.end_chain();
            self.holders.allegiance = None;
        }
        self.unanswered.remove(&interface);
        self.holders.release();
    }

    /// The device's writes go to its image as they are made: a program's
    /// end commits nothing, whichever interface it came from.
    fn commit_from(&mut self, _interface: Interface) -> Option<u8> {
        None
    }

    fn commit_later_from(&mut self, _interface: Interface) -> bool {
        false
    }

    /// Busy and status modifier while the storage director's contingent
    /// connection is busy to `interface` (D217), before the device's own
    /// busy.
    fn busy_from(&mut self, interface: Interface) -> u8 {
        match self.control_unit_busy(interface) {
            0 if self.holders.busy_to(interface) => unit::BUSY,
            status => status,
        }
    }

    /// A system reset of an interface ends its reservation and its
    /// program, and nothing of another's ("A system reset cancels
    /// reservation of a device to the resetting channel only", [3880] p.
    /// 3-21). The sense bytes of its unit check, or of its offload, are
    /// lost; an offload not yet transferred is still owed (D197 Q2).
    fn reset_from(&mut self, interface: Interface) -> bool {
        if self
            .holders
            .allegiance
            .is_none_or(|holder| holder == interface)
        {
            self.end_chain();
            self.holders.allegiance = None;
        }
        if !self.holders.shared()
            || self.holders.contingent == Some(interface)
            || self.offloading == Some(interface)
        {
            self.sense = [0; 24];
            self.offloading = None;
        }
        let reserved = self.holders.reset(interface);
        self.unanswered.remove(&interface);
        self.holders.release();
        if let Some(place) = self.place(interface) {
            place.reset();
        }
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

    /// Also the storage directors the device comes through learn it, for
    /// the control-unit ends due to its interfaces (D217).
    fn on_due(&mut self, due: Due) {
        if self.model.is_3370() {
            connection::tell_directors(&self.director, &self.routes, self.token, &due);
        }
        self.holders.on_due(due);
    }
}

#[cfg(test)]
mod tests;
