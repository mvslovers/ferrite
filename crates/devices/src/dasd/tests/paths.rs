//! Path groups (D212): Set Path Group ID, Sense Path Group ID and Suspend
//! Multipath Reconnection on the drives with dynamic path selection, their
//! groups and the reservations of a group, byte for byte.

use super::*;
use ferrite_ccw::PATHS;

const UC: u8 = unit::UNIT_CHECK;
const IL: u8 = channel::INCORRECT_LENGTH;
const SPID: u8 = 0xAF;
const SNID: u8 = 0x34;
const SMR: u8 = 0x5B;
/// Set Path Group ID's twelve bytes.
const ARG: u64 = 0x1000;
/// Where Sense Path Group ID stores.
const OUT: u32 = 0x2000;
/// Establish, disband and resign in single-path mode (byte 0).
pub(super) const ESTABLISH: u8 = 0x00;
const DISBAND: u8 = 0x20;
const RESIGN: u8 = 0x40;
/// Multipath mode, byte 0 bit 0.
const MULTIPATH: u8 = 0x80;
/// Another CPC's connection to the drive (D135).
pub(super) const CLIENT: Interface = 1;

/// The path group ID of system A and of system B.
pub(super) const SYSTEM_A: [u8; 11] = *b"SYSTEM-A-01";
const SYSTEM_B: [u8; 11] = *b"SYSTEM-B-02";

/// A drive of `g` at drive 1, empty, with a channel-switch feature where
/// its storage control has one.
pub(super) fn drive_of(g: Geometry) -> Drive {
    let header = Header {
        heads: g.heads.into(),
        track_size: match g.image_type {
            0x90 => 56_832,
            0x80 => 47_616,
            0x75 => 35_840,
            0x50 => 19_456,
            _ => 13_312,
        },
        device_type: g.image_type,
        serial: *b"000000000001",
    };
    let image = CkdImage::create(Cursor::new(Vec::new()), header, 3).unwrap();
    Dasd::new(image, g, 1).unwrap().with_channel_switch()
}

/// The 3380 D, J and K on the 3880 with the attachment they need.
fn on_the_3880(id: &str) -> Geometry {
    let model = MODELS_3380.iter().find(|m| m.id == id).unwrap();
    let attachment = match id {
        "J" | "K" => Attachment3380::Feature3005,
        _ => Attachment3380::Extended,
    };
    on_3880_3380(model, attachment).unwrap()
}

/// Every drive with dynamic path selection: the 3380 A, D, E, J and K on
/// the 3880, the 3380 and the 3390 on the 3990.
fn with_dps() -> Vec<Geometry> {
    vec![
        IBM_3380,
        on_the_3880("D"),
        on_the_3880("E"),
        on_the_3880("J"),
        on_the_3880("K"),
        on_3990(IBM_3380),
        IBM_3390,
    ]
}

/// Set Path Group ID's bytes.
fn spid_bytes(byte0: u8, id: [u8; 11]) -> Vec<u8> {
    let mut b = vec![byte0];
    b.extend(id);
    b
}

/// The ending of a program, its CSW's address, unit and channel status;
/// address 0 when it was not started or ended at initial selection.
pub(super) fn ending(s: Start) -> (u32, u8, u8) {
    match s {
        Start::Rejected { unit, channel } | Start::Immediate { unit, channel, .. } => {
            (0, unit, channel)
        }
        s => csw(s),
    }
}

/// Set Path Group ID alone from `d` (an interface's view of the drive).
pub(super) fn spid(d: &mut dyn Device, byte0: u8, id: [u8; 11]) -> (u32, u8, u8) {
    let (s, _) = run(
        d,
        &[ccw(SPID, ARG as u32, 0, 12)],
        &[(ARG, &spid_bytes(byte0, id))],
    );
    ending(s)
}

/// Sense Path Group ID alone from `d`: its ending and its twelve bytes.
fn snid(d: &mut dyn Device) -> ((u32, u8, u8), Vec<u8>) {
    let (s, mem) = run(d, &[ccw(SNID, OUT, 0, 12)], &[]);
    (ending(s), bytes(&mem, u64::from(OUT), 12))
}

/// Sense Path Group ID's twelve bytes: the path state and the ID.
fn state(byte0: u8, id: Option<[u8; 11]>) -> Vec<u8> {
    let mut b = vec![byte0];
    b.extend(id.unwrap_or([0; 11]));
    b
}

/// Sense bytes 0 and 7 of the sense the interface `d` reads next.
fn rejected_with(d: &mut dyn Device) -> (u8, u8) {
    let s = sense(d);
    (s[0], s[7])
}

/// A drive reached through several interfaces (D135): it learns whom to
/// tell of device ends due, so that its own channel runs D135's path.
pub(super) fn shared(g: Geometry) -> Drive {
    let mut d = drive_of(g);
    d.on_due(std::sync::Arc::new(|_| {}));
    d
}

/// Seek to cylinder 0, head 1 from `d`: its ending.
pub(super) fn seek(d: &mut dyn Device) -> (u32, u8, u8) {
    let (s, _) = run(d, &[ccw(0x07, 0x1800, 0, 6)], &[(0x1800, &seek_arg(0, 1))]);
    ending(s)
}

/// BUSY alone, the drive held by another interface.
pub(super) const BUSY: (u32, u8, u8) = (0, unit::BUSY, 0);

/// The busy of a storage director held by a contingent connection (D217):
/// busy and status modifier, X'50'.
pub(super) const CU_BUSY: (u32, u8, u8) = (0, unit::BUSY | unit::STATUS_MODIFIER, 0);

