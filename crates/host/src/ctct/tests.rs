//! The TCP side over real loopback connections.
//!
//! Unix only (D228 Q10): `reset` closes a connection with a zero linger
//! through rustix, so that the many connections between fixed ports leave
//! no TIME_WAIT behind. On Windows the tests `any_host` of ctct.rs stand
//! for them, which run on every host: a connection comes from lport, and
//! an lport in use is refused (D228 Q4 (i)).

use super::*;
use crate::free_port::free_port;
use ferrite_devices::ctct::{Ctct, Signal};
use std::net::Ipv4Addr;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::Receiver;
use std::time::Instant;

const LOCAL: IpAddr = IpAddr::V4(Ipv4Addr::LOCALHOST);

fn until(what: &str, mut done: impl FnMut() -> bool) {
    let end = Instant::now() + Duration::from_secs(10);
    while !done() {
        assert!(Instant::now() < end, "{what}");
        thread::sleep(Duration::from_millis(5));
    }
}

/// The next connection to `listener`, within 10 s; it reads with a
/// timeout, so that a test fails instead of hanging.
fn accept(listener: &TcpListener) -> (TcpStream, SocketAddr) {
    listener.set_nonblocking(true).unwrap();
    let mut got = None;
    until("a connection", || {
        got = listener.accept().ok();
        got.is_some()
    });
    let (s, from) = got.unwrap();
    s.set_nonblocking(false).unwrap();
    s.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
    (s, from)
}

/// `s`, reading with a timeout.
fn timed(s: TcpStream) -> TcpStream {
    s.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
    s
}

/// Closes with a reset, which leaves no TIME_WAIT behind.
fn reset(s: TcpStream) {
    rustix::net::sockopt::set_socket_linger(&s, Some(Duration::ZERO)).unwrap();
    drop(s);
}

/// A pair of bufsize 16 whose even address talks through `endpoint`,
/// the notes it gives.
fn even(endpoint: Endpoint) -> (Arc<Pair>, Receiver<Note>, Arc<AtomicUsize>) {
    let signals = Arc::new(AtomicUsize::new(0));
    let s = Arc::clone(&signals);
    let signal: Signal = Arc::new(move || {
        s.fetch_add(1, Ordering::Relaxed);
    });
    let pair = Pair::new([16; 2], signal, None);
    let (tx, rx) = mpsc::channel();
    start(endpoint, Arc::clone(&pair), false, move |n| {
        let _ = tx.send(n);
    });
    (pair, rx, signals)
}

fn note(rx: &Receiver<Note>) -> Note {
    rx.recv_timeout(Duration::from_secs(10)).expect("a note")
}

/// A Write of `payload` on `d` with the CCW engine's storage left out.
fn write(d: &mut Ctct, payload: &[u8]) -> u8 {
    use ferrite_ccw::{DataTransfer, Device};
    struct Block(Vec<u8>, usize);
    impl DataTransfer for Block {
        fn fetch(&mut self, buf: &mut [u8]) -> usize {
            let n = buf.len().min(self.0.len() - self.1);
            buf[..n].copy_from_slice(&self.0[self.1..self.1 + n]);
            self.1 += n;
            n
        }
        fn store(&mut self, _: &[u8]) -> usize {
            0
        }
        fn count(&self) -> Option<usize> {
            Some(self.0.len())
        }
    }
    let mut b = vec![0, 0];
    b.extend_from_slice(&((payload.len() + 6) as u16).to_be_bytes());
    b.extend_from_slice(&[8, 0, 0, 0]);
    b.extend_from_slice(payload);
    let end = b.len() as u16;
    b[..2].copy_from_slice(&end.to_be_bytes());
    d.execute(0x01, &mut Block(b, 0))
}

const END: u8 = 0x0C;
const UC: u8 = 0x0E;

#[test]
fn it_connects_from_lport_to_the_partner() {
    let partner = TcpListener::bind((LOCAL, 0)).unwrap();
    let lport = free_port();
    let endpoint = Endpoint {
        bind: LOCAL,
        lport,
        partner: partner.local_addr().unwrap(),
    };
    let (pair, rx, signals) = even(endpoint);
    let (mut peer, from) = accept(&partner);
    assert_eq!(from, SocketAddr::new(LOCAL, lport));
    assert_eq!(note(&rx), Note::Connected(endpoint.lport));
    // In: to the stream.
    peer.write_all(&[0x41; 20]).unwrap();
    until("the stream", || pair.buffered(false) == 20);
    assert_eq!(signals.load(Ordering::Relaxed), 0);
    // Out: the payload as it is.
    let mut d = pair.device(0x610);
    assert_eq!(write(&mut d, b"HELLO"), END);
    let mut got = [0u8; 5];
    peer.read_exact(&mut got).unwrap();
    assert_eq!(&got, b"HELLO");
}

