//! The IBM 2741 Communications Terminal on a 2703 line with IBM Terminal
//! Control Type I, for telnet clients (GA24-3415-3, A27-3002-0; BTAM
//! GC27-6980-4 pp. 96-99). The terminal is a Selectric typewriter on a
//! line: it sends and prints six-bit codes with an odd check bit, B A 8 4
//! 2 1 C, in one of three codes, each with a lower and an upper case
//! selected by the shift codes.
//!
//! - Power on (the telnet connection): the terminal is in lower case and
//!   in the transmit state, and sends circled D (GA24 p. 11).
//! - In the transmit state the keyboard is unlocked: a key sends its code,
//!   preceded by upper or lower case where the case changes, and prints
//!   (the emulation echoes); RETURN sends new line and circled C, ATTN
//!   circled C alone; then the keyboard locks (BTAM p. 98).
//! - Received: circled D begins the text, which prints; circled C ends it,
//!   and the terminal shifts to lower case, unlocks the keyboard and sends
//!   circled D (A27 p. 21, Fig. 37). New line returns the carrier;
//!   characters at the margin are not wrapped (BTAM p. 99).
//! - Receive Interrupt: ATTN while receiving holds the line at space
//!   ([`Call::hold`], for [`BREAK`](ferrite_devices::ibm2703::BREAK); D170
//!   Q2); Transmit Interrupt: the 2703's Break locks the
//!   keyboard; Print Inhibit: bypass stops printing, restore resumes it,
//!   keys typed meanwhile do not print either (GA24 p. 13).
//! - The client sees what the print element prints, in UTF-8 where it is
//!   not ASCII; it may type those characters, and ASCII aliases of the
//!   terminal's table.
//!
//! Model choice: keys typed while the keyboard is locked are kept, up to
//! one line, and sent when it unlocks; beyond that they are dropped and
//! the bell rings. ATTN is not kept.

use std::io::{self, Read, Write};
use std::net::{Shutdown, TcpStream};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use ferrite_devices::ibm2703::{Call, TYPE_AHEAD};

use crate::listen;
use crate::telnet::{self, Event, Parser};

/// The 2741's code (GA24-3415-3 Figs. 6, 8, 10).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Code {
    /// Correspondence, the standard Selectric's (MVS's 2741C).
    #[default]
    Correspondence,
    /// PTTC/BCD, the standard set (MVS's 2741P).
    Bcd,
    /// PTTC/EBCD (MVS's 2741P).
    Ebcd,
}

/// The print element of a correspondence 2741 (GA24 p. 12).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Element {
    /// Courier 72: the "1" key prints 1 and ±.
    #[default]
    Courier72,
    /// Manifold 72: the "1" key prints ] and [.
    Manifold72,
}

/// A 2741 of a line.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Terminal {
    /// The code.
    pub code: Code,
    /// The print element, for correspondence.
    pub element: Element,
    /// ATTN works while the terminal receives.
    pub receive_interrupt: bool,
    /// The 2703's Break locks the keyboard.
    pub transmit_interrupt: bool,
    /// Bypass stops printing.
    pub print_inhibit: bool,
    /// A key of the client that is ATTN, such as 0x03 (^C); telnet's
    /// BREAK and INTERRUPT PROCESS always are.
    pub break_key: Option<u8>,
    /// Characters the client may type for a character of the element:
    /// (typed, printed).
    pub aliases: Vec<(char, char)>,
}

impl Terminal {
    /// A 2741 of `code` with the special features TSO supports, Transmit
    /// Interrupt, Print Inhibit and Receive Interrupt: "All of these special
    /// features are recommended for use with TSO" (GC28-0645-4 p. 147), and
    /// TK5's TCAM sends a Break before each output (D171); and the default
    /// aliases.
    pub fn new(code: Code) -> Self {
        Self {
            code,
            element: Element::default(),
            receive_interrupt: true,
            transmit_interrupt: true,
            print_inhibit: true,
            break_key: None,
            aliases: default_aliases(code),
        }
    }
}

/// The aliases both the TSO guide and TCAM's tables agree on: | for ± in
/// correspondence and BCD, ^ for BCD's degree sign (TSO's not); and < for
/// ¢ and > for ° in correspondence, as TCAM's CR41 takes the cent and
/// degree keys on TK5 (D169).
pub fn default_aliases(code: Code) -> Vec<(char, char)> {
    match code {
        Code::Correspondence => vec![('|', '±'), ('<', '¢'), ('>', '°')],
        Code::Bcd => vec![('|', '±'), ('^', '°')],
        Code::Ebcd => Vec::new(),
    }
}

