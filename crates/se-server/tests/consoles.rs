//! The consoles and the TN3270 tunnel through the SE (D241 Q2 to Q4):
//! `listConsoles` of a CPC process of the SE's version, of the version
//! before (and its `console-read` events, without the count typed
//! ahead), of versions it does not speak, and of one whose connection is
//! lost; the TN3270 server's address in getCpc; the tunnel's 409 before
//! the upgrade, and its bytes both ways with a server that echoes them.

mod common;

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::Ordering;
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

use common::*;
use ferrite_control::{self as control, Backend, ConsoleOutput, ConsoleState, Event};
use ferrite_http::ws;
use ferrite_se_api::ServerFrame;
use serde_json::{Value, json};

const CONSOLES: &str = "/api/v1/cpcs/TEST/consoles";
const TUNNEL: &str = "/api/v1/cpcs/TEST/tn3270";

/// Waits until `check` holds of the SE's consoles.
fn consoles_until(se: &Se, check: impl Fn(&Value) -> bool) -> Value {
    let end = Instant::now() + Duration::from_secs(10);
    loop {
        let g = se.get(CONSOLES);
        assert_eq!(g.status(), 200);
        if check(&g.body) {
            return g.body;
        }
        assert!(Instant::now() < end, "consoles: {}", g.body);
        thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn the_consoles_of_a_cpc_process_as_it_says_them() {
    let se = se("consoles");
    *se.fakes.tn3270.lock().unwrap() = Some("127.0.0.1:3270".into());
    assert_eq!(se.get(CONSOLES).body, json!([]));
    assert!(se.cpc().get("tn3270").is_none());
    assert_eq!(se.reset()["state"], "succeeded");
    let fake = se.fakes.last();
    *fake.consoles.lock().unwrap() = vec![
        integrated(),
        ConsoleState {
            device: 0x01F,
            device_type: "1052".into(),
            backend: Backend::Telnet,
            read_waiting: true,
            typed_ahead: 2,
            connected: Some(true),
        },
    ];
    assert_eq!(
        se.get(CONSOLES).body,
        json!([
            {"device": "009", "type": "3215", "backend": "integrated",
             "read_waiting": false, "typed_ahead": 0},
            {"device": "01F", "type": "1052", "backend": "telnet",
             "read_waiting": true, "typed_ahead": 2, "connected": true},
        ])
    );
    let cpc = se.cpc();
    assert_eq!(cpc["cpc_protocol"], json!(control::VERSION));
    assert_eq!(cpc["tn3270"], json!({"address": "127.0.0.1:3270"}));
    // Without its connection, the integrated console as the SE knows it.
    fake.emit(Event::Console {
        device: 0x009,
        output: ConsoleOutput::Proceed(true),
    });
    consoles_until(&se, |c| c[0]["typed_ahead"] == 0);
    fake.lose();
    consoles_until(&se, |c| {
        *c == json!([{"device": "009", "backend": "integrated", "read_waiting": true}])
    });
    assert_eq!(se.state(), "status-check");
    assert!(se.cpc().get("tn3270").is_none());
}

#[test]
fn a_cpc_process_of_the_version_before() {
    let se = se("consoles-v2");
    se.fakes
        .protocol
        .store(control::VERSION - 1, Ordering::SeqCst);
    assert_eq!(se.reset()["state"], "succeeded");
    let cpc = se.cpc();
    assert_eq!(cpc["state"], "not-operating");
    assert_eq!(cpc["cpc_protocol"], json!(control::VERSION - 1));
    // The version before has the consoles (version 2, D241); this CPC
    // has no TN3270 server.
    assert!(cpc.get("tn3270").is_none());
    assert_eq!(
        se.get(CONSOLES).body,
        json!([{"device": "009", "type": "3215", "backend": "integrated",
                "read_waiting": false, "typed_ahead": 0}])
    );
    assert!(
        se.fakes
            .last()
            .given()
            .iter()
            .any(|o| matches!(o, control::OrderKind::Consoles))
    );
    // It tells the count typed ahead (version 5), which the console's
    // `console-read` events have.
    let mut s = se.stream();
    s.send(&json!({"type": "subscribe", "topics": ["console"]}));
    assert!(matches!(s.frame(), ServerFrame::Subscribed(_)));
    se.fakes.last().emit(Event::Console {
        device: 0x009,
        output: ConsoleOutput::Proceed(true),
    });
    let read = s.event().console_read.unwrap();
    assert_eq!((read.waiting, read.typed_ahead), (Some(true), Some(0)));
    let g = se.upgrade(TUNNEL).err();
    assert_eq!(g, Some((409, Some("wrong-state".into()))));
    // Versions the SE does not speak: the next, and the first (D242 Q5).
    for (name, version) in [("consoles-next", control::VERSION + 1), ("consoles-v1", 1)] {
        let se = se_with(name, &[], None);
        se.fakes.protocol.store(version, Ordering::SeqCst);
        se.reset();
        assert_eq!(se.state(), "incompatible", "{version}");
        // Its version is known by the words of its refusal alone, which
        // the message gives (FE0808E).
        assert!(se.cpc().get("cpc_protocol").is_none(), "{version}");
        let told = se.get("/api/v1/cpcs/TEST/hardware-messages").body;
        assert_eq!(told[0]["id"], "FE0808E", "{told}");
        let (own, before) = (control::VERSION, control::VERSION - 1);
        assert_eq!(
            told[0]["text"],
            json!(format!(
                "the CPC process does not take version {before} or {own} of the control \
                 connection, those of this SE (the service element speaks version {own} of the \
                 control interface, the CPC version {version}); only power off is offered"
            ))
        );
        assert_eq!(se.get(CONSOLES).body, json!([]));
    }
    // One that answers with a version the SE does not speak, and one whose
    // connection ends at the hello.
    let (own, before) = (control::VERSION, control::VERSION - 1);
    let answers = format!(
        "the CPC process speaks version {ANSWERS_EACH} of the control connection, this SE \
         {before} and {own}; only power off is offered"
    );
    let ends = "the connection to the CPC process ended before the process told its version of \
                the control connection; only power off is offered";
    for (name, version, protocol, text) in [
        (
            "consoles-answers",
            ANSWERS_EACH,
            json!(ANSWERS_EACH),
            &*answers,
        ),
        ("consoles-ends", ENDS_AT_HELLO, Value::Null, ends),
    ] {
        let se = se_with(name, &[], None);
        se.fakes.protocol.store(version, Ordering::SeqCst);
        se.reset();
        assert_eq!(se.cpc()["cpc_protocol"], protocol, "{name}");
        let told = se.get("/api/v1/cpcs/TEST/hardware-messages").body;
        assert_eq!(told[0]["id"], "FE0808E", "{told}");
        assert_eq!(told[0]["text"], text);
    }
}

/// A TN3270 server that echoes what it is sent and ends when told; the
/// address its client came from.
fn echo() -> (u16, mpsc::Receiver<String>, mpsc::Sender<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let (said, heard) = mpsc::channel();
    let (end, ended) = mpsc::channel::<()>();
    thread::spawn(move || {
        loop {
            let mut session: TcpStream = listener.accept().unwrap().0;
            said.send(format!("from {}", session.peer_addr().unwrap().ip()))
                .unwrap();
            session
                .set_read_timeout(Some(Duration::from_millis(20)))
                .unwrap();
            let mut buf = [0; 64];
            loop {
                if ended.try_recv().is_ok() {
                    // No session after this one's end.
                    drop(listener);
                    drop(session);
                    said.send("ended".into()).unwrap();
                    return;
                }
                match session.read(&mut buf) {
                    Ok(0) => {
                        said.send("end of file".into()).unwrap();
                        break;
                    }
                    Ok(n) => session.write_all(&buf[..n]).unwrap(),
                    Err(_) => {}
                }
            }
        }
    });
    (port, heard, end)
}

fn heard(r: &mpsc::Receiver<String>) -> String {
    r.recv_timeout(Duration::from_secs(10)).unwrap()
}

#[test]
fn the_tunnel_carries_a_session_both_ways() {
    let se = se("tunnel");
    // No CPC process: 409 before the upgrade; the LU is not the query's.
    assert_eq!(
        se.upgrade(TUNNEL).err(),
        Some((409, Some("wrong-state".into())))
    );
    assert_eq!(
        se.upgrade(&format!("{TUNNEL}?lu=CONSOLE")).err(),
        Some((422, Some("invalid".into())))
    );
    let (port, server, end) = echo();
    // A wildcard bind, reached on the loopback.
    *se.fakes.tn3270.lock().unwrap() = Some(format!("0.0.0.0:{port}"));
    se.reset();
    assert_eq!(
        se.cpc()["tn3270"]["address"],
        json!(format!("0.0.0.0:{port}"))
    );
    let mut t = se.upgrade(TUNNEL).unwrap();
    assert_eq!(heard(&server), "from 127.0.0.1");
    // IAC DO TERMINAL-TYPE, and its echo.
    t.binary(b"\xff\xfd\x18");
    let mut got = Vec::new();
    while got.len() < 3 {
        match t.next() {
            ws::Message::Binary(b) => got.extend(b),
            other => panic!("not binary: {other:?}"),
        }
    }
    assert_eq!(got, b"\xff\xfd\x18");
    // The client's close ends the session.
    t.close();
    assert!(matches!(t.next(), ws::Message::Close(Some((1000, _)))));
    assert_eq!(heard(&server), "end of file");
    // A text message closes the tunnel with 1003.
    let mut t = se.upgrade(TUNNEL).unwrap();
    assert_eq!(heard(&server), "from 127.0.0.1");
    t.text("LOGON");
    assert!(matches!(t.next(), ws::Message::Close(Some((1003, _)))));
    assert_eq!(heard(&server), "end of file");
    // The session's end closes the tunnel with 1000.
    let mut t = se.upgrade(TUNNEL).unwrap();
    assert_eq!(heard(&server), "from 127.0.0.1");
    end.send(()).unwrap();
    assert_eq!(heard(&server), "ended");
    assert!(matches!(t.next(), ws::Message::Close(Some((1000, _)))));
    // A server that takes no session: 409.
    assert_eq!(
        se.upgrade(TUNNEL).err(),
        Some((409, Some("wrong-state".into())))
    );
}
