//! The TN3270 tunnel (`tn3270Tunnel`, D241 Q2 and Q4): a WebSocket whose
//! binary messages carry the Telnet byte stream of one TN3270(E) session
//! with the CPC's TN3270 server, unchanged both ways. The SE parses no
//! Telnet: the client names its LU in its own negotiation, TN3270E's
//! CONNECT or `@` in the terminal type, as on the TN3270 port, and the
//! server sees the SE's loopback address as its client's.
//!
//! A text message closes the tunnel with 1003. The SE pings a client it
//! has not heard from for [`PING_EVERY`], and closes the tunnel of one
//! silent for [`ANSWER_WITHIN`]. The server's end of the session closes
//! the WebSocket with 1000; the client's close ends the session.

use std::io::{self, BufReader, Read, Write};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, Shutdown, SocketAddr, TcpStream, ToSocketAddrs};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use ferrite_http::head::Limits;
use ferrite_http::ws::{self, FrameWriter, MessageReader, Role, WsError, close};
use ferrite_se_api::{Problem, ProblemType};

use super::{ANSWER_WITHIN, Bound, Heard, PING_EVERY, Timed, WRITE_WITHIN, reason};
use crate::problem;
use crate::socket::Socket;

/// How long the SE waits for the TN3270 server to take a session.
const CONNECT_WITHIN: Duration = Duration::from_secs(10);
/// The most bytes of the session one binary message carries.
const CHUNK: usize = 16 << 10;

/// Where the SE reaches a server bound at `bound`: a wildcard bind on the
/// loopback of its family (D241 Q4).
pub(super) fn reach(bound: SocketAddr) -> SocketAddr {
    let ip = match bound.ip() {
        IpAddr::V4(ip) if ip.is_unspecified() => IpAddr::V4(Ipv4Addr::LOCALHOST),
        IpAddr::V6(ip) if ip.is_unspecified() => IpAddr::V6(Ipv6Addr::LOCALHOST),
        ip => ip,
    };
    SocketAddr::new(ip, bound.port())
}

/// A session with the TN3270 server bound at `address`, as the CPC
/// process's hello said it: 409 `wrong-state` where it takes none.
pub(super) fn connect(address: &str) -> Result<TcpStream, Problem> {
    let refused = |e: io::Error| {
        problem(
            ProblemType::WrongState,
            409,
            format!("the CPC's TN3270 server on {address} takes no session: {e}"),
        )
    };
    let mut last = io::Error::new(io::ErrorKind::NotFound, "no address");
    for a in address.to_socket_addrs().map_err(refused)?.map(reach) {
        match TcpStream::connect_timeout(&a, CONNECT_WITHIN) {
            Ok(session) => {
                let _ = session.set_nodelay(true);
                let _ = session.set_write_timeout(Some(WRITE_WITHIN));
                return Ok(session);
            }
            Err(e) => last = e,
        }
    }
    Err(refused(last))
}

/// The tunnel's WebSocket writer, which both directions share.
struct Out {
    stream: Mutex<Socket>,
    writer: FrameWriter,
    /// The SE's close is sent: nothing follows it.
    closed: AtomicBool,
}

impl Out {
    /// Writes a frame, unless the SE's close is sent.
    fn send(&self, frame: impl FnOnce(&FrameWriter, &mut Socket) -> io::Result<()>) -> bool {
        let mut w = self.stream.lock().unwrap_or_else(PoisonError::into_inner);
        !self.closed.load(Ordering::SeqCst) && frame(&self.writer, &mut w).is_ok()
    }

    /// Sends the SE's close, once: whether this one sent it.
    fn close(&self, code: u16, why: &str) -> bool {
        let mut w = self.stream.lock().unwrap_or_else(PoisonError::into_inner);
        if self.closed.swap(true, Ordering::SeqCst) {
            return false;
        }
        let _ = self.writer.close(&mut *w, code, &reason(why));
        true
    }
}

