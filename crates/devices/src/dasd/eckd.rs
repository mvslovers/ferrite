//! The 3990's Define Extent (X'63'), Locate Record (X'47') and Locate
//! Record Extended (X'4B'), and the domain a Locate Record makes ([3990]
//! 3.3, 4.6.1 to 4.6.3; D144). The 3990 is a model 2 on a synchronous
//! channel: no cache, no extended operations, and an incomplete domain
//! is not reported (4.6.2.10).
//!
//! The commands of a domain run as outside it, with these differences:
//! the search and the orientation of the Locate Record run with the
//! domain's first command and fail in its ending status (4.6.2.10); the
//! sequence is the operation's own, any other command is rejected with
//! format 0, message 2; multitrack operations go on to the next cylinder
//! within the extent, and the file mask's seek bits do not apply; update
//! writes take the transfer length factor or the blocksize, which must
//! be the record's length.
//!
//! The 3880 with the speed matching buffer for the 3375 or the 3380 has
//! Define Extent and Locate Record too ([3880] pp. 4-23 to 4-32; D210),
//! with these differences: Define Extent not after a Space Count, byte 0
//! bit 6 zero, byte 1 X'C0', the blocksize as given, bytes 4-7 zero, and
//! an extent that includes a CE or SA cylinder only with byte 0 bit 5;
//! Locate Record's operations Orient, Write Data, Format Write, Read Data
//! and Write Track, the modifiers "previous" (data orientation) and
//! "search on home address", no Read Count suffix, no upper limit of the
//! transfer length factor, which is retained for the chain; an Orient's
//! search made by any following command but a control command other than
//! Space Count, a sense command, Read Sector and Read IPL; no Locate
//! Record Extended and no Read Track; and an intent violation (sense byte
//! 2 bit 4) where the 3990 has invalid track format.

use super::*;
use std::ops::RangeInclusive;

/// Locate Record's operation codes (byte 0, bits 2-7; 4.6.2.2).
const ORIENT: u8 = 0x00;
const WRITE_DATA: u8 = 0x01;
const FORMAT_WRITE: u8 = 0x03;
const READ_DATA: u8 = 0x06;
const WRITE_TRACK: u8 = 0x0B;
const READ_TRACKS: u8 = 0x0C;
const READ: u8 = 0x16;

/// The orientation modifiers (byte 0, bits 0-1).
const COUNT: u8 = 0;
const HOME_ADDRESS: u8 = 1;
const DATA: u8 = 2;
const INDEX: u8 = 3;

/// The extent of the chain's Define Extent, or the one a Read IPL
/// implies (N61): the tracks a program reaches, and the length the
/// domain's update writes take.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Extent {
    /// The first and the last track, (cylinder, head).
    begin: (u16, u16),
    end: (u16, u16),
    /// The blocksize, zero replaced by the maximum record length
    /// (4.6.1.4). On the 3880 the blocksize as given, replaced by a
    /// Locate Record's transfer length factor ([3880] p. 4-32).
    blocksize: u16,
    /// Byte 1 bit 2: CKD conversion mode.
    conversion: bool,
}

/// What a Locate Record or Locate Record Extended leaves for the commands
/// after it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Domain {
    /// The operation (byte 0, bits 2-7).
    operation: u8,
    /// The orientation modifier (byte 0, bits 0-1).
    orientation: u8,
    /// The search argument (bytes 8-12) and the sector (byte 13), for the
    /// search the first command makes; `None` once it is made.
    search: Option<([u8; 5], u8)>,
    /// The count (byte 3).
    count: u8,
    /// The records still to process, the Read Count suffix's included;
    /// for Read Tracks the tracks.
    left: u8,
    /// Byte 1 bit 7: the last command is a multitrack Read Count.
    suffix: bool,
    /// The length an update write's record must have: the transfer
    /// length factor, or the blocksize.
    length: u16,
    /// The domain's last command so far, 0 before the first.
    last: u8,
}

impl FileMask {
    /// Bits 5-6: the access authorization (4.6.1.1; on the 3880 with
    /// feature 3005, [3880] Fig. 4-2).
    pub(super) fn authorization(self) -> u8 {
        (self.value >> 1) & 3
    }
}

/// The searches and reads whose ending carries an Orient's search
/// (4.6.2.10, "Orient").
fn searches_or_reads(base: u8) -> bool {
    matches!(
        base,
        0x39 | 0x31 | 0x51 | 0x71 | 0x29 | 0x49 | 0x69 | 0x1A | 0x12 | 0x16 | 0x06 | 0x0E | 0x1E
    )
}

/// The commands that make an Orient's search on the 3880: all but "a
/// control type command (except Space Count), a sense type command, Read
/// Sector command, or a Read IPL command" ([3880] p. 4-27; D210). The
/// command's type is in its low bits: control xxxxxx11, sense xxxx0100.
fn searches_on_3880(base: u8) -> bool {
    let control = base & 0x03 == 0x03 && base != 0x0F;
    let sense = base & 0x0F == 0x04;
    !(control || sense || matches!(base, 0x22 | 0x02))
}

