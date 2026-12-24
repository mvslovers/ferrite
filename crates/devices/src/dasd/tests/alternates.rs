//! Defective and alternate tracks (D199 Q2): where the storage control
//! seeks to the alternate itself (Q2 (a)), the seven commands of the
//! addressed track and all others on the alternate, a multitrack command
//! across it, its checks (message B), the format writes on a defective
//! track, and record overflow to a defective track or from an alternate.

use super::*;

const UC: u8 = unit::UNIT_CHECK;

/// The track size of a drive of `g`.
fn track_of(g: Geometry) -> u32 {
    match g.image_type {
        0x14 => 7_680,
        0x30 => 13_312,
        0x40 => 8_704,
        0x50 => 19_456,
        0x75 => 35_840,
        0x80 => 47_616,
        _ => 56_832,
    }
}

/// A record with the count `c`, `h`, `r`.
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

/// The geometry `g` with three cylinders, the last one of alternate
/// tracks, for images of three cylinders.
fn small(g: Geometry) -> Geometry {
    Geometry {
        cylinders: 3,
        normal: 3,
        alternates: 1,
        ..g
    }
}

/// A drive of `g`, three cylinders: track (0, 1) defective, its R0
/// pointing to `to`, R1 "A" there; the alternate (2, 1) flagged '01',
/// its R0 pointing to `back`, R1 with the defective track's count and
/// "B"; (0, 2) with R1 "C". The flags as given.
fn flagged(g: Geometry, to: (u16, u16), back: (u16, u16), flags: &[((u16, u16), u8)]) -> Drive {
    let size = track_of(g);
    let header = Header {
        heads: u32::from(g.heads),
        track_size: size,
        device_type: g.image_type,
        serial: *b"000000000001",
    };
    let mut image = CkdImage::create(Cursor::new(Vec::new()), header, 3).unwrap();
    let track = |c: u16, h: u16, r0: (u16, u16), r1: Record| Track {
        cylinder: c,
        head: h,
        records: vec![record(r0.0, r0.1, 0, &[], &[0; 8]), r1],
    };
    let tracks = [
        track(0, 1, to, record(0, 1, 1, &[], b"A")),
        track(2, 1, back, record(0, 1, 1, &[], b"B")),
        track(0, 2, (0, 2), record(0, 2, 1, &[], b"C")),
    ];
    for t in tracks {
        let bytes = t.to_bytes(size as usize).unwrap();
        image.write_track(t.cylinder, t.head, &bytes).unwrap();
    }
    let mut f = medium::Flags::default();
    for &((c, h), bits) in flags {
        f.set_track(c, h, bits);
    }
    Dasd::new(image, g, 1)
        .unwrap()
        .with_medium(medium::Medium::new(f, None))
        .unwrap()
}

/// The usual pair: (0, 1) '10' to (2, 1), (2, 1) '01' back to (0, 1).
fn pair(g: Geometry) -> Drive {
    flagged(g, (2, 1), (0, 1), &[((0, 1), 2), ((2, 1), 1)])
}

/// Seek to `c`, `h`, then `ccws`, with the seek argument at X'1000',
/// a search argument at X'1008' and data at X'1100'.
fn after_seek(
    d: &mut Drive,
    (c, h): (u16, u16),
    ccws: &[[u8; 8]],
    argument: &[u8],
    data: &[u8],
) -> (Start, MainStorage) {
    let mut program = vec![ccw(0x07, 0x1000, CC, 6)];
    program.extend_from_slice(ccws);
    let seek = seek_arg(c, h);
    run(
        d,
        &program,
        &[(0x1000, &seek), (0x1008, argument), (0x1100, data)],
    )
}

/// The storage controls that seek to the alternate themselves (Q2 (a)).
fn transparent() -> Vec<(&'static str, Geometry)> {
    vec![
        ("3330 on the 3830", small(IBM_3330)),
        ("3330 on the 3880", small(on_3880(IBM_3330))),
        ("3350", small(IBM_3350)),
        ("3375", small(IBM_3375)),
        ("3380 on the 3880", small(IBM_3380)),
        ("3380 on the 3990", small(on_3990(IBM_3380))),
    ]
}

