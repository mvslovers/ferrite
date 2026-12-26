//! The IBM 3287 printer on a local non-SNA 3274, B or D unit (GA23-0061-2,
//! "3274 Control Unit Description and Programmer's Guide", cited as [CU];
//! GA23-0059-4, "3270 Data Stream Programmer's Reference", chapter 8,
//! [DS]). The program writes the 3270 data stream into the printer's
//! buffer as into a display's ([`crate::ds3270`]); the Start Print bit of
//! the write control character prints the buffer, which keeps its contents
//! for later writes and reads.
//!
//! - Commands ([CU] Fig. 1-8, p. 1-14): those of a display on the same
//!   unit. Write, Erase/Write and Erase/Write Alternate end with channel
//!   end; device end follows when the printer has the data, or with Start
//!   Print when the printout is done ([CU] pp. 2-23, 3-7 to 3-9). Read
//!   Buffer and Read Modified read the buffer; a local non-SNA printer
//!   may be read ([DS] pp. 8-1, 8-3).
//! - A write with Start Print must be the last command of the chain: one
//!   with a command chained to it prints nothing and ends with device end
//!   and unit check, operation check ([CU] pp. 1-18, 1-74, 2-50, 3-10).
//! - A printer presents no attention ([CU] Fig. 3-6, p. 3-9) and has no
//!   program access keys without SCS ([CU] p. 2-29).
//! - The sense byte and Sense ID are those of the unit's displays ([CU]
//!   pp. 1-73, 1-74).
//!
//! The settings of the printer, its buffer sizes, maximum print line and
//! form length, are its hardware in `cpc.toml` (`[device."nnn"]`, D66).
//!
//! Model choices: no print time, also in virtual time (the 3287's own
//! manual, GA27-3153, is not at hand; in the real-time mode no device
//! takes its mechanical times, D38). Paper, cover and power are not
//! modelled: the printer is not ready only while its print file cannot be
//! written ([`Output::set_ready`]). A printout whose text the file
//! did not take has ended: it is kept, so it does not end with attention,
//! device end, unit check and intervention required, upon which a program
//! prints it again ([CU] Figure 3-6 and p. 3-11, procedure 6). Read Partition Query on a D unit is
//! not modelled for a printer: an invalid structured field.

use ferrite_ccw::{DataTransfer, Device, unit};

use crate::display::{
    COMMAND_REJECT, ControlUnit, INTERVENTION_REQUIRED, OPERATION_CHECK, Structured, WCC_88,
    fetch_all, structured_fields, transfer_time, write_check,
};
use crate::ds3270::{Cell, NONDISPLAY, OperationCheck, Screen, Start, WriteCommand};
use crate::printer::Output;

/// The WCC bit 4 (X'08'): start printer ([CU] Fig. 1-9, p. 1-18).
pub const START_PRINT: u8 = 0x08;

/// The settings of a 3287 ([CU] pp. 1-20, 2-20, 2-24, 2-51).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Settings {
    /// The buffer size: 960, 1920, 2560, 3440 or 3564 positions.
    pub buffer: u16,
    /// The maximum print line, print positions (at most 132).
    pub print_line: u16,
    /// The lines of a form, from one skip stop to the next (at most 99).
    pub form_lines: u16,
}

impl Default for Settings {
    /// A buffer of 1920, a line of 132, a form of 66 lines.
    fn default() -> Self {
        Self {
            buffer: 1920,
            print_line: 132,
            form_lines: 66,
        }
    }
}

/// The default and the alternate size, rows and columns, of a 3287 with
/// a buffer of `positions` ([CU] p. 1-20, the table for the 3287 models
/// 1 and 2; p. 2-51): 960 is 480 by default and 960 alternate; 1920,
/// 2560, 3440 and 3564 are 1920 by default and themselves alternate.
/// `None` for another size.
pub fn sizes(positions: u16) -> Option<((u16, u16), (u16, u16))> {
    let s1920 = (24, 80);
    match positions {
        960 => Some(((12, 40), (12, 80))),
        1920 => Some((s1920, s1920)),
        2560 => Some((s1920, (32, 80))),
        3440 => Some((s1920, (43, 80))),
        3564 => Some((s1920, (27, 132))),
        _ => None,
    }
}

/// The command before, in the chain, for where a write or read starts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Before {
    /// No command, or Select, EAU, No-op or Sense: at the cursor.
    Other,
    /// A read or a write: at the current buffer address.
    Transfer,
}

