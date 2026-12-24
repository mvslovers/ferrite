//! The TCP side of a CTCT address (D76): one connection per address, as
//! Hercules' CTCT has it ([REC]: docs/recordings.md). At the start
//! the address connects from its port `lport` (bound as the source port)
//! to the partner `rhost:rport`; if that fails, it listens on `lport` and
//! takes only a connection that comes from `rhost:rport`, any other is
//! closed. What comes on the connection goes to the pair
//! ([`Pair::deliver`]); what the program writes goes out as it is, by a
//! thread of its own, so that sending never waits for the network.
//!
//! When the connection is lost (the partner closed it, or reset it, or a
//! read or write failed), the pair is told ([`Pair::lost`]: what the
//! program's commands see then is Hercules'), and the address listens on
//! `lport` again for a new connection from `rhost:rport` (Hercules stays
//! without a connection).
//!
//! While it has no connection it does not only listen: about every second
//! ([`AGAIN`]) it connects once more, as the partner may listen only. A
//! partner's own first connect fails on macOS while the old connection of
//! its port waits out its time, and Hercules connects once and then listens
//! for good. The listener is closed for the connect, since both have
//! `lport`; the partner's connect that comes meanwhile is refused, or, when
//! the two cross, makes the one connection that the two ports can have
//! (TCP's simultaneous open). The time varies, so that two sides that began
//! together do not go on missing each other. A connection that ends soon
//! after it was made makes the next wait longer, up to a minute
//! ([`LONGEST`]) and half of it more: a partner that takes connections and
//! closes them is not told of every second.

use std::hash::{BuildHasher, Hasher, RandomState};
use std::io::{self, Read, Write};
use std::net::{IpAddr, Shutdown, SocketAddr, TcpListener, TcpStream};
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Condvar, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use ferrite_devices::ctct::{Link, Pair};

/// Where an address is and whom it talks to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Endpoint {
    /// The local address `lport` is bound on.
    pub bind: IpAddr,
    /// The local port: the source port of the first connect, and the port
    /// listened on.
    pub lport: u16,
    /// The partner, `rhost:rport`.
    pub partner: SocketAddr,
}

impl Endpoint {
    fn local(&self) -> SocketAddr {
        SocketAddr::new(self.bind, self.lport)
    }
}

/// What happens to an address's connection, for the operator.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Note {
    /// Connected to the partner from this port, as the connection has
    /// it: `lport`, which [`connect_from`] binds or fails.
    Connected(u16),
    /// The first connect failed (why): listening on `lport`. The later
    /// ones that fail ([`AGAIN`]) are not told.
    Listening(String),
    /// The partner connected to `lport`.
    Accepted,
    /// A connection from another address than the partner's was closed.
    Refused(SocketAddr),
    /// The connection was lost (why): listening on `lport` again.
    Lost(String),
    /// `lport` cannot be listened on (why); tried again every
    /// [`RETRY`].
    NoListen(String),
}

impl Note {
    /// Whether the operator is warned (FE0218W) rather than told
    /// (FE0217I).
    pub fn warning(&self) -> bool {
        matches!(self, Self::Refused(_) | Self::Lost(_) | Self::NoListen(_))
    }

    /// The text of the message about `at`.
    pub fn text(&self, at: &Endpoint) -> String {
        let (partner, local, lport) = (at.partner, at.local(), at.lport);
        match self {
            Self::Connected(port) => format!("CTCT connected to {partner} from port {port}"),
            Self::Listening(why) => format!(
                "CTCT connect to {partner} from port {lport} failed ({why}); \
                 listening on {local} for {partner}"
            ),
            Self::Accepted => format!("CTCT connected: {partner} on {local}"),
            Self::Refused(from) => {
                format!("CTCT connection from {from} on {local} closed: not {partner}")
            }
            Self::Lost(why) => {
                format!("CTCT connection with {partner} lost ({why}); listening on {local} again")
            }
            Self::NoListen(why) => format!(
                "CTCT cannot listen on {local} ({why}); trying again every {} s",
                RETRY.as_secs()
            ),
        }
    }
}

