//! The usage counts of a storage director (D195): "Each storage director
//! maintains a statistical data record of usage and error information for
//! each attached logical device" ([3880] p. 5-15; the 3830's "for each
//! logical device", [1592] folio 73). The usage counts are the bytes of
//! the key and data areas read or searched and the access moves or seek
//! commands of a CKD drive, and the blocks read, the blocks written with
//! verify and the seeks of an FBA device ([3880] pp. 3-18, 7-20, 8-22,
//! 9-23, 10-22, 11-24, 12-30; [1592] Fig. 32; [3310] Fig. 6-3). The error
//! counts count the data checks of the faults the operator sets (D199 Q8):
//! the correctable ones and those the storage control retried with
//! success, where a drive's format 6 has them; the overrun and seek error
//! counts stay zero, as Ferrite's channel never overruns and its seeks
//! never fail.
//!
//! A set of counts belongs to a drive and, on the 3880, to the interface
//! its commands came on: "Usage and error information is maintained for
//! each channel that has access to the attached devices" ([3880] p. 5-15).
//! A count that would exceed its width stops at its maximum, and the set
//! owes an offload ([`Usage::owed`]): the storage director presents unit
//! check at the next Start I/O on that interface, with the set in format 6
//! of the sense bytes ([1592] folio 73; [3880] p. 10-23; D195 Q3, D197 Q1).
//!
//! The operator reaches the counts too ([`UsageCounts`], D197): `offload`
//! makes a set owe an offload as if a count had reached its width, and a
//! system reset, which keeps the counts, names the sets that owe one or
//! whose count is within reach of its width (FE0231W).

use ferrite_ccw::{Interface, LOCAL, PATHS};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

/// The channel letters of a drive on more than one control unit (D198
/// Q7): for each of the CPC's own interfaces in `own_slot`'s order, its
/// channel's place among the paths of the control unit it comes through,
/// A being 0, and the channels that control unit's channel-switch feature
/// attaches to (one without), as each storage director has its own
/// switch. Empty for a drive on one control unit, whose letters run in
/// the order of its interfaces.
pub type Places = Vec<(u8, u8)>;

/// The place of one of the CPC's own interfaces among a drive's paths: 0
/// for its own channel path ([`LOCAL`]), 1 and up for its further ones
/// (from [`PATHS`] up, D211); none for another CPC's connection (D135).
pub(crate) fn own_slot(interface: Interface) -> Option<usize> {
    if interface == LOCAL {
        Some(0)
    } else if interface >= PATHS {
        Some(1 + usize::from(interface - PATHS))
    } else {
        None
    }
}

/// A counter of a set, which also names the 3310's offload ([3310] p.
/// 6-14: messages 1, 4 and 6).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Counter {
    /// The bytes of the key and data areas read or searched (CKD); the
    /// blocks read (FBA).
    Read,
    /// The blocks written with verify (FBA).
    Verified,
    /// The access moves or seek commands (CKD); the seeks (FBA).
    Seeks,
    /// The correctable data checks (D199 Q8).
    Correctable,
    /// The data checks the storage control retried with success (D199
    /// Q8).
    Retried,
}

/// The counts of one set.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Counts {
    pub(crate) read: u32,
    pub(crate) verified: u32,
    pub(crate) seeks: u32,
    pub(crate) correctable: u32,
    pub(crate) retried: u32,
}

impl Counts {
    fn get_mut(&mut self, counter: Counter) -> &mut u32 {
        match counter {
            Counter::Read => &mut self.read,
            Counter::Verified => &mut self.verified,
            Counter::Seeks => &mut self.seeks,
            Counter::Correctable => &mut self.correctable,
            Counter::Retried => &mut self.retried,
        }
    }

    /// Each count the higher of the two.
    fn max(self, other: Self) -> Self {
        Self {
            read: self.read.max(other.read),
            verified: self.verified.max(other.verified),
            seeks: self.seeks.max(other.seeks),
            correctable: self.correctable.max(other.correctable),
            retried: self.retried.max(other.retried),
        }
    }
}

/// The levels at which the counts overflow: the widths of their bytes in
/// format 6 (D195 Q2; D197 Q1); and how near a count comes to its width
/// before a system reset names it (FE0231W, D197, N113).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Limits {
    pub(crate) read: u32,
    pub(crate) verified: u32,
    pub(crate) seeks: u32,
    pub(crate) errors: u32,
    /// The margins of the read, the written-with-verify and the seeks
    /// counts; the error counts have none (FE0231W names the usage
    /// counts).
    margins: [u32; 3],
}

