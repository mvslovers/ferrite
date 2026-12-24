//! A card reader that takes its decks from a socket: an IPL deck sent
//! over a connection arrives as a deck for the reader, is placed in its
//! hopper with End of File, and the machine loads from it.

#[path = "common/scratch.rs"]
mod scratch;

use scratch::Scratch;
use std::io::Write;
use std::net::{TcpListener, TcpStream};
use std::path::Path;
use std::sync::mpsc::channel;

use ferrite::{load, place_deck, power_on_reset, serve_reader};
use ferrite_cpc::{Ended, Input};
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
    serve_reader(listener, &reader, events);
    // The IPL card: a disabled-wait PSW with code X'AAAAAA' and a control
    // command that ends the IPL; a second card after it.
    let mut deck = vec![0u8; 160];
    deck[..8].copy_from_slice(&[0, 0x02, 0, 0, 0, 0xAA, 0xAA, 0xAA]);
    deck[8..16].copy_from_slice(&[0x03, 0, 0, 0, 0, 0, 0, 1]);
    let mut connection = TcpStream::connect(address).unwrap();
    connection.write_all(&deck).unwrap();
    drop(connection);
    let Ok(Input::Deck { device, cards }) = inputs.recv() else {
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
