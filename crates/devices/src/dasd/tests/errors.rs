//! Errors of the medium (D199 Q4, Q5, Q7): each kind of fault in each area
//! on each storage control, the status, the sense bytes against the pages,
//! the data with the pattern, p. 6-6's example, the file mask's retry
//! inhibits and PCI fetch, Read Multiple Count, Key and Data, record
//! overflow, a fault on a defective track whose alternate the storage
//! control reaches, and the 3990's Locate Record and Read Track.

use super::eckd::{dx, lr};
use super::*;
use crate::dasd::errors::{CORRECTABLE, PERMANENT_ERROR};
use crate::dasd::faults::{self, Order};

const UC: u8 = unit::UNIT_CHECK;

/// The track size of a drive of `g`.
fn track_of(g: Geometry) -> u32 {
    match g.image_type {
        0x14 => 7_680,
        0x30 => 13_312,
        0x40 => 8_704,
        0x50 => 19_456,
        0x75 => 35_840,
        _ => 47_616,
    }
}

fn record(c: u16, h: u16, r: u8, key: &[u8], data: &[u8]) -> Record {
    Record {
        overflow: false,
        cylinder: c,
        head: h,
        record: r,
        key: key.to_vec(),
        data: data.to_vec(),
    }
}

/// R1 of track (0, 1): key "K1", data "ABCDEFGHIJ" (p. 6-6's lengths).
const KEY: &[u8] = b"K1";
const DATA: &[u8] = b"ABCDEFGHIJ";

/// Track (0, 1): R1 (KEY, DATA) and R2 (no key, "XYZ").
fn first_track() -> Track {
    Track {
        cylinder: 0,
        head: 1,
        records: vec![
            record(0, 1, 0, &[], &[0; 8]),
            record(0, 1, 1, KEY, DATA),
            record(0, 1, 2, &[], b"XYZ"),
        ],
    }
}

/// A drive of `g`, three cylinders, with `tracks`.
fn drive_with(g: Geometry, tracks: &[Track]) -> Drive {
    let size = track_of(g);
    let header = Header {
        heads: u32::from(g.heads),
        track_size: size,
        device_type: g.image_type,
        serial: *b"000000000001",
    };
    let mut image = CkdImage::create(Cursor::new(Vec::new()), header, 3).unwrap();
    for t in tracks {
        let bytes = t.to_bytes(size as usize).unwrap();
        image.write_track(t.cylinder, t.head, &bytes).unwrap();
    }
    Dasd::new(image, g, 1).unwrap()
}

/// A drive of `g` with [`first_track`].
fn drive_of(g: Geometry) -> Drive {
    drive_with(g, &[first_track()])
}

/// Sets a fault as `fault <device> ...` does.
fn fault(d: &Drive, order: &str) {
    let words: Vec<&str> = order.split_whitespace().collect();
    match faults::parse(&words) {
        Ok(Order::Set(f)) => {
            d.faults().unwrap().set(f).unwrap();
        }
        other => panic!("{order}: {other:?}"),
    }
}

/// Seek to (0, 1), with a Set File Mask of `mask` if given, Search ID
/// Equal for R`r` and a TIC back to it, then `ccws`: the first of them at
/// X'118' without a mask, X'120' with one.
fn on_record(d: &mut Drive, mask: Option<u8>, r: u8, ccws: &[[u8; 8]]) -> (Start, MainStorage) {
    let mut program = vec![ccw(0x07, 0x1000, CC, 6)];
    if mask.is_some() {
        program.push(ccw(0x1F, 0x1010, CC, 1));
    }
    let search = 0x100 + 8 * program.len() as u32;
    program.push(ccw(0x31, 0x1008, CC, 5));
    program.push(ccw(0x08, search, 0, 0));
    program.extend_from_slice(ccws);
    run(
        d,
        &program,
        &[
            (0x1000, &seek_arg(0, 1)),
            (0x1008, &[0, 0, 0, 1, r]),
            (0x1010, &[mask.unwrap_or(0)]),
        ],
    )
}

/// The storage controls with a three-byte pattern that orient the
/// program after a correctable data check (Q6 (b)), and the 3340 on the
/// 3830, which does not.
fn three_bytes() -> Vec<(&'static str, Geometry, bool)> {
    vec![
        ("3330 on the 3830", IBM_3330, true),
        ("3330 on the 3880", on_3880(IBM_3330), true),
        ("3350", IBM_3350, true),
        ("3340 on the 3880", on_3880(IBM_3340_35), true),
        ("3340 on the 3830", IBM_3340_35, false),
    ]
}

/// p. 6-6's example as written: Read Key and Data, key length 2, data
/// length 10, a three-byte pattern at the data area's fourth byte; the
/// chain reads the key, TICs to a CCW that skips four bytes and one that
/// takes one byte with SLI. Restart displacement 12, error displacement 7,
/// the pattern in bytes 20-22; the CSW's CCW address 8 past CCW 1, its
/// count CCW 1's; the byte stored at C has the pattern's bits inverted.
/// The 3340 on the 3830 has no command retry: the ordinary ending.
#[test]
fn the_example_of_p_6_6() {
    for (name, g, orients) in three_bytes() {
        let mut d = drive_of(g);
        fault(&d, "0 1 1 data correctable at 3 pattern 03E080");
        let (s, mem) = on_record(
            &mut d,
            None,
            1,
            &[
                ccw(0x0E, 0x2000, Ccw::CD, 2),
                ccw(0x08, 0x128, 0, 0),
                ccw(0x00, 0x2100, Ccw::CD | Ccw::SKIP, 4),
                ccw(0x00, 0x2200, SLI, 1),
            ],
        );
        let expected = if orients { 0x120 } else { 0x138 };
        assert_eq!(csw(s), (expected, END | UC, 0), "{name}");
        assert_eq!(bytes(&mem, 0x2000, 2), KEY, "{name}");
        assert_eq!(bytes(&mem, 0x2100, 4), [0; 4], "{name}: skipped");
        assert_eq!(bytes(&mem, 0x2200, 1), [b'E' ^ 0xE0], "{name}");
        let sector = d.sector(1);
        let s = sense(&mut d);
        assert_eq!(
            (s[0], s[1], s[2] & CORRECTABLE, s[7]),
            (DATA_CHECK, 0, CORRECTABLE, 0x53),
            "{name}"
        );
        assert_eq!(&s[8..14], &[0, 0, 0, 1, 1, sector], "{name}");
        assert_eq!(&s[15..20], &[0, 0, 12, 0, 7], "{name}");
        assert_eq!(&s[20..24], &[0x03, 0xE0, 0x80, 0], "{name}");
    }
}

