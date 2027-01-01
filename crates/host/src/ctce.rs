//! The TCP side of a channel-to-channel adapter whose other side is a
//! Hercules `CTCE` (D77). The wire is [`ferrite_devices::ctce`]'s;
//! here are its connections, as recorded ([REC]: docs/recordings.md):
//!
//! - The side listens on `lport` (on `bind`) and connects to the partner
//!   `rhost:rport`, again every second until it is made: two TCP
//!   connections. It sends its frames on the one it made and reads the
//!   partner's on the ones it accepted.
//! - Each connection begins with a [`Hello`]. An accepted connection
//!   whose hello does not give the partner's port is closed, as Hercules
//!   does (`HHC05067W`). A first hello ([`ctce::FIRST`]) makes this side
//!   renew its own connection: a new one, whose hello says it is renewed
//!   ([`ctce::RENEWED`]). This side's hello says so too while an accepted
//!   connection is up. A renewed connection's predecessor is left open
//!   until the partner closes it: Hercules keeps its own, and takes the
//!   close of one that it accepted as a loss and initializes its device
//!   again ([REC]).
//! - A new connection of this side announces its waiting command and
//!   extended mode if its latch is set (the greeting of
//!   [`Receiver::greeting`]), not compatibility mode: Hercules sends no
//!   frame when it connects, and a partner that reads the frames in order
//!   (ctc-mainframe-api) takes no other first. What was queued while
//!   there was no connection is dropped.
//! - A lost connection is told to the operator and nothing else: a command
//!   that waits goes on waiting; the side connects again.
//!
//! Sending never waits for the network: a thread of its own writes the
//! frames.

use std::io::{self, Read, Write};
use std::net::{IpAddr, Shutdown, SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver as Queue, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use ferrite_devices::ctca::{Event, Link, Receiver};
use ferrite_devices::ctce::{self, HEADER, Hello, MAX_DATA};

use crate::listen::{self, Door};
use crate::outbound::Outbound;
use crate::room::{Room, Stay};
use crate::tcpnje::keepalive;

/// Where a side is and whom it talks to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Endpoint {
    /// The local address listened on.
    pub bind: IpAddr,
    /// The port listened on: Hercules' `lport`, which the partner's
    /// `rport` names.
    pub lport: u16,
    /// The partner, `rhost:rport`.
    pub partner: SocketAddr,
    /// The device number, in the hello and the frames.
    pub device: u16,
}

impl Endpoint {
    fn local(&self) -> SocketAddr {
        SocketAddr::new(self.bind, self.lport)
    }
}

/// What happens to a side's connections, for the operator.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Note {
    /// Listening on `lport`; connecting to the partner.
    Listening,
    /// Connected to the partner: this side's frames go there.
    Connected,
    /// The partner connected from this address: its frames come here.
    Accepted(SocketAddr),
    /// A connection from this address was closed: its hello gave this
    /// port, not the partner's.
    Refused(SocketAddr, u16),
    /// A connection from this address, without its hello, was closed to
    /// make room for another (why).
    Silent(SocketAddr, String),
    /// A connection was lost (which, and why).
    Lost(String),
    /// `lport` can take no connection (why).
    NotAccepted(String),
    /// `lport` cannot be listened on (why); tried again every [`RETRY`].
    NoListen(String),
}

impl Note {
    /// Whether the operator is warned (FE0218W) rather than told
    /// (FE0217I).
    pub fn warning(&self) -> bool {
        !matches!(self, Self::Listening | Self::Connected | Self::Accepted(_))
    }

