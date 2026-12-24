//! The deck of a `card-reader` in `emio.toml`: placed in the hopper at the
//! power-on reset with End of File pressed, as `mount` and the socket
//! reader place theirs, unless `eof = false`; a `socket-reader` starts
//! empty with End of File pressed, unless `eof = false`.

#[path = "common/scratch.rs"]
mod scratch;

use scratch::Scratch;
use std::path::Path;
use std::sync::mpsc::channel;

use ferrite::{Medium, power_on_reset};
use ferrite_se::config::CpcDirectory;

/// A CPC directory with a 3505 at 00C whose backend is `backend`, and a
/// deck of two cards.
fn cpc(name: &str, backend: &str) -> Scratch {
    let d = Scratch::new(&format!("deck-{name}"));
    std::fs::create_dir_all(d.join("iocds")).unwrap();
    std::fs::write(d.join("cpc.toml"), "name = \"DECK\"\nstorage = 1\n").unwrap();
    std::fs::write(
        d.join("iocds/A0.iocp"),
        concat!(
            "         ID    MSG1='DECK'\n",
            "         CHPID PATH=((00,0,0)),TYPE=BY\n",
            "         CNTLUNIT CUNUMBR=000,PATH=00,SHARED=N,UNIT=2821,              X\n",
            "               UNITADD=((0C,1))\n",
            "         IODEVICE ADDRESS=00C,UNIT=3505,CUNUMBR=000\n",
        ),
    )
    .unwrap();
    std::fs::write(d.join("deck.txt"), "//JOB\n//STEP\n").unwrap();
    std::fs::write(d.join("emio.toml"), format!("[device.\"00C\"]\n{backend}")).unwrap();
    d
}

/// The cards left in the hopper of 00C after the power-on reset (the
/// first is in the read buffer), and whether End of File is pressed.
fn hopper(name: &str, backend: &str) -> (usize, bool) {
    let path = cpc(name, backend);
    let dir = CpcDirectory::open(Path::new(&path)).unwrap();
    let on = power_on_reset(&dir, "default", channel().0).unwrap();
    let Some(Medium::Reader(r)) = on.media.get(&0x00C) else {
        panic!("no reader at 00C");
    };
    let r = r.lock().unwrap();
    let state = (r.hopper.len(), r.end_of_file);
    drop(r);
    let _ = std::fs::remove_dir_all(path);
    state
}

#[test]
fn a_deck_of_emio_toml_has_end_of_file_unless_told_not_to() {
    let deck = "backend = \"card-reader\"\npath = \"deck.txt\"\n";
    assert_eq!(hopper("default", deck), (1, true));
    assert_eq!(hopper("eof", &format!("{deck}eof = true\n")), (1, true));
    assert_eq!(hopper("noeof", &format!("{deck}eof = false\n")), (1, false));
}

#[test]
fn a_socket_reader_starts_with_end_of_file_unless_told_not_to() {
    let reader = "backend = \"socket-reader\"\nport = 0\n";
    assert_eq!(hopper("socket", reader), (0, true));
    assert_eq!(
        hopper("socketeof", &format!("{reader}eof = true\n")),
        (0, true)
    );
    assert_eq!(
        hopper("socketnoeof", &format!("{reader}eof = false\n")),
        (0, false)
    );
}