/// Search ID Equal and Read Data reach the alternate; Read Home Address,
/// Read R0 and Search Home Address the addressed track; a multitrack
/// search onto the defective track finds the alternate's record, and one
/// that leaves the alternate goes on at the defective track plus one.
#[test]
fn the_storage_control_seeks_to_the_alternate() {
    for (name, g) in transparent() {
        let mut d = pair(g);
        // Search ID Equal for R1 of (0, 1), then Read Data: the alternate.
        let (s, mem) = after_seek(
            &mut d,
            (0, 1),
            &[
                ccw(0x31, 0x1008, CC, 5),
                ccw(0x08, 0x108, 0, 0),
                ccw(0x06, 0x2000, 0, 1),
            ],
            &[0, 0, 0, 1, 1],
            &[],
        );
        assert_eq!(csw(s).1, END, "{name}");
        assert_eq!(bytes(&mem, 0x2000, 1), b"B", "{name}");
        // Read Home Address and Read R0: the addressed track.
        let (s, mem) = after_seek(
            &mut d,
            (0, 1),
            &[ccw(0x1A, 0x2000, CC, 5), ccw(0x16, 0x2008, SLI, 8)],
            &[],
            &[],
        );
        assert_eq!(csw(s).1, END, "{name}");
        assert_eq!(bytes(&mem, 0x2000, 5), [0x02, 0, 0, 0, 1], "{name}");
        assert_eq!(bytes(&mem, 0x2008, 5), [0, 2, 0, 1, 0], "{name}");
        // Search Home Address Equal: the addressed track's.
        let (s, _) = after_seek(
            &mut d,
            (0, 1),
            &[
                ccw(0x39, 0x1008, CC | SLI, 4),
                ccw(0x08, 0x108, 0, 0),
                ccw(0x03, 0, 0, 1),
            ],
            &[0, 0, 0, 1],
            &[],
        );
        assert_eq!(csw(s), (0x120, END, 0), "{name}");
        // Multitrack from head 0: Search ID Equal for R1 of (0, 1) finds
        // the alternate's.
        let (s, mem) = after_seek(
            &mut d,
            (0, 0),
            &[
                ccw(0xB1, 0x1008, CC, 5),
                ccw(0x08, 0x108, 0, 0),
                ccw(0x06, 0x2000, 0, 1),
            ],
            &[0, 0, 0, 1, 1],
            &[],
        );
        assert_eq!(csw(s).1, END, "{name}");
        assert_eq!(bytes(&mem, 0x2000, 1), b"B", "{name}");
        // Multitrack from the defective track for R1 of (0, 2): on from
        // the alternate at (0, 2).
        let (s, mem) = after_seek(
            &mut d,
            (0, 1),
            &[
                ccw(0xB1, 0x1008, CC, 5),
                ccw(0x08, 0x108, 0, 0),
                ccw(0x06, 0x2000, 0, 1),
            ],
            &[0, 0, 0, 2, 1],
            &[],
        );
        assert_eq!(csw(s).1, END, "{name}");
        assert_eq!(bytes(&mem, 0x2000, 1), b"C", "{name}");
        // The sense bytes name the addressed track: a search for a record
        // the alternate lacks ends with no record found at (0, 1).
        let (s, _) = after_seek(
            &mut d,
            (0, 1),
            &[ccw(0x31, 0x1008, CC, 5), ccw(0x08, 0x108, 0, 0)],
            &[0, 0, 0, 1, 9],
            &[],
        );
        assert_eq!(csw(s).1, END | UC, "{name}");
        let b = sense(&mut d);
        assert_eq!(b[1] & NO_RECORD_FOUND, NO_RECORD_FOUND, "{name}");
        if g.control != StorageControl::S3990 {
            assert_eq!(b[6] & 0x1F, 1, "{name}: {b:02X?}");
        }
    }
}

/// Without the flags the same tracks are read as they are; the 3340 and
/// the 2314 never seek to the alternate themselves.
#[test]
fn no_flag_no_alternate() {
    for (name, g) in transparent() {
        let mut d = flagged(g, (2, 1), (0, 1), &[]);
        let (s, mem) = after_seek(
            &mut d,
            (0, 1),
            &[
                ccw(0x31, 0x1008, CC, 5),
                ccw(0x08, 0x108, 0, 0),
                ccw(0x06, 0x2000, 0, 1),
            ],
            &[0, 0, 0, 1, 1],
            &[],
        );
        assert_eq!(csw(s).1, END, "{name}");
        assert_eq!(bytes(&mem, 0x2000, 1), b"A", "{name}");
    }
    // The 3990 takes '10' only as defective: '11' is no defective track
    // there.
    let mut d = flagged(
        small(on_3990(IBM_3380)),
        (2, 1),
        (0, 1),
        &[((0, 1), 3), ((2, 1), 1)],
    );
    let (s, mem) = after_seek(
        &mut d,
        (0, 1),
        &[
            ccw(0x31, 0x1008, CC, 5),
            ccw(0x08, 0x108, 0, 0),
            ccw(0x06, 0x2000, 0, 1),
        ],
        &[0, 0, 0, 1, 1],
        &[],
    );
    assert_eq!(csw(s).1, END);
    assert_eq!(bytes(&mem, 0x2000, 1), b"A");
    // The 3880 and the 3830 take '11' as defective too.
    let mut d = flagged(small(IBM_3350), (2, 1), (0, 1), &[((0, 1), 3)]);
    let (s, mem) = after_seek(
        &mut d,
        (0, 1),
        &[
            ccw(0x31, 0x1008, CC, 5),
            ccw(0x08, 0x108, 0, 0),
            ccw(0x06, 0x2000, 0, 1),
        ],
        &[0, 0, 0, 1, 1],
        &[],
    );
    assert_eq!(csw(s).1, END);
    assert_eq!(bytes(&mem, 0x2000, 1), b"B");
}

/// The 3380 E on the 3880 with the 3380 Extended Attachment (D203).
fn e_on_3880() -> Geometry {
    let e = MODELS_3380.iter().find(|m| m.id == "E").unwrap();
    on_3880_3380(e, Attachment3380::Extended).unwrap()
}