    /// The text of the message about `at`.
    pub fn text(&self, at: &Endpoint) -> String {
        let (partner, local) = (at.partner, at.local());
        match self {
            Self::Listening => format!("CTCE listening on {local}, connecting to {partner}"),
            Self::Connected => format!("CTCE connected to {partner}"),
            Self::Accepted(from) => format!("CTCE connection from {from} on {local}"),
            Self::Refused(from, port) => format!(
                "CTCE connection from {from} on {local} closed: its port is {port}, not {}",
                partner.port()
            ),
            Self::Silent(from, why) => {
                format!("CTCE connection from {from} on {local}, without its hello, closed: {why}")
            }
            Self::NotAccepted(why) => format!("CTCE on {local}: {why}"),
            Self::Lost(why) => format!("CTCE connection with {partner} lost: {why}"),
            Self::NoListen(why) => format!(
                "CTCE cannot listen on {local} ({why}); trying again every {} s",
                RETRY.as_secs()
            ),
        }
    }
}

/// How often a port that cannot be listened on is tried again.
pub const RETRY: Duration = Duration::from_secs(5);

/// How often the partner is called while it does not answer.
const CALL_AGAIN: Duration = Duration::from_secs(1);

/// How long an accepted connection may take for its hello.
const HELLO_WAIT: Duration = Duration::from_secs(10);

/// The connections without a hello there is room for.
const HELLOS: usize = 16;

/// The accepted connections with a hello at most. A Hercules leaves the ones
/// it made before open and does not notice the close of one (tried with 24
/// renewals); only the last is in use.
const ACCEPTED: usize = 16;

enum Message {
    /// An event of this side for the partner, and the bytes of its frame
    /// counted as outbound.
    Event(Event, usize),
    /// An accepted first hello: renew the connection to the partner.
    Renew,
    /// The connection to the partner with this number was lost (why).
    Lost(u64, String),
}

/// What the threads of a side share.
struct Shared {
    endpoint: Endpoint,
    receiver: Receiver,
    tell: Box<dyn Fn(Note) + Send + Sync>,
    /// The number of the accepted connection that is up (0: none).
    inbound: AtomicU64,
    /// The number of the last accepted connection.
    accepted: AtomicU64,
    /// The accepted connections, the one in use and the ones before it.
    kept: Arc<Room>,
    /// What the sending thread has to write.
    outbound: Outbound,
}

struct Ctce(Mutex<Sender<Message>>, Arc<Shared>);

impl Link for Ctce {
    fn send(&self, event: Event) {
        let size = ctce::encode(&event, 0, self.1.endpoint.device).map_or(0, |f| f.len());
        let counted = self.1.outbound.queued(size);
        if self
            .0
            .lock()
            .unwrap()
            .send(Message::Event(event, counted))
            .is_err()
        {
            self.1.outbound.written(counted);
        }
    }

    fn unsent(&self, until: Instant) -> usize {
        self.1.outbound.unsent(until)
    }

    fn ahead(&self) -> Option<usize> {
        Some(MAX_DATA)
    }
}

/// A link to a Hercules CTCE through `endpoint`; what comes from it is
/// delivered to `receiver`, what happens to the connections is told to
/// `tell`.
pub fn link(
    endpoint: Endpoint,
    receiver: Receiver,
    tell: impl Fn(Note) + Send + Sync + 'static,
) -> Box<dyn Link> {
    let (tx, rx) = mpsc::channel();
    let shared = Arc::new(Shared {
        endpoint,
        receiver,
        tell: Box::new(tell),
        inbound: AtomicU64::new(0),
        accepted: AtomicU64::new(0),
        kept: Arc::new(Room::new(ACCEPTED)),
        outbound: Outbound::default(),
    });
    (shared.tell)(Note::Listening);
    {
        let (shared, tx) = (Arc::clone(&shared), tx.clone());
        let _ = thread::Builder::new()
            .name(format!("ctce {} listen", endpoint.lport))
            .spawn(move || listen(&shared, &tx));
    }
    {
        let (shared, tx) = (Arc::clone(&shared), tx.clone());
        let _ = thread::Builder::new()
            .name(format!("ctce {} send", endpoint.lport))
            .spawn(move || send(&shared, &rx, &tx));
    }
    Box::new(Ctce(Mutex::new(tx), shared))
}

