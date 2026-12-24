//! Errors of the medium, which the operator sets with `fault` (D199 Q4):
//! a defect of the surface at a place of a disk, which acts when the
//! storage director reads its area. A CKD drive's place is a track's home
//! address, or the count, key or data area of a record of the track: the
//! record at a place on the track (0 is R0, 1 the first record after it),
//! so that it survives a reformat, or each record whose count area has an
//! ID, the R of its CCHHR (D225), so that it follows the record where a
//! format write moves it. The 3370's place is a block's ID or data field.
//!
//! The kinds are those of the manuals: `correctable`, within the reach of
//! the error correction code; `temporary`, "readable with command retry,
//! it is regarded as a temporary error"; `permanent`, "not within the
//! scope of ECC correction and the specified number of command retries
//! prove unsuccessful" (GA26-1664-3 p. 64). What a drive does with each is
//! the drive's (D199 Q5); this module keeps the faults, which the drive
//! and the operator's side share ([`Faults`]).
//!
//! A fault is kept over every system reset, the load's included, and lost
//! at the end of the run; nothing of it is written to the image or the
//! sidecar. A write of its area does not end it.

use std::fmt;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

/// The kind of a fault (D199 Q4).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// Within the reach of the error correction code.
    Correctable,
    /// A read fails and the next read of the area succeeds.
    Temporary,
    /// Beyond correction and retry.
    Permanent,
}

impl Kind {
    fn name(self) -> &'static str {
        match self {
            Kind::Correctable => "correctable",
            Kind::Temporary => "temporary",
            Kind::Permanent => "permanent",
        }
    }
}

/// The area a fault is in.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Area {
    /// A track's home address.
    HomeAddress,
    /// A record's count area.
    Count,
    /// A record's key area.
    Key,
    /// A record's data area, or a block's data field.
    Data,
    /// A block's ID field (the 3370).
    Id,
}

impl Area {
    fn name(self) -> &'static str {
        match self {
            Area::HomeAddress => "ha",
            Area::Count => "count",
            Area::Key => "key",
            Area::Data => "data",
            Area::Id => "id",
        }
    }
}

/// How a fault names the record of a track whose area it is in.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum RecordBy {
    /// The record at this place on the track, 0 for R0 (D199 Q4).
    Place(u16),
    /// Each record whose count area has this record number, the R of its
    /// CCHHR (D225 Q1).
    Id(u8),
}

impl fmt::Display for RecordBy {
    /// The record as `fault` takes it.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            RecordBy::Place(r) => write!(f, "{r}"),
            RecordBy::Id(r) => write!(f, "id {r:02X}"),
        }
    }
}

/// Where a fault is: a track's area, by its record for the count, key and
/// data areas (none for the home address), or a block's.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Place {
    /// A CKD drive's.
    Track {
        /// The cylinder.
        cylinder: u16,
        /// The head.
        head: u16,
        /// The record, by its place on the track or its ID; none for the
        /// home address.
        record: Option<RecordBy>,
    },
    /// The 3370's, by block number.
    Block(u64),
}

impl fmt::Display for Place {
    /// The place as `fault` takes it, after the device.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Place::Track {
                cylinder,
                head,
                record,
            } => {
                write!(f, "{cylinder} {head}")?;
                if let Some(r) = record {
                    write!(f, " {r}")?;
                }
                Ok(())
            }
            Place::Block(n) => write!(f, "block {n}"),
        }
    }
}

/// A fault the operator set.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Fault {
    /// Its place.
    pub place: Place,
    /// Its area.
    pub area: Area,
    /// Its kind.
    pub kind: Kind,
    /// The times it still acts; none for until it is cleared.
    pub times: Option<u32>,
    /// A correctable fault's first byte in error, from the start of the
    /// area.
    pub at: u32,
    /// A correctable fault's bits in error, from that byte on.
    pub pattern: Vec<u8>,
    /// A temporary fault's last read failed: the next one succeeds.
    failed: bool,
}

impl Fault {
    /// A fault with the defaults: acting until cleared, a correctable
    /// one's pattern X'80' at the area's first byte.
    pub fn new(place: Place, area: Area, kind: Kind) -> Self {
        Self {
            place,
            area,
            kind,
            times: None,
            at: 0,
            pattern: vec![0x80],
            failed: false,
        }
    }
}

