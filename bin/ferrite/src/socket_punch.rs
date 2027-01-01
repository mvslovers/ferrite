//! A card punch that sends its cards over TCP (`socket-punch`, D270), the
//! counterpart of the socket reader: a connection carries one deck.
//!
//! - **The end of a deck.** The punch has no mark for it: the end of file is a
//!   reader's, or of the feature that reads in the punch (GA24-3312-9 p. 22,
//!   GA21-9124-5 p. 90). So a deck ends when no card was punched for the
//!   `pause` of the device's entry. That time runs only while a CPU is not
//!   stopped, the punch is ready and no connection is waited for, and
//!   begins anew after each, or after a gap in the host's time. [`MOST`]
//!   cards end a deck too.
//! - **The connection** is made with the first card, so that a missing other
//!   end is noticed at once, and not after a job that the system has done
//!   with by then: without one the punch is not ready, as one whose file
//!   cannot be written (D259). The
//!   cards go out when the deck has ended, never before: a receiver takes
//!   the end of the connection for the end of the deck, and the host of a
//!   sender that is killed ends it in order. For the same reason the
//!   connection is reset, not closed, if it ends before the last byte.
//! - **A deck is kept** until the other end has closed the connection after
//!   the punch has. If it breaks before, the deck is sent again on a new
//!   one: each deck arrives at least once. One deck is on its way at a
//!   time, in order. With [`MOST`] cards kept the punch is not ready.
//! - **What is not sent** goes to a file in the CPC directory: a deck that a
//!   reset broke off, or that was open while a system was up when the run
//!   ended, as it can be half a job, and what the end of the run left.

use std::collections::VecDeque;
use std::fs::OpenOptions;
use std::io::{self, Read, Write};
use std::net::{Shutdown, SocketAddr, TcpListener, TcpStream, ToSocketAddrs};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::{Duration, Instant, SystemTime};

use ferrite_ccw::{DataTransfer, Device, Effect, Failure, Flushed};
use ferrite_cpc::{Fate, Input};
use ferrite_devices::punch::CardPunch;
use ferrite_devices::reader::Card;
use ferrite_host::listen::{self, of_one};
use ferrite_host::tcpnje::keepalive;
use ferrite_se::config::{DeckFormat, host_and_port};
use jiff::{Timestamp, tz::TimeZone};

/// The cards that a punch keeps at most, in all its decks: as many as a
/// socket reader takes in one.
pub const MOST: usize = 1_000_000;

/// The times and limits of a punch.
#[derive(Clone, Copy, Debug)]
pub struct Limits {
    /// A deck ends after this time without a card.
    pub pause: Duration,
    /// The cards kept at most.
    pub cards: usize,
    /// How long after a connection the other end may be missing before the
    /// punch is not ready, as a script that takes one connection after the
    /// other is away between two; and how long an attempt to connect may be
    /// without an answer.
    pub missing: Duration,
    /// How long the other end may take no byte, or not close, before the
    /// operator is told.
    pub silence: Duration,
}

impl Limits {
    /// Those of a punch with this `pause`.
    pub fn new(pause: Duration) -> Self {
        Self {
            pause,
            cards: MOST,
            missing: Duration::from_secs(1),
            silence: Duration::from_secs(60),
        }
    }
}

/// How often the pause is counted.
const TICK: Duration = Duration::from_millis(100);

/// A tick that took this long is a gap in the host's time: the process was
/// stopped, or the host slept.
const GAP: Duration = Duration::from_secs(2);

/// How often a connection that has nothing to do is looked at.
const LOOK: Duration = Duration::from_millis(100);

/// How often a connection that takes no more, or is to be closed by the
/// other end, is looked at.
const BUSY: Duration = Duration::from_millis(10);

/// The longest an attempt to connect may take.
const CONNECTING: Duration = Duration::from_secs(5);

/// How long an address that takes no connection is left alone.
const RETRY: Duration = Duration::from_secs(1);

/// The longest wait before a deck whose connection broke is sent again; the
/// first is a second, and each doubles.
const LONGEST_WAIT: Duration = Duration::from_secs(60);

/// How long a reset may come behind the other end's close: a program that
/// closed before the deck reached it has not read it.
const LATE_RESET: Duration = Duration::from_millis(100);

/// The other end of the connections.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Endpoint {
    /// The punch connects to it, `host:port`.
    Connect(String),
    /// It connects to this address and port.
    Listen(String, u16),
}

