//! The device against the recording of Hercules' CTCI, through the CCW
//! engine.

use super::*;
use ferrite_ccw::{Ccw, Completion, Start, Waiting, channel, halt, resume, start};
use ferrite_mem::MainStorage;
use std::sync::atomic::{AtomicUsize, Ordering};

const SLI: u8 = Ccw::SLI;
const CC: u8 = Ccw::CC;
const CD: u8 = Ccw::CD;
const IL: u8 = channel::INCORRECT_LENGTH;
const DATA: u32 = 0x2000;
const OTHER: u32 = 0x8000;

/// The block Hercules' Read gave for a UDP datagram "HELLO" from the host
/// (192.168.200.2) to the program (192.168.200.1) ([REC]).
const HELLO: &str =
    "0029002708000000450000215a8940004011ceedc0a8c802c0a8c80189b0270f000d5a2d48454c4c4f";

fn hex(s: &str) -> Vec<u8> {
    (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap())
        .collect()
}

/// An IPv4 packet of `n` bytes (`n` at least 20): a header with its total
/// length, then `fill`.
fn packet(n: usize, fill: u8) -> Vec<u8> {
    let mut p = vec![fill; n];
    p[..20].copy_from_slice(&[
        0x45, 0, 0, 0, 0, 1, 0, 0, 64, 17, 0, 0, 192, 168, 200, 1, 192, 168, 200, 2,
    ]);
    p[2..4].copy_from_slice(&(n as u16).to_be_bytes());
    p
}

/// A block as the program writes it: hwOffset, segments of type X'0800',
/// and the X'0000' after them if `trailer`.
fn block(packets: &[Vec<u8>], trailer: bool) -> Vec<u8> {
    let mut b = vec![0, 0];
    for p in packets {
        b.extend_from_slice(&((p.len() + 6) as u16).to_be_bytes());
        b.extend_from_slice(&[0x08, 0, 0, 0]);
        b.extend_from_slice(p);
    }
    let end = b.len() as u16;
    b[..2].copy_from_slice(&end.to_be_bytes());
    if trailer {
        b.extend_from_slice(&[0, 0]);
    }
    b
}

#[derive(Default)]
struct Host {
    sent: Mutex<Vec<Vec<u8>>>,
    rooms: AtomicUsize,
}

struct Tap(Arc<Host>);

impl Network for Tap {
    fn send(&self, packet: &[u8]) {
        self.0.sent.lock().unwrap().push(packet.to_vec());
    }

    fn room(&self) {
        self.0.rooms.fetch_add(1, Ordering::Relaxed);
    }
}

/// An interface with the pair 500/501, a host that keeps what is sent,
/// and storage for the programs.
struct Bench {
    interface: Arc<Interface>,
    signals: Arc<AtomicUsize>,
    host: Arc<Host>,
    reports: Arc<Mutex<Vec<(u16, String)>>>,
    mem: MainStorage,
}

impl Bench {
    fn new() -> Self {
        let signals = Arc::new(AtomicUsize::new(0));
        let s = Arc::clone(&signals);
        let reports = Arc::new(Mutex::new(Vec::new()));
        let r = Arc::clone(&reports);
        let interface = Interface::new(
            Arc::new(move || {
                s.fetch_add(1, Ordering::Relaxed);
            }),
            Some(Arc::new(move |d, why| r.lock().unwrap().push((d, why)))),
        );
        let host = Arc::new(Host::default());
        interface.connect(Box::new(Tap(Arc::clone(&host))));
        Self {
            interface,
            signals,
            host,
            reports,
            mem: MainStorage::new(256 * 1024),
        }
    }

    fn pair(&self) -> (Ctci, Ctci) {
        (self.interface.device(0x500), self.interface.device(0x501))
    }

    fn put(&self, at: u32, data: &[u8]) {
        self.mem.write(u64::from(at), data).unwrap();
    }

    fn get(&self, at: u32, n: usize) -> Vec<u8> {
        let mut b = vec![0; n];
        self.mem.read(u64::from(at), &mut b).unwrap();
        b
    }

    /// Starts the CCWs at X'100' (command, data address, flags, count).
    fn start(&self, d: &mut Ctci, ccws: &[(u8, u32, u8, u16)]) -> Start {
        for (i, &(c, a, f, n)) in ccws.iter().enumerate() {
            let [_, a1, a2, a3] = a.to_be_bytes();
            let [n0, n1] = n.to_be_bytes();
            self.put(0x100 + 8 * i as u32, &[c, a1, a2, a3, f, 0, n0, n1]);
        }
        start(&self.mem, 0x100, d)
    }

