//! No record found, end of cylinder, file protected and invalid track
//! format, which the manuals present in sense byte 1 alone (D196):
//! format 0, message 0 in byte 7 on every drive of the 3830 and the
//! 3880, also with operation incomplete in record overflow. Every one of
//! the 24 sense bytes is compared.

use super::*;

const UC: u8 = unit::UNIT_CHECK;
const OI: u8 = OPERATION_INCOMPLETE;

/// A drive of the case, its track size, and the sense bytes that do not
/// depend on the condition: byte 2 (the 3340's and the 3344's RPS, drive
/// type and data module) and byte 4 (drive 1's identification).
struct Case {
    g: Geometry,
    track: u32,
    byte2: u8,
    byte4: u8,
}

/// The drives of D196 Q1, each at drive 1, cylinder 0. Byte 4 is drive
/// B's code on the 3330 ([3880] p. 8-6), its bit on the 3340 and on the
/// 3880's 3350, the controller and drive on the 3344 on the 3880 ([3880]
/// p. 10-6) and on the 3375 ([3880] chapter 11), and on the 3380 the
/// dynamic path selection bit and the actuator 1 ([3880] p. 12-7; D212
/// Q8).
fn cases() -> Vec<Case> {
    let case = |g, track, byte2, byte4| Case {
        g,
        track,
        byte2,
        byte4,
    };
    vec![
        case(IBM_3330, 13_312, 0, 0x31),
        case(on_3880(IBM_3330), 13_312, 0, 0x31),
        case(IBM_3340_35, 8_704, 0x81, 0x40),
        case(on_3880(IBM_3340_35), 8_704, 0x81, 0x40),
        case(IBM_3344, 8_704, 0x8A, 0x40),
        case(on_3880(IBM_3344), 8_704, 0x8A, 0x01),
        case(IBM_3350, 19_456, 0, 0x40),
        case(IBM_3375, 35_840, 0, 0x01),
        case(IBM_3380, 47_616, 0, 0x81),
    ]
}

impl Case {
    fn name(&self) -> String {
        format!("{} on the {:?}", self.g.name, self.g.control)
    }

    /// The 24 sense bytes of a condition at cylinder 0, head `head`:
    /// format 0, message 0 (byte 7 zero), byte 1 the condition, byte 3
    /// the command to restart with after operation incomplete, byte 5
    /// the cylinder, byte 6 the head; the rest zero.
    fn sense(&self, byte1: u8, restart: u8, head: u16) -> Vec<u8> {
        let mut s = vec![0; 24];
        s[1] = byte1;
        s[2] = self.byte2;
        s[3] = restart;
        s[4] = self.byte4;
        s[6] = head as u8;
        s
    }
}

/// Seek to cylinder 0, head `h`, Search ID Equal (or multitrack) for
/// record `r`, TIC back, Read Data: how the program ended.
fn search(d: &mut Drive, h: u16, multitrack: bool, r: u8) -> (u32, u8, u8) {
    let code = if multitrack { 0xB1 } else { 0x31 };
    let (s, _) = run(
        d,
        &[
            ccw(0x07, 0x1000, CC, 6),
            ccw(code, 0x1008, CC, 5),
            ccw(0x08, 0x108, 0, 0),
            ccw(0x06, 0x3000, SLI, 80),
        ],
        &[(0x1000, &seek_arg(0, h)), (0x1008, &[0, 0, 0, h as u8, r])],
    );
    csw(s)
}

#[test]
fn no_record_found() {
    for c in cases() {
        let mut d = formatted_drive(c.g, c.track);
        // R9 is not on head 1: the second index point.
        assert_eq!(
            search(&mut d, 1, false, 9),
            (0x110, END | UC, 0),
            "{}",
            c.name()
        );
        assert_eq!(
            sense(&mut d),
            c.sense(NO_RECORD_FOUND, 0, 1),
            "{}",
            c.name()
        );
    }
}

#[test]
fn end_of_cylinder() {
    for c in cases() {
        let mut d = formatted_drive(c.g, c.track);
        // A multitrack search from the last head, for a record no track
        // of the cylinder has.
        let last = c.g.heads - 1;
        assert_eq!(
            search(&mut d, last, true, 9),
            (0x110, END | UC, 0),
            "{}",
            c.name()
        );
        assert_eq!(
            sense(&mut d),
            c.sense(END_OF_CYLINDER, 0, last),
            "{}",
            c.name()
        );
    }
}

