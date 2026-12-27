//! The 1052 printer-keyboard (D162): `UNIT=1052` is the 3215
//! model on the integrated console. A program on the CPU: START I/O with
//! a TIC as the first CCW (a program check, the channel's rule for every
//! device), then a Write with automatic carrier return, whose line the
//! console prints.

#[path = "common/scratch.rs"]
mod scratch;

use scratch::Scratch;
use std::path::Path;
use std::sync::mpsc::channel;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use ferrite::{ConsoleOutput, PoweredOn, load, power_on_reset};
use ferrite_se::config::CpcDirectory;

/// The program, loaded at 0 by list-directed IPL (BC mode, disabled):
/// SIO X'01F' with the CAW at a TIC, its condition code (BALR) and CSW
/// kept at X'900' and X'908'; then the CAW at the Write "HELLO", SIO
/// X'01F' and its condition code at X'910'; a disabled wait.
fn program() -> Vec<u8> {
    let mut m = vec![0u8; 0xA30];
    let mut put = |at: usize, b: &[u8]| m[at..at + b.len()].copy_from_slice(b);
    put(0, &[0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x08, 0x00]);
    put(72, &[0x00, 0x00, 0x0A, 0x00]);
    put(0x800, &[0x9C, 0x00, 0x00, 0x1F]); //                  SIO   X'01F'
    put(0x804, &[0x05, 0x10]); //                              BALR  1,0
    put(0x806, &[0x50, 0x10, 0x09, 0x00]); //                  ST    1,X'900'
    put(0x80A, &[0xD2, 0x07, 0x09, 0x08, 0x00, 0x40]); //      MVC   X'908'(8),X'40'
    put(0x810, &[0xD2, 0x03, 0x00, 0x48, 0x09, 0x04]); //      MVC   72(4),X'904'
    put(0x816, &[0x9C, 0x00, 0x00, 0x1F]); //                  SIO   X'01F'
    put(0x81A, &[0x05, 0x20]); //                              BALR  2,0
    put(0x81C, &[0x50, 0x20, 0x09, 0x10]); //                  ST    2,X'910'
    put(0x820, &[0x82, 0x00, 0x09, 0x18]); //                  LPSW  X'918'
    put(0x904, &[0x00, 0x00, 0x0A, 0x10]);
    put(0x918, &[0x00, 0x02, 0x00, 0x00, 0x00, 0x00, 0x0F, 0xFF]);
    // TIC to X'A10'; Write with automatic carrier return, SLI, "HELLO".
    put(0xA00, &[0x08, 0x00, 0x0A, 0x10, 0x00, 0x00, 0x00, 0x00]);
    put(0xA10, &[0x09, 0x00, 0x0A, 0x20, 0x20, 0x00, 0x00, 0x05]);
    put(0xA20, &[0xC8, 0xC5, 0xD3, 0xD3, 0xD6]);
    m
}

fn cpc(name: &str) -> Scratch {
    let d = Scratch::new(&format!("1052-{name}"));
    std::fs::create_dir_all(d.join("iocds")).unwrap();
    std::fs::create_dir_all(d.join("profiles/load")).unwrap();
    let write = |path: &str, text: &[u8]| std::fs::write(d.join(path), text).unwrap();
    write(
        "cpc.toml",
        b"name = \"CON1052\"\nmodel = \"3033\"\nstorage = 1\n\n\
          [tn3270]\nport = 0\nbind = \"127.0.0.1\"\n",
    );
    write("emio.toml", b"[device.\"01F\"]\nbackend = \"integrated\"\n");
    write(
        "iocds/A0.iocp",
        b"         ID    MSG1='1052'\n\
          \x20        CHPID PATH=((00,0,0)),TYPE=BY\n\
          \x20        CNTLUNIT CUNUMBR=000,PATH=00,SHARED=N,UNIT=2821,              X\n\
          \x20              UNITADD=((0C,1))\n\
          \x20        CNTLUNIT CUNUMBR=001,PATH=00,SHARED=N,UNIT=1052,              X\n\
          \x20              UNITADD=((1F,1))\n\
          \x20        IODEVICE ADDRESS=00C,UNIT=2540R,CUNUMBR=000\n\
          \x20        IODEVICE ADDRESS=01F,UNIT=1052,CUNUMBR=001\n",
    );
    write("profiles/load/default.toml", b"ldipl = \"prog.txt\"\n");
    write("prog.txt", b"prog.bin 0x0\n");
    write("prog.bin", &program());
    d
}

#[test]
fn the_1052_is_the_3215() {
    let d = cpc("tic");
    let dir = CpcDirectory::open(Path::new(&d)).unwrap();
    let mut on = power_on_reset(&dir, "default", channel().0).unwrap();
    let notes: Vec<String> = on.notes.iter().map(|m| m.to_string()).collect();
    assert!(!notes.iter().any(|n| n.contains("01F")), "{notes:?}");
    let console = on
        .console
        .clone()
        .expect("the 1052 has the integrated console");
    assert_eq!(console.device, 0x01F);
    let printed = Arc::new(Mutex::new(String::new()));
    let sink = Arc::clone(&printed);
    console.set_sink(Box::new(move |o| {
        if let ConsoleOutput::Printed { text, .. } = o {
            sink.lock().unwrap().push_str(&text);
        }
    }));
    load(&mut on, &dir, &dir.load_profile("default").unwrap()).unwrap();
    let end = Instant::now() + Duration::from_secs(10);
    while on.machine.mem.read_u32(0x910).unwrap() == 0 {
        assert!(Instant::now() < end, "the program did not end");
        std::thread::sleep(Duration::from_millis(5));
    }
    // The TIC as the first CCW: cc 1, program check in the CSW's channel
    // status, nothing started.
    let cc = |r: u32| (r >> 28) & 3;
    assert_eq!(cc(on.machine.mem.read_u32(0x900).unwrap()), 1);
    assert_eq!(on.machine.mem.read_u32(0x90C).unwrap() >> 16, 0x0020);
    // The Write: started (cc 0), the line printed with its carrier
    // return.
    assert_eq!(cc(on.machine.mem.read_u32(0x910).unwrap()), 0);
    let end = Instant::now() + Duration::from_secs(10);
    while printed.lock().unwrap().as_str() != "HELLO\n" {
        assert!(Instant::now() < end, "{:?}", printed.lock().unwrap());
        std::thread::sleep(Duration::from_millis(5));
    }
    drop(on);
    let _ = std::fs::remove_dir_all(d);
}