/// The function codes, by their six bits B A 8 4 2 1 (the same in every
/// code).
mod function {
    pub const SPACE: u8 = 0;
    pub const PUNCH_ON: u8 = 12;
    pub const READER_STOP: u8 = 13;
    pub const UPPER: u8 = 14;
    pub const EOT: u8 = 15;
    pub const EOA: u8 = 11;
    pub const BYPASS: u8 = 28;
    pub const LINE_FEED: u8 = 29;
    pub const EOB: u8 = 30;
    pub const PREFIX: u8 = 31;
    pub const RESTORE: u8 = 44;
    pub const NEW_LINE: u8 = 45;
    pub const BACKSPACE: u8 = 46;
    pub const IDLE: u8 = 47;
    pub const PUNCH_OFF: u8 = 60;
    pub const TAB: u8 = 61;
    pub const LOWER: u8 = 62;
    pub const DELETE: u8 = 63;
}

/// The character on the line of the six bits B A 8 4 2 1, with its odd
/// check bit C.
pub fn character(bits: u8) -> u8 {
    let c = (bits & 0x3F) << 1;
    c | u8::from(c.count_ones().is_multiple_of(2))
}

/// The graphics of a code, lower and upper case, by the six bits; empty
/// for a function code or a combination not assigned (GA24-3415-3 Figs.
/// 6, 8, 10; A27-3002-0 Figs. 11-13).
fn table(code: Code, element: Element) -> [(&'static str, &'static str); 64] {
    let mut t = [("", ""); 64];
    let rows: &[(u8, &str, &str)] = match code {
        Code::Correspondence => &[
            (2, "2", "@"),
            (3, "3", "#"),
            (4, "5", "%"),
            (5, "7", "&"),
            (6, "6", "¢"),
            (7, "8", "*"),
            (8, "4", "$"),
            (9, "0", ")"),
            (10, "z", "Z"),
            (11, "9", "("),
            (16, "t", "T"),
            (17, "x", "X"),
            (18, "n", "N"),
            (19, "u", "U"),
            (20, "e", "E"),
            (21, "d", "D"),
            (22, "k", "K"),
            (23, "c", "C"),
            (24, "l", "L"),
            (25, "h", "H"),
            (27, "b", "B"),
            (32, "!", "°"),
            (33, "m", "M"),
            (34, ".", "."),
            (35, "v", "V"),
            (36, "'", "\""),
            (37, "r", "R"),
            (38, "i", "I"),
            (39, "a", "A"),
            (40, "o", "O"),
            (41, "s", "S"),
            (43, "w", "W"),
            (48, "j", "J"),
            (49, "g", "G"),
            (50, "=", "+"),
            (51, "f", "F"),
            (52, "p", "P"),
            (53, ";", ":"),
            (54, "q", "Q"),
            (55, ",", ","),
            (56, "/", "?"),
            (57, "y", "Y"),
            (59, "-", "_"),
        ],
        Code::Bcd | Code::Ebcd => &[
            (1, "1", "="),
            (3, "3", ";"),
            (4, "4", ":"),
            (5, "5", "%"),
            (6, "6", "'"),
            (8, "8", "*"),
            (9, "9", "("),
            (10, "0", ")"),
            (16, "@", "¢"),
            (17, "/", "?"),
            (18, "s", "S"),
            (19, "t", "T"),
            (20, "u", "U"),
            (21, "v", "V"),
            (22, "w", "W"),
            (23, "x", "X"),
            (24, "y", "Y"),
            (25, "z", "Z"),
            (32, "-", "_"),
            (33, "j", "J"),
            (34, "k", "K"),
            (35, "l", "L"),
            (36, "m", "M"),
            (37, "n", "N"),
            (38, "o", "O"),
            (39, "p", "P"),
            (40, "q", "Q"),
            (41, "r", "R"),
            (43, "$", "!"),
            (48, "&", "+"),
            (49, "a", "A"),
            (50, "b", "B"),
            (51, "c", "C"),
            (52, "d", "D"),
            (53, "e", "E"),
            (54, "f", "F"),
            (55, "g", "G"),
            (56, "h", "H"),
            (57, "i", "I"),
        ],
    };
    for &(bits, lower, upper) in rows {
        t[usize::from(bits)] = (lower, upper);
    }
    // The rows where the two PTTC codes differ, and correspondence's "1"
    // key by its element.
    let more: &[(u8, &str, &str)] = match (code, element) {
        (Code::Correspondence, Element::Courier72) => &[(1, "1", "±")],
        (Code::Correspondence, Element::Manifold72) => &[(1, "]", "[")],
        (Code::Bcd, _) => &[
            (2, "2", "°"),
            (7, "7", "\""),
            (11, "#", "±"),
            (27, ",", ","),
            (59, ".", "."),
        ],
        (Code::Ebcd, _) => &[
            (2, "2", "<"),
            (7, "7", ">"),
            (11, "#", "\""),
            (27, ",", "|"),
            (59, ".", "¬"),
        ],
    };
    for &(bits, lower, upper) in more {
        t[usize::from(bits)] = (lower, upper);
    }
    t
}

