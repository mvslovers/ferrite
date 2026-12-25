//! Load Programmed Symbols over TN3270E: a client that takes it is asked
//! by the server, the 3274 D unit's display answers a program's query with
//! the client's loadable storages, and a loaded set goes to the client byte
//! for byte, X'FF' and X'FFEF' (Telnet's IAC and end of record) within the
//! symbols too. A client that goes back to the session menu has its sets
//! freed.

use std::net::TcpListener;
use std::sync::mpsc::channel;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use ferrite_arch_s370::{ChannelType, Psw, Reset, RunState};
use ferrite_ccw::{Ccw, Device, Start as Started, start, unit};
use ferrite_cpc::{Machine, host_tod};
use ferrite_devices::display::{ControlUnit, Display, Remote, RemoteState};
use ferrite_devices::ds3270::{Model, Screen, Start as At, WriteCommand, aid};
use ferrite_host::client::{Client, LOADABLE_REPLY, bytes};
use ferrite_host::server::{Event, Registry, serve};
use ferrite_mem::MainStorage;

/// The unit status at the end of a Write Structured Field of `fields`.
fn write_structured(d: &mut Display<Remote>, fields: &[u8]) -> u8 {
    let mem = MainStorage::new(65536);
    let count = (fields.len() as u16).to_be_bytes();
    let ccw = [0x11, 0, 0x20, 0, 0, 0, count[0], count[1]];
    mem.write(0x100, &ccw).unwrap();
    mem.write(0x2000, fields).unwrap();
    match start(&mem, 0x100, d) {
        Started::Completed(c) => c.deferred.map_or(c.unit, |(_, status)| status),
        s => panic!("{s:?}"),
    }
}

/// The first `count` bytes of a Read Modified.
fn read_modified(d: &mut Display<Remote>, count: usize) -> Vec<u8> {
    let mem = MainStorage::new(65536);
    let ccw = [0x06, 0, 0x20, 0, Ccw::SLI, 0, 0x10, 0];
    mem.write(0x100, &ccw).unwrap();
    assert!(matches!(start(&mem, 0x100, d), Started::Completed(_)));
    let mut got = vec![0u8; count];
    mem.read(0x2000, &mut got).unwrap();
    got
}

#[test]
fn a_loaded_set_reaches_the_client() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let mut registry = Registry::default();
    registry.add(0x240, None, None);
    let (events, received) = channel();
    serve(listener, Arc::new(Mutex::new(registry)), events);
    let mut client = Client::connect_as(addr, "240", "IBM-3279-2-E");
    client.queried();
    client.send(&bytes(LOADABLE_REPLY));
    let Event::Connected {
        attributes,
        outbound,
        ..
    } = received.recv_timeout(Duration::from_secs(10)).unwrap()
    else {
        panic!("no client");
    };
    let state = Arc::new(Mutex::new(RemoteState::new(ControlUnit::D, Model::M2)));
    let cover = vec![0xF5, 0xC3, 0xC1];
    state
        .lock()
        .unwrap()
        .connect_with(Some(cover.clone()), (24, 80), attributes);
    let send = || {
        for r in state.lock().unwrap().take_outbound() {
            outbound.send(r).unwrap();
        }
    };
    let mut d = Display::new(ControlUnit::D, Remote(Arc::clone(&state)));
    while d.status().is_some() {}

    // 190 symbols, a full set, X'FF' and X'EF' throughout.
    let mut load = bytes("0D63 06 41 D6 41 02");
    load.extend([0xFF, 0xEF, 0xFF, 0xFF, 0x00, 0xEF].repeat(190 * 3));
    assert_eq!(load.len(), 0x0D63);
    assert_eq!(write_structured(&mut d, &load), unit::DEVICE_END);
    // Two fields and a set used: the second, of a storage that is not
    // there, is an operation check and does not go to the client.
    let mut two = bytes("0007 06 41 40 41 07");
    two.extend(bytes("0007 06 41 41 41 08"));
    assert_eq!(
        write_structured(&mut d, &two),
        unit::DEVICE_END | unit::UNIT_CHECK
    );
    // One symbol and a half: the whole one goes to the client.
    let mut half = bytes("0022 06 01 42 41 03");
    half.extend([0xFF; 27]);
    assert_eq!(
        write_structured(&mut d, &half),
        unit::DEVICE_END | unit::UNIT_CHECK
    );
    let show = bytes("000A 40 00 F1 C2 2843D6 41");
    assert_eq!(write_structured(&mut d, &show), unit::DEVICE_END);
    send();
    let field = |sf: &[u8]| [&[0xF3], sf].concat();
    assert_eq!(client.record(), cover);
    assert_eq!(client.record(), field(&load));
    assert_eq!(client.record(), field(&two[..7]));
    let mut whole = bytes("0019 06 01 42 41 03");
    whole.extend([0xFF; 18]);
    assert_eq!(client.record(), field(&whole));
    assert_eq!(client.record(), [0xF5, 0xC3]);
    assert_eq!(client.record(), bytes("F1 C2 2843D6 41"));

    // The query names the sets loaded.
    write_structured(&mut d, &bytes("0005 01 FF 02"));
    while d.status().is_some() {}
    let sets = bytes(
        "0025 8185 B0 00 0910 40000000 03 000000 0100F1
         0280D6 038042 04C0FF 05C0FF 0680FF 07C040",
    );
    let replies = read_modified(&mut d, 200);
    assert!(replies.windows(sets.len()).any(|w| w == sets));
}