impl<F: Read + Write + Seek> Dasd<F> {
    /// The command of a 3990, or of a 3880 with the speed matching buffer,
    /// when a domain or the commands that make one are concerned; `None`
    /// for a command that runs as on the other storage controls. `command`
    /// has the multitrack bit, `base` not.
    pub(super) fn eckd(
        &mut self,
        command: u8,
        base: u8,
        multitrack: bool,
        data: &mut dyn DataTransfer,
    ) -> Option<u8> {
        let s3880 = self.geometry.control == StorageControl::S3880;
        // Locate Record Extended and Read Track are not the 3880's
        // ([3880] Fig. 4-1): invalid commands, in a domain too.
        if s3880 && matches!(command, 0x4B | 0xDE) {
            return None;
        }
        if let Some(domain) = self.domain {
            if domain.operation != ORIENT {
                return Some(self.in_domain(command, base, multitrack, domain, data));
            }
            // Orient: the domain ends with the track access, or with the
            // search a following search or read makes; that command runs
            // outside the domain (4.6.2.10). The chain's end before it:
            // nothing (N63).
            self.domain = None;
            let searches = if s3880 {
                searches_on_3880(base)
            } else {
                searches_or_reads(base)
            };
            if searches && let Err(status) = self.orient(&domain) {
                return Some(status);
            }
        }
        match command {
            0x63 => Some(self.define_extent(data)),
            0x47 => Some(self.locate(false, data)),
            0x4B => Some(self.locate(true, data)),
            // Read Track, Write Update Data, Write Update Key and Data,
            // Write CKD Next Track: the commands of a domain (N65).
            0xDE | 0x85 | 0x8D | 0x9D => Some(self.reject(message::INVALID_SEQUENCE)),
            _ => None,
        }
    }

    /// The cylinders a program reaches with `authorization` (N68): with
    /// normal authorization those of normal access, the primary cylinders
    /// on the 3390 and through the alternate cylinders on the 3380
    /// ([3990] Tables 161 and 164); with device support authorization,
    /// and diagnostic authorization on the 3380 A, D and E, every cylinder
    /// of the image; with diagnostic authorization on the 3390 and the
    /// 3380 J and K only the diagnostic cylinders, which no image holds
    /// (4.6.1.8).
    fn reach(&self, authorization: u8) -> u16 {
        let diagnostic_only =
            self.geometry.image_type == 0x90 || matches!(self.geometry.name, "3380-J" | "3380-K");
        match authorization {
            0 => self.cylinders,
            2 if diagnostic_only => 0,
            _ => u16::try_from(self.image.cylinders()).unwrap_or(u16::MAX),
        }
    }

    /// The cylinders a seek reaches in the chain: those of the Define
    /// Extent's authorization, otherwise those of normal access.
    pub(super) fn limit(&self) -> u16 {
        if self.extent.is_some() {
            self.reach(self.mask.authorization())
        } else {
            self.cylinders
        }
    }

    /// Whether a seek reaches `cylinder`: with a Define Extent its
    /// authorization's cylinders ([`Self::limit`]); on a 3880 with feature
    /// 3005 those of the file mask's authorization ([3880] Fig. 4-2; D203):
    /// normal access, every cylinder of the image with device support
    /// authorization ('01', '11'), and with diagnostic authorization ('10')
    /// the diagnostic and device-support cylinders of the D and E, the
    /// diagnostic (CE) cylinder of the J and K.
    ///
    /// Without feature 3005, file mask bit 5 on a 3880 "Permits ... seeks
    /// to CE and SA tracks" (Fig. 4-2): with it a seek also reaches the CE
    /// and SA cylinders (D204); the 3344's 2,800-2,805 are the image's
    /// 698-703 (D207). Those the image lacks are the tracks file's
    /// (D219, which replaces D204's and D203's "as far as the image has
    /// them").
    pub(super) fn reaches(&self, cylinder: u16) -> bool {
        let image = u16::try_from(self.image.cylinders()).unwrap_or(u16::MAX);
        if self.extent.is_none() && self.feature_3005() {
            return match self.mask.authorization() {
                0 => cylinder < self.cylinders,
                2 => self.diagnostic_cylinder(cylinder),
                _ => cylinder < image,
            };
        }
        if self.extent.is_none()
            && self.geometry.control == StorageControl::S3880
            && self.mask.authorization() == 2
        {
            return cylinder < self.cylinders || self.chart_cylinder(cylinder);
        }
        cylinder < self.limit()
    }

    /// The CE and the SA cylinders of a drive on the 3880, by the Seek's
    /// chart ([3880] p. 4-6, read from the page image; D204).
    pub(super) fn ce_and_sa(&self) -> Option<(RangeInclusive<u16>, RangeInclusive<u16>)> {
        super::chart::cylinders(self.geometry.name)
    }

    /// Whether `cylinder` is a CE or SA cylinder of the chart.
    pub(super) fn chart_cylinder(&self, cylinder: u16) -> bool {
        super::chart::on_chart(self.geometry.name, cylinder)
    }

    /// Whether `cylinder` is a CE or SA cylinder of the chart that the
    /// image lacks, whose tracks are the tracks file's (D219).
    pub(super) fn beyond_image(&self, cylinder: u16) -> bool {
        self.chart_cylinder(cylinder)
            && u32::from(self.image_cylinder(cylinder)) >= self.image.cylinders()
    }

