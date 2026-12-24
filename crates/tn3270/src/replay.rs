//! Streams of 3270 records replayed on a [`Screen`], and what the display
//! answers after each record: the pins that keep the CPC's displays byte
//! for byte as they are while the HMC's terminal is built on the same
//! data stream code (D128 step 5).
//!
//! A stream is text, one record a line, in hexadecimal: `> F5C3...` is an
//! outbound record, its command code first; `< 7D...` an inbound record,
//! its AID first. A line `size 24x80 43x80` gives the default and the
//! alternate size, rows and columns (else model 2's, 24 by 80 both).
//! Blank lines and lines from `#` are comments, and blanks within the
//! hexadecimal are ignored.
//!
//! An outbound record is taken as the CPC's display takes the commands
//! of its channel programs: Write, Erase/Write and Erase/Write Alternate
//! (X'F1', X'F5', X'7E', or the local codes X'01', X'05', X'0D') with
//! their data, unchained; Erase All Unprotected (X'6F', X'0F'). Any other
//! command, a Write Structured Field or a read, is skipped: the display
//! does not take it from a stream. An inbound record is taken as the
//! display takes a client's record.
//!
//! The answer to each record is one line: for an outbound record `ok`,
//! `check` (an operation check: the changes made before it are kept) or
//! `skip`; for an inbound record `rm` and the hexadecimal of a Read
//! Modified. Then `rb` and the FNV-1a hash (64 bits) of a Read Buffer,
//! `locked` when the keyboard is locked, and `alarm` when the record
//! sounded the alarm: the display's flag is cleared after each answer,
//! as its user clears it once it has sounded, so a pin shows each record
//! that sounds it. Both reads are made on a copy of the display, so a
//! read changes nothing that the next record sees.

use crate::ds3270::{Screen, Start, WriteCommand};

/// A record of a stream.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Record {
    /// From the program to the display: the command code, then its data.
    Outbound(Vec<u8>),
    /// From the display to the program: the AID, then its data.
    Inbound(Vec<u8>),
}

/// A stream: the display's sizes and its records.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Stream {
    /// The default and the alternate size, rows and columns.
    pub sizes: [(u16, u16); 2],
    /// The records in order.
    pub records: Vec<Record>,
}

impl Stream {
    /// A display of the stream's sizes after power-on.
    pub fn screen(&self) -> Screen {
        Screen::with_sizes(self.sizes[0], self.sizes[1])
    }
}

/// The hexadecimal of `bytes`, upper case, without blanks.
pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02X}")).collect()
}

fn unhex(text: &str) -> Option<Vec<u8>> {
    let digits: Vec<u8> = text.bytes().filter(|b| !b.is_ascii_whitespace()).collect();
    if !digits.len().is_multiple_of(2) {
        return None;
    }
    digits
        .chunks(2)
        .map(|pair| u8::from_str_radix(std::str::from_utf8(pair).ok()?, 16).ok())
        .collect()
}

fn size(text: &str) -> Option<(u16, u16)> {
    let (rows, columns) = text.split_once('x')?;
    Some((rows.parse().ok()?, columns.parse().ok()?))
}

/// Reads a stream; an error names the line (from 1) and what is wrong.
pub fn parse(text: &str) -> Result<Stream, String> {
    let mut stream = Stream {
        sizes: [(24, 80), (24, 80)],
        records: Vec::new(),
    };
    for (i, line) in text.lines().enumerate() {
        let line = line.trim();
        let wrong = |what: &str| format!("line {}: {what}", i + 1);
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if let Some(rest) = line.strip_prefix("size ") {
            let mut sizes = rest.split_whitespace().map(size);
            match (sizes.next(), sizes.next(), sizes.next()) {
                (Some(Some(d)), Some(Some(a)), None) => stream.sizes = [d, a],
                _ => return Err(wrong("not a size: `size 24x80 43x80`")),
            }
            continue;
        }
        let (record, data): (fn(Vec<u8>) -> Record, &str) = match line.split_at(1) {
            (">", data) => (Record::Outbound, data),
            ("<", data) => (Record::Inbound, data),
            _ => return Err(wrong("not a record: `>` or `<` and hexadecimal")),
        };
        match unhex(data) {
            Some(bytes) if !bytes.is_empty() => stream.records.push(record(bytes)),
            _ => return Err(wrong("not hexadecimal")),
        }
    }
    Ok(stream)
}

/// What an outbound record did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    /// Taken.
    Ok,
    /// An operation check.
    Check,
    /// Not a command the display takes from a stream.
    Skip,
}

/// The display's answer after a record.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Answer {
    /// For an outbound record, what it did; `None` for an inbound one.
    pub outcome: Option<Outcome>,
    /// For an inbound record, the Read Modified after it.
    pub read_modified: Option<Vec<u8>>,
    /// The Read Buffer after the record.
    pub read_buffer: Vec<u8>,
    /// The keyboard is locked.
    pub locked: bool,
    /// The record sounded the alarm.
    pub alarm: bool,
}

