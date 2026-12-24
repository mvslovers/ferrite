//! TN3270 tunnels against a fake SE on duplexes in memory: bytes both
//! ways in binary messages, pings, the closes of either end, and what
//! the stream does not have.

mod fake;

use std::io::{ErrorKind, Read, Write};
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

use fake::{Fake, Peer};
use ferrite_http::head::Limits;
use ferrite_http::ws::{self, Message, Opcode};
use ferrite_se_api::ProblemType;
use ferrite_se_client::{Client, Error, Options};

const MS: Duration = Duration::from_millis(1);

fn options() -> Options {
    Options {
        ping_after: 100 * MS,
        dead_after: 400 * MS,
        ..Options::default()
    }
}

fn next<T>(rx: &mpsc::Receiver<T>) -> T {
    rx.recv_timeout(Duration::from_secs(5)).expect("in time")
}

#[test]
fn bytes_go_both_ways_and_the_clients_close_is_answered() {
    let (seen, reports) = mpsc::channel();
    let fake = Fake::new(move |mut peer: Peer| {
        let head = peer.upgrade().unwrap();
        seen.send(head.target.clone()).unwrap();
        // IAC DO TERMINAL-TYPE, split over two messages, a ping between.
        peer.frame(Opcode::Binary, b"\xff\xfd");
        peer.frame(Opcode::Ping, b"p");
        peer.frame(Opcode::Binary, b"\x18");
        seen.send(format!("{:?}", peer.message())).unwrap();
        seen.send(format!("{:?}", peer.message())).unwrap();
        seen.send(format!("{:?}", peer.message())).unwrap();
        peer.frame(Opcode::Close, &ws::close::NORMAL.to_be_bytes());
        seen.send(format!("closed {}", peer.closed())).unwrap();
    });
    let client = Client::new(fake.clone(), options());
    let mut tunnel = client.tn3270("MVS 1").unwrap();
    assert_eq!(next(&reports), "/api/v1/cpcs/MVS%201/tn3270");
    let mut got = [0; 3];
    tunnel.read_exact(&mut got).unwrap();
    assert_eq!(&got, b"\xff\xfd\x18");
    assert_eq!(next(&reports), "Ok(Pong([112]))");
    // IAC WILL TERMINAL-TYPE.
    tunnel.write_all(b"\xff\xfb\x18").unwrap();
    assert_eq!(next(&reports), "Ok(Binary([255, 251, 24]))");
    tunnel.close();
    assert_eq!(next(&reports), "Ok(Close(Some((1000, \"\"))))");
    assert_eq!(next(&reports), "closed true");
}

#[test]
fn halves_on_two_threads_and_a_close_the_se_does_not_answer() {
    let (seen, reports) = mpsc::channel();
    let fake = Fake::new(move |mut peer: Peer| {
        peer.upgrade().unwrap();
        while let Ok(m) = peer.message() {
            let close = matches!(m, Message::Close(_));
            seen.send(m).unwrap();
            if close {
                // No answer: the client ends by itself.
                thread::sleep(Duration::from_secs(5));
                return;
            }
        }
    });
    let client = Client::new(fake.clone(), options());
    let (mut reader, mut writer) = client.tn3270("MVS1").unwrap().split();
    let blocked = thread::spawn(move || {
        let mut buf = [0; 16];
        let start = Instant::now();
        (reader.read(&mut buf).map_err(|e| e.kind()), start.elapsed())
    });
    writer.write_all(b"\x7d\x40\x40").unwrap();
    assert_eq!(next(&reports), Message::Binary(b"\x7d\x40\x40".to_vec()));
    // The reader pings the quiet SE meanwhile.
    assert_eq!(next(&reports), Message::Ping(Vec::new()));
    let closed = Instant::now();
    writer.close().unwrap();
    assert_eq!(next(&reports), Message::Close(Some((1000, String::new()))));
    let (read, _) = blocked.join().unwrap();
    assert_eq!(read, Ok(0));
    let waited = closed.elapsed();
    assert!((1900 * MS..3000 * MS).contains(&waited), "{waited:?}");
    assert_eq!(
        writer.write(b"x").map_err(|e| e.kind()),
        Err(ErrorKind::NotConnected)
    );
}