    /// Whether the drive is a 3380 on a 3880 with feature 3005, by its
    /// Sense ID byte 3 X'05' ([3880] Fig. 4-3, note 3; D203).
    pub(super) fn feature_3005(&self) -> bool {
        self.geometry.control == StorageControl::S3880
            && self.geometry.sense_id.is_some_and(|id| id[3] == 0x05)
    }

    /// Whether the drive is a 3375 or a 3380 on a 3880 with the speed
    /// matching buffer, by its Sense ID byte 3 X'C1' or X'C3' ([3880] Fig.
    /// 4-3, notes 2 and 3; D210).
    pub(super) fn speed_matching_buffer(&self) -> bool {
        self.geometry.control == StorageControl::S3880
            && self
                .geometry
                .sense_id
                .is_some_and(|id| id[3] & 0xC0 == 0xC0)
    }

    /// Whether `cylinder` holds diagnostic (CE) tracks, or on the 3380 D
    /// and E device-support (SA) tracks, by the Seek's chart, which agrees
    /// with Read Device Characteristics' bytes 32-39 ([3880] p. 4-6, Fig.
    /// 4-4); for a diagnostic authorization on a 3880 with feature 3005
    /// (D203).
    pub(super) fn diagnostic_cylinder(&self, cylinder: u16) -> bool {
        let j_or_k = matches!(self.geometry.name, "3380-J" | "3380-K");
        self.ce_and_sa()
            .is_some_and(|(ce, sa)| ce.contains(&cylinder) || (!j_or_k && sa.contains(&cylinder)))
    }

    /// Whether `track` is a valid track address with `authorization`.
    fn valid_track(&self, track: (u16, u16), authorization: u8) -> bool {
        track.0 < self.reach(authorization) && track.1 < self.geometry.heads
    }

    /// Whether the chain's extent, if it has one, holds `track`.
    pub(super) fn in_extent(&self, track: (u16, u16)) -> bool {
        self.extent
            .is_none_or(|e| (e.begin..=e.end).contains(&track))
    }

    /// The maximum record length: 8 and Read Device Characteristics bytes
    /// 44-45 (4.6.1.4).
    fn maximum_record(&self) -> u16 {
        let rdc = self.geometry.characteristics.unwrap_or([0; 64]);
        u16::from_be_bytes([rdc[44], rdc[45]]).saturating_add(8)
    }

    /// The extent a Read IPL implies for a Locate Record without a Define
    /// Extent (N61): the volume as normal authorization reaches it, the
    /// maximum blocksize; the file mask stays X'00'. On the 3880 the
    /// blocksize is X'00': "as though it was preceded by a Define Extent
    /// command with a mask byte of X'00', a global attributes byte of
    /// X'C0', a block size of X'00', and an extent that includes the
    /// entire volume" ([3880] p. 4-56; D210).
    fn ipl_extent(&self) -> Extent {
        Extent {
            begin: (0, 0),
            end: (
                self.cylinders.saturating_sub(1),
                self.geometry.heads.saturating_sub(1),
            ),
            blocksize: if self.geometry.control == StorageControl::S3880 {
                0
            } else {
                self.maximum_record()
            },
            conversion: false,
        }
    }

    /// File protected, in ending status.
    fn protected_after(&mut self) -> Failed {
        self.check(0, FILE_PROTECTED, 0);
        END | unit::UNIT_CHECK
    }

    /// An update write whose record's length differs from the domain's, on
    /// R0 whose data is not eight bytes, or one that finds no record after
    /// the home address of the next track, in ending status: invalid track
    /// format (D144); on the 3880 with the speed matching buffer also
    /// intent violation, sense byte 2 bit 4 ([3880] pp. 11-5, 12-5;
    /// D210). Model choice: the 3880's sense has invalid track format too,
    /// as the 3990's; the manual names only byte 2 bit 4.
    fn intent_violation(&mut self) -> Failed {
        self.check(0, INVALID_TRACK_FORMAT, 0);
        if self.speed_matching_buffer() {
            self.sense[2] |= INTENT_VIOLATION;
        }
        END | unit::UNIT_CHECK
    }

    /// No record found, in ending status.
    fn not_found(&mut self) -> Failed {
        self.check(0, NO_RECORD_FOUND, 0);
        END | unit::UNIT_CHECK
    }