/// Why a deck ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum End {
    Pause,
    Most,
    Run,
}

/// The cards of a deck, as they are sent.
#[derive(Debug, Default)]
struct Deck {
    bytes: Arc<Vec<u8>>,
    cards: usize,
    end: Option<End>,
    /// All of it and the end were sent; the other end has not closed yet.
    sent: bool,
    /// All of it was sent on a connection that broke then.
    maybe: bool,
}

impl Deck {
    fn count(&self) -> String {
        if self.cards == 1 {
            "1 card".into()
        } else {
            format!("{} cards", self.cards)
        }
    }
}

#[derive(Debug, Default)]
struct State {
    /// The decks kept, the oldest first; only the last can be open.
    decks: VecDeque<Deck>,
    /// The decks that a reset broke off, on their way to a file.
    broken_off: Vec<Deck>,
    /// Some of these are being written, outside the lock.
    writing: bool,
    /// What the end of the run is to tell of those written after it began.
    written: Vec<String>,
    /// The cards of `decks` and `broken_off`.
    cards: usize,
    /// A card came since the connection ended: another is wanted before the
    /// deck's end.
    wanted: bool,
    /// Why the last connections broke, until there is another.
    trouble: Option<String>,
    /// Since when a connection is wanted and there is none, and why. An
    /// attempt that has no answer lasts longer than the other end may be
    /// missing (on Windows also one that is refused), so the time counts
    /// and not the attempt's end.
    seeking: Option<(Instant, String)>,
    /// When the last connection ended.
    ended: Option<Instant>,
    /// The device is not ready.
    not_ready: bool,
    /// The time without a card, as counted.
    rested: Duration,
    /// The run ends: the device has nothing more to say.
    ending: bool,
    /// The threads are to end.
    closed: bool,
}

impl State {
    fn open(&mut self) -> Option<&mut Deck> {
        self.decks.back_mut().filter(|d| d.end.is_none())
    }

    /// Ends the open deck, if there is one.
    fn end(&mut self, why: End) {
        if let Some(d) = self.open() {
            d.end = Some(why);
        }
    }

    /// Whether the oldest deck needs a connection.
    fn wants_connection(&self) -> bool {
        self.decks
            .front()
            .is_some_and(|d| d.end.is_some() || self.wanted)
    }

    /// Why the punch is not ready, if it is not.
    fn blocked(&self, limits: &Limits) -> Option<String> {
        if self.trouble.is_some() {
            return self.trouble.clone();
        }
        if let Some((since, why)) = &self.seeking
            && since.elapsed() >= limits.missing
        {
            return Some(why.clone());
        }
        (self.cards >= limits.cards).then(|| {
            format!(
                "{} cards are kept until the other end has taken them",
                self.cards
            )
        })
    }
}

/// What the device, its threads and the end of the run share.
#[derive(Debug)]
struct Shared {
    device: u16,
    format: DeckFormat,
    /// The CPC directory.
    dir: PathBuf,
    limits: Limits,
    state: Mutex<State>,
    changed: Condvar,
}

impl Shared {
    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Waits for a change, `at_most` so long.
    fn wait<'a>(&self, state: MutexGuard<'a, State>, at_most: Duration) -> MutexGuard<'a, State> {
        self.changed
            .wait_timeout(state, at_most)
            .unwrap_or_else(PoisonError::into_inner)
            .0
    }

    /// Lets `time` pass; false if the threads are to end.
    fn pass(&self, time: Duration) -> bool {
        let until = Instant::now() + time;
        let mut state = self.state();
        loop {
            let left = until.saturating_duration_since(Instant::now());
            if state.closed || left.is_zero() {
                return !state.closed;
            }
            state = self.wait(state, left);
        }
    }

    /// Writes a deck that is not sent to a file of its own in the CPC
    /// directory: the message for the operator.
    fn keep(&self, deck: &Deck, why: &str) -> String {
        match write_new(&self.dir, self.device, self.format, &deck.bytes) {
            Ok(path) => format!(
                "a deck of {} {why}; it is in {}",
                deck.count(),
                path.display()
            ),
            Err(e) => format!(
                "a deck of {} {why}, and it is lost, as it cannot be written to a file: {e}",
                deck.count()
            ),
        }
    }
}

