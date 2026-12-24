//! `fault <device> [...]` (D246 step 1b-2): the faults of a disk's
//! medium (D199 Q4), listed, set and cleared as `listFaults`, `setFault`
//! and `clearFaults`. `do` reads the operands as the drive reads them
//! ([`FaultOrder::from_words`]): a line the drive refuses for its words
//! is refused here in the same words, with nothing sent. What the drive
//! refuses for its tracks, its model or its correction code, the SE
//! answers with 422 in FE0235W's words. The answers show in the lines of
//! the console's FE0232I, FE0233I and FE0234I; the SE does not count the
//! faults a clear ends, so the line of a clear has no number.

use ferrite_control::{FaultArea, FaultKind, FaultOrder, FaultPlace, FaultRecord, FaultState};
use ferrite_se_api::{self as api, ClearFaultsQuery, DeviceNumber, Extra, Hex};
use ferrite_se_client::{Client, Request};
use serde_json::Value;

use crate::commands::{get, op, or_dash, record};
use crate::outcome::{End, Fail, Outcome};

/// An answer not of the API.
fn invalid(what: impl Into<String>) -> Fail {
    Box::new(End::fail(
        Outcome::Invalid,
        format!("an answer not of the API: {}", what.into()),
    ))
}

/// The fault as the API takes it: `at` and `pattern` of a correctable
/// fault only, as the SE shows one.
fn wire(s: &FaultState) -> api::Fault {
    let place = match s.place {
        FaultPlace::Track {
            cylinder,
            head,
            record,
        } => api::FaultPlace {
            track: Some(api::FaultTrack {
                cylinder: cylinder.into(),
                head: head.into(),
                record: record.map(|r| {
                    let (place, id) = match r {
                        FaultRecord::Place(p) => (Some(p.into()), None),
                        FaultRecord::Id(id) => (None, Some(id.into())),
                    };
                    api::FaultRecord {
                        place,
                        id,
                        extra: Extra::default(),
                    }
                }),
                extra: Extra::default(),
            }),
            block: None,
            extra: Extra::default(),
        },
        FaultPlace::Block(n) => api::FaultPlace {
            track: None,
            block: Some(n),
            extra: Extra::default(),
        },
    };
    let correctable = s.kind == FaultKind::Correctable;
    api::Fault {
        place,
        area: match s.area {
            FaultArea::HomeAddress => api::FaultArea::HomeAddress,
            FaultArea::Count => api::FaultArea::Count,
            FaultArea::Key => api::FaultArea::Key,
            FaultArea::Data => api::FaultArea::Data,
            FaultArea::Id => api::FaultArea::Id,
        },
        kind: match s.kind {
            FaultKind::Correctable => api::FaultKind::Correctable,
            FaultKind::Temporary => api::FaultKind::Temporary,
            FaultKind::Permanent => api::FaultKind::Permanent,
        },
        times: s.times,
        at: correctable.then_some(s.at),
        pattern: correctable.then(|| Hex::from_bytes(&s.pattern)),
        extra: Extra::default(),
    }
}

/// A fault of the SE's answer as its drive keeps it: `at` 0 and the
/// pattern X'80' where the answer gives none, as the drive's defaults.
/// A member the drive cannot hold is no answer of the API.
fn kept(f: &api::Fault) -> Result<FaultState, Fail> {
    let wrong = |what: &str| invalid(format!("a fault whose {what}"));
    let area = match &f.area {
        api::FaultArea::HomeAddress => FaultArea::HomeAddress,
        api::FaultArea::Count => FaultArea::Count,
        api::FaultArea::Key => FaultArea::Key,
        api::FaultArea::Data => FaultArea::Data,
        api::FaultArea::Id => FaultArea::Id,
        api::FaultArea::Unknown(a) => return Err(wrong(&format!("area is {a:?}"))),
    };
    let kind = match &f.kind {
        api::FaultKind::Correctable => FaultKind::Correctable,
        api::FaultKind::Temporary => FaultKind::Temporary,
        api::FaultKind::Permanent => FaultKind::Permanent,
        api::FaultKind::Unknown(k) => return Err(wrong(&format!("kind is {k:?}"))),
    };
    let place = match (&f.place.track, f.place.block) {
        (Some(t), None) => {
            let half = |v: u32, what: &str| {
                u16::try_from(v).map_err(|_| wrong(&format!("{what} is above 65535")))
            };
            let record = match &t.record {
                None => None,
                Some(r) => Some(match (r.place, r.id) {
                    (Some(p), None) => FaultRecord::Place(half(p, "record's place")?),
                    (None, Some(id)) => FaultRecord::Id(
                        u8::try_from(id).map_err(|_| wrong("record's id is above 255"))?,
                    ),
                    _ => return Err(wrong("record is not one of place and id")),
                }),
            };
            FaultPlace::Track {
                cylinder: half(t.cylinder, "cylinder")?,
                head: half(t.head, "head")?,
                record,
            }
        }
        (None, Some(n)) => FaultPlace::Block(n),
        _ => return Err(wrong("place is not one of track and block")),
    };
    let pattern = match &f.pattern {
        None => vec![0x80],
        Some(p) => p
            .to_bytes()
            .ok_or_else(|| wrong(&format!("pattern {:?} is not whole bytes", p.0)))?,
    };
    Ok(FaultState {
        place,
        area,
        kind,
        times: f.times,
        at: f.at.unwrap_or(0),
        pattern,
    })
}

