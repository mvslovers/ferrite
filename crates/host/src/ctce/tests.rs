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

/// A connection to the side, whose listener may not be there yet.
fn reach(lport: u16) -> TcpStream {
    let end = Instant::now() + Duration::from_secs(10);
    loop {
        match TcpStream::connect(("127.0.0.1", lport)) {
            Ok(s) => return s,
            Err(e) => assert!(Instant::now() < end, "{e}"),
        }
        thread::sleep(Duration::from_millis(1));
    }
}

/// The partner comes with a first hello and its Read, and this side writes at
/// once: the block that ended the Write reaches the partner, though the side
/// renews its own connection meanwhile.
#[test]
fn a_block_written_while_the_connection_is_renewed_arrives() {
    for round in 0..50 {
        let partner = TcpListener::bind("127.0.0.1:0").unwrap();
        let lport = free_port();
        let endpoint = Endpoint {
            bind: "127.0.0.1".parse().unwrap(),
            lport,
            partner: partner.local_addr().unwrap(),
            device: 0x500,
        };
        let (s, _) = signal();
        let (side, receiver) = Ctca::side(s);
        let mut x = Ctca::new(link(endpoint, receiver, |_| {}), side);
        let mut first = accept(&partner);
        hello_of(&mut first);
        let hello = Hello {
            flags: ctce::FIRST,
            port: partner.local_addr().unwrap().port(),
            address: [127, 0, 0, 1],
            device: 0x500,
        };
        let mut bytes = hello.encode().to_vec();
        bytes.extend(frame(&Event::Outstanding {
            command: 0x02,
            count: Some(8),
        }));
        let mut ours = reach(lport);
        ours.write_all(&bytes).unwrap();
        let end = Instant::now() + Duration::from_secs(10);
        while x.status() != Some(unit::ATTENTION) {
            assert!(Instant::now() < end, "no attention");
        }
        assert_eq!(x.execute(0x01, &mut Plain::new(b"ABCD", 4)), END);
        let mut out = accept(&partner);
        assert_eq!(hello_of(&mut out).flags, ctce::RENEWED);
        out.set_read_timeout(Some(Duration::from_secs(1))).unwrap();
        let came = out.peek(&mut [0]).is_ok_and(|n| n > 0);
        assert!(came, "round {round}: the block is lost");
        let (h, d) = next(&mut out);
        assert_eq!(ctce::decode(&h, d), Some(Event::Data(b"ABCD".to_vec())));
    }
}

/// A Write waits, and the partner goes and comes again with a first hello
/// and its Read: the Read ends the Write, and the new partner has the block.
#[test]
fn a_block_that_waits_reaches_the_partner_that_comes_again() {
    let hello = |partner: &TcpListener| {
        let h = Hello {
            flags: ctce::FIRST,
            port: partner.local_addr().unwrap().port(),
            address: [127, 0, 0, 1],
            device: 0x500,
        };
        h.encode().to_vec()
    };
    for round in 0..30 {
        let partner = TcpListener::bind("127.0.0.1:0").unwrap();
        let lport = free_port();
        let endpoint = Endpoint {
            bind: "127.0.0.1".parse().unwrap(),
            lport,
            partner: partner.local_addr().unwrap(),
            device: 0x500,
        };
        let (s, _) = signal();
        let (side, receiver) = Ctca::side(s);
        let mut x = Ctca::new(link(endpoint, receiver, |_| {}), side);
        let mut first = accept(&partner);
        hello_of(&mut first);
        let mut ours = reach(lport);
        ours.write_all(&hello(&partner)).unwrap();
        let mut old = accept(&partner);
        hello_of(&mut old);
        let mut write = Plain::new(b"ABCD", 4);
        assert_eq!(x.execute(0x01, &mut write), 0);
        next(&mut old);
        // The partner comes again at once: the loss of its connections is
        // seen before or after that.
        let mut bytes = hello(&partner);
        bytes.extend(frame(&Event::Outstanding {
            command: 0x02,
            count: Some(8),
        }));
        let mut again = reach(lport);
        if round % 2 == 0 {
            drop((ours, old, first));
            again.write_all(&bytes).unwrap();
        } else {
            again.write_all(&bytes).unwrap();
            drop((ours, old, first));
        }
        until(|| !x.waiting());
        assert_eq!(x.execute(0x01, &mut write), END);
        let mut blocks = 0;
        let mut connections = Vec::new();
        let end = Instant::now() + Duration::from_secs(5);
        partner.set_nonblocking(true).unwrap();
        while blocks == 0 {
            assert!(Instant::now() < end, "round {round}: the block is lost");
            if let Ok((mut c, _)) = partner.accept() {
                c.set_nonblocking(false).unwrap();
                hello_of(&mut c);
                c.set_read_timeout(Some(Duration::from_millis(10))).unwrap();
                connections.push(c);
            }
            for c in &mut connections {
                if c.peek(&mut [0]).is_ok_and(|n| n > 0) {
                    let (h, d) = next(c);
                    assert_eq!(d, b"ABCD", "{h:02X?}");
                    blocks += 1;
                }
            }
        }
    }
}

