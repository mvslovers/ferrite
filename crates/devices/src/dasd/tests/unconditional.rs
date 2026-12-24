//! Unconditional Reserve and another interface's program, reservation and
//! contingent allegiance (D215): the interruption lost between the
//! program's commands ([3880] p. 4-67; [3990] 4.12.3), and on the 3990 the
//! unit check of Chain UR-ed (2.3.5, Table 8; format 3, message F).

use super::paths::{BUSY, CLIENT, CU_BUSY, ESTABLISH, SYSTEM_A, Sd, ending, seek, shared, spid};
use super::*;
use ferrite_ccw::PATHS;

const UC: u8 = unit::UNIT_CHECK;
/// Format 3, message F: "Allegiance terminated because of a Reset
/// Allegiance or an Unconditional Reserve command on another channel"
/// ([3990] Table 90).
const MESSAGE_3F: (u8, u8) = (EQUIPMENT_CHECK, 0x3F);

/// The drives that take Unconditional Reserve: the 3350, 3375 and 3380 on
/// the 3880 with a channel-switch feature, the 3390 on the 3990.
fn reserving() -> [Geometry; 4] {
    [IBM_3350, IBM_3375, IBM_3380, IBM_3390]
}

/// A command alone from `d`, its 32 sense bytes or data at X'2000' (SLI):
/// its ending and the bytes stored.
fn alone(d: &mut dyn Device, command: u8) -> ((u32, u8, u8), Vec<u8>) {
    let (s, mem) = run(d, &[ccw(command, 0x2000, SLI, 32)], &[]);
    (ending(s), bytes(&mem, 0x2000, 32))
}

/// Unconditional Reserve with Device Release chained to it, from `d`: the
/// drive taken and given free again. Its ending, and the sense bytes the
/// Unconditional Reserve transferred.
fn take(d: &mut dyn Device) -> ((u32, u8, u8), Vec<u8>) {
    let (s, mem) = run(
        d,
        &[ccw(0x14, 0x2000, CC | SLI, 32), ccw(0x94, 0x2100, SLI, 32)],
        &[],
    );
    (ending(s), bytes(&mem, 0x2000, 32))
}

/// Sense bytes 0 and 7 that `d` reads next.
fn read(d: &mut dyn Device) -> (u8, u8) {
    let s = sense(d);
    (s[0], s[7])
}

/// A Seek of `interface`'s program, which goes on: its program is in
/// progress between its commands.
fn begin(d: &mut Drive, interface: Interface) {
    let status = d.execute_from(interface, 0x07, &mut Bytes(seek_arg(0, 1)));
    assert_ne!(status & unit::CHANNEL_END, 0);
    let _ = d.deferred();
}

/// A program that lost its interruption to an Unconditional Reserve is
/// past initial selection: while another drive's unit check holds the
/// storage director (D217), its next command still gets no status, and
/// its channel waits, not busy and status modifier.
#[test]
fn a_program_between_its_commands_and_the_storage_director() {
    let director = Director::new();
    let mut d = shared(IBM_3350).with_director(std::sync::Arc::clone(&director));
    let mut e = shared(IBM_3350).with_director(director);
    begin(&mut d, PATHS);
    assert_eq!(alone(&mut d, 0x14).0, (0x108, END, 0));
    let (s, _) = run(&mut e, &[ccw(0xFF, 0x2000, SLI, 1)], &[]);
    assert_eq!(ending(s), (0, UC, 0));
    assert_eq!(seek(&mut Other(&mut e, PATHS)), CU_BUSY);
    assert_eq!(d.execute_from(PATHS, 0x06, &mut Bytes(Vec::new())), 0);
    assert!(Other(&mut d, PATHS).waiting());
}