/// How often a port that cannot be listened on is tried again.
pub const RETRY: Duration = Duration::from_secs(5);

/// How long a side without a connection listens before it connects again;
/// up to half of it more, at random.
pub const AGAIN: Duration = Duration::from_secs(1);

/// The longest of these times, after connections that ended within 10 s:
/// each doubles it.
pub const LONGEST: Duration = Duration::from_secs(60);

/// How long a connection lasts for the next loss to be one of its own.
const STEADY: Duration = Duration::from_secs(10);

/// How long a connect may take.
const CONNECTING: Duration = Duration::from_secs(2);

/// How often a listener is looked at.
const POLL: Duration = Duration::from_millis(50);

/// The bytes read from a connection at once.
const CHUNK: usize = 16 * 1024;

/// What the address's link and its thread share.
struct Shared {
    /// The writing thread's queue, while there is a connection.
    conn: Mutex<Option<Sender<Vec<u8>>>>,
    /// The pair has room in its stream again.
    room: Mutex<bool>,
    roomy: Condvar,
    /// Bytes queued for the writing thread and not yet written, and
    /// its signal when it has written some.
    pending: Mutex<usize>,
    sent: Condvar,
}

struct Tcp(Arc<Shared>);

impl Link for Tcp {
    fn send(&self, bytes: &[u8]) -> bool {
        let conn = self.0.conn.lock().unwrap();
        let Some(tx) = conn.as_ref() else {
            return false;
        };
        // Counted before the writing thread can have written them.
        *self.0.pending.lock().unwrap() += bytes.len();
        let sent = tx.send(bytes.to_vec()).is_ok();
        if !sent {
            *self.0.pending.lock().unwrap() -= bytes.len();
        }
        sent
    }

    fn room(&self) {
        *self.0.room.lock().unwrap() = true;
        self.0.roomy.notify_all();
    }

    fn unsent(&self, until: Instant) -> usize {
        let mut pending = self.0.pending.lock().unwrap();
        while *pending > 0 {
            let now = Instant::now();
            if now >= until {
                break;
            }
            pending = self.0.sent.wait_timeout(pending, until - now).unwrap().0;
        }
        *pending
    }
}

/// Connects the even (`odd` false) or odd address of `pair` through
/// `endpoint`, telling `tell` what happens to its connection.
pub fn start(endpoint: Endpoint, pair: Arc<Pair>, odd: bool, tell: impl Fn(Note) + Send + 'static) {
    let shared = Arc::new(Shared {
        conn: Mutex::new(None),
        room: Mutex::new(false),
        roomy: Condvar::new(),
        pending: Mutex::new(0),
        sent: Condvar::new(),
    });
    pair.connect(odd, Box::new(Tcp(Arc::clone(&shared))));
    let _ = thread::Builder::new()
        .name(format!("ctct {}", endpoint.lport))
        .spawn(move || run(&endpoint, &pair, odd, &shared, &tell));
}

fn run(endpoint: &Endpoint, pair: &Pair, odd: bool, shared: &Arc<Shared>, tell: &dyn Fn(Note)) {
    let (mut stream, mut made) = connect(endpoint).unwrap_or_else(|e| {
        tell(Note::Listening(e.to_string()));
        again(endpoint, AGAIN, tell)
    });
    let mut wait = AGAIN;
    loop {
        let begun = Instant::now();
        let (why, reset) = serve(&stream, pair, odd, shared, || tell(made));
        pair.lost(odd, reset);
        tell(Note::Lost(why));
        if begun.elapsed() >= STEADY {
            wait = AGAIN;
        }
        (stream, made) = again(endpoint, wait, tell);
        wait = (2 * wait).min(LONGEST);
    }
}

/// The connection made from `lport` to the partner.
fn connect(endpoint: &Endpoint) -> io::Result<(TcpStream, Note)> {
    let s = connect_from(endpoint.local(), endpoint.partner)?;
    // The port the system gave the connection, not the one asked for: what
    // the partner sees. Before the bind on Windows a connect came from
    // another port than lport and was told as lport's.
    let port = s.local_addr().map_or(endpoint.lport, |a| a.port());
    Ok((s, Note::Connected(port)))
}