impl fmt::Display for Fault {
    /// The fault as `fault` takes it, after the device.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{} {} {}",
            self.place,
            self.area.name(),
            self.kind.name()
        )?;
        if let Some(n) = self.times {
            write!(f, " times {n}")?;
        }
        if self.kind == Kind::Correctable {
            write!(f, " at {} pattern ", self.at)?;
            for b in &self.pattern {
                write!(f, "{b:02X}")?;
            }
        }
        Ok(())
    }
}

/// What a drive's faults may be (D199 Q4): its places and the reach of
/// its error correction code. The drive gives it; `fault` is refused
/// beyond it (FE0235W).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Scope {
    /// The tracks or blocks of the drive.
    pub bounds: Bounds,
    /// The bytes of a pattern the code corrects: three on the 3330, the
    /// 3340/3344 and the 3350, two on the 3375, four on the 3380 and the
    /// 3370 (GA26-1661-9 pp. 6-1, 6-4, 7-19; GA26-1664-3 p. 63); none on
    /// the 2314, which has no correction data (GA26-3599 folio 24).
    pub reach: u8,
    /// Whether the storage control corrects the home address, count and
    /// key areas: on the 3330, the 3375 and the 3380 (pp. 6-4, 6-10).
    pub corrects_ids: bool,
}

/// The places of a drive.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Bounds {
    /// A CKD drive's cylinders and heads.
    Tracks {
        /// The cylinders, the alternate ones included.
        cylinders: u16,
        /// The heads.
        heads: u16,
    },
    /// An FBA drive's blocks.
    Blocks(u64),
}

/// What `fault` asks of a drive's faults.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Order {
    /// List them.
    List,
    /// Clear them: all, or those at a place.
    Clear(Option<Selector>),
    /// Set one, in place of one at its place and area.
    Set(Fault),
}

/// The faults `fault <device> clear ...` clears: those on a track, of its
/// home address or of a record, or of an area; those of a block or of
/// its area. A record named by its place selects the faults set by that
/// place, one named by its ID those set by that ID.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Selector {
    /// The track or block, with the record if one is named.
    pub place: Place,
    /// The area, if one is named.
    pub area: Option<Area>,
}

impl Selector {
    fn selects(&self, fault: &Fault) -> bool {
        if self.area.is_some_and(|a| a != fault.area) {
            return false;
        }
        match (self.place, fault.place) {
            (
                Place::Track {
                    cylinder,
                    head,
                    record,
                },
                Place::Track {
                    cylinder: c,
                    head: h,
                    record: r,
                },
            ) => (cylinder, head) == (c, h) && (record.is_none() || record == r),
            (Place::Block(n), Place::Block(m)) => n == m,
            _ => false,
        }
    }
}

impl fmt::Display for Selector {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.place)?;
        if let Some(a) = self.area {
            write!(f, " {}", a.name())?;
        }
        Ok(())
    }
}

fn number<T: std::str::FromStr>(word: &str, what: &str) -> Result<T, String> {
    word.parse()
        .map_err(|_| format!("{what} \"{word}\" is not a decimal number"))
}

/// A record's ID: one or two hexadecimal digits.
fn record_id(word: &str) -> Option<u8> {
    if word.is_empty() || word.len() > 2 || !word.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    u8::from_str_radix(word, 16).ok()
}

