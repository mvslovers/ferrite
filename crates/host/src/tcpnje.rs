//! The far station of a 2703 BSC line whose other end is NJE over TCP, as
//! Hercules' `TCPNJE` (D78). The line is the 2703's (the manual governs
//! the guest's commands, [`ferrite_devices::ibm2703::bsc`]); this is the
//! station at its other end: it holds the leased line's call from the
//! start, answers the guest's turns as Hercules' TCPNJE does
//! ([`station`]) and carries the records over the wire ([`wire`]).
//!
//! [REC]: our recordings, docs/recordings.md (1: NJE38 between two MVS/CE
//! on Hercules; 2: our own channel programs on a Hercules TCPNJE line
//! against a partner of our own; 3: VM/ESA's RSCS as the partner, what it
//! sends and waits for seen on a live link, and a partner of our own that
//! opens the link as it does on a Hercules TCPNJE line). [2703]:
//! GA27-2703-2, *IBM 2703 Transmission Control, Component Description*.
//!
//! The connection:
//!
//! - The side listens on `lport` (on `bind`) while a program drives the
//!   guest's line ([`station::Station::driven`]), and connects to the
//!   partner `rhost:rport` at the guest's SOH ENQ while it has no
//!   connection; so the order in which the two sides start does not
//!   matter. Without a program on the line nothing listens: a partner
//!   that opened the link then would get no answer to what it sends, and
//!   RSCS deactivates its link after a minute of that, while it tries
//!   again when the host refuses ([REC] 3). Hercules connects at SOH ENQ
//!   too, but listens only after a refused connect ([REC] 2). After a
//!   lost connection the side listens until the program's SOH ENQ, its
//!   signoff or a reset, a turn or not (D181): the program may wait for
//!   the partner with a Read alone, and Hercules takes the partner's
//!   OPEN then too. The side never dials by itself. After a connect that
//!   failed the next one waits ([`station::REDIAL`]).
//! - The side that connects sends OPEN with its node and the partner's;
//!   the partner answers ACK or NAK. An accepted connection's OPEN gets
//!   ACK if its nodes are the partner's and this side's and the link has
//!   no connection; NAK with reason 1 for other nodes, as Hercules' does.
//!   Two sides that connect to each other at once: the one whose node
//!   sorts first keeps its own connection and answers the other's OPEN
//!   with NAK reason 3, as Hercules does while its own OPEN waits; the
//!   other takes it.
//! - An OPEN with the right nodes while the link has a connection
//!   (Hercules answers NAK reason 2 and closes both, [REC] 2; D93): if
//!   the partner was heard on that connection less than [`SILENT`] ago
//!   (a record of it came, or the connection was made), the answer is
//!   NAK with reason 2 and the connection stays: the two sides' OPENs
//!   crossed, and a link just made, or one in use, is not torn down by
//!   an OPEN. A partner silent for longer than that has no connection,
//!   or it would not open one: the link's connection is given up, which
//!   is a loss for the station, and the OPEN is answered as on a link
//!   without a connection. A partner that forgot its connection without
//!   closing it (RSCS, seen on a live link) was refused for as long as
//!   the link idled.
//! - A connection that ends or breaks is a loss for the station: the
//!   side connects again at the guest's next SOH ENQ. The host's TCP
//!   probes an idle connection ([`keepalive`]), so that a partner that
//!   is gone is a loss too, though the link sends nothing while both
//!   sides idle.
//! - Three ways a connection ends, by who is gone (D181, D236). The
//!   *partner*, a loss: the program may still be there and wait, so the
//!   side listens, driven or not. The *program*, by a reset of the line
//!   (an IPL): the connection is closed at once, so that the partner
//!   learns of it, and nothing listens until a program drives the line.
//!   The *program* without a reset (a system in a disabled wait): once
//!   no command has been on the line for [`UNUSED`], none that waits
//!   either, the same; should the program come back after all, it finds
//!   a loss. The time runs only while a CPU is not stopped: the
//!   operator's stop keeps the link. Hercules keeps the connection in
//!   both of the last two (black box), and the partner sends into it
//!   without an answer.
//!
//! - What the partner sent before it went is given to the program first,
//!   and then the loss ([`station::Station::left`]), as on Hercules; the
//!   operator is told when the side notices it. While
//!   [`WAITING`](crate::server::WAITING) records wait nothing more is read,
//!   so that is once the program has read on.
//!
//! What happens to the connections is told to the operator through a
//! [`Note`]; a partner that cannot be reached is told once until it is
//! reached.

pub mod held;
pub mod station;
pub mod wire;

use std::io::{self, Read, Write};
use std::net::{IpAddr, Shutdown, SocketAddr, TcpListener, TcpStream};
use std::ops::Range;
use std::sync::atomic::Ordering;
use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use ferrite_devices::ibm2703::{Call, Line, Wrote};

