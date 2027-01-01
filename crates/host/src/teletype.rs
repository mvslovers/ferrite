//! The terminals of 2703 start/stop lines over telnet (D69): a TWX
//! station, a Teletype Model 33 or 35, as a telnet client has it. The
//! lines of one port form a group; a connection is a call, answered by
//! the first line of the group that answers ([`Line::answers`]: a switched
//! line whose Enable waits), or refused, as a busy signal.
//!
//! The terminal, as the Teletype was (GC28-0645-4 App. C):
//!
//! - The keyboard has no lowercase: letters go to the line in uppercase.
//!   The eighth bit is set as the terminal's [`Parity`] says (TCAM's TTYC
//!   terminals send it one, GC30-2024-3 p. 597).
//! - The terminal prints what is typed (half duplex): the emulation
//!   echoes, and asks the client not to (telnet WILL ECHO, WILL SUPPRESS
//!   GO AHEAD: character at a time).
//! - The key that ends a line is the client's Enter, sent as the
//!   terminal's [`Eol`] says: X-OFF (the convention TCAM and BTAM both
//!   support), carriage return, or both.
//! - BREAK holds the line at space ([`Call::hold`], for
//!   [`BREAK`](ferrite_devices::ibm2703::BREAK) by the channel's time; D170
//!   Q2): the telnet commands BREAK and INTERRUPT PROCESS, and the
//!   terminal's break key if it has one.
//! - The answer-back drum: when the line sends WRU, the terminal's
//!   answer-back goes to the line, if it has one.
//! - The printer prints the printable characters, carriage return, line
//!   feed and the bell; the other control characters (X-ON and X-OFF of
//!   TCAM's monitor among them) do not print. A break from the line does
//!   nothing. The characters the terminal's `skip` names do not reach the
//!   printer at all (a program's idles).

use std::io::{self, Read, Write};
use std::net::{Shutdown, TcpListener, TcpStream};
use std::sync::Arc;
use std::thread;
use std::time::Duration;

use ferrite_devices::ibm2703::{Call, Line, twx};

use crate::listen::{self, Door};
use crate::telnet::{self, Event, Parser};

/// The character that ends a line on the client's Enter.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Eol {
    /// X-OFF.
    #[default]
    Xoff,
    /// Carriage return.
    Cr,
    /// Carriage return, then X-OFF.
    CrXoff,
}

/// The eighth bit of what the keyboard sends.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Parity {
    /// Always one (TCAM's TTYC).
    #[default]
    Mark,
    /// Always zero.
    Space,
    /// Even parity over the eight bits.
    Even,
    /// Odd parity over the eight bits.
    Odd,
}

/// A terminal of a line.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Terminal {
    /// What Enter sends.
    pub eol: Eol,
    /// The eighth bit.
    pub parity: Parity,
    /// The answer-back, in ASCII, sent when the line sends WRU.
    pub answerback: Option<String>,
    /// A key of the client that is the BREAK key, such as 0x03 (^C).
    pub break_key: Option<u8>,
    /// The line's characters, as the program writes them, that the
    /// printer is not given: a program's idles that a terminal would not
    /// print (TCAM's X'DF' on TK5).
    pub skip: Vec<u8>,
}

const CR: u8 = 0x0D;
const LF: u8 = 0x0A;
const NUL: u8 = 0x00;
const BEL: u8 = 0x07;
const ENQ: u8 = 0x05;
const DC3: u8 = 0x13;

impl Terminal {
    /// An ASCII character as the line has it, its eighth bit by the
    /// parity.
    fn code(&self, c: u8) -> u8 {
        let c = c & 0x7F;
        let odd = c.count_ones() % 2 == 1;
        let mark = match self.parity {
            Parity::Mark => true,
            Parity::Space => false,
            Parity::Even => odd,
            Parity::Odd => !odd,
        };
        twx::from_ascii(c, mark)
    }

    /// The characters of the answer-back, as the line has them.
    fn answer(&self) -> Vec<u8> {
        self.answerback
            .as_deref()
            .unwrap_or("")
            .bytes()
            .map(|c| self.code(c))
            .collect()
    }
}