/// A permanent fault in a data area on each storage control: the data
/// transferred as recorded, channel end, device end and unit check at the
/// ordinary CSW, format 4 message 3; permanent error where the storage
/// control retried in vain (the 3830 with the 3330, the 3880), not on the
/// 3990, the 3340 on the 3830 or the 2314, whose six bytes have data check
/// alone.
#[test]
fn a_permanent_data_check() {
    for (name, g, permanent) in [
        ("3330 on the 3830", IBM_3330, true),
        ("3330 on the 3880", on_3880(IBM_3330), true),
        ("3340 on the 3830", IBM_3340_35, false),
        ("3340 on the 3880", on_3880(IBM_3340_35), true),
        ("3350", IBM_3350, true),
        ("3375", IBM_3375, true),
        ("3380 on the 3880", IBM_3380, true),
        ("3380 on the 3990", on_3990(IBM_3380), false),
        ("2314", IBM_2314, false),
    ] {
        let mut d = drive_of(g);
        fault(&d, "0 1 1 data permanent");
        let (s, mem) = on_record(&mut d, None, 1, &[ccw(0x06, 0x2000, 0, 10)]);
        assert_eq!(csw(s), (0x120, END | UC, 0), "{name}");
        assert_eq!(bytes(&mem, 0x2000, 10), DATA, "{name}");
        let s = sense(&mut d);
        let byte1 = if permanent { PERMANENT_ERROR } else { 0 };
        assert_eq!((s[0], s[1]), (DATA_CHECK, byte1), "{name}");
        if g.control == StorageControl::S2314 {
            assert_eq!(&s[6..], &[0; 18], "{name}: six bytes");
            continue;
        }
        assert_eq!(s[7], 0x43, "{name}");
        assert_eq!(&s[8..13], &[0, 0, 0, 1, 1], "{name}");
        assert_eq!(
            (s[15], &s[17..20]),
            (0, &[0; 3][..]),
            "{name}: no correction data"
        );
        // The drive in byte 16 on the 3330 (Fig. 30; p. 8-18).
        assert_eq!(s[16] != 0, g.image_type == 0x30, "{name}");
    }
}

/// A count area in error ends a search with the data check, not with no
/// record found: Search ID Equal for R2 reads R1's count on the way. On
/// the 2314 the count area check (byte 1 bit 0) with data check.
#[test]
fn a_count_area_in_error_ends_a_search() {
    for (name, g, byte1) in [
        ("3330", IBM_3330, PERMANENT_ERROR),
        ("3380 on the 3990", on_3990(IBM_3380), 0),
        ("2314", IBM_2314, PERMANENT_ERROR),
    ] {
        let mut d = drive_of(g);
        fault(&d, "0 1 1 count permanent");
        let (s, _) = on_record(&mut d, None, 2, &[ccw(0x06, 0x2000, 0, 3)]);
        assert_eq!(csw(s), (0x110, END | UC, 0), "{name}");
        let s = sense(&mut d);
        assert_eq!((s[0], s[1]), (DATA_CHECK, byte1), "{name}");
        if g.control != StorageControl::S2314 {
            assert_eq!((s[7], &s[8..13]), (0x41, &[0, 0, 0, 1, 1][..]), "{name}");
        }
        // Read Count transfers the count as recorded, then ends.
        let (s, mem) = run(
            &mut d,
            &[ccw(0x07, 0x1000, CC, 6), ccw(0x12, 0x2000, 0, 8)],
            &[(0x1000, &seek_arg(0, 1))],
        );
        assert_eq!(csw(s), (0x110, END | UC, 0), "{name}");
        assert_eq!(bytes(&mem, 0x2000, 8), [0, 0, 0, 1, 1, 2, 0, 10], "{name}");
    }
    // Read Count passes R0's count on its way to R1's.
    let mut d = drive_of(IBM_3330);
    fault(&d, "0 1 0 count permanent");
    let (s, _) = run(
        &mut d,
        &[ccw(0x07, 0x1000, CC, 6), ccw(0x12, 0x2000, 0, 8)],
        &[(0x1000, &seek_arg(0, 1))],
    );
    assert_eq!(csw(s).1, END | UC);
    assert_eq!(&sense(&mut d)[7..13], &[0x41, 0, 0, 0, 1, 0]);
}

/// A permanent fault in the home address: Read Home Address transfers it
/// and ends, format 4 message 0, bytes 8-11 the home address and byte 12
/// zero; Search Home Address ends with the data check.
#[test]
fn a_home_address_in_error() {
    let mut d = drive_of(IBM_3380);
    fault(&d, "0 1 ha permanent");
    let (s, mem) = run(
        &mut d,
        &[ccw(0x07, 0x1000, CC, 6), ccw(0x1A, 0x2000, 0, 5)],
        &[(0x1000, &seek_arg(0, 1))],
    );
    assert_eq!(csw(s), (0x110, END | UC, 0));
    assert_eq!(bytes(&mem, 0x2000, 5), [0, 0, 0, 0, 1]);
    let s = sense(&mut d);
    assert_eq!((s[0], s[1], s[7]), (DATA_CHECK, PERMANENT_ERROR, 0x40));
    assert_eq!(&s[8..14], &[0, 0, 0, 1, 0, 0]);
    let (s, _) = run(
        &mut d,
        &[ccw(0x07, 0x1000, CC, 6), ccw(0x39, 0x1008, 0, 4)],
        &[(0x1000, &seek_arg(0, 1)), (0x1008, &[0, 0, 0, 1])],
    );
    assert_eq!(csw(s), (0x110, END | UC, 0));
    assert_eq!(sense(&mut d)[7], 0x40);
    // A key area: format 4 message 2, the key transferred, not the data,
    // so the channel finds the count not exhausted.
    let mut d = drive_of(IBM_3350);
    fault(&d, "0 1 1 key permanent");
    let (s, mem) = on_record(&mut d, None, 1, &[ccw(0x0E, 0x2000, 0, 12)]);
    assert_eq!(csw(s), (0x120, END | UC, channel::INCORRECT_LENGTH));
    assert_eq!(bytes(&mem, 0x2000, 12), [KEY, &[0; 10]].concat());
    assert_eq!(sense(&mut d)[7], 0x42);
    // R2 has no key area: no fault acts there.
    fault(&d, "0 1 2 key permanent");
    let (s, mem) = on_record(&mut d, None, 2, &[ccw(0x0E, 0x2000, 0, 3)]);
    assert_eq!(csw(s), (0x120, END, 0));
    assert_eq!(bytes(&mem, 0x2000, 3), b"XYZ");
}