use crate::listen::{self, Failures};
use crate::room::{Room, Stay};
use crate::seldom::Seldom;
use held::{Failed, Held, MOST, Place, Reading, STANDING, STUCK, Shared};
use station::{Action, Parser, Station};
use wire::{CONTROL, Control, HEADER, Kind};

/// Where a side is and whom it talks to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Endpoint {
    /// The local address listened on.
    pub bind: IpAddr,
    /// The port listened on (Hercules' `LPORT`).
    pub lport: u16,
    /// The partner, `rhost:rport`.
    pub partner: SocketAddr,
    /// This side's node, as the wire has it ([`wire::node`]).
    pub lnode: [u8; 8],
    /// The partner's node.
    pub rnode: [u8; 8],
}

impl Endpoint {
    fn local(&self) -> SocketAddr {
        SocketAddr::new(self.bind, self.lport)
    }

    /// The link's name for the operator, `LNODE-RNODE`.
    fn link(&self) -> String {
        format!("{}-{}", wire::name(&self.lnode), wire::name(&self.rnode))
    }

    /// An address as the wire has it (zeros for IPv6).
    fn ip(a: IpAddr) -> [u8; 4] {
        match a {
            IpAddr::V4(v4) => v4.octets(),
            IpAddr::V6(_) => [0; 4],
        }
    }
}

/// What happens to a side's connections, for the operator.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Note {
    /// Listening on `lport`.
    Listening,
    /// This side's connection to the partner is open (ACK).
    Connected,
    /// The partner opened the link from this address.
    Accepted(SocketAddr),
    /// A connection from this address was refused (why).
    Refused(SocketAddr, String),
    /// The partner cannot be reached (why); told once until it is.
    Unreachable(String),
    /// The partner answered this side's OPEN with NAK (the reason).
    Nak(u8),
    /// The connection was lost (why).
    Lost(String),
    /// The program answered a record of the partner, of this length, with
    /// NAK: it is lost ([`Action::Refused`]).
    RecordRefused(usize),
    /// So many more records were refused so and are lost: told together, as
    /// one is told by itself once in [`REFUSED_EVERY`].
    MoreRefused(u32),
    /// A connection from this address, without an answer to its OPEN yet,
    /// was closed to make room for another (why).
    Silent(SocketAddr, String),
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
        let (link, partner, local) = (at.link(), at.partner, at.local());
        match self {
            Self::Listening => {
                format!("TCPNJE link {link} listening on {local}, partner {partner}")
            }
            Self::Connected => format!("TCPNJE link {link} open to {partner}"),
            Self::Accepted(from) => format!("TCPNJE link {link} opened by {from} on {local}"),
            Self::Refused(from, why) => {
                format!("TCPNJE connection from {from} on {local} refused: {why}")
            }
            Self::Silent(from, why) => {
                format!("TCPNJE connection from {from} on {local}, not open yet, closed: {why}")
            }
            Self::NotAccepted(why) => format!("TCPNJE on {local}: {why}"),
            Self::Unreachable(why) => {
                format!("TCPNJE link {link}: {partner} cannot be reached ({why})")
            }
            Self::Nak(reason) => {
                format!("TCPNJE link {link}: {partner} refused the OPEN (NAK, reason {reason})")
            }
            Self::Lost(why) => format!("TCPNJE link {link} to {partner} lost: {why}"),
            Self::RecordRefused(length) => format!(
                "TCPNJE link {link}: the system refused a record of {length} bytes from \
                 {partner} (NAK); it is lost"
            ),
            Self::MoreRefused(n) => format!(
                "TCPNJE link {link}: the system refused {n} more record{} from {partner} \
                 (NAK), lost too",
                if *n == 1 { "" } else { "s" }
            ),
            Self::NoListen(why) => format!(
                "TCPNJE cannot listen on {local} ({why}); trying again every {} s",
                RETRY.as_secs()
            ),
        }
    }
}

/// How often a port that cannot be listened on is tried again.
pub const RETRY: Duration = Duration::from_secs(5);

/// How often the port listened on is looked at for a connection.
const POLL: Duration = Duration::from_millis(50);

/// The longest this side's connect may take: shorter than the station's
/// own answer ([`station::IDLE`]), so that a partner not there is NAK.
pub const CONNECTING: Duration = Duration::from_secs(2);

/// The longest the answer to an OPEN may take, either way.
pub const OPEN_WAIT: Duration = Duration::from_secs(10);

/// The connections without an answer to their OPEN there is room for.
const OPENINGS: usize = 16;

/// A partner that opens the link while it has a connection has given
/// that connection up if it was not heard on it for this long: as long
/// as an OPEN may wait for its answer, so that an OPEN that crossed this
/// side's is none of those.
pub const SILENT: Duration = OPEN_WAIT;

