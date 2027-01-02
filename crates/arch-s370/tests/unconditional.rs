//! The lost interruption of D215 Q1 under the CPU's I/O instructions: CPC
//! A serves its 3350 at 140, whose 3880 has a channel-switch feature; CPC
//! B reaches the drive at 150 through the server (D135). B's program is
//! between its commands when A's Unconditional Reserve takes the drive:
//! B's next command gets no status, and B's subchannel stays working, the
//! program waiting at that command, until HALT I/O, HALT DEVICE or CLEAR
//! I/O at 150, or B's system reset. Only that subchannel waits: the wait
//! is a state of B's subchannel and of the drive's interface, not of a
//! thread or of the connection.

use std::io::Cursor;
use std::net::{TcpListener, TcpStream};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use ferrite_arch_s370::{ChannelType, Cpu, Psw, Step};
use ferrite_ccw::{ControlUnit, unit};
use ferrite_devices::dasd::{Dasd, IBM_3350};
use ferrite_devices::shared::{Drives, Image, Link, Remote, Requests, Served, Tell, accept, first};
use ferrite_media::ckd::{CkdImage, Header};
use ferrite_mem::MainStorage;

const CAW: u64 = 72;
const CSW: u64 = 64;
/// Channel end and device end.
const END: u8 = unit::CHANNEL_END | unit::DEVICE_END;

/// The two CPCs, and the answers of A's server that reached B.
struct Cpcs {
    a: Cpu,
    a_mem: MainStorage,
    b: Cpu,
    b_mem: MainStorage,
    answers: Arc<AtomicUsize>,
}

/// CPC A with its 3350 at 140 served, and CPC B with the drive at 150
/// through the server, as `bin/ferrite` attaches a `ckd-remote` drive.
fn cpcs() -> Cpcs {
    let header = Header {
        heads: 30,
        track_size: 19456,
        device_type: 0x50,
        serial: *b"000000000140",
    };
    let image = CkdImage::create(Cursor::new(Vec::new()), header, 3).unwrap();
    let drive = Dasd::new(image, IBM_3350, 0).unwrap().with_channel_switch();
    let a = Cpu::new();
    a.io.untimed();
    let control = ControlUnit::new(Some(0x040));
    a.io.attach_to(
        0,
        0x140,
        ChannelType::BlockMultiplexer,
        &control,
        Box::new(drive),
    );
    let io = a.io.clone();
    let mut drives = Drives::new();
    drives.insert(
        0x140,
        Served::new(
            control,
            0x40,
            Image::Ckd {
                image_type: 0x50,
                cylinders: 3,
                heads: 30,
            },
            Arc::new(move || io.signal()),
        ),
    );
    let (server, client) = pair();
    let tell: Tell = Arc::new(|_, _, _| {});
    std::thread::spawn(move || {
        let first = first(&mut &server).unwrap();
        accept(&drives, first, server.try_clone().unwrap(), server, &tell)
    });
    let link = Link::new(Requests::new(client.try_clone().unwrap()).unwrap());
    let pumped = Arc::clone(&link);
    std::thread::spawn(move || pumped.pump(client));
    assert!(Remote::hello(&link, 0x140).is_ok());
    let b = Cpu::new();
    b.io.untimed();
    let answers = Arc::new(AtomicUsize::new(0));
    let counted = Arc::clone(&answers);
    let io = b.io.clone();
    let remote = Remote::new(
        link,
        0x140,
        Arc::new(move || {
            counted.fetch_add(1, Ordering::SeqCst);
            io.signal();
        }),
    );
    let own = ControlUnit::new(Some(0x050));
    own.share();
    b.io.attach_to(
        0,
        0x150,
        ChannelType::BlockMultiplexer,
        &own,
        Box::new(remote),
    );
    // A: Unconditional Reserve (X'800'), Device Release (X'808').
    let a_mem = MainStorage::new(64 * 1024);
    let ccws: &[(u64, &[u8])] = &[
        (0x800, &[0x14, 0, 0x30, 0x00, 0, 0, 0, 24]),
        (0x808, &[0x94, 0, 0x30, 0x00, 0, 0, 0, 24]),
    ];
    for (at, bytes) in ccws {
        a_mem.write(*at, bytes).unwrap();
    }
    // B: Seek to cylinder 2, head 3, chained to Read Home Address, chained
    // to Read Home Address (X'800', X'808', X'810').
    let b_mem = MainStorage::new(64 * 1024);
    let ccws: &[(u64, &[u8])] = &[
        (0x800, &[0x07, 0, 0x20, 0x00, 0x40, 0, 0, 6]),
        (0x808, &[0x1A, 0, 0x21, 0x00, 0x40, 0, 0, 5]),
        (0x810, &[0x1A, 0, 0x22, 0x00, 0, 0, 0, 5]),
        (0x2000, &[0, 0, 0, 2, 0, 3]),
    ];
    for (at, bytes) in ccws {
        b_mem.write(*at, bytes).unwrap();
    }
    Cpcs {
        a,
        a_mem,
        b,
        b_mem,
        answers,
    }
}

/// Runs the I/O instruction `op` (SIO X'9C00', TIO X'9D00', CLRIO
/// X'9D01', HIO X'9E00', HDV X'9E01') at `address` with the CAW at `ccw`,
/// disabled: its condition code.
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

/// The CSW stored.
fn csw(mem: &MainStorage) -> u64 {
    mem.read_u64(CSW).unwrap()
}