/// Takes the partner's connections on `lport`, each read by a thread of
/// its own.
fn listen(shared: &Arc<Shared>, tx: &Sender<Message>) {
    let mut told = false;
    let listener = loop {
        match TcpListener::bind(shared.endpoint.local()) {
            Ok(l) => break l,
            Err(e) => {
                if !told {
                    (shared.tell)(Note::NoListen(e.to_string()));
                    told = true;
                }
                thread::sleep(RETRY);
            }
        }
    };
    // Kept over an error: closing it would reset the partner's waiting
    // connections, and another could take its descriptor or its port.
    let teller = Arc::clone(shared);
    let mut door = Door::new(listener, move |why| (teller.tell)(Note::NotAccepted(why)));
    let room = Arc::new(Room::new(HELLOS));
    loop {
        let (stream, from) = door.accept();
        let (stay, closed) = match room.enter(&stream, from) {
            Ok(entered) => entered,
            Err(e) => {
                door.failed(&e);
                continue;
            }
        };
        if let Some(c) = closed {
            (shared.tell)(Note::Silent(c.from, c.why()));
        }
        let (shared, tx) = (Arc::clone(shared), tx.clone());
        let served = listen::start("ctce reader", move || {
            accepted(&shared, &tx, stream, from, stay);
        });
        if let Err(e) = served {
            door.failed(&e);
        }
    }
}

/// An accepted connection: its hello, then the partner's frames until it
/// ends.
fn accepted(
    shared: &Shared,
    tx: &Sender<Message>,
    stream: TcpStream,
    from: SocketAddr,
    stay: Stay,
) {
    let mut h = [0u8; HEADER];
    let first = stay
        .first(&stream, Instant::now() + HELLO_WAIT)
        .read_exact(&mut h);
    if first.is_err() {
        let _ = stream.shutdown(Shutdown::Both);
        return;
    }
    let hello = Hello::decode(&h);
    if hello.port != shared.endpoint.partner.port() {
        let _ = stream.shutdown(Shutdown::Both);
        (shared.tell)(Note::Refused(from, hello.port));
        return;
    }
    drop(stay);
    // The old ones of a partner that is gone without a word end so.
    let _ = keepalive(&stream);
    // With too many the oldest is closed, which is not the one in use: that
    // is the last.
    let Ok((kept, _)) = shared.kept.enter(&stream, from) else {
        let _ = stream.shutdown(Shutdown::Both);
        return;
    };
    let number = shared.accepted.fetch_add(1, Ordering::SeqCst) + 1;
    shared.inbound.store(number, Ordering::SeqCst);
    (shared.tell)(Note::Accepted(from));
    if hello.first() {
        let _ = tx.send(Message::Renew);
    }
    let why = match frames(shared, &mut kept.rest(&stream)) {
        Ok(()) => "closed by the partner".to_string(),
        Err(e) => e.to_string(),
    };
    let _ = stream.shutdown(Shutdown::Both);
    // Only the loss of the connection that is up is told.
    if shared
        .inbound
        .compare_exchange(number, 0, Ordering::SeqCst, Ordering::SeqCst)
        .is_ok()
    {
        (shared.tell)(Note::Lost(format!("from the partner, {why}")));
    }
}

/// Delivers the partner's frames until the connection ends (Ok: closed).
fn frames(shared: &Shared, stream: &mut impl Read) -> io::Result<()> {
    loop {
        let mut header = [0u8; HEADER];
        match stream.read_exact(&mut header) {
            Ok(()) => {}
            Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => return Ok(()),
            Err(e) => return Err(e),
        }
        let length = ctce::length(&header);
        if length < HEADER {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("a frame of {length} bytes"),
            ));
        }
        let mut data = vec![0u8; length - HEADER];
        stream.read_exact(&mut data)?;
        if let Some(event) = ctce::decode(&header, data) {
            shared.receiver.receive(event);
        }
    }
}