/// Whether the print element of `code` prints `c`.
pub fn prints(code: Code, element: Element, c: char) -> bool {
    let mut buf = [0u8; 4];
    let c: &str = c.encode_utf8(&mut buf);
    table(code, element)
        .iter()
        .any(|&(lower, upper)| lower == c || upper == c)
}

/// A key of the client.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Key {
    Char(char),
    Return,
    Backspace,
    Tab,
    Attn,
}

/// What the terminal does: characters for the line, what it prints for
/// the client, a break held on the line.
#[derive(Debug, Default, PartialEq, Eq)]
struct Out {
    line: Vec<u8>,
    print: Vec<u8>,
    hold: bool,
}

const BEL: u8 = 0x07;

/// The keys kept while the keyboard is locked, without RETURN: with a shift
/// before each, circled D before them, and new line and circled C after
/// them they fit into what the line keeps, so that the end is not lost.
const HELD: usize = (TYPE_AHEAD - 3) / 2;

/// The 2741's state, between its keyboard and its printer.
#[derive(Debug)]
struct Session {
    terminal: Terminal,
    table: [(&'static str, &'static str); 64],
    /// The keyboard is unlocked.
    transmit: bool,
    /// Received text prints (after circled D).
    text: bool,
    /// The terminal's case.
    upper: bool,
    /// Bypass received: nothing prints.
    inhibited: bool,
    /// Keys typed while the keyboard was locked: [`HELD`] and RETURN
    /// at most.
    held: Vec<Key>,
}

impl Session {
    /// Power on: lower case, the transmit state, circled D sent.
    fn new(terminal: Terminal, out: &mut Out) -> Self {
        let table = table(terminal.code, terminal.element);
        out.line.push(character(function::EOA));
        Self {
            terminal,
            table,
            transmit: true,
            text: false,
            upper: false,
            inhibited: false,
            held: Vec::new(),
        }
    }

    /// The code and case of a typed character, if the element has it.
    fn code_of(&self, c: char) -> Option<(u8, bool)> {
        if c == ' ' {
            return Some((function::SPACE, self.upper));
        }
        let c = self
            .terminal
            .aliases
            .iter()
            .find(|(typed, _)| *typed == c)
            .map_or(c, |&(_, printed)| printed);
        let mut buf = [0u8; 4];
        let c: &str = c.encode_utf8(&mut buf);
        let mut found = None;
        for (bits, &(lower, upper)) in self.table.iter().enumerate() {
            let bits = bits as u8;
            // A character of both cases is typed in the present one.
            if lower == c && upper == c {
                return Some((bits, self.upper));
            }
            if lower == c {
                found = found.or(Some((bits, false)));
            } else if upper == c {
                found = found.or(Some((bits, true)));
            }
        }
        found
    }

    fn send(&mut self, bits: u8, upper: bool, out: &mut Out) {
        if upper != self.upper {
            let shift = if upper {
                function::UPPER
            } else {
                function::LOWER
            };
            out.line.push(character(shift));
            self.upper = upper;
        }
        out.line.push(character(bits));
    }

    /// A graphic printed, unless printing is inhibited.
    fn print(&self, text: &[u8], out: &mut Out) {
        if !self.inhibited {
            out.print.extend_from_slice(text);
        }
    }

