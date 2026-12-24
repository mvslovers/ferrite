//! A 2703 line with a 2741 end to end: a program loaded by list-directed
//! IPL runs a channel program on the switched line 028, with IBM Terminal
//! Control Type I and the 2741 Break feature, as TCAM's Read Initial for
//! a 2741 begins one: Disable, Enable (the call), Prepare (the terminal's
//! circled D at power on), Inhibit (the line typed, ended by RETURN: new
//! line and circled C), Write (circled D, "OK" in upper case, new line,
//! circled C), Prepare (the terminal's circled D again), Disable. It
//! checks the CSW and the line read and enters a disabled wait with
//! X'AAA' if they are right, X'BAD' if not. The test is the terminal's
//! user, a telnet client of the 2741 in EBCD code.

mod common;

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use common::{Run, directory};
use ferrite_host::ibm2741::character;

/// The EBCD codes (GA24-3415-3 Fig. 10) by their six bits.
const L: u8 = 35;
const O: u8 = 38;
const G: u8 = 55;
const N: u8 = 37;
const K: u8 = 34;
const NL: u8 = 45;
const EOT: u8 = 15;
const EOA: u8 = 11;
const S: u8 = 0x80;

fn program() -> Vec<u8> {
    let mut m = vec![0u8; 0x1000];
    let put = |m: &mut Vec<u8>, at: usize, b: &[u8]| m[at..at + b.len()].copy_from_slice(b);
    put(&mut m, 0, &[0, 0, 0, 0, 0, 0, 0x08, 0x00]);
    put(&mut m, 72, &[0x00, 0x00, 0x09, 0x00]);
    let code: &[(usize, &[u8])] = &[
        (0x800, &[0x9C, 0x00, 0x00, 0x28]),             // SIO   X'028'
        (0x804, &[0x9D, 0x00, 0x00, 0x28]),             // TIO   X'028'
        (0x808, &[0x47, 0x20, 0x08, 0x04]),             // BC    2,*-4
        (0x80C, &[0xD5, 0x02, 0x00, 0x41, 0x0A, 0x20]), // CLC 65(3),X'A20'
        (0x812, &[0x47, 0x70, 0x08, 0x30]),             // BNE   BAD
        (0x816, &[0x95, 0x0C, 0x00, 0x44]),             // CLI   68,X'0C'
        (0x81A, &[0x47, 0x70, 0x08, 0x30]),             // BNE   BAD
        (0x81E, &[0xD5, 0x06, 0x0C, 0x00, 0x0A, 0x30]), // CLC X'C00'(7),X'A30'
        (0x824, &[0x47, 0x70, 0x08, 0x30]),             // BNE   BAD
        (0x828, &[0x82, 0x00, 0x0A, 0x40]),             // LPSW  GOOD
        (0x830, &[0x82, 0x00, 0x0A, 0x48]),             // BAD   LPSW BAD
    ];
    for (at, b) in code {
        put(&mut m, *at, b);
    }
    let ok = [
        character(EOA),
        character(O) | S,
        character(K) | S,
        character(NL),
        character(EOT),
    ];
    let ccws: [[u8; 8]; 7] = [
        // Disable, Enable, Prepare (command chained, SLI).
        [0x2F, 0, 0, 0, 0x60, 0, 0, 1],
        [0x27, 0, 0, 0, 0x60, 0, 0, 1],
        [0x06, 0, 0, 0, 0x60, 0, 0, 1],
        // Inhibit, 80 bytes to X'C00'.
        [0x0A, 0, 0x0C, 0x00, 0x60, 0, 0, 80],
        // Write OK.
        [0x01, 0, 0x0A, 0x00, 0x40, 0, 0, ok.len() as u8],
        // Prepare: the terminal's circled D; Disable: the line hangs up.
        [0x06, 0, 0, 0, 0x60, 0, 0, 1],
        [0x2F, 0, 0, 0, 0x20, 0, 0, 1],
    ];
    for (i, ccw) in ccws.iter().enumerate() {
        put(&mut m, 0x900 + 8 * i, ccw);
    }
    put(&mut m, 0xA00, &ok);
    put(&mut m, 0xA20, &[0x00, 0x09, 0x38]);
    let typed: Vec<u8> = [L, O, G, O, N, NL, EOT]
        .iter()
        .map(|&b| character(b))
        .collect();
    put(&mut m, 0xA30, &typed);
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
fn a_call_on_a_2741_line() {
    let port = TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let dir = directory("ibm2741");
    let write = |name: &str, text: &str| std::fs::write(dir.join(name), text).unwrap();
    write(
        "cpc.toml",
        "name = \"LINE2741\"\nmodel = \"3033\"\nstorage = 1\n\n[tn3270]\nport = 0\n\n\
         [control-unit.\"002\"]\nfeatures = [\"2741-break\"]\n\n\
         [device.\"028\"]\nterminal_control = \"ibm1\"\n",
    );
    write(
        "emio.toml",
        &format!("[device.\"028\"]\nbackend = \"telnet-line\"\nport = {port}\ncode = \"ebcd\"\n"),
    );
    write(
        "iocds/A0.iocp",
        "         ID    MSG1='2741 TEST'\n\
         \x20        CHPID PATH=((00,0,0)),TYPE=BY\n\
         \x20        CNTLUNIT CUNUMBR=000,PATH=00,SHARED=N,UNIT=2821,              X\n\
         \x20              UNITADD=((0C,4))\n\
         \x20        IODEVICE ADDRESS=00C,UNIT=2540R,CUNUMBR=000\n\
         \x20        CNTLUNIT CUNUMBR=002,PATH=00,SHARED=N,UNIT=2703,              X\n\
         \x20              UNITADD=((28,8))\n\
         \x20        IODEVICE ADDRESS=(028,1),UNIT=2703,CUNUMBR=002\n",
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
    // The terminal's user types a line: echoed as typed; then OK comes,
    // and the line hangs up.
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
    assert!(contains(&seen, b"logon\r\nOK\r\n"), "{text:?}");
    assert!(closed, "the line did not hang up");
    assert!(
        messages.contains(&format!(
            "2703 lines 028 take calls by telnet on 127.0.0.1:{port}"
        )),
        "{messages}"
    );
    assert!(
        messages.contains("disabled wait, PSW 0002000080000AAA"),
        "{messages}"
    );
    let _ = std::fs::remove_dir_all(&dir);
}
