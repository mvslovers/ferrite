//! The IOCP source of an imported CPC, in the card format of
//! GC28-1027-7 as `crates/se/src/iocp.rs` compiles it: statements within
//! column 71, a continuation mark in column 72, the continuation from
//! column 16.
//!
//! The channel paths: one for each S/370 channel number from 0 to the
//! highest a device has, consecutive as the IOCP wants them (ICP302I);
//! channel 0 a byte multiplexer, the others block multiplexers, as the
//! test beds made by hand have them. The CHPID is the channel number (8
//! to F: X'10' to X'17'), in channel set 1 X'40' more.
//!
//! The control units: per channel, the devices of one control unit type
//! in an aligned block of unit addresses share one (eight for disks and
//! tapes, sixteen for unit record devices, thirty-two for 3274s and
//! 2703s), with at most eight ranges of unit addresses; more than sixteen
//! control units on a channel (ICP307I) make the blocks larger.
//! CUNUMBR is the channel set, the channel and the control unit's index
//! on the channel, as `0C3`.
//!
//! A card reader or a tape: the IOCP refuses a configuration without one
//! (ICP300I), and Hercules does not ask for one, so such a configuration
//! gets an empty card reader ([`add_reader`]).

use std::collections::BTreeMap;
use std::path::Path;

use ferrite_se::iocp::reader_or_tape;

use super::hercules::Origin;
use super::map::{Class, Cpc, Device, Kind, Note};

/// A control unit of the IOCP.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ControlUnit {
    /// CUNUMBR.
    pub number: u16,
    /// The CHPID of its path.
    pub chpid: u8,
    /// UNIT.
    pub unit: &'static str,
    /// UNITADD: (first unit address, count).
    pub ranges: Vec<(u8, u16)>,
    /// Its devices.
    pub devices: Vec<u16>,
    /// The special features its devices need, for `cpc.toml`.
    pub features: Vec<&'static str>,
}

/// The CHPID of an S/370 channel in a channel set.
pub fn chpid(set: u8, channel: u8) -> u8 {
    let base = if set == 0 { 0x00 } else { 0x40 };
    if channel < 8 {
        base + channel
    } else {
        base + 0x10 + channel - 8
    }
}

/// The control units of the devices, per channel; an error if a channel
/// has too many.
pub fn control_units(cpc: &Cpc) -> Result<Vec<ControlUnit>, String> {
    let mut channels: BTreeMap<(u8, u8), Vec<&Device>> = BTreeMap::new();
    for d in cpc.devices.values() {
        channels
            .entry((d.set, (d.number >> 8) as u8))
            .or_default()
            .push(d);
    }
    let mut out = Vec::new();
    for ((set, channel), devices) in channels {
        let mut scale = 1u16;
        let units = loop {
            let units = on_channel(&devices, scale);
            if units.len() <= 16 {
                break units;
            }
            if scale >= 32 {
                return Err(format!(
                    "channel {channel:X}: more than sixteen control units, the most a channel \
                     path takes (ICP307I)"
                ));
            }
            scale *= 2;
        };
        for (i, (unit, members)) in units.into_iter().enumerate() {
            let mut ranges: Vec<(u8, u16)> = Vec::new();
            let mut features: Vec<&'static str> = Vec::new();
            for d in &members {
                let ua = d.number as u8;
                match ranges.last_mut() {
                    Some((first, n)) if u16::from(*first) + *n == u16::from(ua) => *n += 1,
                    _ => ranges.push((ua, 1)),
                }
                for f in &d.features {
                    if !features.contains(f) {
                        features.push(f);
                    }
                }
            }
            out.push(ControlUnit {
                number: u16::from(set) << 8 | u16::from(channel) << 4 | i as u16,
                chpid: chpid(set, channel),
                unit,
                ranges,
                devices: members.iter().map(|d| d.number).collect(),
                features,
            });
        }
    }
    Ok(out)
}

/// Where a card reader is added: on each channel, from channel 0 on, first
/// FC, EC, ..., 0C, then every other unit address. Not 00C first, the
/// customary one: a system may have a reader there in its generation and
/// start it, as the HASP of SVS 1.7L does, which then loops; the user left
/// the reader out of the configuration for a reason.
fn reader_addresses() -> impl Iterator<Item = u16> {
    (0..=0xFu16).flat_map(|channel| {
        let aligned = (0..=0xFu16).rev().map(|n| n << 4 | 0xC);
        let others = (0..=0xFFu16).rev().filter(|a| a & 0xF != 0xC);
        aligned.chain(others).map(move |a| channel << 8 | a)
    })
}