/// `fault`'s operands after the device, as words (D199 Q4):
///
/// ```text
/// (none)                                        list
/// clear [<cyl> <head> [ha | <record> [count|key|data]]]
/// clear block <n> [id|data]
/// <cyl> <head> ha <kind> [times <n>]
/// <cyl> <head> <record> count|key|data <kind> [times <n>] [at <d>] [pattern <hex>]
/// block <n> id|data <kind> [times <n>] [at <d>] [pattern <hex>]
///
/// <record>: <place> | id <hex>
/// ```
///
/// Numbers are decimal, a record's ID (D225) and the pattern
/// hexadecimal; `at` and `pattern` are for a correctable fault. The 3370's
/// `id` is its block's ID field, an area, not a record's ID. The checks
/// against the drive are [`Faults::set`]'s.
///
/// `ferrite_control::FaultOrder::from_words` reads the same words;
/// `bin/ferrite/tests/fault_words.rs` holds the two together.
pub fn parse(words: &[&str]) -> Result<Order, String> {
    let Some((&first, rest)) = words.split_first() else {
        return Ok(Order::List);
    };
    if first == "clear" {
        if rest.is_empty() {
            return Ok(Order::Clear(None));
        }
        let (place, area, after) = place(rest, true)?;
        if let Some(word) = after.first() {
            return Err(format!("\"{word}\" after the place to clear"));
        }
        return Ok(Order::Clear(Some(Selector { place, area })));
    }
    let (place, area, rest) = place(words, false)?;
    let area = area.expect("an area, as place requires one to set");
    let Some((&kind, mut rest)) = rest.split_first() else {
        return Err("the kind is missing: correctable, temporary or permanent".into());
    };
    let kind = match kind {
        "correctable" => Kind::Correctable,
        "temporary" => Kind::Temporary,
        "permanent" => Kind::Permanent,
        _ => {
            return Err(format!(
                "\"{kind}\" is no kind: correctable, temporary or permanent"
            ));
        }
    };
    let mut fault = Fault::new(place, area, kind);
    // Each option once: `at` and `pattern` by these flags, as their
    // defaults are values an operand may give too.
    let (mut placed, mut patterned) = (false, false);
    while let [option, value, more @ ..] = rest {
        match *option {
            "times" if fault.times.is_none() => {
                let n: u32 = number(value, "times")?;
                if n == 0 {
                    return Err("times 0: a fault acts at least once".into());
                }
                fault.times = Some(n);
            }
            "at" | "pattern" if kind != Kind::Correctable => {
                return Err(format!("{option} is for a correctable fault"));
            }
            "at" if !placed => {
                fault.at = number(value, "at")?;
                placed = true;
            }
            "pattern" if !patterned => {
                patterned = true;
                if value.len() % 2 != 0 || value.is_empty() {
                    return Err(format!(
                        "pattern \"{value}\" is not whole bytes of hexadecimal digits"
                    ));
                }
                // Digits only, so that the pairs below are characters.
                if !value.bytes().all(|b| b.is_ascii_hexdigit()) {
                    return Err(format!("pattern \"{value}\" is not hexadecimal digits"));
                }
                let bytes: Result<Vec<u8>, _> = (0..value.len())
                    .step_by(2)
                    .map(|i| u8::from_str_radix(&value[i..i + 2], 16))
                    .collect();
                fault.pattern =
                    bytes.map_err(|_| format!("pattern \"{value}\" is not hexadecimal digits"))?;
            }
            _ => return Err(format!("\"{option}\" is not expected here")),
        }
        rest = more;
    }
    if let Some(word) = rest.first() {
        return Err(format!("\"{word}\" has no value"));
    }
    Ok(Order::Set(fault))
}

/// A place and area from the words, and the words after them. For a
/// clear the area and the record may be left out; to set, an area is
/// required.
fn place<'w>(
    words: &'w [&'w str],
    clear: bool,
) -> Result<(Place, Option<Area>, &'w [&'w str]), String> {
    let area_of = |word: &str, block: bool| match (word, block) {
        ("data", _) => Some(Area::Data),
        ("id", true) => Some(Area::Id),
        ("count", false) => Some(Area::Count),
        ("key", false) => Some(Area::Key),
        _ => None,
    };
    if let ["block", n, rest @ ..] = words {
        let n = number(n, "block")?;
        // `block <n> id 18 ...`: the record ID of a track (D225), which a
        // block does not have, where the block's ID field is meant.
        if let ["id", id, ..] = rest
            && record_id(id).is_some()
        {
            return Err(format!(
                "a block has no record ID (\"id {id}\"): \"id\" after the block is its \
                 ID field"
            ));
        }
        return match rest.split_first() {
            Some((&a, rest)) if area_of(a, true).is_some() => {
                Ok((Place::Block(n), area_of(a, true), rest))
            }
            None if clear => Ok((Place::Block(n), None, rest)),
            _ => Err("the area is missing: id or data".into()),
        };
    }
    let [cylinder, head, rest @ ..] = words else {
        return Err("a place is a cylinder and a head, or block and a number".into());
    };
    let (cylinder, head) = (number(cylinder, "cylinder")?, number(head, "head")?);
    let track = |record| Place::Track {
        cylinder,
        head,
        record,
    };
    match rest.split_first() {
        Some((&"ha", rest)) => Ok((track(None), Some(Area::HomeAddress), rest)),
        None if clear => Ok((track(None), None, rest)),
        Some((&r, rest)) => {
            let (record, rest) = match (r, rest) {
                ("id", [id, rest @ ..]) => match record_id(id) {
                    Some(id) => (RecordBy::Id(id), rest),
                    None => {
                        return Err(format!(
                            "id \"{id}\" is not a record number of one or two hexadecimal \
                             digits"
                        ));
                    }
                },
                ("id", []) => return Err("the record number after id is missing".into()),
                _ => (RecordBy::Place(number(r, "record")?), rest),
            };
            match rest.split_first() {
                Some((&a, rest)) if area_of(a, false).is_some() => {
                    Ok((track(Some(record)), area_of(a, false), rest))
                }
                None if clear => Ok((track(Some(record)), None, rest)),
                _ => Err("the area is missing: count, key or data".into()),
            }
        }
        None => Err("the area is missing: ha, or a record and count, key or data".into()),
    }
}