/// A line without any command of a program for this long has none that
/// drives it (D236 Q2). A program that waits for its partner has a Read
/// on the line, or one after another; RSCS rests 2 seconds between the
/// null blocks of an idle link.
pub const UNUSED: Duration = Duration::from_secs(60);

/// How often a record that the program refused is told by itself.
pub const REFUSED_EVERY: Duration = Duration::from_secs(10);

/// How long a reset of the line waits for the station, if that writes to a
/// partner that does not read: as long as the end of a run does for what is
/// not sent. Then the connection is given up.
const RESETTING: Duration = Duration::from_secs(2);

/// Why the connection of a line that is not used ([`UNUSED`]) is lost.
const UNDRIVEN: &str = "no program drives the line";

/// An idle connection is probed after this time.
pub const KEEPALIVE_IDLE: Duration = Duration::from_secs(60);

/// A probe that got no answer is sent again after this time.
pub const KEEPALIVE_INTERVAL: Duration = Duration::from_secs(15);

/// The probes without an answer after which the connection is lost.
pub const KEEPALIVE_PROBES: u32 = 4;

/// Has the host's TCP probe `stream` while it idles, so that a partner
/// that is gone without closing ends the connection: after
/// [`KEEPALIVE_IDLE`] without a segment a probe every
/// [`KEEPALIVE_INTERVAL`], and the connection lost after
/// [`KEEPALIVE_PROBES`] of them without an answer, two minutes in all.
/// The link itself sends nothing while both sides idle (the station
/// answers the guest's idle turns, [REC] 2). On every host, Windows too
/// (socket2, D228 Q4).
pub fn keepalive(stream: &TcpStream) -> io::Result<()> {
    let probes = socket2::TcpKeepalive::new()
        .with_time(KEEPALIVE_IDLE)
        .with_interval(KEEPALIVE_INTERVAL)
        .with_retries(KEEPALIVE_PROBES);
    socket2::SockRef::from(stream).set_tcp_keepalive(&probes)
}

enum Message {
    /// The guest's line characters, and the Writes that sent them.
    Line(Vec<u8>, Vec<Wrote>),
    /// The line has a call (from the start: a leased line's never ends).
    Call(Arc<Call>),
    /// The call ended.
    Hung,
    /// The line was reset: the program that drove it is gone.
    Reset,
    /// A connection came with its control record.
    Incoming(TcpStream, SocketAddr, Control, Stay),
    /// This side's connect of this number got ACK.
    Opened(u64, TcpStream),
    /// This side's connect of this number failed (why), or got NAK (the
    /// reason).
    Failed(u64, String, Option<u8>),
    /// A record came on the connection of this number, with its place among
    /// those that wait.
    Record(u64, Vec<u8>, Place),
    /// The connection of this number was lost (why).
    Lost(u64, String),
}

/// Serves `line`, a leased BSC line, as the far station of `endpoint`'s
/// link, on threads of their own; what happens to the connections goes to
/// `note`. `stopped` says whether every CPU is stopped, so that no
/// program can drive the line ([`UNUSED`]). What the end of the run has to
/// tell comes back ([`Untold`]).
pub fn serve(
    line: Arc<Line>,
    endpoint: Endpoint,
    stopped: impl Fn() -> bool + Send + Sync + 'static,
    note: impl Fn(Note) + Send + 'static,
) -> Untold {
    serve_with(line, endpoint, stopped, note, Times::default())
}

/// The records that the program refused and the operator has not been told
/// of yet, for the end of the run.
#[derive(Clone, Debug)]
pub struct Untold {
    endpoint: Endpoint,
    refused: Arc<Mutex<Seldom>>,
}

impl Untold {
    /// The text of the message, if there are any; they count as told then.
    pub fn text(&self) -> Option<String> {
        let rest = self.refused.lock().unwrap().rest();
        rest.map(|n| Note::MoreRefused(n).text(&self.endpoint))
    }
}

/// The times after which something is given up.
#[derive(Clone, Copy, Debug)]
struct Times {
    /// A partner not heard has given its connection up.
    silent: Duration,
    /// A line not used has no program.
    unused: Duration,
    /// A write that stands has a partner that does not read.
    standing: Duration,
}

impl Default for Times {
    fn default() -> Self {
        Self {
            silent: SILENT,
            unused: UNUSED,
            standing: STANDING,
        }
    }
}

