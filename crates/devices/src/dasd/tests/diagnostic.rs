//! The diagnostic commands of the 3830 and the 3880 (D194): which drive
//! takes which, what each does, Diagnostic Control's checks in their
//! order, the scopes of Inhibit Write across drives and interfaces, Enable
//! Write, and the sense bytes of an inhibited write.

use super::paths::Sd;
use super::*;
use ferrite_ccw::PATHS;
use std::sync::{Arc, Mutex};

const UC: u8 = unit::UNIT_CHECK;
/// The write's count is not used: incorrect length, as SLI is off.
const IL: u8 = channel::INCORRECT_LENGTH;
/// Where the commands' data are.
const DATA: u32 = 0x4000;
/// R1's data, "HELLO" in EBCDIC ([`format`]).
const HELLO: [u8; 5] = [0xC8, 0xC5, 0xD3, 0xD3, 0xD6];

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

/// A drive of `g` at drive address `n`, head 1 of cylinder 0 formatted
/// with R1 ("HELLO") and R2 ([`format`]).
fn drive_at(g: Geometry, n: u8) -> Drive {
    let header = Header {
        heads: u32::from(g.heads),
        track_size: track_of(g),
        device_type: g.image_type,
        serial: *b"000000000001",
    };
    let image = CkdImage::create(Cursor::new(Vec::new()), header, 3).unwrap();
    let mut d = Dasd::new(image, g, n).unwrap();
    format(&mut d, 1);
    d
}

fn the_3380_with_3005() -> Geometry {
    let d4 = MODELS_3380.iter().find(|m| m.id == "D").unwrap();
    on_3880_3380(d4, Attachment3380::Feature3005).unwrap()
}

/// The outcome of a channel program: the CSW's address, unit and channel
/// status, the 24 sense bytes after it, and storage.
struct Ended {
    csw: (u32, u8, u8),
    sense: Vec<u8>,
    mem: MainStorage,
}

/// Runs `ccws` with `data` at [`DATA`] (the rest of the 64 KB X'FF').
fn go(d: &mut Drive, ccws: &[[u8; 8]], data: &[u8], args: &[(u64, &[u8])]) -> Ended {
    let fill = vec![0xFF; 0x8000];
    let mut all: Vec<(u64, &[u8])> = vec![(u64::from(DATA), &fill), (u64::from(DATA), data)];
    all.extend_from_slice(args);
    let (s, mem) = run(d, ccws, &all);
    let csw = csw(s);
    Ended {
        csw,
        sense: sense(d),
        mem,
    }
}

/// `command` with `count` bytes at [`DATA`] (`data` there), after Set
/// File Mask `mask` when there is one, otherwise a No-op; SLI on.
fn diagnostic(d: &mut Drive, mask: Option<u8>, command: u8, count: u16, data: &[u8]) -> Ended {
    // Set File Mask or a No-op first: the command's unit check is in the
    // CSW, not in Start I/O's condition code.
    let first = if mask.is_some() {
        ccw(0x1F, 0x1010, CC, 1)
    } else {
        ccw(0x03, 0, CC, 1)
    };
    let ccws = [first, ccw(command, DATA, SLI, count)];
    let m = [mask.unwrap_or(0)];
    go(d, &ccws, data, &[(0x1010, &m)])
}

/// Diagnostic Control with the four bytes `p` from `from`, after Set File
/// Mask X'04' (bit 5, the diagnostic permission).
fn control(d: &mut Drive, from: Interface, p: [u8; 4]) -> (u32, u8, u8) {
    d.current = from;
    diagnostic(d, Some(0x04), 0xF3, 4, &p).csw
}

/// A program's ending (the CSW's address, unit and channel status) and
/// the sense bytes after it.
type Refused = ((u32, u8, u8), Vec<u8>);