    /// The head switch of a multitrack operation to the next track
    /// ([3990] 4.6.2.10; [3880] p. 4-24; [1592] folios 28, 66, Fig. 24
    /// byte 1 bit 5; [3599] folios 29, 59, Fig. 47): outside a domain
    /// within the cylinder, where the file mask permits head switching
    /// (end of cylinder; file protected alone where its bits 3-4 are `11`,
    /// "Inhibit all Seek commands and head switching", [1592] folio 28;
    /// OS/VS1's IEHATLAS ends its multitrack Read Count so by design); in
    /// a domain on to the next cylinder,
    /// whatever the file mask, but with CKD conversion mode not beyond
    /// the cylinder (file protected if the next track is outside the
    /// extent, end of cylinder if it is in it). A track outside the extent
    /// is file protected.
    pub(super) fn switch_track(&mut self) -> Result<(), Failed> {
        let in_domain = self.domain.is_some();
        if !in_domain && self.mask.seeks() == 3 {
            return Err(self.protected_after());
        }
        let (mut cylinder, mut head) = (self.cylinder, self.head + 1);
        if head >= self.geometry.heads {
            let conversion = self.extent.is_some_and(|e| e.conversion);
            if in_domain && conversion && !self.in_extent((cylinder + 1, 0)) {
                return Err(self.protected_after());
            }
            if !in_domain || conversion {
                self.check(0, END_OF_CYLINDER, 0);
                return Err(END | unit::UNIT_CHECK);
            }
            cylinder += 1;
            head = 0;
        }
        // A cylinder beyond normal access that a seek reaches, as the CE
        // and SA cylinders with file mask bit 5, is switched through like
        // any other: no page of [3880] excepts it, and Device Support
        // Facilities tests the heads of the 3344, 3350, 3375 and 3380 so
        // ("switch read/write heads as a result of multi-track commands",
        // GG22-9216-0 p. 12).
        if !self.in_extent((cylinder, head))
            || (cylinder >= self.limit() && !self.reaches(cylinder))
        {
            return Err(self.protected_after());
        }
        // Where the program follows R0, a switch from a defective track
        // or an alternate, or to a defective track (D199 Q2 (b)).
        if self.medium.flags.tracks.is_empty() || self.transparent() {
            self.move_to(cylinder, head);
        } else if let Some(message) = self.switch_visible(cylinder, head, false) {
            return Err(self.track_condition(message));
        }
        // The next track's index point, at once (D232 Q8).
        self.spin_to_index();
        self.indexes = 0;
        // The 3880 with the speed matching buffer: "a record is not
        // detected after home address during execution of a Write CKD Next
        // Track, Write Update Data, or Write Update Key and Data command"
        // ([3880] pp. 11-5, 12-5; D210), the only commands that switch
        // heads in a Write Data or Format Write domain.
        if self.speed_matching_buffer()
            && self
                .domain
                .is_some_and(|d| matches!(d.operation, WRITE_DATA | FORMAT_WRITE))
            && self.track()?.records.is_empty()
        {
            return Err(self.intent_violation());
        }
        Ok(())
    }

    /// Define Extent ([3990] 4.6.1). Rejected with message 2 after a
    /// Define Extent or Set File Mask in the chain, on the 3390 after a
    /// Read IPL, and on the 3880 after a Space Count ([3880] p. 4-23); in a
    /// domain see [`Self::in_domain`]. The parameters are checked byte 1
    /// bits 0-1 first, then in the order of Table 20; on the 3880 by
    /// [`Self::invalid_extent_3880`].
    fn define_extent(&mut self, data: &mut dyn DataTransfer) -> u8 {
        let s3880 = self.geometry.control == StorageControl::S3880;
        if self.mask.set
            || (self.ipl_read && self.geometry.image_type == 0x90)
            || (s3880 && self.space_counted)
        {
            return self.reject(message::INVALID_SEQUENCE);
        }
        let mut p = [0u8; 16];
        if data.fetch(&mut p) < 16 {
            return self.reject_after(message::COUNT_TOO_SHORT);
        }
        let half = |i: usize| u16::from_be_bytes([p[i], p[i + 1]]);
        let authorization = (p[0] >> 1) & 3;
        let (begin, end) = ((half(8), half(10)), (half(12), half(14)));
        let maximum = self.maximum_record();
        let invalid = if s3880 {
            self.invalid_extent_3880(&p, begin, end)
        } else {
            p[1] & 0xC0 != 0xC0
            // Byte 0 bit 2; byte 1 bit 6 (cache fast write, not on a
            // model 2).
            || p[0] & 0x20 != 0
            || p[1] & 0x02 != 0
            || half(2) > maximum
            // Bytes 4-5 (the cache fast write ID) and byte 6.
            || p[4..7] != [0, 0, 0]
            || !self.valid_track(begin, authorization)
            || !self.valid_track(end, authorization)
            || end < begin
        };
        if invalid {
            return self.reject_after(message::INVALID_ARGUMENT);
        }
        // The mask as Set File Mask's (D143); bits 5-6 the authorization,
        // bit 7 (PCI fetch) without effect: Ferrite retries no reads.
        self.mask = FileMask {
            value: p[0],
            set: true,
        };
        // Model choice on the 3880, which states no limit and no meaning
        // of zero ([3880] p. 4-25): the blocksize as given (D210).
        self.extent = Some(Extent {
            begin,
            end,
            blocksize: if half(2) == 0 && !s3880 {
                maximum
            } else {
                half(2)
            },
            conversion: p[1] & 0x20 != 0,
        });
        // It resets the orientation.
        self.position = self.position.passed();
        self.last = Last::Other;
        self.indexes = 0;
        END
    }

