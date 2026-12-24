//! The 3990's Sense ID, Read Configuration Data, Sense Subsystem Status
//! and Reset Allegiance (D144 step 2), Perform Subsystem Function, Read
//! Subsystem Data and Read Message ID (D145), byte for byte.

use super::*;

const UC: u8 = unit::UNIT_CHECK;
const IL: u8 = channel::INCORRECT_LENGTH;

/// A 3380 or 3390 behind the 3990 at drive 3, device 183 on a control
/// unit whose lowest device number is 180: unit address X'83', SSID
/// X'0180'.
fn drive(g: Geometry) -> Drive {
    let header = Header {
        heads: 15,
        track_size: if g.image_type == 0x90 { 56_832 } else { 47_616 },
        device_type: g.image_type,
        serial: *b"000000000183",
    };
    let image = CkdImage::create(Cursor::new(Vec::new()), header, 3).unwrap();
    Dasd::new(image, g, 3)
        .unwrap()
        .with_identity(0x183, 0x83, 0x180)
}

/// Bytes from hexadecimal digits, blanks between them ignored.
fn hex(s: &str) -> Vec<u8> {
    let digits: Vec<u8> = s.bytes().filter(|b| !b.is_ascii_whitespace()).collect();
    digits
        .chunks(2)
        .map(|p| u8::from_str_radix(std::str::from_utf8(p).unwrap(), 16).unwrap())
        .collect()
}

/// The first 24 sense bytes of the 3390 at drive 3 at cylinder 0, head 0
/// (D190): bytes 0 and 7, the device address X'03' in byte 4, and in
/// format 0 the serial number, the controller ID X'FF' and the SSID's low
/// byte in bytes 15-21. Without a unit check, zero but for the SSID in
/// bytes 20-21.
fn sense_of(byte0: u8, byte7: u8) -> Vec<u8> {
    let mut s = vec![0u8; 24];
    if (byte0, byte7) == (0, 0) {
        s[20..22].copy_from_slice(&[0x01, 0x80]);
        return s;
    }
    s[0] = byte0;
    s[4] = 0x03;
    s[7] = byte7;
    if byte7 >> 4 == 0 {
        s[15..22].copy_from_slice(&[0x04, 0, 0, 0x01, 0x80, 0xFF, 0x80]);
    }
    s
}

/// Sense ID gives twelve bytes on the 3990: FF 3990 C2, the device's
/// type and model, X'00' and the CIW X'40FA0100' of Read Configuration
/// Data ([3990] 4.10.2, Table 34; N40 retired). Hercules gives the same.
/// A count of 7 without SLI now ends with incorrect length.
#[test]
fn sense_id_has_twelve_bytes() {
    for (g, device) in [(IBM_3390, "3390"), (on_3990(IBM_3380), "3380")] {
        let mut d = drive(g);
        let (s, mem) = run(&mut d, &[ccw(0xE4, 0x2000, 0, 12)], &[]);
        assert_eq!(csw(s), (0x108, END, 0), "{device}");
        assert_eq!(
            bytes(&mem, 0x2000, 12),
            hex(&format!("FF3990C2 {device} 02 00 40FA0100")),
            "{device}"
        );
        let (s, mem) = run(&mut d, &[ccw(0xE4, 0x2000, 0, 7)], &[]);
        assert_eq!(csw(s), (0x108, END, IL), "{device}");
        assert_eq!(bytes(&mem, 0x2000, 8)[7], 0, "{device}");
        let (s, _) = run(&mut d, &[ccw(0xE4, 0x2000, SLI, 7)], &[]);
        assert_eq!(csw(s), (0x108, END, 0), "{device}");
    }
}

