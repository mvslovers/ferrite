//! What a CKD drive does when it reads an area with a fault the operator
//! set (D199 Q5), and the sense formats 4 and 5 that report it (D199 Q7).
//!
//! A fault acts when the storage director reads its area: a count area
//! each time the drive passes it in orientation, search or read, a key
//! area when the key is read or searched, a data area when the data is
//! read or searched (not when it is spaced over, nor by a write), the home
//! address when Read Home Address, Search Home Address or orientation on
//! the home address reads it. The place is the physical track: a fault on
//! a defective track does not act where the storage control reaches the
//! alternate instead (Q2 (a)).
//!
//! The storage control retries ("command retry") where the manuals say
//! so: the 3830 for the 3330 ([1592] folio 72; [1617] folio 1, "Command
//! Retry (3330 series only)"), the 3880 for all its drives (GA26-1661-9 p.
//! 6-10), the 3990 (GA32-0099-06 2.5.2.1); not the 3830 for the 3340, nor
//! the 2314, where the program retries. Retry is not used for a record of
//! Read Multiple Count, Key and Data after the first (p. 4-55), in an
//! overflow segment after the first (p. 5-5), nor where the file mask
//! inhibits it (Fig. 4-2; [3990] 5.3.5).

use super::*;
use faults::{Area, Met, Place, RecordBy};

/// Sense byte 1 bit 0: permanent error, set by the storage control when
/// its retries failed ([1592] Fig. 17; [3880] pp. 8-18, 9-19, 10-18,
/// 11-20, 12-23); on the 2314 the count area check ([3599] folio 26).
pub const PERMANENT_ERROR: u8 = 0x80;
/// Sense byte 2 bit 1: correctable, with correction data in format 5
/// ([1592] Fig. 25; [3880] pp. 8-5, 9-5, 11-5, 12-5; [3990] 5.2.1).
pub const CORRECTABLE: u8 = 0x40;
/// Sense byte 7: format 4, data checks the code does not correct.
const FORMAT_4: u8 = 0x40;
/// Sense byte 7: format 5, data checks with correction data.
const FORMAT_5: u8 = 0x50;
/// Format 5, message 3, with the displacements and the pattern zero: a
/// data check retried while the file mask has PCI fetch mode ([3880] pp.
/// 9-21, 11-22, 12-27, 12-28; [3990] 5.3.6: "The format and message (byte
/// 7) is X'53'").
const PCI_FETCH_RETRIED: u8 = 0x53;

/// The overflow segment whose areas a command reads: whether it is its
/// record's first and its last, and the command to restart with after
/// operation incomplete.
#[derive(Clone, Copy, Debug)]
pub(super) struct Segment {
    pub(super) first: bool,
    pub(super) last: bool,
    pub(super) restart: u8,
}

impl Segment {
    /// A record that is not an overflow record.
    pub(super) const WHOLE: Self = Self {
        first: true,
        last: true,
        restart: 0,
    };
}

/// What the drive does with an area it read.
#[must_use]
#[derive(Debug)]
pub(super) enum Outcome {
    /// Nothing the program sees: no fault, or one the storage control
    /// corrected or retried.
    Clean,
    /// The command ends after the area with `status`, its sense bytes
    /// set; the area goes to storage as the drive read it, with `flip`'s
    /// bits inverted from its byte if it has one; `orient`: command retry
    /// orients the program to the command's first CCW (Q6 (b)).
    Ends {
        status: Failed,
        flip: Option<(usize, Vec<u8>)>,
        orient: bool,
    },
}

impl Outcome {
    /// Transfers `area`, as the drive read it.
    #[inline]
    pub(super) fn store(&self, data: &mut dyn DataTransfer, area: &[u8]) {
        match self {
            Self::Ends {
                flip: Some((at, pattern)),
                ..
            } => {
                let mut read = area.to_vec();
                for (byte, bits) in read[*at..].iter_mut().zip(pattern) {
                    *byte ^= bits;
                }
                data.store(&read);
            }
            _ => {
                data.store(area);
            }
        }
    }

    /// Ends the command if the area had a check.
    #[inline]
    pub(super) fn end(self, data: &mut dyn DataTransfer) -> Result<(), Failed> {
        match self {
            Self::Clean => Ok(()),
            Self::Ends { status, orient, .. } => {
                if orient {
                    data.orient();
                }
                Err(status)
            }
        }
    }

