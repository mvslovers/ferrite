//! The device against the recording of Hercules' CTCT, through the
//! CCW engine.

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

/// A block as the program writes it: hwOffset, a segment per payload of
/// the type `kind`, and the X'0000' after them if `trailer`.
fn block(payloads: &[&[u8]], kind: [u8; 2], trailer: bool) -> Vec<u8> {
    let mut b = vec![0, 0];
    for p in payloads {
        b.extend_from_slice(&((p.len() + 6) as u16).to_be_bytes());
        b.extend_from_slice(&kind);
        b.extend_from_slice(&[0, 0]);
        b.extend_from_slice(p);
    }
    let end = b.len() as u16;
    b[..2].copy_from_slice(&end.to_be_bytes());
    if trailer {
        b.extend_from_slice(&[0, 0]);
    }
    b
}

fn ip(payloads: &[&[u8]]) -> Vec<u8> {
    block(payloads, IP_TYPE, true)
}

/// The block a Read gives for `data`, as Hercules gave it ([REC]).
fn read_block(data: &[u8]) -> Vec<u8> {
    let n = data.len();
    let mut b = Vec::new();
    b.extend_from_slice(&((n + 8) as u16).to_be_bytes());
    b.extend_from_slice(&((n + 6) as u16).to_be_bytes());
    b.extend_from_slice(&[0x08, 0, 0, 0]);
    b.extend_from_slice(data);
    b.extend_from_slice(&[0, 0]);
    b
}

/// One address's connection: what it was sent, the rooms.
#[derive(Default)]
struct Peer {
    sent: Mutex<Vec<u8>>,
    rooms: AtomicUsize,
}

struct Tap(Arc<Peer>);

impl Link for Tap {
    fn send(&self, bytes: &[u8]) -> bool {
        self.0.sent.lock().unwrap().extend_from_slice(bytes);
        true
    }

    fn room(&self) {
        self.0.rooms.fetch_add(1, Ordering::Relaxed);
    }
}

/// A pair 610/611 of `bufsize`, each address with a peer, and storage for
/// the programs.
struct Bench {
    pair: Arc<Pair>,
    signals: Arc<AtomicUsize>,
    peers: [Arc<Peer>; 2],
    reports: Arc<Mutex<Vec<(u16, String)>>>,
    mem: MainStorage,
}

impl Bench {
    fn new(bufsize: usize) -> Self {
        let b = Self::unconnected(bufsize);
        for odd in [false, true] {
            b.pair
                .connect(odd, Box::new(Tap(Arc::clone(&b.peers[usize::from(odd)]))));
            b.pair.up(odd);
        }
        b
    }

    /// Without links.
    fn unconnected(bufsize: usize) -> Self {
        let signals = Arc::new(AtomicUsize::new(0));
        let s = Arc::clone(&signals);
        let reports = Arc::new(Mutex::new(Vec::new()));
        let r = Arc::clone(&reports);
        let pair = Pair::new(
            [bufsize; 2],
            Arc::new(move || {
                s.fetch_add(1, Ordering::Relaxed);
            }),
            Some(Arc::new(move |d, why| r.lock().unwrap().push((d, why)))),
        );
        Self {
            pair,
            signals,
            peers: [Arc::default(), Arc::default()],
            reports,
            mem: MainStorage::new(256 * 1024),
        }
    }

