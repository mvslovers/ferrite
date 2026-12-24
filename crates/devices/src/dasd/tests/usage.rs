//! The usage counts of the 3830 and the 3880 (D195): which commands
//! count on which drive, the format 6 bytes of Read and Reset Buffered
//! Log, the 3380's counts at the end of the chain, a drive on several
//! interfaces, and the offload when a counter overflows.

use super::*;
use ferrite_ccw::PATHS;

const UC: u8 = unit::UNIT_CHECK;
/// Where Read and Reset Buffered Log and Sense put their bytes.
const LOG: u32 = 0x3000;

/// The track size of a drive of `g`.
fn track_of(g: Geometry) -> u32 {
    match g.image_type {
        0x30 => 13_312,
        0x40 => 8_704,
        0x50 => 19_456,
        0x75 => 35_840,
        _ => 47_616,
    }
}

/// A drive of `g` at drive address `n` with three cylinders, heads 0
/// and 1 of cylinder 0 formatted with R1 ("HELLO") and R2 (key "KEY2",
/// data "ABC"), its counts reset.
fn volume(g: Geometry, n: u8) -> Drive {
    let header = Header {
        heads: u32::from(g.heads),
        track_size: track_of(g),
        device_type: g.image_type,
        serial: *b"000000000195",
    };
    let image = if g.image_type == 0x75 {
        CkdImage::create_compressed(
            Cursor::new(Vec::new()),
            header,
            3,
            ferrite_media::ckd::Format::Compressed,
            ferrite_media::ckd::Compression::None,
        )
        .unwrap()
    } else {
        CkdImage::create(Cursor::new(Vec::new()), header, 3).unwrap()
    };
    let mut d = Dasd::new(image, g, n).unwrap();
    format(&mut d, 0);
    format(&mut d, 1);
    buffered_log(&mut d);
    d
}

/// Read and Reset Buffered Log alone: its 24 bytes.
fn buffered_log(d: &mut dyn Device) -> Vec<u8> {
    let (s, mem) = run(d, &[ccw(0xA4, LOG, 0, 24)], &[]);
    assert_eq!(csw(s), (0x108, END, 0));
    bytes(&mem, u64::from(LOG), 24)
}

/// The format 6 bytes with drive byte `drive`, byte 7 `message`, the
/// bytes read or searched `read`, the access moves or seek commands
/// `seeks` and byte 18 `pair`.
fn log_of(drive: u8, message: u8, read: u32, seeks: u16, pair: u8) -> Vec<u8> {
    let mut log = vec![0u8; 24];
    log[2] = 0x10;
    log[4] = drive;
    log[7] = message;
    log[8..12].copy_from_slice(&read.to_be_bytes());
    log[16..18].copy_from_slice(&seeks.to_be_bytes());
    log[18] = pair;
    log
}

/// Adds `n` to a counter of `interface`'s set, as a program's end does
/// on the 3380.
fn owe(d: &mut Drive, interface: Interface, counter: Counter, n: u32) {
    let usage = d.usage.as_mut().unwrap();
    usage.add(interface, counter, n);
    usage.end_chain(interface);
}

/// A program of one command at X'100' whose argument is at X'1000': what
/// became of it.
fn one(d: &mut dyn Device, command: u8, argument: &[u8]) -> Start {
    run(d, &[ccw(command, 0x1000, SLI, 6)], &[(0x1000, argument)]).0
}

/// A Seek alone to cylinder `c`, head `h`; the program's ending ignored
/// (the 3830 ends a seek that moves with channel end alone, and device end
/// later).
fn seek(d: &mut dyn Device, command: u8, c: u16, h: u16) {
    match one(d, command, &seek_arg(c, h)) {
        Start::Completed(_) | Start::Immediate { .. } => {}
        other => panic!("{other:?}"),
    }
}

/// The reads and searches of one program on head 1: Read R0 (eight bytes
/// of data), Read Count, Key and Data of R1 (five), Read Home Address and
/// two Read Counts (none), Search Key Equal on R2 (four), Read Data of R2
/// (three) and Read Key and Data of R1, which has no key (five): 25
/// bytes, and the Seek.
fn reads(d: &mut dyn Device) {
    let (s, mem) = run(
        d,
        &[
            ccw(0x07, 0x1000, CC, 6),
            ccw(0x16, 0x2000, CC | SLI, 32),
            ccw(0x1E, 0x2100, CC | SLI, 64),
            ccw(0x1A, 0x2200, CC, 5),
            ccw(0x12, 0x2300, CC, 8),
            ccw(0x12, 0x2308, CC, 8),
            ccw(0x29, 0x1008, CC, 4),
            ccw(0x08, 0x130, 0, 0),
            ccw(0x06, 0x2400, CC | SLI, 16),
            ccw(0x0E, 0x2500, SLI, 16),
        ],
        &[
            (0x1000, &seek_arg(0, 1)),
            (0x1008, &[0xD2, 0xC5, 0xE8, 0xF2]),
        ],
    );
    assert_eq!(csw(s), (0x150, END, 0));
    assert_eq!(bytes(&mem, 0x2400, 3), [0xC1, 0xC2, 0xC3]);
    assert_eq!(bytes(&mem, 0x2500, 5), [0xC8, 0xC5, 0xD3, 0xD3, 0xD6]);
}