    /// Ends the command if the area had a check, for an area the command
    /// does not transfer (never a data area that orients).
    #[inline]
    pub(super) fn ended(self) -> Result<(), Failed> {
        match self {
            Self::Clean => Ok(()),
            Self::Ends { status, .. } => Err(status),
        }
    }
}

/// The message of byte 7 for an area: 0 the home address, 1 the count, 2
/// the key, 3 the data ([1619] folio 36; [3880] pp. 8-19, 8-21, 11-21,
/// 11-23, 12-26, 12-29; [3990] Tables 93, 96).
fn message_of(area: Area) -> u8 {
    match area {
        Area::HomeAddress => 0,
        Area::Count => 1,
        Area::Key => 2,
        Area::Data | Area::Id => 3,
    }
}

/// Whether `base` is a read command other than Read Home Address, during
/// which feature 3005's mask '11' leaves retry and correction alone
/// ([3880] Fig. 4-2).
fn reads_records(base: u8) -> bool {
    matches!(base, 0x12 | 0x16 | 0x06 | 0x0E | 0x1E | 0x5E | 0x02 | 0xDE)
}

impl<F: Read + Write + Seek> Dasd<F> {
    /// What the drive does on reading `area` of record `n` (the home
    /// address: `n` is not used) now. `before`: the bytes of the
    /// command's transfer before the area, for the restart displacement;
    /// `retry`: command retry may be used for it; `segment`: its overflow
    /// segment. Without a fault set when the command began, nothing.
    #[inline]
    pub(super) fn meet(
        &mut self,
        area: Area,
        n: usize,
        before: usize,
        retry: bool,
        segment: Segment,
    ) -> Outcome {
        if !self.faulty {
            return Outcome::Clean;
        }
        self.meet_fault(area, n, before, retry, segment)
    }

    /// A count area passed in orientation or compared by a search: a
    /// check ends the command there.
    #[inline]
    pub(super) fn pass_count(&mut self, n: usize) -> Result<(), Failed> {
        self.meet(Area::Count, n, 0, true, Segment::WHOLE).ended()
    }

    /// The home address read in orientation or compared by Search Home
    /// Address: a check ends the command there.
    #[inline]
    pub(super) fn pass_home_address(&mut self) -> Result<(), Failed> {
        self.meet(Area::HomeAddress, 0, 0, true, Segment::WHOLE)
            .ended()
    }

    /// Transfers `area` (the count, key or data) of record `n` of the
    /// track under the heads, as the drive reads it: `before` the bytes
    /// of the command's transfer so far, which it adds to. A check ends
    /// the command after the area.
    #[inline]
    pub(super) fn transfer(
        &mut self,
        area: Area,
        n: usize,
        before: &mut usize,
        retry: bool,
        segment: Segment,
        data: &mut dyn DataTransfer,
    ) -> Result<(), Failed> {
        let outcome = self.meet(area, n, *before, retry, segment);
        let r = &self
            .track
            .as_ref()
            .expect("a track under the heads")
            .records[n];
        let count;
        let bytes: &[u8] = match area {
            Area::Count => {
                count = r.count();
                &count
            }
            Area::Key => &r.key,
            _ => &r.data,
        };
        *before += bytes.len();
        outcome.store(data, bytes);
        outcome.end(data)
    }

