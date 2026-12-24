//! The storage control's contingent connection (D217 Q1, Q2): drives of
//! one storage director or switch, as `bin/ferrite` gives them theirs.

use super::paths::{BUSY, CU_BUSY, Sd, drive_of, ending, seek, shared};
use super::*;
use ferrite_ccw::PATHS;
use std::sync::{Arc, Mutex};

/// A command the drives reject, alone: its ending.
fn rejected(d: &mut dyn Device) -> (u32, u8, u8) {
    ending(run(d, &[ccw(0xFF, 0x2000, SLI, 1)], &[]).0)
}

/// Sense, 24 bytes: its ending and sense byte 0.
fn sense_byte_0(d: &mut dyn Device) -> ((u32, u8, u8), u8) {
    let (s, mem) = run(d, &[ccw(0x04, 0x2000, SLI, 24)], &[]);
    (ending(s), bytes(&mem, 0x2000, 1)[0])
}

/// Two drives of `g` on one storage director, told of their interfaces'
/// server (as `bin/ferrite`'s alternate paths do).
fn two_on_one_director(g: Geometry) -> (Drive, Drive) {
    let director = Director::new();
    let a = shared(g).with_director(Arc::clone(&director));
    let b = shared(g).with_director(director);
    (a, b)
}

const UC: u8 = unit::UNIT_CHECK;
const END: u8 = unit::CHANNEL_END | unit::DEVICE_END;

/// Which storage controls hold on a unit check (Q1): the 3830, the 3880,
/// the 2314 with its two-channel switch; not the 3990 ([0099] 2.4), nor
/// the 2314 without its switch ([3599] pp. 14, 22, 57).
#[test]
fn which_storage_controls_hold() {
    for (g, holds) in [
        (IBM_3330, true),
        (on_3880(IBM_3330), true),
        (IBM_3350, true),
        (IBM_3375, true),
        (IBM_3380, true),
        (on_3990(IBM_3380), false),
        (IBM_3390, false),
        (IBM_2314, true),
    ] {
        assert_eq!(drive_of(g).holds_its_control_unit(), holds, "{}", g.name);
    }
    let header = Header {
        heads: IBM_2314.heads.into(),
        track_size: 13_312,
        device_type: IBM_2314.image_type,
        serial: *b"000000000001",
    };
    let image = CkdImage::create(Cursor::new(Vec::new()), header, 3).unwrap();
    let alone = Dasd::new(image, IBM_2314, 1).unwrap();
    assert!(!alone.holds_its_control_unit());
}

/// The 3830's and the 3880's storage director: a unit check of drive A
/// through its own channel makes the director busy to drive B on every
/// interface, and to A through another; nothing starts. A's Sense ends
/// it, with zero initial status ([1661] p. 2-8), and each path that got
/// busy is owed one control-unit end alone, at the address that got it
/// last (Q2 (a)): channel 1's at B, channel 5's at A, none at B through
/// channel 5. B then runs.
#[test]
fn two_drives_on_one_storage_director() {
    for g in [IBM_3330, IBM_3350, IBM_3380] {
        let name = g.name;
        let (mut a, mut b) = two_on_one_director(g);
        assert_eq!(rejected(&mut a), (0, UC, 0), "{name}");
        assert_eq!(seek(&mut b), CU_BUSY, "{name}");
        assert_eq!(seek(&mut Other(&mut b, PATHS)), CU_BUSY, "{name}");
        assert_eq!(seek(&mut Other(&mut a, PATHS)), CU_BUSY, "{name}");
        assert_eq!(b.busy_elsewhere(), CU_BUSY.1, "{name}");
        assert_eq!(Device::status(&mut b), None, "{name}");
        assert_eq!(sense_byte_0(&mut a), ((0x108, END, 0), 0x80), "{name}");
        assert_eq!(
            Device::status(&mut b),
            Some(unit::CONTROL_UNIT_END),
            "{name}"
        );
        assert_eq!(Device::status(&mut b), None, "{name}");
        assert_eq!(b.owed_from(PATHS), 0, "{name}");
        assert_eq!(a.owed_from(PATHS), unit::CONTROL_UNIT_END, "{name}");
        assert_eq!(seek(&mut b), (0x108, END, 0), "{name}");
        assert_eq!(seek(&mut Other(&mut b, PATHS)), (0x108, END, 0), "{name}");
    }
}