/// Read Configuration Data's 256 bytes ([3990] 4.11.5, Tables 40 to 45)
/// with N67's values: types and models as the hexadecimal digits of Read
/// Device Characteristics' values, "IBM", plant "00", the sequence numbers
/// of the storage control and the subsystem from the SSID, the 3390's
/// head-disk assembly from its device number, the 3380's the storage
/// control's (substitute serial number).
#[test]
fn read_configuration_data() {
    let tail = "\
        D4020000 F0F0F3F9F9F0 F0C3F2 C9C2D4 F0F0 F0F0F0F0F0F0F0F0F0F1F8F0 0000 \
        F0000001 F0F0F3F9F9F0 404040 C9C2D4 F0F0 F0F0F0F0F0F0F0F0F0F1F8F0 0000";
    let zeros = "00".repeat(96);
    let neq = "80 00 0000 00000000 0180 C0 83 03 03 00 0000 80 80 03 000000000000000000000000";
    for (g, hda, string, serial) in [
        (
            IBM_3390,
            "C4010100 F0F0F3F3F9F0 F0F0F2",
            "D4000000 F0F0F3F3F9F0 F0F0F2",
            "F0F0F0F0F0F0F0F0F0F1F8F3",
        ),
        (
            on_3990(IBM_3380),
            "CC010100 F0F0F3F3F8F0 F0F0F2",
            "CC000000 F0F0F3F3F8F0 F0F0F2",
            "F0F0F0F0F0F0F0F0F0F1F8F0",
        ),
    ] {
        let expected = hex(&format!(
            "{hda} C9C2D4 F0F0 {serial} 0003 \
             {string} C9C2D4 F0F0 F0F0F0F0F0F0F0F0F0F1F8F0 0000 \
             {tail} {zeros} {neq}"
        ));
        assert_eq!(expected.len(), 256);
        let mut d = drive(g);
        let (s, mem) = run(&mut d, &[ccw(0xFA, 0x2000, 0, 256)], &[]);
        assert_eq!(csw(s), (0x108, END, 0), "{}", g.name);
        assert_eq!(bytes(&mem, 0x2000, 256), expected, "{}", g.name);
    }
    // Not in a domain: message 2 ([3990] 4.11.5).
    let mut d = drive(IBM_3390);
    let dx = hex("00C00000 00000000 00000000 0002000E");
    let lr = hex("06000001 00000000 00000000 01FF0000");
    let (s, _) = run(
        &mut d,
        &[
            ccw(0x63, 0x1000, CC, 16),
            ccw(0x47, 0x1010, CC, 16),
            ccw(0xFA, 0x2000, 0, 256),
        ],
        &[(0x1000, &dx), (0x1010, &lr)],
    );
    assert_eq!(csw(s), (0x118, UC, 0));
    assert_eq!(sense(&mut d), sense_of(COMMAND_REJECT, 2));
}

/// Sense Subsystem Status ([3990] 4.13.3, Table 62): 40 bytes, zero but
/// the unit address and the SSID on a model 2; first in the chain or
/// chained from Read Device Characteristics or Read Configuration Data,
/// else message 2; any command chained from it rejected with message 2,
/// its own data transferred.
#[test]
fn sense_subsystem_status() {
    let mut status = vec![0u8; 40];
    status[1] = 0x83;
    status[38..40].copy_from_slice(&[0x01, 0x80]);
    let mut d = drive(IBM_3390);
    let (s, mem) = run(&mut d, &[ccw(0x54, 0x2000, SLI, 64)], &[]);
    assert_eq!(csw(s), (0x108, END, 0));
    assert_eq!(
        bytes(&mem, 0x2000, 64),
        [status.clone(), vec![0; 24]].concat()
    );
    // Fewer bytes as the count asks.
    let (s, mem) = run(&mut d, &[ccw(0x54, 0x2000, SLI, 2)], &[]);
    assert_eq!(csw(s), (0x108, END, 0));
    assert_eq!(bytes(&mem, 0x2000, 3), [0, 0x83, 0]);
    // After Read Device Characteristics and after Read Configuration
    // Data.
    for first in [ccw(0x64, 0x3000, CC, 64), ccw(0xFA, 0x3000, CC, 256)] {
        let (s, mem) = run(&mut d, &[first, ccw(0x54, 0x2000, 0, 40)], &[]);
        assert_eq!(csw(s), (0x110, END, 0), "{:02X}", first[0]);
        assert_eq!(bytes(&mem, 0x2000, 40), status, "{:02X}", first[0]);
    }
    // After any other command: message 2.
    for first in [ccw(0xE4, 0x3000, CC | SLI, 12), ccw(0x03, 0, CC, 1)] {
        let (s, _) = run(&mut d, &[first, ccw(0x54, 0x2000, 0, 40)], &[]);
        assert_eq!(csw(s), (0x110, UC, 0), "{:02X}", first[0]);
        assert_eq!(sense(&mut d), sense_of(COMMAND_REJECT, 2));
    }
    // A command chained from it: message 2, the status transferred.
    let (s, mem) = run(
        &mut d,
        &[ccw(0x54, 0x2000, CC, 40), ccw(0x03, 0, 0, 1)],
        &[],
    );
    assert_eq!(csw(s), (0x110, UC, 0));
    assert_eq!(bytes(&mem, 0x2000, 40), status);
    assert_eq!(sense(&mut d), sense_of(COMMAND_REJECT, 2));
}