/// A 3287 at a port of a 3274.
#[derive(Debug)]
pub struct Ibm3287 {
    unit: ControlUnit,
    settings: Settings,
    buffer: Screen,
    sense: u8,
    before: Before,
    later: Option<(u64, u8)>,
    ready: bool,
    /// The printer became ready: to be presented as device end
    /// ([`Device::status`]).
    became_ready: bool,
    /// The printout not yet taken, as text.
    text: String,
    /// The line of the form the next line prints on, from 0.
    line: u16,
}

impl Ibm3287 {
    /// A printer on a control unit of the type `unit`, after power-on.
    pub fn new(unit: ControlUnit, settings: Settings) -> Self {
        let (default, alternate) = sizes(settings.buffer).unwrap_or(((24, 80), (24, 80)));
        Self {
            unit,
            settings,
            buffer: Screen::printer(default, alternate),
            sense: 0,
            before: Before::Other,
            later: None,
            ready: true,
            became_ready: false,
            text: String::new(),
            line: 0,
        }
    }

    /// The buffer.
    pub fn buffer(&self) -> &Screen {
        &self.buffer
    }

    /// After a write's data: device end when the printer has it, or the
    /// printout with Start Print, or the refusal of a chained one.
    fn after_write(&mut self, wcc: Option<u8>, bytes: usize, data: &dyn DataTransfer) -> u8 {
        let time = transfer_time(bytes);
        match wcc {
            Some(wcc) if wcc & START_PRINT != 0 => {
                if data.command_chained() {
                    self.sense = OPERATION_CHECK;
                    self.later = Some((time, unit::DEVICE_END | unit::UNIT_CHECK));
                } else {
                    self.print(wcc);
                    self.later = Some((time, unit::DEVICE_END));
                }
            }
            _ => self.later = Some((time, unit::DEVICE_END)),
        }
        unit::CHANNEL_END
    }

    /// Prints the buffer as the WCC's print format says.
    fn print(&mut self, wcc: u8) {
        let (rows, columns) = self.buffer.size();
        let cells: Vec<Cell> = (0..rows * columns).map(|a| self.buffer.cell(a)).collect();
        let lines = printout(&cells, wcc, self.settings.print_line);
        for line in lines {
            match line {
                Line::Text(parts) => {
                    let parts: Vec<String> = parts
                        .iter()
                        .map(|p| ferrite_media::ebcdic::decode(p).trim_end().to_string())
                        .collect();
                    // A carrier return prints over the line: a carriage
                    // return in the text.
                    self.text += parts.join("\r").trim_end_matches('\r');
                    self.text.push('\n');
                    self.line = (self.line + 1) % self.settings.form_lines.max(1);
                }
                Line::FormFeed => {
                    if self.line != 0 {
                        self.text.push('\x0C');
                    }
                    self.line = 0;
                }
            }
        }
    }
}

/// A line of a printout, or the form fed to the next form.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Line {
    /// The characters of a line (EBCDIC), then a new line; more than one
    /// part when a carrier return printed over the line.
    Text(Vec<Vec<u8>>),
    /// A form feed: the form skips to the first line of the next form.
    FormFeed,
}

/// The orders a printout acts on ([CU] pp. 2-22 to 2-24).
const FF: u8 = 0x0C;
const CR: u8 = 0x0D;
const NL: u8 = 0x15;
const EM: u8 = 0x19;
const DUP: u8 = 0x1C;
const FM: u8 = 0x1E;
const SPACE: u8 = 0x40;