/// Set Path Group ID and Sense Path Group ID on every drive with dynamic
/// path selection ([3880] pp. 4-20, 4-21, 4-60, 4-61; [3990] 4.12.5,
/// 4.12.6): no ID before the first Set Path Group ID; establish makes the
/// interface grouped (X'C0'), resign ungrouped with its ID (X'80'),
/// disband from an ungrouped interface changes nothing; the multipath bit
/// is kept and shown (bit 4, D212 Q7).
#[test]
fn set_and_sense_path_group_id() {
    for g in with_dps() {
        let mut d = drive_of(g);
        let name = g.name;
        assert_eq!(snid(&mut d), ((0x108, END, 0), state(0x00, None)), "{name}");
        assert_eq!(spid(&mut d, ESTABLISH, SYSTEM_A), (0x108, END, 0), "{name}");
        assert_eq!(snid(&mut d).1, state(0xC0, Some(SYSTEM_A)), "{name}");
        assert_eq!(spid(&mut d, RESIGN, SYSTEM_A), (0x108, END, 0), "{name}");
        assert_eq!(snid(&mut d).1, state(0x80, Some(SYSTEM_A)), "{name}");
        assert_eq!(spid(&mut d, DISBAND, SYSTEM_A), (0x108, END, 0), "{name}");
        assert_eq!(snid(&mut d).1, state(0x80, Some(SYSTEM_A)), "{name}");
        // A system reset zeroes the ID (D212 Q5).
        Device::reset(&mut d);
        assert_eq!(snid(&mut d).1, state(0x00, None), "{name}");
        assert_eq!(
            spid(&mut d, MULTIPATH | ESTABLISH, SYSTEM_B),
            (0x108, END, 0),
            "{name}"
        );
        assert_eq!(snid(&mut d).1, state(0xC8, Some(SYSTEM_B)), "{name}");
        // Suspend Multipath Reconnection: channel end and device end, an
        // immediate command to the channel, and nothing changed (D212 Q6).
        let (s, _) = run(&mut d, &[ccw(SMR, 0, SLI, 1)], &[]);
        assert_eq!(ending(s), (0, END, 0), "{name}");
        assert_eq!(snid(&mut d).1, state(0xC8, Some(SYSTEM_B)), "{name}");
    }
}

/// The drives without dynamic path selection keep rejecting the three
/// commands as invalid ([3880] p. 12-1; D212 Q1), unchanged.
#[test]
fn without_dynamic_path_selection() {
    for g in [
        IBM_3350,
        on_3880(IBM_3330),
        IBM_3375,
        IBM_3330,
        with_speed_matching_buffer(IBM_3375),
    ] {
        for command in [SPID, SNID, SMR] {
            let mut d = drive_of(g);
            let (s, _) = run(
                &mut d,
                &[ccw(command, ARG as u32, 0, 12)],
                &[(ARG, &spid_bytes(0, SYSTEM_A))],
            );
            let name = format!("{} {command:02X}", g.name);
            assert_eq!(ending(s), (0, UC, 0), "{name}");
            assert_eq!(rejected_with(&mut d), (COMMAND_REJECT, 0x01), "{name}");
        }
    }
}

/// Set Path Group ID's checks ([3990] 4.12.5; [0274] 2.12.5; N116's
/// order): fewer than 12 bytes message 3; bits 1-2 '11', bits 3-7 not
/// zero, an ID of zeros, another ID or another mode than the interface's
/// message 4; each after the data, with channel end and device end; and
/// nothing changed.
#[test]
fn set_path_group_id_rejects() {
    for g in [IBM_3380, on_3990(IBM_3380)] {
        let name = g.name;
        let mut d = drive_of(g);
        let (s, _) = run(
            &mut d,
            &[ccw(SPID, ARG as u32, SLI, 11)],
            &[(ARG, &spid_bytes(0, SYSTEM_A))],
        );
        assert_eq!(ending(s), (0x108, END | UC, 0), "{name}");
        assert_eq!(rejected_with(&mut d), (COMMAND_REJECT, 0x03), "{name}");
        for (byte0, id) in [
            (0x60, SYSTEM_A),
            (0x01, SYSTEM_A),
            (0x10, SYSTEM_A),
            (0, [0; 11]),
        ] {
            assert_eq!(
                spid(&mut d, byte0, id),
                (0x108, END | UC, 0),
                "{name} {byte0:02X}"
            );
            assert_eq!(rejected_with(&mut d), (COMMAND_REJECT, 0x04), "{name}");
        }
        assert_eq!(snid(&mut d).1, state(0x00, None), "{name}");
        assert_eq!(spid(&mut d, ESTABLISH, SYSTEM_A), (0x108, END, 0), "{name}");
        for (byte0, id) in [
            (ESTABLISH, SYSTEM_B),
            (MULTIPATH, SYSTEM_A),
            (RESIGN, SYSTEM_B),
        ] {
            assert_eq!(
                spid(&mut d, byte0, id),
                (0x108, END | UC, 0),
                "{name} {byte0:02X}"
            );
            assert_eq!(rejected_with(&mut d), (COMMAND_REJECT, 0x04), "{name}");
        }
        assert_eq!(snid(&mut d).1, state(0xC0, Some(SYSTEM_A)), "{name}");
        // More than twelve bytes: the channel's incorrect length.
        let (s, _) = run(
            &mut d,
            &[ccw(SPID, ARG as u32, 0, 13)],
            &[(ARG, &spid_bytes(0, SYSTEM_A))],
        );
        assert_eq!(ending(s), (0x108, END, IL), "{name}");
    }
}