    /// One CCW with `data` at X'2000'.
    fn one(&self, d: &mut Ctci, command: u8, flags: u8, count: u16, data: &[u8]) -> Start {
        self.put(DATA, data);
        self.start(d, &[(command, DATA, flags, count)])
    }

    fn deliver(&self, p: Vec<u8>) {
        self.interface.deliver(p).expect("room in the block");
    }

    fn sent(&self) -> Vec<Vec<u8>> {
        std::mem::take(&mut *self.host.sent.lock().unwrap())
    }

    fn reports(&self) -> usize {
        std::mem::take(&mut *self.reports.lock().unwrap()).len()
    }
}

fn ended(s: Start) -> Completion {
    match s {
        Start::Completed(c) => c,
        other => panic!("{other:?}"),
    }
}

fn waits(s: Start) -> Waiting {
    match s {
        Start::Waiting(w) => w,
        other => panic!("{other:?}"),
    }
}

/// The program that waits goes on, its device no longer waiting.
fn goes_on(b: &Bench, w: Waiting, d: &mut Ctci) -> Completion {
    assert!(!d.waiting(), "the device still waits");
    ended(resume(&b.mem, w, d))
}

#[test]
fn sense_id_on_both_addresses() {
    let b = Bench::new();
    let (mut x, mut y) = b.pair();
    for d in [&mut x, &mut y] {
        b.put(DATA, &[0; 16]);
        let c = ended(b.start(d, &[(0xE4, DATA, SLI, 16)]));
        assert_eq!((c.unit, c.channel, c.count), (END, 0, 9));
        assert_eq!(
            b.get(DATA, 8),
            [0xFF, 0x30, 0x88, 0x08, 0x30, 0x88, 0x01, 0]
        );
    }
}

#[test]
fn every_code_ending_in_01_writes_on_both_addresses() {
    let b = Bench::new();
    let (mut x, mut y) = b.pair();
    let w = block(&[packet(40, 0xAA)], true);
    for code in [0x01, 0x05, 0x09, 0x0D, 0x81] {
        for d in [&mut x, &mut y] {
            let c = ended(b.one(d, code, 0, w.len() as u16, &w));
            assert_eq!((c.unit, c.channel, c.count), (END, 0, 0), "{code:02X}");
            assert_eq!(b.sent(), [packet(40, 0xAA)], "{code:02X}");
        }
    }
}

#[test]
fn every_code_ending_in_10_and_read_backward_waits_as_a_read() {
    let b = Bench::new();
    let (mut x, mut y) = b.pair();
    for code in [0x02, 0x06, 0x0A, 0x0E, 0x0C] {
        for d in [&mut x, &mut y] {
            let w = waits(b.one(d, code, SLI, 64, &[]));
            assert!(d.waiting(), "{code:02X}");
            let c = halt(w, d);
            assert_eq!((c.unit, c.channel, c.count), (END, 0, 64), "{code:02X}");
        }
    }
}

#[test]
fn control_codes_take_their_count_and_no_op_nothing() {
    let b = Bench::new();
    let (mut x, mut y) = b.pair();
    let w = block(&[packet(40, 0xAA)], true);
    for d in [&mut x, &mut y] {
        assert_eq!(
            b.one(d, 0x03, SLI, 64, &w),
            Start::Immediate {
                unit: END,
                channel: 0,
                deferred: None
            }
        );
        for code in [
            0x07, 0x0B, 0x0F, 0x13, 0x17, 0x1B, 0x23, 0x27, 0x2B, 0x43, 0x83, 0xC3, 0xFF,
        ] {
            for flags in [0, SLI] {
                let c = ended(b.one(d, code, flags, 64, &w));
                assert_eq!((c.unit, c.channel, c.count), (END, 0, 0), "{code:02X}");
            }
        }
        // The whole count, also beyond what is taken at once.
        let c = ended(b.one(d, 0x07, 0, 1000, &w));
        assert_eq!((c.unit, c.channel, c.count), (END, 0, 0));
    }
    assert!(b.sent().is_empty());
}

