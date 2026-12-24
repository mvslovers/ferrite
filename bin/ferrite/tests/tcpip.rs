//! X'75' end to end: a program loaded by list-directed IPL
//! makes the calls of a guest's socket library, each in two executions as
//! libc370's issuer does: SOCKET, CONNECT to the test's listener on
//! 127.0.0.1 (again while it answers -2), SEND "PING", RECV of 4 bytes
//! (again on -2); it prints what it received on the 1403 and enters a
//! disabled wait. The operator then loads it again, and resets the system:
//! each closes its socket.

mod common;

use std::io::{Read, Write};
use std::net::TcpListener;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use common::{Run, directory};

fn program(port: u16) -> Vec<u8> {
    let mut m = vec![0u8; 0x1000];
    let put = |m: &mut Vec<u8>, at: usize, b: &[u8]| m[at..at + b.len()].copy_from_slice(b);
    put(&mut m, 0, &[0, 0, 0, 0, 0, 0, 0x08, 0x00]);
    // Program new PSW: a disabled wait with X'BAD'.
    put(
        &mut m,
        104,
        &[0x00, 0x02, 0x00, 0x00, 0x00, 0x00, 0x0B, 0xAD],
    );
    put(&mut m, 72, &[0x00, 0x00, 0x0A, 0x10]);
    let code: &[(usize, &[u8])] = &[
        // SOCKET (5): GR8 PF_INET and SOCK_STREAM.
        (0x800, &[0x41, 0x70, 0x00, 0x05]), // LA    7,5
        (0x804, &[0x58, 0x80, 0x0A, 0x00]), // L     8,X'A00'
        (0x808, &[0x1B, 0x99]),             // SR    9,9
        (0x80A, &[0x1B, 0x11]),             // SR    1,1
        (0x80C, &[0x45, 0xA0, 0x09, 0x00]), // BAL   10,X'900'
        (0x810, &[0x18, 0xC4]),             // LR    12,4 (the socket)
        // CONNECT (7): GR7 the socket in its high half, GR8 127.0.0.1,
        // GR9 the family and the port; again on -2.
        (0x812, &[0x18, 0x7C]),             // LR    7,12
        (0x814, &[0x89, 0x70, 0x00, 0x10]), // SLL   7,16
        (0x818, &[0x41, 0x77, 0x00, 0x07]), // LA    7,7(7)
        (0x81C, &[0x58, 0x80, 0x0A, 0x04]), // L     8,X'A04'
        (0x820, &[0x58, 0x90, 0x0A, 0x08]), // L     9,X'A08'
        (0x824, &[0x1B, 0x11]),             // SR    1,1
        (0x826, &[0x45, 0xA0, 0x09, 0x00]), // BAL   10,X'900'
        (0x82A, &[0x12, 0x44]),             // LTR   4,4
        (0x82C, &[0x47, 0x40, 0x08, 0x12]), // BM    X'812'
        // SEND (10): GR8 the socket, the 4 bytes at X'B00'.
        (0x830, &[0x41, 0x70, 0x00, 0x0A]), // LA    7,10
        (0x834, &[0x18, 0x8C]),             // LR    8,12
        (0x836, &[0x41, 0x10, 0x00, 0x04]), // LA    1,4
        (0x83A, &[0x41, 0x50, 0x0B, 0x00]), // LA    5,X'B00'
        (0x83E, &[0x45, 0xA0, 0x09, 0x00]), // BAL   10,X'900'
        // RECV (11): GR9 4 bytes, to X'C00'; again on -2.
        (0x842, &[0x41, 0x70, 0x00, 0x0B]), // LA    7,11
        (0x846, &[0x18, 0x8C]),             // LR    8,12
        (0x848, &[0x41, 0x90, 0x00, 0x04]), // LA    9,4
        (0x84C, &[0x41, 0x60, 0x0C, 0x00]), // LA    6,X'C00'
        (0x850, &[0x1B, 0x11]),             // SR    1,1
        (0x852, &[0x45, 0xA0, 0x09, 0x00]), // BAL   10,X'900'
        (0x856, &[0x12, 0x44]),             // LTR   4,4
        (0x858, &[0x47, 0x40, 0x08, 0x42]), // BM    X'842'
        // Print what was received; a disabled wait.
        (0x85C, &[0x9C, 0x00, 0x00, 0x0E]), // SIO   X'00E'
        (0x860, &[0x9D, 0x00, 0x00, 0x0E]), // TIO   X'00E'
        (0x864, &[0x47, 0x70, 0x08, 0x60]), // BNZ   *-4
        (0x868, &[0x82, 0x00, 0x0A, 0x20]), // LPSW  X'A20'
        // The two executions of a call, as libc370's issuer has them:
        // the request with GR3 0 (base GR5), the result with GR3 1 (base
        // GR6), GR0 0 for each; the result in GR4.
        (0x900, &[0x1B, 0x00]),             // SR    0,0
        (0x902, &[0x1B, 0x33]),             // SR    3,3
        (0x904, &[0x75, 0x00, 0x50, 0x00]), // TCPIP 0,0(0,5)
        (0x908, &[0x1B, 0x00]),             // SR    0,0
        (0x90A, &[0x41, 0x30, 0x00, 0x01]), // LA    3,1
        (0x90E, &[0x75, 0x00, 0x60, 0x00]), // TCPIP 0,0(0,6)
        (0x912, &[0x07, 0xFA]),             // BR    10
    ];
    for (at, b) in code {
        put(&mut m, *at, b);
    }
    put(&mut m, 0xA00, &0x0002_0001u32.to_be_bytes());
    put(&mut m, 0xA04, &0x7F00_0001u32.to_be_bytes());
    put(
        &mut m,
        0xA08,
        &(0x0002_0000 | u32::from(port)).to_be_bytes(),
    );
    // Write and space 1 of X'C00', 4 bytes.
    put(
        &mut m,
        0xA10,
        &[0x09, 0x00, 0x0C, 0x00, 0x00, 0x00, 0x00, 0x04],
    );
    put(
        &mut m,
        0xA20,
        &[0x00, 0x02, 0x00, 0x00, 0x00, 0x00, 0x0A, 0xBC],
    );
    put(&mut m, 0xB00, b"PING");
    m
}