/// The storage control retries a temporary home address, also where Search
/// Home Address reads it, and the 3380's bit 5 does not inhibit it (Fig.
/// 4-2). A correctable one is corrected unseen on the 3990's A under the
/// diagnostic authorization, as no format 5 message names the home address
/// there (5.3.6); the 3375 reports it under bit 5, message 0, with the
/// home address's five bytes.
#[test]
fn the_home_address_retried() {
    let search = |d: &mut Drive, mask: u8| {
        run(
            d,
            &[
                ccw(0x07, 0x1000, CC, 6),
                ccw(0x1F, 0x1010, CC, 1),
                ccw(0x39, 0x1008, CC, 4),
                ccw(0x08, 0x110, 0, 0),
                ccw(0x12, 0x2000, 0, 8),
            ],
            &[
                (0x1000, &seek_arg(0, 1)),
                (0x1008, &[0, 0, 0, 1]),
                (0x1010, &[mask]),
            ],
        )
        .0
    };
    for (name, g, mask) in [
        ("3350", IBM_3350, 0x00),
        ("3380 under bit 5", IBM_3380, 0x04),
    ] {
        let mut d = drive_of(g);
        fault(&d, "0 1 ha temporary");
        assert_eq!(csw(search(&mut d, mask)), (0x128, END, 0), "{name}");
    }
    let read_ha = |d: &mut Drive, mask: u8| {
        run(
            d,
            &[
                ccw(0x07, 0x1000, CC, 6),
                ccw(0x1F, 0x1010, CC, 1),
                ccw(0x1A, 0x2000, 0, 5),
            ],
            &[(0x1000, &seek_arg(0, 1)), (0x1010, &[mask])],
        )
        .0
    };
    let mut d = drive_of(on_3990(IBM_3380));
    fault(&d, "0 1 ha correctable");
    assert_eq!(csw(read_ha(&mut d, 0x04)), (0x118, END, 0));
    let mut d = drive_of(IBM_3375);
    fault(&d, "0 1 ha correctable at 4 pattern 01");
    assert_eq!(csw(read_ha(&mut d, 0x04)), (0x118, END | UC, 0));
    let s = sense(&mut d);
    assert_eq!(
        (s[0], s[2] & CORRECTABLE, s[7]),
        (DATA_CHECK, CORRECTABLE, 0x50)
    );
    assert_eq!(&s[15..21], &[0, 0, 5, 0, 1, 1]);
}

/// A temporary fault: where the storage control retries, the program sees
/// nothing; where it does not (the 2314, the 3340 on the 3830), the read
/// fails without permanent error and the program's next read succeeds.
#[test]
fn a_temporary_data_check() {
    for (name, g, seen) in [
        ("3330 on the 3830", IBM_3330, false),
        ("3350", IBM_3350, false),
        ("3380 on the 3990", on_3990(IBM_3380), false),
        ("3340 on the 3830", IBM_3340_35, true),
        ("2314", IBM_2314, true),
    ] {
        let mut d = drive_of(g);
        fault(&d, "0 1 1 data temporary");
        for _ in 0..2 {
            let (s, mem) = on_record(&mut d, None, 1, &[ccw(0x06, 0x2000, 0, 10)]);
            assert_eq!(bytes(&mem, 0x2000, 10), DATA, "{name}");
            if seen {
                assert_eq!(csw(s), (0x120, END | UC, 0), "{name}");
                let s = sense(&mut d);
                assert_eq!((s[0], s[1]), (DATA_CHECK, 0), "{name}");
                if g.control != StorageControl::S2314 {
                    assert_eq!(s[7], 0x43, "{name}");
                }
                let (s, _) = on_record(&mut d, None, 1, &[ccw(0x06, 0x2000, 0, 10)]);
                assert_eq!(csw(s), (0x120, END, 0), "{name}: the retry");
            } else {
                assert_eq!(csw(s), (0x120, END, 0), "{name}");
            }
        }
    }
}

/// Search Key and Data, the 2314's, compares the key and the data as the
/// drive reads them: a fault in either ends the search with data check
/// after its area, the argument taken up to there; the 2314 does not
/// retry, so a temporary one is the program's to retry.
#[test]
fn search_key_and_data() {
    let search = |d: &mut Drive| {
        let argument = [KEY, DATA].concat();
        run(
            d,
            &[
                ccw(0x07, 0x1000, CC, 6),
                ccw(0x2D, 0x1008, CC, 12),
                ccw(0x08, 0x108, 0, 0),
                ccw(0x06, 0x2000, SLI, 10),
            ],
            &[(0x1000, &seek_arg(0, 1)), (0x1008, &argument)],
        )
        .0
    };
    // Ended after the key, the channel finds the count not exhausted.
    for (area, length) in [("key", channel::INCORRECT_LENGTH), ("data", 0)] {
        let mut d = drive_of(IBM_2314);
        fault(&d, &format!("0 1 1 {area} temporary"));
        assert_eq!(csw(search(&mut d)), (0x110, END | UC, length), "{area}");
        assert_eq!(&sense(&mut d)[..2], &[DATA_CHECK, 0], "{area}");
        assert_eq!(csw(search(&mut d)), (0x120, END, 0), "{area}: the retry");
    }
}

/// PCI fetch mode (file mask bit 7): a data check the storage control
/// retried ends with unit check, data check and correctable, X'53', the
/// displacements and the pattern zero, the data right ([3880] pp. 9-21,
/// 12-27; [3990] 5.3.6). Not on the 3340, where bit 7 does not apply.
#[test]
fn pci_fetch_mode() {
    for (name, g, seen) in [
        ("3330", IBM_3330, true),
        ("3350", IBM_3350, true),
        ("3380 on the 3990", on_3990(IBM_3380), true),
        ("3340 on the 3880", on_3880(IBM_3340_35), false),
    ] {
        let mut d = drive_of(g);
        fault(&d, "0 1 1 data temporary");
        // The retry read the area again: the next read fails as the first.
        for _ in 0..2 {
            let (s, mem) = on_record(&mut d, Some(0x01), 1, &[ccw(0x06, 0x2000, 0, 10)]);
            assert_eq!(bytes(&mem, 0x2000, 10), DATA, "{name}");
            if !seen {
                assert_eq!(csw(s), (0x128, END, 0), "{name}");
                continue;
            }
            assert_eq!(csw(s), (0x128, END | UC, 0), "{name}");
            let s = sense(&mut d);
            assert_eq!(
                (s[0], s[1], s[2] & CORRECTABLE, s[7]),
                (DATA_CHECK, 0, CORRECTABLE, 0x53),
                "{name}"
            );
            assert_eq!(&s[15..23], &[0; 8], "{name}");
        }
        // Not a count area: it is no data the program fetched.
        let mut d = drive_of(g);
        fault(&d, "0 1 1 count temporary");
        let (s, _) = on_record(&mut d, Some(0x01), 1, &[ccw(0x06, 0x2000, 0, 10)]);
        assert_eq!(csw(s), (0x128, END, 0), "{name}");
    }
}

