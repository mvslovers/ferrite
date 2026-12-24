//! Ferrite's own 3270 screens on a display, and what it answers (D128
//! step 5): the connect screen, the notice for a client without a device
//! and the session menu, each followed by the operator's records. With
//! the synthetic streams of `crates/tn3270/tests/pins`, the pins of the
//! CPC's displays; the answers are in `tests/pins/screens.pin` (`ferrite_tn3270::replay` describes them),
//! written by `FERRITE_TN3270_PIN=write`.

use std::path::Path;

use ferrite_host::{connect, menu, server::Registry};
use ferrite_media::ebcdic;
use ferrite_tn3270::ds3270::encode_address;
use ferrite_tn3270::replay::{self, Record, Stream};

/// The connect screen's variables, all given, so that no environment
/// variable reaches the screen.
fn variable(name: &str) -> Option<String> {
    Some(
        match name {
            "CPC" => "MVSCE",
            "MODEL" => "3033",
            "CUU" => "400",
            "LU" => "TSO400",
            "VERSION" => "0.0.0",
            _ => "",
        }
        .to_string(),
    )
}

/// An inbound record: the AID, the cursor, and fields of text by their
/// first address.
fn inbound(key: u8, cursor: u16, fields: &[(u16, &str)]) -> Record {
    let mut r = vec![key];
    r.extend(encode_address(cursor));
    for (address, text) in fields {
        r.push(0x11);
        r.extend(encode_address(*address));
        r.extend(ebcdic::encode(text));
    }
    Record::Inbound(r)
}

fn stream() -> Stream {
    let mut registry = Registry::default();
    registry.add(0x400, Some("TSO400"), Some("TSO"));
    registry.add(0x401, None, Some("TSO"));
    registry.add(0x009, Some("CONSOLE"), None);
    registry.assign(Some("CONSOLE"));
    // The notice, as the server builds it: Erase/Write, the WCC with
    // keyboard restore, SBA row 2, the text.
    let mut notice = vec![0xF5, 0xC3, 0x11, 0xC1, 0x50];
    notice.extend(ebcdic::encode("FERRITE: NO FREE DEVICE NAMED TSO9"));
    // The input field of the menu: row 21, column 17.
    let input = 21 * 80 + 17;
    Stream {
        sizes: [(24, 80), (43, 80)],
        records: vec![
            Record::Outbound(connect::render(connect::BUILT_IN, &variable)),
            inbound(0x7D, 0, &[]),
            Record::Outbound(notice),
            inbound(0x6D, 0, &[]),
            Record::Outbound(menu::screen(
                "MVSCE",
                registry.entries(),
                "NO DISPLAY NAMED TSO9",
            )),
            inbound(0x7D, input + 3, &[(input, "tso")]),
            Record::Outbound(menu::screen("MVSCE", registry.entries(), "")),
            inbound(0xF3, input, &[]),
            inbound(0x6C, input, &[]),
        ],
    }
}

#[test]
fn ferrite_s_screens_answer_as_pinned() {
    let answers = replay::answers(&stream());
    let pin = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/pins/screens.pin");
    if std::env::var("FERRITE_TN3270_PIN").is_ok_and(|v| v == "write") {
        std::fs::write(&pin, &answers).unwrap();
        return;
    }
    let pinned = std::fs::read_to_string(&pin)
        .unwrap_or_else(|e| panic!("{}: {e} (FERRITE_TN3270_PIN=write)", pin.display()));
    for (n, (got, want)) in answers.lines().zip(pinned.lines()).enumerate() {
        assert_eq!(got, want, "record {}", n + 1);
    }
    assert_eq!(answers.lines().count(), pinned.lines().count());
}

/// The menu's choice reads the record a display gives for it.
#[test]
fn the_menu_reads_the_display_s_record() {
    let stream = stream();
    let answers = replay::replay(&mut stream.screen(), &stream.records);
    let rm = answers[5].read_modified.as_deref().unwrap();
    assert_eq!(menu::choice(rm), menu::Choice::Display("TSO".into()));
    let rm = answers[7].read_modified.as_deref().unwrap();
    assert_eq!(menu::choice(rm), menu::Choice::End);
}