/// What a keystroke of the client does.
#[derive(Debug, Default, PartialEq, Eq)]
struct Typed {
    /// Characters for the line.
    line: Vec<u8>,
    /// What the terminal prints, for the client.
    echo: Vec<u8>,
    /// BREAK was pressed.
    hold: bool,
}

/// The keyboard: the client's bytes to the line's characters.
#[derive(Debug, Default)]
struct Keyboard {
    /// The last byte was a carriage return: a line feed or null after it
    /// is the client's end of line too (RFC 854).
    after_cr: bool,
}

impl Keyboard {
    fn typed(&mut self, terminal: &Terminal, bytes: &[u8], t: &mut Typed) {
        for &b in bytes {
            let after_cr = std::mem::take(&mut self.after_cr);
            if after_cr && matches!(b, LF | NUL) {
                continue;
            }
            if Some(b) == terminal.break_key {
                t.hold = true;
                continue;
            }
            if b == CR || b == LF {
                self.after_cr = b == CR;
                if matches!(terminal.eol, Eol::Cr | Eol::CrXoff) {
                    t.line.push(terminal.code(CR));
                    t.echo.push(CR);
                }
                if matches!(terminal.eol, Eol::Xoff | Eol::CrXoff) {
                    t.line.push(terminal.code(DC3));
                }
                continue;
            }
            let c = b.to_ascii_uppercase();
            // The code takes the seven bits.
            t.line.push(terminal.code(c));
            if (0x20..0x7F).contains(&c) {
                t.echo.push(c);
            }
        }
    }
}

/// What the line sends, for the client: what the printer prints, and the
/// times WRU came.
fn printed(characters: &[u8], skip: &[u8]) -> (Vec<u8>, usize) {
    let mut out = Vec::new();
    let mut wru = 0;
    for &b in characters.iter().filter(|b| !skip.contains(b)) {
        match twx::to_ascii(b) {
            ENQ => wru += 1,
            c @ (0x20..=0x7E | CR | LF | BEL) => out.push(c),
            // X-ON, X-OFF and the other control characters do not print.
            _ => {}
        }
    }
    (out, wru)
}

/// The telnet options the terminal takes: it echoes, a character at a
/// time.
pub(crate) fn offers() -> Vec<u8> {
    [
        telnet::option(telnet::WILL, ECHO),
        telnet::option(telnet::WILL, SUPPRESS_GO_AHEAD),
        telnet::option(telnet::DO, SUPPRESS_GO_AHEAD),
    ]
    .concat()
}

/// Echo (RFC 857).
const ECHO: u8 = 1;
/// Suppress go ahead (RFC 858).
const SUPPRESS_GO_AHEAD: u8 = 3;

/// The answer to an option the client asks for: agreed for the ones
/// offered, refused for the others; nothing for a refusal.
pub(crate) fn answer(verb: u8, option: u8) -> Option<[u8; 3]> {
    let ours = matches!(option, ECHO | SUPPRESS_GO_AHEAD);
    match verb {
        telnet::DO if !ours => Some(telnet::option(telnet::WONT, option)),
        telnet::WILL if option != SUPPRESS_GO_AHEAD => Some(telnet::option(telnet::DONT, option)),
        _ => None,
    }
}

/// The terminal of a line: a Teletype on a TWX line, a 2741 on a line
/// with IBM Terminal Control Type I.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Station {
    /// A Teletype Model 33 or 35.
    Teletype(Terminal),
    /// An IBM 2741.
    Ibm2741(crate::ibm2741::Terminal),
}

/// The message for a caller no line answers.
pub const BUSY: &[u8] = b"\r\nBUSY: no line answers\r\n";