/// The file mask inhibits retry: the 3375's bit 5 for every area, so a
/// temporary fault is reported without permanent error, and a correctable
/// one in the count area ends a search with format 5 message 1; without
/// the inhibit the storage control corrects the count unseen. The 3380's
/// bit 5 leaves the home address alone.
#[test]
fn the_file_mask_inhibits_retry() {
    let mut d = drive_of(IBM_3375).with_controller(2);
    fault(&d, "0 1 1 data temporary");
    let (s, _) = on_record(&mut d, Some(0x04), 1, &[ccw(0x06, 0x2000, 0, 10)]);
    assert_eq!(csw(s), (0x128, END | UC, 0));
    let s = sense(&mut d);
    assert_eq!((s[0], s[1], s[7]), (DATA_CHECK, 0, 0x43));
    assert_eq!(s[14], 2);
    let mut d = drive_of(IBM_3375);
    fault(&d, "0 1 1 count correctable at 6 pattern 0102");
    let (s, _) = on_record(&mut d, None, 1, &[ccw(0x06, 0x2000, 0, 10)]);
    assert_eq!(csw(s), (0x120, END, 0), "corrected");
    let (s, _) = on_record(&mut d, Some(0x04), 1, &[ccw(0x06, 0x2000, 0, 10)]);
    assert_eq!(csw(s), (0x118, END | UC, 0));
    let s = sense(&mut d);
    assert_eq!(
        (s[0], s[2] & CORRECTABLE, s[7]),
        (DATA_CHECK, CORRECTABLE, 0x51)
    );
    // The count's eight bytes: the pattern at its sixth and seventh.
    assert_eq!(&s[15..22], &[0, 0, 8, 0, 2, 1, 2]);
    // The 3380: a correctable home address stays unseen under bit 5.
    let mut d = drive_of(IBM_3380);
    fault(&d, "0 1 ha correctable");
    let (s, _) = run(
        &mut d,
        &[
            ccw(0x07, 0x1000, CC, 6),
            ccw(0x1F, 0x1010, CC, 1),
            ccw(0x1A, 0x2000, 0, 5),
        ],
        &[(0x1000, &seek_arg(0, 1)), (0x1010, &[0x04])],
    );
    assert_eq!(csw(s), (0x118, END, 0));
}

/// The storage directors that correct data areas themselves send the
/// corrected data: the 3380 D with feature 3005, the 3990. The 3380 A on
/// the 3880 reports it with the four-byte pattern; the 3990's A, D and E
/// when the diagnostic authorization inhibits retry, at the ordinary CSW.
#[test]
fn the_storage_director_corrects() {
    let model = |id: &str| MODELS_3380.iter().find(|m| m.id == id).unwrap();
    for (name, g) in [
        (
            "3380 D with feature 3005",
            on_3880_3380(model("D"), Attachment3380::Feature3005).unwrap(),
        ),
        ("3380 on the 3990", on_3990(IBM_3380)),
    ] {
        let mut d = drive_of(g);
        fault(&d, "0 1 1 data correctable at 1 pattern 01020304");
        let (s, mem) = on_record(&mut d, None, 1, &[ccw(0x06, 0x2000, 0, 10)]);
        assert_eq!(csw(s), (0x120, END, 0), "{name}");
        assert_eq!(bytes(&mem, 0x2000, 10), DATA, "{name}");
    }
    // The D without feature 3005 reports it, as the A does.
    let mut d = drive_of(on_3880_3380(model("D"), Attachment3380::Extended).unwrap());
    fault(&d, "0 1 1 data correctable at 1 pattern 01020304");
    let (s, _) = on_record(&mut d, None, 1, &[ccw(0x06, 0x2000, 0, 10)]);
    assert_eq!(csw(s), (0x120, END | UC, 0));
    assert_eq!(sense(&mut d)[7], 0x53);
    let mut d = drive_of(IBM_3380);
    fault(&d, "0 1 1 data correctable at 1 pattern 01020304");
    let (s, mem) = on_record(&mut d, None, 1, &[ccw(0x06, 0x2000, 0, 10)]);
    // Oriented: 8 past the read, as the ordinary ending of an unchained CCW.
    assert_eq!(csw(s), (0x120, END | UC, 0));
    let mut read = DATA.to_vec();
    for (b, p) in read[1..5].iter_mut().zip([1, 2, 3, 4]) {
        *b ^= p;
    }
    assert_eq!(bytes(&mem, 0x2000, 10), read);
    let s = sense(&mut d);
    assert_eq!(
        (s[7], &s[15..24]),
        (0x53, &[0, 0, 10, 0, 9, 1, 2, 3, 4][..])
    );
    let mut d = drive_of(on_3990(IBM_3380));
    fault(&d, "0 1 1 data correctable at 1 pattern 01020304");
    let (s, _) = on_record(&mut d, Some(0x04), 1, &[ccw(0x06, 0x2000, 0, 10)]);
    assert_eq!(csw(s), (0x128, END | UC, 0));
    let s = sense(&mut d);
    assert_eq!((s[0], s[1], s[7]), (DATA_CHECK, 0, 0x53));
    assert_eq!(&s[20..24], &[1, 2, 3, 4]);
    // Format 4 on the 3990: the subsystem identifier's low byte in byte 21.
    // Both bytes in 20-21 on the J.
    for (g, high) in [(on_3990(IBM_3380), 0), (IBM_3380_J, 0x12)] {
        let mut d = drive_of(g).with_identity(0x190, 1, 0x1234);
        fault(&d, "0 1 1 data permanent");
        on_record(&mut d, None, 1, &[ccw(0x06, 0x2000, 0, 10)]);
        let s = sense(&mut d);
        assert_eq!((s[7], s[20], s[21]), (0x43, high, 0x34), "{}", g.name);
    }
}