#[test]
fn sense_gives_nothing_and_other_sense_codes_unit_check() {
    let b = Bench::new();
    let (mut x, mut y) = b.pair();
    for d in [&mut x, &mut y] {
        for code in [0x04, 0x14, 0x34] {
            for (flags, length) in [(SLI, 0), (0, IL)] {
                let c = ended(b.one(d, code, flags, 16, &[0xAA; 16]));
                assert_eq!(
                    (c.unit, c.channel, c.count),
                    (END, length, 16),
                    "{code:02X}"
                );
                assert_eq!(b.get(DATA, 16), [0xAA; 16]);
            }
        }
        for code in [0x24, 0x44, 0x64] {
            for flags in [0, SLI] {
                let c = ended(b.one(d, code, flags, 16, &[0xAA; 16]));
                assert_eq!(
                    (c.unit, c.channel, c.count),
                    (END | unit::UNIT_CHECK, 0, 0),
                    "{code:02X}"
                );
                assert_eq!(b.get(DATA, 16), [0xAA; 16]);
            }
        }
    }
    // Also right after a Write ended with unit check ([REC]).
    let c = ended(b.one(&mut y, 0x01, 0, 1, &[0]));
    assert_eq!(c.unit, END | unit::UNIT_CHECK);
    let c = ended(b.one(&mut y, 0x04, 0, 8, &[0xAA; 8]));
    assert_eq!((c.unit, c.channel, c.count), (END, IL, 8));
    assert_eq!(b.get(DATA, 8), [0xAA; 8]);
}

#[test]
fn a_packet_completes_the_waiting_read_as_hercules_gave_it() {
    let b = Bench::new();
    let (mut x, _) = b.pair();
    let w = waits(b.one(&mut x, 0x02, SLI, 0x5000, &[]));
    assert!(x.waiting());
    assert_eq!(b.signals.load(Ordering::Relaxed), 0);
    let recorded = hex(HELLO);
    b.deliver(recorded[8..].to_vec());
    assert_eq!(b.signals.load(Ordering::Relaxed), 1);
    let c = goes_on(&b, w, &mut x);
    assert_eq!((c.unit, c.channel, c.count), (END, 0, 0x5000 - 41));
    assert_eq!(b.get(DATA, 41), recorded);
    assert_eq!(b.interface.queued(), 2);
}

#[test]
fn a_packet_queued_before_the_read_and_one_read_takes_all() {
    let b = Bench::new();
    let (mut x, _) = b.pair();
    // Nothing waits: no signal.
    let ps = [packet(68, 0x30), packet(108, 0x31), packet(148, 0x32)];
    for p in &ps {
        b.deliver(p.clone());
    }
    assert_eq!(b.signals.load(Ordering::Relaxed), 0);
    assert_eq!(b.interface.queued(), 2 + 74 + 114 + 154);
    let c = ended(b.one(&mut x, 0x02, SLI, 0x5000, &[]));
    assert_eq!((c.unit, c.channel, c.count), (END, 0, 0x5000 - 344));
    let want = block(&ps, false);
    assert_eq!(&want[..2], [0x01, 0x58]);
    assert_eq!(b.get(DATA, 344), want);
    // Then the next Read waits.
    let w = waits(b.one(&mut x, 0x02, SLI, 0x5000, &[]));
    halt(w, &mut x);
}

#[test]
fn the_block_holds_20478_bytes_whatever_the_count() {
    let b = Bench::new();
    let (mut x, _) = b.pair();
    // 2 + 20 segments of 1006 bytes = 20122; one of 356 more is 20478.
    for _ in 0..20 {
        b.deliver(packet(1000, 0x4C));
    }
    b.deliver(packet(350, 0x4D));
    assert_eq!(b.interface.queued(), BLOCK_LIMIT);
    assert_eq!(b.interface.deliver(packet(20, 0)), Err(packet(20, 0)));
    let c = ended(b.one(&mut x, 0x02, SLI, 0xFFFF, &[]));
    assert_eq!(c.count, 0xFFFF - 20478);
    assert_eq!(b.host.rooms.load(Ordering::Relaxed), 1);
    // One of 358 more would be 20480: it waits for the next block, and the
    // network is told when there is room.
    for _ in 0..20 {
        b.deliver(packet(1000, 0x4C));
    }
    assert_eq!(
        b.interface.deliver(packet(352, 0x4D)),
        Err(packet(352, 0x4D))
    );
    let c = ended(b.one(&mut x, 0x02, SLI, 0x5000, &[]));
    assert_eq!(c.count, 0x5000 - 20122);
    assert_eq!(b.host.rooms.load(Ordering::Relaxed), 2);
    b.deliver(packet(352, 0x4D));
    let c = ended(b.one(&mut x, 0x02, SLI, 0x5000, &[]));
    assert_eq!(c.count, 0x5000 - 360);
    // No refusal before this Read: the network is not told again.
    assert_eq!(b.host.rooms.load(Ordering::Relaxed), 2);
}

