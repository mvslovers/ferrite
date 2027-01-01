//! The control connection's own cases (D229 Q11), against a CPC of the
//! test's own and against programs on the loopback that are no CPC: the
//! opening, the takeover, the events kept, an order out when the
//! connection ends, frames that are not frames of their kind, and the
//! power-off, by the service element or by the CPC's process.

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::mpsc::{self, Receiver};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use ferrite_control::serve::KEPT;
use ferrite_control::wire::{
    FromCpc, FromCpcFrame, MAX_FRAME, MAX_OPENING, ReadError, ToCpc, decode_from_cpc, frame,
    read_frame,
};
use ferrite_control::{
    ConsoleOutput, Cpc, Ending, Event, Events, Files, Message, Order, OrderKind, Refused, Remote,
    Reply, ReplyKind, Server, Stopper, Token,
};

/// A CPC of the test's own: `Hello` and `PowerOff` as a CPC answers them,
/// the power-off noted; `Status` says a message first, and waits while the
/// test holds it; `Hello` of version 0 replies with more than a frame
/// takes.
struct Fake {
    events: Events,
    hold: Mutex<Option<Receiver<()>>>,
    holding: Mutex<bool>,
    off: Mutex<bool>,
}

impl Cpc for Fake {
    fn order(&self, order: Order) -> Result<Reply, Refused> {
        let id = order.id;
        let kind = match order.kind {
            OrderKind::Hello { version: 0 } => ReplyKind::Done {
                messages: vec![Message::info(1, "x".repeat(MAX_FRAME))],
                pending: vec![],
            },
            OrderKind::Hello { version } => ReplyKind::Hello {
                version,
                cpus: 1,
                console: None,
                tn3270: None,
            },
            OrderKind::Status => {
                let held = self.hold.lock().unwrap().take();
                if let Some(release) = held {
                    *self.holding.lock().unwrap() = true;
                    let _ = release.recv();
                }
                self.events
                    .send(Event::Message(Message::info(1, format!("status {id}"))));
                ReplyKind::Status {
                    cpus: vec![],
                    steps: id,
                    host_ns: None,
                    io_starts: None,
                    highest: None,
                }
            }
            OrderKind::PowerOff => {
                *self.off.lock().unwrap() = true;
                ReplyKind::PoweredOff {
                    messages: vec![],
                    failed: false,
                }
            }
            _ => {
                return Err(Refused {
                    id,
                    text: "not in the fake".into(),
                });
            }
        };
        Ok(Reply { id, kind })
    }
}

/// A fake CPC served: it, the port, the token and the serving thread.
fn served() -> (Arc<Fake>, u16, Token, JoinHandle<()>) {
    let server = Server::bind().unwrap();
    let fake = Arc::new(Fake {
        events: server.events(),
        hold: Mutex::new(None),
        holding: Mutex::new(false),
        off: Mutex::new(false),
    });
    let (port, token) = (server.port(), server.token().clone());
    let cpc = Arc::clone(&fake);
    let serving = thread::spawn(move || server.serve(&*cpc));
    (fake, port, token, serving)
}

/// Powers the CPC off through `se`: the reply, then the events end, and
/// the server with them.
fn power_off(se: &Remote, events: &Receiver<Event>, serving: JoinHandle<()>) -> Vec<Event> {
    let reply = se.order(Order::new(999, OrderKind::PowerOff)).unwrap();
    assert!(
        matches!(reply.kind, ReplyKind::PoweredOff { .. }),
        "{reply:?}"
    );
    let rest = rest(events);
    assert_eq!(se.ending(), Some(Ending::PoweredOff));
    serving.join().unwrap();
    let after = se.order(Order::new(1000, OrderKind::Status)).unwrap_err();
    assert_eq!(after.text, "the CPC is powered off");
    rest
}

/// The events until the receiver ends.
fn rest(events: &Receiver<Event>) -> Vec<Event> {
    let until = Instant::now() + Duration::from_secs(20);
    let mut seen = Vec::new();
    loop {
        match events.recv_timeout(until.saturating_duration_since(Instant::now())) {
            Ok(e) => seen.push(e),
            Err(mpsc::RecvTimeoutError::Disconnected) => return seen,
            Err(mpsc::RecvTimeoutError::Timeout) => panic!("the events go on: {seen:?}"),
        }
    }
}