/// The seeks of one test, each a program of its own: Seek to cylinder 1,
/// Seek Head, Seek to cylinder 2, Read IPL (the arm to cylinder 0, R1's
/// five bytes of data), Seek to cylinder 1, Recalibrate, Seek to cylinder
/// 0 head 1. Five seek commands; five access moves, four on the 3380,
/// which does not count its recalibrate.
fn seeks(d: &mut dyn Device) {
    seek(d, 0x07, 1, 0);
    seek(d, 0x1B, 1, 2);
    seek(d, 0x07, 2, 0);
    let (s, mem) = run(d, &[ccw(0x02, 0x2000, SLI, 16)], &[]);
    assert_eq!(csw(s), (0x108, END, 0));
    assert_eq!(bytes(&mem, 0x2000, 5), [0xC8, 0xC5, 0xD3, 0xD3, 0xD6]);
    seek(d, 0x07, 1, 0);
    seek(d, 0x13, 0, 0);
    seek(d, 0x07, 0, 1);
}

/// Each drive counts what its storage director counts (D195 Q1): the
/// bytes of the key and data areas read or searched; access moves on the
/// 3330 on the 3880, the 3375 and the 3380 (not the 3380's recalibrate),
/// seek commands elsewhere; not the count areas, the home address, the
/// writes or the Search ID of formatting. Read and Reset Buffered Log
/// gives them in format 6 and resets them (Q2).
#[test]
fn which_commands_count_on_each_drive() {
    // The drive, its drive address and byte 4, byte 7 and byte 18, and
    // whether it counts access moves, its recalibrate among them.
    let drives = [
        ("3330 on the 3830", IBM_3330, 1, 0x31, 0x60, false, true),
        (
            "3330 on the 3880",
            on_3880(IBM_3330),
            1,
            0x31,
            0x68,
            true,
            true,
        ),
        ("3350", IBM_3350, 1, 0x40, 0x68, false, true),
        ("3340 on the 3830", IBM_3340_35, 2, 0x20, 0x60, false, true),
        (
            "3340 on the 3880",
            on_3880(IBM_3340_35),
            2,
            0x20,
            0x68,
            false,
            true,
        ),
        ("3375", IBM_3375, 5, 0x05, 0x68, true, true),
        ("3380", IBM_3380, 0, 0x80, 0x68, true, false),
    ];
    for (name, g, n, drive, message, moves, recalibrate) in drives {
        let mut d = volume(g, n);
        // A format: the Seek of the same cylinder alone, no access move.
        format(&mut d, 1);
        let seek_commands = u16::from(!moves);
        assert_eq!(
            buffered_log(&mut d),
            log_of(drive, message, 0, seek_commands, 0),
            "{name}"
        );
        reads(&mut d);
        assert_eq!(
            buffered_log(&mut d),
            log_of(drive, message, 25, seek_commands, 0),
            "{name}"
        );
        // Reset by the transfer.
        assert_eq!(
            buffered_log(&mut d),
            log_of(drive, message, 0, 0, 0),
            "{name}"
        );
        seeks(&mut d);
        let counted = match (moves, recalibrate) {
            (false, _) => 5,
            (true, true) => 5,
            (true, false) => 4,
        };
        assert_eq!(
            buffered_log(&mut d),
            log_of(drive, message, 5, counted, 0),
            "{name}"
        );
    }
    // Read Multiple Count, Key and Data on the 3880: the key and data
    // areas of each record it takes, from the next count after R0.
    let mut d = volume(IBM_3350, 1);
    let (s, _) = run(
        &mut d,
        &[
            ccw(0x07, 0x1000, CC, 6),
            ccw(0x1A, 0x2000, CC, 5),
            ccw(0x5E, 0x2100, SLI, 256),
        ],
        &[(0x1000, &seek_arg(0, 1))],
    );
    assert_eq!(csw(s), (0x118, END, 0));
    assert_eq!(buffered_log(&mut d), log_of(0x40, 0x68, 5 + 7, 1, 0));
}

