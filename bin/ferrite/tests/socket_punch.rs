//! A card punch that sends its cards over TCP (`socket-punch`, D270): a
//! deck to a client, to an address and to a socket reader; what ends a
//! deck; an other end that is missing, breaks off or never closes; and
//! what the end of a run does with a deck.

mod common;

use std::io::Read;
use std::net::{TcpListener, TcpStream};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use common::Scratch;
use common::free_port::free_port;
use ferrite::SocketReader;
use ferrite::socket_punch::{self, Endpoint, Limits, Punch, SocketPunch};
use ferrite::socket_reader::{self, serve_reader, serve_reader_with};
use ferrite_ccw::{Device, Start, start, unit};
use ferrite_cpc::{Fate, Input};
use ferrite_devices::punch::{CardPunch, Model};
use ferrite_devices::reader::CardReader;
use ferrite_mem::MainStorage;
use ferrite_se::config::DeckFormat;

const SOON: Duration = Duration::from_secs(20);
const PAUSE: Duration = Duration::from_millis(400);

fn limits() -> Limits {
    Limits {
        pause: PAUSE,
        missing: Duration::from_millis(200),
        ..Limits::new(PAUSE)
    }
}

/// A punch that is served, with what it tells and whether its CPUs are
/// stopped.
struct Bed {
    punch: Punch,
    sending: SocketPunch,
    told: Receiver<Input>,
    stopped: Arc<AtomicBool>,
    dir: Scratch,
}

fn bed(name: &str, listener: Option<TcpListener>, to: Endpoint, limits: Limits) -> Bed {
    let dir = Scratch::new(name);
    std::fs::create_dir_all(&dir).unwrap();
    let (punch, sending) = socket_punch::punch(
        0x00D,
        CardPunch::new(Model::Ibm3525),
        to,
        DeckFormat::Text,
        &dir,
        limits,
    );
    let (reports, told) = channel();
    let stopped = Arc::new(AtomicBool::new(false));
    let asked = Arc::clone(&stopped);
    sending.serve(
        listener.into_iter().collect(),
        move || asked.load(Ordering::SeqCst),
        reports,
    );
    Bed {
        punch,
        sending,
        told,
        stopped,
        dir,
    }
}

/// A listener of the test's, and the endpoint that names it.
fn receiver() -> (TcpListener, Endpoint) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let to = Endpoint::Connect(listener.local_addr().unwrap().to_string());
    (listener, to)
}

/// The next connection of the punch.
fn next(listener: &TcpListener) -> TcpStream {
    accepted(listener).unwrap()
}

