//! A 2703 BSC line end to end: a program loaded by list-directed IPL
//! runs two channel programs on the leased line 030, as BTAM's
//! point-to-point READ and WRITE do (GC27-6980-4 pp.
//! 114-117). First it receives: Set Mode, Enable, Prepare, Read ENQ,
//! Write ACK 0, Read a transparent block, Write ACK 1, Read EOT (unit
//! exception). Then it sends: Write ENQ, Read ACK 0, Write a block, Read
//! ACK 1, Write EOT. It checks the CSWs and what it read and enters a
//! disabled wait with X'AAA' if they are right, X'BAD' if not. The test
//! is the other end: a TCP connection that carries the line's characters
//! as they are.

mod common;

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use common::{Run, directory};
use ferrite_devices::ibm2703::bsc::ebcdic::*;

const CC: u8 = 0x40;
const SLI: u8 = 0x20;

fn program() -> Vec<u8> {
    let mut m = vec![0u8; 0x1000];
    let put = |m: &mut Vec<u8>, at: usize, b: &[u8]| m[at..at + b.len()].copy_from_slice(b);
    put(&mut m, 0, &[0, 0, 0, 0, 0, 0, 0x08, 0x00]);
    // The CAW: the first channel program at X'900'.
    put(&mut m, 72, &[0x00, 0x00, 0x09, 0x00]);
    let code: &[(usize, &[u8])] = &[
        (0x800, &[0x9C, 0x00, 0x00, 0x30]), // SIO   X'030'
        (0x804, &[0x9D, 0x00, 0x00, 0x30]), // TIO   X'030'
        (0x808, &[0x47, 0x20, 0x08, 0x04]), // BC    2,*-4 (working)
        // It ended at the last CCW's EOT: CE DE UE.
        (0x80C, &[0xD5, 0x02, 0x00, 0x41, 0x0A, 0x30]), // CLC 65(3),X'A30'
        (0x812, &[0x47, 0x70, 0x08, 0xF0]),             // BNE   BAD
        (0x816, &[0x95, 0x0D, 0x00, 0x44]),             // CLI   68,X'0D'
        (0x81A, &[0x47, 0x70, 0x08, 0xF0]),             // BNE   BAD
        (0x81E, &[0x95, ENQ, 0x0C, 0x00]),              // CLI   X'C00',ENQ
        (0x822, &[0x47, 0x70, 0x08, 0xF0]),             // BNE   BAD
        (0x826, &[0xD5, 0x05, 0x0C, 0x10, 0x0A, 0x40]), // CLC X'C10'(6),X'A40'
        (0x82C, &[0x47, 0x70, 0x08, 0xF0]),             // BNE   BAD
        (0x830, &[0x95, EOT, 0x0C, 0x60]),              // CLI   X'C60',EOT
        (0x834, &[0x47, 0x70, 0x08, 0xF0]),             // BNE   BAD
        // The second channel program, at X'980'.
        (0x838, &[0xD2, 0x03, 0x00, 0x48, 0x0A, 0x70]), // MVC 72(4),X'A70'
        (0x83E, &[0x9C, 0x00, 0x00, 0x30]),             // SIO   X'030'
        (0x842, &[0x9D, 0x00, 0x00, 0x30]),             // TIO   X'030'
        (0x846, &[0x47, 0x20, 0x08, 0x42]),             // BC    2,*-4
        (0x84A, &[0xD5, 0x02, 0x00, 0x41, 0x0A, 0x34]), // CLC 65(3),X'A34'
        (0x850, &[0x47, 0x70, 0x08, 0xF0]),             // BNE   BAD
        (0x854, &[0x95, 0x0C, 0x00, 0x44]),             // CLI   68,X'0C'
        (0x858, &[0x47, 0x70, 0x08, 0xF0]),             // BNE   BAD
        (0x85C, &[0xD5, 0x01, 0x0C, 0x80, 0x0A, 0x08]), // CLC X'C80'(2),ACK0
        (0x862, &[0x47, 0x70, 0x08, 0xF0]),             // BNE   BAD
        (0x866, &[0xD5, 0x01, 0x0C, 0x90, 0x0A, 0x0C]), // CLC X'C90'(2),ACK1
        (0x86C, &[0x47, 0x70, 0x08, 0xF0]),             // BNE   BAD
        (0x870, &[0x82, 0x00, 0x0A, 0x60]),             // LPSW  GOOD
        (0x8F0, &[0x82, 0x00, 0x0A, 0x68]),             // BAD   LPSW BAD
    ];
    for (at, b) in code {
        put(&mut m, *at, b);
    }
    let ccw = |cmd: u8, at: u16, flags: u8, count: u8| {
        let [a, b] = at.to_be_bytes();
        [cmd, 0, a, b, flags, 0, 0, count]
    };
    let block = [STX, 0xC8, 0xC5, 0xD3, 0xD3, 0xD6, ETX];
    let receive = [
        ccw(0x23, 0xA00, CC | SLI, 1),  // Set Mode
        ccw(0x27, 0, CC | SLI, 1),      // Enable
        ccw(0x06, 0, CC | SLI, 1),      // Prepare
        ccw(0x02, 0xC00, CC | SLI, 16), // Read ENQ
        ccw(0x01, 0xA08, CC, 2),        // Write ACK 0
        ccw(0x02, 0xC10, CC | SLI, 64), // Read the block
        ccw(0x01, 0xA0C, CC, 2),        // Write ACK 1
        ccw(0x02, 0xC60, SLI, 16),      // Read EOT
    ];
    let send = [
        ccw(0x01, 0xA10, CC, 1),                 // Write ENQ
        ccw(0x02, 0xC80, CC | SLI, 16),          // Read ACK 0
        ccw(0x01, 0xA18, CC, block.len() as u8), // Write the block
        ccw(0x02, 0xC90, CC | SLI, 16),          // Read ACK 1
        ccw(0x01, 0xA20, 0, 1),                  // Write EOT
    ];
    for (i, c) in receive.iter().enumerate() {
        put(&mut m, 0x900 + 8 * i, c);
    }
    for (i, c) in send.iter().enumerate() {
        put(&mut m, 0x980 + 8 * i, c);
    }
    put(&mut m, 0xA08, &[DLE, ACK0]);
    put(&mut m, 0xA0C, &[DLE, ACK1]);
    put(&mut m, 0xA10, &[ENQ]);
    put(&mut m, 0xA18, &block);
    put(&mut m, 0xA20, &[EOT]);
    put(&mut m, 0xA30, &[0x00, 0x09, 0x40]);
    put(&mut m, 0xA34, &[0x00, 0x09, 0xA8]);
    // The transparent block as stored: one DLE of DLE DLE, ETX alone.
    put(&mut m, 0xA40, &[DLE, STX, 0xC1, DLE, 0xC2, ETX]);
    put(
        &mut m,
        0xA60,
        &[0x00, 0x02, 0x00, 0x00, 0x00, 0x00, 0x0A, 0xAA],
    );
    put(
        &mut m,
        0xA68,
        &[0x00, 0x02, 0x00, 0x00, 0x00, 0x00, 0x0B, 0xAD],
    );
    put(&mut m, 0xA70, &[0x00, 0x00, 0x09, 0x80]);
    m
}