/// The key areas count with the data areas: R0's key, the key of each
/// record Read Count, Key and Data takes, and a searched key at its
/// length on the track, whatever the CCW count (D195 Q1).
#[test]
fn the_key_areas_count_at_their_lengths() {
    let mut d = volume(on_3880(IBM_3330), 1);
    // R0 of head 2 with a key of two bytes and six of data, by Search
    // Home Address Equal and Write R0 under a file mask that permits it:
    // nothing read or searched.
    let r0 = [0, 0, 0, 2, 0, 2, 0, 6, 0xC1, 0xC2, 1, 2, 3, 4, 5, 6];
    let (s, _) = run(
        &mut d,
        &[
            ccw(0x1F, 0x1010, CC, 1),
            ccw(0x07, 0x1000, CC, 6),
            ccw(0x39, 0x1008, CC, 4),
            ccw(0x08, 0x110, 0, 0),
            ccw(0x15, 0x1100, 0, 16),
        ],
        &[
            (0x1000, &seek_arg(0, 2)),
            (0x1008, &[0, 0, 0, 2]),
            (0x1010, &[0xC0]),
            (0x1100, &r0),
        ],
    );
    assert_eq!(csw(s), (0x128, END, 0));
    assert_eq!(buffered_log(&mut d), log_of(0x31, 0x68, 0, 0, 0));
    // Read R0: its key and its data, eight bytes.
    let (s, mem) = run(
        &mut d,
        &[ccw(0x07, 0x1000, CC, 6), ccw(0x16, 0x2000, SLI, 32)],
        &[(0x1000, &seek_arg(0, 2))],
    );
    assert_eq!(csw(s), (0x110, END, 0));
    assert_eq!(bytes(&mem, 0x2000, 16), r0);
    assert_eq!(buffered_log(&mut d), log_of(0x31, 0x68, 8, 0, 0));
    // Read R0 of head 1 (eight bytes of data), then Read Count, Key and
    // Data of R1 (five) and of R2 (four of key, three of data).
    let (s, mem) = run(
        &mut d,
        &[
            ccw(0x07, 0x1000, CC, 6),
            ccw(0x16, 0x2000, CC | SLI, 32),
            ccw(0x1E, 0x2100, CC | SLI, 64),
            ccw(0x1E, 0x2200, SLI, 64),
        ],
        &[(0x1000, &seek_arg(0, 1))],
    );
    assert_eq!(csw(s), (0x120, END, 0));
    assert_eq!(
        bytes(&mem, 0x2208, 7),
        [0xD2, 0xC5, 0xE8, 0xF2, 0xC1, 0xC2, 0xC3]
    );
    assert_eq!(buffered_log(&mut d), log_of(0x31, 0x68, 8 + 5 + 7, 0, 0));
    // Search Key Equal on R2 with two bytes of argument, satisfied: the
    // key's four bytes on the track.
    let (s, _) = run(
        &mut d,
        &[
            ccw(0x07, 0x1000, CC, 6),
            ccw(0x31, 0x1008, CC, 5),
            ccw(0x08, 0x108, 0, 0),
            ccw(0x29, 0x1010, CC | SLI, 2),
            ccw(0x08, 0x118, 0, 0),
            ccw(0x03, 0, 0, 1),
        ],
        &[
            (0x1000, &seek_arg(0, 1)),
            (0x1008, &[0, 0, 0, 1, 2]),
            (0x1010, &[0xD2, 0xC5]),
        ],
    );
    assert_eq!(csw(s), (0x130, END, 0));
    assert_eq!(buffered_log(&mut d), log_of(0x31, 0x68, 4, 0, 0));
}

/// The bytes read of an overflow record: its key, and its data area in
/// each segment, at their lengths on the track, whatever the CCW count
/// (D195 Q1).
#[test]
fn an_overflow_record_counts_each_segment() {
    let mut d = volume(on_3880(IBM_3330), 1);
    // R1 on head 3 by Write Special Count, Key and Data, its second
    // segment R1 on head 4 (as `record_overflow`).
    let first: Vec<u8> = [&[0u8, 0, 0, 3, 1, 2, 0, 100][..], b"KY", &[1u8; 100]].concat();
    let second: Vec<u8> = [&[0u8, 0, 0, 4, 1, 0, 0, 200][..], &[2u8; 200]].concat();
    for (h, command, rec) in [(3u8, 0x01, &first), (4, 0x1D, &second)] {
        let (s, _) = run(
            &mut d,
            &[
                ccw(0x07, 0x1000, CC, 6),
                ccw(0x31, 0x1008, CC, 5),
                ccw(0x08, 0x108, 0, 0),
                ccw(command, 0x1100, 0, rec.len() as u16),
            ],
            &[
                (0x1000, &seek_arg(0, u16::from(h))),
                (0x1008, &[0, 0, 0, h, 0]),
                (0x1100, rec),
            ],
        );
        assert_eq!(csw(s).1, END, "head {h}");
    }
    buffered_log(&mut d);
    let (s, mem) = run(
        &mut d,
        &[
            ccw(0x07, 0x1000, CC, 6),
            ccw(0x31, 0x1008, CC, 5),
            ccw(0x08, 0x108, 0, 0),
            ccw(0x0E, 0x2000, SLI, 4),
        ],
        &[(0x1000, &seek_arg(0, 3)), (0x1008, &[0, 0, 0, 3, 1])],
    );
    assert_eq!(csw(s), (0x120, END, 0));
    assert_eq!(bytes(&mem, 0x2000, 4), [b'K', b'Y', 1, 1]);
    assert_eq!(
        buffered_log(&mut d),
        log_of(0x31, 0x68, 2 + 100 + 200, 0, 0)
    );
}

/// The 3380 adds a program's counts at its end: a Read and Reset Buffered
/// Log in the program does not report them ([3880] p. 4-64; D195 Q1).
#[test]
fn the_3380_counts_at_the_end_of_the_chain() {
    let mut d = volume(IBM_3380, 0);
    reads(&mut d);
    let (s, mem) = run(
        &mut d,
        &[
            ccw(0x07, 0x1000, CC, 6),
            ccw(0x16, 0x2000, CC | SLI, 32),
            ccw(0xA4, LOG, 0, 24),
        ],
        &[(0x1000, &seek_arg(1, 0))],
    );
    assert_eq!(csw(s), (0x118, END, 0));
    // The earlier program's 25 bytes, not this one's seek and R0.
    assert_eq!(
        bytes(&mem, u64::from(LOG), 24),
        log_of(0x80, 0x68, 25, 0, 0)
    );
    assert_eq!(buffered_log(&mut d), log_of(0x80, 0x68, 8, 1, 0));
    // The 3350 counts at once.
    let mut d = volume(IBM_3350, 1);
    let (s, mem) = run(
        &mut d,
        &[
            ccw(0x07, 0x1000, CC, 6),
            ccw(0x16, 0x2000, CC | SLI, 32),
            ccw(0xA4, LOG, 0, 24),
        ],
        &[(0x1000, &seek_arg(0, 1))],
    );
    assert_eq!(csw(s), (0x118, END, 0));
    assert_eq!(bytes(&mem, u64::from(LOG), 24), log_of(0x40, 0x68, 8, 1, 0));
}

