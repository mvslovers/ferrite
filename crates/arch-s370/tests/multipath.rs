//! A disk on two channels of one CPC (D211): a 3350 whose 3880 has a
//! channel-switch feature answers at 150 and, through its further channel
//! path, at 550. The CPU issues the I/O instructions: CP's case from
//! DMKIOS (cc 2 at one address, the retry at the other), the busy and the
//! device end owed to the alternate address, and the resets; a 3380 whose
//! two paths form a path group (D212); a 3350 on two control units, at 740
//! through one and at 940 through the other (D198); and the tapes on two
//! channels (D216): a 3420 on a 3803 with its two-channel switch and a
//! 3480, at 180 and at 680, the second path on a channel the PSW masks
//! with bit 6 and control register 2. Two 3350s at 150 and 151 on one 3880
//! storage director, with further paths at 550 and 551, show its
//! contingent connection (D217): busy and status modifier, and the
//! control-unit end owed.

use std::io::Cursor;
use std::sync::Arc;

use ferrite_arch_s370::{ChannelType, Cpu, Psw, Reset, Step};
use ferrite_ccw::Device;
use ferrite_ccw::{ControlUnit, PATHS, unit};
use ferrite_devices::dasd::{
    Channel, Dasd, Director, Geometry, IBM_3350, IBM_3380, PathGroupIds, Route,
};
use ferrite_devices::ibm3480::Ibm3480;
use ferrite_devices::shared::Alternate;
use ferrite_devices::tape::Tape;
use ferrite_media::ckd::{CkdImage, Header};
use ferrite_media::tape::TapeImage;
use ferrite_mem::MainStorage;

const CAW: u64 = 72;
const CSW: u64 = 64;
/// The path group ID Set Path Group ID gives (D212).
const ID: &[u8; 11] = b"CPC-1-00150";

/// The 3350 at 150 on control unit 050, and its further channel path at
/// 550 (as `bin/ferrite` attaches them).
fn configuration() -> (Cpu, MainStorage) {
    configuration_of(IBM_3350, 19456)
}

/// The drive of `g` (`track_size` in its image) at 150 and 550.
fn configuration_of(g: Geometry, track_size: u32) -> (Cpu, MainStorage) {
    attached(g, track_size, (0x150, 0x050), 0x550, Vec::new())
}

/// The 3350 at 740 on 3830 070 (channel 7) and at 940 through 3830 090
/// (channel 9), neither with a channel-switch feature, as `bin/ferrite`
/// attaches a disk on two control units (D198 Q3, Q4): each address on a
/// control unit of its own, the drive told of its several interfaces and
/// routed through the storage director of each.
fn on_two_control_units() -> (Cpu, MainStorage) {
    let route = |number| Route {
        channel: Channel { set: 0, number },
        ids: PathGroupIds::new(),
        director: Director::new(),
    };
    attached(
        IBM_3350,
        19456,
        (0x740, 0x070),
        0x940,
        vec![route(7), route(9)],
    )
}

/// The drive of `g` (`track_size` in its image) at `primary` on control
/// unit `cu`, and at `alternate` through a control unit of its own, with
/// `routes`.
fn attached(
    g: Geometry,
    track_size: u32,
    (primary, cu): (u16, u16),
    alternate: u16,
    routes: Vec<Route>,
) -> (Cpu, MainStorage) {
    let header = Header {
        heads: g.heads.into(),
        track_size,
        device_type: g.image_type,
        serial: *b"000000000150",
    };
    let image = CkdImage::create(Cursor::new(Vec::new()), header, 3).unwrap();
    let drive = Dasd::new(image, g, 0)
        .unwrap()
        .with_channel_switch()
        .with_routes(routes);
    let cpu = Cpu::new();
    cpu.io.untimed();
    let control = ControlUnit::new(Some(cu));
    cpu.io.attach_to(
        0,
        primary,
        ChannelType::BlockMultiplexer,
        &control,
        Box::new(drive),
    );
    let io = cpu.io.clone();
    let unit = primary as u8;
    assert!(Alternate::enable(
        &control,
        unit,
        Arc::new(move || io.signal())
    ));
    let path = ControlUnit::new(None);
    path.share();
    cpu.io.attach_to(
        0,
        alternate,
        ChannelType::BlockMultiplexer,
        &path,
        Box::new(Alternate::new(control, unit, PATHS)),
    );
    let mem = MainStorage::new(64 * 1024);
    // CCWs: Seek to cylinder 2, head 3, chained to Read Home Address
    // (X'800'); Device Reserve (X'810'); Device Release (X'818'); Set Path
    // Group ID, establish (X'820'); Sense Path Group ID (X'828').
    let ccws: &[(u64, &[u8])] = &[
        (0x800, &[0x07, 0, 0x20, 0x00, 0x40, 0, 0, 6]),
        (0x808, &[0x1A, 0, 0x21, 0x00, 0, 0, 0, 5]),
        (0x810, &[0xB4, 0, 0x22, 0x00, 0, 0, 0, 24]),
        (0x818, &[0x94, 0, 0x22, 0x00, 0, 0, 0, 24]),
        (0x820, &[0xAF, 0, 0x30, 0x00, 0, 0, 0, 12]),
        (0x828, &[0x34, 0, 0x31, 0x00, 0, 0, 0, 12]),
        (0x2000, &[0, 0, 0, 2, 0, 3]),
        (0x3000, &[0x00]),
        (0x3001, ID),
        // The I/O new PSW: a disabled wait.
        (120, &[0, 0x02, 0, 0, 0, 0, 0xAA, 0xAA]),
    ];
    for (at, b) in ccws {
        mem.write(*at, b).unwrap();
    }
    (cpu, mem)
}