/// A client takes a display at the session menu, a program loads two sets
/// into it, and the client goes back to the menu: before that comes, the
/// two storages are freed at the client, no other.
#[test]
fn the_way_to_the_menu_frees_the_sets() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let mut registry = Registry::default();
    registry.add(0x240, None, None);
    registry.menu = Some("MENU".into());
    let (events, received) = channel();
    serve(listener, Arc::new(Mutex::new(registry)), events.clone());
    thread::spawn(move || {
        let mem = MainStorage::new(65536);
        // SIO until the display takes it, then a disabled wait.
        mem.write(0x200, &bytes("9C000240 47700200 82000210 00000000"))
            .unwrap();
        mem.write(0x210, &bytes("0002000000000000")).unwrap();
        mem.write(0x48, &bytes("00000300")).unwrap();
        mem.write(0x300, &bytes("11000400 2000000E")).unwrap();
        mem.write(0x400, &bytes("0007 06 41 D6 41 04 0007 06 41 D7 41 02"))
            .unwrap();
        let mut m = Machine::new(
            1,
            0,
            ferrite_arch_s370::S370_STANDARD_FACILITIES,
            host_tod(),
            mem,
            events,
        );
        m.attach_display(
            0x240,
            ChannelType::BlockMultiplexer,
            ControlUnit::D,
            Model::M2,
        );
        m.with_cpu(0, |cpu, _| {
            cpu.reset(Reset::InitialCpu);
            cpu.state = RunState::Operating;
            cpu.psw = Psw::from_bytes(0x200u64.to_be_bytes());
        });
        while m.next(&received, &[true]).is_some() {}
    });
    let mut client = Client::connect_as(addr, "MENU", "IBM-3279-2-E");
    client.queried();
    client.send(&bytes(LOADABLE_REPLY));
    let menu = client.record();
    let mut s = Screen::new(Model::M2);
    s.write(WriteCommand::EraseWrite, At::Cursor, &menu[1..])
        .unwrap();
    s.type_text("240").unwrap();
    s.press(aid::ENTER);
    client.send(&s.read_modified());
    assert_eq!(client.record(), [0xF5, 0xC3]);
    assert_eq!(client.record(), bytes("F3 0007 06 41 D6 41 04"));
    assert_eq!(client.record(), bytes("F3 0007 06 41 D7 41 02"));
    client.interrupt();
    assert_eq!(client.record(), bytes("F3 0007 06 41 FF 41 02"));
    assert_eq!(client.record(), bytes("F3 0007 06 41 FF 41 04"));
    let again = client.record();
    assert_eq!(again[0], 0xF5);
    assert!(again.len() > 100, "the menu");
}