/// The widths and the big-endian bytes: four bytes of bytes read, two of
/// seeks (D195 Q2).
#[test]
fn the_counts_are_big_endian_in_their_widths() {
    let mut d = volume(IBM_3350, 1);
    let usage = d.usage.as_mut().unwrap();
    usage.add(LOCAL, Counter::Read, 0x0102_0304);
    usage.add(LOCAL, Counter::Seeks, 0x0506);
    assert_eq!(
        buffered_log(&mut d),
        log_of(0x40, 0x68, 0x0102_0304, 0x0506, 0)
    );
    let usage = d.usage.as_mut().unwrap();
    usage.add(LOCAL, Counter::Read, u32::MAX);
    usage.add(LOCAL, Counter::Seeks, 0xFFFF);
    // At their widths, not beyond: no offload yet.
    assert!(matches!(
        one(&mut d, 0x03, &[]),
        Start::Completed(_) | Start::Immediate { .. }
    ));
    assert_eq!(
        buffered_log(&mut d),
        log_of(0x40, 0x68, u32::MAX, 0xFFFF, 0)
    );
}

/// A counter that would exceed its width stops at it, and the next Start
/// I/O on the drive meets unit check in initial status, the counts in
/// format 6 in the sense bytes; the Sense that reads them resets them
/// (D195 Q3, D197 Q1).
#[test]
fn an_overflow_is_offloaded_at_the_next_start_io() {
    for (g, n, drive, message, moves) in [
        (IBM_3330, 1, 0x31, 0x60, false),
        (IBM_3350, 1, 0x40, 0x68, false),
        (IBM_3375, 5, 0x05, 0x68, true),
        (IBM_3380, 0, 0x80, 0x68, true),
    ] {
        let mut d = volume(g, n);
        owe(&mut d, LOCAL, Counter::Read, 0xFFFF_FFF5);
        // R0's eight bytes fit, R1's five do not.
        let (s, _) = run(
            &mut d,
            &[
                ccw(0x07, 0x1000, CC, 6),
                ccw(0x16, 0x2000, CC | SLI, 32),
                ccw(0x1E, 0x2100, SLI, 64),
            ],
            &[(0x1000, &seek_arg(0, 1))],
        );
        assert_eq!(csw(s), (0x118, END, 0), "{g:?}");
        let seeks = u16::from(!moves);
        let record = log_of(drive, message, u32::MAX, seeks, 0);
        // TEST I/O, HALT I/O and TEST CHANNEL start no program: the
        // device's own status and its busy elsewhere do not offload.
        assert_eq!(Device::status(&mut d), None, "{g:?}");
        assert_eq!(Device::busy_elsewhere(&mut d), 0, "{g:?}");
        // Any command: unit check alone in initial status, Start I/O's
        // condition code 1 with the CSW stored.
        match one(&mut d, 0x07, &seek_arg(0, 1)) {
            Start::Rejected { unit, channel } => assert_eq!((unit, channel), (UC, 0)),
            other => panic!("{other:?}"),
        }
        assert_eq!(sense(&mut d), record, "{g:?}");
        assert_eq!(buffered_log(&mut d), log_of(drive, message, 0, 0, 0));
        assert!(matches!(
            one(&mut d, 0x07, &seek_arg(0, 1)),
            Start::Completed(_) | Start::Immediate { .. }
        ));
    }
}