/// Reset Allegiance on a drive no other CPC reaches ([3990] 4.12.4, Table
/// 46): 32 bytes, X'80' (selected) with the reservation to this interface
/// and the contingent allegiance it reset, X'20' (path group identifiers
/// supported); the first command of the chain only; a command chained to
/// it runs.
#[test]
fn reset_allegiance() {
    let returned = |byte0: u8| {
        let mut b = vec![0u8; 32];
        b[0] = byte0;
        b[1] = 0x20;
        b
    };
    let mut d = drive(IBM_3390);
    let (s, mem) = run(&mut d, &[ccw(0x44, 0x2000, 0, 32)], &[]);
    assert_eq!(csw(s), (0x108, END, 0));
    assert_eq!(bytes(&mem, 0x2000, 32), returned(0x80));
    // Reserved to this interface: bits 2-3 '10'.
    csw(run(&mut d, &[ccw(0xB4, 0x3000, 0, 32)], &[]).0);
    let (s, mem) = run(&mut d, &[ccw(0x44, 0x2000, 0, 32)], &[]);
    assert_eq!(csw(s), (0x108, END, 0));
    assert_eq!(bytes(&mem, 0x2000, 32), returned(0xA0));
    assert!(d.reserved());
    csw(run(&mut d, &[ccw(0x94, 0x3000, 0, 32)], &[]).0);
    // Sense not read after a unit check: the contingent allegiance, reset
    // (bits 4-5 '10'), and the sense with it.
    let (s, _) = run(
        &mut d,
        &[ccw(0x07, 0x1000, 0, 6)],
        &[(0x1000, &seek_arg(9, 0))],
    );
    assert_eq!(csw(s).1 & UC, UC);
    let (s, mem) = run(
        &mut d,
        &[ccw(0x44, 0x2000, CC, 32), ccw(0xE4, 0x3000, 0, 12)],
        &[],
    );
    assert_eq!(csw(s), (0x110, END, 0));
    assert_eq!(bytes(&mem, 0x2000, 32), returned(0x88));
    assert_eq!(bytes(&mem, 0x3000, 4), [0xFF, 0x39, 0x90, 0xC2]);
    assert_eq!(sense(&mut d), sense_of(0, 0));
    // Not the first command: message 2.
    let (s, _) = run(
        &mut d,
        &[ccw(0x03, 0, CC, 1), ccw(0x44, 0x2000, 0, 32)],
        &[],
    );
    assert_eq!(csw(s), (0x110, UC, 0));
    assert_eq!(sense(&mut d), sense_of(COMMAND_REJECT, 2));
}