    /// [`Self::meet`] with a fault set.
    #[cold]
    fn meet_fault(
        &mut self,
        area: Area,
        n: usize,
        before: usize,
        retry: bool,
        segment: Segment,
    ) -> Outcome {
        let Some(faults) = self.faults.clone() else {
            return Outcome::Clean;
        };
        // The area's length: the home address as Read Home Address
        // transfers it, a count's eight bytes, the key and data lengths.
        // An area of no bytes is not on the track.
        let length = match area {
            Area::HomeAddress => 5,
            Area::Count => 8,
            _ => match self.track.as_ref().and_then(|t| t.records.get(n)) {
                Some(r) if area == Area::Key => r.key.len(),
                Some(r) => r.data.len(),
                None => 0,
            },
        };
        if length == 0 {
            return Outcome::Clean;
        }
        // The record by its place on the physical track and by its ID,
        // the R of its count area (D225); the home address by neither.
        let (cylinder, head) = self.alternate.unwrap_or((self.cylinder, self.head));
        let record = (area != Area::HomeAddress).then_some(n);
        let place = Place::Track {
            cylinder,
            head,
            record: record.map(|n| RecordBy::Place(n as u16)),
        };
        let id = record
            .and_then(|n| self.track.as_ref()?.records.get(n))
            .map(|r| r.record);
        let Some(met) = faults.meet(place, id, area) else {
            return Outcome::Clean;
        };
        let inhibited = self.retry_inhibited(area);
        let retried = self.retries() && retry && !inhibited;
        match met {
            Met::Correctable { at, pattern } => {
                self.count_error(Counter::Correctable);
                // The pattern lies in the area, moved toward its start; an
                // area shorter than the pattern cuts it (Q4).
                let cut = pattern.len().min(length);
                let at = (at as usize).min(length - cut);
                let correction = Correction {
                    restart: before + length,
                    error: length - at,
                    pattern: &pattern[..cut],
                };
                if area != Area::Data {
                    // Corrected in the storage control's buffer, which
                    // sends the corrected data ([1592] folio 76; [3880]
                    // pp. 6-4, 6-10; [3990] 2.5.2.1), unless the file mask
                    // inhibits retry: then the program learns it, "No ERP
                    // action is required" ([3880] pp. 11-22, 12-27; [3990]
                    // 5.3.6).
                    if !self.reports_correctable(area, inhibited) {
                        return Outcome::Clean;
                    }
                    let status =
                        self.data_check(area, n, FORMAT_5 | message_of(area), 0, Some(correction));
                    return Outcome::Ends {
                        status,
                        flip: None,
                        orient: false,
                    };
                }
                // Feature 3005 and the 3990 correct the data and send it
                // corrected ([3880] p. 12-2; [3990] 2.5.2.1).
                if self.corrects_data() && !self.correction_inhibited(inhibited) {
                    return Outcome::Clean;
                }
                let mut status =
                    self.data_check(area, n, FORMAT_5 | message_of(area), 0, Some(correction));
                if !segment.last {
                    status = self.overflow_incomplete(segment.restart);
                }
                Outcome::Ends {
                    status,
                    flip: Some((at, pattern[..cut].to_vec())),
                    orient: retried,
                }
            }
            Met::Temporary if retried => {
                // The storage control's retry reads the area again, and
                // succeeds.
                let _ = faults.meet(place, id, area);
                self.count_error(Counter::Retried);
                if area == Area::Data && self.pci_fetch() {
                    let status = self.data_check(area, n, PCI_FETCH_RETRIED, 0, None);
                    return Outcome::Ends {
                        status,
                        flip: None,
                        orient: false,
                    };
                }
                Outcome::Clean
            }
            // Reported as a permanent one is, without permanent error: the
            // program's retry reads it again.
            Met::Temporary => self.uncorrectable(area, n, false, segment),
            Met::Permanent => {
                let permanent = retried && self.geometry.control != StorageControl::S3990;
                self.uncorrectable(area, n, permanent, segment)
            }
        }
    }

    /// A data check the code does not correct (Q5 `permanent`): format 4
    /// with the area's message, permanent error if `permanent`; in an
    /// overflow segment after the first operation incomplete. The 2314:
    /// data check, with the count area check for a count area, and
    /// overflow incomplete for a data area of a segment before the last
    /// ([3599] folios 24-26).
    fn uncorrectable(
        &mut self,
        area: Area,
        n: usize,
        permanent: bool,
        segment: Segment,
    ) -> Outcome {
        let status = if self.geometry.control == StorageControl::S2314 {
            let count = if area == Area::Count {
                PERMANENT_ERROR
            } else {
                0
            };
            self.check(DATA_CHECK, count, 0);
            if area == Area::Data && !segment.last {
                self.overflow_incomplete(segment.restart)
            } else {
                END | unit::UNIT_CHECK
            }
        } else {
            let byte1 = if permanent { PERMANENT_ERROR } else { 0 };
            // Read Multiple Count, Key and Data on the 3880's 3380: format 5
            // with correctable, "Data check during RMCKD" (pp. 12-27,
            // 12-28).
            let rmckd = self.previous == 0x5E
                && self.geometry.control == StorageControl::S3880
                && self.geometry.image_type == 0x80;
            let format = if rmckd { FORMAT_5 } else { FORMAT_4 };
            let mut status = self.data_check(area, n, format | message_of(area), byte1, None);
            if !segment.first {
                status = self.overflow_incomplete(segment.restart);
            }
            status
        };
        Outcome::Ends {
            status,
            flip: None,
            orient: false,
        }
    }