/// Gives a configuration without a card reader or a tape an empty card
/// reader, as a statement `00FC 3505 *` would, since the IOCP refuses it
/// without one (ICP300I); at the first of `reader_addresses` that is free
/// and leaves the control units of its channel within the IOCP's limit. An error if there
/// is none.
pub fn add_reader(cpc: &mut Cpc, configuration: &Path) -> Result<(), String> {
    // With too many control units already, that is what the user is told.
    if cpc.devices.values().any(|d| reader_or_tape(&d.unit)) || control_units(cpc).is_err() {
        return Ok(());
    }
    let set = cpc.devices.values().map(|d| d.set).min().unwrap_or(0);
    for number in reader_addresses() {
        if cpc.devices.contains_key(&number) {
            continue;
        }
        cpc.devices.insert(
            number,
            Device {
                number,
                set,
                unit: "3505".to_string(),
                model: None,
                cu: "2821",
                block: 16,
                features: Vec::new(),
                backend: None,
                withheld: None,
                hardware: Vec::new(),
                origin: Origin {
                    file: configuration.to_path_buf(),
                    line: 0,
                },
                statement: String::new(),
                class: Class::Reader,
                group: None,
                control: None,
            },
        );
        if control_units(cpc).is_err() {
            cpc.devices.remove(&number);
            continue;
        }
        cpc.notes.push(Note {
            kind: Kind::Choice,
            origin: None,
            statement: String::new(),
            text: format!(
                "no card reader or tape in the configuration, and an IOCDS needs one (ICP300I): \
                 an empty 3505 added at {number:03X}; the system need not know it, and it may \
                 stay unused"
            ),
        });
        return Ok(());
    }
    Err(
        "the configuration has no card reader or tape, which an IOCDS needs (ICP300I), and no \
         free address for one: make one of its devices a card reader, as `000C 3505 *`"
            .to_string(),
    )
}

/// The disk storage a 3880's storage director attaches, which it is
/// initialized for: "The five disk storage options listed above are
/// mutually exclusive on a storage director" (GA26-1661-9 p. 1-2), the
/// 3340 and 3344, the 3330, 3333 and 3350, the 3370, the 3375, the 3380.
/// None for the devices of other control units.
fn director(d: &Device) -> Option<&str> {
    match (d.cu, d.unit.as_str()) {
        ("3880", "3330" | "3350") => Some("3350"),
        ("3880", unit) => Some(unit),
        _ => None,
    }
}

/// The control units of one channel's devices, in order of their first
/// unit address: their UNIT and devices. A 3880's devices are of one of
/// its storage director's options ([`director`]).
fn on_channel<'a>(devices: &[&'a Device], scale: u16) -> Vec<(&'static str, Vec<&'a Device>)> {
    type Key<'k> = (&'static str, Option<&'k str>, u16);
    let mut groups: Vec<(Key<'a>, Vec<&'a Device>)> = Vec::new();
    for d in devices {
        let block = (d.block * scale).min(256);
        let key = (d.cu, director(d), (d.number & 0xFF) / block);
        let ranges = |members: &[&Device]| {
            let mut n = 1;
            for w in members.windows(2) {
                if w[1].number != w[0].number + 1 {
                    n += 1;
                }
            }
            n
        };
        // The last group of this key, unless it has eight ranges already.
        match groups.iter_mut().rev().find(|(k, _)| *k == key) {
            Some((_, members))
                if members.last().is_some_and(|l| l.number + 1 == d.number)
                    || ranges(members) < 8 =>
            {
                members.push(d)
            }
            _ => groups.push((key, vec![d])),
        }
    }
    groups.sort_by_key(|(_, m)| m[0].number);
    groups
        .into_iter()
        .map(|((unit, _, _), m)| (unit, m))
        .collect()
}

/// The operands split after their commas: at depth 0 only (`outer`),
/// or after every comma; never inside apostrophes.
fn pieces(operands: &str, outer: bool) -> Vec<String> {
    let mut out = Vec::new();
    let mut piece = String::new();
    let (mut quoted, mut depth) = (false, 0usize);
    for c in operands.chars() {
        piece.push(c);
        match c {
            '\'' => quoted = !quoted,
            '(' if !quoted => depth += 1,
            ')' if !quoted => depth = depth.saturating_sub(1),
            ',' if !quoted && (!outer || depth == 0) => out.push(std::mem::take(&mut piece)),
            _ => {}
        }
    }
    if !piece.is_empty() {
        out.push(piece);
    }
    out
}