#[test]
fn file_protected() {
    for c in cases() {
        let mut d = formatted_drive(c.g, c.track);
        // X'18' inhibits all seeks: the Seek after it, in initial status.
        let (s, _) = run(
            &mut d,
            &[ccw(0x1F, 0x1010, CC, 1), ccw(0x07, 0x1000, 0, 6)],
            &[(0x1000, &seek_arg(0, 2)), (0x1010, &[0x18])],
        );
        assert_eq!(csw(s), (0x110, UC, 0), "{}", c.name());
        assert_eq!(sense(&mut d), c.sense(FILE_PROTECTED, 0, 1), "{}", c.name());
    }
}

#[test]
fn invalid_track_format() {
    for c in cases() {
        let mut d = formatted_drive(c.g, c.track);
        // After R2 on head 1, R3 with a data area of the whole track.
        let dl = c.track as u16;
        let [d0, d1] = dl.to_be_bytes();
        let mut r3 = vec![0, 0, 0, 1, 3, 0, d0, d1];
        r3.resize(8 + usize::from(dl), 0x40);
        let (s, _) = run(
            &mut d,
            &[
                ccw(0x07, 0x1000, CC, 6),
                ccw(0x31, 0x1008, CC, 5),
                ccw(0x08, 0x108, 0, 0),
                ccw(0x1D, 0x4000, 0, r3.len() as u16),
            ],
            &[
                (0x1000, &seek_arg(0, 1)),
                (0x1008, &[0, 0, 0, 1, 2]),
                (0x4000, &r3),
            ],
        );
        assert_eq!(csw(s), (0x120, END | UC, 0), "{}", c.name());
        assert_eq!(
            sense(&mut d),
            c.sense(INVALID_TRACK_FORMAT, 0, 1),
            "{}",
            c.name()
        );
    }
}

/// Record overflow ([3880] pp. 5-5, 5-6): a segment on head `h` whose
/// next track has no R1 (no record found), a segment on the last head
/// (end of cylinder), and a mask that permits no head switch (file
/// protected), each with operation incomplete and Read Data, X'06', the
/// command to restart with in byte 3. The 3375 and the 3380 have no
/// record overflow.
#[test]
fn operation_incomplete_in_record_overflow() {
    for c in cases().into_iter().filter(|c| c.g.overflow) {
        let mut d = formatted_drive(c.g, c.track);
        let last = c.g.heads - 1;
        // R1 of 10 bytes with the overflow flag, after R0 of heads 2 and
        // the last.
        for h in [2, last] {
            let segment: Vec<u8> = [&[0u8, 0, 0, h as u8, 1, 0, 0, 10][..], &[3u8; 10]].concat();
            let (s, _) = run(
                &mut d,
                &[
                    ccw(0x07, 0x1000, CC, 6),
                    ccw(0x31, 0x1008, CC, 5),
                    ccw(0x08, 0x108, 0, 0),
                    ccw(0x01, 0x1100, 0, 18),
                ],
                &[
                    (0x1000, &seek_arg(0, h)),
                    (0x1008, &[0, 0, 0, h as u8, 0]),
                    (0x1100, &segment),
                ],
            );
            assert_eq!(csw(s), (0x120, END, 0), "{}: head {h}", c.name());
        }
        // Head 3 has R0 alone: no record found, at head 3.
        assert_eq!(
            search(&mut d, 2, false, 1),
            (0x120, END | UC, 0),
            "{}",
            c.name()
        );
        assert_eq!(
            sense(&mut d),
            c.sense(NO_RECORD_FOUND | OI, 0x06, 3),
            "{}",
            c.name()
        );
        assert_eq!(
            search(&mut d, last, false, 1),
            (0x120, END | UC, 0),
            "{}",
            c.name()
        );
        assert_eq!(
            sense(&mut d),
            c.sense(END_OF_CYLINDER | OI, 0x06, last),
            "{}",
            c.name()
        );
        // Seek, then X'18': no head switch.
        let (s, _) = run(
            &mut d,
            &[
                ccw(0x07, 0x1000, CC, 6),
                ccw(0x1F, 0x1010, CC, 1),
                ccw(0x31, 0x1008, CC, 5),
                ccw(0x08, 0x110, 0, 0),
                ccw(0x06, 0x3000, SLI, 80),
            ],
            &[
                (0x1000, &seek_arg(0, 2)),
                (0x1008, &[0, 0, 0, 2, 1]),
                (0x1010, &[0x18]),
            ],
        );
        assert_eq!(csw(s), (0x128, END | UC, 0), "{}", c.name());
        assert_eq!(
            sense(&mut d),
            c.sense(FILE_PROTECTED | OI, 0x06, 2),
            "{}",
            c.name()
        );
    }
}
