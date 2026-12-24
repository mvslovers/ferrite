//! The IOCP for System/370 configurations (GC28-1027-7, "IOCP User's Guide
//! and Reference", 370/370-XA level, cited as [1027]): IOCP source in its
//! card format with the macros ID, CHPID, CNTLUNIT and IODEVICE, compiled
//! into an IOCDS with the S/370 view of the configuration.
//!
//! The checks report the IOCP message numbers of [1027] chapter 6; the
//! message texts are Ferrite's. Value errors without a message of their
//! own in this subset are reported as ICP128I. The source is processed as
//! with `IGNORE=YES`: the MVS SYSGEN keywords of IODEVICE (FEATURE, TCU,
//! ADAPTER, SETADDR, OPTCHAN) are ignored. A device is in the channel set
//! of its paths (D55): set 0 if it has a path there, else set 1, the set
//! of the second CPU of a multiprocessor.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

/// Checks UNIT= or MODEL= (`what`): 1 to `longest` letters and digits,
/// five for UNIT, two for MODEL (GC24-3964-3 p. 2-13; [1027] pp. 2-18,
/// 3-23). Longer is ICP121I, the operand field too long to process
/// ([1027] p. 6-11), checked first; another character, or none, ICP139I
/// (p. 6-16; D207 Q10).
fn unit_or_model(c: &mut Compiler, line: usize, what: &str, value: &str, longest: usize) -> bool {
    if value.len() > longest {
        c.error(
            "ICP121I",
            line,
            format!("{what} {value} is longer than {longest}"),
        );
        false
    } else if value.is_empty() || !value.chars().all(|ch| ch.is_ascii_alphanumeric()) {
        c.error(
            "ICP139I",
            line,
            format!("{what} must be letters and digits"),
        );
        false
    } else {
        true
    }
}

/// The type of a channel path ([1027] pp. 2-6 to 2-9).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ChannelType {
    /// Block multiplexer (`TYPE=BL`).
    BL,
    /// Byte multiplexer (`TYPE=BY`).
    BY,
}

/// A channel path.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChannelPath {
    /// The CHPID.
    pub chpid: u8,
    /// The S/370 channel number; without one the path is for 370-XA only.
    pub channel: Option<u8>,
    /// The channel set, 0 or 1.
    pub set: u8,
    /// The type.
    pub kind: ChannelType,
}

/// The SHARED value of a control unit ([1027] p. 2-12).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Shared {
    /// One subchannel per device.
    N,
    /// One shared subchannel per path, selector mode.
    Y,
    /// One shared subchannel per path, block multiplexer mode.
    YB,
}

/// The PROTOCL value of a control unit ([1027] p. 2-12).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Protocol {
    /// Direct-coupled interlock, the default.
    #[default]
    D,
    /// Data streaming.
    S,
    /// Data streaming at 4.5 megabytes per second.
    S4,
}

/// A control unit.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ControlUnit {
    /// CUNUMBR.
    pub number: u16,
    /// The CHPIDs of its paths.
    pub paths: Vec<u8>,
    /// SHARED.
    pub shared: Shared,
    /// PROTOCL: all the control units of a device have the same (ICP246I).
    #[serde(default)]
    pub protocol: Protocol,
    /// UNIT.
    pub unit: String,
    /// UNITADD: (first unit address, count).
    pub unit_addresses: Vec<(u8, u16)>,
}

/// A device.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Device {
    /// ADDRESS: the device number.
    pub number: u16,
    /// The S/370 address: the channel number of the lowest-numbered path
    /// and the unit address ([1027] pp. 2-17 to 2-20), in channel set
    /// [`Self::set`]; `None` if the device has no path with a channel
    /// number.
    pub address: Option<u16>,
    /// The channel set of the address: 0 if the device has a path with a
    /// channel number in set 0, else 1 (D55).
    #[serde(default)]
    pub set: u8,
    /// The S/370 addresses of the device's other channels in channel set
    /// [`Self::set`], ascending: each channel number of its paths but the
    /// lowest, and the unit address. In 370 mode the control program
    /// chooses the path, and a device on several channels answers at an
    /// address on each ("the alternate channel address 69A is generated in
    /// addition to the primary address", GC26-3792-8 p. 64; D211).
    #[serde(default)]
    pub alternates: Vec<u16>,
    /// UNIT.
    pub unit: String,
    /// MODEL.
    pub model: Option<String>,
    /// CUNUMBR.
    pub control_units: Vec<u16>,
    /// TIMEOUT.
    pub timeout: bool,
}

/// An IOCDS: the compiled configuration.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Iocds {
    /// The IOCDS name: the first 8 characters of MSG1.
    pub name: String,
    /// MSG1 and MSG2.
    pub messages: Vec<String>,
    /// The channel paths.
    pub paths: Vec<ChannelPath>,
    /// The control units.
    pub control_units: Vec<ControlUnit>,
    /// The devices, by device number.
    pub devices: Vec<Device>,
}

impl Iocds {
    /// The channel type of S/370 channel `number` in channel set 0.
    pub fn channel_type(&self, number: u8) -> Option<ChannelType> {
        self.channel_type_in(0, number)
    }

    /// The channel type of S/370 channel `number` in channel set `set`.
    pub fn channel_type_in(&self, set: u8, number: u8) -> Option<ChannelType> {
        self.paths
            .iter()
            .find(|p| p.set == set && p.channel == Some(number))
            .map(|p| p.kind)
    }

    /// The channel sets of the S/370 paths of a device (its control units'
    /// paths with a channel number).
    pub fn path_sets(&self, d: &Device) -> BTreeSet<u8> {
        d.control_units
            .iter()
            .filter_map(|n| self.control_units.iter().find(|c| c.number == *n))
            .flat_map(|c| c.paths.iter())
            .filter_map(|p| self.paths.iter().find(|x| x.chpid == *p))
            .filter(|x| x.channel.is_some())
            .map(|x| x.set)
            .collect()
    }

    /// The CHPIDs of a device's control units' paths, ascending, each
    /// once (D242 Q5, the API's Device `paths`).
    pub fn chpids_of(&self, d: &Device) -> Vec<u8> {
        d.control_units
            .iter()
            .filter_map(|n| self.control_units.iter().find(|c| c.number == *n))
            .flat_map(|c| c.paths.iter().copied())
            .collect::<BTreeSet<u8>>()
            .into_iter()
            .collect()
    }

    /// The S/370 channel numbers of control unit `cu`'s paths in channel
    /// set `set`, ascending (D198 Q3, Q7).
    pub fn channels_of(&self, cu: u16, set: u8) -> Vec<u8> {
        let Some(c) = self.control_units.iter().find(|c| c.number == cu) else {
            return Vec::new();
        };
        c.paths
            .iter()
            .filter_map(|p| self.paths.iter().find(|x| x.chpid == *p))
            .filter(|x| x.set == set)
            .filter_map(|x| x.channel)
            .collect::<BTreeSet<u8>>()
            .into_iter()
            .collect()
    }

