//! The IOCP's reports (D223 Q9): the listing of the statements as read,
//! with each message under its statement, and the three configuration
//! reports of a 370 IOCDS, the CHPID summary, the I/O device report and
//! the CHPID report. The parts, their order, the heading lines and the
//! column titles follow GC28-1027-7 chapter 5 and appendix B; the text is
//! Ferrite's. The 370-XA columns, the logical control unit report (370-XA
//! only), the dummy control blocks and the processor controller timestamp
//! are left out.
//!
//! A page has [`LINES`] lines, its headings included (LINECOUNT's
//! default), and a form feed comes between pages. The first page of a
//! configuration report has four heading lines (the time, Ferrite's IOCP,
//! the report and the page; where the report comes from; ID1; ID2); a
//! continuation page and the listing have the first alone. Then the
//! column titles, on every page.

use toml::value::Datetime;

use crate::iocp::{
    ChannelPath, ChannelType, ControlUnit, Iocds, Message, Protocol, Severity, Shared,
};

/// The lines of a page, its headings included.
pub const LINES: usize = 55;

/// What the reports are of.
#[derive(Clone, Copy, Debug)]
pub enum Input<'a> {
    /// A source as read: `ferrite iocp <file> --report` and the build.
    Cards,
    /// A slot's stored IOCDS, written at `written`: `ferrite iocp report`.
    Slot {
        /// The slot, such as `A0`.
        slot: &'a str,
        /// The header's `at`.
        written: &'a Datetime,
    },
}

/// The headings' parts.
#[derive(Clone, Copy, Debug)]
pub struct Heading<'a> {
    /// The version of Ferrite, as `0.9.0`.
    pub version: &'a str,
    /// When the reports are made, in UTC.
    pub at: &'a Datetime,
    /// What they are of.
    pub input: Input<'a>,
}

/// `TIME hh.mm DATE yy.ddd`, the date in the Julian form of the reports.
pub fn time_and_date(at: &Datetime) -> String {
    let (hour, minute) = at.time.map_or((0, 0), |t| (t.hour, t.minute));
    let (yy, ddd) = at.date.map_or((0, 0), |d| {
        let leap = (d.year % 4 == 0 && d.year % 100 != 0) || d.year % 400 == 0;
        let before: [u16; 12] = [0, 31, 59, 90, 120, 151, 181, 212, 243, 273, 304, 334];
        let month = usize::from(d.month.clamp(1, 12)) - 1;
        let ddd = before[month] + u16::from(d.day) + u16::from(leap && month > 1);
        (d.year % 100, ddd)
    });
    format!("TIME {hour:02}.{minute:02} DATE {yy:02}.{ddd:03}")
}

/// The reports: the listing of `source` with its `messages`, if given,
/// then those of `iocds`, if there is one; each begins a page.
pub fn report(
    heading: &Heading<'_>,
    source: Option<(&str, &[Message])>,
    iocds: Option<&Iocds>,
) -> String {
    let mut pages = Pages {
        heading,
        out: String::new(),
    };
    if let Some((text, messages)) = source {
        pages.write(
            "STATEMENT LISTING, IGNORE=YES",
            None,
            &LISTING,
            &listing(text, messages),
        );
    }
    if let Some(io) = iocds {
        pages.write("CHPID SUMMARY REPORT", Some(io), &SUMMARY, &summary(io));
        pages.write("I/O DEVICE REPORT", Some(io), &DEVICES, &devices(io));
        pages.write("CHPID REPORT", Some(io), &CHPIDS, &chpids(io));
    }
    pages.out
}

/// A column: its width and its title's two lines.
type Column = (usize, &'static str, &'static str);

const LISTING: [Column; 2] = [(6, "LINE", ""), (80, "STATEMENT", "")];

const SUMMARY: [Column; 5] = [
    (5, "CHPID", ""),
    (7, "CHANNEL", "NUMBER"),
    (7, "CHANNEL", "SET"),
    (5, "MODE", ""),
    (4, "SIDE", ""),
];