/// Reset Allegiance on a drive served to another CPC (D135; [3990] 4.12.4;
/// N69): it runs while the other interface holds the drive. Reserved to
/// the other: X'90', nothing reset, a chained command rejected with
/// message F, reason code X'2F'. Otherwise the other's program in progress ends (its next
/// command unit check) or its pending sense changes, both to equipment
/// check, format 3, message F.
#[test]
fn reset_allegiance_on_a_served_drive() {
    let returned = |byte0: u8| {
        let mut b = vec![0u8; 32];
        b[0] = byte0;
        b[1] = 0x20;
        b
    };
    let reset = sense_of(EQUIPMENT_CHECK, 0x3F);
    let mut d = drive(IBM_3390);
    d.on_due(std::sync::Arc::new(|_| {}));
    let rejected_busy = |s: Start| {
        assert!(matches!(
            s,
            Start::Rejected {
                unit: unit::BUSY,
                channel: 0
            }
        ))
    };
    // Reserved to the other interface.
    csw(run(&mut Other(&mut d, 1), &[ccw(0xB4, 0x3000, 0, 32)], &[]).0);
    let (s, mem) = run(
        &mut d,
        &[ccw(0x44, 0x2000, CC, 32), ccw(0xE4, 0x3000, 0, 12)],
        &[],
    );
    assert_eq!(csw(s), (0x110, UC, 0));
    assert_eq!(bytes(&mem, 0x2000, 32), returned(0x90));
    assert!(d.reserved());
    rejected_busy(run(&mut d, &[ccw(0x04, 0x2000, 0, 24)], &[]).0);
    csw(run(&mut Other(&mut d, 1), &[ccw(0x94, 0x3000, 0, 32)], &[]).0);
    // Message F with reason code X'2F' ([3990] 5.3.1.2).
    let mut refused = sense_of(COMMAND_REJECT, 0x0F);
    refused[8] = 0x2F;
    assert_eq!(sense(&mut d), refused);
    // The other's program in progress: ended, implicit allegiance reset.
    let status = d.execute_from(1, 0x07, &mut Bytes(seek_arg(0, 1)));
    assert_ne!(status & unit::CHANNEL_END, 0);
    let _ = d.deferred();
    let (s, mem) = run(&mut d, &[ccw(0x44, 0x2000, 0, 32)], &[]);
    assert_eq!(csw(s), (0x108, END, 0));
    assert_eq!(bytes(&mem, 0x2000, 32), returned(0x84));
    assert_eq!(d.execute_from(1, 0x07, &mut Bytes(seek_arg(0, 2))), UC);
    d.chain_end_from(1);
    let mut at_head_1 = reset.clone();
    at_head_1[6] = 1;
    assert_eq!(sense(&mut Other(&mut d, 1)), at_head_1);
    // The other's pending sense: changed, contingent allegiance reset.
    let (s, _) = run(
        &mut Other(&mut d, 1),
        &[ccw(0x07, 0x1000, 0, 6)],
        &[(0x1000, &seek_arg(9, 0))],
    );
    assert_eq!(csw(s).1 & UC, UC);
    rejected_busy(run(&mut d, &[ccw(0x03, 0, 0, 1)], &[]).0);
    let (s, mem) = run(&mut d, &[ccw(0x44, 0x2000, 0, 32)], &[]);
    assert_eq!(csw(s), (0x108, END, 0));
    assert_eq!(bytes(&mem, 0x2000, 32), returned(0x88));
    assert_eq!(sense(&mut Other(&mut d, 1)), at_head_1);
    // Nothing held: X'80'.
    let (s, mem) = run(&mut d, &[ccw(0x44, 0x2000, 0, 32)], &[]);
    assert_eq!(csw(s), (0x108, END, 0));
    assert_eq!(bytes(&mem, 0x2000, 32), returned(0x80));
}

/// A Define Extent and a Locate Record that make a domain of one Read
/// Data on track 0/0.
fn domain() -> (Vec<u8>, Vec<u8>) {
    (
        hex("00C00000 00000000 00000000 0002000E"),
        hex("06000001 00000000 00000000 01FF0000"),
    )
}

/// A first command rejected in initial status: unit check, no channel
/// status.
fn initial(s: Start) {
    assert!(
        matches!(
            s,
            Start::Rejected {
                unit: unit::UNIT_CHECK,
                channel: 0
            }
        ),
        "{s:?}"
    );
}

/// The sense of message F with `reason` in byte 8.
fn message_f(reason: u8) -> Vec<u8> {
    let mut s = sense_of(COMMAND_REJECT, 0x0F);
    s[8] = reason;
    s
}

