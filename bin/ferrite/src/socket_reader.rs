//! A card reader that takes its decks from a TCP port (`socket-reader`).
//! Each connection sends one deck, which goes to the machine whole when the
//! sender closes the connection. What waits is bounded (D267).

use std::io::{self, Read};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use ferrite_cpc::Input;
use ferrite_devices::reader::{Card, CardReader};
use ferrite_host::outbox;
use ferrite_host::seldom::Seldom;
use ferrite_host::waiting::Queue;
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
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            cards: 1_000_000,
            silence: Duration::from_secs(300),
        }
    }
}

/// How often the hopper is looked at while the next deck waits for room.
const LOOK: Duration = Duration::from_millis(250);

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
    let port = Arc::new(Port {
        device: reader.device,
        format: reader.format,
        hopper,
        limits,
        way: Queue::new(1),
        refusals: Mutex::new(Seldom::new(NOTICE_EVERY)),
    });
    for listener in listeners {
        let (port, inputs) = (Arc::clone(&port), inputs.clone());
        thread::spawn(move || {
            loop {
                let Ok((stream, from)) = listener.accept() else {
                    continue;
                };
                if let Some(input) = port.deck(stream, from)
                    && inputs.send(input).is_err()
                {
                    return;
                }
            }
        });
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
    refusals: Mutex<Seldom>,
}

impl Port {
    /// What a sender's connection gives for the machine. The sender waits,
    /// not yet read, until there is room for a deck.
    fn deck(&self, stream: TcpStream, from: SocketAddr) -> Option<Input> {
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
                let mut refusals = self.refusals.lock().unwrap();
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
    let _ = stream.set_read_timeout(Some(limits.silence));
    let mut deck = Cutter::new(format);
    let mut buf = vec![0; 1 << 16];
    let mut any = false;
    loop {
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