/// What the peer saw of each of the program's connections.
#[derive(Debug, PartialEq)]
enum Seen {
    /// "PING" came and "PONG" went back.
    Answered,
    /// The CPC closed the connection.
    Closed,
    /// Neither in time.
    TimedOut,
}

#[test]
fn ping_through_the_host() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let (tx, rx) = std::sync::mpsc::channel();
    // Three runs of the program: the peer answers each and waits until the
    // CPC closes the connection.
    let peer = std::thread::spawn(move || {
        for _ in 0..3 {
            let Ok((mut s, _)) = listener.accept() else {
                return;
            };
            s.set_read_timeout(Some(Duration::from_secs(20))).unwrap();
            let mut got = [0u8; 4];
            if s.read_exact(&mut got).is_err() || &got != b"PING" {
                let _ = tx.send(Seen::TimedOut);
                return;
            }
            s.write_all(&ferrite_media::ebcdic::encode("PONG")).unwrap();
            let _ = tx.send(Seen::Answered);
            let mut rest = Vec::new();
            let _ = tx.send(match s.read_to_end(&mut rest) {
                Ok(0) => Seen::Closed,
                _ => Seen::TimedOut,
            });
        }
    });
    let dir = directory("tcpip");
    let write = |name: &str, text: &str| std::fs::write(dir.join(name), text).unwrap();
    write(
        "cpc.toml",
        "name = \"TCPIP\"\nmodel = \"3033\"\nstorage = 1\nfacilities = [\"tcpip\"]\n\n\
         [tn3270]\nport = 0\n\n[tcpip]\nbind = \"127.0.0.1\"\n",
    );
    write(
        "emio.toml",
        "[device.\"00E\"]\nbackend = \"print-file\"\npath = \"prt.txt\"\n",
    );
    write(
        "iocds/A0.iocp",
        "         ID    MSG1='TCPIP TEST'\n\
         \x20        CHPID PATH=((00,0,0)),TYPE=BY\n\
         \x20        CNTLUNIT CUNUMBR=000,PATH=00,SHARED=N,UNIT=2821,              X\n\
         \x20              UNITADD=((0C,4))\n\
         \x20        IODEVICE ADDRESS=00C,UNIT=2540R,CUNUMBR=000\n\
         \x20        IODEVICE ADDRESS=00E,UNIT=1403,CUNUMBR=000\n",
    );
    write("profiles/load/default.toml", "ldipl = \"prog.txt\"\n");
    write("prog.txt", "prog.bin 0x0\n");
    std::fs::write(dir.join("prog.bin"), program(port)).unwrap();
    let child = Command::new(env!("CARGO_BIN_EXE_ferrite"))
        .args(["run", dir.to_str().unwrap(), "--plain"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut child = Run::new(child);
    let mut stdin = child.stdin.take().unwrap();
    let mut operator = |command: &str| writeln!(stdin, "{command}").unwrap();
    let next = || {
        rx.recv_timeout(Duration::from_secs(30))
            .unwrap_or(Seen::TimedOut)
    };
    // Each way of a system reset closes the program's socket: a load
    // (here list-directed), a system reset normal, a
    // system reset clear.
    let mut seen = Vec::new();
    for command in [
        None,
        Some("load"),
        None,
        Some("reset normal"),
        Some("load"),
        Some("reset clear"),
    ] {
        if let Some(command) = command {
            operator(command);
        }
        seen.push(next());
        if seen.last() == Some(&Seen::TimedOut) {
            break;
        }
    }
    operator("quit");
    let end = Instant::now() + Duration::from_secs(30);
    let out = child.output(end);
    let messages = String::from_utf8_lossy(&out.stderr);
    use Seen::*;
    assert_eq!(
        seen,
        [Answered, Closed, Answered, Closed, Answered, Closed],
        "{messages}"
    );
    assert!(
        messages.contains("disabled wait, PSW 0002000080000ABC"),
        "{messages}"
    );
    assert!(messages.contains("facility tcpip: IPv4 only"), "{messages}");
    let _ = peer.join();
    let printed = std::fs::read_to_string(dir.join("prt.txt")).unwrap();
    assert_eq!(printed, "PONG\nPONG\nPONG\n");
    let _ = std::fs::remove_dir_all(&dir);
}
