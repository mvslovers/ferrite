//! A console's 3270 terminal without I/O (D128 step 5, the HMC's window's
//! until D250): a 3278 or 3279 of models 2 to 5 behind a local 3274, as a TN3270 client shows it. It
//! takes the program's outbound records, gives the inbound records to send (the reads it is asked for,
//! the query replies, the operator's AID keys), and keeps what is drawn: the buffer with its field
//! attributes, extended colour and highlighting, the cursor, and the operator information area (OIA).
//!
//! The buffer is [`Screen`] with the extended layer, so the terminal and
//! the CPC's displays read the data stream with one implementation. The
//! terminal answers in field mode only ([DS] p. 3-11): it announces no
//! Reply Modes in its query replies, and takes a Set Reply Mode without
//! effect.
//!
//! Where the manuals leave a point open, the choice is Ferrite's and its
//! place says so.

use crate::ds3270::{
    Cell, Extended, Model, NONDISPLAY, OperationCheck, PROTECTED, Refusal, Screen, Start,
    WriteCommand, aid,
};

/// The graphics of code page 037 for the codes X'40' to X'FE' (the
/// controls below X'40' and X'FF' have none): what the terminal draws,
/// and the codes its keyboard types, beyond the ASCII of
/// `ferrite_media::ebcdic` (D128 Q4: the cent sign, the not sign, the
/// broken bar).
const CP037: [char; 191] = [
    ' ', '\u{a0}', '\u{e2}', '\u{e4}', '\u{e0}', '\u{e1}', '\u{e3}', '\u{e5}', '\u{e7}', '\u{f1}',
    '\u{a2}', '.', '<', '(', '+', '|', '&', '\u{e9}', '\u{ea}', '\u{eb}', '\u{e8}', '\u{ed}',
    '\u{ee}', '\u{ef}', '\u{ec}', '\u{df}', '!', '$', '*', ')', ';', '\u{ac}', '-', '/', '\u{c2}',
    '\u{c4}', '\u{c0}', '\u{c1}', '\u{c3}', '\u{c5}', '\u{c7}', '\u{d1}', '\u{a6}', ',', '%', '_',
    '>', '?', '\u{f8}', '\u{c9}', '\u{ca}', '\u{cb}', '\u{c8}', '\u{cd}', '\u{ce}', '\u{cf}',
    '\u{cc}', '`', ':', '#', '@', '\u{27}', '=', '"', '\u{d8}', 'a', 'b', 'c', 'd', 'e', 'f', 'g',
    'h', 'i', '\u{ab}', '\u{bb}', '\u{f0}', '\u{fd}', '\u{fe}', '\u{b1}', '\u{b0}', 'j', 'k', 'l',
    'm', 'n', 'o', 'p', 'q', 'r', '\u{aa}', '\u{ba}', '\u{e6}', '\u{b8}', '\u{c6}', '\u{a4}',
    '\u{b5}', '~', 's', 't', 'u', 'v', 'w', 'x', 'y', 'z', '\u{a1}', '\u{bf}', '\u{d0}', '\u{dd}',
    '\u{de}', '\u{ae}', '^', '\u{a3}', '\u{a5}', '\u{b7}', '\u{a9}', '\u{a7}', '\u{b6}', '\u{bc}',
    '\u{bd}', '\u{be}', '[', ']', '\u{af}', '\u{a8}', '\u{b4}', '\u{d7}', '{', 'A', 'B', 'C', 'D',
    'E', 'F', 'G', 'H', 'I', '\u{ad}', '\u{f4}', '\u{f6}', '\u{f2}', '\u{f3}', '\u{f5}', '}', 'J',
    'K', 'L', 'M', 'N', 'O', 'P', 'Q', 'R', '\u{b9}', '\u{fb}', '\u{fc}', '\u{f9}', '\u{fa}',
    '\u{ff}', '\u{5c}', '\u{f7}', 'S', 'T', 'U', 'V', 'W', 'X', 'Y', 'Z', '\u{b2}', '\u{d4}',
    '\u{d6}', '\u{d2}', '\u{d3}', '\u{d5}', '0', '1', '2', '3', '4', '5', '6', '7', '8', '9',
    '\u{b3}', '\u{db}', '\u{dc}', '\u{d9}', '\u{da}',
];

/// The graphic of an EBCDIC code, if it has one.
pub fn graphic(code: u8) -> Option<char> {
    code.checked_sub(0x40)
        .and_then(|i| CP037.get(usize::from(i)).copied())
}

/// The EBCDIC code of a graphic of code page 037.
pub fn code(c: char) -> Option<u8> {
    CP037.iter().position(|&g| g == c).map(|i| i as u8 + 0x40)
}

/// An input-inhibited condition and its symbol in the OIA ([CU] pp. B-3
/// to B-12).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Inhibit {
    /// System Lock: after an AID, until the program restores the
    /// keyboard.
    SystemLock,
    /// Go Elsewhere: input at a protected position or an attribute.
    GoElsewhere,
    /// More Than: an insert into a field without a null (Ferrite's
    /// choice: [CU] p. C-5 says only that the keyboard "becomes
    /// disabled").
    MoreThan,
    /// Minus Symbol: a character the code page does not have.
    MinusSymbol,
}

impl Inhibit {
    /// The manual's name of the symbol.
    pub fn name(self) -> &'static str {
        match self {
            Self::SystemLock => "System Lock",
            Self::GoElsewhere => "Go Elsewhere",
            Self::MoreThan => "More Than",
            Self::MinusSymbol => "Minus Symbol",
        }
    }

    /// The symbol in text, from the OIA's location 9 (Ferrite's choice:
    /// the operator's stick figure as `o`, the arrows as `<` and `>`).
    pub fn symbol(self) -> &'static str {
        match self {
            Self::SystemLock => "X SYSTEM",
            Self::GoElsewhere => "X <o>",
            Self::MoreThan => "X o>",
            Self::MinusSymbol => "X -S",
        }
    }
}

