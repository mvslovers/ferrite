//! Read Sector per storage control (D233): the 3830 model 1 keeps the
//! last record's sector over a seek and a system reset ([1592] p. 48); the
//! 3830 model 2's 3330 gives zero after either ([1617] p. 40); the 3880
//! and the 3990 give zero after a system reset alone ([3880] p. 4-57).

use super::paths::{drive_of, shared};
use super::*;
use ferrite_ccw::PATHS;

/// A data transfer that keeps what the device stores.
struct Kept(Vec<u8>);

impl DataTransfer for Kept {
    fn fetch(&mut self, _: &mut [u8]) -> usize {
        0
    }

    fn store(&mut self, data: &[u8]) -> usize {
        self.0.extend_from_slice(data);
        data.len()
    }
}

/// Reads R1 of cylinder 0, head 1, in a program of its own.
fn read_r1(d: &mut dyn Device) {
    let (s, _) = run(
        d,
        &[
            ccw(0x07, 0x1000, CC, 6),
            ccw(0x31, 0x1008, CC, 5),
            ccw(0x08, 0x108, 0, 0),
            ccw(0x06, 0x2000, SLI, 8),
        ],
        &[(0x1000, &seek_arg(0, 1)), (0x1008, &[0, 0, 0, 1, 1])],
    );
    assert_eq!(csw(s), (0x120, END, 0));
}

/// Read Sector alone, or after a seek to cylinder 0, head 1: its byte.
fn read_sector(d: &mut dyn Device, seek: bool) -> u8 {
    let mut ccws = Vec::new();
    if seek {
        ccws.push(ccw(0x07, 0x1000, CC, 6));
    }
    ccws.push(ccw(0x22, 0x3000, 0, 1));
    let (s, mem) = run(d, &ccws, &[(0x1000, &seek_arg(0, 1))]);
    assert_eq!(csw(s).1, END);
    mem.read_u8(0x3000).unwrap()
}

/// Set Sector `sector` in a program of its own.
fn set_sector(d: &mut dyn Device, sector: u8) {
    let (s, _) = run(d, &[ccw(0x23, 0x1000, 0, 1)], &[(0x1000, &[sector])]);
    assert_eq!(csw(s).1, END);
}

/// The drives of D233, each with what a seek and a system reset do to the
/// sector of Read Sector, and its sector after Set Sector 10.
fn drives() -> [(Geometry, bool, bool, u8); 7] {
    [
        // The 3830 model 1 (as without a model): neither ([1592] p. 48).
        (IBM_3330, false, false, 7),
        // The 3830 model 2's 3330s: both ([1617] p. 40).
        (on_3830_model_2(IBM_3330), true, true, 0),
        (IBM_3330_11, true, true, 0),
        // The 3340 on the 3830 model 2: neither, minus 3 ([1617] p. 40).
        (IBM_3340_35, false, false, 7),
        // The 3880: the system reset alone ([3880] p. 4-57).
        (on_3880(IBM_3330), false, true, 6),
        (IBM_3350, false, true, 6),
        // The 3340 on the 3880 keeps its minus 3 (D132).
        (on_3880(IBM_3340_35), false, true, 7),
    ]
}

/// D233 Q2: a seek after a processed record gives zero on the 3830 model
/// 2's 3330 and keeps the record's sector elsewhere; a record processed
/// after the seek gives its sector again.
#[test]
fn a_seek_clears_the_sector_on_the_3830_model_2() {
    for (g, by_seek, _, _) in drives() {
        let mut d = drive_of(g);
        format(&mut d, 1);
        read_r1(&mut d);
        let r1 = read_sector(&mut d, false);
        assert_ne!(r1, 0, "{}", g.name);
        let expected = if by_seek { 0 } else { r1 };
        assert_eq!(read_sector(&mut d, true), expected, "{}", g.name);
        read_r1(&mut d);
        assert_eq!(read_sector(&mut d, false), r1, "{}", g.name);
    }
    // Model choice: each seek command, Recalibrate too (D233 Q2).
    for (command, arg) in [
        (0x07, seek_arg(0, 1)),
        (0x0B, seek_arg(0, 1)),
        (0x1B, seek_arg(0, 1)),
        (0x13, Vec::new()),
    ] {
        let mut d = drive_of(on_3830_model_2(IBM_3330));
        format(&mut d, 1);
        read_r1(&mut d);
        let (s, mem) = run(
            &mut d,
            &[ccw(command, 0x1000, CC, 6), ccw(0x22, 0x3000, 0, 1)],
            &[(0x1000, &arg)],
        );
        assert_eq!(csw(s).1, END, "{command:02X}");
        assert_eq!(mem.read_u8(0x3000).unwrap(), 0, "{command:02X}");
    }
}

/// D233 Q3: a system reset clears the sector on the 3880, the 3990 and the
/// 3830 model 2's 3330, both the record's and Set Sector's; the 3830
/// model 1 and the 3340 on the model 2 keep it.
#[test]
fn a_system_reset_clears_the_sector_where_the_manual_says_so() {
    for (g, _, by_reset, after_set) in drives() {
        let mut d = drive_of(g);
        format(&mut d, 1);
        read_r1(&mut d);
        let r1 = read_sector(&mut d, false);
        Device::reset(&mut d);
        let expected = if by_reset { 0 } else { r1 };
        assert_eq!(read_sector(&mut d, false), expected, "{}", g.name);
        set_sector(&mut d, 10);
        assert_eq!(read_sector(&mut d, false), after_set, "{}", g.name);
        Device::reset(&mut d);
        let expected = if by_reset { 0 } else { after_set };
        assert_eq!(read_sector(&mut d, false), expected, "{}", g.name);
    }
    // The 3990 as the 3880 (model choice): the record's sector is gone
    // after the reset.
    let mut d = drive_of(IBM_3390);
    format(&mut d, 1);
    read_r1(&mut d);
    assert_ne!(read_sector(&mut d, false), 0);
    Device::reset(&mut d);
    assert_eq!(read_sector(&mut d, false), 0);
}

/// D233 Q3: a system reset of the other interface in the middle of a
/// program leaves that program's Read Sector alone; a system reset of
/// the program's own interface clears it.
#[test]
fn a_system_reset_of_another_interface_leaves_a_program_alone() {
    for g in [on_3830_model_2(IBM_3330), on_3880(IBM_3330)] {
        let mut d = shared(g);
        format(&mut d, 1);
        read_r1(&mut d);
        let r1 = read_sector(&mut d, false);
        // A program of the drive's own channel: Seek, Search ID Equal R1,
        // Read Data, then the other interface's system reset, then Read
        // Sector.
        assert_eq!(
            Device::execute(&mut d, 0x07, &mut Bytes(seek_arg(0, 1))),
            END,
            "{}",
            g.name
        );
        // The search goes round the track as its TIC would take it back.
        let found = (0..4).any(|_| {
            Device::execute(&mut d, 0x31, &mut Bytes(vec![0, 0, 0, 1, 1]))
                == END | unit::STATUS_MODIFIER
        });
        assert!(found, "{}", g.name);
        assert_eq!(
            Device::execute(&mut d, 0x06, &mut Bytes(Vec::new())),
            END,
            "{}",
            g.name
        );
        d.reset_from(PATHS);
        let mut sector = Kept(Vec::new());
        assert_eq!(Device::execute(&mut d, 0x22, &mut sector), END);
        assert_eq!(sector.0, [r1], "{}", g.name);
        Device::chain_end(&mut d);
        // The program's own interface.
        d.reset_from(LOCAL);
        assert_eq!(read_sector(&mut d, false), 0, "{}", g.name);
    }
}