/// The printout of a buffer by the print format of the WCC, bits 2-3
/// ([CU] pp. 1-18, 2-21 to 2-24, 2-49, 2-52; [DS] pp. 8-1 to 8-3).
///
/// - Unformatted (00): from address 0 to the end of the buffer or a valid
///   EM, `print_line` positions a line, a new line by itself at its end.
///   NL, EM and CR act in a print field; a final new line follows unless
///   EM is in the first print position. Model choices, the manuals being
///   silent: every position takes a print position (Fig. 2-12 counts the
///   lines so), a null or an attribute prints as a blank, as does a
///   character of a non-print field (as the manual says of NL, EM and CR
///   there, p. 2-22).
/// - Formatted (01, 10, 11): lines of 40, 64 or 80 positions from address
///   0. NL, EM and CR print as blanks. A line of nothing but nulls,
///   attributes and characters of non-print fields is not printed and
///   takes no line feed (pp. 2-23, 2-49).
/// - FF in the first print position of a line feeds the form, in any
///   field, and prints as a blank; elsewhere it is a blank (pp. 2-23,
///   2-24, 2-49). DUP prints as `;`, FM as `*` (p. 2-52).
pub fn printout(cells: &[Cell], wcc: u8, print_line: u16) -> Vec<Line> {
    let width = match (wcc >> 4) & 3 {
        1 => Some(40),
        2 => Some(64),
        3 => Some(80),
        _ => None,
    };
    // The field attribute of each position: from the last attribute of
    // the buffer, which governs address 0, if the buffer is formatted.
    let mut attribute = cells.iter().rev().find_map(|c| match c {
        Cell::Attribute(a) => Some(*a),
        Cell::Char(_) => None,
    });
    let mut out = Vec::new();
    let mut parts: Vec<Vec<u8>> = vec![Vec::new()];
    // The print position in the line, and whether the line has data.
    let mut position = 0usize;
    let mut data = false;
    let line_length = width.unwrap_or(usize::from(print_line.clamp(1, 132)));
    for (i, cell) in cells.iter().enumerate() {
        if let Some(w) = width
            && i > 0
            && i % w == 0
        {
            // Formatted: each slice of the buffer is a line.
            if data {
                out.push(Line::Text(std::mem::take(&mut parts)));
                parts.push(Vec::new());
            } else {
                parts = vec![Vec::new()];
            }
            position = 0;
            data = false;
        }
        let (code, print) = match *cell {
            Cell::Attribute(a) => {
                attribute = Some(a);
                (None, false)
            }
            Cell::Char(c) => (
                Some(c),
                attribute.is_none_or(|a| a & NONDISPLAY != NONDISPLAY),
            ),
        };
        let first = position == 0;
        let mut put = |byte: u8, counts: bool, parts: &mut Vec<Vec<u8>>| {
            parts.last_mut().unwrap().push(byte);
            data |= counts;
        };
        match code {
            Some(FF) if first => {
                out.push(Line::FormFeed);
                put(SPACE, print, &mut parts);
            }
            Some(NL) if width.is_none() && print => {
                out.push(Line::Text(std::mem::take(&mut parts)));
                parts.push(Vec::new());
                position = 0;
                data = false;
                continue;
            }
            Some(EM) if width.is_none() && print => {
                if !first || parts.len() > 1 {
                    out.push(Line::Text(parts));
                }
                return out;
            }
            Some(CR) if width.is_none() && print => {
                parts.push(Vec::new());
                position = 0;
                continue;
            }
            Some(0) | None => put(SPACE, false, &mut parts),
            Some(_) if !print => put(SPACE, false, &mut parts),
            Some(NL | EM | CR | FF) => put(SPACE, true, &mut parts),
            Some(DUP) => put(0x5E, true, &mut parts),
            Some(FM) => put(0x5C, true, &mut parts),
            Some(c) => put(c, true, &mut parts),
        }
        position += 1;
        if width.is_none() && position == line_length {
            // Unformatted: a new line by itself at the end of the line.
            out.push(Line::Text(std::mem::take(&mut parts)));
            parts.push(Vec::new());
            position = 0;
            data = false;
        }
    }
    let rest = parts.iter().any(|p| !p.is_empty());
    if (width.is_none() && rest) || (width.is_some() && data) {
        out.push(Line::Text(parts));
    }
    out
}