/// Runs the I/O instruction `op` (SIO X'9C00', TIO X'9D00', HIO X'9E00',
/// HDV X'9E01', CLRCH X'9F01')
/// at `address` with the CAW at `ccw`, disabled: its condition code.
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

/// The unit status of the CSW stored.
fn csw_unit(mem: &MainStorage) -> u8 {
    let mut csw = [0u8; 8];
    mem.read(CSW, &mut csw).unwrap();
    csw[4]
}

/// TEST I/O at `address` until nothing is pending: the unit status of
/// each CSW stored.
fn drain(cpu: &mut Cpu, mem: &MainStorage, address: u16) -> Vec<u8> {
    let mut stored = Vec::new();
    for _ in 0..10 {
        match io(cpu, mem, 0x9D00, address, 0) {
            0 => return stored,
            1 => stored.push(csw_unit(mem)),
            cc => panic!("TIO {address:03X}: cc {cc}"),
        }
    }
    panic!("TIO {address:03X}: still pending: {stored:02X?}");
}

/// The I/O interruptions the CPU takes in an enabled wait for channels 1
/// and 5, until it waits disabled.
fn interruptions(cpu: &mut Cpu, mem: &MainStorage) -> Vec<u16> {
    interruptions_in(cpu, mem, [0x44, 0x02, 0, 0, 0, 0, 0x10, 0x00])
}

/// The I/O interruptions the CPU takes in the enabled wait `wait`, until
/// it waits disabled.
fn interruptions_in(cpu: &mut Cpu, mem: &MainStorage, wait: [u8; 8]) -> Vec<u16> {
    cpu.psw = Psw::from_bytes(wait);
    let mut taken = Vec::new();
    for _ in 0..10_000 {
        if cpu.psw.system_mask == 0 && cpu.psw.wait {
            return taken;
        }
        match cpu.step(mem) {
            Step::IoInterruption(a) => {
                taken.push(a);
                // Back to the enabled wait for the next one.
                cpu.psw = Psw::from_bytes(wait);
            }
            Step::Wait | Step::Executed => {}
            other => panic!("{other:?}"),
        }
        if taken.len() == 1 {
            // One is what is owed; the wait ends after a while.
            cpu.psw = Psw::from_bytes([0, 0x02, 0, 0, 0, 0, 0xAA, 0xAA]);
        }
    }
    taken
}

/// CP's case from DMKIOS: START I/O at the primary address finds the
/// subchannel busy (cc 2), and the retry at the alternate address reaches
/// the same drive.
#[test]
fn cc_2_at_the_primary_then_the_alternate() {
    let (mut cpu, mem) = configuration();
    assert_eq!(io(&mut cpu, &mem, 0x9C00, 0x150, 0x800), 0);
    // The ending of 150's program is pending in its subchannel.
    assert_eq!(io(&mut cpu, &mem, 0x9C00, 0x150, 0x800), 2);
    mem.write(0x2100, &[0xFF; 5]).unwrap();
    assert_eq!(io(&mut cpu, &mem, 0x9C00, 0x550, 0x800), 0);
    let mut ha = [0u8; 5];
    mem.read(0x2100, &mut ha).unwrap();
    assert_eq!(ha, [0, 0, 2, 0, 3], "the drive's home address through 550");
    // Each address has its own ending.
    let end = unit::CHANNEL_END | unit::DEVICE_END;
    assert_eq!(drain(&mut cpu, &mem, 0x150), [end]);
    assert_eq!(drain(&mut cpu, &mem, 0x550), [end]);
}

