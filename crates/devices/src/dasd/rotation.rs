//! A disk's rotation in virtual time (D232).
//!
//! The channel tells the drive the time base at the start of a program
//! ([`Device::started`], D232 Q10); without it the drive keeps the static
//! model of D89, where a command without orientation starts at the index
//! point and Set Sector does not wait. With it, the heads are at byte
//! `P(t) = (t mod R) × B / R` of the track (Q2): every drive is at its
//! index point at virtual time 0, and the disk turns on between commands,
//! during a seek and between programs.
//!
//! - A command without orientation meets the first area to come after the
//!   heads (Q5): the position the static model leaves at the index point
//!   is derived from `P` ([`Dasd::spin_orient`]). The commands that orient
//!   to the index wait for it.
//! - Set Sector, and the sector of Locate Record, present device end when
//!   the sector comes round (Q6), at most a revolution later.
//! - A search, read or write takes the rotation from `P` at its start to
//!   the end of the last area it passed (Q7); an index point passed costs
//!   the rest of the revolution; Erase takes the time to the index.
//! - A head switch takes no time (Q8): a multitrack operation or an
//!   overflow goes on at the next track's index point.
//!
//! Where the areas lie is a model choice (Q4): record n ≥ 1 starts at the
//! sector formula's numerator, the place Set Sector reaches; R0 ends where
//! R1 begins; the home address is at the index point; within a record the
//! count area covers the overhead of a record without a key, the key the
//! further overhead of a keyed record and its bytes, the data its bytes,
//! the areas rounded as the sector formula rounds them. The 2314, which
//! has no sectors, has a layout of its own ([`Layout`], from
//! [3599] Fig. 8, p. 6).
//!
//! Not modelled (Q11): the storage controls' overheads, RPS misses, the
//! 3990's cache, the speed tolerance. The byte time is `R / B` (Q3 (a)),
//! for the 3390 2.9 % slower than its printed rate.

use super::*;

/// The rotation of a drive (D232 Q2): the revolution and the bytes a
/// track holds in it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rotation {
    /// The revolution in microseconds.
    pub micros: u32,
    /// The bytes of a track as the sector formula counts them, sectors
    /// times divisor (Q2, Q3 (a)); the 2314's 312,000 bytes a second
    /// times its 25 ms.
    pub bytes: u32,
    /// A track is half a revolution, the 3340's and 3344's logical tracks
    /// (Q9): even heads in the first half after the index point, odd
    /// heads in the second, after the odd index (a model choice; no
    /// manual maps HH to a half).
    pub halves: bool,
    /// Where the areas of a track lie, where the sector formula does not
    /// place them (the 2314); `None`: by the sector formula (Q4).
    pub layout: Option<Layout>,
}

/// Where the areas of a track lie, in bytes after the index point (D232
/// Q4).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Layout {
    /// Where the home address starts.
    pub home: u32,
    /// Where R1 starts.
    pub first: u32,
    /// The bytes of a count area with the gap after it.
    pub count: u32,
    /// The overhead of a record without a key: its span is the overhead
    /// plus its data length.
    pub plain: u32,
    /// The overhead of a record with a key: its span is the overhead plus
    /// its key and data lengths.
    pub keyed: u32,
}

/// The 2314's track ([3599] Fig. 8, p. 6): G4 73 bytes and the
/// home address 9 and G5 43, so R0's count at 125; a count area 13 and G2
/// 41, 54; the overhead of a record 101 bytes, 146 with a key (the
/// capacity formula's, without the tolerance), so R1 at 234.
pub const LAYOUT_2314: Layout = Layout {
    home: 73,
    first: 234,
    count: 54,
    plain: 101,
    keyed: 146,
};