/// The operator information area: the row below the screen ([CU] p.
/// 2-18, Appendix B).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Oia {
    /// The input-inhibited condition shown, if any.
    pub inhibit: Option<Inhibit>,
    /// The keyboard is in insert mode.
    pub insert: bool,
}

impl Oia {
    /// The row in text, `columns` wide: the 3274's ready symbol (`4`) at
    /// location 1, the input-inhibited symbol from location 9, the insert
    /// symbol (`^`) at location 52 as on a display with the extended data
    /// stream ([CU] p. B-17).
    pub fn text(&self, columns: u16) -> String {
        let mut row = vec![b' '; usize::from(columns)];
        let mut put = |location: usize, s: &str| {
            for (i, b) in s.bytes().enumerate() {
                if let Some(c) = row.get_mut(location - 1 + i) {
                    *c = b;
                }
            }
        };
        put(1, "4");
        if let Some(i) = self.inhibit {
            put(9, i.symbol());
        }
        if self.insert {
            put(52, "^");
        }
        String::from_utf8(row).unwrap_or_default()
    }
}

/// A key of the terminal's keyboard ([CU] Appendix C). Attn is left out:
/// it does nothing on a local non-SNA 3274 ([CU] p. C-10).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Key {
    /// ENTER.
    Enter,
    /// A program function key, 1 to 24.
    Pf(u8),
    /// A program access key, 1 to 3.
    Pa(u8),
    /// CLEAR.
    Clear,
    /// SYS REQ: the AID X'F0' with the modified fields, as a TEST REQ
    /// on a local 3274 (Ferrite's choice).
    SysReq,
    /// RESET: ends an input-inhibited condition and insert mode.
    Reset,
    /// ERASE EOF.
    EraseEof,
    /// ERASE INPUT.
    EraseInput,
    /// Tab.
    Tab,
    /// Backtab.
    Backtab,
    /// Home.
    Home,
    /// New Line.
    Newline,
    /// Insert mode on or off.
    Insert,
    /// Delete.
    Delete,
    /// Backspace: the cursor one position left ([CU] p. C-3).
    Backspace,
    /// The cursor one row up.
    Up,
    /// The cursor one row down.
    Down,
    /// The cursor one position left.
    Left,
    /// The cursor one position right.
    Right,
    /// DUP.
    Dup,
    /// FIELD MARK.
    FieldMark,
    /// FIELD END, an emulator's key: the cursor after the last character
    /// of its field ([`crate::ds3270::Screen::field_end`]).
    FieldEnd,
    /// A character, as the operator types it.
    Char(char),
}

/// A colour of the 3279 ([CU] p. 2-10; [DS] p. 4-18), and black for the
/// background.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Color {
    /// The background without a colour of its own.
    Black,
    /// X'F1'.
    Blue,
    /// X'F2'.
    Red,
    /// X'F3'.
    Pink,
    /// X'F4'.
    Green,
    /// X'F5'.
    Turquoise,
    /// X'F6'.
    Yellow,
    /// X'F7', neutral: white on a display.
    White,
}

impl Color {
    /// The colour of an attribute value X'F1' to X'F7'.
    fn of(value: u8) -> Option<Self> {
        Some(match value {
            0xF1 => Self::Blue,
            0xF2 => Self::Red,
            0xF3 => Self::Pink,
            0xF4 => Self::Green,
            0xF5 => Self::Turquoise,
            0xF6 => Self::Yellow,
            0xF7 => Self::White,
            _ => return None,
        })
    }
}

/// The extended highlighting of a position ([DS] p. 4-18).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Highlight {
    /// None.
    Normal,
    /// Blink.
    Blink,
    /// Reverse video.
    Reverse,
    /// Underscore.
    Underscore,
}

/// A position as drawn.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Glyph {
    /// The character, a blank for a null, an attribute or a nondisplay
    /// field; DUP as `*` and FIELD MARK as `;`, as in mono case ([CU] p.
    /// 2-18).
    pub ch: char,
    /// The foreground colour.
    pub foreground: Color,
    /// The background colour.
    pub background: Color,
    /// The highlighting.
    pub highlight: Highlight,
    /// The field is intensified.
    pub intensified: bool,
}

/// What an outbound record asked of the terminal.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Outcome {
    /// Done; the inbound record to send, if it asked for one.
    Done(Option<Vec<u8>>),
    /// An operation check: the record was performed up to the error, and
    /// nothing is sent ([CU] p. 1-73).
    Check,
}

/// A console's 3270 terminal.
#[derive(Clone, Debug)]
pub struct Terminal {
    screen: Screen,
    /// The input-inhibited condition the operator caused.
    inhibit: Option<Inhibit>,
    insert: bool,
}

/// The query replies the terminal gives ([DS] chapter 6): Summary,
/// Usable Area, Color, Highlight, Implicit Partition.
const QCODES: [u8; 5] = [0x80, 0x81, 0x86, 0x87, 0xA6];

impl Terminal {
    /// A terminal of `model`: 24 by 80, the alternate size the model's.
    pub fn new(model: Model) -> Self {
        Self::with_alternate(model.alternate())
    }

    /// A terminal of 24 by 80 and the alternate size `size`, rows and
    /// columns, at least 24 by 80 (a larger one as by `-oversize`).
    pub fn with_alternate(size: (u16, u16)) -> Self {
        let size = (size.0.max(24), size.1.max(80));
        Self {
            screen: Screen::with_sizes((24, 80), size).with_extended(),
            inhibit: None,
            insert: false,
        }
    }

    /// The buffer.
    pub fn screen(&self) -> &Screen {
        &self.screen
    }

    /// The size drawn, rows and columns (the screen without the OIA).
    pub fn size(&self) -> (u16, u16) {
        self.screen.size()
    }

    /// The cursor, row and column.
    pub fn cursor(&self) -> (u16, u16) {
        let cols = self.size().1;
        (self.screen.cursor() / cols, self.screen.cursor() % cols)
    }