/// Write Data of R1 on head 1 from `from`: whether it was written; if
/// not, the program's ending and the sense bytes.
fn write_r1(d: &mut Drive, from: Interface, data: &[u8; 5]) -> Result<(), Refused> {
    d.current = from;
    let e = go(
        d,
        &[
            ccw(0x07, 0x1000, CC, 6),
            ccw(0x31, 0x1008, CC, 5),
            ccw(0x08, 0x108, 0, 0),
            ccw(0x05, DATA, 0, 5),
        ],
        data,
        &[(0x1000, &seek_arg(0, 1)), (0x1008, &[0, 0, 0, 1, 1])],
    );
    if e.csw == (0x120, END, 0) {
        Ok(())
    } else {
        Err((e.csw, e.sense))
    }
}

/// R1's data on head 1.
fn r1(d: &mut Drive) -> Vec<u8> {
    d.current = LOCAL;
    let e = go(
        d,
        &[
            ccw(0x07, 0x1000, CC, 6),
            ccw(0x31, 0x1008, CC, 5),
            ccw(0x08, 0x108, 0, 0),
            ccw(0x06, DATA, 0, 5),
        ],
        &[],
        &[(0x1000, &seek_arg(0, 1)), (0x1008, &[0, 0, 0, 1, 1])],
    );
    assert_eq!(e.csw, (0x120, END, 0));
    bytes(&e.mem, u64::from(DATA), 5)
}

/// Whether a write from `from` is inhibited: it ends with channel end,
/// device end and unit check, equipment check and write inhibited, format
/// 2 and `message`, and R1 is as it was.
fn inhibited(d: &mut Drive, from: Interface, message: u8) -> bool {
    let before = r1(d);
    match write_r1(d, from, b"WORLD") {
        Ok(()) => {
            write_r1(d, from, &before[..].try_into().unwrap()).unwrap();
            false
        }
        Err((csw, s)) => {
            assert_eq!(csw, (0x120, END | UC, IL), "{}", d.geometry.name);
            assert_eq!(
                (s[0], s[1], s[7]),
                (EQUIPMENT_CHECK, WRITE_INHIBITED, message)
            );
            assert_eq!(r1(d), before);
            true
        }
    }
}