#[test]
fn a_packet_that_never_fits_is_dropped_and_a_long_one_is_whole() {
    let b = Bench::new();
    let (mut x, _) = b.pair();
    assert_eq!(b.interface.deliver(packet(MAX_PACKET + 1, 0)), Ok(()));
    assert_eq!(b.interface.queued(), 2);
    // Hercules cuts packets over 2048 bytes; Ferrite does not.
    b.deliver(packet(4000, 0x4A));
    b.deliver(packet(MAX_PACKET - 4006, 0x4B));
    assert_eq!(b.interface.queued(), BLOCK_LIMIT);
    let c = ended(b.one(&mut x, 0x02, SLI, 0x5000, &[]));
    assert_eq!(c.count, 0x5000 - BLOCK_LIMIT as u16);
    assert_eq!(
        b.get(DATA + 2, 4006),
        block(&[packet(4000, 0x4A)], false)[2..]
    );
}

#[test]
fn a_short_read_takes_the_first_bytes_and_the_rest_is_lost() {
    for (flags, length) in [(SLI, 0), (0, IL)] {
        let b = Bench::new();
        let (mut x, _) = b.pair();
        let ps = [packet(88, 0x41), packet(88, 0x42), packet(88, 0x43)];
        for p in &ps {
            b.deliver(p.clone());
        }
        b.put(DATA + 100, &[0xEE; 4]);
        let c = ended(b.one(&mut x, 0x02, flags, 100, &[]));
        assert_eq!((c.unit, c.channel, c.count), (END, length, 0));
        let whole = block(&ps, false);
        assert_eq!(b.get(DATA, 100), whole[..100]);
        assert_eq!(b.get(DATA + 100, 4), [0xEE; 4]);
        // hwOffset gives the whole block's length.
        assert_eq!(&whole[..2], [0x01, 0x1C]);
        assert_eq!(b.interface.queued(), 2);
        let w = waits(b.one(&mut x, 0x02, SLI, 0x5000, &[]));
        halt(w, &mut x);
    }
}

#[test]
fn a_read_takes_exactly_the_block_without_incorrect_length() {
    let b = Bench::new();
    let (mut x, _) = b.pair();
    b.deliver(packet(128, 0x50));
    let c = ended(b.one(&mut x, 0x02, 0, 136, &[]));
    assert_eq!((c.unit, c.channel, c.count), (END, 0, 0));
    b.deliver(packet(30, 0x51));
    let c = ended(b.one(&mut x, 0x02, 0, 100, &[]));
    assert_eq!((c.unit, c.channel, c.count), (END, IL, 100 - 38));
}

#[test]
fn data_chaining_carries_the_block_on_into_the_next_ccw() {
    // Hercules begins a new Read with the second CCW.
    let b = Bench::new();
    let (mut x, _) = b.pair();
    let p = packet(30, 0x58);
    b.deliver(p.clone());
    let c = ended(b.start(&mut x, &[(0x02, DATA, CD, 10), (0x02, OTHER, SLI, 0x5000)]));
    assert_eq!((c.unit, c.channel, c.count), (END, 0, 0x5000 - 28));
    let whole = block(&[p], false);
    assert_eq!(b.get(DATA, 10), whole[..10]);
    assert_eq!(b.get(OTHER, 28), whole[10..]);
}

#[test]
fn command_chaining_a_read_to_a_read_waits_for_new_packets() {
    let b = Bench::new();
    let (mut x, _) = b.pair();
    b.deliver(packet(30, 0x59));
    b.deliver(packet(30, 0x5A));
    let w = waits(b.start(
        &mut x,
        &[(0x02, DATA, SLI | CC, 0x5000), (0x02, OTHER, SLI, 0x5000)],
    ));
    assert_eq!(b.get(DATA, 2), [0, 74]);
    b.deliver(packet(40, 0x5B));
    let c = goes_on(&b, w, &mut x);
    assert_eq!((c.unit, c.ccw_address, c.count), (END, 0x110, 0x5000 - 48));
    // A Read chained to a No-op.
    b.deliver(packet(30, 0x5C));
    let c = ended(b.start(&mut x, &[(0x02, DATA, SLI | CC, 0x5000), (0x03, 0, SLI, 1)]));
    assert_eq!((c.unit, c.ccw_address, c.count), (END, 0x110, 1));
}

