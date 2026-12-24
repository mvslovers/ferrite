//! The 3370's medium (D199 Q3, Q4, Q5): Format Defective Block with its
//! sidecar and alternate area, the faults in a block's ID field and data
//! area, sense formats 4 and 5 against [3880] pp. 7-17 to 7-19, p. 6-2's
//! example, the restart from the Locate parameters, and the storage
//! director's contingent connection after a data check.

use super::*;
use crate::dasd::faults::{self as medium_faults, Order};
use crate::dasd::medium::{self, BlockFile};

/// Sets a fault as `fault <device> ...` does.
fn fault(d: &Drive, order: &str) {
    let words: Vec<&str> = order.split_whitespace().collect();
    match medium_faults::parse(&words) {
        Ok(Order::Set(f)) => {
            d.faults().unwrap().set(f).unwrap();
        }
        other => panic!("{order}: {other:?}"),
    }
}

/// A directory of its own for a test's sidecar.
fn directory(name: &str) -> std::path::PathBuf {
    let dir =
        std::env::temp_dir().join(format!("ferrite-fba-medium-{}-{name}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// The sidecar of an image `3370.fba` in `dir`, written by the drive.
fn store(dir: &std::path::Path) -> medium::Store {
    medium::Store {
        path: medium::sidecar_of(&dir.join("3370.fba")),
        lower: false,
        fsync: false,
    }
}

/// The blocks a sidecar names.
fn named(store: &medium::Store) -> Vec<u64> {
    let text = std::fs::read_to_string(&store.path).unwrap();
    medium::Flags::parse(&text, medium::Kind::Fba)
        .unwrap()
        .blocks
}

/// Format Defective Block of `block` on a device of `blocks` blocks.
fn format_defective(d: &mut Drive, blocks: u32, block: u32) -> u8 {
    located(d, blocks, loc(0x04, 0, 1, block), &[], &[]).unit
}

/// Reads `count` blocks from `first` with one CCW of their bytes at X'110'.
fn read(d: &mut Drive, count: u16, first: u32) -> Ran {
    located(
        d,
        1000,
        loc(0x06, 0, count, first),
        &[ccw(0x42, DATA, 0, count * 512)],
        &[],
    )
}

/// Writes `count` blocks of `fill` from `first`, the Locate's operation
/// `operation`.
fn write(d: &mut Drive, operation: u8, count: u16, first: u32, fill: u8) -> Ran {
    let bytes = vec![fill; usize::from(count) * 512];
    located(
        d,
        1000,
        loc(operation, 0, count, first),
        &[ccw(0x41, DATA, 0, count * 512)],
        &[(DATA, &bytes)],
    )
}

/// Format Defective Block flags the block, kept in the sidecar as the
/// file's block number (A2); the data stays at the block's place and the
/// block is read as before (N122); a block flagged already stays as it
/// is. The other models flag nothing (N53, N117).
#[test]
fn format_defective_block_flags_the_block() {
    let dir = directory("flags");
    let store = store(&dir);
    let file = BlockFile::new(vec![3], Some(store.clone()));
    // The device is blocks 100 to 1099 of its file: the file's block 3
    // is another part's.
    let mut d = drive(1000).with_sidecar(std::sync::Arc::clone(&file), 100);
    assert!(d.defective().is_empty());
    assert_eq!(format_defective(&mut d, 1000, 7), END);
    assert_eq!(d.defective(), [7]);
    assert_eq!(named(&store), [3, 107]);
    assert_eq!(format_defective(&mut d, 1000, 7), END);
    assert_eq!(format_defective(&mut d, 1000, 2), END);
    assert_eq!(d.defective(), [2, 7]);
    assert_eq!(named(&store), [3, 107, 102]);
    let r = read(&mut d, 1, 7);
    assert_eq!((r.unit, r.block_at(DATA)), (END, 7));
    // A drive of the file's next power-on: its part's blocks.
    let again = drive(1000).with_sidecar(BlockFile::new(named(&store), None), 100);
    assert_eq!(again.defective(), [2, 7]);
    let first = drive(100).with_sidecar(BlockFile::new(named(&store), None), 0);
    assert_eq!(first.defective(), [3]);
    let short = drive(3).with_sidecar(BlockFile::new(named(&store), None), 0);
    assert!(short.defective().is_empty());
    // The 0671 keeps none.
    let mut o = FbaDrive::new(image(1000), Model::Ibm0671)
        .with_sidecar(BlockFile::new(vec![5], Some(store.clone())), 0);
    assert!(o.defective().is_empty());
    assert_eq!(format_defective(&mut o, 1000, 6), END);
    assert!(o.defective().is_empty());
    assert_eq!(named(&store), [3, 107, 102]);
    std::fs::remove_dir_all(&dir).unwrap();
}

/// The alternate area holds 62 blocks a cylinder of 744 (N122): a device
/// of one cylinder has 62, one of 745 blocks two cylinders' 124. Then
/// unit check, command reject and operation incomplete, format 0 message
/// C ([3880] pp. 7-1, 7-4, 7-8), and the block is not flagged.
#[test]
fn the_alternate_space_exhausted() {
    let mut d = drive(744);
    for block in 0..62 {
        assert_eq!(format_defective(&mut d, 744, block), END, "{block}");
    }
    assert_eq!(format_defective(&mut d, 744, 62), FAILED);
    assert_eq!(
        check(&mut d),
        (
            COMMAND_REJECT,
            OPERATION_INCOMPLETE,
            message::ALTERNATES_EXHAUSTED
        )
    );
    assert_eq!(d.defective().len(), 62);
    // A block flagged already is no new one.
    assert_eq!(format_defective(&mut d, 744, 61), END);
    let mut d = drive(745);
    for block in 0..63 {
        assert_eq!(format_defective(&mut d, 745, block), END, "{block}");
    }
    assert_eq!(d.defective().len(), 63);
}

/// A sidecar that cannot be written: equipment check, and the block is
/// not flagged.
#[test]
fn a_sidecar_that_cannot_be_written() {
    let dir = directory("unwritten");
    let store = store(&dir);
    std::fs::remove_dir_all(&dir).unwrap();
    let mut d = drive(1000).with_sidecar(BlockFile::new(Vec::new(), Some(store)), 0);
    assert_eq!(format_defective(&mut d, 1000, 7), FAILED);
    assert_eq!(check(&mut d), (EQUIPMENT_CHECK, 0, message::NONE));
    assert!(d.defective().is_empty());
}

/// A correctable check in a data area (D199 Q5): format 5 message 0,
/// data check and correctable, the blocks transferred with the block in
/// error, the error displacement from the end of its data field and the
/// pattern ([3880] p. 7-19); the block goes to storage with the pattern's
/// bits inverted; command retry orients the program to the command's
/// first CCW (p. 6-8, Q6 (b)). In the last block no operation incomplete
/// and bytes 8-15 zero; in another, operation incomplete and the Locate
/// parameters that continue at the next block.
#[test]
fn a_correctable_data_check() {
    let mut d = drive(1000);
    fault(&d, "block 5 data correctable at 2 pattern 0307");
    let r = read(&mut d, 3, 3);
    assert_eq!((r.unit, r.csw, r.count), (FAILED, 0x118, 1536));
    assert_eq!(r.bytes(DATA + 1024, 4), [0, 0, 0x03, 0x02]);
    let s = sense(&mut d);
    assert_eq!(s[..3], [DATA_CHECK, 0, CORRECTABLE]);
    assert_eq!(s[7], 0x50);
    assert_eq!(s[8..16], [0; 8]);
    assert_eq!(s[16..18], [0, 3]);
    assert_eq!(s[18..20], 510u16.to_be_bytes());
    assert_eq!(s[20..24], [0x03, 0x07, 0, 0]);
    // The fault acts until cleared; in a block other than the last.
    let r = read(&mut d, 3, 4);
    assert_eq!((r.unit, r.csw), (FAILED, 0x118));
    assert_eq!(r.bytes(DATA + 512, 4), [0, 0, 0x03, 0x02]);
    let s = sense(&mut d);
    assert_eq!(s[..3], [DATA_CHECK, OPERATION_INCOMPLETE, CORRECTABLE]);
    assert_eq!(s[8..16], loc(0x06, 0, 1, 6));
    assert_eq!(s[16..18], [0, 2]);
    // The sense bytes 3-5: the block in error's place.
    let mut far = drive(2000);
    fault(&far, "block 1500 data correctable at 600 pattern 01020304");
    let r = located(
        &mut far,
        2000,
        loc(0x06, 0, 1, 1500),
        &[ccw(0x42, DATA, 0, 512)],
        &[],
    );
    assert_eq!(r.unit, FAILED);
    // The pattern moved into the block: its last four bytes.
    assert_eq!(r.bytes(DATA + 508, 4), [1, 2, 3, 4]);
    let s = sense(&mut far);
    // Block 1500: cylinder 2, head (1500 - 1488) / 62 = 0.
    assert_eq!(s[3..6], [0, 2, 0]);
    assert_eq!(s[18..20], [0, 4]);
    assert_eq!(s[20..24], [1, 2, 3, 4]);
}

/// [3880] p. 6-2's example as written: Locate, Read of 1024 bytes with
/// data chaining, a TIC, Read of 6 bytes with SLI; the error in bytes 6
/// and 7 of the third block. Sense bytes 16-17 3, 18-19 507, 20-21 the
/// pattern; "the indicated CCW address minus 8 points to CCW 2"; D + 5
/// has the pattern's first byte inverted, and byte 7 was not transferred.
#[test]
fn the_manuals_example_of_a_correctable_check() {
    let mut d = drive(1000);
    fault(&d, "block 2 data correctable at 5 pattern 0380");
    let p = dx(0xC0, 0, 0, 999);
    let l = loc(0x06, 0, 3, 0);
    let r = run(
        &mut d,
        &[
            ccw(0x63, DX, CC, 16),
            ccw(0x43, LOC, CC, 8),
            ccw(0x42, DATA, Ccw::CD, 1024),
            ccw(0x08, 0x120, 0, 0),
            ccw(0x42, 0x6000, SLI, 6),
        ],
        &[(DX, &p), (LOC, &l)],
    );
    assert_eq!((r.unit, r.csw, r.count), (FAILED, 0x118, 1024));
    assert_eq!(r.bytes(0x6000, 6), [0, 0, 0, 2, 0, 0x03]);
    let s = sense(&mut d);
    assert_eq!(s[16..18], [0, 3]);
    assert_eq!(s[18..20], 507u16.to_be_bytes());
    assert_eq!(s[20..22], [0x03, 0x80]);
}

/// An uncorrectable data area in the command's first block is retried
/// (p. 6-8): `temporary` is invisible; `permanent` ends with format 4
/// message 1 and permanent error, the block's offset from the beginning
/// of the media in bytes 18-21, no block transferred, the channel's
/// ordinary ending.
#[test]
fn an_uncorrectable_check_in_the_first_block() {
    let mut d = drive(1000);
    fault(&d, "block 5 data temporary");
    let r = read(&mut d, 2, 5);
    assert_eq!(
        (r.unit, r.block_at(DATA), r.block_at(DATA + 512)),
        (END, 5, 6)
    );
    fault(&d, "block 5 data permanent");
    let r = read(&mut d, 2, 5);
    assert_eq!((r.unit, r.csw, r.count), (FAILED, 0x118, 1024));
    assert_eq!(r.bytes(DATA, 4), [0; 4]);
    let s = sense(&mut d);
    assert_eq!(s[..3], [DATA_CHECK, PERMANENT_ERROR, 0]);
    assert_eq!(s[7], 0x41);
    assert_eq!(s[8..18], [0; 10]);
    assert_eq!(s[18..22], 5u32.to_be_bytes());
    assert_eq!(s[22..24], [0, 0]);
}

/// An uncorrectable data area in a later block (p. 6-8): the blocks
/// before it are transferred, format 4 message 1 without permanent
/// error, operation incomplete, the Locate parameters that continue at
/// the block in error, the blocks transferred without it; the program is
/// oriented to the command's first CCW. Its restart reads the block
/// first: a `temporary` fault reads, a `permanent` one ends the restart
/// in its first block with permanent error.
#[test]
fn an_uncorrectable_check_in_a_later_block() {
    for (kind, restarted) in [("temporary", END), ("permanent", FAILED)] {
        let mut d = drive(1000);
        fault(&d, &format!("block 12 data {kind}"));
        let r = read(&mut d, 4, 10);
        assert_eq!((r.unit, r.csw, r.count), (FAILED, 0x118, 2048), "{kind}");
        assert_eq!((r.block_at(DATA), r.block_at(DATA + 512)), (10, 11));
        assert_eq!(r.bytes(DATA + 1024, 4), [0; 4]);
        let s = sense(&mut d);
        assert_eq!(s[..3], [DATA_CHECK, OPERATION_INCOMPLETE, 0], "{kind}");
        assert_eq!(s[7], 0x41);
        assert_eq!(s[8..16], loc(0x06, 0, 2, 12));
        assert_eq!(s[16..18], [0, 2]);
        assert_eq!(s[18..22], 12u32.to_be_bytes());
        // The restart from the sense bytes, the data address 2 x 512 on
        // (p. 6-3's restart CCW 2).
        let l: [u8; 8] = s[8..16].try_into().unwrap();
        let r = located(&mut d, 1000, l, &[ccw(0x42, DATA + 1024, 0, 1024)], &[]);
        assert_eq!(r.unit, restarted, "{kind}");
        if restarted == END {
            assert_eq!((r.block_at(DATA + 1024), r.block_at(DATA + 1536)), (12, 13));
        } else {
            let s = sense(&mut d);
            assert_eq!(s[..2], [DATA_CHECK, PERMANENT_ERROR]);
            assert_eq!(s[7], 0x41);
        }
    }
}

/// The Locate parameters are in the data set's numbering, and a write
/// continues with its own operation; read replicated data with read data
/// (our reading, N122).
#[test]
fn the_locate_parameters_continue_the_operation() {
    let mut d = drive(1000);
    fault(&d, "block 102 data temporary");
    let p = dx(0xC0, 100, 10, 20);
    let l = loc(0x06, 0, 3, 11);
    let r = run(
        &mut d,
        &[
            ccw(0x63, DX, CC, 16),
            ccw(0x43, LOC, CC, 8),
            ccw(0x42, DATA, 0, 1536),
        ],
        &[(DX, &p), (LOC, &l)],
    );
    assert_eq!(r.unit, FAILED);
    let s = sense(&mut d);
    assert_eq!(s[8..16], loc(0x06, 0, 2, 12));
    assert_eq!(s[18..22], 102u32.to_be_bytes());
    // Read replicated data, a unit of two blocks twice: the first unit.
    fault(&d, "block 6 data temporary");
    let r = located(
        &mut d,
        1000,
        loc(0x02, 4, 2, 5),
        &[ccw(0x42, DATA, 0, 1024)],
        &[],
    );
    assert_eq!(r.unit, FAILED);
    let s = sense(&mut d);
    assert_eq!(s[8..16], loc(0x06, 0, 1, 6));
    // A write's ID field: write data, and write and check data.
    for operation in [0x01, 0x05] {
        let mut d = drive(1000);
        fault(&d, "block 31 id permanent");
        let r = write(&mut d, operation, 3, 30, 0xAA);
        assert_eq!(r.unit, FAILED);
        let s = sense(&mut d);
        assert_eq!(s[8..16], loc(operation, 0, 2, 31));
    }
}

/// An ID field (p. 6-9): `temporary` is "reoriented and repeated",
/// invisible, in a read and in a write; `permanent` is "data check,
/// permanent error, and uncorrectable block ID", format 4 message 0,
/// before the block's data, with operation incomplete in a block other
/// than the first (p. 7-3). The channel's ordinary ending: the residual
/// count is the bytes not transferred.
#[test]
fn an_id_field() {
    let mut d = drive(1000);
    fault(&d, "block 21 id temporary");
    assert_eq!(read(&mut d, 3, 20).unit, END);
    assert_eq!(write(&mut d, 0x01, 3, 20, 0x11).unit, END);
    fault(&d, "block 21 id permanent");
    let r = write(&mut d, 0x01, 3, 20, 0x22);
    assert_eq!((r.unit, r.csw, r.count), (FAILED, 0x118, 1024));
    let s = sense(&mut d);
    assert_eq!(
        s[..3],
        [DATA_CHECK, PERMANENT_ERROR | OPERATION_INCOMPLETE, 0]
    );
    assert_eq!(s[7], 0x40);
    assert_eq!(s[8..16], loc(0x01, 0, 2, 21));
    assert_eq!(s[16..18], [0, 1]);
    assert_eq!(s[18..22], 21u32.to_be_bytes());
    // Block 20 written, 21 and 22 not: they keep the earlier write.
    let r = read(&mut d, 1, 20);
    assert_eq!(r.bytes(DATA, 1), [0x22]);
    let r = read(&mut d, 2, 21);
    assert_eq!(r.unit, FAILED);
    assert_eq!((r.csw, r.count), (0x118, 1024));
    let s = sense(&mut d);
    assert_eq!(s[..2], [DATA_CHECK, PERMANENT_ERROR]);
    assert_eq!((s[7], s[8..16].to_vec()), (0x40, vec![0; 8]));
    let r = read(&mut d, 1, 22);
    assert_eq!(r.bytes(DATA, 1), [0x11]);
}

/// A fault in a data area does not act on a write: the drive writes, it
/// does not read the area (D199 Q5). The write does not end it.
#[test]
fn a_write_does_not_meet_a_data_area() {
    let mut d = drive(1000);
    fault(&d, "block 8 data permanent");
    assert_eq!(write(&mut d, 0x01, 1, 8, 0x33).unit, END);
    assert_eq!(write(&mut d, 0x05, 1, 8, 0x33).unit, END);
    assert_eq!(read(&mut d, 1, 8).unit, FAILED);
}

/// A fault acts its times; a defective block's faults no longer act, as
/// its references go to its alternate (D199 Q3).
#[test]
fn times_and_a_defective_block() {
    let mut d = drive(1000);
    fault(&d, "block 9 data permanent times 1");
    assert_eq!(read(&mut d, 1, 9).unit, FAILED);
    assert_eq!(read(&mut d, 1, 9).unit, END);
    fault(&d, "block 9 data permanent");
    fault(&d, "block 9 id permanent");
    assert_eq!(read(&mut d, 1, 9).unit, FAILED);
    assert_eq!(format_defective(&mut d, 1000, 9), END);
    let r = read(&mut d, 1, 9);
    assert_eq!((r.unit, r.block_at(DATA)), (END, 9));
    assert_eq!(write(&mut d, 0x01, 1, 9, 0x44).unit, END);
    // A temporary fault's times are its failing reads: the storage
    // director's retry reads the area again, and succeeds.
    let mut d = drive(1000);
    fault(&d, "block 3 id temporary times 2");
    fault(&d, "block 4 data temporary times 2");
    for _ in 0..2 {
        assert_eq!(read(&mut d, 1, 3).unit, END);
        assert_eq!(read(&mut d, 1, 4).unit, END);
    }
    assert!(d.faults().unwrap().list().is_empty());
}

/// A read beyond the first 64 blocks moved at once: the check in the
/// second part, the blocks before it transferred.
#[test]
fn a_check_after_the_first_64_blocks() {
    let mut d = drive(1000);
    fault(&d, "block 70 data correctable");
    let r = located(
        &mut d,
        1000,
        loc(0x06, 0, 100, 0),
        &[ccw(0x42, DATA, 0, 51_200)],
        &[],
    );
    assert_eq!(r.unit, FAILED);
    assert_eq!(r.block_at(DATA + 69 * 512), 69);
    assert_eq!(r.bytes(DATA + 70 * 512, 4), [0x80, 0, 0, 70]);
    assert_eq!(r.bytes(DATA + 71 * 512, 4), [0; 4]);
    let s = sense(&mut d);
    assert_eq!(s[16..18], 71u16.to_be_bytes());
    assert_eq!(s[8..16], loc(0x06, 0, 29, 71));
    assert_eq!(s[18..20], 512u16.to_be_bytes());
    fault(&d, "block 80 id permanent");
    let r = write(&mut d, 0x01, 100, 0, 0x55);
    assert_eq!((r.unit, r.count), (FAILED, (20 * 512) as u16));
}

/// The storage director reads on to the last block when the CCW's count
/// ends sooner: a fault there acts, though its data is not transferred.
#[test]
fn a_fault_beyond_the_ccw_count() {
    let mut d = drive(1000);
    fault(&d, "block 2 data correctable");
    let r = located(
        &mut d,
        1000,
        loc(0x06, 0, 3, 0),
        &[ccw(0x42, DATA, SLI, 512)],
        &[],
    );
    assert_eq!(r.unit, FAILED);
    assert_eq!(r.bytes(DATA + 512, 4), [0; 4]);
    assert_eq!(sense(&mut d)[16..18], [0, 3]);
    // Beyond the first 64 blocks the director reads on to the fault too.
    let mut d = drive(1000);
    fault(&d, "block 70 data permanent");
    let r = located(
        &mut d,
        1000,
        loc(0x06, 0, 80, 0),
        &[ccw(0x42, DATA, SLI, 512)],
        &[],
    );
    assert_eq!(r.unit, FAILED);
    assert_eq!(sense(&mut d)[16..22], [0, 70, 0, 0, 0, 70]);
    // A fault elsewhere: the short read ends as without.
    let mut d = drive(1000);
    fault(&d, "block 900 data permanent");
    let r = located(
        &mut d,
        1000,
        loc(0x06, 0, 3, 0),
        &[ccw(0x42, DATA, SLI, 512)],
        &[],
    );
    assert_eq!(r.unit, END);
}

/// Read IPL reads block 0 as a Read does: its faults act there.
#[test]
fn read_ipl_meets_block_0() {
    let ipl = |d: &mut Drive| run(d, &[ccw(0x02, DATA, 0, 512)], &[]);
    let mut d = drive(1000);
    fault(&d, "block 0 data temporary");
    assert_eq!(ipl(&mut d).unit, END);
    fault(&d, "block 0 data correctable at 3 pattern 01");
    let r = ipl(&mut d);
    assert_eq!((r.unit, r.csw, r.count), (FAILED, 0x108, 512));
    assert_eq!(r.bytes(DATA, 4), [0, 0, 0, 1]);
    let s = sense(&mut d);
    assert_eq!((s[1], s[7], s[16..18].to_vec()), (0, 0x50, vec![0, 1]));
    fault(&d, "block 0 data permanent");
    let r = ipl(&mut d);
    assert_eq!((r.unit, r.count), (FAILED, 512));
    assert_eq!(sense(&mut d)[..2], [DATA_CHECK, PERMANENT_ERROR]);
}

/// Formats 4 and 5 have the Locate parameters in byte 14, where format
/// 0 of a read-only 3370 has write inhibit (p. 7-10, D141).
#[test]
fn a_read_only_3370s_format_4() {
    let mut d = drive(1000).with_read_only();
    fault(&d, "block 300 data temporary");
    assert_eq!(read(&mut d, 2, 299).unit, FAILED);
    let s = sense(&mut d);
    assert_eq!(s[8..16], loc(0x06, 0, 1, 300));
    assert_eq!(s[14], 0x01);
    assert_eq!(sense(&mut d)[14], 0x80);
}

/// The blocks read count the blocks transferred before the check
/// (D195 Q1); the 3370 has no count of data checks in format 6 ([3880]
/// p. 7-20, D199 Q8).
#[test]
fn the_blocks_read_before_a_check() {
    let mut d = drive(1000);
    fault(&d, "block 3 data correctable");
    assert_eq!(read(&mut d, 5, 1).unit, FAILED);
    fault(&d, "block 7 id permanent");
    assert_eq!(read(&mut d, 5, 5).unit, FAILED);
    // Write and check data: the blocks written with verify before an ID
    // field's check.
    fault(&d, "block 22 id permanent");
    assert_eq!(write(&mut d, 0x05, 5, 20, 0x66).unit, FAILED);
    let r = run(&mut d, &[ccw(0xA4, DATA, 0, 24)], &[]);
    assert_eq!(r.unit, END);
    assert_eq!(r.bytes(DATA + 8, 3), [0, 0, 5]);
    assert_eq!(r.bytes(DATA + 11, 4), [0; 4]);
    assert_eq!(r.bytes(DATA + 15, 3), [0, 0, 2]);
}

/// The drive looks at its blocks only while a fault is set (D199 Q4).
#[test]
fn the_drive_looks_only_while_a_fault_is_set() {
    let mut d = drive(1000);
    assert_eq!(read(&mut d, 1, 1).unit, END);
    assert!(!d.faulty);
    fault(&d, "block 999 data permanent");
    assert_eq!(read(&mut d, 1, 1).unit, END);
    assert!(d.faulty);
    d.faults().unwrap().clear(None);
    assert_eq!(read(&mut d, 1, 1).unit, END);
    assert!(!d.faulty);
}

/// Only the 3370 has faults; `fault` is refused for the others, with
/// the reason.
#[test]
fn only_the_3370_has_faults() {
    assert!(drive(1000).faults().is_ok());
    let o = FbaDrive::new(image(1000), Model::Ibm0671);
    let why = o.faults().unwrap_err();
    assert!(
        why.contains("the 0671's errors of the medium are not modelled"),
        "{why}"
    );
    assert!(ibm3310(1000).faults().is_err());
    // The 3370's scope: its blocks, four bytes of pattern, no ID
    // correction.
    let d = drive(1000);
    let set = |order: &str| {
        let words: Vec<&str> = order.split_whitespace().collect();
        match medium_faults::parse(&words) {
            Ok(Order::Set(f)) => d.faults().unwrap().set(f),
            other => panic!("{other:?}"),
        }
    };
    assert!(set("block 1000 data permanent").is_err());
    assert!(set("block 999 data correctable pattern 0102030405").is_err());
    assert!(set("block 999 data correctable pattern 01020304").is_ok());
    assert!(set("block 999 id correctable").is_err());
}

/// A data check holds the 3370's storage director (D217, D199 N5): the
/// other drive's command gets busy and status modifier until the
/// holder's Sense, then its control-unit end.
#[test]
fn a_data_check_holds_the_storage_director() {
    let director = crate::dasd::Director::new();
    let mut a = drive(1000).with_director(std::sync::Arc::clone(&director));
    let mut b = drive(1000).with_director(director);
    fault(&a, "block 4 data permanent");
    assert_eq!(read(&mut a, 1, 4).unit, FAILED);
    assert!(cu_busy(&run(&mut b, &[ccw(0x03, 0, 0, 1)], &[])));
    assert_eq!(sense(&mut a)[..2], [DATA_CHECK, PERMANENT_ERROR]);
    assert_eq!(Device::status(&mut b), Some(unit::CONTROL_UNIT_END));
    assert_eq!(noop(&mut b), END);
}