impl Limits {
    /// A CKD drive's: four bytes for the bytes read or searched, two for
    /// the access moves or seek commands and two for each error count
    /// ([3880] pp. 8-22, 9-23; [1592] Fig. 32); within 16 MiB and 1,024
    /// of the first two.
    pub(crate) const CKD: Self = Self {
        read: u32::MAX,
        verified: 0,
        seeks: 0xFFFF,
        errors: 0xFFFF,
        margins: [16 << 20, 0, 1_024],
    };
    /// An FBA device's: three bytes for the blocks read and the blocks
    /// written with verify, two for the seeks; within 32,768 blocks and
    /// 1,024 seeks of them. Its format 6 has no error counts ([3880] p.
    /// 7-20).
    pub(crate) const FBA: Self = Self {
        read: 0xFF_FFFF,
        verified: 0xFF_FFFF,
        seeks: 0xFFFF,
        errors: 0,
        margins: [32_768, 32_768, 1_024],
    };

    fn of(self, counter: Counter) -> u32 {
        match counter {
            Counter::Read => self.read,
            Counter::Verified => self.verified,
            Counter::Seeks => self.seeks,
            Counter::Correctable | Counter::Retried => self.errors,
        }
    }
}

/// The counts of one interface.
#[derive(Clone, Copy, Debug)]
struct Set {
    interface: Interface,
    counts: Counts,
    /// The counter whose overflow owes an offload, the first if several.
    owed: Option<Counter>,
}

/// The usage counts of a drive: a set for each interface that used it
/// (one for the drive where the storage control keeps one for all), made
/// at its first count. The drive and the operator share them
/// ([`UsageCounts`]).
#[derive(Clone, Debug)]
pub(crate) struct Usage {
    sets: Arc<Mutex<Sets>>,
    limits: Limits,
    /// A set for each interface (the 3880); else one for the drive.
    per_interface: bool,
}

/// The sets of a drive's usage counts.
#[derive(Debug)]
struct Sets {
    sets: Vec<Set>,
    /// The 3380's counts of the program that runs (read, written with
    /// verify, seeks), which go to the set at its end: "For the 3380, the
    /// counts are only updated at the end of a chain" ([3880] p. 4-64).
    /// Wider than the set's, so that their sum cannot hide an overflow.
    chain: Option<[u64; 5]>,
    /// The highest counts a set had when it was reset, and the offloads
    /// presented, for `FERRITE_DASD_USAGE`.
    highest: Counts,
    offloads: u32,
}

impl Sets {
    /// The set of `interface`, made at its first use.
    fn set(&mut self, interface: Interface) -> &mut Set {
        let i = match self.sets.iter().position(|s| s.interface == interface) {
            Some(i) => i,
            None => {
                self.sets.push(Set {
                    interface,
                    counts: Counts::default(),
                    owed: None,
                });
                self.sets.len() - 1
            }
        };
        &mut self.sets[i]
    }

    /// Adds `n` to a counter of `interface`'s set, at most to `limit`.
    fn add_to_set(&mut self, interface: Interface, counter: Counter, n: u64, limit: u32) {
        let set = self.set(interface);
        let count = set.counts.get_mut(counter);
        if n > u64::from(limit.saturating_sub(*count)) {
            *count = limit;
            set.owed.get_or_insert(counter);
        } else {
            *count += n as u32;
        }
    }

    fn get(&self, interface: Interface) -> Option<&Set> {
        self.sets.iter().find(|s| s.interface == interface)
    }
}

impl Usage {
    /// No counts yet, overflowing at `limits`; `at_chain_end` for the
    /// 3380; `per_interface` for a set for each interface (the 3880).
    pub(crate) fn new(limits: Limits, at_chain_end: bool, per_interface: bool) -> Self {
        Self {
            sets: Arc::new(Mutex::new(Sets {
                sets: Vec::new(),
                chain: at_chain_end.then_some([0; 5]),
                highest: Counts::default(),
                offloads: 0,
            })),
            limits,
            per_interface,
        }
    }

    /// The sets, which the operator may be reading.
    fn sets(&self) -> MutexGuard<'_, Sets> {
        self.sets.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Adds `n` to a counter of `interface`'s set; on the 3380 to the
    /// program's counts.
    pub(crate) fn add(&self, interface: Interface, counter: Counter, n: u32) {
        let mut sets = self.sets();
        if let Some(chain) = &mut sets.chain {
            chain[counter as usize] += u64::from(n);
            return;
        }
        sets.add_to_set(interface, counter, u64::from(n), self.limits.of(counter));
    }

