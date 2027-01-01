use super::*;
use crate::free_port::free_port;
use ferrite_ccw::{DataTransfer, Device, unit};
use ferrite_devices::ctca::{Ctca, Signal};
use std::sync::atomic::AtomicUsize;

const END: u8 = unit::CHANNEL_END | unit::DEVICE_END;

/// A transfer for direct calls of `execute`: data to fetch, its count,
/// and what was stored; whether the channel would see incorrect length.
struct Plain {
    fetch: Vec<u8>,
    count: usize,
    stored: Vec<u8>,
    wanted_more: bool,
}

impl Plain {
    fn new(fetch: &[u8], count: usize) -> Self {
        Self {
            fetch: fetch.to_vec(),
            count,
            stored: Vec::new(),
            wanted_more: false,
        }
    }
}

impl DataTransfer for Plain {
    fn fetch(&mut self, buf: &mut [u8]) -> usize {
        let n = buf.len().min(self.fetch.len());
        buf[..n].copy_from_slice(&self.fetch[..n]);
        self.fetch.drain(..n);
        self.wanted_more |= buf.len() > n;
        n
    }
    fn store(&mut self, data: &[u8]) -> usize {
        self.stored.extend_from_slice(data);
        data.len()
    }
    fn count(&self) -> Option<usize> {
        Some(self.count)
    }
    fn peek(&self, buf: &mut [u8]) -> usize {
        let n = buf.len().min(self.fetch.len());
        buf[..n].copy_from_slice(&self.fetch[..n]);
        n
    }
}

fn signal() -> (Signal, Arc<AtomicUsize>) {
    let n = Arc::new(AtomicUsize::new(0));
    let m = Arc::clone(&n);
    (
        Arc::new(move || {
            m.fetch_add(1, Ordering::Relaxed);
        }),
        n,
    )
}

fn until(mut what: impl FnMut() -> bool) {
    let end = Instant::now() + Duration::from_secs(10);
    while !what() {
        assert!(Instant::now() < end, "timed out");
        thread::sleep(Duration::from_millis(5));
    }
}

/// The partner's side of a connection: the next frame, its header and its
/// data.
fn next(s: &mut TcpStream) -> ([u8; HEADER], Vec<u8>) {
    let mut h = [0u8; HEADER];
    s.read_exact(&mut h).unwrap();
    let mut d = vec![0u8; ctce::length(&h) - HEADER];
    s.read_exact(&mut d).unwrap();
    (h, d)
}

fn hello_of(s: &mut TcpStream) -> Hello {
    let mut h = [0u8; HEADER];
    s.read_exact(&mut h).unwrap();
    Hello::decode(&h)
}

/// The next connection to `l`, within 10 s.
fn accept(l: &TcpListener) -> TcpStream {
    l.set_nonblocking(true).unwrap();
    let end = Instant::now() + Duration::from_secs(10);
    let s = loop {
        match l.accept() {
            Ok((s, _)) => break s,
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                assert!(Instant::now() < end, "no connection");
                thread::sleep(Duration::from_millis(5));
            }
            Err(e) => panic!("{e}"),
        }
    };
    s.set_nonblocking(false).unwrap();
    s.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
    s
}

/// Whether nothing comes on `s` within 300 ms.
fn nothing(s: &mut TcpStream) -> bool {
    s.set_read_timeout(Some(Duration::from_millis(300)))
        .unwrap();
    let mut b = [0u8; 1];
    let quiet = matches!(s.read(&mut b), Err(e) if e.kind() == io::ErrorKind::WouldBlock
        || e.kind() == io::ErrorKind::TimedOut);
    s.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
    quiet
}

fn frame(event: &Event) -> Vec<u8> {
    ctce::encode(event, 1, 0x500).unwrap()
}

