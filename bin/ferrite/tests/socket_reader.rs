//! A card reader that takes its decks from a socket: an IPL deck sent
//! over a connection arrives as a deck for the reader, is placed in its
//! hopper with End of File, and the machine loads from it.

#[path = "common/scratch.rs"]
mod scratch;

use scratch::Scratch;
use std::io::{Read, Write};
use std::net::{Shutdown, SocketAddr, TcpListener, TcpStream};
use std::path::Path;
use std::sync::mpsc::{Receiver, channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use ferrite::socket_reader::{Limits, serve_reader, serve_reader_with};
use ferrite::{Medium, SocketReader, load, place_deck, power_on_reset};
use ferrite_cpc::{Ended, Input};
use ferrite_devices::reader::CardReader;
use ferrite_se::config::{CpcDirectory, DeckFormat};

fn cpc(dir: &Path) {
    std::fs::create_dir_all(dir.join("iocds")).unwrap();
    std::fs::create_dir_all(dir.join("profiles/load")).unwrap();
    std::fs::write(dir.join("cpc.toml"), "name = \"SOCKET\"\nstorage = 1\n").unwrap();
    std::fs::write(
        dir.join("iocds/A0.iocp"),
        concat!(
            "         ID    MSG1='SOCKET'\n",
            "         CHPID PATH=((00,0,0)),TYPE=BY\n",
            "         CNTLUNIT CUNUMBR=000,PATH=00,SHARED=N,UNIT=2821,              X\n",
            "               UNITADD=((0C,1))\n",
            "         IODEVICE ADDRESS=00C,UNIT=3505,CUNUMBR=000\n",
        ),
    )
    .unwrap();
    // The port is not bound here: the test serves its own listener.
    std::fs::write(
        dir.join("emio.toml"),
        "[device.\"00C\"]\nbackend = \"socket-reader\"\nport = 3505\nformat = \"binary\"\n",
    )
    .unwrap();
    std::fs::write(
        dir.join("profiles/load/default.toml"),
        "address = \"00C\"\n",
    )
    .unwrap();
}

fn directory(name: &str) -> Scratch {
    Scratch::new(name)
}

#[test]
fn loads_from_a_deck_sent_over_a_socket() {
    let path = directory("socket-reader");
    cpc(&path);
    let dir = CpcDirectory::open(&path).unwrap();
    let (events, inputs) = channel();
    let mut on = power_on_reset(&dir, "default", events.clone()).unwrap();
    let reader = on.socket_readers[0].clone();
    assert_eq!(
        (reader.device, reader.port, reader.format),
        (0x00C, 3505, DeckFormat::Binary)
    );
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let Some(Medium::Reader(hopper)) = on.media.get(&0x00C) else {
        panic!("no reader");
    };
    serve_reader(vec![listener], &reader, Arc::clone(hopper), events);
    // The IPL card: a disabled-wait PSW with code X'AAAAAA' and a control
    // command that ends the IPL; a second card after it.
    let mut deck = vec![0u8; 160];
    deck[..8].copy_from_slice(&[0, 0x02, 0, 0, 0, 0xAA, 0xAA, 0xAA]);
    deck[8..16].copy_from_slice(&[0x03, 0, 0, 0, 0, 0, 0, 1]);
    let mut connection = TcpStream::connect(address).unwrap();
    connection.write_all(&deck).unwrap();
    drop(connection);
    let Ok(Input::Deck { device, cards, .. }) = inputs.recv() else {
        panic!("no deck");
    };
    assert_eq!((device, cards.len()), (0x00C, 2));
    assert_eq!(
        place_deck(&mut on, device, cards, true).unwrap(),
        "2 cards in the hopper of 00C, End of File"
    );
    load(&mut on, &dir, &dir.load_profile("default").unwrap()).unwrap();
    match on.machine.until_ended(&inputs, 0) {
        Ended::DisabledWait(psw) => assert_eq!(psw.address, 0xAA_AAAA),
        other => panic!("{other:?}"),
    }
    let _ = std::fs::remove_dir_all(&path);
}

const SOON: Duration = Duration::from_secs(10);
const SILENCE: Duration = Duration::from_secs(1);

/// A socket reader that takes decks of up to 10 cards of 80 bytes, with its
/// hopper: its address, and what the machine gets.
fn small() -> (SocketAddr, Arc<Mutex<CardReader>>, Receiver<Input>) {
    let ([address], hopper, inputs) = listening();
    (address, hopper, inputs)
}

/// [`small`] with so many addresses.
fn listening<const N: usize>() -> ([SocketAddr; N], Arc<Mutex<CardReader>>, Receiver<Input>) {
    waiting(SILENCE, 6 * SOON)
}

/// [`listening`] to senders that may send nothing for so long, and take so
/// long for a deck.
fn waiting<const N: usize>(
    silence: Duration,
    deck: Duration,
) -> ([SocketAddr; N], Arc<Mutex<CardReader>>, Receiver<Input>) {
    let listeners = [(); N].map(|()| TcpListener::bind("127.0.0.1:0").unwrap());
    let addresses = listeners.each_ref().map(|l| l.local_addr().unwrap());
    let hopper = Arc::new(Mutex::new(CardReader::default()));
    let (events, inputs) = channel();
    let reader = SocketReader {
        device: 0x00C,
        port: addresses[0].port(),
        format: DeckFormat::Binary,
        bind: "127.0.0.1".into(),
    };
    let limits = Limits {
        cards: 10,
        silence,
        deck,
        connections: 4,
    };
    serve_reader_with(
        listeners.into(),
        &reader,
        Arc::clone(&hopper),
        events,
        limits,
    );
    (addresses, hopper, inputs)
}

/// The text of the next deck that is not taken.
fn refused(inputs: &Receiver<Input>) -> String {
    match inputs.recv_timeout(SOON) {
        Ok(Input::DeckRefused {
            device: 0x00C,
            text,
        }) => text,
        other => panic!("{other:?}"),
    }
}

/// The cards of the next deck.
fn taken(inputs: &Receiver<Input>) -> usize {
    match inputs.recv_timeout(SOON) {
        Ok(Input::Deck { cards, .. }) => cards.len(),
        other => panic!("{other:?}"),
    }
}

/// A connection that sends so many cards and stays open.
fn sender(address: SocketAddr, cards: usize) -> TcpStream {
    let mut s = TcpStream::connect(address).unwrap();
    // Before the reader can reset it, as macOS refuses it then.
    s.set_read_timeout(Some(SOON)).unwrap();
    s.write_all(&vec![0x40; 80 * cards]).unwrap();
    s
}

/// The connection was reset.
fn broken(e: &std::io::Error) -> bool {
    use std::io::ErrorKind::{ConnectionAborted, ConnectionReset};
    matches!(e.kind(), ConnectionReset | ConnectionAborted)
}

#[test]
fn a_deck_with_too_many_cards_is_not_taken() {
    let (address, _, inputs) = small();
    drop(sender(address, 10));
    assert_eq!(taken(&inputs), 10);
    let mut s = sender(address, 11);
    let from = s.local_addr().unwrap();
    assert_eq!(
        refused(&inputs),
        format!("the deck from {from} is not taken: it has more than 10 cards")
    );
    // The sender gets an error, not an orderly end.
    let end = s.read(&mut [0]).unwrap_err();
    assert!(broken(&end), "{end}");
    // The next deck is taken.
    drop(sender(address, 2));
    assert_eq!(taken(&inputs), 2);
}

#[test]
fn a_sender_that_stays_silent_is_ended() {
    let (address, _, inputs) = small();
    // Connected, and nothing sent: no deck, and no message.
    let mut idle = TcpStream::connect(address).unwrap();
    idle.set_read_timeout(Some(SOON)).unwrap();
    assert_eq!(idle.read(&mut [0]).unwrap(), 0);
    // A deck that began, and does not end.
    let mut s = sender(address, 3);
    let from = s.local_addr().unwrap();
    assert_eq!(
        refused(&inputs),
        format!(
            "the deck from {from} is not taken: nothing came for 1 s; the sender must close the \
             connection after the last card (nc -N)"
        )
    );
    let end = s.read(&mut [0]).unwrap_err();
    assert!(broken(&end), "{end}");
    // Others soon after are counted with the next message, not told alone.
    drop(sender(address, 1));
    assert_eq!(taken(&inputs), 1);
    let _more = sender(address, 11);
    drop(sender(address, 4));
    assert_eq!(taken(&inputs), 4);
}

/// A deck that is never silent for long, and does not end in its time, is
/// not taken, and the next one has its turn.
#[test]
fn a_deck_that_takes_too_long_is_not_taken() {
    let whole = 2 * SILENCE;
    let ([address], _, inputs) = waiting(SILENCE, whole);
    let start = Instant::now();
    let mut slow = sender(address, 1);
    let from = slow.local_addr().unwrap();
    let mut next = sender(address, 2);
    next.shutdown(Shutdown::Write).unwrap();
    // A card's column at a time, until the reader resets the connection.
    let trickle = std::thread::spawn(move || {
        while start.elapsed() < SOON {
            if slow.write_all(&[0x40]).is_err() {
                return true;
            }
            std::thread::sleep(SILENCE / 10);
        }
        false
    });
    assert_eq!(
        refused(&inputs),
        format!(
            "the deck from {from} is not taken: it was not complete after 2 s; the sender must \
             close the connection after the last card (nc -N)"
        )
    );
    assert!(start.elapsed() >= whole, "{:?}", start.elapsed());
    assert_eq!(taken(&inputs), 2);
    assert_eq!(next.read(&mut [0]).unwrap(), 0);
    assert!(trickle.join().unwrap(), "the slow sender was not reset");
}

/// The time of a deck does not run while it waits for its turn and for
/// room in the hopper.
#[test]
fn a_deck_that_waited_long_is_taken() {
    let time = 2 * SILENCE;
    let ([address], hopper, inputs) = waiting(time, time);
    drop(sender(address, 1));
    let Ok(Input::Deck { cards, place, .. }) = inputs.recv_timeout(SOON) else {
        panic!("no deck");
    };
    // Still open, so that the reader has to read it when it has its turn.
    let mut s = sender(address, 2);
    std::thread::sleep(time + SILENCE / 2);
    hopper.lock().unwrap().hopper.extend([cards[0]; 10]);
    drop(place);
    std::thread::sleep(time + SILENCE / 2);
    hopper.lock().unwrap().hopper.clear();
    // Longer than the reader takes to look at the hopper again.
    std::thread::sleep(SILENCE / 2);
    s.write_all(&[0x40; 80]).unwrap();
    drop(s);
    assert_eq!(taken(&inputs), 3);
}

/// The next deck stays with its sender while the hopper is full, and while
/// the deck before it is on its way; its waiting is no silence.
#[test]
fn the_next_deck_waits_for_room() {
    let (address, hopper, inputs) = small();
    drop(sender(address, 1));
    let Ok(Input::Deck { cards, place, .. }) = inputs.recv_timeout(SOON) else {
        panic!("no deck");
    };
    drop(sender(address, 2));
    let none = |time| {
        let got = inputs.recv_timeout(time);
        assert!(got.is_err(), "{got:?}");
    };
    none(SILENCE + Duration::from_millis(500));
    // It is in the hopper now, which is full.
    let card = cards[0];
    hopper.lock().unwrap().hopper.extend([card; 10]);
    drop(place);
    none(SILENCE + Duration::from_millis(500));
    let start = Instant::now();
    hopper.lock().unwrap().hopper.pop_front();
    assert_eq!(taken(&inputs), 2);
    assert!(start.elapsed() < SOON);
}

/// A connection that has sent nothing yet, as that of a punch whose deck is
/// still open, does not keep the others waiting; its own deck is taken when
/// it comes.
#[test]
fn a_silent_connection_holds_nobody_up() {
    let ([address], _, inputs) = waiting(6 * SOON, 6 * SOON);
    let mut open = TcpStream::connect(address).unwrap();
    for cards in 1..4 {
        drop(sender(address, cards));
        assert_eq!(taken(&inputs), cards);
    }
    open.write_all(&[0x40; 5 * 80]).unwrap();
    drop(open);
    assert_eq!(taken(&inputs), 5);
}

/// So many connections at most, on all addresses together: the next one has
/// its turn when a silent one is ended.
#[test]
fn the_connections_are_bounded() {
    let ([one, _other], _, inputs) = listening();
    // The other address has the fourth place, for its next connection.
    std::thread::sleep(SILENCE / 5);
    let start = Instant::now();
    let _silent = [(); 3].map(|()| TcpStream::connect(one).unwrap());
    drop(sender(one, 2));
    assert_eq!(taken(&inputs), 2);
    assert!(start.elapsed() >= SILENCE, "{:?}", start.elapsed());
}

/// The two addresses of a reader on `localhost` have one hopper, and so one
/// deck at a time on its way.
#[test]
fn two_addresses_are_one_reader() {
    let ([one, other], _, inputs) = listening();
    drop(sender(one, 1));
    let Ok(Input::Deck { place, .. }) = inputs.recv_timeout(SOON) else {
        panic!("no deck");
    };
    drop(sender(other, 2));
    let got = inputs.recv_timeout(Duration::from_millis(700));
    assert!(got.is_err(), "{got:?}");
    drop(place);
    assert_eq!(taken(&inputs), 2);
}

/// A connection that breaks gives no deck, and a message.
#[test]
fn a_broken_connection_gives_no_deck() {
    let (address, _, inputs) = small();
    let s = sender(address, 3);
    let from = s.local_addr().unwrap();
    // Closed with a reset, as by a sender that dies.
    std::thread::sleep(Duration::from_millis(200));
    socket2::SockRef::from(&s)
        .set_linger(Some(Duration::ZERO))
        .unwrap();
    drop(s);
    let text = refused(&inputs);
    let start = format!("the deck from {from} is not taken: the connection broke: ");
    assert!(text.starts_with(&start), "{text}");
}
