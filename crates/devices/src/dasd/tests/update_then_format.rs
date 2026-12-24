//! Write CKD and Erase after Write Data or Write Key and Data (from a run of MVS/SP, D219): on the
//! 3375 and the 3380 on the 3880 ([3880] pp. 4-78, 4-79, Notes) and on every drive on the 3990
//! ([3990] 4.9.5, 4.9.7, Notes) an update write may come between the search and Write CKD or Erase;
//! on the 2314, the 3330 and the 3340 on either storage control and the 3350, they stay rejected
//! there. ICKDSF's PRESERVE writes its backup track so: Search ID Equal R0, Write Data of R0's 8
//! bytes, Write CKD.

use super::*;
use ferrite_media::ckd::{Record, Track};

const UC: u8 = unit::UNIT_CHECK;

/// The drives, by name, and whether Write CKD and Erase may follow an
/// update write.
fn drives() -> Vec<(&'static str, Geometry, bool)> {
    vec![
        ("2314", IBM_2314, false),
        ("3330 on the 3830", IBM_3330, false),
        ("3330 on the 3880", on_3880(IBM_3330), false),
        ("3340-70 on the 3830", IBM_3340_70, false),
        ("3340-70 on the 3880", on_3880(IBM_3340_70), false),
        ("3350", IBM_3350, false),
        ("3375", IBM_3375, true),
        ("3380 on the 3880", IBM_3380, true),
        ("3380 on the 3990", on_3990(IBM_3380), true),
        ("3390 on the 3990", IBM_3390, true),
    ]
}

fn record(r: u8, key: &[u8], data: &[u8]) -> Record {
    Record {
        overflow: false,
        cylinder: 0,
        head: 1,
        record: r,
        key: key.to_vec(),
        data: data.to_vec(),
    }
}

/// R0 of track (0, 1), as `ferrite dasd init` writes it.
fn r0() -> Record {
    record(0, &[], &[0; 8])
}

/// R1 (key "K1", 10 bytes of data) and R2 (no key, "XYZ") after R0.
fn track() -> Vec<Record> {
    vec![
        r0(),
        record(1, b"K1", b"ABCDEFGHIJ"),
        record(2, &[], b"XYZ"),
    ]
}

/// A drive of `g`, three cylinders, with [`track`] on (0, 1), at drive 1.
fn drive_of(g: Geometry) -> Drive {
    let size: u32 = match g.image_type {
        0x14 => 7_680,
        0x30 => 13_312,
        0x40 => 8_704,
        0x50 => 19_456,
        0x75 => 35_840,
        0x90 => 56_832,
        _ => 47_616,
    };
    let header = Header {
        heads: u32::from(g.heads),
        track_size: size,
        device_type: g.image_type,
        serial: *b"000000000001",
    };
    let mut image = CkdImage::create(Cursor::new(Vec::new()), header, 3).unwrap();
    let t = Track {
        cylinder: 0,
        head: 1,
        records: track(),
    };
    image
        .write_track(0, 1, &t.to_bytes(size as usize).unwrap())
        .unwrap();
    Dasd::new(image, g, 1).unwrap()
}

/// Search ID Equal for R0 and for R1, and Search Key Equal for "K1".
const ID_R0: [u8; 8] = [0x31, 0, 0x10, 0x10, CC, 0, 0, 5];
const ID_R1: [u8; 8] = [0x31, 0, 0x10, 0x18, CC, 0, 0, 5];
const KEY_K1: [u8; 8] = [0x29, 0, 0x10, 0x20, CC, 0, 0, 2];

/// Write Data of R0's 8 bytes, as PRESERVE writes it.
const R0_DATA: &[u8] = b"PRESERVE";
/// Write Data of R1's 10 bytes.
const R1_DATA: &[u8] = b"abcdefghij";
/// Write Key and Data of R1's key and data.
const R1_KEY_AND_DATA: &[u8] = b"K90123456789";
/// The count and data of a new R1 and a new R2.
const NEW_R1: [u8; 11] = [0, 0, 0, 1, 1, 0, 0, 3, b'N', b'E', b'W'];
const NEW_R2: [u8; 11] = [0, 0, 0, 1, 2, 0, 0, 3, b'N', b'E', b'W'];

