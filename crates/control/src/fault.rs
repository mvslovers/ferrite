//! `fault`'s operands after the device, read as the CPC's drive reads
//! them (D199 Q4, D225), for a client that sends a fault as the SE API's
//! members and not as the command's words: `ferritectl do <cpc> fault`
//! (D246 step 1b-2). The grammar is the drive's own,
//! `ferrite_devices::dasd::faults::parse`, which this crate does not link;
//! a test of `bin/ferrite`, which links both, holds the two to the same
//! orders and the same refusals word for word.

use crate::{FaultArea, FaultKind, FaultPlace, FaultRecord, FaultState};

/// What `fault <device> ...` asks of a disk's faults.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FaultOrder {
    /// List them (`fault <device>`).
    List,
    /// Clear them: all, or those at a place (`fault <device> clear
    /// [PLACE]`).
    Clear(Option<FaultSelector>),
    /// Set one, in place of one at its place and area.
    Set(FaultState),
}

/// The faults a clear names: those on a track, of its home address or of
/// a record, or of an area; those of a block or of its area.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FaultSelector {
    /// The track or block, with the record if one is named.
    pub place: FaultPlace,
    /// The area, if one is named.
    pub area: Option<FaultArea>,
}

impl FaultSelector {
    /// The selector as `fault <device> clear` takes it after `clear`, the
    /// API's PLACE: the place's words and the area's, if one is named.
    pub fn words(&self) -> Vec<String> {
        let mut words = self.place.words();
        if let Some(area) = self.area {
            words.push(area.word().into());
        }
        words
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

impl FaultOrder {
    /// The order of `fault`'s operands after the device, as words:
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
    /// Numbers are decimal, a record's ID and the pattern hexadecimal;
    /// `at` and `pattern` are for a correctable fault, whose defaults are
    /// the area's first byte and X'80'. What the drive checks against its
    /// tracks and its error correction code is the drive's (FE0235W).
    pub fn from_words(words: &[&str]) -> Result<Self, String> {
        let Some((&first, rest)) = words.split_first() else {
            return Ok(Self::List);
        };
        if first == "clear" {
            if rest.is_empty() {
                return Ok(Self::Clear(None));
            }
            let (place, area, after) = place(rest, true)?;
            if let Some(word) = after.first() {
                return Err(format!("\"{word}\" after the place to clear"));
            }
            return Ok(Self::Clear(Some(FaultSelector { place, area })));
        }
        let (place, area, rest) = place(words, false)?;
        let Some(area) = area else {
            unreachable!("an area, as place requires one to set")
        };
        let Some((&kind, mut rest)) = rest.split_first() else {
            return Err("the kind is missing: correctable, temporary or permanent".into());
        };
        let kind = match kind {
            "correctable" => FaultKind::Correctable,
            "temporary" => FaultKind::Temporary,
            "permanent" => FaultKind::Permanent,
            _ => {
                return Err(format!(
                    "\"{kind}\" is no kind: correctable, temporary or permanent"
                ));
            }
        };
        let mut fault = FaultState {
            place,
            area,
            kind,
            times: None,
            at: 0,
            pattern: vec![0x80],
        };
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
                "at" | "pattern" if kind != FaultKind::Correctable => {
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
                    if !value.bytes().all(|b| b.is_ascii_hexdigit()) {
                        return Err(format!("pattern \"{value}\" is not hexadecimal digits"));
                    }
                    let bytes: Result<Vec<u8>, _> = (0..value.len())
                        .step_by(2)
                        .map(|i| u8::from_str_radix(&value[i..i + 2], 16))
                        .collect();
                    fault.pattern = bytes
                        .map_err(|_| format!("pattern \"{value}\" is not hexadecimal digits"))?;
                }
                _ => return Err(format!("\"{option}\" is not expected here")),
            }
            rest = more;
        }
        if let Some(word) = rest.first() {
            return Err(format!("\"{word}\" has no value"));
        }
        Ok(Self::Set(fault))
    }
}

/// A place and area from the words, and the words after them. For a
/// clear the area and the record may be left out; to set, an area is
/// required.
fn place<'w>(
    words: &'w [&'w str],
    clear: bool,
) -> Result<(FaultPlace, Option<FaultArea>, &'w [&'w str]), String> {
    let area_of = |word: &str, block: bool| match (word, block) {
        ("data", _) => Some(FaultArea::Data),
        ("id", true) => Some(FaultArea::Id),
        ("count", false) => Some(FaultArea::Count),
        ("key", false) => Some(FaultArea::Key),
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
                Ok((FaultPlace::Block(n), area_of(a, true), rest))
            }
            None if clear => Ok((FaultPlace::Block(n), None, rest)),
            _ => Err("the area is missing: id or data".into()),
        };
    }
    let [cylinder, head, rest @ ..] = words else {
        return Err("a place is a cylinder and a head, or block and a number".into());
    };
    let (cylinder, head) = (number(cylinder, "cylinder")?, number(head, "head")?);
    let track = |record| FaultPlace::Track {
        cylinder,
        head,
        record,
    };
    match rest.split_first() {
        Some((&"ha", rest)) => Ok((track(None), Some(FaultArea::HomeAddress), rest)),
        None if clear => Ok((track(None), None, rest)),
        Some((&r, rest)) => {
            let (record, rest) = match (r, rest) {
                ("id", [id, rest @ ..]) => match record_id(id) {
                    Some(id) => (FaultRecord::Id(id), rest),
                    None => {
                        return Err(format!(
                            "id \"{id}\" is not a record number of one or two hexadecimal \
                             digits"
                        ));
                    }
                },
                ("id", []) => return Err("the record number after id is missing".into()),
                _ => (FaultRecord::Place(number(r, "record")?), rest),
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

#[cfg(test)]
mod tests {
    use super::*;

    fn order(line: &str) -> Result<FaultOrder, String> {
        FaultOrder::from_words(&line.split_whitespace().collect::<Vec<_>>())
    }

    /// A fault read from its words gives the same words back
    /// ([`FaultState::words`]), the SE's way to send it on.
    #[test]
    fn a_fault_s_words_read_back_as_the_fault() {
        for line in [
            "0 0 ha permanent",
            "10 3 1 data correctable",
            "10 3 id 0A key temporary times 2",
            "block 7 id permanent",
            "block 7 data correctable times 1 at 12 pattern C0FF",
        ] {
            let Ok(FaultOrder::Set(f)) = order(line) else {
                panic!("{line}: not a fault set");
            };
            let words = f.words();
            let again =
                FaultOrder::from_words(&words.iter().map(String::as_str).collect::<Vec<_>>());
            assert_eq!(again, Ok(FaultOrder::Set(f)), "{line}");
        }
        assert_eq!(order(""), Ok(FaultOrder::List));
        assert_eq!(order("clear"), Ok(FaultOrder::Clear(None)));
        for line in [
            "clear 10 3",
            "clear 10 3 ha",
            "clear 10 3 2",
            "clear 10 3 id 0A key",
            "clear block 7",
            "clear block 7 id",
        ] {
            let Ok(FaultOrder::Clear(Some(s))) = order(line) else {
                panic!("{line}: not a clear at a place");
            };
            assert_eq!(format!("clear {}", s.words().join(" ")), line);
        }
        assert_eq!(
            order("clear block 7 data"),
            Ok(FaultOrder::Clear(Some(FaultSelector {
                place: FaultPlace::Block(7),
                area: Some(FaultArea::Data),
            })))
        );
    }
}