/// The chain (D212 Q6): Set and Sense Path Group ID only first, or right
/// after a first Suspend Multipath Reconnection, else message 2 in initial
/// status; a command chained to them is rejected with message 2; Suspend
/// Multipath Reconnection anywhere but in a Locate Record's domain, and
/// with a count but no SLI what the channel makes of an immediate command
/// (no incorrect length, GA22-7000-10 p. 13-41; N116).
#[test]
fn the_chain() {
    for g in [IBM_3380, on_3990(IBM_3380), IBM_3390] {
        let name = g.name;
        let mut d = drive_of(g);
        let arg = spid_bytes(ESTABLISH, SYSTEM_A);
        for first in [0x03, SMR] {
            let (s, _) = run(
                &mut d,
                &[
                    ccw(0x03, 0, CC, 1),
                    ccw(first, 0, CC | SLI, 1),
                    ccw(SPID, ARG as u32, 0, 12),
                ],
                &[(ARG, &arg)],
            );
            assert_eq!(ending(s), (0x118, UC, 0), "{name} {first:02X}");
            assert_eq!(rejected_with(&mut d), (COMMAND_REJECT, 0x02), "{name}");
        }
        assert_eq!(snid(&mut d).1, state(0x00, None), "{name}");
        for chained in [0x03, SNID, 0x04] {
            let (s, _) = run(
                &mut d,
                &[ccw(SPID, ARG as u32, CC, 12), ccw(chained, OUT, SLI, 12)],
                &[(ARG, &arg)],
            );
            assert_eq!(ending(s), (0x110, UC, 0), "{name} {chained:02X}");
            assert_eq!(rejected_with(&mut d), (COMMAND_REJECT, 0x02), "{name}");
        }
        // Each Set Path Group ID before was done.
        assert_eq!(snid(&mut d).1, state(0xC0, Some(SYSTEM_A)), "{name}");
        let (s, mem) = run(
            &mut d,
            &[ccw(SMR, 0, CC | SLI, 1), ccw(SNID, OUT, 0, 12)],
            &[],
        );
        assert_eq!(ending(s), (0x110, END, 0), "{name}");
        assert_eq!(bytes(&mem, u64::from(OUT), 12), state(0xC0, Some(SYSTEM_A)));
        let (s, _) = run(&mut d, &[ccw(SMR, 0, 0, 1)], &[]);
        assert_eq!(ending(s), (0, END, 0), "{name}");
        // After it, the program goes on.
        let (s, _) = run(
            &mut d,
            &[ccw(SMR, 0, CC | SLI, 1), ccw(0x07, 0x1800, 0, 6)],
            &[(0x1800, &seek_arg(0, 1))],
        );
        assert_eq!(ending(s), (0x110, END, 0), "{name}");
    }
    // In a Locate Record's domain: message 2 ([3990] 4.12.7).
    let mut d = drive_of(on_3990(IBM_3380));
    let (s, _) = run(
        &mut d,
        &[
            ccw(0x63, 0x1000, CC, 16),
            ccw(0x47, 0x1010, CC, 16),
            ccw(SMR, 0, SLI, 1),
        ],
        &[
            (0x1000, &super::eckd::dx(0x00, 0xC0, 0, (0, 0), (1, 14))),
            (0x1010, &super::eckd::lr(0x06, 0x00, 1, (0, 0), 1, 0xFF, 0)),
        ],
    );
    assert_eq!(ending(s), (0x118, UC, 0));
    assert_eq!(rejected_with(&mut d), (COMMAND_REJECT, 0x02));
}

/// The path group ID belongs to the interface at the storage control
/// (D212 Q2; [3880] p. 4-21): a drive of the same control unit sees the
/// ID another set, ungrouped (X'80'), and takes no other; another CPC's
/// connection has an ID of its own (N114).
#[test]
fn the_storage_controls_ids() {
    let ids = PathGroupIds::new();
    let mut a = shared(IBM_3380).with_path_group_ids(ids.clone());
    let mut b = shared(IBM_3380).with_path_group_ids(ids);
    assert_eq!(spid(&mut a, ESTABLISH, SYSTEM_A), (0x108, END, 0));
    assert_eq!(snid(&mut b).1, state(0x80, Some(SYSTEM_A)));
    assert_eq!(spid(&mut b, ESTABLISH, SYSTEM_B), (0x108, END | UC, 0));
    assert_eq!(rejected_with(&mut b), (COMMAND_REJECT, 0x04));
    // The further channel path has none yet; the other CPC neither.
    assert_eq!(snid(&mut Other(&mut b, PATHS)).1, state(0x00, None));
    assert_eq!(
        spid(&mut Other(&mut b, CLIENT), ESTABLISH, SYSTEM_B),
        (0x108, END, 0)
    );
    assert_eq!(snid(&mut Other(&mut a, CLIENT)).1, state(0x00, None));
    // The system reset of the drive's own channel, seen by one drive,
    // zeroes the storage control's ID.
    Device::reset(&mut a);
    assert_eq!(snid(&mut b).1, state(0x00, None));
    assert_eq!(
        snid(&mut Other(&mut b, CLIENT)).1,
        state(0xC0, Some(SYSTEM_B))
    );
}