    /// A key of the client.
    fn key(&mut self, key: Key, out: &mut Out) {
        if !self.transmit {
            match key {
                Key::Attn if self.terminal.receive_interrupt => out.hold = true,
                Key::Attn => out.print.push(BEL),
                // One line is kept, which the 2703's line can take whole.
                _ if self.held.contains(&Key::Return) => out.print.push(BEL),
                _ if key != Key::Return && self.held.len() >= HELD => out.print.push(BEL),
                _ => self.held.push(key),
            }
            return;
        }
        match key {
            Key::Char(c) => match self.code_of(c) {
                Some((bits, upper)) => {
                    self.send(bits, upper, out);
                    let (lower, upper_glyph) = self.table[usize::from(bits)];
                    if bits == function::SPACE {
                        out.print.push(b' ');
                    } else if upper {
                        self.print(upper_glyph.as_bytes(), out);
                    } else {
                        self.print(lower.as_bytes(), out);
                    }
                }
                None => out.print.push(BEL),
            },
            // The carrier moves also while printing is inhibited.
            Key::Backspace => {
                out.line.push(character(function::BACKSPACE));
                out.print.push(0x08);
            }
            Key::Tab => {
                out.line.push(character(function::TAB));
                out.print.push(b'\t');
            }
            Key::Return => {
                out.line.push(character(function::NEW_LINE));
                out.line.push(character(function::EOT));
                out.print.extend_from_slice(b"\r\n");
                self.lock();
            }
            Key::Attn => {
                out.line.push(character(function::EOT));
                self.lock();
            }
        }
    }

    /// The keyboard locks: the receive control state, lower case.
    fn lock(&mut self) {
        self.transmit = false;
        self.upper = false;
    }

    /// Characters from the line.
    fn received(&mut self, characters: &[u8], out: &mut Out) {
        for &b in characters {
            let bits = (b >> 1) & 0x3F;
            match bits {
                function::EOT => {
                    // The keyboard unlocks: lower case, circled D, then
                    // the keys kept meanwhile.
                    self.transmit = true;
                    self.text = false;
                    self.upper = false;
                    out.line.push(character(function::EOA));
                    for key in std::mem::take(&mut self.held) {
                        self.key(key, out);
                    }
                }
                function::EOA if !self.text => self.text = true,
                function::UPPER => self.upper = true,
                function::LOWER => self.upper = false,
                function::BYPASS if self.terminal.print_inhibit => self.inhibited = true,
                function::RESTORE => self.inhibited = false,
                _ if !self.text => {}
                // The carrier moves also while printing is inhibited.
                function::SPACE => out.print.push(b' '),
                function::NEW_LINE => out.print.extend_from_slice(b"\r\n"),
                function::LINE_FEED => out.print.push(b'\n'),
                function::TAB => out.print.push(b'\t'),
                function::BACKSPACE => out.print.push(0x08),
                function::PUNCH_ON
                | function::READER_STOP
                | function::EOB
                | function::PREFIX
                | function::IDLE
                | function::PUNCH_OFF
                | function::DELETE
                | function::BYPASS => {}
                _ => {
                    let (lower, upper) = self.table[usize::from(bits)];
                    let glyph = if self.upper { upper } else { lower };
                    self.print(glyph.as_bytes(), out);
                }
            }
        }
    }

    /// The 2703's Break: with Transmit Interrupt the keyboard locks
    /// (GA24 p. 13).
    fn broken(&mut self) {
        if self.terminal.transmit_interrupt && self.transmit {
            self.lock();
        }
    }
}

/// The client's bytes to keys: UTF-8; carriage return, line feed, or
/// carriage return with line feed or null, is RETURN (RFC 854).
#[derive(Debug, Default)]
struct Keys {
    after_cr: bool,
    partial: Vec<u8>,
}

impl Keys {
    fn keys(&mut self, bytes: &[u8], break_key: Option<u8>) -> Vec<Key> {
        let mut keys = Vec::new();
        for &b in bytes {
            if b >= 0x80 {
                self.partial.push(b);
                match std::str::from_utf8(&self.partial) {
                    Ok(s) => {
                        keys.extend(s.chars().map(Key::Char));
                        self.partial.clear();
                    }
                    Err(e) if e.error_len().is_some() => self.partial.clear(),
                    Err(_) => {}
                }
                self.after_cr = false;
                continue;
            }
            // A character not completed is dropped.
            self.partial.clear();
            let after_cr = std::mem::take(&mut self.after_cr);
            if after_cr && matches!(b, b'\n' | 0) {
                continue;
            }
            if Some(b) == break_key {
                keys.push(Key::Attn);
                continue;
            }
            match b {
                b'\r' | b'\n' => {
                    self.after_cr = b == b'\r';
                    keys.push(Key::Return);
                }
                0x08 | 0x7F => keys.push(Key::Backspace),
                b'\t' => keys.push(Key::Tab),
                0x20..=0x7E => keys.push(Key::Char(char::from(b))),
                _ => {}
            }
        }
        keys
    }
}