/// The next connection of the punch, or an error of a connection that was
/// reset before it was accepted here: macOS takes no option for one then
/// (EINVAL), while on Linux only its read fails.
fn accepted(listener: &TcpListener) -> std::io::Result<TcpStream> {
    listener.set_nonblocking(true).unwrap();
    let end = Instant::now() + SOON;
    loop {
        match listener.accept() {
            Ok((stream, _)) => {
                stream.set_nonblocking(false)?;
                stream.set_read_timeout(Some(SOON))?;
                return Ok(stream);
            }
            Err(_) => assert!(Instant::now() < end, "no connection"),
        }
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn whole(mut stream: TcpStream) -> String {
    let mut deck = String::new();
    stream.read_to_string(&mut deck).unwrap();
    deck
}

impl Bed {
    /// Punches a card; whether the punch took it, else it is not ready.
    fn card(&mut self, text: &str) -> bool {
        let mem = MainStorage::new(64 * 1024);
        let card = ferrite_media::ebcdic::encode(text);
        mem.write(0x2000, &card).unwrap();
        let ccw = 0x01u64 << 56 | 0x2000 << 32 | 0x20 << 24 | card.len() as u64;
        mem.write(0x100, &ccw.to_be_bytes()).unwrap();
        match start(&mem, 0x100, &mut self.punch) {
            Start::Completed(_) => true,
            Start::Rejected { unit: status, .. } => {
                assert_eq!(status, unit::UNIT_CHECK);
                false
            }
            other => panic!("{other:?}"),
        }
    }

    fn next(&self) -> (Fate, String) {
        match self.told.recv_timeout(SOON) {
            Ok(Input::Punched {
                device: 0x00D,
                text,
                fate,
            }) => (fate, text),
            other => panic!("{other:?}"),
        }
    }

    fn taken(&self, cards: &str) -> String {
        let (fate, text) = self.next();
        assert_eq!(fate, Fate::Taken, "{text}");
        assert!(
            text.contains(&format!(" took a deck of {cards}, ")),
            "{text}"
        );
        text
    }

    /// Flushes until the punch is not ready: why.
    fn not_ready(&mut self) -> String {
        let end = Instant::now() + SOON;
        loop {
            if let Some(f) = self.punch.flush(None).failure {
                return f.error;
            }
            assert!(Instant::now() < end, "still ready");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    /// Flushes until the punch is ready again, which it says with device
    /// end.
    fn ready(&mut self) {
        let end = Instant::now() + SOON;
        while !self.punch.flush(None).ready {
            assert!(Instant::now() < end, "still not ready");
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(self.punch.status(), Some(unit::DEVICE_END));
    }

    /// The files of decks not sent, with their contents.
    fn files(&self) -> Vec<String> {
        files(&self.dir)
    }
}

/// Stops the CPUs, or starts them: a pause does not run while they are
/// stopped, so that a slow host cannot end a deck between two cards.
fn hold(b: &Bed, stopped: bool) {
    b.stopped.store(stopped, Ordering::SeqCst);
}

fn files(dir: &Path) -> Vec<String> {
    let mut all: Vec<_> = std::fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.to_string_lossy().contains("00D-not-sent-"))
        .collect();
    all.sort();
    all.iter()
        .map(|p| std::fs::read_to_string(p).unwrap())
        .collect()
}

/// The connection comes with the first card, the cards only with the end
/// of the deck, and each deck has a connection.
#[test]
fn a_deck_goes_out_whole_after_the_pause() {
    let (listener, to) = receiver();
    let mut b = bed("punch-whole", None, to, limits());
    hold(&b, true);
    assert!(b.card("//A JOB"));
    let mut first = next(&listener);
    first
        .set_read_timeout(Some(Duration::from_millis(100)))
        .unwrap();
    assert!(first.read(&mut [0; 1]).is_err(), "a card before the end");
    // It wants to be asked again, but not that the other devices write.
    let f = b.punch.flush(None);
    assert!(f.again && f.oldest.is_none());
    assert!(b.card("LAST"));
    hold(&b, false);
    first.set_read_timeout(Some(SOON)).unwrap();
    assert_eq!(whole(first), "//A JOB\nLAST\n");
    assert!(b.taken("2 cards").contains("no card came for"));
    assert!(b.card("//B JOB"));
    assert_eq!(whole(next(&listener)), "//B JOB\n");
    b.taken("1 card");
    assert!(b.files().is_empty());
}

#[test]
fn a_client_gets_the_decks_of_a_port() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let at = listener.local_addr().unwrap();
    let to = Endpoint::Listen("127.0.0.1".into(), at.port());
    let mut b = bed("punch-port", Some(listener), to, limits());
    // One that came and went before there was a deck gets none.
    drop(TcpStream::connect(at).unwrap());
    hold(&b, true);
    assert!(b.card("ONE"));
    let why = b.not_ready();
    assert!(why.ends_with("nobody is connected"), "{why}");
    assert!(!b.card("LOST?"));
    let client = TcpStream::connect(at).unwrap();
    b.ready();
    assert!(b.card("TWO"));
    hold(&b, false);
    assert_eq!(whole(client), "ONE\nTWO\n");
    b.taken("2 cards");
}

/// To the reader of a second CPC: its hopper gets the cards.
#[test]
fn a_socket_reader_takes_a_deck() {
    let (listener, to) = receiver();
    let (events, inputs) = channel();
    let reader = SocketReader {
        device: 0x00C,
        port: listener.local_addr().unwrap().port(),
        format: DeckFormat::Text,
        bind: "127.0.0.1".into(),
    };
    let hopper = Arc::new(Mutex::new(CardReader::default()));
    serve_reader(vec![listener], &reader, hopper, events);
    let mut b = bed("punch-reader", None, to, limits());
    hold(&b, true);
    for card in ["//A JOB", "//S EXEC PGM=IEFBR14"] {
        assert!(b.card(card));
    }
    hold(&b, false);
    let Ok(Input::Deck { cards, .. }) = inputs.recv_timeout(SOON) else {
        panic!("no deck");
    };
    assert_eq!(cards.len(), 2);
    assert_eq!(cards[0][..7], ferrite_media::ebcdic::encode("//A JOB")[..]);
    b.taken("2 cards");
}

/// A reader ends a connection that is silent for long, also that of a deck
/// that is still open: the punch makes another, tells nothing and stays
/// ready. Another punch's deck does not wait for it.
#[test]
fn a_reader_takes_a_deck_that_was_open_for_long() {
    let (listener, to) = receiver();
    let (events, inputs) = channel();
    let reader = SocketReader {
        device: 0x00C,
        port: listener.local_addr().unwrap().port(),
        format: DeckFormat::Text,
        bind: "127.0.0.1".into(),
    };
    let hopper = Arc::new(Mutex::new(CardReader::default()));
    let silence = Duration::from_millis(500);
    let limits_of_reader = socket_reader::Limits {
        silence,
        ..Default::default()
    };
    serve_reader_with(vec![listener], &reader, hopper, events, limits_of_reader);
    let cards = |n: usize| match inputs.recv_timeout(SOON) {
        Ok(Input::Deck { cards, .. }) => assert_eq!(cards.len(), n),
        other => panic!("{other:?}"),
    };
    let mut open = bed("punch-open-long", None, to.clone(), limits());
    hold(&open, true);
    assert!(open.card("ONE"));
    let mut quick = bed("punch-beside", None, to, limits());
    assert!(quick.card("//A JOB"));
    cards(1);
    quick.taken("1 card");
    // Longer than the reader waits, with a card and without one.
    for card in ["TWO", "THREE"] {
        std::thread::sleep(silence * 3);
        assert!(open.punch.flush(None).failure.is_none());
        assert!(open.card(card));
    }
    std::thread::sleep(silence * 3);
    hold(&open, false);
    cards(3);
    open.taken("3 cards");
    assert!(open.files().is_empty());
}

/// While the CPUs are stopped the pause does not run, and it begins anew.
#[test]
fn stopped_cpus_do_not_end_a_deck() {
    let (listener, to) = receiver();
    let mut b = bed("punch-stopped", None, to, limits());
    hold(&b, true);
    assert!(b.card("ONE"));
    let stream = next(&listener);
    std::thread::sleep(3 * PAUSE);
    assert!(b.told.try_recv().is_err());
    assert!(b.card("TWO"));
    hold(&b, false);
    assert_eq!(whole(stream), "ONE\nTWO\n");
    b.taken("2 cards");
}

/// Nobody there: the first card is kept, the next refused; with somebody
/// there device end comes, and the pause begins anew.
#[test]
fn a_missing_other_end_makes_the_punch_not_ready() {
    let at = format!("127.0.0.1:{}", free_port());
    let to = Endpoint::Connect(at.clone());
    let mut b = bed("punch-missing", None, to, limits());
    hold(&b, true);
    assert!(b.card("ONE"));
    let why = b.not_ready();
    assert!(why.starts_with(&format!("{at}: ")), "{why}");
    assert!(!b.card("TWO"));
    hold(&b, false);
    std::thread::sleep(3 * PAUSE);
    hold(&b, true);
    let listener = TcpListener::bind(&at).unwrap();
    b.ready();
    assert!(b.card("TWO"));
    hold(&b, false);
    assert_eq!(whole(next(&listener)), "ONE\nTWO\n");
    b.taken("2 cards");
}

/// An attempt to connect that gets no answer lasts longer than the other
/// end may be missing: the punch does not wait for its end, and the pause
/// does not run meanwhile. A listener whose queue is full does not answer
/// on Linux.
#[cfg(target_os = "linux")]
#[test]
fn an_attempt_without_an_answer_does_not_end_a_deck() {
    let listener = socket2::Socket::new(socket2::Domain::IPV4, socket2::Type::STREAM, None);
    let listener = listener.unwrap();
    let any: std::net::SocketAddr = "127.0.0.1:0".parse().unwrap();
    listener.bind(&any.into()).unwrap();
    listener.listen(0).unwrap();
    let listener = TcpListener::from(listener);
    let at = listener.local_addr().unwrap();
    let full = TcpStream::connect(at).unwrap();
    let mut b = bed(
        "punch-no-answer",
        None,
        Endpoint::Connect(at.to_string()),
        limits(),
    );
    assert!(b.card("ONE"));
    assert_eq!(b.not_ready(), format!("{at}: no connection yet"));
    std::thread::sleep(3 * PAUSE);
    hold(&b, true);
    drop(full);
    drop(next(&listener));
    b.ready();
    assert!(b.card("TWO"));
    hold(&b, false);
    assert_eq!(whole(next(&listener)), "ONE\nTWO\n");
    b.taken("2 cards");
}

/// An other end that goes while a deck is open, as a reader does after
/// minutes of silence: another connection, no message, all the cards.
#[test]
fn a_connection_that_ends_before_the_cards_is_made_again() {
    let (listener, to) = receiver();
    let mut b = bed("punch-early", None, to, limits());
    hold(&b, true);
    assert!(b.card("A"));
    drop(next(&listener));
    // With the first card after the punch has seen it, whenever that is.
    let mut cards = 1;
    let end = Instant::now() + SOON;
    let stream = loop {
        assert!(b.card("A"));
        cards += 1;
        if let Ok((stream, _)) = listener.accept() {
            stream.set_nonblocking(false).unwrap();
            break stream;
        }
        assert!(Instant::now() < end, "no connection");
        std::thread::sleep(Duration::from_millis(5));
    };
    hold(&b, false);
    assert_eq!(whole(stream), "A\n".repeat(cards));
    b.taken(&format!("{cards} cards"));
}

/// A deck of `cards` cards of 80 columns, more than the sockets hold.
fn big(b: &mut Bed, cards: usize) -> usize {
    let text = "X".repeat(80);
    for _ in 0..cards {
        assert!(b.card(&text));
    }
    81 * cards
}

/// Broken in the middle of the deck: no word of twice, and the whole deck
/// on the next connection.
#[test]
fn a_deck_that_breaks_off_is_sent_again() {
    let (listener, to) = receiver();
    let mut b = bed("punch-breaks", None, to, limits());
    let size = big(&mut b, 200_000);
    let mut stream = next(&listener);
    stream.read_exact(&mut [0; 100]).unwrap();
    drop(stream);
    let (fate, text) = b.next();
    assert_eq!(fate, Fate::Waiting);
    assert!(
        text.contains("it is sent again") && !text.contains("twice"),
        "{text}"
    );
    // One break does not make the punch not ready.
    assert!(b.punch.flush(None).failure.is_none());
    assert_eq!(whole(next(&listener)).len(), size);
    b.taken("200000 cards");
}

/// Reset after the end was sent: the other end may have the deck.
#[test]
fn a_deck_that_is_not_confirmed_may_arrive_twice() {
    let (listener, to) = receiver();
    let mut b = bed("punch-twice", None, to, limits());
    assert!(b.card("ONE"));
    let mut stream = next(&listener);
    assert_eq!(stream.read(&mut [0; 100]).unwrap(), 4);
    assert_eq!(stream.read(&mut [0; 100]).unwrap(), 0);
    socket2::SockRef::from(&stream)
        .set_linger(Some(Duration::ZERO))
        .unwrap();
    drop(stream);
    let (fate, text) = b.next();
    assert_eq!(fate, Fate::Waiting);
    assert!(text.contains("may arrive twice"), "{text}");
    assert_eq!(whole(next(&listener)), "ONE\n");
    b.taken("1 card");
}

/// An end that has the deck and does not close: told once, and the next
/// deck waits, not overtaking.
#[test]
fn an_end_that_never_closes_is_told_once() {
    let (listener, to) = receiver();
    let mut b = bed(
        "punch-open",
        None,
        to,
        Limits {
            silence: Duration::from_millis(300),
            ..limits()
        },
    );
    assert!(b.card("ONE"));
    let mut stream = next(&listener);
    let mut deck = [0; 4];
    stream.read_exact(&mut deck).unwrap();
    let (fate, text) = b.next();
    assert_eq!(fate, Fate::Waiting);
    assert!(text.contains("has not closed the connection"), "{text}");
    assert!(b.card("TWO"));
    std::thread::sleep(3 * PAUSE);
    assert!(b.told.try_recv().is_err());
    assert!(listener.accept().is_err());
    drop(stream);
    b.taken("1 card");
    assert_eq!(whole(next(&listener)), "TWO\n");
    b.taken("1 card");
}

/// The limit counts the cards of all decks kept, and ends a deck.
#[test]
fn the_cards_kept_have_a_most() {
    let (listener, to) = receiver();
    let mut b = bed(
        "punch-most",
        None,
        to,
        Limits {
            cards: 3,
            ..limits()
        },
    );
    hold(&b, true);
    assert!(b.card("1") && b.card("2"));
    hold(&b, false);
    let mut first = next(&listener);
    let mut deck = Vec::new();
    first.read_to_end(&mut deck).unwrap();
    assert_eq!(deck, b"1\n2\n");
    hold(&b, true);
    // Not confirmed yet: with the third card of two decks it is full.
    assert!(b.card("3"));
    let why = b.not_ready();
    assert!(why.starts_with("3 cards are kept"), "{why}");
    assert!(!b.card("4"));
    drop(first);
    b.taken("2 cards");
    b.ready();
    assert!(b.card("4") && b.card("5"));
    assert_eq!(whole(next(&listener)), "3\n4\n5\n");
    let text = b.taken("3 cards");
    assert!(text.ends_with("a deck has 3 cards at most"), "{text}");
}

/// A reset breaks an open deck off: it goes to a file, and the cards
/// after it are another deck. One that has ended is sent.
#[test]
fn a_reset_breaks_a_deck_off() {
    let (listener, to) = receiver();
    let mut b = bed("punch-reset", None, to, limits());
    hold(&b, true);
    assert!(b.card("HALF"));
    b.punch.reset();
    hold(&b, false);
    let (fate, text) = b.next();
    assert_eq!(fate, Fate::NotSent);
    assert!(
        text.contains("a deck of 1 card was broken off by a reset")
            && text.contains("00D-not-sent-"),
        "{text}"
    );
    assert_eq!(b.files(), ["HALF\n"]);
    assert!(b.card("NEXT"));
    // The connection that was made for the first may serve the second, or
    // it was reset, without a card.
    let mut got = String::new();
    let read = accepted(&listener).and_then(|mut s| s.read_to_string(&mut got));
    if read.is_err() {
        assert_eq!(got, "");
        got = whole(next(&listener));
    }
    assert_eq!(got, "NEXT\n");
    b.taken("1 card");
}

/// The run ends right after a reset: the deck broken off is whole in its
/// file, and told once, by whichever side wrote it.
#[test]
fn a_reset_just_before_the_end_of_the_run() {
    for i in 0..100 {
        let (_listener, to) = receiver();
        let mut b = bed("punch-reset-end", None, to, limits());
        hold(&b, true);
        assert!(b.card("HALF"));
        b.punch.reset();
        if i % 2 == 0 {
            // Time for the punch's thread to begin.
            std::thread::sleep(Duration::from_micros(20 * i));
        }
        b.sending.end(true);
        let mut told = b.sending.finish(Instant::now());
        assert_eq!(b.files(), ["HALF\n"]);
        while let Ok(input) = b.told.try_recv() {
            match input {
                Input::Punched {
                    text,
                    fate: Fate::NotSent,
                    ..
                } => told.push(text),
                other => panic!("{other:?}"),
            }
        }
        assert_eq!(told.len(), 1, "{told:?}");
        assert!(told[0].contains("broken off by a reset"), "{told:?}");
    }
}

/// The end of the run with a deck open: sent if nothing more can come,
/// else in a file, and the receiver gets no end of a deck.
#[test]
fn the_end_of_the_run() {
    let (listener, to) = receiver();
    let mut b = bed("punch-end", None, to, Limits::new(SOON));
    assert!(b.card("WHOLE"));
    let stream = next(&listener);
    let reading = std::thread::spawn(move || whole(stream));
    b.sending.end(false);
    let left = b.sending.finish(Instant::now() + SOON);
    assert!(left.is_empty(), "{left:?}");
    assert_eq!(reading.join().unwrap(), "WHOLE\n");
    assert!(b.taken("1 card").ends_with("the run ends"));

    let (listener, to) = receiver();
    let mut b = bed("punch-end-up", None, to, Limits::new(SOON));
    assert!(b.card("HALF"));
    let mut stream = next(&listener);
    b.sending.end(true);
    let left = b.sending.finish(Instant::now() + SOON);
    assert_eq!(left.len(), 1);
    assert!(left[0].contains("with a system up"), "{left:?}");
    assert_eq!(b.files(), ["HALF\n"]);
    let error = stream.read(&mut [0; 10]).unwrap_err();
    assert_eq!(error.kind(), std::io::ErrorKind::ConnectionReset);

    // Nobody there: in a file too, with the reason.
    let to = Endpoint::Connect(format!("127.0.0.1:{}", free_port()));
    let mut b = bed("punch-end-alone", None, to, limits());
    assert!(b.card("ALONE"));
    b.not_ready();
    b.sending.end(false);
    assert!(b.punch.flush(None).failure.is_none());
    let left = b
        .sending
        .finish(Instant::now() + Duration::from_millis(100));
    assert!(
        left.len() == 1 && left[0].contains("was not sent ("),
        "{left:?}"
    );
    assert_eq!(b.files(), ["ALONE\n"]);
}

/// A CPC whose program punches cards at 00D: `ferrite run`.
#[cfg(unix)]
mod run {
    use super::*;
    use common::{Run, at_home};
    use std::io::Write;
    use std::process::{Command, Stdio};

    /// The PSWs of a wait: with every interruption, or none.
    const ENABLED: [u8; 8] = [0x01, 0x02, 0, 0, 0, 0, 0, 0];
    const DISABLED: [u8; 8] = [0, 0x02, 0, 0, 0, 0, 0, 0];

    /// Punches `count` cards and then waits for ever.
    fn program(count: u32, wait: [u8; 8]) -> Vec<u8> {
        let mut m = vec![0u8; 0x400];
        m[0..8].copy_from_slice(&[0, 0, 0, 0, 0, 0, 0x02, 0x00]);
        m[0x48..0x4C].copy_from_slice(&[0, 0, 0x03, 0x00]);
        let code: [&[u8]; 7] = [
            &[0x58, 0x10, 0x02, 0x30], // L 1,X'230'
            &[0x9C, 0x00, 0x00, 0x0D], // SIO, at X'204'
            &[0x47, 0x70, 0x02, 0x04], // BNZ back to it
            &[0x9D, 0x00, 0x00, 0x0D], // TIO, at X'20C'
            &[0x47, 0x70, 0x02, 0x0C], // BNZ back to it
            &[0x46, 0x10, 0x02, 0x04], // BCT 1,X'204'
            &[0x82, 0x00, 0x02, 0x28], // LPSW
        ];
        let code = code.concat();
        m[0x200..0x200 + code.len()].copy_from_slice(&code);
        m[0x228..0x230].copy_from_slice(&wait);
        m[0x230..0x234].copy_from_slice(&count.to_be_bytes());
        m[0x300..0x308].copy_from_slice(&[0x01, 0, 0x03, 0x10, 0x20, 0, 0, 80]);
        m[0x310..0x360].fill(0xC1);
        m
    }

    fn started(dir: &Path, address: &str, pause: u32, count: u32, wait: [u8; 8]) -> Run {
        std::fs::create_dir_all(dir.join("iocds")).unwrap();
        std::fs::create_dir_all(dir.join("profiles/load")).unwrap();
        let write = |name: &str, text: &str| std::fs::write(dir.join(name), text).unwrap();
        write(
            "cpc.toml",
            "name = \"PUNCH\"\nstorage = 1\n[tn3270]\nport = 0\n",
        );
        write(
            "iocds/A0.iocp",
            concat!(
                "         ID    MSG1='PUNCH'\n",
                "         CHPID PATH=((00,0,0)),TYPE=BY\n",
                "         CNTLUNIT CUNUMBR=000,PATH=00,SHARED=N,UNIT=2821,              X\n",
                "               UNITADD=((0C,2))\n",
                "         IODEVICE ADDRESS=00C,UNIT=2540R,CUNUMBR=000\n",
                "         IODEVICE ADDRESS=00D,UNIT=2540P,CUNUMBR=000\n",
            ),
        );
        write(
            "emio.toml",
            &format!(
                "[device.\"00D\"]\nbackend = \"socket-punch\"\nconnect = \"{address}\"\n\
                 pause = {pause}\n"
            ),
        );
        std::fs::write(dir.join("program.bin"), program(count, wait)).unwrap();
        write("program.txt", "program.bin 0x0\n");
        write("profiles/load/default.toml", "ldipl = \"program.txt\"\n");
        let child = at_home(&mut Command::new(env!("CARGO_BIN_EXE_ferrite")), dir)
            .arg("run")
            .arg(dir)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        Run::new(child)
    }

    fn kill(child: &Run, signal: &str) {
        let status = Command::new("kill")
            .args([signal, &child.id().to_string()])
            .status()
            .unwrap();
        assert!(status.success());
    }

    /// Waits until the log of the run says `text`.
    fn logged(dir: &Path, text: &str) {
        let end = Instant::now() + SOON;
        let log = dir.join("logs/run.log");
        while !std::fs::read_to_string(&log).is_ok_and(|t| t.contains(text)) {
            assert!(Instant::now() < end, "no {text}");
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    /// Everything a run wrote, and its exit code.
    fn output(child: Run) -> (String, Option<i32>) {
        let out = child.output(Instant::now() + SOON);
        let text = [out.stdout, out.stderr].concat();
        (
            String::from_utf8_lossy(&text).into_owned(),
            out.status.code(),
        )
    }

    /// `quit` in an enabled wait: the deck has ended by its pause and is
    /// with the receiver, and the messages name both.
    #[test]
    fn a_run_sends_its_deck() {
        let (listener, to) = receiver();
        let Endpoint::Connect(address) = to else {
            unreachable!()
        };
        let dir = Scratch::new("run-punch");
        let mut child = started(&dir, &address, 1, 3, ENABLED);
        assert_eq!(
            whole(next(&listener)),
            format!("{}\n", "A".repeat(80)).repeat(3)
        );
        child
            .stdin
            .take()
            .unwrap()
            .write_all(b"quit force\n")
            .unwrap();
        let (text, code) = output(child);
        assert_eq!(code, Some(0), "{text}");
        assert!(
            text.contains("FE0209I card punch 00D sends its decks to 127.0.0.1:"),
            "{text}"
        );
        assert!(
            text.contains("FE0406I 00D: ") && text.contains(" took a deck of 3 cards"),
            "{text}"
        );
    }

    /// `quit` in a disabled wait with a deck open: it is whole, goes out
    /// at the end, and the message for it is shown.
    #[test]
    fn a_deck_that_goes_out_at_the_end_is_told() {
        let (listener, to) = receiver();
        let Endpoint::Connect(address) = to else {
            unreachable!()
        };
        let dir = Scratch::new("run-punch-last");
        let mut child = started(&dir, &address, 3600, 3, DISABLED);
        let stream = next(&listener);
        logged(&dir, "disabled wait");
        child
            .stdin
            .take()
            .unwrap()
            .write_all(b"quit force\n")
            .unwrap();
        assert_eq!(whole(stream), format!("{}\n", "A".repeat(80)).repeat(3));
        let (text, code) = output(child);
        assert_eq!(code, Some(0), "{text}");
        assert!(
            text.contains(" took a deck of 3 cards, ended as the run ends"),
            "{text}"
        );
    }

    /// The other end goes while a deck is kept, and the system does
    /// nothing more: the operator is told all the same.
    #[test]
    fn an_other_end_that_goes_is_told_without_any_io() {
        let (listener, to) = receiver();
        let Endpoint::Connect(address) = to else {
            unreachable!()
        };
        let dir = Scratch::new("run-punch-gone");
        // The pause ends the deck, and a missing other end is noticed then.
        let _child = started(&dir, &address, 5, 3, DISABLED);
        let stream = next(&listener);
        logged(&dir, "disabled wait");
        // Longer than a write-back that the channel programs left due.
        std::thread::sleep(Duration::from_millis(2500));
        drop(listener);
        drop(stream);
        logged(&dir, "FE0505E 00D: ");
    }

    /// SIGTERM with a system up and a deck open: nothing is sent, the
    /// cards are in a file, and the run ends with 1.
    #[test]
    fn a_system_up_at_the_end_leaves_its_deck_in_a_file() {
        let (listener, to) = receiver();
        let Endpoint::Connect(address) = to else {
            unreachable!()
        };
        let dir = Scratch::new("run-punch-term");
        let child = started(&dir, &address, 3600, 3, ENABLED);
        let mut stream = next(&listener);
        kill(&child, "-TERM");
        let (text, code) = output(child);
        assert_eq!(code, Some(1), "{text}");
        // As many of the three as came before the signal.
        let line = format!("{}\n", "A".repeat(80));
        let kept = files(&dir).concat();
        let cards = kept.len() / line.len();
        assert!((1..=3).contains(&cards), "{cards}");
        assert_eq!(kept, line.repeat(cards));
        let s = if cards == 1 { "" } else { "s" };
        assert!(
            text.contains(&format!(
                "FE0505E 00D: a deck of {cards} card{s} was not complete"
            )),
            "{text}"
        );
        assert!(stream.read(&mut [0; 10]).is_err(), "an end of a deck");
    }

    /// A run that is killed while it sends: the receiver sees a break and
    /// no end, so that no reader takes half a job. The deck is long
    /// enough that the sockets do not hold it.
    #[test]
    fn a_killed_run_sends_no_end_of_a_deck() {
        let (listener, to) = receiver();
        let Endpoint::Connect(address) = to else {
            unreachable!()
        };
        let dir = Scratch::new("run-punch-kill");
        const CARDS: usize = 100_000;
        // 8 MB; a small window holds the sender.
        socket2::SockRef::from(&listener)
            .set_recv_buffer_size(4096)
            .unwrap();
        let mut child = started(&dir, &address, 1, CARDS as u32, ENABLED);
        let mut stream = next(&listener);
        // Punching so many cards takes a debug build on a busy host long.
        stream.set_read_timeout(Some(6 * SOON)).unwrap();
        stream.read_exact(&mut [0; 100]).unwrap();
        std::thread::sleep(Duration::from_millis(300));
        child.kill().unwrap();
        child.wait().unwrap();
        let mut read = 0;
        let error = loop {
            match stream.read(&mut [0; 1 << 16]) {
                Ok(0) => panic!("the end of a deck after {read} bytes"),
                Ok(n) => read += n,
                Err(e) => break e,
            }
        };
        assert_eq!(error.kind(), std::io::ErrorKind::ConnectionReset);
        assert!(read < 81 * CARDS);
    }
}

/// An open deck waits for more cards only while a CPU can still punch
/// some: not after a load that failed, whose CPU stays in the load state.
#[test]
fn a_failed_load_gives_a_deck_no_more_cards() {
    let dir = common::directory("socket-punch-failed-load");
    common::cpc(&dir);
    let append = |file: &str, text: &str| {
        let old = std::fs::read_to_string(dir.join(file)).unwrap();
        std::fs::write(dir.join(file), old + text).unwrap();
    };
    append(
        "iocds/A0.iocp",
        "         IODEVICE ADDRESS=00D,UNIT=2540P,CUNUMBR=000\n",
    );
    append(
        "emio.toml",
        "[device.\"00D\"]\nbackend = \"socket-punch\"\nconnect = \"127.0.0.1:9\"\n",
    );
    let cpc = ferrite_se::config::CpcDirectory::open(&dir).unwrap();
    let mut on = ferrite::power_on_reset(&cpc, "default", channel().0).unwrap();
    let profile = |address: Option<&str>, ldipl: Option<&str>| ferrite_se::config::LoadProfile {
        description: None,
        address: address.map(Into::into),
        ldipl: ldipl.map(Into::into),
        clear: false,
        stop: false,
        script: None,
    };
    assert!(!ferrite::deck_goes_on(&on), "not loaded");
    ferrite::load(&mut on, &cpc, &profile(None, Some("prog.txt"))).unwrap();
    assert!(ferrite::deck_goes_on(&on), "the program loops");
    ferrite::load(&mut on, &cpc, &profile(Some("00E"), None)).unwrap_err();
    assert!(!ferrite::deck_goes_on(&on), "the load failed");
}