/// Prepare for Read Subsystem Data ([3990] 4.13.2.7, Table 59): 12 bytes;
/// suborder X'00' the storage path status of N91, 16 bytes (Table 68);
/// suborder X'03' the message buffer, "no message" with the identifier
/// asked for, 9 bytes (Table 70). Read Subsystem Data transfers as far as
/// its count goes, the channel's incorrect length without SLI (4.13.4). A
/// longer Perform Subsystem Function takes the order's 12 bytes.
#[test]
fn prepare_for_read_subsystem_data() {
    let paths = hex("C8F0F000 C0F0F000 C0F0F000 C0F0F000");
    let order = |suborder: u8, id: &str| hex(&format!("18000000 0000{suborder:02X}00 {id}"));
    let mut d = drive(IBM_3390);
    let status = order(0, "00000000");
    let psf = ccw(0x27, 0x1000, CC, 12);
    let (s, mem) = run(
        &mut d,
        &[psf, ccw(0x3E, 0x2000, SLI, 256)],
        &[(0x1000, &status)],
    );
    assert_eq!(csw(s), (0x110, END, 0));
    assert_eq!(
        bytes(&mem, 0x2000, 20),
        [paths.clone(), vec![0; 4]].concat()
    );
    // Fewer bytes than the data: incorrect length without SLI; as many:
    // none.
    for (count, channel) in [(8, IL), (16, 0)] {
        let (s, mem) = run(
            &mut d,
            &[psf, ccw(0x3E, 0x2000, 0, count)],
            &[(0x1000, &status)],
        );
        assert_eq!(csw(s), (0x110, END, channel), "{count}");
        assert_eq!(bytes(&mem, 0x2000, count as usize), paths[..count as usize]);
    }
    // A longer order: the 12 bytes taken, incorrect length without SLI.
    let long = [status.clone(), vec![0xFF; 4]].concat();
    let (s, _) = run(
        &mut d,
        &[ccw(0x27, 0x1000, CC, 16), ccw(0x3E, 0x2000, SLI, 256)],
        &[(0x1000, &long)],
    );
    assert_eq!(csw(s), (0x108, END, IL));
    let (s, mem) = run(
        &mut d,
        &[ccw(0x27, 0x1000, CC | SLI, 16), ccw(0x3E, 0x2000, SLI, 256)],
        &[(0x1000, &long)],
    );
    assert_eq!(csw(s), (0x110, END, 0));
    assert_eq!(bytes(&mem, 0x2000, 16), paths);
    // The message buffer: no message, the identifier asked for.
    for id in ["12345678", "00000000"] {
        let (s, mem) = run(
            &mut d,
            &[psf, ccw(0x3E, 0x2000, SLI, 256)],
            &[(0x1000, &order(3, id))],
        );
        assert_eq!(csw(s), (0x110, END, 0), "{id}");
        assert_eq!(
            bytes(&mem, 0x2000, 10),
            hex(&format!("0009 0000 {id} 00 00")),
            "{id}"
        );
    }
    // Alone in its chain: channel end and device end, the data lost.
    let (s, _) = run(&mut d, &[ccw(0x27, 0x1000, 0, 12)], &[(0x1000, &status)]);
    assert_eq!(csw(s), (0x108, END, 0));
    // Not the first command: taken.
    let (s, mem) = run(
        &mut d,
        &[ccw(0x03, 0, CC, 1), psf, ccw(0x3E, 0x2000, SLI, 256)],
        &[(0x1000, &status)],
    );
    assert_eq!(csw(s), (0x118, END, 0));
    assert_eq!(bytes(&mem, 0x2000, 16), paths);
}