    /// Whether the parameters `p` of a Define Extent on the 3880 with the
    /// speed matching buffer are invalid ([3880] pp. 4-24, 4-25, 4-109;
    /// D210): byte 0 bits 2 and 6; byte 1 other than X'C0' (p. 4-25 names
    /// bits 0-1, the table of p. 4-109 the byte); bytes 4-7; an extent
    /// address that is no track of normal access or of the CE and SA
    /// cylinders of the Seek's chart, with the 3380 A's SA cylinder X'FFFD'
    /// "interpreted as a large positive value" in the end only; an end
    /// before the beginning; an extent that includes a CE or SA cylinder
    /// without byte 0 bit 5.
    fn invalid_extent_3880(&self, p: &[u8; 16], begin: (u16, u16), end: (u16, u16)) -> bool {
        let chart = self.ce_and_sa();
        let in_chart = |c: u16| {
            chart
                .as_ref()
                .is_some_and(|(ce, sa)| ce.contains(&c) || sa.contains(&c))
        };
        let valid =
            |(c, h): (u16, u16)| (c < self.cylinders || in_chart(c)) && h < self.geometry.heads;
        let includes = chart.as_ref().is_some_and(|(ce, sa)| {
            [ce, sa]
                .iter()
                .any(|r| begin.0 <= *r.end() && *r.start() <= end.0)
        });
        p[0] & 0x22 != 0
            || p[1] != 0xC0
            || p[4..8] != [0, 0, 0, 0]
            || !valid(begin)
            || begin.0 == 0xFFFD
            || !valid(end)
            || end < begin
            || (includes && p[0] & 0x04 == 0)
    }

    /// Locate Record ([3990] 4.6.2), and Locate Record Extended without
    /// its extended operations (`extended`, 4.6.3). Rejected with message
    /// 2 without a Define Extent or Read IPL before it in the chain; in a
    /// domain see [`Self::in_domain`]. The parameters are checked byte 0
    /// bits 2-7 (and byte 17) first, then the file mask (N62), then in the
    /// order of Tables 17 and 20. On the 3880 with the speed matching
    /// buffer ([3880] pp. 4-26 to 4-32; D210) the operations, modifiers and
    /// parameters are the 3880's, and a transfer length factor is retained
    /// for the chain.
    fn locate(&mut self, extended: bool, data: &mut dyn DataTransfer) -> u8 {
        let s3880 = self.geometry.control == StorageControl::S3880;
        let extent = match self.extent {
            Some(e) => e,
            None if self.ipl_read => self.ipl_extent(),
            None => return self.reject(message::INVALID_SEQUENCE),
        };
        let size = if extended { 20 } else { 16 };
        let mut p = [0u8; 20];
        if data.fetch(&mut p[..size]) < size {
            return self.reject_after(message::COUNT_TOO_SHORT);
        }
        let (orientation, operation) = (p[0] >> 6, p[0] & 0x3F);
        // The extended operations (X'3F') need a nonsynchronous channel
        // (4.6.3.14), so here they are message 4; byte 17 must be zero
        // (4.6.3.11).
        let known = if extended {
            matches!(
                operation,
                WRITE_DATA | FORMAT_WRITE | WRITE_TRACK | READ_TRACKS | READ
            ) && p[17] == 0
        } else if s3880 {
            // "Any other combination of bit settings is invalid" ([3880]
            // p. 4-27), bits 2 and 3 included.
            matches!(
                operation,
                ORIENT | WRITE_DATA | FORMAT_WRITE | READ_DATA | WRITE_TRACK
            )
        } else {
            matches!(
                operation,
                ORIENT | WRITE_DATA | FORMAT_WRITE | READ_DATA | WRITE_TRACK | READ_TRACKS | READ
            )
        };
        let oriented = match orientation {
            COUNT => true,
            // The 3880's modifiers ([3880] p. 4-27): "search modifier"
            // (bit 1, home address orientation) with Orient, Format Write
            // and Read Data; "previous" (bit 0, data orientation) with
            // Orient and Read Data; not both.
            HOME_ADDRESS if s3880 => matches!(operation, ORIENT | FORMAT_WRITE | READ_DATA),
            DATA if s3880 => matches!(operation, ORIENT | READ_DATA),
            _ if s3880 => false,
            HOME_ADDRESS => matches!(
                operation,
                ORIENT | FORMAT_WRITE | READ_DATA | READ_TRACKS | READ
            ),
            DATA => matches!(operation, ORIENT | WRITE_DATA | READ_DATA | READ),
            _ => matches!(operation, FORMAT_WRITE | READ),
        };
        if !known || !oriented {
            return self.reject_after(message::INVALID_ARGUMENT);
        }
        // The file mask (4.6.2.10, per operation; N62).
        let writes = self.mask.writes();
        let inhibited = match operation {
            WRITE_DATA => writes == 1,
            FORMAT_WRITE if orientation == COUNT => matches!(writes, 1 | 2),
            FORMAT_WRITE => writes != 3,
            WRITE_TRACK => matches!(writes, 1 | 2),
            _ => false,
        };
        if inhibited {
            return self.reject_after(message::INVALID_SEQUENCE);
        }
        let authorization = self.mask.authorization();
        if operation == FORMAT_WRITE && orientation == INDEX && !matches!(authorization, 1 | 3) {
            return self.reject_after(message::INVALID_ARGUMENT);
        }
        let half = |i: usize| u16::from_be_bytes([p[i], p[i + 1]]);
        let (aux, count) = (p[1], p[3]);
        let (tlf_valid, suffix) = (aux & 0x80 != 0, aux & 0x01 != 0);
        let seek = (half(4), half(6));
        let (sector, tlf) = (p[13], half(14));
        let invalid = if s3880 {
            // [3880] pp. 4-27 to 4-32: byte 1 bits 1-7 zero; byte 2 zero;
            // byte 3 zero for Orient and not zero otherwise; an Orient's
            // bytes 14-15 zero; the transfer length factor not zero with
            // byte 1 bit 0 and zero without, with no upper limit stated;
            // the sector, which Write Track ignores ("the storage director
            // executes an internal set sector zero").
            aux & 0x7F != 0
                || p[2] != 0
                || (operation == ORIENT) != (count == 0)
                || (operation == ORIENT && tlf != 0)
                || !self.valid_track(seek, authorization)
                || (operation != WRITE_TRACK && sector >= self.geometry.sectors && sector != 0xFF)
                || tlf_valid != (tlf != 0)
        } else {
            // Byte 1: bits 1-6 zero; the Read Count suffix with Write Data
            // and Read only, not with home address or index orientation.
            aux & 0x7E != 0
            || (suffix && !(matches!(operation, WRITE_DATA | READ) && orientation & 1 == 0))
            || p[2] != 0
            || match operation {
                ORIENT => count != 0,
                _ if suffix => count < 2,
                _ => count == 0,
            }
            // Write Data with CKD conversion mode: count orientation, one
            // record and the suffix's.
            || (operation == WRITE_DATA
                && extent.conversion
                && (orientation != COUNT || count != 1 + u8::from(suffix)))
            || !self.valid_track(seek, authorization)
            || (sector >= self.geometry.sectors && sector != 0xFF)
            || (!tlf_valid && tlf != 0)
            || (tlf_valid && (tlf == 0 || tlf > extent.blocksize))
            || (extended && p[16] != 0)
            || (extended && (p[18] != 0 || p[19] != 0))
        };
        if invalid {
            return self.reject_after(message::INVALID_ARGUMENT);
        }
        if !self.in_extent(seek) {
            return self.protected_after();
        }
        // The 3880: "The transfer length factor replaces the block size
        // value retained from the Define Extent parameters or a transfer
        // length factor value retained from a previous Locate Record
        // parameter" ([3880] p. 4-32); after a Read IPL it is retained
        // with the extent that the Read IPL implies (p. 4-56).
        if s3880 && tlf_valid {
            self.extent = Some(Extent {
                blocksize: tlf,
                ..extent
            });
        }
        let distance = seek.0.abs_diff(self.cylinder);
        self.move_to(seek.0, seek.1);
        self.addressed = true;
        self.last = Last::Other;
        self.indexes = 0;
        self.processed = None;
        self.set_sector = None;
        let mut argument = [0u8; 5];
        argument.copy_from_slice(&p[8..13]);
        self.domain = Some(Domain {
            operation,
            orientation,
            search: Some((argument, sector)),
            count,
            left: count,
            suffix,
            length: if tlf_valid { tlf } else { extent.blocksize },
            last: 0,
        });
        // Channel end after the parameters, device end after the track
        // access, which takes the seek's time, and on the rotating disk
        // until the sector comes round after it (D232 Q6); Write Track's
        // internal set sector zero ([3880] p. 4-31) waits for the index.
        let seek = self.seek_time(distance);
        let wait = match sector {
            _ if operation == WRITE_TRACK => self.spin_sector_wait(0, seek),
            s if s < self.geometry.sectors => self.spin_sector_wait(s, seek),
            _ => 0,
        };
        if seek + wait == 0 {
            return END;
        }
        self.later = Some((seek + wait, unit::DEVICE_END));
        unit::CHANNEL_END
    }