#[test]
fn the_ses_close_ends_the_reader_and_is_answered() {
    let (seen, reports) = mpsc::channel();
    let fake = Fake::new(move |mut peer: Peer| {
        peer.upgrade().unwrap();
        peer.frame(Opcode::Binary, b"bye");
        peer.frame(Opcode::Close, &ws::close::GOING_AWAY.to_be_bytes());
        seen.send(format!("{:?}", peer.message())).unwrap();
        seen.send(format!("closed {}", peer.closed())).unwrap();
    });
    let client = Client::new(fake.clone(), options());
    let mut tunnel = client.tn3270("MVS1").unwrap();
    let mut got = Vec::new();
    tunnel.read_to_end(&mut got).unwrap();
    assert_eq!(got, b"bye");
    assert_eq!(next(&reports), "Ok(Close(Some((1001, \"\"))))");
    assert_eq!(next(&reports), "closed true");
}

#[test]
fn a_silent_se_fails_the_read_and_a_text_message_closes_with_1003() {
    let (seen, reports) = mpsc::channel();
    let fake = Fake::new(move |mut peer: Peer| {
        peer.upgrade().unwrap();
        if peer.number == 1 {
            // The ping is read and not answered.
            seen.send(format!("{:?}", peer.message())).unwrap();
            seen.send(format!("closed {}", peer.closed())).unwrap();
        } else {
            peer.text("{}");
            seen.send(format!("{:?}", peer.message())).unwrap();
        }
    });
    let client = Client::new(fake.clone(), options());
    let mut tunnel = client.tn3270("MVS1").unwrap();
    let start = Instant::now();
    let e = tunnel.read(&mut [0; 8]).unwrap_err();
    assert_eq!(e.kind(), ErrorKind::TimedOut);
    assert!(start.elapsed() >= 390 * MS, "{:?}", start.elapsed());
    assert_eq!(next(&reports), "Ok(Ping([]))");
    assert_eq!(next(&reports), "closed true");
    let mut tunnel = client.tn3270("MVS1").unwrap();
    let e = tunnel.read(&mut [0; 8]).unwrap_err();
    assert_eq!(e.kind(), ErrorKind::InvalidData);
    assert_eq!(next(&reports), "Ok(Close(Some((1003, \"\"))))");
}

#[test]
fn a_write_beyond_the_message_limit_goes_in_several_messages() {
    let (seen, reports) = mpsc::channel();
    let fake = Fake::new(move |mut peer: Peer| {
        peer.upgrade().unwrap();
        while let Ok(Message::Binary(data)) = peer.message() {
            seen.send(data.len()).unwrap();
        }
    });
    let client = Client::new(
        fake.clone(),
        Options {
            limits: Limits {
                message: 1000,
                ..Limits::DEFAULT
            },
            ..options()
        },
    );
    let mut tunnel = client.tn3270("MVS1").unwrap();
    tunnel.write_all(&[0x40; 2500]).unwrap();
    let sizes: Vec<_> = (0..3).map(|_| next(&reports)).collect();
    assert_eq!(sizes, [1000, 1000, 500]);
}

#[test]
fn a_refused_upgrade_is_the_ses_error() {
    let fake = Fake::new(|mut peer: Peer| {
        while let Some((head, _)) = peer.request() {
            // A CPC without its process or its TN3270 server is 409
            // before the upgrade (D241 Q4).
            let (status, kind) = if head.target.contains("/NONE/") {
                (404, "not-found")
            } else {
                (409, "wrong-state")
            };
            let body = format!(r#"{{"type":"urn:ferrite:problem:{kind}","status":{status}}}"#);
            peer.answer(status, &[], "application/problem+json", body.as_bytes());
        }
    });
    let client = Client::new(fake.clone(), options());
    for (cpc, status, kind) in [
        ("NONE", 404, ProblemType::NotFound),
        ("MVSCE", 409, ProblemType::WrongState),
    ] {
        match client.tn3270(cpc) {
            Err(e @ Error::Status { .. }) => {
                assert!(matches!(e, Error::Status { status: s, .. } if s == status));
                assert_eq!(e.problem_type(), Some(kind));
            }
            Err(other) => panic!("{other:?}"),
            Ok(_) => panic!("opened"),
        }
    }
}
