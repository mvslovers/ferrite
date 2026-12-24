//! A correctable data check under the CPU's instructions (D199 Q5, Q6
//! (b), Q12; GA26-1661-9 pp. 6-2 to 6-8): a 3350 on the 3880 at 150. An
//! error recovery routine in S/370 code takes the I/O interruption,
//! checks the CSW at X'40' (the CCW address 8 past the command's first
//! CCW, its count that CCW's, channel end, device end and unit check),
//! finds the change bit of the data area set by the channel's store,
//! issues Sense, reads format 5 and its displacements, walks the CCW
//! chain from the command's first CCW as p. 6-6 has the program do it,
//! and corrects the bytes in storage with its own stores. The command
//! chained after the data CCW does not run. The same with data chaining,
//! a TIC, a skip and a short count (p. 6-6's example), and through a
//! defective track whose alternate the storage director reaches (Q2 (a)).

use std::collections::BTreeMap;
use std::io::Cursor;

use ferrite_arch_s370::{ChannelType, Cpu, Psw, Step};
use ferrite_ccw::ControlUnit;
use ferrite_devices::dasd::faults::{self, Order};
use ferrite_devices::dasd::{Dasd, Geometry, IBM_3350, medium};
use ferrite_media::ckd::{CkdImage, Header, Record, Track};
use ferrite_mem::MainStorage;

/// The 3350's track size in the image.
const TRACK: u32 = 19_456;
/// Where the routine stores the number of the check that failed.
const FAILED_AT: u64 = 0xB00;
/// The address of the disabled wait PSW at the end of the routine.
const DONE: u32 = 0xD0E;
/// ... of the one a failed check loads.
const FAILURE: u32 = 0xFA1;
/// ... of the program new PSW.
const PROGRAM_CHECK: u32 = 0xBAD;

/// The data areas of the read: the key's, the skipped bytes', the last
/// CCW's, and the chained Read Data's.
const KEY_AT: u32 = 0x2000;
const SKIP_AT: u32 = 0x2100;
const LAST_AT: u32 = 0x2200;
const NEXT_AT: u32 = 0x2300;

/// Constants of the routine (below X'1000', so that base register 0
/// reaches them).
const DEVICE: u16 = 0x800;
const EXPECTED_CSW: u16 = 0x808;
const BLOCK: u16 = 0x810;
const NEXT: u16 = 0x814;
const MASK24: u16 = 0x818;
const EIGHT: u16 = 0x81C;
const THREE: u16 = 0x820;
const ZEROS: u16 = 0x824;
const KEY_BYTE: u16 = 0x828;
const PATTERN_BYTE: u16 = 0x829;
const READ_CAW: u16 = 0x830;
const SENSE_CAW: u16 = 0x834;
const SENSE_CCW: u16 = 0x840;
const WAIT_PSW: u16 = 0x850;
const DONE_PSW: u16 = 0x858;
const FAILURE_PSW: u16 = 0x860;
const SAVED_CSW: u16 = 0x868;
const SEEK_ARGUMENT: u16 = 0x880;
const SEARCH_ARGUMENT: u16 = 0x888;
const SENSE: u16 = 0xA00;
/// The read's channel program.
const CHAIN: u16 = 0x900;

/// CCW flags.
const CD: u8 = 0x80;
const CC: u8 = 0x40;
const SLI: u8 = 0x20;
const SKIP: u8 = 0x10;

/// An operand address: absolute below X'1000' with base 0, a label, or a
/// base register and a displacement.
#[derive(Clone, Copy)]
enum At {
    Abs(u16),
    Label(&'static str),
    Base(u8, u16),
}

/// A two-pass assembler of the few formats the routine uses.
struct Asm {
    origin: u16,
    code: Vec<u8>,
    labels: BTreeMap<&'static str, u16>,
    fixups: Vec<(usize, &'static str)>,
}

impl Asm {
    fn new(origin: u16) -> Self {
        Self {
            origin,
            code: Vec::new(),
            labels: BTreeMap::new(),
            fixups: Vec::new(),
        }
    }

