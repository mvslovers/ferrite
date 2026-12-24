//! A 2703 TWX line end to end (D69): a program loaded by
//! list-directed IPL runs a channel program on the switched line 020 as
//! TCAM's Read Initial begins one: Disable, Enable (the call), then Write
//! "HELLO", Inhibit for the terminal's line, Write "OK", Disable (hang
//! up). It checks the CSW and the line it read and enters a disabled wait
//! with X'AAA' if they are right, X'BAD' if not. The test is the
//! terminal: a telnet client that calls until the line answers.

mod common;

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use common::{Run, directory};

/// A line in TWX code, the eighth bit one.
fn twx(text: &str) -> Vec<u8> {
    text.bytes()
        .map(|c| ferrite_devices::ibm2703::twx::from_ascii(c, true))
        .collect()
}

fn program() -> Vec<u8> {
    let mut m = vec![0u8; 0x1000];
    let put = |m: &mut Vec<u8>, at: usize, b: &[u8]| m[at..at + b.len()].copy_from_slice(b);
    put(&mut m, 0, &[0, 0, 0, 0, 0, 0, 0x08, 0x00]);
    // The CAW: the channel program at X'900'.
    put(&mut m, 72, &[0x00, 0x00, 0x09, 0x00]);
    let code: &[(usize, &[u8])] = &[
        (0x800, &[0x9C, 0x00, 0x00, 0x20]), // SIO   X'020'
        (0x804, &[0x9D, 0x00, 0x00, 0x20]), // TIO   X'020'
        (0x808, &[0x47, 0x20, 0x08, 0x04]), // BC    2,*-4 (working)
        // The program ended after its last CCW, with CE DE.
        (0x80C, &[0xD5, 0x02, 0x00, 0x41, 0x0A, 0x20]), // CLC 65(3),X'A20'
        (0x812, &[0x47, 0x70, 0x08, 0x30]),             // BNE   BAD
        (0x816, &[0x95, 0x0C, 0x00, 0x44]),             // CLI   68,X'0C'
        (0x81A, &[0x47, 0x70, 0x08, 0x30]),             // BNE   BAD
        // The line read: LOGON and X-OFF.
        (0x81E, &[0xD5, 0x05, 0x0C, 0x00, 0x0A, 0x30]), // CLC X'C00'(6),X'A30'
        (0x824, &[0x47, 0x70, 0x08, 0x30]),             // BNE   BAD
        (0x828, &[0x82, 0x00, 0x0A, 0x40]),             // LPSW  GOOD
        (0x830, &[0x82, 0x00, 0x0A, 0x48]),             // BAD   LPSW BAD
    ];
    for (at, b) in code {
        put(&mut m, *at, b);
    }
    let hello = twx("HELLO\r\n");
    let ok = twx("OK\r\n");
    let ccws: [[u8; 8]; 6] = [
        // Disable, Enable (command chained, SLI).
        [0x2F, 0, 0, 0, 0x60, 0, 0, 1],
        [0x27, 0, 0, 0, 0x60, 0, 0, 1],
        // Write HELLO.
        [0x01, 0, 0x0A, 0x00, 0x40, 0, 0, hello.len() as u8],
        // Inhibit, 80 bytes to X'C00'.
        [0x0A, 0, 0x0C, 0x00, 0x60, 0, 0, 80],
        // Write OK.
        [0x01, 0, 0x0A, 0x10, 0x40, 0, 0, ok.len() as u8],
        // Disable: the line hangs up.
        [0x2F, 0, 0, 0, 0x20, 0, 0, 1],
    ];
    for (i, ccw) in ccws.iter().enumerate() {
        put(&mut m, 0x900 + 8 * i, ccw);
    }
    put(&mut m, 0xA00, &hello);
    put(&mut m, 0xA10, &ok);
    put(&mut m, 0xA20, &[0x00, 0x09, 0x30]);
    put(&mut m, 0xA30, &twx("LOGON\x13"));
    put(
        &mut m,
        0xA40,
        &[0x00, 0x02, 0x00, 0x00, 0x00, 0x00, 0x0A, 0xAA],
    );
    put(
        &mut m,
        0xA48,
        &[0x00, 0x02, 0x00, 0x00, 0x00, 0x00, 0x0B, 0xAD],
    );
    m
}