    /// The operator information area.
    pub fn oia(&self) -> Oia {
        let inhibit = match self.inhibit {
            Some(i) => Some(i),
            None if self.screen.keyboard_locked => Some(Inhibit::SystemLock),
            None => None,
        };
        Oia {
            inhibit,
            insert: self.insert,
        }
    }

    /// Whether the alarm sounded since the last call.
    pub fn take_alarm(&mut self) -> bool {
        std::mem::take(&mut self.screen.alarm)
    }

    // ------------------------------------------------------------------
    // The program's side
    // ------------------------------------------------------------------

    /// An outbound record, its command code first: Write, Erase/Write,
    /// Erase/Write Alternate, Erase All Unprotected, Read Buffer, Read
    /// Modified, Read Modified All and Write Structured Field, by their
    /// remote codes or the local ones ([CU] Fig. 1-5).
    pub fn outbound(&mut self, record: &[u8]) -> Outcome {
        let Some((&code, data)) = record.split_first() else {
            return Outcome::Done(None);
        };
        match code {
            0xF1 | 0x01 => self.write(WriteCommand::Write, data),
            0xF5 | 0x05 => self.write(WriteCommand::EraseWrite, data),
            0x7E | 0x0D => self.write(WriteCommand::EraseWriteAlternate, data),
            0x6F | 0x0F => {
                self.screen.erase_all_unprotected();
                Outcome::Done(None)
            }
            0xF2 | 0x02 => Outcome::Done(Some(self.screen.read_buffer(Start::Cursor))),
            0xF6 | 0x06 => Outcome::Done(Some(self.screen.read_modified())),
            0x6E | 0x0E => Outcome::Done(Some(self.read_modified_all())),
            0xF3 | 0x11 => self.structured_fields(data),
            _ => Outcome::Check,
        }
    }

    fn write(&mut self, command: WriteCommand, data: &[u8]) -> Outcome {
        match self.screen.write(command, Start::Cursor, data) {
            Ok(()) => Outcome::Done(None),
            Err(OperationCheck) => Outcome::Check,
        }
    }

    /// Read Modified All: as Read Modified, but the modified fields for
    /// every AID ([DS] p. 3-13).
    fn read_modified_all(&mut self) -> Vec<u8> {
        let key = self.screen.aid;
        if !aid::short(key) {
            return self.screen.read_modified();
        }
        self.screen.aid = aid::ENTER;
        let mut r = self.screen.read_modified();
        self.screen.aid = key;
        r[0] = key;
        r
    }

    /// The structured fields of a Write Structured Field ([DS] chapter 5):
    /// Read Partition (X'01': Query, Query List, and the reads of partition
    /// 0), Erase/Reset (X'03'), Set Reply Mode (X'09', taken without
    /// effect) and Outbound 3270DS (X'40', partition 0). The fields before
    /// an invalid one are performed.
    fn structured_fields(&mut self, mut stream: &[u8]) -> Outcome {
        let mut reply = None;
        while !stream.is_empty() {
            if stream.len() < 3 {
                return Outcome::Check;
            }
            let length = usize::from(u16::from_be_bytes([stream[0], stream[1]]));
            let length = if length == 0 { stream.len() } else { length };
            if length < 3 || length > stream.len() {
                return Outcome::Check;
            }
            let (sf, rest) = stream.split_at(length);
            stream = rest;
            match (sf[2], sf.get(3), sf.get(4)) {
                // Read Partition, Query and Query List ([DS] p. 5-48).
                (0x01, Some(0xFF), Some(0x02)) => reply = Some(self.query_replies(&QCODES)),
                (0x01, Some(0xFF), Some(0x03)) => {
                    let all = sf.get(5).is_some_and(|t| t & 0x80 != 0);
                    let asked: Vec<u8> = if all {
                        QCODES.to_vec()
                    } else {
                        sf.get(6..).unwrap_or(&[]).to_vec()
                    };
                    let mut codes = vec![0x80];
                    codes.extend(QCODES.iter().filter(|q| **q != 0x80 && asked.contains(q)));
                    reply = Some(self.query_replies(&codes));
                }
                // Read Partition, a read of partition 0.
                (0x01, Some(0x00), Some(&command)) => match self.outbound(&[command]) {
                    Outcome::Done(r @ Some(_)) => reply = r,
                    _ => return Outcome::Check,
                },
                // Erase/Reset: the default size, or the alternate.
                (0x03, Some(&flags), _) => {
                    let command = if flags & 0x80 != 0 {
                        WriteCommand::EraseWriteAlternate
                    } else {
                        WriteCommand::EraseWrite
                    };
                    let _ = self.screen.write(command, Start::Cursor, &[0x00]);
                }
                // Set Reply Mode: field mode is the only one.
                (0x09, Some(0x00), Some(_)) => {}
                // Outbound 3270DS: a write command of partition 0.
                (0x40, Some(0x00), Some(_)) => match self.outbound(&sf[4..]) {
                    Outcome::Done(r @ Some(_)) => reply = r,
                    Outcome::Done(None) => {}
                    Outcome::Check => return Outcome::Check,
                },
                _ => return Outcome::Check,
            }
        }
        Outcome::Done(reply)
    }

    /// The query replies of `codes` after the AID X'88' (Summary first):
    /// the size the terminal draws in Usable Area and Implicit Partition,
    /// as a dynamic client's size is read ([`crate::ds3270::reply_size`]).
    fn query_replies(&self, codes: &[u8]) -> Vec<u8> {
        let size = self.screen.alternate_size();
        let mut r = vec![aid::STRUCTURED_FIELD];
        let mut sf = |body: &[u8]| {
            r.extend_from_slice(&(body.len() as u16 + 2).to_be_bytes());
            r.extend_from_slice(body);
        };
        for &q in codes {
            match q {
                0x80 => {
                    let mut b = vec![0x81, 0x80];
                    b.extend_from_slice(&QCODES);
                    sf(&b);
                }
                0x81 => sf(&crate::ds3270::usable_area(size, false)[2..]),
                // Color: the default green, then the seven colours
                // ([DS] p. 6-29; [CU] p. 2-10, Note 1).
                0x86 => sf(&[
                    0x81, 0x86, 0x00, 0x08, 0x00, 0xF4, 0xF1, 0xF1, 0xF2, 0xF2, 0xF3, 0xF3, 0xF4,
                    0xF4, 0xF5, 0xF5, 0xF6, 0xF6, 0xF7, 0xF7,
                ]),
                // Highlight: the example of [DS] p. 6-57.
                0x87 => sf(&[
                    0x81, 0x87, 0x04, 0x00, 0xF0, 0xF1, 0xF1, 0xF2, 0xF2, 0xF4, 0xF4,
                ]),
                0xA6 => sf(&crate::ds3270::implicit_partition(size)[2..]),
                _ => {}
            }
        }
        r
    }