    /// The search and the orientation of a Locate Record, made by the
    /// domain's first command (4.6.2.10, "Search Operation"): index
    /// orientation at the index point, no search; home address orientation
    /// the home address, whose track address must be the argument's bytes
    /// 0-3; count and data orientation the record whose identifier is the
    /// argument, after its count or its data, looked for in one revolution
    /// from the sector, R0 included. Write Track: R0, whose identifier
    /// must be the argument (4.6.2.10, "Write Track"). The search counts as
    /// a satisfied Search HA Equal or Search ID Equal for the commands
    /// after it.
    fn orient(&mut self, domain: &Domain) -> Result<(), Failed> {
        let Some((argument, sector)) = domain.search else {
            return Ok(());
        };
        self.indexes = 0;
        if domain.operation == WRITE_TRACK {
            // R0 after the index point, where the Locate Record's internal
            // set sector zero left the heads (D232 Q6).
            let found = self
                .track()?
                .records
                .first()
                .is_some_and(|r| r.count()[..5] == argument);
            if !found {
                return Err(self.not_found());
            }
            self.position = Position::Count(0);
            self.processed = Some(0);
            return Ok(());
        }
        match domain.orientation {
            INDEX => {
                self.track()?;
                self.spin_to_index();
                self.position = Position::Index;
            }
            HOME_ADDRESS => {
                self.track()?;
                self.spin_to_index();
                self.pass_home_address()?;
                let t = self.track()?;
                let mut ha = [0u8; 4];
                ha[..2].copy_from_slice(&t.cylinder.to_be_bytes());
                ha[2..].copy_from_slice(&t.head.to_be_bytes());
                if argument[..4] != ha {
                    return Err(self.not_found());
                }
                self.position = Position::HomeAddress;
                // A satisfied search on the home address's four bytes, as
                // Search HA Equal: Write Home Address and Write R0 may
                // follow ([3880] pp. 4-27, 4-71; D210).
                self.last = Last::HomeAddress { searched: true };
            }
            orientation => {
                // Without a sector, the next count area to come under the
                // heads (D232 Q5).
                self.track()?;
                self.spin_orient();
                let start = if sector == 0xFF {
                    self.position
                } else {
                    self.at_sector(sector)
                };
                let records = &self.track()?.records;
                let first = match start {
                    Position::Index | Position::HomeAddress => 0,
                    p => p.record().map_or(0, |n| n + 1),
                };
                let len = records.len();
                let found = (0..len)
                    .map(|i| (first + i) % len)
                    .find(|&i| records[i].count()[..5] == argument);
                // Found after the index point: the rest of the revolution.
                if found.is_some_and(|n| n < first) {
                    self.spin_to_index();
                }
                // The counts read on the way, the record's included (D199
                // Q5).
                if self.faulty && len > 0 {
                    let passed = found.map_or(len, |n| (n + len - first % len) % len + 1);
                    for i in 0..passed {
                        self.pass_count((first + i) % len)?;
                    }
                }
                let Some(n) = found else {
                    return Err(self.not_found());
                };
                self.position = if orientation == COUNT {
                    Position::Count(n)
                } else {
                    Position::Data(n)
                };
                self.processed = Some(n);
                // A satisfied search on the count's identifier, as Search
                // ID Equal: on the 3880 a write after an Orient takes it
                // ([3880] p. 4-27; D210). With data orientation the record
                // is passed.
                if orientation == COUNT {
                    self.last = Last::Equal {
                        id: true,
                        read: false,
                    };
                }
            }
        }
        Ok(())
    }