/// The rotation of a channel program (D232 Q10).
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct Spin {
    /// The virtual time at which the next command starts; `None` while
    /// the drive does not rotate: no program was started with a time
    /// base, or it ended.
    clock: Option<u64>,
    /// The command running is timed: the drive rotates and the command
    /// is the drive's own channel's.
    active: bool,
    /// Where the heads are, in bytes since virtual time 0.
    at: u64,
    /// The command turned the track to an index point.
    turned: bool,
    /// The command placed the heads itself (Set Sector, Erase): its last
    /// area is not where they are.
    hold: bool,
    /// The time the last command took, for [`Device::elapsed`].
    spent: u64,
}

/// The commands that pass areas of the track: the searches, reads and
/// writes, Space Count, Read IPL, and the 3990's Read Track; with or
/// without the multitrack bit.
fn turns(command: u8) -> bool {
    matches!(
        command,
        0x39 | 0x31
            | 0x51
            | 0x71
            | 0x29
            | 0x49
            | 0x69
            | 0xB9
            | 0xB1
            | 0xD1
            | 0xF1
            | 0xA9
            | 0xC9
            | 0xE9
            | 0x2D
            | 0x4D
            | 0x6D
            | 0x25
            | 0x35
            | 0x45
            | 0x55
            | 0x65
            | 0x75
            | 0xAD
            | 0xCD
            | 0xED
            | 0xA5
            | 0xB5
            | 0xC5
            | 0xD5
            | 0xE5
            | 0xF5
            | 0x1A
            | 0x12
            | 0x16
            | 0x06
            | 0x0E
            | 0x1E
            | 0x9A
            | 0x92
            | 0x96
            | 0x86
            | 0x8E
            | 0x9E
            | 0x0A
            | 0x02
            | 0x5E
            | 0xDE
            | 0x0F
            | 0x19
            | 0x15
            | 0x11
            | 0x1D
            | 0x01
            | 0x05
            | 0x0D
            | 0x09
            | 0x85
            | 0x8D
            | 0x9D
    )
}

/// The bytes an area of `n` bytes takes as the sector formula counts it
/// ([`Dasd::sector`]).
fn rounded(formula: Formula, n: usize) -> u32 {
    let n = n as u32;
    match formula {
        Formula::Bytes | Formula::Tolerance(_) => n,
        Formula::Cells { cell, .. } => formula.area(n) * cell,
        Formula::Ibm3390 => formula.area(n) * 34,
    }
}

/// From a record's count area to the next record's: its overhead and
/// its key and data, rounded.
fn span(formula: Formula, layout: &Layout, r: &Record) -> u32 {
    if r.key.is_empty() {
        layout.plain + rounded(formula, r.data.len())
    } else {
        layout.keyed + rounded(formula, r.key.len()) + rounded(formula, r.data.len())
    }
}

impl<F: Read + Write + Seek> Dasd<F> {
    /// The program starts at virtual time `now`, or the drive does not
    /// rotate ([`Device::started`]).
    pub(super) fn spin_start(&mut self, now: Option<u64>) {
        self.spin.clock = now;
    }

    /// The program ended: the drive keeps no time until the next start.
    pub(super) fn spin_stop(&mut self) {
        self.spin.clock = None;
    }

    /// The time the last command took ([`Device::elapsed`]).
    pub(super) fn spin_elapsed(&mut self) -> u64 {
        std::mem::take(&mut self.spin.spent)
    }

    /// The bytes of a revolution: the track's, twice on a drive of half
    /// tracks.
    fn revolution(&self) -> u64 {
        let r = self.geometry.rotation;
        u64::from(r.bytes) * if r.halves { 2 } else { 1 }
    }

    /// The revolution in units of the time-of-day clock.
    fn period(&self) -> u128 {
        u128::from(self.geometry.rotation.micros) * u128::from(MILLISECOND / 1000)
    }

    /// The byte under the heads at time `t`, counted from time 0.
    fn byte_at(&self, t: u64) -> u64 {
        let b = u128::from(t) * u128::from(self.revolution()) / self.period();
        u64::try_from(b).unwrap_or(u64::MAX)
    }