const DEVICES: [Column; 12] = [
    (6, "DEVICE", "NUMBER"),
    (4, "UNIT", "ADDR"),
    (6, "DEVICE", "TYPE"),
    (5, "MODEL", ""),
    (7, "TIMEOUT", ""),
    (9, "CNTL UNIT", "NUMBER"),
    (8, "PROTOCOL", ""),
    (5, "CHPID", ""),
    (4, "SIDE", ""),
    (8, "370 CHAN", "SET"),
    (8, "370 CHAN", "ADDR"),
    (12, "370 SUB-CHAN", "ASSIGNED"),
];

const CHPIDS: [Column; 12] = [
    (5, "CHPID", ""),
    (4, "370", "CHAN"),
    (4, "370", "SET"),
    (4, "SIDE", ""),
    (5, "MODE", ""),
    (9, "CNTL UNIT", "NUMBER"),
    (9, "CNTL UNIT", "TYPE"),
    (18, "PROTOCOL", ""),
    (9, "UNIT ADDR", "RANGE"),
    (6, "DEVICE", "NUMBER"),
    (4, "UNIT", "ADDR"),
    (10, "DEVICE", "TYPE-MODEL"),
];

/// A line of `columns` from `values`, each padded to its column's width.
fn row(columns: &[Column], values: &[&str]) -> String {
    let mut line = String::new();
    for (i, (&(width, _, _), value)) in columns.iter().zip(values).enumerate() {
        if i > 0 {
            line.push(' ');
        }
        line.push_str(&format!("{value:<width$}"));
    }
    line.trim_end().to_string()
}

/// The pages written so far.
struct Pages<'a> {
    heading: &'a Heading<'a>,
    out: String,
}

impl Pages<'_> {
    /// Writes a report, beginning a page: its headings, four on the
    /// first page of a configuration report, its column titles on every
    /// page, then `body`.
    fn write(&mut self, title: &str, iocds: Option<&Iocds>, columns: &[Column], body: &[String]) {
        let mut lines = body.iter().peekable();
        let mut page = 0;
        loop {
            page += 1;
            if !self.out.is_empty() {
                self.out.push('\x0c');
            }
            let mut head = vec![format!(
                "{}   FERRITE IOCP {}   {title}   PAGE {page:03}",
                time_and_date(self.heading.at),
                self.heading.version
            )];
            if let (1, Some(io)) = (page, iocds) {
                let message = |n: usize| io.messages.get(n).map_or("", String::as_str);
                head.push(
                    match self.heading.input {
                        Input::Cards => "REPORT SOURCE IS CARD INPUT".to_string(),
                        Input::Slot { slot, .. } => format!("REPORT SOURCE IS IOCDS {slot}"),
                    } + "   MODIFIED BY SCREEN INPUT=NO   ACTIVE=NA   UPDATED=NA",
                );
                head.push(match self.heading.input {
                    Input::Cards => format!("ID1= {}", message(0)),
                    Input::Slot { written, .. } => format!(
                        "ID1= {:<64}   WRITTEN ON: {}",
                        message(0),
                        time_and_date(written)
                    ),
                });
                head.push(format!("ID2= {}", message(1)));
            }
            head.push(String::new());
            head.push(row(
                columns,
                &columns.iter().map(|c| c.1).collect::<Vec<_>>(),
            ));
            if columns.iter().any(|c| !c.2.is_empty()) {
                head.push(row(
                    columns,
                    &columns.iter().map(|c| c.2).collect::<Vec<_>>(),
                ));
            }
            head.push(String::new());
            let mut n = head.len();
            for line in head {
                self.out.push_str(line.trim_end());
                self.out.push('\n');
            }
            while n < LINES {
                let Some(line) = lines.next() else {
                    return;
                };
                self.out.push_str(line);
                self.out.push('\n');
                n += 1;
            }
            if lines.peek().is_none() {
                return;
            }
        }
    }
}