/// Message B (D199 Q2): a pointer to itself everywhere; a track the image
/// lacks; outside the alternate cylinders on the 3830's 3330 and the
/// 3990; the alternate's R0 to itself on the 3375 and the 3380 on the
/// 3880; on the 3990 an alternate not flagged '01' or not pointing back.
#[test]
fn an_improper_pointer_is_message_b() {
    let improper = |d: &mut Drive, name: &str| {
        let (s, _) = after_seek(
            d,
            (0, 1),
            &[ccw(0x31, 0x1008, CC, 5), ccw(0x08, 0x108, 0, 0)],
            &[0, 0, 0, 1, 1],
            &[],
        );
        assert_eq!(csw(s).1, UC, "{name}");
        let b = sense(d);
        assert_eq!(
            (b[0], b[7] & 0x0F),
            (COMMAND_REJECT, 0x0B),
            "{name}: {b:02X?}"
        );
    };
    let fine = |d: &mut Drive, name: &str| {
        let (s, mem) = after_seek(
            d,
            (0, 1),
            &[
                ccw(0x31, 0x1008, CC, 5),
                ccw(0x08, 0x108, 0, 0),
                ccw(0x06, 0x2000, 0, 1),
            ],
            &[0, 0, 0, 1, 1],
            &[],
        );
        assert_eq!(csw(s).1, END, "{name}");
        assert_eq!(bytes(&mem, 0x2000, 1), b"B", "{name}");
    };
    for (name, g) in transparent() {
        let mut d = flagged(g, (0, 1), (0, 1), &[((0, 1), 2), ((2, 1), 1)]);
        improper(&mut d, name);
        let mut d = flagged(g, (5, 1), (0, 1), &[((0, 1), 2), ((2, 1), 1)]);
        improper(&mut d, name);
        let mut d = flagged(g, (2, 1), (0, 1), &[((0, 1), 2)]);
        if g.control == StorageControl::S3990 {
            improper(&mut d, name);
        } else {
            fine(&mut d, name);
        }
        let mut d = flagged(g, (2, 1), (2, 1), &[((0, 1), 2), ((2, 1), 1)]);
        if g.control == StorageControl::S3990 || matches!(g.image_type, 0x75 | 0x80) {
            improper(&mut d, name);
        } else {
            fine(&mut d, name);
        }
        let mut d = flagged(g, (2, 1), (0, 2), &[((0, 1), 2), ((2, 1), 1)]);
        if g.control == StorageControl::S3990 {
            improper(&mut d, name);
        } else {
            fine(&mut d, name);
        }
    }
    // An alternate outside the alternate cylinders: the 3830's 3330, the
    // 3380 E on the 3880 and the 3990 refuse it; the 3350 and the 3380 A
    // take it.
    for (name, g, refused) in [
        ("3330 on the 3830", small(IBM_3330), true),
        ("3380 on the 3990", small(on_3990(IBM_3380)), true),
        ("3350", small(IBM_3350), false),
        ("3380 A on the 3880", small(IBM_3380), false),
        ("3380 E on the 3880", small(e_on_3880()), true),
    ] {
        let mut d = flagged(g, (0, 2), (0, 1), &[((0, 1), 2), ((0, 2), 1)]);
        // The alternate (0, 2) points back to (0, 1).
        let t = Track {
            cylinder: 0,
            head: 2,
            records: vec![record(0, 1, 0, &[], &[0; 8]), record(0, 2, 1, &[], b"C")],
        };
        let bytes_of = t.to_bytes(track_of(g) as usize).unwrap();
        d.image.write_track(0, 2, &bytes_of).unwrap();
        let (s, mem) = after_seek(
            &mut d,
            (0, 1),
            &[
                ccw(0x31, 0x1008, CC, 5),
                ccw(0x08, 0x108, 0, 0),
                ccw(0x06, 0x2000, SLI, 1),
            ],
            &[0, 0, 0, 2, 1],
            &[],
        );
        if refused {
            assert_eq!(csw(s).1, UC, "{name}");
            assert_eq!(sense(&mut d)[7] & 0x0F, 0x0B, "{name}");
        } else {
            assert_eq!(csw(s).1, END, "{name}");
            assert_eq!(bytes(&mem, 0x2000, 1), b"C", "{name}");
        }
    }
}

