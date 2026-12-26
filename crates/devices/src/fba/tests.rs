use super::*;
use ferrite_ccw::{Ccw, PATHS, Start, channel, start};
use ferrite_mem::MainStorage;
use std::io::Cursor;

type Drive = FbaDrive<Cursor<Vec<u8>>>;

const CC: u8 = Ccw::CC;
const SLI: u8 = Ccw::SLI;
const IL: u8 = channel::INCORRECT_LENGTH;

/// Where the tests put the parameters and the data.
const DX: u32 = 0x1000;
const LOC: u32 = 0x1010;
const LOC2: u32 = 0x1018;
const DATA: u32 = 0x4000;
const SENSE: u32 = 0x3000;

/// An image of `blocks` blocks, each with its number in its first four
/// bytes.
fn image(blocks: usize) -> FbaImage<Cursor<Vec<u8>>> {
    let mut v = vec![0u8; blocks * BLOCK];
    for (n, b) in v.chunks_mut(BLOCK).enumerate() {
        b[..4].copy_from_slice(&(n as u32).to_be_bytes());
    }
    FbaImage::open(Cursor::new(v), 0, None).unwrap()
}

fn drive(blocks: usize) -> Drive {
    let i = image(blocks);
    let model = Model::of(None, i.blocks()).unwrap();
    FbaDrive::new(i, model)
}

fn ccw(command: u8, address: u32, flags: u8, count: u16) -> [u8; 8] {
    let [_, a1, a2, a3] = address.to_be_bytes();
    let [c0, c1] = count.to_be_bytes();
    [command, a1, a2, a3, flags, 0, c0, c1]
}

/// Define Extent's parameters with a block size of 512.
fn dx(mask: u8, offset: u32, first: u32, last: u32) -> [u8; 16] {
    let mut p = [0u8; 16];
    p[0] = mask;
    p[2..4].copy_from_slice(&512u16.to_be_bytes());
    p[4..8].copy_from_slice(&offset.to_be_bytes());
    p[8..12].copy_from_slice(&first.to_be_bytes());
    p[12..16].copy_from_slice(&last.to_be_bytes());
    p
}

/// Locate's parameters.
fn loc(operation: u8, replication: u8, count: u16, relative: u32) -> [u8; 8] {
    let mut p = [operation, replication, 0, 0, 0, 0, 0, 0];
    p[2..4].copy_from_slice(&count.to_be_bytes());
    p[4..8].copy_from_slice(&relative.to_be_bytes());
    p
}

/// The program's ending: unit status, channel status and residual count,
/// and the storage after it.
struct Ran {
    unit: u8,
    channel: u8,
    count: u16,
    /// The CSW's CCW address, 0 for an ending without a CSW of the chain.
    csw: u32,
    mem: MainStorage,
}

impl Ran {
    fn bytes(&self, at: u32, n: usize) -> Vec<u8> {
        let mut b = vec![0u8; n];
        self.mem.read(u64::from(at), &mut b).unwrap();
        b
    }

    /// The number in the first four bytes of the block read to `at`.
    fn block_at(&self, at: u32) -> u32 {
        let b = self.bytes(at, 4);
        u32::from_be_bytes([b[0], b[1], b[2], b[3]])
    }
}

fn run(d: &mut dyn Device, ccws: &[[u8; 8]], data: &[(u32, &[u8])]) -> Ran {
    let mem = MainStorage::new(256 * 1024);
    mem.write(0x100, &ccws.concat()).unwrap();
    for (a, b) in data {
        mem.write(u64::from(*a), b).unwrap();
    }
    let s = start(&mem, 0x100, d);
    d.chain_end();
    let (unit, channel, count, csw) = match s {
        Start::Completed(c) => (c.unit, c.channel, c.count, c.ccw_address),
        Start::Immediate { unit, channel, .. } => (unit, channel, 0, 0),
        Start::Rejected { unit, channel } => (unit, channel, 0, 0),
        other => panic!("{other:?}"),
    };
    Ran {
        unit,
        channel,
        count,
        csw,
        mem,
    }
}

fn sense(d: &mut dyn Device) -> [u8; 24] {
    let r = run(d, &[ccw(0x04, SENSE, 0, 24)], &[]);
    assert_eq!(r.unit, END);
    r.bytes(SENSE, 24).try_into().unwrap()
}

/// The sense bytes 0, 1 and 7 after a unit check.
fn check(d: &mut dyn Device) -> Check {
    let s = sense(d);
    (s[0], s[1], s[7])
}

/// Sense bytes 0, 1 and 7.
type Check = (u8, u8, u8);

const REJECT_SEQUENCE: Check = (COMMAND_REJECT, 0, message::INVALID_SEQUENCE);
const REJECT_ARGUMENT: Check = (COMMAND_REJECT, 0, message::INVALID_ARGUMENT);

/// Define Extent over the whole of a device of `blocks` blocks, with all
/// writes permitted, then Locate.
fn located(
    d: &mut dyn Device,
    blocks: u32,
    l: [u8; 8],
    then: &[[u8; 8]],
    data: &[(u32, &[u8])],
) -> Ran {
    let mut ccws = vec![
        ccw(0x63, DX, CC, 16),
        ccw(0x43, LOC, if then.is_empty() { 0 } else { CC }, 8),
    ];
    ccws.extend_from_slice(then);
    let p = dx(0xC0, 0, 0, blocks - 1);
    let mut all: Vec<(u32, &[u8])> = vec![(DX, &p), (LOC, &l)];
    all.extend_from_slice(data);
    run(d, &ccws, &all)
}

#[test]
fn sense_id_and_the_characteristics_by_model() {
    // [3880] p. 3-17: FF 3880 01 3370, the model 00 (A1) or 04 (A2).
    let mut a1 = drive(1000);
    let r = run(&mut a1, &[ccw(0xE4, DATA, SLI, 16)], &[]);
    assert_eq!((r.unit, r.count), (END, 9));
    assert_eq!(r.bytes(DATA, 7), [0xFF, 0x38, 0x80, 0x01, 0x33, 0x70, 0x00]);
    // pp. 3-19, 3-20: 30 08 21 02, 512, 62, 744, the image's blocks (N51),
    // no CE area (N52).
    let r = run(&mut a1, &[ccw(0x64, DATA, 0, 32)], &[]);
    assert_eq!((r.unit, r.channel, r.count), (END, 0, 0));
    let mut want = vec![0x30, 0x08, 0x21, 0x02, 0x02, 0x00];
    want.extend_from_slice(&62u32.to_be_bytes());
    want.extend_from_slice(&744u32.to_be_bytes());
    want.extend_from_slice(&1000u32.to_be_bytes());
    want.extend_from_slice(&[0; 14]);
    assert_eq!(r.bytes(DATA, 32), want);
    let mut a2 = FbaDrive::new(image(1000), Model::A2);
    let r = run(&mut a2, &[ccw(0xE4, DATA, 0, 7)], &[]);
    assert_eq!(r.bytes(DATA, 7)[6], 0x04);
    let r = run(&mut a2, &[ccw(0x64, DATA, 0, 32)], &[]);
    assert_eq!(r.bytes(DATA, 4), [0x30, 0x08, 0x21, 0x05]);
}

#[test]
fn the_model_by_name_or_by_the_image() {
    assert_eq!(Model::of(None, 307_200), Ok(Model::A1));
    assert_eq!(Model::of(None, A1_BLOCKS), Ok(Model::A1));
    assert_eq!(Model::of(None, A1_BLOCKS + 1), Ok(Model::A2));
    assert_eq!(Model::of(None, A2_BLOCKS), Ok(Model::A2));
    assert_eq!(Model::of(Some("b1"), 1000), Ok(Model::A1));
    assert_eq!(Model::of(Some("A2"), 1000), Ok(Model::A2));
    assert_eq!(Model::of(Some("B2"), A2_BLOCKS), Ok(Model::A2));
    // More blocks than the model has: refused (H139).
    assert!(
        Model::of(None, A2_BLOCKS + 1)
            .unwrap_err()
            .contains("712752")
    );
    assert!(Model::of(Some("A1"), A1_BLOCKS + 1).is_err());
    assert!(Model::of(Some("A3"), 1000).is_err());
}

#[test]
fn read_ipl_reads_block_0_with_the_whole_device_as_its_extent() {
    // [3880] p. 3-12: block 0, at most 512 bytes; then a Locate in the
    // whole device.
    let mut d = drive(100);
    let r = run(&mut d, &[ccw(0x02, DATA, 0, 512)], &[]);
    assert_eq!((r.unit, r.channel, r.count), (END, 0, 0));
    assert_eq!(r.block_at(DATA), 0);
    let r = run(&mut d, &[ccw(0x02, DATA, 0, 1024)], &[]);
    assert_eq!(
        (r.unit, r.channel, r.count),
        (END, IL, 512),
        "no more than 512 bytes"
    );
    let l = loc(0x06, 0, 1, 99);
    let r = run(
        &mut d,
        &[
            ccw(0x02, DATA, CC, 512),
            ccw(0x02, DATA, CC, 512),
            ccw(0x43, LOC, CC, 8),
            ccw(0x42, DATA + 0x200, 0, 512),
        ],
        &[(LOC, &l)],
    );
    assert_eq!((r.unit, r.channel), (END, 0));
    assert_eq!(r.block_at(DATA + 0x200), 99, "the last block of the device");
    // Read IPL only first in a chain or after Read IPL.
    let r = run(&mut d, &[ccw(0x03, 0, CC, 1), ccw(0x02, DATA, 0, 512)], &[]);
    assert_eq!(r.unit, FAILED);
    assert_eq!(check(&mut d), REJECT_SEQUENCE);
}

#[test]
fn the_manuals_write_program() {
    // [3880] pp. 3-34 to 3-36: three blocks at 8840 to 8842, write and
    // check data, from X'3000' to X'3600'. The Locate strip printed on p.
    // 3-35 belongs to the read program; the text gives these values.
    let mut d = drive(9000);
    let p = [
        0x00, 0x00, 0x02, 0x00, 0, 0, 0x22, 0x88, 0, 0, 0, 0, 0, 0, 0, 2,
    ];
    let l = [0x05, 0x00, 0x00, 0x03, 0, 0, 0, 0];
    let data: Vec<u8> = (0..0x600u32).map(|n| (n % 251) as u8).collect();
    let r = run(
        &mut d,
        &[
            ccw(0x63, 0x1000, CC, 16),
            ccw(0x43, 0x2000, CC, 8),
            ccw(0x41, 0x3000, 0, 0x600),
        ],
        &[(0x1000, &p), (0x2000, &l), (0x3000, &data)],
    );
    assert_eq!((r.unit, r.channel, r.count), (END, 0, 0));
    let l = loc(0x06, 0, 3, 8840);
    let r = located(&mut d, 9000, l, &[ccw(0x42, DATA, 0, 0x600)], &[]);
    assert_eq!((r.unit, r.channel), (END, 0));
    assert_eq!(r.bytes(DATA, 0x600), data);
}

#[test]
fn the_manuals_read_program() {
    // [3880] pp. 3-37 to 3-39: the extent of physical blocks 147 on, the
    // data set's blocks 50 to 149; blocks 52 to 59 are 149 to 156. The
    // Locate strip printed on p. 3-38 belongs to the write program.
    let mut d = drive(9000);
    let p = [
        0x40, 0x00, 0x02, 0x00, 0, 0, 0, 0x93, 0, 0, 0, 0x32, 0, 0, 0, 0x95,
    ];
    let l = [0x06, 0x00, 0x00, 0x08, 0, 0, 0, 0x34];
    let r = run(
        &mut d,
        &[
            ccw(0x63, 0x2000, CC, 16),
            ccw(0x43, 0x2428, CC, 8),
            ccw(0x42, 0x3000, 0, 0x1000),
        ],
        &[(0x2000, &p), (0x2428, &l)],
    );
    assert_eq!((r.unit, r.channel, r.count), (END, 0, 0));
    for n in 0..8 {
        assert_eq!(r.block_at(0x3000 + n * 512), 149 + n);
    }
}

#[test]
fn define_extent_checks_its_parameters() {
    // [3880] pp. 3-3 to 3-5, 7-1, 7-3.
    let mut d = drive(100);
    let size = |s: u16| {
        let mut p = dx(0xC0, 0, 0, 9);
        p[2..4].copy_from_slice(&s.to_be_bytes());
        p
    };
    let mut byte1 = dx(0xC0, 0, 0, 9);
    byte1[1] = 1;
    let cases: [([u8; 16], Option<Check>); 11] = [
        (dx(0xC0, 0, 0, 9), None),
        (dx(0x00, 0, 0, 9), None),
        (dx(0x40, 0, 0, 9), None),
        (dx(0xC4, 90, 0, 9), None),
        (size(0), None),
        (
            size(1024),
            Some((
                COMMAND_REJECT,
                BLOCK_SIZE_EXCEPTION,
                message::INVALID_ARGUMENT,
            )),
        ),
        (byte1, Some(REJECT_ARGUMENT)),
        // Mask 10 "must not be used" (model choice: invalid); bits 2-3, 6-7.
        (dx(0x80, 0, 0, 9), Some(REJECT_ARGUMENT)),
        (dx(0xE0, 0, 0, 9), Some(REJECT_ARGUMENT)),
        (dx(0xC1, 0, 0, 9), Some(REJECT_ARGUMENT)),
        // The CE area (N52).
        (dx(0xC8, 0, 0, 9), Some(REJECT_ARGUMENT)),
    ];
    for (p, want) in cases {
        let r = run(&mut d, &[ccw(0x63, DX, 0, 16)], &[(DX, &p)]);
        match want {
            None => assert_eq!(r.unit, END, "{p:02X?}"),
            Some(s) => {
                assert_eq!(r.unit, FAILED, "{p:02X?}");
                assert_eq!(check(&mut d), s, "{p:02X?}");
            }
        }
    }
    // The extent past the device, and its last block before its first.
    for p in [dx(0xC0, 91, 0, 9), dx(0xC0, 0, 10, 9), dx(0xC0, 0, 0, 100)] {
        let r = run(&mut d, &[ccw(0x63, DX, 0, 16)], &[(DX, &p)]);
        assert_eq!(r.unit, FAILED, "{p:02X?}");
        assert_eq!(check(&mut d), REJECT_ARGUMENT);
    }
    // Fewer than 16 bytes.
    let p = dx(0xC0, 0, 0, 9);
    let r = run(&mut d, &[ccw(0x63, DX, SLI, 8)], &[(DX, &p)]);
    assert_eq!(r.unit, FAILED);
    assert_eq!(check(&mut d), (COMMAND_REJECT, 0, message::COUNT_TOO_SHORT));
    // Not after Define Extent or Read IPL in the chain.
    let r = run(
        &mut d,
        &[
            ccw(0x63, DX, CC, 16),
            ccw(0x03, 0, CC, 1),
            ccw(0x63, DX, 0, 16),
        ],
        &[(DX, &p)],
    );
    assert_eq!(r.unit, FAILED);
    assert_eq!(check(&mut d), REJECT_SEQUENCE);
    let r = run(
        &mut d,
        &[ccw(0x02, DATA, CC | SLI, 512), ccw(0x63, DX, 0, 16)],
        &[(DX, &p)],
    );
    assert_eq!(r.unit, FAILED);
    assert_eq!(check(&mut d), REJECT_SEQUENCE);
    // The extent ends with the chain.
    let r = run(&mut d, &[ccw(0x63, DX, 0, 16)], &[(DX, &p)]);
    assert_eq!(r.unit, END);
}