/// The model choices of the offload (N113): a Sense as the first command
/// reads the counts without the unit check; one after an earlier unit
/// check reads that one's sense bytes, and the offload comes at the next
/// Start I/O; a program that does not sense meets the unit check again;
/// Device Reserve as the first command meets it too; a Read and Reset
/// Buffered Log later in a program offloads them; a system reset keeps
/// them.
#[test]
fn the_offload_and_the_sense_commands() {
    let owed = |d: &mut Drive| {
        owe(d, LOCAL, Counter::Seeks, 0x1_0000);
    };
    let record = log_of(0x40, 0x68, 0, 0xFFFF, 0);
    // A Sense first: the counts, channel end and device end, reset.
    let mut d = volume(IBM_3350, 1).with_channel_switch();
    owed(&mut d);
    assert_eq!(sense(&mut d), record);
    assert!(matches!(
        one(&mut d, 0x03, &[]),
        Start::Completed(_) | Start::Immediate { .. }
    ));
    assert_eq!(buffered_log(&mut d), log_of(0x40, 0x68, 0, 0, 0));
    // An earlier unit check's sense bytes first.
    let (s, _) = run(&mut d, &[ccw(0x07, 0x1000, 0, 6)], &[(0x1000, &[1; 6])]);
    assert_eq!(csw(s), (0x108, END | UC, 0));
    owed(&mut d);
    let earlier = sense(&mut d);
    assert_eq!(earlier[0], COMMAND_REJECT);
    assert!(matches!(
        one(&mut d, 0x03, &[]),
        Start::Rejected { unit: UC, .. }
    ));
    // Not sensed: the unit check again.
    assert!(matches!(
        one(&mut d, 0x07, &seek_arg(0, 1)),
        Start::Rejected { unit: UC, .. }
    ));
    assert_eq!(sense(&mut d), record);
    // Device Reserve first: unit check; the Sense reads the counts.
    owed(&mut d);
    let (s, _) = run(&mut d, &[ccw(0xB4, LOG, 0, 24)], &[]);
    assert!(matches!(s, Start::Rejected { unit: UC, .. }));
    assert!(!d.reserved());
    assert_eq!(sense(&mut d), record);
    // Device Reserve after the unit check reads them as Sense does.
    owed(&mut d);
    assert!(matches!(
        one(&mut d, 0x03, &[]),
        Start::Rejected { unit: UC, .. }
    ));
    let (s, mem) = run(&mut d, &[ccw(0xB4, LOG, 0, 24)], &[]);
    assert_eq!(csw(s), (0x108, END, 0));
    assert_eq!(bytes(&mem, u64::from(LOG), 24), record);
    assert!(d.reserved());
    csw(run(&mut d, &[ccw(0x94, LOG, 0, 24)], &[]).0);
    // An overflow in a program whose Read and Reset Buffered Log comes
    // after it: that transfers the counts, and no offload is owed.
    owe(&mut d, LOCAL, Counter::Seeks, 0xFFFF);
    let (s, mem) = run(
        &mut d,
        &[ccw(0x07, 0x1000, CC, 6), ccw(0xA4, LOG, 0, 24)],
        &[(0x1000, &seek_arg(0, 1))],
    );
    assert_eq!(csw(s), (0x110, END, 0));
    assert_eq!(bytes(&mem, u64::from(LOG), 24), record);
    assert!(matches!(
        one(&mut d, 0x03, &[]),
        Start::Completed(_) | Start::Immediate { .. }
    ));
    // A system reset keeps the counts and the offload owed (D195 Q5,
    // D197 Q2).
    owed(&mut d);
    Device::reset(&mut d);
    assert!(matches!(
        one(&mut d, 0x03, &[]),
        Start::Rejected { unit: UC, .. }
    ));
    assert_eq!(sense(&mut d), record);
    // TEST I/O asks the drive for its status, which offloads nothing.
    owed(&mut d);
    assert_eq!(Device::status(&mut d), None);
    assert_eq!(d.busy_elsewhere(), 0);
    assert!(matches!(
        one(&mut d, 0x03, &[]),
        Start::Rejected { unit: UC, .. }
    ));
}

/// Set Path Group ID and Sense Path Group ID as the first command neither
/// present an offload owed nor take it: they run "without testing the
/// status of the addressed device" ([3880] pp. 4-20, 4-60), and transfer
/// no sense (D197 Q1, a model choice, N113); Suspend Multipath
/// Reconnection presents it. On a drive without dynamic path selection
/// Set Path Group ID is no path command and presents it.
#[test]
fn the_path_commands_and_the_offload() {
    let record = log_of(0x80, 0x68, 0, 0xFFFF, 0);
    let mut d = volume(IBM_3380, 0);
    owe(&mut d, LOCAL, Counter::Seeks, 0x1_0000);
    let mut id = vec![0x00];
    id.extend(*b"SYSTEM-A-01");
    let (s, _) = run(&mut d, &[ccw(0xAF, 0x1000, 0, 12)], &[(0x1000, &id)]);
    assert_eq!(csw(s), (0x108, END, 0));
    let (s, mem) = run(&mut d, &[ccw(0x34, 0x2000, 0, 12)], &[]);
    assert_eq!(csw(s), (0x108, END, 0));
    assert_eq!(bytes(&mem, 0x2000, 12)[1..], *b"SYSTEM-A-01");
    match one(&mut d, 0x5B, &[]) {
        Start::Rejected { unit, channel } => assert_eq!((unit, channel), (UC, 0)),
        other => panic!("{other:?}"),
    }
    assert_eq!(sense(&mut d), record);
    assert!(d.usage.as_ref().unwrap().owed(LOCAL).is_none());
    // The 3350 has no path commands: Set Path Group ID is a command like
    // any other, and the first of the program.
    let mut d = volume(IBM_3350, 1);
    owe(&mut d, LOCAL, Counter::Seeks, 0x1_0000);
    let (s, _) = run(&mut d, &[ccw(0xAF, 0x1000, 0, 12)], &[(0x1000, &id)]);
    assert!(matches!(s, Start::Rejected { unit: UC, .. }), "{s:?}");
    assert_eq!(sense(&mut d), log_of(0x40, 0x68, 0, 0xFFFF, 0));
}

/// Set Path Group ID alone from `d` with byte 0 `byte0` and the ID `id`:
/// its ending, address 0 for one at initial selection.
fn spid(d: &mut dyn Device, byte0: u8, id: &[u8; 11]) -> (u32, u8, u8) {
    let mut arg = vec![byte0];
    arg.extend(id);
    match run(d, &[ccw(0xAF, 0x1000, 0, 12)], &[(0x1000, &arg)]).0 {
        Start::Rejected { unit, channel } | Start::Immediate { unit, channel, .. } => {
            (0, unit, channel)
        }
        s => csw(s),
    }
}

/// The unit status of a No-op alone from `d`.
fn noop(d: &mut dyn Device) -> u8 {
    match one(d, 0x03, &[]) {
        Start::Rejected { unit, .. } | Start::Immediate { unit, .. } => unit,
        s => csw(s).1,
    }
}

/// A Seek from the other CPC's interface, its program not ended: it holds
/// the drive.
fn held(d: &mut Drive) {
    let status = d.execute_from(1, 0x07, &mut Bytes(seek_arg(0, 1)));
    assert_eq!(status & UC, 0);
    let _ = d.deferred();
}