/// Writes `bytes` to a new file of `dir`, named by the device and the time.
fn write_new(dir: &Path, device: u16, format: DeckFormat, bytes: &[u8]) -> Result<PathBuf, String> {
    let now = Timestamp::try_from(SystemTime::now())
        .unwrap_or_default()
        .to_zoned(TimeZone::system())
        .strftime("%Y%m%d-%H%M%S")
        .to_string();
    let extension = match format {
        DeckFormat::Text => "txt",
        DeckFormat::Binary => "bin",
    };
    let mut number = 1;
    loop {
        let beside = if number == 1 {
            String::new()
        } else {
            format!("-{number}")
        };
        let path = dir.join(format!("{device:03X}-not-sent-{now}{beside}.{extension}"));
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        match options.open(&path) {
            Ok(mut file) => {
                return file
                    .write_all(bytes)
                    .map(|()| path.clone())
                    .map_err(|e| format!("{}: {e}", path.display()));
            }
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => number += 1,
            Err(e) => return Err(format!("{}: {e}", path.display())),
        }
    }
}

/// The bytes of a card in a punch file or a deck: 80 of EBCDIC, or a line
/// of ASCII without the trailing blanks.
pub(crate) fn card_bytes(card: &Card, format: DeckFormat, out: &mut Vec<u8>) {
    match format {
        DeckFormat::Binary => out.extend_from_slice(card),
        DeckFormat::Text => {
            out.extend(ferrite_media::ebcdic::decode(card).trim_end().bytes());
            out.push(b'\n');
        }
    }
}

/// The sending side of a punch: what serves it and what the end of the run
/// asks. Its threads end with it.
#[derive(Debug)]
pub struct SocketPunch {
    /// The device number.
    pub device: u16,
    /// The other end.
    pub endpoint: Endpoint,
    shared: Arc<Shared>,
}

/// The punch as the channel sees it.
pub struct Punch {
    punch: CardPunch,
    shared: Arc<Shared>,
}

/// A punch that sends its cards to `endpoint`: the device, and its sending
/// side, which [`SocketPunch::serve`] starts. What is not sent goes to
/// `dir`.
pub fn punch(
    device: u16,
    punch: CardPunch,
    endpoint: Endpoint,
    format: DeckFormat,
    dir: &Path,
    limits: Limits,
) -> (Punch, SocketPunch) {
    let shared = Arc::new(Shared {
        device,
        format,
        dir: dir.to_path_buf(),
        limits,
        state: Mutex::default(),
        changed: Condvar::new(),
    });
    (
        Punch {
            punch,
            shared: Arc::clone(&shared),
        },
        SocketPunch {
            device,
            endpoint,
            shared,
        },
    )
}

impl Punch {
    fn keep(&mut self, cards: &[(Card, u8)]) {
        let limits = &self.shared.limits;
        let mut state = self.shared.state();
        for (card, _) in cards {
            if state.open().is_none() {
                state.decks.push_back(Deck::default());
            }
            let deck = state.decks.back_mut().expect("the open deck");
            card_bytes(card, self.shared.format, Arc::make_mut(&mut deck.bytes));
            deck.cards += 1;
            if deck.cards >= limits.cards {
                deck.end = Some(End::Most);
            }
            state.cards += 1;
        }
        state.wanted = true;
        state.rested = Duration::ZERO;
        if state.blocked(limits).is_some() {
            state.not_ready = true;
            self.punch.set_ready(false);
        }
        drop(state);
        self.shared.changed.notify_all();
    }
}

impl Device for Punch {
    fn execute(&mut self, command: u8, data: &mut dyn DataTransfer) -> u8 {
        let status = self.punch.execute(command, data);
        let cards = self.punch.take_cards();
        if !cards.is_empty() {
            self.keep(&cards);
        }
        status
    }

    fn deferred(&mut self) -> Option<(u64, u8)> {
        self.punch.deferred()
    }

    fn status(&mut self) -> Option<u8> {
        self.punch.status()
    }

    /// A reset, also that of a load, breaks an open deck off: what the
    /// system punches next is another's.
    fn reset(&mut self) {
        self.punch.reset();
        let mut state = self.shared.state();
        if state.open().is_some() {
            let deck = state.decks.pop_back().expect("the open deck");
            state.broken_off.push(deck);
            drop(state);
            self.shared.changed.notify_all();
        }
    }