/// The 3880 with feature 3005: mask '11' inhibits retry and correction
/// except during a read (Fig. 4-2), so a search meets them; the J and K
/// correct their data areas. The 3990's J and K correct data areas and
/// identifiers whatever the file mask (5.3.6).
#[test]
fn feature_3005_and_the_j_and_k() {
    let model = |id: &str| MODELS_3380.iter().find(|m| m.id == id).unwrap();
    let with_3005 = |id: &str| on_3880_3380(model(id), Attachment3380::Feature3005).unwrap();
    // A count area: reported to Search ID Equal, retried by Read Count.
    let mut d = drive_of(with_3005("D"));
    fault(&d, "0 1 1 count temporary");
    let (s, _) = on_record(&mut d, Some(0x06), 2, &[]);
    assert_eq!(csw(s), (0x118, END | UC, 0));
    let s = sense(&mut d);
    assert_eq!((s[0], s[1], s[7]), (DATA_CHECK, 0, 0x41));
    // '10' does not inhibit retry on the D: the search retries the count.
    let mut d = drive_of(with_3005("D"));
    fault(&d, "0 1 1 count temporary");
    let (s, _) = on_record(&mut d, Some(0x04), 2, &[ccw(0x06, 0x2000, 0, 3)]);
    assert_eq!(csw(s), (0x128, END, 0));
    let mut d = drive_of(with_3005("D"));
    fault(&d, "0 1 1 count temporary");
    let (s, mem) = run(
        &mut d,
        &[
            ccw(0x07, 0x1000, CC, 6),
            ccw(0x1F, 0x1010, CC, 1),
            ccw(0x12, 0x2000, 0, 8),
        ],
        &[(0x1000, &seek_arg(0, 1)), (0x1010, &[0x06])],
    );
    assert_eq!(csw(s), (0x118, END, 0));
    assert_eq!(bytes(&mem, 0x2000, 8), [0, 0, 0, 1, 1, 2, 0, 10]);
    // A key area: reported to Search Key Equal, retried by Read Key and
    // Data; a correctable data area corrected by the read.
    let mut d = drive_of(with_3005("D"));
    fault(&d, "0 1 1 key temporary");
    fault(&d, "0 1 1 data correctable at 1 pattern 0102");
    let (s, _) = run(
        &mut d,
        &[
            ccw(0x07, 0x1000, CC, 6),
            ccw(0x1F, 0x1010, CC, 1),
            ccw(0x31, 0x1008, CC, 5),
            ccw(0x08, 0x110, 0, 0),
            ccw(0x29, 0x1020, 0, 2),
        ],
        &[
            (0x1000, &seek_arg(0, 1)),
            (0x1008, &[0, 0, 0, 1, 1]),
            (0x1010, &[0x06]),
            (0x1020, KEY),
        ],
    );
    assert_eq!(csw(s), (0x128, END | UC, 0));
    let s = sense(&mut d);
    assert_eq!((s[0], s[1], s[7]), (DATA_CHECK, 0, 0x42));
    let mut d = drive_of(with_3005("D"));
    fault(&d, "0 1 1 key temporary");
    fault(&d, "0 1 1 data correctable at 1 pattern 0102");
    let (s, mem) = on_record(&mut d, Some(0x06), 1, &[ccw(0x0E, 0x2000, 0, 12)]);
    assert_eq!(csw(s), (0x128, END, 0));
    assert_eq!(bytes(&mem, 0x2000, 12), [KEY, DATA].concat());
    // The J corrects.
    let mut d = drive_of(with_3005("J"));
    fault(&d, "0 1 1 data correctable at 1 pattern 0102");
    let (s, mem) = on_record(&mut d, None, 1, &[ccw(0x06, 0x2000, 0, 10)]);
    assert_eq!(csw(s), (0x120, END, 0));
    assert_eq!(bytes(&mem, 0x2000, 10), DATA);
    // The 3990's J under the diagnostic authorization: the data and the
    // count corrected unseen, where the A reports them.
    for (g, seen) in [(IBM_3380_J, false), (on_3990(IBM_3380), true)] {
        let mut d = drive_of(g);
        fault(&d, "0 1 1 data correctable at 1 pattern 0102");
        let (s, _) = on_record(&mut d, Some(0x04), 1, &[ccw(0x06, 0x2000, 0, 10)]);
        assert_eq!(csw(s).1 & UC != 0, seen, "{}", g.name);
        let mut d = drive_of(g);
        fault(&d, "0 1 1 count correctable at 1 pattern 0102");
        let (s, _) = on_record(&mut d, Some(0x04), 1, &[ccw(0x06, 0x2000, 0, 10)]);
        assert_eq!(csw(s).1 & UC != 0, seen, "{}", g.name);
        if seen {
            assert_eq!(sense(&mut d)[7], 0x51);
        }
    }
}

/// `times`: a fault acts its times and is gone; a pattern longer than a
/// short area is cut, and lies in it.
#[test]
fn a_fault_acts_its_times() {
    let mut d = drive_of(IBM_3330);
    fault(&d, "0 1 2 data correctable times 1 at 9 pattern 010203");
    let (s, mem) = on_record(&mut d, None, 2, &[ccw(0x06, 0x2000, 0, 3)]);
    assert_eq!(csw(s), (0x120, END | UC, 0));
    assert_eq!(bytes(&mem, 0x2000, 3), [b'X' ^ 1, b'Y' ^ 2, b'Z' ^ 3]);
    let s = sense(&mut d);
    assert_eq!(&s[15..23], &[0, 0, 3, 0, 3, 1, 2, 3]);
    assert!(d.faults().unwrap().list().is_empty());
    let (s, mem) = on_record(&mut d, None, 2, &[ccw(0x06, 0x2000, 0, 3)]);
    assert_eq!(csw(s), (0x120, END, 0));
    assert_eq!(bytes(&mem, 0x2000, 3), b"XYZ");
    // The 3380's four bytes on an area of three: cut to three.
    let mut d = drive_of(IBM_3380);
    fault(&d, "0 1 2 data correctable pattern 01020304");
    let (s, mem) = on_record(&mut d, None, 2, &[ccw(0x06, 0x2000, 0, 3)]);
    assert_eq!(csw(s), (0x120, END | UC, 0));
    assert_eq!(bytes(&mem, 0x2000, 3), [b'X' ^ 1, b'Y' ^ 2, b'Z' ^ 3]);
    let s = sense(&mut d);
    assert_eq!(&s[15..24], &[0, 0, 3, 0, 3, 1, 2, 3, 0]);
}

