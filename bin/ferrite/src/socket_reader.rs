//! A card reader that takes its decks from a TCP port (`socket-reader`).
//! Each connection sends one deck, which goes to the machine whole when the
//! sender closes the connection. A connection has its turn once its first
//! byte is there: that of a `socket-punch` is made with the first card of a
//! deck and silent until its last. What waits is bounded (D267).

use std::io::{self, Read};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use ferrite_cpc::Input;
use ferrite_devices::reader::{Card, CardReader};
use ferrite_host::listen::{Failures, of_one};
use ferrite_host::outbox;
use ferrite_host::seldom::Seldom;
use ferrite_host::waiting::{Place, Queue};
use ferrite_se::config::DeckFormat;

use crate::{NOTICE_EVERY, SocketReader, card};

/// What a socket reader takes.
#[derive(Clone, Copy, Debug)]
pub struct Limits {
    /// The cards of a deck at most; and with so many in the hopper the next
    /// deck waits with its sender. A reader feeds 1,200 cards a minute, so
    /// that these last some 14 hours.
    pub cards: usize,
    /// How long a sender may send nothing.
    pub silence: Duration,
    /// How long a deck may take as a whole, from when the reader begins to
    /// read it: its wait for its turn and for room in the hopper is not the
    /// sender's.
    pub deck: Duration,
    /// The connections of the port at most, on all its addresses together,
    /// silent ones among them; an address that waits for its next connection
    /// has a place for it. The next ones wait until one of these ends.
    pub connections: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            cards: 1_000_000,
            silence: Duration::from_secs(300),
            deck: Duration::from_secs(600),
            connections: 64,
        }
    }
}

/// How often the hopper is looked at while the next deck waits for room.
const LOOK: Duration = Duration::from_millis(250);

/// How often the connections that sent nothing yet are looked at.
const FIRST_BYTE: Duration = Duration::from_millis(20);

/// The bytes of a line that a card can need: 80 characters of UTF-8.
const LINE: usize = 4 * 80;

/// Cuts a deck into cards as its bytes come, so that it takes no more
/// storage than its cards do, however long its lines are.
pub(crate) struct Cutter {
    format: DeckFormat,
    /// The bytes of the card that has begun.
    begun: Vec<u8>,
    /// Bytes of its line were left out.
    cut: bool,
    cards: Vec<Card>,
}

impl Cutter {
    pub(crate) fn new(format: DeckFormat) -> Self {
        Self {
            format,
            begun: Vec::new(),
            cut: false,
            cards: Vec::new(),
        }
    }

    /// Takes the next bytes of the deck; false once it has more than `most`
    /// cards.
    pub(crate) fn feed(&mut self, bytes: &[u8], most: usize) -> bool {
        for &b in bytes {
            match self.format {
                DeckFormat::Text if b == b'\n' => {
                    if !self.cut && self.begun.last() == Some(&b'\r') {
                        self.begun.pop();
                    }
                    self.punch();
                }
                DeckFormat::Text if self.begun.len() == LINE => self.cut = true,
                DeckFormat::Text => self.begun.push(b),
                DeckFormat::Binary => {
                    self.begun.push(b);
                    if self.begun.len() == 80 {
                        self.punch();
                    }
                }
            }
            if self.cards.len() + usize::from(!self.begun.is_empty()) > most {
                return false;
            }
        }
        true
    }

    fn punch(&mut self) {
        self.cards.push(match self.format {
            DeckFormat::Text => card(&ferrite_media::ebcdic::encode(&String::from_utf8_lossy(
                &self.begun,
            ))),
            DeckFormat::Binary => card(&self.begun),
        });
        self.begun.clear();
        self.cut = false;
    }

    /// The deck, all of it taken.
    pub(crate) fn end(mut self) -> Vec<Card> {
        if !self.begun.is_empty() {
            self.punch();
        }
        self.cards
    }
}

/// Serves a socket reader, whose hopper is `hopper`: each connection sends
/// one deck, which goes to the machine as [`Input::Deck`] when the
/// connection closes. One that is not taken is told
/// ([`Input::DeckRefused`]). The `listeners` are those of the reader's one
/// port, as on 127.0.0.1 and `::1`.
pub fn serve_reader(
    listeners: Vec<TcpListener>,
    reader: &SocketReader,
    hopper: Arc<Mutex<CardReader>>,
    inputs: Sender<Input>,
) {
    serve_reader_with(listeners, reader, hopper, inputs, Limits::default());
}