/// Reserved through 150: TEST I/O and START I/O at 550 give cc 1 with
/// busy in the CSW; the release through 150 owes the device end to 550,
/// whose interruption it is, and nothing to 150.
#[test]
fn busy_at_the_alternate_and_its_device_end() {
    let (mut cpu, mem) = configuration();
    assert_eq!(io(&mut cpu, &mem, 0x9C00, 0x150, 0x810), 0);
    drain(&mut cpu, &mem, 0x150);
    assert_eq!(io(&mut cpu, &mem, 0x9D00, 0x550, 0), 1);
    assert_eq!(csw_unit(&mem), unit::BUSY);
    assert_eq!(io(&mut cpu, &mem, 0x9C00, 0x550, 0x800), 1);
    assert_eq!(csw_unit(&mem), unit::BUSY);
    assert_eq!(io(&mut cpu, &mem, 0x9C00, 0x150, 0x818), 0);
    drain(&mut cpu, &mem, 0x150);
    // Enabled for channels 1 and 5: the device end is 550's.
    cpu.psw = Psw::from_bytes([0x44, 0x02, 0, 0, 0, 0, 0x10, 0x00]);
    assert_eq!(interruptions(&mut cpu, &mem), [0x550]);
    let mut old = [0u8; 8];
    mem.read(56, &mut old).unwrap();
    assert_eq!(old[2..4], [0x05, 0x50], "the I/O old PSW's address");
    assert_eq!(csw_unit(&mem), unit::DEVICE_END);
    assert_eq!(drain(&mut cpu, &mem, 0x150), Vec::<u8>::new());
    // The drive is 550's again.
    assert_eq!(io(&mut cpu, &mem, 0x9C00, 0x550, 0x800), 0);
}

/// A reservation through 550 is kept by its selective resets (HALT I/O,
/// HALT DEVICE) and by the I/O-system reset of channel 1, and ends with
/// that of channel 5 (CLEAR CHANNEL) and with the system reset (D211 Q3).
#[test]
fn resets_and_the_reservation_of_the_alternate() {
    let (mut cpu, mem) = configuration();
    assert_eq!(io(&mut cpu, &mem, 0x9C00, 0x550, 0x810), 0);
    drain(&mut cpu, &mem, 0x550);
    // A selective reset keeps it (GA26-1592-5 p. 75; N110).
    io(&mut cpu, &mem, 0x9E00, 0x550, 0);
    io(&mut cpu, &mem, 0x9E01, 0x550, 0);
    drain(&mut cpu, &mem, 0x550);
    assert_eq!(io(&mut cpu, &mem, 0x9C00, 0x150, 0x800), 1);
    assert_eq!(csw_unit(&mem), unit::BUSY);
    assert_eq!(io(&mut cpu, &mem, 0x9F01, 0x100, 0), 0);
    assert_eq!(io(&mut cpu, &mem, 0x9C00, 0x150, 0x800), 1);
    assert_eq!(csw_unit(&mem), unit::BUSY);
    assert_eq!(io(&mut cpu, &mem, 0x9F01, 0x500, 0), 0);
    drain(&mut cpu, &mem, 0x150);
    assert_eq!(io(&mut cpu, &mem, 0x9C00, 0x150, 0x800), 0);
    drain(&mut cpu, &mem, 0x150);
    // Reserved through 550 again; the system reset ends it.
    assert_eq!(io(&mut cpu, &mem, 0x9C00, 0x550, 0x810), 0);
    drain(&mut cpu, &mem, 0x550);
    assert_eq!(io(&mut cpu, &mem, 0x9C00, 0x150, 0x800), 1);
    cpu.io.reset();
    drain(&mut cpu, &mem, 0x150);
    assert_eq!(io(&mut cpu, &mem, 0x9C00, 0x150, 0x800), 0);
}

/// Sense Path Group ID at `address`, and TEST I/O for its ending (the
/// one after it may find the drive reserved to the other path): its
/// twelve bytes.
fn path_state(cpu: &mut Cpu, mem: &MainStorage, address: u16) -> Vec<u8> {
    mem.write(0x3100, &[0xFF; 12]).unwrap();
    assert_eq!(io(cpu, mem, 0x9C00, address, 0x828), 0, "{address:03X}");
    assert_eq!(io(cpu, mem, 0x9D00, address, 0), 1, "{address:03X}");
    assert_eq!(csw_unit(mem), END, "{address:03X}");
    let mut b = vec![0; 12];
    mem.read(0x3100, &mut b).unwrap();
    b
}