#[test]
fn locate_checks_its_parameters() {
    // [3880] pp. 3-6 to 3-9.
    let mut d = drive(100);
    let reject = |d: &mut Drive, l: [u8; 8], want: Check| {
        let r = located(d, 100, l, &[], &[]);
        assert_eq!(r.unit, FAILED, "{l:02X?}");
        assert_eq!(check(d), want, "{l:02X?}");
    };
    reject(&mut d, loc(0x06, 0, 0, 5), REJECT_ARGUMENT);
    reject(&mut d, loc(0x26, 0, 1, 5), REJECT_ARGUMENT);
    reject(&mut d, loc(0x86, 0, 1, 5), REJECT_ARGUMENT);
    reject(&mut d, loc(0x07, 0, 1, 5), REJECT_ARGUMENT);
    reject(&mut d, loc(0x00, 0, 1, 5), REJECT_ARGUMENT);
    reject(&mut d, loc(0x06, 1, 1, 5), REJECT_ARGUMENT);
    reject(&mut d, loc(0x01, 2, 1, 5), REJECT_ARGUMENT);
    // Read replicated data: the replication count a multiple of the block
    // count, not smaller.
    reject(&mut d, loc(0x02, 1, 2, 5), REJECT_ARGUMENT);
    reject(&mut d, loc(0x02, 3, 2, 5), REJECT_ARGUMENT);
    // Bit 3 is not used.
    let r = located(&mut d, 100, loc(0x16, 0, 1, 5), &[], &[]);
    assert_eq!(r.unit, END);
    // Without Define Extent or Read IPL before it in the chain.
    let l = loc(0x06, 0, 1, 5);
    let r = run(&mut d, &[ccw(0x43, LOC, 0, 8)], &[(LOC, &l)]);
    assert_eq!(r.unit, FAILED);
    assert_eq!(check(&mut d), REJECT_SEQUENCE);
    // Fewer than 8 bytes.
    let p = dx(0xC0, 0, 0, 99);
    let r = run(
        &mut d,
        &[ccw(0x63, DX, CC, 16), ccw(0x43, LOC, SLI, 4)],
        &[(DX, &p), (LOC, &l)],
    );
    assert_eq!(r.unit, FAILED);
    assert_eq!(check(&mut d), (COMMAND_REJECT, 0, message::COUNT_TOO_SHORT));
}

#[test]
fn a_locate_outside_the_extent_is_file_protected() {
    // [3880] pp. 3-9, 7-3: file protected, without command reject; the
    // replication count's blocks are checked too. Hercules: command
    // reject alone (H134).
    let mut d = drive(100);
    let p = dx(0xC0, 10, 20, 29);
    for l in [
        loc(0x06, 0, 1, 19),
        loc(0x06, 0, 1, 30),
        loc(0x06, 0, 2, 29),
        loc(0x02, 4, 2, 27),
    ] {
        let r = run(
            &mut d,
            &[ccw(0x63, DX, CC, 16), ccw(0x43, LOC, 0, 8)],
            &[(DX, &p), (LOC, &l)],
        );
        assert_eq!(r.unit, FAILED, "{l:02X?}");
        assert_eq!(
            check(&mut d),
            (0, FILE_PROTECTED, message::NONE),
            "{l:02X?}"
        );
    }
    for l in [
        loc(0x06, 0, 1, 20),
        loc(0x06, 0, 10, 20),
        loc(0x02, 4, 2, 26),
    ] {
        let r = run(
            &mut d,
            &[ccw(0x63, DX, CC, 16), ccw(0x43, LOC, 0, 8)],
            &[(DX, &p), (LOC, &l)],
        );
        assert_eq!(r.unit, END, "{l:02X?}");
    }
}

/// File protected is format 0, message 0 (D196; [3880] pp. 7-3, 7-7: the
/// 3370's message 0 is "No message"), on the 3370 and on the 0671 and the
/// 933x as the 3370 (N96, N104); the 3310 has its own message 5 (N105).
/// All 24 bytes: bytes 3-5 the access position and group of the block
/// read before, bytes 18-21 that block on the 0671 (N97).
#[test]
fn file_protected_is_format_0_message_0() {
    let the_3370 = [Model::A1, Model::A2];
    let the_0671 = [Model::Ibm0671, Model::Ibm0671M04, Model::Ibm0671M08];
    for model in the_3370.into_iter().chain(the_0671).chain(MODELS_933X) {
        let (per_position, per_group) = (model.blocks_per_cylinder(), model.blocks_per_track());
        let block = 3 * per_position + 2 * per_group + 5;
        let blocks = per_position * 4;
        let mut d = FbaDrive::new(image(blocks as usize), model);
        let r = located(
            &mut d,
            blocks,
            loc(0x06, 0, 1, block),
            &[ccw(0x42, DATA, 0, 512)],
            &[],
        );
        assert_eq!(r.unit, END, "{model:?}");
        let r = run(
            &mut d,
            &[ccw(0x63, DX, CC, 16), ccw(0x43, LOC, 0, 8)],
            &[(DX, &dx(0xC0, 10, 20, 29)), (LOC, &loc(0x06, 0, 1, 30))],
        );
        assert_eq!(r.unit, FAILED, "{model:?}");
        let mut expected = [0u8; 24];
        expected[1] = FILE_PROTECTED;
        expected[3..6].copy_from_slice(&[0, 3, 2]);
        if model.is_0671() {
            expected[18..22].copy_from_slice(&block.to_be_bytes());
        }
        assert_eq!(sense(&mut d), expected, "{model:?}");
    }
}

#[test]
fn locate_numbers_blocks_in_the_data_set() {
    // [3880] p. 3-5: the block on the device is the extent's offset plus
    // the Locate's block less the extent's first.
    let mut d = drive(100);
    let p = dx(0xC0, 4, 100, 104);
    let l = loc(0x06, 0, 2, 101);
    let r = run(
        &mut d,
        &[
            ccw(0x63, DX, CC, 16),
            ccw(0x43, LOC, CC, 8),
            ccw(0x42, DATA, 0, 1024),
        ],
        &[(DX, &p), (LOC, &l)],
    );
    assert_eq!((r.unit, r.channel), (END, 0));
    assert_eq!((r.block_at(DATA), r.block_at(DATA + 512)), (5, 6));
}

#[test]
fn the_mask_inhibits_writes() {
    // [3880] pp. 3-4, 3-7, 3-8, 7-1: 01 inhibits writes, 00 format
    // writes; format defective block needs 11.
    let mut d = drive(100);
    let write = |d: &mut Drive, mask: u8, operation: u8| {
        let p = dx(mask, 0, 0, 99);
        let l = loc(operation, 0, 1, 7);
        run(
            d,
            &[ccw(0x63, DX, CC, 16), ccw(0x43, LOC, 0, 8)],
            &[(DX, &p), (LOC, &l)],
        )
        .unit
    };
    assert_eq!(write(&mut d, 0x40, 0x01), FAILED);
    assert_eq!(check(&mut d), REJECT_ARGUMENT);
    assert_eq!(write(&mut d, 0x40, 0x05), FAILED);
    assert_eq!(write(&mut d, 0x00, 0x01), END);
    assert_eq!(write(&mut d, 0x00, 0x05), END);
    assert_eq!(write(&mut d, 0x00, 0x04), FAILED);
    assert_eq!(check(&mut d), REJECT_ARGUMENT);
    assert_eq!(write(&mut d, 0x40, 0x04), FAILED);
    assert_eq!(write(&mut d, 0xC0, 0x04), END);
    assert_eq!(write(&mut d, 0x40, 0x06), END);
}

#[test]
fn format_defective_block_transfers_no_data() {
    // [3880] p. 3-7: no data transfer; the storage director is not write
    // oriented after it, so a Write is rejected (p. 3-13), as Hercules
    // does. The block keeps its data (N53).
    let mut d = drive(100);
    let r = located(
        &mut d,
        100,
        loc(0x04, 0, 1, 7),
        &[ccw(0x41, DATA, SLI, 512)],
        &[(DATA, &[0xEE; 512])],
    );
    assert_eq!(r.unit, FAILED);
    assert_eq!(check(&mut d), REJECT_SEQUENCE);
    let r = located(
        &mut d,
        100,
        loc(0x06, 0, 1, 7),
        &[ccw(0x42, DATA, 0, 512)],
        &[],
    );
    assert_eq!(r.block_at(DATA), 7);
}

#[test]
fn after_read_ipl_the_mask_is_zero() {
    // [3880] pp. 3-12, 3-4: mask zero inhibits format writes only, so a
    // write data Locate is taken and format defective block is not.
    let mut d = drive(100);
    let l = loc(0x01, 0, 1, 7);
    let r = run(
        &mut d,
        &[
            ccw(0x02, DATA, CC, 512),
            ccw(0x43, LOC, CC, 8),
            ccw(0x41, DATA + 0x400, 0, 512),
        ],
        &[(LOC, &l), (DATA + 0x400, &[0xEE; 512])],
    );
    assert_eq!((r.unit, r.channel), (END, 0));
    let r = located(
        &mut d,
        100,
        loc(0x06, 0, 1, 7),
        &[ccw(0x42, DATA, 0, 512)],
        &[],
    );
    assert_eq!(r.bytes(DATA, 512), [0xEE; 512]);
    let l = loc(0x04, 0, 1, 7);
    let r = run(
        &mut d,
        &[ccw(0x02, DATA, CC, 512), ccw(0x43, LOC, 0, 8)],
        &[(LOC, &l)],
    );
    assert_eq!(r.unit, FAILED);
    assert_eq!(check(&mut d), REJECT_ARGUMENT);
}

#[test]
fn read_and_write_are_chained_from_their_locate() {
    // [3880] pp. 3-10, 3-13: chained from Locate, and oriented by it.
    let mut d = drive(100);
    let p = dx(0xC0, 0, 0, 99);
    let read = loc(0x06, 0, 2, 5);
    let write = loc(0x01, 0, 1, 5);
    let programs: [(Vec<[u8; 8]>, &[u8; 8]); 5] = [
        (vec![ccw(0x63, DX, CC, 16), ccw(0x42, DATA, 0, 512)], &read),
        (
            vec![
                ccw(0x63, DX, CC, 16),
                ccw(0x43, LOC, CC, 8),
                ccw(0x03, 0, CC, 1),
                ccw(0x42, DATA, 0, 1024),
            ],
            &read,
        ),
        (
            vec![
                ccw(0x63, DX, CC, 16),
                ccw(0x43, LOC, CC, 8),
                ccw(0x42, DATA, CC | SLI, 512),
                ccw(0x42, DATA, 0, 512),
            ],
            &read,
        ),
        (
            vec![
                ccw(0x63, DX, CC, 16),
                ccw(0x43, LOC, CC, 8),
                ccw(0x42, DATA, 0, 512),
            ],
            &write,
        ),
        (
            vec![
                ccw(0x63, DX, CC, 16),
                ccw(0x43, LOC, CC, 8),
                ccw(0x41, DATA, 0, 1024),
            ],
            &read,
        ),
    ];
    for (ccws, l) in programs {
        let r = run(&mut d, &ccws, &[(DX, &p), (LOC, l)]);
        assert_eq!(r.unit, FAILED, "{ccws:02X?}");
        assert_eq!(check(&mut d), REJECT_SEQUENCE, "{ccws:02X?}");
    }
    // A Read after Read IPL without a Locate: rejected (p. 3-10).
    // Hercules ends it without transferring data (H137).
    let r = run(
        &mut d,
        &[ccw(0x02, DATA, CC, 512), ccw(0x42, DATA, 0, 512)],
        &[],
    );
    assert_eq!(r.unit, FAILED);
    assert_eq!(check(&mut d), REJECT_SEQUENCE);
    // The second of two Locates counts.
    let second = loc(0x06, 0, 1, 9);
    let r = run(
        &mut d,
        &[
            ccw(0x63, DX, CC, 16),
            ccw(0x43, LOC, CC, 8),
            ccw(0x43, LOC2, CC, 8),
            ccw(0x42, DATA, 0, 512),
        ],
        &[(DX, &p), (LOC, &read), (LOC2, &second)],
    );
    assert_eq!(r.unit, END);
    assert_eq!(r.block_at(DATA), 9);
}

#[test]
fn a_read_count_beyond_or_short_of_the_locates_blocks() {
    // [3880] p. 3-10: a larger CCW count stops at the last block, with
    // incorrect length unless SLI; a smaller one stops the transfer.
    let mut d = drive(100);
    let r = located(
        &mut d,
        100,
        loc(0x06, 0, 1, 5),
        &[ccw(0x42, DATA, 0, 1024)],
        &[],
    );
    assert_eq!((r.unit, r.channel, r.count), (END, IL, 512));
    assert_eq!(r.block_at(DATA), 5);
    let r = located(
        &mut d,
        100,
        loc(0x06, 0, 1, 5),
        &[ccw(0x42, DATA, SLI, 1024)],
        &[],
    );
    assert_eq!((r.unit, r.channel, r.count), (END, 0, 512));
    let r = located(
        &mut d,
        100,
        loc(0x06, 0, 2, 5),
        &[ccw(0x42, DATA, 0, 100)],
        &[],
    );
    assert_eq!((r.unit, r.channel, r.count), (END, IL, 0));
    assert_eq!(r.block_at(DATA), 5);
    assert_eq!(
        r.bytes(DATA + 100, 4),
        [0; 4],
        "nothing beyond the CCW count"
    );
    let r = located(
        &mut d,
        100,
        loc(0x06, 0, 2, 5),
        &[ccw(0x42, DATA, SLI, 100)],
        &[],
    );
    assert_eq!((r.unit, r.channel, r.count), (END, 0, 0));
    // Read replicated data reads the first unit (N53); a replication count
    // equal to the block count is read data.
    let r = located(
        &mut d,
        100,
        loc(0x02, 6, 2, 5),
        &[ccw(0x42, DATA, 0, 1024)],
        &[],
    );
    assert_eq!((r.unit, r.channel), (END, 0));
    assert_eq!((r.block_at(DATA), r.block_at(DATA + 512)), (5, 6));
    let r = located(
        &mut d,
        100,
        loc(0x02, 1, 1, 8),
        &[ccw(0x42, DATA, 0, 512)],
        &[],
    );
    assert_eq!((r.unit, r.block_at(DATA)), (END, 8));
}