    /// The first time at which byte `b`, counted from time 0, is under
    /// the heads.
    fn time_of(&self, b: u64) -> u64 {
        let t = (u128::from(b) * self.period()).div_ceil(u128::from(self.revolution()));
        u64::try_from(t).unwrap_or(u64::MAX)
    }

    /// Where byte `at` is on the current track: the bytes after its index
    /// point, which on a drive of half tracks comes half a revolution
    /// later for an odd head (D232 Q9).
    fn coordinate(&self, at: u64) -> u64 {
        let r = self.geometry.rotation;
        let rev = self.revolution();
        let phase = if r.halves && self.head % 2 == 1 {
            u64::from(r.bytes)
        } else {
            0
        };
        (at % rev + rev - phase) % rev
    }

    /// The layout of the drive's tracks (D232 Q4).
    fn layout(&self) -> Layout {
        let (base, _, plain, keyed) = self.geometry.sector;
        self.geometry.rotation.layout.unwrap_or(Layout {
            home: 0,
            first: base,
            count: plain,
            plain,
            keyed,
        })
    }

    /// Where the records of the current track start: R0 where R1 starts
    /// less its span, a standard R0's if the track has none, never before
    /// the home address; R1 at the layout's first byte; the others each
    /// after the one before. Empty while no track was read: the
    /// rotation reads none itself, so that it sets no sense.
    fn starts(&self) -> Vec<u32> {
        let (layout, formula) = (self.layout(), self.geometry.formula);
        let Some(track) = self.track.as_ref() else {
            return Vec::new();
        };
        let r0 = match track.records.first() {
            Some(r) => span(formula, &layout, r),
            None => layout.plain + rounded(formula, 8),
        };
        let mut starts = Vec::with_capacity(track.records.len());
        let mut next = layout.first;
        for (n, r) in track.records.iter().enumerate() {
            if n == 0 {
                starts.push(layout.first.saturating_sub(r0).max(layout.home));
            } else {
                starts.push(next);
                next += span(formula, &layout, r);
            }
        }
        starts
    }

    /// Where the area of `position` ends on the track, in bytes after the
    /// index point.
    fn end_of(&self, position: Position) -> u64 {
        let (layout, formula) = (self.layout(), self.geometry.formula);
        let starts = self.starts();
        let end = match position {
            Position::Index => 0,
            Position::HomeAddress => starts.first().copied().unwrap_or(0),
            Position::Count(n) | Position::Key(n) | Position::Data(n) => {
                let Some(&start) = starts.get(n) else {
                    return 0;
                };
                let Some((kl, dl)) = self
                    .track
                    .as_ref()
                    .and_then(|t| t.records.get(n))
                    .map(|r| (r.key.len(), r.data.len()))
                else {
                    return 0;
                };
                let count = start + layout.count;
                let key = if kl == 0 {
                    count
                } else {
                    count + layout.keyed - layout.plain + rounded(formula, kl)
                };
                match position {
                    Position::Count(_) => count,
                    Position::Key(_) => key,
                    _ => key + rounded(formula, dl),
                }
            }
        };
        u64::from(end)
    }

    /// The position of the heads on the track, at byte `p` after the index
    /// point (D232 Q5): before the home address the index point; before
    /// R0's count the home address; past an area's start, that record
    /// passed, so that the next count area to come is the next record's;
    /// past the track's bytes, after the last record.
    fn position_at(&self, p: u64) -> Position {
        let (home, bytes) = (self.layout().home, self.geometry.rotation.bytes);
        if p <= u64::from(home) {
            return Position::Index;
        }
        let starts = self.starts();
        let Some(&r0) = starts.first() else {
            return Position::HomeAddress;
        };
        if p <= u64::from(r0) {
            return Position::HomeAddress;
        }
        if p >= u64::from(bytes) {
            return Position::Data(starts.len() - 1);
        }
        let k = starts.iter().rposition(|&s| u64::from(s) < p).unwrap_or(0);
        Position::Data(k)
    }