/// The next connection with the partner, whichever side makes it: this one
/// listens for `wait` before its first connect and for [`AGAIN`] before
/// each further one.
fn again(endpoint: &Endpoint, mut wait: Duration, tell: &dyn Fn(Note)) -> (TcpStream, Note) {
    let mut told = false;
    loop {
        if let Some(s) = listen(endpoint, varied(wait), &mut told, tell) {
            return (s, Note::Accepted);
        }
        if let Ok(made) = connect(endpoint) {
            return made;
        }
        wait = AGAIN;
    }
}

/// `wait` and up to half of it more, at random.
fn varied(wait: Duration) -> Duration {
    let random = RandomState::new().build_hasher().finish() % 1024;
    wait + wait * random as u32 / 2048
}

/// The connection from the partner on `lport` within `wait`, if one comes;
/// another is closed. An `lport` that cannot be listened on is told once
/// (`told`).
fn listen(
    endpoint: &Endpoint,
    wait: Duration,
    told: &mut bool,
    tell: &dyn Fn(Note),
) -> Option<TcpStream> {
    let end = Instant::now() + wait;
    let listener = TcpListener::bind(endpoint.local()).and_then(|l| {
        l.set_nonblocking(true)?;
        Ok(l)
    });
    let listener = match listener {
        Ok(l) => l,
        Err(e) => {
            if !*told {
                tell(Note::NoListen(e.to_string()));
                *told = true;
            }
            thread::sleep(RETRY);
            return None;
        }
    };
    loop {
        match listener.accept() {
            Ok((s, from)) if from == endpoint.partner => {
                // Some systems give it the listener's mode.
                if s.set_nonblocking(false).is_ok() {
                    return Some(s);
                }
            }
            Ok((s, from)) => {
                let _ = s.shutdown(Shutdown::Both);
                tell(Note::Refused(from));
            }
            Err(_) => {
                let now = Instant::now();
                if now >= end {
                    return None;
                }
                thread::sleep(POLL.min(end - now));
            }
        }
    }
}

/// Carries the connection until it is lost: why, and whether it was
/// reset or failed rather than closed by the partner. `made` is told once
/// the program's commands go to it.
fn serve(
    stream: &TcpStream,
    pair: &Pair,
    odd: bool,
    shared: &Arc<Shared>,
    made: impl FnOnce(),
) -> (String, bool) {
    let _ = stream.set_nodelay(true);
    let mut writing = match stream.try_clone() {
        Ok(w) => w,
        Err(e) => return (e.to_string(), true),
    };
    let (tx, rx) = mpsc::channel::<Vec<u8>>();
    let counted = Arc::clone(shared);
    let _ = thread::Builder::new()
        .name("ctct writer".into())
        .spawn(move || {
            for bytes in rx {
                let written = writing.write_all(&bytes).is_ok();
                {
                    let mut pending = counted.pending.lock().unwrap();
                    *pending = pending.saturating_sub(bytes.len());
                }
                counted.sent.notify_all();
                if !written {
                    // The reading side sees the loss.
                    let _ = writing.shutdown(Shutdown::Both);
                    break;
                }
            }
            // What is left goes with the connection, whose loss is told.
            *counted.pending.lock().unwrap() = 0;
            counted.sent.notify_all();
        });
    *shared.conn.lock().unwrap() = Some(tx);
    pair.up(odd);
    made();
    let lost = carry(stream, pair, odd, shared);
    // Dropping the queue ends the writing thread.
    *shared.conn.lock().unwrap() = None;
    let _ = stream.shutdown(Shutdown::Both);
    lost
}

