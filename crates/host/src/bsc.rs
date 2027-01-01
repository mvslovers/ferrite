//! The other end of a 2703 BSC line over TCP: a connection is the line's
//! call, and the line's characters cross it as the program wrote them, as
//! Hercules carries a BSC line (its published README.COMMADPT): no SYN, pad
//! or block check, DLE doubled in transparent text
//! ([`ferrite_devices::ibm2703::bsc`]). So the other end can be another
//! Ferrite, a Hercules or a station program.
//!
//! - A line with a port takes the connections that come to it while it
//!   answers ([`Line::answers`]: a switched line whose Enable waits, a
//!   leased line without its call); any other is closed at once.
//! - A leased line with an address calls it while it has no call, and
//!   again every [`RETRY`] while the other end is not there.
//! - A switched line with the Autocall feature makes the call of a Dial
//!   to the address of its digits; one that cannot be made in [`DIALING`]
//!   is a Dial no one answers.
//! - A connection that ends is the other end hanging up; this side
//!   hanging up (Disable on a switched line, a reset) closes it.

use std::io::{self, Read, Write};
use std::net::{Shutdown, TcpListener, TcpStream, ToSocketAddrs};
use std::sync::Arc;
use std::thread;
use std::time::Duration;

use ferrite_devices::ibm2703::{Call, Line};

use crate::listen::{self, Door};

/// How long a leased line waits before it calls its other end again.
pub const RETRY: Duration = Duration::from_secs(1);

/// The longest a connection for a call may take: a leased line's.
pub const CONNECTING: Duration = Duration::from_secs(5);

/// The longest a connection for a Dial may take (the Dial's own timer is
/// 40 seconds, GA27-2703-2 p. 57).
pub const DIALING: Duration = Duration::from_secs(30);

/// How a line reaches its other end.
#[derive(Debug, Default)]
pub struct Endpoints {
    /// The connections that come here are calls.
    pub listen: Vec<TcpListener>,
    /// A leased line's other end, at `host:port`, called while there is
    /// no call.
    pub connect: Option<String>,
    /// The line makes the calls of its Dials (the Autocall feature).
    pub dial: bool,
}

/// Serves `line` through `endpoints`, on threads of their own. `tell` gets
/// the text when a port can take no connection.
pub fn serve(
    line: Arc<Line>,
    endpoints: Endpoints,
    tell: impl Fn(String) + Clone + Send + 'static,
) {
    for listener in endpoints.listen {
        let line = Arc::clone(&line);
        let mut door = Door::new(listener, tell.clone());
        thread::spawn(move || {
            loop {
                let (stream, _) = door.accept();
                match line.call() {
                    Some(call) => {
                        if let Err(e) = carry(call, stream) {
                            door.failed(&e);
                        }
                    }
                    // A call there, or a switched line that does not
                    // answer now: as a busy signal.
                    None => drop(stream),
                }
            }
        });
    }
    if let Some(address) = endpoints.connect {
        let line = Arc::clone(&line);
        thread::spawn(move || {
            loop {
                if line.answers()
                    && let Some(stream) = connect(&address, CONNECTING)
                    && let Some(call) = line.call()
                {
                    // Without a thread it is called again.
                    let _ = carry(call, stream);
                }
                thread::sleep(RETRY);
            }
        });
    }
    if endpoints.dial {
        thread::spawn(move || {
            loop {
                let Some(address) = line.wait_dial(Duration::from_secs(3600)) else {
                    continue;
                };
                match connect(&address, DIALING) {
                    Some(stream) => match line.dialed() {
                        // Without a thread the call has ended.
                        Some(call) => drop(carry(call, stream)),
                        // The Dial is over (Halt I/O, its timer).
                        None => drop(stream),
                    },
                    None => line.dial_failed(),
                }
            }
        });
    }
}

/// The connection to `address`, if it can be made in `timeout`.
fn connect(address: &str, timeout: Duration) -> Option<TcpStream> {
    address
        .to_socket_addrs()
        .ok()?
        .find_map(|a| TcpStream::connect_timeout(&a, timeout).ok())
}

/// Carries `call` over `stream` until one of them ends.
///
/// # Errors
///
/// The host's, as without a thread: the other end is hung up then.
pub fn carry(call: Call, stream: TcpStream) -> io::Result<()> {
    let _ = stream.set_nodelay(true);
    let mut reading = match stream.try_clone() {
        Ok(reading) => reading,
        Err(e) => {
            call.end();
            return Err(e);
        }
    };
    let call = Arc::new(call);
    let (sending, ending) = (Arc::clone(&call), Arc::clone(&call));
    let mut writing = stream;
    let started = listen::start("line sender", move || {
        loop {
            let sent = sending.wait(Duration::from_millis(500));
            // A connection that cannot be written ends its read too, which
            // ends the call.
            if !sent.characters.is_empty() {
                let _ = writing.write_all(&sent.characters);
            }
            if sent.ended {
                // Also ends the read of the other thread.
                let _ = writing.shutdown(Shutdown::Both);
                return;
            }
        }
    });
    let started = started.and_then(|()| {
        listen::start("line receiver", move || {
            let mut buf = [0u8; 4096];
            loop {
                match reading.read(&mut buf) {
                    Ok(0) | Err(_) => {
                        // The other end hung up (or this side did: then the
                        // call is over already and this does nothing).
                        call.end();
                        return;
                    }
                    Ok(n) => {
                        call.receive(&buf[..n]);
                    }
                }
            }
        })
    });
    // Without a thread the other end is hung up.
    if started.is_err() {
        ending.end();
    }
    started
}