/// Serves the lines of a port: each connection is a call on the first
/// line that answers, with that line's terminal. `tell` gets the text when
/// the port can take none.
pub fn serve(
    listener: TcpListener,
    lines: Vec<(Arc<Line>, Station)>,
    tell: impl Fn(String) + Send + 'static,
) {
    let mut door = Door::new(listener, tell);
    thread::spawn(move || {
        loop {
            let (mut stream, _) = door.accept();
            let answered = lines
                .iter()
                .find_map(|(line, t)| line.call().map(|call| (call, t.clone())));
            let connected = match answered {
                Some((call, Station::Teletype(terminal))) => connect(stream, call, terminal),
                Some((call, Station::Ibm2741(terminal))) => {
                    crate::ibm2741::connect(stream, call, terminal, offers())
                }
                None => {
                    let _ = stream.write_all(BUSY);
                    Ok(())
                }
            };
            if let Err(e) = connected {
                door.failed(&e);
            }
        }
    });
}

/// A call's two threads: the keyboard to the line, the line to the
/// printer. An error is the host's, and the caller is hung up then.
fn connect(stream: TcpStream, call: Call, terminal: Terminal) -> io::Result<()> {
    let _ = stream.set_nodelay(true);
    let reader = match stream.try_clone() {
        Ok(reader) => reader,
        Err(e) => {
            call.end();
            return Err(e);
        }
    };
    let call = Arc::new(call);
    let terminal = Arc::new(terminal);
    let started = {
        let (call, terminal) = (Arc::clone(&call), Arc::clone(&terminal));
        // It ends the connection at the end of the call.
        listen::start("line printer", move || printer(stream, &call, &terminal))
    };
    let (typing, ending) = (Arc::clone(&call), call);
    let started = started.and_then(|()| {
        listen::start("line keyboard", move || {
            keyboard(reader, &typing, &terminal);
        })
    });
    // Without a thread the caller is hung up.
    if started.is_err() {
        ending.end();
    }
    started
}

fn keyboard(mut stream: TcpStream, call: &Call, terminal: &Terminal) {
    let mut parser = Parser::default();
    let mut keys = Keyboard::default();
    let mut buf = [0u8; 1024];
    loop {
        let n = match stream.read(&mut buf) {
            Ok(0) | Err(_) => break,
            Ok(n) => n,
        };
        let mut t = Typed::default();
        let mut replies = Vec::new();
        for event in parser.feed(&buf[..n]) {
            match event {
                Event::Data(bytes) => keys.typed(terminal, &bytes, &mut t),
                Event::Command(telnet::BREAK | telnet::IP) => t.hold = true,
                Event::Option(verb, option) => replies.extend(answer(verb, option)),
                _ => {}
            }
        }
        for r in replies {
            let _ = stream.write_all(&r);
        }
        if !t.echo.is_empty() && stream.write_all(&t.echo).is_err() {
            break;
        }
        call.receive(&t.line);
        if t.hold {
            call.hold();
        }
    }
    call.end();
}