#[test]
fn a_short_write_leaves_zeros_to_the_last_block() {
    // [3880] p. 3-13: a smaller CCW count stops the transfer, and the
    // storage director writes zeros to the last block.
    let mut d = drive(100);
    let data = [0xEE; 100];
    let r = located(
        &mut d,
        100,
        loc(0x01, 0, 2, 5),
        &[ccw(0x41, DATA, 0, 100)],
        &[(DATA, &data)],
    );
    assert_eq!((r.unit, r.channel, r.count), (END, IL, 0));
    let r = located(
        &mut d,
        100,
        loc(0x06, 0, 3, 5),
        &[ccw(0x42, DATA, 0, 1536)],
        &[],
    );
    let mut want = vec![0xEE; 100];
    want.resize(1024, 0);
    assert_eq!(r.bytes(DATA, 1024), want);
    assert_eq!(
        r.block_at(DATA + 1024),
        7,
        "the block after the Locate's untouched"
    );
    // Zeros also beyond the first blocks the device moves at once.
    let r = located(
        &mut d,
        100,
        loc(0x01, 0, 70, 20),
        &[ccw(0x41, DATA, SLI, 100)],
        &[(DATA, &data)],
    );
    assert_eq!((r.unit, r.channel), (END, 0));
    let r = located(
        &mut d,
        100,
        loc(0x06, 0, 70, 20),
        &[ccw(0x42, DATA, 0, 70 * 512)],
        &[],
    );
    let mut want = vec![0xEE; 100];
    want.resize(70 * 512, 0);
    assert!(r.bytes(DATA, 70 * 512) == want, "zeros to the last block");
    // Write and check data ends as write data.
    let r = located(
        &mut d,
        100,
        loc(0x05, 0, 1, 5),
        &[ccw(0x41, DATA, SLI, 100)],
        &[(DATA, &data)],
    );
    assert_eq!((r.unit, r.channel), (END, 0));
}

#[test]
fn the_sense_bytes() {
    // [3880] pp. 3-16, 7-5 to 7-7: bytes 3-5 the cylinder and head of the
    // last positioning (here block 2,361: cylinder 3, track 2), byte 7
    // format 0 with the message; reset by Sense and by zero initial status
    // of any command but No-op.
    let mut d = drive(3000);
    let r = located(
        &mut d,
        3000,
        loc(0x06, 0, 1, 3 * 744 + 2 * 62 + 5),
        &[ccw(0x42, DATA, 0, 512)],
        &[],
    );
    assert_eq!(r.unit, END);
    let r = run(&mut d, &[ccw(0x5A, DATA, 0, 16)], &[]);
    assert_eq!(r.unit, FAILED);
    let r = run(&mut d, &[ccw(0x03, 0, 0, 1)], &[]);
    assert_eq!(r.unit, END);
    let s = sense(&mut d);
    assert_eq!(
        s[..8],
        [COMMAND_REJECT, 0, 0, 0, 3, 2, 0, message::INVALID_COMMAND]
    );
    assert_eq!(s[8..], [0; 16]);
    assert_eq!(check(&mut d), (0, 0, 0), "reset by the Sense");
    run(&mut d, &[ccw(0x5A, DATA, 0, 16)], &[]);
    run(&mut d, &[ccw(0x64, DATA, 0, 32)], &[]);
    assert_eq!(
        check(&mut d),
        (0, 0, 0),
        "reset by RDC's zero initial status"
    );
}

#[test]
fn the_diagnostic_and_unknown_commands_are_rejected() {
    // [3880] p. 3-1; the diagnostic commands are not modelled.
    let mut d = drive(100);
    for command in [0xF3, 0xC4, 0x5A, 0x0A, 0x22] {
        let r = run(&mut d, &[ccw(command, DATA, SLI, 16)], &[]);
        assert_eq!(r.unit, FAILED, "{command:02X}");
        assert_eq!(check(&mut d), (COMMAND_REJECT, 0, message::INVALID_COMMAND));
    }
    // Read and Reset Buffered Log: format 6, channel A, no counts yet
    // (D195 Q2).
    let r = run(&mut d, &[ccw(0xA4, DATA, 0, 24)], &[(DATA, &[0xFF; 24])]);
    assert_eq!((r.unit, r.channel), (END, 0));
    assert_eq!(r.bytes(DATA, 24), log_of(0x68, 0, 0, 0));
}

/// The 24 bytes of the usage counts in format 6 with the message byte
/// `byte7`, the blocks read, the blocks written with verify and the seeks
/// (D195 Q2).
fn log_of(byte7: u8, read: u32, verified: u32, seeks: u16) -> [u8; 24] {
    let mut log = [0u8; 24];
    log[2] = 0x10;
    log[7] = byte7;
    log[8..11].copy_from_slice(&read.to_be_bytes()[1..]);
    log[15..18].copy_from_slice(&verified.to_be_bytes()[1..]);
    log[19..21].copy_from_slice(&seeks.to_be_bytes());
    log
}

#[test]
fn reserve_and_release_with_a_channel_switch() {
    // D64: without a channel-switch feature, command reject; with one,
    // [3880] pp. 3-21 to 3-24.
    let mut d = drive(100);
    let r = run(&mut d, &[ccw(0xB4, DATA, 0, 24)], &[]);
    assert_eq!(r.unit, FAILED);
    assert_eq!(check(&mut d), (COMMAND_REJECT, 0, message::INVALID_COMMAND));
    let mut d = drive(100).with_channel_switch();
    // The sense bytes of a unit check, as Sense reads them.
    run(&mut d, &[ccw(0x5A, DATA, 0, 16)], &[]);
    let r = run(&mut d, &[ccw(0xB4, DATA, 0, 24)], &[]);
    assert_eq!((r.unit, r.channel), (END, 0));
    assert_eq!(r.bytes(DATA, 8)[7], message::INVALID_COMMAND);
    assert!(d.reserved());
    let r = run(&mut d, &[ccw(0x94, DATA, 0, 24)], &[]);
    assert_eq!(r.unit, END);
    assert!(!d.reserved());
    // Not after Define Extent or Read IPL; Unconditional Reserve first.
    let p = dx(0xC0, 0, 0, 99);
    let r = run(
        &mut d,
        &[ccw(0x63, DX, CC, 16), ccw(0xB4, DATA, 0, 24)],
        &[(DX, &p)],
    );
    assert_eq!(r.unit, FAILED);
    assert_eq!(check(&mut d), REJECT_SEQUENCE);
    let r = run(
        &mut d,
        &[ccw(0x02, DATA, CC, 512), ccw(0x94, DATA, 0, 24)],
        &[],
    );
    assert_eq!(r.unit, FAILED);
    assert_eq!(check(&mut d), REJECT_SEQUENCE);
    let r = run(&mut d, &[ccw(0x03, 0, CC, 1), ccw(0x14, DATA, 0, 24)], &[]);
    assert_eq!(r.unit, FAILED);
    assert_eq!(check(&mut d), REJECT_SEQUENCE);
    let r = run(&mut d, &[ccw(0x14, DATA, CC, 24), ccw(0x03, 0, 0, 1)], &[]);
    assert_eq!(r.unit, END);
    assert!(d.reserved());
    // A system reset ends the reservation (p. 3-21).
    d.reset();
    assert!(!d.reserved());
}

/// A file whose writes fail.
struct Failing(Cursor<Vec<u8>>);

impl Read for Failing {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        self.0.read(buf)
    }
}