/// A format write other than Write HA and Write R0 on a defective track:
/// command reject on the 3880 where it would act on the defective track
/// itself, after Write R0 there, and so on the 3830; where the storage
/// control has gone to the alternate, after Search ID Equal for the
/// alternate's R0, the 3880 writes the alternate, as the 3990 does (D199
/// Q2). The 3340 and the 3344 on the 3880 never go to the alternate: the
/// search is track condition check, and the write after Write R0 command
/// reject.
#[test]
fn format_writes_on_a_defective_track() {
    let r1 = [0u8, 0, 0, 1, 1, 0, 0, 1, b'Z'];
    let r0 = [0u8, 2, 0, 1, 0, 0, 0, 8, 0, 0, 0, 0, 0, 0, 0, 0];
    // Search ID Equal for the alternate's R0, then Write CKD.
    let write_ckd = |d: &mut Drive| {
        after_seek(
            d,
            (0, 1),
            &[
                ccw(0x31, 0x1008, CC, 5),
                ccw(0x08, 0x108, 0, 0),
                ccw(0x1D, 0x1100, 0, 9),
            ],
            &[0, 0, 0, 1, 0],
            &r1,
        )
        .0
    };
    // Search Home Address, Write R0 on the defective track, Write CKD.
    let after_r0 = |d: &mut Drive| {
        run(
            d,
            &[
                ccw(0x07, 0x1000, CC, 6),
                ccw(0x1F, 0x1010, CC, 1),
                ccw(0x39, 0x1008, CC | SLI, 4),
                ccw(0x08, 0x110, 0, 0),
                ccw(0x15, 0x1100, CC, 16),
                ccw(0x1D, 0x1200, 0, 9),
            ],
            &[
                (0x1000, &seek_arg(0, 1)),
                (0x1008, &[0, 0, 0, 1]),
                (0x1010, &[0xC0]),
                (0x1100, &r0),
                (0x1200, &r1),
            ],
        )
        .0
    };
    let data = |d: &mut Drive, c: u16, h: u16| {
        Track::parse(&d.image.read_track(c, h).unwrap())
            .unwrap()
            .records[1]
            .data
            .clone()
    };
    for (name, g) in [
        ("3330 on the 3880", small(on_3880(IBM_3330))),
        ("3350", small(IBM_3350)),
        ("3375", small(IBM_3375)),
        ("3380 on the 3880", small(IBM_3380)),
    ] {
        let mut d = pair(g);
        assert_eq!(csw(write_ckd(&mut d)).1, END, "{name}");
        assert_eq!(data(&mut d, 2, 1), b"Z", "{name}");
        assert_eq!(data(&mut d, 0, 1), b"A", "{name}");
        let mut d = pair(g);
        assert_eq!(csw(after_r0(&mut d)).1, UC, "{name}");
        let b = sense(&mut d);
        assert_eq!((b[0], b[7]), (COMMAND_REJECT, 0), "{name}");
    }
    // The 3340 and the 3344 on the 3880, which do not seek to the
    // alternate: the search on the defective track is track condition
    // check, and the format write after its Write R0 is command reject;
    // neither track is written (D199 Q2 (b)).
    for (name, g) in [
        ("3340 on the 3880", small(on_3880(IBM_3340_35))),
        ("3344 on the 3880", small(on_3880(IBM_3344))),
    ] {
        let mut d = pair(g);
        assert_eq!(csw(write_ckd(&mut d)).1 & UC, UC, "{name}");
        assert_eq!(sense(&mut d)[0], TRACK_CONDITION_CHECK, "{name}");
        assert_eq!(data(&mut d, 0, 1), b"A", "{name}");
        assert_ne!(data(&mut d, 2, 1), b"Z", "{name}");
        let mut d = pair(g);
        assert_eq!(csw(after_r0(&mut d)).1 & UC, UC, "{name}");
        let b = sense(&mut d);
        assert_eq!((b[0], b[7]), (COMMAND_REJECT, 0), "{name}");
    }
    // The 3830: Write CKD after Write R0 on the defective track.
    let mut d = pair(small(IBM_3330));
    let r0 = [0u8, 2, 0, 1, 0, 0, 0, 8, 0, 0, 0, 0, 0, 0, 0, 0];
    let (s, _) = run(
        &mut d,
        &[
            ccw(0x07, 0x1000, CC, 6),
            ccw(0x1F, 0x1010, CC, 1),
            ccw(0x39, 0x1008, CC | SLI, 4),
            ccw(0x08, 0x110, 0, 0),
            ccw(0x15, 0x1100, CC, 16),
            ccw(0x1D, 0x1200, 0, 9),
        ],
        &[
            (0x1000, &seek_arg(0, 1)),
            (0x1008, &[0, 0, 0, 1]),
            (0x1010, &[0xC0]),
            (0x1100, &r0),
            (0x1200, &r1),
        ],
    );
    assert_eq!(csw(s).1, UC);
    assert_eq!(sense(&mut d)[0], COMMAND_REJECT);
    // The 3990: the alternate is written.
    let mut d = pair(small(on_3990(IBM_3380)));
    let (s, _) = run(
        &mut d,
        &[
            ccw(0x07, 0x1000, CC, 6),
            ccw(0x31, 0x1008, CC, 5),
            ccw(0x08, 0x108, 0, 0),
            ccw(0x1D, 0x1100, 0, 9),
        ],
        &[
            (0x1000, &seek_arg(0, 1)),
            (0x1008, &[0, 0, 0, 1, 0]),
            (0x1100, &r1),
        ],
    );
    assert_eq!(csw(s).1, END);
    let t = Track::parse(&d.image.read_track(2, 1).unwrap()).unwrap();
    assert_eq!(t.records[1].data, b"Z");
    let t = Track::parse(&d.image.read_track(0, 1).unwrap()).unwrap();
    assert_eq!(t.records[1].data, b"A");
}

/// MVS/SP's chain at its IEBGENER's DISP=OLD write through an assigned
/// alternate (a 3380 A on a 3880): Seek, Set File Mask X'18', Set Sector
/// 0, Search ID Equal for R0 of the addressed track, which is found on
/// the alternate's R0 (status modifier), TIC, Write CKD: the record is
/// written on the alternate; Read Data through the alternate reads it
/// back; the defective track is unchanged.
#[test]
fn mvs_writes_through_an_assigned_alternate() {
    let r1 = [0u8, 0, 0, 1, 1, 0, 0, 4, b'M', b'V', b'S', b'!'];
    let mut d = pair(small(IBM_3380));
    let (s, _) = run(
        &mut d,
        &[
            ccw(0x07, 0x1000, CC, 6),
            ccw(0x1F, 0x1010, CC, 1),
            ccw(0x23, 0x1018, CC, 1),
            ccw(0x31, 0x1008, CC, 5),
            ccw(0x08, 0x118, 0, 0),
            ccw(0x1D, 0x1100, 0, 12),
        ],
        &[
            (0x1000, &seek_arg(0, 1)),
            (0x1008, &[0, 0, 0, 1, 0]),
            (0x1010, &[0x18]),
            (0x1018, &[0]),
            (0x1100, &r1),
        ],
    );
    assert_eq!(csw(s), (0x130, END, 0));
    let t = Track::parse(&d.image.read_track(2, 1).unwrap()).unwrap();
    assert_eq!(t.records.len(), 2);
    assert_eq!(t.records[1].data, b"MVS!");
    let t = Track::parse(&d.image.read_track(0, 1).unwrap()).unwrap();
    assert_eq!(t.records[1].data, b"A");
    let (s, mem) = after_seek(
        &mut d,
        (0, 1),
        &[
            ccw(0x31, 0x1008, CC, 5),
            ccw(0x08, 0x108, CC, 0),
            ccw(0x06, 0x2000, 0, 4),
        ],
        &[0, 0, 0, 1, 1],
        &[],
    );
    assert_eq!(csw(s).1, END);
    assert_eq!(bytes(&mem, 0x2000, 4), b"MVS!");
}

