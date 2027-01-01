//! A disk's rotation in virtual time (D232 Q13): programs started with a
//! time base wait for their sectors, meet the area under the heads and
//! take their bytes' time; a drive never started keeps the static model
//! (D89).

use super::*;
use ferrite_ccw::{Completion, Idaws, start_watched};

const CE: u8 = unit::CHANNEL_END;
const DE: u8 = unit::DEVICE_END;

/// The 3330's revolution in TOD-clock units, 16.7 ms, and its bytes.
const R_3330: u64 = 16_700 * 4096;
const B_3330: u64 = 13_440;

/// The first time byte `b` of a drive of `bytes` a revolution of
/// `micros` µs is under the heads, counted from virtual time 0.
fn tod(b: u64, bytes: u64, micros: u64) -> u64 {
    (b * micros * 4096).div_ceil(bytes)
}

/// The 3330's [`tod`].
pub(super) fn tod_3330(b: u64) -> u64 {
    tod(b, B_3330, 16_700)
}

/// Runs the CCWs at X'100' with `data` in storage, started at virtual
/// time `now`; the program's ending and the storage after.
pub(super) fn run_at(
    d: &mut dyn Device,
    now: u64,
    ccws: &[[u8; 8]],
    data: &[(u64, &[u8])],
) -> (Completion, MainStorage) {
    let mem = MainStorage::new(64 * 1024);
    mem.write(0x100, &ccws.concat()).unwrap();
    for (a, b) in data {
        mem.write(*a, b).unwrap();
    }
    match start_watched(&mem, 0x100, d, Idaws::Bits24, None, Some(now)) {
        Start::Completed(c) => (c, mem),
        other => panic!("{other:?}"),
    }
}

/// The time a program took: the delays of its commands and its deferred
/// device end.
pub(super) fn took(c: &Completion) -> u64 {
    c.delay + c.deferred.map_or(0, |(t, _)| t)
}

/// Writes R1 to R`n` of `length` bytes without keys on cylinder 0, head
/// `h`, untimed.
fn records(d: &mut Drive, h: u16, n: u8, length: u16) {
    let mut ccws = vec![
        ccw(0x07, 0x1000, CC, 6),
        ccw(0x31, 0x1008, CC, 5),
        ccw(0x08, 0x108, 0, 0),
    ];
    let seek = seek_arg(0, h);
    let [h0, h1] = h.to_be_bytes();
    let search = [0, 0, h0, h1, 0];
    let [l0, l1] = length.to_be_bytes();
    let written: Vec<Vec<u8>> = (1..=n)
        .map(|r| {
            let mut v = vec![0, 0, h0, h1, r, 0, l0, l1];
            v.resize(8 + usize::from(length), r);
            v
        })
        .collect();
    let mut data: Vec<(u64, &[u8])> = vec![(0x1000, &seek), (0x1008, &search)];
    for (k, r) in written.iter().enumerate() {
        let at = 0x4000 + 0x1100 * k as u32;
        let flags = if k + 1 == written.len() { 0 } else { CC };
        ccws.push(ccw(0x1D, at, flags, 8 + length));
        data.push((u64::from(at), r));
    }
    let (s, _) = run(d, &ccws, &data);
    assert_eq!(csw(s).1, END);
}