/// Reads from the terminal's connection until `want` has come, or the
/// connection closes, or ten seconds pass: what came.
fn expect(c: &mut TcpStream, want: &[u8]) -> Vec<u8> {
    c.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
    let mut got = Vec::new();
    let mut buf = [0u8; 256];
    while !got.windows(want.len()).any(|w| w == want) {
        match c.read(&mut buf) {
            Ok(0) | Err(_) => break,
            Ok(n) => got.extend_from_slice(&buf[..n]),
        }
    }
    got
}

fn contains(haystack: &[u8], needle: &[u8]) -> bool {
    haystack.windows(needle.len()).any(|w| w == needle)
}

#[test]
fn a_call_on_a_twx_line() {
    let port = TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let dir = directory("twx");
    let write = |name: &str, text: &str| std::fs::write(dir.join(name), text).unwrap();
    write(
        "cpc.toml",
        "name = \"TWX\"\nmodel = \"3033\"\nstorage = 1\n\n[tn3270]\nport = 0\n\n\
         [device.\"020\"]\nterminal_control = \"twx\"\n",
    );
    write(
        "emio.toml",
        &format!(
            "[device.\"020\"]\nbackend = \"telnet-line\"\nport = {port}\n\n\
             [device.\"021\"]\nbackend = \"telnet-line\"\nport = {port}\n"
        ),
    );
    write(
        "iocds/A0.iocp",
        "         ID    MSG1='TWX TEST'\n\
         \x20        CHPID PATH=((00,0,0)),TYPE=BY\n\
         \x20        CNTLUNIT CUNUMBR=000,PATH=00,SHARED=N,UNIT=2821,              X\n\
         \x20              UNITADD=((0C,4))\n\
         \x20        IODEVICE ADDRESS=00C,UNIT=2540R,CUNUMBR=000\n\
         \x20        CNTLUNIT CUNUMBR=002,PATH=00,SHARED=N,UNIT=2703,              X\n\
         \x20              UNITADD=((20,8))\n\
         \x20        IODEVICE ADDRESS=(020,2),UNIT=2703,CUNUMBR=002\n",
    );
    // 021 is a line of the same set, without a program.
    let cpc = std::fs::read_to_string(dir.join("cpc.toml")).unwrap();
    write(
        "cpc.toml",
        &format!("{cpc}\n[device.\"021\"]\nterminal_control = \"twx\"\n"),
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
    // The terminal calls until a line answers: until then, busy.
    let end = Instant::now() + Duration::from_secs(30);
    let (mut call, first) = loop {
        assert!(Instant::now() < end, "no line answered");
        if let Ok(mut c) = TcpStream::connect(("127.0.0.1", port)) {
            let got = expect(&mut c, b"\xFF\xFB\x01");
            if !contains(&got, b"BUSY") && !got.is_empty() {
                break (c, got);
            }
        }
        std::thread::sleep(Duration::from_millis(50));
    };
    let mut seen = first;
    seen.extend(expect(&mut call, b"HELLO\r\n"));
    // Another call while this one is there: busy (021's Enable does not
    // wait).
    let mut other = TcpStream::connect(("127.0.0.1", port)).unwrap();
    let mut busy = Vec::new();
    let _ = other.read_to_end(&mut busy);
    // The terminal's line; the echo, OK, and the hang-up.
    call.write_all(b"logon\r\n").unwrap();
    seen.extend(expect(&mut call, b"OK\r\n"));
    let mut rest = Vec::new();
    call.set_read_timeout(Some(Duration::from_secs(10)))
        .unwrap();
    let closed = call.read_to_end(&mut rest).is_ok();
    // The program checks and enters its wait.
    std::thread::sleep(Duration::from_millis(500));
    writeln!(stdin, "quit").unwrap();
    let end = Instant::now() + Duration::from_secs(30);
    let out = child.output(end);
    let messages = String::from_utf8_lossy(&out.stderr);
    let text = String::from_utf8_lossy(&seen);
    assert!(contains(&seen, b"HELLO\r\nLOGON"), "{text:?}");
    assert!(contains(&seen, b"OK\r\n"), "{text:?}");
    assert_eq!(busy, ferrite_host::teletype::BUSY, "{messages}");
    assert!(closed, "the line did not hang up");
    assert!(
        messages.contains(&format!(
            "2703 lines 020, 021 take calls by telnet on 127.0.0.1:{port}"
        )),
        "{messages}"
    );
    assert!(
        messages.contains("disabled wait, PSW 0002000080000AAA"),
        "{messages}"
    );
    let _ = std::fs::remove_dir_all(&dir);
}