    /// The logical control unit of control unit `cu`, by number: it and
    /// the control units that share devices with it, directly or through
    /// another ([1027] p. 1-9: "Each group of two to four control units
    /// that share devices between them"; D198). A control unit that shares
    /// no device is one alone.
    pub fn logical_control_unit(&self, cu: u16) -> BTreeSet<u16> {
        let mut group = BTreeSet::from([cu]);
        loop {
            let more: BTreeSet<u16> = self
                .devices
                .iter()
                .filter(|d| d.control_units.iter().any(|n| group.contains(n)))
                .flat_map(|d| d.control_units.iter().copied())
                .filter(|n| !group.contains(n))
                .collect();
            if more.is_empty() {
                return group;
            }
            group.extend(more);
        }
    }
}

/// The medium the operator gives a device of a type (D242 Q6).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Takes {
    /// A deck into a card reader's hopper.
    Deck,
    /// A tape onto a drive.
    Tape,
}

/// The medium a device of the type `unit` takes; none for a type that
/// takes none (a disk's image is its configuration's, not mounted).
pub fn takes(unit: &str) -> Option<Takes> {
    match unit {
        "3505" | "2540R" | "2540" | "2501" => Some(Takes::Deck),
        "3420" | "3410" | "2401" | "2420" | "3480" => Some(Takes::Tape),
        _ => None,
    }
}

/// How serious a message is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Severity {
    /// The IOCDS is built (return code 4).
    Warning,
    /// No IOCDS is built (return code 8).
    Error,
}

/// A message of the compilation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Message {
    /// The IOCP message number, such as `ICP122I`.
    pub id: &'static str,
    /// The line of the source, from 1; 0 for checks after all input.
    pub line: usize,
    /// Warning or error.
    pub severity: Severity,
    /// What is wrong.
    pub text: String,
}

impl std::fmt::Display for Message {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let kind = match self.severity {
            Severity::Warning => "warning",
            Severity::Error => "error",
        };
        if self.line > 0 {
            write!(f, "{} line {}: {kind}: {}", self.id, self.line, self.text)
        } else {
            write!(f, "{}: {kind}: {}", self.id, self.text)
        }
    }
}

/// An operand value.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Value {
    Atom(String),
    Quoted(String),
    List(Vec<Value>),
}

impl Value {
    /// The elements: a list's, or the value alone (parentheses may be
    /// omitted around one value).
    fn items(&self) -> Vec<Value> {
        match self {
            Self::List(v) => v.clone(),
            v => vec![v.clone()],
        }
    }

    /// A list of tuples: `((a,b),(c,d))`, `(a,b)` for one tuple, or `a`.
    fn tuples(&self) -> Vec<Vec<Value>> {
        match self {
            Self::List(v) if v.iter().any(|e| matches!(e, Self::List(_))) => {
                v.iter().map(Value::items).collect()
            }
            Self::List(v) => vec![v.clone()],
            v => vec![vec![v.clone()]],
        }
    }

    fn atom(&self) -> Option<&str> {
        match self {
            Self::Atom(a) => Some(a),
            Self::List(v) if v.len() == 1 => v[0].atom(),
            _ => None,
        }
    }
}

/// A statement: its line, operation and operands.
#[derive(Debug)]
struct Statement {
    line: usize,
    operation: String,
    operands: Vec<(String, Value)>,
}

/// The compiler's state.
#[derive(Default)]
struct Compiler {
    messages: Vec<Message>,
    iocds: Iocds,
    seen_id: bool,
    seen_other: bool,
}

impl Compiler {
    fn report(&mut self, id: &'static str, line: usize, severity: Severity, text: String) {
        self.messages.push(Message {
            id,
            line,
            severity,
            text,
        });
    }

    fn error(&mut self, id: &'static str, line: usize, text: impl Into<String>) {
        self.report(id, line, Severity::Error, text.into());
    }

    fn warning(&mut self, id: &'static str, line: usize, text: impl Into<String>) {
        self.report(id, line, Severity::Warning, text.into());
    }
}

/// Splits the source into statements ([1027] Appendix A): columns 1-71,
/// continuation by a nonblank column 72 and in column 16 of the next
/// card, comment cards beginning with `*` or `.*`. A byte order mark that
/// a host's editor put before the first card is none of it.
fn statements(source: &str, c: &mut Compiler) -> Vec<Statement> {
    let cards: Vec<(usize, Vec<char>)> = source
        .trim_start_matches('\u{feff}')
        .lines()
        .enumerate()
        .map(|(i, l)| (i + 1, l.chars().collect()))
        .collect();
    let mut out = Vec::new();
    let mut i = 0;
    while i < cards.len() {
        let (line, card) = &cards[i];
        let (line, text, mut continued) = (*line, field(card, 0, 71), continues(card));
        i += 1;
        if text.trim().is_empty() {
            continue;
        }
        if text.starts_with('*') || text.starts_with(".*") {
            // A comment card and its continuations.
            while continued && i < cards.len() {
                continued = continues(&cards[i].1);
                i += 1;
            }
            continue;
        }
        // Name, operation, operands.
        let mut rest = text.as_str();
        if !rest.starts_with(' ') {
            let (name, tail) = rest.split_once(' ').unwrap_or((rest, ""));
            // Letters, digits and the national characters @, # and $, a
            // letter or national character first: [1027] B-4 names its
            // control units DA3830#7 to DA3830#9 (D198).
            let national = |ch: char| matches!(ch, '@' | '#' | '$');
            let valid = name.len() <= 8
                && name.starts_with(|ch: char| ch.is_ascii_alphabetic() || national(ch))
                && name
                    .chars()
                    .all(|ch| ch.is_ascii_alphanumeric() || national(ch));
            if !valid {
                c.error("ICP100I", line, format!("invalid name {name}"));
            }
            rest = tail;
        }
        let rest = rest.trim_start();
        let (operation, tail) = rest.split_once(' ').unwrap_or((rest, ""));
        let (mut operands, mut ended) = operand_field(tail.trim_start());
        while continued && i < cards.len() {
            let (cline, card) = &cards[i];
            i += 1;
            continued = continues(card);
            if !ended {
                if card.iter().take(15).any(|ch| *ch != ' ') {
                    c.error("ICP106I", *cline, "a continuation must begin in column 16");
                    break;
                }
                let (more, e) = operand_field(&field(card, 15, 71));
                operands += &more;
                ended = e;
            }
        }
        out.push(Statement {
            line,
            operation: operation.to_string(),
            operands: match parse_operands(&operands) {
                Some(o) => o,
                None => {
                    c.error("ICP128I", line, format!("invalid operands {operands}"));
                    Vec::new()
                }
            },
        });
    }
    out
}