/// Record overflow does not switch to a defective track nor from an
/// alternate: operation incomplete, sense byte 6's head the track to go
/// on at (D199 Q2 (a)).
#[test]
fn overflow_stops_at_a_defective_track() {
    for (name, g) in [
        ("3330 on the 3830", small(IBM_3330)),
        ("3350", small(IBM_3350)),
    ] {
        // R1 of (0, 0) an overflow segment continued on (0, 1), which is
        // defective.
        let mut d = pair(g);
        let size = track_of(g) as usize;
        let mut first = record(0, 0, 1, &[], b"X");
        first.overflow = true;
        let t = Track {
            cylinder: 0,
            head: 0,
            records: vec![record(0, 0, 0, &[], &[0; 8]), first],
        };
        d.image
            .write_track(0, 0, &t.to_bytes(size).unwrap())
            .unwrap();
        let (s, _) = after_seek(
            &mut d,
            (0, 0),
            &[
                ccw(0x31, 0x1008, CC, 5),
                ccw(0x08, 0x108, 0, 0),
                ccw(0x06, 0x2000, SLI, 8),
            ],
            &[0, 0, 0, 0, 1],
            &[],
        );
        assert_eq!(csw(s).1, END | UC, "{name}");
        let b = sense(&mut d);
        assert_eq!(b[1] & OPERATION_INCOMPLETE, OPERATION_INCOMPLETE, "{name}");
        assert_eq!(b[3], 0x06, "{name}");
        assert_eq!(b[6] & 0x1F, 1, "{name}: {b:02X?}");
        // From the alternate: R1 there an overflow segment; on at (0, 2).
        let mut d = pair(g);
        let mut segment = record(0, 1, 1, &[], b"B");
        segment.overflow = true;
        let t = Track {
            cylinder: 2,
            head: 1,
            records: vec![record(0, 1, 0, &[], &[0; 8]), segment],
        };
        d.image
            .write_track(2, 1, &t.to_bytes(size).unwrap())
            .unwrap();
        let (s, _) = after_seek(
            &mut d,
            (0, 1),
            &[
                ccw(0x31, 0x1008, CC, 5),
                ccw(0x08, 0x108, 0, 0),
                ccw(0x06, 0x2000, SLI, 8),
            ],
            &[0, 0, 0, 1, 1],
            &[],
        );
        assert_eq!(csw(s).1, END | UC, "{name}");
        let b = sense(&mut d);
        assert_eq!(b[1] & OPERATION_INCOMPLETE, OPERATION_INCOMPLETE, "{name}");
        assert_eq!(b[6] & 0x1F, 2, "{name}: {b:02X?}");
    }
}

/// Write R0 and Write Special Home Address write the addressed track: the
/// defective track's R0 and home address, the alternate keeps its records
/// (D199 Q2 (a)).
#[test]
fn the_home_address_and_r0_writes_stay_on_the_addressed_track() {
    let r0 = [0u8, 2, 0, 1, 0, 0, 0, 8, 1, 2, 3, 4, 5, 6, 7, 8];
    for (name, g) in [
        ("3350", small(IBM_3350)),
        ("3380 on the 3990", small(on_3990(IBM_3380))),
    ] {
        let mut d = pair(g);
        let (s, _) = run(
            &mut d,
            &[
                ccw(0x1F, 0x1010, CC, 1),
                ccw(0x07, 0x1000, CC, 6),
                ccw(0x39, 0x1008, CC | SLI, 4),
                ccw(0x08, 0x110, 0, 0),
                ccw(0x15, 0x1100, 0, 16),
            ],
            &[
                (0x1000, &seek_arg(0, 1)),
                (0x1008, &[0, 0, 0, 1]),
                (0x1010, &[0xC0]),
                (0x1100, &r0),
            ],
        );
        assert_eq!(csw(s).1, END, "{name}");
        let t = Track::parse(&d.image.read_track(0, 1).unwrap()).unwrap();
        assert_eq!(t.records.len(), 1, "{name}");
        assert_eq!(t.records[0].data, [1, 2, 3, 4, 5, 6, 7, 8], "{name}");
        let t = Track::parse(&d.image.read_track(2, 1).unwrap()).unwrap();
        assert_eq!(t.records[1].data, b"B", "{name}");
    }
    // Write Special Home Address on the 3375: the defective track is
    // erased, the alternate keeps R1.
    let mut d = pair(small(IBM_3375));
    let mut area = vec![0u8; 27];
    area[18] = 0x02;
    area[22] = 1;
    let (s, _) = run(
        &mut d,
        &[
            ccw(0x1F, 0x1010, CC, 1),
            ccw(0x07, 0x1000, CC, 6),
            ccw(0x09, 0x1100, 0, 27),
        ],
        &[
            (0x1000, &seek_arg(0, 1)),
            (0x1010, &[0xC4]),
            (0x1100, &area),
        ],
    );
    assert_eq!(csw(s).1, END);
    let t = Track::parse(&d.image.read_track(0, 1).unwrap()).unwrap();
    assert!(t.records.is_empty());
    let t = Track::parse(&d.image.read_track(2, 1).unwrap()).unwrap();
    assert_eq!(t.records[1].data, b"B");
    assert_eq!(d.medium().flags().track(0, 1), 2);
}