    /// Nothing is written here: the threads send. This makes the punch not
    /// ready or ready, and has itself called again while a deck is kept, as
    /// the other end can go at any time. No other device writes for that.
    fn flush(&mut self, _before: Option<Instant>) -> Flushed {
        let mut state = self.shared.state();
        if state.ending {
            return Flushed::default();
        }
        let blocked = state.blocked(&self.shared.limits);
        let ready = state.not_ready && blocked.is_none();
        if ready {
            self.punch.set_ready(true);
            state.rested = Duration::ZERO;
        } else if blocked.is_some() && !state.not_ready {
            self.punch.set_ready(false);
        }
        state.not_ready = blocked.is_some();
        Flushed {
            oldest: None,
            again: state.not_ready || !state.decks.is_empty(),
            failure: blocked.map(|error| Failure {
                error,
                effect: Effect::InterventionRequired,
            }),
            ready,
        }
    }
}

impl Drop for SocketPunch {
    fn drop(&mut self) {
        self.close();
    }
}

impl SocketPunch {
    /// Sends the decks, on threads of its own, to the clients of
    /// `listeners` or to the address of the endpoint. `stopped` says whether
    /// every CPU is stopped.
    pub fn serve(
        &self,
        listeners: Vec<TcpListener>,
        stopped: impl Fn() -> bool + Send + 'static,
        reports: std::sync::mpsc::Sender<Input>,
    ) {
        let device = self.device;
        let tell = move |text: String, fate: Fate| {
            let _ = reports.send(Input::Punched { device, text, fate });
        };
        let (shared, to) = (Arc::clone(&self.shared), tell.clone());
        thread::spawn(move || count(&shared, &stopped, &to));
        for l in &listeners {
            // Asked while a connection is wanted, not waited for.
            let _ = l.set_nonblocking(true);
        }
        let name = match &self.endpoint {
            Endpoint::Connect(address) => address.clone(),
            Endpoint::Listen(bind, port) => {
                format!("the client of {}", listen::address(bind, *port))
            }
        };
        let sender = Sender {
            shared: Arc::clone(&self.shared),
            endpoint: self.endpoint.clone(),
            listeners,
            name,
        };
        thread::spawn(move || sender.run(&tell));
    }

    /// The run ends, and the CPUs have. An open deck ends with it, but not
    /// if a system is `up`: then it may be half a job, and is not sent.
    pub fn end(&self, up: bool) {
        let mut state = self.shared.state();
        state.ending = true;
        if !up {
            state.end(End::Run);
        }
        drop(state);
        self.shared.changed.notify_all();
    }

    /// After [`Self::end`]: waits until `until` for the decks to be taken.
    /// What is left goes to files: a message for each deck.
    pub fn finish(&self, until: Instant) -> Vec<String> {
        let shared = &self.shared;
        let mut state = shared.state();
        while state.decks.iter().any(|d| d.end.is_some()) {
            let left = until.saturating_duration_since(Instant::now());
            if left.is_zero() {
                break;
            }
            state = shared.wait(state, left);
        }
        // A file that is being written is finished, however long it takes,
        // as those written below are.
        while state.writing {
            state = shared.wait(state, TICK);
        }
        // From here on the thread neither sends nor ends a deck.
        state.closed = true;
        let written = std::mem::take(&mut state.written);
        let broken_off = std::mem::take(&mut state.broken_off);
        let decks = std::mem::take(&mut state.decks);
        let seeking = state.seeking.take().map(|(_, why)| why);
        let trouble = state.trouble.take().or(seeking);
        drop(state);
        shared.changed.notify_all();
        let not_sent = match trouble {
            Some(why) => format!("was not sent ({why})"),
            None => "was not sent before the end of the run".to_string(),
        };
        let broken_off = broken_off.iter().map(|d| shared.keep(d, BROKEN_OFF));
        let decks = decks.iter().map(|d| {
            let why = if d.end.is_none() {
                "was not complete when the run ended with a system up, and is not sent"
            } else if d.sent || d.maybe {
                "was sent, but the other end has not confirmed it by closing the connection, so \
                 that it may have it or not"
            } else {
                &not_sent
            };
            shared.keep(d, why)
        });
        written.into_iter().chain(broken_off).chain(decks).collect()
    }

    fn close(&self) {
        self.shared.state().closed = true;
        self.shared.changed.notify_all();
    }
}