/// Connects to the partner, again after a loss and on a renewal, and
/// writes this side's frames.
fn send(shared: &Shared, rx: &Queue<Message>, tx: &Sender<Message>) {
    let mut number = 0u64;
    loop {
        let Some(mut stream) = call(shared, rx) else {
            return;
        };
        number += 1;
        // What was queued while there was no connection is for no one; a
        // renewal asked meanwhile is this connection.
        while let Ok(m) = rx.try_recv() {
            if let Message::Event(_, counted) = m {
                shared.outbound.written(counted);
            }
        }
        let up = shared.inbound.load(Ordering::SeqCst) != 0;
        let hello = Hello {
            flags: if up { ctce::RENEWED } else { ctce::FIRST },
            port: shared.endpoint.lport,
            address: match stream.local_addr().map(|a| a.ip()) {
                Ok(IpAddr::V4(a)) => a.octets(),
                _ => [0; 4],
            },
            device: shared.endpoint.device,
        };
        let mut counter = 0u8;
        let mut bytes = hello.encode().to_vec();
        for e in shared.receiver.greeting() {
            if e == Event::Extended(false) {
                continue;
            }
            counter = counter.wrapping_add(1);
            bytes.extend(ctce::encode(&e, counter, shared.endpoint.device).unwrap_or_default());
        }
        if stream.write_all(&bytes).is_err() {
            continue;
        }
        (shared.tell)(Note::Connected);
        shared.outbound.up();
        watch(&stream, tx, number);
        loop {
            match rx.recv() {
                Ok(Message::Event(e, counted)) => {
                    let Some(frame) =
                        ctce::encode(&e, counter.wrapping_add(1), shared.endpoint.device)
                    else {
                        shared.outbound.written(counted);
                        continue;
                    };
                    counter = counter.wrapping_add(1);
                    let written = stream.write_all(&frame);
                    shared.outbound.written(counted);
                    if let Err(e) = written {
                        let _ = stream.shutdown(Shutdown::Both);
                        shared.outbound.down();
                        (shared.tell)(Note::Lost(format!("to the partner, {e}")));
                        break;
                    }
                }
                // The old connection stays open until the partner closes
                // it: Hercules takes its close as a loss.
                Ok(Message::Renew) => break,
                Ok(Message::Lost(n, why)) if n == number => {
                    let _ = stream.shutdown(Shutdown::Both);
                    shared.outbound.down();
                    (shared.tell)(Note::Lost(format!("to the partner, {why}")));
                    break;
                }
                Ok(Message::Lost(..)) => {}
                Err(_) => return,
            }
        }
    }
}

/// The connection to the partner, called every [`CALL_AGAIN`] until it
/// answers; `None` when the side is gone. Messages meanwhile are dropped.
fn call(shared: &Shared, rx: &Queue<Message>) -> Option<TcpStream> {
    loop {
        if let Ok(s) = TcpStream::connect_timeout(&shared.endpoint.partner, CALL_AGAIN) {
            let _ = s.set_nodelay(true);
            return Some(s);
        }
        let until = Instant::now() + CALL_AGAIN;
        while let Some(left) = until.checked_duration_since(Instant::now()) {
            match rx.recv_timeout(left) {
                Ok(Message::Event(_, counted)) => shared.outbound.written(counted),
                Ok(_) => {}
                Err(RecvTimeoutError::Timeout) => break,
                Err(RecvTimeoutError::Disconnected) => return None,
            }
        }
    }
}

/// Reads the connection to the partner, which sends nothing on it, to
/// learn of its end: told as lost if it is still the one in use.
fn watch(stream: &TcpStream, tx: &Sender<Message>, number: u64) {
    let Ok(mut reading) = stream.try_clone() else {
        return;
    };
    let tx = tx.clone();
    let _ = thread::Builder::new()
        .name("ctce watch".into())
        .spawn(move || {
            let mut buf = [0u8; 256];
            let why = loop {
                match reading.read(&mut buf) {
                    Ok(0) => break "closed by the partner".to_string(),
                    Ok(_) => {}
                    Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                    Err(e) => break e.to_string(),
                }
            };
            let _ = tx.send(Message::Lost(number, why));
        });
}

#[cfg(test)]
mod tests;