    // ------------------------------------------------------------------
    // The operator's side
    // ------------------------------------------------------------------

    /// A key; the inbound record to send for an AID key.
    pub fn key(&mut self, key: Key) -> Option<Vec<u8>> {
        match key {
            Key::Reset => {
                self.inhibit = None;
                self.insert = false;
                self.screen.keyboard_locked = false;
                return None;
            }
            Key::SysReq => return self.aid(aid::SYSREQ),
            _ if self.oia().inhibit.is_some() => return None,
            _ => {}
        }
        let refused = match key {
            Key::Enter => return self.aid(aid::ENTER),
            Key::Pf(n @ 1..=24) => return self.aid(aid::pf(n)),
            Key::Pa(1) => return self.aid(aid::PA1),
            Key::Pa(2) => return self.aid(aid::PA2),
            Key::Pa(3) => return self.aid(aid::PA3),
            Key::Pf(_) | Key::Pa(_) => Ok(()),
            Key::Clear => return self.aid(aid::CLEAR),
            Key::Reset | Key::SysReq => Ok(()),
            Key::EraseEof => self.screen.erase_eof(),
            Key::EraseInput => {
                self.screen.erase_input();
                Ok(())
            }
            Key::Tab => {
                self.screen.tab();
                Ok(())
            }
            Key::Backtab => {
                self.screen.backtab();
                Ok(())
            }
            Key::Home => {
                self.screen.home();
                Ok(())
            }
            Key::Newline => {
                self.screen.newline();
                Ok(())
            }
            Key::Insert => {
                self.insert = !self.insert;
                Ok(())
            }
            Key::Delete => self.screen.delete(),
            Key::Backspace | Key::Left => {
                self.screen.move_cursor(0, -1);
                Ok(())
            }
            Key::Right => {
                self.screen.move_cursor(0, 1);
                Ok(())
            }
            Key::Up => {
                self.screen.move_cursor(-1, 0);
                Ok(())
            }
            Key::Down => {
                self.screen.move_cursor(1, 0);
                Ok(())
            }
            Key::Dup => self.screen.dup(),
            Key::FieldMark => self.screen.key_char(0x1E, self.insert),
            Key::FieldEnd => {
                self.screen.field_end();
                Ok(())
            }
            Key::Char(c) => match code(c) {
                Some(b) => self.screen.key_char(b, self.insert),
                None => {
                    self.inhibit = Some(Inhibit::MinusSymbol);
                    return None;
                }
            },
        };
        if let Err(r) = refused {
            self.inhibit = Some(match r {
                Refusal::GoElsewhere => Inhibit::GoElsewhere,
                Refusal::MoreThan => Inhibit::MoreThan,
            });
        }
        None
    }

    /// An AID key: the keyboard locks (System Lock), insert mode ends,
    /// and the record goes inbound: the AID alone for CLEAR and the PA
    /// keys, else with the cursor and the modified fields ([DS] p. 3-12).
    fn aid(&mut self, key: u8) -> Option<Vec<u8>> {
        self.insert = false;
        self.inhibit = None;
        self.screen.keyboard_locked = false;
        self.screen.press(key);
        Some(self.screen.read_modified())
    }

    // ------------------------------------------------------------------
    // The view
    // ------------------------------------------------------------------

    /// The positions as drawn, row by row: the field's colour and
    /// highlighting, a character's own where it has them ([DS] p. 4-16);
    /// the base colours of [CU] Figure 2-6 (the four-colour setting)
    /// while no extended colour was written, else green, and white for an
    /// intensified field ([CU] p. 2-10, Note 1); green on an unformatted
    /// screen.
    pub fn glyphs(&self) -> Vec<Glyph> {
        let s = &self.screen;
        let n = s.size().0 * s.size().1;
        // The field attribute in effect at 0: the last one of the buffer.
        let mut field = (0..n)
            .rev()
            .find(|&a| matches!(s.cell(a), Cell::Attribute(_)));
        (0..n)
            .map(|address| {
                if let Cell::Attribute(_) = s.cell(address) {
                    field = Some(address);
                }
                self.glyph(address, field)
            })
            .collect()
    }

    /// The position at `address` in the field whose attribute is at
    /// `field`.
    fn glyph(&self, address: u16, field: Option<u16>) -> Glyph {
        let s = &self.screen;
        let (fa, fx) = match field.map(|f| (s.cell(f), f)) {
            Some((Cell::Attribute(v), f)) => (Some(v), s.extended(f)),
            _ => (None, Extended::default()),
        };
        let own = match s.cell(address) {
            Cell::Char(_) => s.extended(address),
            Cell::Attribute(_) => Extended::default(),
        };
        let pick = |c: u8, f: u8| if c != 0 { c } else { f };
        let intensified = fa.is_some_and(|v| v & NONDISPLAY == 0x08);
        let hidden = fa.is_some_and(|v| v & NONDISPLAY == NONDISPLAY);
        let base = match fa {
            None => Color::Green,
            Some(_) if s.extended_color() => {
                if intensified {
                    Color::White
                } else {
                    Color::Green
                }
            }
            Some(v) => match (v & PROTECTED != 0, intensified) {
                (false, false) => Color::Green,
                (false, true) => Color::Red,
                (true, false) => Color::Blue,
                (true, true) => Color::White,
            },
        };
        let foreground = Color::of(pick(own.foreground, fx.foreground)).unwrap_or(base);
        let background = Color::of(pick(own.background, fx.background)).unwrap_or(Color::Black);
        let highlight = match pick(own.highlight, fx.highlight) {
            0xF1 => Highlight::Blink,
            0xF2 => Highlight::Reverse,
            0xF4 => Highlight::Underscore,
            _ => Highlight::Normal,
        };
        let ch = match s.cell(address) {
            Cell::Char(_) if hidden => ' ',
            Cell::Char(0x1C) => '*',
            Cell::Char(0x1E) => ';',
            Cell::Char(c) => graphic(c).unwrap_or(' '),
            Cell::Attribute(_) => ' ',
        };
        Glyph {
            ch,
            foreground,
            background,
            highlight,
            intensified,
        }
    }