    fn label(&mut self, name: &'static str) {
        let here = self.origin + self.code.len() as u16;
        assert!(self.labels.insert(name, here).is_none(), "{name} twice");
    }

    /// The B2D2 halfword of `at`.
    fn bd(&mut self, at: At) {
        let (b, d) = match at {
            At::Abs(a) => (0, a),
            At::Label(name) => {
                self.fixups.push((self.code.len(), name));
                (0, 0)
            }
            At::Base(b, d) => (b, d),
        };
        assert!(d < 0x1000);
        self.code
            .extend_from_slice(&[(b << 4) | (d >> 8) as u8, d as u8]);
    }

    fn rr(&mut self, op: u8, r1: u8, r2: u8) {
        self.code.extend_from_slice(&[op, (r1 << 4) | r2]);
    }

    fn rx(&mut self, op: u8, r1: u8, x2: u8, at: At) {
        self.code.extend_from_slice(&[op, (r1 << 4) | x2]);
        self.bd(at);
    }

    /// RS (ICM: R1, M3).
    fn rs(&mut self, op: u8, r1: u8, r3: u8, at: At) {
        self.code.extend_from_slice(&[op, (r1 << 4) | r3]);
        self.bd(at);
    }

    fn si(&mut self, op: u8, i2: u8, at: At) {
        self.code.extend_from_slice(&[op, i2]);
        self.bd(at);
    }

    /// SS with one length: `len` bytes.
    fn ss(&mut self, op: u8, len: u8, first: At, second: At) {
        self.code.extend_from_slice(&[op, len - 1]);
        self.bd(first);
        self.bd(second);
    }

    /// S (SIO, TIO, LPSW).
    fn s(&mut self, op: u16, at: At) {
        self.code.extend_from_slice(&op.to_be_bytes());
        self.bd(at);
    }

    /// BC `mask`, `label`.
    fn bc(&mut self, mask: u8, label: &'static str) {
        self.rx(0x47, mask, 0, At::Label(label));
    }

