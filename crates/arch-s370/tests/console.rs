//! An interactive program on a 3278 at X'240' (`tests/baremetal/s370/
//! interactive/echo.asm`), with the test as the operator: the program
//! writes a screen, the test types a name and presses ENTER, the program
//! reads the field and writes it back (Ferrite only).

use std::path::Path;
use std::sync::{Arc, Mutex};

use ferrite_arch_s370::{ChannelType, Cpu, Psw, Reset, RunState, Step};
use ferrite_ccw::unit;
use ferrite_devices::display::{ControlUnit, Display, Remote, RemoteState, Shared};
use ferrite_devices::ds3270::{Model, Screen, Start, WriteCommand, aid};
use ferrite_media::ldipl;
use ferrite_mem::MainStorage;

/// The I/O address of the display.
const DISPLAY: u16 = 0x240;

/// Runs until the CPU waits and nothing more can happen.
fn run(cpu: &mut Cpu, mem: &MainStorage) {
    for _ in 0..1_000_000 {
        match cpu.step(mem) {
            Step::Wait => return,
            Step::Unimplemented(what) => panic!("unimplemented: {what}"),
            _ => {}
        }
    }
    panic!("no wait state");
}

/// Runs up to and including the next START I/O.
fn through_start_io(cpu: &mut Cpu, mem: &MainStorage) {
    for _ in 0..100_000 {
        let op = mem.read_u16(u64::from(cpu.psw.address)).unwrap();
        cpu.step(mem);
        if op == 0x9C00 {
            return;
        }
    }
    panic!("no START I/O");
}

/// The program loaded by list-directed IPL, its PSW from location 0.
fn loaded(mem: &MainStorage) -> Cpu {
    let control = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/baremetal/s370/interactive/ipl/echo/echo.txt");
    for r in ldipl::load(&control).unwrap() {
        mem.write(r.address, &r.bytes).unwrap();
    }
    let mut cpu = Cpu::new();
    cpu.reset(Reset::InitialCpu);
    cpu.state = RunState::Operating;
    cpu.psw = Psw::from_bytes(mem.read_u64(0).unwrap().to_be_bytes());
    cpu
}

/// An outbound record of the display, as its client shows it.
fn show(screen: &mut Screen, record: &[u8]) {
    let command = match record[0] {
        0xF1 => WriteCommand::Write,
        0xF5 => WriteCommand::EraseWrite,
        c => panic!("command {c:02X}"),
    };
    screen.write(command, Start::Cursor, &record[1..]).unwrap();
}

#[test]
fn echo() {
    let mem = MainStorage::new(1024 * 1024);
    let mut cpu = loaded(&mem);
    let terminal = Shared::new(Screen::new(Model::M2));
    cpu.io.attach(
        DISPLAY,
        ChannelType::BlockMultiplexer,
        Box::new(Display::new(ControlUnit::B, terminal.clone())),
    );

    // The program shows its screen and waits for the operator.
    run(&mut cpu, &mem);
    assert!(cpu.psw.wait && cpu.psw.system_mask != 0, "{:?}", cpu.psw);
    assert_eq!(
        terminal.screen.lock().unwrap().text().lines().next(),
        Some(" YOUR NAME:")
    );
    assert_eq!(terminal.screen.lock().unwrap().cursor(), 12);

    terminal
        .screen
        .lock()
        .unwrap()
        .type_text("FERRITE")
        .unwrap();
    assert!(terminal.press(aid::ENTER));
    cpu.io.signal();
    run(&mut cpu, &mem);
    assert_eq!(cpu.psw.address, 0xAA_AAAA, "the program's checks failed");
    let screen = terminal.screen.lock().unwrap();
    assert_eq!(screen.text().lines().nth(2), Some("YOU TYPED: FERRITE"));
    assert!(!screen.keyboard_locked);
}

/// No display is ready at the program's first START I/O: unit check,
/// intervention required. One becomes ready before the program's Sense:
/// the Sense's START I/O stores its device end with busy (GA22-7000-10
/// pp. 13-27 to 13-31), and the program starts its Erase/Write again.
#[test]
fn a_display_ready_between_the_unit_check_and_the_sense() {
    let mem = MainStorage::new(1024 * 1024);
    let mut cpu = loaded(&mem);
    let display = Arc::new(Mutex::new(RemoteState::new(ControlUnit::B, Model::M2)));
    cpu.io.attach(
        DISPLAY,
        ChannelType::BlockMultiplexer,
        Box::new(Display::new(ControlUnit::B, Remote(display.clone()))),
    );

    through_start_io(&mut cpu, &mem);
    assert_eq!(cpu.psw.cc, 1);
    assert_eq!(mem.read_u8(0x44).unwrap(), unit::UNIT_CHECK);
    // A client connects; the channel learns of it before the Sense.
    display.lock().unwrap().connect();
    cpu.io.signal();
    through_start_io(&mut cpu, &mem);
    assert_eq!(cpu.psw.cc, 1);
    assert_eq!(mem.read_u8(0x44).unwrap(), unit::BUSY | unit::DEVICE_END);

    // The program shows its screen and waits for the operator.
    run(&mut cpu, &mem);
    assert!(cpu.psw.wait && cpu.psw.system_mask != 0, "{:?}", cpu.psw);
    let mut screen = Screen::new(Model::M2);
    for record in display.lock().unwrap().take_outbound() {
        show(&mut screen, &record);
    }
    assert_eq!(screen.text().lines().next(), Some(" YOUR NAME:"));
    screen.type_text("FERRITE").unwrap();
    assert!(screen.press(aid::ENTER));
    display.lock().unwrap().inbound(&screen.read_modified());
    cpu.io.signal();
    run(&mut cpu, &mem);
    assert_eq!(cpu.psw.address, 0xAA_AAAA, "the program's checks failed");
    for record in display.lock().unwrap().take_outbound() {
        show(&mut screen, &record);
    }
    assert_eq!(screen.text().lines().nth(2), Some("YOU TYPED: FERRITE"));
}