/// A fault as a record of `--plain`: its place's words, its area, its
/// kind, its times and a correctable fault's byte and pattern, `-` for
/// each that it has not.
fn fault_record(s: &FaultState) -> String {
    let correctable = s.kind == FaultKind::Correctable;
    record(&[
        s.place.words().join(" "),
        s.area.word().into(),
        s.kind.word().into(),
        or_dash(s.times),
        or_dash(correctable.then_some(s.at)),
        or_dash(correctable.then(|| Hex::from_bytes(&s.pattern).0)),
    ])
}

/// `fault <device> [...]` of the CPC `cpc`'s disk `n`, a device number
/// (the API's): the operands read as the drive reads them, then sent.
pub fn fault(c: &Client, cpc: &str, n: u16, operands: &[String]) -> Result<End, Fail> {
    let words: Vec<&str> = operands.iter().map(String::as_str).collect();
    let order = FaultOrder::from_words(&words).map_err(|why| {
        Box::new(End::fail(
            Outcome::Usage,
            format!("fault {n:03X}: {why}; not sent"),
        ))
    })?;
    let device = DeviceNumber::new(None, n).0;
    let path = [cpc, device.as_str()];
    match order {
        FaultOrder::List => {
            let (all, value): (Vec<api::Fault>, Value) = get(c, "listFaults", &path, None)?;
            let all = all.iter().map(kept).collect::<Result<Vec<_>, _>>()?;
            let text = if all.is_empty() {
                "none".to_owned()
            } else {
                let texts: Vec<String> = all.iter().map(|f| f.words().join(" ")).collect();
                texts.join("; ")
            };
            let plain: String = all.iter().map(fault_record).collect();
            Ok(End::ok(
                value,
                format!("device {n:03X}: faults: {text}\n"),
                plain,
            ))
        }
        FaultOrder::Set(state) => {
            let r = Request::operation(op("setFault"), &path).json(&wire(&state))?;
            let response = c.send(r)?;
            let value: Value = response.json()?;
            let set: api::Fault = serde_json::from_value(value.clone())
                .map_err(|e| invalid(format!("setFault ({}): {e}", response.status)))?;
            let set = kept(&set)?;
            let table = format!("device {n:03X}: fault {}\n", set.words().join(" "));
            Ok(End::ok(value, table, fault_record(&set)).with("status", response.status))
        }
        FaultOrder::Clear(selector) => {
            let place = selector.map(|s| s.words().join(" "));
            let at = place
                .as_ref()
                .map_or_else(String::new, |p| format!(" at {p}"));
            let r = Request::operation(op("clearFaults"), &path).query(&ClearFaultsQuery { place });
            let response = c.send(r)?;
            Ok(End::ok(
                Value::Null,
                format!("device {n:03X}: faults cleared{at}\n"),
                String::new(),
            )
            .with("status", response.status))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn set(line: &str) -> FaultState {
        let words: Vec<&str> = line.split_whitespace().collect();
        let Ok(FaultOrder::Set(f)) = FaultOrder::from_words(&words) else {
            panic!("{line}: no fault set");
        };
        f
    }

    /// A fault sent as the API's members comes back from them the same,
    /// and shows in the words it was given with (FE0232I's text);
    /// a fault not correctable carries no `at` and no `pattern`.
    #[test]
    fn a_fault_goes_and_comes_back_in_its_words() {
        for line in [
            "0 0 ha permanent",
            "10 3 1 data correctable at 0 pattern 80",
            "10 3 id 0A key temporary times 2",
            "block 7 id permanent times 1",
            "block 7 data correctable at 12 pattern C0FF",
        ] {
            let f = set(line);
            let api = wire(&f);
            assert_eq!(
                (api.at.is_some(), api.pattern.is_some()),
                (
                    f.kind == FaultKind::Correctable,
                    f.kind == FaultKind::Correctable
                ),
                "{line}"
            );
            let json = serde_json::to_value(&api).unwrap();
            let back: api::Fault = serde_json::from_value(json).unwrap();
            let back = kept(&back).unwrap();
            assert_eq!(back, f, "{line}");
            assert_eq!(back.words().join(" "), line);
        }
        assert_eq!(
            fault_record(&set("block 7 data correctable at 12 pattern C0FF")),
            "block 7\tdata\tcorrectable\t-\t12\tC0FF\n"
        );
        assert_eq!(
            fault_record(&set("10 3 id 0A key temporary times 2")),
            "10 3 id 0A\tkey\ttemporary\t2\t-\t-\n"
        );
    }

    /// An answer whose fault the drive cannot hold is not the API's.
    #[test]
    fn a_fault_beyond_the_drive_is_no_answer() {
        let mut f = wire(&set("0 0 ha permanent"));
        f.place.track.as_mut().unwrap().cylinder = 70_000;
        assert_eq!(kept(&f).unwrap_err().outcome, Outcome::Invalid);
        let mut f = wire(&set("block 7 id permanent"));
        f.place.track = wire(&set("0 0 ha permanent")).place.track;
        assert_eq!(kept(&f).unwrap_err().outcome, Outcome::Invalid);
    }
}