/// The drives where the program follows R0, told by track condition
/// check (Q2 (b)).
fn visible() -> Vec<(&'static str, Geometry)> {
    vec![
        ("3340 on the 3830", small(IBM_3340_35)),
        ("3340 on the 3880", small(on_3880(IBM_3340_35))),
        ("2314", small(IBM_2314)),
    ]
}

/// R0's count under the heads, as Read R0 reads it.
fn r0_count(d: &mut Drive) -> Vec<u8> {
    let (s, mem) = run(d, &[ccw(0x16, 0x2000, SLI, 8)], &[]);
    assert_eq!(csw(s).1, END);
    bytes(&mem, 0x2000, 5)
}

/// Track condition check where the program follows R0: a search or read
/// on a defective track (message D on the 3340), not Read Home Address,
/// Search Home Address or Read R0; a multitrack switch to a defective
/// track, which takes place (message D), and from an alternate, which
/// does not (message E); the alternate the program seeks to itself
/// (D199 Q2 (b)).
#[test]
fn track_condition_check_where_the_program_follows_r0() {
    for (name, g) in visible() {
        let message = |m: u8| {
            if g.control == StorageControl::S2314 {
                0
            } else {
                m
            }
        };
        let mut d = pair(g);
        // Search ID Equal on the defective track: no argument fetched,
        // incorrect length.
        let (s, _) = after_seek(
            &mut d,
            (0, 1),
            &[
                ccw(0x31, 0x1008, CC, 5),
                ccw(0x08, 0x108, 0, 0),
                ccw(0x06, 0x2000, 0, 1),
            ],
            &[0, 0, 0, 1, 1],
            &[],
        );
        assert_eq!(
            csw(s),
            (0x110, END | UC, channel::INCORRECT_LENGTH),
            "{name}"
        );
        let b = sense(&mut d);
        assert_eq!(
            (b[0], b[7]),
            (TRACK_CONDITION_CHECK, message(0x0D)),
            "{name}: {b:02X?}"
        );
        // Read Home Address, Search Home Address and Read R0 there.
        let (s, mem) = after_seek(
            &mut d,
            (0, 1),
            &[
                ccw(0x1A, 0x2000, CC, 5),
                ccw(0x16, 0x2008, CC | SLI, 8),
                ccw(0x39, 0x1008, CC | SLI, 4),
                ccw(0x08, 0x118, 0, 0),
                ccw(0x03, 0, 0, 1),
            ],
            &[0, 0, 0, 1],
            &[],
        );
        assert_eq!(csw(s), (0x130, END, 0), "{name}");
        assert_eq!(bytes(&mem, 0x2000, 5), [0x02, 0, 0, 0, 1], "{name}");
        assert_eq!(bytes(&mem, 0x2008, 5), [0, 2, 0, 1, 0], "{name}");
        // Read Count there.
        let (s, _) = after_seek(&mut d, (0, 1), &[ccw(0x12, 0x2000, 0, 8)], &[], &[]);
        assert_eq!(csw(s).1, END | UC, "{name}");
        assert_eq!(sense(&mut d)[0], TRACK_CONDITION_CHECK, "{name}");
        // The program seeks to the alternate: the record is there.
        let (s, mem) = after_seek(
            &mut d,
            (2, 1),
            &[
                ccw(0x31, 0x1008, CC, 5),
                ccw(0x08, 0x108, 0, 0),
                ccw(0x06, 0x2000, 0, 1),
            ],
            &[0, 0, 0, 1, 1],
            &[],
        );
        assert_eq!(csw(s).1, END, "{name}");
        assert_eq!(bytes(&mem, 0x2000, 1), b"B", "{name}");
        // Multitrack from head 0 onto the defective track: the heads
        // switch, message D.
        let (s, _) = after_seek(
            &mut d,
            (0, 0),
            &[
                ccw(0xB1, 0x1008, CC, 5),
                ccw(0x08, 0x108, 0, 0),
                ccw(0x06, 0x2000, 0, 1),
            ],
            &[0, 0, 0, 1, 1],
            &[],
        );
        assert_eq!(csw(s), (0x110, END | UC, 0), "{name}");
        let b = sense(&mut d);
        assert_eq!(
            (b[0], b[7]),
            (TRACK_CONDITION_CHECK, message(0x0D)),
            "{name}"
        );
        assert_eq!(r0_count(&mut d), [0, 2, 0, 1, 0], "{name}");
        // Multitrack Read Home Address and Read R0 may switch to it; the
        // 2314 learns the flag from the home address passed, and a read
        // that follows is track condition check.
        let (s, mem) = after_seek(
            &mut d,
            (0, 0),
            &[
                ccw(0x9A, 0x2000, CC, 5),
                ccw(0x9A, 0x2008, CC, 5),
                ccw(0x12, 0x2010, SLI, 8),
            ],
            &[],
            &[],
        );
        assert_eq!(csw(s), (0x120, END | UC, 0), "{name}");
        assert_eq!(sense(&mut d)[0], TRACK_CONDITION_CHECK, "{name}");
        assert_eq!(bytes(&mem, 0x2008, 5), [0x02, 0, 0, 0, 1], "{name}");
        // Multitrack from the alternate: the heads stay, message E.
        let (s, _) = after_seek(
            &mut d,
            (2, 1),
            &[
                ccw(0xB1, 0x1008, CC, 5),
                ccw(0x08, 0x108, 0, 0),
                ccw(0x06, 0x2000, 0, 1),
            ],
            &[0, 0, 0, 2, 1],
            &[],
        );
        assert_eq!(csw(s), (0x110, END | UC, 0), "{name}");
        let b = sense(&mut d);
        assert_eq!(
            (b[0], b[7]),
            (TRACK_CONDITION_CHECK, message(0x0E)),
            "{name}"
        );
        assert_eq!(r0_count(&mut d), [0, 0, 0, 1, 0], "{name}");
        // And from the defective track, by a multitrack Read Home
        // Address: message D, the heads stay.
        let (s, _) = after_seek(
            &mut d,
            (0, 1),
            &[ccw(0x9A, 0x2000, CC, 5), ccw(0x9A, 0x2008, 0, 5)],
            &[],
            &[],
        );
        assert_eq!(
            csw(s),
            (0x118, END | UC, channel::INCORRECT_LENGTH),
            "{name}"
        );
        let b = sense(&mut d);
        assert_eq!(
            (b[0], b[7]),
            (TRACK_CONDITION_CHECK, message(0x0D)),
            "{name}"
        );
        assert_eq!(r0_count(&mut d), [0, 2, 0, 1, 0], "{name}");
    }
}