/// Set Sector presents channel end at once and device end when the
/// sector comes round ([1592] p. 29; D232 Q6): sector 64 of the 3330 from
/// the index point half a revolution later, 8.35 ms; sector 10 with the
/// heads at sector 20 after (128 − 20 + 10)/128 revolutions; X'FF' at
/// once. A drive never started does not wait (D89).
#[test]
fn set_sector_waits_for_its_sector() {
    let mut d = drive();
    let seek = seek_arg(0, 0);
    let program = [ccw(0x07, 0x1000, CC, 6), ccw(0x23, 0x1008, 0, 1)];
    let (c, _) = run_at(&mut d, 0, &program, &[(0x1000, &seek), (0x1008, &[64])]);
    assert_eq!((c.unit, c.deferred), (CE, Some((R_3330 / 2, DE))));
    assert_eq!(R_3330 / 2, 8_350 * 4096);

    // The heads at sector 20: 20/128 of a revolution after time 0.
    let t = R_3330 * 20 / 128;
    let (c, _) = run_at(&mut d, t, &program, &[(0x1000, &seek), (0x1008, &[10])]);
    assert_eq!(c.deferred, Some((R_3330 * 118 / 128, DE)));

    // At the sector already: no wait.
    let (c, _) = run_at(&mut d, t, &program, &[(0x1000, &seek), (0x1008, &[20])]);
    assert_eq!((c.unit, c.deferred), (END, None));
    let (c, _) = run_at(&mut d, t, &program, &[(0x1000, &seek), (0x1008, &[0xFF])]);
    assert_eq!((c.unit, took(&c)), (END, 0));

    // Never started: at once, as before D232.
    let (s, _) = run(&mut d, &program, &[(0x1000, &seek), (0x1008, &[64])]);
    match s {
        Start::Completed(c) => assert_eq!((c.unit, c.delay, c.deferred), (END, 0, None)),
        other => panic!("{other:?}"),
    }
}

/// A read takes its bytes' time (D232 Q4, Q7): after Set Sector 2, the
/// sector of R1 ((237 + 0) / 105), the search of R1 passes its count area
/// to byte 237 + 135 and Read Data its 4,096 bytes; the program ends when
/// the data area has passed under the heads, at byte 4,468.
#[test]
fn a_read_takes_its_bytes_time() {
    let mut d = drive();
    records(&mut d, 1, 1, 4096);
    let seek = seek_arg(0, 1);
    let (c, mem) = run_at(
        &mut d,
        0,
        &[
            ccw(0x07, 0x1000, CC, 6),
            ccw(0x23, 0x1008, CC, 1),
            ccw(0x31, 0x1010, CC, 5),
            ccw(0x08, 0x110, 0, 0),
            ccw(0x06, 0x4000, 0, 4096),
        ],
        &[(0x1000, &seek), (0x1008, &[2]), (0x1010, &[0, 0, 0, 1, 1])],
    );
    assert_eq!(c.unit, END);
    assert_eq!(bytes(&mem, 0x4000, 4), [1; 4]);
    assert_eq!(took(&c), tod_3330(237 + 135 + 4096));
    // The Set Sector's wait is a sixty-fourth of a revolution, the rest
    // the count and the data.
    assert_eq!(tod_3330(210), R_3330 / 64);
}

/// A command without orientation meets the next count area to come
/// under the heads, "the next ID on the track (including R0)" ([1617] p.
/// 28; D232 Q5): Search ID Equal of R0 is satisfied until R0's count has
/// begun to pass; with the heads past R1's start, Read Count (the next
/// count after R0) reads R2's count, as on a drive never started only
/// after R1; past R2's start, R1's after the index point.
#[test]
fn an_unoriented_command_takes_the_next_count() {
    let mut d = drive();
    format(&mut d, 3);
    let seek = seek_arg(0, 3);
    // R0 from byte 237 − (135 + 8) = 94, R1 from 237, R2 from 237 + 140.
    // Satisfied, the status modifier skips the first No-op.
    let search = [
        ccw(0x07, 0x1000, CC, 6),
        ccw(0x31, 0x1008, CC, 5),
        ccw(0x03, 0, 0, 1),
        ccw(0x03, 0, 0, 1),
    ];
    for (at, satisfied) in [(0, true), (94, true), (95, false), (300, false)] {
        let (c, _) = run_at(
            &mut d,
            tod_3330(at),
            &search,
            &[(0x1000, &seek), (0x1008, &[0, 0, 0, 3, 0])],
        );
        assert_eq!(c.unit, END, "at {at}");
        assert_eq!(c.ccw_address == 0x120, satisfied, "at {at}");
    }
    let program = [ccw(0x07, 0x1000, CC, 6), ccw(0x12, 0x2000, 0, 8)];
    for (at, count) in [
        (0, [0, 0, 0, 3, 1, 0, 0, 5]),
        (237, [0, 0, 0, 3, 1, 0, 0, 5]),
        (300, [0, 0, 0, 3, 2, 4, 0, 3]),
    ] {
        let (c, mem) = run_at(&mut d, tod_3330(at), &program, &[(0x1000, &seek)]);
        assert_eq!(c.unit, END, "at {at}");
        assert_eq!(bytes(&mem, 0x2000, 8), count, "at {at}");
    }
    let (s, mem) = run(&mut d, &program, &[(0x1000, &seek)]);
    assert_eq!(csw(s).1, END);
    assert_eq!(bytes(&mem, 0x2000, 8), [0, 0, 0, 3, 1, 0, 0, 5]);
    // Past R2's start the index point comes first, then R0 and R1.
    let (c, mem) = run_at(&mut d, tod_3330(400), &program, &[(0x1000, &seek)]);
    assert_eq!(bytes(&mem, 0x2000, 8), [0, 0, 0, 3, 1, 0, 0, 5]);
    // To the index point and over R1's count area.
    assert_eq!(took(&c), tod_3330(B_3330 + 237 + 135) - tod_3330(400));
}