impl Write for Failing {
    fn write(&mut self, _: &[u8]) -> std::io::Result<usize> {
        Err(std::io::Error::other("no space"))
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl Seek for Failing {
    fn seek(&mut self, to: std::io::SeekFrom) -> std::io::Result<u64> {
        self.0.seek(to)
    }
}

#[test]
fn a_write_the_image_does_not_take_is_an_equipment_check() {
    let image = FbaImage::open(Failing(Cursor::new(vec![0; 100 * BLOCK])), 0, None).unwrap();
    let mut d = FbaDrive::new(image, Model::A1);
    let mem = MainStorage::new(64 * 1024);
    let p = dx(0xC0, 0, 0, 99);
    let l = loc(0x01, 0, 1, 5);
    mem.write(
        0x100,
        &[
            ccw(0x63, DX, CC, 16),
            ccw(0x43, LOC, CC, 8),
            ccw(0x41, DATA, 0, 512),
        ]
        .concat(),
    )
    .unwrap();
    mem.write(u64::from(DX), &p).unwrap();
    mem.write(u64::from(LOC), &l).unwrap();
    let Start::Completed(c) = start(&mem, 0x100, &mut d) else {
        panic!()
    };
    d.chain_end();
    assert_eq!(c.unit, FAILED);
    let mem = MainStorage::new(64 * 1024);
    mem.write(0x100, &ccw(0x04, SENSE, 0, 24)).unwrap();
    start(&mem, 0x100, &mut d);
    let mut s = [0u8; 2];
    mem.read(u64::from(SENSE), &mut s).unwrap();
    assert_eq!(s, [EQUIPMENT_CHECK, 0]);
    // A write and check that the image does not take: no block written
    // with verify (D195 Q1).
    let mem = MainStorage::new(64 * 1024);
    mem.write(
        0x100,
        &[
            ccw(0x63, DX, CC, 16),
            ccw(0x43, LOC, CC, 8),
            ccw(0x41, DATA, 0, 1024),
        ]
        .concat(),
    )
    .unwrap();
    mem.write(u64::from(DX), &p).unwrap();
    mem.write(u64::from(LOC), &loc(0x05, 0, 2, 5)).unwrap();
    let Start::Completed(c) = start(&mem, 0x100, &mut d) else {
        panic!()
    };
    d.chain_end();
    assert_eq!(c.unit, FAILED);
    assert_eq!(d.usage.counts(LOCAL).verified, 0);
}

/// A file whose reads fail after its first `good` bytes.
struct Unreadable(Cursor<Vec<u8>>, u64);

impl Read for Unreadable {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        if self.0.position() >= self.1 {
            return Err(std::io::Error::other("unreadable"));
        }
        self.0.read(buf)
    }
}

impl Write for Unreadable {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0.write(buf)
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl Seek for Unreadable {
    fn seek(&mut self, to: std::io::SeekFrom) -> std::io::Result<u64> {
        self.0.seek(to)
    }
}

/// A read the image does not give is an equipment check; the blocks read
/// before it count (D195 Q1): here the 64 of the first transfer of 100,
/// of which the 65th cannot be read.
#[test]
fn the_blocks_read_before_an_equipment_check() {
    let file = Unreadable(Cursor::new(vec![0; 200 * BLOCK]), 64 * BLOCK as u64);
    let image = FbaImage::open(file, 0, None).unwrap();
    let mut d = FbaDrive::new(image, Model::A1);
    let mem = MainStorage::new(256 * 1024);
    mem.write(
        0x100,
        &[
            ccw(0x63, DX, CC, 16),
            ccw(0x43, LOC, CC, 8),
            ccw(0x42, DATA, SLI, 0xFFFF),
        ]
        .concat(),
    )
    .unwrap();
    mem.write(u64::from(DX), &dx(0xC0, 0, 0, 199)).unwrap();
    mem.write(u64::from(LOC), &loc(0x06, 0, 100, 0)).unwrap();
    let Start::Completed(c) = start(&mem, 0x100, &mut d) else {
        panic!()
    };
    d.chain_end();
    assert_eq!(c.unit, FAILED);
    assert_eq!(d.usage.counts(LOCAL).read, 64);
}

/// The Write Inhibit switch in the Read-Only position (D141): a Locate to
/// write data, write and check, or format a defective block ends with
/// unit check, command reject and write inhibited, nothing written
/// ([3880] pp. 3-7, 3-8, 7-3); sense byte 14 bit 0 shows the switch in
/// every sense ([3880] p. 7-10); reads are as before.
#[test]
fn a_read_only_3370_takes_no_write() {
    let mut d = drive(100).with_read_only();
    for (operation, data) in [(0x01, 0x41), (0x05, 0x41), (0x04, 0x41)] {
        let r = located(
            &mut d,
            100,
            loc(operation, 0, 1, 7),
            &[ccw(data, DATA, SLI, 512)],
            &[(DATA, &[0xA5; 512])],
        );
        assert_ne!(r.unit & unit::UNIT_CHECK, 0, "{operation:02X}");
        let s = sense(&mut d);
        assert_eq!(
            (s[0], s[1], s[7], s[14]),
            (COMMAND_REJECT, WRITE_INHIBITED, message::NONE, 0x80),
            "{operation:02X}"
        );
    }
    // Block 7 reads as it was.
    let r = located(
        &mut d,
        100,
        loc(0x06, 0, 1, 7),
        &[ccw(0x42, DATA, SLI, 512)],
        &[],
    );
    assert_eq!(r.unit, END);
    assert_eq!(r.block_at(DATA), 7);
    // Byte 14 bit 0 in a sense after a good ending too.
    assert_eq!(sense(&mut d)[14], 0x80);
    // A writable drive: byte 14 zero.
    let mut w = drive(100);
    assert_eq!(sense(&mut w)[14], 0);
}

/// An 0671 of `model` on an image of `blocks` blocks (D142).
fn ibm0671(blocks: usize, model: Model) -> Drive {
    FbaDrive::new(image(blocks), model)
}

#[test]
fn sense_id_and_the_characteristics_of_the_0671() {
    // D142 Q4, Q5: Sense ID FF 9371 00 0671 and the model (N98); RDC 30 08
    // 21 12, 512, 63, 504, the image's blocks, bytes 18-31 zero.
    for (model, byte6) in [
        (Model::Ibm0671, 0x00),
        (Model::Ibm0671M04, 0x04),
        (Model::Ibm0671M08, 0x08),
    ] {
        let mut d = ibm0671(1000, model);
        let r = run(&mut d, &[ccw(0xE4, DATA, SLI, 16)], &[]);
        assert_eq!((r.unit, r.count), (END, 9), "{model:?}");
        assert_eq!(
            r.bytes(DATA, 7),
            [0xFF, 0x93, 0x71, 0x00, 0x06, 0x71, byte6],
            "{model:?}"
        );
        let r = run(&mut d, &[ccw(0x64, DATA, 0, 32)], &[]);
        assert_eq!((r.unit, r.channel, r.count), (END, 0, 0), "{model:?}");
        let mut want = vec![0x30, 0x08, 0x21, 0x12, 0x02, 0x00];
        want.extend_from_slice(&63u32.to_be_bytes());
        want.extend_from_slice(&504u32.to_be_bytes());
        want.extend_from_slice(&1000u32.to_be_bytes());
        want.extend_from_slice(&[0; 14]);
        assert_eq!(r.bytes(DATA, 32), want, "{model:?}");
    }
}

#[test]
fn the_0671_model_by_name_or_by_the_image() {
    // D142 Q2 (N95): the smallest model that holds the image.
    assert_eq!(Model::of_0671(None, 1000), Ok(Model::Ibm0671M08));
    assert_eq!(Model::of_0671(None, BLOCKS_0671_08), Ok(Model::Ibm0671M08));
    assert_eq!(Model::of_0671(None, BLOCKS_0671_08 + 1), Ok(Model::Ibm0671));
    assert_eq!(Model::of_0671(None, BLOCKS_0671), Ok(Model::Ibm0671));
    assert_eq!(Model::of_0671(None, BLOCKS_0671 + 1), Ok(Model::Ibm0671M04));
    assert_eq!(Model::of_0671(None, BLOCKS_0671_04), Ok(Model::Ibm0671M04));
    assert_eq!(Model::of_0671(Some("0"), 1000), Ok(Model::Ibm0671));
    assert_eq!(Model::of_0671(Some("00"), 1000), Ok(Model::Ibm0671));
    assert_eq!(Model::of_0671(Some("4"), 1000), Ok(Model::Ibm0671M04));
    assert_eq!(Model::of_0671(Some("04"), 1000), Ok(Model::Ibm0671M04));
    assert_eq!(Model::of_0671(Some("08"), 1000), Ok(Model::Ibm0671M08));
    // More blocks than the model has: refused (H139).
    let e = Model::of_0671(None, BLOCKS_0671_04 + 1).unwrap_err();
    assert!(e.contains("0671-04") && e.contains("624456"), "{e}");
    assert!(Model::of_0671(Some("8"), BLOCKS_0671_08 + 1).is_err());
    assert!(Model::of_0671(Some("2"), 1000).is_err());
    assert_eq!(BLOCKS_0671, 574_560);
    assert_eq!(BLOCKS_0671_04, 624_456);
    assert_eq!(BLOCKS_0671_08, 513_072);
}

#[test]
fn the_0671s_sense_bytes() {
    // D142 Q6 (N97): bytes 3-5 the access position and cyclical group of
    // 504 and 63 blocks, bytes 18-21 the block (Hercules: zeros, H199).
    let block = 3 * 504 + 2 * 63 + 5;
    let mut d = ibm0671(3000, Model::Ibm0671M08);
    let r = located(
        &mut d,
        3000,
        loc(0x06, 0, 1, block),
        &[ccw(0x42, DATA, 0, 512)],
        &[],
    );
    assert_eq!(r.unit, END);
    assert_eq!(r.block_at(DATA), block);
    let r = run(&mut d, &[ccw(0x5A, DATA, 0, 16)], &[]);
    assert_eq!(r.unit, FAILED);
    let s = sense(&mut d);
    assert_eq!(
        s[..8],
        [COMMAND_REJECT, 0, 0, 0, 3, 2, 0, message::INVALID_COMMAND]
    );
    assert_eq!(s[8..18], [0; 10]);
    assert_eq!(s[18..22], block.to_be_bytes());
    assert_eq!(s[22..], [0; 2]);
    // The 3370 keeps bytes 18-21 zero ([3880] p. 7-7).
    let mut d = drive(3000);
    located(
        &mut d,
        3000,
        loc(0x06, 0, 1, block),
        &[ccw(0x42, DATA, 0, 512)],
        &[],
    );
    run(&mut d, &[ccw(0x5A, DATA, 0, 16)], &[]);
    assert_eq!(sense(&mut d)[18..22], [0; 4]);
}

#[test]
fn the_0671s_buffered_log_and_no_reserve() {
    // D142 Q7 (N99): 32 bytes of buffered log, the 3370's 24 and 8 zero
    // bytes (D195 Q2).
    let mut d = ibm0671(100, Model::Ibm0671);
    let r = run(&mut d, &[ccw(0xA4, DATA, 0, 32)], &[(DATA, &[0xFF; 32])]);
    assert_eq!((r.unit, r.channel, r.count), (END, 0, 0));
    assert_eq!(r.bytes(DATA, 24), log_of(0x68, 0, 0, 0));
    assert_eq!(r.bytes(DATA + 24, 8), [0; 8]);
    // The 3370's stays at 24: a count of 32 without SLI is incorrect length.
    let mut d3370 = drive(100);
    let r = run(&mut d3370, &[ccw(0xA4, DATA, 0, 32)], &[]);
    assert_eq!((r.unit, r.channel, r.count), (END, IL, 8));
    // D142 Q3: one path, no channel-switch feature, so Device Reserve,
    // Device Release and Unconditional Reserve are invalid commands.
    for command in [0xB4, 0x94, 0x14] {
        let r = run(&mut d, &[ccw(command, SENSE, SLI, 24)], &[]);
        assert_eq!(r.unit, FAILED, "{command:02X}");
        assert_eq!(check(&mut d), (COMMAND_REJECT, 0, message::INVALID_COMMAND));
    }
}

/// The 9332, 9335 and 9336 (D146 step 1).
const MODELS_933X: [Model; 5] = [
    Model::Ibm9332M400,
    Model::Ibm9332M600,
    Model::Ibm9335,
    Model::Ibm9336M10,
    Model::Ibm9336M20,
];

#[test]
fn sense_id_and_the_characteristics_of_the_933x() {
    // D146 Q4 (N102): RDC 30 08 21, VM/ESA's unit type, 512, Hercules'
    // blocks per cyclical group, Table 18's per access position, the
    // image's blocks, bytes 18-31 zero. Q5 (N103): Sense ID FF 6310 01,
    // the type and the model VM/ESA takes.
    for (model, unit, per_group, per_position, id) in [
        (Model::Ibm9332M400, 0x07, 73u32, 292u32, [0x93, 0x32, 0x00]),
        (Model::Ibm9332M600, 0x07, 73, 292, [0x93, 0x32, 0x01]),
        (Model::Ibm9335, 0x06, 71, 426, [0x93, 0x35, 0x01]),
        (Model::Ibm9336M10, 0x11, 63, 315, [0x93, 0x36, 0x00]),
        (Model::Ibm9336M20, 0x11, 111, 777, [0x93, 0x36, 0x10]),
    ] {
        // Each cyclical group a whole part of the access position.
        assert_eq!(per_position % per_group, 0, "{model:?}");
        let mut d = FbaDrive::new(image(1000), model);
        let r = run(&mut d, &[ccw(0xE4, DATA, SLI, 16)], &[]);
        assert_eq!((r.unit, r.count), (END, 9), "{model:?}");
        let mut want = vec![0xFF, 0x63, 0x10, 0x01];
        want.extend_from_slice(&id);
        assert_eq!(r.bytes(DATA, 7), want, "{model:?}");
        let r = run(&mut d, &[ccw(0x64, DATA, 0, 32)], &[]);
        assert_eq!((r.unit, r.channel, r.count), (END, 0, 0), "{model:?}");
        let mut want = vec![0x30, 0x08, 0x21, unit, 0x02, 0x00];
        want.extend_from_slice(&per_group.to_be_bytes());
        want.extend_from_slice(&per_position.to_be_bytes());
        want.extend_from_slice(&1000u32.to_be_bytes());
        want.extend_from_slice(&[0; 14]);
        assert_eq!(r.bytes(DATA, 32), want, "{model:?}");
    }
}

#[test]
fn the_933x_model_by_name_or_by_the_image() {
    // D146 Q2 (N100): SC24-5430-01 Table 18's blocks; without a model the
    // smallest that holds the image; a larger image refused (H139).
    assert_eq!(
        MODELS_933X.map(Model::blocks),
        [360_036, 554_800, 804_714, 920_115, 1_672_881]
    );
    assert_eq!(
        MODELS_933X.map(Model::name),
        ["9332-400", "9332-600", "9335", "9336-10", "9336-20"]
    );
    assert_eq!(
        MODELS_933X.map(Model::unit),
        ["9332", "9332", "9335", "9336", "9336"]
    );
    assert_eq!(
        MODELS_933X.map(Model::image_type),
        [0x32, 0x32, 0x35, 0x36, 0x36]
    );
    assert_eq!(Model::of_9332(None, 1000), Ok(Model::Ibm9332M400));
    assert_eq!(
        Model::of_9332(None, BLOCKS_9332_400),
        Ok(Model::Ibm9332M400)
    );
    assert_eq!(
        Model::of_9332(None, BLOCKS_9332_400 + 1),
        Ok(Model::Ibm9332M600)
    );
    for id in ["400", "402", "40", "42"] {
        assert_eq!(
            Model::of_9332(Some(id), 1000),
            Ok(Model::Ibm9332M400),
            "{id}"
        );
    }
    for id in ["600", "602", "60", "62"] {
        assert_eq!(
            Model::of_9332(Some(id), 1000),
            Ok(Model::Ibm9332M600),
            "{id}"
        );
    }
    let e = Model::of_9332(None, BLOCKS_9332_600 + 1).unwrap_err();
    assert!(e.contains("9332-600") && e.contains("554800"), "{e}");
    assert!(Model::of_9332(Some("400"), BLOCKS_9332_400 + 1).is_err());
    assert!(Model::of_9332(Some("200"), 1000).is_err());
    for id in [None, Some("1"), Some("B1"), Some("b1")] {
        assert_eq!(Model::of_9335(id, 1000), Ok(Model::Ibm9335), "{id:?}");
    }
    assert!(Model::of_9335(None, BLOCKS_9335 + 1).is_err());
    assert!(Model::of_9335(Some("2"), 1000).is_err());
    assert_eq!(Model::of_9336(None, BLOCKS_9336_10), Ok(Model::Ibm9336M10));
    assert_eq!(
        Model::of_9336(None, BLOCKS_9336_10 + 1),
        Ok(Model::Ibm9336M20)
    );
    for (id, model) in [
        ("10", Model::Ibm9336M10),
        ("010", Model::Ibm9336M10),
        ("20", Model::Ibm9336M20),
        ("020", Model::Ibm9336M20),
    ] {
        assert_eq!(Model::of_9336(Some(id), 1000), Ok(model), "{id}");
    }
    let e = Model::of_9336(None, BLOCKS_9336_20 + 1).unwrap_err();
    assert!(e.contains("9336-20") && e.contains("1672881"), "{e}");
    assert!(Model::of_9336(Some("10"), BLOCKS_9336_10 + 1).is_err());
    assert!(Model::of_9336(Some("25"), 1000).is_err());
    // By device type; the control unit of each (N101).
    assert_eq!(Model::of_unit("9335", None, 1000), Some(Ok(Model::Ibm9335)));
    assert_eq!(Model::of_unit("3370", None, 1000), Some(Ok(Model::A1)));
    assert_eq!(
        Model::of_unit("0671", None, 1000),
        Some(Ok(Model::Ibm0671M08))
    );
    assert_eq!(Model::of_unit("3380", None, 1000), None);
    for (unit, cu) in [
        ("3370", Some("3880")),
        ("0671", Some("3880")),
        ("9332", Some("6310")),
        ("9335", Some("6310")),
        ("9336", Some("6310")),
        ("3310", Some("3880")),
        ("3380", None),
    ] {
        assert_eq!(control_unit(unit), cu, "{unit}");
    }
}

#[test]
fn the_933xs_sense_bytes() {
    // D146 Q6 (N104): bytes 3-5 the access position and cyclical group of
    // the model's geometry, bytes 18-21 zero (VM/ESA's CP reads no block
    // there for the 933x).
    for model in MODELS_933X {
        let (per_position, per_group) = (model.blocks_per_cylinder(), model.blocks_per_track());
        let block = 3 * per_position + 2 * per_group + 5;
        let blocks = per_position * 4;
        let mut d = FbaDrive::new(image(blocks as usize), model);
        let r = located(
            &mut d,
            blocks,
            loc(0x06, 0, 1, block),
            &[ccw(0x42, DATA, 0, 512)],
            &[],
        );
        assert_eq!(r.unit, END, "{model:?}");
        assert_eq!(r.block_at(DATA), block, "{model:?}");
        let r = run(&mut d, &[ccw(0x5A, DATA, 0, 16)], &[]);
        assert_eq!(r.unit, FAILED, "{model:?}");
        let s = sense(&mut d);
        assert_eq!(
            s[..8],
            [COMMAND_REJECT, 0, 0, 0, 3, 2, 0, message::INVALID_COMMAND],
            "{model:?}"
        );
        assert_eq!(s[8..], [0; 16], "{model:?}");
    }
}

#[test]
fn the_933x_as_the_3880_has_it() {
    // D146 Q6 (N104): a Locate outside the extent is file protected without
    // command reject (H134); Q7: 32 bytes of buffered log, no usage (H202);
    // Q3: no channel-switch feature, Device Reserve, Device Release and
    // Unconditional Reserve invalid commands (Hercules accepts them, H200).
    for model in MODELS_933X {
        let mut d = FbaDrive::new(image(100), model);
        let r = run(
            &mut d,
            &[ccw(0x63, DX, CC, 16), ccw(0x43, LOC, 0, 8)],
            &[(DX, &dx(0xC0, 10, 20, 29)), (LOC, &loc(0x06, 0, 1, 30))],
        );
        assert_eq!(r.unit, FAILED, "{model:?}");
        assert_eq!(
            check(&mut d),
            (0, FILE_PROTECTED, message::NONE),
            "{model:?}"
        );
        let r = run(&mut d, &[ccw(0xA4, DATA, 0, 32)], &[(DATA, &[0xFF; 32])]);
        assert_eq!((r.unit, r.channel, r.count), (END, 0, 0), "{model:?}");
        assert_eq!(r.bytes(DATA, 24), log_of(0x68, 0, 0, 0), "{model:?}");
        assert_eq!(r.bytes(DATA + 24, 8), [0; 8], "{model:?}");
        for command in [0xB4, 0x94, 0x14] {
            let r = run(&mut d, &[ccw(command, SENSE, SLI, 24)], &[]);
            assert_eq!(r.unit, FAILED, "{model:?} {command:02X}");
            assert_eq!(
                check(&mut d),
                (COMMAND_REJECT, 0, message::INVALID_COMMAND),
                "{model:?} {command:02X}"
            );
        }
        // Writes and reads as on the 3370.
        let block = [0xA5u8; 512];
        let r = located(
            &mut d,
            100,
            loc(0x01, 0, 1, 7),
            &[ccw(0x41, DATA, 0, 512)],
            &[(DATA, &block)],
        );
        assert_eq!(r.unit, END, "{model:?}");
        let r = located(
            &mut d,
            100,
            loc(0x06, 0, 1, 7),
            &[ccw(0x42, DATA, 0, 512)],
            &[],
        );
        assert_eq!(r.bytes(DATA, 512), block, "{model:?}");
    }
}

/// A 3310 on an image of `blocks` blocks (D146 step 2).
fn ibm3310(blocks: usize) -> Drive {
    FbaDrive::new(image(blocks), Model::Ibm3310)
}

const OUTSIDE: Check = (0, FILE_PROTECTED, message::OUTSIDE_EXTENT);

#[test]
fn sense_id_and_the_characteristics_of_the_3310() {
    // [3310] p. 4-11: 30 08 21 01, 512, 32 blocks per cyclical group, 352
    // per access position, the image's blocks (N51); the CE area's 352
    // zero, as none is modelled (N52). Sense ID FF 4331 01 3310 01 (N103).
    let mut d = ibm3310(1000);
    let r = run(&mut d, &[ccw(0xE4, DATA, SLI, 16)], &[]);
    assert_eq!((r.unit, r.count), (END, 9));
    assert_eq!(r.bytes(DATA, 7), [0xFF, 0x43, 0x31, 0x01, 0x33, 0x10, 0x01]);
    let r = run(&mut d, &[ccw(0x64, DATA, 0, 32)], &[]);
    assert_eq!((r.unit, r.channel, r.count), (END, 0, 0));
    let mut want = vec![0x30, 0x08, 0x21, 0x01, 0x02, 0x00];
    want.extend_from_slice(&32u32.to_be_bytes());
    want.extend_from_slice(&352u32.to_be_bytes());
    want.extend_from_slice(&1000u32.to_be_bytes());
    want.extend_from_slice(&[0; 14]);
    assert_eq!(r.bytes(DATA, 32), want);
}

#[test]
fn the_3310_model() {
    // [3310] pp. 1-1, 3-1 (N100): 126,016 blocks; MODEL= none or 1; a
    // larger image refused (H139).
    assert_eq!(BLOCKS_3310, 126_016);
    assert_eq!(Model::Ibm3310.blocks(), BLOCKS_3310);
    assert_eq!(Model::Ibm3310.name(), "3310");
    assert_eq!(Model::Ibm3310.unit(), "3310");
    assert_eq!(Model::Ibm3310.image_type(), 0x10);
    assert_eq!(Model::of_3310(None, BLOCKS_3310), Ok(Model::Ibm3310));
    assert_eq!(Model::of_3310(Some("1"), 1000), Ok(Model::Ibm3310));
    assert_eq!(Model::of_unit("3310", None, 1000), Some(Ok(Model::Ibm3310)));
    let e = Model::of_3310(None, BLOCKS_3310 + 1).unwrap_err();
    assert!(
        e.contains("126017 blocks, more than the 3310's 126016"),
        "{e}"
    );
    assert!(Model::of_3310(Some("A1"), 1000).is_err());
}

#[test]
fn the_3310s_define_extent() {
    // [3310] pp. 4-2, 4-3 (N105): bytes 1-3 zero, the 3880's block size
    // included, without the block size exception; the mask's code 10 and
    // bits 2-3 and 7 rejected; bit 4, the CE area, rejected (N52); bit 5
    // allowed. Hercules takes 512 and code 10 (H135).
    let mut d = ibm3310(100);
    let mut with = |p: [u8; 16]| {
        let r = run(&mut d, &[ccw(0x63, DX, 0, 16)], &[(DX, &p)]);
        if r.unit == END {
            None
        } else {
            Some(check(&mut d))
        }
    };
    let mut p = dx(0xC0, 0, 0, 99);
    assert_eq!(with(p), Some(REJECT_ARGUMENT), "block size 512");
    p[2..4].copy_from_slice(&[0, 0]);
    assert_eq!(with(p), None);
    for (at, value) in [(1, 0x01), (2, 0x01), (3, 0x01)] {
        let mut q = p;
        q[at] = value;
        assert_eq!(with(q), Some(REJECT_ARGUMENT), "byte {at}");
    }
    for mask in [0x80, 0x20, 0x10, 0x08, 0x01] {
        let mut q = p;
        q[0] = mask;
        assert_eq!(with(q), Some(REJECT_ARGUMENT), "mask {mask:02X}");
    }
    for mask in [0x00, 0x40, 0xC0, 0xC4, 0xC2] {
        let mut q = p;
        q[0] = mask;
        assert_eq!(with(q), None, "mask {mask:02X}");
    }
    // The extent within the device.
    let mut q = p;
    q[12..16].copy_from_slice(&100u32.to_be_bytes());
    assert_eq!(with(q), Some(REJECT_ARGUMENT));
}

/// Define Extent's parameters of the 3310: bytes 1-3 zero.
fn dx3310(mask: u8, offset: u32, first: u32, last: u32) -> [u8; 16] {
    let mut p = dx(mask, offset, first, last);
    p[2..4].copy_from_slice(&[0, 0]);
    p
}

/// As [`located`], with the 3310's Define Extent.
fn located3310(d: &mut Drive, blocks: u32, l: [u8; 8], then: &[[u8; 8]]) -> Ran {
    let mut ccws = vec![ccw(0x63, DX, CC, 16), ccw(0x43, LOC, CC, 8)];
    ccws.extend_from_slice(then);
    run(
        d,
        &ccws,
        &[(DX, &dx3310(0xC0, 0, 0, blocks - 1)), (LOC, &l)],
    )
}

#[test]
fn the_3310s_further_define_extent() {
    // [3310] p. 4-3: mask bit 6 allows the next Define Extent in the chain,
    // which replaces the extent; without it, message 2 (p. 6-7). Read IPL's
    // mask is zero. Hercules rejects any second one (H204).
    let mut d = ibm3310(100);
    const DX2: u32 = 0x1100;
    let l = loc(0x06, 0, 1, 0);
    let r = run(
        &mut d,
        &[
            ccw(0x63, DX, CC, 16),
            ccw(0x63, DX2, CC, 16),
            ccw(0x43, LOC, CC, 8),
            ccw(0x42, DATA, 0, 512),
        ],
        &[
            (DX, &dx3310(0xC2, 10, 0, 9)),
            (DX2, &dx3310(0xC0, 40, 0, 9)),
            (LOC, &l),
        ],
    );
    assert_eq!((r.unit, r.channel), (END, 0));
    assert_eq!(r.block_at(DATA), 40, "the second extent's");
    // A third one: the second's mask has no bit 6.
    let r = run(
        &mut d,
        &[
            ccw(0x63, DX, CC, 16),
            ccw(0x63, DX2, CC, 16),
            ccw(0x63, DX, 0, 16),
        ],
        &[
            (DX, &dx3310(0xC2, 10, 0, 9)),
            (DX2, &dx3310(0xC0, 40, 0, 9)),
        ],
    );
    assert_eq!(r.unit, FAILED);
    assert_eq!(check(&mut d), REJECT_SEQUENCE);
    let r = run(
        &mut d,
        &[ccw(0x02, DATA, CC, 512), ccw(0x63, DX, 0, 16)],
        &[(DX, &dx3310(0xC2, 0, 0, 9))],
    );
    assert_eq!(r.unit, FAILED);
    assert_eq!(check(&mut d), REJECT_SEQUENCE);
}

#[test]
fn the_3310s_locate() {
    // [3310] p. 4-4: byte 0 bits 0-3 zero; byte 1 only for read replicated
    // data; a Locate outside the extent file protected with message 5,
    // without command reject, and the Locate's first block in bytes 18-21
    // (pp. 6-6, 6-7; Hercules: command reject alone, H201).
    let mut d = ibm3310(100);
    let p = dx3310(0xC0, 10, 20, 29);
    let mut locate = |l: [u8; 8]| {
        let r = run(
            &mut d,
            &[ccw(0x63, DX, CC, 16), ccw(0x43, LOC, 0, 8)],
            &[(DX, &p), (LOC, &l)],
        );
        (
            r.unit,
            if r.unit == END {
                None
            } else {
                Some(sense(&mut d))
            },
        )
    };
    let (unit, s) = locate(loc(0x16, 0, 1, 20));
    assert_eq!(unit, FAILED);
    assert_eq!(s.map(|s| (s[0], s[1], s[7])), Some(REJECT_ARGUMENT));
    assert_eq!(locate(loc(0x06, 7, 1, 20)), (END, None), "byte 1 ignored");
    assert_eq!(locate(loc(0x01, 3, 2, 28)), (END, None), "byte 1 ignored");
    let (unit, s) = locate(loc(0x02, 3, 2, 20));
    assert_eq!(unit, FAILED, "read replicated: not a multiple");
    assert_eq!(s.map(|s| (s[0], s[1], s[7])), Some(REJECT_ARGUMENT));
    for (l, first) in [
        (loc(0x06, 0, 1, 19), 19u32),
        (loc(0x06, 0, 1, 30), 30),
        (loc(0x06, 0, 2, 29), 29),
        (loc(0x02, 4, 2, 27), 27),
    ] {
        let (unit, s) = locate(l);
        assert_eq!(unit, FAILED, "{l:02X?}");
        let s = s.unwrap();
        assert_eq!((s[0], s[1], s[7]), OUTSIDE, "{l:02X?}");
        assert_eq!(s[16..18], [0, 0], "{l:02X?}");
        assert_eq!(s[18..22], first.to_be_bytes(), "{l:02X?}");
    }
}

#[test]
fn the_3310s_write_checks() {
    // [3310] p. 4-8, p. 6-7, Fig. 5-1 note 1d (N106): write data and write
    // data with verify are taken by the Locate under any mask; the Write is
    // rejected, message 2, when the mask inhibits all writes. Format
    // defective block is rejected at its Locate, message 2, unless the mask
    // allows all writes (Hercules: at the Locate, H206).
    let mut d = ibm3310(100);
    let block = [0x5Au8; 512];
    for operation in [0x01, 0x05] {
        let l = loc(operation, 0, 1, 7);
        let r = run(
            &mut d,
            &[ccw(0x63, DX, CC, 16), ccw(0x43, LOC, 0, 8)],
            &[(DX, &dx3310(0x40, 0, 0, 99)), (LOC, &l)],
        );
        assert_eq!(r.unit, END, "{operation:02X}: the Locate is taken");
        let r = run(
            &mut d,
            &[
                ccw(0x63, DX, CC, 16),
                ccw(0x43, LOC, CC, 8),
                ccw(0x41, DATA, 0, 512),
            ],
            &[(DX, &dx3310(0x40, 0, 0, 99)), (LOC, &l), (DATA, &block)],
        );
        assert_eq!(r.unit, FAILED, "{operation:02X}");
        assert_eq!(check(&mut d), REJECT_SEQUENCE, "{operation:02X}");
        for mask in [0x00, 0xC0] {
            let r = run(
                &mut d,
                &[
                    ccw(0x63, DX, CC, 16),
                    ccw(0x43, LOC, CC, 8),
                    ccw(0x41, DATA, 0, 512),
                ],
                &[(DX, &dx3310(mask, 0, 0, 99)), (LOC, &l), (DATA, &block)],
            );
            assert_eq!(r.unit, END, "{operation:02X} {mask:02X}");
        }
    }
    let l = loc(0x04, 0, 1, 7);
    for (mask, taken) in [(0x00, false), (0x40, false), (0xC0, true)] {
        let r = run(
            &mut d,
            &[ccw(0x63, DX, CC, 16), ccw(0x43, LOC, 0, 8)],
            &[(DX, &dx3310(mask, 0, 0, 99)), (LOC, &l)],
        );
        if taken {
            assert_eq!(r.unit, END, "{mask:02X}");
        } else {
            assert_eq!(r.unit, FAILED, "{mask:02X}");
            assert_eq!(check(&mut d), REJECT_SEQUENCE, "{mask:02X}");
        }
    }
}

#[test]
fn a_read_only_3310() {
    // D141 and [3310] Fig. 5-1: writing on the Read-Only device is command
    // reject and write inhibited at the Write, not at the Locate; no drive
    // status byte (N106). Format defective block, which no Write follows,
    // at its Locate.
    let mut d = FbaDrive::new(image(100), Model::Ibm3310).with_read_only();
    let l = loc(0x01, 0, 1, 7);
    let r = run(
        &mut d,
        &[ccw(0x63, DX, CC, 16), ccw(0x43, LOC, 0, 8)],
        &[(DX, &dx3310(0xC0, 0, 0, 99)), (LOC, &l)],
    );
    assert_eq!(r.unit, END, "the Locate is taken");
    let r = run(
        &mut d,
        &[
            ccw(0x63, DX, CC, 16),
            ccw(0x43, LOC, CC, 8),
            ccw(0x41, DATA, 0, 512),
        ],
        &[
            (DX, &dx3310(0xC0, 0, 0, 99)),
            (LOC, &l),
            (DATA, &[0xFF; 512]),
        ],
    );
    assert_eq!(r.unit, FAILED);
    let s = sense(&mut d);
    assert_eq!(
        (s[0], s[1], s[7]),
        (COMMAND_REJECT, WRITE_INHIBITED, message::NONE)
    );
    assert_eq!(s[14], 0, "no drive status");
    let r = run(
        &mut d,
        &[ccw(0x63, DX, CC, 16), ccw(0x43, LOC, 0, 8)],
        &[(DX, &dx3310(0xC0, 0, 0, 99)), (LOC, &loc(0x04, 0, 1, 7))],
    );
    assert_eq!(r.unit, FAILED);
    assert_eq!(
        check(&mut d),
        (COMMAND_REJECT, WRITE_INHIBITED, message::NONE)
    );
    let r = located3310(&mut d, 100, loc(0x06, 0, 1, 7), &[ccw(0x42, DATA, 0, 512)]);
    assert_eq!(r.block_at(DATA), 7, "nothing written");
}

#[test]
fn the_3310s_read_ipl() {
    // [3310] p. 4-7: Read IPL only as the chain's first command, message 2
    // (Hercules takes a second one, H205); a Read chained from it without
    // a Locate, message 2 (H137).
    let mut d = ibm3310(100);
    let r = run(&mut d, &[ccw(0x02, DATA, 0, 512)], &[]);
    assert_eq!((r.unit, r.channel, r.block_at(DATA)), (END, 0, 0));
    let r = run(
        &mut d,
        &[ccw(0x02, DATA, CC, 512), ccw(0x02, DATA, 0, 512)],
        &[],
    );
    assert_eq!(r.unit, FAILED);
    assert_eq!(check(&mut d), REJECT_SEQUENCE);
    let r = run(
        &mut d,
        &[ccw(0x02, DATA, CC, 512), ccw(0x42, DATA, 0, 512)],
        &[],
    );
    assert_eq!(r.unit, FAILED);
    assert_eq!(check(&mut d), REJECT_SEQUENCE);
    // Data chaining continues the command.
    let r = run(
        &mut d,
        &[ccw(0x02, DATA, Ccw::CD, 24), ccw(0x02, DATA + 24, 0, 488)],
        &[],
    );
    assert_eq!((r.unit, r.channel), (END, 0));
    // A Locate after it, in the whole device.
    let r = run(
        &mut d,
        &[
            ccw(0x02, DATA, CC, 512),
            ccw(0x43, LOC, CC, 8),
            ccw(0x42, DATA, 0, 512),
        ],
        &[(LOC, &loc(0x06, 0, 1, 99))],
    );
    assert_eq!((r.unit, r.block_at(DATA)), (END, 99));
}

#[test]
fn the_3310s_sense_bytes() {
    // [3310] pp. 6-1, 6-4, 6-6 (N105): bytes 3-4 the cylinder, 5 the head,
    // 6 the sector of the block positioned to last, by p. 1-1's geometry
    // (our reading): the access position block / 352, one cylinder more
    // from 64 on (cylinder 64 the alternate one), head (block mod 352) /
    // 32, sector block mod 32; byte 7 format 0 and the message; bytes 16-17
    // zero; 18-21 zero but with message 5.
    let blocks = 70 * 352;
    let mut d = ibm3310(blocks as usize);
    for (block, cylinder, head, sector) in [
        (10 * 352 + 2 * 32 + 7, 10u16, 2, 7),
        (63 * 352 + 10 * 32 + 31, 63, 10, 31),
        (64 * 352, 65, 0, 0),
        (64 * 352 + 3 * 32 + 5, 65, 3, 5),
        (69 * 352 + 351, 70, 10, 31),
    ] {
        let r = located3310(
            &mut d,
            blocks,
            loc(0x06, 0, 1, block),
            &[ccw(0x42, DATA, 0, 512)],
        );
        assert_eq!(r.block_at(DATA), block);
        let r = run(&mut d, &[ccw(0x5A, DATA, 0, 16)], &[]);
        assert_eq!(r.unit, FAILED);
        let s = sense(&mut d);
        let [c0, c1] = cylinder.to_be_bytes();
        assert_eq!(
            s[..8],
            [
                COMMAND_REJECT,
                0,
                0,
                c0,
                c1,
                head,
                sector,
                message::INVALID_COMMAND
            ],
            "block {block}"
        );
        assert_eq!(s[8..], [0; 16], "block {block}");
    }
}

#[test]
fn the_3310s_buffered_log_and_no_reserve() {
    // [3310] p. 4-10 (H203): 24 bytes in format 6, environmental data
    // present (byte 2 bit 3), message 0, no counts yet (D195 Q2); a count of
    // 32 without SLI is incorrect length. p. 4-1: no Device Reserve, Device
    // Release or Unconditional Reserve (H200), nor diagnostics.
    let mut d = ibm3310(100);
    let r = run(&mut d, &[ccw(0xA4, DATA, 0, 24)], &[(DATA, &[0xFF; 24])]);
    assert_eq!((r.unit, r.channel, r.count), (END, 0, 0));
    let mut want = [0u8; 24];
    want[2] = 0x10;
    want[7] = 0x60;
    assert_eq!(r.bytes(DATA, 24), want);
    let r = run(&mut d, &[ccw(0xA4, DATA, 0, 32)], &[]);
    assert_eq!((r.unit, r.channel, r.count), (END, IL, 8));
    for command in [0xB4, 0x94, 0x14, 0xF3, 0xC4] {
        let r = run(&mut d, &[ccw(command, SENSE, SLI, 24)], &[]);
        assert_eq!(r.unit, FAILED, "{command:02X}");
        assert_eq!(check(&mut d), (COMMAND_REJECT, 0, message::INVALID_COMMAND));
    }
}

/// Read and Reset Buffered Log's first 24 bytes.
fn buffered_log(d: &mut dyn Device) -> Vec<u8> {
    let r = run(d, &[ccw(0xA4, DATA, SLI, 24)], &[]);
    assert_eq!((r.unit, r.channel), (END, 0));
    r.bytes(DATA, 24)
}

/// A program whose first command is `command` met the unit check of an
/// offload in initial status (D195 Q3, D197 Q1).
fn offloads(d: &mut dyn Device, command: u8) -> bool {
    let r = run(d, &[ccw(command, SENSE, SLI, 24)], &[]);
    r.unit == unit::UNIT_CHECK
}

#[test]
fn the_usage_counts_of_the_3370() {
    // D195 Q1: the blocks a Read takes in a Locate's read operation, to
    // the last even where the CCW count ends sooner; the blocks of a
    // Locate's write and check; a Locate on another cylinder than the
    // access position. Q2: in bytes 8-10, 15-17 and 19-20.
    let mut d = drive(3000);
    let read = |d: &mut Drive, count: u16, block: u32, ccw_count: u16, flags: u8| {
        let r = located(
            d,
            3000,
            loc(0x06, 0, count, block),
            &[ccw(0x42, DATA, flags, ccw_count)],
            &[],
        );
        assert_eq!(r.unit, END);
    };
    // Cylinder 0, where the access position is: no seek.
    read(&mut d, 2, 5, 1024, 0);
    read(&mut d, 3, 10, 100, SLI);
    // Cylinder 2: a seek.
    read(&mut d, 1, 2 * 744, 512, 0);
    // Write and check on cylinder 2; write data on cylinder 0, a seek.
    let data = [0xEE; 1024];
    for (operation, count, block) in [(0x05, 2, 2 * 744 + 1), (0x01, 1, 0)] {
        let r = located(
            &mut d,
            3000,
            loc(operation, 0, count, block),
            &[ccw(0x41, DATA, 0, 512 * count)],
            &[(DATA, &data)],
        );
        assert_eq!(r.unit, END);
    }
    // A Locate alone on cylinder 1: a seek, nothing read.
    let r = located(&mut d, 3000, loc(0x06, 0, 1, 744), &[], &[]);
    assert_eq!(r.unit, END);
    // Read IPL reads block 0 outside a Locate's domain.
    let r = run(&mut d, &[ccw(0x02, DATA, 0, 512)], &[]);
    assert_eq!(r.unit, END);
    // Q5: the counts are kept over a system reset; reset by the log.
    d.reset();
    assert_eq!(buffered_log(&mut d), log_of(0x68, 6, 2, 3));
    assert_eq!(buffered_log(&mut d), log_of(0x68, 0, 0, 0));
    // Read IPL left the access position on cylinder 0.
    read(&mut d, 1, 744, 512, 0);
    assert_eq!(buffered_log(&mut d), log_of(0x68, 1, 0, 1));
}

#[test]
fn the_0671s_and_the_933xs_log_has_the_counts() {
    // D195 Q2: the 3370's 24 bytes with their counts, then 8 zero bytes.
    for model in [Model::Ibm0671, MODELS_933X[0]] {
        let mut d = ibm0671(1000, model);
        let r = located(
            &mut d,
            1000,
            loc(0x06, 0, 2, 600),
            &[ccw(0x42, DATA, 0, 1024)],
            &[],
        );
        assert_eq!(r.unit, END, "{model:?}");
        let r = run(&mut d, &[ccw(0xA4, DATA, 0, 32)], &[(DATA, &[0xFF; 32])]);
        assert_eq!((r.unit, r.channel, r.count), (END, 0, 0), "{model:?}");
        let mut want = log_of(0x68, 2, 0, 1).to_vec();
        want.resize(32, 0);
        assert_eq!(r.bytes(DATA, 32), want, "{model:?}");
    }
}

#[test]
fn an_overflow_is_offloaded_at_the_next_program() {
    // D197 Q1: with the seeks two below their width, the third seek
    // overflows; the count stops at the width and the drive owes an
    // offload. The program in which it overflows ends as it would.
    let mut d = drive(3000);
    d.usage.add(LOCAL, Counter::Seeks, 0xFFFF - 2);
    for cylinder in 1..=3 {
        let r = located(
            &mut d,
            3000,
            loc(0x06, 0, 1, cylinder * 744),
            &[ccw(0x42, DATA, 0, 512)],
            &[],
        );
        assert_eq!(r.unit, END, "cylinder {cylinder}");
    }
    // The next program's first command: unit check alone in initial
    // status, and the counts in the sense bytes; a program that does not
    // read them meets it again.
    assert!(offloads(&mut d, 0x03));
    assert!(offloads(&mut d, 0x63));
    assert!(offloads(&mut d, 0xA4));
    assert_eq!(sense(&mut d), log_of(0x68, 3, 0, 0xFFFF));
    // Their transfer reset them.
    assert!(!offloads(&mut d, 0x03));
    assert_eq!(buffered_log(&mut d), log_of(0x68, 0, 0, 0));
    // A system reset neither offloads nor forgets the offload owed (D197
    // Q2 (A)).
    d.usage.add(LOCAL, Counter::Seeks, 0xFFFF - 2);
    for cylinder in [1, 2, 3] {
        located(&mut d, 3000, loc(0x06, 0, 1, cylinder * 744), &[], &[]);
    }
    assert!(offloads(&mut d, 0x03));
    d.reset();
    assert!(offloads(&mut d, 0x03));
    assert_eq!(sense(&mut d), log_of(0x68, 0, 0, 0xFFFF));
    // An overflow in a program whose Read and Reset Buffered Log comes
    // after it: that transfers the counts, and no offload is owed.
    d.usage.add(LOCAL, Counter::Seeks, 0xFFFF - 2);
    for cylinder in [1, 2] {
        located(&mut d, 3000, loc(0x06, 0, 1, cylinder * 744), &[], &[]);
    }
    let r = run(
        &mut d,
        &[
            ccw(0x63, DX, CC, 16),
            ccw(0x43, LOC, CC, 8),
            ccw(0xA4, DATA, 0, 24),
        ],
        &[(DX, &dx(0xC0, 0, 0, 2999)), (LOC, &loc(0x06, 0, 1, 0))],
    );
    assert_eq!((r.unit, r.channel), (END, 0));
    assert_eq!(r.bytes(DATA, 24), log_of(0x68, 0, 0, 0xFFFF));
    assert!(!offloads(&mut d, 0x03));
}

#[test]
fn the_offload_and_the_commands_that_read_the_sense() {
    // One seek below the width, then two seeks.
    let overflow = |d: &mut Drive, then: &[[u8; 8]]| {
        d.usage.add(LOCAL, Counter::Seeks, 0xFFFF - 1);
        for cylinder in [1, 2] {
            let last = cylinder == 2;
            located(
                d,
                3000,
                loc(0x06, 0, 1, cylinder * 744),
                if last { then } else { &[] },
                &[],
            );
        }
    };
    // A Sense as the program's first command reads the counts without a
    // unit check (N113).
    let mut d = drive(3000).with_channel_switch();
    overflow(&mut d, &[]);
    assert_eq!(sense(&mut d), log_of(0x68, 0, 0, 0xFFFF));
    assert!(!offloads(&mut d, 0x03));
    // The sense bytes of an earlier unit check are read first; the
    // offload follows at the next program.
    overflow(&mut d, &[ccw(0x5A, DATA, 0, 16)]);
    assert_eq!(check(&mut d), (COMMAND_REJECT, 0, message::INVALID_COMMAND));
    assert!(offloads(&mut d, 0x03));
    assert_eq!(sense(&mut d), log_of(0x68, 0, 0, 0xFFFF));
    // Device Reserve reads the sense bytes as Sense does: as the first
    // command it meets the unit check, as the next it takes the counts.
    overflow(&mut d, &[]);
    assert!(offloads(&mut d, 0xB4));
    let r = run(&mut d, &[ccw(0xB4, SENSE, 0, 24)], &[]);
    assert_eq!(r.unit, END);
    assert_eq!(r.bytes(SENSE, 24), log_of(0x68, 0, 0, 0xFFFF));
    assert!(d.reserved());
    assert!(!offloads(&mut d, 0x03));
    // An earlier unit check's sense, then the counts, by Device Release.
    overflow(&mut d, &[ccw(0x5A, DATA, 0, 16)]);
    let r = run(&mut d, &[ccw(0x94, SENSE, 0, 24)], &[]);
    assert_eq!(r.unit, END);
    assert_eq!(r.bytes(SENSE, 1), [COMMAND_REJECT]);
    assert!(offloads(&mut d, 0x94));
    let r = run(&mut d, &[ccw(0x94, SENSE, 0, 24)], &[]);
    assert_eq!(r.bytes(SENSE, 24), log_of(0x68, 0, 0, 0xFFFF));
    assert!(!d.reserved());
}

#[test]
fn the_3310s_offload_names_the_counter() {
    // [3310] p. 6-14: format 6 message 1 the blocks read, 4 the blocks
    // written with verify, 6 the access motions; the first that
    // overflowed (D195 Q3, D197 Q1). Widths of 3, 3 and 2 bytes (Fig. 6-3).
    let mut d = ibm3310(1000);
    let one = |d: &mut Drive, operation: u8, block: u32| {
        let command = if operation == 0x06 { 0x42 } else { 0x41 };
        let r = located3310(
            d,
            1000,
            loc(operation, 0, 1, block),
            &[ccw(command, DATA, SLI, 512)],
        );
        assert_eq!(r.unit, END);
    };
    let want = |message: u8, read, verified, seeks| log_of(0x60 | message, read, verified, seeks);
    d.usage.add(LOCAL, Counter::Read, 0xFF_FFFE);
    one(&mut d, 0x06, 5);
    assert!(!offloads(&mut d, 0x03), "at the width, not beyond");
    one(&mut d, 0x06, 5);
    assert!(offloads(&mut d, 0x03));
    assert_eq!(sense(&mut d), want(1, 0xFF_FFFF, 0, 0));
    // A seek to cylinder 1, then the overflow there.
    one(&mut d, 0x06, 400);
    d.usage.add(LOCAL, Counter::Verified, 0xFF_FFFF);
    one(&mut d, 0x05, 401);
    assert!(offloads(&mut d, 0x03));
    assert_eq!(sense(&mut d), want(4, 1, 0xFF_FFFF, 1));
    d.usage.add(LOCAL, Counter::Seeks, 0xFFFF);
    one(&mut d, 0x06, 5);
    d.usage.add(LOCAL, Counter::Read, 0xFF_FFFF);
    assert!(offloads(&mut d, 0x03));
    assert_eq!(sense(&mut d), want(6, 0xFF_FFFF, 0, 0xFFFF));
    // Read and Reset Buffered Log is message 0.
    one(&mut d, 0x06, 5);
    assert_eq!(buffered_log(&mut d), want(0, 1, 0, 0));
    // The operator's offload (D197 Q3): message 6, the counts as they
    // are, from any path, as the device keeps one set.
    one(&mut d, 0x06, 5);
    d.usage_counts().offload(ferrite_ccw::PATHS);
    assert!(offloads(&mut d, 0x03));
    assert_eq!(sense(&mut d), want(6, 1, 0, 0));
    assert!(!offloads(&mut d, 0x03));
}

#[test]
fn the_operators_offload_and_the_standing_of_the_3370() {
    // D197 Q3: `offload` makes the set owe one with its counts; the
    // warning at a system reset names it, then a count within 32,768
    // blocks of its width.
    let mut d = drive(3000);
    let counts = d.usage_counts();
    assert!(counts.standing().is_empty());
    counts.offload(LOCAL);
    assert_eq!(counts.standing(), [(LOCAL, crate::dasd::Standing::Owed)]);
    d.reset();
    assert!(offloads(&mut d, 0x03));
    assert_eq!(sense(&mut d), log_of(0x68, 0, 0, 0));
    assert!(counts.standing().is_empty());
    d.usage.add(LOCAL, Counter::Read, 0xFF_FFFF - 32_767);
    assert_eq!(
        counts.standing(),
        [(
            LOCAL,
            crate::dasd::Standing::Near {
                counter: "read",
                count: 0xFF_FFFF - 32_767,
                width: 0xFF_FFFF
            }
        )]
    );
}

#[test]
fn the_fba_report_at_the_end_of_the_run() {
    let told = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let to = std::sync::Arc::clone(&told);
    let mut d = drive(3000).with_usage_report(Box::new(move |text| to.lock().unwrap().push(text)));
    d.usage.add(LOCAL, Counter::Seeks, 0xFFFF - 1);
    for cylinder in [1, 2] {
        located(
            &mut d,
            3000,
            loc(0x06, 0, 2, cylinder * 744),
            &[ccw(0x42, DATA, 0, 1024)],
            &[],
        );
    }
    sense(&mut d);
    located(
        &mut d,
        3000,
        loc(0x05, 0, 1, 744),
        &[ccw(0x41, DATA, 0, 512)],
        &[(DATA, &[0; 512])],
    );
    assert_eq!(Device::close(&mut d), None);
    assert_eq!(
        *told.lock().unwrap(),
        [
            "highest usage counts: read 4 of 16777215, seeks 65535 of 65535, written with verify 1 of 16777215; offloads 1"
        ]
    );
}

/// The device as another interface reaches it (D213 Q1; D135, D211): the
/// channel program runs for `1`.
struct Other<'a>(&'a mut Drive, Interface);

impl Device for Other<'_> {
    fn execute(&mut self, command: u8, data: &mut dyn DataTransfer) -> u8 {
        self.0.execute_from(self.1, command, data)
    }