/// Perform Subsystem Function's checks ([3990] 4.13.2, 4.13.2.7; N90): an
/// order a model 2 does not have, message 4, also with a short count; too
/// few bytes for the order, message 3; parameters out of range, message 4;
/// all with channel end and device end.
#[test]
fn perform_subsystem_function_checks() {
    let mut d = drive(IBM_3390);
    let cases: &[(&str, u16, u8)] = &[
        // Orders: reserved, needing cache.
        ("0100", 2, 4),
        ("1000", 2, 4),
        ("13000000", 4, 4),
        ("1900", 2, 4),
        // Too few bytes.
        ("18", 1, 3),
        ("18000000", 4, 3),
        ("B000", 2, 3),
        ("1B", 1, 3),
        // Suborders a model 2 does not have.
        ("18000000 00000100 00000000", 12, 4),
        ("18000000 00000200 00000000", 12, 4),
        ("18000000 00000400 00000000", 12, 4),
        ("18000000 00000500 00000000", 12, 4),
        ("18000000 00000B00 00000000", 12, 4),
        // The flag byte, bytes 2-5, byte 7, bytes 8-11.
        ("18400000 00000000 00000000", 12, 4),
        ("18000100 00000000 00000000", 12, 4),
        ("18000000 00000001 00000000", 12, 4),
        ("18000000 00000000 00000001", 12, 4),
    ];
    for &(order, count, msg) in cases {
        let p = hex(order);
        let (s, _) = run(&mut d, &[ccw(0x27, 0x1000, SLI, count)], &[(0x1000, &p)]);
        assert_eq!(csw(s), (0x108, END | UC, 0), "{order}");
        assert_eq!(sense(&mut d), sense_of(COMMAND_REJECT, msg), "{order}");
    }
    // Without SLI the channel shows incorrect length where the count is
    // not the bytes taken: the order byte alone for an order a model 2
    // does not have, too few bytes for one it has.
    for (order, count) in [("0100", 2), ("18000000", 4)] {
        let p = hex(order);
        let (s, _) = run(&mut d, &[ccw(0x27, 0x1000, 0, count)], &[(0x1000, &p)]);
        assert_eq!(csw(s), (0x108, END | UC, IL), "{order}");
    }
    // In a domain: message 2, as every command the domain does not take.
    let (dx, lr) = domain();
    let (s, _) = run(
        &mut d,
        &[
            ccw(0x63, 0x1000, CC, 16),
            ccw(0x47, 0x1010, CC, 16),
            ccw(0x27, 0x1020, 0, 12),
        ],
        &[
            (0x1000, &dx),
            (0x1010, &lr),
            (0x1020, &hex("18000000 00000000 00000000")),
        ],
    );
    assert_eq!(csw(s), (0x118, UC, 0));
    assert_eq!(sense(&mut d), sense_of(COMMAND_REJECT, 2));
}