/// Multitrack across the index point goes on at the next track's
/// index point at once (D232 Q8): Read Count, Key and Data multitrack
/// with the heads past head 0's last record reads head 1's R1 in the
/// same revolution.
#[test]
fn multitrack_goes_on_in_the_same_revolution() {
    let mut d = drive();
    format(&mut d, 0);
    format(&mut d, 1);
    let seek = seek_arg(0, 0);
    let start = tod_3330(600);
    let (c, mem) = run_at(
        &mut d,
        start,
        &[ccw(0x07, 0x1000, CC, 6), ccw(0x9E, 0x2000, 0, 13)],
        &[(0x1000, &seek)],
    );
    assert_eq!(c.unit, END);
    assert_eq!(
        bytes(&mem, 0x2000, 13),
        *b"\0\0\0\x01\x01\0\0\x05\xC8\xC5\xD3\xD3\xD6"
    );
    // Head 1's R1 ends at byte 237 + 135 + 5 of the next revolution.
    assert_eq!(took(&c), tod_3330(B_3330 + 377) - start);
}

/// A search loop for a record that is not on the track ends with no
/// record found at the second index point (p. 89): two revolutions from
/// the index point.
#[test]
fn an_unsatisfied_search_loop_takes_two_revolutions() {
    let mut d = drive();
    format(&mut d, 2);
    let seek = seek_arg(0, 2);
    let (c, _) = run_at(
        &mut d,
        0,
        &[
            ccw(0x07, 0x1000, CC, 6),
            ccw(0x31, 0x1008, CC, 5),
            ccw(0x08, 0x108, 0, 0),
        ],
        &[(0x1000, &seek), (0x1008, &[0, 0, 0, 2, 9])],
    );
    assert_eq!(c.unit, END | unit::UNIT_CHECK);
    assert_eq!(took(&c), 2 * R_3330);
    assert_eq!(sense(&mut d)[1] & NO_RECORD_FOUND, NO_RECORD_FOUND);
}

/// The 3340's logical tracks are half a revolution each (D232 Q9): Set
/// Sector 32 on an even head waits 5.06 ms from the index point, on an
/// odd head 15.18 ms, as its index comes half a revolution later; half a
/// revolution on, the other way round.
#[test]
fn the_3340_turns_its_heads_halves() {
    let mut d = drive_3340(IBM_3340_35, 3);
    let half = 10_120 * 4096;
    for (now, head, wait) in [
        (0, 0, 5_060),
        (0, 1, 15_180),
        (half, 1, 5_060),
        (half, 0, 15_180),
    ] {
        let seek = seek_arg(0, head);
        let (c, _) = run_at(
            &mut d,
            now,
            &[ccw(0x07, 0x1000, CC, 6), ccw(0x23, 0x1008, 0, 1)],
            &[(0x1000, &seek), (0x1008, &[32])],
        );
        assert_eq!(c.deferred, Some((wait * 4096, DE)), "head {head} at {now}");
    }
}