#[cfg(test)]
mod tests {
    use super::*;
    use ferrite_ccw::{DataTransfer, Device, unit};
    use ferrite_devices::ibm2703::bsc::ebcdic::*;
    use ferrite_devices::ibm2703::{FLOOR, Ibm2703, Pace, Signal, TerminalControl};
    use std::time::Instant;

    const END: u8 = unit::CHANNEL_END | unit::DEVICE_END;

    /// The data of one command, as the channel would move it.
    struct Data {
        out: Vec<u8>,
        stored: Vec<u8>,
        count: usize,
    }

    impl DataTransfer for Data {
        fn fetch(&mut self, buf: &mut [u8]) -> usize {
            let n = self.peek(buf);
            self.out.drain(..n);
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
            let n = buf.len().min(self.out.len());
            buf[..n].copy_from_slice(&self.out[..n]);
            n
        }
    }

    /// Runs a command on the line as the channel does, at a time far
    /// enough on for a Write's, waiting up to five seconds for what it
    /// waits for: its status and what it stored.
    fn command(d: &mut Ibm2703, code: u8, out: &[u8], count: usize) -> (u8, Vec<u8>) {
        let mut data = Data {
            out: out.to_vec(),
            stored: Vec::new(),
            count,
        };
        let mut status = d.execute(code, &mut data);
        if status == 0 {
            assert!(d.waiting());
            d.timer(0);
            let end = Instant::now() + Duration::from_secs(5);
            loop {
                d.timer(FLOOR);
                if !d.waiting() {
                    break;
                }
                assert!(Instant::now() < end, "command {code:02X} still waits");
                thread::sleep(Duration::from_millis(5));
            }
            status = d.execute(code, &mut data);
        }
        (status, data.stored)
    }

    /// Reads from `client` until `want` has come, up to five seconds.
    fn expect(client: &mut TcpStream, want: &[u8]) -> Vec<u8> {
        client
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        let mut got = Vec::new();
        let mut buf = [0u8; 256];
        while !got.windows(want.len()).any(|w| w == want) {
            match client.read(&mut buf) {
                Ok(0) | Err(_) => break,
                Ok(n) => got.extend_from_slice(&buf[..n]),
            }
        }
        got
    }

    /// Whether `client` was closed by the other end, within five
    /// seconds.
    fn closed(client: &mut TcpStream) -> bool {
        client
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        matches!(client.read(&mut [0u8; 16]), Ok(0))
    }

    fn line(switched: bool, autocall: bool) -> (Arc<Line>, Ibm2703) {
        let signal: Signal = Arc::new(|| {});
        let l = Line::new(switched, Pace::Host, signal);
        let d = Ibm2703::new(Arc::clone(&l), TerminalControl::Bsc { autocall });
        (l, d)
    }

    fn listener() -> (TcpListener, u16) {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        (l, port)
    }