/// [`serve`] with other times.
fn serve_with(
    line: Arc<Line>,
    endpoint: Endpoint,
    stopped: impl Fn() -> bool + Send + Sync + 'static,
    note: impl Fn(Note) + Send + 'static,
    times: Times,
) -> Untold {
    let Times { silent, unused, .. } = times;
    let (tx, rx) = mpsc::channel();
    // The end of a run waits for what the guest sent until the station
    // has acted on it.
    line.count_acts();
    let mut far = Far::new(endpoint, Arc::clone(&line), tx.clone(), note, silent);
    let stopped = Arc::new(stopped);
    calls(
        line,
        tx,
        Arc::clone(&far.shared),
        Arc::clone(&stopped),
        times,
    );
    let untold = Untold {
        endpoint,
        refused: Arc::clone(&far.refused),
    };
    thread::spawn(move || {
        loop {
            far.listen();
            let now = far.now();
            let mut timeout = far.station.deadline().map_or(Duration::from_secs(1), |d| {
                Duration::from_millis(d.saturating_sub(now))
            });
            if far.listener.is_some() {
                timeout = timeout.min(POLL);
            }
            // Often enough to see the line in use ([`Far::unused`]).
            timeout = timeout.min(unused / 10);
            match rx.recv_timeout(timeout) {
                Ok(m) => far.message(m),
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => return,
            }
            let now = far.now();
            let actions = far.station.due(now);
            far.act(actions);
            far.unused(unused, &*stopped);
            let more = far.refused.lock().unwrap().due(Instant::now());
            if let Some(n) = more {
                (far.note)(Note::MoreRefused(n));
            }
        }
    });
    untold
}

/// Takes the line's call, and hands on what the guest sends, and a reset
/// at its place in it. The station's thread comes to neither a reset nor
/// [`Far::unused`] while it writes to a partner that does not read, so this
/// one ends such a write, also one that stands for [`STANDING`].
fn calls(
    line: Arc<Line>,
    tx: Sender<Message>,
    shared: Arc<Shared>,
    stopped: Arc<impl Fn() -> bool + Send + Sync + 'static>,
    times: Times,
) {
    let Times {
        unused, standing, ..
    } = times;
    // The program that drove the line is gone, as `m` tells: false without a
    // station.
    let gone = |tx: &Sender<Message>, shared: &Shared, m: Message| {
        shared.resetting();
        if tx.send(m).is_err() {
            return false;
        }
        // Again until the station has come to it: it may be between two
        // writes when it is looked at.
        while !shared.resets_done(RESETTING) {
            if let Some(held) = shared.held() {
                held.give_up("the line was reset");
            }
        }
        true
    };
    thread::spawn(move || {
        loop {
            let call = loop {
                if let Some(c) = line.call() {
                    break Arc::new(c);
                }
                thread::sleep(Duration::from_millis(100));
            };
            if tx.send(Message::Call(Arc::clone(&call))).is_err() {
                return;
            }
            let mut used = Instant::now();
            // Until when no write stood, as last seen.
            let mut moving = used;
            loop {
                let sent = call.wait(Duration::from_millis(500).min(unused / 10));
                let now = Instant::now();
                match shared
                    .held()
                    .and_then(|h| h.writing().map(|since| (h, since)))
                {
                    Some((held, since)) if !stopped() => {
                        moving = moving.max(since);
                        if now.saturating_duration_since(moving) >= standing {
                            held.give_up(&format!(
                                "the partner has not read for {} s",
                                standing.as_secs()
                            ));
                        }
                        used = used.max(line.unused().unwrap_or(now));
                        if now.saturating_duration_since(used) >= unused {
                            held.give_up(UNDRIVEN);
                        }
                    }
                    _ => (used, moving) = (now, now),
                }
                let (mut before, mut writes) = (sent.characters, sent.writes);
                let after = sent.reset.map(|n| {
                    let mut later = writes.split_off(writes.partition_point(|w| w.at < n));
                    later.iter_mut().for_each(|w| w.at -= n);
                    (before.split_off(n), later)
                });
                if !before.is_empty() && tx.send(Message::Line(before, writes)).is_err() {
                    return;
                }
                if let Some((after, writes)) = after {
                    if !gone(&tx, &shared, Message::Reset) {
                        return;
                    }
                    if !after.is_empty() && tx.send(Message::Line(after, writes)).is_err() {
                        return;
                    }
                }
                if sent.ended {
                    if !gone(&tx, &shared, Message::Hung) {
                        return;
                    }
                    break;
                }
            }
        }
    });
}

/// Reads the control record of a connection that came, on a thread of
/// its own, and hands the connection on with it.
fn opening(stream: TcpStream, from: SocketAddr, stay: Stay, tx: Sender<Message>) -> io::Result<()> {
    listen::start("tcpnje opening", move || {
        let _ = stream.set_nonblocking(false);
        let mut b = [0u8; CONTROL];
        let mut first = stay.first(&stream, Instant::now() + OPEN_WAIT);
        if first.read_exact(&mut b).is_err() {
            return;
        }
        match Control::decode(&b) {
            Some(c) => {
                stay.arrived();
                let _ = tx.send(Message::Incoming(stream, from, c, stay));
            }
            None => drop(stream),
        }
    })
}