/// D215 Q1: another interface's program between its commands, when an
/// Unconditional Reserve takes the drive, loses its interruption ("If
/// the device is disconnected between chained commands, an interrupt will
/// be lost", [3880] p. 4-67; [3990] 4.12.3): its next command gets no
/// status, and its channel waits at it until the program is halted. Its
/// next program is busy while the drive is reserved to the other
/// interface. On the 3880 it then runs as any other (D215 Q3); on the 3990
/// its first command ends with unit check alone, format 3, message F (Q2).
#[test]
fn a_program_between_its_commands() {
    for g in reserving() {
        let name = g.name;
        let on_3990 = g.control == StorageControl::S3990;
        let mut d = shared(g);
        begin(&mut d, PATHS);
        assert_eq!(alone(&mut d, 0x14).0, (0x108, END, 0), "{name}");
        // No status, as often as the command is given, and the channel
        // waits.
        for _ in 0..2 {
            let status = d.execute_from(PATHS, 0x06, &mut Bytes(Vec::new()));
            assert_eq!(status, 0, "{name}");
        }
        assert!(Other(&mut d, PATHS).waiting(), "{name}");
        // HALT I/O ends it (the channel ends the chain); the next program
        // is busy, the drive reserved here, and owed a device end.
        d.chain_end_from(PATHS);
        assert!(!Other(&mut d, PATHS).waiting(), "{name}");
        assert_eq!(seek(&mut Other(&mut d, PATHS)), BUSY, "{name}");
        assert_eq!(alone(&mut d, 0x94).0, (0x108, END, 0), "{name}");
        assert_eq!(d.owed_from(PATHS), unit::DEVICE_END, "{name}");
        if on_3990 {
            assert_eq!(seek(&mut Other(&mut d, PATHS)), (0, UC, 0), "{name}");
            assert_eq!(read(&mut Other(&mut d, PATHS)), MESSAGE_3F, "{name}");
        }
        assert_eq!(seek(&mut Other(&mut d, PATHS)), (0x108, END, 0), "{name}");
        // The drive's own channel: its program waits at the command
        // (Device::waiting), and HALT I/O ends it with channel end and
        // device end.
        Device::execute(&mut d, 0x07, &mut Bytes(seek_arg(0, 1)));
        let _ = d.deferred();
        assert_eq!(take(&mut Other(&mut d, PATHS)).0, (0x110, END, 0), "{name}");
        let mem = MainStorage::new(64 * 1024);
        mem.write(0x100, &ccw(0x06, 0x2000, SLI, 8)).unwrap();
        let Start::Waiting(w) = start(&mem, 0x100, &mut d) else {
            panic!("{name}: the lost interruption")
        };
        assert!(Device::waiting(&mut d), "{name}");
        let c = ferrite_ccw::halt(w, &mut d);
        assert_eq!((c.ccw_address, c.unit), (0x108, END), "{name}");
        assert!(!Device::waiting(&mut d), "{name}");
        if on_3990 {
            assert_eq!(seek(&mut d), (0, UC, 0), "{name}");
            assert_eq!(read(&mut d), MESSAGE_3F, "{name}");
        }
        assert_eq!(seek(&mut d), (0x108, END, 0), "{name}");
        // A system reset of the interface ends the wait as well.
        begin(&mut d, PATHS);
        assert_eq!(take(&mut d).0, (0x110, END, 0), "{name}");
        assert_eq!(
            d.execute_from(PATHS, 0x06, &mut Bytes(Vec::new())),
            0,
            "{name}"
        );
        d.reset_from(PATHS);
        assert!(!Other(&mut d, PATHS).waiting(), "{name}");
        assert_eq!(seek(&mut Other(&mut d, PATHS)), (0x108, END, 0), "{name}");
        // A program whose last command ended, its chain end still to come,
        // loses nothing: there is no command left.
        begin(&mut d, PATHS);
        assert_eq!(take(&mut d).0, (0x110, END, 0), "{name}");
        d.chain_end_from(PATHS);
        assert!(!Other(&mut d, PATHS).waiting(), "{name}");
    }
}

