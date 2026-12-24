//! The pins of the CPC's displays (D128 step 5): each stream of
//! `tests/pins` replayed on a display, its answers equal to the pin file
//! beside it (`ferrite_tn3270::replay` describes both). With
//! `FERRITE_MEDIA` naming a media directory, its recorded sessions
//! (`cpc/<bed>/tools/tn3270rec/*.stream`) too.
//!
//! `FERRITE_TN3270_PIN=write` writes the pin files from the code as it is,
//! for a new stream; a changed pin is a changed display.
//!
//! Each stream is replayed a second time with the extended layer
//! (`Screen::with_extended`, the HMC's terminal), which must answer the
//! same: its reads are field mode as without it.

use std::path::{Path, PathBuf};

use ferrite_tn3270::replay::{self, Record};

/// The `.stream` files in `dir`, sorted.
fn streams(dir: &Path) -> Vec<PathBuf> {
    let mut found: Vec<PathBuf> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x == "stream"))
        .collect();
    found.sort();
    found
}

/// Replays `path` and compares its answers with its pin file, or writes
/// the pin file.
fn check(path: &Path) {
    let text = std::fs::read_to_string(path).unwrap();
    let stream = replay::parse(&text).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    let answers = replay::answers(&stream);
    let layered: String = replay::replay(&mut stream.screen().with_extended(), &stream.records)
        .iter()
        .map(|a| a.line() + "\n")
        .collect();
    for (n, (plain, extended)) in answers.lines().zip(layered.lines()).enumerate() {
        assert_eq!(
            plain,
            extended,
            "{}: record {} with the extended layer",
            path.display(),
            n + 1
        );
    }
    let pin = path.with_extension("pin");
    if std::env::var("FERRITE_TN3270_PIN").is_ok_and(|v| v == "write") {
        std::fs::write(&pin, &answers).unwrap();
        return;
    }
    let pinned = std::fs::read_to_string(&pin)
        .unwrap_or_else(|e| panic!("{}: {e} (FERRITE_TN3270_PIN=write)", pin.display()));
    for (n, (record, (got, want))) in stream
        .records
        .iter()
        .zip(answers.lines().zip(pinned.lines()))
        .enumerate()
    {
        assert_eq!(
            got,
            want,
            "{}: record {} of the stream ({record:02X?})",
            path.display(),
            n + 1
        );
    }
    assert_eq!(
        answers.lines().count(),
        pinned.lines().count(),
        "{}",
        pin.display()
    );
}

fn pins() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/pins")
}

#[test]
fn the_synthetic_streams_answer_as_pinned() {
    let found = streams(&pins());
    assert!(found.len() >= 2, "{found:?}");
    for path in found {
        check(&path);
    }
}

#[test]
fn the_recorded_sessions_answer_as_pinned() {
    let Some(media) = std::env::var_os("FERRITE_MEDIA") else {
        eprintln!("FERRITE_MEDIA names no media directory: no recorded sessions replayed");
        return;
    };
    let mut found = Vec::new();
    for bed in std::fs::read_dir(Path::new(&media).join("cpc"))
        .into_iter()
        .flatten()
        .flatten()
    {
        found.extend(streams(&bed.path().join("tools/tn3270rec")));
    }
    if found.is_empty() {
        eprintln!("no recorded sessions in {media:?} (cpc/<bed>/tools/tn3270rec)");
    }
    for path in found {
        check(&path);
    }
}

/// A display in field mode reads no extended attributes ([DS] p. 3-11:
/// "No extended field or character attribute information is returned
/// when the inbound data stream is in this form. Only Start Field (SF)
/// orders occur in the data stream."): neither Read Buffer nor Read
/// Modified carries an SFE, an SA or an MF, whatever the writes held. The
/// synthetic stream's addresses are 12-bit and its characters none of
/// those codes, so any such byte would be an order.
#[test]
fn the_reads_carry_no_extended_orders() {
    let text = std::fs::read_to_string(pins().join("synthetic.stream")).unwrap();
    let stream = replay::parse(&text).unwrap();
    let extended = stream.records.iter().any(|r| match r {
        Record::Outbound(b) | Record::Inbound(b) => b.contains(&0x29) && b.contains(&0x28),
    });
    assert!(extended, "the stream writes SFE and SA");
    let answers = replay::replay(&mut stream.screen(), &stream.records);
    for (n, a) in answers.iter().enumerate() {
        for read in [Some(&a.read_buffer), a.read_modified.as_ref()]
            .into_iter()
            .flatten()
        {
            assert!(
                !read.iter().any(|b| matches!(b, 0x28 | 0x29 | 0x2C)),
                "record {}: {read:02X?}",
                n + 1
            );
        }
    }
    // The first record's input field, written by SFE with colour and
    // highlighting, reads as SF and its field attribute: the AID, the
    // cursor at 81, the title's field (2 bytes) and 79 positions, then
    // position 80.
    let rb = &answers[0].read_buffer;
    assert_eq!(rb[..3], [0x60, 0xC1, 0xD1]);
    assert_eq!(rb[84..91], [0x1D, 0x40, 0xC9, 0xD5, 0xD7, 0xE4, 0xE3]);
}