/// The connections and the frames as a Hercules partner sees them, played
/// by the test.
#[test]
fn the_connections_and_frames() {
    let partner = TcpListener::bind("127.0.0.1:0").unwrap();
    let pport = partner.local_addr().unwrap().port();
    let lport = free_port();
    let endpoint = Endpoint {
        bind: "127.0.0.1".parse().unwrap(),
        lport,
        partner: partner.local_addr().unwrap(),
        device: 0x500,
    };
    let notes = Arc::new(Mutex::new(Vec::new()));
    let (s, signals) = signal();
    let (side, receiver) = Ctca::side(s);
    let told = Arc::clone(&notes);
    let mut x = Ctca::new(
        link(endpoint, receiver, move |n| told.lock().unwrap().push(n)),
        side,
    );
    // The side connects first: a first hello, and no frame after it in
    // compatibility mode with nothing waiting (as Hercules).
    let mut first = accept(&partner);
    assert_eq!(
        hello_of(&mut first),
        Hello {
            flags: ctce::FIRST,
            port: lport,
            address: [127, 0, 0, 1],
            device: 0x500,
        }
    );
    assert!(nothing(&mut first));
    // A connection whose hello names another port is closed.
    let mut wrong = TcpStream::connect(("127.0.0.1", lport)).unwrap();
    let mut h = Hello {
        flags: ctce::FIRST,
        port: pport + 1,
        address: [127, 0, 0, 1],
        device: 0x500,
    };
    wrong.write_all(&h.encode()).unwrap();
    wrong
        .set_read_timeout(Some(Duration::from_secs(10)))
        .unwrap();
    let mut rest = Vec::new();
    assert_eq!(wrong.read_to_end(&mut rest).unwrap(), 0);
    // The partner connects with a first hello: the side renews its own
    // connection, saying so; the old one stays open.
    h.port = pport;
    let mut ours = TcpStream::connect(("127.0.0.1", lport)).unwrap();
    ours.write_all(&h.encode()).unwrap();
    let mut out = accept(&partner);
    assert_eq!(hello_of(&mut out).flags, ctce::RENEWED);
    assert!(nothing(&mut out));
    assert!(nothing(&mut first));
    // The partner closes the old one: the side's frames go on on the new
    // one.
    drop(first);
    // The partner's Write with its data: attention; a Read takes them,
    // and the partner learns its count.
    let before = signals.load(Ordering::Relaxed);
    ours.write_all(&frame(&Event::Written {
        command: 0x01,
        data: b"HI".to_vec(),
    }))
    .unwrap();
    until(|| signals.load(Ordering::Relaxed) > before);
    assert_eq!(x.status(), Some(unit::ATTENTION));
    let mut read = Plain::new(&[], 5);
    assert_eq!(x.execute(0x02, &mut read), END);
    assert_eq!(read.stored, b"HI");
    let (h, d) = next(&mut out);
    assert_eq!(
        ctce::decode(&h, d),
        Some(Event::Taken {
            command: 0x02,
            count: 5
        })
    );
    assert_eq!(h[4], 1, "the first frame of the connection");
    // The side's Write ships its data; the partner's Read takes them.
    let mut write = Plain::new(b"ABCD", 4);
    assert_eq!(x.execute(0x01, &mut write), 0);
    let (h, d) = next(&mut out);
    assert_eq!(h[4], 2, "the counter goes on");
    assert_eq!(
        ctce::decode(&h, d),
        Some(Event::Written {
            command: 0x01,
            data: b"ABCD".to_vec()
        })
    );
    ours.write_all(&frame(&Event::Taken {
        command: 0x02,
        count: 3,
    }))
    .unwrap();
    until(|| !x.waiting());
    assert_eq!(x.execute(0x01, &mut write), END);
    assert!(
        !write.wanted_more,
        "the reader's count one less: the writer has no incorrect length"
    );
    // Extended mode: the partner is told.
    assert_eq!(x.execute(0xC3, &mut Plain::new(&[], 1)), END);
    let (h, _) = next(&mut out);
    assert_eq!(ctce::decode(&h, Vec::new()), Some(Event::Extended(true)));
    // A Read waits; the partner closes its connection: told, and the Read
    // goes on waiting.
    let mut read = Plain::new(&[], 8);
    assert_eq!(x.execute(0x02, &mut read), 0);
    let (h, _) = next(&mut out);
    assert_eq!(h[1], ctce::READ);
    drop(ours);
    until(|| {
        notes
            .lock()
            .unwrap()
            .iter()
            .any(|n| matches!(n, Note::Lost(w) if w.starts_with("from the partner")))
    });
    assert!(x.waiting());
    assert!(x.waiting());
    // The partner closes the side's connection: it connects again, its
    // hello first again (none accepted is up), and announces extended mode
    // and the Read.
    drop(out);
    let mut again = accept(&partner);
    assert_eq!(hello_of(&mut again).flags, ctce::FIRST);
    let (h, _) = next(&mut again);
    assert_eq!(ctce::decode(&h, Vec::new()), Some(Event::Extended(true)));
    assert_eq!(h[4], 1);
    let (h, _) = next(&mut again);
    assert_eq!(
        ctce::decode(&h, Vec::new()),
        Some(Event::Outstanding {
            command: 0x02,
            count: Some(8)
        })
    );
    // A frame shorter than its header ends the connection it came on.
    let mut bad = TcpStream::connect(("127.0.0.1", lport)).unwrap();
    let renewed = Hello {
        flags: ctce::RENEWED,
        port: pport,
        address: [127, 0, 0, 1],
        device: 0x500,
    };
    bad.write_all(&renewed.encode()).unwrap();
    let mut short = frame(&Event::Disconnect);
    short[8] = 8;
    bad.write_all(&short).unwrap();
    bad.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
    assert_eq!(bad.read_to_end(&mut rest).unwrap(), 0);
    until(|| {
        notes
            .lock()
            .unwrap()
            .iter()
            .any(|n| matches!(n, Note::Lost(w) if w.ends_with("a frame of 8 bytes")))
    });
    let notes = notes.lock().unwrap().clone();
    assert_eq!(notes[0], Note::Listening);
    assert!(notes.contains(&Note::Connected));
    assert!(
        notes
            .iter()
            .any(|n| matches!(n, Note::Refused(_, p) if *p == pport + 1))
    );
    assert!(notes.iter().any(|n| matches!(n, Note::Accepted(_))));
}