    /// The code at its origin, and the address of `entry`.
    fn finish(mut self, entry: &str) -> (u16, Vec<u8>, u16) {
        for (at, name) in std::mem::take(&mut self.fixups) {
            let a = self.labels[name];
            assert!(a < 0x1000);
            self.code[at] = (a >> 8) as u8;
            self.code[at + 1] = a as u8;
        }
        (self.origin, self.code, self.labels[entry])
    }
}

/// The main program at X'400' and the routine the I/O new PSW gives
/// control to, at the address returned.
fn program() -> (u16, Vec<u8>, u16) {
    let mut a = Asm::new(0x400);
    // Clear the data area's key, its change bit with it.
    a.rr(0x1B, 6, 6); // SR 6,6
    a.rx(0x58, 7, 0, At::Abs(BLOCK)); // L 7,BLOCK
    a.rr(0x08, 6, 7); // SSK 6,7
    a.rx(0x41, 15, 0, At::Abs(1)); // LA 15,1
    a.ss(0xD2, 4, At::Abs(0x48), At::Abs(READ_CAW)); // MVC CAW,READ_CAW
    a.s(0x9C00, At::Abs(0x150)); // SIO X'150'
    a.bc(7, "FAIL");
    a.s(0x8200, At::Abs(WAIT_PSW)); // LPSW WAIT_PSW
    // The routine: the CSW kept for the recovery, as the Sense stores
    // its own; the interruption is 150's.
    a.label("ERP");
    a.ss(0xD2, 8, At::Abs(SAVED_CSW), At::Abs(0x40)); // MVC SAVED_CSW,X'40'
    a.rx(0x41, 15, 0, At::Abs(2));
    a.ss(0xD5, 2, At::Abs(0x3A), At::Abs(DEVICE)); // CLC X'3A'(2),DEVICE
    a.bc(7, "FAIL");
    // The CSW: 8 past the command's first CCW, its count, CE DE UC.
    a.rx(0x41, 15, 0, At::Abs(3));
    a.ss(0xD5, 8, At::Abs(SAVED_CSW), At::Abs(EXPECTED_CSW));
    a.bc(7, "FAIL");
    // The channel's store set the change bit of the data area.
    a.rx(0x41, 15, 0, At::Abs(4));
    a.rx(0x58, 6, 0, At::Abs(BLOCK)); // L 6,BLOCK
    a.rr(0x09, 7, 6); // ISK 7,6
    a.rx(0x42, 7, 0, At::Abs(KEY_BYTE)); // STC 7,KEY_BYTE
    a.si(0x91, 0x02, At::Abs(KEY_BYTE)); // TM KEY_BYTE,X'02'
    a.bc(14, "FAIL");
    // The command chained after the data CCW did not run.
    a.rx(0x41, 15, 0, At::Abs(5));
    a.rx(0x58, 6, 0, At::Abs(NEXT)); // L 6,NEXT
    a.ss(0xD5, 3, At::Base(6, 0), At::Abs(ZEROS)); // CLC 0(3,6),ZEROS
    a.bc(7, "FAIL");
    // Sense, and its ending by TEST I/O.
    a.rx(0x41, 15, 0, At::Abs(6));
    a.ss(0xD2, 4, At::Abs(0x48), At::Abs(SENSE_CAW));
    a.s(0x9C00, At::Abs(0x150));
    a.bc(7, "FAIL");
    a.label("TIO");
    a.rx(0x41, 15, 0, At::Abs(7));
    a.s(0x9D00, At::Abs(0x150)); // TIO X'150'
    a.bc(2, "TIO");
    a.bc(11, "FAIL"); // cc 1 only: the CSW stored
    a.rx(0x41, 15, 0, At::Abs(8));
    a.si(0x95, 0x0C, At::Abs(0x44)); // CLI X'44',CE+DE
    a.bc(7, "FAIL");
    // Data check, correctable, format 5 message 3.
    a.rx(0x41, 15, 0, At::Abs(9));
    a.si(0x91, 0x08, At::Abs(SENSE));
    a.bc(14, "FAIL");
    a.si(0x91, 0x40, At::Abs(SENSE + 2));
    a.bc(14, "FAIL");
    a.si(0x95, 0x53, At::Abs(SENSE + 7));
    a.bc(7, "FAIL");
    // The forward displacement: the restart displacement (bytes 15-17)
    // less the error displacement (18-19), p. 6-4.
    a.rr(0x1B, 10, 10); // SR 10,10
    a.rs(0xBF, 10, 7, At::Abs(SENSE + 15)); // ICM 10,7,SENSE+15
    a.rr(0x1B, 6, 6);
    a.rs(0xBF, 6, 3, At::Abs(SENSE + 18)); // ICM 6,3,SENSE+18
    a.rr(0x1B, 10, 6); // SR 10,6
    // Each byte of the pattern (bytes 20-22).
    a.rr(0x1B, 4, 4); // SR 4,4
    a.label("PATTERN");
    a.rr(0x18, 3, 10); // LR 3,10
    a.rr(0x1A, 3, 4); // AR 3,4: the byte's place in the transfer
    a.rx(0x43, 8, 4, At::Abs(SENSE + 20)); // IC 8,SENSE+20(4)
    // From the command's first CCW: the CSW's address less 8.
    a.rx(0x58, 2, 0, At::Abs(SAVED_CSW)); // L 2,SAVED_CSW
    a.rx(0x54, 2, 0, At::Abs(MASK24)); // N 2,MASK24
    a.rx(0x5B, 2, 0, At::Abs(EIGHT)); // S 2,EIGHT
    a.label("WALK");
    a.si(0x95, 0x08, At::Base(2, 0)); // CLI 0(2),X'08': TIC?
    a.bc(7, "DATA");
    a.rx(0x58, 2, 0, At::Base(2, 0)); // L 2,0(2)
    a.rx(0x54, 2, 0, At::Abs(MASK24));
    a.bc(15, "WALK");
    a.label("DATA");
    a.rr(0x1B, 5, 5);
    a.rs(0xBF, 5, 3, At::Base(2, 6)); // ICM 5,3,6(2): the count
    a.rr(0x19, 3, 5); // CR 3,5
    a.bc(4, "HERE");
    a.rr(0x1B, 3, 5); // SR 3,5
    a.si(0x91, CD, At::Base(2, 4)); // TM 4(2),CD
    a.bc(14, "NEXT"); // the chain ends before the byte
    a.rx(0x41, 2, 0, At::Base(2, 8)); // LA 2,8(2)
    a.bc(15, "WALK");
    a.label("HERE");
    a.si(0x91, SKIP, At::Base(2, 4)); // TM 4(2),SKIP
    a.bc(1, "NEXT"); // skipped: nothing in storage
    a.rx(0x58, 7, 0, At::Base(2, 0)); // L 7,0(2)
    a.rx(0x54, 7, 0, At::Abs(MASK24));
    a.rr(0x1A, 7, 3); // AR 7,3
    a.rx(0x42, 8, 0, At::Abs(PATTERN_BYTE)); // STC 8,PATTERN_BYTE
    a.ss(0xD7, 1, At::Base(7, 0), At::Abs(PATTERN_BYTE)); // XC 0(1,7),PATTERN_BYTE
    a.label("NEXT");
    a.rx(0x41, 4, 0, At::Base(4, 1)); // LA 4,1(4)
    a.rx(0x59, 4, 0, At::Abs(THREE)); // C 4,THREE
    a.bc(4, "PATTERN");
    a.s(0x8200, At::Abs(DONE_PSW));
    a.label("FAIL");
    a.rx(0x50, 15, 0, At::Abs(FAILED_AT as u16)); // ST 15,FAILED_AT
    a.s(0x8200, At::Abs(FAILURE_PSW));
    a.finish("ERP")
}

/// A CCW.
fn ccw(command: u8, address: u32, flags: u8, count: u16) -> [u8; 8] {
    let [_, a1, a2, a3] = address.to_be_bytes();
    let [c0, c1] = count.to_be_bytes();
    [command, a1, a2, a3, flags, 0, c0, c1]
}

/// A disabled BC PSW, waiting at `address`.
fn wait_at(address: u32) -> [u8; 8] {
    let [_, a1, a2, a3] = address.to_be_bytes();
    [0, 0x02, 0, 0, 0, a1, a2, a3]
}

fn record(c: u16, h: u16, r: u8, key: &[u8], data: &[u8]) -> Record {
    Record {
        overflow: false,
        cylinder: c,
        head: h,
        record: r,
        key: key.to_vec(),
        data: data.to_vec(),
    }
}

/// A 3350 of three cylinders, the last one of alternate tracks, with
/// `tracks`.
fn drive(tracks: &[Track]) -> Dasd<Cursor<Vec<u8>>> {
    let g = Geometry {
        cylinders: 3,
        normal: 3,
        alternates: 1,
        ..IBM_3350
    };
    let header = Header {
        heads: u32::from(g.heads),
        track_size: TRACK,
        device_type: g.image_type,
        serial: *b"000000000150",
    };
    let mut image = CkdImage::create(Cursor::new(Vec::new()), header, 3).unwrap();
    for t in tracks {
        let bytes = t.to_bytes(TRACK as usize).unwrap();
        image.write_track(t.cylinder, t.head, &bytes).unwrap();
    }
    Dasd::new(image, g, 0).unwrap()
}

/// Track (`c`, `h`) with R0 naming `r0`, R1 (key "K1", `data`) and R2
/// ("XYZ"), their counts of track `id` (an alternate's are its defective
/// track's).
fn track(c: u16, h: u16, r0: (u16, u16), id: (u16, u16), data: &[u8]) -> Track {
    Track {
        cylinder: c,
        head: h,
        records: vec![
            record(r0.0, r0.1, 0, &[], &[0; 8]),
            record(id.0, id.1, 1, b"K1", data),
            record(id.0, id.1, 2, &[], b"XYZ"),
        ],
    }
}

/// Sets a fault as `fault <device> ...` does.
fn fault(d: &Dasd<Cursor<Vec<u8>>>, order: &str) {
    let words: Vec<&str> = order.split_whitespace().collect();
    match faults::parse(&words) {
        Ok(Order::Set(f)) => {
            d.faults().unwrap().set(f).unwrap();
        }
        other => panic!("{order}: {other:?}"),
    }
}

/// Runs the program with `drive` at 150 and the read `ccws` after Seek
/// to (0, 1), Search ID Equal for R1 and a TIC back to it (the first of
/// them at X'918'), then a Read Data of R2 chained to them. The CSW the
/// routine expects: `csw_count` the count of the first CCW of `ccws`.
/// Storage when the routine is done.
fn run(drive: Dasd<Cursor<Vec<u8>>>, ccws: &[[u8; 8]], csw_count: u16) -> MainStorage {
    let mut cpu = Cpu::new();
    cpu.io.untimed();
    let control = ControlUnit::new(Some(0x050));
    cpu.io.attach_to(
        0,
        0x150,
        ChannelType::BlockMultiplexer,
        &control,
        Box::new(drive),
    );
    let mem = MainStorage::new(64 * 1024);
    let (origin, code, erp) = program();
    mem.write(u64::from(origin), &code).unwrap();
    let [e0, e1] = erp.to_be_bytes();
    // The routine runs in EC mode, where ISK gives the change bit
    // (GA22-7000-10 p. 10-8).
    mem.write(0x78, &[0, 0x08, 0, 0, 0, 0, e0, e1]).unwrap();
    mem.write(0x68, &wait_at(PROGRAM_CHECK)).unwrap();
    let mut chain = vec![
        ccw(0x07, u32::from(SEEK_ARGUMENT), CC, 6),
        ccw(0x31, u32::from(SEARCH_ARGUMENT), CC, 5),
        ccw(0x08, u32::from(CHAIN) + 8, 0, 0),
    ];
    chain.extend_from_slice(ccws);
    chain.push(ccw(0x06, NEXT_AT, 0, 3));
    for (i, c) in chain.iter().enumerate() {
        mem.write(u64::from(CHAIN) + 8 * i as u64, c).unwrap();
    }
    let first = u32::from(CHAIN) + 24;
    let [_, f1, f2, f3] = (first + 8).to_be_bytes();
    let [n0, n1] = csw_count.to_be_bytes();
    let constants: &[(u16, &[u8])] = &[
        (DEVICE, &[0x01, 0x50]),
        (EXPECTED_CSW, &[0, f1, f2, f3, 0x0E, 0, n0, n1]),
        (BLOCK, &LAST_AT.to_be_bytes()),
        (NEXT, &NEXT_AT.to_be_bytes()),
        (MASK24, &[0, 0xFF, 0xFF, 0xFF]),
        (EIGHT, &[0, 0, 0, 8]),
        (THREE, &[0, 0, 0, 3]),
        (ZEROS, &[0, 0, 0, 0]),
        (READ_CAW, &[0, 0, (CHAIN >> 8) as u8, CHAIN as u8]),
        (SENSE_CAW, &[0, 0, (SENSE_CCW >> 8) as u8, SENSE_CCW as u8]),
        (SENSE_CCW, &ccw(0x04, u32::from(SENSE), 0, 24)),
        (WAIT_PSW, &[0x40, 0x02, 0, 0, 0, 0, 0, 0]),
        (DONE_PSW, &wait_at(DONE)),
        (FAILURE_PSW, &wait_at(FAILURE)),
        (SEEK_ARGUMENT, &[0, 0, 0, 0, 0, 1]),
        (SEARCH_ARGUMENT, &[0, 0, 0, 1, 1]),
    ];
    for (at, b) in constants {
        mem.write(u64::from(*at), b).unwrap();
    }
    cpu.psw = Psw::from_bytes([0, 0, 0, 0, 0, 0, 0x04, 0x00]);
    for _ in 0..10_000 {
        if cpu.psw.wait && cpu.psw.system_mask == 0 {
            break;
        }
        match cpu.step(&mem) {
            Step::Executed | Step::Wait | Step::IoInterruption(_) => {}
            other => panic!("{other:?} at {:06X}", cpu.psw.address),
        }
    }
    let mut failed = [0u8; 4];
    mem.read(FAILED_AT, &mut failed).unwrap();
    let mut csw = [0u8; 8];
    mem.read(0x40, &mut csw).unwrap();
    let mut sense = [0u8; 24];
    mem.read(u64::from(SENSE), &mut sense).unwrap();
    assert_eq!(
        cpu.psw.address,
        DONE,
        "check {} failed; CSW {csw:02X?}; sense {sense:02X?}",
        u32::from_be_bytes(failed)
    );
    mem
}

fn bytes(mem: &MainStorage, at: u32, n: usize) -> Vec<u8> {
    let mut b = vec![0u8; n];
    mem.read(u64::from(at), &mut b).unwrap();
    b
}

/// Read Data with a count of 10: the routine finds the three bytes in
/// the one CCW and corrects them.
#[test]
fn the_routine_corrects_the_data_area() {
    let d = drive(&[track(0, 1, (0, 1), (0, 1), b"ABCDEFGHIJ")]);
    fault(&d, "0 1 1 data correctable at 3 pattern 03E080");
    let mem = run(d, &[ccw(0x06, KEY_AT, CC, 10)], 10);
    assert_eq!(bytes(&mem, KEY_AT, 10), b"ABCDEFGHIJ");
    assert_eq!(bytes(&mem, NEXT_AT, 3), [0; 3], "not chained");
}

/// p. 6-6's example: Read Key and Data takes the key with data chaining,
/// a TIC, four bytes skipped and one byte with SLI. The routine finds the
/// first byte in error in the skipped bytes, corrects the second where
/// the last CCW stored it, and the third is beyond the chain.
#[test]
fn the_example_of_p_6_6() {
    let d = drive(&[track(0, 1, (0, 1), (0, 1), b"ABCDEFGHIJ")]);
    fault(&d, "0 1 1 data correctable at 3 pattern 03E080");
    let tic_to = u32::from(CHAIN) + 40;
    let mem = run(
        d,
        &[
            ccw(0x0E, KEY_AT, CD, 2),
            ccw(0x08, tic_to, 0, 0),
            ccw(0x00, SKIP_AT, CD | SKIP, 4),
            ccw(0x00, LAST_AT, SLI | CC, 1),
        ],
        2,
    );
    assert_eq!(bytes(&mem, KEY_AT, 2), b"K1");
    assert_eq!(bytes(&mem, SKIP_AT, 4), [0; 4], "skipped");
    assert_eq!(bytes(&mem, LAST_AT, 2), [b'E', 0]);
    assert_eq!(bytes(&mem, NEXT_AT, 3), [0; 3], "not chained");
}

/// Through a defective track: (0, 1) flagged defective, its R0 naming the
/// alternate (2, 1), whose R1 has the fault. The storage director reads
/// the alternate's record; the routine corrects it as on any track.
#[test]
fn through_a_defective_track() {
    let d = drive(&[
        track(0, 1, (2, 1), (0, 1), b"DEFECTIVE!"),
        track(2, 1, (0, 1), (0, 1), b"ALTERNATE!"),
    ]);
    let mut flags = medium::Flags::default();
    flags.set_track(0, 1, 2);
    flags.set_track(2, 1, 1);
    let d = d.with_medium(medium::Medium::new(flags, None)).unwrap();
    fault(&d, "2 1 1 data correctable at 0 pattern 0102");
    let mem = run(d, &[ccw(0x06, KEY_AT, CC, 10)], 10);
    assert_eq!(bytes(&mem, KEY_AT, 10), b"ALTERNATE!");
    assert_eq!(bytes(&mem, NEXT_AT, 3), [0; 3], "not chained");
}