    /// Whether the domain takes `command` next (4.6.2.10, per operation;
    /// Read Special Home Address and Write Special Home Address, the only
    /// commands after index orientation besides Read Home Address, are not
    /// modelled).
    fn permitted(domain: &Domain, command: u8) -> bool {
        const READS: [u8; 4] = [0x92, 0x8E, 0x86, 0x9E];
        let first = domain.last == 0;
        if domain.suffix && domain.left == 1 {
            return command == 0x92;
        }
        match domain.operation {
            WRITE_DATA => match domain.last {
                0 if domain.orientation == COUNT && domain.count - u8::from(domain.suffix) == 1 => {
                    matches!(command, 0x05 | 0x85 | 0x0D | 0x8D)
                }
                0 => matches!(command, 0x85 | 0x8D),
                0x05 | 0x85 => command == 0x85,
                _ => command == 0x8D,
            },
            FORMAT_WRITE => match domain.last {
                0 => match domain.orientation {
                    HOME_ADDRESS => matches!(command, 0x19 | 0x15),
                    COUNT => command == 0x1D,
                    _ => false,
                },
                0x19 => command == 0x15,
                0x15 => command == 0x1D,
                _ => matches!(command, 0x1D | 0x9D),
            },
            WRITE_TRACK if first => command == 0x05,
            WRITE_TRACK if domain.left == 1 => matches!(command, 0x1D | 0x11),
            WRITE_TRACK => command == 0x1D,
            READ_TRACKS => command == 0xDE,
            READ_DATA => matches!(
                command,
                0x1A | 0x9A | 0x16 | 0x96 | 0x12 | 0x92 | 0x06 | 0x86 | 0x0E | 0x8E | 0x1E | 0x9E
            ),
            READ => match domain.last {
                0 => match domain.orientation {
                    INDEX => matches!(command, 0x1A | 0x9A),
                    HOME_ADDRESS => matches!(command, 0x16 | 0x96),
                    COUNT => matches!(command, 0x86 | 0x8E),
                    _ => READS.contains(&command),
                },
                0x1A | 0x9A => matches!(command, 0x16 | 0x96),
                _ => READS.contains(&command),
            },
            _ => false,
        }
    }

    /// A command in a domain: rejected with message 2 unless the
    /// operation's sequence takes it; the first makes the search. A record
    /// counts when the command that transfers its last area ends: Read
    /// Count only as the suffix, Read Home Address and Write Home Address
    /// as one (N64). The domain ends with its last record.
    fn in_domain(
        &mut self,
        command: u8,
        base: u8,
        multitrack: bool,
        mut domain: Domain,
        data: &mut dyn DataTransfer,
    ) -> u8 {
        if !Self::permitted(&domain, command) {
            return self.reject(message::INVALID_SEQUENCE);
        }
        if let Err(status) = self.orient(&domain) {
            return status;
        }
        domain.search = None;
        self.domain = Some(domain);
        let status = match command {
            0xDE => self.read_track(&domain, data),
            0x05 | 0x0D | 0x85 | 0x8D | 0x19 | 0x15 | 0x1D | 0x9D | 0x11 => {
                self.write_in_domain(command, &domain, data)
            }
            _ => self.read(base, multitrack, data),
        };
        let counts = match command {
            0x12 | 0x92 => domain.suffix && domain.left == 1,
            _ => true,
        };
        domain.last = command;
        if counts {
            domain.left -= 1;
        }
        self.domain = (domain.left > 0).then_some(domain);
        status
    }