    fn chain_end(&mut self) {
        self.0.chain_end_from(self.1);
    }

    fn status(&mut self) -> Option<u8> {
        let owed = self.0.owed_from(self.1);
        (owed != 0).then_some(owed)
    }

    fn busy_elsewhere(&mut self) -> u8 {
        self.0.busy_from(self.1)
    }

    fn reset(&mut self) {
        self.0.reset_from(self.1);
    }
}

/// Bytes to fetch, for a command executed directly.
struct Bytes(Vec<u8>);

impl DataTransfer for Bytes {
    fn fetch(&mut self, buf: &mut [u8]) -> usize {
        let n = buf.len().min(self.0.len());
        buf[..n].copy_from_slice(&self.0[..n]);
        self.0.drain(..n);
        n
    }

    fn store(&mut self, data: &[u8]) -> usize {
        data.len()
    }
}

/// The interfaces told that a device end is due to them.
type Told = std::sync::Arc<std::sync::Mutex<Vec<Interface>>>;

/// A 3370 whose 3880 has a channel-switch feature, reached through more
/// than one interface (D213 Q1): the device ends due are told.
fn shared(d: Drive) -> (Drive, Told) {
    let told = Told::default();
    let to = std::sync::Arc::clone(&told);
    let mut d = d.with_channel_switch();
    d.on_due(std::sync::Arc::new(move |i| to.lock().unwrap().push(i)));
    (d, told)
}