fn write_data_r0(flags: u8) -> [u8; 8] {
    ccw(0x05, 0x1100, flags, 8)
}
fn write_data_r1(flags: u8) -> [u8; 8] {
    ccw(0x05, 0x1200, flags, 10)
}
fn write_key_and_data_r1(flags: u8) -> [u8; 8] {
    ccw(0x0D, 0x1300, flags, 12)
}
fn write_ckd_r1() -> [u8; 8] {
    ccw(0x1D, 0x1400, 0, 11)
}
fn write_ckd_r2() -> [u8; 8] {
    ccw(0x1D, 0x1500, 0, 11)
}

/// Seek to (0, 1), `search` and a TIC back to it, then `ccws`, the first
/// of them at X'118'.
fn after(d: &mut Drive, search: [u8; 8], ccws: &[[u8; 8]]) -> Start {
    let mut program = vec![ccw(0x07, 0x1000, CC, 6), search, ccw(0x08, 0x108, 0, 0)];
    program.extend_from_slice(ccws);
    let (s, _) = run(
        d,
        &program,
        &[
            (0x1000, &seek_arg(0, 1)),
            (0x1010, &[0, 0, 0, 1, 0]),
            (0x1018, &[0, 0, 0, 1, 1]),
            (0x1020, b"K1"),
            (0x1100, R0_DATA),
            (0x1200, R1_DATA),
            (0x1300, R1_KEY_AND_DATA),
            (0x1400, &NEW_R1),
            (0x1500, &NEW_R2),
        ],
    );
    s
}

/// The records of track (0, 1) now.
fn records(d: &mut Drive) -> Vec<Record> {
    d.track().unwrap().records.clone()
}

/// The sense of a command rejected for its sequence: command reject and
/// format 0, message 2; on the 2314 invalid sequence, byte 1 bit 3
/// ([3599] pp. 24-27).
fn invalid_sequence(name: &str, g: Geometry, d: &mut Drive) {
    let s = sense(d);
    let expected = if g.control == StorageControl::S2314 {
        (COMMAND_REJECT, 0x10, 0)
    } else {
        (COMMAND_REJECT, 0, message::INVALID_SEQUENCE)
    };
    assert_eq!((s[0], s[1], s[7]), expected, "{name}: sense {s:02X?}");
}

/// ICKDSF's PRESERVE: Search ID Equal R0, Write Data of R0, Write CKD of
/// R1, the track's records replaced by the new R1.
#[test]
fn write_data_after_search_id_then_write_ckd() {
    for (name, g, permitted) in drives() {
        let mut d = drive_of(g);
        let s = after(&mut d, ID_R0, &[write_data_r0(CC), write_ckd_r1()]);
        let mut written = vec![record(0, &[], R0_DATA)];
        if permitted {
            assert_eq!(csw(s), (0x128, END, 0), "{name}");
            written.push(record(1, &[], b"NEW"));
        } else {
            assert_eq!(csw(s), (0x128, UC, 0), "{name}");
            invalid_sequence(name, g, &mut d);
            written.extend_from_slice(&track()[1..]);
        }
        assert_eq!(records(&mut d), written, "{name}");
    }
}

/// Search ID Equal R1, Write Key and Data of R1, Write CKD of R2.
#[test]
fn write_key_and_data_after_search_id_then_write_ckd() {
    for (name, g, permitted) in drives() {
        let mut d = drive_of(g);
        let s = after(&mut d, ID_R1, &[write_key_and_data_r1(CC), write_ckd_r2()]);
        let mut written = vec![r0(), record(1, b"K9", b"0123456789")];
        if permitted {
            assert_eq!(csw(s), (0x128, END, 0), "{name}");
            written.push(record(2, &[], b"NEW"));
        } else {
            assert_eq!(csw(s), (0x128, UC, 0), "{name}");
            invalid_sequence(name, g, &mut d);
            written.push(record(2, &[], b"XYZ"));
        }
        assert_eq!(records(&mut d), written, "{name}");
    }
}