/// What a deck is that a reset broke off.
const BROKEN_OFF: &str = "was broken off by a reset, and is not sent";

/// Counts the time without a card, and ends the open deck after the pause;
/// writes the decks that a reset broke off.
fn count(shared: &Shared, stopped: &impl Fn() -> bool, tell: &impl Fn(String, Fate)) {
    let mut last = Instant::now();
    let mut state = shared.state();
    while !state.closed {
        if !state.broken_off.is_empty() {
            let decks = std::mem::take(&mut state.broken_off);
            state.writing = true;
            drop(state);
            let texts: Vec<_> = decks.iter().map(|d| shared.keep(d, BROKEN_OFF)).collect();
            state = shared.state();
            state.writing = false;
            state.cards -= decks.iter().map(|d| d.cards).sum::<usize>();
            if state.ending {
                state.written.extend(texts);
            } else {
                for text in texts {
                    tell(text, Fate::NotSent);
                }
            }
            shared.changed.notify_all();
            continue;
        }
        if state.open().is_none() {
            state = shared
                .changed
                .wait(state)
                .unwrap_or_else(PoisonError::into_inner);
            last = Instant::now();
            continue;
        }
        let now = Instant::now();
        let step = now - last;
        last = now;
        if step > GAP || state.not_ready || state.seeking.is_some() || stopped() {
            state.rested = Duration::ZERO;
        } else {
            state.rested += step;
        }
        if state.rested >= shared.limits.pause && !state.ending {
            state.end(End::Pause);
            shared.changed.notify_all();
            continue;
        }
        state = shared.wait(state, TICK);
    }
}

/// Why a connection ended without the deck.
enum Lost {
    /// The threads are to end.
    Closed,
    /// It broke before all was sent.
    Before(String),
    /// It broke after all was sent.
    After(String),
}

/// The thread that sends.
struct Sender {
    shared: Arc<Shared>,
    endpoint: Endpoint,
    listeners: Vec<TcpListener>,
    /// The other end, for the operator.
    name: String,
}

impl Sender {
    fn run(&self, tell: &impl Fn(String, Fate)) {
        let mut wait = RETRY;
        loop {
            let Some(stream) = self.connected() else {
                return;
            };
            let Some(deck) = self.ended(&stream) else {
                drop(stream);
                let mut state = self.shared.state();
                state.ended = Some(Instant::now());
                if state.closed {
                    return;
                }
                continue;
            };
            let (bytes, count) = deck;
            let result = self.send(&stream, &bytes, &count, tell);
            drop(stream);
            self.shared.state().ended = Some(Instant::now());
            let (why, again) = match result {
                Ok(()) => {
                    wait = RETRY;
                    if !self.taken(tell) {
                        return;
                    }
                    continue;
                }
                Err(Lost::Closed) => return,
                Err(Lost::Before(why)) => (why, "it is sent again"),
                Err(Lost::After(why)) => (
                    why,
                    "all of it had been sent, it is sent again and may arrive twice",
                ),
            };
            tell(
                format!(
                    "the connection to {} broke with a deck of {count}: {why}; {again}",
                    self.name
                ),
                Fate::Waiting,
            );
            // One break is not yet a missing end: the next connection comes
            // in a second. From the second in a row on it is.
            if wait > RETRY {
                self.shared.state().trouble = Some(format!("{}: {why}", self.name));
            }
            if !self.shared.pass(wait) {
                return;
            }
            wait = (wait * 2).min(LONGEST_WAIT);
        }
    }

    /// The oldest deck was taken: the operator is told, and it is dropped.
    /// False if the end of the run has it already.
    fn taken(&self, tell: &impl Fn(String, Fate)) -> bool {
        let mut state = self.shared.state();
        if state.closed {
            return false;
        }
        let deck = state.decks.pop_front().expect("the deck sent");
        state.cards -= deck.cards;
        let why = match deck.end {
            Some(End::Pause) | None => {
                format!("no card came for {} s", self.shared.limits.pause.as_secs())
            }
            Some(End::Most) => format!("a deck has {} cards at most", self.shared.limits.cards),
            Some(End::Run) => "the run ends".into(),
        };
        // Told before the end of the run can see that none is left, as the
        // state is still held.
        tell(
            format!(
                "{} took a deck of {}, ended as {why}",
                self.name,
                deck.count()
            ),
            Fate::Taken,
        );
        drop(state);
        self.shared.changed.notify_all();
        true
    }