/// No-op chained to Seek, a program of the holder's.
fn no_op_and_seek(d: &mut dyn Device) -> (u32, u8, u8) {
    let program = [ccw(0x03, 0, CC, 1), ccw(0x07, 0x1800, 0, 6)];
    let (s, _) = run(d, &program, &[(0x1800, &seek_arg(0, 1))]);
    ending(s)
}

/// Drives of one path each, as most systems are generated: the same
/// connection, busy and status modifier to the other drive's START I/O
/// and TEST I/O, nothing to the holder's; its control-unit end polled
/// once the holder's Sense ends the connection, then the drive runs.
#[test]
fn drives_of_one_path() {
    for g in [IBM_3330, IBM_3350, IBM_3380] {
        let name = g.name;
        let director = Director::new();
        let mut a = drive_of(g).with_director(Arc::clone(&director));
        let mut b = drive_of(g).with_director(director);
        assert_eq!(rejected(&mut a), (0, UC, 0), "{name}");
        assert_eq!(seek(&mut b), CU_BUSY, "{name}");
        assert_eq!(b.busy_elsewhere(), CU_BUSY.1, "{name}");
        assert_eq!(a.busy_elsewhere(), 0, "{name}");
        assert_eq!(Device::status(&mut b), None, "{name}");
        assert_eq!(sense_byte_0(&mut a), ((0x108, END, 0), 0x80), "{name}");
        assert_eq!(
            Device::status(&mut b),
            Some(unit::CONTROL_UNIT_END),
            "{name}"
        );
        assert_eq!(Device::status(&mut b), None, "{name}");
        assert_eq!(seek(&mut b), (0x108, END, 0), "{name}");
    }
}

/// The holder's chained command but No-op ends the connection as its first
/// does: "It lasts until a command other than Test I/O or No-Operation
/// receives an initial status byte of zero" ([1661] p. 2-9). No-op chained
/// to Seek, on drives of one path and of two.
#[test]
fn the_holders_chained_command() {
    for paths in [false, true] {
        let director = Director::new();
        let drive = || {
            if paths {
                shared(IBM_3350)
            } else {
                drive_of(IBM_3350)
            }
        };
        let mut a = drive().with_director(Arc::clone(&director));
        let mut b = drive().with_director(director);
        assert_eq!(rejected(&mut a), (0, UC, 0), "{paths}");
        assert_eq!(seek(&mut b), CU_BUSY, "{paths}");
        assert_eq!(no_op_and_seek(&mut a), (0x110, END, 0), "{paths}");
        assert_eq!(
            Device::status(&mut b),
            Some(unit::CONTROL_UNIT_END),
            "{paths}"
        );
        assert_eq!(seek(&mut b), (0x108, END, 0), "{paths}");
    }
}

/// A system reset of an interface clears the control-unit end due to it,
/// as it does what is owed to it ([1592] p. 74: "Reservations, status, and
/// device interrupts for the other channels ... are not affected").
#[test]
fn a_reset_clears_the_control_unit_end_due() {
    let director = Director::new();
    let mut a = drive_of(IBM_3330).with_director(Arc::clone(&director));
    let mut b = drive_of(IBM_3330).with_director(director);
    assert_eq!(rejected(&mut a), (0, UC, 0));
    assert_eq!(seek(&mut b), CU_BUSY);
    assert_eq!(sense_byte_0(&mut a).0, (0x108, END, 0));
    b.reset();
    assert_eq!(Device::status(&mut b), None);
    assert_eq!(seek(&mut b), (0x108, END, 0));
}

/// A drive reached through several interfaces learns of the control-unit
/// end due to it from the storage director of its route that owes it,
/// which it told whom to tell ([`ferrite_ccw::Paths::on_due`]).
#[test]
fn the_control_unit_end_told_through_a_route() {
    let (x, y) = (Sd::new(), Sd::new());
    let mut a = drive_of(IBM_3380).with_routes(vec![x.on(1), y.on(3)]);
    let mut b = drive_of(IBM_3380).with_routes(vec![x.on(1), y.on(3)]);
    let told = Arc::new(Mutex::new(Vec::new()));
    let to = Arc::clone(&told);
    b.on_due(Arc::new(move |i| to.lock().unwrap().push(i)));
    assert_eq!(rejected(&mut a), (0, UC, 0));
    assert_eq!(seek(&mut b), CU_BUSY);
    assert!(told.lock().unwrap().is_empty());
    assert_eq!(sense_byte_0(&mut a).0, (0x108, END, 0));
    assert_eq!(*told.lock().unwrap(), [LOCAL]);
    assert_eq!(Device::status(&mut b), Some(unit::CONTROL_UNIT_END));
}