/// A No-op as the program's one command: its unit status.
fn noop(d: &mut dyn Device) -> u8 {
    run(d, &[ccw(0x03, 0, 0, 1)], &[]).unit
}

/// Busy alone, the program not started.
fn busy(r: &Ran) -> bool {
    (r.unit, r.channel) == (unit::BUSY, 0)
}

/// Busy and status modifier, the program not started: the storage
/// director held by another interface's unit check (D217).
fn cu_busy(r: &Ran) -> bool {
    (r.unit, r.channel) == (unit::BUSY | unit::STATUS_MODIFIER, 0)
}

/// The routes of the CPC's own channel and its first further path through
/// two storage directors (D198), so that the one's unit check leaves the
/// other's director free (D217).
fn two_directors() -> Vec<crate::dasd::Route> {
    [1, 3]
        .map(|number| crate::dasd::Route {
            channel: crate::dasd::Channel { set: 0, number },
            ids: crate::dasd::PathGroupIds::new(),
            director: crate::dasd::Director::new(),
        })
        .to_vec()
}

/// A 3370 reached through two interfaces (D213 Q2, Q3; [3880] pp. 2-8,
/// 2-9, 3-21 to 3-24): busy alone to the one while the other's program
/// runs or the device is reserved to it, busy and status modifier while
/// its unit check is not followed by its next command, the storage
/// director staying with it (D217); a device end owed to each interface
/// presented busy, a control-unit end to each presented busy and status
/// modifier, told when it is due; a reset ending only its own interface's
/// reservation; Unconditional Reserve taking the device.
#[test]
fn a_3370_of_two_interfaces() {
    let (mut d, told) = shared(drive(1000));
    assert!(Device::paths(&mut d).is_some());
    // The other interface reserves the device: busy alone here, for any
    // command, Device Reserve and Release too.
    let r = run(&mut Other(&mut d, 1), &[ccw(0xB4, DATA, 0, 24)], &[]);
    assert_eq!(r.unit, END);
    assert!(d.reserved());
    for command in [0x03, 0x63, 0x02, 0x04, 0xB4, 0x94] {
        assert!(
            busy(&run(&mut d, &[ccw(command, DATA, SLI, 24)], &[])),
            "{command:02X}"
        );
    }
    assert_eq!(d.busy_elsewhere(), unit::BUSY);
    assert_eq!(Device::status(&mut d), None);
    assert!(told.lock().unwrap().is_empty());
    // Its release frees the device: the device end owed here is due, once.
    let r = run(&mut Other(&mut d, 1), &[ccw(0x94, DATA, 0, 24)], &[]);
    assert_eq!(r.unit, END);
    assert!(!d.reserved());
    assert_eq!(*told.lock().unwrap(), [LOCAL]);
    assert_eq!(Device::status(&mut d), Some(unit::DEVICE_END));
    assert_eq!(Device::status(&mut d), None);
    assert_eq!(d.busy_elsewhere(), 0);
    assert_eq!(noop(&mut d), END);
    // A program of the other interface in progress holds the device
    // between its commands; its end frees it.
    told.lock().unwrap().clear();
    let p = dx(0xC0, 0, 0, 999);
    assert_eq!(d.execute_from(1, 0x63, &mut Bytes(p.to_vec())), END);
    assert!(busy(&run(&mut d, &[ccw(0x03, 0, 0, 1)], &[])));
    d.chain_end_from(1);
    assert_eq!(*told.lock().unwrap(), [LOCAL]);
    assert_eq!(d.owed_from(LOCAL), unit::DEVICE_END);
    // The other way round: a reservation here makes the device busy to
    // the other interface.
    told.lock().unwrap().clear();
    assert_eq!(run(&mut d, &[ccw(0xB4, DATA, 0, 24)], &[]).unit, END);
    assert!(busy(&run(
        &mut Other(&mut d, 1),
        &[ccw(0x03, 0, 0, 1)],
        &[]
    )));
    // A reset of the other interface leaves this one's reservation
    // ("A system reset cancels reservation of a device to the resetting
    // channel only", p. 3-21), and the other is busy again.
    assert!(!d.reset_from(1));
    assert!(d.reserved());
    assert!(busy(&run(
        &mut Other(&mut d, 1),
        &[ccw(0x03, 0, 0, 1)],
        &[]
    )));
    assert_eq!(run(&mut d, &[ccw(0x94, DATA, 0, 24)], &[]).unit, END);
    assert_eq!(*told.lock().unwrap(), [1]);
    assert_eq!(d.owed_from(1), unit::DEVICE_END);
    // A reset of the interface that holds the reservation releases it.
    told.lock().unwrap().clear();
    assert_eq!(
        run(&mut Other(&mut d, 1), &[ccw(0xB4, DATA, 0, 24)], &[]).unit,
        END
    );
    assert!(busy(&run(&mut d, &[ccw(0x03, 0, 0, 1)], &[])));
    assert!(d.reset_from(1));
    assert!(!d.reserved());
    assert_eq!(*told.lock().unwrap(), [LOCAL]);
    assert_eq!(d.owed_from(LOCAL), unit::DEVICE_END);
    // Unconditional Reserve takes the device from the other interface
    // (p. 3-23), which is busy then.
    assert_eq!(
        run(&mut Other(&mut d, 1), &[ccw(0xB4, DATA, 0, 24)], &[]).unit,
        END
    );
    assert_eq!(run(&mut d, &[ccw(0x14, DATA, 0, 24)], &[]).unit, END);
    assert!(d.reserved());
    assert!(busy(&run(
        &mut Other(&mut d, 1),
        &[ccw(0x03, 0, 0, 1)],
        &[]
    )));
    assert_eq!(run(&mut d, &[ccw(0x94, DATA, 0, 24)], &[]).unit, END);
    assert!(!d.reserved());
    // A unit check of the other interface holds the device and the
    // storage director until that interface's next command but a No-op
    // (N41, D217); its Sense reads its sense bytes.
    told.lock().unwrap().clear();
    let r = run(&mut Other(&mut d, 1), &[ccw(0x5A, DATA, 0, 16)], &[]);
    assert_eq!(r.unit, FAILED);
    assert!(cu_busy(&run(&mut d, &[ccw(0x04, SENSE, 0, 24)], &[])));
    assert_eq!(d.busy_elsewhere(), unit::BUSY | unit::STATUS_MODIFIER);
    assert_eq!(noop(&mut Other(&mut d, 1)), END);
    assert!(cu_busy(&run(&mut d, &[ccw(0x03, 0, 0, 1)], &[])));
    assert!(told.lock().unwrap().is_empty());
    assert_eq!(
        check(&mut Other(&mut d, 1)),
        (COMMAND_REJECT, 0, message::INVALID_COMMAND)
    );
    assert_eq!(*told.lock().unwrap(), [LOCAL]);
    assert_eq!(Device::status(&mut d), Some(unit::CONTROL_UNIT_END));
    assert_eq!(check(&mut d), (0, 0, 0));
    // A system reset of the own channel: its reservation only.
    assert_eq!(run(&mut d, &[ccw(0xB4, DATA, 0, 24)], &[]).unit, END);
    d.reset();
    assert!(!d.reserved());
}