/// The offload where path groups are (D197 Q1 with D212): Set and Sense
/// Path Group ID neither present it nor take it, alone and beside another
/// interface's hold, and Suspend Multipath Reconnection is busy beside a
/// hold as before; the sense another interface's hold left is read first;
/// the offload is owed to an interface, not to its group, also beyond
/// the last channel letter; a system reset of the interface ends its
/// group and keeps the offload (D197 Q2).
#[test]
fn the_offload_and_the_path_groups() {
    const A: &[u8; 11] = b"SYSTEM-A-01";
    const ESTABLISH: u8 = 0x00;
    const CLIENT: Interface = 1;
    const BUSY: u8 = unit::BUSY;
    let shared = || {
        let mut d = volume(IBM_3380, 0).with_channel_switch();
        d.on_due(std::sync::Arc::new(|_| {}));
        d
    };
    // (a) Beside the other CPC's program, and alone once it ended.
    let mut d = shared();
    d.usage_counts().unwrap().offload(LOCAL);
    held(&mut d);
    assert_eq!(noop(&mut d), BUSY);
    assert_eq!(spid(&mut d, ESTABLISH, A), (0x108, END, 0));
    let (s, _) = run(&mut d, &[ccw(0x34, 0x2000, 0, 12)], &[]);
    assert_eq!(csw(s), (0x108, END, 0));
    assert!(matches!(
        one(&mut d, 0x5B, &[]),
        Start::Rejected { unit: BUSY, .. }
    ));
    d.chain_end_from(CLIENT);
    assert_eq!(spid(&mut d, ESTABLISH, A), (0x108, END, 0));
    assert!(d.usage.as_ref().unwrap().owed(LOCAL).is_some());
    assert_eq!(noop(&mut d), UC);
    assert_eq!(sense(&mut d), log_of(0x80, 0x68, 0, 0, 0));
    assert_eq!(noop(&mut d), END);
    // (b) The sense of a command chained to a Sense Path Group ID beside
    // the hold is read first; the offload waits for the next program.
    let mut d = shared();
    d.usage_counts().unwrap().offload(LOCAL);
    held(&mut d);
    let (s, _) = run(
        &mut d,
        &[ccw(0x34, 0x2000, CC, 12), ccw(0x03, 0, 0, 1)],
        &[],
    );
    assert_eq!(csw(s), (0x110, UC, 0));
    d.chain_end_from(CLIENT);
    let left = sense(&mut d);
    assert_eq!((left[0], left[7]), (0x80, 0x02));
    assert!(d.usage.as_ref().unwrap().owed(LOCAL).is_some());
    assert_eq!(noop(&mut d), UC);
    assert_eq!(sense(&mut d), log_of(0x80, 0x68, 0, 0, 0));
    // (c) Owed to the further path of a group: the other member's program
    // runs; the further path's meets it.
    let mut d = shared();
    for i in [LOCAL, PATHS] {
        assert_eq!(spid(&mut Other(&mut d, i), ESTABLISH, A), (0x108, END, 0));
    }
    d.usage_counts().unwrap().offload(PATHS);
    assert_eq!(noop(&mut d), END);
    assert_eq!(noop(&mut Other(&mut d, PATHS)), UC);
    assert_eq!(
        sense(&mut Other(&mut d, PATHS)),
        log_of(0x80, 0x69, 0, 0, 0)
    );
    // (d) Two interfaces beyond the last letter: the same letter, their
    // counts and their offloads apart.
    let mut d = volume(IBM_3380, 0)
        .with_channel_switch()
        .with_channels(1, 2);
    d.on_due(std::sync::Arc::new(|_| {}));
    seek(&mut Other(&mut d, CLIENT), 0x07, 1, 0);
    d.usage_counts().unwrap().offload(CLIENT + 1);
    assert_eq!(noop(&mut Other(&mut d, CLIENT)), END);
    assert_eq!(noop(&mut Other(&mut d, CLIENT + 1)), UC);
    assert_eq!(
        sense(&mut Other(&mut d, CLIENT + 1)),
        log_of(0x80, 0x69, 0, 0, 0)
    );
    assert_eq!(
        buffered_log(&mut Other(&mut d, CLIENT)),
        log_of(0x80, 0x69, 0, 1, 0)
    );
    // (e) A system reset of a member that owes it: out of the group, the
    // reservation the group's, the offload kept; after the reservation,
    // Set Path Group ID ends as ever and the next command meets it.
    let mut d = shared();
    for i in [LOCAL, PATHS] {
        assert_eq!(spid(&mut Other(&mut d, i), ESTABLISH, A), (0x108, END, 0));
    }
    csw(run(&mut Other(&mut d, PATHS), &[ccw(0xB4, 0x2000, 0, 24)], &[]).0);
    d.usage_counts().unwrap().offload(LOCAL);
    assert!(d.reset_from(LOCAL));
    assert!(d.reserved());
    assert_eq!(noop(&mut d), BUSY);
    csw(run(&mut Other(&mut d, PATHS), &[ccw(0x94, 0x2000, 0, 24)], &[]).0);
    assert!(!d.reserved());
    assert_eq!(spid(&mut d, ESTABLISH, A), (0x108, END, 0));
    assert_eq!(noop(&mut d), UC);
    assert_eq!(sense(&mut d), log_of(0x80, 0x68, 0, 0, 0));
    // The record of the further path's offload, presented and not read
    // when a system reset of that path ends its contingent allegiance:
    // the own path's next command resets the sense bytes, and its Sense
    // reads its own; the further path's offload stays owed.
    let mut d = shared();
    d.usage_counts().unwrap().offload(PATHS);
    assert_eq!(noop(&mut Other(&mut d, PATHS)), UC);
    assert!(!d.reset_from(PATHS));
    // Not read by another interface's Sense, which would reset the set.
    assert_eq!(sense(&mut d)[7], 0);
    assert!(d.usage.as_ref().unwrap().owed(PATHS).is_some());
    assert_eq!(noop(&mut d), END);
    assert_eq!(sense(&mut d)[7], 0);
    assert!(d.usage.as_ref().unwrap().owed(PATHS).is_some());
    assert_eq!(noop(&mut Other(&mut d, PATHS)), UC);
    assert_eq!(
        sense(&mut Other(&mut d, PATHS)),
        log_of(0x80, 0x69, 0, 0, 0)
    );
}