/// An IOCP statement: the operation at column 10, the operands from
/// column 16 (or after the operation), broken after an operand's comma
/// before column 72 with a continuation mark there, continued at column
/// 16; an operand too long for a card is broken after a comma inside it.
pub fn card(operation: &str, operands: &str) -> String {
    let mut head = format!("         {operation}");
    let start = (head.len() + 1).max(15);
    while head.len() < start {
        head.push(' ');
    }
    let mut lines = Vec::new();
    let mut line = head;
    let mut empty = true;
    let mut push = |line: &mut String, empty: &mut bool, p: &str| {
        if !*empty && line.len() + p.len() > 71 {
            while line.len() < 71 {
                line.push(' ');
            }
            line.push('X');
            lines.push(std::mem::replace(line, " ".repeat(15)));
        }
        line.push_str(p);
        *empty = false;
    };
    for operand in pieces(operands, true) {
        if line.len() + operand.len() <= 71 || operand.len() <= 71 - 15 {
            push(&mut line, &mut empty, &operand);
        } else {
            for p in pieces(&operand, false) {
                push(&mut line, &mut empty, &p);
            }
        }
    }
    lines.push(line);
    lines.join("\n")
}

/// The IOCP source: the header comment, ID with the message `title`, the
/// channel paths, the control units and the devices.
pub fn source(cpc: &Cpc, units: &[ControlUnit], header: &[String], title: &str) -> String {
    let mut out = String::new();
    for h in header {
        let line: String = format!("* {h}").chars().take(71).collect();
        out.push_str(line.trim_end());
        out.push('\n');
    }
    let message: String = title
        .to_ascii_uppercase()
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || " ./-".contains(*c))
        .take(40)
        .collect();
    out.push_str(&card("ID", &format!("MSG1='{message}'")));
    out.push('\n');
    // The channels of each set, 0 to the highest.
    let mut highest: BTreeMap<u8, u8> = BTreeMap::new();
    for d in cpc.devices.values() {
        let ch = (d.number >> 8) as u8;
        let h = highest.entry(d.set).or_insert(0);
        *h = (*h).max(ch);
    }
    if highest.is_empty() {
        highest.insert(0, 0);
    }
    for (&set, &high) in &highest {
        let path = |ch: u8| format!("({:02X},{ch:X},{set})", chpid(set, ch));
        out.push_str(&card("CHPID", &format!("PATH=({}),TYPE=BY", path(0))));
        out.push('\n');
        if high > 0 {
            let paths: Vec<String> = (1..=high).map(path).collect();
            out.push_str(&card(
                "CHPID",
                &format!("PATH=({}),TYPE=BL", paths.join(",")),
            ));
            out.push('\n');
        }
    }
    for u in units {
        let ranges: Vec<String> = u
            .ranges
            .iter()
            .map(|(a, n)| format!("({a:02X},{n})"))
            .collect();
        out.push_str(&card(
            "CNTLUNIT",
            &format!(
                "CUNUMBR={:03X},PATH={:02X},SHARED=N,UNIT={},UNITADD=({})",
                u.number,
                u.chpid,
                u.unit,
                ranges.join(",")
            ),
        ));
        out.push('\n');
    }
    // The devices: consecutive ones of one type, model and control unit
    // in one statement.
    let cu_of: BTreeMap<u16, u16> = units
        .iter()
        .flat_map(|u| u.devices.iter().map(move |d| (*d, u.number)))
        .collect();
    let devices: Vec<&Device> = cpc.devices.values().collect();
    let mut i = 0;
    while i < devices.len() {
        let d = devices[i];
        let mut n = 1;
        while let Some(e) = devices.get(i + n) {
            if e.number == d.number + n as u16
                && e.unit == d.unit
                && e.model == d.model
                && cu_of[&e.number] == cu_of[&d.number]
            {
                n += 1;
            } else {
                break;
            }
        }
        let address = if n == 1 {
            format!("{:03X}", d.number)
        } else {
            format!("({:03X},{n})", d.number)
        };
        let model = d
            .model
            .as_ref()
            .map_or(String::new(), |m| format!(",MODEL={m}"));
        out.push_str(&card(
            "IODEVICE",
            &format!(
                "ADDRESS={address},UNIT={}{model},CUNUMBR={:03X}",
                d.unit, cu_of[&d.number]
            ),
        ));
        out.push('\n');
        i += n;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cards_within_column_71_with_continuation() {
        assert_eq!(card("ID", "MSG1='A, B'"), "         ID    MSG1='A, B'");
        let c = card(
            "CNTLUNIT",
            "CUNUMBR=000,PATH=00,SHARED=N,UNIT=2821,UNITADD=((0C,4),(10,1),(14,2),(1A,1),\
             (1C,2),(20,1),(30,1),(40,16))",
        );
        let lines: Vec<&str> = c.lines().collect();
        assert!(lines.len() >= 2, "{c}");
        for (i, l) in lines.iter().enumerate() {
            assert!(l.len() <= 72, "{l}");
            if i + 1 < lines.len() {
                assert_eq!(l.len(), 72);
                assert!(l.ends_with('X'));
                assert!(l[..71].trim_end().ends_with(','));
            }
            if i > 0 {
                assert!(l.starts_with(&" ".repeat(15)) && !l[15..].starts_with(' '));
            }
        }
        assert!(lines[0].starts_with("         CNTLUNIT CUNUMBR=000,"));
        // A short operand goes to the next card whole.
        let short = card(
            "CNTLUNIT",
            "CUNUMBR=000,PATH=00,SHARED=N,UNIT=3215,UNITADD=((09,1))",
        );
        assert_eq!(
            short,
            format!(
                "{:<71}X\n{}UNITADD=((09,1))",
                "         CNTLUNIT CUNUMBR=000,PATH=00,SHARED=N,UNIT=3215,",
                " ".repeat(15)
            )
        );
        // The compiler reads it back as one statement.
        let deck = format!(
            "         ID    MSG1='T'\n         CHPID PATH=((00,0,0)),TYPE=BY\n{c}\n\
             {}\n",
            card("IODEVICE", "ADDRESS=00C,UNIT=3505,CUNUMBR=000")
        );
        let (iocds, messages) = ferrite_se::iocp::compile(&deck);
        assert_eq!(messages, []);
        assert_eq!(iocds.unwrap().control_units[0].unit_addresses.len(), 8);
    }

    #[test]
    fn chpids_of_the_channels() {
        assert_eq!(chpid(0, 0), 0x00);
        assert_eq!(chpid(0, 7), 0x07);
        assert_eq!(chpid(0, 8), 0x10);
        assert_eq!(chpid(0, 0xF), 0x17);
        assert_eq!(chpid(1, 2), 0x42);
        assert_eq!(chpid(1, 9), 0x51);
    }

    /// A CPC of 3270 displays at these addresses.
    fn displays(numbers: impl Iterator<Item = u16>) -> Cpc {
        let mut cpc = Cpc::default();
        for number in numbers {
            cpc.devices.insert(
                number,
                Device {
                    number,
                    set: 0,
                    unit: "3278".to_string(),
                    model: Some("2".to_string()),
                    cu: "3274",
                    block: 32,
                    features: Vec::new(),
                    backend: None,
                    withheld: None,
                    hardware: Vec::new(),
                    origin: Origin {
                        file: "a.cnf".into(),
                        line: 1,
                    },
                    statement: String::new(),
                    class: Class::Display,
                    group: None,
                    control: None,
                },
            );
        }
        cpc
    }

    /// The addresses of the card readers after [`add_reader`].
    fn readers(cpc: &Cpc) -> Vec<u16> {
        let readers = cpc.devices.values().filter(|d| d.class == Class::Reader);
        readers.map(|d| d.number).collect()
    }

    #[test]
    fn the_reader_goes_where_there_is_room() {
        let configuration = Path::new("a.cnf");
        let added = |mut cpc: Cpc| {
            add_reader(&mut cpc, configuration).unwrap();
            assert_eq!(cpc.notes.len(), readers(&cpc).len());
            assert!(control_units(&cpc).is_ok());
            readers(&cpc)
        };
        assert_eq!(added(Cpc::default()), [0x0FC]);
        assert_eq!(added(displays(0x0F0..0x100)), [0x0EC]);
        // Every xC of channel 0 taken.
        assert_eq!(added(displays((0x00C..0x100).step_by(16))), [0x0FF]);
        // Channel 0 full; and channel 0 with sixteen control units, whose
        // seventeenth the reader's would be.
        assert_eq!(added(displays(0x000..0x100)), [0x1FC]);
        let spread = displays((0x000..0x100).step_by(2));
        assert_eq!(control_units(&spread).unwrap().len(), 16);
        assert_eq!(added(spread), [0x1FC]);
        // A second time none is added.
        let mut cpc = Cpc::default();
        add_reader(&mut cpc, configuration).unwrap();
        add_reader(&mut cpc, configuration).unwrap();
        assert_eq!(readers(&cpc), [0x0FC]);
        // No address at all.
        let error = add_reader(&mut displays(0x000..0x1000), configuration).unwrap_err();
        assert!(error.contains("no free address for one"), "{error}");
    }
}