/// Reads the connection into the pair, waiting for room when its stream
/// is full, until the connection ends: why, and whether it was reset or
/// failed.
fn carry(mut stream: &TcpStream, pair: &Pair, odd: bool, shared: &Shared) -> (String, bool) {
    let mut buf = vec![0u8; CHUNK];
    loop {
        let n = match stream.read(&mut buf) {
            Ok(0) => return ("closed by the partner".into(), false),
            Ok(n) => n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return (e.to_string(), true),
        };
        let mut at = 0;
        loop {
            *shared.room.lock().unwrap() = false;
            at += pair.deliver(odd, &buf[at..n]);
            if at == n {
                break;
            }
            let room = shared.room.lock().unwrap();
            let _ = shared
                .roomy
                .wait_timeout_while(room, Duration::from_millis(100), |r| !*r);
        }
    }
}

/// A connection from `local` (its port bound as the source port) to
/// `partner`, on every host, Windows too (socket2, D228 Q4). The socket
/// is not inherited by child processes. On Unix the port may be bound
/// again while an earlier connection from it waits out its time
/// (SO_REUSEADDR); on Windows that option would let the port be taken
/// from a socket that has it, so it is not set there. It fails after
/// 2 s.
pub fn connect_from(local: SocketAddr, partner: SocketAddr) -> io::Result<TcpStream> {
    use socket2::{Domain, Socket, Type};
    let socket = Socket::new(Domain::for_address(partner), Type::STREAM, None)?;
    #[cfg(unix)]
    socket.set_reuse_address(true)?;
    socket.bind(&local.into())?;
    socket.connect_timeout(&partner.into(), CONNECTING)?;
    Ok(socket.into())
}

#[cfg(all(test, unix))]
mod tests;

/// [`connect_from`] on every host, Windows too, where the tests above do
/// not run (they reset a connection with rustix).
#[cfg(test)]
mod any_host {
    use super::*;
    use crate::free_port::free_port;
    use std::net::Ipv4Addr;

    const LOCAL: IpAddr = IpAddr::V4(Ipv4Addr::LOCALHOST);

    #[test]
    fn a_connection_comes_from_lport() {
        let partner = TcpListener::bind((LOCAL, 0)).unwrap();
        let lport = free_port();
        let stream =
            connect_from(SocketAddr::new(LOCAL, lport), partner.local_addr().unwrap()).unwrap();
        let (_peer, from) = partner.accept().unwrap();
        assert_eq!(from, SocketAddr::new(LOCAL, lport));
        assert_eq!(stream.local_addr().unwrap().port(), lport);
    }

    /// Two sides that both listen, as after connects that failed: either
    /// one's next connect makes the connection.
    #[test]
    fn a_partner_that_listens_is_connected_to_again() {
        let endpoint = Endpoint {
            bind: LOCAL,
            lport: free_port(),
            partner: SocketAddr::new(LOCAL, free_port()),
        };
        let side = thread::spawn(move || again(&endpoint, AGAIN, &|_| {}));
        thread::sleep(2 * AGAIN);
        let partner = TcpListener::bind(endpoint.partner).unwrap();
        partner.set_nonblocking(true).unwrap();
        let end = Instant::now() + Duration::from_secs(10);
        let (mut peer, from) = loop {
            if let Ok(made) = partner.accept() {
                break made;
            }
            assert!(Instant::now() < end, "a connection");
            thread::sleep(POLL);
        };
        peer.set_nonblocking(false).unwrap();
        assert_eq!(from, endpoint.local());
        let (mut stream, made) = side.join().unwrap();
        assert_eq!(made, Note::Connected(endpoint.lport));
        // Neither is left in the listener's mode: a read waits.
        let late = thread::spawn(move || {
            thread::sleep(Duration::from_millis(200));
            peer.write_all(b"LATE").unwrap();
            peer
        });
        let mut got = [0; 4];
        stream.read_exact(&mut got).unwrap();
        assert_eq!(&got, b"LATE");
        drop(late.join().unwrap());
    }

    #[test]
    fn a_port_in_use_is_refused_not_replaced() {
        let partner = TcpListener::bind((LOCAL, 0)).unwrap();
        let held = TcpListener::bind((LOCAL, 0)).unwrap();
        let lport = held.local_addr().unwrap();
        assert!(connect_from(lport, partner.local_addr().unwrap()).is_err());
    }
}