/// Columns `from` (0-based) to `to`, padded.
fn field(card: &[char], from: usize, to: usize) -> String {
    (from..to)
        .map(|i| card.get(i).copied().unwrap_or(' '))
        .collect()
}

fn continues(card: &[char]) -> bool {
    card.get(71).is_some_and(|ch| *ch != ' ')
}

/// The operands of a card: up to the first blank outside apostrophes.
/// They end the statement unless they end with a comma or reach column
/// 71.
fn operand_field(text: &str) -> (String, bool) {
    let mut quoted = false;
    let mut out = String::new();
    for ch in text.chars() {
        if ch == '\'' {
            quoted = !quoted;
        }
        if ch == ' ' && !quoted {
            let ended = !out.ends_with(',');
            return (out, ended);
        }
        out.push(ch);
    }
    // The operands reach column 71: the statement goes on.
    (out, false)
}

/// `KEY=VALUE,...` into keywords and values.
fn parse_operands(text: &str) -> Option<Vec<(String, Value)>> {
    let chars: Vec<char> = text.chars().collect();
    let mut at = 0;
    let mut out = Vec::new();
    while at < chars.len() {
        let start = at;
        while at < chars.len() && chars[at] != '=' {
            at += 1;
        }
        if at == chars.len() {
            return None;
        }
        let key: String = chars[start..at].iter().collect();
        at += 1;
        let value = parse_value(&chars, &mut at)?;
        out.push((key.to_uppercase(), value));
        match chars.get(at) {
            None => break,
            Some(',') => at += 1,
            Some(_) => return None,
        }
    }
    Some(out)
}

fn parse_value(chars: &[char], at: &mut usize) -> Option<Value> {
    match chars.get(*at)? {
        '(' => {
            *at += 1;
            let mut items = Vec::new();
            loop {
                items.push(parse_value(chars, at)?);
                match chars.get(*at)? {
                    ',' => *at += 1,
                    ')' => {
                        *at += 1;
                        return Some(Value::List(items));
                    }
                    _ => return None,
                }
            }
        }
        '\'' => {
            *at += 1;
            let mut s = String::new();
            loop {
                match chars.get(*at)? {
                    '\'' if chars.get(*at + 1) == Some(&'\'') => {
                        s.push('\'');
                        *at += 2;
                    }
                    '\'' => {
                        *at += 1;
                        return Some(Value::Quoted(s));
                    }
                    ch => {
                        s.push(*ch);
                        *at += 1;
                    }
                }
            }
        }
        _ => {
            let start = *at;
            while *at < chars.len() && !matches!(chars[*at], ',' | '(' | ')') {
                *at += 1;
            }
            (*at > start)
                .then(|| Value::Atom(chars[start..*at].iter().collect::<String>().to_uppercase()))
        }
    }
}

/// A hexadecimal field of exactly `digits` digits ([1027] App. A).
fn hex(c: &mut Compiler, line: usize, v: Option<&Value>, digits: usize, what: &str) -> Option<u32> {
    let s = v.and_then(Value::atom);
    match s {
        Some(s) if s.len() == digits && s.chars().all(|ch| ch.is_ascii_hexdigit()) => {
            u32::from_str_radix(s, 16).ok()
        }
        Some(s) if s.chars().all(|ch| ch.is_ascii_hexdigit()) => {
            c.error(
                "ICP126I",
                line,
                format!("{what} {s} must have {digits} hexadecimal digits"),
            );
            None
        }
        _ => {
            c.error("ICP128I", line, format!("invalid {what}"));
            None
        }
    }
}

/// A decimal count of 1 to 256, 1 if omitted.
fn count(c: &mut Compiler, line: usize, v: Option<&Value>) -> Option<u16> {
    let Some(v) = v else {
        return Some(1);
    };
    match v.atom().and_then(|s| s.parse::<u16>().ok()) {
        Some(n) if (1..=256).contains(&n) => Some(n),
        _ => {
            c.error("ICP128I", line, "a count must be 1 to 256");
            None
        }
    }
}

/// The keywords of a statement, checked for duplicates, unknown and
/// missing keywords.
fn keywords(
    c: &mut Compiler,
    s: &Statement,
    known: &[&str],
    required: &[&str],
    ignored: &[&str],
) -> BTreeMap<String, Value> {
    let mut map = BTreeMap::new();
    for (k, v) in &s.operands {
        if ignored.contains(&k.as_str()) {
            continue;
        }
        if !known.contains(&k.as_str()) {
            c.error("ICP127I", s.line, format!("unknown keyword {k}"));
            continue;
        }
        if map.insert(k.clone(), v.clone()).is_some() {
            c.error("ICP123I", s.line, format!("duplicate keyword {k}"));
        }
    }
    for r in required {
        if !map.contains_key(*r) {
            c.error("ICP122I", s.line, format!("missing keyword {r}"));
        }
    }
    map
}

fn id(c: &mut Compiler, s: &Statement) {
    if c.seen_other {
        c.warning(
            "ICP103I",
            s.line,
            "ID is not the first statement; it is ignored",
        );
        return;
    }
    if c.seen_id {
        c.warning(
            "ICP104I",
            s.line,
            "a second ID statement; the first is used",
        );
        return;
    }
    c.seen_id = true;
    let k = keywords(c, s, &["MSG1", "MSG2"], &[], &[]);
    for key in ["MSG1", "MSG2"] {
        match k.get(key) {
            Some(Value::Quoted(m)) if (1..=64).contains(&m.len()) => {
                c.iocds.messages.push(m.clone());
            }
            Some(_) => c.error(
                "ICP128I",
                s.line,
                format!("{key} must be 1 to 64 characters in apostrophes"),
            ),
            None => {}
        }
    }
    if c.iocds.messages.is_empty() {
        c.error("ICP122I", s.line, "ID needs MSG1 or MSG2");
    }
    if let Some(Value::Quoted(m)) = k.get("MSG1") {
        c.iocds.name = m.chars().take(8).collect();
    }
}

/// CHPIDs that may be byte multiplexers ([1027] p. 2-8).
fn byte_capable(chpid: u8) -> bool {
    matches!(chpid, 0x00..=0x03 | 0x10..=0x13 | 0x40..=0x43 | 0x50..=0x53)
}

