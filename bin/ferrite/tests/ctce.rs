//! An adapter side whose other side is a Hercules `CTCE` (D77), played by
//! this test: device 100 with the backend `ctce`. A
//! program loaded by list-directed IPL reads 8 bytes on 100, writes them
//! back, and enters a disabled wait. The partner does what the recording
//! of Hercules shows: it connects with a first hello and so gets a renewed
//! connection; it answers the Read with a Write's data, and the Write's
//! data, shipped ahead, with its Read.

mod common;

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use common::directory;

fn program() -> Vec<u8> {
    let mut m = vec![0u8; 0x2000];
    let put = |m: &mut Vec<u8>, at: usize, b: &[u8]| m[at..at + b.len()].copy_from_slice(b);
    put(&mut m, 0, &[0, 0, 0, 0, 0, 0, 0x08, 0x00]);
    put(&mut m, 72, &[0x00, 0x00, 0x0A, 0x00]);
    let code: &[(usize, &[u8])] = &[
        (0x800, &[0x9C, 0x00, 0x01, 0x00]), // SIO   X'100' (read)
        (0x804, &[0x9D, 0x00, 0x01, 0x00]), // TIO   X'100'
        (0x808, &[0x47, 0x70, 0x08, 0x04]), // BNZ   *-4
        (0x80C, &[0xD2, 0x03, 0x00, 0x48, 0x09, 0x10]), // MVC   72(4),X'910'
        (0x812, &[0x9C, 0x00, 0x01, 0x00]), // SIO   X'100' (write)
        (0x816, &[0x9D, 0x00, 0x01, 0x00]), // TIO   X'100'
        (0x81A, &[0x47, 0x70, 0x08, 0x16]), // BNZ   *-4
        (0x81E, &[0x82, 0x00, 0x09, 0x00]), // LPSW  X'900'
    ];
    for (at, b) in code {
        put(&mut m, *at, b);
    }
    put(
        &mut m,
        0x900,
        &[0x00, 0x02, 0x00, 0x00, 0x00, 0x00, 0x0A, 0xBC],
    );
    put(&mut m, 0x910, &[0x00, 0x00, 0x0A, 0x08]);
    // Read 8 bytes at X'C00'; Write them.
    put(
        &mut m,
        0xA00,
        &[0x02, 0x00, 0x0C, 0x00, 0x00, 0x00, 0x00, 0x08],
    );
    put(
        &mut m,
        0xA08,
        &[0x01, 0x00, 0x0C, 0x00, 0x00, 0x00, 0x00, 0x08],
    );
    m
}