impl Device for Ibm3287 {
    fn execute(&mut self, command: u8, data: &mut dyn DataTransfer) -> u8 {
        const END: u8 = unit::CHANNEL_END | unit::DEVICE_END;
        // Sense keeps the sense byte for itself; No-op keeps it too
        // ([CU] p. 1-73).
        if !matches!(command, 0x04 | 0x03) {
            self.sense = 0;
        }
        // Not ready: intervention required for all but Sense, as a display
        // ([CU] Figure 3-4).
        if !self.ready && command != 0x04 {
            self.sense = INTERVENTION_REQUIRED;
            return unit::UNIT_CHECK;
        }
        let start = match self.before {
            Before::Other => Start::Cursor,
            Before::Transfer => Start::Current,
        };
        self.before = Before::Other;
        match command {
            0x01 | 0x05 | 0x0D => {
                let stream = fetch_all(data);
                let write = match command {
                    0x01 => WriteCommand::Write,
                    0x05 => WriteCommand::EraseWrite,
                    _ => WriteCommand::EraseWriteAlternate,
                };
                self.before = Before::Transfer;
                // A B unit checks the WCC X'88' ([CU] pp. 1-74, 1-77).
                if self.unit == ControlUnit::B && stream.first() == Some(&WCC_88) {
                    self.sense = OPERATION_CHECK;
                    return END | unit::UNIT_CHECK;
                }
                match self.buffer.write(write, start, &stream) {
                    Ok(()) => self.after_write(stream.first().copied(), stream.len(), data),
                    Err(OperationCheck) => {
                        self.sense = OPERATION_CHECK;
                        write_check(self.unit, stream.len(), &mut self.later)
                    }
                }
            }
            // Erase All Unprotected: immediate, device end later.
            0x0F => {
                self.buffer.erase_all_unprotected();
                self.later = Some((transfer_time(0), unit::DEVICE_END));
                unit::CHANNEL_END
            }
            0x02 | 0x06 => {
                let bytes = if command == 0x02 {
                    self.buffer.read_buffer(start)
                } else {
                    self.buffer.read_modified()
                };
                self.before = Before::Transfer;
                data.store(&bytes);
                END
            }
            0x03 => END,
            // Select (B unit), Select RM (D unit).
            0x0B => {
                self.later = Some((transfer_time(0), unit::DEVICE_END));
                unit::CHANNEL_END
            }
            0x04 => {
                data.store(&[self.sense]);
                self.sense = 0;
                END
            }
            // Write Structured Field on a D unit: its writes as above.
            0x11 if self.unit == ControlUnit::D => {
                let stream = fetch_all(data);
                let buffer = &mut self.buffer;
                let mut print = None;
                let result = structured_fields(&stream, false, &mut |sf| match sf {
                    Structured::Write(command, data) => {
                        if let Some(&wcc) = data.first()
                            && wcc & START_PRINT != 0
                        {
                            print = Some(wcc);
                        }
                        buffer.write(command, Start::Cursor, data).is_ok()
                    }
                    Structured::EraseAllUnprotected => {
                        buffer.erase_all_unprotected();
                        true
                    }
                    Structured::ReplyMode(..) => true,
                    // The 3287 here has no loadable symbol sets.
                    Structured::LoadSymbols(_) => false,
                });
                match result {
                    Ok(_) => self.after_write(print, stream.len(), data),
                    Err(OperationCheck) => {
                        self.sense = OPERATION_CHECK;
                        self.later = Some((
                            transfer_time(stream.len()),
                            unit::DEVICE_END | unit::UNIT_CHECK,
                        ));
                        unit::CHANNEL_END
                    }
                }
            }
            // Sense ID ([CU] pp. 1-73, 1-74): the unit's.
            0xE4 => {
                let model = match self.unit {
                    ControlUnit::B => 0x1B,
                    ControlUnit::D => 0x1D,
                };
                data.store(&[0xFF, 0x32, 0x74, model]);
                END
            }
            _ => {
                self.sense = COMMAND_REJECT;
                unit::UNIT_CHECK
            }
        }
    }

    fn deferred(&mut self) -> Option<(u64, u8)> {
        self.later.take()
    }

    /// Device end alone when the printer becomes ready; with unit check and
    /// intervention required if it is not ready again by then
    /// (as the 1403, GA24-3312-9 p. 38).
    fn status(&mut self) -> Option<u8> {
        if !std::mem::take(&mut self.became_ready) {
            return None;
        }
        if self.ready {
            return Some(unit::DEVICE_END);
        }
        self.sense = INTERVENTION_REQUIRED;
        Some(unit::DEVICE_END | unit::UNIT_CHECK)
    }

    fn chain_end(&mut self) {
        self.before = Before::Other;
    }

    /// A system reset: back to the default size ([CU] p. 1-20).
    fn reset(&mut self) {
        self.later = None;
        self.became_ready = false;
        self.before = Before::Other;
        self.buffer.default_size();
    }
}

impl Output for Ibm3287 {
    fn take_text(&mut self) -> String {
        std::mem::take(&mut self.text)
    }

