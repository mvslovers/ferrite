//! The session menu of the TN3270 server: a client that connects with the
//! menu's LU name (`MENU` by default) sees the displays of the CPC, which
//! are free, and chooses one by its name, its group or its device number.
//! A Telnet IP (Interrupt Process) in a session begun at the menu brings
//! the client back to it: a signal of the connection, not of the display,
//! so the program sees only the display disconnected. x3270 and c3270
//! send it by their action Interrupt; their ATTN key does nothing in a
//! session without SNA, as on a 3278 at a local non-SNA 3274 (GA23-0061-2
//! p. C-10). The menu belongs to the server: the program never sees it.

use ferrite_devices::ds3270::{PROTECTED, aid, decode_address, encode_address};
use ferrite_media::ebcdic;

use crate::server::Entry;

/// The columns of the default screen size.
const COLUMNS: u16 = 80;

/// The displays listed: three columns of 17 rows.
const ROWS: u16 = 17;
const PER_ROW: u16 = 3;
const WIDTH: u16 = 26;

/// The buffer address of the input field's first character.
pub(crate) const INPUT: u16 = 21 * COLUMNS + 17;

/// The field attribute bits 4-5 = 10 (X'08'): intensified.
const INTENSIFIED: u8 = 0x08;

fn at(record: &mut Vec<u8>, address: u16) {
    record.push(0x11);
    record.extend(encode_address(address));
}

fn field(record: &mut Vec<u8>, address: u16, attribute: u8) {
    at(record, address);
    record.push(0x1D);
    record.push(encode_address(u16::from(attribute))[1]);
}

/// The menu screen for the displays `entries` of the CPC `title`, with a
/// message (empty for none): Erase/Write, keyboard restored, the cursor
/// in the input field.
pub fn screen(title: &str, entries: &[Entry], message: &str) -> Vec<u8> {
    let mut r = vec![0xF5, 0xC3];
    let text = |r: &mut Vec<u8>, address: u16, s: &str| {
        at(r, address);
        r.extend(ebcdic::encode(s));
    };
    field(&mut r, 0, PROTECTED | INTENSIFIED);
    text(&mut r, 1, &format!("Ferrite  {title}"));
    field(&mut r, COLUMNS - 22, PROTECTED);
    text(&mut r, COLUMNS - 21, "Displays of the CPC");
    field(&mut r, 2 * COLUMNS, PROTECTED);
    for c in 0..PER_ROW {
        text(
            &mut r,
            2 * COLUMNS + 1 + c * (WIDTH + 1),
            "Dev Name     Group    ",
        );
    }
    for (i, e) in entries.iter().take(usize::from(ROWS * PER_ROW)).enumerate() {
        let (row, col) = (3 + i as u16 % ROWS, i as u16 / ROWS);
        let state = if e.in_use() { "used" } else { "free" };
        let line = format!(
            "{:03X} {:<8.8} {:<8.8} {state}",
            e.device,
            e.name,
            e.group.as_deref().unwrap_or("")
        );
        text(&mut r, row * COLUMNS + 1 + col * (WIDTH + 1), &line);
    }
    if !message.is_empty() {
        field(&mut r, 20 * COLUMNS, PROTECTED | INTENSIFIED);
        text(&mut r, 20 * COLUMNS + 1, message);
    }
    field(&mut r, 21 * COLUMNS, PROTECTED);
    text(&mut r, 21 * COLUMNS + 1, "Display  ===>");
    field(&mut r, INPUT - 1, INTENSIFIED);
    field(&mut r, INPUT + 16, PROTECTED);
    text(
        &mut r,
        22 * COLUMNS + 1,
        "A name, group or device number, then ENTER. PF3 ends.",
    );
    text(
        &mut r,
        23 * COLUMNS + 1,
        "In a display chosen here, Telnet IP (Interrupt) comes back to this menu.",
    );
    // Insert cursor at the input field.
    at(&mut r, INPUT);
    r.push(0x13);
    r
}

/// What the client did at the menu.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Choice {
    /// A display named by the text entered, upper case.
    Display(String),
    /// PF3: the end.
    End,
    /// Another key, or ENTER without text: the menu again.
    Again,
}

/// The client's choice in an inbound record: the AID, the cursor, and the
/// input field's text after its buffer address.
pub fn choice(record: &[u8]) -> Choice {
    match record.first() {
        Some(&k) if k == aid::pf(3) => return Choice::End,
        Some(&aid::ENTER) => {}
        _ => return Choice::Again,
    }
    let mut rest = record.get(3..).unwrap_or(&[]);
    while let Some(i) = rest.iter().position(|&b| b == 0x11) {
        let Some(address) = rest
            .get(i + 1..i + 3)
            .and_then(|a| decode_address(a[0], a[1]))
        else {
            break;
        };
        let after = &rest[i + 3..];
        let end = after.iter().position(|&b| b == 0x11).unwrap_or(after.len());
        if address == INPUT {
            let text = ebcdic::decode(&after[..end]);
            let text = text.trim().to_uppercase();
            if !text.is_empty() {
                return Choice::Display(text);
            }
        }
        rest = &after[end..];
    }
    Choice::Again
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::server::Registry;
    use ferrite_devices::ds3270::{Model, Screen, Start, WriteCommand};

    #[test]
    fn the_menu_and_a_choice() {
        let mut registry = Registry::default();
        registry.add(0x010, Some("console"), None);
        for d in 0x400..0x420 {
            registry.add(d, None, Some("tso"));
        }
        assert!(registry.assign(Some("CONSOLE")).is_some());
        let record = screen("MVSCE", registry.entries(), "NO FREE DISPLAY NAMED X");
        let mut s = Screen::new(Model::M2);
        s.write(WriteCommand::EraseWrite, Start::Cursor, &record[1..])
            .unwrap();
        let text = s.text();
        let lines: Vec<&str> = text.lines().collect();
        assert!(lines[0].contains("Ferrite  MVSCE"), "{text}");
        // Down the first column, then the second.
        assert!(lines[3].contains("010 CONSOLE           used"), "{text}");
        assert!(lines[3].contains("410 410      TSO      free"), "{text}");
        assert!(lines[4].contains("400 400      TSO      free"), "{text}");
        assert!(lines[18].contains("41F 41F      TSO      free"), "{text}");
        assert!(lines[19].contains("40F 40F      TSO      free"), "{text}");
        assert!(lines[20].contains("NO FREE DISPLAY NAMED X"));
        assert_eq!(s.cursor(), INPUT);
        // The operator types into the input field and presses ENTER.
        s.type_text("tso").unwrap();
        s.press(aid::ENTER);
        assert_eq!(choice(&s.read_modified()), Choice::Display("TSO".into()));
        assert_eq!(choice(&[aid::pf(3), 0x40, 0x40]), Choice::End);
        assert_eq!(choice(&[aid::ENTER, 0x40, 0x40]), Choice::Again);
        assert_eq!(choice(&[aid::CLEAR]), Choice::Again);
    }
}
