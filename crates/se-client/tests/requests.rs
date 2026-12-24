//! The client's requests against a fake SE on duplexes in memory, and
//! one against a listener on the loopback.

mod fake;

use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, mpsc};
use std::thread;
use std::time::Duration;

use fake::{Fake, Peer};
use ferrite_se_api::{Method, ProblemType, Version};
use ferrite_se_client::{ApiToken, Client, Error, Options, Request, Tcp};

const VERSION: &str = r#"{"versions":["v1"],"ferrite":"0.9.0","instance":"a1"}"#;

/// The SE's token the clients present (D248).
const TOKEN: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

fn client(fake: &Arc<Fake>) -> Client {
    Client::new(
        fake.clone(),
        Options {
            acting_user: Some("oper".into()),
            token: ApiToken::parse(TOKEN),
            read_timeout: Duration::from_secs(5),
            ..Options::default()
        },
    )
}

#[test]
fn gets_share_one_connection_kept_alive() {
    let fake = Fake::new(|mut peer: Peer| {
        while let Some((head, body)) = peer.request() {
            assert_eq!(head.method, "GET");
            assert_eq!(head.headers.get("host"), Some("127.0.0.1:9950"));
            assert_eq!(head.headers.get("ferrite-acting-user"), Some("oper"));
            assert_eq!(
                head.headers.get("authorization"),
                Some(format!("Bearer {TOKEN}").as_str())
            );
            assert_eq!(head.headers.get("ferrite-request-id"), None);
            assert_eq!(head.headers.get("content-length"), None);
            assert!(body.is_empty());
            peer.json(VERSION);
        }
    });
    let c = client(&fake);
    for _ in 0..3 {
        let v = c.version().unwrap();
        assert_eq!(v.instance, "a1");
    }
    let r = c.send(Request::get("/api/version")).unwrap();
    assert_eq!(r.event_sequence(), Some(7));
    assert_eq!(r.request_id, None);
    assert_eq!(fake.connects(), 1);
}

#[test]
fn a_chunked_answer_and_an_interim_one() {
    let fake = Fake::new(|mut peer: Peer| {
        while peer.request().is_some() {
            peer.raw(b"HTTP/1.1 103 Early Hints\r\nLink: </x>\r\n\r\n");
            peer.raw(b"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nTransfer-Encoding: chunked\r\n\r\n");
            let (a, b) = VERSION.split_at(10);
            peer.raw(
                format!("{:x}\r\n{a}\r\n{:x}\r\n{b}\r\n0\r\n\r\n", a.len(), b.len()).as_bytes(),
            );
        }
    });
    let c = client(&fake);
    assert_eq!(c.version().unwrap().versions, ["v1"]);
    assert_eq!(c.version().unwrap().ferrite, "0.9.0");
    assert_eq!(fake.connects(), 1);
}