/// Path state byte 0 (D212; X'C0' grouped, X'30' reserved to this
/// interface, X'20' to another) and the ID.
fn state(byte0: u8, id: Option<&[u8; 11]>) -> Vec<u8> {
    let mut b = vec![byte0];
    b.extend(id.unwrap_or(&[0; 11]));
    b
}

const END: u8 = unit::CHANNEL_END | unit::DEVICE_END;

/// A 3380 grouped at 150 and 550 by Set Path Group ID with one ID (D212):
/// the reservation through 150 is the group's, and 550 runs. CLEAR
/// CHANNEL of channel 1 resigns 150 from the group and leaves the
/// reservation to 550, whose Sense Path Group ID runs beside it; that of
/// channel 5 ends it (Q5). The CPU resets leave the groups; the system
/// reset clears the IDs.
#[test]
fn a_path_group_of_150_and_550() {
    let (mut cpu, mem) = configuration_of(IBM_3380, 47_616);
    assert_eq!(path_state(&mut cpu, &mem, 0x150), state(0x00, None));
    for address in [0x150, 0x550] {
        assert_eq!(io(&mut cpu, &mem, 0x9C00, address, 0x820), 0);
        assert_eq!(drain(&mut cpu, &mem, address), [END]);
    }
    assert_eq!(path_state(&mut cpu, &mem, 0x550), state(0xC0, Some(ID)));
    // Reserved through 150 to the group: 550 runs.
    assert_eq!(io(&mut cpu, &mem, 0x9C00, 0x150, 0x810), 0);
    drain(&mut cpu, &mem, 0x150);
    assert_eq!(path_state(&mut cpu, &mem, 0x550), state(0xF0, Some(ID)));
    assert_eq!(io(&mut cpu, &mem, 0x9C00, 0x550, 0x800), 0);
    assert_eq!(drain(&mut cpu, &mem, 0x550), [END]);
    // CLEAR CHANNEL 1: 150 leaves the group and the reservation.
    assert_eq!(io(&mut cpu, &mem, 0x9F01, 0x100, 0), 0);
    assert_eq!(io(&mut cpu, &mem, 0x9C00, 0x150, 0x800), 1);
    assert_eq!(csw_unit(&mem), unit::BUSY);
    assert_eq!(path_state(&mut cpu, &mem, 0x150), state(0x20, None));
    assert_eq!(path_state(&mut cpu, &mem, 0x550), state(0xF0, Some(ID)));
    // CLEAR CHANNEL 5 ends it.
    assert_eq!(io(&mut cpu, &mem, 0x9F01, 0x500, 0), 0);
    drain(&mut cpu, &mem, 0x150);
    assert_eq!(path_state(&mut cpu, &mem, 0x550), state(0x00, None));
    assert_eq!(io(&mut cpu, &mem, 0x9C00, 0x150, 0x800), 0);
    assert_eq!(drain(&mut cpu, &mem, 0x150), [END]);
    // Grouped again; the CPU resets keep it.
    for address in [0x150, 0x550] {
        assert_eq!(io(&mut cpu, &mem, 0x9C00, address, 0x820), 0);
        assert_eq!(drain(&mut cpu, &mem, address), [END]);
    }
    cpu.reset(Reset::Cpu);
    cpu.reset(Reset::InitialCpu);
    cpu.start();
    for address in [0x150, 0x550] {
        assert_eq!(path_state(&mut cpu, &mem, address), state(0xC0, Some(ID)));
    }
    // The system reset ungroups both.
    cpu.io.reset();
    for address in [0x150, 0x550] {
        assert_eq!(path_state(&mut cpu, &mem, address), state(0x00, None));
    }
}

/// A BC-mode enabled wait with PSW bit 6 on, for channels 6 and up as CR2
/// enables them.
const WAIT_6_UP: [u8; 8] = [0x02, 0x02, 0, 0, 0, 0, 0x10, 0x00];

/// CR2's bit for channel `n`.
const fn cr2(n: u32) -> u32 {
    0x8000_0000 >> n
}