    /// The screen and the OIA in text, one line a row, trailing blanks
    /// kept off.
    pub fn text(&self) -> String {
        let cols = usize::from(self.size().1);
        let glyphs = self.glyphs();
        let mut out = String::new();
        for row in glyphs.chunks(cols) {
            let line: String = row.iter().map(|g| g.ch).collect();
            out += line.trim_end();
            out.push('\n');
        }
        out += self.oia().text(self.size().1).trim_end();
        out.push('\n');
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ds3270::{MDT, encode_address, reply_size};

    fn e(s: &str) -> Vec<u8> {
        s.chars().map(|c| code(c).unwrap()).collect()
    }

    fn sba(a: u16) -> Vec<u8> {
        let mut r = vec![0x11];
        r.extend(encode_address(a));
        r
    }

    fn done(o: Outcome) -> Option<Vec<u8>> {
        match o {
            Outcome::Done(r) => r,
            Outcome::Check => panic!("operation check"),
        }
    }

    /// A screen of a protected title, an input field at 80 (positions
    /// 81 to 89), a protected field at 90, and the cursor at 81.
    fn form() -> Terminal {
        let mut t = Terminal::new(Model::M2);
        let mut r = vec![0xF5, 0xC3];
        r.extend(sba(0));
        r.extend([0x1D, 0x60]);
        r.extend(e("TITLE"));
        r.extend(sba(80));
        r.extend([0x1D, 0x40]);
        r.extend(sba(90));
        r.extend([0x1D, 0x60]);
        r.extend(e("PROTECTED"));
        r.extend(sba(81));
        r.push(0x13);
        assert_eq!(done(t.outbound(&r)), None);
        t
    }

    fn typed(t: &mut Terminal, s: &str) {
        for c in s.chars() {
            assert_eq!(t.key(Key::Char(c)), None);
        }
    }

    fn row(t: &Terminal, r: usize) -> String {
        t.text().lines().nth(r).unwrap().to_string()
    }

    /// Row 1 of [`form`], the input field holding `s`.
    fn input(s: &str) -> String {
        format!(" {s:<9} PROTECTED")
    }

    /// The query replies give the size drawn, as the server reads a
    /// dynamic client's (D167): the Implicit Partition's alternate size.
    #[test]
    fn the_query_replies_give_the_size_drawn() {
        for (model, size) in [
            (Model::M2, (24, 80)),
            (Model::M4, (43, 80)),
            (Model::M5, (27, 132)),
        ] {
            let mut t = Terminal::new(model);
            let reply = done(t.outbound(&[0xF3, 0x00, 0x05, 0x01, 0xFF, 0x02])).unwrap();
            assert_eq!(reply_size(&reply), Some(size));
            // Summary first, listing every reply given ([DS] p. 6-81).
            assert_eq!(
                reply[..10],
                [0x88, 0x00, 0x09, 0x81, 0x80, 0x80, 0x81, 0x86, 0x87, 0xA6]
            );
        }
        let mut t = Terminal::with_alternate((40, 100));
        let reply = done(t.outbound(&[0xF3, 0x00, 0x05, 0x01, 0xFF, 0x02])).unwrap();
        assert_eq!(reply_size(&reply), Some((40, 100)));
        // Color: the default green first ([DS] p. 6-30); Highlight.
        let color = [0x00, 0x16, 0x81, 0x86, 0x00, 0x08, 0x00, 0xF4, 0xF1, 0xF1];
        assert!(reply.windows(10).any(|w| w == color));
        let highlight = [0x00, 0x0D, 0x81, 0x87, 0x04, 0x00, 0xF0, 0xF1, 0xF1];
        assert!(reply.windows(9).any(|w| w == highlight));
        // No Reply Modes (X'88' as a QCODE): field mode only.
        assert!(!reply.windows(2).any(|w| w == [0x81, 0x88]));
    }

    /// Query List: Summary always, then the replies asked for that the
    /// terminal has; all of them for the request type X'80'.
    #[test]
    fn query_list() {
        let mut t = Terminal::new(Model::M2);
        let reply =
            done(t.outbound(&[0xF3, 0x00, 0x08, 0x01, 0xFF, 0x03, 0x00, 0x87, 0x99])).unwrap();
        let codes: Vec<u8> = {
            let mut rest = &reply[1..];
            let mut v = Vec::new();
            while rest.len() >= 4 {
                let l = usize::from(u16::from_be_bytes([rest[0], rest[1]]));
                v.push(rest[3]);
                rest = &rest[l..];
            }
            v
        };
        assert_eq!(codes, [0x80, 0x87]);
        let all = done(t.outbound(&[0xF3, 0x00, 0x06, 0x01, 0xFF, 0x03, 0x80])).unwrap();
        let query = done(t.outbound(&[0xF3, 0x00, 0x05, 0x01, 0xFF, 0x02])).unwrap();
        assert_eq!(all, query);
    }

    /// Erase/Reset to the alternate size and Outbound 3270DS; Set Reply
    /// Mode taken without effect; an unknown structured field is an
    /// operation check.
    #[test]
    fn structured_fields() {
        let mut t = Terminal::new(Model::M4);
        assert_eq!(done(t.outbound(&[0xF3, 0x00, 0x04, 0x03, 0x80])), None);
        assert_eq!(t.size(), (43, 80));
        let mut ds = vec![0x00, 0x00, 0x40, 0x00, 0xF1, 0xC3];
        ds.extend(sba(37 * 80));
        ds.extend(e("FAR"));
        ds[1] = ds.len() as u8;
        let mut r = vec![0xF3];
        r.extend([0x00, 0x06, 0x09, 0x00, 0x02, 0x42]);
        r.extend(&ds);
        assert_eq!(done(t.outbound(&r)), None);
        assert_eq!(row(&t, 37), "FAR");
        assert_eq!(t.outbound(&[0xF3, 0x00, 0x04, 0x0F, 0x00]), Outcome::Check);
        assert_eq!(done(t.outbound(&[0xF3, 0x00, 0x04, 0x03, 0x00])), None);
        assert_eq!(t.size(), (24, 80));
    }

    /// The extended field attributes and the character attributes are
    /// drawn; a character's own override its field's ([DS] p. 4-16).
    #[test]
    fn colours_and_highlighting() {
        let mut t = Terminal::new(Model::M2);
        let mut r = vec![0xF5, 0xC3, 0x29, 0x03, 0xC0, 0x60, 0x42, 0xF2, 0x41, 0xF2];
        r.extend(e("AB"));
        r.extend([0x28, 0x42, 0xF6, 0x28, 0x41, 0xF4]);
        r.extend(e("C"));
        r.extend([0x28, 0x00, 0x00, 0x28, 0x45, 0xF1]);
        r.extend(e("D"));
        assert_eq!(done(t.outbound(&r)), None);
        let g = t.glyphs();
        assert_eq!(
            (g[1].ch, g[1].foreground, g[1].highlight),
            ('A', Color::Red, Highlight::Reverse)
        );
        assert_eq!(
            (g[3].ch, g[3].foreground, g[3].highlight),
            ('C', Color::Yellow, Highlight::Underscore)
        );
        assert_eq!(
            (g[4].foreground, g[4].background),
            (Color::Red, Color::Blue)
        );
        // The next write command starts without SA's attributes ([DS]
        // p. 4-11).
        assert_eq!(
            done(t.outbound(&[0xF1, 0xC2, 0x11, 0x40, 0x4A, 0xC5])),
            None
        );
        let g = t.glyphs();
        assert_eq!(
            (g[10].ch, g[10].background, g[10].foreground),
            ('E', Color::Black, Color::Red)
        );
        // The attribute position is a blank.
        assert_eq!(g[0].ch, ' ');
        // MF changes the colour and keeps the highlighting ([DS] p. 4-6).
        assert_eq!(
            done(t.outbound(&[0xF1, 0xC2, 0x11, 0x40, 0x40, 0x2C, 0x01, 0x42, 0xF5])),
            None
        );
        let g = t.glyphs();
        assert_eq!(
            (g[1].foreground, g[1].highlight),
            (Color::Turquoise, Highlight::Reverse)
        );
        // An SF sets the extended field attributes to their defaults
        // ([DS] p. 4-2); without an extended colour written since, the
        // base colour of a protected field (blue)... but X'42' was
        // written, so green ([CU] p. 2-10, Note 1).
        assert_eq!(
            done(t.outbound(&[0xF1, 0xC2, 0x11, 0x40, 0x40, 0x1D, 0x60])),
            None
        );
        assert_eq!(t.glyphs()[1].foreground, Color::Green);
    }

    /// The base colours of [CU] Figure 2-6 (four-colour setting) until an
    /// extended colour is written; Erase/Write with the WCC's reset bit
    /// and CLEAR enable them again ([CU] p. 2-10, Note 1).
    #[test]
    fn base_colours() {
        let mut t = Terminal::new(Model::M2);
        let mut r = vec![0xF5, 0xC3];
        for (a, attr) in [(0u16, 0x40u8), (10, 0xC8), (20, 0x60), (30, 0xE8)] {
            r.extend(sba(a));
            r.extend([0x1D, attr]);
            r.extend(e("X"));
        }
        assert_eq!(done(t.outbound(&r)), None);
        let colours = |t: &Terminal| {
            let g = t.glyphs();
            [
                g[1].foreground,
                g[11].foreground,
                g[21].foreground,
                g[31].foreground,
            ]
        };
        assert_eq!(
            colours(&t),
            [Color::Green, Color::Red, Color::Blue, Color::White]
        );
        assert_eq!(done(t.outbound(&[0xF1, 0xC2, 0x28, 0x42, 0x00])), None);
        assert_eq!(
            colours(&t),
            [Color::Green, Color::White, Color::Green, Color::White]
        );
        // Erase/Write without the reset bit keeps it suppressed; with it,
        // base colour again.
        r[1] = 0x83;
        assert_eq!(done(t.outbound(&r)), None);
        assert_eq!(colours(&t)[2], Color::Green);
        r[1] = 0xC3;
        assert_eq!(done(t.outbound(&r)), None);
        assert_eq!(colours(&t)[2], Color::Blue);
        assert_eq!(done(t.outbound(&[0xF1, 0xC2, 0x28, 0x42, 0x00])), None);
        assert!(t.key(Key::Clear).is_some());
        assert!(!t.screen().extended_color());
        // An unformatted screen is green ([CU] p. 2-9).
        let mut u = Terminal::new(Model::M2);
        assert_eq!(done(u.outbound(&[0xF5, 0xC3, 0xC1])), None);
        assert_eq!(u.glyphs()[0].foreground, Color::Green);
    }

    /// Typing into an input field sets its modified data tag, and ENTER
    /// sends the field ([DS] p. 3-12); the keyboard then shows System
    /// Lock until a write restores it ([CU] p. B-5).
    #[test]
    fn typing_and_enter() {
        let mut t = form();
        typed(&mut t, "abc");
        assert_eq!(t.cursor(), (1, 4));
        let mut want = vec![0x7D];
        want.extend(encode_address(84));
        want.extend(sba(81));
        want.extend(e("abc"));
        assert_eq!(t.key(Key::Enter), Some(want));
        assert_eq!(t.oia().inhibit, Some(Inhibit::SystemLock));
        assert_eq!(&t.oia().text(80)[..16], "4       X SYSTEM");
        // Locked: keys are ignored.
        assert_eq!(t.key(Key::Char('d')), None);
        assert_eq!(row(&t, 1), input("abc"));
        assert_eq!(done(t.outbound(&[0xF1, 0xC3])), None);
        assert_eq!(t.oia().inhibit, None);
        assert!(matches!(t.screen().cell(80), Cell::Attribute(v) if v & MDT == 0));
    }

    /// Input at a protected position or an attribute is refused (Go
    /// Elsewhere), and only RESET ends it ([CU] pp. B-11, C-6).
    #[test]
    fn go_elsewhere_until_reset() {
        let mut t = form();
        t.key(Key::Home);
        t.key(Key::Up);
        assert_eq!(t.key(Key::Char('x')), None);
        assert_eq!(t.oia().inhibit, Some(Inhibit::GoElsewhere));
        assert_eq!(t.key(Key::Enter), None);
        assert_eq!(t.key(Key::Tab), None);
        assert_eq!(t.cursor(), (0, 1));
        t.key(Key::Reset);
        assert_eq!(t.oia().inhibit, None);
        assert_eq!(t.key(Key::EraseEof), None);
        assert_eq!(t.oia().inhibit, Some(Inhibit::GoElsewhere));
        t.key(Key::Reset);
        // A character of no code page 037 graphic: Minus Symbol.
        t.key(Key::Home);
        t.key(Key::Char('\u{20ac}'));
        assert_eq!(t.oia().inhibit, Some(Inhibit::MinusSymbol));
        t.key(Key::Reset);
        // The cent sign is X'4A'.
        t.key(Key::Char('\u{a2}'));
        assert_eq!(t.screen().cell(81), Cell::Char(0x4A));
    }

    /// Insert mode moves the characters up to the field's first null one
    /// to the right, their attributes with them; a full field refuses
    /// (More Than); ENTER ends insert mode ([CU] pp. C-5, C-6; [DS] p.
    /// 4-15).
    #[test]
    fn insert_mode() {
        let mut t = form();
        let mut r = vec![0xF1, 0xC2];
        r.extend(sba(81));
        r.extend([0x28, 0x42, 0xF2]);
        r.extend(e("AC"));
        assert_eq!(done(t.outbound(&r)), None);
        t.key(Key::Home);
        t.key(Key::Right);
        t.key(Key::Insert);
        assert_eq!(&t.oia().text(80)[51..52], "^");
        typed(&mut t, "B");
        assert_eq!(row(&t, 1), input("ABC"));
        let g = t.glyphs();
        assert_eq!(
            [g[81].foreground, g[82].foreground, g[83].foreground],
            [Color::Red, Color::Green, Color::Red]
        );
        // Delete moves them back.
        t.key(Key::Left);
        t.key(Key::Delete);
        assert_eq!(row(&t, 1), input("AC"));
        let g = t.glyphs();
        assert_eq!(
            [g[81].foreground, g[82].foreground],
            [Color::Red, Color::Red]
        );
        typed(&mut t, "B");
        typed(&mut t, "123456");
        assert_eq!(row(&t, 1), input("AB123456C"));
        typed(&mut t, "7");
        assert_eq!(t.oia().inhibit, Some(Inhibit::MoreThan));
        t.key(Key::Reset);
        assert!(!t.oia().insert);
        t.key(Key::Insert);
        assert!(t.key(Key::Enter).is_some());
        assert!(!t.oia().insert);
    }

    /// Delete moves the rest of the field on the row left; ERASE EOF nulls
    /// to the field's end; ERASE INPUT nulls every input field, resets
    /// the tags and homes the cursor ([CU] pp. C-4 to C-6).
    #[test]
    fn delete_and_erase() {
        let mut t = form();
        typed(&mut t, "abcdef");
        t.key(Key::Home);
        t.key(Key::Right);
        t.key(Key::Delete);
        assert_eq!(row(&t, 1), input("acdef"));
        t.key(Key::Right);
        t.key(Key::Right);
        t.key(Key::EraseEof);
        assert_eq!(row(&t, 1), input("acd"));
        assert_eq!(t.cursor(), (1, 4));
        t.key(Key::EraseInput);
        assert_eq!(row(&t, 1), input(""));
        assert_eq!(t.cursor(), (1, 1));
        assert!(matches!(t.screen().cell(80), Cell::Attribute(v) if v & MDT == 0));
    }

    /// Tab, Backtab, Home and New Line ([CU] p. C-4); DUP and FIELD MARK
    /// are drawn as `*` and `;` ([CU] p. 2-18), DUP then tabs.
    #[test]
    fn field_keys() {
        let mut t = form();
        t.key(Key::Tab);
        assert_eq!(t.cursor(), (1, 1));
        typed(&mut t, "ab");
        t.key(Key::Backtab);
        assert_eq!(t.cursor(), (1, 1));
        t.key(Key::Backtab);
        assert_eq!(t.cursor(), (1, 1));
        t.key(Key::Down);
        t.key(Key::Newline);
        assert_eq!(t.cursor(), (1, 1));
        t.key(Key::Right);
        t.key(Key::FieldMark);
        t.key(Key::Dup);
        assert_eq!(row(&t, 1), input("a;*"));
        assert_eq!(t.cursor(), (1, 1));
        // The fields' first positions wrap past the end.
        t.key(Key::Up);
        t.key(Key::Up);
        assert_eq!(t.cursor(), (23, 1));
        t.key(Key::Tab);
        assert_eq!(t.cursor(), (1, 1));
        // Without fields: Tab to 0, New Line to the next row.
        let mut u = Terminal::new(Model::M2);
        u.key(Key::Right);
        u.key(Key::Tab);
        assert_eq!(u.cursor(), (0, 0));
        u.key(Key::Newline);
        assert_eq!(u.cursor(), (1, 0));
        typed(&mut u, "free");
        assert_eq!(row(&u, 1), "free");
    }

    /// FIELD END: after the field's last character that is not a blank,
    /// at its last position when that one holds one, at its first when
    /// it holds none; nothing in a protected field; on an unformatted
    /// screen, after the buffer's last character.
    #[test]
    fn field_end() {
        let mut t = form();
        t.key(Key::FieldEnd);
        assert_eq!(t.cursor(), (1, 1));
        t.key(Key::Right);
        t.key(Key::Right);
        t.key(Key::FieldEnd);
        assert_eq!(t.cursor(), (1, 1));
        typed(&mut t, "ab c ");
        t.key(Key::Home);
        t.key(Key::FieldEnd);
        assert_eq!(t.cursor(), (1, 5));
        t.key(Key::Home);
        typed(&mut t, "123456789");
        // On the next field's attribute: the cursor stays.
        assert_eq!(t.cursor(), (1, 10));
        t.key(Key::FieldEnd);
        assert_eq!(t.cursor(), (1, 10));
        t.key(Key::Home);
        t.key(Key::FieldEnd);
        assert_eq!(t.cursor(), (1, 9));
        t.key(Key::Up);
        t.key(Key::FieldEnd);
        assert_eq!(t.cursor(), (0, 9));
        let mut u = Terminal::new(Model::M2);
        typed(&mut u, "free");
        u.key(Key::Newline);
        typed(&mut u, "x");
        u.key(Key::Home);
        u.key(Key::FieldEnd);
        assert_eq!(u.cursor(), (1, 1));
        // From beyond the last character, back to after it.
        for _ in 0..4 {
            u.key(Key::Down);
        }
        assert_eq!(u.cursor(), (5, 1));
        u.key(Key::FieldEnd);
        assert_eq!(u.cursor(), (1, 1));
        // A buffer full to its last position.
        u.key(Key::Up);
        u.key(Key::Left);
        u.key(Key::Left);
        typed(&mut u, "z");
        u.key(Key::Home);
        u.key(Key::FieldEnd);
        assert_eq!(u.cursor(), (23, 79));
    }

    /// The last position of a field, then an autoskip field (protected and
    /// numeric): the cursor goes to the next input field ([CU] p. C-6).
    #[test]
    fn autoskip() {
        let mut t = Terminal::new(Model::M2);
        let mut r = vec![0xF5, 0xC3, 0x1D, 0x40];
        r.extend(e("  "));
        r.extend([0x1D, 0xF0, 0x1D, 0x40, 0x13]);
        assert_eq!(done(t.outbound(&r)), None);
        t.key(Key::Home);
        typed(&mut t, "ab");
        assert_eq!(t.cursor(), (0, 5));
        // A protected field that is not numeric stops the cursor at its
        // attribute.
        let mut f = form();
        typed(&mut f, "123456789");
        assert_eq!(f.cursor(), (1, 10));
    }

    /// The AID keys: CLEAR and the PA keys send the AID alone ([DS] p.
    /// 3-13); CLEAR nulls the buffer and returns to the default size.
    #[test]
    fn short_reads() {
        let mut t = Terminal::new(Model::M4);
        assert_eq!(done(t.outbound(&[0x7E, 0xC3, 0xC1])), None);
        assert_eq!(t.size(), (43, 80));
        assert_eq!(t.key(Key::Pa(1)), Some(vec![0x6C]));
        t.key(Key::Reset);
        assert_eq!(t.key(Key::Clear), Some(vec![0x6D]));
        assert_eq!(t.size(), (24, 80));
        assert_eq!(t.text().lines().next(), Some(""));
        // Read Modified All gives the fields for a PA key too.
        let mut f = form();
        typed(&mut f, "x");
        assert_eq!(f.key(Key::Pa(2)), Some(vec![0x6E]));
        let mut want = vec![0x6E];
        want.extend(encode_address(82));
        want.extend(sba(81));
        want.extend(e("x"));
        assert_eq!(done(f.outbound(&[0x6E])), Some(want));
        assert_eq!(done(f.outbound(&[0xF6])), Some(vec![0x6E]));
    }

    /// The program's reads and the local command codes.
    #[test]
    fn reads_and_local_codes() {
        let mut t = Terminal::new(Model::M2);
        assert_eq!(done(t.outbound(&[0x05, 0xC3, 0x1D, 0x60, 0xC1])), None);
        let rb = done(t.outbound(&[0x02])).unwrap();
        assert_eq!(rb[..6], [0x60, 0x40, 0x40, 0x1D, 0x60, 0xC1]);
        assert_eq!(done(t.outbound(&[0xF2])).unwrap(), rb);
        assert_eq!(done(t.outbound(&[0x0F])), None);
        assert_eq!(t.outbound(&[0x99]), Outcome::Check);
        // MF at a character, and an order cut short.
        assert_eq!(
            t.outbound(&[0xF1, 0xC3, 0x11, 0x40, 0x41, 0x2C, 0x00]),
            Outcome::Check
        );
        assert_eq!(t.outbound(&[0xF1, 0xC3, 0x11, 0x40]), Outcome::Check);
        // The alarm.
        assert_eq!(done(t.outbound(&[0x01, 0xC7])), None);
        assert!(t.take_alarm());
        assert!(!t.take_alarm());
    }

    /// The code page: every graphic there and back, the controls without
    /// one.
    #[test]
    fn code_page_037() {
        for b in 0x40..=0xFE {
            assert_eq!(code(graphic(b).unwrap()), Some(b));
        }
        assert_eq!(graphic(0x3F), None);
        assert_eq!(graphic(0xFF), None);
        assert_eq!(graphic(0x5F), Some('\u{ac}'));
        assert_eq!(graphic(0x6A), Some('\u{a6}'));
        assert_eq!(graphic(0xBA), Some('['));
        for c in ' '..='~' {
            assert_eq!(
                code(c),
                Some(ferrite_media::ebcdic::from_ascii(c as u8)),
                "{c}"
            );
        }
    }
}
