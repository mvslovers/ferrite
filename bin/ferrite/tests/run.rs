//! The example CPC `examples/cpc/echo` from power-on reset to its end:
//! the IOCP is compiled, the devices attached, the program loaded by
//! list-directed IPL, and a TN3270E client is its operator.

use std::net::TcpListener;
use std::path::Path;
use std::sync::mpsc::channel;
use std::sync::{Arc, Mutex};
use std::thread;

use ferrite::{load, power_on_reset};
use ferrite_cpc::Ended;
use ferrite_devices::ds3270::{Model, Screen, Start, WriteCommand, aid};
use ferrite_host::client::Client;
use ferrite_host::server::serve;
use ferrite_se::config::CpcDirectory;

fn show(screen: &mut Screen, record: &[u8]) {
    let command = match record[0] {
        0xF1 => WriteCommand::Write,
        0xF5 => WriteCommand::EraseWrite,
        c => panic!("command {c:02X}"),
    };
    screen.write(command, Start::Cursor, &record[1..]).unwrap();
}

#[test]
fn the_echo_example() {
    let dir =
        CpcDirectory::open(&Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/cpc/echo"))
            .unwrap();
    let (events, received) = channel();
    let mut on = power_on_reset(&dir, "default", events.clone()).unwrap();
    assert!(on.notes.is_empty(), "{:?}", on.notes);
    assert_eq!(on.iocds.name, "ECHO EXA");
    assert_eq!(on.registry.entries().len(), 8);

    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    serve(listener, Arc::new(Mutex::new(on.registry.clone())), events);
    load(&mut on, &dir, &dir.load_profile("default").unwrap()).unwrap();

    // The operator, by the group name.
    let operator = thread::spawn(move || {
        let mut client = Client::connect(addr, "echo");
        let mut screen = Screen::new(Model::M2);
        // Ferrite's connect screen covers the display until the program
        // writes; then the power-on state (clear, keyboard restored) and
        // the program's screen.
        let mut connect = Screen::new(Model::M2);
        show(&mut connect, &client.record());
        assert!(
            connect.text().contains("a mainframe in Rust"),
            "{}",
            connect.text()
        );
        assert!(connect.text().contains("ECHO"), "{}", connect.text());
        assert_eq!(client.record(), [0xF5, 0xC3]);
        show(&mut screen, &client.record());
        screen.type_text("OPER").unwrap();
        screen.press(aid::ENTER);
        client.send(&screen.read_modified());
        show(&mut screen, &client.record());
        screen.text()
    });
    match on.machine.until_ended(&received, 0) {
        Ended::DisabledWait(psw) => assert_eq!(psw.address, 0xAA_AAAA),
        other => panic!("{other:?}"),
    }
    let text = operator.join().unwrap();
    assert_eq!(text.lines().nth(2), Some("YOU TYPED: OPER"));
}