/// Q1: the drives and storage controls each command is valid on; on the
/// others command reject, message 1, in initial status.
#[test]
fn which_drive_takes_which_command() {
    let commands = [0x44, 0x53, 0x73, 0xF3, 0xC4];
    let t = true;
    let f = false;
    let cases: Vec<(Geometry, [bool; 5])> = vec![
        (IBM_3330, [t, t, t, f, f]),
        (IBM_3340_35, [f; 5]),
        (IBM_3344, [f; 5]),
        (on_3880(IBM_3330), [t; 5]),
        (on_3880(IBM_3330_11), [t; 5]),
        (on_3880(IBM_3340_35), [t, t, t, f, t]),
        (on_3880(IBM_3344), [t, t, t, f, t]),
        (IBM_3350, [t; 5]),
        (IBM_3375, [f, f, f, f, t]),
        (IBM_3380, [f, f, f, t, t]),
        (the_3380_with_3005(), [f, f, f, t, t]),
        (with_speed_matching_buffer(IBM_3380), [f, f, f, f, t]),
        (with_speed_matching_buffer(IBM_3375), [f, f, f, f, t]),
        (IBM_2314, [f; 5]),
        (IBM_3390, [f; 5]),
    ];
    for (g, valid) in cases {
        for (command, valid) in commands.into_iter().zip(valid) {
            // The 3990's X'44' is Reset Allegiance (D144).
            if g.control == StorageControl::S3990 && command == 0x44 {
                continue;
            }
            let name = format!("{} on the {:?}, X'{command:02X}'", g.name, g.control);
            let mut d = drive_at(g, 1);
            if !valid {
                let e = diagnostic(&mut d, None, command, 16, &[0; 16]);
                assert_eq!(e.csw, (0x110, UC, 0), "{name}");
                assert_eq!(e.sense[0], COMMAND_REJECT, "{name}");
                if g.control != StorageControl::S2314 {
                    assert_eq!(e.sense[7], message::INVALID_COMMAND, "{name}");
                }
                continue;
            }
            // With the file mask's diagnostic permission (feature 3005:
            // device support authorization, which reaches cylinder 0).
            let mask = if g.sense_id.is_some_and(|id| id[3] == 0x05) {
                0x02
            } else {
                0x04
            };
            let s3830 = g.control == StorageControl::S3830;
            let buffered =
                g.sense_id.is_some_and(|id| id[3] & 0xC0 == 0xC0) && g.image_type == 0x80;
            let (count, data, csw, byte0, msg): (u16, Vec<u8>, _, u8, u8) = match command {
                0x44 => (16, vec![], (0x110, END, 0), 0, 0),
                0x53 => (
                    1,
                    vec![7],
                    (0x110, END | UC, 0),
                    INTERVENTION_REQUIRED,
                    0x08,
                ),
                0x73 if s3830 => (
                    512,
                    vec![0; 512],
                    (0x110, END | UC, 0),
                    COMMAND_REJECT,
                    0x0D,
                ),
                0x73 => (
                    8,
                    vec![0; 8],
                    (0x110, UC, 0),
                    COMMAND_REJECT,
                    message::INVALID_SEQUENCE,
                ),
                0xF3 => (4, vec![8, 0, 0, 0], (0x110, END, 0), 0, 0),
                _ if buffered => (5632, vec![], (0x110, END, 0), 0, 0),
                _ => (4092, vec![], (0x110, END, 0), 0, 0),
            };
            let e = diagnostic(&mut d, Some(mask), command, count, &data);
            assert_eq!(e.csw, csw, "{name}");
            assert_eq!((e.sense[0], e.sense[7]), (byte0, msg), "{name}");
            // A read transfers zeros, its count's worth.
            if matches!(command, 0x44 | 0xC4) {
                let n = usize::from(count);
                let got = bytes(&e.mem, u64::from(DATA), n + 1);
                assert!(got[..n].iter().all(|&b| b == 0), "{name}");
                assert_eq!(got[n], 0xFF, "{name}");
            }
        }
    }
}

/// Q2: Diagnostic Write without the file mask's permission is not
/// executed, message 5, on both storage controls; on the 3880 with it,
/// message 2 (no test loaded); on the 3830, after fewer than 512 bytes,
/// message 3, after 512, message D. Diagnostic Load's byte, then
/// intervention required, message 8; the sense's bytes 8-23 zero.
#[test]
fn diagnostic_write_and_load() {
    for g in [IBM_3350, on_3880(IBM_3330), on_3880(IBM_3340_35), IBM_3330] {
        let name = format!("{} on the {:?}", g.name, g.control);
        let mut d = drive_at(g, 1);
        let e = diagnostic(&mut d, None, 0x73, 512, &[0; 512]);
        assert_eq!(e.csw, (0x110, UC, 0), "{name}");
        assert_eq!((e.sense[0], e.sense[7]), (COMMAND_REJECT, 0x05), "{name}");
        let e = diagnostic(&mut d, Some(0x04), 0x53, 1, &[1]);
        assert_eq!(e.csw, (0x110, END | UC, 0), "{name}");
        assert_eq!(
            (e.sense[0], e.sense[1], e.sense[7]),
            (INTERVENTION_REQUIRED, 0, 0x08),
            "{name}"
        );
        assert!(e.sense[8..].iter().all(|&b| b == 0), "{name}");
    }
    let mut d = drive_at(IBM_3330, 1);
    let e = diagnostic(&mut d, Some(0x04), 0x73, 511, &[0; 511]);
    assert_eq!(e.csw, (0x110, END | UC, 0));
    assert_eq!(
        (e.sense[0], e.sense[7]),
        (COMMAND_REJECT, message::COUNT_TOO_SHORT)
    );
    let e = diagnostic(&mut d, Some(0x04), 0x73, 512, &[0; 512]);
    assert_eq!(e.csw, (0x110, END | UC, 0));
    assert_eq!((e.sense[0], e.sense[7]), (COMMAND_REJECT, 0x0D));
}