fn chpid(c: &mut Compiler, s: &Statement) {
    let k = keywords(c, s, &["PATH", "TYPE"], &["PATH", "TYPE"], &[]);
    let kind = match k.get("TYPE").and_then(Value::atom) {
        Some("BL") => ChannelType::BL,
        Some("BY") => ChannelType::BY,
        Some(t) => {
            c.error("ICP128I", s.line, format!("TYPE={t} is not BL or BY"));
            return;
        }
        None => return,
    };
    let Some(path) = k.get("PATH") else {
        return;
    };
    for tuple in path.tuples() {
        let Some(chpid) = hex(c, s.line, tuple.first(), 2, "chpid") else {
            continue;
        };
        let chpid = chpid as u8;
        if !matches!(chpid & 0xF0, 0x00 | 0x10 | 0x20 | 0x40 | 0x50 | 0x60) || chpid & 0x0F > 7 {
            c.error(
                "ICP130I",
                s.line,
                format!("chpid {chpid:02X} does not exist"),
            );
            continue;
        }
        let channel = match tuple.get(1) {
            None => None,
            Some(v) => match hex(c, s.line, Some(v), 1, "channel number") {
                Some(n) => Some(n as u8),
                None => continue,
            },
        };
        let set = match tuple.get(2) {
            None => 0,
            Some(v) => match v.atom() {
                Some("0") => 0,
                Some("1") => 1,
                _ => {
                    c.error("ICP132I", s.line, "the channel set must be 0 or 1");
                    continue;
                }
            },
        };
        if kind == ChannelType::BY && !byte_capable(chpid) {
            c.error(
                "ICP203I",
                s.line,
                format!("chpid {chpid:02X} cannot be a byte multiplexer"),
            );
            continue;
        }
        if c.iocds.paths.iter().any(|p| p.chpid == chpid) {
            c.error(
                "ICP200I",
                s.line,
                format!("chpid {chpid:02X} defined twice"),
            );
            continue;
        }
        if let Some(n) = channel
            && c.iocds
                .paths
                .iter()
                .any(|p| p.set == set && p.channel == Some(n))
        {
            c.error(
                "ICP201I",
                s.line,
                format!("channel number {n:X} twice in channel set {set}"),
            );
            continue;
        }
        c.iocds.paths.push(ChannelPath {
            chpid,
            channel,
            set,
            kind,
        });
    }
}

fn cntlunit(c: &mut Compiler, s: &Statement) {
    let k = keywords(
        c,
        s,
        &["CUNUMBR", "PATH", "PROTOCL", "SHARED", "UNIT", "UNITADD"],
        &["CUNUMBR", "PATH", "SHARED", "UNIT", "UNITADD"],
        &[],
    );
    let Some(number) = hex(c, s.line, k.get("CUNUMBR"), 3, "CUNUMBR") else {
        return;
    };
    let number = number as u16;
    if c.iocds.control_units.iter().any(|u| u.number == number) {
        c.error(
            "ICP220I",
            s.line,
            format!("control unit {number:03X} defined twice"),
        );
        return;
    }
    let shared = match k.get("SHARED").and_then(Value::atom) {
        Some("N") => Shared::N,
        Some("Y") => Shared::Y,
        Some("YB") => Shared::YB,
        Some(v) => {
            c.error("ICP128I", s.line, format!("SHARED={v} is not Y, YB or N"));
            return;
        }
        None => return,
    };
    let protocol = match k.get("PROTOCL").and_then(Value::atom) {
        None | Some("D") => Protocol::D,
        Some("S") => Protocol::S,
        Some("S4") => Protocol::S4,
        Some(v) => {
            c.error("ICP128I", s.line, format!("PROTOCL={v} is not D, S or S4"));
            return;
        }
    };
    let streaming = protocol != Protocol::D;
    let unit = k
        .get("UNIT")
        .and_then(Value::atom)
        .unwrap_or_default()
        .to_string();
    if !unit_or_model(c, s.line, "UNIT", &unit, 5) {
        return;
    }
    let mut paths = Vec::new();
    for v in k.get("PATH").map(Value::items).unwrap_or_default() {
        let Some(p) = hex(c, s.line, Some(&v), 2, "chpid") else {
            return;
        };
        let p = p as u8;
        let Some(path) = c.iocds.paths.iter().find(|x| x.chpid == p).cloned() else {
            c.error("ICP202I", s.line, format!("chpid {p:02X} is not defined"));
            return;
        };
        if paths.contains(&p) {
            c.error("ICP222I", s.line, format!("chpid {p:02X} twice"));
            return;
        }
        if path.kind == ChannelType::BY && (shared != Shared::N || streaming) {
            c.error(
                "ICP223I",
                s.line,
                "a control unit on a byte multiplexer must be SHARED=N with PROTOCL=D",
            );
            return;
        }
        paths.push(p);
    }
    if paths.is_empty() || paths.len() > 4 {
        c.error("ICP128I", s.line, "a control unit has 1 to 4 paths");
        return;
    }
    let mut unit_addresses: Vec<(u8, u16)> = Vec::new();
    for t in k.get("UNITADD").map(Value::tuples).unwrap_or_default() {
        let Some(first) = hex(c, s.line, t.first(), 2, "unit address") else {
            return;
        };
        let Some(n) = count(c, s.line, t.get(1)) else {
            return;
        };
        if first + u32::from(n) > 0x100 {
            c.error(
                "ICP137I",
                s.line,
                format!("unit addresses from {first:02X} pass FF"),
            );
            return;
        }
        let first = first as u8;
        let overlaps = unit_addresses.iter().any(|&(a, m)| {
            u16::from(first) < u16::from(a) + m && u16::from(a) < u16::from(first) + n
        });
        if overlaps {
            c.error("ICP224I", s.line, "unit address ranges overlap");
            return;
        }
        unit_addresses.push((first, n));
    }
    if unit_addresses.is_empty() || unit_addresses.len() > 8 {
        c.error("ICP128I", s.line, "UNITADD has 1 to 8 ranges");
        return;
    }
    c.iocds.control_units.push(ControlUnit {
        number,
        paths,
        shared,
        protocol,
        unit,
        unit_addresses,
    });
}