/// Search Key Equal "K1", Write Data of R1, Write CKD of R2.
#[test]
fn write_data_after_search_key_then_write_ckd() {
    for (name, g, permitted) in drives() {
        let mut d = drive_of(g);
        let s = after(&mut d, KEY_K1, &[write_data_r1(CC), write_ckd_r2()]);
        let mut written = vec![r0(), record(1, b"K1", R1_DATA)];
        if permitted {
            assert_eq!(csw(s), (0x128, END, 0), "{name}");
            written.push(record(2, &[], b"NEW"));
        } else {
            assert_eq!(csw(s), (0x128, UC, 0), "{name}");
            invalid_sequence(name, g, &mut d);
            written.push(record(2, &[], b"XYZ"));
        }
        assert_eq!(records(&mut d), written, "{name}");
    }
}

/// What the Notes do not name stays rejected on every drive: a second
/// update write, and Write Key and Data after Search Key Equal; each after
/// the update write has written R1.
#[test]
fn what_the_notes_do_not_name() {
    for (name, g, _) in drives() {
        for (case, search, second, key) in [
            ("Write Data, Write Data", ID_R1, write_data_r1(0), b"K1"),
            (
                "Write Data, Write Key and Data",
                ID_R1,
                write_key_and_data_r1(0),
                b"K1",
            ),
            (
                "Write Key and Data, Write Key and Data",
                ID_R1,
                write_key_and_data_r1(0),
                b"K9",
            ),
        ] {
            let mut d = drive_of(g);
            let first = if key == b"K9" {
                write_key_and_data_r1(CC)
            } else {
                write_data_r1(CC)
            };
            let s = after(&mut d, search, &[first, second]);
            assert_eq!(csw(s), (0x128, UC, 0), "{name}: {case}");
            invalid_sequence(&format!("{name}: {case}"), g, &mut d);
            let data: &[u8] = if key == b"K9" { b"0123456789" } else { R1_DATA };
            let written = vec![r0(), record(1, key, data), record(2, &[], b"XYZ")];
            assert_eq!(records(&mut d), written, "{name}: {case}");
        }
        // Write Key and Data after Search Key Equal, as before.
        let mut d = drive_of(g);
        let s = after(&mut d, KEY_K1, &[write_key_and_data_r1(0)]);
        assert_eq!(csw(s), (0x120, UC, 0), "{name}");
        invalid_sequence(name, g, &mut d);
        assert_eq!(records(&mut d), track(), "{name}");
    }
}

/// Erase after an update write, as Write CKD: on the 3375 and the 3380 on
/// the 3880 ([3880] p. 4-78, Note) and on the 3990 ([3990] 4.9.7, Note) R1
/// written and R2 erased; elsewhere rejected, R1 written and R2 kept.
#[test]
fn erase_after_an_update_write() {
    let erase = ccw(0x11, 0x1500, 0, 8);
    for (name, g, permitted) in drives() {
        for (case, search, first, key, data) in [
            (
                "Search ID, Write Data",
                ID_R1,
                write_data_r1(CC),
                b"K1",
                R1_DATA,
            ),
            (
                "Search ID, Write Key and Data",
                ID_R1,
                write_key_and_data_r1(CC),
                b"K9",
                b"0123456789",
            ),
            (
                "Search Key, Write Data",
                KEY_K1,
                write_data_r1(CC),
                b"K1",
                R1_DATA,
            ),
        ] {
            let mut d = drive_of(g);
            let s = after(&mut d, search, &[first, erase]);
            let mut written = vec![r0(), record(1, key, data)];
            if permitted {
                assert_eq!(csw(s), (0x128, END, 0), "{name}: {case}");
            } else {
                assert_eq!(csw(s), (0x128, UC, 0), "{name}: {case}");
                invalid_sequence(&format!("{name}: {case}"), g, &mut d);
                written.push(record(2, &[], b"XYZ"));
            }
            assert_eq!(records(&mut d), written, "{name}: {case}");
        }
    }
}