/// What the next connection begins with: each event once, in its order.
#[test]
fn a_connection_begins_with_what_the_partner_has_not() {
    let written = |d: &[u8]| Event::Written {
        command: 0x01,
        data: d.to_vec(),
    };
    let read = Event::Outstanding {
        command: 0x02,
        count: Some(8),
    };
    let data = Event::Data(b"1".to_vec());
    let latch = |on| Event::Extended(on);
    let next = |greeting: Option<&[Event]>, events: &[Event]| Next {
        renewed: Some(1),
        greeting: greeting.map(<[Event]>::to_vec),
        events: events.to_vec(),
        size: events.iter().map(size).sum(),
    };
    // No partner came: this side's state alone.
    let now = vec![latch(true), read.clone()];
    assert_eq!(Next::default().events(now.clone()), now);
    // It had what was sent before it: the events since, and the command that
    // waits now, once, as the last.
    let sent = [data.clone(), written(b"2"), data.clone(), written(b"2")];
    assert_eq!(
        next(None, &sent).events(vec![latch(false), written(b"2")]),
        [
            latch(false),
            data.clone(),
            written(b"2"),
            data.clone(),
            written(b"2")
        ]
    );
    // A Write that waited before it came, still waiting.
    assert_eq!(
        next(None, std::slice::from_ref(&data)).events(vec![latch(false), written(b"3")]),
        [latch(false), data.clone(), written(b"3")]
    );
    // It had nothing: what waited when it came, though that has ended since.
    assert_eq!(
        next(Some(&[latch(false), written(b"1")]), &[written(b"2")])
            .events(vec![latch(false), written(b"2")]),
        [latch(false), written(b"1"), written(b"2")]
    );
}