#[test]
fn it_listens_when_the_partner_is_not_there_and_takes_only_the_partner() {
    let lport = free_port();
    let rport = free_port();
    let endpoint = Endpoint {
        bind: LOCAL,
        lport,
        partner: SocketAddr::new(LOCAL, rport),
    };
    let (pair, rx, _) = even(endpoint);
    assert!(matches!(note(&rx), Note::Listening(_)));
    // Before a connection, a Write ends with unit check ([REC]).
    let mut d = pair.device(0x610);
    assert_eq!(write(&mut d, b"EARLY"), UC);
    // Another port: closed.
    let mut other = None;
    until("listening", || {
        other = TcpStream::connect((LOCAL, lport)).ok();
        other.is_some()
    });
    let mut other = timed(other.unwrap());
    let from = other.local_addr().unwrap();
    assert_eq!(note(&rx), Note::Refused(from));
    assert_eq!(other.read(&mut [0u8; 4]).unwrap_or(0), 0);
    // The partner, from rport: taken.
    let mut peer = None;
    until("the partner", || {
        peer = connect_from(SocketAddr::new(LOCAL, rport), endpoint.local()).ok();
        peer.is_some()
    });
    let mut peer = timed(peer.unwrap());
    assert_eq!(note(&rx), Note::Accepted);
    peer.write_all(&[0x42; 16]).unwrap();
    until("the stream", || pair.buffered(false) == 16);
    assert_eq!(write(&mut d, b"LATE"), END);
    let mut got = [0u8; 4];
    peer.read_exact(&mut got).unwrap();
    assert_eq!(&got, b"LATE");
}

#[test]
fn after_a_reset_it_listens_again() {
    let partner = TcpListener::bind((LOCAL, 0)).unwrap();
    let rport = partner.local_addr().unwrap().port();
    let lport = free_port();
    let endpoint = Endpoint {
        bind: LOCAL,
        lport,
        partner: SocketAddr::new(LOCAL, rport),
    };
    let (pair, rx, _) = even(endpoint);
    let (peer, _) = accept(&partner);
    assert_eq!(note(&rx), Note::Connected(endpoint.lport));
    drop(partner);
    reset(peer);
    assert!(matches!(note(&rx), Note::Lost(_)));
    // Reset: the Write ends with unit check ([REC]).
    let mut d = pair.device(0x610);
    assert_eq!(write(&mut d, b"GONE"), UC);
    // The partner again, from rport to lport.
    let mut peer = None;
    until("the partner again", || {
        peer = connect_from(SocketAddr::new(LOCAL, rport), endpoint.local()).ok();
        peer.is_some()
    });
    let mut peer = timed(peer.unwrap());
    assert_eq!(note(&rx), Note::Accepted);
    assert_eq!(write(&mut d, b"BACK"), END);
    let mut got = [0u8; 4];
    peer.read_exact(&mut got).unwrap();
    assert_eq!(&got, b"BACK");
    peer.write_all(&[0x43; 16]).unwrap();
    until("the stream", || pair.buffered(false) == 16);
}

#[test]
fn a_full_stream_holds_the_partner_back_until_a_read() {
    use ferrite_ccw::Device;
    use ferrite_devices::ctct::STREAM_LIMIT;
    let partner = TcpListener::bind((LOCAL, 0)).unwrap();
    let endpoint = Endpoint {
        bind: LOCAL,
        lport: free_port(),
        partner: partner.local_addr().unwrap(),
    };
    let (pair, rx, _) = even(endpoint);
    let (mut peer, _) = accept(&partner);
    assert_eq!(note(&rx), Note::Connected(endpoint.lport));
    let total = STREAM_LIMIT + 4096;
    let w = thread::spawn(move || {
        peer.write_all(&vec![0x44; total]).unwrap();
        peer
    });
    until("full", || pair.buffered(false) == STREAM_LIMIT);
    // A Read takes 16; the rest comes in.
    struct Sink;
    impl ferrite_ccw::DataTransfer for Sink {
        fn fetch(&mut self, _: &mut [u8]) -> usize {
            0
        }
        fn store(&mut self, data: &[u8]) -> usize {
            data.len()
        }
        fn count(&self) -> Option<usize> {
            Some(26)
        }
    }
    let mut d = pair.device(0x610);
    let mut taken = 0;
    while taken + pair.buffered(false) < total {
        assert_eq!(d.execute(0x02, &mut Sink), END);
        taken += 16;
        thread::sleep(Duration::from_millis(1));
    }
    let _peer = w.join().unwrap();
    assert_eq!(taken + pair.buffered(false), total);
}

