//! The SE's end ends its clients' connections, though a process that the
//! SE started runs on, as its CPC process does: no such process holds one.
//!
//! The test starts itself as the SE, and that itself as the process that
//! runs on, so that it needs nothing but itself on any host. Its place is
//! a real Windows, where a socket's `try_clone` is inherited; Wine and Unix
//! inherit none.

mod common;

use std::io::{BufRead, BufReader, ErrorKind, Read, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream};
use std::process::{Command, Stdio};
use std::thread;
use std::time::Duration;

use common::{Fake, se_with};

const ROLE: &str = "FERRITE_TEST_ROLE";
const PORT: &str = "FERRITE_TEST_PORT";

/// This test in the role `role`, which reaches the test on `port`.
fn itself(role: &str, port: u16) -> Command {
    let mut c = Command::new(std::env::current_exe().unwrap());
    c.args(["--exact", "the_se_s_end_ends_its_connections"])
        .env(ROLE, role)
        .env(PORT, port.to_string())
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    c
}

/// The connection to the test from a process of its, which reads from it
/// what to do next.
fn to_the_test() -> (u16, BufReader<TcpStream>) {
    let port = std::env::var(PORT).unwrap().parse().unwrap();
    let test = TcpStream::connect((Ipv4Addr::LOCALHOST, port)).unwrap();
    (port, BufReader::new(test))
}

/// The SE: tells the test its address and its token, starts the process
/// that runs on once it is told to, and ends once it is told to.
fn the_se() -> ! {
    let (port, mut test) = to_the_test();
    let (fake, _events) = Fake::new();
    let displays = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    *fake.tn3270.lock().unwrap() = Some(displays.local_addr().unwrap().to_string());
    let se = se_with("inherit", &[], Some(fake));
    let told = format!("{}\n{}\n{}\n", se.address, se.token, se._dir.0.display());
    test.get_mut().write_all(told.as_bytes()).unwrap();
    test.read_line(&mut String::new()).unwrap();
    itself("child", port).spawn().unwrap();
    test.read_line(&mut String::new()).unwrap();
    std::process::exit(0);
}

/// A client's connection on which the SE has answered `target` with
/// `status`.
fn client(at: SocketAddr, token: &str, target: &str, more: &str, status: &str) -> TcpStream {
    let mut c = TcpStream::connect(at).unwrap();
    c.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
    let request = format!(
        "GET {target} HTTP/1.1\r\nHost: {at}\r\nAuthorization: Bearer {token}\r\n{more}\r\n"
    );
    c.write_all(request.as_bytes()).unwrap();
    let mut head = [0; 12];
    c.read_exact(&mut head).unwrap();
    let head = String::from_utf8_lossy(&head);
    assert_eq!(head, format!("HTTP/1.1 {status}"), "{target}");
    c
}

#[test]
fn the_se_s_end_ends_its_connections() {
    match std::env::var(ROLE).as_deref() {
        Ok("se") => the_se(),
        Ok("child") => {
            // It ends with the test, which reads that it runs.
            let (_, mut test) = to_the_test();
            test.get_mut().write_all(b"runs\n").unwrap();
            let _ = test.read_line(&mut String::new());
            return;
        }
        _ => {}
    }
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let mut se = itself("se", listener.local_addr().unwrap().port())
        .spawn()
        .unwrap();
    let mut said = BufReader::new(listener.accept().unwrap().0);
    let mut line = || {
        let mut l = String::new();
        said.read_line(&mut l).unwrap();
        l.trim_end().to_string()
    };
    let (at, token, dir) = (line().parse().unwrap(), line(), line());
    let upgrade = "Connection: Upgrade\r\nUpgrade: websocket\r\nSec-WebSocket-Version: 13\r\n\
                   Sec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\n";
    let clients = [
        ("/api/v1/cpcs", "", "200"),
        ("/api/v1/events", upgrade, "101"),
        ("/api/v1/cpcs/TEST/tn3270", upgrade, "101"),
    ]
    .map(|(target, more, status)| (target, client(at, &token, target, more, status)));
    // The threads that serve the two WebSockets begin after the answer.
    thread::sleep(Duration::from_millis(300));
    said.get_mut().write_all(b"start the child\n").unwrap();
    let mut child = BufReader::new(listener.accept().unwrap().0);
    child.read_line(&mut String::new()).unwrap();
    said.get_mut().write_all(b"end\n").unwrap();
    se.wait().unwrap();
    let held: Vec<_> = clients
        .into_iter()
        .filter_map(|(target, mut c)| match c.read_to_end(&mut Vec::new()) {
            Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => {
                Some(target)
            }
            _ => None,
        })
        .collect();
    // The child has run until here: it did not end the connections itself.
    child
        .get_ref()
        .set_read_timeout(Some(Duration::from_millis(100)))
        .unwrap();
    let runs = child.read(&mut [0; 1]).unwrap_err();
    assert!(
        matches!(runs.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut),
        "{runs}"
    );
    drop(child);
    common::remove(std::path::Path::new(&dir));
    assert_eq!(held, [""; 0], "held by the process that runs on");
}