/// D198 (Q4, Q10): a 3350 on two 3830s without a channel-switch feature,
/// reserved by Device Reserve through 740. At 940, on the other control
/// unit, TEST I/O and START I/O give cc 1 with busy alone in the CSW.
/// Device Release through 740 owes the device end to 940: held while
/// channel 9 is masked off though channel 7 is enabled, it is presented
/// once CR2 bit 9 is on, with 940 in the I/O old PSW, device end alone in
/// the CSW, and nothing at 740; then START I/O at 940 starts. Reserved
/// through 940, the drive is busy to 740 alike.
#[test]
fn a_disk_on_two_control_units() {
    let (mut cpu, mem) = on_two_control_units();
    assert_eq!(io(&mut cpu, &mem, 0x9C00, 0x740, 0x810), 0);
    assert_eq!(drain(&mut cpu, &mem, 0x740), [END]);
    for op in [0x9D00, 0x9C00] {
        assert_eq!(io(&mut cpu, &mem, op, 0x940, 0x800), 1, "{op:04X}");
        assert_eq!(csw_unit(&mem), unit::BUSY, "{op:04X}");
    }
    assert_eq!(io(&mut cpu, &mem, 0x9C00, 0x740, 0x818), 0);
    assert_eq!(drain(&mut cpu, &mem, 0x740), [END]);
    // Channel 7 enabled, channel 9 not: the device end waits.
    cpu.cr[2] = cr2(7);
    assert_eq!(interruptions_in(&mut cpu, &mem, WAIT_6_UP), []);
    cpu.cr[2] |= cr2(9);
    assert_eq!(interruptions_in(&mut cpu, &mem, WAIT_6_UP), [0x940]);
    let mut old = [0u8; 8];
    mem.read(56, &mut old).unwrap();
    assert_eq!(old[2..4], [0x09, 0x40], "the I/O old PSW's address");
    assert_eq!(csw_unit(&mem), unit::DEVICE_END);
    assert_eq!(drain(&mut cpu, &mem, 0x740), Vec::<u8>::new());
    assert_eq!(drain(&mut cpu, &mem, 0x940), Vec::<u8>::new());
    // The drive is 940's again.
    mem.write(0x2100, &[0xFF; 5]).unwrap();
    assert_eq!(io(&mut cpu, &mem, 0x9C00, 0x940, 0x800), 0);
    assert_eq!(drain(&mut cpu, &mem, 0x940), [END]);
    let mut ha = [0u8; 5];
    mem.read(0x2100, &mut ha).unwrap();
    assert_eq!(ha, [0, 0, 2, 0, 3], "the drive's home address through 940");
    // Reserved through 940: busy to 740, and its device end after the
    // release.
    assert_eq!(io(&mut cpu, &mem, 0x9C00, 0x940, 0x810), 0);
    assert_eq!(drain(&mut cpu, &mem, 0x940), [END]);
    assert_eq!(io(&mut cpu, &mem, 0x9C00, 0x740, 0x800), 1);
    assert_eq!(csw_unit(&mem), unit::BUSY);
    assert_eq!(io(&mut cpu, &mem, 0x9C00, 0x940, 0x818), 0);
    assert_eq!(drain(&mut cpu, &mem, 0x940), [END]);
    assert_eq!(drain(&mut cpu, &mem, 0x740), [unit::DEVICE_END]);
    assert_eq!(io(&mut cpu, &mem, 0x9C00, 0x740, 0x800), 0);
    assert_eq!(drain(&mut cpu, &mem, 0x740), [END]);
}

/// The tape `drive` at 180 on control unit 070, and its further channel
/// path at 680 (as `bin/ferrite` attaches them; D216). CCWs: Sense, 24
/// bytes (X'800'); Sense Reserve (X'808'), which the drives reject (Q3);
/// Assign (X'810') and Unassign (X'818'), eleven bytes; Read Block ID
/// (X'820').
fn tapes(drive: Box<dyn Device>) -> (Cpu, MainStorage) {
    let cpu = Cpu::new();
    cpu.io.untimed();
    let control = ControlUnit::new(Some(0x070));
    cpu.io
        .attach_to(0, 0x180, ChannelType::BlockMultiplexer, &control, drive);
    let io = cpu.io.clone();
    assert!(Alternate::enable(
        &control,
        0x80,
        Arc::new(move || io.signal())
    ));
    let path = ControlUnit::new(None);
    path.share();
    cpu.io.attach_to(
        0,
        0x680,
        ChannelType::BlockMultiplexer,
        &path,
        Box::new(Alternate::new(control, 0x80, PATHS)),
    );
    let mem = MainStorage::new(64 * 1024);
    let ccws: &[(u64, &[u8])] = &[
        (0x800, &[0x04, 0, 0x40, 0x00, 0x20, 0, 0, 24]),
        (0x808, &[0xF4, 0, 0x40, 0x00, 0x20, 0, 0, 32]),
        (0x810, &[0xB7, 0, 0x30, 0x00, 0, 0, 0, 11]),
        (0x818, &[0xC7, 0, 0x30, 0x00, 0, 0, 0, 11]),
        (0x820, &[0x22, 0, 0x40, 0x00, 0x20, 0, 0, 8]),
        (120, &[0, 0x02, 0, 0, 0, 0, 0xAA, 0xAA]),
    ];
    for (at, b) in ccws {
        mem.write(*at, b).unwrap();
    }
    (cpu, mem)
}