#[test]
fn the_notes_texts() {
    let at = Endpoint {
        bind: LOCAL,
        lport: 17610,
        partner: "127.0.0.1:18610".parse().unwrap(),
    };
    assert_eq!(
        Note::Connected(17610).text(&at),
        "CTCT connected to 127.0.0.1:18610 from port 17610"
    );
    assert_eq!(
        Note::Listening("Connection refused".into()).text(&at),
        "CTCT connect to 127.0.0.1:18610 from port 17610 failed (Connection refused); \
         listening on 127.0.0.1:17610 for 127.0.0.1:18610"
    );
    assert_eq!(
        Note::Refused("127.0.0.1:40000".parse().unwrap()).text(&at),
        "CTCT connection from 127.0.0.1:40000 on 127.0.0.1:17610 closed: not 127.0.0.1:18610"
    );
    assert!(!Note::Connected(17610).warning());
    assert!(!Note::Accepted.warning());
    assert!(!Note::Listening(String::new()).warning());
    assert!(Note::Lost(String::new()).warning());
    assert!(Note::NoListen(String::new()).warning());
    assert!(Note::Refused(at.partner).warning());
}

#[test]
fn the_odd_address_s_connection_goes_to_its_own_stream() {
    let partner = TcpListener::bind((LOCAL, 0)).unwrap();
    let endpoint = Endpoint {
        bind: LOCAL,
        lport: free_port(),
        partner: partner.local_addr().unwrap(),
    };
    let pair = Pair::new([16; 2], Arc::new(|| {}), None);
    let (tx, rx) = mpsc::channel();
    start(endpoint, Arc::clone(&pair), true, move |n| {
        let _ = tx.send(n);
    });
    let (mut peer, _) = accept(&partner);
    assert_eq!(note(&rx), Note::Connected(endpoint.lport));
    peer.write_all(&[0x46; 20]).unwrap();
    until("the odd stream", || pair.buffered(true) == 20);
    assert_eq!(pair.buffered(false), 0);
    let mut d = pair.device(0x611);
    assert_eq!(write(&mut d, b"ODD"), END);
    let mut got = [0u8; 3];
    peer.read_exact(&mut got).unwrap();
    assert_eq!(&got, b"ODD");
}

#[test]
fn a_close_by_the_partner_is_a_loss_too() {
    let partner = TcpListener::bind((LOCAL, 0)).unwrap();
    let endpoint = Endpoint {
        bind: LOCAL,
        lport: free_port(),
        partner: partner.local_addr().unwrap(),
    };
    let (pair, rx, _) = even(endpoint);
    let (peer, _) = accept(&partner);
    assert_eq!(note(&rx), Note::Connected(endpoint.lport));
    // Nobody to connect to again, which would end the state of the loss.
    drop(partner);
    drop(peer);
    assert_eq!(note(&rx), Note::Lost("closed by the partner".into()));
    // Closed: the first Write ends normally, later ones with unit check
    // ([REC]).
    let mut d = pair.device(0x610);
    assert_eq!(write(&mut d, b"GONE"), END);
    assert_eq!(write(&mut d, b"GONE"), UC);
}

/// The run ends: what the program wrote goes to the partner, and the
/// drain waits for it; a partner that does not read keeps bytes back,
/// which the drain reports when its time is up.
#[test]
fn the_end_of_a_run_waits_for_what_was_written() {
    use ferrite_ccw::Device;
    let partner = TcpListener::bind((LOCAL, 0)).unwrap();
    let endpoint = Endpoint {
        bind: LOCAL,
        lport: free_port(),
        partner: partner.local_addr().unwrap(),
    };
    let (pair, rx, _) = even(endpoint);
    let (mut peer, _) = accept(&partner);
    assert_eq!(note(&rx), Note::Connected(endpoint.lport));
    let mut d = pair.device(0x610);
    // More than the sockets hold while the partner does not read.
    let block = vec![0x5A; 60_000];
    let blocks = 200;
    for _ in 0..blocks {
        assert_eq!(write(&mut d, &block), END);
    }
    let unsent = d.drain(Instant::now() + Duration::from_millis(200));
    assert!(unsent > 0 && unsent <= blocks * block.len(), "{unsent}");
    // The partner reads: all of it comes, and the drain ends with none.
    let reader = thread::spawn(move || {
        let mut total = 0;
        let mut buf = vec![0u8; 65_536];
        while total < blocks * 60_000 {
            match peer.read(&mut buf) {
                Ok(0) | Err(_) => break,
                Ok(n) => total += n,
            }
        }
        total
    });
    assert_eq!(d.drain(Instant::now() + Duration::from_secs(10)), 0);
    assert_eq!(reader.join().unwrap(), blocks * block.len());
}