fn iodevice(c: &mut Compiler, s: &Statement) {
    let k = keywords(
        c,
        s,
        &[
            "ADDRESS", "CUNUMBR", "MODEL", "PATH", "TIMEOUT", "UNIT", "UNITADD",
        ],
        &["ADDRESS", "CUNUMBR", "UNIT"],
        &["FEATURE", "TCU", "ADAPTER", "SETADDR", "OPTCHAN"],
    );
    let Some(address) = k.get("ADDRESS") else {
        return;
    };
    let items = address.items();
    let Some(first) = hex(c, s.line, items.first(), 3, "ADDRESS") else {
        return;
    };
    let Some(n) = count(c, s.line, items.get(1)) else {
        return;
    };
    let unit = k
        .get("UNIT")
        .and_then(Value::atom)
        .unwrap_or_default()
        .to_string();
    if !unit_or_model(c, s.line, "UNIT", &unit, 5) {
        return;
    }
    let model = match k.get("MODEL") {
        None => None,
        Some(v) => {
            let m = v.atom().unwrap_or_default();
            if !unit_or_model(c, s.line, "MODEL", m, 2) {
                return;
            }
            Some(m.to_string())
        }
    };
    let timeout = match k.get("TIMEOUT").and_then(Value::atom) {
        None | Some("Y") => true,
        Some("N") => false,
        Some(v) => {
            c.error("ICP128I", s.line, format!("TIMEOUT={v} is not Y or N"));
            return;
        }
    };
    let unitadd = match k.get("UNITADD") {
        None => None,
        Some(v) => match hex(c, s.line, Some(v), 2, "UNITADD") {
            Some(u) => Some(u as u8),
            None => return,
        },
    };
    let mut cus = Vec::new();
    for v in k.get("CUNUMBR").map(Value::items).unwrap_or_default() {
        let Some(cu) = hex(c, s.line, Some(&v), 3, "CUNUMBR") else {
            return;
        };
        let cu = cu as u16;
        if !c.iocds.control_units.iter().any(|u| u.number == cu) {
            c.error(
                "ICP225I",
                s.line,
                format!("control unit {cu:03X} is not defined"),
            );
            return;
        }
        if cus.contains(&cu) {
            c.error("ICP242I", s.line, format!("control unit {cu:03X} twice"));
            return;
        }
        cus.push(cu);
    }
    if cus.is_empty() || cus.len() > 4 {
        c.error("ICP128I", s.line, "a device has 1 to 4 control units");
        return;
    }
    // A device on more than one control unit: the same protocol and
    // SHARED on each, and no two on one channel path ([1027] pp. 2-5,
    // 2-18; D198).
    let units: Vec<&ControlUnit> = cus
        .iter()
        .filter_map(|n| c.iocds.control_units.iter().find(|u| u.number == *n))
        .collect();
    if units
        .iter()
        .any(|u| (u.protocol, u.shared) != (units[0].protocol, units[0].shared))
    {
        c.error(
            "ICP246I",
            s.line,
            "the control units of a device differ in PROTOCL or SHARED",
        );
        return;
    }
    let mut seen = BTreeSet::new();
    if units
        .iter()
        .flat_map(|u| u.paths.iter())
        .any(|p| !seen.insert(*p))
    {
        c.error(
            "ICP247I",
            s.line,
            "two control units of a device are on one chpid",
        );
        return;
    }
    if unitadd.is_none() && (first & 0xFF) + u32::from(n) > 0x100 {
        c.error("ICP137I", s.line, "the unit addresses pass FF");
        return;
    }
    for i in 0..u32::from(n) {
        let number = (first + i) as u16;
        if number > 0xFFF {
            c.error("ICP128I", s.line, "device numbers pass FFF");
            return;
        }
        if c.iocds.devices.iter().any(|d| d.number == number) {
            c.error(
                "ICP240I",
                s.line,
                format!("device {number:03X} defined twice"),
            );
            return;
        }
        let ua = match unitadd {
            Some(u) => u.wrapping_add(i as u8),
            None => number as u8,
        };
        if unitadd.is_some_and(|u| u != number as u8) {
            c.warning(
                "ICP055I",
                s.line,
                format!("device {number:03X} has unit address {ua:02X}"),
            );
        }
        let mut paths = BTreeSet::new();
        for cu in &cus {
            let u = c
                .iocds
                .control_units
                .iter()
                .find(|u| u.number == *cu)
                .unwrap()
                .clone();
            let inside = u
                .unit_addresses
                .iter()
                .any(|&(a, m)| u16::from(ua) >= u16::from(a) && u16::from(ua) < u16::from(a) + m);
            if !inside {
                c.error(
                    "ICP244I",
                    s.line,
                    format!("unit address {ua:02X} of device {number:03X} is not in the range of control unit {cu:03X}"),
                );
                return;
            }
            if !timeout
                && u.paths.iter().any(|p| {
                    c.iocds
                        .paths
                        .iter()
                        .any(|x| x.chpid == *p && x.kind == ChannelType::BY)
                })
            {
                c.error("ICP243I", s.line, "TIMEOUT=N on a byte multiplexer");
                return;
            }
            paths.extend(u.paths.iter().copied());
        }
        // The S/370 address: the lowest channel number of the device's
        // paths in channel set 0, and the unit address; without a path in
        // set 0, of its paths in set 1 (D55).
        let lowest = |set: u8| {
            paths
                .iter()
                .filter_map(|p| c.iocds.paths.iter().find(|x| x.chpid == *p))
                .filter(|x| x.set == set)
                .filter_map(|x| x.channel)
                .min()
        };
        let (set, channel) = match (lowest(0), lowest(1)) {
            (Some(ch), _) => (0, Some(ch)),
            (None, Some(ch)) => (1, Some(ch)),
            (None, None) => (0, None),
        };
        let address = channel.map(|ch| u16::from(ch) << 8 | u16::from(ua));
        // The other channels of the set: the alternate addresses (D211).
        let alternates: Vec<u16> = paths
            .iter()
            .filter_map(|p| c.iocds.paths.iter().find(|x| x.chpid == *p))
            .filter(|x| x.set == set)
            .filter_map(|x| x.channel)
            .filter(|ch| Some(*ch) != channel)
            .collect::<BTreeSet<u8>>()
            .into_iter()
            .map(|ch| u16::from(ch) << 8 | u16::from(ua))
            .collect();
        if let Some(ch) = channel
            && number >> 8 != u16::from(ch)
        {
            c.warning(
                "ICP054I",
                s.line,
                format!(
                    "device {number:03X} is on channel {ch:X}: S/370 address {:03X}",
                    address.unwrap()
                ),
            );
        }
        c.iocds.devices.push(Device {
            number,
            address,
            set,
            alternates,
            unit: unit.clone(),
            model: model.clone(),
            control_units: cus.clone(),
            timeout,
        });
    }
}

/// Whether a device of this UNIT is a card reader or a tape, one of which
/// every configuration needs for IPL ([1027] chapter 6, ICP300I).
pub fn reader_or_tape(unit: &str) -> bool {
    [
        "2540", "3505", "2501", "3420", "3480", "2401", "3410", "3411", "2400", "3400", "8809",
    ]
    .iter()
    .any(|u| unit.starts_with(u))
}