/// A call's two threads: the keyboard to the line, the line to the
/// printer; `offers` the telnet options sent first. An error is the host's,
/// and the caller is hung up then.
pub(crate) fn connect(
    stream: TcpStream,
    call: Call,
    terminal: Terminal,
    offers: Vec<u8>,
) -> io::Result<()> {
    let _ = stream.set_nodelay(true);
    let reader = match stream.try_clone() {
        Ok(reader) => reader,
        Err(e) => {
            call.end();
            return Err(e);
        }
    };
    let mut out = Out::default();
    let break_key = terminal.break_key;
    let session = Arc::new(Mutex::new(Session::new(terminal, &mut out)));
    let call = Arc::new(call);
    call.receive(&out.line);
    let started = {
        let (call, session) = (Arc::clone(&call), Arc::clone(&session));
        // It ends the connection at the end of the call.
        listen::start("line printer", move || {
            printer(stream, &call, &session, &offers);
        })
    };
    let (typing, ending) = (Arc::clone(&call), call);
    let started = started.and_then(|()| {
        listen::start("line keyboard", move || {
            keyboard(reader, &typing, &session, break_key);
        })
    });
    // Without a thread the caller is hung up.
    if started.is_err() {
        ending.end();
    }
    started
}

fn keyboard(mut stream: TcpStream, call: &Call, session: &Mutex<Session>, break_key: Option<u8>) {
    let mut parser = Parser::default();
    let mut keys = Keys::default();
    let mut buf = [0u8; 1024];
    loop {
        let n = match stream.read(&mut buf) {
            Ok(0) | Err(_) => break,
            Ok(n) => n,
        };
        let mut typed = Vec::new();
        let mut replies = Vec::new();
        for event in parser.feed(&buf[..n]) {
            match event {
                Event::Data(bytes) => typed.extend(keys.keys(&bytes, break_key)),
                Event::Command(telnet::BREAK | telnet::IP) => typed.push(Key::Attn),
                Event::Option(verb, option) => {
                    replies.extend(crate::teletype::answer(verb, option))
                }
                _ => {}
            }
        }
        for r in replies {
            let _ = stream.write_all(&r);
        }
        let mut out = Out::default();
        {
            let mut s = session.lock().unwrap();
            for key in typed {
                s.key(key, &mut out);
            }
        }
        if !out.print.is_empty() && stream.write_all(&out.print).is_err() {
            break;
        }
        call.receive(&out.line);
        if out.hold {
            call.hold();
        }
    }
    call.end();
}