/// TEST I/O at `address` until nothing is pending: the unit status of
/// each CSW stored.
fn drain(cpu: &mut Cpu, mem: &MainStorage, address: u16) -> Vec<u8> {
    let mut stored = Vec::new();
    for _ in 0..10 {
        match io(cpu, mem, 0x9D00, address, 0) {
            0 => return stored,
            1 => stored.push((csw(mem) >> 24) as u8),
            cc => panic!("TIO {address:03X}: cc {cc}"),
        }
    }
    panic!("TIO {address:03X}: still pending: {stored:02X?}");
}

/// Waits until `n` answers of the server reached B.
fn answered(c: &Cpcs, n: usize) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while c.answers.load(Ordering::SeqCst) < n {
        assert!(Instant::now() < deadline, "answer {n}");
        std::thread::sleep(Duration::from_millis(1));
    }
}

/// B's program left waiting at its third command (X'810'): its Seek was
/// answered at START I/O, its first Read Home Address on the server when
/// A's Unconditional Reserve came, and the server answered the second
/// with no status.
fn waiting() -> Cpcs {
    let mut c = cpcs();
    assert_eq!(io(&mut c.b, &c.b_mem, 0x9C00, 0x150, 0x800), 0);
    // The first Read Home Address was executed on the server.
    answered(&c, 2);
    assert_eq!(io(&mut c.a, &c.a_mem, 0x9C00, 0x140, 0x800), 0);
    assert_eq!(drain(&mut c.a, &c.a_mem, 0x140), [END]);
    // B's channel takes the answer and sends the next command, which the
    // server answers with no status.
    assert_eq!(io(&mut c.b, &c.b_mem, 0x9D00, 0x150, 0), 2);
    answered(&c, 3);
    for _ in 0..3 {
        std::thread::sleep(Duration::from_millis(10));
        assert_eq!(io(&mut c.b, &c.b_mem, 0x9D00, 0x150, 0), 2, "working");
    }
    c
}

/// After the wait: the drive is reserved to A, so B's next program finds
/// it busy; A's release owes B a device end.
fn reserved_to_a(c: &mut Cpcs) {
    assert_eq!(io(&mut c.b, &c.b_mem, 0x9C00, 0x150, 0x800), 1);
    assert_eq!((csw(&c.b_mem) >> 24) as u8, unit::BUSY);
    assert_eq!(io(&mut c.a, &c.a_mem, 0x9C00, 0x140, 0x808), 0);
    assert_eq!(drain(&mut c.a, &c.a_mem, 0x140), [END]);
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        match io(&mut c.b, &c.b_mem, 0x9D00, 0x150, 0) {
            1 => {
                assert_eq!((csw(&c.b_mem) >> 24) as u8, unit::DEVICE_END);
                break;
            }
            cc => assert!(Instant::now() < deadline, "B's device end: cc {cc}"),
        }
        std::thread::sleep(Duration::from_millis(1));
    }
    assert_eq!(io(&mut c.b, &c.b_mem, 0x9C00, 0x150, 0x800), 0);
}

/// The ending of the command halted, as TEST I/O stores it: the CCW after
/// X'810', channel end and device end, incorrect length (nothing was
/// read), the count of five.
const HALTED: u64 = 0x0000_0818_0C40_0005;

/// HALT I/O: condition code 1, the status portion of the CSW zero; the
/// ending of the command halted is then pending.
#[test]
fn halt_io_ends_the_wait() {
    let mut c = waiting();
    assert_eq!(io(&mut c.b, &c.b_mem, 0x9E00, 0x150, 0), 1);
    assert_eq!(csw(&c.b_mem), 0);
    assert_eq!(io(&mut c.b, &c.b_mem, 0x9D00, 0x150, 0), 1);
    assert_eq!(csw(&c.b_mem), HALTED);
    reserved_to_a(&mut c);
}

/// HALT DEVICE: as HALT I/O.
#[test]
fn halt_device_ends_the_wait() {
    let mut c = waiting();
    assert_eq!(io(&mut c.b, &c.b_mem, 0x9E01, 0x150, 0), 1);
    assert_eq!(csw(&c.b_mem), 0);
    assert_eq!(io(&mut c.b, &c.b_mem, 0x9D00, 0x150, 0), 1);
    assert_eq!(csw(&c.b_mem), HALTED);
    reserved_to_a(&mut c);
}

/// CLEAR I/O (block-multiplexing control): condition code 1, the CSW of
/// the command discontinued with status zero and its count; no
/// interruption follows.
#[test]
fn clear_io_ends_the_wait() {
    let mut c = waiting();
    c.b.cr[0] |= 0x8000_0000;
    assert_eq!(io(&mut c.b, &c.b_mem, 0x9D01, 0x150, 0), 1);
    assert_eq!(csw(&c.b_mem), 0x0000_0818_0000_0005);
    reserved_to_a(&mut c);
}

/// B's system reset ends the wait: the subchannel is no longer working.
#[test]
fn the_system_reset_ends_the_wait() {
    let mut c = waiting();
    c.b.io.reset();
    reserved_to_a(&mut c);
}

/// A connected pair of TCP streams on the loopback, the server's end
/// first: the device server's connections are TCP, and every host has
/// them (a Unix socket pair Windows has not).
fn pair() -> (TcpStream, TcpStream) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let client = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
    let (server, _) = listener.accept().unwrap();
    for stream in [&server, &client] {
        stream.set_nodelay(true).unwrap();
    }
    (server, client)
}