/// [`serve_reader`] with other limits.
pub fn serve_reader_with(
    listeners: Vec<TcpListener>,
    reader: &SocketReader,
    hopper: Arc<Mutex<CardReader>>,
    inputs: Sender<Input>,
    limits: Limits,
) {
    let port = Port {
        device: reader.device,
        format: reader.format,
        hopper,
        limits,
        way: Queue::new(1),
        refusals: Seldom::new(NOTICE_EVERY),
    };
    let places = Queue::new(limits.connections);
    let (accepted, connections) = channel();
    for listener in listeners {
        let (places, accepted) = (Arc::clone(&places), accepted.clone());
        let tell = crate::port_teller(
            format!("card reader {:03X}{}", reader.device, on(&listener)),
            inputs.clone(),
        );
        thread::spawn(move || {
            let mut failures = Failures::default();
            loop {
                let Some(place) = places.place(LOOK) else {
                    continue;
                };
                match listener.accept() {
                    Ok((stream, from)) => {
                        failures.over();
                        let connection = Connection {
                            stream,
                            from,
                            since: Instant::now(),
                            _place: place,
                        };
                        if accepted.send(connection).is_err() {
                            return;
                        }
                    }
                    Err(e) if of_one(&e) => {}
                    // It can fail for long, as without a file descriptor.
                    Err(e) => {
                        if let Some(text) = failures.text(&e) {
                            tell(text);
                        }
                        thread::sleep(LOOK);
                    }
                }
            }
        });
    }
    thread::spawn(move || port.serve(&connections, &inputs));
}

/// Where a listener is, for the operator.
fn on(listener: &TcpListener) -> String {
    let at = listener.local_addr();
    at.map_or_else(|_| String::new(), |at| format!(" on {at}"))
}

/// A connection to a reader's port.
struct Connection {
    stream: TcpStream,
    from: SocketAddr,
    /// When it was accepted.
    since: Instant,
    /// Its place among the connections of the port.
    _place: Place,
}

/// What a connection that is looked at has.
enum First {
    /// Its deck has begun.
    Byte,
    Nothing,
    /// It ended without a byte.
    End,
}

impl Connection {
    /// Looks for its first byte, and does not wait for it.
    fn first(&self) -> First {
        // An accepted stream can have the mode of its listener.
        if self.stream.set_nonblocking(true).is_err() {
            return First::End;
        }
        let first = match self.stream.peek(&mut [0]) {
            Ok(0) => First::End,
            Ok(_) => First::Byte,
            Err(e)
                if matches!(
                    e.kind(),
                    io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted
                ) =>
            {
                First::Nothing
            }
            Err(_) => First::End,
        };
        if self.stream.set_nonblocking(false).is_err() {
            return First::End;
        }
        first
    }
}

/// A reader's port, for all its listeners together.
struct Port {
    device: u16,
    format: DeckFormat,
    hopper: Arc<Mutex<CardReader>>,
    limits: Limits,
    /// One deck at a time is on its way to the hopper.
    way: Arc<Queue>,
    refusals: Seldom,
}

impl Port {
    /// Takes the decks of `connections`, one at a time: of those with a byte
    /// that which was accepted first. One that sends nothing holds nobody
    /// up, and is closed after the time of [`Limits::silence`]: no deck, and
    /// no message.
    fn serve(mut self, connections: &Receiver<Connection>, inputs: &Sender<Input>) {
        let mut waiting: Vec<Connection> = Vec::new();
        loop {
            let next = if waiting.is_empty() {
                connections
                    .recv()
                    .map_err(|_| RecvTimeoutError::Disconnected)
            } else {
                connections.recv_timeout(FIRST_BYTE)
            };
            match next {
                Ok(connection) => waiting.push(connection),
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => return,
            }
            waiting.extend(connections.try_iter());
            let silence = self.limits.silence;
            let mut begun = None;
            let mut at = 0;
            while at < waiting.len() {
                match waiting[at].first() {
                    First::Byte => {
                        begun = Some(waiting.remove(at));
                        break;
                    }
                    First::Nothing if waiting[at].since.elapsed() < silence => at += 1,
                    First::Nothing | First::End => drop(waiting.remove(at)),
                }
            }
            if let Some(Connection {
                stream,
                from,
                _place,
                ..
            }) = begun
                && let Some(input) = self.deck(stream, from)
                && inputs.send(input).is_err()
            {
                return;
            }
        }
    }

    /// What a sender's connection gives for the machine. The sender waits,
    /// not yet read, until there is room for a deck.
    fn deck(&mut self, stream: TcpStream, from: SocketAddr) -> Option<Input> {
        let place = loop {
            if let Some(place) = self.way.place(LOOK) {
                break place;
            }
        };
        while self.hopper.lock().unwrap().hopper.len() >= self.limits.cards {
            thread::sleep(LOOK);
        }
        let device = self.device;
        match receive(&stream, self.format, self.limits) {
            Ok(cards) if cards.is_empty() => None,
            Ok(cards) => Some(Input::Deck {
                device,
                cards,
                place,
            }),
            Err(why) => {
                // No orderly end, which the sender would take for yes.
                outbox::reset(stream);
                let refusals = &mut self.refusals;
                if !refusals.tells(Instant::now()) {
                    return None;
                }
                let more = refusals
                    .rest()
                    .map_or_else(String::new, |n| format!(" ({n} more not shown)"));
                Some(Input::DeckRefused {
                    device,
                    text: format!("the deck from {from} is not taken: {why}{more}"),
                })
            }
        }
    }
}