/// Read Subsystem Data and the chain around it ([3990] 4.13.2.7,
/// 4.13.2.10, 4.13.4): only it after a Perform Subsystem Function that
/// prepared data, else message 2; it only chained from one, and not in a
/// domain; after it only a Prepare for Read Subsystem Data, else message
/// 2. Read Message ID is never chained as a model 2 requires (4.13.5;
/// N94): message 2.
#[test]
fn read_subsystem_data_in_its_chain() {
    let prepare = hex("18000000 00000000 00000000");
    let identify = hex("B0000000");
    let mut d = drive(IBM_3390);
    let rejected = |d: &mut Drive, ccws: &[[u8; 8]], at: u32| {
        let (s, _) = run(d, ccws, &[(0x1000, &prepare), (0x1010, &identify)]);
        if at == 0x108 {
            initial(s);
        } else {
            assert_eq!(csw(s), (at, UC, 0));
        }
        assert_eq!(sense(d), sense_of(COMMAND_REJECT, 2));
    };
    let psf = ccw(0x27, 0x1000, CC, 12);
    let psf_b0 = ccw(0x27, 0x1010, CC, 4);
    let rsd = ccw(0x3E, 0x2000, CC | SLI, 256);
    // After either order, a command other than Read Subsystem Data.
    rejected(&mut d, &[psf, ccw(0x03, 0, 0, 1)], 0x110);
    rejected(&mut d, &[psf_b0, ccw(0x03, 0, 0, 1)], 0x110);
    rejected(&mut d, &[psf, ccw(0x4E, 0x2000, SLI, 11)], 0x110);
    // Read Subsystem Data alone, twice, after another command.
    rejected(&mut d, &[ccw(0x3E, 0x2000, SLI, 256)], 0x108);
    rejected(&mut d, &[psf, rsd, ccw(0x3E, 0x2000, SLI, 256)], 0x118);
    rejected(
        &mut d,
        &[ccw(0x03, 0, CC, 1), ccw(0x3E, 0x2000, SLI, 256)],
        0x110,
    );
    // After it: no other command, and not Set Interface Identifier.
    rejected(&mut d, &[psf, rsd, ccw(0x03, 0, 0, 1)], 0x118);
    let (s, _) = run(
        &mut d,
        &[psf, rsd, ccw(0x27, 0x1010, SLI, 4)],
        &[(0x1000, &prepare), (0x1010, &identify)],
    );
    assert_eq!(csw(s), (0x118, END | UC, 0));
    assert_eq!(sense(&mut d), sense_of(COMMAND_REJECT, 2));
    // Prepare for Read Subsystem Data after it: taken.
    let (s, mem) = run(
        &mut d,
        &[psf, rsd, psf, ccw(0x3E, 0x2100, SLI, 256)],
        &[(0x1000, &prepare)],
    );
    assert_eq!(csw(s), (0x120, END, 0));
    assert_eq!(bytes(&mem, 0x2000, 1), [0xC8]);
    assert_eq!(bytes(&mem, 0x2100, 1), [0xC8]);
    // In a domain.
    let (dx, lr) = domain();
    let (s, _) = run(
        &mut d,
        &[
            ccw(0x63, 0x1100, CC, 16),
            ccw(0x47, 0x1110, CC, 16),
            ccw(0x3E, 0x2000, SLI, 256),
        ],
        &[(0x1100, &dx), (0x1110, &lr)],
    );
    assert_eq!(csw(s), (0x118, UC, 0));
    assert_eq!(sense(&mut d), sense_of(COMMAND_REJECT, 2));
    // Read Message ID, first in the chain.
    rejected(&mut d, &[ccw(0x4E, 0x2000, SLI, 11)], 0x108);
}

/// Set Special Intercept Condition ([3990] 4.13.2.9, 5.3.1.2; N92): the
/// first command only (message 2), flag byte X'00' (message 4); without
/// path groups, message F, reason code X'29'.
#[test]
fn set_special_intercept_condition() {
    let mut d = drive(IBM_3390);
    let (s, _) = run(
        &mut d,
        &[ccw(0x27, 0x1000, 0, 2)],
        &[(0x1000, &hex("1B00"))],
    );
    assert_eq!(csw(s), (0x108, END | UC, 0));
    assert_eq!(sense(&mut d), message_f(0x29));
    let (s, _) = run(
        &mut d,
        &[ccw(0x27, 0x1000, 0, 2)],
        &[(0x1000, &hex("1B01"))],
    );
    assert_eq!(csw(s), (0x108, END | UC, 0));
    assert_eq!(sense(&mut d), sense_of(COMMAND_REJECT, 4));
    let (s, _) = run(
        &mut d,
        &[ccw(0x03, 0, CC, 1), ccw(0x27, 0x1000, 0, 2)],
        &[(0x1000, &hex("1B00"))],
    );
    assert_eq!(csw(s), (0x110, END | UC, 0));
    assert_eq!(sense(&mut d), sense_of(COMMAND_REJECT, 2));
}