/// The texts of the notes, and which are warnings.
/// Silent connections are closed for the ones that come, and of those with
/// the partner's hello the oldest; the last is the one in use.
#[test]
fn many_connections_leave_the_last_in_use() {
    let nobody = TcpListener::bind("127.0.0.1:0").unwrap();
    let pport = nobody.local_addr().unwrap().port();
    let lport = free_port();
    let notes = Arc::new(Mutex::new(Vec::new()));
    let to = Arc::clone(&notes);
    let endpoint = Endpoint {
        bind: "127.0.0.1".parse().unwrap(),
        lport,
        partner: nobody.local_addr().unwrap(),
        device: 0x500,
    };
    let (_side, receiver) = Ctca::side(signal().0);
    let _link = link(endpoint, receiver, move |n| to.lock().unwrap().push(n));
    let call = || {
        let mut made = None;
        until(|| {
            made = TcpStream::connect(("127.0.0.1", lport)).ok();
            made.is_some()
        });
        let s = made.unwrap();
        s.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        s
    };
    let mut silent: Vec<TcpStream> = (0..=HELLOS).map(|_| call()).collect();
    assert_eq!(silent[0].read(&mut [0]).unwrap(), 0);
    let first = silent[0].local_addr().unwrap();
    until(|| {
        let closed = |n: &Note| matches!(n, Note::Silent(from, _) if *from == first);
        notes.lock().unwrap().iter().any(closed)
    });
    let hello = Hello {
        flags: ctce::RENEWED,
        port: pport,
        address: [127, 0, 0, 1],
        device: 0x500,
    };
    let mut partner: Vec<TcpStream> = (1..=ACCEPTED + 1)
        .map(|n| {
            let mut s = call();
            s.write_all(&hello.encode()).unwrap();
            until(|| {
                let taken = |m: &&Note| matches!(m, Note::Accepted(_));
                notes.lock().unwrap().iter().filter(taken).count() == n
            });
            s
        })
        .collect();
    assert_eq!(partner[0].read(&mut [0]).unwrap(), 0);
    let lost = |n: &Note| matches!(n, Note::Lost(_));
    assert!(!notes.lock().unwrap().iter().any(lost));
    // The end of the last one is the loss.
    drop(partner.pop());
    until(|| notes.lock().unwrap().iter().any(lost));
}

#[test]
fn the_notes() {
    let at = Endpoint {
        bind: "127.0.0.1".parse().unwrap(),
        lport: 30882,
        partner: "127.0.0.1:30880".parse().unwrap(),
        device: 0x500,
    };
    let from: SocketAddr = "127.0.0.1:40000".parse().unwrap();
    for (note, text, warning) in [
        (
            Note::Listening,
            "CTCE listening on 127.0.0.1:30882, connecting to 127.0.0.1:30880",
            false,
        ),
        (Note::Connected, "CTCE connected to 127.0.0.1:30880", false),
        (
            Note::Accepted(from),
            "CTCE connection from 127.0.0.1:40000 on 127.0.0.1:30882",
            false,
        ),
        (
            Note::Refused(from, 1234),
            "CTCE connection from 127.0.0.1:40000 on 127.0.0.1:30882 closed: its port is 1234, \
             not 30880",
            true,
        ),
        (
            Note::Lost("from the partner, closed by the partner".into()),
            "CTCE connection with 127.0.0.1:30880 lost: from the partner, closed by the partner",
            true,
        ),
        (
            Note::NoListen("in use".into()),
            "CTCE cannot listen on 127.0.0.1:30882 (in use); trying again every 5 s",
            true,
        ),
    ] {
        assert_eq!(note.text(&at), text);
        assert_eq!(note.warning(), warning, "{note:?}");
    }
}