/// The station's thread: the station, the guest's line, the connection.
struct Far<N> {
    endpoint: Endpoint,
    /// The guest's line, told when the station has acted on what the
    /// guest sent ([`Line::acted`]).
    line: Arc<Line>,
    tx: Sender<Message>,
    note: N,
    station: Station,
    parser: Parser,
    call: Option<Arc<Call>>,
    /// The connection, and its number.
    connection: Option<(u64, TcpStream)>,
    /// A connection that broke in a write, as its partner is gone: what the
    /// partner sent before is still read.
    broken: Option<(u64, TcpStream)>,
    /// What the station's thread has with those of the line and of the
    /// connection: the records that wait, and its writes.
    shared: Arc<Shared>,
    /// When the partner was last heard on the connection: a record of
    /// it came, or the connection was made.
    heard: Instant,
    /// A partner not heard for this long that opens the link has given
    /// the connection up ([`SILENT`]).
    silent: Duration,
    /// Until when the line was in use, as last seen: a command on it, no
    /// connection, or every CPU stopped.
    used: Instant,
    /// `lport`, listened on while a program drives the line.
    listener: Option<TcpListener>,
    /// The connections that have no answer to their OPEN yet.
    room: Arc<Room>,
    /// When `lport` could take no connection.
    failures: Failures,
    /// When `lport` could last not be listened on.
    tried: Option<Instant>,
    /// It could not, and the operator was told.
    cannot: bool,
    /// The number of this side's latest connect: an older one's result
    /// is dropped.
    attempt: u64,
    numbers: u64,
    /// The partner could not be reached, and was told so.
    unreachable: bool,
    /// The records refused by the program, for the operator.
    refused: Arc<Mutex<Seldom>>,
    start: Instant,
}

impl<N: Fn(Note)> Far<N> {
    fn new(
        endpoint: Endpoint,
        line: Arc<Line>,
        tx: Sender<Message>,
        note: N,
        silent: Duration,
    ) -> Self {
        Self {
            endpoint,
            line,
            tx,
            note,
            station: Station::new(),
            parser: Parser::default(),
            call: None,
            connection: None,
            broken: None,
            shared: Arc::default(),
            heard: Instant::now(),
            silent,
            used: Instant::now(),
            listener: None,
            room: Arc::new(Room::new(OPENINGS)),
            failures: Failures::default(),
            tried: None,
            cannot: false,
            attempt: 0,
            numbers: 0,
            unreachable: false,
            refused: Arc::new(Mutex::new(Seldom::new(REFUSED_EVERY))),
            start: Instant::now(),
        }
    }

    fn now(&self) -> u64 {
        self.start.elapsed().as_millis() as u64
    }

    /// Whether a program drives the line ([`Station::driven`]), or is to
    /// learn of a loss. Not after its signoff, whatever is still to come.
    fn driven(&self) -> bool {
        (self.broken.is_some() && !self.station.signed_off()) || self.station.driven(self.now())
    }

    /// Listens on `lport` while a program drives the line
    /// ([`Station::driven`]), and takes the connections that came; not
    /// otherwise, so that a partner that opens the link then is refused
    /// by this host and tries again. A port that cannot be listened on
    /// is tried again every [`RETRY`], and told once. That it listens is not
    /// told while the link has its connection, unless it could not before:
    /// the program of an idle link drives the line now and then, so that the
    /// port opens again and again.
    fn listen(&mut self) {
        if !self.driven() {
            self.listener = None;
            return;
        }
        if self.listener.is_none() {
            if self.tried.is_some_and(|t| t.elapsed() < RETRY) {
                return;
            }
            let bound = TcpListener::bind(self.endpoint.local()).and_then(|l| {
                l.set_nonblocking(true)?;
                Ok(l)
            });
            match bound {
                Ok(l) => {
                    self.listener = Some(l);
                    self.tried = None;
                    let could_not = std::mem::take(&mut self.cannot);
                    if could_not || self.connection.is_none() {
                        (self.note)(Note::Listening);
                    }
                }
                Err(e) => {
                    self.tried = Some(Instant::now());
                    if !std::mem::replace(&mut self.cannot, true) {
                        (self.note)(Note::NoListen(e.to_string()));
                    }
                    return;
                }
            }
        }
        while let Some(l) = &self.listener {
            match l.accept() {
                Ok((stream, from)) => {
                    let (stay, closed) = match self.room.enter(&stream, from) {
                        Ok(entered) => entered,
                        Err(e) => {
                            self.not_accepted(&e);
                            continue;
                        }
                    };
                    if let Some(c) = closed {
                        (self.note)(Note::Silent(c.from, c.why()));
                    }
                    match opening(stream, from, stay, self.tx.clone()) {
                        Ok(()) => self.failures.over(),
                        Err(e) => self.not_accepted(&e),
                    }
                }
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => break,
                Err(e) if listen::of_one(&e) => {}
                Err(e) => {
                    self.not_accepted(&e);
                    break;
                }
            }
        }
    }