    /// The program of `interface` ended: the 3380 adds its counts to the
    /// set.
    pub(crate) fn end_chain(&self, interface: Interface) {
        let mut sets = self.sets();
        let Some(chain) = sets.chain.as_mut().map(std::mem::take) else {
            return;
        };
        // Written out, not a loop over the five: the loop costs some 130
        // host instructions more at every chain end (D199's measure).
        let [read, verified, seeks, correctable, retried] = chain;
        let mut add = |counter, n| {
            if n != 0 {
                sets.add_to_set(interface, counter, n, self.limits.of(counter));
            }
        };
        add(Counter::Read, read);
        add(Counter::Verified, verified);
        add(Counter::Seeks, seeks);
        add(Counter::Correctable, correctable);
        add(Counter::Retried, retried);
    }

    /// The counter whose overflow owes `interface`'s set an offload.
    pub(crate) fn owed(&self, interface: Interface) -> Option<Counter> {
        self.sets().get(interface).and_then(|s| s.owed)
    }

    /// The counts of `interface`'s set.
    pub(crate) fn counts(&self, interface: Interface) -> Counts {
        self.sets()
            .get(interface)
            .map_or_else(Counts::default, |s| s.counts)
    }

    /// The set of `interface` was transferred: its counts are reset to
    /// zero and no offload is owed (D195 Q2, Q3). `offloaded` when a unit
    /// check presented it.
    pub(crate) fn reset(&self, interface: Interface, offloaded: bool) {
        let mut sets = self.sets();
        let sets = &mut *sets;
        if let Some(s) = sets.sets.iter_mut().find(|s| s.interface == interface) {
            sets.highest = sets.highest.max(s.counts);
            s.counts = Counts::default();
            s.owed = None;
        }
        sets.offloads += u32::from(offloaded);
    }

    /// The channel letter of `interface`, A being 0 (D195 Q1, N113): the
    /// CPC's own path A; its further paths (D211) B and on, in the order
    /// of their interfaces; then the other CPCs' interfaces (D135) after
    /// the `own` paths, in the order of their interfaces among those that
    /// used the drive. One beyond the last of `letters` is the last.
    pub(crate) fn letter(&self, interface: Interface, own: u16, letters: u8) -> u8 {
        let n = if interface == LOCAL {
            0
        } else if interface >= PATHS {
            1 + u32::from(interface - PATHS)
        } else {
            let before = self
                .sets()
                .sets
                .iter()
                .filter(|s| s.interface != LOCAL && s.interface < interface)
                .count();
            u32::from(own) + before as u32
        };
        n.min(u32::from(letters.max(1)) - 1) as u8
    }

    /// The channel letter of `interface` on a drive whose own paths are
    /// `channels`, the paths of its control unit and the channels that
    /// control unit's channel-switch feature attaches to ([`Self::letter`]),
    /// or, on more than one control unit, `places` ([`Places`], D198 Q7);
    /// at most `table`, the letters its format has.
    pub(crate) fn letter_of(
        &self,
        interface: Interface,
        channels: (u16, u8),
        places: &[(u8, u8)],
        table: u8,
    ) -> u8 {
        match own_slot(interface).and_then(|slot| places.get(slot)) {
            Some(&(place, switch)) => place.min(switch.min(table).max(1) - 1),
            None => self.letter(interface, channels.0, channels.1.min(table)),
        }
    }

    /// For `FERRITE_DASD_USAGE`: the highest counts of a set, at its reset
    /// or now, and the limits.
    pub(crate) fn report(&self) -> String {
        let sets = self.sets();
        let highest = sets
            .sets
            .iter()
            .fold(sets.highest, |high, s| high.max(s.counts));
        let Limits {
            read,
            verified,
            seeks,
            ..
        } = self.limits;
        let mut text = format!(
            "highest usage counts: read {} of {read}, seeks {} of {seeks}",
            highest.read, highest.seeks
        );
        if verified != 0 {
            text += &format!(", written with verify {} of {verified}", highest.verified);
        }
        text += &format!("; offloads {}", sets.offloads);
        text
    }
}

/// What a set of usage counts holds at a system reset, which keeps it
/// (FE0231W, D197).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Standing {
    /// The set owes an offload: the next Start I/O on its interface meets
    /// unit check.
    Owed,
    /// A count within reach of its width: the counter (`read`, `written
    /// with verify` or `seeks`, as `FERRITE_DASD_USAGE` names them), the
    /// count, and the width.
    Near {
        /// The counter's name.
        counter: &'static str,
        /// Its count.
        count: u32,
        /// Its width's maximum.
        width: u32,
    },
}