/// A port nothing listens on now.
fn free_port() -> u16 {
    TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

/// Writes the CPC directory with the 3088 at 100 and `emio`.
fn cpc(name: &str, emio: &str) -> common::Scratch {
    let dir = directory(name);
    let write = |name: &str, text: &str| std::fs::write(dir.join(name), text).unwrap();
    write(
        "cpc.toml",
        "name = \"CTCE\"\nmodel = \"3033\"\nstorage = 1\n\n[tn3270]\nport = 0\n",
    );
    write("emio.toml", emio);
    write(
        "iocds/A0.iocp",
        "         ID    MSG1='CTCE TEST'\n\
         \x20        CHPID PATH=((00,0,0)),TYPE=BY\n\
         \x20        CHPID PATH=((01,1,0)),TYPE=BL\n\
         \x20        CNTLUNIT CUNUMBR=000,PATH=00,SHARED=N,UNIT=2821,              X\n\
         \x20              UNITADD=((0C,1))\n\
         \x20        IODEVICE ADDRESS=00C,UNIT=2540R,CUNUMBR=000\n\
         \x20        CNTLUNIT CUNUMBR=010,PATH=01,SHARED=N,UNIT=3088,              X\n\
         \x20              UNITADD=((00,1))\n\
         \x20        IODEVICE ADDRESS=100,UNIT=3088,CUNUMBR=010\n",
    );
    write("profiles/load/default.toml", "ldipl = \"prog.txt\"\n");
    write("prog.txt", "prog.bin 0x0\n");
    std::fs::write(dir.join("prog.bin"), program()).unwrap();
    dir
}

/// Runs the CPC for at most `limit`: its messages.
fn run(dir: &std::path::Path, limit: Duration) -> String {
    let mut child = Command::new(env!("CARGO_BIN_EXE_ferrite"))
        .args(["run", dir.to_str().unwrap(), "--plain"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let end = Instant::now() + limit;
    while child.try_wait().unwrap().is_none() && Instant::now() < end {
        std::thread::sleep(Duration::from_millis(20));
    }
    let _ = child.kill();
    let out = child.wait_with_output().unwrap();
    String::from_utf8_lossy(&out.stderr).into_owned()
}

/// The 16-byte header and the data of the next frame, or the hello.
fn frame(s: &mut TcpStream, hello: bool) -> Option<([u8; 16], Vec<u8>)> {
    let mut h = [0u8; 16];
    s.read_exact(&mut h).ok()?;
    let n = if hello {
        16
    } else {
        usize::from(u16::from_le_bytes([h[8], h[9]]))
    };
    let mut d = vec![0u8; n.checked_sub(16)?];
    s.read_exact(&mut d).ok()?;
    Some((h, d))
}

/// A frame of the partner: command, state, count, data.
fn send(s: &mut TcpStream, command: u8, state: u8, count: u16, data: &[u8]) {
    let mut f = vec![command, state];
    f.extend_from_slice(&count.to_le_bytes());
    f.extend_from_slice(&[1, 0, 0, 1]);
    f.extend_from_slice(&(16 + data.len() as u16).to_le_bytes());
    f.extend_from_slice(&[0x00, 0x05, 1, 0, 0, 0]);
    f.extend_from_slice(data);
    s.write_all(&f).unwrap();
}

#[test]
fn a_read_and_a_write_with_a_hercules_partner() {
    let partner = TcpListener::bind("127.0.0.1:0").unwrap();
    let rport = partner.local_addr().unwrap().port();
    let lport = free_port();
    let dir = cpc(
        "ctce",
        &format!(
            "[device.\"100\"]\nbackend = \"ctce\"\nlport = {lport}\nrhost = \"127.0.0.1\"\n\
             rport = {rport}\n"
        ),
    );
    let worker = std::thread::spawn(move || {
        // Ferrite's first connection, then the partner's with a first
        // hello, then Ferrite's renewed one; the frames of both of
        // Ferrite's connections.
        let (tx, rx) = mpsc::channel();
        let mut hellos = Vec::new();
        let (mut first, _) = partner.accept().unwrap();
        hellos.push(frame(&mut first, true).unwrap().0);
        let mut ours = loop {
            if let Ok(s) = TcpStream::connect(("127.0.0.1", lport)) {
                break s;
            }
            std::thread::sleep(Duration::from_millis(50));
        };
        let mut hello = vec![0, 0];
        hello.extend_from_slice(&rport.to_le_bytes());
        hello.extend_from_slice(&[127, 0, 0, 1, 0x10, 0, 0x00, 0x05, 1, 0, 0, 0]);
        ours.write_all(&hello).unwrap();
        let (mut renewed, _) = partner.accept().unwrap();
        hellos.push(frame(&mut renewed, true).unwrap().0);
        for mut s in [first, renewed] {
            let tx = tx.clone();
            std::thread::spawn(move || {
                while let Some(f) = frame(&mut s, false) {
                    let _ = tx.send(f);
                }
            });
        }
        let next = |state: u8| loop {
            let (h, d) = rx.recv_timeout(Duration::from_secs(30)).unwrap();
            if h[1] == state {
                return (h, d);
            }
        };
        // The Read waits: a Write's data end it.
        let (h, _) = next(2);
        assert_eq!((h[0], h[2]), (0x02, 8));
        send(&mut ours, 0x01, 4, 8, b"COMMAND!");
        // The Write ships its data; a Read takes them.
        let (h, d) = next(3);
        assert_eq!(h[0], 0x01);
        send(&mut ours, 0x02, 4, 8, &[]);
        (hellos, d, ours)
    });
    let messages = run(&dir, Duration::from_secs(30));
    assert!(messages.contains("disabled wait"), "{messages}");
    assert!(!messages.contains("not attached"), "{messages}");
    for want in [
        format!(
            "FE0217I device 100: CTCE listening on 127.0.0.1:{lport}, connecting to 127.0.0.1:{rport}"
        ),
        format!("FE0217I device 100: CTCE connected to 127.0.0.1:{rport}"),
    ] {
        assert!(messages.contains(&want), "{want}\n{messages}");
    }
    let (hellos, data, _ours) = worker.join().unwrap();
    assert_eq!(data, b"COMMAND!");
    let port = lport.to_le_bytes();
    assert_eq!(
        hellos[0],
        [
            0, 0, port[0], port[1], 127, 0, 0, 1, 0x10, 0, 0x00, 0x01, 1, 0, 0, 0
        ]
    );
    assert_eq!(&hellos[1][..2], &[0x01, 0x80]);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn the_configuration_is_checked() {
    for (emio, want) in [
        (
            "[device.\"100\"]\nbackend = \"ctce\"\nlport = 0\nrhost = \"127.0.0.1\"\nrport = 2\n",
            "device 100: lport and rport are 1 to 65535",
        ),
        (
            "[device.\"100\"]\nbackend = \"ctce\"\nlport = 1\nrhost = \"127.0.0.1\"\nrport = 2\n\
             bind = \"here\"\n",
            "device 100: bind \"here\" is not an IP address",
        ),
        (
            "[device.\"200\"]\nbackend = \"ctce\"\nlport = 1\nrhost = \"127.0.0.1\"\nrport = 2\n",
            "device 200: backend ctce, but no CTCA or 3088 of the IOCDS",
        ),
    ] {
        let dir = cpc("ctce-config", emio);
        let messages = run(&dir, Duration::from_secs(30));
        assert!(messages.contains(want), "{want}\n{messages}");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
