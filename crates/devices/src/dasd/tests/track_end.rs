//! Read Multiple Count, Key and Data where the index point comes before a
//! count area: "channel end and device end status are presented and no
//! data is transferred" ([3880] p. 4-54), "and does not report an
//! exception condition" ([3990] 4.7.8).

use super::rotation::{run_at, tod_3330, took};
use super::*;

const UC: u8 = unit::UNIT_CHECK;
/// Channel status: incorrect length.
const IL: u8 = 0x40;

/// The drives whose storage control has the command, with the track size
/// of an image.
fn drives() -> Vec<(&'static str, Geometry, u32)> {
    let base = on_3880_3380(
        MODELS_3380.iter().find(|m| m.id == "A").unwrap(),
        Attachment3380::Base,
    )
    .unwrap();
    vec![
        ("3330 on the 3880", on_3880(IBM_3330), 13312),
        ("3340 on the 3830", IBM_3340_35, 8704),
        ("3340 on the 3880", on_3880(IBM_3340_70), 8704),
        ("3344 on the 3880", on_3880(IBM_3344), 8704),
        ("3350", IBM_3350, 19456),
        ("3375", IBM_3375, 35840),
        ("3380 on the 3880", base, 47616),
        ("3380 on the 3990", on_3990(IBM_3380), 47616),
        ("3390", IBM_3390, 56832),
    ]
}

/// The channel program of a dump of a track, as a standalone DDR has it:
/// Read Home Address, Search ID Equal R0, Read Key and Data, Read Multiple
/// Count, Key and Data.
fn dump(flags: u8) -> Vec<[u8; 8]> {
    vec![
        ccw(0x07, 0x1000, CC, 6),
        ccw(0x1F, 0x1008, CC, 1),
        ccw(0x23, 0x1009, CC, 1),
        ccw(0x1A, 0x2000, CC, 5),
        ccw(0x31, 0x1010, CC, 5),
        ccw(0x08, 0x120, 0, 0),
        ccw(0x0E, 0x2010, CC, 8),
        ccw(0x5E, 0x3000, flags, 100),
    ]
}

/// The residual count of an ending.
fn residual(s: &Start) -> u16 {
    match s {
        Start::Completed(c) => c.count,
        other => panic!("{other:?}"),
    }
}

/// A track with only R0: the dump of it ends with channel end and device
/// end and the whole count as the residual; a track with records is read
/// as before.
#[test]
fn a_track_with_only_r0_gives_no_data_and_no_error() {
    for (name, g, track) in drives() {
        let mut d = formatted_drive(g, track);
        for (h, flags, channel, left) in [(2, SLI, 0, 100), (2, 0, IL, 100), (1, SLI, 0, 100 - 28)]
        {
            let (s, mem) = run(
                &mut d,
                &dump(flags),
                &[
                    (0x1000, &seek_arg(0, h)),
                    (0x1008, &[0xD8, 0]),
                    (0x1010, &[0, 0, 0, h as u8, 0]),
                    (0x3000, &[0xEE; 8]),
                ],
            );
            assert_eq!(residual(&s), left, "{name} head {h}");
            assert_eq!(csw(s), (0x140, END, channel), "{name} head {h}");
            let first = if h == 1 {
                [0, 0, 0, 1, 1, 0, 0, 5]
            } else {
                [0xEE; 8]
            };
            assert_eq!(bytes(&mem, 0x3000, 8), first, "{name} head {h}");
        }
    }
}

/// After the count field of the track's last record: no data; the record
/// before it: the last record alone. The next command begins at the index
/// point.
#[test]
fn after_the_last_count_nothing_is_read() {
    for (name, g, track) in drives() {
        let mut d = formatted_drive(g, track);
        for (record, left) in [(1, 100 - 15), (2, 100)] {
            let (s, mem) = run(
                &mut d,
                &[
                    ccw(0x07, 0x1000, CC, 6),
                    ccw(0x31, 0x1008, CC, 5),
                    ccw(0x08, 0x108, 0, 0),
                    ccw(0x5E, 0x3000, SLI, 100),
                ],
                &[(0x1000, &seek_arg(0, 1)), (0x1008, &[0, 0, 0, 1, record])],
            );
            assert_eq!(residual(&s), left, "{name} after R{record}");
            assert_eq!(csw(s), (0x120, END, 0), "{name} after R{record}");
            if record == 1 {
                assert_eq!(bytes(&mem, 0x3000, 8), [0, 0, 0, 1, 2, 4, 0, 3], "{name}");
            }
        }
        let (s, mem) = run(
            &mut d,
            &[
                ccw(0x07, 0x1000, CC, 6),
                ccw(0x31, 0x1008, CC, 5),
                ccw(0x08, 0x108, 0, 0),
                ccw(0x5E, 0x3000, CC | SLI, 100),
                ccw(0x12, 0x2000, 0, 8),
            ],
            &[(0x1000, &seek_arg(0, 1)), (0x1008, &[0, 0, 0, 1, 2])],
        );
        assert_eq!(csw(s), (0x128, END, 0), "{name}");
        assert_eq!(bytes(&mem, 0x2000, 8), [0, 0, 0, 1, 1, 0, 0, 5], "{name}");
    }
}