/// What a fault does when the drive reads its area now.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Met {
    /// The area is read with these bits in error at that byte.
    Correctable {
        /// The first byte in error from the area's start.
        at: u32,
        /// The bits in error.
        pattern: Vec<u8>,
    },
    /// A temporary fault: this read fails, the next succeeds.
    Temporary,
    /// A permanent fault.
    Permanent,
}

#[derive(Debug, Default)]
struct Shared {
    /// Whether any fault is set: the drive asks nothing more otherwise.
    armed: AtomicBool,
    faults: Mutex<Vec<Fault>>,
}

/// A drive's faults, shared by the drive and the operator's side (D199
/// Q4), with what they may be.
#[derive(Clone, Debug)]
pub struct Faults {
    shared: Arc<Shared>,
    scope: Arc<Scope>,
}

impl Faults {
    /// No faults, within `scope`.
    pub fn new(scope: Scope) -> Self {
        Self {
            shared: Arc::default(),
            scope: Arc::new(scope),
        }
    }

    fn faults(&self) -> MutexGuard<'_, Vec<Fault>> {
        self.shared
            .faults
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    /// Whether any fault is set.
    #[inline]
    pub fn armed(&self) -> bool {
        self.shared.armed.load(Ordering::Relaxed)
    }

    /// Sets `fault`, in place of one at its place and area; whether it
    /// replaced one. Refused beyond the drive's scope, with the reason.
    pub fn set(&self, fault: Fault) -> Result<bool, String> {
        let scope = &self.scope;
        match (fault.place, scope.bounds) {
            (Place::Track { cylinder, head, .. }, Bounds::Tracks { cylinders, heads }) => {
                if cylinder >= cylinders || head >= heads {
                    return Err(format!(
                        "cylinder {cylinder} head {head} is outside the drive ({cylinders} \
                         cylinders of {heads} heads)"
                    ));
                }
            }
            (Place::Block(n), Bounds::Blocks(blocks)) => {
                if n >= blocks {
                    return Err(format!("block {n} is outside the drive ({blocks} blocks)"));
                }
            }
            (Place::Block(_), Bounds::Tracks { .. }) => {
                return Err("the drive has tracks, not blocks".into());
            }
            (Place::Track { .. }, Bounds::Blocks(_)) => {
                return Err("the drive has blocks, not tracks".into());
            }
        }
        if fault.kind == Kind::Correctable {
            if scope.reach == 0 {
                return Err("the drive has no correction data: no correctable fault".into());
            }
            // The 3370's ID field has a check byte, not the code (GA26-1661-9
            // p. 7-18, format 4 message 0).
            if !scope.corrects_ids && fault.area != Area::Data {
                return Err(format!(
                    "no page gives this drive's correction of the {} area: a correctable \
                     fault only in a data area",
                    match fault.area {
                        Area::HomeAddress => "home address",
                        Area::Count => "count",
                        Area::Key => "key",
                        _ => "ID",
                    }
                ));
            }
            if fault.pattern.len() > usize::from(scope.reach) {
                return Err(format!(
                    "a pattern of {} bytes is beyond the code's reach of {}",
                    fault.pattern.len(),
                    scope.reach
                ));
            }
        }
        let mut faults = self.faults();
        let replaced = match faults
            .iter_mut()
            .find(|f| (f.place, f.area) == (fault.place, fault.area))
        {
            Some(f) => {
                *f = fault;
                true
            }
            None => {
                faults.push(fault);
                faults.sort_by_key(|f| (f.place, f.area));
                false
            }
        };
        self.shared.armed.store(true, Ordering::Relaxed);
        Ok(replaced)
    }