/// The reservation of a group (D212 Q3, Q4, Q5; [3880] pp. 4-21, 4-22,
/// 4-65, 4-68; [3990] 2.7.1): reserved to the group, the drive is free to
/// its members and busy to any other interface; Resign leaves it to the
/// others, an Establish takes the interface back in, Disband leaves it to
/// the interface that disbands; Device Release from a member ends it; a
/// system reset takes one member out, and the last one's releases it.
#[test]
fn the_reservation_of_a_group() {
    for g in [IBM_3380, on_3990(IBM_3380)] {
        let name = g.name;
        let mut d = shared(g);
        assert_eq!(spid(&mut d, ESTABLISH, SYSTEM_A), (0x108, END, 0), "{name}");
        assert_eq!(
            spid(&mut Other(&mut d, PATHS), ESTABLISH, SYSTEM_A),
            (0x108, END, 0)
        );
        csw(run(&mut d, &[ccw(0xB4, 0x2000, 0, 24)], &[]).0);
        assert!(d.reserved());
        assert_eq!(seek(&mut Other(&mut d, PATHS)), (0x108, END, 0), "{name}");
        assert_eq!(seek(&mut Other(&mut d, CLIENT)), BUSY, "{name}");
        assert_eq!(snid(&mut d).1, state(0xF0, Some(SYSTEM_A)), "{name}");
        // The other CPC's Sense Path Group ID runs although the drive is
        // reserved to the group (D212 Q6).
        assert_eq!(
            snid(&mut Other(&mut d, CLIENT)),
            ((0x108, END, 0), state(0x20, None)),
            "{name}"
        );
        // Resign: the reservation stays with the drive's own channel.
        assert_eq!(
            spid(&mut Other(&mut d, PATHS), RESIGN, SYSTEM_A),
            (0x108, END, 0)
        );
        assert_eq!(seek(&mut Other(&mut d, PATHS)), BUSY, "{name}");
        assert_eq!(
            snid(&mut Other(&mut d, PATHS)).1,
            state(0xA0, Some(SYSTEM_A))
        );
        // Establish again: the group expanded, the reservation with it.
        assert_eq!(
            spid(&mut Other(&mut d, PATHS), ESTABLISH, SYSTEM_A),
            (0x108, END, 0)
        );
        assert_eq!(seek(&mut Other(&mut d, PATHS)), (0x108, END, 0), "{name}");
        // Disband from the further path: reserved to it alone.
        assert_eq!(
            spid(&mut Other(&mut d, PATHS), DISBAND, SYSTEM_A),
            (0x108, END, 0)
        );
        assert_eq!(seek(&mut d), BUSY, "{name}");
        assert_eq!(
            snid(&mut Other(&mut d, PATHS)).1,
            state(0xB0, Some(SYSTEM_A))
        );
        assert_eq!(snid(&mut d).1, state(0xA0, Some(SYSTEM_A)), "{name}");
        // Its release frees the drive.
        csw(run(&mut Other(&mut d, PATHS), &[ccw(0x94, 0x2000, 0, 24)], &[]).0);
        assert!(!d.reserved());
        assert_eq!(seek(&mut d), (0x108, END, 0), "{name}");
        // Both in the group again, the release from either ends it.
        for interface in [LOCAL, PATHS] {
            assert_eq!(
                spid(&mut Other(&mut d, interface), ESTABLISH, SYSTEM_A).1,
                END
            );
        }
        csw(run(&mut d, &[ccw(0xB4, 0x2000, 0, 24)], &[]).0);
        csw(run(&mut Other(&mut d, PATHS), &[ccw(0x94, 0x2000, 0, 24)], &[]).0);
        assert!(!d.reserved(), "{name}");
        // A system reset of one member leaves the reservation to the
        // other; the other's releases it ([3990] 2.7.1).
        csw(run(&mut Other(&mut d, PATHS), &[ccw(0xB4, 0x2000, 0, 24)], &[]).0);
        assert!(d.reset_from(LOCAL));
        assert!(d.reserved());
        assert_eq!(seek(&mut d), BUSY, "{name}");
        assert_eq!(snid(&mut d), ((0x108, END, 0), state(0x20, None)), "{name}");
        assert!(d.reset_from(PATHS));
        assert!(!d.reserved(), "{name}");
        assert_eq!(seek(&mut d), (0x108, END, 0), "{name}");
        // A selective reset changes nothing (D212 Q5): the channel's
        // halt reaches no drive's groups.
        assert_eq!(spid(&mut d, ESTABLISH, SYSTEM_A).1, END);
        assert_eq!(d.halt(), END);
        assert_eq!(snid(&mut d).1, state(0xC0, Some(SYSTEM_A)), "{name}");
    }
}

/// Unconditional Reserve from a member reserves the drive to its group
/// ([0274] 2.12.3; D212 Q4).
#[test]
fn unconditional_reserve_to_a_group() {
    let mut d = shared(IBM_3380);
    for interface in [LOCAL, PATHS] {
        assert_eq!(
            spid(&mut Other(&mut d, interface), ESTABLISH, SYSTEM_A).1,
            END
        );
    }
    csw(run(&mut Other(&mut d, CLIENT), &[ccw(0xB4, 0x2000, 0, 24)], &[]).0);
    assert_eq!(seek(&mut d), BUSY);
    csw(run(&mut d, &[ccw(0x14, 0x2000, 0, 24)], &[]).0);
    assert_eq!(seek(&mut Other(&mut d, PATHS)), (0x108, END, 0));
    assert_eq!(seek(&mut Other(&mut d, CLIENT)), BUSY);
}

