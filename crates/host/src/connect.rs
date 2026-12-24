//! The connect screen of a TN3270 session: what the client shows from
//! its connection until the program first writes to the display. The
//! program never sees it; it sees the display as just powered on.
//!
//! A screen is described in the format of the Hercules 3270 logo file, as
//! its published documentation (`readme/README.HERCLOGO.md` of Hercules)
//! gives it: each line is an order or a line of text.
//!
//! - `@SBA r,c` sets the position to row r, column c (from 0).
//! - `@SF [H][P]` starts a field at the position, highlighted (`H`) and
//!   protected (`P`).
//! - `@NL` goes to the next line.
//! - `@ALIGN NONE|LEFT|RIGHT|CENTER`: text after `LEFT`, `RIGHT` or
//!   `CENTER` is placed at that side or in the middle of its line, and each
//!   line of it is followed by a new line; after `NONE` (the start) text
//!   is written at the position, without a new line.
//! - `$(NAME)` in text is replaced by the value of a variable, or of the
//!   environment variable of that name, or by nothing.
//!
//! Model choices, where the documentation leaves it open: every field is
//! protected, as the screen takes no input; text placed where a field
//! attribute is moves one column on; text is cut at the end of its line;
//! an order of another name is ignored. The screen is written by
//! Erase/Write with WCC X'C3' (reset, keyboard restore, reset MDT) at the
//! default size of 24 by 80.

use ferrite_devices::ds3270::{PROTECTED, encode_address};
use ferrite_media::ebcdic;

/// Ferrite's own connect screen, in the format above.
pub const BUILT_IN: &str = include_str!("connect-screen.txt");

/// The rows and columns of the default screen size.
const ROWS: u16 = 24;
const COLUMNS: u16 = 80;

/// The field attribute bits 4-5 = 10 (X'08'): intensified.
const INTENSIFIED: u8 = 0x08;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Align {
    None,
    Left,
    Right,
    Center,
}

/// The text with its variables replaced.
pub fn substitute(text: &str, variable: &dyn Fn(&str) -> Option<String>) -> String {
    let mut out = String::new();
    let mut rest = text;
    while let Some(start) = rest.find("$(") {
        out.push_str(&rest[..start]);
        let after = &rest[start + 2..];
        match after.find(')') {
            Some(end) => {
                let name = &after[..end];
                let value = variable(name)
                    .or_else(|| std::env::var(name).ok())
                    .unwrap_or_default();
                out.push_str(&value);
                rest = &after[end + 1..];
            }
            None => {
                out.push_str(&rest[start..]);
                rest = "";
            }
        }
    }
    out.push_str(rest);
    out
}

/// The outbound record of the screen described by `source`: Erase/Write,
/// the WCC, and the orders and text.
pub fn render(source: &str, variable: &dyn Fn(&str) -> Option<String>) -> Vec<u8> {
    let mut record = vec![0xF5, 0xC3];
    let (mut row, mut column) = (0u16, 0u16);
    let mut align = Align::None;
    // The position of the field attribute written last.
    let mut attribute: Option<(u16, u16)> = None;
    let at = |record: &mut Vec<u8>, row: u16, column: u16| {
        record.push(0x11);
        record.extend(encode_address(row * COLUMNS + column));
    };
    for line in source.lines() {
        let line = line.trim_end_matches('\r');
        if let Some(order) = line.strip_prefix('@') {
            let mut words = order.split_whitespace();
            let name = words.next().unwrap_or("").to_ascii_uppercase();
            let argument = words.next().unwrap_or("").to_ascii_uppercase();
            match name.as_str() {
                "SBA" => {
                    let mut numbers = argument.split(',').map(|n| n.trim().parse::<u16>());
                    if let (Some(Ok(r)), Some(Ok(c))) = (numbers.next(), numbers.next()) {
                        row = r.min(ROWS - 1);
                        column = c.min(COLUMNS - 1);
                    }
                }
                "SF" => {
                    let mut value = PROTECTED;
                    if argument.contains('H') {
                        value |= INTENSIFIED;
                    }
                    at(&mut record, row, column);
                    record.push(0x1D);
                    record.push(encode_address(u16::from(value))[1]);
                    attribute = Some((row, column));
                    column += 1;
                    if column == COLUMNS {
                        column = 0;
                        row = (row + 1) % ROWS;
                    }
                }
                "NL" => {
                    row = (row + 1).min(ROWS - 1);
                    column = 0;
                }
                "ALIGN" => {
                    align = match argument.as_str() {
                        "LEFT" => Align::Left,
                        "RIGHT" => Align::Right,
                        "CENTER" => Align::Center,
                        _ => Align::None,
                    };
                }
                _ => {}
            }
            continue;
        }
        let text = ebcdic::encode(&substitute(line, variable));
        let length = text.len().min(usize::from(COLUMNS)) as u16;
        let mut start = match align {
            Align::None => column,
            Align::Left => 0,
            Align::Right => COLUMNS - length,
            Align::Center => (COLUMNS - length) / 2,
        };
        if attribute == Some((row, start)) {
            start += 1;
        }
        let room = usize::from(COLUMNS - start.min(COLUMNS));
        let text = &text[..text.len().min(room)];
        if !text.is_empty() {
            at(&mut record, row, start);
            record.extend_from_slice(text);
        }
        column = start + text.len() as u16;
        if align != Align::None {
            row = (row + 1).min(ROWS - 1);
            column = 0;
        }
    }
    record
}

