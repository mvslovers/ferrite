//! The storage director's ID in the sense bytes of the 3880's drives
//! (D221): byte 21 in the formats each drive's chapter gives it there,
//! byte 6 of format 6 and on the 3375 and the 3380 its byte 21 too; each
//! path reports its own control unit's director (D198), another CPC's
//! connection the drive's own (D135). The 3830 and the 3990 have no such
//! byte.

use super::paths::{BUSY, CU_BUSY, ending, seek, shared};
use super::*;
use ferrite_ccw::PATHS;

/// Figure A-4's example of a storage director ID ([3880] p. A-8).
const ID: u8 = 0x3E;

/// The 3880's drives, by name.
fn drives() -> [(&'static str, Geometry); 6] {
    [
        ("3330", on_3880(IBM_3330)),
        ("3340", on_3880(IBM_3340_35)),
        ("3344", on_3880(IBM_3344)),
        ("3350", IBM_3350),
        ("3375", IBM_3375),
        ("3380", IBM_3380),
    ]
}

/// A drive of `g` on the storage director whose ID is `id`.
fn on_director(g: Geometry, id: u8) -> Drive {
    shared(g).with_director(Director::with_id(id))
}

/// The 24 bytes of Read and Reset Buffered Log.
fn buffered_log(d: &mut dyn Device) -> Vec<u8> {
    let (s, mem) = run(d, &[ccw(0xA4, 0x2000, 0, 24)], &[]);
    assert_eq!(csw(s), (0x108, END, 0));
    bytes(&mem, 0x2000, 24)
}

/// The route of an interface through `director` on channel `number`.
fn through(director: &std::sync::Arc<Director>, number: u8) -> Route {
    Route {
        channel: Channel { set: 0, number },
        ids: PathGroupIds::new(),
        director: director.clone(),
    }
}

/// Byte 21 after a unit check of each format Ferrite presents (D221 Q3):
/// format 0 on every drive; format 1 on the 3350, the 3375 and the 3380;
/// format 2 on every drive; format 4 on the 3375 and the 3380; format 5
/// on none. A Sense with no unit check before it is format 0: the ID
/// there too, but on the 3350 only with a contingent connection ([3880]
/// p. 9-9), so zero.
#[test]
fn byte_21_in_each_format() {
    for (name, g) in drives() {
        let cases = [
            (COMMAND_REJECT, 0x04, true),
            (
                EQUIPMENT_CHECK,
                0x10,
                matches!(name, "3350" | "3375" | "3380"),
            ),
            (EQUIPMENT_CHECK, 0x2B, true),
            (DATA_CHECK, 0x40, matches!(name, "3375" | "3380")),
            (DATA_CHECK, 0x53, false),
        ];
        for (byte0, byte7, there) in cases {
            let mut d = on_director(g, ID);
            d.check(byte0, 0, byte7);
            let s = sense(&mut d);
            assert_eq!(s[7], byte7, "{name}");
            let expected = if there { ID } else { 0 };
            assert_eq!(s[21], expected, "{name}, format {}", byte7 >> 4);
        }
        let mut d = on_director(g, ID);
        let expected = if name == "3350" { 0 } else { ID };
        assert_eq!(sense(&mut d)[21], expected, "{name}, no unit check");
    }
}

/// Format 6 (D221 Q3): the ID in byte 6 on every drive of the 3880, and
/// in byte 21 too on the 3375 and the 3380, in Read and Reset Buffered
/// Log and in an offload; the counts where they were.
#[test]
fn byte_6_of_format_6() {
    for (name, g) in drives() {
        let mut d = on_director(g, ID);
        let log = buffered_log(&mut d);
        assert_eq!(log[7] >> 4, 6, "{name}");
        assert_eq!(log[6], ID, "{name}");
        let both = matches!(name, "3375" | "3380");
        assert_eq!(log[21], if both { ID } else { 0 }, "{name}");
        d.usage_counts().unwrap().offload(LOCAL);
        assert!(matches!(
            run(&mut d, &[ccw(0x03, 0x2000, 0, 1)], &[]).0,
            Start::Rejected {
                unit: unit::UNIT_CHECK,
                ..
            }
        ));
        let offload = sense(&mut d);
        assert_eq!((offload[6], offload[7] >> 4), (ID, 6), "{name}");
        assert_eq!(offload[21], if both { ID } else { 0 }, "{name}");
    }
}

/// The 3830's drives and the 3990's have no director's ID byte: a
/// director given one changes none of their sense bytes; the 3990's byte
/// 21 is the subsystem identifier's low byte (D221 Q4 (i)).
#[test]
fn none_on_the_3830_and_the_3990() {
    for g in [IBM_3330, IBM_3340_35] {
        let mut d = on_director(g, ID);
        d.check(COMMAND_REJECT, 0, 0x04);
        assert_eq!(sense(&mut d)[21], 0, "{}", g.name);
        assert_eq!(buffered_log(&mut d)[6], 0, "{}", g.name);
    }
    let mut d = on_director(IBM_3380_D, ID).with_identity(0x183, 0x83, 0x0180);
    d.check(COMMAND_REJECT, 0, 0x04);
    assert_eq!(sense(&mut d)[21], 0x80);
}

/// A drive on two storage directors (D198 Q5, D221 Q2): its own channel
/// path and its second through X, X'02', the third through Y, X'04'; each
/// path's sense and log name the director it came through. Another CPC's
/// connection (D135) reaches the drive through its own control unit's
/// director.
#[test]
fn each_path_its_own_director() {
    for g in [IBM_3350, IBM_3380] {
        let name = g.name;
        let (x, y) = (Director::with_id(0x02), Director::with_id(0x04));
        let mut d = shared(g).with_director(x.clone()).with_routes(vec![
            through(&x, 1),
            through(&x, 2),
            through(&y, 3),
        ]);
        for (interface, id) in [(LOCAL, 0x02), (PATHS, 0x02), (PATHS + 1, 0x04), (1, 0x02)] {
            let mut path = Other(&mut d, interface);
            assert_eq!(buffered_log(&mut path)[6], id, "{name} {interface:#06X}");
            // A Seek outside the volume: command reject, format 0.
            let (s, _) = run(
                &mut path,
                &[ccw(0x07, 0x1000, 0, 6)],
                &[(0x1000, &seek_arg(9999, 0))],
            );
            assert_eq!(csw(s).1, END | unit::UNIT_CHECK, "{name} {interface:#06X}");
            let s = sense(&mut path);
            assert_eq!(
                (s[0], s[21]),
                (COMMAND_REJECT, id),
                "{name} {interface:#06X}"
            );
        }
    }
}

/// A unit check through the drive's second director (D217, D221 Q2):
/// while Y holds its contingent connection, Y's other drive gets busy and
/// status modifier, the drive itself busy through X (its contingent
/// allegiance), and X's other drive starts; the Sense through Y then
/// gives Y's ID, not that of the drive's own director.
#[test]
fn the_sense_through_the_director_of_the_unit_check() {
    for g in [IBM_3350, IBM_3380] {
        let name = g.name;
        let (x, y) = (Director::with_id(0x02), Director::with_id(0x04));
        let routes = || vec![through(&x, 1), through(&y, 3)];
        let mut a = shared(g).with_director(x.clone()).with_routes(routes());
        let mut b = shared(g).with_director(x.clone()).with_routes(routes());
        let rejected = ending(run(&mut Other(&mut a, PATHS), &[ccw(0xFF, 0x2000, SLI, 1)], &[]).0);
        assert_eq!(rejected, (0, unit::UNIT_CHECK, 0), "{name}");
        assert_eq!(seek(&mut Other(&mut b, PATHS)), CU_BUSY, "{name}");
        assert_eq!(seek(&mut a), BUSY, "{name}");
        assert_eq!(seek(&mut b), (0x108, END, 0), "{name}");
        let s = sense(&mut Other(&mut a, PATHS));
        assert_eq!(
            (s[0], s[7] >> 4, s[21]),
            (COMMAND_REJECT, 0, 0x04),
            "{name}"
        );
    }
}

/// The 3350's byte 21 of format 0 ([3880] p. 9-9): the ID while "a
/// contingent connection exists", which is the Sense of a unit check;
/// zero in a Sense with none, and in a Sense chained from Read Home
/// Address.
#[test]
fn the_3350s_format_0() {
    let mut d = on_director(IBM_3350, ID);
    // A Seek outside the volume: command reject.
    let (s, _) = run(
        &mut d,
        &[ccw(0x07, 0x1000, 0, 6)],
        &[(0x1000, &seek_arg(9999, 0))],
    );
    assert_eq!(csw(s).1, END | unit::UNIT_CHECK);
    let s = sense(&mut d);
    assert_eq!((s[0], s[7] >> 4, s[21]), (COMMAND_REJECT, 0, ID));
    assert_eq!(sense(&mut d)[21], 0, "no contingent connection");
    let (s, mem) = run(
        &mut d,
        &[
            ccw(0x07, 0x1000, CC, 6),
            ccw(0x1A, 0x1100, CC, 5),
            ccw(0x04, 0x2000, 0, 24),
        ],
        &[(0x1000, &seek_arg(0, 0))],
    );
    assert_eq!(csw(s), (0x118, END, 0));
    let s = bytes(&mem, 0x2000, 24);
    assert_eq!((s[7] >> 4, s[21]), (0, 0), "chained from Read Home Address");
}

/// An offload owed to the path through the drive's second director (D197,
/// D221 Q2): its format 6 has that director's ID in byte 6, and on the
/// 3380 in byte 21 too, as the counts it holds are of an interface that
/// came through it.
#[test]
fn an_offload_through_the_other_director() {
    for g in [IBM_3350, IBM_3380] {
        let name = g.name;
        let (x, y) = (Director::with_id(0x02), Director::with_id(0x04));
        let mut d = shared(g)
            .with_director(x.clone())
            .with_routes(vec![through(&x, 1), through(&y, 3)]);
        d.usage_counts().unwrap().offload(PATHS);
        let mut path = Other(&mut d, PATHS);
        assert!(
            matches!(
                run(&mut path, &[ccw(0x03, 0x2000, 0, 1)], &[]).0,
                Start::Rejected {
                    unit: unit::UNIT_CHECK,
                    ..
                }
            ),
            "{name}"
        );
        let s = sense(&mut path);
        assert_eq!((s[6], s[7] >> 4), (0x04, 6), "{name}");
        let both = g.image_type == 0x80;
        assert_eq!(s[21], if both { 0x04 } else { 0 }, "{name}");
    }
}