/// Whether the sender has closed the connection, and all it sent was read:
/// without waiting, for a deck whose end came as its time ran out.
fn ended(mut stream: &TcpStream) -> bool {
    stream.set_nonblocking(true).is_ok() && matches!(stream.read(&mut [0]), Ok(0))
}

/// The deck that a connection sends; none for one without a byte.
///
/// # Errors
///
/// Why it is not taken.
fn receive(
    mut stream: &TcpStream,
    format: DeckFormat,
    limits: Limits,
) -> Result<Vec<Card>, String> {
    let end = Instant::now() + limits.deck;
    let mut deck = Cutter::new(format);
    let mut buf = vec![0; 1 << 16];
    let mut any = false;
    let late = || {
        format!(
            "it was not complete after {} s; the sender must close the connection after the last \
             card (nc -N)",
            limits.deck.as_secs()
        )
    };
    loop {
        // Looked at after each read too, for a sender that is never silent.
        let left = end.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return if ended(stream) {
                Ok(deck.end())
            } else {
                Err(late())
            };
        }
        let _ = stream.set_read_timeout(Some(limits.silence.min(left)));
        let n = match stream.read(&mut buf) {
            Ok(0) => return Ok(deck.end()),
            Ok(n) => n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            // Nothing was sent: no deck, and no message.
            Err(_) if !any => return Ok(Vec::new()),
            Err(e)
                if matches!(
                    e.kind(),
                    io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
                ) =>
            {
                if left < limits.silence {
                    return Err(late());
                }
                return Err(format!(
                    "nothing came for {} s; the sender must close the connection after the last \
                     card (nc -N)",
                    limits.silence.as_secs()
                ));
            }
            Err(e) => return Err(format!("the connection broke: {e}")),
        };
        any = true;
        if !deck.feed(&buf[..n], limits.cards) {
            return Err(format!("it has more than {} cards", limits.cards));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A deck that is whole when its time is over is taken, one that is not
    /// is refused, without waiting.
    #[test]
    fn a_deck_whose_end_comes_with_its_time() {
        let limits = Limits {
            deck: Duration::ZERO,
            ..Limits::default()
        };
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let sender = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        let (stream, _) = listener.accept().unwrap();
        let late = receive(&stream, DeckFormat::Binary, limits).unwrap_err();
        assert!(late.starts_with("it was not complete after 0 s"), "{late}");
        drop(sender);
        // The end is there once the host has handed it over.
        stream.set_nonblocking(false).unwrap();
        assert_eq!(stream.peek(&mut [0]).unwrap(), 0);
        let none = receive(&stream, DeckFormat::Binary, limits);
        assert_eq!(none, Ok(Vec::new()));
    }

    /// The cards of a deck are those of the deck file with the same bytes,
    /// however the bytes come.
    #[test]
    fn cuts_the_cards_of_a_deck_file() {
        let wide = "\u{20AC}".repeat(90);
        let edge = [&[b'A'; LINE - 1][..], b"\r\nB"].concat();
        let long = [&[b'A'; LINE][..], b"\r\nB"].concat();
        let decks: [&[u8]; 12] = [
            b"",
            b"\n",
            b"\n\n",
            b"A",
            b"A\r",
            b"A\r\r\nB\r\n\r\n",
            b"//J JOB\n// EXEC PGM=X\r\nlast",
            b"\xFF\xC3\n\xE2\x82\n\xC3\xA4 \xF0\x9F",
            wide.as_bytes(),
            &edge,
            &long,
            &[0x40; 161],
        ];
        for format in [DeckFormat::Text, DeckFormat::Binary] {
            for bytes in decks {
                let want = whole(bytes, format);
                for at in 0..=bytes.len() {
                    let mut c = Cutter::new(format);
                    assert!(c.feed(&bytes[..at], 100) && c.feed(&bytes[at..], 100));
                    assert_eq!(c.end(), want, "{format:?} {bytes:02X?} at {at}");
                }
            }
        }
    }

    /// The cards of a deck as they are cut from the whole of it.
    fn whole(bytes: &[u8], format: DeckFormat) -> Vec<Card> {
        match format {
            DeckFormat::Binary => bytes.chunks(80).map(card).collect(),
            DeckFormat::Text => String::from_utf8_lossy(bytes)
                .lines()
                .map(|l| card(&ferrite_media::ebcdic::encode(l)))
                .collect(),
        }
    }

    #[test]
    fn a_deck_has_a_most_of_cards() {
        for (format, fits, over) in [
            (DeckFormat::Text, &b"\n\n\n"[..], &b"\n\n\nA"[..]),
            (DeckFormat::Binary, &[0; 240], &[0; 241]),
        ] {
            assert!(Cutter::new(format).feed(fits, 3));
            assert!(!Cutter::new(format).feed(over, 3));
        }
        // A line without an end takes no more storage than a card needs.
        let mut c = Cutter::new(DeckFormat::Text);
        assert!(c.feed(&[b'A'; 100_000], 1));
        assert_eq!(c.begun.len(), LINE);
    }
}