/// The first connect fails, then the partner listens and does not
/// connect, as a Hercules that found nobody, or as this side's like after
/// its own first connect failed (on macOS while lport's old connection
/// waits out its time): this side connects again, from lport, and tells
/// of one failure, not of each.
#[test]
fn it_connects_again_to_a_partner_that_only_listens() {
    let lport = free_port();
    let rport = free_port();
    let endpoint = Endpoint {
        bind: LOCAL,
        lport,
        partner: SocketAddr::new(LOCAL, rport),
    };
    let (pair, rx, _) = even(endpoint);
    assert!(matches!(note(&rx), Note::Listening(_)));
    // Some more that fail.
    thread::sleep(3 * AGAIN);
    let partner = TcpListener::bind((LOCAL, rport)).unwrap();
    let (mut peer, from) = accept(&partner);
    assert_eq!(from, SocketAddr::new(LOCAL, lport));
    assert_eq!(note(&rx), Note::Connected(lport));
    peer.write_all(&[0x47; 16]).unwrap();
    until("the stream", || pair.buffered(false) == 16);
    // The partner closes, and still listens: once more. On macOS a partner
    // on the same host that closes first keeps the two ports for a minute;
    // there it closes by a reset, which keeps nothing.
    if cfg!(target_os = "macos") {
        socket2::SockRef::from(&peer)
            .set_linger(Some(Duration::ZERO))
            .unwrap();
    }
    drop(peer);
    assert!(matches!(note(&rx), Note::Lost(_)));
    let (_peer, from) = accept(&partner);
    assert_eq!(from, SocketAddr::new(LOCAL, lport));
    assert_eq!(note(&rx), Note::Connected(lport));
}

/// Two addresses of Ferrite that face each other and start together, many
/// times: whoever connects, and if their connects cross, both have the one
/// connection, and a loss on one side is made good by either.
#[test]
fn two_sides_that_start_together_find_each_other() {
    let linked = |n: Note| matches!(n, Note::Connected(_) | Note::Accepted);
    let one = move || {
        let ports = [free_port(), free_port()];
        let at = |i: usize| Endpoint {
            bind: LOCAL,
            lport: ports[i],
            partner: SocketAddr::new(LOCAL, ports[1 - i]),
        };
        let (a, a_notes, _) = even(at(0));
        let (b, b_notes, _) = even(at(1));
        for notes in [&a_notes, &b_notes] {
            until("linked", || linked(note(notes)));
        }
        for (from, to) in [(&a, &b), (&b, &a)] {
            assert_eq!(write(&mut from.device(0x610), &[0x48; 16]), END);
            until("the stream", || to.buffered(false) == 16);
        }
    };
    let all: Vec<_> = (0..12).map(|_| thread::spawn(one)).collect();
    for t in all {
        t.join().unwrap();
    }
}

/// A partner that takes each connection and closes it at once: the time
/// to the next connect grows, 1 s, 2 s, 4 s (and up to half more).
#[test]
fn a_partner_that_closes_at_once_is_connected_to_less_and_less() {
    let partner = TcpListener::bind((LOCAL, 0)).unwrap();
    partner.set_nonblocking(true).unwrap();
    let endpoint = Endpoint {
        bind: LOCAL,
        lport: free_port(),
        partner: partner.local_addr().unwrap(),
    };
    let (_pair, _rx, _) = even(endpoint);
    let end = Instant::now() + 6 * AGAIN;
    let mut taken = 0;
    while Instant::now() < end {
        if let Ok((peer, _)) = partner.accept() {
            taken += 1;
            // Leaves no TIME_WAIT that would refuse the next connect.
            reset(peer);
        }
        thread::sleep(Duration::from_millis(5));
    }
    assert!((2..=3).contains(&taken), "{taken}");
}