    /// A connection, once one is wanted: with the first card of a deck, and
    /// after one that ended with the next card or the deck's end. None if
    /// the threads are to end.
    fn connected(&self) -> Option<TcpStream> {
        loop {
            let since = {
                let mut state = self.shared.state();
                while !state.closed && !state.wants_connection() {
                    state.seeking = None;
                    state.trouble = None;
                    state = self
                        .shared
                        .changed
                        .wait(state)
                        .unwrap_or_else(PoisonError::into_inner);
                }
                if state.closed {
                    return None;
                }
                let none = || (Instant::now(), format!("{}: no connection yet", self.name));
                state.seeking.get_or_insert_with(none).0
            };
            // A client that comes is taken soon; an address that refuses is
            // asked every second.
            let (made, again) = match &self.endpoint {
                Endpoint::Connect(address) => (connect(address), RETRY),
                Endpoint::Listen(..) => (self.accept(), LOOK),
            };
            let made = made.and_then(|s| prepare(&s).map(|()| s).map_err(|e| e.to_string()));
            let missing = {
                let mut state = self.shared.state();
                let missing = state
                    .ended
                    .is_none_or(|e| e.elapsed() >= self.shared.limits.missing);
                match made {
                    Ok(stream) => {
                        state.trouble = None;
                        state.seeking = None;
                        state.wanted = false;
                        state.rested = Duration::ZERO;
                        return Some(stream);
                    }
                    Err(why) => {
                        let why = format!("{}: {why}", self.name);
                        state.seeking = Some((since, why.clone()));
                        if missing {
                            state.trouble = Some(why);
                        }
                    }
                }
                missing
            };
            if !self.shared.pass(if missing { again } else { LOOK }) {
                return None;
            }
        }
    }

    /// The next client, of whichever listener has one: one that fails does
    /// not hide those of the other.
    fn accept(&self) -> Result<TcpStream, String> {
        let mut why = None;
        for l in &self.listeners {
            loop {
                let stream = match l.accept() {
                    Ok((stream, _)) => stream,
                    Err(e) if e.kind() == io::ErrorKind::WouldBlock => break,
                    Err(e) if of_one(&e) => continue,
                    Err(e) => {
                        why = Some(format!("connections cannot be accepted ({e})"));
                        break;
                    }
                };
                // One that went while no deck was there is passed over.
                if stream.set_nonblocking(true).is_ok() && matches!(heard(&stream), Ok(false)) {
                    return Ok(stream);
                }
            }
        }
        Err(why.unwrap_or_else(|| "nobody is connected".into()))
    }

    /// Waits with the connection for the end of the oldest deck: its bytes
    /// and how many cards. None if the connection ends before, or the deck
    /// was broken off, or the threads are to end.
    fn ended(&self, stream: &TcpStream) -> Option<(Arc<Vec<u8>>, String)> {
        let mut state = self.shared.state();
        loop {
            if state.closed {
                return None;
            }
            let deck = state.decks.front()?;
            if deck.end.is_some() {
                return Some((Arc::clone(&deck.bytes), deck.count()));
            }
            if !matches!(heard(stream), Ok(false)) {
                // A reader ends a connection that is silent for long. The
                // next one is made when it is needed.
                state.wanted = false;
                return None;
            }
            state = self.shared.wait(state, LOOK);
        }
    }