    fn devices(&self) -> (Ctct, Ctct) {
        (self.pair.device(0x610), self.pair.device(0x611))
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
    fn start(&self, d: &mut Ctct, ccws: &[(u8, u32, u8, u16)]) -> Start {
        for (i, &(c, a, f, n)) in ccws.iter().enumerate() {
            let [_, a1, a2, a3] = a.to_be_bytes();
            let [n0, n1] = n.to_be_bytes();
            self.put(0x100 + 8 * i as u32, &[c, a1, a2, a3, f, 0, n0, n1]);
        }
        start(&self.mem, 0x100, d)
    }

    /// One CCW with `data` at X'2000'.
    fn one(&self, d: &mut Ctct, command: u8, flags: u8, count: u16, data: &[u8]) -> Start {
        self.put(DATA, data);
        self.start(d, &[(command, DATA, flags, count)])
    }

    /// A Write of `data` with its length as the count.
    fn write(&self, d: &mut Ctct, data: &[u8]) -> Completion {
        ended(self.one(d, 0x01, 0, data.len() as u16, data))
    }

    fn deliver(&self, bytes: &[u8]) {
        assert_eq!(self.pair.deliver(false, bytes), bytes.len());
    }

    fn sent(&self, odd: bool) -> Vec<u8> {
        std::mem::take(&mut *self.peers[usize::from(odd)].sent.lock().unwrap())
    }

    fn reports(&self) -> usize {
        std::mem::take(&mut *self.reports.lock().unwrap()).len()
    }

    fn signals(&self) -> usize {
        self.signals.load(Ordering::Relaxed)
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
fn goes_on(b: &Bench, w: Waiting, d: &mut Ctct) -> Completion {
    assert!(!d.waiting(), "the device still waits");
    ended(resume(&b.mem, w, d))
}

#[test]
fn sense_id_on_both_addresses() {
    let b = Bench::new(1024);
    let (mut x, mut y) = b.devices();
    for d in [&mut x, &mut y] {
        b.put(DATA, &[0; 64]);
        let c = ended(b.start(d, &[(0xE4, DATA, SLI, 64)]));
        assert_eq!((c.unit, c.channel, c.count), (END, 0, 57));
        assert_eq!(
            b.get(DATA, 8),
            [0xFF, 0x30, 0x88, 0x08, 0x30, 0x88, 0x01, 0]
        );
    }
}

#[test]
fn a_write_sends_the_payloads_back_to_back() {
    let b = Bench::new(1024);
    let (mut x, mut y) = b.devices();
    for code in [0x01, 0x05, 0x09, 0x0D] {
        for (odd, d) in [(false, &mut x), (true, &mut y)] {
            let w = ip(&[b"ONE", b"TWO"]);
            let c = ended(b.one(d, code, 0, w.len() as u16, &w));
            assert_eq!((c.unit, c.channel, c.count), (END, 0, 0), "{code:02X}");
            assert_eq!(b.sent(odd), b"ONETWO", "{code:02X}");
            assert!(b.sent(!odd).is_empty());
        }
    }
}

#[test]
fn write_blocks_as_recorded() {
    let b = Bench::new(1024);
    let (_, mut y) = b.devices();
    // Type and reserved halfword not looked at.
    let mut w = block(&[b"TYPE"], [0x86, 0xDD], true);
    w[6..8].copy_from_slice(&[0x12, 0x34]);
    assert_eq!(b.write(&mut y, &w).unit, END);
    assert_eq!(b.sent(true), b"TYPE");
    // Without the trailer; a count 16 longer.
    assert_eq!(
        b.write(&mut y, &block(&[b"NOEND"], IP_TYPE, false)).unit,
        END
    );
    assert_eq!(b.sent(true), b"NOEND");
    let w = ip(&[b"LONGER"]);
    let c = ended(b.one(&mut y, 0x01, 0, w.len() as u16 + 16, &w));
    assert_eq!((c.unit, c.channel, c.count), (END, 0, 0));
    assert_eq!(b.sent(true), b"LONGER");
    // A segment of 6 bytes, hwOffset 0 with count 2: nothing sent.
    assert_eq!(b.write(&mut y, &ip(&[b""])).unit, END);
    assert_eq!(b.write(&mut y, &[0, 0]).unit, END);
    assert!(b.sent(true).is_empty());
    // A payload longer than bufsize goes whole.
    let long = vec![0x5A; 2000];
    assert_eq!(b.write(&mut y, &ip(&[&long])).unit, END);
    assert_eq!(b.sent(true), long);
    assert_eq!(b.reports(), 0);
}

#[test]
fn a_block_not_valid_ends_with_unit_check() {
    let b = Bench::new(1024);
    let (_, mut y) = b.devices();
    let cut = ip(&[b"CUT"]);
    let uc = END | unit::UNIT_CHECK;
    for flags in [0, SLI] {
        // A count less than hwOffset.
        let c = ended(b.one(&mut y, 0x01, flags, 6, &cut));
        assert_eq!((c.unit, c.channel, c.count), (uc, 0, 0));
    }
    // A segment length of 4; a segment past hwOffset; count 1.
    let c = b.write(&mut y, b"\x00\x0c\x00\x04\x08\x00\x00\x00ABCD\x00\x00");
    assert_eq!(c.unit, uc);
    let c = b.write(&mut y, b"\x00\x0c\x00\x20\x08\x00\x00\x00ABCD\x00\x00");
    assert_eq!(c.unit, uc);
    let c = ended(b.one(&mut y, 0x01, SLI, 1, &[0]));
    assert_eq!((c.unit, c.channel, c.count), (uc, 0, 0));
    assert!(b.sent(true).is_empty());
    assert_eq!(b.reports(), 5);
    // A good block after a bad one is sent.
    assert_eq!(b.write(&mut y, &ip(&[b"AFTER BAD"])).unit, END);
    assert_eq!(b.sent(true), b"AFTER BAD");
    // The payloads before the segment that is not valid have gone.
    let mut w = ip(&[b"FIRST"]);
    w.truncate(w.len() - 2);
    w.extend_from_slice(&[0, 4, 8, 0, 0, 0]);
    let end = w.len() as u16;
    w[..2].copy_from_slice(&end.to_be_bytes());
    assert_eq!(b.write(&mut y, &w).unit, uc);
    assert_eq!(b.sent(true), b"FIRST");
    assert_eq!(b.reports(), 1);
}

#[test]
fn before_the_first_connection() {
    // A Write ends with unit check ([REC]); nothing to send: normal.
    let b = Bench::unconnected(1024);
    let (mut x, mut y) = b.devices();
    let w = ip(&[b"ABCDEFGHIJ"]);
    assert_eq!(b.write(&mut y, &w).unit, END | unit::UNIT_CHECK);
    assert_eq!(b.write(&mut y, &ip(&[b""])).unit, END);
    assert_eq!(b.reports(), 0);
    // A Read waits.
    let w = waits(b.one(&mut x, 0x02, SLI, 1034, &[]));
    assert!(x.waiting());
    halt(w, &mut x);
}

#[test]
fn a_close_by_the_partner() {
    let b = Bench::new(1024);
    let (mut x, mut y) = b.devices();
    b.deliver(&[0x41; 100]);
    // The Read that waits ends at once with the empty block ([REC]):
    // 10 bytes, incorrect length without SLI.
    b.put(OTHER, &[0xAA; 16]);
    let w = waits(b.start(&mut x, &[(0x02, OTHER, 0, 1034)]));
    b.pair.lost(false, false);
    assert_eq!(b.signals(), 1);
    let c = goes_on(&b, w, &mut x);
    assert_eq!((c.unit, c.channel, c.count), (END, IL, 1024));
    assert_eq!(b.get(OTHER, 12), [&EMPTY_BLOCK[..], &[0xAA; 2]].concat());
    // And every Read after it, at once; the stream was dropped.
    assert_eq!(b.pair.buffered(false), 0);
    for _ in 0..2 {
        let c = ended(b.one(&mut x, 0x02, SLI, 2000, &[]));
        assert_eq!((c.unit, c.channel, c.count), (END, 0, 1990));
        assert_eq!(b.get(DATA, 10), EMPTY_BLOCK);
    }
    // The first Write ends normally, its data lost; later ones with unit
    // check ([REC]).
    b.pair.lost(true, false);
    let w = ip(&[b"GONE"]);
    assert_eq!(b.write(&mut y, &w).unit, END);
    assert_eq!(b.write(&mut y, &w).unit, END | unit::UNIT_CHECK);
    assert_eq!(b.write(&mut y, &w).unit, END | unit::UNIT_CHECK);
    assert!(b.sent(true).is_empty());
    // A new connection: Reads wait again, Writes go out.
    b.pair.up(false);
    b.pair.up(true);
    let w2 = waits(b.one(&mut x, 0x02, 0, 1034, &[]));
    b.deliver(&[0x42; 1024]);
    let c = goes_on(&b, w2, &mut x);
    assert_eq!((c.unit, c.count), (END, 0));
    assert_eq!(b.write(&mut y, &w).unit, END);
    assert_eq!(b.sent(true), b"GONE");
}

#[test]
fn a_reset_of_the_connection() {
    let b = Bench::new(1024);
    let (mut x, mut y) = b.devices();
    // The Read that waits ends with unit check, nothing transferred.
    let w = waits(b.one(&mut x, 0x02, 0, 1034, &[]));
    b.pair.lost(false, true);
    let c = goes_on(&b, w, &mut x);
    assert_eq!((c.unit, c.count), (END | unit::UNIT_CHECK, 1034));
    // Later Reads: the empty block.
    let c = ended(b.one(&mut x, 0x02, 0, 1034, &[]));
    assert_eq!((c.unit, c.count), (END, 1024));
    assert_eq!(b.get(DATA, 10), EMPTY_BLOCK);
    // Every Write: unit check.
    b.pair.lost(true, true);
    for _ in 0..2 {
        assert_eq!(b.write(&mut y, &ip(&[b"X"])).unit, END | unit::UNIT_CHECK);
    }
    assert!(b.sent(true).is_empty());
    // A loss without a Read waiting gives no signal.
    assert_eq!(b.signals(), 1);
}

#[test]
fn a_reset_without_a_read_waiting_and_one_just_before_a_new_connection() {
    let b = Bench::new(1024);
    let (mut x, _) = b.devices();
    // No Read waits: the next Read gets the empty block, no unit check.
    b.pair.lost(false, true);
    let c = ended(b.one(&mut x, 0x02, SLI, 1034, &[]));
    assert_eq!((c.unit, c.count), (END, 1024));
    // A Read waits, the connection is reset, and a new one comes before
    // the channel asks again: the Read still ends with unit check.
    b.pair.up(false);
    let w = waits(b.one(&mut x, 0x02, SLI, 1034, &[]));
    b.pair.lost(false, true);
    b.pair.up(false);
    let c = goes_on(&b, w, &mut x);
    assert_eq!(c.unit, END | unit::UNIT_CHECK);
    // Then Reads wait again.
    let w = waits(b.one(&mut x, 0x02, SLI, 1034, &[]));
    assert!(x.waiting());
    halt(w, &mut x);
}

/// The same of a close: the Read that waited has the end of the stream,
/// though a new connection, with data or lost in its turn, came before
/// the channel asked again (a side connects again by itself).
#[test]
fn a_close_just_before_a_new_connection_ends_the_read_that_waited() {
    let b = Bench::new(1024);
    let (mut x, _) = b.devices();
    let w = waits(b.one(&mut x, 0x02, SLI, 1034, &[]));
    b.pair.lost(false, false);
    b.pair.up(false);
    b.deliver(&[0x43; 1024]);
    assert!(!x.waiting());
    let c = goes_on(&b, w, &mut x);
    assert_eq!((c.unit, c.count), (END, 1024));
    assert_eq!(b.get(DATA, 10), EMPTY_BLOCK);
    // The new connection's data is the next Read's.
    let c = ended(b.one(&mut x, 0x02, 0, 1034, &[]));
    assert_eq!((c.unit, c.count), (END, 0));
    assert_eq!(b.get(DATA, 1034), read_block(&[0x43; 1024]));
    // Two losses before the channel asks: the first is the Read's.
    for (first, unit) in [(false, END), (true, END | unit::UNIT_CHECK)] {
        let w = waits(b.one(&mut x, 0x02, SLI, 1034, &[]));
        b.pair.lost(false, first);
        b.pair.up(false);
        b.pair.lost(false, !first);
        b.pair.up(false);
        assert_eq!(goes_on(&b, w, &mut x).unit, unit);
    }
    // No Read waited: the next one waits for the new connection's data.
    b.pair.lost(false, false);
    b.pair.up(false);
    let w = waits(b.one(&mut x, 0x02, SLI, 1034, &[]));
    assert!(x.waiting());
    halt(w, &mut x);
}

#[test]
fn a_read_with_one_byte_short_waits() {
    let b = Bench::new(1024);
    let (mut x, _) = b.devices();
    b.deliver(&[0x40; 1023]);
    let w = waits(b.one(&mut x, 0x02, 0, 1034, &[]));
    assert!(x.waiting());
    b.deliver(&[0x41]);
    let c = goes_on(&b, w, &mut x);
    assert_eq!((c.unit, c.count), (END, 0));
}

#[test]
fn a_read_completes_only_when_bufsize_bytes_are_there() {
    let b = Bench::new(1024);
    let (mut x, _) = b.devices();
    let w = waits(b.one(&mut x, 0x02, 0, 1034, &[]));
    assert!(x.waiting());
    b.deliver(&[0x54; 512]);
    assert_eq!(b.signals(), 0);
    assert!(x.waiting());
    b.deliver(&[0x55; 512]);
    assert_eq!(b.signals(), 1);
    let c = goes_on(&b, w, &mut x);
    assert_eq!((c.unit, c.channel, c.count), (END, 0, 0));
    let mut data = vec![0x54; 512];
    data.extend_from_slice(&[0x55; 512]);
    let want = read_block(&data);
    assert_eq!(&want[..8], [0x04, 0x08, 0x04, 0x06, 0x08, 0, 0, 0]);
    assert_eq!(b.get(DATA, 1034), want);
    assert_eq!(b.pair.buffered(false), 0);
}

#[test]
fn the_read_s_count_against_the_block_of_1034() {
    for (count, flags, length) in [(1034, 0, 0), (1033, 0, IL), (1035, 0, IL), (1035, SLI, 0)] {
        let b = Bench::new(1024);
        let (mut x, _) = b.devices();
        b.deliver(&[0x41; 1024]);
        let c = ended(b.one(&mut x, 0x02, flags, count, &[]));
        assert_eq!(
            (c.unit, c.channel, c.count),
            (END, length, count.saturating_sub(1034)),
            "{count}"
        );
        // The rest of the block is lost.
        assert_eq!(b.pair.buffered(false), 0);
    }
}

#[test]
fn data_before_the_read_is_kept_and_2048_bytes_give_two_reads() {
    let b = Bench::new(1024);
    let (mut x, _) = b.devices();
    b.deliver(&[0x47; 1024]);
    b.deliver(&[0x48; 1024]);
    assert_eq!(b.signals(), 0);
    for fill in [0x47, 0x48] {
        let c = ended(b.one(&mut x, 0x02, SLI, 2000, &[]));
        assert_eq!((c.unit, c.count), (END, 2000 - 1034));
        assert_eq!(b.get(DATA, 1034), read_block(&[fill; 1024]));
    }
    let w = waits(b.one(&mut x, 0x02, SLI, 2000, &[]));
    halt(w, &mut x);
}

#[test]
fn bufsize_512_gives_522_bytes() {
    let b = Bench::new(512);
    let (mut x, _) = b.devices();
    b.deliver(&[0x46; 512]);
    let c = ended(b.one(&mut x, 0x02, SLI, 1024, &[]));
    assert_eq!((c.unit, c.count), (END, 1024 - 522));
    assert_eq!(b.get(DATA, 522), read_block(&[0x46; 512]));
}

#[test]
fn every_read_code_and_read_backward_reads_on_both_addresses() {
    for code in [0x02, 0x06, 0x0A, 0x0E, 0x0C] {
        for odd in [false, true] {
            let b = Bench::new(16);
            let (mut x, mut y) = b.devices();
            assert_eq!(b.pair.deliver(odd, &[0x30; 16]), 16);
            let d = if odd { &mut y } else { &mut x };
            let c = ended(b.one(d, code, SLI, 64, &[]));
            assert_eq!((c.unit, c.count), (END, 64 - 26), "{code:02X}");
        }
    }
}

#[test]
fn each_address_reads_its_own_connection_s_stream() {
    let b = Bench::new(1024);
    let (mut x, mut y) = b.devices();
    assert_eq!(b.pair.deliver(true, &[0x4F; 1024]), 1024);
    assert_eq!((b.pair.buffered(false), b.pair.buffered(true)), (0, 1024));
    // The odd address's Read takes its stream; the even one's waits.
    let c = ended(b.one(&mut y, 0x02, 0, 1034, &[]));
    assert_eq!((c.unit, c.channel, c.count), (END, 0, 0));
    assert_eq!(b.get(DATA, 1034), read_block(&[0x4F; 1024]));
    let w = waits(b.one(&mut x, 0x02, 0, 1034, &[]));
    assert_eq!(b.pair.deliver(true, &[0x50; 1024]), 1024);
    assert!(x.waiting());
    assert_eq!(b.signals(), 0);
    b.deliver(&[0x51; 1024]);
    let c = goes_on(&b, w, &mut x);
    assert_eq!((c.unit, c.count), (END, 0));
    assert_eq!(b.get(DATA, 1034), read_block(&[0x51; 1024]));
    // A Read on the odd address alone waits for its data ([REC]).
    let c = ended(b.one(&mut y, 0x02, 0, 1034, &[]));
    assert_eq!(c.unit, END);
    let w = waits(b.one(&mut y, 0x02, 0, 1034, &[]));
    assert_eq!(b.pair.deliver(true, &[0x45; 1024]), 1024);
    let c = goes_on(&b, w, &mut y);
    assert_eq!((c.unit, c.count), (END, 0));
    assert_eq!(b.get(DATA, 1034), read_block(&[0x45; 1024]));
}

#[test]
fn each_address_has_its_own_bufsize() {
    let b = Bench::new(16);
    let pair = Pair::new([16, 32], Arc::new(|| {}), None);
    let (mut x, mut y) = (pair.device(0x610), pair.device(0x611));
    assert_eq!(pair.deliver(false, &[0x30; 32]), 32);
    assert_eq!(pair.deliver(true, &[0x31; 32]), 32);
    b.put(DATA, &[0; 64]);
    let c = ended(b.start(&mut x, &[(0x02, DATA, SLI, 64)]));
    assert_eq!((c.unit, c.count), (END, 64 - 26));
    let c = ended(b.start(&mut y, &[(0x02, DATA, SLI, 64)]));
    assert_eq!((c.unit, c.count), (END, 64 - 42));
    assert_eq!(b.get(DATA, 42), read_block(&[0x31; 32]));
}

#[test]
fn a_command_on_the_other_address_leaves_a_waiting_read_waiting() {
    // Hercules ends it the first time in a run only ([REC]).
    let uc = END | unit::UNIT_CHECK;
    for (code, want) in [
        (0x01, END),
        (0x02, 0),
        (0x03, END),
        (0x04, uc),
        (0x07, END),
        (0x0C, 0),
        (0x14, END),
        (0x24, uc),
        (0xE4, END),
    ] {
        for odd in [true, false] {
            let b = Bench::new(1024);
            let (mut x, mut y) = b.devices();
            let (waiter, other) = if odd {
                (&mut x, &mut y)
            } else {
                (&mut y, &mut x)
            };
            let w = waits(b.start(waiter, &[(0x02, OTHER, 0, 1034)]));
            let unit = match b.one(other, code, SLI, 14, &ip(&[b"W611"])) {
                Start::Completed(c) => c.unit,
                // The No-op (H26).
                Start::Immediate { unit, .. } => unit,
                // A Read: it waits for its own data.
                Start::Waiting(r) => {
                    assert!(other.waiting(), "{code:02X}");
                    halt(r, other);
                    0
                }
                s => panic!("{s:?}"),
            };
            assert_eq!(unit, want, "{code:02X}");
            assert!(waiter.waiting(), "{code:02X}");
            assert_eq!(b.signals(), 0, "{code:02X}");
            // Its data ends it.
            assert_eq!(b.pair.deliver(!odd, &[0x44; 1024]), 1024);
            let c = goes_on(&b, w, waiter);
            assert_eq!((c.unit, c.count), (END, 0), "{code:02X}");
        }
    }
}

#[test]
fn a_halt_on_a_waiting_read_is_refused_and_it_ends_with_status_zero() {
    for odd in [false, true] {
        let b = Bench::new(1024);
        let (mut x, mut y) = b.devices();
        let d = if odd { &mut y } else { &mut x };
        // Nothing outstanding: taken.
        assert!(!d.refuses_halt());
        let w = waits(b.one(d, 0x02, 0, 1034, &[]));
        assert!(d.waiting());
        // HDV, HIO: refused, the Read still waits.
        assert!(d.refuses_halt());
        assert!(d.refuses_halt());
        assert!(d.waiting());
        // Data: the block with status zero ([REC]).
        assert_eq!(b.pair.deliver(odd, &[0x54; 1024]), 1024);
        let c = goes_on(&b, w, d);
        assert_eq!((c.unit, c.channel, c.count), (0, 0, 0));
        assert_eq!(b.get(DATA, 1034), read_block(&[0x54; 1024]));
        // The next Read is normal again.
        assert_eq!(b.pair.deliver(odd, &[0x56; 1024]), 1024);
        let c = ended(b.one(d, 0x02, 0, 1034, &[]));
        assert_eq!(c.unit, END);
    }
}

#[test]
fn the_engine_s_halt_and_a_reset_end_the_wait_and_keep_the_stream() {
    let b = Bench::new(1024);
    let (mut x, _) = b.devices();
    let w = waits(b.one(&mut x, 0x02, SLI, 1034, &[]));
    b.deliver(&[0x57; 100]);
    let c = halt(w, &mut x);
    assert_eq!((c.unit, c.count), (END, 1034));
    assert!(!x.waiting());
    assert!(!x.refuses_halt());
    let _ = waits(b.one(&mut x, 0x02, SLI, 1034, &[]));
    x.reset();
    assert!(!x.waiting());
    assert!(!x.refuses_halt());
    assert_eq!(b.pair.buffered(false), 100);
    // A signal for data no Read waits for is not given.
    b.deliver(&[0x57; 924]);
    assert_eq!(b.signals(), 0);
    let c = ended(b.one(&mut x, 0x02, SLI, 1034, &[]));
    assert_eq!(c.unit, END);
    assert_eq!(b.get(DATA, 1034), read_block(&[0x57; 1024]));
}

#[test]
fn other_commands_as_recorded() {
    let b = Bench::new(1024);
    let (mut x, mut y) = b.devices();
    let uc = END | unit::UNIT_CHECK;
    for d in [&mut x, &mut y] {
        // No-op: nothing transferred (H26: Hercules presents it later).
        assert_eq!(
            b.one(d, 0x03, SLI, 64, &[]),
            Start::Immediate {
                unit: END,
                channel: 0,
                deferred: None
            }
        );
        for code in [0x07, 0x17, 0x1B, 0x23, 0x27, 0x2B, 0x83, 0xC3, 0xFF] {
            let c = ended(b.one(d, code, SLI, 64, &[0xAA; 64]));
            assert_eq!((c.unit, c.channel, c.count), (END, 0, 0), "{code:02X}");
        }
        for code in [0x24, 0x43, 0x44, 0x64] {
            let c = ended(b.one(d, code, SLI, 64, &[0xAA; 64]));
            assert_eq!((c.unit, c.channel, c.count), (uc, 0, 0), "{code:02X}");
            assert_eq!(b.get(DATA, 64), [0xAA; 64]);
        }
        // Sense X'14', X'34': nothing transferred.
        for code in [0x14, 0x34] {
            for (flags, length) in [(SLI, 0), (0, IL)] {
                let c = ended(b.one(d, code, flags, 64, &[0xAA; 64]));
                assert_eq!((c.unit, c.channel, c.count), (END, length, 64));
                assert_eq!(b.get(DATA, 64), [0xAA; 64]);
            }
        }
        // Sense X'04': unit check, its count taken, storage as it is.
        let c = ended(b.one(d, 0x04, SLI, 64, &[0xAA; 66]));
        assert_eq!((c.unit, c.channel, c.count), (uc, 0, 0));
        assert_eq!(b.get(DATA, 66), [0xAA; 66]);
    }
    assert!(b.sent(false).is_empty());
    assert!(b.sent(true).is_empty());
}

#[test]
fn sense_after_a_write_s_unit_check() {
    let b = Bench::new(1024);
    let (_, mut y) = b.devices();
    assert_eq!(b.write(&mut y, &[0]).unit, END | unit::UNIT_CHECK);
    let c = ended(b.one(&mut y, 0x04, SLI, 24, &[0xAA; 24]));
    assert_eq!((c.unit, c.count), (END | unit::UNIT_CHECK, 0));
    assert_eq!(b.get(DATA, 24), [0xAA; 24]);
}

#[test]
fn chaining() {
    let b = Bench::new(16);
    let (mut x, mut y) = b.devices();
    // Write command-chained to Write; a Write data-chained.
    let one = ip(&[b"ONE"]);
    let two = ip(&[b"TWF"]);
    b.put(DATA, &one);
    b.put(OTHER, &two);
    let c = ended(b.start(
        &mut y,
        &[
            (0x01, DATA, CC, one.len() as u16),
            (0x01, OTHER, 0, two.len() as u16),
        ],
    ));
    assert_eq!((c.unit, c.count), (END, 0));
    assert_eq!(b.sent(true), b"ONETWF");
    let c = ended(b.start(
        &mut y,
        &[
            (0x01, DATA, CD, 5),
            (0x01, DATA + 5, 0, one.len() as u16 - 5),
        ],
    ));
    assert_eq!((c.unit, c.count), (END, 0));
    assert_eq!(b.sent(true), b"ONE");
    // Read command-chained to a No-op.
    b.deliver(&[0x52; 16]);
    let c = ended(b.start(&mut x, &[(0x02, DATA, CC | SLI, 64), (0x03, OTHER, 0, 1)]));
    assert_eq!((c.unit, c.count), (END, 1));
    assert_eq!(b.get(DATA, 26), read_block(&[0x52; 16]));
    // A Read data-chained: the block goes on into the next CCW (N12, N13).
    b.deliver(&[0x53; 16]);
    let c = ended(b.start(&mut x, &[(0x02, DATA, CD, 10), (0x02, OTHER, SLI, 64)]));
    assert_eq!((c.unit, c.count), (END, 64 - 16));
    let want = read_block(&[0x53; 16]);
    assert_eq!(b.get(DATA, 10), want[..10]);
    assert_eq!(b.get(OTHER, 16), want[10..]);
}

#[test]
fn the_stream_holds_stream_limit_bytes_and_the_link_is_told_of_room() {
    let b = Bench::new(MAX_BUFSIZE);
    let (mut x, _) = b.devices();
    let big = vec![0x58; STREAM_LIMIT + 10];
    assert_eq!(b.pair.deliver(false, &big), STREAM_LIMIT);
    assert_eq!(b.pair.deliver(false, &big), 0);
    assert_eq!(b.peers[0].rooms.load(Ordering::Relaxed), 0);
    let c = ended(b.one(&mut x, 0x02, SLI, 0xFFFF, &[]));
    assert_eq!((c.unit, c.count), (END, 0));
    assert_eq!(b.get(DATA, 4), [0xFF, 0xFF, 0xFF, 0xFD]);
    assert_eq!(b.pair.buffered(false), STREAM_LIMIT - MAX_BUFSIZE);
    assert_eq!(b.peers[0].rooms.load(Ordering::Relaxed), 1);
    // Once.
    let _ = ended(b.one(&mut x, 0x02, SLI, 0xFFFF, &[]));
    assert_eq!(b.peers[0].rooms.load(Ordering::Relaxed), 1);
}

/// Answers the channel's questions without storage: the count as given.
struct Counted(usize);

impl DataTransfer for Counted {
    fn fetch(&mut self, _: &mut [u8]) -> usize {
        0
    }

    fn store(&mut self, _: &[u8]) -> usize {
        0
    }

    fn count(&self) -> Option<usize> {
        Some(self.0)
    }
}

#[test]
fn a_read_accepted_waits_even_if_its_data_came_meanwhile() {
    let b = Bench::new(16);
    let (mut x, _) = b.devices();
    assert_eq!(x.execute(0x02, &mut Counted(64)), 0);
    b.deliver(&[0x59; 16]);
    assert_eq!(b.signals(), 1);
    assert!(x.waiting());
    assert!(!x.waiting());
}

#[test]
#[should_panic(expected = "bufsize 0")]
fn bufsize_zero_is_not_a_pair() {
    let _ = Bench::new(0);
}