/// Q3: Diagnostic Control checks the file mask, then its count, then its
/// four bytes, each ending with channel end, device end and unit check.
#[test]
fn diagnostic_control_checks_in_order() {
    for g in [IBM_3350, on_3880(IBM_3330), IBM_3380] {
        let name = g.name;
        let mut d = drive_at(g, 1);
        // No permission: message 5, whatever the count and bytes.
        let e = diagnostic(&mut d, None, 0xF3, 3, &[5, 0, 0]);
        assert_eq!(e.csw, (0x110, END | UC, 0), "{name}");
        assert_eq!((e.sense[0], e.sense[7]), (COMMAND_REJECT, 0x05), "{name}");
        let e = diagnostic(&mut d, Some(0x00), 0xF3, 4, &[2, 0x80, 0, 0]);
        assert_eq!(e.sense[7], 0x05, "{name}: a mask without bit 5");
        // A short count: message 3, whatever the bytes.
        let e = diagnostic(&mut d, Some(0x04), 0xF3, 3, &[5, 0, 0]);
        assert_eq!(e.csw, (0x110, END | UC, 0), "{name}");
        assert_eq!((e.sense[0], e.sense[7]), (COMMAND_REJECT, 0x03), "{name}");
        // Bytes not valid: message 4.
        for p in [
            [0x02, 0x10, 0, 0],
            [0x02, 0x00, 0, 0],
            [0x02, 0xC0, 0, 0],
            [0x02, 0x80, 0, 1],
            [0x02, 0x40, 1, 0],
            [0x08, 0x80, 0, 0],
            [0x08, 0, 0, 1],
            [0x01, 0, 0, 0],
            [0x00, 0, 0, 0],
            [0x04, 0, 0, 0],
            [0x05, 0, 0, 0],
        ] {
            let e = diagnostic(&mut d, Some(0x04), 0xF3, 4, &p);
            assert_eq!(e.csw, (0x110, END | UC, 0), "{name} {p:02X?}");
            assert_eq!(
                (e.sense[0], e.sense[7]),
                (COMMAND_REJECT, message::INVALID_ARGUMENT),
                "{name} {p:02X?}"
            );
        }
        // Valid: channel end and device end.
        for p in [[0x08, 0, 0, 0], [0x02, 0x80, 0, 0], [0x08, 0, 0, 0]] {
            let e = diagnostic(&mut d, Some(0x04), 0xF3, 4, &p);
            assert_eq!(e.csw, (0x110, END, 0), "{name} {p:02X?}");
        }
    }
    // Locate Data Checks with feature 3005.
    let mut d = drive_at(the_3380_with_3005(), 1);
    let e = diagnostic(&mut d, Some(0x02), 0xF3, 4, &[1, 0, 0, 0]);
    assert_eq!(e.csw, (0x110, END, 0));
}