/// The listing: each card as read with its line number, each message
/// under the statement it refers to (after the statement's last card),
/// those after all input at the end, then the totals.
fn listing(source: &str, messages: &[Message]) -> Vec<String> {
    let note = |m: &Message| {
        let kind = match m.severity {
            Severity::Warning => "**WARNING**",
            Severity::Error => "**ERROR**",
        };
        format!("       {} {kind} {}", m.id, m.text)
    };
    let mut out = Vec::new();
    let mut first = 0;
    for (i, card) in source.lines().enumerate() {
        let line = i + 1;
        if first == 0 {
            first = line;
        }
        out.push(format!("{line:>6} {}", card.trim_end()));
        // A card goes on when column 72 is not blank.
        let continued = card.chars().nth(71).is_some_and(|c| c != ' ');
        if !continued {
            out.extend(messages.iter().filter(|m| m.line == first).map(note));
            first = 0;
        }
    }
    // A statement still open at the end, and the checks after all input.
    out.extend(
        messages
            .iter()
            .filter(|m| m.line == 0 || (first != 0 && m.line == first))
            .map(note),
    );
    let warnings = messages
        .iter()
        .filter(|m| m.severity == Severity::Warning)
        .count();
    out.push(String::new());
    out.push(format!(
        "TOTAL MESSAGES: {:04}   WARNING MESSAGES: {warnings:04}   ERROR MESSAGES: {:04}",
        messages.len(),
        messages.len() - warnings
    ));
    out
}

/// Side A has the CHPIDs below X'40' (GC28-1027-7 chapter 5).
fn side(chpid: u8) -> &'static str {
    if chpid < 0x40 { "A" } else { "B" }
}

fn mode(kind: ChannelType) -> &'static str {
    match kind {
        ChannelType::BY => "BYTE",
        ChannelType::BL => "BLOCK",
    }
}

/// A path's channel number and set, `N/A` without a channel number.
fn channel(path: Option<&ChannelPath>) -> (String, String) {
    match path.and_then(|p| Some((p.channel?, p.set))) {
        Some((c, s)) => (format!("{c:X}"), s.to_string()),
        None => ("N/A".to_string(), "N/A".to_string()),
    }
}

fn sorted_paths(io: &Iocds) -> Vec<&ChannelPath> {
    let mut paths: Vec<&ChannelPath> = io.paths.iter().collect();
    paths.sort_by_key(|p| p.chpid);
    paths
}

fn control_unit(io: &Iocds, number: u16) -> Option<&ControlUnit> {
    io.control_units.iter().find(|c| c.number == number)
}

/// The CHPID summary: a line for each channel path.
fn summary(io: &Iocds) -> Vec<String> {
    let mut out: Vec<String> = sorted_paths(io)
        .into_iter()
        .map(|p| {
            let (c, s) = channel(Some(p));
            row(
                &SUMMARY,
                &[
                    &format!("{:02X}", p.chpid),
                    &c,
                    &s,
                    mode(p.kind),
                    side(p.chpid),
                ],
            )
        })
        .collect();
    out.push(String::new());
    out.push(format!("TOTAL CHANNEL PATHS: {:04}", io.paths.len()));
    out
}

/// The I/O device report: a line for each control unit and channel path
/// of a device, by device number, the device's own columns on its first.
fn devices(io: &Iocds) -> Vec<String> {
    let mut out = Vec::new();
    let mut by_set = [0usize; 2];
    let mut devices: Vec<_> = io.devices.iter().collect();
    devices.sort_by_key(|d| d.number);
    for d in devices {
        if d.address.is_some() {
            by_set[usize::from(d.set.min(1))] += 1;
        }
        let unit = d.address.unwrap_or(d.number) & 0xFF;
        let mut first = true;
        for &number in &d.control_units {
            let Some(cu) = control_unit(io, number) else {
                continue;
            };
            for &chpid in &cu.paths {
                let path = io.paths.iter().find(|p| p.chpid == chpid);
                let (c, s) = channel(path);
                let address = if c == "N/A" {
                    c.clone()
                } else {
                    format!("{}{unit:02X}", c)
                };
                let own = if first {
                    [
                        format!("{:03X}", d.number),
                        format!("{unit:02X}"),
                        d.unit.clone(),
                        d.model.clone().unwrap_or_default(),
                        if d.timeout { "YES" } else { "NO" }.to_string(),
                    ]
                } else {
                    Default::default()
                };
                first = false;
                let protocol = match cu.protocol {
                    Protocol::D => "D",
                    Protocol::S => "S",
                    Protocol::S4 => "S4",
                };
                let shared = match cu.shared {
                    Shared::N => "UNSHARED",
                    Shared::Y => "SHARED",
                    Shared::YB => "SHARED BLOCK",
                };
                out.push(row(
                    &DEVICES,
                    &[
                        &own[0],
                        &own[1],
                        &own[2],
                        &own[3],
                        &own[4],
                        &format!("{:03X}", cu.number),
                        protocol,
                        &format!("{chpid:02X}"),
                        side(chpid),
                        &s,
                        &address,
                        shared,
                    ],
                ));
            }
        }
    }
    out.push(String::new());
    out.push("TOTALS FOR DEVICES AND CONTROL UNITS:".to_string());
    for (set, n) in by_set.iter().enumerate() {
        out.push(format!("370 MODE--CHANNEL SET {set}: {n:04} DEVICES"));
    }
    out.push(format!(
        "{:04} DEVICES, {:04} CONTROL UNITS",
        io.devices.len(),
        io.control_units.len()
    ));
    out
}