/// The checks after all input ([1027] chapter 6, ICP300I to ICP307I).
fn final_checks(c: &mut Compiler) {
    let io = &c.iocds;
    let mut messages = Vec::new();
    // A card reader or a tape is needed for IPL.
    if !io
        .devices
        .iter()
        .any(|d| d.address.is_some() && reader_or_tape(&d.unit))
    {
        messages.push((
            "ICP300I",
            "the configuration needs a card reader or a tape".to_string(),
        ));
    }
    for side in [0x00u8, 0x40] {
        let byte = io
            .paths
            .iter()
            .filter(|p| p.kind == ChannelType::BY && p.chpid & 0x40 == side)
            .count();
        if byte > 4 {
            messages.push((
                "ICP301I",
                "more than four byte multiplexer channels on a side".to_string(),
            ));
        }
    }
    for set in [0u8, 1] {
        let numbers: BTreeSet<u8> = io
            .paths
            .iter()
            .filter(|p| p.set == set)
            .filter_map(|p| p.channel)
            .collect();
        if let (Some(&lo), Some(&hi)) = (numbers.first(), numbers.last())
            && usize::from(hi - lo) + 1 != numbers.len()
        {
            messages.push((
                "ICP302I",
                format!("the channel numbers of channel set {set} are not consecutive"),
            ));
        }
    }
    // Unit addresses unique per path; at most 16 control units per path.
    for p in &io.paths {
        let cus: Vec<&ControlUnit> = io
            .control_units
            .iter()
            .filter(|u| u.paths.contains(&p.chpid))
            .collect();
        if cus.len() > 16 {
            messages.push((
                "ICP307I",
                format!("more than 16 control units on chpid {:02X}", p.chpid),
            ));
        }
        let mut seen = BTreeMap::new();
        for d in &io.devices {
            if !cus.iter().any(|u| d.control_units.contains(&u.number)) {
                continue;
            }
            let ua = d.address.map_or(d.number as u8, |a| a as u8);
            if let Some(other) = seen.insert(ua, d.number) {
                messages.push((
                    "ICP305I",
                    format!(
                        "devices {other:03X} and {:03X} have unit address {ua:02X} on chpid {:02X}",
                        d.number, p.chpid
                    ),
                ));
            }
        }
    }
    // A device on at most four channel paths in all ([1027] p. 2-5;
    // ICP306I).
    for d in &io.devices {
        let chpids: BTreeSet<u8> = d
            .control_units
            .iter()
            .filter_map(|n| io.control_units.iter().find(|u| u.number == *n))
            .flat_map(|u| u.paths.iter().copied())
            .collect();
        if chpids.len() > 4 {
            messages.push((
                "ICP306I",
                format!("device {:03X} is on more than four chpids", d.number),
            ));
        }
    }
    // The logical control units: at most four control units and four
    // channel paths, each occurrence counted ([1027] pp. 1-9, 1-11;
    // ICP310I), the control unit named the one that passes the limit.
    let mut done = BTreeSet::new();
    for u in &io.control_units {
        if done.contains(&u.number) {
            continue;
        }
        let group = io.logical_control_unit(u.number);
        let (mut units, mut paths) = (0, 0);
        for member in io
            .control_units
            .iter()
            .filter(|x| group.contains(&x.number))
        {
            units += 1;
            paths += member.paths.len();
            if units > 4 || paths > 4 {
                messages.push((
                    "ICP310I",
                    format!(
                        "control unit {:03X} makes its logical control unit more than four \
                         control units or channel paths",
                        member.number
                    ),
                ));
                break;
            }
        }
        done.extend(group);
    }
    for (id, text) in messages {
        c.error(id, 0, text);
    }
}