    fn not_accepted(&mut self, e: &io::Error) {
        if let Some(why) = self.failures.text(e) {
            (self.note)(Note::NotAccepted(why));
        }
    }

    fn message(&mut self, m: Message) {
        let now = self.now();
        match m {
            Message::Call(call) => {
                self.parser.clear();
                self.call = Some(call);
            }
            Message::Hung => {
                self.call = None;
                self.reset();
                self.shared.reset();
            }
            Message::Reset => {
                self.reset();
                self.shared.reset();
            }
            Message::Line(characters, writes) => {
                // Each Write with what the guest had read when it began: the
                // station may be late, and more than one have come.
                for (i, w) in writes.iter().enumerate() {
                    let voided = self.call.as_ref().map(|c| c.voided()).unwrap_or_default();
                    self.station.became(&voided, w.turned);
                    let end = writes.get(i + 1).map_or(characters.len(), |next| next.at);
                    for turn in self.parser.feed(&characters[w.at..end]) {
                        let actions = self.station.turn(turn, now);
                        self.act(actions);
                    }
                }
                // The blocks the station decided to send for them have
                // gone out (or the connection with them): each block of
                // the guest crosses at once (D184).
                self.line.acted(characters.len());
            }
            // From here on it is not closed for another; one closed before
            // that is none.
            Message::Incoming(stream, from, control, stay) => {
                stay.seat().taken(true);
                if !stay.ended().load(Ordering::SeqCst) {
                    self.incoming(stream, from, control);
                }
            }
            Message::Opened(n, stream) => {
                if n != self.attempt || self.connection.is_some() {
                    let _ = stream.shutdown(Shutdown::Both);
                    return;
                }
                self.unreachable = false;
                self.connect(stream);
                (self.note)(Note::Connected);
                let actions = self.station.opened(true, now);
                self.act(actions);
            }
            Message::Failed(n, why, nak) => {
                if n != self.attempt || self.connection.is_some() {
                    return;
                }
                match nak {
                    Some(reason) => (self.note)(Note::Nak(reason)),
                    None if !self.unreachable => {
                        self.unreachable = true;
                        (self.note)(Note::Unreachable(why));
                    }
                    None => {}
                }
                let actions = self.station.refused(now);
                self.act(actions);
            }
            Message::Record(n, record, place) => {
                let there = self.connection.as_ref().is_some_and(|(c, _)| *c == n);
                if there || self.broken.as_ref().is_some_and(|(b, _)| *b == n) {
                    self.heard = Instant::now();
                    let actions = self.station.placed_record(record, Some(place));
                    self.act(actions);
                }
            }
            Message::Lost(n, why) => {
                if let Some((_, stream)) = self.connection.take_if(|(c, _)| *c == n) {
                    // The connection has other handles: dropped, it would
                    // stay open.
                    let _ = stream.shutdown(Shutdown::Both);
                    self.tell_lost(why);
                } else if let Some((_, stream)) = self.broken.take_if(|(b, _)| *b == n) {
                    let _ = stream.shutdown(Shutdown::Both);
                } else {
                    return;
                }
                let actions = self.station.left();
                self.act(actions);
            }
        }
    }

    /// Tells the operator that the connection is lost, after the records of
    /// it that were refused and not told.
    fn tell_lost(&self, why: String) {
        let more = self.refused.lock().unwrap().rest();
        if let Some(n) = more {
            (self.note)(Note::MoreRefused(n));
        }
        (self.note)(Note::Lost(why));
    }

    /// The line was reset, as by an IPL: the link's session went with the
    /// program that held it, and the station starts over. The connection
    /// is closed, so that the partner learns of it: TCP would keep it up
    /// with nobody behind it, where a partner on a real line gets no
    /// answer and gives up. Hercules keeps it (black box).
    fn reset(&mut self) {
        self.parser.clear();
        // A connect under way is nobody's any more.
        self.attempt += 1;
        if self.connection.is_some() {
            self.tell_lost("the line was reset".to_string());
        }
        let actions = self.station.reset();
        self.act(actions);
    }

    /// Gives the connection up once no command has been on the line for
    /// `limit` while a CPU was not stopped (D236 Q2).
    fn unused(&mut self, limit: Duration, stopped: &impl Fn() -> bool) {
        let now = Instant::now();
        let used = if self.connection.is_none() || stopped() {
            now
        } else {
            self.line.unused().unwrap_or(now)
        };
        self.used = self.used.max(used);
        if now.saturating_duration_since(self.used) < limit {
            return;
        }
        if let Some((_, stream)) = self.connection.take() {
            self.shared.close(&stream);
            self.tell_lost(UNDRIVEN.to_string());
            let actions = self.station.abandoned();
            self.act(actions);
        }
    }