/// The identifiers of the messages among `events`, such as "FE0702I".
fn ids(events: &[Event]) -> Vec<String> {
    events
        .iter()
        .filter_map(|e| match e {
            Event::Message(m) => Some(m.id()),
            _ => None,
        })
        .collect()
}

/// The next event, within 20 seconds.
fn next(events: &Receiver<Event>) -> Event {
    events.recv_timeout(Duration::from_secs(20)).unwrap()
}

/// A connection that opens with `token` as a service element would, and
/// reads the `Opened` and the events up to its own FE0702I, the events
/// kept for it among them: a connection that ends before the CPC has
/// written its FE0702I leaves that to the next, kept (D229 Q5), which a
/// test of what the next is given does not expect.
fn opened(port: u16, token: &str) -> TcpStream {
    let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
    s.write_all(
        &frame(&ToCpc::Open {
            token: token.into(),
        })
        .unwrap(),
    )
    .unwrap();
    let bytes = read_frame(&mut s, MAX_OPENING).unwrap();
    assert!(matches!(
        decode_from_cpc(&bytes),
        FromCpcFrame::Known(FromCpc::Opened { .. })
    ));
    loop {
        match decode_from_cpc(&read_frame(&mut s, MAX_FRAME).unwrap()) {
            FromCpcFrame::Known(FromCpc::Event(Event::Message(m))) if m.id() == "FE0702I" => {
                return s;
            }
            FromCpcFrame::Known(FromCpc::Event(_)) => {}
            other => panic!("{other:?}"),
        }
    }
}

/// `json` as a frame.
fn raw(json: &str) -> Vec<u8> {
    let mut f = (json.len() as u32).to_be_bytes().to_vec();
    f.extend_from_slice(json.as_bytes());
    f
}

/// Whether the CPC closed `s` without sending anything.
fn closed_without_an_answer(s: &mut TcpStream) -> bool {
    s.set_read_timeout(Some(Duration::from_secs(20))).unwrap();
    let mut got = Vec::new();
    s.read_to_end(&mut got).is_ok() && got.is_empty()
}

#[test]
fn a_wrong_token_or_none_in_time_is_closed_without_an_answer() {
    let (_fake, port, token, serving) = served();
    let mut wrong = TcpStream::connect(("127.0.0.1", port)).unwrap();
    let other = Token::new().unwrap();
    wrong
        .write_all(
            &frame(&ToCpc::Open {
                token: other.as_str().into(),
            })
            .unwrap(),
        )
        .unwrap();
    assert!(closed_without_an_answer(&mut wrong));
    let started = Instant::now();
    let mut late = TcpStream::connect(("127.0.0.1", port)).unwrap();
    assert!(closed_without_an_answer(&mut late));
    let waited = started.elapsed();
    assert!(
        waited >= Duration::from_millis(4900) && waited < Duration::from_secs(15),
        "{waited:?}"
    );
    // A first frame that is not the opening.
    let mut order = TcpStream::connect(("127.0.0.1", port)).unwrap();
    order
        .write_all(&frame(&ToCpc::Order(Order::new(1, OrderKind::Status))).unwrap())
        .unwrap();
    assert!(closed_without_an_answer(&mut order));
    // The service element's end says there is no CPC of its token.
    let refused = Remote::connect(port, other.as_str()).err().unwrap();
    assert_eq!(refused.id(), "FE0713E");
    // The right token: the warnings were kept, with the ports and never a
    // token.
    let (se, events) = Remote::connect(port, token.as_str()).unwrap();
    let seen = power_off(&se, &events, serving);
    assert_eq!(
        ids(&seen),
        ["FE0701W", "FE0701W", "FE0701W", "FE0701W", "FE0702I"],
        "{seen:?}"
    );
    let texts: Vec<String> = seen.iter().map(|e| format!("{e:?}")).collect();
    assert!(texts[0].contains("a wrong token"), "{texts:?}");
    assert!(texts[1].contains("within 5 seconds"), "{texts:?}");
    assert!(texts[2].contains("not the opening"), "{texts:?}");
    for t in &texts {
        assert!(
            !t.contains(token.as_str()) && !t.contains(other.as_str()),
            "{t}"
        );
    }
}