    /// The faults set, in the order of their places.
    pub fn list(&self) -> Vec<Fault> {
        self.faults().clone()
    }

    /// Clears the faults `selector` selects, or all; how many.
    pub fn clear(&self, selector: Option<Selector>) -> usize {
        let mut faults = self.faults();
        let before = faults.len();
        faults.retain(|f| selector.is_some_and(|s| !s.selects(f)));
        self.shared
            .armed
            .store(!faults.is_empty(), Ordering::Relaxed);
        before - faults.len()
    }

    /// What the fault at `place` in `area`, if any, does when the drive
    /// reads that area now; it acts once more, and is gone when it has
    /// acted its times. A temporary fault acts by the read that fails.
    /// `place` names a track's record by its place; `id` is that record's
    /// ID, by which a fault set by ID on the same track meets it too
    /// (D225). Where faults by place and by ID name the same area, the one
    /// by place acts, as it sorts first.
    pub(crate) fn meet(&self, place: Place, id: Option<u8>, area: Area) -> Option<Met> {
        let by_id = match (place, id) {
            (
                Place::Track {
                    cylinder,
                    head,
                    record: Some(RecordBy::Place(_)),
                },
                Some(id),
            ) => Some(Place::Track {
                cylinder,
                head,
                record: Some(RecordBy::Id(id)),
            }),
            _ => None,
        };
        let mut faults = self.faults();
        let i = faults
            .iter()
            .position(|f| f.area == area && (f.place == place || Some(f.place) == by_id))?;
        let f = &mut faults[i];
        let met = match f.kind {
            Kind::Temporary if f.failed => {
                f.failed = false;
                return None;
            }
            Kind::Temporary => {
                f.failed = true;
                Met::Temporary
            }
            Kind::Permanent => Met::Permanent,
            Kind::Correctable => Met::Correctable {
                at: f.at,
                pattern: f.pattern.clone(),
            },
        };
        if let Some(n) = &mut f.times {
            *n -= 1;
            if *n == 0 {
                faults.remove(i);
                self.shared
                    .armed
                    .store(!faults.is_empty(), Ordering::Relaxed);
            }
        }
        Some(met)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tracks() -> Faults {
        Faults::new(Scope {
            bounds: Bounds::Tracks {
                cylinders: 10,
                heads: 5,
            },
            reach: 3,
            corrects_ids: true,
        })
    }

    fn set(order: &str) -> Fault {
        match parse(&order.split_whitespace().collect::<Vec<_>>()) {
            Ok(Order::Set(f)) => f,
            other => panic!("{order}: {other:?}"),
        }
    }

    #[test]
    fn the_operands_parse() {
        let f = set("3 4 2 data correctable times 5 at 7 pattern 0180");
        assert_eq!(
            f.place,
            Place::Track {
                cylinder: 3,
                head: 4,
                record: Some(RecordBy::Place(2))
            }
        );
        assert_eq!(
            (f.area, f.kind, f.times, f.at),
            (Area::Data, Kind::Correctable, Some(5), 7)
        );
        assert_eq!(f.pattern, [0x01, 0x80]);
        assert_eq!(
            f.to_string(),
            "3 4 2 data correctable times 5 at 7 pattern 0180"
        );
        let f = set("0 1 ha permanent");
        assert_eq!(
            (f.area, f.kind, f.times),
            (Area::HomeAddress, Kind::Permanent, None)
        );
        assert_eq!(f.to_string(), "0 1 ha permanent");
        let f = set("block 1234 id temporary times 1");
        assert_eq!((f.place, f.area), (Place::Block(1234), Area::Id));
        assert_eq!(f.to_string(), "block 1234 id temporary times 1");
        let f = set("1 0 0 count correctable");
        assert_eq!(f.to_string(), "1 0 0 count correctable at 0 pattern 80");
        assert_eq!(parse(&[]), Ok(Order::List));
        assert_eq!(parse(&["clear"]), Ok(Order::Clear(None)));
        let s = |w: &str| match parse(&w.split_whitespace().collect::<Vec<_>>()) {
            Ok(Order::Clear(Some(s))) => s.to_string(),
            other => panic!("{w}: {other:?}"),
        };
        assert_eq!(s("clear 3 4"), "3 4");
        assert_eq!(s("clear 3 4 ha"), "3 4 ha");
        assert_eq!(s("clear 3 4 2"), "3 4 2");
        assert_eq!(s("clear 3 4 2 key"), "3 4 2 key");
        assert_eq!(s("clear block 9"), "block 9");
        assert_eq!(s("clear block 9 data"), "block 9 data");
        // A record by its ID (D225): hexadecimal, written as two digits.
        let f = set("200 5 id 18 data permanent");
        assert_eq!(
            f.place,
            Place::Track {
                cylinder: 200,
                head: 5,
                record: Some(RecordBy::Id(0x18))
            }
        );
        assert_eq!(f.to_string(), "200 5 id 18 data permanent");
        assert_eq!(
            set("0 1 id 0 count temporary").to_string(),
            "0 1 id 00 count temporary"
        );
        assert_eq!(
            set("0 1 id fe key correctable pattern 01").to_string(),
            "0 1 id FE key correctable at 0 pattern 01"
        );
        assert_eq!(s("clear 200 5 id 18"), "200 5 id 18");
        assert_eq!(s("clear 200 5 id a data"), "200 5 id 0A data");
    }

    #[test]
    fn operands_that_are_refused() {
        for (order, says) in [
            ("3", "a place is"),
            ("3 4", "area is missing"),
            ("3 4 2", "area is missing"),
            ("3 4 2 id permanent", "area is missing"),
            ("block 2 key permanent", "area is missing"),
            ("x 4 ha permanent", "cylinder \"x\""),
            ("3 4 ha", "kind is missing"),
            ("3 4 ha broken", "no kind"),
            ("3 4 2 data permanent at 3", "for a correctable fault"),
            ("3 4 2 data temporary pattern 80", "for a correctable fault"),
            ("3 4 2 data correctable pattern 8", "whole bytes"),
            ("3 4 2 data correctable pattern ZZ", "hexadecimal"),
            ("3 4 2 data correctable times 0", "at least once"),
            ("3 4 2 data correctable times 2 times 3", "not expected"),
            ("3 4 2 data correctable at 0 at 3", "not expected"),
            // The default pattern given, then another one.
            (
                "3 4 2 data correctable pattern 80 pattern 0102",
                "not expected",
            ),
            ("3 4 2 data correctable times", "no value"),
            ("clear 3 4 2 data more", "after the place"),
            ("3 4 2 data correctable pattern a\u{e9}0", "hexadecimal"),
            ("3 4 id 18 permanent", "area is missing"),
            ("3 4 id 18 ha permanent", "area is missing"),
            ("3 4 id 18 id permanent", "area is missing"),
            (
                "3 4 id data permanent",
                "id \"data\" is not a record number",
            ),
            ("3 4 id 018 data permanent", "one or two hexadecimal"),
            ("3 4 id +1 data permanent", "one or two hexadecimal"),
            ("3 4 id", "after id is missing"),
            ("clear 3 4 id", "after id is missing"),
            ("clear 3 4 id 18 data more", "after the place"),
            // The 3370's `id` is its ID field (C1, C2).
            ("block 2 id 18 data permanent", "a block has no record ID"),
            ("clear block 2 id 18", "a block has no record ID"),
        ] {
            let e = parse(&order.split_whitespace().collect::<Vec<_>>()).unwrap_err();
            assert!(e.contains(says), "{order}: {e}");
        }
    }

    #[test]
    fn the_drive_s_scope() {
        let faults = tracks();
        assert!(!faults.armed());
        for (order, says) in [
            (
                "10 0 ha permanent",
                "outside the drive (10 cylinders of 5 heads)",
            ),
            ("0 5 ha permanent", "outside"),
            ("block 0 data permanent", "tracks, not blocks"),
            (
                "0 0 1 data correctable pattern 01020304",
                "beyond the code's reach of 3",
            ),
        ] {
            let e = faults.set(set(order)).unwrap_err();
            assert!(e.contains(says), "{order}: {e}");
        }
        assert!(!faults.armed());
        let none = Faults::new(Scope {
            bounds: Bounds::Tracks {
                cylinders: 10,
                heads: 5,
            },
            reach: 0,
            corrects_ids: false,
        });
        assert!(
            none.set(set("0 0 1 data correctable"))
                .unwrap_err()
                .contains("no correction data")
        );
        let data_only = Faults::new(Scope {
            reach: 3,
            ..(*none.scope).clone()
        });
        assert!(data_only.set(set("0 0 1 data correctable")).is_ok());
        assert!(
            data_only
                .set(set("0 0 1 key correctable"))
                .unwrap_err()
                .contains("key area")
        );
        assert!(
            data_only
                .set(set("0 0 ha correctable"))
                .unwrap_err()
                .contains("home address")
        );
        assert!(
            data_only
                .set(set("0 0 1 count correctable"))
                .unwrap_err()
                .contains("count area")
        );
        let blocks = Faults::new(Scope {
            bounds: Bounds::Blocks(100),
            reach: 4,
            corrects_ids: false,
        });
        assert!(
            blocks
                .set(set("block 100 data permanent"))
                .unwrap_err()
                .contains("100 blocks")
        );
        assert!(
            blocks
                .set(set("0 0 ha permanent"))
                .unwrap_err()
                .contains("blocks, not tracks")
        );
        assert!(
            blocks
                .set(set("0 0 id 18 data permanent"))
                .unwrap_err()
                .contains("blocks, not tracks")
        );
        assert!(
            faults
                .set(set("10 0 id 1 data permanent"))
                .unwrap_err()
                .contains("outside the drive")
        );
        assert!(
            blocks
                .set(set("block 99 data correctable pattern 01020304"))
                .is_ok()
        );
        assert!(
            blocks
                .set(set("block 99 id correctable"))
                .unwrap_err()
                .contains("ID area")
        );
        assert!(blocks.set(set("block 99 id permanent")).is_ok());
    }

    #[test]
    fn set_list_clear() {
        let faults = tracks();
        assert_eq!(faults.set(set("3 4 2 data permanent")), Ok(false));
        assert!(faults.armed());
        assert_eq!(faults.set(set("1 0 ha temporary")), Ok(false));
        assert_eq!(faults.set(set("3 4 1 key permanent")), Ok(false));
        // The same place and area: replaced.
        assert_eq!(faults.set(set("3 4 2 data correctable")), Ok(true));
        let listed: Vec<String> = faults.list().iter().map(Fault::to_string).collect();
        assert_eq!(
            listed,
            [
                "1 0 ha temporary",
                "3 4 1 key permanent",
                "3 4 2 data correctable at 0 pattern 80"
            ]
        );
        let clear = |w: &str| match parse(&w.split_whitespace().collect::<Vec<_>>()) {
            Ok(Order::Clear(s)) => faults.clear(s),
            other => panic!("{w}: {other:?}"),
        };
        assert_eq!(clear("clear 3 4 2 key"), 0);
        assert_eq!(clear("clear 3 4 1"), 1);
        assert_eq!(clear("clear 3 5"), 0);
        assert!(faults.armed());
        assert_eq!(clear("clear"), 2);
        assert!(!faults.armed());
        faults.set(set("3 4 2 data permanent")).unwrap();
        assert_eq!(clear("clear 3 4"), 1);
        assert!(!faults.armed());
        // By ID beside by place (D225): two faults, listed after those by
        // place; each cleared by its own name, both by the track.
        assert_eq!(faults.set(set("3 4 id 2 data permanent")), Ok(false));
        assert_eq!(faults.set(set("3 4 2 data permanent")), Ok(false));
        assert_eq!(faults.set(set("3 4 id 02 data temporary")), Ok(true));
        let listed: Vec<String> = faults.list().iter().map(Fault::to_string).collect();
        assert_eq!(listed, ["3 4 2 data permanent", "3 4 id 02 data temporary"]);
        assert_eq!(clear("clear 3 4 id 2 key"), 0);
        assert_eq!(clear("clear 3 4 id 3"), 0);
        assert_eq!(clear("clear 3 4 id 2"), 1);
        assert_eq!(faults.list()[0].to_string(), "3 4 2 data permanent");
        faults.set(set("3 4 id 2 data temporary")).unwrap();
        assert_eq!(clear("clear 3 4 2"), 1);
        assert_eq!(faults.list()[0].to_string(), "3 4 id 02 data temporary");
        faults.set(set("3 4 2 data temporary")).unwrap();
        assert_eq!(clear("clear 3 4"), 2);
        assert!(!faults.armed());
    }

    #[test]
    fn a_fault_acts_its_times() {
        let faults = tracks();
        let place = Place::Track {
            cylinder: 3,
            head: 4,
            record: Some(RecordBy::Place(2)),
        };
        faults.set(set("3 4 2 data permanent times 2")).unwrap();
        assert_eq!(faults.meet(place, None, Area::Key), None);
        assert_eq!(faults.meet(place, None, Area::Data), Some(Met::Permanent));
        assert!(faults.armed());
        assert_eq!(faults.meet(place, None, Area::Data), Some(Met::Permanent));
        assert!(!faults.armed());
        assert_eq!(faults.meet(place, None, Area::Data), None);
        // Temporary: a read fails, the next succeeds; the failing reads
        // are its times.
        faults.set(set("3 4 2 data temporary times 2")).unwrap();
        assert_eq!(faults.meet(place, None, Area::Data), Some(Met::Temporary));
        assert_eq!(faults.meet(place, None, Area::Data), None);
        assert_eq!(faults.meet(place, None, Area::Data), Some(Met::Temporary));
        assert!(!faults.armed());
        assert_eq!(faults.meet(place, None, Area::Data), None);
        // Until cleared.
        faults
            .set(set("3 4 2 data correctable at 5 pattern 0102"))
            .unwrap();
        for _ in 0..3 {
            assert_eq!(
                faults.meet(place, None, Area::Data),
                Some(Met::Correctable {
                    at: 5,
                    pattern: vec![1, 2]
                })
            );
        }
        assert!(faults.armed());
    }

    /// A fault by ID meets each record of that ID on its track, whatever
    /// its place, and no other; one by place goes first (D225).
    #[test]
    fn a_fault_by_id() {
        let faults = tracks();
        let at = |c: u16, h: u16, r: u16| Place::Track {
            cylinder: c,
            head: h,
            record: Some(RecordBy::Place(r)),
        };
        faults.set(set("3 4 id 18 data permanent")).unwrap();
        assert_eq!(
            faults.meet(at(3, 4, 7), Some(0x18), Area::Data),
            Some(Met::Permanent)
        );
        assert_eq!(
            faults.meet(at(3, 4, 2), Some(0x18), Area::Data),
            Some(Met::Permanent)
        );
        assert_eq!(faults.meet(at(3, 4, 7), Some(0x17), Area::Data), None);
        assert_eq!(faults.meet(at(3, 4, 7), Some(0x18), Area::Key), None);
        assert_eq!(faults.meet(at(3, 4, 7), None, Area::Data), None);
        // Another track's record of that ID: an overflow record's later
        // segments, for one.
        assert_eq!(faults.meet(at(3, 5, 1), Some(0x18), Area::Data), None);
        // The home address has no ID.
        faults.set(set("3 4 id 0 count permanent")).unwrap();
        let home = Place::Track {
            cylinder: 3,
            head: 4,
            record: None,
        };
        assert_eq!(faults.meet(home, None, Area::HomeAddress), None);
        assert_eq!(
            faults.meet(at(3, 4, 0), Some(0), Area::Count),
            Some(Met::Permanent)
        );
        // By place and by ID on one record: the one by place acts first.
        faults
            .set(set("3 4 7 data correctable times 1 pattern 01"))
            .unwrap();
        assert_eq!(
            faults.meet(at(3, 4, 7), Some(0x18), Area::Data),
            Some(Met::Correctable {
                at: 0,
                pattern: vec![1]
            })
        );
        assert_eq!(
            faults.meet(at(3, 4, 7), Some(0x18), Area::Data),
            Some(Met::Permanent)
        );
        // `times` counts the reads of every record it meets.
        faults.clear(None);
        faults.set(set("3 4 id 18 data permanent times 2")).unwrap();
        assert!(faults.meet(at(3, 4, 1), Some(0x18), Area::Data).is_some());
        assert!(faults.meet(at(3, 4, 5), Some(0x18), Area::Data).is_some());
        assert!(!faults.armed());
    }
}