/// D215 Q2 and Q3: a reservation the Unconditional Reserve reset, with no
/// program of its interface in progress. The 3990: "Unit check will be
/// pending to the next Start I/O" ([3990] 4.12.3), presented once the
/// drive is free to it; Set and Sense Path Group ID are accepted and keep
/// it, a Sense gets the unit check too (Table 8, SNS (2)), Device Reserve,
/// Device Release and Unconditional Reserve are accepted and transfer its
/// sense. The 3880: the reservation moves, and nothing more.
#[test]
fn a_reservation_reset() {
    for g in reserving() {
        let name = g.name;
        let on_3990 = g.control == StorageControl::S3990;
        // The next command a Seek, a Sense, a Device Reserve, and a Sense
        // Path Group ID where the drive has dynamic path selection.
        let dps = !matches!(name, "3350" | "3375");
        for next in [0x07, 0x04, 0xB4, 0x34] {
            if next == 0x34 && !dps {
                continue;
            }
            let mut d = shared(g);
            assert_eq!(alone(&mut Other(&mut d, PATHS), 0xB4).0.1, END, "{name}");
            assert_eq!(alone(&mut d, 0x14).0, (0x108, END, 0), "{name}");
            assert_eq!(seek(&mut Other(&mut d, PATHS)), BUSY, "{name}");
            assert_eq!(alone(&mut d, 0x94).0, (0x108, END, 0), "{name}");
            let (ended, b) = alone(&mut Other(&mut d, PATHS), next);
            let name = format!("{name} {next:02X}");
            match next {
                0x07 | 0x04 if on_3990 => {
                    assert_eq!(ended, (0, UC, 0), "{name}");
                    assert_eq!(read(&mut Other(&mut d, PATHS)), MESSAGE_3F, "{name}");
                }
                0x34 if on_3990 => {
                    assert_eq!(ended, (0x108, END, 0), "{name}");
                    assert_eq!(seek(&mut Other(&mut d, PATHS)), (0, UC, 0), "{name}");
                    assert_eq!(read(&mut Other(&mut d, PATHS)), MESSAGE_3F, "{name}");
                }
                0xB4 if on_3990 => {
                    assert_eq!(ended, (0x108, END, 0), "{name}");
                    assert_eq!((b[0], b[7]), MESSAGE_3F, "{name}");
                }
                _ => {
                    assert_eq!(ended.1, END, "{name}");
                    if next != 0x34 {
                        assert_eq!((b[0], b[7]), (0, 0), "{name}");
                    }
                    assert_eq!(read(&mut Other(&mut d, PATHS)), (0, 0), "{name}");
                }
            }
            if next == 0xB4 {
                assert_eq!(alone(&mut Other(&mut d, PATHS), 0x94).0.1, END, "{name}");
            }
            assert_eq!(seek(&mut Other(&mut d, PATHS)), (0x108, END, 0), "{name}");
            assert_eq!(seek(&mut d), (0x108, END, 0), "{name}");
        }
    }
}

/// D215 Q2 and Q3: another interface's contingent allegiance, its sense
/// not read. The 3990's Unconditional Reserve "resets contingent
/// allegiance for the affected device for all interfaces" and transfers
/// its own interface's sense, none; the other interface's Sense ends with
/// unit check, and the next reads message F ([3990] 4.12.3). The 3880's
/// storage director stays with the unit check (D217), so the
/// Unconditional Reserve comes through the drive's other director (D198):
/// it reads the drive's sense bytes as they are (N41), and the other
/// interface's Sense reads nothing more. Through the same director it is
/// busy with status modifier.
#[test]
fn a_contingent_allegiance_reset() {
    for g in reserving() {
        let name = g.name;
        if g.control != StorageControl::S3990 {
            let mut d = shared(g);
            assert_eq!(
                alone(&mut Other(&mut d, PATHS), 0xFF).0,
                (0, UC, 0),
                "{name}"
            );
            assert_eq!(take(&mut d).0, CU_BUSY, "{name}");
        }
        let (x, y) = (Sd::new(), Sd::new());
        let mut d = shared(g).with_routes(vec![x.on(1), y.on(3)]);
        assert_eq!(
            alone(&mut Other(&mut d, PATHS), 0xFF).0,
            (0, UC, 0),
            "{name}"
        );
        let ((_, unit, _), b) = take(&mut d);
        assert_eq!(unit, END, "{name}");
        if g.control == StorageControl::S3990 {
            assert_eq!((b[0], b[7]), (0, 0), "{name}");
            assert_eq!(
                alone(&mut Other(&mut d, PATHS), 0x04).0,
                (0, UC, 0),
                "{name}"
            );
            assert_eq!(read(&mut Other(&mut d, PATHS)), MESSAGE_3F, "{name}");
        } else {
            assert_eq!(b[0], COMMAND_REJECT, "{name}");
            assert_eq!(read(&mut Other(&mut d, PATHS)), (0, 0), "{name}");
        }
        assert_eq!(seek(&mut Other(&mut d, PATHS)), (0x108, END, 0), "{name}");
    }
}