/// Sense at `address`: cc 0, its ending, and the bytes.
fn tape_sense(cpu: &mut Cpu, mem: &MainStorage, address: u16) -> [u8; 24] {
    assert_eq!(io(cpu, mem, 0x9C00, address, 0x800), 0, "{address:03X}");
    assert_eq!(drain(cpu, mem, address), [END], "{address:03X}");
    let mut s = [0u8; 24];
    mem.read(0x4000, &mut s).unwrap();
    s
}

/// A 3420 on a 3803 with the two-channel switch at 180 and 680 (D216):
/// a unit check through 180 holds the drive to its Sense (contingent
/// allegiance); START I/O at 680 finds it busy, and the Sense through
/// 180 owes 680 the device end, whose interruption channel 6 takes with
/// PSW bit 6 and its mask in control register 2. Sense byte 17 tells the
/// switch at both addresses.
#[test]
fn a_3420_at_180_and_680() {
    let drive =
        Tape::new(Some(TapeImage::open(Cursor::new(Vec::new()))), false).with_two_channel_switch();
    let (mut cpu, mem) = tapes(Box::new(drive));
    // Sense Reserve is rejected (Q3): unit check at initial selection.
    assert_eq!(io(&mut cpu, &mem, 0x9C00, 0x180, 0x808), 1);
    assert_eq!(csw_unit(&mem) & unit::UNIT_CHECK, unit::UNIT_CHECK);
    assert_eq!(io(&mut cpu, &mem, 0x9C00, 0x680, 0x800), 1);
    assert_eq!(csw_unit(&mem), unit::BUSY);
    let s = tape_sense(&mut cpu, &mem, 0x180);
    assert_eq!((s[0], s[17] & 0x80), (0x80, 0x80));
    // Enabled for channel 1 and, with bit 6, for channels 6 and up: the
    // device end is 680's, and channel 6 takes it once control register
    // 2 has its mask on (GA22-7000-10, p. 4-8).
    let wait = [0x42, 0x02, 0, 0, 0, 0, 0x10, 0x00];
    assert_eq!(interruptions_in(&mut cpu, &mem, wait), Vec::<u16>::new());
    cpu.cr[2] = cr2(6);
    assert_eq!(interruptions_in(&mut cpu, &mem, wait), [0x680]);
    assert_eq!(csw_unit(&mem), unit::DEVICE_END);
    assert_eq!(drain(&mut cpu, &mem, 0x180), Vec::<u8>::new());
    let s = tape_sense(&mut cpu, &mem, 0x680);
    assert_eq!((s[0], s[17] & 0x80), (0x00, 0x80));
}

/// A 3480 at 180 and 680 on two of its channel adapters (D216 Q4): an
/// assignment through 180 leaves 680 assigned elsewhere (unit check,
/// sense byte 0 bit 7, ERPA X'45'); sense byte 2 names the adapter of
/// each path. CLEAR CHANNEL of channel 1 ends 180's assignment, and the
/// drive runs at 680.
#[test]
fn a_3480_at_180_and_680() {
    let drive = Ibm3480::new(0x80, Some(TapeImage::open(Cursor::new(Vec::new()))), false)
        .with_channel_adapters(2);
    let (mut cpu, mem) = tapes(Box::new(drive));
    assert_eq!(io(&mut cpu, &mem, 0x9C00, 0x180, 0x810), 0);
    assert_eq!(drain(&mut cpu, &mem, 0x180), [END]);
    assert_eq!(io(&mut cpu, &mem, 0x9C00, 0x680, 0x820), 1);
    assert_eq!(csw_unit(&mem), unit::UNIT_CHECK);
    let s = tape_sense(&mut cpu, &mem, 0x680);
    assert_eq!((s[0], s[2], s[3]), (0x01, 0x40, 0x45));
    assert_eq!(tape_sense(&mut cpu, &mem, 0x180)[2], 0x20);
    assert_eq!(io(&mut cpu, &mem, 0x9C00, 0x180, 0x820), 0);
    assert_eq!(drain(&mut cpu, &mem, 0x180), [END]);
    // CLEAR CHANNEL 1: 180's assignment ends.
    assert_eq!(io(&mut cpu, &mem, 0x9F01, 0x100, 0), 0);
    drain(&mut cpu, &mem, 0x180);
    assert_eq!(io(&mut cpu, &mem, 0x9C00, 0x680, 0x820), 0);
    assert_eq!(drain(&mut cpu, &mem, 0x680), [END]);
    // Assigned through 680; Unassign there frees it for 180.
    assert_eq!(io(&mut cpu, &mem, 0x9C00, 0x680, 0x810), 0);
    assert_eq!(drain(&mut cpu, &mem, 0x680), [END]);
    assert_eq!(io(&mut cpu, &mem, 0x9C00, 0x180, 0x820), 1);
    assert_eq!(csw_unit(&mem), unit::UNIT_CHECK);
    tape_sense(&mut cpu, &mem, 0x180);
    assert_eq!(io(&mut cpu, &mem, 0x9C00, 0x680, 0x818), 0);
    assert_eq!(drain(&mut cpu, &mem, 0x680), [END]);
    assert_eq!(io(&mut cpu, &mem, 0x9C00, 0x180, 0x820), 0);
    assert_eq!(drain(&mut cpu, &mem, 0x180), [END]);
}