    /// A command without orientation finds the heads where the track has
    /// turned to (D232 Q5): the position the static model leaves at the
    /// index point is the one under the heads, if the drive rotates.
    pub(super) fn spin_orient(&mut self) {
        if !self.spin.active || self.position != Position::Index {
            return;
        }
        let p = self.coordinate(self.spin.at);
        if p != 0 {
            self.position = self.position_at(p);
        }
    }

    /// Whether a command that orients to the index point, found there by
    /// the static model, waits for it: the heads are past the home
    /// address's start.
    pub(super) fn spin_past_index(&self) -> bool {
        if !self.spin.active || self.position != Position::Index {
            return false;
        }
        let p = self.coordinate(self.spin.at);
        p != 0 && self.position_at(p) != Position::Index
    }

    /// The track turns to its next index point; the time is charged to
    /// the command (D232 Q5, Q7).
    pub(super) fn spin_to_index(&mut self) {
        if !self.spin.active {
            return;
        }
        let rev = self.revolution();
        let p = self.coordinate(self.spin.at);
        self.spin.at += (rev - p) % rev;
        self.spin.turned = true;
    }

    /// [`Self::spin_to_index`] for a command that passed what is left of
    /// the track: a whole revolution if it began at the index point.
    pub(super) fn spin_to_track_end(&mut self) {
        if !self.spin.active {
            return;
        }
        let p = self.coordinate(self.spin.at);
        self.spin.at += self.revolution() - p;
        self.spin.turned = true;
    }

    /// The command placed the heads itself: its position is not where
    /// they are.
    pub(super) fn spin_hold(&mut self) {
        self.spin.hold = true;
    }

    /// The time from `after` past the command's start until sector
    /// `sector` comes round (D232 Q6): `((s × B/S − P) mod B) × R/B`, at
    /// most a revolution; zero if the drive does not rotate.
    pub(super) fn spin_sector_wait(&self, sector: u8, after: u64) -> u64 {
        let Some(clock) = self.spin.clock.filter(|_| self.spin.active) else {
            return 0;
        };
        let t0 = clock + after;
        let b0 = self.byte_at(t0);
        let rev = self.revolution();
        let target = u64::from(sector) * u64::from(self.geometry.sector.1);
        let delta = (target + rev - self.coordinate(b0)) % rev;
        if delta == 0 {
            0
        } else {
            self.time_of(b0 + delta) - t0
        }
    }

    /// Before a command: the heads at the clock's byte.
    fn spin_begin(&mut self) {
        let active = self.spin.clock.is_some() && self.current == LOCAL;
        let at = self.spin.clock.map_or(0, |t| self.byte_at(t));
        self.spin = Spin {
            active,
            at,
            turned: false,
            hold: false,
            spent: 0,
            ..self.spin
        };
    }

    /// After a command: the heads at the end of the last area it passed,
    /// never back and never past the next index point; its time, and the
    /// clock for the next command after its deferred device end.
    fn spin_end(&mut self, command: u8) {
        let Some(clock) = self.spin.clock.filter(|_| self.spin.active) else {
            return;
        };
        let unoriented = self.position == Position::Index && !self.spin.turned;
        if turns(command) && !self.spin.hold && !unoriented {
            let end = self.end_of(self.position);
            let p = self.coordinate(self.spin.at);
            if end > p {
                self.spin.at += end - p;
            }
        }
        let spent = self.time_of(self.spin.at).max(clock) - clock;
        let later = self.later.map_or(0, |(t, _)| t);
        self.spin.spent = spent;
        self.spin.clock = Some(clock + spent + later);
        self.spin.active = false;
    }
}

impl<F: Read + Write + Seek + Send + 'static> Dasd<F> {
    /// A command on the drive, for the interface that holds it, in the
    /// drive's rotation.
    pub(super) fn command(&mut self, command: u8, data: &mut dyn DataTransfer) -> u8 {
        self.spin_begin();
        let status = self.dispatch(command, data);
        self.spin_end(command);
        status
    }
}