#[test]
fn a_post_goes_on_a_new_connection_with_its_request_id() {
    let (tx, rx) = mpsc::channel();
    let fake = Fake::new(move |mut peer: Peer| {
        while let Some((head, body)) = peer.request() {
            let id = head.headers.get("ferrite-request-id").map(str::to_owned);
            tx.send((peer.number, head.method.clone(), id, body.clone()))
                .unwrap();
            match head.method.as_str() {
                "POST" => {
                    let content_type = head.headers.get("content-type");
                    if body.is_empty() {
                        assert_eq!(head.headers.get("content-length"), Some("0"));
                        assert_eq!(content_type, None);
                    } else {
                        assert_eq!(content_type, Some("application/json"));
                    }
                    peer.answer(
                        202,
                        &[("Location", "/api/v1/jobs/3")],
                        "application/json",
                        b"{}",
                    );
                }
                _ => peer.json(VERSION),
            }
        }
    });
    let c = client(&fake);
    c.version().unwrap();
    let r = c
        .send(
            Request::new(Method::Post, "/api/v1/cpcs/C/activate")
                .json(&serde_json::json!({"profile": "P"}))
                .unwrap(),
        )
        .unwrap();
    assert_eq!(r.status, 202);
    assert_eq!(r.location(), Some("/api/v1/jobs/3"));
    let id = r.request_id.clone().unwrap();
    assert!(ferrite_se_api::is_request_id(&id));
    // The POST's connection is the one kept now.
    c.version().unwrap();
    // A caller's own id, and a POST without a body.
    let r = c
        .send(Request::new(Method::Post, "/api/v1/cpcs/C/stop").request_id("hmc-7"))
        .unwrap();
    assert_eq!(r.request_id.as_deref(), Some("hmc-7"));
    let seen: Vec<_> = rx.try_iter().collect();
    let numbers: Vec<_> = seen.iter().map(|s| s.0).collect();
    assert_eq!(numbers, [1, 2, 2, 3]);
    assert_eq!(seen[1].2.as_deref(), Some(id.as_str()));
    assert_eq!(seen[1].3, br#"{"profile":"P"}"#);
    assert_eq!(seen[3].2.as_deref(), Some("hmc-7"));
    assert!(seen[3].3.is_empty());
    assert_eq!(fake.connects(), 3);
}

#[test]
fn a_get_is_sent_again_where_the_kept_connection_was_closed() {
    let fake = Fake::new(|mut peer: Peer| {
        // Each connection answers one request, keeps the connection as
        // the client may, then closes it: the SE's idle time-out.
        if peer.request().is_some() {
            peer.json(VERSION);
        }
    });
    let c = client(&fake);
    c.version().unwrap();
    thread::sleep(Duration::from_millis(50));
    c.version().unwrap();
    assert_eq!(fake.connects(), 2);
}

#[test]
fn a_post_without_an_answer_is_not_sent_again() {
    let posts = Arc::new(AtomicUsize::new(0));
    let seen = posts.clone();
    let fake = Fake::new(move |mut peer: Peer| {
        if let Some((head, _)) = peer.request() {
            if head.method == "POST" {
                seen.fetch_add(1, Ordering::SeqCst);
                // Taken, and the connection lost before the answer.
                return;
            }
            peer.json(VERSION);
        }
    });
    let c = client(&fake);
    let e = c
        .send(Request::new(Method::Post, "/api/v1/cpcs/C/load").request_id("load-1"))
        .unwrap_err();
    match &e {
        Error::NoAnswer { request_id, .. } => assert_eq!(request_id.as_deref(), Some("load-1")),
        e => panic!("{e:?}"),
    }
    assert!(e.outcome_unknown());
    thread::sleep(Duration::from_millis(50));
    assert_eq!(posts.load(Ordering::SeqCst), 1);
    assert_eq!(fake.connects(), 1);
}

#[test]
fn a_silent_se_times_out_with_the_outcome_unknown() {
    let fake = Fake::new(|mut peer: Peer| while peer.request().is_some() {});
    let c = Client::new(
        fake.clone(),
        Options {
            read_timeout: Duration::from_millis(100),
            ..Options::default()
        },
    );
    let e = c
        .send(Request::new(Method::Put, "/api/v1/cpcs/C/settings"))
        .unwrap_err();
    let Error::NoAnswer { request_id, cause } = e else {
        panic!("{e:?}")
    };
    assert!(request_id.is_some());
    assert!(
        ferrite_se_client::transport::is_timeout(&cause),
        "{cause:?}"
    );
}

#[test]
fn not_sent() {
    let fake = Fake::new(|_| {});
    let c = client(&fake);
    fake.refuse.store(true, Ordering::SeqCst);
    assert!(matches!(c.version(), Err(Error::NotSent(_))));
    fake.refuse.store(false, Ordering::SeqCst);
    for r in [
        Request::get("/api/version").header("Host", "x"),
        Request::get("/api/version").request_id("not one"),
        Request::get("/api/version").header("Bad Name", "x"),
        Request::get("/api/version").header("X", "a\r\nb"),
    ] {
        assert!(matches!(c.send(r), Err(Error::NotSent(_))));
    }
    assert_eq!(fake.connects(), 0);
}

#[test]
fn an_error_status_with_its_problem() {
    let fake = Fake::new(|mut peer: Peer| {
        while let Some((head, _)) = peer.request() {
            match head.target.as_str() {
                "/api/v1/cpcs/C/load" => peer.answer(
                    409,
                    &[],
                    "application/problem+json",
                    br#"{"type":"urn:ferrite:problem:object-busy","title":"Busy","status":409,"job":"5"}"#,
                ),
                "/api/v1/cpcs/C/images/C/stop" => peer.answer(
                    502,
                    &[],
                    "application/problem+json",
                    br#"{"type":"urn:ferrite:problem:outcome-unknown","title":"Outcome unknown","status":502}"#,
                ),
                _ => peer.answer(404, &[], "text/plain", b"no"),
            }
        }
    });
    let c = client(&fake);
    let e = c
        .send(Request::new(Method::Post, "/api/v1/cpcs/C/load"))
        .unwrap_err();
    assert_eq!(e.problem_type(), Some(ProblemType::ObjectBusy));
    let Error::Status {
        status: 409,
        problem: Some(p),
    } = &e
    else {
        panic!("{e:?}")
    };
    assert_eq!(p.job.as_deref(), Some("5"));
    assert_eq!(e.to_string(), "409: Busy");
    assert!(!e.outcome_unknown());
    let e = c.send(Request::get("/api/v1/nothing")).unwrap_err();
    assert!(
        matches!(
            e,
            Error::Status {
                status: 404,
                problem: None
            }
        ),
        "{e:?}"
    );
    // The POST's connection stays for the next request.
    assert_eq!(fake.connects(), 1);
    // The SE's own "unknown": its order to the CPC process went out and
    // the connection to it ended (D240 Q4).
    let e = c
        .send(Request::new(Method::Post, "/api/v1/cpcs/C/images/C/stop"))
        .unwrap_err();
    assert_eq!(e.problem_type(), Some(ProblemType::OutcomeUnknown));
    assert!(e.outcome_unknown());
    assert!(matches!(e, Error::Status { status: 502, .. }), "{e:?}");
}

#[test]
fn an_answer_against_the_api() {
    let fake = Fake::new(|mut peer: Peer| {
        while let Some((head, _)) = peer.request() {
            match head.target.as_str() {
                "/a" => peer.json("[1, 2]"),
                "/b" => peer.raw(b"HTTP/1.1 200 OK\r\nContent-Length: 10\r\n\r\nshort"),
                "/c" => peer.raw(b"HTTP/1.1 101 Switching Protocols\r\n\r\n"),
                _ => peer.raw(b"HTTP/1.0 200 OK\r\n\r\n"),
            }
        }
    });
    // "/b" waits for the bytes that do not come.
    let c = Client::new(
        fake.clone(),
        Options {
            read_timeout: Duration::from_millis(200),
            ..Options::default()
        },
    );
    assert!(matches!(
        c.get::<Version>("/a"),
        Err(Error::Invalid { status: 200, .. })
    ));
    let e = c
        .send(Request::get("/b").header("Accept", "x"))
        .unwrap_err();
    assert!(matches!(e, Error::Invalid { status: 200, .. }), "{e:?}");
    let e = c.send(Request::get("/c")).unwrap_err();
    assert!(matches!(e, Error::Invalid { status: 101, .. }), "{e:?}");
    let e = c.send(Request::get("/d")).unwrap_err();
    assert!(
        matches!(
            e,
            Error::NoAnswer {
                request_id: None,
                ..
            }
        ),
        "{e:?}"
    );
}

#[test]
fn over_tcp_on_the_loopback_and_a_peer_that_stops_answering() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap().to_string();
    let host = address.clone();
    let server = thread::spawn(move || {
        // The first connection answers one GET; the second takes a POST
        // and says nothing more.
        for answer in [true, false] {
            let (mut s, _) = listener.accept().unwrap();
            let mut got = Vec::new();
            let mut buf = [0; 1024];
            while !got.ends_with(b"\r\n\r\n") {
                let n = s.read(&mut buf).unwrap();
                assert!(n > 0);
                got.extend_from_slice(&buf[..n]);
            }
            let text = String::from_utf8(got).unwrap();
            assert!(text.contains(&format!("\r\nHost: {host}\r\n")), "{text}");
            if answer {
                write!(
                    s,
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{VERSION}",
                    VERSION.len()
                )
                .unwrap();
            }
            thread::sleep(Duration::from_millis(400));
        }
    });
    let c = Client::new(
        Arc::new(Tcp::new(address)),
        Options {
            read_timeout: Duration::from_millis(200),
            ..Options::default()
        },
    );
    assert_eq!(c.version().unwrap().instance, "a1");
    let e = c
        .send(Request::new(Method::Post, "/api/v1/cpcs/C/start"))
        .unwrap_err();
    assert!(e.outcome_unknown(), "{e:?}");
    server.join().unwrap();
}