/// The 3350s at 150 and 151 on control unit 050, whose 3880 storage
/// director they share, and their further channel paths at 550 and 551
/// (as `bin/ferrite` attaches them; D217). CCWs: Seek to cylinder 2, head
/// 3, chained to Read Home Address (X'800'); a command the drive rejects
/// (X'830'); Sense, 24 bytes (X'838').
fn on_one_director() -> (Cpu, MainStorage) {
    let cpu = Cpu::new();
    cpu.io.untimed();
    let control = ControlUnit::new(Some(0x050));
    let director = Director::new();
    let io = cpu.io.clone();
    director.on_due(Arc::new(move |_| io.signal()));
    for (unit, serial) in [(0x50u8, b"000000000150"), (0x51, b"000000000151")] {
        let header = Header {
            heads: IBM_3350.heads.into(),
            track_size: 19456,
            device_type: IBM_3350.image_type,
            serial: *serial,
        };
        let image = CkdImage::create(Cursor::new(Vec::new()), header, 3).unwrap();
        let drive = Dasd::new(image, IBM_3350, 0)
            .unwrap()
            .with_channel_switch()
            .with_director(Arc::clone(&director));
        assert!(drive.holds_its_control_unit());
        cpu.io.attach_to(
            0,
            0x100 | u16::from(unit),
            ChannelType::BlockMultiplexer,
            &control,
            Box::new(drive),
        );
        let io = cpu.io.clone();
        assert!(Alternate::enable(
            &control,
            unit,
            Arc::new(move || io.signal())
        ));
        let path = ControlUnit::new(None);
        path.share();
        cpu.io.attach_to(
            0,
            0x500 | u16::from(unit),
            ChannelType::BlockMultiplexer,
            &path,
            Box::new(Alternate::new(Arc::clone(&control), unit, PATHS)),
        );
    }
    let mem = MainStorage::new(64 * 1024);
    let ccws: &[(u64, &[u8])] = &[
        (0x800, &[0x07, 0, 0x20, 0x00, 0x40, 0, 0, 6]),
        (0x808, &[0x1A, 0, 0x21, 0x00, 0, 0, 0, 5]),
        (0x830, &[0xFF, 0, 0x20, 0x00, 0x20, 0, 0, 1]),
        (0x838, &[0x04, 0, 0x32, 0x00, 0x20, 0, 0, 24]),
        (0x2000, &[0, 0, 0, 2, 0, 3]),
        (120, &[0, 0x02, 0, 0, 0, 0, 0xAA, 0xAA]),
    ];
    for (at, b) in ccws {
        mem.write(*at, b).unwrap();
    }
    (cpu, mem)
}

/// The unit and channel status of the CSW stored.
fn csw_status(mem: &MainStorage) -> (u8, u8) {
    let mut csw = [0u8; 8];
    mem.read(CSW, &mut csw).unwrap();
    (csw[4], csw[5])
}

/// The unit check at 150 that opens the storage director's contingent
/// connection (D217 Q1): START I/O of a command the 3350 rejects.
fn unit_check_at_150(cpu: &mut Cpu, mem: &MainStorage) {
    assert_eq!(io(cpu, mem, 0x9C00, 0x150, 0x830), 1);
    assert_eq!(csw_status(mem), (unit::UNIT_CHECK, 0));
}

/// Busy and status modifier, in the CSW START I/O and TEST I/O store.
const CU_BUSY: (u8, u8) = (unit::BUSY | unit::STATUS_MODIFIER, 0);