#[test]
fn the_halt_ends_a_waiting_read_and_the_next_read_gets_what_comes_after() {
    for (flags, length) in [(SLI, 0), (0, IL)] {
        let b = Bench::new();
        let (mut x, _) = b.pair();
        let w = waits(b.one(&mut x, 0x02, flags, 20, &[]));
        let c = halt(w, &mut x);
        assert_eq!((c.unit, c.channel, c.count), (END, length, 20));
        assert!(!x.waiting());
        // No Read waits: no signal.
        b.deliver(packet(20, 0x60));
        assert_eq!(b.signals.load(Ordering::Relaxed), 0);
        let c = ended(b.one(&mut x, 0x02, SLI, 0x5000, &[]));
        assert_eq!(c.count, 0x5000 - 28);
    }
}

#[test]
fn a_packet_just_before_the_halt_is_not_lost() {
    // The packet has come and signalled, but the channel has not yet gone
    // on with the Read when the halt comes: the packet stays queued.
    let b = Bench::new();
    let (mut x, _) = b.pair();
    let w = waits(b.one(&mut x, 0x02, SLI, 0x5000, &[]));
    assert!(x.waiting());
    b.deliver(packet(25, 0x61));
    assert_eq!(b.signals.load(Ordering::Relaxed), 1);
    let c = halt(w, &mut x);
    assert_eq!((c.unit, c.count), (END, 0x5000));
    let c = ended(b.one(&mut x, 0x02, SLI, 0x5000, &[]));
    assert_eq!(c.count, 0x5000 - 33);
    assert_eq!(b.get(DATA + 8, 25), packet(25, 0x61));
}

#[test]
fn the_read_that_waits_first_gets_the_packet() {
    for first_even in [true, false] {
        let b = Bench::new();
        let (mut x, mut y) = b.pair();
        let (first, second) = if first_even {
            (&mut x, &mut y)
        } else {
            (&mut y, &mut x)
        };
        let w1 = waits(b.one(first, 0x02, SLI, 0x5000, &[]));
        b.put(0x180, &[0x02, 0, 0x80, 0, SLI, 0, 0x50, 0]);
        let w2 = waits(start(&b.mem, 0x180, second));
        assert!(first.waiting() && second.waiting());
        b.deliver(packet(20, 0x71));
        assert!(second.waiting());
        let c = goes_on(&b, w1, first);
        assert_eq!(c.count, 0x5000 - 28);
        assert!(second.waiting());
        b.deliver(packet(21, 0x72));
        let c = goes_on(&b, w2, second);
        assert_eq!(c.count, 0x5000 - 29);
        assert_eq!(b.get(OTHER + 8, 21), packet(21, 0x72));
    }
}

#[test]
fn a_new_read_waits_behind_one_that_waits_already() {
    // A packet that came for the first Read is not taken by a Read that
    // begins before the channel went on with the first.
    let b = Bench::new();
    let (mut x, mut y) = b.pair();
    let w1 = waits(b.one(&mut x, 0x02, SLI, 0x5000, &[]));
    b.deliver(packet(20, 0x73));
    b.put(0x180, &[0x02, 0, 0x80, 0, SLI, 0, 0x50, 0]);
    let w2 = waits(start(&b.mem, 0x180, &mut y));
    assert!(y.waiting());
    let c = goes_on(&b, w1, &mut x);
    assert_eq!(c.count, 0x5000 - 28);
    halt(w2, &mut y);
}

#[test]
fn a_reset_ends_a_waiting_read_and_keeps_what_is_queued() {
    let b = Bench::new();
    let (mut x, mut y) = b.pair();
    let _ = waits(b.one(&mut y, 0x02, SLI, 0x5000, &[]));
    x.reset();
    y.reset();
    assert!(!y.waiting());
    // No Read waits any more: the packet signals nothing.
    b.deliver(packet(24, 0x62));
    assert_eq!(b.signals.load(Ordering::Relaxed), 0);
    // A reset keeps what is queued.
    x.reset();
    y.reset();
    let c = ended(b.one(&mut x, 0x02, SLI, 0x5000, &[]));
    assert_eq!(c.count, 0x5000 - 32);
    assert_eq!(b.get(DATA + 8, 24), packet(24, 0x62));
}

