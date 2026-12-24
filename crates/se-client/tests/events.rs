//! The event stream against a fake SE on duplexes in memory, and one on
//! the loopback: subscription, resumption, pings, closes and the waits
//! between openings.

mod fake;

use std::io::BufReader;
use std::net::TcpListener;
use std::sync::atomic::Ordering;
use std::sync::{Arc, mpsc};
use std::thread;
use std::time::{Duration, Instant};

use fake::{Fake, Peer};
use ferrite_http::head::{Limits, read_request_head, write_response_head};
use ferrite_http::ws::{self, FrameWriter, Message, MessageReader, Opcode, Role};
use ferrite_se_api::{ClientFrame, DeviceNumber, EventType, ProblemType, Topic};
use ferrite_se_client::{ApiToken, Client, Error, Events, Item, Lost, Options, Tcp};

const MS: Duration = Duration::from_millis(1);

/// The SE's token the streams present (D248).
const TOKEN: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

fn options() -> Options {
    Options {
        acting_user: Some("oper".into()),
        token: ApiToken::parse(TOKEN),
        ping_after: 100 * MS,
        dead_after: 400 * MS,
        retry_first: 10 * MS,
        retry_max: 40 * MS,
        ..Options::default()
    }
}

/// A stream whose items come on a channel.
fn stream(client: &Client, topics: Vec<Topic>) -> (Events, mpsc::Receiver<Item>) {
    let (tx, rx) = mpsc::channel();
    let events = client
        .events(topics, move |item| {
            let _ = tx.send(item);
        })
        .unwrap();
    (events, rx)
}

fn next<T>(rx: &mpsc::Receiver<T>) -> T {
    rx.recv_timeout(Duration::from_secs(5)).expect("in time")
}

fn subscribed(sequence: u64, instance: &str, topics: &str) -> String {
    format!(
        r#"{{"type":"subscribed","sequence":{sequence},"instance":"{instance}","topics":[{topics}]}}"#
    )
}