    /// Read Track (X'DE', 4.6.2.10 "Read Tracks"): the count, key and data
    /// areas of each record from the orientation to the end of the track,
    /// then a pseudo count of eight bytes X'FF'; the second and later on
    /// the next track, from R0.
    fn read_track(&mut self, domain: &Domain, data: &mut dyn DataTransfer) -> u8 {
        let result = (|| -> Result<u8, Failed> {
            if domain.last != 0 {
                self.switch_track()?;
            }
            self.indexes = 0;
            let first = match self.position {
                Position::Index | Position::HomeAddress => 0,
                p => p.record().map_or(0, |n| n + 1),
            };
            let records = self.track()?.records.len();
            let mut before = 0;
            for n in first.min(records)..records {
                self.position = Position::Data(n);
                self.processed = Some(n);
                for area in [Area::Count, Area::Key, Area::Data] {
                    self.transfer(area, n, &mut before, true, Segment::WHOLE, data)?;
                }
            }
            data.store(&[0xFF; 8]);
            Ok(END)
        })();
        result.unwrap_or_else(|status| status)
    }

    /// A write in a domain, its sequence and file mask checked by the
    /// Locate Record: on a path in the inhibit-write state, equipment
    /// check and write inhibited (N59, D194 Q4); on a read-only 3375,
    /// equipment check and write inhibited in initial status.
    fn write_in_domain(&mut self, command: u8, domain: &Domain, data: &mut dyn DataTransfer) -> u8 {
        if let Some(status) = self.write_inhibited() {
            return status;
        }
        if self.read_only {
            return self.inhibited(EQUIPMENT_CHECK, WRITE_INHIBITED);
        }
        self.indexes = 0;
        let result = (|| -> Result<u8, Failed> {
            match command {
                0x05 if domain.operation == WRITE_TRACK => self.write_r0_data(data),
                0x05 | 0x0D | 0x85 | 0x8D => self.update_in_domain(command, domain, data),
                0x19 => self.write_home_address(data, true),
                0x15 => self.write_record(data, 0, false),
                // Write CKD Next Track: the record after R0 of the next
                // track.
                0x9D => {
                    self.switch_track()?;
                    self.write_record(data, 1, false)
                }
                0x1D => {
                    let n = self.position.record().unwrap_or(0);
                    self.write_record(data, n + 1, false)
                }
                // Erase, for the last Write CKD of Write Track.
                _ => {
                    let n = self.position.record().unwrap_or(0);
                    let mut count = [0u8; 8];
                    data.fetch_up_to(&mut count);
                    self.erase_from(n + 1)?;
                    self.store_track()?;
                    Ok(END)
                }
            }
        })();
        result.unwrap_or_else(|status| status)
    }

    /// Write Data first in Write Track's domain: R0's data, which must be
    /// eight bytes long, and the rest of the track erased (4.6.2.10).
    fn write_r0_data(&mut self, data: &mut dyn DataTransfer) -> Result<u8, Failed> {
        if self.track()?.records[0].data.len() != 8 {
            return Err(self.intent_violation());
        }
        let mut bytes = [0u8; 8];
        data.fetch(&mut bytes);
        self.track()?.records[0].data.copy_from_slice(&bytes);
        self.erase_from(1)?;
        self.store_track()?;
        self.position = Position::Data(0);
        self.processed = Some(0);
        self.last = Last::Format;
        Ok(END)
    }

    /// An update write in Write Data's domain (4.6.2.10): the record of
    /// the orientation, then the next one (on the next track for Write
    /// Update Data and Write Update Key and Data). Its length (the data's,
    /// or the key's and the data's) must be the transfer length factor or
    /// the blocksize: otherwise the program's bytes are taken and the
    /// record stays, invalid track format; with CKD conversion mode a
    /// record without data ends with unit exception and others are
    /// written.
    fn update_in_domain(
        &mut self,
        command: u8,
        domain: &Domain,
        data: &mut dyn DataTransfer,
    ) -> Result<u8, Failed> {
        let n = self.current_record(command & 0x80 != 0)?;
        let keyed = command & 0x7F == 0x0D;
        let (kl, dl) = {
            let r = &self.track()?.records[n];
            (r.key.len(), r.data.len())
        };
        self.position = Position::Data(n);
        self.processed = Some(n);
        self.last = Last::Other;
        let length = if keyed { kl + dl } else { dl };
        if length != usize::from(domain.length) {
            if !self.extent.is_some_and(|e| e.conversion) {
                let mut taken = vec![0u8; usize::from(domain.length)];
                data.fetch(&mut taken);
                return Err(self.intent_violation());
            }
            if length == 0 {
                return Ok(END | unit::UNIT_EXCEPTION);
            }
        }
        // Into the record's own storage.
        let r = &mut self.track()?.records[n];
        if keyed {
            fetch_into(data, &mut r.key);
        }
        fetch_into(data, &mut r.data);
        self.store_track()?;
        Ok(if dl == 0 {
            END | unit::UNIT_EXCEPTION
        } else {
            END
        })
    }
}