#[test]
fn an_event_comes_before_the_reply_on_the_wire() {
    let (_fake, port, token, serving) = served();
    let (se, events) = Remote::connect(port, token.as_str()).unwrap();
    assert_eq!(ids(&[next(&events)]), ["FE0702I"]);
    for id in 1..=50 {
        let reply = se.order(Order::new(id, OrderKind::Status)).unwrap();
        assert_eq!(reply.id, id);
        // The fake's message for the order is in the receiver already.
        match events.try_recv() {
            Ok(Event::Message(m)) => assert_eq!(m.text, format!("status {id}")),
            other => panic!("{other:?}"),
        }
    }
    let refused = se.order(Order::new(51, OrderKind::Compares)).unwrap_err();
    assert_eq!((refused.id, refused.text.as_str()), (51, "not in the fake"));
    // A reply longer than a frame is refused.
    let long = se
        .order(Order::new(52, OrderKind::Hello { version: 0 }))
        .unwrap_err();
    assert_eq!(long.id, 52);
    assert!(long.text.starts_with("FE0707E"), "{long:?}");
    assert!(power_off(&se, &events, serving).is_empty());
}

#[test]
fn a_second_service_element_takes_the_cpc_over() {
    let (fake, port, token, serving) = served();
    let (first, first_events) = Remote::connect(port, token.as_str()).unwrap();
    let first = Arc::new(first);
    let (release, held) = mpsc::channel();
    *fake.hold.lock().unwrap() = Some(held);
    let out = thread::spawn({
        let first = Arc::clone(&first);
        move || first.order(Order::new(1, OrderKind::Status))
    });
    let until = Instant::now() + Duration::from_secs(20);
    while !*fake.holding.lock().unwrap() {
        assert!(Instant::now() < until, "the order did not reach the CPC");
        thread::sleep(Duration::from_millis(5));
    }
    let (second, events) = Remote::connect(port, token.as_str()).unwrap();
    // The first's order out is refused, its outcome unknown, and its
    // events end with the connection.
    let refused = out.join().unwrap().unwrap_err();
    assert_eq!(refused.id, 1);
    assert!(refused.text.starts_with("FE0711E"), "{refused:?}");
    assert!(matches!(first.ending(), Some(Ending::Lost(_))));
    assert_eq!(ids(&rest(&first_events)), ["FE0702I", "FE0712E"]);
    let after = first.order(Order::new(2, OrderKind::Status)).unwrap_err();
    assert!(after.text.starts_with("FE0711E"), "{after:?}");
    // The CPC finishes the order: its reply is lost, its event goes to the
    // second, which gets its own replies.
    release.send(()).unwrap();
    assert_eq!(ids(&[next(&events)]), ["FE0703W"]);
    match next(&events) {
        Event::Message(m) => assert_eq!(m.text, "status 1"),
        other => panic!("{other:?}"),
    }
    let reply = second.order(Order::new(3, OrderKind::Status)).unwrap();
    assert_eq!(reply.id, 3);
    let seen = power_off(&second, &events, serving);
    assert_eq!(ids(&seen), ["FE0001I"], "{seen:?}");
}