/// Relays the session `session` over the WebSocket read by `r` and
/// written to `w`, until either end closes; the client's messages are
/// read here, the session's bytes on a thread of their own.
pub(super) fn relay(mut r: BufReader<Timed>, w: &mut Socket, session: Socket) {
    r.get_mut().bound = Bound::Each(ANSWER_WITHIN);
    let out = Arc::new(Out {
        stream: Mutex::new(w.clone()),
        writer: FrameWriter::new(Role::Server),
        closed: AtomicBool::new(false),
    });
    let heard = Arc::new(Heard::new());
    let server_side = {
        let (out, heard, mut from_server) = (Arc::clone(&out), Arc::clone(&heard), session.clone());
        thread::Builder::new()
            .name("tn3270-tunnel".into())
            .spawn(move || to_client(&mut from_server, &out, &heard))
            .ok()
    };
    let mut to_server = session;
    let mut reader = MessageReader::new(Role::Server, &Limits::DEFAULT);
    loop {
        let message = reader.read(&mut r);
        if message.is_ok() {
            heard.now();
        }
        match message {
            Ok(ws::Message::Binary(bytes)) => {
                if to_server.write_all(&bytes).is_err() {
                    out.close(close::NORMAL, "the TN3270 session ended");
                    break;
                }
            }
            Ok(ws::Message::Text(_)) => {
                out.close(close::UNSUPPORTED, "a text message on the TN3270 tunnel");
                break;
            }
            Ok(ws::Message::Ping(payload)) => {
                out.send(|f, w| f.pong(w, &payload));
            }
            Ok(ws::Message::Pong(_)) => {}
            Ok(ws::Message::Close(_)) => {
                out.close(close::NORMAL, "");
                break;
            }
            Err(WsError::Io(e))
                if matches!(
                    e.kind(),
                    io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
                ) =>
            {
                out.close(
                    close::NORMAL,
                    &format!("no answer within {} s", ANSWER_WITHIN.as_secs()),
                );
                break;
            }
            Err(e) => {
                match e.close_code() {
                    Some(code) => out.close(code, &e.to_string()),
                    None => out.closed.swap(true, Ordering::SeqCst),
                };
                break;
            }
        }
    }
    let _ = to_server.shutdown(Shutdown::Both);
    if let Some(server_side) = server_side {
        let _ = server_side.join();
    }
    let _ = w.shutdown(Shutdown::Both);
}

/// The session's bytes to the client as binary messages, and a ping when
/// the client has been quiet for [`PING_EVERY`] since the last one; the
/// session's end closes the WebSocket with 1000.
fn to_client(session: &mut Socket, out: &Out, heard: &Heard) {
    let mut buf = vec![0; CHUNK];
    let mut pinged = Instant::now();
    loop {
        let due = heard.due(pinged, PING_EVERY);
        if due.is_zero() {
            if !out.send(|f, w| f.ping(w, b"")) {
                break;
            }
            pinged = Instant::now();
            continue;
        }
        let _ = session.set_read_timeout(Some(due));
        match session.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => {
                if !out.send(|f, w| f.binary(w, &buf[..n])) {
                    break;
                }
            }
            Err(e)
                if matches!(
                    e.kind(),
                    io::ErrorKind::WouldBlock
                        | io::ErrorKind::TimedOut
                        | io::ErrorKind::Interrupted
                ) => {}
            Err(_) => break,
        }
    }
    if out.close(close::NORMAL, "the TN3270 session ended") {
        // The client's close follows; its connection ends after it.
        let _ = out
            .stream
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .shutdown(Shutdown::Write);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_wildcard_bind_is_reached_on_the_loopback_of_its_family() {
        let at = |s: &str| reach(s.parse().unwrap()).to_string();
        assert_eq!(at("0.0.0.0:3270"), "127.0.0.1:3270");
        assert_eq!(at("[::]:3270"), "[::1]:3270");
        assert_eq!(at("192.0.2.7:3270"), "192.0.2.7:3270");
        assert_eq!(at("[::1]:3270"), "[::1]:3270");
    }
}