/// A drive's usage counts as the operator reaches them (D197), shared
/// with the drive: [`Self::offload`] for the command `offload`, and
/// [`Self::standing`] for the warning at a system reset (FE0231W).
#[derive(Clone, Debug)]
pub struct UsageCounts(pub(crate) Usage);

impl UsageCounts {
    /// The set of `interface` (the drive's one set where its storage
    /// control keeps one for all) owes an offload, as if a count had
    /// reached its width; the counts stay as they are (D197 Q3). As for
    /// the seeks: the 3310 presents message 6. A set that owes one
    /// already keeps the counter it named.
    pub fn offload(&self, interface: Interface) {
        let usage = &self.0;
        let interface = if usage.per_interface {
            interface
        } else {
            LOCAL
        };
        usage
            .sets()
            .set(interface)
            .owed
            .get_or_insert(Counter::Seeks);
    }

    /// The sets of this CPC's interfaces (its own path and its further
    /// paths, D211; not another CPC's, D135) that owe an offload, or each
    /// count of one within reach of its width: within 16 MiB of the bytes
    /// read or searched, within 32,768 blocks of an FBA device's blocks,
    /// within 1,024 of the access moves or seeks (D197, N113). In the
    /// order of the interfaces.
    pub fn standing(&self) -> Vec<(Interface, Standing)> {
        let usage = &self.0;
        let limits = usage.limits;
        let mut sets: Vec<Set> = usage
            .sets()
            .sets
            .iter()
            .filter(|s| s.interface == LOCAL || s.interface >= PATHS)
            .copied()
            .collect();
        sets.sort_by_key(|s| s.interface);
        let mut standing = Vec::new();
        for s in sets {
            if s.owed.is_some() {
                standing.push((s.interface, Standing::Owed));
                continue;
            }
            for (counter, name, count) in [
                (Counter::Read, "read", s.counts.read),
                (Counter::Verified, "written with verify", s.counts.verified),
                (Counter::Seeks, "seeks", s.counts.seeks),
            ] {
                let width = limits.of(counter);
                let margin = limits.margins[counter as usize];
                if width != 0 && width - count < margin {
                    standing.push((
                        s.interface,
                        Standing::Near {
                            counter: name,
                            count,
                            width,
                        },
                    ));
                }
            }
        }
        standing
    }
}

/// Who learns a drive's highest counts at the end of the run
/// (`FERRITE_DASD_USAGE`, a diagnostic aid; D195).
pub(crate) struct Report(pub(crate) Box<dyn Fn(String) + Send>);