/// Beside another interface's hold (D212 Q6; [3880] pp. 2-8, 4-20, 4-60):
/// Set and Sense Path Group ID run while another interface's program is
/// in progress or its unit check pending, without taking the drive; their
/// unit check's sense is the interface's own, for its next Sense, and the
/// other's stays; a command chained to them is rejected with message 2;
/// their end commits nothing of the other's program.
#[test]
fn beside_another_interfaces_hold() {
    let mut d = shared(IBM_3380);
    // The other CPC's program in progress, having written R0.
    let r0 = [0, 0, 0, 1, 0, 0, 0, 8, 0, 0, 0, 0, 0, 0, 0, 0];
    for (command, data) in [
        (0x1F, vec![0xC0]),
        (0x07, seek_arg(0, 1)),
        (0x39, vec![0, 0, 0, 1]),
        (0x15, r0.to_vec()),
    ] {
        let status = d.execute_from(CLIENT, command, &mut Bytes(data));
        assert_eq!(status & UC, 0, "{command:02X}");
        let _ = d.deferred();
    }
    assert!(d.wrote);
    assert_eq!(seek(&mut d), BUSY);
    assert_eq!(spid(&mut d, ESTABLISH, SYSTEM_A), (0x108, END, 0));
    assert_eq!(snid(&mut d).1, state(0xC0, Some(SYSTEM_A)));
    assert!(d.wrote, "the other's tracks are its own to commit");
    // Its unit check: the sense waits for this interface's next Sense.
    assert_eq!(spid(&mut d, ESTABLISH, SYSTEM_B), (0x108, END | UC, 0));
    let (s, _) = run(&mut d, &[ccw(SNID, OUT, CC, 12), ccw(0x03, 0, 0, 1)], &[]);
    assert_eq!(ending(s), (0x110, UC, 0));
    // The other CPC's program ends and commits; then this one's Sense.
    assert_eq!(d.commit_from(CLIENT), None);
    assert!(!d.wrote);
    d.chain_end_from(CLIENT);
    assert_eq!(rejected_with(&mut d), (COMMAND_REJECT, 0x02));
    // The other CPC's unit check pending. Through the same storage
    // director, which stays with it (D217), a Set Path Group ID here is
    // busy with status modifier, and control-unit end follows the sense.
    let unit_check = |e: &mut Drive| {
        let status = e.execute_from(CLIENT, 0x07, &mut Bytes(vec![0, 0, 0x7F, 0xFF, 0, 0]));
        assert_ne!(status & UC, 0);
        e.chain_end_from(CLIENT);
    };
    unit_check(&mut d);
    assert_eq!(spid(&mut d, ESTABLISH, [0; 11]), CU_BUSY);
    let theirs = sense(&mut Other(&mut d, CLIENT));
    assert_ne!(theirs[0], 0);
    // Beside the device end of the busy at the start, not taken here.
    assert_eq!(
        d.owed_from(LOCAL),
        unit::DEVICE_END | unit::CONTROL_UNIT_END
    );
    // Through another storage director (D198), a Set Path Group ID with a
    // zero ID here leaves it, and this interface's sense is its own.
    let mut d = shared(IBM_3380).with_routes(vec![Sd::new().on(1)]);
    unit_check(&mut d);
    assert_eq!(spid(&mut d, ESTABLISH, [0; 11]), (0x108, END | UC, 0));
    // Its own sense; byte 6 is the head the drive is at.
    let mine = sense(&mut Other(&mut d, CLIENT));
    assert_eq!((&mine[..6], &mine[7..]), (&theirs[..6], &theirs[7..]));
    assert_eq!(rejected_with(&mut Other(&mut d, CLIENT)).0, 0, "read once");
    assert_eq!(rejected_with(&mut d), (COMMAND_REJECT, 0x04));
}

/// Sense byte 4 of the 3380 on the 3880 (D212 Q8; [3880] pp. 12-7,
/// 12-8): the A, D and E with the dynamic path selection bit, the D and
/// E's bit 1, the spindle and actuator of the unit address's low four
/// bits; the J and K with the string address, the unit address's X'10'
/// bit, in bit 2 and no such bit.
#[test]
fn sense_byte_4_of_the_3380_on_the_3880() {
    for (g, unit, byte4) in [
        (IBM_3380, 0x60, 0x80),
        (IBM_3380, 0x6B, 0x8B),
        (on_the_3880("D"), 0x6B, 0xCB),
        (on_the_3880("E"), 0x75, 0xC5),
        (on_the_3880("J"), 0x7B, 0x2B),
        (on_the_3880("K"), 0x6B, 0x0B),
        (with_speed_matching_buffer(IBM_3380), 0x61, 0x81),
    ] {
        let mut d = drive_of(g).with_unit(unit);
        let (s, _) = run(&mut d, &[ccw(0xFF, 0, 0, 1)], &[]);
        assert_eq!(ending(s), (0, UC, 0), "{}", g.name);
        assert_eq!(sense(&mut d)[4], byte4, "{} at {unit:02X}", g.name);
    }
}

/// Reset Allegiance's 32 bytes: byte 0, byte 1 bit 2 (path group
/// identifiers supported) and in bytes 5-15 `id`.
fn allegiance(byte0: u8, id: [u8; 11]) -> Vec<u8> {
    let mut b = vec![0u8; 32];
    b[0] = byte0;
    b[1] = 0x20;
    b[5..16].copy_from_slice(&id);
    b
}

/// Reset Allegiance alone from `d`: its ending and its 32 bytes.
fn reset_allegiance(d: &mut dyn Device) -> ((u32, u8, u8), Vec<u8>) {
    let (s, mem) = run(d, &[ccw(0x44, OUT, 0, 32)], &[]);
    (ending(s), bytes(&mem, u64::from(OUT), 32))
}

/// Set Special Intercept Condition alone from `d` (Perform Subsystem
/// Function, order X'1B', flag byte X'00'): its ending and sense bytes 0,
/// 7 and 8.
fn intercept(d: &mut dyn Device) -> ((u32, u8, u8), (u8, u8, u8)) {
    let (s, _) = run(d, &[ccw(0x27, ARG as u32, 0, 2)], &[(ARG, &[0x1B, 0x00])]);
    let s = (ending(s), sense(d));
    (s.0, (s.1[0], s.1[7], s.1[8]))
}