    fn set_ready(&mut self, ready: bool) {
        self.became_ready |= ready && !self.ready;
        self.ready = ready;
        if ready {
            self.sense &= !INTERVENTION_REQUIRED;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ds3270::aid;
    use ferrite_ccw::{Ccw, Start as Started, start};
    use ferrite_media::ebcdic;
    use ferrite_mem::MainStorage;

    const CC: u8 = Ccw::CC;
    const SLI: u8 = Ccw::SLI;

    /// A buffer of characters, `attr` marking a field attribute.
    fn cells(parts: &[&[u8]], size: usize) -> Vec<Cell> {
        let mut v: Vec<Cell> = parts
            .iter()
            .flat_map(|p| p.iter().map(|&b| Cell::Char(b)))
            .collect();
        v.resize(size, Cell::Char(0));
        v
    }

    /// The lines of a printout as text: parts joined with `|`, a form
    /// feed as `<FF>`.
    fn lines(out: &[Line]) -> Vec<String> {
        out.iter()
            .map(|l| match l {
                Line::Text(parts) => parts
                    .iter()
                    .map(|p| ebcdic::decode(p).trim_end().to_string())
                    .collect::<Vec<_>>()
                    .join("|"),
                Line::FormFeed => "<FF>".into(),
            })
            .collect()
    }

    fn e(s: &str) -> Vec<u8> {
        ebcdic::encode(s)
    }

    #[test]
    fn unformatted_printout() {
        // NL and EM: two lines, no more.
        let b = cells(&[&e("HELLO"), &[NL], &e("WORLD"), &[EM]], 480);
        assert_eq!(lines(&printout(&b, 0x08, 132)), ["HELLO", "WORLD"]);
        // A line of 10 positions: a new line by itself at its end; NL right
        // after a full line gives a blank line too (pp. 2-22, 2-52).
        let b = cells(&[&e("ABCDEFGHIJKLMNOPQRSTUVWXY"), &[EM]], 480);
        assert_eq!(
            lines(&printout(&b, 0x08, 10)),
            ["ABCDEFGHIJ", "KLMNOPQRST", "UVWXY"]
        );
        let b = cells(&[&e("ABCDEFGHIJ"), &[NL], &e("K"), &[EM]], 480);
        assert_eq!(lines(&printout(&b, 0x08, 10)), ["ABCDEFGHIJ", "", "K"]);
        // EM in the first print position: no final new line.
        let b = cells(&[&e("ABC"), &[NL, EM]], 480);
        assert_eq!(lines(&printout(&b, 0x08, 132)), ["ABC"]);
        let b = cells(&[&e("ABCDEFGHIJ"), &[EM]], 480);
        assert_eq!(lines(&printout(&b, 0x08, 10)), ["ABCDEFGHIJ"]);
        // CR prints over the line; nulls print as blanks; DUP and FM.
        let b = cells(
            &[
                &e("ABC"),
                &[CR],
                &e("___"),
                &[0, 0],
                &e("X"),
                &[DUP, FM, EM],
            ],
            480,
        );
        assert_eq!(lines(&printout(&b, 0x08, 132)), ["ABC|___  X;*"]);
        // FF: in the first print position it feeds the form and prints as
        // a blank; elsewhere it is a blank.
        let b = cells(&[&[FF], &e("A"), &[FF], &e("B"), &[EM]], 480);
        assert_eq!(lines(&printout(&b, 0x08, 132)), ["<FF>", " A B"]);
        // Without EM, to the end of the buffer: 480 positions of 132, three
        // lines and 84 positions (Fig. 2-12).
        let b = cells(&[&e("A")], 480);
        assert_eq!(lines(&printout(&b, 0x08, 132)), ["A", "", "", ""]);
    }

    #[test]
    fn fields_in_a_printout() {
        // A non-print field: its characters, NL included, print as
        // blanks; FF acts in any field.
        let mut b = cells(&[&e("AB")], 480);
        b[2] = Cell::Attribute(0x2C);
        b[3] = Cell::Char(0xC3);
        b[4] = Cell::Char(NL);
        b[5] = Cell::Attribute(0x20);
        b[6] = Cell::Char(0xC4);
        b[7] = Cell::Char(EM);
        assert_eq!(lines(&printout(&b, 0x08, 132)), ["AB    D"]);
        // The last attribute of the buffer governs address 0: its field
        // prints as blanks, and so does the attribute.
        let mut b = cells(&[&e("SECRET")], 480);
        b[479] = Cell::Attribute(NONDISPLAY);
        b[6] = Cell::Attribute(0x20);
        b[7] = Cell::Char(0xC1);
        b[8] = Cell::Char(EM);
        assert_eq!(lines(&printout(&b, 0x08, 132)), ["       A"]);
    }

    #[test]
    fn formatted_printout() {
        // 40 a line: the buffer's lines from address 0; lines of nothing
        // are not printed, also at the end (pp. 2-23, 2-49).
        let mut b = cells(&[&e("HELLO")], 480);
        b[80..84].copy_from_slice(&[
            Cell::Char(0xC1),
            Cell::Char(NL),
            Cell::Char(EM),
            Cell::Char(0xC2),
        ]);
        assert_eq!(lines(&printout(&b, 0x18, 132)), ["HELLO", "A  B"]);
        // A space makes a blank line; a line of a non-print field is none;
        // an attribute takes a position as a blank.
        let mut b = cells(&[&e("A")], 480);
        b[40] = Cell::Char(SPACE);
        b[80] = Cell::Attribute(NONDISPLAY);
        b[81] = Cell::Char(0xC2);
        b[120] = Cell::Attribute(0x20);
        b[121] = Cell::Char(0xC3);
        assert_eq!(lines(&printout(&b, 0x18, 132)), ["A", "", " C"]);
        // 64 and 80 a line; FF in a line's first position feeds the form and
        // prints as a blank: a blank line.
        let b = cells(&[&e(&"X".repeat(70))], 480);
        assert_eq!(
            lines(&printout(&b, 0x28, 132)),
            ["X".repeat(64), "X".repeat(6)]
        );
        let mut b = cells(&[&e(&"Y".repeat(81))], 480);
        b[80] = Cell::Char(FF);
        assert_eq!(
            lines(&printout(&b, 0x38, 132)),
            ["Y".repeat(80), "<FF>".into(), String::new()]
        );
    }

    fn run(d: &mut dyn Device, ccws: &[[u8; 8]], data: &[(u64, &[u8])]) -> (Started, MainStorage) {
        let mem = MainStorage::new(64 * 1024);
        mem.write(0x100, &ccws.concat()).unwrap();
        for (a, b) in data {
            mem.write(*a, b).unwrap();
        }
        (start(&mem, 0x100, d), mem)
    }

    fn ccw(command: u8, address: u32, flags: u8, count: u16) -> [u8; 8] {
        let [_, a1, a2, a3] = address.to_be_bytes();
        let [c0, c1] = count.to_be_bytes();
        [command, a1, a2, a3, flags, 0, c0, c1]
    }

    fn sense(p: &mut Ibm3287) -> u8 {
        let (_, mem) = run(p, &[ccw(0x04, 0x3000, 0, 1)], &[]);
        mem.read_u8(0x3000).unwrap()
    }

    /// A write of `stream` (WCC first) with `flags`, and the CSW's unit
    /// status with the device end that followed.
    fn write(p: &mut Ibm3287, command: u8, stream: &[u8]) -> u8 {
        match run(
            p,
            &[ccw(command, 0x2000, SLI, stream.len() as u16)],
            &[(0x2000, stream)],
        )
        .0
        {
            Started::Completed(c) => c.unit | c.deferred.map_or(0, |(_, s)| s),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn start_print() {
        let mut p = Ibm3287::new(ControlUnit::B, Settings::default());
        // After power-on, Read Modified gives the printer's AID.
        let (_, mem) = run(&mut p, &[ccw(0x06, 0x3000, SLI, 8)], &[]);
        assert_eq!(mem.read_u8(0x3000).unwrap(), aid::PRINTER);
        // A carrier return prints over the line: a carriage return in the
        // print file.
        let data = [&[0x48][..], &e("ABC"), &[CR], &e("__"), &[EM]].concat();
        write(&mut p, 0x05, &data);
        assert_eq!(p.take_text(), "ABC\r__\n");
        // Erase/Write without Start Print (WCC: reset, keyboard restore):
        // the data in the buffer, nothing printed; channel end, then
        // device end.
        let data = [&[0x42][..], &e("REPORT"), &[EM]].concat();
        assert_eq!(
            write(&mut p, 0x05, &data),
            unit::CHANNEL_END | unit::DEVICE_END
        );
        assert_eq!(p.take_text(), "");
        // A Write with Start Print and no data prints the buffer as it is
        // (recovery action 6, p. 3-11); the buffer stays.
        assert_eq!(
            write(&mut p, 0x01, &[0x48]),
            unit::CHANNEL_END | unit::DEVICE_END
        );
        assert_eq!(p.take_text(), "REPORT\n");
        let (_, mem) = run(&mut p, &[ccw(0x02, 0x3000, SLI, 8)], &[]);
        let mut read = [0u8; 4];
        mem.read(0x3000, &mut read).unwrap();
        assert_eq!(read[..3], [aid::PRINTER, 0x40, 0x40]);
        // Read Modified: the printer's AID.
        let (_, mem) = run(&mut p, &[ccw(0x06, 0x3000, SLI, 8)], &[]);
        assert_eq!(mem.read_u8(0x3000).unwrap(), aid::PRINTER);
        // Chained to another command: no printout, device end with unit
        // check, operation check (p. 1-18).
        let (s, _) = run(
            &mut p,
            &[ccw(0x01, 0x2000, CC | SLI, 1), ccw(0x03, 0, 0, 1)],
            &[(0x2000, &[0x48])],
        );
        match s {
            Started::Completed(c) => assert_eq!(
                c.unit,
                unit::CHANNEL_END | unit::DEVICE_END | unit::UNIT_CHECK
            ),
            other => panic!("{other:?}"),
        }
        assert_eq!(p.take_text(), "");
        assert_eq!(sense(&mut p), OPERATION_CHECK);
        // Unchained again: it prints.
        assert_eq!(
            write(&mut p, 0x01, &[0x48]),
            unit::CHANNEL_END | unit::DEVICE_END
        );
        assert_eq!(p.take_text(), "REPORT\n");
    }

    #[test]
    fn the_wcc_88_and_the_units() {
        // A B unit refuses the WCC X'88' with operation check; a D unit
        // takes it, and it prints (p. 1-77).
        let data = [&[0x88][..], &e("X"), &[EM]].concat();
        let mut b = Ibm3287::new(ControlUnit::B, Settings::default());
        assert_eq!(
            write(&mut b, 0x05, &data),
            unit::CHANNEL_END | unit::DEVICE_END | unit::UNIT_CHECK
        );
        assert_eq!(sense(&mut b), OPERATION_CHECK);
        assert_eq!(b.take_text(), "");
        let mut d = Ibm3287::new(ControlUnit::D, Settings::default());
        assert_eq!(
            write(&mut d, 0x05, &data),
            unit::CHANNEL_END | unit::DEVICE_END
        );
        assert_eq!(d.take_text(), "X\n");
        // Sense ID: the unit's.
        for (p, model) in [(&mut b, 0x1B), (&mut d, 0x1D)] {
            let (_, mem) = run(p, &[ccw(0xE4, 0x3000, 0, 4)], &[]);
            let mut id = [0u8; 4];
            mem.read(0x3000, &mut id).unwrap();
            assert_eq!(id, [0xFF, 0x32, 0x74, model]);
        }
        // Write Structured Field on the D unit: 3270DS Erase/Write with
        // Start Print prints; Read Partition Query is not a printer's. On
        // the B unit: command reject.
        let mut sf = vec![0x00, 0x00, 0x40, 0x00, 0xF5, 0x48];
        sf.extend(e("SF"));
        sf.push(EM);
        let n = sf.len() as u8;
        sf[1] = n;
        assert_eq!(
            write(&mut d, 0x11, &sf),
            unit::CHANNEL_END | unit::DEVICE_END
        );
        assert_eq!(d.take_text(), "SF\n");
        assert_eq!(
            write(&mut d, 0x11, &[0x00, 0x05, 0x01, 0xFF, 0x02]),
            unit::CHANNEL_END | unit::DEVICE_END | unit::UNIT_CHECK
        );
        assert_eq!(sense(&mut d), OPERATION_CHECK);
        let (s, _) = run(&mut b, &[ccw(0x11, 0x2000, SLI, 6)], &[(0x2000, &sf)]);
        assert!(
            matches!(
                s,
                Started::Rejected {
                    unit: unit::UNIT_CHECK,
                    ..
                }
            ),
            "{s:?}"
        );
        assert_eq!(sense(&mut b), COMMAND_REJECT);
    }

    /// An operation check in a write's data stream: ending status on a B
    /// unit, device end and unit check after channel end on a D unit
    /// ([CU] p. 1-77; Figs. 3-5, 3-6).
    #[test]
    fn operation_checks() {
        for (unit, ending, later) in [
            (
                ControlUnit::B,
                unit::CHANNEL_END | unit::DEVICE_END | unit::UNIT_CHECK,
                None,
            ),
            (
                ControlUnit::D,
                unit::CHANNEL_END,
                Some(unit::DEVICE_END | unit::UNIT_CHECK),
            ),
        ] {
            let mut p = Ibm3287::new(unit, Settings::default());
            let stream = [0x48, 0x11, 0x7F];
            let s = run(&mut p, &[ccw(0x01, 0x2000, SLI, 3)], &[(0x2000, &stream)]).0;
            match s {
                Started::Completed(c) => {
                    assert_eq!(c.unit, ending, "{unit:?}");
                    assert_eq!(c.deferred.map(|(_, s)| s), later, "{unit:?}");
                }
                other => panic!("{other:?}"),
            }
            assert_eq!(sense(&mut p), OPERATION_CHECK, "{unit:?}");
            assert_eq!(p.take_text(), "", "{unit:?}");
        }
    }

    /// An attribute type or value that the printer does not know is taken,
    /// as on a display (D255): nothing of it prints, and what follows does.
    /// An order cut short stays an operation check, and nothing prints.
    #[test]
    fn unknown_attributes_are_taken() {
        let done = unit::CHANNEL_END | unit::DEVICE_END;
        let write_text = |p: &mut Ibm3287, orders: &[u8], text: &str| {
            write(p, 0x05, &[&[0x48][..], orders, &e(text), &[EM]].concat())
        };
        for unit in [ControlUnit::B, ControlUnit::D] {
            let mut p = Ibm3287::new(unit, Settings::default());
            for (orders, printed) in [
                (&[0x28, 0x28, 0x28][..], "XY\n"),
                (&[0x28, 0x44, 0x40], "XY\n"),
                (&[0x28, 0x41, 0x40], "XY\n"),
                // The field attribute prints as a blank.
                (&[0x29, 0x01, 0x44, 0x01], " XY\n"),
                (&[0x29, 0x02, 0x44, 0x01, 0xC0, 0x40], " XY\n"),
                (
                    &[0x1D, 0x40, 0x11, 0x40, 0x40, 0x2C, 0x01, 0x44, 0x01],
                    " XY\n",
                ),
                // The field attribute alone, and beside color, highlighting,
                // a character set and an unknown type.
                (&[0x29, 0x01, 0xC0, 0xC1], " XY\n"),
                (
                    &[
                        0x29, 0x05, 0x41, 0xF2, 0x42, 0xF2, 0xC0, 0xC1, 0x43, 0xF1, 0x44, 0x01,
                    ],
                    " XY\n",
                ),
                (
                    &[0x1D, 0x40, 0x11, 0x40, 0x40, 0x2C, 0x01, 0xC0, 0xC1],
                    " XY\n",
                ),
                (
                    &[
                        0x1D, 0x40, 0x11, 0x40, 0x40, 0x2C, 0x05, 0xC0, 0xC1, 0x41, 0xF2, 0x42,
                        0xF2, 0x43, 0xF1, 0x44, 0x01,
                    ],
                    " XY\n",
                ),
            ] {
                assert_eq!(write_text(&mut p, orders, "XY"), done, "{orders:02X?}");
                assert_eq!(p.take_text(), printed, "{orders:02X?}");
            }
        }
        let mut p = Ibm3287::new(ControlUnit::B, Settings::default());
        assert_eq!(
            write(&mut p, 0x05, &[0x48, 0xE7, 0x28, 0x44]),
            done | unit::UNIT_CHECK
        );
        assert_eq!(sense(&mut p), OPERATION_CHECK);
        assert_eq!(p.take_text(), "");
    }

    #[test]
    fn sizes_and_forms() {
        // The buffer of 3564 on a D unit: 1920 by default, 3564 after
        // Erase/Write Alternate; a system reset goes back.
        let settings = Settings {
            buffer: 3564,
            print_line: 132,
            form_lines: 3,
        };
        let mut p = Ibm3287::new(ControlUnit::D, settings);
        assert_eq!(p.buffer().size(), (24, 80));
        write(&mut p, 0x0D, &[0x40]);
        assert_eq!(p.buffer().size(), (27, 132));
        Device::reset(&mut p);
        assert_eq!(p.buffer().size(), (24, 80));
        assert_eq!(sizes(960), Some(((12, 40), (12, 80))));
        assert_eq!(sizes(1000), None);
        // Forms of 3 lines: FF where the form is not at its first line
        // feeds it; at the first line it does nothing.
        let stream = [&[0x48][..], &e("A"), &[NL, FF], &e("B"), &[EM]].concat();
        write(&mut p, 0x05, &stream);
        assert_eq!(p.take_text(), "A\n\x0C B\n");
        // Now on line 1 of the form: two lines more bring the form to its
        // first line, where FF does nothing.
        let stream = [
            &[0x48][..],
            &e("C"),
            &[NL],
            &e("D"),
            &[NL, FF],
            &e("E"),
            &[EM],
        ]
        .concat();
        write(&mut p, 0x05, &stream);
        assert_eq!(p.take_text(), "C\nD\n E\n");
    }
}