/// The 2314 under a file mask that permits no head switch (X'18'): a
/// multitrack search from the alternate, or from head 0 onto the
/// defective track, ends file protected alone, not track condition
/// check, and the heads stay. "The file protect indication takes
/// precedence over the end-of-cylinder indication", and a command not
/// executed that was a seek sets only the file-protect bit ([3599] p. 29;
/// D143); the head switch is checked against the mask before the track
/// it goes to (D225).
#[test]
fn the_2314s_file_mask_before_the_track_condition() {
    let mut d = pair(small(IBM_2314));
    for (from, argument, r0) in [
        ((2, 1), [0, 0, 0, 2, 1], [0, 0, 0, 1, 0]),
        ((0, 0), [0, 0, 0, 1, 1], [0, 0, 0, 0, 0]),
    ] {
        let (s, _) = run(
            &mut d,
            &[
                ccw(0x07, 0x1000, CC, 6),
                ccw(0x1F, 0x1010, CC, 1),
                ccw(0xB1, 0x1008, CC, 5),
                ccw(0x08, 0x110, 0, 0),
                ccw(0x06, 0x2000, 0, 1),
            ],
            &[
                (0x1000, &seek_arg(from.0, from.1)),
                (0x1008, &argument),
                (0x1010, &[0x18]),
            ],
        );
        assert_eq!(csw(s), (0x118, END | UC, 0), "from {from:?}");
        let b = sense(&mut d);
        assert_eq!((b[0], b[1]), (0, FILE_PROTECTED), "from {from:?}: {b:02X?}");
        assert_eq!(r0_count(&mut d), r0, "from {from:?}");
    }
}

/// The 2314 learns the flag from the home address, and Set File Mask
/// "resets the defective and alternate track bit indications": after it a
/// read that does not pass the home address reads the defective track
/// ([3599] folio 31; D199 Q2 (b)).
#[test]
fn set_file_mask_resets_the_2314s_indications() {
    let mut d = pair(small(IBM_2314));
    let (s, _) = after_seek(
        &mut d,
        (0, 1),
        &[
            ccw(0x39, 0x1008, CC | SLI, 4),
            ccw(0x08, 0x108, 0, 0),
            ccw(0x12, 0x2000, 0, 8),
        ],
        &[0, 0, 0, 1],
        &[],
    );
    assert_eq!(csw(s).1, END | UC);
    assert_eq!(sense(&mut d)[0], TRACK_CONDITION_CHECK);
    let (s, mem) = after_seek(
        &mut d,
        (0, 1),
        &[
            ccw(0x39, 0x1008, CC | SLI, 4),
            ccw(0x08, 0x108, 0, 0),
            ccw(0x1F, 0x1010, CC, 1),
            ccw(0x12, 0x2000, 0, 8),
        ],
        &[0, 0, 0, 1],
        &[],
    );
    assert_eq!(csw(s), (0x128, END, 0));
    assert_eq!(bytes(&mem, 0x2000, 8), [0, 0, 0, 1, 1, 0, 0, 1]);
    // Before the search it is harmless: the search passes the home
    // address.
    let (s, _) = run(
        &mut d,
        &[
            ccw(0x1F, 0x1010, CC, 1),
            ccw(0x07, 0x1000, CC, 6),
            ccw(0x31, 0x1008, CC, 5),
            ccw(0x08, 0x110, 0, 0),
        ],
        &[(0x1000, &seek_arg(0, 1)), (0x1008, &[0, 0, 0, 1, 1])],
    );
    assert_eq!(csw(s).1, END | UC);
    assert_eq!(sense(&mut d)[0], TRACK_CONDITION_CHECK);
}