    /// A connection came with `control`: ACK or NAK.
    fn incoming(&mut self, mut stream: TcpStream, from: SocketAddr, control: Control) {
        let e = self.endpoint;
        let refuse = |stream: &mut TcpStream, reason: u8| {
            let _ = stream.write_all(&control.answer(Kind::Nak, reason).encode());
            let _ = stream.shutdown(Shutdown::Both);
        };
        if control.kind != Kind::Open {
            let _ = stream.shutdown(Shutdown::Both);
            (self.note)(Note::Refused(from, "no OPEN".to_string()));
            return;
        }
        // The program stopped driving the line since the connection
        // came: no answer, as when nothing listens.
        if !self.driven() {
            let _ = stream.shutdown(Shutdown::Both);
            (self.note)(Note::Refused(
                from,
                "no program drives the line".to_string(),
            ));
            return;
        }
        if control.rhost != e.rnode || control.ohost != e.lnode {
            refuse(&mut stream, wire::NAMES);
            (self.note)(Note::Refused(
                from,
                format!(
                    "its OPEN is for {}-{}, NAK reason {}",
                    wire::name(&control.rhost),
                    wire::name(&control.ohost),
                    wire::NAMES
                ),
            ));
            return;
        }
        // The link has a connection on which the partner was heard
        // lately (the two sides' OPENs crossed, or the link is in use);
        // or both sides connect at once and this side's node sorts
        // first, so its own connect goes on.
        let busy = if self.connection.is_some() {
            (self.heard.elapsed() < self.silent)
                .then_some((wire::ACTIVE, "the link has its connection"))
        } else if self.station.connecting() && e.lnode < e.rnode {
            Some((wire::OPENING, "this side opens the link"))
        } else {
            None
        };
        if let Some((reason, why)) = busy {
            refuse(&mut stream, reason);
            (self.note)(Note::Refused(from, format!("{why}, NAK reason {reason}")));
            return;
        }
        // The link has a connection that the partner has given up, or it
        // would not open another: a loss for the station.
        if let Some((_, old)) = self.connection.take() {
            self.shared.close(&old);
            self.tell_lost("the partner opens the link anew".to_string());
            let actions = self.station.lost();
            self.act(actions);
        } else if let Some((_, old)) = self.broken.take() {
            let _ = old.shutdown(Shutdown::Both);
            let actions = self.station.lost();
            self.act(actions);
        }
        if stream
            .write_all(&control.answer(Kind::Ack, 0).encode())
            .is_err()
        {
            return;
        }
        // This side's own connect, if one runs, is given up.
        self.attempt += 1;
        self.unreachable = false;
        self.connect(stream);
        (self.note)(Note::Accepted(from));
        let actions = self.station.opened(false, self.now());
        self.act(actions);
    }

    /// `stream` is the link's connection: its blocks are read on a thread
    /// of their own.
    fn connect(&mut self, stream: TcpStream) {
        let _ = stream.set_nodelay(true);
        let _ = keepalive(&stream);
        self.heard = Instant::now();
        self.numbers += 1;
        let n = self.numbers;
        let tx = self.tx.clone();
        match (stream.try_clone(), stream.try_clone()) {
            (Ok(reading), Ok(ending)) => {
                let held = Held::new(ending, MOST, STUCK);
                self.shared.connected(Some(Arc::clone(&held)));
                let lost = tx.clone();
                let read = listen::start("tcpnje reader", move || blocks(reading, n, &held, &tx));
                // Nobody would read it.
                if let Err(e) = read {
                    let _ = lost.send(Message::Lost(n, e.to_string()));
                }
            }
            // Nobody would read it.
            (Err(e), _) | (_, Err(e)) => {
                self.shared.connected(None);
                let _ = tx.send(Message::Lost(n, e.to_string()));
            }
        }
        self.connection = Some((n, stream));
    }

    /// Puts the station's answer on the guest's line: its place there. An
    /// earlier record that has become void meanwhile goes first, so that
    /// the guest reads the partner's records in their order.
    fn give(&mut self, mut characters: Vec<u8>) -> Range<u64> {
        let Some(call) = &self.call else {
            return 0..0;
        };
        loop {
            match call.give(&characters) {
                Ok(place) => return place,
                Err(voided) => characters = self.station.overtaken(&voided, characters),
            }
        }
    }