#[test]
fn a_write_sends_each_packet_of_the_block() {
    let b = Bench::new();
    let (_, mut y) = b.pair();
    let ps = [packet(36, 0x91), packet(37, 0x92)];
    for trailer in [true, false] {
        let w = block(&ps, trailer);
        let c = ended(b.one(&mut y, 0x01, 0, w.len() as u16, &w));
        assert_eq!((c.unit, c.channel, c.count), (END, 0, 0));
        assert_eq!(b.sent(), ps);
    }
    // A count beyond the block is taken, without incorrect length.
    let w = block(&ps[..1], true);
    let c = ended(b.one(&mut y, 0x01, 0, w.len() as u16 + 16, &w));
    assert_eq!((c.unit, c.channel, c.count), (END, 0, 0));
    assert_eq!(b.sent(), ps[..1]);
    // hwType and the reserved halfword are not looked at.
    let mut w = block(&ps[..1], true);
    w[4..8].copy_from_slice(&[0x86, 0xDD, 0x60, 0x01]);
    let c = ended(b.one(&mut y, 0x01, 0, w.len() as u16, &w));
    assert_eq!(c.unit, END);
    assert_eq!(b.sent(), ps[..1]);
    assert_eq!(b.reports(), 0);
}

#[test]
fn chained_writes() {
    let b = Bench::new();
    let (_, mut y) = b.pair();
    let w1 = block(&[packet(30, 0xA1)], true);
    let w2 = block(&[packet(31, 0xA2)], true);
    b.put(DATA, &w1);
    b.put(OTHER, &w2);
    let c = ended(b.start(
        &mut y,
        &[
            (0x01, DATA, CC, w1.len() as u16),
            (0x01, OTHER, 0, w2.len() as u16),
        ],
    ));
    assert_eq!((c.unit, c.count), (END, 0));
    assert_eq!(b.sent(), [packet(30, 0xA1), packet(31, 0xA2)]);
    // Data chaining: the block in two pieces.
    b.put(DATA, &w1[..10]);
    b.put(OTHER, &w1[10..]);
    let c = ended(b.start(
        &mut y,
        &[(0x01, DATA, CD, 10), (0x01, OTHER, 0, w1.len() as u16 - 10)],
    ));
    assert_eq!((c.unit, c.channel, c.count), (END, 0, 0));
    assert_eq!(b.sent(), [packet(30, 0xA1)]);
}

#[test]
fn empty_blocks_end_normally() {
    let b = Bench::new();
    let (_, mut y) = b.pair();
    for (data, count) in [
        (&[0u8, 2][..], 2),
        (&[0, 0], 2),
        (&[0, 0, 0, 0], 4),
        (&[0, 1], 2),
    ] {
        let c = ended(b.one(&mut y, 0x01, 0, count, data));
        assert_eq!((c.unit, c.channel, c.count), (END, 0, 0), "{data:02X?}");
    }
    assert!(b.sent().is_empty());
    assert_eq!(b.reports(), 0);
}