    /// Operation incomplete with the data check already in the sense
    /// bytes, and the command to restart with in byte 3.
    fn overflow_incomplete(&mut self, restart: u8) -> Failed {
        self.sense[1] |= OPERATION_INCOMPLETE;
        self.sense[3] = restart;
        END | unit::UNIT_CHECK
    }

    /// A data check on `area` of record `n`: byte 0 data check, byte 1
    /// `byte1`, byte 7 `byte7` (format 4 or 5 and the message), bytes 8 to
    /// 23 in the storage control's layout for the format (Q7), with
    /// `correction` for format 5 (zero without it). The record's count in
    /// bytes 8-12 (the 3830's 3330: the last seek's cylinder and head, and
    /// the record number), the home address's cylinder and head with
    /// byte 12 zero for message 0; the sector in byte 13; the offset,
    /// retry and symptom bytes zero (Q9); the storage director and
    /// controller identifiers as the other formats give them (the
    /// director's at the Sense, D221 Q3).
    fn data_check(
        &mut self,
        area: Area,
        n: usize,
        byte7: u8,
        byte1: u8,
        correction: Option<Correction<'_>>,
    ) -> Failed {
        self.check(DATA_CHECK, byte1, byte7);
        let format5 = byte7 >> 4 == 5;
        if format5 {
            self.sense[2] = CORRECTABLE;
        }
        let (control, image_type) = (self.geometry.control, self.geometry.image_type);
        let id = match (area, self.track.as_ref()) {
            (Area::HomeAddress, Some(t)) => {
                let mut id = [0u8; 5];
                id[..2].copy_from_slice(&t.cylinder.to_be_bytes());
                id[2..4].copy_from_slice(&t.head.to_be_bytes());
                id
            }
            (_, Some(t)) => {
                let count = t.records[n].count();
                [count[0], count[1], count[2], count[3], count[4]]
            }
            (_, None) => [0; 5],
        };
        let sector = if area == Area::HomeAddress {
            0
        } else {
            self.sector(n)
        };
        let mut s = self.sense;
        s[8..13].copy_from_slice(&id);
        // The 3830's 3330: bytes 8-11 "of the last seek address" ([1592]
        // Figs. 30, 31).
        if control == StorageControl::S3830 && image_type == 0x30 {
            s[8..10].copy_from_slice(&self.cylinder.to_be_bytes());
            s[10..12].copy_from_slice(&self.head.to_be_bytes());
        }
        s[13] = sector;
        match (control, image_type) {
            // The 3330's drive ID in format 4's byte 16, as byte 4 gives
            // it ([1592] Fig. 30; [3880] p. 8-18).
            (StorageControl::S3830 | StorageControl::S3880, 0x30) if !format5 => {
                s[16] = self.drive_byte();
            }
            // The 3375's controller in byte 14 ([3880] pp. 11-20, 11-22;
            // D134). The storage director's ID in byte 21 of format 4 is
            // the Sense's, as the interface it comes on gives it (D221).
            (StorageControl::S3880, 0x75) => s[14] = self.controller,
            // The 3990's format 4: the subsystem identifier's low byte in
            // byte 21 on the A, D and E, both bytes in 20-21 on the J and
            // K (Tables 91, 92); the controller in byte 14 zero, as format
            // 0's ([`Self::sense_3990`]).
            (StorageControl::S3990, _) if !format5 => {
                let [high, low] = self.ssid.to_be_bytes();
                if self.model_3380().0 {
                    s[20] = high;
                }
                s[21] = low;
            }
            _ => {}
        }
        if let Some(c) = correction {
            let restart = (c.restart.min(0xFF_FFFF) as u32).to_be_bytes();
            s[15..18].copy_from_slice(&restart[1..]);
            s[18..20].copy_from_slice(&(c.error.min(0xFFFF) as u16).to_be_bytes());
            s[20..20 + c.pattern.len()].copy_from_slice(c.pattern);
        }
        self.sense = s;
        END | unit::UNIT_CHECK
    }

