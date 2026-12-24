//! The offload of a drive's usage counts under the CPU's instructions
//! (D197): a 3380 on a 3880 at 150, with a further channel path at 550
//! (D211). START I/O FAST RELEASE is performed as START I/O (D35), so a
//! drive that owes an offload presents its unit check at once: condition
//! code 1 with the CSW stored, unit check alone, no deferred condition
//! code. The Sense that follows reads format 6 without unit check. TEST
//! I/O presents nothing; a system reset keeps the offload owed (Q2); the
//! offload owed on 550's path waits for a Start I/O at 550. The unit
//! check holds the 3880's storage director (D217): 550 through the same
//! director is busy with status modifier until 150's Sense.

use std::io::Cursor;
use std::sync::Arc;

use ferrite_arch_s370::{ChannelType, Cpu, Psw, Step};
use ferrite_ccw::{ControlUnit, LOCAL, PATHS, unit};
use ferrite_devices::dasd::{Channel, Dasd, Director, IBM_3380, PathGroupIds, Route, UsageCounts};
use ferrite_devices::shared::Alternate;
use ferrite_media::ckd::{CkdImage, Header};
use ferrite_mem::MainStorage;

const CAW: u64 = 72;
const CSW: u64 = 64;
/// Channel end and device end.
const END: u8 = unit::CHANNEL_END | unit::DEVICE_END;
/// Where the Sense puts its 24 bytes.
const SENSED: u64 = 0x3000;

/// The 3380 at 150 on control unit 050 and its further path at 550, and
/// its usage counts as the operator reaches them; both through one
/// storage director.
fn configuration() -> (Cpu, MainStorage, UsageCounts) {
    configuration_on(Vec::new())
}

/// As [`configuration`], 150 on channel 1 through one storage director
/// and 550 on channel 5 through the drive's other (D198).
fn on_two_directors() -> (Cpu, MainStorage, UsageCounts) {
    let route = |number| Route {
        channel: Channel { set: 0, number },
        ids: PathGroupIds::new(),
        director: Director::new(),
    };
    configuration_on(vec![route(1), route(5)])
}

/// The configuration with the drive's `routes`.
fn configuration_on(routes: Vec<Route>) -> (Cpu, MainStorage, UsageCounts) {
    let g = IBM_3380;
    let header = Header {
        heads: g.heads.into(),
        track_size: 47_616,
        device_type: g.image_type,
        serial: *b"000000000150",
    };
    let image = CkdImage::create(Cursor::new(Vec::new()), header, 3).unwrap();
    let drive = Dasd::new(image, g, 0)
        .unwrap()
        .with_channel_switch()
        .with_channels(2, 8)
        .with_routes(routes);
    let counts = drive.usage_counts().unwrap();
    let cpu = Cpu::new();
    cpu.io.untimed();
    let control = ControlUnit::new(Some(0x050));
    cpu.io.attach_to(
        0,
        0x150,
        ChannelType::BlockMultiplexer,
        &control,
        Box::new(drive),
    );
    let io = cpu.io.clone();
    assert!(Alternate::enable(
        &control,
        0x50,
        Arc::new(move || io.signal())
    ));
    let path = ControlUnit::new(None);
    path.share();
    cpu.io.attach_to(
        0,
        0x550,
        ChannelType::BlockMultiplexer,
        &path,
        Box::new(Alternate::new(control, 0x50, PATHS)),
    );
    let mem = MainStorage::new(64 * 1024);
    // CCWs: Seek to cylinder 2, head 1 (X'800'); Sense, 24 bytes
    // (X'808'); Unconditional Reserve (X'810') and Device Release
    // (X'818'), 24 bytes each.
    let ccws: &[(u64, &[u8])] = &[
        (0x800, &[0x07, 0, 0x20, 0x00, 0x20, 0, 0, 6]),
        (0x808, &[0x04, 0, 0x30, 0x00, 0, 0, 0, 24]),
        (0x810, &[0x14, 0, 0x31, 0x00, 0, 0, 0, 24]),
        (0x818, &[0x94, 0, 0x31, 0x00, 0, 0, 0, 24]),
        (0x2000, &[0, 0, 0, 2, 0, 1]),
    ];
    for (at, b) in ccws {
        mem.write(*at, b).unwrap();
    }
    (cpu, mem, counts)
}