/// Reset Allegiance's bytes 5-15 ([3990] 4.12.4, Table 46; D214 Q1): with
/// byte 0 bits 2-3 '01', the path group ID of the channel path or path
/// group the drive is reserved to, zeros if it has none; with '10' or
/// '00', zeros. A command chained to it is still rejected with message F.
#[test]
fn reset_allegiance_with_the_path_group_id() {
    for g in [on_3990(IBM_3380), IBM_3390] {
        let name = g.name;
        // Reserved to another interface without an ID: zeros.
        let mut d = shared(g);
        csw(run(&mut Other(&mut d, CLIENT), &[ccw(0xB4, 0x3000, 0, 24)], &[]).0);
        assert_eq!(
            reset_allegiance(&mut d),
            ((0x108, END, 0), allegiance(0x90, [0; 11])),
            "{name}"
        );
        // To another interface in a group: the group's ID; still nothing
        // reset, and a command chained to it rejected (message F, X'2F').
        let mut d = shared(g);
        assert_eq!(spid(&mut d, ESTABLISH, SYSTEM_A).1, END, "{name}");
        let client = &mut Other(&mut d, CLIENT);
        assert_eq!(spid(client, ESTABLISH, SYSTEM_B).1, END, "{name}");
        csw(run(client, &[ccw(0xB4, 0x3000, 0, 24)], &[]).0);
        assert_eq!(
            reset_allegiance(&mut d),
            ((0x108, END, 0), allegiance(0x90, SYSTEM_B)),
            "{name}"
        );
        let (s, mem) = run(&mut d, &[ccw(0x44, OUT, CC, 32), ccw(0x03, 0, 0, 1)], &[]);
        assert_eq!(ending(s), (0x110, UC, 0), "{name}");
        assert_eq!(
            bytes(&mem, u64::from(OUT), 32),
            allegiance(0x90, SYSTEM_B),
            "{name}"
        );
        assert!(d.reserved(), "{name}");
        csw(run(&mut Other(&mut d, CLIENT), &[ccw(0x94, 0x3000, 0, 24)], &[]).0);
        let s = sense(&mut d);
        assert_eq!((s[0], s[7], s[8]), (COMMAND_REJECT, 0x0F, 0x2F), "{name}");
        // Resigned, the interface keeps its ID: still given.
        let client = &mut Other(&mut d, CLIENT);
        assert_eq!(spid(client, RESIGN, SYSTEM_B).1, END, "{name}");
        csw(run(client, &[ccw(0xB4, 0x3000, 0, 24)], &[]).0);
        assert_eq!(snid(client).1, state(0xB0, Some(SYSTEM_B)), "{name}");
        assert_eq!(
            reset_allegiance(&mut d).1,
            allegiance(0x90, SYSTEM_B),
            "{name}"
        );
        csw(run(&mut Other(&mut d, CLIENT), &[ccw(0x94, 0x3000, 0, 24)], &[]).0);
        // Not reserved, or reserved to this interface: zeros, although
        // the interface has an ID.
        assert_eq!(
            reset_allegiance(&mut d),
            ((0x108, END, 0), allegiance(0x80, [0; 11])),
            "{name}"
        );
        csw(run(&mut d, &[ccw(0xB4, 0x3000, 0, 24)], &[]).0);
        assert_eq!(
            reset_allegiance(&mut d),
            ((0x108, END, 0), allegiance(0xA0, [0; 11])),
            "{name}"
        );
        // Reserved to the group of both channel paths: the other CPC is
        // given the group's ID.
        assert_eq!(
            spid(&mut Other(&mut d, PATHS), ESTABLISH, SYSTEM_A).1,
            END,
            "{name}"
        );
        assert_eq!(
            reset_allegiance(&mut Other(&mut d, CLIENT)),
            ((0x108, END, 0), allegiance(0x90, SYSTEM_A)),
            "{name}"
        );
        assert_eq!(
            reset_allegiance(&mut Other(&mut d, PATHS)).1,
            allegiance(0xA0, [0; 11]),
            "{name}"
        );
        // Whichever member reserved, the group's ID.
        csw(run(&mut d, &[ccw(0x94, 0x3000, 0, 24)], &[]).0);
        csw(run(&mut Other(&mut d, PATHS), &[ccw(0xB4, 0x3000, 0, 24)], &[]).0);
        assert_eq!(
            reset_allegiance(&mut Other(&mut d, CLIENT)).1,
            allegiance(0x90, SYSTEM_A),
            "{name}"
        );
        // After a system reset of both, the channel path reserves without
        // an ID: zeros, nothing left of the group's.
        csw(run(&mut d, &[ccw(0x94, 0x3000, 0, 24)], &[]).0);
        // Released before, neither reset ends a reservation.
        assert!(!d.reset_from(LOCAL), "{name}");
        assert!(!d.reset_from(PATHS), "{name}");
        csw(run(&mut d, &[ccw(0xB4, 0x3000, 0, 24)], &[]).0);
        assert_eq!(snid(&mut d).1, state(0x30, None), "{name}");
        assert_eq!(
            reset_allegiance(&mut Other(&mut d, CLIENT)),
            ((0x108, END, 0), allegiance(0x90, [0; 11])),
            "{name}"
        );
    }
}

/// Reset Allegiance at a further channel path of the CPC (D211) while the
/// drive is reserved to the drive's own channel path: '01' with that
/// path's ID, as for another CPC ([3990] 4.12.4, Table 46; D214 Q1); the
/// ID it kept after a Resign as well; after a system reset, zeros.
#[test]
fn reset_allegiance_at_a_further_channel_path() {
    for g in [on_3990(IBM_3380), IBM_3390] {
        let name = g.name;
        let mut d = shared(g);
        assert_eq!(spid(&mut d, ESTABLISH, SYSTEM_A).1, END, "{name}");
        csw(run(&mut d, &[ccw(0xB4, 0x3000, 0, 24)], &[]).0);
        let further = &mut Other(&mut d, PATHS);
        assert_eq!(
            reset_allegiance(further),
            ((0x108, END, 0), allegiance(0x90, SYSTEM_A)),
            "{name}"
        );
        assert_eq!(seek(further), BUSY, "{name}");
        assert_eq!(spid(&mut d, RESIGN, SYSTEM_A).1, END, "{name}");
        assert_eq!(snid(&mut d).1, state(0xB0, Some(SYSTEM_A)), "{name}");
        assert_eq!(
            reset_allegiance(&mut Other(&mut d, PATHS)).1,
            allegiance(0x90, SYSTEM_A),
            "{name}"
        );
        csw(run(&mut d, &[ccw(0x94, 0x3000, 0, 24)], &[]).0);
        assert!(!d.reset_from(LOCAL), "{name}");
        csw(run(&mut d, &[ccw(0xB4, 0x3000, 0, 24)], &[]).0);
        assert_eq!(
            reset_allegiance(&mut Other(&mut d, PATHS)).1,
            allegiance(0x90, [0; 11]),
            "{name}"
        );
    }
}