/// A drive on several interfaces (D135, D211): on the 3880 each has its
/// set, Read and Reset Buffered Log gives its own with its channel letter
/// (the CPC's own path A, its further paths B and on, then the other
/// CPCs), and an offload owed on one is presented on that one only; the
/// 3830 keeps one set for the drive (D195 Q1, N113).
#[test]
fn a_drive_on_several_interfaces() {
    for (g, n, drive) in [
        (IBM_3380, 0, 0x80),
        (IBM_3375, 5, 0x05),
        (IBM_3350, 1, 0x40),
    ] {
        let mut d = volume(g, n).with_channel_switch().with_channels(2, 8);
        d.on_due(std::sync::Arc::new(|_| {}));
        let moves = g.image_type != 0x50;
        // Each interface seeks to its own cylinder, from where the one
        // before left the arm.
        seek(&mut d, 0x07, 1, 0);
        seek(&mut Other(&mut d, PATHS), 0x07, 2, 0);
        seek(&mut Other(&mut d, 1), 0x07, 0, 0);
        // Its letter: in byte 7 on the 3375 (A-D) and the 3380 (A-H), the
        // channel pair in byte 18 on the 3350.
        for (i, letter) in [(LOCAL, 0u8), (PATHS, 1), (1, 2)] {
            let (message, pair) = if g.image_type == 0x50 {
                (0x68, (letter / 2) << 6)
            } else {
                (0x68 + letter, 0)
            };
            let log = buffered_log(&mut Other(&mut d, i));
            assert_eq!(log, log_of(drive, message, 0, 1, pair), "{g:?} {i}");
            let _ = moves;
        }
        // An offload owed on the further path: not on the others.
        owe(&mut d, PATHS, Counter::Seeks, 0x1_0000);
        assert!(matches!(
            one(&mut d, 0x03, &[]),
            Start::Completed(_) | Start::Immediate { .. }
        ));
        assert!(matches!(
            one(&mut Other(&mut d, 1), 0x03, &[]),
            Start::Completed(_) | Start::Immediate { .. }
        ));
        assert!(matches!(
            one(&mut Other(&mut d, PATHS), 0x03, &[]),
            Start::Rejected { unit: UC, .. }
        ));
        let (message, pair) = if g.image_type == 0x50 {
            (0x68, 0)
        } else {
            (0x69, 0)
        };
        assert_eq!(
            sense(&mut Other(&mut d, PATHS)),
            log_of(drive, message, 0, 0xFFFF, pair)
        );
    }
    // Beyond the letters of the 3375 (A-D) and of the switch: the last.
    let mut d = volume(IBM_3375, 5)
        .with_channel_switch()
        .with_channels(4, 8);
    d.on_due(std::sync::Arc::new(|_| {}));
    let log = buffered_log(&mut Other(&mut d, 1));
    assert_eq!(log[7], 0x6B);
    let mut d = volume(IBM_3380, 0)
        .with_channel_switch()
        .with_channels(1, 2);
    d.on_due(std::sync::Arc::new(|_| {}));
    assert_eq!(buffered_log(&mut Other(&mut d, PATHS + 3))[7], 0x69);
    // The 3830: one set for the drive, its offload on any interface.
    let mut d = volume(IBM_3330, 1).with_channel_switch();
    d.on_due(std::sync::Arc::new(|_| {}));
    seek(&mut d, 0x07, 1, 0);
    seek(&mut Other(&mut d, 1), 0x07, 2, 0);
    assert_eq!(
        buffered_log(&mut Other(&mut d, 1)),
        log_of(0x31, 0x60, 0, 2, 0)
    );
    owe(&mut d, LOCAL, Counter::Seeks, 0x1_0000);
    assert!(matches!(
        one(&mut Other(&mut d, 1), 0x03, &[]),
        Start::Rejected { unit: UC, .. }
    ));
    assert_eq!(
        sense(&mut Other(&mut d, 1)),
        log_of(0x31, 0x60, 0, 0xFFFF, 0)
    );
    // The operator's order for any path goes to that one set (D197 Q3).
    d.usage_counts().unwrap().offload(PATHS);
    assert_eq!(noop(&mut d), UC);
    assert_eq!(sense(&mut d), log_of(0x31, 0x60, 0, 0, 0));
}