/// Only the 3370's storage director holds on a unit check (D217 Q1), so
/// that TEST I/O asks its drives; the 0671, the 3310 and the 933x hold
/// none.
#[test]
fn which_fba_devices_hold_their_control_unit() {
    for model in [Model::A1, Model::A2] {
        assert!(FbaDrive::new(image(1000), model).holds_its_control_unit());
    }
    for model in [Model::Ibm0671, Model::Ibm3310]
        .into_iter()
        .chain(MODELS_933X)
    {
        assert!(!FbaDrive::new(image(1000), model).holds_its_control_unit());
    }
}

/// Two 3370s of one path each on one storage director (D217 Q1, Q2): the
/// one's unit check makes the director busy to the other's START I/O and
/// TEST I/O, not to its own; its Sense ends the connection, and the other
/// is owed its control-unit end. Again with the holder's No-op chained to
/// Define Extent, which ends it as its first command would.
#[test]
fn two_3370s_of_one_path_on_one_storage_director() {
    let director = crate::dasd::Director::new();
    let mut a = drive(1000).with_director(std::sync::Arc::clone(&director));
    let mut b = drive(1000).with_director(director);
    let reject = |d: &mut Drive| run(d, &[ccw(0x5A, DATA, 0, 16)], &[]).unit;
    assert_eq!(reject(&mut a), FAILED);
    assert!(cu_busy(&run(&mut b, &[ccw(0x03, 0, 0, 1)], &[])));
    assert_eq!(b.busy_elsewhere(), unit::BUSY | unit::STATUS_MODIFIER);
    assert_eq!(a.busy_elsewhere(), 0);
    assert_eq!(Device::status(&mut b), None);
    assert_eq!(check(&mut a), (COMMAND_REJECT, 0, message::INVALID_COMMAND));
    assert_eq!(Device::status(&mut b), Some(unit::CONTROL_UNIT_END));
    assert_eq!(Device::status(&mut b), None);
    assert_eq!(noop(&mut b), END);
    assert_eq!(reject(&mut a), FAILED);
    assert!(cu_busy(&run(&mut b, &[ccw(0x03, 0, 0, 1)], &[])));
    let p = dx(0xC0, 0, 0, 999);
    let r = run(
        &mut a,
        &[ccw(0x03, 0, CC, 1), ccw(0x63, DATA, 0, 16)],
        &[(DATA, &p)],
    );
    assert_eq!(r.unit, END);
    assert_eq!(Device::status(&mut b), Some(unit::CONTROL_UNIT_END));
    assert_eq!(noop(&mut b), END);
}

/// The program's state is its interface's (D213 Q2): an extent left by
/// one interface's program is not another's, so a Locate there without
/// its own Define Extent is rejected exactly as on one path; the
/// interfaces read and write the one image.
#[test]
fn the_extent_is_the_programs_own() {
    let p = dx(0xC0, 0, 0, 999);
    let write = |d: &mut dyn Device| {
        run(
            d,
            &[ccw(0x43, LOC, CC, 8), ccw(0x41, DATA, 0, 512)],
            &[(LOC, &loc(0x01, 0, 1, 5)), (DATA, &[0xAB; 512])],
        )
    };
    let mut one = drive(1000);
    assert_eq!(
        run(&mut one, &[ccw(0x63, DX, 0, 16)], &[(DX, &p)]).unit,
        END
    );
    let alone = write(&mut one);
    assert_eq!(alone.unit, FAILED);
    let alone = (alone.unit, check(&mut one));
    assert_eq!(alone.1, REJECT_SEQUENCE);
    let (mut d, _) = shared(drive(1000));
    assert_eq!(run(&mut d, &[ccw(0x63, DX, 0, 16)], &[(DX, &p)]).unit, END);
    let r = write(&mut Other(&mut d, PATHS));
    assert_eq!((r.unit, check(&mut Other(&mut d, PATHS))), alone);
    // Unconditional Reserve from the other interface in the middle of
    // this interface's program: the program's extent is gone too.
    assert_eq!(d.execute_from(LOCAL, 0x63, &mut Bytes(p.to_vec())), END);
    let r = run(
        &mut Other(&mut d, PATHS),
        &[ccw(0x14, DATA, CC, 24), ccw(0x43, LOC, 0, 8)],
        &[(LOC, &loc(0x06, 0, 1, 5))],
    );
    assert_eq!(r.unit, FAILED);
    assert_eq!(check(&mut Other(&mut d, PATHS)), REJECT_SEQUENCE);
    // This program's next command gets no status: its interruption is
    // lost (D215 Q1), until HALT I/O ends it. The next program is busy
    // while the device is reserved to the other interface.
    let mem = MainStorage::new(64 * 1024);
    mem.write(0x100, &ccw(0x43, LOC, 0, 8)).unwrap();
    mem.write(u64::from(LOC), &loc(0x06, 0, 1, 5)).unwrap();
    let Start::Waiting(w) = start(&mem, 0x100, &mut d) else {
        panic!("the lost interruption")
    };
    assert!(d.waiting());
    assert_eq!(ferrite_ccw::halt(w, &mut d).unit, END);
    assert!(!d.waiting());
    assert!(busy(&run(
        &mut d,
        &[ccw(0x43, LOC, 0, 8)],
        &[(LOC, &loc(0x06, 0, 1, 5))]
    )));
    assert_eq!(
        run(&mut Other(&mut d, PATHS), &[ccw(0x94, DATA, 0, 24)], &[]).unit,
        END
    );
    // One interface writes a block, the other reads it.
    let r = located(
        &mut Other(&mut d, PATHS),
        1000,
        loc(0x01, 0, 1, 5),
        &[ccw(0x41, DATA, 0, 512)],
        &[(DATA, &[0xAB; 512])],
    );
    assert_eq!(r.unit, END);
    let r = located(
        &mut d,
        1000,
        loc(0x06, 0, 1, 5),
        &[ccw(0x42, DATA, 0, 512)],
        &[],
    );
    assert_eq!(r.unit, END);
    assert_eq!(r.bytes(DATA, 512), [0xAB; 512]);
}