/// A fault by the record's ID (D225): on a track whose records are
/// numbered as CP numbers its spool pages, the record of that ID and no
/// other, whatever its place; each record of that number on the track;
/// the record where a format write moved it; and on its own track only,
/// not on an overflow record's later segments, as a fault by place.
#[test]
fn a_fault_by_the_record_s_id() {
    let read = [ccw(0x06, 0x2000, 0, 2)];
    // CP's order: R1 X'15', R2 X'95', R3 X'16'.
    let cp = Track {
        cylinder: 0,
        head: 1,
        records: vec![
            record(0, 1, 0, &[], &[0; 8]),
            record(0, 1, 0x15, &[], b"P1"),
            record(0, 1, 0x95, &[], b"S1"),
            record(0, 1, 0x16, &[], b"P2"),
        ],
    };
    let mut d = drive_with(IBM_3350, &[cp]);
    fault(&d, "0 1 id 95 data permanent");
    let (s, mem) = on_record(&mut d, None, 0x95, &read);
    assert_eq!(csw(s), (0x120, END | UC, 0));
    assert_eq!(bytes(&mem, 0x2000, 2), b"S1");
    let b = sense(&mut d);
    assert_eq!((b[0], b[7]), (DATA_CHECK, 0x43));
    assert_eq!(&b[8..13], &[0, 0, 0, 1, 0x95]);
    for r in [0x15, 0x16] {
        let (s, _) = on_record(&mut d, None, r, &read);
        assert_eq!(csw(s), (0x120, END, 0), "R {r:02X}");
    }
    // By place, 2 is that record, and 1 the record X'15'.
    d.faults().unwrap().clear(None);
    fault(&d, "0 1 1 data permanent");
    let (s, _) = on_record(&mut d, None, 0x95, &read);
    assert_eq!(csw(s), (0x120, END, 0));
    let (s, _) = on_record(&mut d, None, 0x15, &read);
    assert_eq!(csw(s), (0x120, END | UC, 0));

    // Two records of one number: each. Read R0, then the first record's
    // data; or Read R0, two counts and the second record's data.
    let twice = Track {
        cylinder: 0,
        head: 1,
        records: vec![
            record(0, 1, 0, &[], &[0; 8]),
            record(0, 1, 5, &[], b"ONE"),
            record(0, 1, 5, &[], b"TWO"),
        ],
    };
    let first = |d: &mut Drive| {
        run(
            d,
            &[
                ccw(0x07, 0x1000, CC, 6),
                ccw(0x16, 0x2000, CC | SLI, 8),
                ccw(0x06, 0x2100, 0, 3),
            ],
            &[(0x1000, &seek_arg(0, 1))],
        )
    };
    let second = |d: &mut Drive| {
        run(
            d,
            &[
                ccw(0x07, 0x1000, CC, 6),
                ccw(0x16, 0x2000, CC | SLI, 8),
                ccw(0x12, 0x2010, CC, 8),
                ccw(0x12, 0x2018, CC, 8),
                ccw(0x06, 0x2100, 0, 3),
            ],
            &[(0x1000, &seek_arg(0, 1))],
        )
    };
    let mut d = drive_with(IBM_3350, &[twice]);
    fault(&d, "0 1 1 data permanent");
    let (s, mem) = first(&mut d);
    assert_eq!(
        (csw(s), bytes(&mem, 0x2100, 3)),
        ((0x118, END | UC, 0), b"ONE".to_vec())
    );
    let (s, mem) = second(&mut d);
    assert_eq!(
        (csw(s), bytes(&mem, 0x2100, 3)),
        ((0x128, END, 0), b"TWO".to_vec())
    );
    d.faults().unwrap().clear(None);
    fault(&d, "0 1 id 5 data permanent");
    let (s, _) = first(&mut d);
    assert_eq!(csw(s), (0x118, END | UC, 0));
    let (s, mem) = second(&mut d);
    assert_eq!(
        (csw(s), bytes(&mem, 0x2100, 3)),
        ((0x128, END | UC, 0), b"TWO".to_vec())
    );
    let b = sense(&mut d);
    assert_eq!(&b[8..13], &[0, 0, 0, 1, 5]);

    // A format write after R0 moves the record X'95' to place 1: the fault
    // by ID goes with it.
    let mut d = drive_with(
        IBM_3350,
        &[Track {
            cylinder: 0,
            head: 1,
            records: vec![
                record(0, 1, 0, &[], &[0; 8]),
                record(0, 1, 0x15, &[], b"P1"),
                record(0, 1, 0x95, &[], b"S1"),
            ],
        }],
    );
    fault(&d, "0 1 id 95 data permanent");
    let (s, _) = run(
        &mut d,
        &[
            ccw(0x07, 0x1000, CC, 6),
            ccw(0x31, 0x1008, CC, 5),
            ccw(0x08, 0x108, 0, 0),
            ccw(0x1D, 0x4000, 0, 10),
        ],
        &[
            (0x1000, &seek_arg(0, 1)),
            (0x1008, &[0, 0, 0, 1, 0]),
            (0x4000, &[0, 0, 0, 1, 0x95, 0, 0, 2, b'S', b'2']),
        ],
    );
    assert_eq!(csw(s), (0x120, END, 0));
    let (s, mem) = run(
        &mut d,
        &[
            ccw(0x07, 0x1000, CC, 6),
            ccw(0x16, 0x2000, CC | SLI, 8),
            ccw(0x06, 0x2100, 0, 2),
        ],
        &[(0x1000, &seek_arg(0, 1))],
    );
    assert_eq!(
        (csw(s), bytes(&mem, 0x2100, 2)),
        ((0x118, END | UC, 0), b"S2".to_vec())
    );
    let listed: Vec<String> = d
        .faults()
        .unwrap()
        .list()
        .iter()
        .map(ToString::to_string)
        .collect();
    assert_eq!(listed, ["0 1 id 95 data permanent"]);

    // Record overflow: R1 of (0, 1) continued in R1 of (0, 2), whose count
    // has the record's ID too. A temporary fault by ID on (0, 1) is
    // retried in the first segment and does not follow the record to the
    // next track; one on (0, 2) acts in the second segment.
    let segments = || {
        let mut first = first_track();
        first.records[1].overflow = true;
        let second = Track {
            cylinder: 0,
            head: 2,
            records: vec![record(0, 2, 0, &[], &[0; 8]), record(0, 1, 1, &[], b"TAIL")],
        };
        drive_with(on_3880(IBM_3330), &[first, second])
    };
    let read = [ccw(0x06, 0x2000, SLI, 100)];
    let mut d = segments();
    fault(&d, "0 1 id 1 data temporary");
    let (s, mem) = on_record(&mut d, None, 1, &read);
    assert_eq!(csw(s), (0x120, END, 0));
    assert_eq!(bytes(&mem, 0x2000, 14), [DATA, b"TAIL"].concat());
    let mut d = segments();
    fault(&d, "0 2 id 1 data temporary");
    let (s, _) = on_record(&mut d, None, 1, &read);
    assert_eq!(csw(s), (0x120, END | UC, 0));
    let b = sense(&mut d);
    assert_eq!((b[0], b[1], b[7]), (DATA_CHECK, OPERATION_INCOMPLETE, 0x43));
}

/// Read Multiple Count, Key and Data retries the first record only: a
/// temporary fault in the second is reported without permanent error, on
/// the 3880's 3380 in format 5 with correctable (pp. 12-27, 12-28); in
/// the first it is retried unseen.
#[test]
fn read_multiple_retries_the_first_record() {
    for (name, g, byte2, byte7) in [
        ("3350", IBM_3350, 0, 0x43),
        ("3380 on the 3880", IBM_3380, CORRECTABLE, 0x53),
        ("3380 on the 3990", on_3990(IBM_3380), 0, 0x43),
    ] {
        let read = || vec![ccw(0x07, 0x1000, CC, 6), ccw(0x5E, 0x2000, SLI, 100)];
        let mut d = drive_of(g);
        fault(&d, "0 1 1 data temporary");
        let (s, _) = run(&mut d, &read(), &[(0x1000, &seek_arg(0, 1))]);
        assert_eq!(csw(s), (0x110, END, 0), "{name}");
        let mut d = drive_of(g);
        fault(&d, "0 1 2 data temporary");
        let (s, mem) = run(&mut d, &read(), &[(0x1000, &seek_arg(0, 1))]);
        assert_eq!(csw(s), (0x110, END | UC, 0), "{name}");
        // R1's count, key and data, R2's count and data.
        assert_eq!(bytes(&mem, 0x2000 + 20 + 8, 3), b"XYZ", "{name}");
        let s = sense(&mut d);
        assert_eq!(
            (s[0], s[1], s[2] & CORRECTABLE, s[7]),
            (DATA_CHECK, 0, byte2, byte7),
            "{name}"
        );
        assert_eq!(&s[8..13], &[0, 0, 0, 1, 2], "{name}");
    }
}