fn printer(mut stream: TcpStream, call: &Call, session: &Mutex<Session>, offers: &[u8]) {
    if stream.write_all(offers).is_err() {
        call.end();
        return;
    }
    loop {
        let sent = call.wait(Duration::from_secs(1));
        let mut out = Out::default();
        {
            let mut s = session.lock().unwrap();
            if sent.breaks > 0 {
                s.broken();
            }
            s.received(&sent.characters, &mut out);
        }
        if !out.print.is_empty() && stream.write_all(&out.print).is_err() {
            call.end();
            break;
        }
        call.receive(&out.line);
        if sent.ended {
            break;
        }
    }
    let _ = stream.shutdown(Shutdown::Both);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn session(terminal: Terminal) -> (Session, Out) {
        let mut out = Out::default();
        let s = Session::new(terminal, &mut out);
        (s, out)
    }

    fn keys(s: &mut Session, typed: &str) -> Out {
        let mut out = Out::default();
        for key in Keys::default().keys(typed.as_bytes(), None) {
            s.key(key, &mut out);
        }
        out
    }

    fn received(s: &mut Session, bits: &[u8]) -> Out {
        let mut out = Out::default();
        let chars: Vec<u8> = bits.iter().map(|&b| character(b)).collect();
        s.received(&chars, &mut out);
        out
    }

    fn chars(bits: &[u8]) -> Vec<u8> {
        bits.iter().map(|&b| character(b)).collect()
    }

    use function::{EOA, EOT, LOWER as LC, NEW_LINE as NL, UPPER as UC};

    #[test]
    fn the_codes() {
        // Odd parity, as the charts print it.
        assert_eq!(character(39), 0x4F, "correspondence a");
        assert_eq!(character(EOT), 0x1F);
        assert_eq!(character(EOA), 0x16);
        assert_eq!(character(function::DELETE), 0x7F);
        assert_eq!(character(0), 0x01, "space");
        for bits in 0..64 {
            assert_eq!(character(bits).count_ones() % 2, 1);
            assert_eq!(character(bits) >> 1, bits);
        }
        // Every graphic of each code and element is typed back to its
        // own code; the functions and three combinations have none.
        for code in [Code::Correspondence, Code::Bcd, Code::Ebcd] {
            for element in [Element::Courier72, Element::Manifold72] {
                let t = table(code, element);
                let assigned = t.iter().filter(|(l, _)| !l.is_empty()).count();
                assert_eq!(assigned, 44, "{code:?}");
                for unassigned in [26, 42, 58] {
                    assert_eq!(t[unassigned], ("", ""));
                }
                let s = Session {
                    terminal: Terminal {
                        aliases: Vec::new(),
                        element,
                        ..Terminal::new(code)
                    },
                    ..session(Terminal::new(code)).0
                };
                let s = Session { table: t, ..s };
                for (bits, &(lower, upper)) in t.iter().enumerate() {
                    for (glyph, case) in [(lower, false), (upper, true)] {
                        let Some(c) = glyph.chars().next() else {
                            continue;
                        };
                        let (b, u) = s.code_of(c).unwrap();
                        assert_eq!(b, bits as u8, "{code:?} {glyph}");
                        if lower != upper {
                            assert_eq!(u, case, "{code:?} {glyph}");
                        }
                    }
                }
            }
        }
        // A few rows of the charts.
        let corr = table(Code::Correspondence, Element::Courier72);
        assert_eq!(corr[39], ("a", "A"));
        assert_eq!(corr[49], ("g", "G"));
        assert_eq!(corr[55], (",", ","));
        assert_eq!(corr[1], ("1", "±"));
        assert_eq!(
            table(Code::Correspondence, Element::Manifold72)[1],
            ("]", "[")
        );
        let ebcd = table(Code::Ebcd, Element::Courier72);
        assert_eq!(
            (ebcd[27], ebcd[59], ebcd[2]),
            ((",", "|"), (".", "¬"), ("2", "<"))
        );
        let bcd = table(Code::Bcd, Element::Courier72);
        assert_eq!(
            (bcd[11], bcd[2], bcd[7]),
            (("#", "±"), ("2", "°"), ("7", "\""))
        );
        assert_eq!((bcd[49], bcd[55]), (("a", "A"), ("g", "G")));
    }

    #[test]
    fn power_on_typing_and_return() {
        let (mut s, out) = session(Terminal::new(Code::Correspondence));
        assert_eq!(out.line, chars(&[EOA]));
        // Lower case first; a capital sends upper case; RETURN sends new
        // line and circled C, and the keyboard locks.
        let out = keys(&mut s, "Ab, c\r\n");
        assert_eq!(out.line, chars(&[UC, 39, LC, 27, 55, 0, 23, NL, EOT]));
        assert_eq!(out.print, b"Ab, c\r\n");
        assert!(!s.transmit);
        // The comma of both cases is typed in the present case.
        let (mut s, _) = session(Terminal::new(Code::Correspondence));
        assert_eq!(keys(&mut s, "A,").line, chars(&[UC, 39, 55]));
        // Not on the element: the bell; an alias.
        assert_eq!(keys(&mut s, "~").print, [BEL]);
        assert_eq!(keys(&mut s, "|").line, chars(&[1]));
        assert_eq!(keys(&mut s, "±1").line, chars(&[1, LC, 1]));
        // < and > are the cent and degree keys, upper case, and print
        // what the element prints (D169).
        let out = keys(&mut s, "<a>");
        assert_eq!(out.line, chars(&[UC, 6, LC, 39, UC, 32]));
        assert_eq!(out.print, "¢a°".as_bytes());
        // Backspace, tab; ATTN sends circled C alone.
        let out = keys(&mut s, "\x08\t");
        assert_eq!(out.line, chars(&[function::BACKSPACE, function::TAB]));
        assert_eq!(out.print, b"\x08\t");
        let mut out = Out::default();
        s.key(Key::Attn, &mut out);
        assert_eq!((out.line, s.transmit), (chars(&[EOT]), false));
    }

    #[test]
    fn printing_what_comes() {
        let (mut s, _) = session(Terminal::new(Code::Ebcd));
        keys(&mut s, "x\r");
        // Before circled D nothing prints; then the text, with its case;
        // circled C unlocks the keyboard and sends circled D.
        let out = received(
            &mut s,
            &[49, EOA, UC, 49, LC, 50, 0, 27, UC, 27, 59, NL, EOT],
        );
        assert_eq!(out.print, "Ab ,|¬\r\n".as_bytes());
        assert_eq!(out.line, chars(&[EOA]));
        assert!(s.transmit && !s.upper);
        // Line feed, tab, backspace; idle and the others print nothing.
        let (mut s, _) = session(Terminal::new(Code::Ebcd));
        keys(&mut s, "\r");
        let out = received(
            &mut s,
            &[
                EOA,
                function::LINE_FEED,
                function::TAB,
                function::BACKSPACE,
                function::IDLE,
                26,
            ],
        );
        assert_eq!(out.print, b"\n\t\x08");
        // Print Inhibit: bypass stops it, also for the keys, restore
        // resumes it; without the feature bypass does nothing.
        let (mut s, _) = session(Terminal::new(Code::Ebcd));
        keys(&mut s, "\r");
        let out = received(&mut s, &[EOA, function::BYPASS, 49, EOT]);
        assert_eq!(out.print, b"");
        assert_eq!(keys(&mut s, "pw").print, b"");
        keys(&mut s, "\r");
        let out = received(&mut s, &[EOA, function::RESTORE, 49]);
        assert_eq!(out.print, b"a");
        let (mut s, _) = session(Terminal {
            print_inhibit: false,
            ..Terminal::new(Code::Ebcd)
        });
        keys(&mut s, "\r");
        assert_eq!(received(&mut s, &[EOA, function::BYPASS, 49]).print, b"a");
    }

    #[test]
    fn the_locked_keyboard_keeps_a_line() {
        let (mut s, _) = session(Terminal::new(Code::Ebcd));
        keys(&mut s, "a\r");
        // Typed while locked: kept, one line; beyond, the bell.
        let out = keys(&mut s, "bc\rd");
        assert_eq!((out.line, out.print), (vec![], vec![BEL]));
        // Circled C: circled D, then the kept line, printed now.
        let out = received(&mut s, &[EOT]);
        assert_eq!(out.line, chars(&[EOA, 50, 51, NL, EOT]));
        assert_eq!(out.print, b"bc\r\n");
        assert!(!s.transmit);
        // ATTN while receiving: with Receive Interrupt the line is held,
        // else the bell; never kept.
        let mut out = Out::default();
        s.key(Key::Attn, &mut out);
        assert!(out.hold && s.held.is_empty());
        let (mut s, _) = session(Terminal {
            receive_interrupt: false,
            ..Terminal::new(Code::Ebcd)
        });
        keys(&mut s, "\r");
        let mut out = Out::default();
        s.key(Key::Attn, &mut out);
        assert_eq!((out.hold, out.print), (false, vec![BEL]));
        // Transmit Interrupt: the 2703's Break locks the keyboard.
        for feature in [false, true] {
            let (mut s, _) = session(Terminal {
                transmit_interrupt: feature,
                ..Terminal::new(Code::Ebcd)
            });
            s.broken();
            assert_eq!(s.transmit, !feature);
        }
    }

    /// Of a line typed while the keyboard is locked as much is kept as the
    /// 2703's line keeps with its end, also if the case changes at each key;
    /// the bell rings for the rest, and RETURN ends it.
    #[test]
    fn a_long_line_at_the_locked_keyboard() {
        let (mut s, _) = session(Terminal::new(Code::Ebcd));
        keys(&mut s, "\r");
        let line = "Bb".repeat(HELD / 2);
        assert_eq!(line.len(), HELD);
        let out = keys(&mut s, &format!("{line}bbb"));
        assert_eq!((out.line, out.print), (vec![], vec![BEL; 3]));
        let out = keys(&mut s, "\rb");
        assert_eq!((out.line, out.print), (vec![], vec![BEL]));
        let out = received(&mut s, &[EOT]);
        assert_eq!(out.print, [line.as_bytes(), b"\r\n"].concat());
        assert!(out.line.len() <= TYPE_AHEAD, "{}", out.line.len());
        assert!(out.line.ends_with(&chars(&[NL, EOT])));
        assert!(!s.transmit && s.held.is_empty());
    }

    #[test]
    fn attn_while_tcam_prints() {
        // TCAM's sequence on TK5 (D171): circled C after the line typed,
        // which unlocks the keyboard; a Break before its output, which
        // locks it again with Transmit Interrupt, the default; circled D
        // and the text. ATTN while the text prints is the Receive
        // Interrupt: the line is held (D170).
        let (mut s, _) = session(Terminal::new(Code::Ebcd));
        keys(&mut s, "\r");
        received(&mut s, &[EOT]);
        assert!(s.transmit);
        s.broken();
        assert!(!s.transmit);
        assert_eq!(received(&mut s, &[EOA, UC, 49]).print, b"A");
        let mut out = Out::default();
        s.key(Key::Attn, &mut out);
        assert!(out.hold);
        assert!(out.line.is_empty());
        // The output goes on printing while the keyboard is locked, and
        // the circled C after it unlocks the keyboard again: the terminal
        // sends circled D (GA24-3415-3 p. 11), so the default cannot leave
        // a session's keyboard locked.
        assert_eq!(received(&mut s, &[50]).print, b"B");
        assert!(!s.transmit);
        let out = received(&mut s, &[EOT]);
        assert!(s.transmit);
        assert_eq!(out.line, chars(&[EOA]));
        assert_eq!(keys(&mut s, "a").print, b"a");
        // Without the feature the keyboard stays unlocked, and ATTN sends
        // circled C.
        let (mut s, _) = session(Terminal {
            transmit_interrupt: false,
            ..Terminal::new(Code::Ebcd)
        });
        keys(&mut s, "\r");
        received(&mut s, &[EOT]);
        s.broken();
        received(&mut s, &[EOA, UC, 49]);
        let mut out = Out::default();
        s.key(Key::Attn, &mut out);
        assert!(!out.hold);
        assert_eq!(out.line, chars(&[EOT]));
    }

    #[test]
    fn the_clients_keys() {
        let mut k = Keys::default();
        let keys = k.keys("a\r\nb\r\0c\nd\r\x7F\x08\t\x03±".as_bytes(), Some(3));
        use Key::*;
        assert_eq!(
            keys,
            [
                Char('a'),
                Return,
                Char('b'),
                Return,
                Char('c'),
                Return,
                Char('d'),
                Return,
                Backspace,
                Backspace,
                Tab,
                Attn,
                Char('±')
            ]
        );
        // A character split between two reads; a bad sequence, and one
        // not completed, are dropped.
        let mut k = Keys::default();
        assert_eq!(k.keys(&[0xC2], None), []);
        assert_eq!(k.keys(&[0xB1, b'x'], None), [Char('±'), Char('x')]);
        assert_eq!(k.keys(&[0xFF, b'y'], None), [Char('y')]);
        assert_eq!(
            k.keys(&[0xC2, b'z', 0xC2, 0xB1], None),
            [Char('z'), Char('±')]
        );
        // Two line feeds are two lines.
        assert_eq!(k.keys(b"\n\n", None), [Return, Return]);
        // Other control characters do nothing.
        assert_eq!(k.keys(&[0x01, 0x1B], None), []);
    }

    #[test]
    fn what_an_element_prints() {
        assert!(prints(Code::Correspondence, Element::Courier72, '±'));
        assert!(!prints(Code::Correspondence, Element::Manifold72, '±'));
        assert!(prints(Code::Correspondence, Element::Manifold72, '['));
        assert!(prints(Code::Ebcd, Element::Courier72, '¬'));
        assert!(!prints(Code::Bcd, Element::Courier72, '¬'));
        assert!(!prints(Code::Ebcd, Element::Courier72, '~'));
    }

    #[test]
    fn the_terminal_after_lock_and_break() {
        // The terminal receives in lower case after RETURN; before
        // circled D nothing prints; a space prints also while printing is
        // inhibited.
        let (mut s, _) = session(Terminal::new(Code::Ebcd));
        keys(&mut s, "A\r");
        assert_eq!(received(&mut s, &[49, EOA, 49]).print, b"a");
        let out = received(&mut s, &[function::BYPASS, EOT]);
        assert_eq!(out.line, chars(&[EOA]));
        assert_eq!(keys(&mut s, "a b").print, b" ");
        keys(&mut s, "\r");
        assert_eq!(received(&mut s, &[function::RESTORE, 49]).print, b"");
        // A break while the terminal receives does nothing.
        let (mut s, _) = session(Terminal {
            transmit_interrupt: true,
            ..Terminal::new(Code::Ebcd)
        });
        keys(&mut s, "\r");
        received(&mut s, &[EOA, UC]);
        s.broken();
        assert_eq!(received(&mut s, &[49]).print, b"A");
        // The features of a new terminal, all three as TSO recommends
        // them (GC28-0645-4 p. 147, D171).
        let t = Terminal::new(Code::Bcd);
        assert!(t.receive_interrupt && t.transmit_interrupt && t.print_inhibit);
        assert_eq!(
            (t.code, t.element, t.break_key),
            (Code::Bcd, Element::Courier72, None)
        );
    }

    #[test]
    fn default_aliases_by_code() {
        assert_eq!(
            default_aliases(Code::Correspondence),
            [('|', '±'), ('<', '¢'), ('>', '°')]
        );
        assert_eq!(default_aliases(Code::Bcd), [('|', '±'), ('^', '°')]);
        assert!(default_aliases(Code::Ebcd).is_empty());
        let (mut s, _) = session(Terminal::new(Code::Bcd));
        assert_eq!(keys(&mut s, "^").line, chars(&[UC, 2]));
    }
}