/// With the backend `telnet` (D163) the 1052 is a console of the TN3270
/// port's registry, not the integrated console.
#[test]
fn the_1052_for_telnet_clients() {
    let d = cpc("telnet");
    std::fs::write(
        d.join("emio.toml"),
        "[device.\"01F\"]\nbackend = \"telnet\"\nlu = \"ops\"\nprompt = true\n",
    )
    .unwrap();
    let dir = CpcDirectory::open(Path::new(&d)).unwrap();
    let on = power_on_reset(&dir, "default", channel().0).unwrap();
    let notes: Vec<String> = on.notes.iter().map(|m| m.to_string()).collect();
    assert!(!notes.iter().any(|n| n.contains("01F")), "{notes:?}");
    assert!(on.console.is_none());
    let consoles = &on.registry.consoles;
    assert_eq!(consoles.len(), 1);
    assert_eq!(
        (consoles[0].device, consoles[0].name.as_str()),
        (0x01F, "OPS")
    );
    assert!(consoles[0].reserved && !consoles[0].in_use());
    drop(on);
    let _ = std::fs::remove_dir_all(d);
}

/// `cancel` at the prompt presses CANCEL at the integrated console (N73):
/// with no read waiting it is REQUEST, and the next read ends
/// with unit exception.
#[test]
fn cancel_at_the_prompt() {
    use ferrite::console::{Action, execute};
    use ferrite::inprocess::Direct;
    use ferrite_ccw::{DataTransfer, Device, unit};
    struct Buffer;
    impl DataTransfer for Buffer {
        fn fetch(&mut self, _: &mut [u8]) -> usize {
            0
        }
        fn store(&mut self, data: &[u8]) -> usize {
            data.len()
        }
    }
    let d = cpc("cancel");
    let dir = CpcDirectory::open(Path::new(&d)).unwrap();
    let mut on = power_on_reset(&dir, "default", channel().0).unwrap();
    let m = match execute(&mut Direct::new(&mut on, &dir), &dir, "default", "cancel").unwrap() {
        Action::Continue(Some(m)) => m.to_string(),
        other => panic!("{other:?}"),
    };
    assert!(m.starts_with("FE0502I 01F: REQUEST pressed, CANCEL"), "{m}");
    // What the channel gets from the device: its status once that is due
    // (REQUEST waits until the console is quiet, D117), and a read's end.
    let status = |on: &PoweredOn| {
        on.machine
            .io()
            .with_device(0x01F, |d| {
                if let Some(due) = d.status_due(0) {
                    assert_eq!(d.status(), None);
                    assert_eq!(d.status_due(due), None);
                }
                d.status()
            })
            .unwrap()
    };
    let read = |on: &PoweredOn| {
        on.machine
            .io()
            .with_device(0x01F, |d| d.execute(0x0A, &mut Buffer))
            .unwrap()
    };
    assert_eq!(status(&on), Some(unit::ATTENTION));
    assert_eq!(
        read(&on),
        unit::CHANNEL_END | unit::DEVICE_END | unit::UNIT_EXCEPTION
    );
    // A second CANCEL before the first is read presses REQUEST again and
    // stays one CANCEL (D117); a line behind it is queued (FE0510I); a
    // CANCEL then replaces the CANCEL held, not the line.
    let said =
        |on: &mut _, line: &str| match execute(&mut Direct::new(on, &dir), &dir, "default", line)
            .unwrap()
        {
            Action::Continue(Some(m)) => m.to_string(),
            other => panic!("{other:?}"),
        };
    assert!(execute(&mut Direct::new(&mut on, &dir), &dir, "default", "cancel").is_ok());
    assert_eq!(
        said(&mut on, "cancel"),
        "FE0510I 01F: REQUEST pressed again, CANCEL replaces the CANCEL held for the next read (1 waiting)"
    );
    assert_eq!(
        said(&mut on, "/D T"),
        "FE0510I 01F: REQUEST pressed again, the line is queued (2 waiting)"
    );
    assert_eq!(status(&on), Some(unit::ATTENTION));
    assert_eq!(
        read(&on),
        unit::CHANNEL_END | unit::DEVICE_END | unit::UNIT_EXCEPTION
    );
    assert_eq!(status(&on), Some(unit::ATTENTION));
    assert_eq!(read(&on), unit::CHANNEL_END | unit::DEVICE_END);
    assert_eq!(status(&on), None);
    // CANCEL on a line held: FE0510I names the line it drops.
    assert_eq!(
        said(&mut on, "/D A,L"),
        "FE0502I 01F: REQUEST pressed, the line goes to the next read"
    );
    assert_eq!(
        said(&mut on, "cancel"),
        "FE0510I 01F: REQUEST pressed again, CANCEL replaces the line held for the next read, \"D A,L\" (1 waiting)"
    );
    drop(on);
    let _ = std::fs::remove_dir_all(d);
}