/// The cases of D217 (1), (2) and (4): after the unit check at 150 on
/// channel 1, START I/O at 151 and at 551 gets condition code 1 with busy
/// and status modifier (p. 13-29 case 5), as does TEST I/O (p. 13-34 case
/// 2); nothing starts. The Sense at 150 ends the connection, and each
/// address that got the busy is owed one control-unit end (Q2): with
/// channel 5 masked off, 151's interruption comes and 551's waits, then
/// comes when channel 5 is enabled. Each has control-unit end alone in
/// its unit status and no channel status, the I/O old PSW naming its
/// address.
#[test]
fn control_unit_busy_and_its_control_unit_end() {
    let (mut cpu, mem) = on_one_director();
    unit_check_at_150(&mut cpu, &mem);
    for address in [0x151, 0x551] {
        assert_eq!(
            io(&mut cpu, &mem, 0x9C00, address, 0x800),
            1,
            "{address:03X}"
        );
        assert_eq!(csw_status(&mem), CU_BUSY, "{address:03X}");
        assert_eq!(io(&mut cpu, &mem, 0x9D00, address, 0), 1, "{address:03X}");
        assert_eq!(csw_status(&mem), CU_BUSY, "{address:03X}");
    }
    // 150 itself: TEST I/O keeps the connection, and finds nothing.
    assert_eq!(io(&mut cpu, &mem, 0x9D00, 0x150, 0), 0);
    assert_eq!(io(&mut cpu, &mem, 0x9C00, 0x150, 0x838), 0);
    assert_eq!(drain(&mut cpu, &mem, 0x150), [END]);
    let mut sense = [0u8; 24];
    mem.read(0x3200, &mut sense).unwrap();
    assert_eq!(sense[0], 0x80, "command reject");
    // Channel 1 enabled, channel 5 not.
    let channel_1 = [0x40, 0x02, 0, 0, 0, 0, 0x10, 0x00];
    assert_eq!(interruptions_in(&mut cpu, &mem, channel_1), [0x151]);
    let mut old = [0u8; 8];
    mem.read(56, &mut old).unwrap();
    assert_eq!(old[2..4], [0x01, 0x51], "the I/O old PSW's address");
    assert_eq!(csw_status(&mem), (unit::CONTROL_UNIT_END, 0));
    assert_eq!(
        interruptions_in(&mut cpu, &mem, channel_1),
        Vec::<u16>::new()
    );
    // Channel 5 too: 551's.
    assert_eq!(interruptions(&mut cpu, &mem), [0x551]);
    mem.read(56, &mut old).unwrap();
    assert_eq!(old[2..4], [0x05, 0x51], "the I/O old PSW's address");
    assert_eq!(csw_status(&mem), (unit::CONTROL_UNIT_END, 0));
    // One each, and the director is free.
    assert_eq!(interruptions(&mut cpu, &mem), Vec::<u16>::new());
    for address in [0x151, 0x551] {
        assert_eq!(
            io(&mut cpu, &mem, 0x9C00, address, 0x800),
            0,
            "{address:03X}"
        );
        assert_eq!(drain(&mut cpu, &mem, address), [END], "{address:03X}");
    }
}

/// The case of D217 (3): the control-unit end pending at 551 meets its
/// next START I/O as status pending: condition code 1, busy and
/// control-unit end in the CSW, cleared, and no interruption follows (p.
/// 13-29 case 4). TEST I/O takes it the same way: condition code 1,
/// control-unit end alone.
#[test]
fn the_control_unit_end_pending_at_start_io_and_test_io() {
    for op in [0x9C00, 0x9D00] {
        let (mut cpu, mem) = on_one_director();
        unit_check_at_150(&mut cpu, &mem);
        assert_eq!(io(&mut cpu, &mem, 0x9C00, 0x551, 0x800), 1);
        assert_eq!(csw_status(&mem), CU_BUSY);
        assert_eq!(io(&mut cpu, &mem, 0x9C00, 0x150, 0x838), 0);
        assert_eq!(drain(&mut cpu, &mem, 0x150), [END]);
        assert_eq!(io(&mut cpu, &mem, op, 0x551, 0x800), 1, "{op:04X}");
        let status = if op == 0x9C00 {
            unit::BUSY | unit::CONTROL_UNIT_END
        } else {
            unit::CONTROL_UNIT_END
        };
        assert_eq!(csw_status(&mem), (status, 0), "{op:04X}");
        assert_eq!(interruptions(&mut cpu, &mem), Vec::<u16>::new(), "{op:04X}");
        assert_eq!(io(&mut cpu, &mem, 0x9C00, 0x551, 0x800), 0, "{op:04X}");
        assert_eq!(drain(&mut cpu, &mem, 0x551), [END], "{op:04X}");
    }
}