/// D215 Q2: a path group's reservation owes Chain UR-ed's unit check once,
/// to the first member that gives a command; another interface idle and
/// not reserved sees no effect.
#[test]
fn the_reservation_of_a_group() {
    for g in [IBM_3390, on_3990(IBM_3380)] {
        let name = g.name;
        let mut d = shared(g);
        for i in [PATHS, CLIENT] {
            assert_eq!(
                spid(&mut Other(&mut d, i), ESTABLISH, SYSTEM_A).1,
                END,
                "{name}"
            );
        }
        assert_eq!(alone(&mut Other(&mut d, PATHS), 0xB4).0.1, END, "{name}");
        assert_eq!(take(&mut d).0, (0x110, END, 0), "{name}");
        assert_eq!(seek(&mut Other(&mut d, CLIENT)), (0, UC, 0), "{name}");
        assert_eq!(read(&mut Other(&mut d, CLIENT)), MESSAGE_3F, "{name}");
        assert_eq!(seek(&mut Other(&mut d, PATHS)), (0x108, END, 0), "{name}");
        // Idle and not reserved: no effect.
        assert_eq!(take(&mut Other(&mut d, PATHS)).0, (0x110, END, 0), "{name}");
        assert_eq!(seek(&mut d), (0x108, END, 0), "{name}");
        assert_eq!(seek(&mut Other(&mut d, CLIENT)), (0x108, END, 0), "{name}");
        // A member's Unconditional Reserve takes nothing from its own
        // group: the member that reserved for it is owed nothing.
        assert_eq!(alone(&mut Other(&mut d, PATHS), 0xB4).0.1, END, "{name}");
        assert_eq!(
            alone(&mut Other(&mut d, CLIENT), 0x14).0,
            (0x108, END, 0),
            "{name}"
        );
        assert_eq!(seek(&mut Other(&mut d, PATHS)), (0x108, END, 0), "{name}");
        let (ended, b) = alone(&mut Other(&mut d, CLIENT), 0x94);
        assert_eq!((ended, b[0], b[7]), ((0x108, END, 0), 0, 0), "{name}");
        // Beside the hold of the interface that reserved, Sense Path Group
        // ID runs, and the unit check stays owed (Table 8).
        assert_eq!(alone(&mut Other(&mut d, PATHS), 0xB4).0.1, END, "{name}");
        assert_eq!(alone(&mut d, 0x14).0, (0x108, END, 0), "{name}");
        assert_eq!(
            alone(&mut Other(&mut d, CLIENT), 0x34).0,
            (0x108, END, 0),
            "{name}"
        );
        assert_eq!(alone(&mut d, 0x94).0, (0x108, END, 0), "{name}");
        assert_eq!(seek(&mut Other(&mut d, CLIENT)), (0, UC, 0), "{name}");
        assert_eq!(read(&mut Other(&mut d, CLIENT)), MESSAGE_3F, "{name}");
        assert_eq!(seek(&mut Other(&mut d, PATHS)), (0x108, END, 0), "{name}");
    }
}