/// The CHPID report: each channel path, under it each of its control
/// units, under each the unit-address ranges, then the devices.
fn chpids(io: &Iocds) -> Vec<String> {
    let mut out = Vec::new();
    for p in sorted_paths(io) {
        let (c, s) = channel(Some(p));
        out.push(row(
            &CHPIDS,
            &[
                &format!("{:02X}", p.chpid),
                &c,
                &s,
                side(p.chpid),
                mode(p.kind),
            ],
        ));
        let mut units: Vec<&ControlUnit> = io
            .control_units
            .iter()
            .filter(|cu| cu.paths.contains(&p.chpid))
            .collect();
        units.sort_by_key(|cu| cu.number);
        for cu in units {
            let protocol = match cu.protocol {
                Protocol::D => "D.C. INTERLOCK",
                Protocol::S => "DATA STREAMING",
                Protocol::S4 => "DATA STREAMING 4.5",
            };
            let blank = ["", "", "", "", ""];
            let mut values: Vec<&str> = blank.to_vec();
            let number = format!("{:03X}", cu.number);
            values.extend([number.as_str(), cu.unit.as_str(), protocol]);
            out.push(row(&CHPIDS, &values));
            for &(first, count) in &cu.unit_addresses {
                let last = u16::from(first) + count.max(1) - 1;
                let range = format!("{first:02X}-{last:02X}");
                let mut values: Vec<&str> = ["", "", "", "", "", "", "", ""].to_vec();
                values.push(&range);
                out.push(row(&CHPIDS, &values));
            }
            let mut devices: Vec<_> = io
                .devices
                .iter()
                .filter(|d| d.control_units.contains(&cu.number))
                .collect();
            devices.sort_by_key(|d| d.number);
            for d in devices {
                let number = format!("{:03X}", d.number);
                let unit = format!("{:02X}", d.address.unwrap_or(d.number) & 0xFF);
                let kind = match &d.model {
                    Some(m) => format!("{}-{m}", d.unit),
                    None => d.unit.clone(),
                };
                let mut values: Vec<&str> = ["", "", "", "", "", "", "", "", ""].to_vec();
                values.extend([number.as_str(), unit.as_str(), kind.as_str()]);
                out.push(row(&CHPIDS, &values));
            }
        }
    }
    out.push(String::new());
    out.push(format!(
        "TOTAL CHANNEL PATHS: {:04}   CONTROL UNITS: {:04}   DEVICES: {:04}",
        io.paths.len(),
        io.control_units.len(),
        io.devices.len()
    ));
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::iocp;

    #[test]
    fn julian_dates() {
        let at = |s: &str| s.parse::<Datetime>().unwrap();
        assert_eq!(
            time_and_date(&at("2026-12-12T09:30:00Z")),
            "TIME 09.30 DATE 26.346"
        );
        assert_eq!(
            time_and_date(&at("2024-03-01T23:59:59Z")),
            "TIME 23.59 DATE 24.061"
        );
        assert_eq!(
            time_and_date(&at("2100-03-01T00:00:00Z")),
            "TIME 00.00 DATE 00.060"
        );
        assert_eq!(
            time_and_date(&at("2000-12-31T00:00:00Z")),
            "TIME 00.00 DATE 00.366"
        );
    }

    /// The reports of a configuration with a device on two control units
    /// and a device not on its primary channel (ICP054I), against a file
    /// of our own making; `FERRITE_BLESS=1` writes it anew.
    #[test]
    fn the_golden_report() {
        let source = include_str!("../tests/data/report.iocp");
        let (iocds, messages) = iocp::compile(source);
        assert_eq!(
            messages.iter().map(|m| m.id).collect::<Vec<_>>(),
            ["ICP054I", "ICP054I"],
            "{messages:?}"
        );
        let iocds = iocds.unwrap();
        let at = "2026-12-12T09:30:00Z".parse::<Datetime>().unwrap();
        let heading = Heading {
            version: "0.9.0",
            at: &at,
            input: Input::Cards,
        };
        let text = report(&heading, Some((source, &messages)), Some(&iocds));
        let path = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/data/report.txt");
        if std::env::var_os("FERRITE_BLESS").is_some() {
            std::fs::write(path, &text).unwrap();
        }
        assert_eq!(text, std::fs::read_to_string(path).unwrap());
        // Every page has at most LINES lines.
        for page in text.split('\x0c') {
            assert!(page.lines().count() <= LINES, "{page}");
        }
    }

    /// A long report goes on over pages, each with its first heading line
    /// and the column titles, numbered; the slot's first page has the
    /// time it was written.
    #[test]
    fn pages() {
        let mut source = String::from(
            "         ID    MSG1='PAGES',MSG2='MANY'\n         CHPID PATH=((00,0,0)),TYPE=BY\n         CHPID PATH=((01,1,0)),TYPE=BL\n",
        );
        source.push_str(
            "         CNTLUNIT CUNUMBR=000,PATH=00,SHARED=N,UNIT=2821,              X\n               UNITADD=((0C,1))\n         IODEVICE ADDRESS=00C,UNIT=2540R,CUNUMBR=000\n",
        );
        source.push_str(
            "         CNTLUNIT CUNUMBR=001,PATH=01,SHARED=N,UNIT=3274,              X\n               UNITADD=((00,64))\n",
        );
        source.push_str("         IODEVICE ADDRESS=(100,64),UNIT=3278,MODEL=2,CUNUMBR=001\n");
        let (iocds, messages) = iocp::compile(&source);
        assert_eq!(messages, []);
        let at = "2026-12-12T09:30:00Z".parse::<Datetime>().unwrap();
        let written = "2026-12-01T08:00:00Z".parse::<Datetime>().unwrap();
        let heading = Heading {
            version: "0.9.0",
            at: &at,
            input: Input::Slot {
                slot: "A1",
                written: &written,
            },
        };
        let text = report(&heading, None, iocds.as_ref());
        let pages: Vec<&str> = text.split('\x0c').collect();
        // The summary, the device report on two pages, the CHPID report
        // on two.
        assert_eq!(pages.len(), 5, "{text}");
        assert!(pages[0].starts_with(
            "TIME 09.30 DATE 26.346   FERRITE IOCP 0.9.0   CHPID SUMMARY REPORT   PAGE 001\n\
             REPORT SOURCE IS IOCDS A1   MODIFIED BY SCREEN INPUT=NO   ACTIVE=NA   UPDATED=NA\n\
             ID1= PAGES"
        ));
        assert!(pages[0].contains("WRITTEN ON: TIME 08.00 DATE 26.335\nID2= MANY\n"));
        assert!(pages[2].starts_with(
            "TIME 09.30 DATE 26.346   FERRITE IOCP 0.9.0   I/O DEVICE REPORT   PAGE 002\n\n\
             DEVICE UNIT DEVICE"
        ));
        for page in &pages {
            assert!(page.lines().count() <= LINES);
        }
        // GC28-1027's 55 lines, the headings included.
        assert_eq!(pages[1].lines().count(), 55);
    }
}