/// A halt or reset of this side while there is no connection: the command that
/// it ended is not sent, a block whose Write had ended is, and the partner
/// that knew nothing of it, and had no command, does not learn of the halt,
/// which would end the command it began since.
#[test]
fn a_command_that_this_side_halted_is_not_sent() {
    let latch = |on| Event::Extended(on);
    let written = |d: &[u8]| Event::Written {
        command: 0x01,
        data: d.to_vec(),
    };
    let next = |greeting: Option<&[Event]>, events: &[Event]| Next {
        renewed: Some(1),
        greeting: greeting.map(<[Event]>::to_vec),
        events: events.to_vec(),
        size: events.iter().map(size).sum(),
    };
    let none: &[Event] = &[];
    let (halt, reset) = (Event::Disconnect, Event::Reset);
    let waits = [latch(true), written(b"1")];
    let cases = [
        // It waited when the partner came.
        (
            Some(&waits[..]),
            vec![],
            &halt,
            true,
            false,
            vec![latch(true)],
            vec![],
        ),
        // It began since; the one before had ended.
        (
            Some(&waits[..]),
            vec![written(b"2")],
            &halt,
            true,
            false,
            waits.to_vec(),
            vec![],
        ),
        // The partner had a command, which the halt ends.
        (
            Some(&waits[..]),
            vec![],
            &halt,
            true,
            true,
            vec![latch(true)],
            vec![halt.clone()],
        ),
        // A reset takes the latch along.
        (
            Some(&waits[..]),
            vec![latch(true)],
            &reset,
            true,
            false,
            vec![latch(false)],
            vec![],
        ),
        // The partner has the command that waited: it learns of the halt.
        (None, vec![], &halt, true, false, vec![], vec![halt.clone()]),
        (
            None,
            vec![written(b"2")],
            &halt,
            true,
            false,
            vec![],
            vec![],
        ),
        // No command was ended.
        (
            None,
            vec![written(b"2")],
            &halt,
            false,
            false,
            vec![],
            vec![written(b"2"), halt.clone()],
        ),
        (
            Some(&waits[..]),
            vec![],
            &halt,
            false,
            false,
            waits.to_vec(),
            vec![],
        ),
    ];
    for (i, (greeting, events, event, own, theirs, left, sent)) in cases.into_iter().enumerate() {
        let mut n = next(greeting, &events);
        n.end(event.clone(), own, theirs);
        assert_eq!(n.greeting.as_deref().unwrap_or(none), left, "{i}");
        assert_eq!(n.events, sent, "{i}");
    }
}

/// The same on the wire: a Write is halted before the partner is reached,
/// whose Read then gets the next one.
#[test]
fn a_halted_write_gives_way_to_the_next() {
    let (lport, port) = (free_port(), free_port());
    let endpoint = Endpoint {
        bind: "127.0.0.1".parse().unwrap(),
        lport,
        partner: SocketAddr::new("127.0.0.1".parse().unwrap(), port),
        device: 0x500,
    };
    let (s, _) = signal();
    let (side, receiver) = Ctca::side(s);
    let (tx, notes) = mpsc::channel();
    let tx = Mutex::new(tx);
    let tell = move |note| drop(tx.lock().unwrap().send(note));
    let mut x = Ctca::new(link(endpoint, receiver, tell), side);
    let hello = Hello {
        flags: ctce::FIRST,
        port,
        address: [127, 0, 0, 1],
        device: 0x500,
    };
    let mut ours = reach(lport);
    ours.write_all(&hello.encode()).unwrap();
    while !matches!(
        notes.recv_timeout(Duration::from_secs(10)).unwrap(),
        Note::Accepted(_)
    ) {}
    // The greeting is taken right after that.
    thread::sleep(Duration::from_millis(50));
    assert_eq!(x.execute(0x01, &mut Plain::new(b"OLD!", 4)), 0);
    Device::halt(&mut x);
    ours.write_all(&frame(&Event::Outstanding {
        command: 0x02,
        count: Some(4),
    }))
    .unwrap();
    until(|| x.status() == Some(unit::ATTENTION));
    assert_eq!(x.execute(0x01, &mut Plain::new(b"NEW!", 4)), END);
    let partner = TcpListener::bind(("127.0.0.1", port)).unwrap();
    // On Windows a call that began before the partner listened can come, and be
    // given up in that moment.
    let mut out = loop {
        let mut s = accept(&partner);
        if s.read_exact(&mut [0; HEADER]).is_ok() {
            break s;
        }
    };
    let (h, d) = next(&mut out);
    assert_eq!(ctce::decode(&h, d), Some(Event::Data(b"NEW!".to_vec())));
}

