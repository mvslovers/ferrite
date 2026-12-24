//! `fault`'s operands read two ways agree (D246 step 1b-2): the drive's
//! grammar (`ferrite_devices::dasd::faults::parse`, D199 Q4, D225), which
//! the CPC reads the command with, and `ferrite_control::FaultOrder`,
//! which a client that does not link the drives reads it with before it
//! sends the fault as the SE API's members (`ferritectl do <cpc> fault`).
//! Every line of a product of the words' pieces, the refused among them,
//! is the same order in both, or refused with the same words.

use ferrite_control::{
    FaultArea, FaultKind, FaultOrder, FaultPlace, FaultRecord, FaultSelector, FaultState,
};
use ferrite_devices::dasd::faults::{self, Area, Kind, Order, Place, RecordBy, Selector};

fn place(p: Place) -> FaultPlace {
    match p {
        Place::Track {
            cylinder,
            head,
            record,
        } => FaultPlace::Track {
            cylinder,
            head,
            record: record.map(|r| match r {
                RecordBy::Place(n) => FaultRecord::Place(n),
                RecordBy::Id(id) => FaultRecord::Id(id),
            }),
        },
        Place::Block(n) => FaultPlace::Block(n),
    }
}

fn area(a: Area) -> FaultArea {
    match a {
        Area::HomeAddress => FaultArea::HomeAddress,
        Area::Count => FaultArea::Count,
        Area::Key => FaultArea::Key,
        Area::Data => FaultArea::Data,
        Area::Id => FaultArea::Id,
    }
}

/// The drive's order as the control crate's.
fn order(o: Order) -> FaultOrder {
    match o {
        Order::List => FaultOrder::List,
        Order::Clear(s) => {
            FaultOrder::Clear(s.map(|Selector { place: p, area: a }| FaultSelector {
                place: place(p),
                area: a.map(area),
            }))
        }
        Order::Set(f) => FaultOrder::Set(FaultState {
            place: place(f.place),
            area: area(f.area),
            kind: match f.kind {
                Kind::Correctable => FaultKind::Correctable,
                Kind::Temporary => FaultKind::Temporary,
                Kind::Permanent => FaultKind::Permanent,
            },
            times: f.times,
            at: f.at,
            pattern: f.pattern,
        }),
    }
}

#[test]
fn the_drive_and_a_client_read_fault_alike() {
    let places = [
        "",
        "clear",
        "clear 10 3",
        "clear 10 3 2",
        "block 7",
        "block x",
        "block 7 id 0A",
        "0 0",
        "65535 29",
        "65536 0",
        "x 1",
        "10 3 1",
        "10 3 99999",
        "10 3 id 0A",
        "10 3 id",
        "10 3 id GG",
        "10 3 id 123",
    ];
    let areas = ["", "ha", "count", "key", "data", "id", "bogus"];
    let kinds = ["", "correctable", "temporary", "permanent", "broken"];
    let options = [
        "",
        "times 2",
        "times 0",
        "times x",
        "times 4294967296",
        "times",
        "at 5",
        "at x",
        "pattern C0",
        "pattern C",
        "pattern c0ff",
        "pattern ZZ",
        "pattern",
        "at 1 at 2",
        "times 1 times 2",
        "pattern 01 pattern 02",
        "times 1 pattern FF00 at 3",
        "at 0 pattern 80 extra",
    ];
    let mut lines = 0;
    let mut sets = 0;
    for p in places {
        for a in areas {
            for k in kinds {
                for o in options {
                    let line = [p, a, k, o].join(" ");
                    let words: Vec<&str> = line.split_whitespace().collect();
                    let drive = faults::parse(&words).map(order);
                    let client = FaultOrder::from_words(&words);
                    assert_eq!(client, drive, "fault 190 {line}");
                    sets += usize::from(matches!(client, Ok(FaultOrder::Set(_))));
                    lines += 1;
                }
            }
        }
    }
    // The product holds faults set, and refusals of each kind.
    assert_eq!(
        lines,
        places.len() * areas.len() * kinds.len() * options.len()
    );
    assert!(sets >= 90, "{sets} faults set of {lines} lines");
}