/// Q4: Inhibit Write's modifiers across the drives of a storage director
/// and its interfaces, X'40' escalating to the storage director when
/// another path is inhibited, Enable Write from any interface; a drive of
/// another storage director is never touched. The operator learns each
/// change once.
#[test]
fn inhibit_write_scopes() {
    let director = Director::new();
    let told: Arc<Mutex<Vec<(Writes, String)>>> = Arc::default();
    let into = told.clone();
    let a = drive_at(IBM_3350, 1)
        .with_director(director.clone())
        .with_notices(Box::new(move |w, text| {
            into.lock().unwrap().push((w, text))
        }));
    let b = drive_at(IBM_3350, 2).with_director(director.clone());
    let c = drive_at(IBM_3375, 3).with_director(director.clone());
    let other = drive_at(IBM_3350, 1);
    // A and B, 3350s, C, a 3375, of the storage director; another's 3350.
    let mut d = [a, b, c, other];
    let (one, two, client) = (LOCAL, PATHS, 1);
    let check = |d: &mut [Drive; 4], expected: [[bool; 3]; 4], step: &str| {
        for (k, d) in d.iter_mut().enumerate() {
            let m = if d.geometry.image_type == 0x50 {
                0x2B
            } else {
                0x28
            };
            for (i, from) in [one, two, client].into_iter().enumerate() {
                assert_eq!(
                    inhibited(d, from, m),
                    expected[k][i],
                    "{step}: drive {k}, interface {from:X}"
                );
            }
        }
    };
    let none = [false; 3];
    let all = [true; 3];
    check(&mut d, [none; 4], "at first");
    // X'80': every drive of the storage director, from every interface.
    assert_eq!(control(&mut d[0], one, [2, 0x80, 0, 0]), (0x110, END, 0));
    check(&mut d, [all, all, all, none], "X'80'");
    assert_eq!(control(&mut d[1], two, [8, 0, 0, 0]), (0x110, END, 0));
    check(&mut d, [none; 4], "enabled");
    // X'40': the path, to every drive; again from it, no change.
    let first = [true, false, false];
    assert_eq!(control(&mut d[0], one, [2, 0x40, 0, 0]), (0x110, END, 0));
    check(&mut d, [first, first, first, none], "X'40'");
    assert_eq!(control(&mut d[1], one, [2, 0x40, 0, 0]), (0x110, END, 0));
    check(&mut d, [first, first, first, none], "X'40' again");
    // X'40' from another path while the first is inhibited: the storage
    // director ([3880] p. 4-93).
    assert_eq!(control(&mut d[1], two, [2, 0x40, 0, 0]), (0x110, END, 0));
    check(&mut d, [all, all, all, none], "X'40' escalated");
    assert_eq!(control(&mut d[0], client, [8, 0, 0, 0]), (0x110, END, 0));
    check(&mut d, [none; 4], "enabled from another CPC");
    // X'20': the drives of the controller, from every interface; the 3375
    // has its own controller.
    assert_eq!(control(&mut d[0], two, [2, 0x20, 0, 0]), (0x110, END, 0));
    check(&mut d, [all, all, none, none], "X'20'");
    assert_eq!(control(&mut d[0], one, [8, 0, 0, 0]), (0x110, END, 0));
    check(&mut d, [none; 4], "enabled again");
    // Enable Write with nothing inhibited tells nothing.
    assert_eq!(control(&mut d[0], one, [8, 0, 0, 0]), (0x110, END, 0));
    let told = told.lock().unwrap();
    let kinds: Vec<Writes> = told.iter().map(|(w, _)| *w).collect();
    use Writes::{Enabled, Inhibited};
    assert_eq!(
        kinds,
        [Inhibited, Inhibited, Enabled, Inhibited, Enabled],
        "{told:#?}"
    );
    assert_eq!(
        told[0].1,
        "Diagnostic Control from its first channel path: writes inhibited on every drive of the \
         storage director"
    );
    assert_eq!(
        told[1].1,
        "Diagnostic Control from its first channel path: writes inhibited on that path, to every \
         drive of the storage director"
    );
    assert_eq!(
        told[2].1,
        "Diagnostic Control from another CPC's connection 1: writes enabled again on the storage \
         director"
    );
    assert_eq!(
        told[3].1,
        "Diagnostic Control from its channel path 2: writes inhibited on every drive of the \
         drive's controller"
    );
}

