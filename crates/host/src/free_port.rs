//! Ports for the tests.

use std::net::{Ipv4Addr, TcpListener, UdpSocket};
use std::sync::atomic::{AtomicU16, Ordering};

/// The ports given out: below the ones that Linux, macOS and Windows give
/// to a socket of their own choice, so that none of these gets one.
const FIRST: u16 = 20_000;
const PORTS: u16 = 12_000;

/// A port of this host that no socket has, TCP or UDP, given out once: a port that
/// the system chose and that is free again may be the next test's too, and
/// two pairs of partners on it disturb each other. Test programs that run
/// beside each other begin at different ports.
pub fn free_port() -> u16 {
    static NEXT: AtomicU16 = AtomicU16::new(0);
    let begin = (std::process::id() % 97) as u16 * 123;
    loop {
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        assert!(n < PORTS, "no free port");
        let port = FIRST + (begin + n) % PORTS;
        let at = (Ipv4Addr::LOCALHOST, port);
        if TcpListener::bind(at).is_ok() && UdpSocket::bind(at).is_ok() {
            return port;
        }
    }
}