/// A partner that comes again is reset before the new connection to it is
/// made: that ended the Write, and the partner does not get its block.
#[test]
fn a_write_that_the_partners_reset_ended_is_not_sent_again() {
    let latch = |on| Event::Extended(on);
    let written = |d: &[u8]| Event::Written {
        command: 0x01,
        data: d.to_vec(),
    };
    let (s, _) = signal();
    let (_side, receiver) = Ctca::side(s);
    let shared = Shared {
        endpoint: Endpoint {
            bind: "127.0.0.1".parse().unwrap(),
            lport: 1,
            partner: "127.0.0.1:2".parse().unwrap(),
            device: 0x500,
        },
        receiver,
        tell: Box::new(|_| {}),
        inbound: AtomicU64::new(0),
        accepted: AtomicU64::new(0),
        kept: Arc::new(Room::new(1)),
        last: Mutex::new(None),
        outbound: Outbound::default(),
    };
    let mut next = Next::default();
    for m in [
        Message::Event(written(b"0"), 0),
        Message::Renew(1, vec![latch(true), written(b"1")]),
        Message::Event(latch(false), 0),
        Message::Event(written(b"2"), 0),
        Message::Void,
        Message::Event(written(b"3"), 0),
    ] {
        next.take(&shared, m);
    }
    assert_eq!(
        next.events(vec![latch(false), written(b"3")]),
        [latch(true), latch(false), written(b"3")]
    );
}

/// The partner has come, and cannot be connected to, and the program sends
/// without waiting for it: more than [`KEPT`] bytes are not kept. The
/// partner's connection ends, and when it comes again the link begins anew.
#[test]
fn what_is_kept_for_a_partner_has_a_limit() {
    // The partner's port, kept for it, and nobody listens there yet.
    let unheard = socket2::Socket::new(socket2::Domain::IPV4, socket2::Type::STREAM, None).unwrap();
    let any = SocketAddr::from(([127, 0, 0, 1], 0));
    unheard.bind(&any.into()).unwrap();
    let port = unheard.local_addr().unwrap().as_socket().unwrap().port();
    let lport = free_port();
    let endpoint = Endpoint {
        bind: "127.0.0.1".parse().unwrap(),
        lport,
        partner: SocketAddr::from(([127, 0, 0, 1], port)),
        device: 0x500,
    };
    let (s, _) = signal();
    let (side, receiver) = Ctca::side(s);
    let (tell, told) = mpsc::channel();
    let mut x = Ctca::new(link(endpoint, receiver, move |n| drop(tell.send(n))), side);
    let hello = Hello {
        flags: ctce::FIRST,
        port,
        address: [127, 0, 0, 1],
        device: 0x500,
    };
    let long = Duration::from_secs(20);
    let mut ours = reach(lport);
    ours.write_all(&hello.encode()).unwrap();
    while !matches!(told.recv_timeout(long).unwrap(), Note::Accepted(_)) {}
    // Each tells the other side of its latch, and ends at once. Those before
    // the hello is taken are not kept.
    for i in 0.. {
        let command = if i % 2 == 0 { 0xC3 } else { 0x43 };
        x.execute(command, &mut Plain::new(&[], 1));
        match told.try_recv() {
            Ok(Note::Lost(why)) if why.contains("bytes wait for it") => break,
            _ => assert!(i < 100 * KEPT / HEADER, "there is no limit"),
        }
    }
    ours.set_read_timeout(Some(long)).unwrap();
    assert!(matches!(ours.read(&mut [0]), Ok(0)));
    // It can be reached now, and comes again, with a Read.
    unheard.listen(8).unwrap();
    let partner = TcpListener::from(unheard);
    let mut out = accept(&partner);
    assert_eq!(hello_of(&mut out).flags, ctce::FIRST);
    let mut bytes = hello.encode().to_vec();
    bytes.extend(frame(&Event::Outstanding {
        command: 0x02,
        count: Some(8),
    }));
    let mut ours = reach(lport);
    ours.write_all(&bytes).unwrap();
    until(|| x.status() == Some(unit::ATTENTION));
    assert_eq!(x.execute(0x01, &mut Plain::new(b"ABCD", 4)), END);
    let mut out = accept(&partner);
    hello_of(&mut out);
    loop {
        let (h, d) = next(&mut out);
        match ctce::decode(&h, d) {
            Some(Event::Extended(_)) => {}
            e => break assert_eq!(e, Some(Event::Data(b"ABCD".to_vec()))),
        }
    }
}