/// Set Interface Identifier ([3990] 4.13.2.10, 4.13.4.7, Tables 61 and 72;
/// N93): node selector '00' gives the node descriptor and two node
/// qualifiers, 96 bytes; '01' the node descriptor of the interface named,
/// 32 bytes. Flags, selector or identifier out of range: message 4; an
/// interface the model does not have: message F, reason code X'34'.
#[test]
fn set_interface_identifier() {
    let descriptor = |tag: &str| {
        hex(&format!(
            "00000100 F0F0F3F9F9F0 404040 C9C2D4 F0F0 F0F0F0F0F0F0F0F0F0F1F8F0 {tag}"
        ))
    };
    let qualifier = hex("00000000 00000000 81010000 81010003 81010010 81010013 0000000000000000");
    let mut d = drive(IBM_3390);
    let identify = |d: &mut Drive, p: &str| {
        run(
            d,
            &[ccw(0x27, 0x1000, CC, 4), ccw(0x3E, 0x2000, SLI, 256)],
            &[(0x1000, &hex(p))],
        )
    };
    let (s, mem) = identify(&mut d, "B000 0005");
    assert_eq!(csw(s), (0x110, END, 0));
    assert_eq!(
        bytes(&mem, 0x2000, 100),
        [descriptor("0000"), qualifier, vec![0; 36]].concat()
    );
    for (id, tag) in [("0002", "0002"), ("0013", "0013")] {
        let (s, mem) = identify(&mut d, &format!("B001 {id}"));
        assert_eq!(csw(s), (0x110, END, 0), "{id}");
        assert_eq!(
            bytes(&mem, 0x2000, 36),
            [descriptor(tag), vec![0; 4]].concat(),
            "{id}"
        );
    }
    for p in [
        "B080 0000",
        "B002 0000",
        "B003 0000",
        "B001 0008",
        "B001 0020",
    ] {
        let (s, _) = identify(&mut d, p);
        assert_eq!(csw(s), (0x108, END | UC, 0), "{p}");
        assert_eq!(sense(&mut d), sense_of(COMMAND_REJECT, 4), "{p}");
    }
    for p in ["B001 0004", "B001 0017"] {
        let (s, _) = identify(&mut d, p);
        assert_eq!(csw(s), (0x108, END | UC, 0), "{p}");
        assert_eq!(sense(&mut d), message_f(0x34), "{p}");
    }
}

/// The order of Perform Subsystem Function's checks (N90), one case for
/// each pair: the domain before the order byte; after Read Subsystem Data
/// an order other than X'18' before the order's validity; the order byte
/// before the count; the count before the place in the chain and the
/// parameters; X'1B''s place before its flag byte; the parameters before
/// the status.
#[test]
fn perform_subsystem_function_check_order() {
    let mut d = drive(IBM_3390);
    let (dx, lr) = domain();
    // A domain and an order a model 2 does not have: message 2.
    let (s, _) = run(
        &mut d,
        &[
            ccw(0x63, 0x1000, CC, 16),
            ccw(0x47, 0x1010, CC, 16),
            ccw(0x27, 0x1020, 0, 2),
        ],
        &[(0x1000, &dx), (0x1010, &lr), (0x1020, &hex("0100"))],
    );
    assert_eq!(csw(s), (0x118, UC, 0));
    assert_eq!(sense(&mut d), sense_of(COMMAND_REJECT, 2));
    // After Read Subsystem Data, an order a model 2 does not have:
    // message 2.
    let (s, _) = run(
        &mut d,
        &[
            ccw(0x27, 0x1000, CC, 12),
            ccw(0x3E, 0x2000, CC | SLI, 256),
            ccw(0x27, 0x1010, SLI, 2),
        ],
        &[
            (0x1000, &hex("18000000 00000000 00000000")),
            (0x1010, &hex("0100")),
        ],
    );
    assert_eq!(csw(s), (0x118, END | UC, 0));
    assert_eq!(sense(&mut d), sense_of(COMMAND_REJECT, 2));
    // The order byte before the count, the count before the parameters
    // and X'1B''s place, its place before its flag byte, the parameters
    // before the status.
    let cases: &[(bool, &str, u16, u8)] = &[
        (false, "10", 1, 4),
        (false, "18FF", 2, 3),
        (true, "1B", 1, 3),
        (true, "1B01", 2, 2),
        (false, "1B01", 2, 4),
        (false, "B0810004", 4, 4),
    ];
    for &(late, p, count, msg) in cases {
        let order = hex(p);
        let mut ccws = vec![ccw(0x27, 0x1000, SLI, count)];
        if late {
            ccws.insert(0, ccw(0x03, 0, CC, 1));
        }
        let (s, _) = run(&mut d, &ccws, &[(0x1000, &order)]);
        let at = 0x108 + if late { 8 } else { 0 };
        assert_eq!(csw(s), (at, END | UC, 0), "{p}");
        assert_eq!(sense(&mut d), sense_of(COMMAND_REJECT, msg), "{p}");
    }
}