/// TEST I/O's busy and status modifier counts as START I/O's does: the
/// path's control-unit end goes to the address that got it last (Q2 (a)),
/// here drive C's through TEST I/O after drive B's through START I/O.
#[test]
fn test_io_is_owed_the_control_unit_end() {
    let director = Director::new();
    let mut a = shared(IBM_3350).with_director(Arc::clone(&director));
    let mut b = shared(IBM_3350).with_director(Arc::clone(&director));
    let mut c = shared(IBM_3350).with_director(director);
    assert_eq!(rejected(&mut a), (0, UC, 0));
    assert_eq!(seek(&mut b), CU_BUSY);
    assert_eq!(c.busy_elsewhere(), CU_BUSY.1);
    assert_eq!(sense_byte_0(&mut a), ((0x108, END, 0), 0x80));
    assert_eq!(Device::status(&mut b), None);
    assert_eq!(Device::status(&mut c), Some(unit::CONTROL_UNIT_END));
    assert_eq!(Device::status(&mut c), None);
}

/// The 3990 keeps no connection ([0099] 2.4): the other drive starts; the
/// drive itself is busy alone to another interface while its contingent
/// allegiance lasts (N41).
#[test]
fn the_3990_keeps_no_connection() {
    for g in [on_3990(IBM_3380), IBM_3390] {
        let name = g.name;
        let (mut a, mut b) = two_on_one_director(g);
        assert_eq!(rejected(&mut a), (0, UC, 0), "{name}");
        assert_eq!(seek(&mut b), (0x108, END, 0), "{name}");
        assert_eq!(seek(&mut Other(&mut b, PATHS)), (0x108, END, 0), "{name}");
        assert_eq!(seek(&mut Other(&mut a, PATHS)), BUSY, "{name}");
        assert_eq!(sense_byte_0(&mut a).0, (0x108, END, 0), "{name}");
        assert_eq!(a.owed_from(PATHS), unit::DEVICE_END, "{name}");
    }
}

/// The 2314's two-channel switch stays with the channel of the unit
/// check ([3599] p. 52): the other channel gets busy and status modifier
/// at every address of the 2314, the same channel's other drive starts;
/// the other channel is owed one control-unit end, at the address that
/// got the busy last (Q2 (a)).
#[test]
fn the_2314s_switch_stays_with_its_channel() {
    let (mut a, mut b) = two_on_one_director(IBM_2314);
    assert_eq!(rejected(&mut a), (0, UC, 0));
    assert_eq!(seek(&mut b), (0x108, END, 0));
    assert_eq!(seek(&mut Other(&mut b, PATHS)), CU_BUSY);
    assert_eq!(seek(&mut Other(&mut a, PATHS)), CU_BUSY);
    assert_eq!(sense_byte_0(&mut a), ((0x108, END, 0), 0x80));
    assert_eq!(b.owed_from(PATHS), 0);
    assert_eq!(a.owed_from(PATHS), unit::CONTROL_UNIT_END);
    assert_eq!(b.owed_from(LOCAL), 0);
}

/// The holder's TEST I/O and No-op keep the connection; a system reset of
/// its interface ends it as its Sense does (Q1).
#[test]
fn the_holders_no_op_and_reset() {
    let (mut a, mut b) = two_on_one_director(IBM_3350);
    assert_eq!(rejected(&mut a), (0, UC, 0));
    assert_eq!(a.busy_elsewhere(), 0);
    let (s, _) = run(&mut a, &[ccw(0x03, 0, 0, 1)], &[]);
    assert_eq!(ending(s).1, END);
    assert_eq!(seek(&mut b), CU_BUSY);
    a.reset();
    assert_eq!(Device::status(&mut b), Some(unit::CONTROL_UNIT_END));
    assert_eq!(seek(&mut b), (0x108, END, 0));
}

/// Through the other storage director of the string (D198) nothing is
/// held but the drive with the unit check, busy alone by its contingent
/// allegiance: each director keeps its own connection.
#[test]
fn the_other_storage_director() {
    let (x, y) = (Sd::new(), Sd::new());
    let mut a = shared(IBM_3380).with_routes(vec![x.on(1), y.on(3)]);
    let mut b = shared(IBM_3380).with_routes(vec![x.on(1), y.on(3)]);
    assert_eq!(rejected(&mut a), (0, UC, 0));
    assert_eq!(seek(&mut b), CU_BUSY);
    assert_eq!(seek(&mut Other(&mut b, PATHS)), (0x108, END, 0));
    assert_eq!(seek(&mut Other(&mut a, PATHS)), BUSY);
}