/// A program in progress, or a unit check not yet followed by its
/// interface's next command, is that interface's alone (D213 Q2, Q3):
/// the end of another interface's program, presented busy, and a system
/// reset of another interface ("A system reset cancels reservation of a
/// device to the resetting channel only", [3880] p. 3-21) leave its
/// extent, its Locate, its hold of the device and its sense bytes.
#[test]
fn another_interfaces_end_or_reset_leaves_the_program() {
    let (mut d, _) = shared(drive(1000));
    let p = dx(0xC0, 0, 0, 999);
    assert_eq!(d.execute_from(PATHS, 0x63, &mut Bytes(p.to_vec())), END);
    assert!(busy(&run(&mut d, &[ccw(0x03, 0, 0, 1)], &[])));
    let l = loc(0x06, 0, 1, 5);
    assert_eq!(d.execute_from(PATHS, 0x43, &mut Bytes(l.to_vec())), END);
    d.reset();
    assert!(busy(&run(&mut d, &[ccw(0x03, 0, 0, 1)], &[])));
    assert_eq!(d.execute_from(PATHS, 0x42, &mut Bytes(Vec::new())), END);
    d.chain_end_from(PATHS);
    assert_eq!(noop(&mut d), END);
    // The other interface's unit check: a reset here leaves its sense
    // bytes, its contingent allegiance and the storage director's
    // contingent connection (D217).
    let r = run(&mut Other(&mut d, PATHS), &[ccw(0x5A, DATA, 0, 16)], &[]);
    assert_eq!(r.unit, FAILED);
    d.reset();
    assert!(cu_busy(&run(&mut d, &[ccw(0x03, 0, 0, 1)], &[])));
    assert_eq!(
        check(&mut Other(&mut d, PATHS)),
        (COMMAND_REJECT, 0, message::INVALID_COMMAND)
    );
    assert_eq!(Device::status(&mut d), Some(unit::CONTROL_UNIT_END));
    assert_eq!(noop(&mut d), END);
}

/// The 3370's usage counts on several interfaces (D213 Q6; D195 Q1,
/// N113): each interface has its set, Read and Reset Buffered Log gives
/// its own with its channel letter in byte 7, format 6 message 8 to B for
/// channels A to D ([3880] p. 7-20), the CPC's own path A, its further
/// paths B and on, then the other CPCs; an offload owed on one is
/// presented on that one only.
#[test]
fn the_usage_counts_of_each_interface() {
    let (d, _) = shared(drive(3000));
    let mut d = d.with_channels(2, 4);
    // Each interface reads a block on its own cylinder, from where the
    // one before left the access mechanism.
    for (i, cylinder) in [(LOCAL, 1), (PATHS, 2), (1, 0)] {
        let r = located(
            &mut Other(&mut d, i),
            3000,
            loc(0x06, 0, 1, cylinder * 744),
            &[ccw(0x42, DATA, 0, 512)],
            &[],
        );
        assert_eq!(r.unit, END);
    }
    for (i, letter) in [(LOCAL, 0u8), (PATHS, 1), (1, 2)] {
        let log = buffered_log(&mut Other(&mut d, i));
        assert_eq!(log, log_of(0x68 + letter, 1, 0, 1), "{i}");
    }
    // An offload owed on the further path: not on the others.
    d.usage.add(PATHS, Counter::Seeks, 0x1_0000);
    assert_eq!(noop(&mut d), END);
    assert_eq!(noop(&mut Other(&mut d, 1)), END);
    assert!(offloads(&mut Other(&mut d, PATHS), 0x03));
    assert_eq!(sense(&mut Other(&mut d, PATHS)), log_of(0x69, 0, 0, 0xFFFF));
    // The operator's order for one path goes to that path's set (D197
    // Q3).
    d.usage_counts().offload(1);
    assert_eq!(noop(&mut d), END);
    assert!(offloads(&mut Other(&mut d, 1), 0x03));
    assert_eq!(sense(&mut Other(&mut d, 1)), log_of(0x6A, 0, 0, 0));
    // Beyond the letters of the switch, and beyond D: the last.
    let (d, _) = shared(drive(3000));
    let mut d = d.with_channels(4, 8);
    assert_eq!(buffered_log(&mut Other(&mut d, 1))[7], 0x6B);
    let (d, _) = shared(drive(3000));
    let mut d = d.with_channels(1, 2);
    assert_eq!(buffered_log(&mut Other(&mut d, PATHS + 3))[7], 0x69);
    // On two control units, by the control unit each path comes through
    // (D198 Q7): its own channel A, the second path, the first through
    // the other control unit, A, the third B; the other CPC after the two
    // paths of the first.
    let (d, _) = shared(drive(3000));
    let mut d = d
        .with_channels(2, 4)
        .with_places(vec![(0, 4), (0, 4), (1, 4)]);
    for (i, message) in [(LOCAL, 0x68), (PATHS, 0x68), (PATHS + 1, 0x69), (1, 0x6A)] {
        assert_eq!(buffered_log(&mut Other(&mut d, i))[7], message, "{i:#x}");
    }
}

/// The record of the further path's offload, presented and not read when
/// a system reset of that path ends its contingent allegiance: the own
/// path's Sense reads its own sense bytes; the further path's offload
/// stays owed (D197 Q2) and is presented to it again.
#[test]
fn a_reset_and_the_offload_of_another_interface() {
    let (mut d, _) = shared(drive(3000));
    d.usage_counts().offload(PATHS);
    assert_eq!(noop(&mut Other(&mut d, PATHS)), unit::UNIT_CHECK);
    assert!(cu_busy(&run(&mut d, &[ccw(0x03, 0, 0, 1)], &[])));
    assert!(!d.reset_from(PATHS));
    assert_eq!(Device::status(&mut d), Some(unit::CONTROL_UNIT_END));
    assert_eq!(noop(&mut d), END);
    assert_eq!(sense(&mut d), [0; 24]);
    assert!(d.usage.owed(PATHS).is_some());
    assert!(offloads(&mut Other(&mut d, PATHS), 0x03));
    assert_eq!(sense(&mut Other(&mut d, PATHS)), log_of(0x68, 0, 0, 0));
    // A reset of an interface that holds nothing leaves another's
    // presented offload.
    d.usage_counts().offload(LOCAL);
    assert_eq!(noop(&mut d), unit::UNIT_CHECK);
    assert!(!d.reset_from(PATHS));
    assert_eq!(sense(&mut d), log_of(0x68, 0, 0, 0));
    assert!(d.usage.owed(LOCAL).is_none());
}

/// Unconditional Reserve from another interface while an offload is
/// presented: the record is the offloading interface's, not read by the
/// other, whose program reads the sense bytes of no unit check; the
/// offload stays owed and is presented again at its interface's next
/// program (model choice, D213, N113). The storage director stays with
/// the unit check (D217), so the Unconditional Reserve comes through the
/// other director; through the same one it is busy with status modifier.
#[test]
fn unconditional_reserve_and_the_offload_of_another_interface() {
    let (mut d, _) = shared(drive(3000));
    d.usage_counts().offload(PATHS);
    assert_eq!(noop(&mut Other(&mut d, PATHS)), unit::UNIT_CHECK);
    assert!(cu_busy(&run(&mut d, &[ccw(0x14, SENSE, 0, 24)], &[])));
    let (d, _) = shared(drive(3000));
    let mut d = d.with_channels(2, 2).with_routes(two_directors());
    d.usage.add(PATHS, Counter::Read, 7);
    d.usage_counts().offload(PATHS);
    assert_eq!(noop(&mut Other(&mut d, PATHS)), unit::UNIT_CHECK);
    let r = run(&mut d, &[ccw(0x14, SENSE, 0, 24)], &[]);
    assert_eq!((r.unit, r.channel), (END, 0));
    assert_eq!(r.bytes(SENSE, 24), [0; 24]);
    assert!(d.reserved());
    assert!(d.usage.owed(PATHS).is_some());
    assert!(busy(&run(
        &mut Other(&mut d, PATHS),
        &[ccw(0x03, 0, 0, 1)],
        &[]
    )));
    assert_eq!(run(&mut d, &[ccw(0x94, DATA, 0, 24)], &[]).unit, END);
    assert!(offloads(&mut Other(&mut d, PATHS), 0x03));
    assert_eq!(sense(&mut Other(&mut d, PATHS)), log_of(0x69, 7, 0, 0));
    assert!(d.usage.owed(PATHS).is_none());
}

/// Only the 3370 takes more than one interface (D213 Q1): the 0671, the
/// 3310 and the 933x have one path.
#[test]
fn only_the_3370_has_paths() {
    for model in [Model::A1, Model::A2] {
        let mut d = FbaDrive::new(image(1000), model);
        assert!(Device::paths(&mut d).is_some(), "{model:?}");
    }
    let mut d = ibm3310(1000);
    assert!(Device::paths(&mut d).is_none());
    for model in [Model::Ibm0671, Model::Ibm0671M04, Model::Ibm0671M08]
        .into_iter()
        .chain(MODELS_933X)
    {
        let mut d = ibm0671(1000, model);
        assert!(Device::paths(&mut d).is_none(), "{model:?}");
    }
}

/// A Read or a Write moves its blocks through a buffer of the Locate's
/// blocks, 64 at most: a program of one block does not clear 32 KiB.
#[test]
fn the_buffer_of_a_read_or_a_write() {
    let located = |count| Located {
        operation: Operation::Read,
        block: 0,
        count,
    };
    assert_eq!(Drive::buffer(located(1)), BLOCK);
    assert_eq!(Drive::buffer(located(3)), 3 * BLOCK);
    assert_eq!(Drive::buffer(located(64)), 64 * BLOCK);
    assert_eq!(Drive::buffer(located(70)), 64 * BLOCK);
}

mod medium;

/// The 3370's storage director ID (D221 Q3): in byte 21 of format 0
/// ([3880] p. 7-7), also on a Sense with no unit check before it, and in
/// byte 6 of format 6 (p. 7-6), its byte 21 zero (p. 7-20); through each
/// path the ID of the director it comes through (D221 Q2, D198). The 0671
/// keeps its block in bytes 18-21 (N97) and has no director's ID.
#[test]
fn the_3370s_storage_director_id() {
    let (x, y) = (
        crate::dasd::Director::with_id(0x02),
        crate::dasd::Director::with_id(0x04),
    );
    let routes = [(1, &x), (3, &y)]
        .map(|(number, director)| crate::dasd::Route {
            channel: crate::dasd::Channel { set: 0, number },
            ids: crate::dasd::PathGroupIds::new(),
            director: director.clone(),
        })
        .to_vec();
    let (d, _) = shared(drive(1000));
    let mut d = d
        .with_director(x.clone())
        .with_channels(2, 2)
        .with_routes(routes);
    assert_eq!(sense(&mut d)[21], 0x02);
    assert_eq!(sense(&mut Other(&mut d, PATHS))[21], 0x04);
    let r = run(&mut Other(&mut d, PATHS), &[ccw(0x5A, DATA, 0, 16)], &[]);
    assert_eq!(r.unit, FAILED);
    let s = sense(&mut Other(&mut d, PATHS));
    assert_eq!(
        (s[0], s[7], s[21]),
        (COMMAND_REJECT, message::INVALID_COMMAND, 0x04)
    );
    for (interface, id) in [(LOCAL, 0x02), (PATHS, 0x04)] {
        let r = run(
            &mut Other(&mut d, interface),
            &[ccw(0xA4, DATA, 0, 24)],
            &[],
        );
        assert_eq!(r.unit, END);
        let log = r.bytes(DATA, 24);
        assert_eq!(
            (log[6], log[7] >> 4, log[21]),
            (id, 6, 0),
            "{interface:#06X}"
        );
    }
    let mut d = ibm0671(1000, Model::Ibm0671).with_director(crate::dasd::Director::with_id(0x02));
    let r = run(&mut d, &[ccw(0x5A, DATA, 0, 16)], &[]);
    assert_eq!(r.unit, FAILED);
    assert_eq!(sense(&mut d)[18..22], [0; 4]);
    let r = run(&mut d, &[ccw(0xA4, DATA, 0, 32)], &[]);
    assert_eq!(r.bytes(DATA, 8)[6], 0);
}

/// The file is synchronized with the host's disk when it is closed, and not
/// by the write-backs of a run, whatever they are of. Where that fails, the
/// error says that no write did.
#[test]
fn the_file_is_synchronized_when_it_is_closed() {
    use std::sync::atomic::{AtomicU32, Ordering};
    let syncs = std::sync::Arc::new(AtomicU32::new(0));
    let count = std::sync::Arc::clone(&syncs);
    let mut image = image(100);
    image.set_sync(std::sync::Arc::new(move || {
        match count.fetch_add(1, Ordering::SeqCst) {
            0 => Ok(()),
            _ => Err(std::io::Error::other("no such disk")),
        }
    }));
    let mut d = FbaDrive::new(image, Model::A1);
    for before in [Some(std::time::Instant::now()), None] {
        assert_eq!(d.flush(before), ferrite_ccw::Flushed::default());
    }
    assert_eq!(syncs.load(Ordering::SeqCst), 0);
    assert_eq!(d.close(), None);
    assert_eq!(syncs.load(Ordering::SeqCst), 1);
    let failed = d.close().expect("the second one fails");
    assert!(
        failed.contains("synchronized") && failed.contains("no such disk"),
        "{failed}"
    );
}