/// Reads from the connection until `want` has come, or it closes, or ten
/// seconds pass: what came.
fn expect(c: &mut TcpStream, want: &[u8]) -> Vec<u8> {
    c.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
    let mut got = Vec::new();
    let mut buf = [0u8; 256];
    while !got.ends_with(want) {
        match c.read(&mut buf) {
            Ok(0) | Err(_) => break,
            Ok(n) => got.extend_from_slice(&buf[..n]),
        }
    }
    got
}

#[test]
fn a_bsc_line_both_ways() {
    let port = TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let dir = directory("bsc");
    let write = |name: &str, text: &str| std::fs::write(dir.join(name), text).unwrap();
    write(
        "cpc.toml",
        "name = \"BSC\"\nmodel = \"3033\"\nstorage = 1\n\n[tn3270]\nport = 0\n\n\
         [device.\"030\"]\nterminal_control = \"bsc\"\nswitched = false\n",
    );
    write(
        "emio.toml",
        &format!("[device.\"030\"]\nbackend = \"bsc-line\"\nport = {port}\n"),
    );
    write(
        "iocds/A0.iocp",
        "         ID    MSG1='BSC TEST'\n\
         \x20        CHPID PATH=((00,0,0)),TYPE=BY\n\
         \x20        CNTLUNIT CUNUMBR=000,PATH=00,SHARED=N,UNIT=2821,              X\n\
         \x20              UNITADD=((0C,4))\n\
         \x20        IODEVICE ADDRESS=00C,UNIT=2540R,CUNUMBR=000\n\
         \x20        CNTLUNIT CUNUMBR=003,PATH=00,SHARED=N,UNIT=2703,              X\n\
         \x20              UNITADD=((30,4))\n\
         \x20        IODEVICE ADDRESS=030,UNIT=2703,CUNUMBR=003\n",
    );
    write("profiles/load/default.toml", "ldipl = \"prog.txt\"\n");
    write("prog.txt", "prog.bin 0x0\n");
    std::fs::write(dir.join("prog.bin"), program()).unwrap();
    let child = Command::new(env!("CARGO_BIN_EXE_ferrite"))
        .args(["run", dir.to_str().unwrap(), "--plain"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut child = Run::new(child);
    let mut stdin = child.stdin.take().unwrap();
    // The other end calls until the line takes it (a leased line takes it
    // at any time).
    let end = Instant::now() + Duration::from_secs(30);
    let mut line = loop {
        assert!(Instant::now() < end, "the line took no call");
        if let Ok(c) = TcpStream::connect(("127.0.0.1", port)) {
            break c;
        }
        std::thread::sleep(Duration::from_millis(50));
    };
    // It bids and sends a transparent block; the program receives.
    line.write_all(&[ENQ]).unwrap();
    let ack0 = expect(&mut line, &[DLE, ACK0]);
    line.write_all(&[DLE, STX, 0xC1, DLE, DLE, 0xC2, DLE, ETX])
        .unwrap();
    let ack1 = expect(&mut line, &[DLE, ACK1]);
    line.write_all(&[EOT]).unwrap();
    // Then the program bids and sends a block.
    let bid = expect(&mut line, &[ENQ]);
    line.write_all(&[DLE, ACK0]).unwrap();
    let text = expect(&mut line, &[ETX]);
    line.write_all(&[DLE, ACK1]).unwrap();
    let eot = expect(&mut line, &[EOT]);
    std::thread::sleep(Duration::from_millis(500));
    writeln!(stdin, "quit").unwrap();
    let end = Instant::now() + Duration::from_secs(30);
    let out = child.output(end);
    let messages = String::from_utf8_lossy(&out.stderr);
    assert_eq!(ack0, [DLE, ACK0], "{messages}");
    assert_eq!(ack1, [DLE, ACK1], "{messages}");
    assert_eq!(bid, [ENQ], "{messages}");
    assert_eq!(text, [STX, 0xC8, 0xC5, 0xD3, 0xD3, 0xD6, ETX], "{messages}");
    assert_eq!(eot, [EOT], "{messages}");
    assert!(
        messages.contains(&format!(
            "2703 BSC line 030 takes calls on 127.0.0.1:{port}"
        )),
        "{messages}"
    );
    assert!(
        messages.contains("disabled wait, PSW 0002000080000AAA"),
        "{messages}"
    );
    let _ = std::fs::remove_dir_all(&dir);
}