    /// Sends a deck, and waits for the other end to close the connection
    /// after it.
    fn send(
        &self,
        stream: &TcpStream,
        bytes: &[u8],
        count: &str,
        tell: &impl Fn(String, Fate),
    ) -> Result<(), Lost> {
        let mut moved = Instant::now();
        let mut told = false;
        let mut silent = |moved: Instant, what: &str| {
            if !told && moved.elapsed() >= self.shared.limits.silence {
                told = true;
                tell(
                    format!(
                        "{} {what} a deck of {count} for {} s; the deck is kept, and those after \
                         it wait",
                        self.name,
                        self.shared.limits.silence.as_secs()
                    ),
                    Fate::Waiting,
                );
            }
        };
        let gone = || Lost::Before("the other end closed it before the end of the deck".into());
        let before = |e: io::Error| Lost::Before(e.to_string());
        let mut at = 0;
        while at < bytes.len() {
            if heard(stream).map_err(before)? {
                return Err(gone());
            }
            match (&*stream).write(&bytes[at..]) {
                Ok(n) => {
                    at += n;
                    moved = Instant::now();
                }
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                    silent(moved, "does not take");
                    if !self.shared.pass(BUSY) {
                        return Err(Lost::Closed);
                    }
                }
                Err(e) => return Err(before(e)),
            }
        }
        if heard(stream).map_err(before)? {
            return Err(gone());
        }
        {
            // In one step for the end of the run: either it has the deck as
            // not sent, and the connection is reset, or as sent.
            let mut state = self.shared.state();
            if state.closed {
                return Err(Lost::Closed);
            }
            // All is written: from now on the host delivers it, whatever
            // becomes of this process.
            socket2::SockRef::from(stream)
                .set_linger(None)
                .and_then(|()| stream.shutdown(Shutdown::Write))
                .map_err(before)?;
            let deck = state.decks.front_mut().expect("the deck sent");
            (deck.sent, deck.maybe) = (true, true);
        }
        moved = Instant::now();
        let mut wait = Duration::from_millis(1);
        let result = loop {
            match heard(stream) {
                Ok(true) => break Ok(()),
                Ok(false) => {
                    silent(moved, "has not closed the connection after");
                    if !self.shared.pass(wait) {
                        return Err(Lost::Closed);
                    }
                    wait = (wait * 2).min(LOOK);
                }
                Err(e) => break Err(e),
            }
        };
        let result = result.and_then(|()| {
            thread::sleep(LATE_RESET);
            match stream.take_error()? {
                Some(e) => Err(e),
                None => Ok(()),
            }
        });
        result.map_err(|e| {
            if let Some(d) = self.shared.state().decks.front_mut() {
                d.sent = false;
            }
            Lost::After(e.to_string())
        })
    }
}

/// Sets up a connection: it does not wait, it is probed while it idles, and
/// until the whole deck is written it ends by a reset, also where the host
/// ends it for a process that was killed.
fn prepare(stream: &TcpStream) -> io::Result<()> {
    stream.set_nonblocking(true)?;
    let _ = keepalive(stream);
    socket2::SockRef::from(stream).set_linger(Some(Duration::ZERO))
}

/// Whether the other end has closed its side. What it sends is read and
/// dropped.
///
/// # Errors
///
/// The connection broke.
fn heard(mut stream: &TcpStream) -> io::Result<bool> {
    let mut dropped = [0; 1024];
    // Not for as long as it sends.
    for _ in 0..16 {
        match stream.read(&mut dropped) {
            Ok(0) => return Ok(true),
            Ok(_) => {}
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => return Ok(false),
            Err(e) => return Err(e),
        }
    }
    Ok(false)
}

/// A connection to `address`: to the first of its addresses that takes one.
fn connect(address: &str) -> Result<TcpStream, String> {
    let mut why = "the name has no address".to_string();
    for at in resolve(address)? {
        match TcpStream::connect_timeout(&at, CONNECTING) {
            Ok(stream) => return Ok(stream),
            Err(e) => why = e.to_string(),
        }
    }
    Err(why)
}

/// The addresses of `address`, `host:port`. An IPv6 address is looked up
/// without its brackets: std leaves one with the name of an interface
/// (`[fe80::1%eth0]:3505`) to the host's name service, which takes none.
fn resolve(address: &str) -> Result<impl Iterator<Item = SocketAddr>, String> {
    let (host, port) =
        host_and_port(address).ok_or_else(|| format!("{address} is not host:port"))?;
    (host, port).to_socket_addrs().map_err(|e| e.to_string())
}

// The names of the interfaces are each system's own.
#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;

    /// The interface of a link-local address by its name.
    #[test]
    fn an_address_with_the_name_of_its_interface() {
        for address in ["[fe80::1%lo]:3505", "fe80::1%lo:3505"] {
            let at: Vec<_> = resolve(address).unwrap().collect();
            assert!(!at.is_empty(), "{address}");
            for a in at {
                let SocketAddr::V6(a) = a else {
                    panic!("{address}: {a}");
                };
                assert_eq!((a.ip().to_string().as_str(), a.port()), ("fe80::1", 3505));
                assert_ne!(a.scope_id(), 0, "{address}");
            }
        }
    }
}