/// Runs the I/O instruction `op` (SIO X'9C00', SIOF X'9C01', TIO
/// X'9D00') at `address` with the CAW at `ccw`, disabled: its condition
/// code.
fn io(cpu: &mut Cpu, mem: &MainStorage, op: u16, address: u16, ccw: u32) -> u8 {
    mem.write(CAW, &ccw.to_be_bytes()).unwrap();
    mem.write(CSW, &[0; 8]).unwrap();
    let [o0, o1] = op.to_be_bytes();
    let [a0, a1] = address.to_be_bytes();
    mem.write(0x1000, &[o0, o1, a0, a1]).unwrap();
    cpu.psw = Psw::from_bytes([0, 0, 0, 0, 0, 0, 0x10, 0x00]);
    assert!(matches!(cpu.step(mem), Step::Executed));
    cpu.psw.cc
}

/// The CSW stored: its unit and channel status.
fn csw_status(mem: &MainStorage) -> (u8, u8) {
    let mut csw = [0u8; 8];
    mem.read(CSW, &mut csw).unwrap();
    (csw[4], csw[5])
}

/// TEST I/O at `address` until nothing is pending: the unit status of
/// each CSW stored.
fn drain(cpu: &mut Cpu, mem: &MainStorage, address: u16) -> Vec<u8> {
    let mut stored = Vec::new();
    for _ in 0..10 {
        match io(cpu, mem, 0x9D00, address, 0) {
            0 => return stored,
            1 => stored.push(csw_status(mem).0),
            cc => panic!("TIO {address:03X}: cc {cc}"),
        }
    }
    panic!("TIO {address:03X}: still pending: {stored:02X?}");
}

/// The Sense at `address`: its endings and its 24 bytes.
fn sense(cpu: &mut Cpu, mem: &MainStorage, address: u16) -> (Vec<u8>, Vec<u8>) {
    mem.write(SENSED, &[0xEE; 24]).unwrap();
    assert_eq!(io(cpu, mem, 0x9C00, address, 0x808), 0);
    let endings = drain(cpu, mem, address);
    let mut b = vec![0u8; 24];
    mem.read(SENSED, &mut b).unwrap();
    (endings, b)
}

/// SIOF to a drive that owes an offload: performed as SIO (D35),
/// condition code 1 with the CSW stored, unit check alone; the next Sense
/// reads the counts in format 6 (byte 2 bit 3, byte 7 X'68': format 6,
/// the 3380's message, path A) with channel end and device end only; the
/// set is then reset.
#[test]
fn start_io_fast_release_meets_the_unit_check() {
    let (mut cpu, mem, counts) = configuration();
    // A Seek first, which the 3380 counts at the end of its chain.
    assert_eq!(io(&mut cpu, &mem, 0x9C01, 0x150, 0x800), 0);
    assert_eq!(drain(&mut cpu, &mem, 0x150), [END]);
    counts.offload(LOCAL);
    // TEST I/O presents nothing.
    assert_eq!(io(&mut cpu, &mem, 0x9D00, 0x150, 0), 0);
    assert_eq!(io(&mut cpu, &mem, 0x9C01, 0x150, 0x800), 1);
    assert_eq!(csw_status(&mem), (unit::UNIT_CHECK, 0));
    // Nothing else is pending: no interruption follows.
    assert_eq!(drain(&mut cpu, &mem, 0x150), Vec::<u8>::new());
    let (endings, b) = sense(&mut cpu, &mem, 0x150);
    assert_eq!(endings, [END]);
    assert_eq!(b[2], 0x10, "{b:02X?}");
    assert_eq!(b[7], 0x68, "{b:02X?}");
    assert_eq!(b[16..18], [0, 1], "one access move: {b:02X?}");
    // Offloaded: the next program runs.
    assert_eq!(io(&mut cpu, &mem, 0x9C01, 0x150, 0x800), 0);
    assert_eq!(drain(&mut cpu, &mem, 0x150), [END]);
    assert!(counts.standing().is_empty());
}

/// The system reset keeps the offload owed (D197 Q2); one owed on 550's
/// path is presented at 550 only, with that path's letter (X'69', B).
#[test]
fn the_reset_and_the_further_path() {
    let (mut cpu, mem, counts) = configuration();
    counts.offload(PATHS);
    cpu.io.reset();
    assert_eq!(io(&mut cpu, &mem, 0x9C00, 0x150, 0x800), 0);
    assert_eq!(drain(&mut cpu, &mem, 0x150), [END]);
    assert_eq!(io(&mut cpu, &mem, 0x9C00, 0x550, 0x800), 1);
    assert_eq!(csw_status(&mem), (unit::UNIT_CHECK, 0));
    let (endings, b) = sense(&mut cpu, &mem, 0x550);
    assert_eq!(endings, [END]);
    assert_eq!((b[2], b[7]), (0x10, 0x69), "{b:02X?}");
    assert_eq!(io(&mut cpu, &mem, 0x9C00, 0x550, 0x800), 0);
    assert_eq!(drain(&mut cpu, &mem, 0x550), [END]);
}