/// Compiles IOCP source into an IOCDS; the messages, with errors if no
/// IOCDS was built.
pub fn compile(source: &str) -> (Option<Iocds>, Vec<Message>) {
    let mut c = Compiler::default();
    let statements = statements(source, &mut c);
    if statements.is_empty() {
        c.error("ICP138I", 0, "no statements");
    }
    for s in &statements {
        match s.operation.as_str() {
            "ID" => id(&mut c, s),
            op => {
                c.seen_other = true;
                match op {
                    "CHPID" => chpid(&mut c, s),
                    "CNTLUNIT" => cntlunit(&mut c, s),
                    "IODEVICE" => iodevice(&mut c, s),
                    _ => c.error("ICP101I", s.line, format!("unknown statement {op}")),
                }
            }
        }
    }
    if !c.messages.iter().any(|m| m.severity == Severity::Error) {
        final_checks(&mut c);
    }
    c.iocds.devices.sort_by_key(|d| d.number);
    let ok = !c.messages.iter().any(|m| m.severity == Severity::Error);
    (ok.then_some(c.iocds), c.messages)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The configuration of Ferrite's test devices.
    const DECK: &str = concat!(
        "* Ferrite test configuration\n",
        "         ID    MSG1='FERRITE S370 TEST',MSG2='A ''TEST'''\n",
        "         CHPID PATH=((00,0,0)),TYPE=BY\n",
        "         CHPID PATH=((01,1,0),(02,2,0)),TYPE=BL\n",
        "         CNTLUNIT CUNUMBR=000,PATH=00,SHARED=N,UNIT=2821,              X\n",
        "               UNITADD=((0C,4))\n",
        "         CNTLUNIT CUNUMBR=001,PATH=00,SHARED=N,UNIT=3274,              X\n",
        "               UNITADD=((C0,32))\n",
        "         CNTLUNIT CUNUMBR=020,PATH=02,SHARED=N,UNIT=3830,              X\n",
        "               UNITADD=((30,8))\n",
        "         CNTLUNIT CUNUMBR=021,PATH=(02),SHARED=Y,UNIT=3803,            X\n",
        "               UNITADD=(50,8)\n",
        "         IODEVICE ADDRESS=00C,UNIT=2540R,CUNUMBR=000\n",
        "         IODEVICE ADDRESS=00E,UNIT=1403,CUNUMBR=000,FEATURE=UNVCHSET\n",
        "         IODEVICE ADDRESS=(0C0,32),UNIT=3278,MODEL=2,CUNUMBR=001\n",
        "         IODEVICE ADDRESS=(230,8),UNIT=3330,CUNUMBR=020\n",
        "         IODEVICE ADDRESS=(250,8),UNIT=3420,CUNUMBR=(021)\n",
    );

    #[test]
    fn compiles_a_configuration() {
        let (iocds, messages) = compile(DECK);
        assert_eq!(messages, []);
        let io = iocds.unwrap();
        assert_eq!(io.name, "FERRITE ");
        assert_eq!(io.messages[1], "A 'TEST'");
        assert_eq!(io.paths.len(), 3);
        assert_eq!(io.channel_type(0), Some(ChannelType::BY));
        assert_eq!(io.channel_type(2), Some(ChannelType::BL));
        assert_eq!(io.control_units[1].unit_addresses, [(0xC0, 32)]);
        assert_eq!(io.devices.len(), 2 + 32 + 8 + 8);
        let d = io.devices.iter().find(|d| d.number == 0x235).unwrap();
        assert_eq!((d.address, d.unit.as_str()), (Some(0x235), "3330"));
        let d = io.devices.iter().find(|d| d.number == 0x0C1).unwrap();
        assert_eq!(d.model.as_deref(), Some("2"));
    }

    #[test]
    fn a_device_is_in_the_channel_set_of_its_paths() {
        // Channel 1 in both sets: CHPID 01 in set 0, CHPID 11 in set 1
        // (D55). The control unit on CHPID 11 puts its devices in set 1,
        // at channel 1 of that set; the one on both CHPIDs keeps its
        // devices in set 0.
        // A control unit statement on two cards: the continuation mark
        // in column 72, the rest from column 16.
        let cu = |head: &str, tail: &str| format!("{head:<71}X\n{:15}{tail}\n", "");
        let deck = [
            "         ID    MSG1='SETS'\n".to_string(),
            "         CHPID PATH=((00,0,0)),TYPE=BY\n".to_string(),
            "         CHPID PATH=((01,1,0)),TYPE=BL\n".to_string(),
            "         CHPID PATH=((11,1,1)),TYPE=BL\n".to_string(),
            cu(
                "         CNTLUNIT CUNUMBR=000,PATH=00,SHARED=N,UNIT=2821,",
                "UNITADD=((0C,1))",
            ),
            cu(
                "         CNTLUNIT CUNUMBR=001,PATH=01,SHARED=N,UNIT=3880,",
                "UNITADD=((40,4))",
            ),
            cu(
                "         CNTLUNIT CUNUMBR=011,PATH=11,SHARED=N,UNIT=3880,",
                "UNITADD=((48,4))",
            ),
            cu(
                "         CNTLUNIT CUNUMBR=012,PATH=(01,11),SHARED=N,UNIT=3880,",
                "UNITADD=((50,2))",
            ),
            "         IODEVICE ADDRESS=00C,UNIT=2540R,CUNUMBR=000\n".to_string(),
            "         IODEVICE ADDRESS=(140,4),UNIT=3350,CUNUMBR=001\n".to_string(),
            "         IODEVICE ADDRESS=(148,4),UNIT=3350,CUNUMBR=011\n".to_string(),
            "         IODEVICE ADDRESS=(150,2),UNIT=3350,CUNUMBR=012\n".to_string(),
        ]
        .concat();
        let (iocds, messages) = compile(&deck);
        assert_eq!(messages, []);
        let io = iocds.unwrap();
        let device = |n: u16| io.devices.iter().find(|d| d.number == n).unwrap();
        assert_eq!((device(0x141).set, device(0x141).address), (0, Some(0x141)));
        assert_eq!((device(0x149).set, device(0x149).address), (1, Some(0x149)));
        assert_eq!((device(0x150).set, device(0x150).address), (0, Some(0x150)));
        assert_eq!(io.path_sets(device(0x149)), BTreeSet::from([1]));
        assert_eq!(io.path_sets(device(0x150)), BTreeSet::from([0, 1]));
        assert_eq!(io.channel_type_in(1, 1), Some(ChannelType::BL));
        assert_eq!(io.channel_type_in(1, 0), None);
    }

    /// A statement on cards: up to column 71, then continued from column
    /// 16 with a mark in column 72, split after a comma.
    fn cards(statement: &str) -> String {
        let mut out = String::new();
        let mut rest = statement;
        let mut width = 71;
        loop {
            if rest.len() <= width {
                out.push_str(&format!("{rest}\n"));
                return out;
            }
            let cut = rest[..width].rfind(',').unwrap() + 1;
            out.push_str(&format!("{:<w$}X\n{:15}", &rest[..cut], "", w = width));
            rest = &rest[cut..];
            width = 71 - 15;
        }
    }

    /// [1027] B-4's string switch (D198): the 3350s at 740 on control
    /// units 070 and 090, which answer the same unit addresses on channels
    /// 7 and 9; the MVS parameters OPTCHAN and FEATURE=(ALTCTRL) of the
    /// combined deck are ignored, and the names have B-4's national
    /// character. One logical control unit of 070 and 090; 091, which
    /// shares no device, is one alone.
    #[test]
    fn a_device_on_two_control_units() {
        let deck = [
            "         ID    MSG1='STRING SWITCH'",
            "         CHPID PATH=((00,0,0)),TYPE=BY",
            "         CHPID PATH=((01,1,0),(02,2,0),(03,3,0),(04,4,0)),TYPE=BL",
            "         CHPID PATH=((05,5,0),(06,6,0),(07,7,0),(10,8,0)),TYPE=BL",
            "         CHPID PATH=((12,9,0),(14,A,0),(21,B,0)),TYPE=BL",
            "         CNTLUNIT CUNUMBR=000,PATH=00,SHARED=N,UNIT=2821,UNITADD=((0C,1))",
            "DA3830#7 CNTLUNIT CUNUMBR=070,PATH=(07),PROTOCL=D,SHARED=N,UNIT=3830,UNITADD=((40,16))",
            "DA3830#8 CNTLUNIT CUNUMBR=090,PATH=(12),PROTOCL=D,SHARED=N,UNIT=3830,UNITADD=((40,16))",
            "DA3830#9 CNTLUNIT CUNUMBR=091,PATH=(14,21),PROTOCL=D,SHARED=N,UNIT=3830,UNITADD=((20,16))",
            "         IODEVICE ADDRESS=00C,UNIT=2540R,CUNUMBR=000",
            "STRINGSW IODEVICE ADDRESS=(740,4),CUNUMBR=(070,090),UNIT=3350,OPTCHAN=9,FEATURE=(ALTCTRL)",
            "         IODEVICE ADDRESS=(A20,4),CUNUMBR=091,UNIT=3350",
        ]
        .map(cards)
        .concat();
        let (iocds, messages) = compile(&deck);
        assert_eq!(messages, []);
        let io = iocds.unwrap();
        let d = io.devices.iter().find(|d| d.number == 0x741).unwrap();
        assert_eq!(d.control_units, [0x070, 0x090]);
        assert_eq!(
            (d.address, d.alternates.as_slice()),
            (Some(0x741), &[0x941][..])
        );
        assert_eq!(io.control_units[1].protocol, Protocol::D);
        assert_eq!(
            io.logical_control_unit(0x090),
            BTreeSet::from([0x070, 0x090])
        );
        assert_eq!(io.logical_control_unit(0x091), BTreeSet::from([0x091]));
    }

    /// [1027]'s rules for a device on more than one control unit (pp. 2-5,
    /// 2-18, 1-9; chapter 6; D198).
    #[test]
    fn the_rules_of_a_device_on_more_than_one_control_unit() {
        let messages = |units: &[&str], devices: &[&str]| -> Vec<(&'static str, String)> {
            let deck = [
                "         CHPID PATH=((00,0,0)),TYPE=BY",
                "         CHPID PATH=((01,1,0),(02,2,0),(03,3,0),(04,4,0),(05,5,0)),TYPE=BL",
                "         CNTLUNIT CUNUMBR=000,PATH=00,SHARED=N,UNIT=2821,UNITADD=0C",
            ]
            .iter()
            .chain(units)
            .chain(&["         IODEVICE ADDRESS=00C,UNIT=2540R,CUNUMBR=000"])
            .chain(devices)
            .map(|s| cards(s))
            .collect::<String>();
            compile(&deck)
                .1
                .into_iter()
                .map(|m| (m.id, m.text))
                .collect()
        };
        let ids = |units: &[&str], devices: &[&str]| -> Vec<&'static str> {
            messages(units, devices)
                .into_iter()
                .map(|(id, _)| id)
                .collect()
        };
        let unit = |n: &str, paths: &str, rest: &str| {
            format!("         CNTLUNIT CUNUMBR={n},PATH=({paths}),UNIT=3830,UNITADD=40,{rest}")
        };
        let device =
            |a: &str, cus: &str| format!("         IODEVICE ADDRESS={a},UNIT=3350,CUNUMBR=({cus})");
        let d140 = device("140", "010,020");
        let two = [unit("010", "01", "SHARED=N"), unit("020", "02", "SHARED=N")];
        assert_eq!(ids(&[&two[0], &two[1]], &[&d140]), Vec::<&str>::new());
        // ICP246I: another SHARED, or another protocol.
        let other = unit("020", "02", "SHARED=Y");
        assert_eq!(ids(&[&two[0], &other], &[&d140]), ["ICP246I"]);
        let other = unit("020", "02", "SHARED=N,PROTOCL=S");
        assert_eq!(ids(&[&two[0], &other], &[&d140]), ["ICP246I"]);
        // ICP247I: two of its control units on one channel path.
        let other = unit("020", "01,02", "SHARED=N");
        assert_eq!(ids(&[&two[0], &other], &[&d140]), ["ICP247I"]);
        // ICP306I: more than four channel paths in all; ICP310I too, as
        // its logical control unit has as many.
        let (a, b) = (
            unit("010", "01,02", "SHARED=N"),
            unit("020", "03,04,05", "SHARED=N"),
        );
        assert_eq!(ids(&[&a, &b], &[&d140]), ["ICP306I", "ICP310I"]);
        // ICP310I alone: two devices on three channel paths each, their
        // logical control unit on five, named at the control unit that
        // passes four.
        let c = unit("030", "04,05", "SHARED=N").replace("UNITADD=40", "UNITADD=41");
        let a = unit("010", "01,02", "SHARED=N");
        let b = unit("020", "03", "SHARED=N").replace("UNITADD=40", "UNITADD=((40,2))");
        let d141 = device("341", "020,030");
        assert_eq!(
            messages(&[&a, &b, &c], &[&d140, &d141]),
            [(
                "ICP310I",
                "control unit 030 makes its logical control unit more than four control units \
                 or channel paths"
                    .to_string()
            )]
        );
    }

    #[test]
    fn reports_errors() {
        let errors = |deck: &str| -> Vec<&'static str> {
            compile(deck).1.into_iter().map(|m| m.id).collect()
        };
        let base = "         CHPID PATH=((00,0)),TYPE=BY\n";
        assert_eq!(errors(""), ["ICP138I"]);
        assert_eq!(
            errors("         CHPID PATH=((08,0)),TYPE=BL\n"),
            ["ICP130I"]
        );
        assert_eq!(
            errors("         CHPID PATH=((05,0)),TYPE=BY\n"),
            ["ICP203I"]
        );
        assert_eq!(errors("         CHPID PATH=((0,0)),TYPE=BL\n"), ["ICP126I"]);
        assert_eq!(errors("         CHPID PATH=((00,0))\n"), ["ICP122I"]);
        assert_eq!(
            errors(&format!("{base}         CHPID PATH=((01,0)),TYPE=BL\n")),
            ["ICP201I"]
        );
        assert_eq!(
            errors(&format!(
                "{base} CNTLUNIT CUNUMBR=000,PATH=01,SHARED=N,UNIT=2821,UNITADD=0C\n"
            )),
            ["ICP202I"]
        );
        assert_eq!(
            errors(&format!(
                "{base} CNTLUNIT CUNUMBR=000,PATH=00,SHARED=Y,UNIT=2821,UNITADD=0C\n"
            )),
            ["ICP223I"]
        );
        let cu =
            format!("{base} CNTLUNIT CUNUMBR=000,PATH=00,SHARED=N,UNIT=2821,UNITADD=((0C,2))\n");
        assert_eq!(
            errors(&format!(
                "{cu}         IODEVICE ADDRESS=00F,UNIT=1403,CUNUMBR=000\n"
            )),
            ["ICP244I"]
        );
        assert_eq!(
            errors(&format!(
                "{cu}         IODEVICE ADDRESS=00C,UNIT=1403,CUNUMBR=001\n"
            )),
            ["ICP225I"]
        );
        assert_eq!(
            errors(&format!(
                "{cu}         IODEVICE ADDRESS=00C,UNIT=1403,CUNUMBR=000,BOGUS=1\n"
            )),
            ["ICP127I"]
        );
        // MODEL= of three characters is too long (ICP121I), one with
        // another character is ICP139I; both, ICP121I alone (D207 Q10).
        // UNIT= of six characters too.
        for (operands, id) in [
            ("UNIT=3344,MODEL=B2F", "ICP121I"),
            ("UNIT=3344,MODEL=B$", "ICP139I"),
            ("UNIT=3344,MODEL=B$F", "ICP121I"),
            ("UNIT=33444X", "ICP121I"),
            ("UNIT=33$4", "ICP139I"),
        ] {
            assert_eq!(
                errors(&format!(
                    "{cu}         IODEVICE ADDRESS=00C,{operands},CUNUMBR=000\n"
                )),
                [id],
                "{operands}"
            );
        }
        // Only a printer: no card reader or tape.
        assert_eq!(
            errors(&format!(
                "{cu}         IODEVICE ADDRESS=00D,UNIT=1403,CUNUMBR=000\n"
            )),
            ["ICP300I"]
        );
        // A continuation that does not begin in column 16.
        let deck = format!(
            "{base}{:<71}X\n  UNIT=2821,UNITADD=0C\n",
            "         CNTLUNIT CUNUMBR=000,PATH=00,SHARED=N,"
        );
        assert!(errors(&deck).contains(&"ICP106I"));
        // The first digit of the address is not the channel: a warning.
        let (iocds, messages) = compile(&format!(
            "{cu}         IODEVICE ADDRESS=10C,UNIT=2540R,CUNUMBR=000\n"
        ));
        assert_eq!(messages[0].id, "ICP054I");
        assert_eq!(iocds.unwrap().devices[0].address, Some(0x00C));
    }
}