#[cfg(test)]
mod tests {
    use super::*;
    use ferrite_devices::ds3270::{Model, Screen, Start, WriteCommand};

    /// The screen a record shows: its text, its field attributes.
    fn show(record: &[u8]) -> Screen {
        assert_eq!(&record[..2], [0xF5, 0xC3]);
        let mut s = Screen::new(Model::M2);
        s.write(WriteCommand::EraseWrite, Start::Cursor, &record[1..])
            .unwrap();
        s
    }

    fn none(_: &str) -> Option<String> {
        None
    }

    #[test]
    fn orders_and_alignment() {
        let source = "@SBA 1,2\n@SF HP\nAB\n@SF P\nCD\n@NL\n@ALIGN CENTER\nMIDDLE\n@ALIGN RIGHT\nEND\n@ALIGN LEFT\nLEFT\n@BOGUS\n";
        let s = show(&render(source, &none));
        let lines: Vec<String> = s.text().lines().map(str::to_string).collect();
        // SF at (1,2), AB at 3-4, SF at 5, CD at 6-7.
        assert_eq!(&lines[1][..8], "   AB CD");
        assert_eq!(lines[2].trim(), "MIDDLE");
        assert_eq!(lines[2].find("MIDDLE"), Some(37));
        assert_eq!(lines[3].trim_end().len(), 80);
        assert!(lines[3].ends_with("END"));
        assert_eq!(&lines[4][..4], "LEFT");
        // The attributes: protected and intensified, then protected.
        let attribute = |a: u16| match s.cell(a) {
            ferrite_devices::ds3270::Cell::Attribute(v) => v,
            other => panic!("{other:?}"),
        };
        assert_eq!(attribute(80 + 2) & 0x3F, PROTECTED | INTENSIFIED);
        assert_eq!(attribute(80 + 5) & 0x3F, PROTECTED);
    }

    #[test]
    fn variables_and_text_after_an_attribute() {
        let vars = |n: &str| (n == "CPC").then(|| "MVSCE".to_string());
        assert_eq!(
            substitute("CPC $(CPC)$(NOTHING_SET_FERRITE) $(", &vars),
            "CPC MVSCE $("
        );
        // Left-aligned text where an attribute is goes one column on.
        let s = show(&render("@SF P\n@ALIGN LEFT\nX\n", &vars));
        assert_eq!(&s.text().lines().next().unwrap()[..2], " X");
    }

    #[test]
    fn the_built_in_screen() {
        let vars = |n: &str| match n {
            "CPC" => Some("MVSCE".into()),
            "MODEL" => Some("3033".into()),
            "CUU" => Some("400".into()),
            "LU" => Some("400".into()),
            "VERSION" => Some("0.0.0".into()),
            _ => None,
        };
        let s = show(&render(BUILT_IN, &vars));
        let text = s.text();
        let lines: Vec<&str> = text.lines().collect();
        assert!(lines[2].contains("######  ######  #####"));
        assert!(lines[8].contains("a mainframe in Rust"));
        assert_eq!(lines[11].trim(), "CPC        MVSCE, a 3033");
        assert_eq!(lines[12].trim(), "Display    400, LU 400");
        assert!(lines[17].contains("This display is ready."));
        // Every field is protected.
        assert!((0..1920).all(|a| match s.cell(a) {
            ferrite_devices::ds3270::Cell::Attribute(v) => v & PROTECTED != 0,
            _ => true,
        }));
    }
}