#[test]
fn the_events_kept_while_no_service_element_is_connected() {
    let (fake, port, token, serving) = served();
    let proceed = |on| Event::Console {
        device: 9,
        output: ConsoleOutput::Proceed(on),
    };
    let diagnose = Event::Diagnose {
        cpu: 0,
        id: 1,
        text: vec![0xC4],
        buffer: None,
    };
    fake.events.send(proceed(true));
    fake.events.send(diagnose.clone());
    fake.events.send(proceed(false));
    for i in 0..KEPT + 10 {
        fake.events
            .send(Event::Message(Message::info(1, format!("{i}"))));
    }
    let (se, events) = Remote::connect(port, token.as_str()).unwrap();
    // The oldest PROCEED of 009 and the ten oldest messages were dropped;
    // the Diagnose and the last PROCEED were not.
    match next(&events) {
        Event::Message(m) => {
            assert_eq!(m.id(), "FE0709W");
            assert!(m.text.contains("dropped 11 events"), "{m}");
        }
        other => panic!("{other:?}"),
    }
    assert_eq!(next(&events), diagnose);
    assert_eq!(next(&events), proceed(false));
    for i in 10..KEPT + 10 {
        match next(&events) {
            Event::Message(m) => assert_eq!(m.text, i.to_string()),
            other => panic!("{other:?}"),
        }
    }
    assert_eq!(ids(&[next(&events)]), ["FE0702I"]);
    assert!(power_off(&se, &events, serving).is_empty());
}

#[test]
fn a_service_element_that_leaves_is_told_to_the_next() {
    let (fake, port, token, serving) = served();
    let mut leaving = opened(port, token.as_str());
    // It closes its half and reads until the CPC has closed the other.
    leaving.shutdown(std::net::Shutdown::Write).unwrap();
    loop {
        match read_frame(&mut leaving, MAX_FRAME) {
            Ok(_) => {}
            Err(ReadError::Closed) => break,
            Err(e) => panic!("{e}"),
        }
    }
    let proceed = Event::Console {
        device: 9,
        output: ConsoleOutput::Proceed(true),
    };
    fake.events.send(proceed.clone());
    let (se, events) = Remote::connect(port, token.as_str()).unwrap();
    let seen = [next(&events), next(&events), next(&events)];
    assert_eq!(ids(&seen[..1]), ["FE0704I"]);
    assert_eq!(seen[1], proceed);
    assert_eq!(ids(&seen[2..]), ["FE0702I"]);
    assert!(power_off(&se, &events, serving).is_empty());
}

#[test]
fn a_service_element_that_does_not_read_is_ended_and_its_events_kept() {
    let (fake, port, token, serving) = served();
    let mut idle = opened(port, token.as_str());
    // More than 64 MiB and what the sockets' buffers take.
    let big = "x".repeat(1 << 20);
    for i in 0..100 {
        fake.events
            .send(Event::Message(Message::info(1, format!("{i} {big}"))));
    }
    // The CPC ended the connection: what the socket's buffers took is
    // there, then the end.
    idle.set_read_timeout(Some(Duration::from_secs(20)))
        .unwrap();
    let mut written = 0;
    loop {
        match read_frame(&mut idle, MAX_FRAME) {
            Ok(bytes) => {
                if let FromCpcFrame::Known(FromCpc::Event(Event::Message(m))) =
                    decode_from_cpc(&bytes)
                {
                    written += usize::from(m.text.len() > 1000);
                }
            }
            Err(ReadError::Closed | ReadError::Truncated) => break,
            Err(e) => panic!("{e}"),
        }
    }
    let (se, events) = Remote::connect(port, token.as_str()).unwrap();
    let mut kept = 0;
    let mut said = Vec::new();
    loop {
        match next(&events) {
            Event::Message(m) if m.number == 1 => kept += 1,
            Event::Message(m) => {
                said.push(m.id());
                if m.number == 702 {
                    break;
                }
            }
            other => panic!("{other:?}"),
        }
    }
    assert_eq!(said, ["FE0705W", "FE0702I"]);
    // The one being written when the connection was ended may be lost.
    assert!(
        kept > 0 && written + kept <= 100 && written + kept >= 99,
        "{written} {kept}"
    );
    assert!(power_off(&se, &events, serving).is_empty());
}

