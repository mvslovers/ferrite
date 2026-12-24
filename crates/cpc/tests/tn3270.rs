//! A TN3270E client on the real-time machine: the interactive program
//! "echo" (`tests/baremetal/s370/interactive`) waits for the display to
//! become ready, writes its screen to the client, the client types a name
//! and presses ENTER, and the program writes the name back.

use std::net::TcpListener;
use std::path::Path;
use std::sync::mpsc::channel;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use ferrite_arch_s370::{Psw, Reset, RunState};
use ferrite_cpc::{Ended, Machine, Report, Request, host_tod};
use ferrite_devices::display::ControlUnit;
use ferrite_devices::ds3270::{Model, Screen, Start, WriteCommand, aid};
use ferrite_host::client::Client;
use ferrite_host::server::{Registry, serve};
use ferrite_media::ldipl;
use ferrite_mem::MainStorage;

/// Applies an outbound record (SNA command code and data) to the client's
/// screen.
fn show(screen: &mut Screen, record: &[u8]) {
    let command = match record[0] {
        0xF1 => WriteCommand::Write,
        0xF5 => WriteCommand::EraseWrite,
        0x7E => WriteCommand::EraseWriteAlternate,
        c => panic!("command {c:02X}"),
    };
    screen.write(command, Start::Cursor, &record[1..]).unwrap();
}

#[test]
fn echo_over_tn3270e() {
    let control = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/baremetal/s370/interactive/ipl/echo/echo.txt");
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let mut registry = Registry::default();
    registry.add(0x240, None, None);
    let (events, received) = channel();
    serve(listener, Arc::new(Mutex::new(registry)), events.clone());

    // The service element runs on its own thread, the CPU on another, as
    // in the real-time mode; the CPU reports to the same channel.
    let reports = events.clone();
    let machine = thread::spawn(move || {
        let mem = MainStorage::new(1024 * 1024);
        for r in ldipl::load(&control).unwrap() {
            mem.write(r.address, &r.bytes).unwrap();
        }
        let mut m = Machine::new(
            1,
            0,
            ferrite_arch_s370::S370_STANDARD_FACILITIES,
            host_tod(),
            mem,
            reports,
        );
        m.attach_display(
            0x240,
            ferrite_arch_s370::ChannelType::BlockMultiplexer,
            ControlUnit::B,
            Model::M2,
        );
        m.with_cpu(0, |cpu, mem| {
            cpu.reset(Reset::InitialCpu);
            cpu.state = RunState::Operating;
            cpu.psw = Psw::from_bytes(mem.read_u64(0).unwrap().to_be_bytes());
        });
        loop {
            match m.next(&received, &[true]) {
                Some(Request::Cpu {
                    report: Report::Ended(ended),
                    ..
                }) => return ended,
                Some(_) => {}
                None => panic!("the inputs ended"),
            }
        }
    });
    // Until the client connects, the display is not ready: the program
    // gets intervention required and waits for the device end that the
    // display presents once a client is connected.
    thread::sleep(Duration::from_millis(50));
    let mut client = Client::connect(addr, "240");
    let mut screen = Screen::new(Model::M2);
    // The display after power-on: clear, keyboard restored.
    assert_eq!(client.record(), [0xF5, 0xC3]);
    show(&mut screen, &client.record());
    assert_eq!(screen.text().lines().next(), Some(" YOUR NAME:"));
    screen.type_text("FERRITE").unwrap();
    screen.press(aid::ENTER);
    let inbound = screen.read_modified();
    client.send(&inbound);
    show(&mut screen, &client.record());
    assert_eq!(screen.text().lines().nth(2), Some("YOU TYPED: FERRITE"));
    match machine.join().unwrap() {
        Ended::DisabledWait(psw) => assert_eq!(psw.address, 0xAA_AAAA),
        other => panic!("{other:?}"),
    }
}