/// Set Special Intercept Condition ([3990] 4.13.2.9; D214 Q2): on an
/// interface that has established a group on the drive, channel end and
/// device end, as often as it is given, and no condition kept; on one that
/// has not, whether it has an ID or not, message F, reason code X'29'.
#[test]
fn set_special_intercept_condition_on_a_group() {
    for g in [on_3990(IBM_3380), IBM_3390] {
        let name = g.name;
        let mut d = shared(g);
        let f = ((0x108, END | UC, 0), (COMMAND_REJECT, 0x0F, 0x29));
        assert_eq!(intercept(&mut d), f, "{name}");
        assert_eq!(spid(&mut d, ESTABLISH, SYSTEM_A).1, END, "{name}");
        for _ in 0..2 {
            assert_eq!(intercept(&mut d), ((0x108, END, 0), (0, 0, 0)), "{name}");
        }
        // The commands it would intercept run as before (a model 2 is
        // not cached).
        assert_eq!(seek(&mut d), (0x108, END, 0), "{name}");
        // Another interface's group is not this one's.
        assert_eq!(intercept(&mut Other(&mut d, PATHS)), f, "{name}");
        assert_eq!(intercept(&mut Other(&mut d, CLIENT)), f, "{name}");
        let client = &mut Other(&mut d, CLIENT);
        assert_eq!(spid(client, ESTABLISH, SYSTEM_B).1, END, "{name}");
        assert_eq!(intercept(client), ((0x108, END, 0), (0, 0, 0)), "{name}");
        // Resigned or disbanded, the interface keeps its ID but has no
        // group.
        assert_eq!(spid(&mut d, RESIGN, SYSTEM_A).1, END, "{name}");
        assert_eq!(intercept(&mut d), f, "{name}");
        let client = &mut Other(&mut d, CLIENT);
        assert_eq!(spid(client, DISBAND, SYSTEM_B).1, END, "{name}");
        assert_eq!(snid(client).1, state(0x80, Some(SYSTEM_B)), "{name}");
        assert_eq!(intercept(client), f, "{name}");
    }
}

/// The four commands that may follow a first Suspend Multipath
/// Reconnection, by one rule (`path_sequence`; [3990] 4.12.4 to 4.12.6,
/// 4.13.2.9; D212 Q6, D214 Q3): Set Path Group ID, Sense Path Group ID,
/// Reset Allegiance and Set Special Intercept Condition each run chained
/// directly to it; after one that was not first, message 2. While another
/// interface holds the drive, the Suspend Multipath Reconnection is itself
/// busy ([3990] 2.3.5, Tables 7 and 8), and the Reset Allegiance chained to
/// it never runs: to break another's hold, Reset Allegiance comes first.
#[test]
fn after_suspend_multipath_reconnection() {
    let establish = spid_bytes(ESTABLISH, SYSTEM_A);
    let order = [0x1B, 0x00];
    // Each command, its data address and count, its data, and its ending
    // when rejected with message 2: in initial status, or after the data.
    let four: [(u8, u32, u16, &[u8], u8); 4] = [
        (SPID, ARG as u32, 12, &establish, UC),
        (SNID, OUT, 12, &[], UC),
        (0x44, OUT, 32, &[], UC),
        (0x27, ARG as u32, 2, &order, END | UC),
    ];
    for g in [on_3990(IBM_3380), IBM_3390] {
        let mut d = shared(g);
        assert_eq!(spid(&mut d, ESTABLISH, SYSTEM_A).1, END, "{}", g.name);
        for (command, address, count, arg, rejected) in four {
            let name = format!("{} {command:02X}", g.name);
            let (s, mem) = run(
                &mut d,
                &[ccw(SMR, 0, CC | SLI, 1), ccw(command, address, 0, count)],
                &[(ARG, arg)],
            );
            assert_eq!(ending(s), (0x110, END, 0), "{name}");
            assert_eq!(rejected_with(&mut d), (0, 0), "{name}");
            match command {
                SNID => assert_eq!(
                    bytes(&mem, u64::from(OUT), 12),
                    state(0xC0, Some(SYSTEM_A)),
                    "{name}"
                ),
                0x44 => assert_eq!(
                    bytes(&mem, u64::from(OUT), 32),
                    allegiance(0x80, [0; 11]),
                    "{name}"
                ),
                _ => {}
            }
            let (s, _) = run(
                &mut d,
                &[
                    ccw(0x03, 0, CC, 1),
                    ccw(SMR, 0, CC | SLI, 1),
                    ccw(command, address, 0, count),
                ],
                &[(ARG, arg)],
            );
            assert_eq!(ending(s), (0x118, rejected, 0), "{name}");
            assert_eq!(rejected_with(&mut d), (COMMAND_REJECT, 0x02), "{name}");
        }
        let name = g.name;
        let smr_and_reset = |d: &mut Drive| {
            let (s, _) = run(d, &[ccw(SMR, 0, CC | SLI, 1), ccw(0x44, OUT, 0, 32)], &[]);
            ending(s)
        };
        // Reserved to another interface: busy; Reset Allegiance first
        // runs.
        csw(run(&mut Other(&mut d, CLIENT), &[ccw(0xB4, 0x3000, 0, 24)], &[]).0);
        assert_eq!(smr_and_reset(&mut d), BUSY, "{name}");
        assert_eq!(
            reset_allegiance(&mut d),
            ((0x108, END, 0), allegiance(0x90, [0; 11])),
            "{name}"
        );
        csw(run(&mut Other(&mut d, CLIENT), &[ccw(0x94, 0x3000, 0, 24)], &[]).0);
        // Another interface's program in progress: busy; Reset Allegiance
        // first ends it (bits 4-5 '01').
        let status = d.execute_from(CLIENT, 0x07, &mut Bytes(seek_arg(0, 1)));
        assert_eq!(status & UC, 0, "{name}");
        let _ = d.deferred();
        assert_eq!(smr_and_reset(&mut d), BUSY, "{name}");
        assert_eq!(
            reset_allegiance(&mut d).1,
            allegiance(0x84, [0; 11]),
            "{name}"
        );
        assert_eq!(
            d.execute_from(CLIENT, 0x07, &mut Bytes(seek_arg(0, 2))),
            UC,
            "{name}"
        );
        d.chain_end_from(CLIENT);
    }
}