impl Answer {
    /// The answer as one line (the module's description).
    pub fn line(&self) -> String {
        let mut line = match (self.outcome, &self.read_modified) {
            (Some(Outcome::Ok), _) => "ok".to_string(),
            (Some(Outcome::Check), _) => "check".to_string(),
            (Some(Outcome::Skip), _) => "skip".to_string(),
            (None, Some(rm)) => format!("rm {}", hex(rm)),
            (None, None) => String::new(),
        };
        line += &format!(" rb {:016x}", fnv64(&self.read_buffer));
        if self.locked {
            line += " locked";
        }
        if self.alarm {
            line += " alarm";
        }
        line
    }
}

/// The FNV-1a hash of `bytes`, 64 bits.
pub fn fnv64(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0xCBF2_9CE4_8422_2325, |h, &b| {
        (h ^ u64::from(b)).wrapping_mul(0x0000_0100_0000_01B3)
    })
}

/// Takes one record on `screen`.
fn take(screen: &mut Screen, record: &Record) -> Option<Outcome> {
    let Record::Outbound(bytes) = record else {
        if let Record::Inbound(bytes) = record {
            screen.apply_inbound(bytes);
        }
        return None;
    };
    let (&code, data) = bytes.split_first()?;
    let command = match code {
        0xF1 | 0x01 => WriteCommand::Write,
        0xF5 | 0x05 => WriteCommand::EraseWrite,
        0x7E | 0x0D => WriteCommand::EraseWriteAlternate,
        0x6F | 0x0F => {
            screen.erase_all_unprotected();
            return Some(Outcome::Ok);
        }
        _ => return Some(Outcome::Skip),
    };
    Some(match screen.write(command, Start::Cursor, data) {
        Ok(()) => Outcome::Ok,
        Err(_) => Outcome::Check,
    })
}

/// Replays `records` on `screen`: the answer after each.
pub fn replay(screen: &mut Screen, records: &[Record]) -> Vec<Answer> {
    records
        .iter()
        .map(|record| {
            let outcome = take(screen, record);
            let read_modified = match record {
                Record::Inbound(_) => Some(screen.clone().read_modified()),
                Record::Outbound(_) => None,
            };
            Answer {
                outcome,
                read_modified,
                read_buffer: screen.clone().read_buffer(Start::Cursor),
                locked: screen.keyboard_locked,
                alarm: std::mem::take(&mut screen.alarm),
            }
        })
        .collect()
}

/// The answers to a stream, one line each, as a pin file holds them.
pub fn answers(stream: &Stream) -> String {
    replay(&mut stream.screen(), &stream.records)
        .iter()
        .map(|a| a.line() + "\n")
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_stream_is_read() {
        let s = parse("# a comment\n\nsize 24x80 27x132\n> F5 C3\n<7D4040\n").unwrap();
        assert_eq!(s.sizes, [(24, 80), (27, 132)]);
        assert_eq!(
            s.records,
            [
                Record::Outbound(vec![0xF5, 0xC3]),
                Record::Inbound(vec![0x7D, 0x40, 0x40])
            ]
        );
        assert_eq!(parse("> F5C").unwrap_err(), "line 1: not hexadecimal");
        assert_eq!(parse("\n>").unwrap_err(), "line 2: not hexadecimal");
        assert!(
            parse("= F5")
                .unwrap_err()
                .starts_with("line 1: not a record")
        );
        assert!(
            parse("size 24x80")
                .unwrap_err()
                .starts_with("line 1: not a size")
        );
    }

    #[test]
    fn the_hash_is_fnv_1a() {
        // The published test vectors of FNV-1a, 64 bits.
        assert_eq!(fnv64(b""), 0xCBF2_9CE4_8422_2325);
        assert_eq!(fnv64(b"a"), 0xAF63_DC4C_8601_EC8C);
        assert_eq!(fnv64(b"foobar"), 0x8594_4171_F739_67E8);
    }

    #[test]
    fn the_answers_of_a_short_stream() {
        // Erase/Write with a WCC restoring the keyboard, an unprotected
        // field at 0 and "A"; ENTER with the field; a skipped WSF.
        let s = parse("> F5C2 1D40 C1\n< 7D40C2 1140C1 C1\n> F3000501FF02\n").unwrap();
        let a = replay(&mut s.screen(), &s.records);
        assert_eq!(a[0].outcome, Some(Outcome::Ok));
        assert_eq!(a[0].read_buffer[..6], [0x60, 0x40, 0x40, 0x1D, 0x40, 0xC1]);
        assert_eq!(
            a[1].read_modified.as_deref(),
            Some(&[0x7D, 0x40, 0xC2, 0x11, 0x40, 0xC1, 0xC1][..])
        );
        assert!(a[1].locked);
        assert_eq!(a[2].outcome, Some(Outcome::Skip));
        let text = answers(&s);
        assert_eq!(text.lines().count(), 3);
        assert!(text.starts_with("ok rb "));
        assert!(
            text.lines()
                .nth(1)
                .unwrap()
                .starts_with("rm 7D40C21140C1C1 rb ")
        );
        assert!(text.ends_with(" locked\n"));
    }

    /// The alarm shows on the record that sounds it, not after (the WCC's
    /// X'04').
    #[test]
    fn the_alarm_of_each_record() {
        let s = parse("> F1C6 C1\n> F1C2 C2\n> F1C6 C3\n").unwrap();
        let a = replay(&mut s.screen(), &s.records);
        let alarms: Vec<bool> = a.iter().map(|a| a.alarm).collect();
        assert_eq!(alarms, [true, false, true]);
    }
}