fn printer(mut stream: TcpStream, call: &Call, terminal: &Terminal) {
    if stream.write_all(&offers()).is_err() {
        call.end();
        return;
    }
    loop {
        let sent = call.wait(Duration::from_secs(1));
        let (out, wru) = printed(&sent.characters, &terminal.skip);
        if !out.is_empty() && stream.write_all(&out).is_err() {
            call.end();
            break;
        }
        // The answer-back drum: to the line, and printed.
        if terminal.answerback.is_some() {
            for _ in 0..wru {
                let answer = terminal.answer();
                let _ = stream.write_all(&printed(&answer, &[]).0);
                call.receive(&answer);
            }
        }
        if sent.ended {
            break;
        }
    }
    let _ = stream.shutdown(Shutdown::Both);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn typed(terminal: &Terminal, bytes: &[u8]) -> Typed {
        let mut t = Typed::default();
        Keyboard::default().typed(terminal, bytes, &mut t);
        t
    }

    fn line(text: &str) -> Vec<u8> {
        text.bytes().map(|c| twx::from_ascii(c, true)).collect()
    }

    #[test]
    fn the_keyboard() {
        let t = Terminal::default();
        // Uppercase, the eighth bit one, echoed; Enter is X-OFF, not
        // printed. CR LF and CR NUL are one Enter; LF alone is one.
        for enter in [&b"\r\n"[..], b"\r\0", b"\r", b"\n"] {
            let k = typed(&t, &[&b"logon x"[..], enter].concat());
            assert_eq!(k.line, line("LOGON X\x13"), "{enter:?}");
            assert_eq!(k.echo, b"LOGON X");
            assert!(!k.hold);
        }
        // Two Enters are two lines.
        assert_eq!(typed(&t, b"\r\r").line, line("\x13\x13"));
        assert_eq!(typed(&t, b"\n\n").line, line("\x13\x13"));
        // Carriage return, or both; the carriage returns.
        let cr = Terminal {
            eol: Eol::Cr,
            ..Terminal::default()
        };
        let k = typed(&cr, b"a\r\n");
        assert_eq!((k.line, k.echo), (line("A\r"), b"A\r".to_vec()));
        let both = Terminal {
            eol: Eol::CrXoff,
            ..Terminal::default()
        };
        assert_eq!(typed(&both, b"a\r").line, line("A\r\x13"));
        // The eighth bit typed is not taken: the parity is the seven
        // bits'. Delete is not echoed.
        let even = Terminal {
            parity: Parity::Even,
            ..Terminal::default()
        };
        assert_eq!(typed(&even, &[0xC1]).line, [twx::from_ascii(b'A', false)]);
        assert_eq!(typed(&t, b"\x7F").echo, b"");
        // Control characters go to the line without an echo; the break
        // key holds the line.
        let k = typed(&t, b"\x18\x03");
        assert_eq!((k.line, k.echo, k.hold), (line("\x18\x03"), vec![], false));
        let brk = Terminal {
            break_key: Some(0x03),
            ..Terminal::default()
        };
        let k = typed(&brk, b"a\x03b");
        assert_eq!((k.line, k.hold), (line("AB"), true));
    }

    #[test]
    fn the_eighth_bit() {
        let parity = |p| Terminal {
            parity: p,
            ..Terminal::default()
        };
        // A (0x41) has two ones, C (0x43) three.
        for (p, a, c) in [
            (Parity::Mark, true, true),
            (Parity::Space, false, false),
            (Parity::Even, false, true),
            (Parity::Odd, true, false),
        ] {
            let t = parity(p);
            assert_eq!(t.code(b'A'), twx::from_ascii(b'A', a), "{p:?}");
            assert_eq!(t.code(b'C'), twx::from_ascii(b'C', c), "{p:?}");
        }
    }

    #[test]
    fn the_printer() {
        // TCAM's monitor and a line: X-ON and X-OFF do not print; WRU
        // is counted; either eighth bit.
        let mut chars = line("\x11\x13READY\r\n\x07\x05");
        chars.extend(line("\x7F\x00\x04"));
        chars.push(twx::from_ascii(b'X', false));
        let (out, wru) = printed(&chars, &[]);
        assert_eq!(out, b"READY\r\n\x07X");
        assert_eq!(wru, 1);
        // The answer-back as the line has it.
        let t = Terminal {
            answerback: Some("FE1".into()),
            parity: Parity::Space,
            ..Terminal::default()
        };
        assert_eq!(
            t.answer(),
            b"FE1"
                .iter()
                .map(|&c| twx::from_ascii(c, false))
                .collect::<Vec<_>>()
        );
        assert!(Terminal::default().answer().is_empty());
    }

    #[test]
    fn the_skipped_characters_do_not_print() {
        // TCAM's idles before its output on TK5: X'DF', in the TWX code a
        // '{' with the eighth bit.
        let chars = [[0xDF; 3].as_slice(), &line("READY\r\n")].concat();
        assert_eq!(printed(&chars, &[]).0, b"{{{READY\r\n");
        assert_eq!(printed(&chars, &[0xDF]).0, b"READY\r\n");
        // Only the byte as the program wrote it: X'DE', the same '{'
        // with the eighth bit zero, still prints.
        assert_eq!(twx::to_ascii(0xDE), b'{');
        assert_eq!(printed(&[0xDE, 0xDF], &[0xDF]).0, b"{");
    }

    #[test]
    fn telnet_options() {
        assert_eq!(offers(), [255, 251, 1, 255, 251, 3, 255, 253, 3].to_vec());
        assert_eq!(answer(telnet::DO, ECHO), None);
        assert_eq!(answer(telnet::DO, SUPPRESS_GO_AHEAD), None);
        assert_eq!(answer(telnet::DO, 24), Some([255, 252, 24]));
        assert_eq!(answer(telnet::WILL, SUPPRESS_GO_AHEAD), None);
        assert_eq!(answer(telnet::WILL, 24), Some([255, 254, 24]));
        assert_eq!(answer(telnet::WILL, ECHO), Some([255, 254, 1]));
        assert_eq!(answer(telnet::DONT, ECHO), None);
        assert_eq!(answer(telnet::WONT, 24), None);
    }

    /// The data of one command, as the channel would move it.
    struct Data {
        out: Vec<u8>,
        stored: Vec<u8>,
        count: usize,
    }

    impl ferrite_ccw::DataTransfer for Data {
        fn fetch(&mut self, buf: &mut [u8]) -> usize {
            let n = buf.len().min(self.out.len());
            buf[..n].copy_from_slice(&self.out[..n]);
            self.out.drain(..n);
            n
        }
        fn store(&mut self, data: &[u8]) -> usize {
            self.stored.extend_from_slice(data);
            data.len()
        }
        fn count(&self) -> Option<usize> {
            Some(self.count)
        }
    }

    use ferrite_ccw::{Device, unit};
    use ferrite_devices::ibm2703::{Ibm2703, Pace, TerminalControl};
    use std::time::Instant;

    const END: u8 = unit::CHANNEL_END | unit::DEVICE_END;

    /// The channel's time, by the host's clock as in the real-time mode, in
    /// TOD-clock units.
    fn now() -> u64 {
        static EPOCH: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
        let epoch = *EPOCH.get_or_init(Instant::now);
        (epoch.elapsed().as_micros() as u64) << 12
    }

    /// Runs a command on the line as the channel does, by [`now`], waiting
    /// up to five seconds for what it waits for: its status and what it
    /// stored.
    fn command(d: &mut Ibm2703, code: u8, out: &[u8], count: usize) -> (u8, Vec<u8>) {
        let mut data = Data {
            out: out.to_vec(),
            stored: Vec::new(),
            count,
        };
        let mut status = d.execute(code, &mut data);
        if status == 0 {
            assert!(d.waiting());
            let end = Instant::now() + Duration::from_secs(5);
            loop {
                d.timer(now());
                if !d.waiting() {
                    break;
                }
                assert!(Instant::now() < end, "command {code:02X} still waits");
                thread::sleep(Duration::from_millis(5));
            }
            status = d.execute(code, &mut data);
        }
        (status, data.stored)
    }

    /// Reads from the client until `want` has come, up to five seconds.
    fn expect(client: &mut TcpStream, want: &[u8]) -> Vec<u8> {
        client
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        let mut got = Vec::new();
        let mut buf = [0u8; 256];
        while !got.windows(want.len()).any(|w| w == want) {
            match client.read(&mut buf) {
                Ok(0) | Err(_) => break,
                Ok(n) => got.extend_from_slice(&buf[..n]),
            }
        }
        got
    }

    #[test]
    fn a_call_on_a_switched_line() {
        let signal: ferrite_devices::ibm2703::Signal = Arc::new(|| {});
        let l = Line::new(true, Pace::Host, signal);
        let mut d = Ibm2703::new(Arc::clone(&l), TerminalControl::Twx);
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let terminal = Terminal {
            answerback: Some("\r\nFE1\r\n\x11".into()),
            break_key: Some(0x02),
            skip: vec![0xDF],
            ..Terminal::default()
        };
        serve(
            listener,
            vec![(Arc::clone(&l), Station::Teletype(terminal))],
            |_| {},
        );
        // No Enable waits: busy.
        let mut early = TcpStream::connect(("127.0.0.1", port)).unwrap();
        let mut got = Vec::new();
        early.read_to_end(&mut got).unwrap();
        assert_eq!(got, BUSY);
        // Enable waits, the call is answered.
        let mut data = Data {
            out: Vec::new(),
            stored: Vec::new(),
            count: 1,
        };
        assert_eq!(d.execute(0x27, &mut data), 0);
        assert!(d.waiting());
        let mut client = TcpStream::connect(("127.0.0.1", port)).unwrap();
        let (status, _) = command(&mut d, 0x27, &[], 1);
        assert_eq!(status, END);
        // The options, then the echo of what is typed; the line has it
        // in uppercase, ended by X-OFF.
        assert!(expect(&mut client, &offers()).ends_with(&offers()));
        client.write_all(b"logon\r\n").unwrap();
        assert!(expect(&mut client, b"LOGON").ends_with(b"LOGON"));
        let (status, stored) = command(&mut d, 0x0A, &[], 80);
        assert_eq!(status, END);
        assert_eq!(stored, line("LOGON\x13"));
        // What the line sends is printed, but the idles `skip` names;
        // WRU brings the answer-back.
        let ready = [vec![0xDF; 3], line("\x11\x13READY\r\n\x05")].concat();
        assert_eq!(command(&mut d, 0x01, &ready, ready.len()).0, END);
        let shown = b"READY\r\n\r\nFE1\r\n";
        let got = expect(&mut client, shown);
        assert!(got.ends_with(shown) && !got.contains(&b'{'), "{got:?}");
        let (status, stored) = command(&mut d, 0x02, &[], 80);
        assert_eq!((status, stored), (END, line("\r\nFE1\r\n\x11")));
        // BREAK, by telnet and by the break key: the line is held at
        // space for BREAK by the channel's time, and each Write meanwhile
        // ends with unit check and intervention required (D170).
        for key in [&[telnet::IAC, telnet::BREAK][..], &[0x02]] {
            let pressed = Instant::now();
            client.write_all(key).unwrap();
            let end = pressed + Duration::from_secs(5);
            while command(&mut d, 0x01, b"A", 1).0 == END {
                assert!(Instant::now() < end, "no break");
                thread::sleep(Duration::from_millis(5));
            }
            let sense = ferrite_devices::ibm2703::sense::INTERVENTION_REQUIRED;
            assert_eq!(command(&mut d, 0x04, &[], 1), (END, vec![sense]));
            loop {
                let (status, _) = command(&mut d, 0x01, b"A", 1);
                if status == END {
                    break;
                }
                assert_eq!(status, END | unit::UNIT_CHECK);
                assert!(Instant::now() < end, "still held");
                thread::sleep(Duration::from_millis(5));
            }
            let held = Duration::from_micros(ferrite_devices::ibm2703::BREAK >> 12);
            assert!(pressed.elapsed() >= held);
        }
        // Options the terminal does not take are refused.
        client.write_all(&telnet::option(telnet::DO, 24)).unwrap();
        let wont = telnet::option(telnet::WONT, 24);
        assert!(expect(&mut client, &wont).ends_with(&wont));
        // Disable hangs up: the connection closes.
        assert_eq!(command(&mut d, 0x2F, &[], 1).0, END);
        let mut rest = Vec::new();
        assert!(client.read_to_end(&mut rest).is_ok(), "not closed");
        // The terminal hangs up: the next command has intervention
        // required.
        assert_eq!(d.execute(0x27, &mut data), 0);
        let mut client = TcpStream::connect(("127.0.0.1", port)).unwrap();
        assert_eq!(command(&mut d, 0x27, &[], 1).0, END);
        assert!(expect(&mut client, &offers()).ends_with(&offers()));
        client.shutdown(Shutdown::Both).unwrap();
        let end = Instant::now() + Duration::from_secs(5);
        while l.connected() {
            assert!(Instant::now() < end, "still connected");
            thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(command(&mut d, 0x01, b"A", 1).0, END | unit::UNIT_CHECK);
    }
}