/// No counts on the 2314 and the 3990 (D195 Q6): the 3990's Read and
/// Reset Buffered Log with no counts and Table 97's identifying bytes
/// (D221 Q4): the plant and serial number in bytes 15-19 as format 0's,
/// the subsystem identifier in bytes 20-21, X'6F' in byte 22; format 6,
/// message 0 (channel A) in byte 7; the drive in byte 4.
#[test]
fn no_counts_on_the_2314_and_the_3990() {
    let d = drive_2314();
    assert!(d.usage.is_none());
    let mut d = on_the_3990(IBM_3380_D).with_identity(0x183, 0x83, 0x0180);
    assert!(d.usage.is_none());
    let (s, mem) = run(&mut d, &[ccw(0xA4, LOG, 0, 24)], &[]);
    assert_eq!(csw(s), (0x108, END, 0));
    let log = bytes(&mem, u64::from(LOG), 24);
    let mut expected = [0u8; 24];
    expected[2] = 0x10;
    expected[4] = d.drive_byte();
    expected[7] = 0x60;
    expected[15..23].copy_from_slice(&[0x04, 0, 0, 0x01, 0x80, 0x01, 0x80, 0x6F]);
    assert_eq!(log, expected);
    // Format 0's bytes 15-19 after a unit check are the same.
    d.check(COMMAND_REJECT, 0, 0x04);
    let (s, mem) = run(&mut d, &[ccw(0x04, LOG, 0, 32)], &[]);
    assert_eq!(csw(s), (0x108, END, 0));
    assert_eq!(bytes(&mem, u64::from(LOG) + 15, 5), expected[15..20]);
}

/// `FERRITE_DASD_USAGE`: the highest counts and the offloads at the end
/// of the run.
#[test]
fn the_report_at_the_end_of_the_run() {
    let told = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let to = std::sync::Arc::clone(&told);
    let mut d =
        volume(IBM_3350, 1).with_usage_report(Box::new(move |text| to.lock().unwrap().push(text)));
    reads(&mut d);
    buffered_log(&mut d);
    seek(&mut d, 0x07, 1, 0);
    assert_eq!(Device::close(&mut d), None);
    assert_eq!(
        *told.lock().unwrap(),
        // The seeks of the two formats of `volume`.
        ["highest usage counts: read 25 of 4294967295, seeks 2 of 65535; offloads 0"]
    );
}

/// Another interface's Unconditional Reserve while the offload of a set
/// is presented (D213, N113): it reads the sense bytes of no unit check,
/// and takes the drive; the set stays owed to its own interface, whose
/// next Start I/O after the release meets the unit check and reads the
/// record ([3880] p. 2-8: "on that interface"). The storage director
/// stays with the unit check (D217), so the Unconditional Reserve comes
/// through the drive's other director (D198); through the same one it is
/// busy with status modifier.
#[test]
fn unconditional_reserve_and_the_offload_of_another_interface() {
    let mut d = volume(IBM_3380, 0).with_channel_switch();
    d.on_due(std::sync::Arc::new(|_| {}));
    d.usage_counts().unwrap().offload(PATHS);
    assert_eq!(noop(&mut Other(&mut d, PATHS)), UC);
    assert_eq!(noop(&mut d), unit::BUSY | unit::STATUS_MODIFIER);
    let (x, y) = (super::paths::Sd::new(), super::paths::Sd::new());
    let mut d = volume(IBM_3380, 0)
        .with_channel_switch()
        .with_routes(vec![x.on(1), y.on(3)]);
    d.on_due(std::sync::Arc::new(|_| {}));
    let clean = sense(&mut volume(IBM_3380, 0).with_channel_switch());
    d.usage_counts().unwrap().offload(PATHS);
    assert_eq!(noop(&mut Other(&mut d, PATHS)), UC);
    let (s, mem) = run(&mut d, &[ccw(0x14, 0x2000, 0x20, 24)], &[]);
    assert_eq!(csw(s), (0x108, END, 0));
    assert_eq!(bytes(&mem, 0x2000, 24), clean);
    assert!(d.usage.as_ref().unwrap().owed(PATHS).is_some());
    assert_eq!(noop(&mut Other(&mut d, PATHS)), unit::BUSY);
    let (s, _) = run(&mut d, &[ccw(0x94, 0x2000, 0x20, 24)], &[]);
    assert_eq!(csw(s), (0x108, END, 0));
    assert_eq!(noop(&mut Other(&mut d, PATHS)), UC);
    assert_eq!(
        sense(&mut Other(&mut d, PATHS)),
        log_of(0x80, 0x69, 0, 0, 0)
    );
    assert!(d.usage.as_ref().unwrap().owed(PATHS).is_none());
}

/// D198 Q7: a drive on two 3880s is lettered by the control unit each
/// interface comes through, at most that control unit's switch's
/// channels: its own channel and the third path through X are A and B,
/// the second path through Y A, the fourth through Y, beyond Y's two
/// channels, B; the other CPC after X's two paths, C.
#[test]
fn letters_by_storage_director() {
    for (g, n) in [(IBM_3380, 0), (IBM_3375, 5)] {
        let mut d = volume(g, n)
            .with_channel_switch()
            .with_channels(2, 8)
            .with_places(vec![(0, 8), (0, 2), (1, 8), (2, 2)]);
        d.on_due(std::sync::Arc::new(|_| {}));
        for (i, letter) in [
            (LOCAL, 0),
            (PATHS, 0),
            (PATHS + 1, 1),
            (PATHS + 2, 1),
            (1, 2),
        ] {
            let log = buffered_log(&mut Other(&mut d, i));
            assert_eq!(log[7], 0x68 + letter, "{} {i:#x}", g.name);
        }
    }
}