    /// The storage control retries data checks (command retry).
    fn retries(&self) -> bool {
        match self.geometry.control {
            StorageControl::S2314 => false,
            StorageControl::S3830 => self.geometry.image_type == 0x30,
            StorageControl::S3880 | StorageControl::S3990 => true,
        }
    }

    /// The file mask inhibits retry of a data check in `area` ([3880] Fig.
    /// 4-2): without feature 3005 bit 5 on the 3380 for every area but the
    /// home address and on the 3375 for all; with it, '11' except during a
    /// read command other than Read Home Address (`previous` is the
    /// command executing), and '10' on the 3380 A04 and AA4, which do not
    /// attach with the feature (D203), so never. The 3990: the diagnostic
    /// authorization ([3990] 5.3.5; our reading of "the diagnostic
    /// authorization bits in the file mask").
    fn retry_inhibited(&self, area: Area) -> bool {
        let g = &self.geometry;
        match g.control {
            StorageControl::S3880 if self.feature_3005() => {
                self.mask.authorization() == 3 && !reads_records(self.previous)
            }
            StorageControl::S3880 if self.mask.value & 0x04 != 0 => match g.image_type {
                0x80 => area != Area::HomeAddress,
                0x75 => true,
                _ => false,
            },
            StorageControl::S3990 => self.mask.authorization() == 2,
            _ => false,
        }
    }

    /// The file mask has PCI fetch mode (bit 7) on a drive it applies to:
    /// the 3330, the 3350, the 3375 and the 3380 ([3880] Fig. 4-2 note 2;
    /// [3990] 5.3.6).
    fn pci_fetch(&self) -> bool {
        self.mask.value & 0x01 != 0 && matches!(self.geometry.image_type, 0x30 | 0x50 | 0x75 | 0x80)
    }

    /// The storage director corrects a data area's correctable check
    /// itself: the 3380 AD4 and AE4 with feature 3005, the AJ4 and AK4,
    /// and the 3990 ([3880] p. 12-2; [3990] 2.5.2.1).
    fn corrects_data(&self) -> bool {
        match self.geometry.control {
            StorageControl::S3990 => true,
            StorageControl::S3880 if self.geometry.image_type == 0x80 => {
                let (j_or_k, d_or_e) = self.model_3380();
                j_or_k || (d_or_e && self.feature_3005())
            }
            _ => false,
        }
    }

    /// Where the storage director corrects data areas, the file mask
    /// inhibits it: the 3990's A, D and E "when retry is inhibited" ([3990]
    /// 5.3.6). Feature 3005's '11' inhibits it outside a read ([3880] p.
    /// 12-27, Fig. 4-2), and on the 3380 no command but a read meets a data
    /// area (its command set has no Search Key and Data): never on the
    /// 3880.
    fn correction_inhibited(&self, inhibited: bool) -> bool {
        self.geometry.control == StorageControl::S3990 && !self.model_3380().0 && inhibited
    }

    /// A correctable check in the home address, count or key area is
    /// reported, the file mask inhibiting retry: on the 3375 in every
    /// area, on the 3380 A, D and E in the count and key areas ([3880] pp.
    /// 11-22, 12-27; [3990] 5.3.6).
    fn reports_correctable(&self, area: Area, inhibited: bool) -> bool {
        inhibited
            && match self.geometry.image_type {
                0x75 => true,
                0x80 => area != Area::HomeAddress && !self.model_3380().0,
                _ => false,
            }
    }
}

/// Format 5's correction data (Q5): the restart displacement, the bytes
/// of the command's transfer to the end of the area in error ([1592] Fig.
/// 31); the error displacement, from the end of the area to its first
/// byte in error; the pattern.
#[derive(Clone, Copy, Debug)]
struct Correction<'p> {
    restart: usize,
    error: usize,
    pattern: &'p [u8],
}

impl<F: Read + Write + Seek> Dasd<F> {
    /// The overflow segment record `n` of the track under the heads is:
    /// the last unless it is an overflow segment (on a drive with record
    /// overflow); `first` as the caller knows it.
    pub(super) fn segment_of(&self, n: usize, first: bool, restart: u8) -> Segment {
        let overflow = self.geometry.overflow
            && self
                .track
                .as_ref()
                .is_some_and(|t| t.records.get(n).is_some_and(|r| r.overflow));
        Segment {
            first,
            last: !overflow,
            restart,
        }
    }
}