/// D215 Q4: while a writer commits another interface's program,
/// Unconditional Reserve is busy and owed a device end, as Reset
/// Allegiance is (N69): the commit is an asynchronous operation it does
/// not end ([3990] 4.12.3). Its own interface's commit does not hold it.
#[test]
fn a_commit_in_progress() {
    for g in reserving() {
        let name = g.name;
        let mut d = shared(g);
        d.holders.committing = Some(PATHS);
        assert_eq!(alone(&mut d, 0x14).0, BUSY, "{name}");
        d.holders.committing = None;
        d.holders.release();
        assert_eq!(d.owed_from(LOCAL), unit::DEVICE_END, "{name}");
        d.holders.committing = Some(LOCAL);
        assert_eq!(take(&mut d).0, (0x110, END, 0), "{name}");
        d.holders.committing = None;
    }
}

/// D198 Q4: Unconditional Reserve through one control unit has D215's
/// effects on the interfaces through the other, as the drive keeps a
/// program's state per interface. A 3380 on two 3880s, its own channel 1
/// through X, channel 3 through Y: the program of channel 3 between its
/// commands waits with no status until HALT I/O, then is busy while the
/// drive is reserved through X, and owed its device end. A 3380 on a
/// 3990's two storage directors, its group of channel 1 through X and
/// channel 3 through Y: message F goes once to each interface through Y
/// outside the group whose reservation or program the Unconditional
/// Reserve through X ended, and none to the group's member through Y.
#[test]
fn across_two_control_units() {
    let (x, y) = (Sd::new(), Sd::new());
    let mut d = shared(IBM_3380).with_routes(vec![x.on(1), y.on(3)]);
    begin(&mut d, PATHS);
    assert_eq!(alone(&mut d, 0x14).0, (0x108, END, 0));
    assert_eq!(d.execute_from(PATHS, 0x06, &mut Bytes(Vec::new())), 0);
    assert!(Other(&mut d, PATHS).waiting());
    d.chain_end_from(PATHS);
    assert!(!Other(&mut d, PATHS).waiting());
    assert_eq!(seek(&mut Other(&mut d, PATHS)), BUSY);
    assert_eq!(alone(&mut d, 0x94).0, (0x108, END, 0));
    assert_eq!(d.owed_from(PATHS), unit::DEVICE_END);
    assert_eq!(seek(&mut Other(&mut d, PATHS)), (0x108, END, 0));

    // Channels 1 and 2 through X, 3 and 4 through Y.
    let (x, y) = (Sd::new(), Sd::new());
    let mut d = shared(on_3990(IBM_3380)).with_routes(vec![x.on(1), x.on(2), y.on(3), y.on(4)]);
    let (member, outside) = (PATHS + 1, PATHS + 2);
    for i in [LOCAL, member] {
        assert_eq!(spid(&mut Other(&mut d, i), ESTABLISH, SYSTEM_A).1, END);
    }
    // Channel 4's reservation, taken through X.
    assert_eq!(alone(&mut Other(&mut d, outside), 0xB4).0.1, END);
    assert_eq!(take(&mut d).0, (0x110, END, 0));
    assert_eq!(seek(&mut Other(&mut d, member)), (0x108, END, 0));
    assert_eq!(seek(&mut Other(&mut d, outside)), (0, UC, 0));
    assert_eq!(read(&mut Other(&mut d, outside)), MESSAGE_3F);
    assert_eq!(seek(&mut Other(&mut d, outside)), (0x108, END, 0));
    // Channel 4's program between its commands.
    begin(&mut d, outside);
    assert_eq!(take(&mut d).0, (0x110, END, 0));
    assert_eq!(d.execute_from(outside, 0x06, &mut Bytes(Vec::new())), 0);
    d.chain_end_from(outside);
    assert_eq!(seek(&mut Other(&mut d, member)), (0x108, END, 0));
    assert_eq!(seek(&mut Other(&mut d, outside)), (0, UC, 0));
    assert_eq!(read(&mut Other(&mut d, outside)), MESSAGE_3F);
    assert_eq!(seek(&mut Other(&mut d, outside)), (0x108, END, 0));
}