/// The index point that ends the command is no error of it, even as the
/// chain's second; for the commands after it it counts: two index points
/// "without an intervening read operation in the home address area or data
/// area" are no record found ([3880] p. 9-3).
#[test]
fn its_index_point_counts_for_the_next_command() {
    let mut d = formatted_drive(IBM_3350, 19456);
    let seek = seek_arg(0, 2);
    let (s, _) = run(
        &mut d,
        &[
            ccw(0x07, 0x1000, CC, 6),
            ccw(0x5E, 0x3000, CC | SLI, 100),
            ccw(0x5E, 0x3000, CC | SLI, 100),
            ccw(0x5E, 0x3000, SLI, 100),
        ],
        &[(0x1000, &seek)],
    );
    assert_eq!(csw(s), (0x120, END, 0));
    let (s, _) = run(
        &mut d,
        &[
            ccw(0x07, 0x1000, CC, 6),
            ccw(0x5E, 0x3000, CC | SLI, 100),
            ccw(0x12, 0x2000, 0, 8),
        ],
        &[(0x1000, &seek)],
    );
    assert_eq!(csw(s).1, END | UC);
    assert_eq!(sense(&mut d)[..2], [0, NO_RECORD_FOUND]);
}

/// A track without even R0, erased after its home address: no data.
#[test]
fn a_track_without_r0_gives_no_data() {
    let mut d = formatted_drive(IBM_3350, 19456);
    let (s, _) = run(
        &mut d,
        &[
            ccw(0x1F, 0x1000, CC, 1),
            ccw(0x07, 0x1008, CC, 6),
            ccw(0x39, 0x1010, CC, 4),
            ccw(0x08, 0x110, 0, 0),
            ccw(0x19, 0x1020, CC, 11),
            ccw(0x5E, 0x3000, SLI, 100),
        ],
        &[
            (0x1000, &[0xC0]),
            (0x1008, &seek_arg(0, 2)),
            (0x1010, &[0, 0, 0, 2]),
            (0x1020, &[0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 2]),
        ],
    );
    assert_eq!(residual(&s), 100);
    assert_eq!(csw(s), (0x130, END, 0));
}

/// Without orientation the command starts at the next count under the
/// heads, as any read does (D232 Q5), and ends at the index point: past
/// the last record's count there is nothing to read. It takes the time to
/// the index point, a whole revolution from one.
#[test]
fn without_orientation_it_ends_at_the_index_point() {
    // R1 from byte 237, R2 from 237 + 140 (the 3330).
    const TRACK: u64 = 13_440;
    let mut d = formatted_drive(on_3880(IBM_3330), 13312);
    let program = [ccw(0x07, 0x1000, CC, 6), ccw(0x5E, 0x3000, SLI, 100)];
    for (head, at, left) in [
        (1, 0, 100 - 28),
        (1, 300, 100 - 15),
        (1, 400, 100),
        (2, 0, 100),
        (2, 400, 100),
    ] {
        let (c, _) = run_at(
            &mut d,
            tod_3330(at),
            &program,
            &[(0x1000, &seek_arg(0, head))],
        );
        assert_eq!((c.unit, c.count), (END, left), "head {head} at {at}");
        if left == 100 {
            assert_eq!(took(&c), tod_3330(TRACK) - tod_3330(at), "{head} at {at}");
        }
    }
}

/// However many index points a chain of them passes, the next command
/// finds no record: the count of them does not start again. The
/// channel ends a chain at the 256th command that transfers nothing.
#[test]
fn a_long_chain_keeps_its_index_points() {
    let mut d = formatted_drive(IBM_3350, 19456);
    for reads in [254, 255] {
        let mut chain = vec![ccw(0x07, 0x1000, CC, 6)];
        chain.extend(vec![ccw(0x5E, 0x3000, CC | SLI, 100); reads]);
        chain.push(ccw(0x12, 0x2000, 0, 8));
        let (s, _) = run(&mut d, &chain, &[(0x1000, &seek_arg(0, 2))]);
        assert_eq!(csw(s).1, END | UC, "{reads}");
        assert_eq!(sense(&mut d)[..2], [0, NO_RECORD_FOUND], "{reads}");
    }
}