/// Q4 with two CPUs: X'40' from two paths at once, each on its own drive
/// of the storage director. Whichever comes second sees the other, so the
/// storage director ends inhibited every time.
#[test]
fn inhibits_from_two_cpus_escalate() {
    for _ in 0..50 {
        let director = Director::new();
        let mut a = drive_at(IBM_3350, 1).with_director(director.clone());
        let mut b = drive_at(IBM_3350, 2).with_director(director.clone());
        std::thread::scope(|s| {
            s.spawn(|| assert_eq!(control(&mut a, LOCAL, [2, 0x40, 0, 0]), (0x110, END, 0)));
            s.spawn(|| assert_eq!(control(&mut b, PATHS, [2, 0x40, 0, 0]), (0x110, END, 0)));
        });
        assert!(inhibited(&mut a, 7, 0x2B));
        assert!(inhibited(&mut b, PATHS + 1, 0x2B));
    }
}

/// Q4: the 24 sense bytes of an inhibited write on the 3330, the 3350 and
/// the 3380 on the 3880: equipment check and write inhibited, the drive
/// and its position, format 2 with message B on the 3350, message 8 ("No
/// message") on the others. A write out of sequence is rejected first.
#[test]
fn inhibited_write_sense_bytes() {
    for (g, byte4, byte7) in [
        (on_3880(IBM_3330), 0x31, 0x28),
        (IBM_3350, 0x40, 0x2B),
        (IBM_3380, 0x81, 0x28),
    ] {
        let mut d = drive_at(g, 1);
        assert_eq!(control(&mut d, LOCAL, [2, 0x80, 0, 0]), (0x110, END, 0));
        let (csw, s) = write_r1(&mut d, LOCAL, b"WORLD").unwrap_err();
        assert_eq!(csw, (0x120, END | UC, IL), "{}", g.name);
        let mut expected = vec![0u8; 24];
        expected[..8].copy_from_slice(&[
            EQUIPMENT_CHECK,
            WRITE_INHIBITED,
            0,
            0,
            byte4,
            0,
            1,
            byte7,
        ]);
        assert_eq!(s, expected, "{}", g.name);
        assert_eq!(r1(&mut d), HELLO, "{}", g.name);
        // Write Data right after the Seek: its sequence is checked first.
        let e = go(
            &mut d,
            &[ccw(0x07, 0x1000, CC, 6), ccw(0x05, DATA, 0, 5)],
            b"WORLD",
            &[(0x1000, &seek_arg(0, 1))],
        );
        assert_eq!(e.csw, (0x110, UC, 0), "{}", g.name);
        assert_eq!(
            (e.sense[0], e.sense[7]),
            (COMMAND_REJECT, message::INVALID_SEQUENCE)
        );
    }
}

/// N59 as amended by Q4: a read-only 3380 on the 3880 is a drive every
/// path of whose storage director is in the inhibit-write state, with the
/// same ending and sense bytes; Enable Write does not make it writable.
/// The 3990's keep unit check in initial status, format 0, message 0.
#[test]
fn read_only_3380_on_the_3880() {
    let mut d = drive_at(IBM_3380, 1).with_read_only();
    let (csw, s) = write_r1(&mut d, LOCAL, b"WORLD").unwrap_err();
    assert_eq!(csw, (0x120, END | UC, IL));
    let mut expected = vec![0u8; 24];
    expected[..8].copy_from_slice(&[EQUIPMENT_CHECK, WRITE_INHIBITED, 0, 0, 0x81, 0, 1, 0x28]);
    assert_eq!(s, expected);
    assert_eq!(control(&mut d, LOCAL, [8, 0, 0, 0]), (0x110, END, 0));
    assert!(inhibited(&mut d, LOCAL, 0x28));
    for g in [IBM_3390, on_3990(IBM_3380)] {
        let mut d = drive_at(g, 1).with_read_only();
        let (csw, s) = write_r1(&mut d, LOCAL, b"WORLD").unwrap_err();
        assert_eq!(csw, (0x120, UC, 0), "{}", g.name);
        assert_eq!(
            (s[0], s[1], s[7]),
            (EQUIPMENT_CHECK, WRITE_INHIBITED, 0),
            "{}",
            g.name
        );
    }
}