#[test]
fn frames_of_the_service_element_that_are_not_frames_of_their_kind() {
    let (_fake, port, token, serving) = served();
    let mut s = opened(port, token.as_str());
    // An order of a newer Ferrite: refused.
    s.write_all(&raw(r#"{"Order":{"id":5,"kind":{"Gauge":{}}}}"#))
        .unwrap();
    let refused = loop {
        let bytes = read_frame(&mut s, MAX_FRAME).unwrap();
        match decode_from_cpc(&bytes) {
            FromCpcFrame::Known(FromCpc::Refused(r)) => break r,
            FromCpcFrame::Known(FromCpc::Event(_)) => {}
            other => panic!("{other:?}"),
        }
    };
    assert_eq!(refused.id, 5);
    assert!(refused.text.starts_with("FE0708E"), "{refused:?}");
    // Not a frame of its kind: the connection ends.
    s.write_all(&raw("[1,2]")).unwrap();
    assert!(matches!(
        read_frame(&mut s, MAX_FRAME),
        Err(ReadError::Closed)
    ));
    // A frame longer than the connection takes.
    let mut s = opened(port, token.as_str());
    s.write_all(&(MAX_FRAME as u32 + 1).to_be_bytes()).unwrap();
    loop {
        match read_frame(&mut s, MAX_FRAME) {
            Ok(_) => {}
            Err(ReadError::Closed) => break,
            Err(e) => panic!("{e}"),
        }
    }
    // The second connection was given the first's note; this one, its own.
    let (se, events) = Remote::connect(port, token.as_str()).unwrap();
    let seen = power_off(&se, &events, serving);
    assert_eq!(ids(&seen), ["FE0706E", "FE0702I"], "{seen:?}");
}

#[test]
fn what_the_service_element_does_with_frames_it_cannot_read_and_a_lost_connection() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let cpc = thread::spawn(move || {
        let (mut s, _) = listener.accept().unwrap();
        let open = read_frame(&mut s, MAX_OPENING).unwrap();
        assert_eq!(open, br#"{"Open":{"token":"t"}}"#);
        s.write_all(&frame(&FromCpc::Opened { lost: 2 }).unwrap())
            .unwrap();
        s.write_all(&raw(r#"{"Event":{"Gauge":{"cpu":0}}}"#))
            .unwrap();
        s.write_all(&raw(r#"{"Event":"Bell"}"#)).unwrap();
        let ok = FromCpc::Event(Event::Message(Message::info(1, "ok")));
        s.write_all(&frame(&ok).unwrap()).unwrap();
        let _ = read_frame(&mut s, MAX_FRAME).unwrap();
        s.write_all(&raw(r#"{"Reply":{"id":1,"kind":{"Gauges":[]}}}"#))
            .unwrap();
        let _ = read_frame(&mut s, MAX_FRAME).unwrap();
        // The CPC goes away with the second order out.
    });
    let (se, events) = Remote::connect(port, "t").unwrap();
    let unreadable = se.order(Order::new(1, OrderKind::Status)).unwrap_err();
    assert_eq!(unreadable.id, 1);
    assert!(unreadable.text.starts_with("FE0708E"), "{unreadable:?}");
    let lost = se.order(Order::new(2, OrderKind::Status)).unwrap_err();
    assert!(lost.text.starts_with("FE0711E"), "{lost:?}");
    cpc.join().unwrap();
    let seen = rest(&events);
    assert_eq!(
        ids(&seen),
        ["FE0709W", "FE0710W", "FE0001I", "FE0712E"],
        "{seen:?}"
    );
    assert!(matches!(se.ending(), Some(Ending::Lost(m)) if m.number == 712));
    let after = se.order(Order::new(3, OrderKind::Status)).unwrap_err();
    assert!(after.text.starts_with("FE0711E"), "{after:?}");
}

#[test]
fn a_cpc_that_sends_what_is_no_frame_ends_the_connection() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let cpc = thread::spawn(move || {
        let (mut s, _) = listener.accept().unwrap();
        let _ = read_frame(&mut s, MAX_OPENING).unwrap();
        s.write_all(&frame(&FromCpc::Opened { lost: 0 }).unwrap())
            .unwrap();
        // A reply to an order not out.
        s.write_all(
            &frame(&FromCpc::Reply(Reply {
                id: 7,
                kind: ReplyKind::Hello {
                    version: 1,
                    cpus: 1,
                    console: None,
                    tn3270: None,
                },
            }))
            .unwrap(),
        )
        .unwrap();
        let mut rest = Vec::new();
        let _ = s.read_to_end(&mut rest);
    });
    let (se, events) = Remote::connect(port, "t").unwrap();
    let seen = rest(&events);
    assert_eq!(ids(&seen), ["FE0706E"], "{seen:?}");
    assert!(matches!(se.ending(), Some(Ending::Lost(m)) if m.number == 706));
    drop(se);
    cpc.join().unwrap();
}

#[test]
fn no_cpc_answers() {
    // Nothing listens.
    let port = TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let m = Remote::connect(port, "t").err().unwrap();
    assert_eq!(m.id(), "FE0713E");
    // Another program on a port a dead CPC left: no opening in time.
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let started = Instant::now();
    let m = Remote::connect(port, "t").err().unwrap();
    assert_eq!(m.id(), "FE0713E");
    assert!(m.text.contains("within 5 seconds"), "{m}");
    assert!(started.elapsed() >= Duration::from_millis(4900));
    drop(listener);
    // No files.
    let dir = std::env::temp_dir().join(format!("ferrite-control-nocpc-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let m = Remote::open(&Files::of(&dir).unwrap()).err().unwrap();
    assert_eq!(m.id(), "FE0713E");
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn opened_through_the_files() {
    let dir = std::env::temp_dir().join(format!("ferrite-control-files-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let files = Files::of(&dir).unwrap();
    let server = Server::bind().unwrap();
    files.write(server.port(), server.token()).unwrap();
    let fake = Arc::new(Fake {
        events: server.events(),
        hold: Mutex::new(None),
        holding: Mutex::new(false),
        off: Mutex::new(false),
    });
    let cpc = Arc::clone(&fake);
    let serving = thread::spawn(move || server.serve(&*cpc));
    let (se, events) = Remote::open(&files).unwrap();
    let hello = se
        .order(Order::new(1, OrderKind::Hello { version: 1 }))
        .unwrap();
    assert_eq!(
        hello.kind,
        ReplyKind::Hello {
            version: 1,
            cpus: 1,
            console: None,
            tn3270: None,
        }
    );
    assert_eq!(ids(&power_off(&se, &events, serving)), ["FE0702I"]);
    files.remove().unwrap();
    std::fs::remove_dir_all(&dir).unwrap();
}

/// A fake CPC served, with what ends the serving without a power-off.
fn served_stoppable() -> (Arc<Fake>, u16, Token, Stopper, Receiver<()>) {
    let server = Server::bind().unwrap();
    let fake = Arc::new(Fake {
        events: server.events(),
        hold: Mutex::new(None),
        holding: Mutex::new(false),
        off: Mutex::new(false),
    });
    let (port, token, stopper) = (server.port(), server.token().clone(), server.stopper());
    let cpc = Arc::clone(&fake);
    let (done, served) = mpsc::channel();
    thread::spawn(move || {
        server.serve(&*cpc);
        let _ = done.send(());
    });
    (fake, port, token, stopper, served)
}

/// Whether the serving has ended, within 20 seconds.
fn serving_ends(served: &Receiver<()>) -> bool {
    served.recv_timeout(Duration::from_secs(20)).is_ok()
}

/// A CPC that its process powers off, as on a signal (D183): the service
/// element gets what was sent before, then the end of its connection,
/// without a power-off's reply; the server returns, and opens no
/// connection after; without a service element it returns at once.
#[test]
fn a_cpc_powered_off_by_its_process_ends_the_serving() {
    let (fake, port, token, stopper, served) = served_stoppable();
    let (se, events) = Remote::connect(port, token.as_str()).unwrap();
    assert_eq!(ids(&[next(&events)]), ["FE0702I"]);
    fake.events
        .send(Event::Message(Message::info(1, "powered off")));
    stopper.stop();
    let seen = rest(&events);
    assert!(
        matches!(&seen[..], [Event::Message(m), Event::Message(end)]
            if m.text == "powered off" && end.id() == "FE0712E"),
        "{seen:?}"
    );
    assert!(serving_ends(&served));
    assert!(
        matches!(se.ending(), Some(Ending::Lost(_))),
        "{:?}",
        se.ending()
    );
    assert!(Remote::connect(port, token.as_str()).is_err());
    // A second stop does nothing.
    stopper.stop();

    let (_fake, _port, _token, stopper, served) = served_stoppable();
    stopper.stop();
    assert!(serving_ends(&served));
}

/// A service element that leaves while the end waits to be written to it
/// (it reads nothing, and the sockets' buffers are full): the serving
/// ends all the same.
#[test]
fn a_service_element_that_leaves_during_the_end_does_not_hold_it() {
    let (fake, port, token, stopper, served) = served_stoppable();
    let idle = opened(port, token.as_str());
    // More than the sockets' buffers take, less than ends a connection
    // that does not read.
    let big = "x".repeat(1 << 20);
    for i in 0..30 {
        fake.events
            .send(Event::Message(Message::info(1, format!("{i} {big}"))));
    }
    stopper.stop();
    drop(idle);
    assert!(serving_ends(&served));
}

/// A service element that orders the power-off and leaves before its
/// reply is written (it reads nothing, and the sockets' buffers are full):
/// the serving ends all the same.
#[test]
fn a_service_element_that_leaves_before_the_power_off_s_reply_does_not_hold_it() {
    let (fake, port, token, _stopper, served) = served_stoppable();
    let mut idle = opened(port, token.as_str());
    let big = "x".repeat(1 << 20);
    for i in 0..30 {
        fake.events
            .send(Event::Message(Message::info(1, format!("{i} {big}"))));
    }
    idle.write_all(&frame(&ToCpc::Order(Order::new(9, OrderKind::PowerOff))).unwrap())
        .unwrap();
    let until = Instant::now() + Duration::from_secs(20);
    while !*fake.off.lock().unwrap() {
        assert!(Instant::now() < until, "no power-off");
        thread::sleep(Duration::from_millis(5));
    }
    drop(idle);
    assert!(serving_ends(&served));
}

/// Whether `act` ends within 20 seconds, on a thread of its own.
fn ends(act: impl FnOnce() + Send + 'static) -> bool {
    let (done, ended) = mpsc::channel();
    thread::spawn(move || {
        act();
        let _ = done.send(());
    });
    serving_ends(&ended)
}

/// A CPC process that hangs: it opened the connection, and then neither
/// answers nor closes it. The service element closes its end all the same,
/// on Windows too, where a shutdown does not end a read that waits.
#[test]
fn a_cpc_that_hangs_does_not_hold_the_service_element() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let cpc = thread::spawn(move || {
        let (mut s, _) = listener.accept().unwrap();
        read_frame(&mut s, MAX_OPENING).unwrap();
        s.write_all(&frame(&FromCpc::Opened { lost: 0 }).unwrap())
            .unwrap();
        s
    });
    let (se, events) = Remote::connect(port, "token").unwrap();
    let hangs = cpc.join().unwrap();
    // Its reader waits.
    thread::sleep(Duration::from_millis(100));
    assert!(ends(move || drop(se)));
    // The end is the service element's own: no message of a loss.
    assert_eq!(ids(&rest(&events)), [""; 0]);
    drop(hangs);
}

/// A service element that hangs: it neither sends nor closes. The serving
/// ends all the same. So it does beside one that did not read either, with
/// a write to it that waited, once another took the CPC over from it.
#[test]
fn a_service_element_that_hangs_does_not_hold_the_end() {
    let (_fake, port, token, stopper, served) = served_stoppable();
    let hangs = opened(port, token.as_str());
    stopper.stop();
    assert!(serving_ends(&served));
    drop(hangs);

    let (fake, port, token, stopper, served) = served_stoppable();
    let hangs = opened(port, token.as_str());
    let big = "x".repeat(1 << 20);
    for i in 0..30 {
        fake.events
            .send(Event::Message(Message::info(1, format!("{i} {big}"))));
    }
    // Its writer waits for room.
    thread::sleep(Duration::from_millis(100));
    let (se, events) = Remote::connect(port, token.as_str()).unwrap();
    stopper.stop();
    assert!(serving_ends(&served));
    drop((se, events, hangs));
}