/// Record overflow: a correctable data check in a segment other than the
/// last sets operation incomplete and the restart command, and the
/// command ends oriented; an uncorrectable one in a later segment is not
/// retried: operation incomplete, format 4 without permanent error, the
/// ordinary CSW. On the 2314 a data check in a segment other than the
/// last sets overflow incomplete.
#[test]
fn record_overflow() {
    // R1 of (0, 1) an overflow segment, continued in R1 of (0, 2).
    let segments = |g: Geometry| {
        let mut first = first_track();
        first.records[1].overflow = true;
        let second = Track {
            cylinder: 0,
            head: 2,
            records: vec![record(0, 2, 0, &[], &[0; 8]), record(0, 1, 1, &[], b"TAIL")],
        };
        drive_with(g, &[first, second])
    };
    let read = [ccw(0x06, 0x2000, SLI, 100)];
    // The first segment of two, correctable: oriented, restart Read Data.
    let mut d = segments(IBM_3330);
    fault(&d, "0 1 1 data correctable at 2");
    let (s, mem) = on_record(&mut d, None, 1, &read);
    assert_eq!(csw(s), (0x120, END | UC, 0));
    assert_eq!(bytes(&mem, 0x2000, 3), [b'A', b'B', b'C' ^ 0x80]);
    let s = sense(&mut d);
    assert_eq!((s[1], s[3], s[7]), (OPERATION_INCOMPLETE, 0x06, 0x53));
    assert_eq!(&s[15..20], &[0, 0, 10, 0, 8]);
    // The second segment, permanent: not retried.
    let mut d = segments(on_3880(IBM_3330));
    fault(&d, "0 2 1 data permanent");
    let (s, mem) = on_record(&mut d, None, 1, &read);
    assert_eq!(csw(s), (0x120, END | UC, 0));
    assert_eq!(bytes(&mem, 0x2000, 14), [DATA, b"TAIL"].concat());
    let s = sense(&mut d);
    assert_eq!(
        (s[0], s[1], s[3], s[7]),
        (DATA_CHECK, OPERATION_INCOMPLETE, 0x06, 0x43)
    );
    // The segment's count, as recorded.
    assert_eq!(&s[8..13], &[0, 0, 0, 1, 1]);
    // A temporary fault in the second segment is reported as well; the
    // 3830's bytes 8-11 are the track the heads are on.
    let mut d = segments(IBM_3330);
    fault(&d, "0 2 1 data temporary");
    let (s, _) = on_record(&mut d, None, 1, &read);
    assert_eq!(csw(s), (0x120, END | UC, 0));
    let s = sense(&mut d);
    assert_eq!(
        (s[1], &s[8..13]),
        (OPERATION_INCOMPLETE, &[0, 0, 0, 2, 1][..])
    );
    // The counts the drive passes on the next track belong to the second
    // segment: not retried.
    let mut d = segments(IBM_3330);
    fault(&d, "0 2 1 count temporary");
    let (s, _) = on_record(&mut d, None, 1, &read);
    assert_eq!(csw(s), (0x120, END | UC, 0));
    let s = sense(&mut d);
    assert_eq!((s[1], s[7]), (OPERATION_INCOMPLETE, 0x41));
    // The 2314: overflow incomplete for the first segment's data area, the
    // restart command in byte 5.
    let mut d = segments(IBM_2314);
    fault(&d, "0 1 1 data permanent");
    let (s, _) = on_record(&mut d, None, 1, &read);
    assert_eq!(csw(s), (0x120, END | UC, 0));
    let s = sense(&mut d);
    assert_eq!((s[0], s[1], s[5]), (DATA_CHECK, OPERATION_INCOMPLETE, 0x06));
}

/// A fault on a defective track does not act where the storage control
/// reaches the alternate instead (Q2 (a)); one on the alternate does.
#[test]
fn a_fault_on_a_defective_track_with_its_alternate() {
    let g = Geometry {
        cylinders: 3,
        normal: 3,
        alternates: 1,
        ..IBM_3350
    };
    // (0, 1) flagged defective, its R0 pointing to (2, 1), flagged
    // alternate, whose R0 points back.
    let mut defective = first_track();
    defective.records[0] = record(2, 1, 0, &[], &[0; 8]);
    let alternate = Track {
        cylinder: 2,
        head: 1,
        records: vec![
            record(0, 1, 0, &[], &[0; 8]),
            record(0, 1, 1, KEY, b"ALTERNATE!"),
        ],
    };
    let d = drive_with(g, &[defective, alternate]);
    let mut f = medium::Flags::default();
    f.set_track(0, 1, 2);
    f.set_track(2, 1, 1);
    let mut d = d.with_medium(medium::Medium::new(f, None)).unwrap();
    fault(&d, "0 1 1 data permanent");
    let (s, mem) = on_record(&mut d, None, 1, &[ccw(0x06, 0x2000, 0, 10)]);
    assert_eq!(csw(s), (0x120, END, 0));
    assert_eq!(bytes(&mem, 0x2000, 10), b"ALTERNATE!");
    fault(&d, "2 1 1 data permanent");
    let (s, _) = on_record(&mut d, None, 1, &[ccw(0x06, 0x2000, 0, 10)]);
    assert_eq!(csw(s), (0x120, END | UC, 0));
    // The count in bytes 8-12 is the record's, the defective track's.
    assert_eq!(&sense(&mut d)[7..13], &[0x43, 0, 0, 0, 1, 1]);
}

/// In a Locate Record domain on the 3990: the orientation reads the counts
/// on its way to the record (Q5), so a count in error ends the first
/// command after it with format 4 message 1; Read Track transfers each
/// record's areas up to the one in error and ends there, and a correctable
/// data area is corrected unseen.
#[test]
fn in_a_domain_on_the_3990() {
    let g = on_3990(IBM_3380);
    let domain = |op: u8, r: u8, read: [u8; 8]| {
        let program = [ccw(0x63, 0x1000, CC, 16), ccw(0x47, 0x1010, CC, 16), read];
        let extent = dx(0x00, 0xC0, 0, (0, 0), (0, 14));
        let locate = lr(op, 0, 1, (0, 1), r, 0xFF, 0);
        (program, extent, locate)
    };
    // Orient to R1's count, and to R2's, passing R1's.
    let mut d = drive_of(g);
    fault(&d, "0 1 1 count permanent");
    let (program, extent, locate) = domain(0x06, 1, ccw(0x06, 0x2000, 0, 10));
    let (s, _) = run(&mut d, &program, &[(0x1000, &extent), (0x1010, &locate)]);
    assert_eq!(csw(s).1, END | UC);
    assert_eq!(sense(&mut d)[7], 0x41);
    let (program, extent, locate) = domain(0x06, 2, ccw(0x06, 0x2000, 0, 3));
    let (s, _) = run(&mut d, &program, &[(0x1000, &extent), (0x1010, &locate)]);
    // Ended before the read transferred a byte.
    assert_eq!(csw(s), (0x118, END | UC, channel::INCORRECT_LENGTH));
    let s = sense(&mut d);
    assert_eq!((s[0], s[1], s[7]), (DATA_CHECK, 0, 0x41));
    assert_eq!(&s[8..13], &[0, 0, 0, 1, 1]);
    // Home address orientation reads the home address.
    let mut d = drive_of(g);
    fault(&d, "0 1 ha permanent");
    let (program, extent, locate) = domain(0x46, 0, ccw(0x06, 0x2000, 0, 8));
    let (s, _) = run(&mut d, &program, &[(0x1000, &extent), (0x1010, &locate)]);
    assert_eq!(csw(s).1, END | UC);
    assert_eq!(sense(&mut d)[7], 0x40);
    // Read Track from R0: R1 whole, R2's count and data, then the end.
    let mut d = drive_of(g);
    fault(&d, "0 1 2 data permanent");
    let (program, extent, locate) = domain(0x0C, 0, ccw(0xDE, 0x2000, 0, 100));
    let (s, mem) = run(&mut d, &program, &[(0x1000, &extent), (0x1010, &locate)]);
    assert_eq!(csw(s), (0x118, END | UC, channel::INCORRECT_LENGTH));
    let r1 = [&[0, 0, 0, 1, 1, 2, 0, 10][..], KEY, DATA].concat();
    let r2 = [&[0, 0, 0, 1, 2, 0, 0, 3][..], b"XYZ"].concat();
    assert_eq!(bytes(&mem, 0x2000, 31), [r1.clone(), r2].concat());
    let s = sense(&mut d);
    assert_eq!(
        (s[0], s[7], &s[8..13]),
        (DATA_CHECK, 0x43, &[0, 0, 0, 1, 2][..])
    );
    // Corrected by the storage director: the track as recorded.
    let mut d = drive_of(g);
    fault(&d, "0 1 1 data correctable");
    let (program, extent, locate) = domain(0x0C, 0, ccw(0xDE, 0x2000, SLI, 100));
    let (s, mem) = run(&mut d, &program, &[(0x1000, &extent), (0x1010, &locate)]);
    assert_eq!(csw(s), (0x118, END, 0));
    assert_eq!(bytes(&mem, 0x2000, 20), r1);
}