/// Q5: Diagnostic Sense/Read after Locate Data Checks: chained from a
/// read, the 1,024 bytes of the data checks found, none; not chained from
/// one, message 2 in initial status. The chain's end forgets Locate Data
/// Checks.
#[test]
fn diagnostic_sense_read_after_locate_data_checks() {
    let mut d = drive_at(the_3380_with_3005(), 1);
    let locate = |between: &[[u8; 8]], count: u16| {
        let mut ccws = vec![
            ccw(0x1F, 0x1010, CC, 1),
            ccw(0xF3, 0x1020, CC, 4),
            ccw(0x07, 0x1000, CC, 6),
            ccw(0x31, 0x1008, CC, 5),
            ccw(0x08, 0x118, 0, 0),
        ];
        ccws.extend_from_slice(between);
        ccws.push(ccw(0xC4, DATA, SLI, count));
        ccws
    };
    let args: [(u64, &[u8]); 4] = [
        (0x1000, &seek_arg(0, 1)),
        (0x1008, &[0, 0, 0, 1, 1]),
        (0x1010, &[0x02]),
        (0x1020, &[1, 0, 0, 0]),
    ];
    let read = ccw(0x06, 0x3000, CC, 5);
    let e = go(&mut d, &locate(&[read], 1024), &[], &args);
    assert_eq!(e.csw, (0x138, END, 0));
    let got = bytes(&e.mem, u64::from(DATA), 1025);
    assert!(got[..1024].iter().all(|&b| b == 0));
    assert_eq!(got[1024], 0xFF);
    // Without the read, or with a No-op after it.
    let e = go(&mut d, &locate(&[], 1024), &[], &args);
    assert_eq!(e.csw, (0x130, UC, 0));
    assert_eq!(
        (e.sense[0], e.sense[7]),
        (COMMAND_REJECT, message::INVALID_SEQUENCE)
    );
    let e = go(
        &mut d,
        &locate(&[read, ccw(0x03, 0, CC, 1)], 1024),
        &[],
        &args,
    );
    assert_eq!(e.csw, (0x140, UC, 0));
    assert_eq!(e.sense[7], message::INVALID_SEQUENCE);
    // The next chain's Diagnostic Sense/Read gives the trace buffer.
    let e = diagnostic(&mut d, None, 0xC4, 4092, &[]);
    assert_eq!(e.csw, (0x110, END, 0));
}

/// Q5: the trace buffer's length: 4,092 bytes, 5,632 on a 3380 with the
/// speed matching buffer; a shorter count takes the first bytes.
#[test]
fn diagnostic_sense_read_lengths() {
    for (g, length) in [
        (on_3880(IBM_3330), 4092),
        (IBM_3350, 4092),
        (IBM_3375, 4092),
        (IBM_3380, 4092),
        (with_speed_matching_buffer(IBM_3375), 4092),
        (with_speed_matching_buffer(IBM_3380), 5632),
    ] {
        let mut d = drive_at(g, 1);
        let e = diagnostic(&mut d, None, 0xC4, 8000, &[]);
        assert_eq!(e.csw, (0x110, END, 0), "{}", g.name);
        let got = bytes(&e.mem, u64::from(DATA), 8000);
        assert!(got[..length].iter().all(|&b| b == 0), "{}", g.name);
        assert!(got[length..].iter().all(|&b| b == 0xFF), "{}", g.name);
        let e = diagnostic(&mut d, None, 0xC4, 100, &[]);
        assert_eq!(e.csw, (0x110, END, 0), "{}", g.name);
        assert_eq!(bytes(&e.mem, u64::from(DATA), 101)[100], 0xFF, "{}", g.name);
    }
}