/// The case of D215 Q2: 150 met the unit check of its offload, and the
/// record is in the sense bytes, when 550's Unconditional Reserve takes the
/// drive. The 3880 gives 150 no unit check (D215 Q3: message F is the
/// 3990's, which keeps no usage counts), the reserve reads no record
/// (D213), and the set stays owed to 150: after the release, its next
/// Start I/O meets the offload's unit check, its Sense reads the record
/// (X'68', path A), and the set is reset. 550 comes through the drive's
/// other storage director: the unit check holds 150's (D217).
#[test]
fn an_unconditional_reserve_beside_the_offload() {
    let (mut cpu, mem, counts) = on_two_directors();
    counts.offload(LOCAL);
    assert_eq!(io(&mut cpu, &mem, 0x9C00, 0x150, 0x800), 1);
    assert_eq!(csw_status(&mem), (unit::UNIT_CHECK, 0));
    mem.write(0x3100, &[0xEE; 24]).unwrap();
    assert_eq!(io(&mut cpu, &mem, 0x9C00, 0x550, 0x810), 0);
    assert_eq!(drain(&mut cpu, &mem, 0x550), [END]);
    let mut b = [0u8; 24];
    mem.read(0x3100, &mut b).unwrap();
    assert_eq!((b[0], b[2], b[7]), (0, 0, 0), "no record: {b:02X?}");
    assert_eq!(counts.standing().len(), 1, "still owed");
    // Busy to 150 while 550 holds the drive; its device end comes with
    // the release.
    assert_eq!(io(&mut cpu, &mem, 0x9C00, 0x150, 0x800), 1);
    assert_eq!(csw_status(&mem).0, unit::BUSY);
    assert_eq!(io(&mut cpu, &mem, 0x9C00, 0x550, 0x818), 0);
    assert_eq!(drain(&mut cpu, &mem, 0x550), [END]);
    assert_eq!(drain(&mut cpu, &mem, 0x150), [unit::DEVICE_END]);
    assert_eq!(io(&mut cpu, &mem, 0x9C00, 0x150, 0x800), 1);
    assert_eq!(csw_status(&mem), (unit::UNIT_CHECK, 0));
    let (endings, b) = sense(&mut cpu, &mem, 0x150);
    assert_eq!(endings, [END]);
    assert_eq!((b[2], b[7]), (0x10, 0x68), "{b:02X?}");
    assert_eq!(io(&mut cpu, &mem, 0x9C00, 0x150, 0x800), 0);
    assert_eq!(drain(&mut cpu, &mem, 0x150), [END]);
    assert!(counts.standing().is_empty());
}

/// The same case through one storage director, which the offload's unit
/// check holds (D217 Q1): 550's Unconditional Reserve and TEST I/O get
/// condition code 1 with busy and status modifier, nothing started; 150's
/// Sense reads the record and ends the connection; 550 is then owed one
/// control-unit end alone (Q2), and its next Unconditional Reserve runs.
#[test]
fn an_unconditional_reserve_through_the_same_director() {
    const CU_BUSY: u8 = unit::BUSY | unit::STATUS_MODIFIER;
    let (mut cpu, mem, counts) = configuration();
    counts.offload(LOCAL);
    assert_eq!(io(&mut cpu, &mem, 0x9C00, 0x150, 0x800), 1);
    assert_eq!(csw_status(&mem), (unit::UNIT_CHECK, 0));
    assert_eq!(io(&mut cpu, &mem, 0x9C00, 0x550, 0x810), 1);
    assert_eq!(csw_status(&mem), (CU_BUSY, 0));
    assert_eq!(io(&mut cpu, &mem, 0x9D00, 0x550, 0), 1);
    assert_eq!(csw_status(&mem), (CU_BUSY, 0));
    let (endings, b) = sense(&mut cpu, &mem, 0x150);
    assert_eq!(endings, [END]);
    assert_eq!((b[2], b[7]), (0x10, 0x68), "{b:02X?}");
    assert!(counts.standing().is_empty());
    assert_eq!(drain(&mut cpu, &mem, 0x550), [unit::CONTROL_UNIT_END]);
    assert_eq!(io(&mut cpu, &mem, 0x9C00, 0x550, 0x810), 0);
    assert_eq!(drain(&mut cpu, &mem, 0x550), [END]);
    assert_eq!(io(&mut cpu, &mem, 0x9C00, 0x550, 0x818), 0);
    assert_eq!(drain(&mut cpu, &mem, 0x550), [END]);
}