impl std::fmt::Debug for Report {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Report")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_count_stops_at_its_limit_and_owes_an_offload() {
        let u = Usage::new(Limits::CKD, false, true);
        u.add(LOCAL, Counter::Seeks, 0xFFFE);
        assert_eq!(u.owed(LOCAL), None);
        u.add(LOCAL, Counter::Seeks, 1);
        assert_eq!(u.counts(LOCAL).seeks, 0xFFFF);
        assert_eq!(u.owed(LOCAL), None);
        u.add(LOCAL, Counter::Seeks, 1);
        assert_eq!(u.counts(LOCAL).seeks, 0xFFFF);
        assert_eq!(u.owed(LOCAL), Some(Counter::Seeks));
        // The first counter to overflow names the offload.
        u.add(LOCAL, Counter::Read, u32::MAX);
        u.add(LOCAL, Counter::Read, 1);
        assert_eq!(u.owed(LOCAL), Some(Counter::Seeks));
        u.reset(LOCAL, true);
        assert_eq!(u.counts(LOCAL), Counts::default());
        assert_eq!(u.owed(LOCAL), None);
        assert_eq!(
            u.report(),
            "highest usage counts: read 4294967295 of 4294967295, seeks 65535 of 65535; offloads 1"
        );
    }

    #[test]
    fn the_3380s_chain() {
        let u = Usage::new(Limits::CKD, true, true);
        u.add(LOCAL, Counter::Seeks, 0xFFF0);
        u.end_chain(LOCAL);
        for _ in 0..0x10 {
            u.add(LOCAL, Counter::Seeks, 1);
        }
        // The chain's counts go to the set at its end only.
        assert_eq!(u.counts(LOCAL).seeks, 0xFFF0);
        assert_eq!(u.owed(LOCAL), None);
        u.add(LOCAL, Counter::Seeks, 1);
        u.end_chain(LOCAL);
        assert_eq!(u.counts(LOCAL).seeks, 0xFFFF);
        assert_eq!(u.owed(LOCAL), Some(Counter::Seeks));
        u.end_chain(LOCAL);
        assert_eq!(u.counts(LOCAL).seeks, 0xFFFF);
        // A program's sum beyond the four bytes is an overflow: the sum
        // is kept in full until the chain ends.
        u.reset(LOCAL, true);
        u.add(LOCAL, Counter::Read, u32::MAX);
        u.add(LOCAL, Counter::Read, 1);
        u.end_chain(LOCAL);
        assert_eq!(u.counts(LOCAL).read, u32::MAX);
        assert_eq!(u.owed(LOCAL), Some(Counter::Read));
    }

    /// The operator's offload (D197 Q3) and what a system reset names
    /// (FE0231W): the sets of this CPC's paths, at the margins.
    #[test]
    fn the_operators_offload_and_the_standing() {
        let u = Usage::new(Limits::CKD, false, true);
        let counts = UsageCounts(u.clone());
        let near = |counter, count, width| Standing::Near {
            counter,
            count,
            width,
        };
        u.add(LOCAL, Counter::Seeks, 0xFFFF - 1_024);
        u.add(PATHS, Counter::Read, u32::MAX - (16 << 20) + 1);
        // Another CPC's set is that CPC's to name.
        u.add(7, Counter::Seeks, 0xFFFF);
        assert_eq!(
            counts.standing(),
            [(PATHS, near("read", u32::MAX - (16 << 20) + 1, u32::MAX))]
        );
        u.add(LOCAL, Counter::Seeks, 1);
        counts.offload(PATHS + 1);
        assert_eq!(u.owed(PATHS + 1), Some(Counter::Seeks));
        assert_eq!(u.counts(PATHS + 1), Counts::default());
        assert_eq!(
            counts.standing(),
            [
                (LOCAL, near("seeks", 0xFFFF - 1_023, 0xFFFF)),
                (PATHS, near("read", u32::MAX - (16 << 20) + 1, u32::MAX)),
                (PATHS + 1, Standing::Owed),
            ]
        );
        // An offload owed already keeps the counter it named.
        u.add(LOCAL, Counter::Read, u32::MAX);
        u.add(LOCAL, Counter::Read, 1);
        counts.offload(LOCAL);
        assert_eq!(u.owed(LOCAL), Some(Counter::Read));
        assert_eq!(counts.standing()[0], (LOCAL, Standing::Owed));
        // In the order of the interfaces, whatever order their sets began
        // in; a set that owes an offload is named for that alone; a count
        // as far from its width as the margin is not near.
        let u = Usage::new(Limits::CKD, false, true);
        let counts = UsageCounts(u.clone());
        u.add(PATHS + 1, Counter::Seeks, 0xFFFF + 1);
        u.add(PATHS, Counter::Read, u32::MAX - (16 << 20));
        u.add(LOCAL, Counter::Read, u32::MAX - (16 << 20) + 1);
        assert_eq!(
            counts.standing(),
            [
                (LOCAL, near("read", u32::MAX - (16 << 20) + 1, u32::MAX)),
                (PATHS + 1, Standing::Owed),
            ]
        );
        // One set for the drive: the order of any path goes to it.
        let one = Usage::new(Limits::FBA, false, false);
        let counts = UsageCounts(one.clone());
        counts.offload(PATHS);
        assert_eq!(one.owed(LOCAL), Some(Counter::Seeks));
        assert_eq!(one.owed(PATHS), None);
        one.reset(LOCAL, false);
        one.add(LOCAL, Counter::Read, 0xFF_FFFF - 32_768);
        one.add(LOCAL, Counter::Verified, 0xFF_FFFF - 32_767);
        assert_eq!(
            counts.standing(),
            [(
                LOCAL,
                near("written with verify", 0xFF_FFFF - 32_767, 0xFF_FFFF)
            )]
        );
    }

    #[test]
    fn letters_follow_the_paths_then_the_other_cpcs() {
        let u = Usage::new(Limits::CKD, false, true);
        for i in [LOCAL, PATHS, 7, 3, PATHS + 1] {
            u.add(i, Counter::Read, 1);
        }
        assert_eq!(u.letter(LOCAL, 3, 8), 0);
        assert_eq!(u.letter(PATHS, 3, 8), 1);
        assert_eq!(u.letter(PATHS + 1, 3, 8), 2);
        assert_eq!(u.letter(3, 3, 8), 3);
        assert_eq!(u.letter(7, 3, 8), 4);
        // Beyond the last letter: the last.
        assert_eq!(u.letter(7, 3, 4), 3);
        assert_eq!(u.letter(PATHS + 1, 3, 2), 1);
        assert_eq!(u.letter(PATHS, 1, 0), 0);
    }
}