/// A diagnostic command on the 3880 loses the orientation, as a No-op
/// does: Read Data after Read Count and Diagnostic Sense reads the data of
/// the next record, not of the record whose count was read.
#[test]
fn diagnostic_sense_loses_orientation() {
    let read = |between: Option<[u8; 8]>| {
        let mut ccws = vec![ccw(0x07, 0x1000, CC, 6), ccw(0x12, 0x3000, CC, 8)];
        ccws.extend(between);
        ccws.push(ccw(0x06, 0x3010, SLI, 80));
        let mut d = drive_at(IBM_3350, 1);
        let e = go(&mut d, &ccws, &[], &[(0x1000, &seek_arg(0, 1))]);
        assert_eq!(e.csw.1, END, "{between:02X?}");
        bytes(&e.mem, 0x3010, 5)
    };
    let kept = read(None);
    let lost = read(Some(ccw(0x44, DATA, CC, 16)));
    assert_ne!(lost, kept);
    assert_eq!(lost, read(Some(ccw(0x03, 0, CC, 1))));
}

/// D198 Q5: a 3350 on two 3880 storage directors, X through its own
/// channel 1 and Y through channel 3, and a 3350 on Y alone through
/// channel 3. Diagnostic Control acts on the director it is issued
/// through, and a write asks the director of its interface: X'40' through
/// Y inhibits channel 3 at Y, for both drives, and not the path through
/// X; Enable Write through X leaves Y's inhibit, through Y ends it; X'80'
/// through X inhibits every drive's writes through X alone.
#[test]
fn inhibit_write_through_one_of_two_directors() {
    let (x, y) = (Sd::new(), Sd::new());
    let mut d = drive_at(IBM_3350, 1).with_routes(vec![x.on(1), y.on(3)]);
    let mut e = drive_at(IBM_3350, 2).with_routes(vec![y.on(3)]);
    assert_eq!(control(&mut d, PATHS, [2, 0x40, 0, 0]), (0x110, END, 0));
    assert!(inhibited(&mut d, PATHS, 0x2B));
    assert!(!inhibited(&mut d, LOCAL, 0x2B));
    assert!(inhibited(&mut e, LOCAL, 0x2B));
    assert_eq!(control(&mut d, LOCAL, [8, 0, 0, 0]), (0x110, END, 0));
    assert!(inhibited(&mut e, LOCAL, 0x2B));
    assert_eq!(control(&mut e, LOCAL, [8, 0, 0, 0]), (0x110, END, 0));
    assert!(!inhibited(&mut d, PATHS, 0x2B));
    assert!(!inhibited(&mut e, LOCAL, 0x2B));
    assert_eq!(control(&mut d, LOCAL, [2, 0x80, 0, 0]), (0x110, END, 0));
    assert!(inhibited(&mut d, LOCAL, 0x2B));
    assert!(!inhibited(&mut d, PATHS, 0x2B));
    assert!(!inhibited(&mut e, LOCAL, 0x2B));
}

/// D198: each drive numbers the other CPCs' connections to it from one,
/// so the storage director keeps a connection's path under its drive.
/// X'40' from client 1 of one drive of a 3880 inhibits that connection's
/// writes, not those of client 1 of another drive of the director, nor
/// the CPC's own path. X'40' from that other connection then finds
/// another path inhibited, and inhibits the director.
#[test]
fn a_clients_path_is_its_drives_own() {
    let director = Director::new();
    let mut a = drive_at(IBM_3350, 1).with_director(director.clone());
    let mut b = drive_at(IBM_3350, 2).with_director(director);
    assert_eq!(control(&mut a, 1, [2, 0x40, 0, 0]), (0x110, END, 0));
    assert!(inhibited(&mut a, 1, 0x2B));
    assert!(!inhibited(&mut b, 1, 0x2B));
    assert!(!inhibited(&mut a, LOCAL, 0x2B));
    assert_eq!(control(&mut b, 1, [2, 0x40, 0, 0]), (0x110, END, 0));
    assert!(inhibited(&mut b, LOCAL, 0x2B));
    assert!(inhibited(&mut a, 2, 0x2B));
}