    /// Waits up to five seconds for `f`.
    fn until(mut f: impl FnMut() -> bool) {
        let end = Instant::now() + Duration::from_secs(5);
        while !f() {
            assert!(Instant::now() < end);
            thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn a_leased_line_that_takes_its_call() {
        let (l, mut d) = line(false, false);
        let (listen, port) = listener();
        serve(
            Arc::clone(&l),
            Endpoints {
                listen: vec![listen],
                ..Endpoints::default()
            },
            |_| {},
        );
        assert_eq!(command(&mut d, 0x27, &[], 1).0, END);
        let mut other = TcpStream::connect(("127.0.0.1", port)).unwrap();
        until(|| l.connected());
        // A second connection is refused.
        let mut second = TcpStream::connect(("127.0.0.1", port)).unwrap();
        assert!(closed(&mut second));
        // The line's characters both ways, as they are.
        other.write_all(&[ENQ]).unwrap();
        assert_eq!(command(&mut d, 0x02, &[], 256), (END, vec![ENQ]));
        let block = [DLE, STX, 0xC1, DLE, 0xC2];
        assert_eq!(command(&mut d, 0x01, &block, 5).0, END);
        assert_eq!(command(&mut d, 0x01, &[DLE, ETX], 2).0, END);
        let want = [DLE, STX, 0xC1, DLE, DLE, 0xC2, DLE, ETX];
        assert_eq!(expect(&mut other, &want), want);
        // Disable keeps a leased line's call.
        assert_eq!(command(&mut d, 0x2F, &[], 1).0, END);
        assert!(l.connected());
        // The other end hangs up: the next command is told; another call
        // comes.
        drop(other);
        until(|| !l.connected());
        assert_eq!(command(&mut d, 0x27, &[], 1).0, END);
        assert_eq!(command(&mut d, 0x01, &[ENQ], 1).0, END | unit::UNIT_CHECK);
        let mut other = TcpStream::connect(("127.0.0.1", port)).unwrap();
        until(|| l.connected());
        assert_eq!(command(&mut d, 0x01, &[EOT], 1).0, END);
        assert_eq!(expect(&mut other, &[EOT]), [EOT]);
    }

    #[test]
    fn a_leased_line_that_calls() {
        let (l, mut d) = line(false, false);
        let (other, port) = listener();
        serve(
            Arc::clone(&l),
            Endpoints {
                connect: Some(format!("127.0.0.1:{port}")),
                ..Endpoints::default()
            },
            |_| {},
        );
        let (mut a, _) = other.accept().unwrap();
        until(|| l.connected());
        // While it has its call it calls no more.
        other.set_nonblocking(true).unwrap();
        thread::sleep(RETRY * 2);
        assert!(other.accept().is_err());
        other.set_nonblocking(false).unwrap();
        assert_eq!(command(&mut d, 0x27, &[], 1).0, END);
        a.write_all(&[DLE, ACK0]).unwrap();
        assert_eq!(command(&mut d, 0x02, &[], 256), (END, vec![DLE, ACK0]));
        // The other end goes away and comes back: the line calls again.
        // The new call can come within a millisecond of the end of the
        // old one (the line calls while it has no call), too soon to see
        // the line without its call; a new connection shows both.
        let old = a.peer_addr().unwrap();
        drop(a);
        let begun = Instant::now();
        let (mut a, new) = other.accept().unwrap();
        assert_ne!(new, old);
        assert!(begun.elapsed() < Duration::from_secs(10));
        until(|| l.connected());
        // A new call has nothing to tell.
        assert_eq!(command(&mut d, 0x01, &[ENQ], 1).0, END);
        assert_eq!(expect(&mut a, &[ENQ]), [ENQ]);
    }

    #[test]
    fn a_switched_line_answers_and_hangs_up() {
        let (l, mut d) = line(true, false);
        let (listen, port) = listener();
        serve(
            Arc::clone(&l),
            Endpoints {
                listen: vec![listen],
                ..Endpoints::default()
            },
            |_| {},
        );
        // No Enable waits: the call is refused.
        let mut early = TcpStream::connect(("127.0.0.1", port)).unwrap();
        assert!(closed(&mut early));
        let mut data = Data {
            out: Vec::new(),
            stored: Vec::new(),
            count: 1,
        };
        assert_eq!(d.execute(0x27, &mut data), 0);
        assert!(d.waiting());
        let mut other = TcpStream::connect(("127.0.0.1", port)).unwrap();
        until(|| !d.waiting());
        assert_eq!(d.execute(0x27, &mut data), END);
        other.write_all(&[STX, 0xC1, ETX]).unwrap();
        assert_eq!(command(&mut d, 0x02, &[], 256), (END, vec![STX, 0xC1, ETX]));
        // Disable hangs up: the connection closes.
        assert_eq!(command(&mut d, 0x2F, &[], 1).0, END);
        assert!(closed(&mut other));
    }

    #[test]
    fn a_dial() {
        let (l, mut d) = line(true, true);
        let (other, port) = listener();
        serve(
            Arc::clone(&l),
            Endpoints {
                dial: true,
                ..Endpoints::default()
            },
            |_| {},
        );
        let digits = |port: u16| -> Vec<u8> {
            let mut v = vec![1, 2, 7, 0xD, 0, 0xD, 0, 0xD, 1, 0xD];
            v.extend(port.to_string().bytes().map(|c| c - b'0'));
            v.push(0xC);
            v
        };
        let d1 = digits(port);
        let n = d1.len();
        let t = thread::spawn(move || {
            let (mut a, _) = other.accept().unwrap();
            a.write_all(&[DLE, ACK0]).unwrap();
            let got = expect(&mut a, &[EOT]);
            (got, closed(&mut a))
        });
        assert_eq!(command(&mut d, 0x29, &d1, n).0, END);
        assert!(l.connected());
        assert_eq!(command(&mut d, 0x02, &[], 256), (END, vec![DLE, ACK0]));
        assert_eq!(command(&mut d, 0x01, &[EOT], 1).0, END);
        assert_eq!(command(&mut d, 0x2F, &[], 1).0, END);
        assert_eq!(t.join().unwrap(), (vec![EOT], true));
        // No one at the address: the Dial ends with timeout.
        let d2 = digits(crate::free_port::free_port());
        let n = d2.len();
        assert_eq!(command(&mut d, 0x29, &d2, n).0, END | unit::UNIT_CHECK);
    }

    #[test]
    fn no_address() {
        assert!(connect("nowhere.invalid:1", CONNECTING).is_none());
        assert!(connect("no port", CONNECTING).is_none());
    }
}