/// A storage director of a drive on more than one control unit (D198):
/// its path group IDs and its inhibit-write state.
#[derive(Clone)]
pub(super) struct Sd(std::sync::Arc<PathGroupIds>, std::sync::Arc<Director>);

impl Sd {
    pub(super) fn new() -> Self {
        Self(PathGroupIds::new(), Director::new())
    }

    /// The route of an interface through this director on channel
    /// `number` of channel set 0.
    pub(super) fn on(&self, number: u8) -> Route {
        Route {
            channel: Channel { set: 0, number },
            ids: self.0.clone(),
            director: self.1.clone(),
        }
    }
}

/// D198 Q5: a drive on two storage directors, X on channels 1 and 2, Y on
/// channel 3, and a drive on Y alone through channels 3 and 4, whose own
/// channel path is channel 3. An interface's ID is kept by the director
/// it comes through, by channel: the drive on Y alone sees on its own
/// channel path the ID the other drive's third path set, and another ID
/// there is rejected with message 4 (the collision keys by interface
/// would make). The drive's group spans both directors: reserved to it,
/// the drive is free to its member through Y and busy to the path through
/// X outside it, which is owed its device end. A system reset of the path
/// through Y zeroes channel 3's ID at Y only. Two control units on one
/// channel keep its IDs apart.
#[test]
fn path_groups_through_two_storage_directors() {
    for g in [IBM_3380, on_3990(IBM_3380)] {
        let name = g.name;
        let (x, y) = (Sd::new(), Sd::new());
        // Its own channel 1 and channel 2 through X, channel 3 through Y.
        let mut d = shared(g).with_routes(vec![x.on(1), x.on(2), y.on(3)]);
        let mut e = shared(g).with_routes(vec![y.on(3), y.on(4)]);
        let through_y = PATHS + 1;
        for i in [LOCAL, through_y] {
            assert_eq!(
                spid(&mut Other(&mut d, i), ESTABLISH, SYSTEM_A),
                (0x108, END, 0),
                "{name}"
            );
        }
        assert_eq!(
            snid(&mut Other(&mut d, through_y)).1,
            state(0xC0, Some(SYSTEM_A)),
            "{name}"
        );
        assert_eq!(snid(&mut e).1, state(0x80, Some(SYSTEM_A)), "{name}");
        assert_eq!(spid(&mut e, ESTABLISH, SYSTEM_B), (0x108, END | UC, 0));
        assert_eq!(rejected_with(&mut e), (COMMAND_REJECT, 0x04), "{name}");
        assert_eq!(snid(&mut Other(&mut e, PATHS)).1, state(0x00, None));
        assert_eq!(snid(&mut Other(&mut d, PATHS)).1, state(0x00, None));
        // Reserved to the group: its member through Y runs, the path
        // through X outside it is busy and owed its device end.
        csw(run(&mut d, &[ccw(0xB4, 0x2000, 0, 24)], &[]).0);
        assert_eq!(seek(&mut Other(&mut d, through_y)), (0x108, END, 0));
        assert_eq!(seek(&mut Other(&mut d, PATHS)), BUSY, "{name}");
        assert_eq!(
            snid(&mut Other(&mut d, through_y)).1,
            state(0xF0, Some(SYSTEM_A)),
            "{name}"
        );
        csw(run(
            &mut Other(&mut d, through_y),
            &[ccw(0x94, 0x2000, 0, 24)],
            &[],
        )
        .0);
        assert!(!d.reserved(), "{name}");
        assert_eq!(d.owed_from(PATHS), unit::DEVICE_END, "{name}");
        assert_eq!(seek(&mut Other(&mut d, PATHS)), (0x108, END, 0));
        // A system reset of the path through Y: channel 3's ID at Y is
        // gone, channel 1's at X stays.
        d.reset_from(through_y);
        assert_eq!(snid(&mut e).1, state(0x00, None), "{name}");
        assert_eq!(snid(&mut d).1, state(0xC0, Some(SYSTEM_A)), "{name}");
        assert_eq!(spid(&mut e, ESTABLISH, SYSTEM_B), (0x108, END, 0));
        // Two control units on channel 5, each with a drive: the one's ID
        // is not the other's.
        let (u, v) = (Sd::new(), Sd::new());
        let mut a = shared(g).with_routes(vec![u.on(5)]);
        let mut b = shared(g).with_routes(vec![v.on(5)]);
        assert_eq!(spid(&mut a, ESTABLISH, SYSTEM_A), (0x108, END, 0));
        assert_eq!(snid(&mut b).1, state(0x00, None), "{name}");
        assert_eq!(spid(&mut b, ESTABLISH, SYSTEM_B), (0x108, END, 0));
        assert_eq!(snid(&mut a).1, state(0xC0, Some(SYSTEM_A)), "{name}");
    }
}