    /// A write to the partner failed, and with it the connection: what the
    /// station does.
    fn write_failed(&mut self, failed: Failed) -> Vec<Action> {
        let Some((n, stream)) = self.connection.take() else {
            return Vec::new();
        };
        match failed {
            // Its reader tells when it has read the rest, so that side is not
            // shut down: some hosts would drop what they have of it. Windows
            // does at the partner's reset all the same.
            Failed::Broken(why) => {
                let _ = stream.shutdown(Shutdown::Write);
                self.broken = Some((n, stream));
                self.tell_lost(why);
                Vec::new()
            }
            Failed::GivenUp(why) => {
                self.shared.close(&stream);
                let undriven = why == UNDRIVEN;
                self.tell_lost(why);
                if undriven {
                    self.station.abandoned()
                } else {
                    self.station.lost()
                }
            }
        }
    }

    fn act(&mut self, actions: Vec<Action>) {
        let mut queue: std::collections::VecDeque<Action> = actions.into();
        while let Some(a) = queue.pop_front() {
            match a {
                Action::Line(characters) => {
                    let place = self.give(characters);
                    self.station.placed(place);
                }
                Action::Refused(length) => {
                    let tells = self.refused.lock().unwrap().tells(Instant::now());
                    if tells {
                        (self.note)(Note::RecordRefused(length));
                    }
                }
                Action::Send(records) => {
                    let Some((_, stream)) = &mut self.connection else {
                        continue;
                    };
                    let bytes = wire::blocks(&records);
                    let written = match self.shared.held() {
                        Some(held) => held.write(stream, &bytes),
                        None => stream
                            .write_all(&bytes)
                            .map_err(|e| Failed::Broken(e.to_string())),
                    };
                    if let Err(failed) = written {
                        queue.extend(self.write_failed(failed));
                    }
                }
                Action::Connect => {
                    self.attempt += 1;
                    let (n, e, tx) = (self.attempt, self.endpoint, self.tx.clone());
                    let failed = tx.clone();
                    let called = listen::start("tcpnje call", move || {
                        let m = match open(&e) {
                            Ok(stream) => Message::Opened(n, stream),
                            Err((why, nak)) => Message::Failed(n, why, nak),
                        };
                        let _ = tx.send(m);
                    });
                    if let Err(e) = called {
                        let _ = failed.send(Message::Failed(n, e.to_string(), None));
                    }
                }
                Action::Close => {
                    let broken = self.broken.take();
                    for (_, stream) in self.connection.take().into_iter().chain(broken) {
                        self.shared.close(&stream);
                    }
                }
            }
        }
    }
}

/// This side's connection to the partner, opened: OPEN sent, ACK come;
/// else why not, and the NAK's reason.
fn open(e: &Endpoint) -> Result<TcpStream, (String, Option<u8>)> {
    let mut s =
        TcpStream::connect_timeout(&e.partner, CONNECTING).map_err(|x| (x.to_string(), None))?;
    let rip = s
        .local_addr()
        .map(|a| Endpoint::ip(a.ip()))
        .unwrap_or([0; 4]);
    let open = Control {
        kind: Kind::Open,
        rhost: e.lnode,
        rip,
        ohost: e.rnode,
        oip: Endpoint::ip(e.partner.ip()),
        reason: 0,
    };
    let fail = |x: io::Error| (x.to_string(), None);
    s.write_all(&open.encode()).map_err(fail)?;
    s.set_read_timeout(Some(OPEN_WAIT)).map_err(fail)?;
    let mut b = [0u8; CONTROL];
    s.read_exact(&mut b).map_err(fail)?;
    s.set_read_timeout(None).map_err(fail)?;
    match Control::decode(&b) {
        Some(c) if c.kind == Kind::Ack => Ok(s),
        Some(c) if c.kind == Kind::Nak => Err(("NAK".to_string(), Some(c.reason))),
        _ => Err(("no ACK or NAK".to_string(), None)),
    }
}

/// Reads the blocks of the connection of number `n` until it ends; no more
/// than [`Held`] has room for.
fn blocks(stream: TcpStream, n: u64, held: &Arc<Held>, tx: &Sender<Message>) {
    let mut s = Reading { stream, held };
    let why = loop {
        let mut h = [0u8; HEADER];
        if let Err(e) = s.read_exact(&mut h) {
            break if e.kind() == io::ErrorKind::UnexpectedEof {
                "closed by the partner".to_string()
            } else {
                e.to_string()
            };
        }
        let length = wire::length(&h);
        if length < HEADER {
            break format!("a block of length {length}");
        }
        let mut body = vec![0u8; length - HEADER];
        if let Err(e) = s.read_exact(&mut body) {
            break e.to_string();
        }
        match wire::records(&body) {
            Some(records) => {
                for record in records {
                    // Without a place the connection is given up: the write
                    // that fails tells it.
                    let Some(place) = held.place(record.len()) else {
                        return;
                    };
                    if tx.send(Message::Record(n, record, place)).is_err() {
                        return;
                    }
                }
            }
            None => break "a record runs past its block".to_string(),
        }
    };
    let _ = tx.send(Message::Lost(n, why));
}

#[cfg(test)]
mod tests;