/// Locate Record's sector on the 3390 (D232 Q6): device end when the
/// sector comes round, at 14.1 ms a revolution; sector 112 half a
/// revolution from the index point; X'FF' at once.
#[test]
fn locate_record_waits_for_its_sector() {
    let mut d = on_the_3990(IBM_3390);
    let extent = eckd::dx(0x00, 0xC0, 0, (0, 0), (1, 14));
    for (sector, ending) in [(112, (CE, Some((7_050 * 4096, DE)))), (0xFF, (END, None))] {
        let locate = eckd::lr(0x00, 0, 0, (0, 0), 0, sector, 0);
        let (c, _) = run_at(
            &mut d,
            0,
            &[ccw(0x63, 0x1000, CC, 16), ccw(0x47, 0x1010, 0, 16)],
            &[(0x1000, &extent), (0x1010, &locate)],
        );
        assert_eq!((c.unit, c.deferred), ending, "sector {sector}");
    }
}

/// A command that orients to the index point waits for it when the heads
/// are past it (D232 Q5): Read Home Address from byte 300 takes the rest
/// of the revolution and the home address up to R0's start; from the
/// index point only the home address.
#[test]
fn read_home_address_waits_for_the_index() {
    let mut d = drive();
    format(&mut d, 2);
    let seek = seek_arg(0, 2);
    let program = [ccw(0x07, 0x1000, CC, 6), ccw(0x1A, 0x2000, 0, 5)];
    for (at, end) in [(0, 94), (300, B_3330 + 94)] {
        let (c, mem) = run_at(&mut d, tod_3330(at), &program, &[(0x1000, &seek)]);
        assert_eq!(c.unit, END, "at {at}");
        assert_eq!(bytes(&mem, 0x2000, 5), [0, 0, 0, 0, 2], "at {at}");
        assert_eq!(took(&c), tod_3330(end) - tod_3330(at), "at {at}");
    }
}

/// Erase takes the rest of the revolution (D232 Q7): after the search of
/// R1 from the index point, the program ends at the next index point.
#[test]
fn erase_takes_the_rest_of_the_revolution() {
    let mut d = drive();
    format(&mut d, 2);
    let seek = seek_arg(0, 2);
    let (c, _) = run_at(
        &mut d,
        0,
        &[
            ccw(0x07, 0x1000, CC, 6),
            ccw(0x31, 0x1008, CC, 5),
            ccw(0x08, 0x108, 0, 0),
            ccw(0x11, 0x2000, 0, 8),
        ],
        &[(0x1000, &seek), (0x1008, &[0, 0, 0, 2, 1])],
    );
    assert_eq!(c.unit, END);
    assert_eq!(took(&c), R_3330);
}

/// The bytes of a revolution are the sector formula's, sectors times
/// divisor (D232 Q2, Q3 (a)), on every drive with sectors; the 2314 has
/// a layout of its own.
#[test]
fn the_rotation_agrees_with_the_sectors() {
    for g in [
        IBM_3330,
        IBM_3330_11,
        IBM_3350,
        IBM_3340_35,
        IBM_3340_70,
        IBM_3344,
        IBM_3375,
        IBM_3380,
        IBM_3380_K,
        IBM_3390,
        IBM_3390_9,
    ] {
        let r = g.rotation;
        assert_eq!(r.bytes, u32::from(g.sectors) * g.sector.1, "{}", g.name);
        assert_eq!(
            (r.layout, r.halves),
            (None, g.image_type == 0x40),
            "{}",
            g.name
        );
    }
    assert_eq!(IBM_2314.rotation.layout, Some(LAYOUT_2314));
}