fn event(kind: &str, sequence: u64) -> String {
    format!(r#"{{"type":"{kind}","sequence":{sequence},"time":"t","cpc":"C"}}"#)
}

/// The `subscribe` frame's topics, since and instance.
fn subscribe(frame: ClientFrame) -> (Vec<Topic>, Option<u64>, Option<String>) {
    match frame {
        ClientFrame::Subscribe(s) => (s.topics, s.since, s.instance),
        other => panic!("not a subscribe: {other:?}"),
    }
}

/// Holds a connection until the client ends it.
fn hold(peer: &mut Peer) {
    while let Ok(m) = peer.message() {
        if let Message::Close(_) = m {
            peer.frame(Opcode::Close, &ws::close::NORMAL.to_be_bytes());
            break;
        }
    }
}

#[test]
fn a_stream_subscribes_and_hands_on_its_frames_in_order() {
    let (seen, reports) = mpsc::channel();
    let fake = Fake::new(move |mut peer: Peer| {
        let head = peer.upgrade().unwrap();
        seen.send(format!(
            "{} {} {:?} {}",
            head.method,
            head.target,
            head.headers.get("ferrite-acting-user"),
            head.headers.get("authorization") == Some(&format!("Bearer {TOKEN}")),
        ))
        .unwrap();
        seen.send(format!("{:?}", subscribe(peer.client_frame())))
            .unwrap();
        peer.text(&subscribed(5, "a1", r#""status","console""#));
        peer.text(&event("console", 6));
        peer.text(&event("aurora", 7));
        peer.text(r#"{"type":"console","sequence":8}"#);
        peer.text(
            r#"{"type":"error","frame":"console-input","problem":{"type":"urn:ferrite:problem:not-found","status":404}}"#,
        );
        peer.frame(Opcode::Ping, b"hi");
        seen.send(format!("{:?}", peer.message())).unwrap();
        seen.send(format!("{:?}", peer.message())).unwrap();
        peer.frame(Opcode::Close, &ws::close::NORMAL.to_be_bytes());
        seen.send(format!("closed {}", peer.closed())).unwrap();
    });
    let client = Client::new(fake.clone(), options());
    let (events, rx) = stream(&client, vec![Topic::Status, Topic::Console]);
    assert_eq!(next(&reports), "GET /api/v1/events Some(\"oper\") true");
    assert_eq!(next(&reports), "([Status, Console], None, None)");
    match next(&rx) {
        Item::Subscribed {
            subscribed,
            read_state: true,
        } => assert_eq!(
            (subscribed.sequence, subscribed.instance.as_str()),
            (5, "a1")
        ),
        other => panic!("{other:?}"),
    }
    match next(&rx) {
        Item::Event(e) => assert_eq!((e.sequence, e.kind), (6, EventType::Console)),
        other => panic!("{other:?}"),
    }
    match next(&rx) {
        Item::Event(e) => assert_eq!(e.kind, EventType::Unknown("aurora".into())),
        other => panic!("{other:?}"),
    }
    assert!(matches!(next(&rx), Item::Unreadable { text, .. } if text.contains("\"sequence\":8")));
    match next(&rx) {
        Item::Refused(e) => {
            assert_eq!(e.frame.as_deref(), Some("console-input"));
            assert_eq!(e.problem.problem_type(), Some(ProblemType::NotFound));
        }
        other => panic!("{other:?}"),
    }
    assert_eq!(next(&reports), "Ok(Pong([104, 105]))");
    events.close();
    assert_eq!(next(&reports), "Ok(Close(Some((1000, \"\"))))");
    assert_eq!(next(&reports), "closed true");
    // The thread has ended, and its sink with it: no item for the close.
    assert!(rx.recv().is_err());
    assert_eq!(fake.connects(), 1);
}

#[test]
fn a_lost_stream_resumes_where_it_was_and_reads_again_after_a_gap() {
    let (seen, reports) = mpsc::channel();
    let fake = Fake::new(move |mut peer: Peer| {
        peer.upgrade().unwrap();
        seen.send((peer.number, subscribe(peer.client_frame())))
            .unwrap();
        match peer.number {
            1 => {
                peer.text(&subscribed(5, "a1", r#""status""#));
                peer.text(&event("status", 6));
            }
            2 => {
                peer.text(&subscribed(9, "a1", r#""status""#));
                for sequence in 7..=9 {
                    peer.text(&event("status", sequence));
                }
            }
            3 => {
                // The SE restarted: another instance.
                peer.text(&subscribed(3, "b2", r#""status""#));
                peer.text(
                    r#"{"type":"gap","sequence":3,"time":"t","cpc":"C","gap":{"reason":"instance"}}"#,
                );
            }
            _ => hold(&mut peer),
        }
        // The connection ends without a close.
    });
    let client = Client::new(fake.clone(), options());
    let (events, rx) = stream(&client, vec![Topic::Status]);
    let mut items = Vec::new();
    while items.len() < 11 {
        items.push(next(&rx));
    }
    let shown: Vec<String> = items
        .iter()
        .map(|item| match item {
            Item::Subscribed {
                subscribed,
                read_state,
            } => format!(
                "subscribed {} {} {read_state}",
                subscribed.instance, subscribed.sequence
            ),
            Item::Event(e) => format!("event {}", e.sequence),
            Item::Gap { sequence, gap } => {
                format!("gap {sequence} {:?}", gap.as_ref().map(|g| &g.reason))
            }
            Item::Dropped {
                cause: Lost::Failed(_),
                retry_in,
            } => {
                // Each opening answered with `subscribed` begins the waits
                // again from the first.
                assert!(*retry_in <= 10 * MS, "{retry_in:?}");
                "dropped".into()
            }
            other => panic!("{other:?}"),
        })
        .collect();
    assert_eq!(
        shown,
        [
            "subscribed a1 5 true",
            "event 6",
            "dropped",
            "subscribed a1 9 false",
            "event 7",
            "event 8",
            "event 9",
            "dropped",
            "subscribed b2 3 false",
            "gap 3 Some(Instance)",
            "dropped",
        ]
    );
    let opened: Vec<_> = (0..4).map(|_| next(&reports)).collect();
    assert_eq!(
        opened,
        [
            (1, (vec![Topic::Status], None, None)),
            (2, (vec![Topic::Status], Some(6), Some("a1".into()))),
            (3, (vec![Topic::Status], Some(9), Some("a1".into()))),
            (4, (vec![Topic::Status], Some(3), Some("b2".into()))),
        ]
    );
    events.close();
}

#[test]
fn a_stream_opened_since_an_event_resumes_from_it_as_one_opened_again() {
    let (seen, reports) = mpsc::channel();
    let fake = Fake::new(move |mut peer: Peer| {
        peer.upgrade().unwrap();
        seen.send((peer.number, subscribe(peer.client_frame())))
            .unwrap();
        match peer.number {
            1 => {
                peer.text(&subscribed(19, "a1", r#""jobs""#));
                peer.text(&event("job", 18));
                peer.text(&event("job", 19));
            }
            2 => {
                // The SE restarted meanwhile: another instance.
                peer.text(&subscribed(2, "b2", r#""jobs""#));
                peer.text(
                    r#"{"type":"gap","sequence":2,"time":"t","cpc":"C","gap":{"reason":"instance"}}"#,
                );
            }
            _ => hold(&mut peer),
        }
    });
    let client = Client::new(fake.clone(), options());
    let (tx, rx) = mpsc::channel();
    let events = client
        .events_since(vec![Topic::Jobs], "a1", 17, move |item| {
            let _ = tx.send(item);
        })
        .unwrap();
    let mut shown = Vec::new();
    while shown.len() < 7 {
        shown.push(match next(&rx) {
            Item::Subscribed {
                subscribed,
                read_state,
            } => format!(
                "subscribed {} {} {read_state}",
                subscribed.instance, subscribed.sequence
            ),
            Item::Event(e) => format!("event {}", e.sequence),
            Item::Gap { sequence, gap } => {
                format!("gap {sequence} {:?}", gap.as_ref().map(|g| &g.reason))
            }
            Item::Dropped { .. } => "dropped".into(),
            other => panic!("{other:?}"),
        });
    }
    assert_eq!(
        shown,
        [
            "subscribed a1 19 false",
            "event 18",
            "event 19",
            "dropped",
            "subscribed b2 2 false",
            "gap 2 Some(Instance)",
            "dropped",
        ]
    );
    let opened: Vec<_> = (0..3).map(|_| next(&reports)).collect();
    assert_eq!(
        opened,
        [
            (1, (vec![Topic::Jobs], Some(17), Some("a1".into()))),
            (2, (vec![Topic::Jobs], Some(19), Some("a1".into()))),
            (3, (vec![Topic::Jobs], Some(2), Some("b2".into()))),
        ]
    );
    events.close();
}

#[test]
fn a_quiet_se_is_pinged_and_one_that_stays_silent_dropped() {
    let (seen, reports) = mpsc::channel();
    let fake = Fake::new(move |mut peer: Peer| {
        peer.upgrade().unwrap();
        peer.client_frame();
        peer.text(&subscribed(1, "a1", r#""status""#));
        let start = Instant::now();
        if peer.number == 1 {
            // A ping comes after the quiet time; it is not answered.
            let m = peer.message();
            seen.send(format!("{m:?} {}", start.elapsed() >= 90 * MS))
                .unwrap();
            seen.send(format!("closed {}", peer.closed())).unwrap();
        } else {
            // Pongs keep the stream.
            while let Ok(m) = peer.message() {
                match m {
                    Message::Ping(p) => peer.frame(Opcode::Pong, &p),
                    Message::Close(_) => {
                        peer.frame(Opcode::Close, &ws::close::NORMAL.to_be_bytes());
                        break;
                    }
                    _ => {}
                }
            }
        }
    });
    let client = Client::new(fake.clone(), options());
    let (events, rx) = stream(&client, vec![Topic::Status]);
    assert!(matches!(next(&rx), Item::Subscribed { .. }));
    let start = Instant::now();
    assert_eq!(next(&reports), "Ok(Ping([])) true");
    assert!(matches!(
        next(&rx),
        Item::Dropped {
            cause: Lost::Silent,
            ..
        }
    ));
    assert!(start.elapsed() >= 350 * MS, "{:?}", start.elapsed());
    assert_eq!(next(&reports), "closed true");
    assert!(matches!(next(&rx), Item::Subscribed { .. }));
    // Four times the silence that drops a stream, its pings answered.
    match rx.recv_timeout(1600 * MS) {
        Err(mpsc::RecvTimeoutError::Timeout) => {}
        other => panic!("{other:?}"),
    }
    events.close();
    assert_eq!(fake.connects(), 2);
}

#[test]
fn the_ses_close_is_answered_and_a_binary_message_refused() {
    let (seen, reports) = mpsc::channel();
    let fake = Fake::new(move |mut peer: Peer| {
        peer.upgrade().unwrap();
        peer.client_frame();
        peer.text(&subscribed(1, "a1", r#""status""#));
        match peer.number {
            1 => {
                let mut payload = ws::close::GOING_AWAY.to_be_bytes().to_vec();
                payload.extend_from_slice(b"stopping");
                peer.frame(Opcode::Close, &payload);
            }
            2 => peer.frame(Opcode::Binary, b"\x00"),
            _ => return hold(&mut peer),
        }
        seen.send(format!("{:?}", peer.message())).unwrap();
        seen.send(format!("closed {}", peer.closed())).unwrap();
    });
    let client = Client::new(fake.clone(), options());
    let (events, rx) = stream(&client, vec![Topic::Status]);
    assert!(matches!(next(&rx), Item::Subscribed { .. }));
    match next(&rx) {
        Item::Dropped {
            cause: Lost::Closed(Some((1001, reason))),
            ..
        } => assert_eq!(reason, "stopping"),
        other => panic!("{other:?}"),
    }
    assert_eq!(next(&reports), "Ok(Close(Some((1001, \"\"))))");
    assert_eq!(next(&reports), "closed true");
    assert!(matches!(next(&rx), Item::Subscribed { .. }));
    assert!(matches!(
        next(&rx),
        Item::Dropped {
            cause: Lost::Protocol { code: 1003, .. },
            ..
        }
    ));
    assert_eq!(next(&reports), "Ok(Close(Some((1003, \"\"))))");
    assert_eq!(next(&reports), "closed true");
    events.close();
}

#[test]
fn a_stream_not_opened_waits_longer_each_time_up_to_the_longest() {
    let fake = Fake::new(|mut peer: Peer| {
        while peer.request().is_some() {
            peer.answer(
                403,
                &[],
                "application/problem+json",
                br#"{"type":"urn:ferrite:problem:origin-not-allowed","status":403}"#,
            );
        }
    });
    fake.refuse.store(true, Ordering::SeqCst);
    let client = Client::new(fake.clone(), options());
    let (events, rx) = stream(&client, vec![Topic::Status]);
    match next(&rx) {
        Item::Dropped {
            cause: Lost::Open(Error::NotSent(_)),
            retry_in,
        } => assert!((5 * MS..=10 * MS).contains(&retry_in), "{retry_in:?}"),
        other => panic!("{other:?}"),
    }
    fake.refuse.store(false, Ordering::SeqCst);
    for longest in [20, 40, 40, 40] {
        match next(&rx) {
            Item::Dropped {
                cause:
                    Lost::Open(Error::Status {
                        status: 403,
                        problem: Some(_),
                    }),
                retry_in,
            } => assert!(
                (longest / 2 * MS..=longest * MS).contains(&retry_in),
                "{retry_in:?} for {longest}"
            ),
            other => panic!("{other:?}"),
        }
    }
    events.close();
}

#[test]
fn topics_change_and_a_refused_change_leaves_those_in_effect() {
    let (seen, reports) = mpsc::channel();
    let fake = Fake::new(move |mut peer: Peer| {
        peer.upgrade().unwrap();
        seen.send(subscribe(peer.client_frame())).unwrap();
        if peer.number > 1 {
            return hold(&mut peer);
        }
        peer.text(&subscribed(1, "a1", r#""status""#));
        seen.send(subscribe(peer.client_frame())).unwrap();
        peer.text(&subscribed(5, "a1", r#""status","rate""#));
        seen.send(subscribe(peer.client_frame())).unwrap();
        peer.text(
            r#"{"type":"error","frame":"subscribe","problem":{"type":"urn:ferrite:problem:invalid","status":422}}"#,
        );
    });
    let client = Client::new(fake.clone(), options());
    let (events, rx) = stream(&client, vec![Topic::Status]);
    assert_eq!(next(&reports), (vec![Topic::Status], None, None));
    assert!(matches!(next(&rx), Item::Subscribed { .. }));
    events.subscribe(vec![Topic::Status, Topic::Rate]).unwrap();
    assert_eq!(
        next(&reports),
        (vec![Topic::Status, Topic::Rate], None, None)
    );
    match next(&rx) {
        // New topics: the client reads their state.
        Item::Subscribed {
            subscribed,
            read_state: true,
        } => assert_eq!(subscribed.topics, [Topic::Status, Topic::Rate]),
        other => panic!("{other:?}"),
    }
    let weather = Topic::Unknown("weather".into());
    events.subscribe(vec![weather.clone()]).unwrap();
    assert_eq!(next(&reports), (vec![weather], None, None));
    assert!(matches!(next(&rx), Item::Refused(e) if e.frame.as_deref() == Some("subscribe")));
    assert!(matches!(next(&rx), Item::Dropped { .. }));
    assert_eq!(
        next(&reports),
        (vec![Topic::Status, Topic::Rate], Some(5), Some("a1".into()))
    );
    events.close();
}

#[test]
fn console_input_goes_on_the_open_stream_and_not_while_it_is_lost() {
    let (seen, reports) = mpsc::channel();
    let fake = Fake::new(move |mut peer: Peer| {
        peer.upgrade().unwrap();
        peer.client_frame();
        peer.text(&subscribed(1, "a1", r#""console""#));
        seen.send(peer.client_frame()).unwrap();
        hold(&mut peer);
    });
    fake.refuse.store(true, Ordering::SeqCst);
    let client = Client::new(fake.clone(), options());
    let (events, rx) = stream(&client, vec![Topic::Console]);
    assert!(matches!(next(&rx), Item::Dropped { .. }));
    assert!(matches!(
        events.console_input(DeviceNumber("009".into()), "d a"),
        Err(Error::NotSent(_))
    ));
    fake.refuse.store(false, Ordering::SeqCst);
    while !matches!(next(&rx), Item::Subscribed { .. }) {}
    events
        .console_input(DeviceNumber("009".into()), "d a")
        .unwrap();
    match next(&reports) {
        ClientFrame::ConsoleInput(f) => {
            assert_eq!((f.device.0.as_str(), f.text.as_str()), ("009", "d a"))
        }
        other => panic!("{other:?}"),
    }
    events.close();
}

#[test]
fn close_ends_a_stream_that_waits_to_be_opened_again_at_once() {
    let fake = Fake::new(|_| {});
    fake.refuse.store(true, Ordering::SeqCst);
    let client = Client::new(
        fake.clone(),
        Options {
            retry_first: Duration::from_secs(10),
            retry_max: Duration::from_secs(10),
            ..options()
        },
    );
    let (events, rx) = stream(&client, vec![Topic::Status]);
    assert!(
        matches!(next(&rx), Item::Dropped { retry_in, .. } if retry_in >= Duration::from_secs(5))
    );
    let start = Instant::now();
    drop(events);
    assert!(
        start.elapsed() < Duration::from_secs(1),
        "{:?}",
        start.elapsed()
    );
    assert!(rx.recv().is_err());
}

#[test]
fn a_stream_over_tcp_on_the_loopback() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap().to_string();
    let se = thread::spawn(move || {
        let (stream, _) = listener.accept().unwrap();
        let mut writer = stream.try_clone().unwrap();
        let mut reader = BufReader::new(stream);
        let head = read_request_head(&mut reader, &Limits::DEFAULT).unwrap();
        let host = head.headers.get("host").map(str::to_owned);
        write_response_head(&mut writer, &ws::accept(&head).unwrap()).unwrap();
        let mut messages = MessageReader::new(Role::Server, &Limits::DEFAULT);
        let Message::Text(text) = messages.read(&mut reader).unwrap() else {
            panic!("not text")
        };
        let out = FrameWriter::new(Role::Server);
        out.text(&mut writer, &subscribed(2, "a1", r#""status""#))
            .unwrap();
        out.text(&mut writer, &event("status", 3)).unwrap();
        let close = messages.read(&mut reader).unwrap();
        out.close(&mut writer, ws::close::NORMAL, "").unwrap();
        (host, text, close)
    });
    let client = Client::new(Arc::new(Tcp::new(&address)), options());
    let (events, rx) = stream(&client, vec![Topic::Status]);
    assert!(matches!(next(&rx), Item::Subscribed { .. }));
    assert!(matches!(next(&rx), Item::Event(e) if e.sequence == 3));
    events.close();
    let (host, text, close) = se.join().unwrap();
    assert_eq!(host.as_deref(), Some(address.as_str()));
    assert_eq!(text, r#"{"type":"subscribe","topics":["status"]}"#);
    assert_eq!(close, Message::Close(Some((1000, String::new()))));
    assert!(rx.recv().is_err());
}