/// Record overflow where the program follows R0: to a defective track
/// the heads switch, from an alternate they do not; track condition check
/// and operation incomplete, message D or E on the 3340 (D199 Q2 (b)).
#[test]
fn overflow_where_the_program_follows_r0() {
    for (name, g) in [
        ("3340 on the 3830", small(IBM_3340_35)),
        ("2314", small(IBM_2314)),
    ] {
        let message = |m: u8| {
            if g.control == StorageControl::S2314 {
                0
            } else {
                m
            }
        };
        let size = track_of(g) as usize;
        let mut d = pair(g);
        let mut first = record(0, 0, 1, &[], b"X");
        first.overflow = true;
        let t = Track {
            cylinder: 0,
            head: 0,
            records: vec![record(0, 0, 0, &[], &[0; 8]), first],
        };
        d.image
            .write_track(0, 0, &t.to_bytes(size).unwrap())
            .unwrap();
        let (s, _) = after_seek(
            &mut d,
            (0, 0),
            &[
                ccw(0x31, 0x1008, CC, 5),
                ccw(0x08, 0x108, 0, 0),
                ccw(0x06, 0x2000, SLI, 8),
            ],
            &[0, 0, 0, 0, 1],
            &[],
        );
        assert_eq!(csw(s).1, END | UC, "{name}");
        let b = sense(&mut d);
        assert_eq!(
            (b[0], b[1] & OPERATION_INCOMPLETE, b[7]),
            (TRACK_CONDITION_CHECK, OPERATION_INCOMPLETE, message(0x0D)),
            "{name}: {b:02X?}"
        );
        assert_eq!(r0_count(&mut d), [0, 2, 0, 1, 0], "{name}");
        // From the alternate.
        let mut segment = record(0, 1, 1, &[], b"B");
        segment.overflow = true;
        let t = Track {
            cylinder: 2,
            head: 1,
            records: vec![record(0, 1, 0, &[], &[0; 8]), segment],
        };
        d.image
            .write_track(2, 1, &t.to_bytes(size).unwrap())
            .unwrap();
        let (s, _) = after_seek(
            &mut d,
            (2, 1),
            &[
                ccw(0x31, 0x1008, CC, 5),
                ccw(0x08, 0x108, 0, 0),
                ccw(0x06, 0x2000, SLI, 8),
            ],
            &[0, 0, 0, 1, 1],
            &[],
        );
        assert_eq!(csw(s).1, END | UC, "{name}");
        let b = sense(&mut d);
        assert_eq!(
            (b[0], b[1] & OPERATION_INCOMPLETE, b[7]),
            (TRACK_CONDITION_CHECK, OPERATION_INCOMPLETE, message(0x0E)),
            "{name}: {b:02X?}"
        );
        assert_eq!(r0_count(&mut d), [0, 0, 0, 1, 0], "{name}");
    }
}

/// The writes where the program follows R0: Write R0 on a defective
/// track; Write CKD after it is track condition check on the 2314,
/// command reject on the 3340 (the 3830 after Write R0, the 3880 for any
/// format write); a defective track's R0 that points to itself is command
/// reject, message 0, on the 3880 (D199 Q2).
#[test]
fn writes_where_the_program_follows_r0() {
    let r0 = [0u8, 2, 0, 1, 0, 0, 0, 8, 0, 0, 0, 0, 0, 0, 0, 0];
    let r1 = [0u8, 0, 0, 1, 1, 0, 0, 1, b'Z'];
    for (name, g, byte0) in [
        ("3340 on the 3830", small(IBM_3340_35), COMMAND_REJECT),
        (
            "3340 on the 3880",
            small(on_3880(IBM_3340_35)),
            COMMAND_REJECT,
        ),
        ("2314", small(IBM_2314), TRACK_CONDITION_CHECK),
    ] {
        let mut d = pair(g);
        let (s, _) = run(
            &mut d,
            &[
                ccw(0x1F, 0x1010, CC, 1),
                ccw(0x07, 0x1000, CC, 6),
                ccw(0x39, 0x1008, CC | SLI, 4),
                ccw(0x08, 0x110, 0, 0),
                ccw(0x15, 0x1100, CC, 16),
                ccw(0x1D, 0x1200, 0, 9),
            ],
            &[
                (0x1000, &seek_arg(0, 1)),
                (0x1008, &[0, 0, 0, 1]),
                (0x1010, &[0xC0]),
                (0x1100, &r0),
                (0x1200, &r1),
            ],
        );
        assert_eq!(csw(s).0, 0x130, "{name}");
        assert_eq!(csw(s).1 & UC, UC, "{name}");
        let b = sense(&mut d);
        assert_eq!(b[0], byte0, "{name}: {b:02X?}");
        let t = Track::parse(&d.image.read_track(0, 1).unwrap()).unwrap();
        assert_eq!(t.records.len(), 1, "{name}");
    }
    // R0 of the defective track pointing to itself: command reject on the
    // 3880, track condition check on the 3830.
    for (name, g, byte0) in [
        (
            "3340 on the 3830",
            small(IBM_3340_35),
            TRACK_CONDITION_CHECK,
        ),
        (
            "3340 on the 3880",
            small(on_3880(IBM_3340_35)),
            COMMAND_REJECT,
        ),
    ] {
        let mut d = flagged(g, (0, 1), (0, 1), &[((0, 1), 2)]);
        let (s, _) = after_seek(
            &mut d,
            (0, 1),
            &[ccw(0x31, 0x1008, CC, 5), ccw(0x08, 0x108, 0, 0)],
            &[0, 0, 0, 1, 1],
            &[],
        );
        assert_eq!(csw(s).1 & UC, UC, "{name}");
        let b = sense(&mut d);
        assert_eq!(
            (b[0], b[7]),
            (byte0, if byte0 == COMMAND_REJECT { 0 } else { 0x0D }),
            "{name}"
        );
    }
}