/// The drive looks for faults only while one is set (Q12: one check per
/// command without them).
#[test]
fn the_drive_looks_only_while_a_fault_is_set() {
    let mut d = drive_of(IBM_3350);
    let read = |d: &mut Drive| on_record(d, None, 1, &[ccw(0x06, 0x2000, 0, 10)]);
    read(&mut d);
    assert!(!d.faulty);
    fault(&d, "0 1 1 data permanent times 1");
    read(&mut d);
    assert!(d.faulty);
    read(&mut d);
    assert!(!d.faulty);
}

/// A data check is a unit check like any other (D217 Q1; D199 N5): the
/// 3830's and the 3880's storage director stays with the drive until its
/// Sense, busy and status modifier to the other drive, which is then owed
/// control-unit end; the oriented ending of a correctable data check
/// too. A temporary fault the storage control retried presents nothing,
/// so holds nothing; the 3990 holds nothing ([3990] 2.4).
#[test]
fn a_data_check_holds_the_storage_director() {
    use super::paths::{CU_BUSY, seek};
    use std::sync::Arc;
    for (order, g, holds) in [
        ("0 1 1 data permanent", IBM_3330, true),
        ("0 1 1 data correctable", on_3880(IBM_3330), true),
        ("0 1 1 data temporary", IBM_3350, false),
        ("0 1 1 data permanent", on_3990(IBM_3380), false),
    ] {
        let name = format!("{order} on the {}", g.name);
        let director = Director::new();
        let mut a = drive_of(g).with_director(Arc::clone(&director));
        let mut b = drive_of(g).with_director(director);
        fault(&a, order);
        let (s, _) = on_record(&mut a, None, 1, &[ccw(0x06, 0x2000, 0, 10)]);
        assert_eq!(csw(s).1 & UC != 0, !order.contains("temporary"), "{name}");
        if !holds {
            assert_eq!(seek(&mut b), (0x108, END, 0), "{name}");
            continue;
        }
        assert_eq!(seek(&mut b), CU_BUSY, "{name}");
        sense(&mut a);
        assert_eq!(
            Device::status(&mut b),
            Some(unit::CONTROL_UNIT_END),
            "{name}"
        );
        assert_eq!(seek(&mut b), (0x108, END, 0), "{name}");
    }
}

/// Read and Reset Buffered Log alone: its 24 bytes.
fn buffered_log(d: &mut Drive) -> Vec<u8> {
    let (s, mem) = run(d, &[ccw(0xA4, 0x3000, 0, 24)], &[]);
    assert_eq!(csw(s), (0x108, END, 0));
    bytes(&mem, 0x3000, 24)
}

/// The error counts of format 6 (Q8): a correctable data check counts in
/// bytes 12-13, a data check the storage control retried with success in
/// bytes 14-15, on the 3330 on the 3830 and on the 3880 ([1592] Fig. 32;
/// [3880] pp. 8-22, 8-23); the 3350 has the retried count alone (pp.
/// 9-23, 9-24), the 3380 neither (p. 12-30). A permanent fault, retried
/// in vain, counts in neither. Read and Reset Buffered Log resets them.
#[test]
fn the_error_counts() {
    for (name, g, correctable, retried) in [
        ("3330 on the 3830", IBM_3330, 1, 1),
        ("3330 on the 3880", on_3880(IBM_3330), 1, 1),
        ("3350", IBM_3350, 0, 1),
        ("3380", IBM_3380, 0, 0),
    ] {
        let mut d = drive_of(g);
        buffered_log(&mut d);
        fault(&d, "0 1 1 data correctable times 1");
        fault(&d, "0 1 1 count temporary times 1");
        fault(&d, "0 1 2 data permanent times 1");
        on_record(&mut d, None, 1, &[ccw(0x06, 0x2000, 0, 10)]);
        on_record(&mut d, None, 2, &[ccw(0x06, 0x2000, 0, 3)]);
        assert!(d.faults().unwrap().list().is_empty(), "{name}");
        assert_eq!(
            &buffered_log(&mut d)[12..16],
            &[0, correctable, 0, retried],
            "{name}"
        );
        assert_eq!(&buffered_log(&mut d)[12..16], &[0; 4], "{name}");
    }
}

/// An error count that would pass its two bytes stops at X'FFFF' and owes
/// an offload, as a usage count does (D197 Q1): the next Start I/O meets
/// unit check, the counts in the sense bytes.
#[test]
fn an_error_count_overflows() {
    let mut d = drive_of(IBM_3330);
    buffered_log(&mut d);
    d.usage
        .as_mut()
        .unwrap()
        .add(LOCAL, Counter::Retried, 0xFFFF);
    fault(&d, "0 1 1 data temporary");
    let (s, _) = on_record(&mut d, None, 1, &[ccw(0x06, 0x2000, 0, 10)]);
    assert_eq!(csw(s), (0x120, END, 0));
    match run(&mut d, &[ccw(0x03, 0, 0, 1)], &[]).0 {
        Start::Rejected { unit, channel } => assert_eq!((unit, channel), (UC, 0)),
        other => panic!("{other:?}"),
    }
    let s = sense(&mut d);
    assert_eq!((s[7], &s[12..16]), (0x60, &[0, 0, 0xFF, 0xFF][..]));
    assert_eq!(&buffered_log(&mut d)[12..16], &[0; 4]);
}