#[test]
fn a_block_not_valid_ends_with_unit_check() {
    let b = Bench::new();
    let (_, mut y) = b.pair();
    let p = packet(40, 0xB1);
    let w = block(std::slice::from_ref(&p), true);
    let uc = END | unit::UNIT_CHECK;
    // The count ends before hwOffset, with or without SLI, also by one
    // byte.
    for (flags, short) in [(0, 10), (SLI, 10), (0, 3)] {
        let c = ended(b.one(&mut y, 0x01, flags, w.len() as u16 - short, &w));
        assert_eq!((c.unit, c.channel, c.count), (uc, 0, 0));
        assert!(b.sent().is_empty());
    }
    // A segment shorter than its header.
    let mut bad = w.clone();
    bad[2..4].copy_from_slice(&[0, 4]);
    assert_eq!(
        ended(b.one(&mut y, 0x01, 0, bad.len() as u16, &bad)).unit,
        uc
    );
    // A segment past hwOffset.
    let mut bad = w.clone();
    bad[2..4].copy_from_slice(&((p.len() + 6 + 40) as u16).to_be_bytes());
    assert_eq!(
        ended(b.one(&mut y, 0x01, 0, bad.len() as u16, &bad)).unit,
        uc
    );
    assert!(b.sent().is_empty());
    // hwOffset 100 bytes past the block: the packet goes, then the
    // trailer is a segment of length 0.
    let mut bad = w.clone();
    bad[..2].copy_from_slice(&((w.len() + 100) as u16).to_be_bytes());
    let c = ended(b.one(&mut y, 0x01, 0, bad.len() as u16, &bad));
    assert_eq!((c.unit, c.count), (uc, 0));
    assert_eq!(b.sent(), std::slice::from_ref(&p));
    // ... and without the trailer, the count ends before the next segment.
    let c = ended(b.one(&mut y, 0x01, 0, bad.len() as u16 - 2, &bad));
    assert_eq!(c.unit, uc);
    assert_eq!(b.sent(), std::slice::from_ref(&p));
    // A count of 1.
    let c = ended(b.one(&mut y, 0x01, SLI, 1, &[0]));
    assert_eq!((c.unit, c.channel, c.count), (uc, 0, 0));
    // A segment past hwOffset, within the count.
    let mut bad = w.clone();
    bad[2..4].copy_from_slice(&((p.len() + 6 + 4) as u16).to_be_bytes());
    bad.extend_from_slice(&[0; 16]);
    assert_eq!(
        ended(b.one(&mut y, 0x01, 0, bad.len() as u16, &bad)).unit,
        uc
    );
    // hwOffset 4 bytes short of the segment's end.
    let mut bad = w.clone();
    bad[..2].copy_from_slice(&((w.len() - 6) as u16).to_be_bytes());
    assert_eq!(
        ended(b.one(&mut y, 0x01, 0, bad.len() as u16, &bad)).unit,
        uc
    );
    // A segment header that does not fit before hwOffset.
    for bad in [[0, 3, 0, 0], [0, 4, 0, 0], [0, 4, 0, 6]] {
        assert_eq!(
            ended(b.one(&mut y, 0x01, 0, 4, &bad)).unit,
            uc,
            "{bad:02X?}"
        );
    }
    // A segment without a packet: Hercules' write of it to the tun fails.
    let c = ended(b.one(&mut y, 0x01, 0, 8, &[0, 8, 0, 6, 8, 0, 0, 0]));
    assert_eq!(c.unit, uc);
    assert!(b.sent().is_empty());
    // Each is told to the operator, with the device number.
    let reports = std::mem::take(&mut *b.reports.lock().unwrap());
    assert_eq!(reports.len(), 14);
    assert!(reports[11].1.contains("does not fit"), "{reports:?}");
    assert!(reports.iter().all(|(d, _)| *d == 0x501));
    assert!(
        reports[3].1.contains("segment length 4 at offset 2"),
        "{reports:?}"
    );
}

#[test]
fn without_a_network_packets_are_dropped() {
    let interface = Interface::new(Arc::new(|| {}), None);
    let mut y = interface.device(0x501);
    let mem = MainStorage::new(64 * 1024);
    let w = block(&[packet(20, 0xC1)], true);
    mem.write(u64::from(DATA), &w).unwrap();
    let [n0, n1] = (w.len() as u16).to_be_bytes();
    mem.write(0x100, &[0x01, 0, 0x20, 0, 0, 0, n0, n1]).unwrap();
    let c = ended(start(&mem, 0x100, &mut y));
    assert_eq!((c.unit, c.count), (END, 0));
    // And a bad block without a report.
    mem.write(0x100, &[0x01, 0, 0x20, 0, SLI, 0, 0, 1]).unwrap();
    assert_eq!(
        ended(start(&mem, 0x100, &mut y)).unit,
        END | unit::UNIT_CHECK
    );
}

/// A transfer that moves nothing, for calling the device directly.
struct Nothing;

impl DataTransfer for Nothing {
    fn fetch(&mut self, _: &mut [u8]) -> usize {
        0
    }

    fn store(&mut self, _: &[u8]) -> usize {
        0
    }
}

#[test]
fn a_read_accepted_waits_even_if_a_packet_came_meanwhile() {
    // The channel's first question after the Read is answered with "waits";
    // the packet's signal makes it ask again.
    let b = Bench::new();
    let (mut x, _) = b.pair();
    assert_eq!(x.execute(0x02, &mut Nothing), 0);
    b.deliver(packet(20, 0x74));
    assert_eq!(b.signals.load(Ordering::Relaxed), 1);
    assert!(x.waiting());
    assert!(!x.waiting());
}
