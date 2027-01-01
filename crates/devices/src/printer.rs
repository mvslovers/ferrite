//! The IBM 1403 printer on the 2821 control unit (GA24-3312-9, pp. 34-37,
//! 45-53, 58-59; GA24-3073-8), model N1, with or without the
//! universal-character-set feature.
//!
//! WRITE transfers up to 132 bytes, a line, presenting channel end, then
//! prints and moves the carriage as the command's modifier bits give, and
//! presents device end. Immediate space and skip present channel end at
//! initial selection and device end after the motion. The carriage tape
//! designates the lines of channels 1 to 12; a space that senses channel
//! 12 ends with unit exception, one that senses channel 9 with unit check
//! (sense bit 7; pinned to GA24-3312-9 p. 37: not on a skip). A code that
//! is not on the chain prints nothing in its position (GA24-3073-8, Data
//! Check (Sense Bit 4)): a blank in the print file ([`line_text`]).
//!
//! The UCS feature ([`Ucs`], D193; on the 1403-2, -3 and -N1, p. 45) holds
//! the codes of the train's 240 graphics in the UCS storage. The gate
//! X'EB', which must be the first command of a chain, conditions the
//! printer for one load; a load without it is rejected. Load X'FB' writes
//! the storage from its first position for the count, at most 240 bytes,
//! leaving the positions after it as they were; load X'F3' does the same
//! and sets folding, by which the compare ignores bits 0 and 1 until a
//! load X'FB' (p. 50). The gate presents channel end and device end at
//! once, a load channel end after its data and device end after it. A
//! write's code that is not in the storage prints nothing, and device end
//! comes with unit check and data check (sense bit 4), unless block data
//! check X'73' is in force; null and blank never give a data check, nor,
//! with folding, X'80' and X'C0' (pp. 45-47). Block data check and its
//! reset X'7B' present channel end and device end at once; they are
//! accepted alone, first in a chain, or after the chain's gate with no
//! write, skip, space or load since (p. 53). The conditioning ends when a
//! load, write, skip or space is accepted, not by a sense, a no-op, a block
//! or a reset of block (p. 50). Without the feature the UCS commands get
//! command reject (pp. 52, 53).
//!
//! Not ready ([`Output::set_ready`]), the printer ends every command but
//! Sense with unit check alone at initial selection and intervention
//! required (pp. 36-38); made ready, it presents device end alone, with
//! unit check if it is not ready again by then (p. 38).
//!
//! Model choices: the times of print and carriage motion follow the 1100
//! lines-per-minute model (p. 59; carriage p. 58.2). A skip to a channel
//! without a punch does not move the carriage. The field-engineering
//! commands (diagnostic data read X'02', p. 42) are not modelled and get
//! command reject. With UCS (N89): until a load writes it the storage
//! prints every code; the first load sets the positions it does not reach
//! to X'00'; a load whose count is not 240 gets incorrect length unless
//! SLI (p. 52 recommends SLI for fewer, and says nothing of more);
//! device end comes after a load
//! when a write without spacing would give it (35.7 ms); a data check does
//! not stop the carriage motion the write commands; an I/O-system reset
//! keeps the storage, folding, block data check and the conditioning, as
//! only power-off is named (p. 50), and ends the chain; a UCS parity error
//! (sense bit 5) does not occur.
//!
//! The 3211 on the 3811 and the 3203 are in [`ibm3211`]; all give their output as
//! [`Printed`] records and as text for a print file ([`Output`]).

use ferrite_ccw::{DataTransfer, Device, unit};

use crate::MILLISECOND;

pub mod ibm3211;
pub mod ibm3287;

/// Sense bit 0 (p. 36): command reject.
pub const COMMAND_REJECT: u8 = 0x80;
/// Sense bit 1 (pp. 36, 37): intervention required, the printer is not
/// ready.
pub const INTERVENTION_REQUIRED: u8 = 0x40;
/// Sense bit 4 (p. 37): data check, a code not in the UCS storage.
pub const DATA_CHECK: u8 = 0x08;
/// Sense bit 7 (p. 37): channel 9 sensed during the last space.
pub const CHANNEL_9: u8 = 0x01;

/// Print positions.
pub const LINE: usize = 132;
/// The positions of the UCS storage, one for each graphic of the train
/// (p. 50).
pub const UCS_STORAGE: usize = 240;

/// What the printer did, in order.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Printed {
    /// A line printed (EBCDIC), without the carriage moving.
    Line(Vec<u8>),
    /// The carriage spaced lines.
    Space(u8),
    /// The carriage skipped to a channel, moving the form that many lines.
    Skip {
        /// The channel.
        channel: u8,
        /// The lines moved.
        lines: usize,
    },
}

/// A printer whose output is taken as it prints, for a print file.
pub trait Output: Device {
    /// The output printed since the last call, as text: lines translated
    /// to ASCII, a new line for each line the form moved, a form feed for
    /// a skip to channel 1.
    fn take_text(&mut self) -> String;
    /// The operator makes the printer ready or not ready, as by its start
    /// and stop keys or at the end of the forms. Not ready, it refuses
    /// every command but Sense with unit check and intervention required;
    /// when it becomes ready, it presents device end alone.
    fn set_ready(&mut self, ready: bool);
}

/// A printed line as text: each code by its character of code page 037,
/// and a code with no printable character as a blank, trailing blanks
/// dropped. A 1403 prints nothing in the position of a code that is not
/// on its chain (GA24-3073-8, Data Check (Sense Bit 4); with UCS on the
/// 2821, GA24-3312-9 pp. 46-47: blank and null space); the 3211 prints a
/// code not on its train as a blank (GA24-3543-0 p. 14). Model choice:
/// the chain of the text is the 95 printable characters of the table.
pub fn line_text(line: &[u8]) -> String {
    let text: String = line
        .iter()
        .map(|&b| char::from(ferrite_media::ebcdic::printable(b).unwrap_or(b' ')))
        .collect();
    text.trim_end().to_string()
}

/// The output as text (see [`Output::take_text`] and [`line_text`]).
pub fn text(printed: &[Printed]) -> String {
    let mut s = String::new();
    for p in printed {
        match p {
            Printed::Line(l) => s += &line_text(l),
            Printed::Space(n) => (0..*n).for_each(|_| s.push('\n')),
            Printed::Skip { channel: 1, .. } => s.push('\x0C'),
            Printed::Skip { lines, .. } => (0..*lines).for_each(|_| s.push('\n')),
        }
    }
    s
}

/// The universal-character-set feature (pp. 45-53, D193).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Ucs {
    /// The UCS storage, the code of each of the train's graphics in order,
    /// once a load has written it.
    pub storage: Option<Vec<u8>>,
    /// Folding: the compare ignores bits 0 and 1.
    pub fold: bool,
    /// Block data check: a code not in the storage prints nothing without
    /// data check.
    pub block: bool,
    /// Conditioned by the gate for a load.
    pub gated: bool,
}

impl Ucs {
    /// Compares a line with the storage: each code found stays, as the
    /// graphic of its position (with folding, the code in the storage),
    /// each code not found prints nothing. Whether every code was found.
    fn print(&self, line: &mut [u8]) -> bool {
        let Some(storage) = &self.storage else {
            return true;
        };
        let mut all = true;
        for c in line.iter_mut() {
            let found = match *c {
                0x00 | 0x40 => continue,
                0x80 | 0xC0 if self.fold => {
                    *c = 0x40;
                    continue;
                }
                code if self.fold => storage.iter().copied().find(|t| t & 0x3F == code & 0x3F),
                code => storage.contains(&code).then_some(code),
            };
            match found {
                Some(t) => *c = t,
                None => {
                    *c = 0x40;
                    all = false;
                }
            }
        }
        all
    }
}

/// The printer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Printer {
    /// The output.
    pub printed: Vec<Printed>,
    /// The lines of the form, each with the channels punched in the
    /// carriage tape (bit n for channel n).
    pub tape: Vec<u16>,
    /// The current line, from 0.
    pub line: usize,
    /// The UCS feature, if the printer has it.
    pub ucs: Option<Ucs>,
    sense: u8,
    later: Option<(u64, u8)>,
    ready: bool,
    /// The printer became ready: to be presented as device end
    /// ([`Device::status`]).
    became_ready: bool,
    /// The next command is the first of its chain.
    first: bool,
    /// The chain began with the gate, and no write, skip, space or load
    /// came since (p. 53).
    after_gate: bool,
}

impl Default for Printer {
    /// A form of 66 lines with channel 1 on the first line and channel 12
    /// on line 60.
    fn default() -> Self {
        let mut tape = vec![0; 66];
        tape[0] = 1 << 1;
        tape[59] = 1 << 12;
        Self {
            printed: Vec::new(),
            tape,
            line: 0,
            ucs: None,
            sense: 0,
            later: None,
            ready: true,
            became_ready: false,
            first: true,
            after_gate: false,
        }
    }
}

/// The carriage action of bits 0-4 of a write or control command: space
/// 0 to 3 lines, or skip to channel 1 to 12 (p. 35).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Motion {
    Space(u8),
    Skip(u8),
}

fn motion(command: u8) -> Option<Motion> {
    match command >> 3 {
        a @ 0..=3 => Some(Motion::Space(a)),
        a @ 0x11..=0x1C => Some(Motion::Skip(a - 0x10)),
        _ => None,
    }
}

/// The time of a carriage motion of `lines` lines (p. 58.2): 6 ms for the
/// first, 5.0 ms for each up to 8, 2.3 ms for each after, and 15.7 ms of
/// settling.
fn carriage_time(lines: usize) -> u64 {
    if lines == 0 {
        return 0;
    }
    let tenths = 60 + 50 * (lines.min(8) - 1) as u64 + 23 * lines.saturating_sub(8) as u64 + 157;
    tenths * MILLISECOND / 10
}

/// Channel end to device end of a write (p. 59): 35.7 ms without spacing,
/// 38.7 ms with a single space; more lines add their carriage time.
fn write_time(lines: usize) -> u64 {
    let print = 357 * MILLISECOND / 10;
    match lines {
        0 => print,
        _ => print + 3 * MILLISECOND + carriage_time(lines) - carriage_time(1),
    }
}

impl Printer {
    /// A printer with the UCS feature, its storage not yet loaded.
    pub fn with_ucs() -> Self {
        Self {
            ucs: Some(Ucs::default()),
            ..Self::default()
        }
    }

    /// The sense byte.
    pub fn sense(&self) -> u8 {
        self.sense
    }

    /// A write, skip or space was accepted: it ends the gate's
    /// conditioning (p. 50) and what may follow the gate in the chain
    /// (p. 53).
    fn moved(&mut self) {
        if let Some(u) = &mut self.ucs {
            u.gated = false;
        }
        self.after_gate = false;
    }

    /// The UCS commands (pp. 50-53), or command reject without the feature.
    fn ucs_command(&mut self, command: u8, first: bool, data: &mut dyn DataTransfer) -> u8 {
        const END: u8 = unit::CHANNEL_END | unit::DEVICE_END;
        let after_gate = self.after_gate;
        let accepted = match (&mut self.ucs, command) {
            // Gate: first in the chain; again while conditioned, no change.
            (Some(u), 0xEB) if first => {
                u.gated = true;
                self.after_gate = true;
                END
            }
            // Load, without (X'FB') or with (X'F3') folding, after the gate.
            (Some(u), 0xFB | 0xF3) if u.gated => {
                let mut codes = vec![0; UCS_STORAGE];
                let n = data.fetch(&mut codes);
                let storage = u.storage.get_or_insert_with(|| vec![0; UCS_STORAGE]);
                storage[..n].copy_from_slice(&codes[..n]);
                u.fold = command == 0xF3;
                u.gated = false;
                self.after_gate = false;
                self.later = Some((write_time(0), unit::DEVICE_END));
                unit::CHANNEL_END
            }
            // Block data check and its reset.
            (Some(u), 0x73 | 0x7B) if first || after_gate => {
                u.block = command == 0x73;
                END
            }
            _ => 0,
        };
        if accepted == 0 {
            self.sense = COMMAND_REJECT;
            return unit::UNIT_CHECK;
        }
        accepted
    }

    /// Moves the carriage; the status bits of channel 12 and channel 9
    /// sensed during a space, and the number of lines moved.
    fn move_carriage(&mut self, m: Motion) -> (u8, usize) {
        let page = self.tape.len().max(1);
        match m {
            Motion::Space(0) => (0, 0),
            Motion::Space(n) => {
                let mut status = 0;
                for _ in 0..n {
                    self.line = (self.line + 1) % page;
                    let punched = self.tape[self.line];
                    if punched & (1 << 12) != 0 {
                        status |= unit::UNIT_EXCEPTION;
                    }
                    if punched & (1 << 9) != 0 {
                        self.sense |= CHANNEL_9;
                        status |= unit::UNIT_CHECK;
                    }
                }
                self.printed.push(Printed::Space(n));
                (status, usize::from(n))
            }
            Motion::Skip(channel) => {
                let target = (1..=page)
                    .map(|i| (self.line + i) % page)
                    .find(|&l| self.tape[l] & (1 << channel) != 0);
                let Some(target) = target else {
                    return (0, 0);
                };
                let lines = match (target + page - self.line) % page {
                    0 => page,
                    n => n,
                };
                self.line = target;
                self.printed.push(Printed::Skip { channel, lines });
                (0, lines)
            }
        }
    }

    /// The output as text (see [`Output::take_text`]).
    pub fn text(&self) -> String {
        text(&self.printed)
    }
}

impl Output for Printer {
    fn take_text(&mut self) -> String {
        text(&std::mem::take(&mut self.printed))
    }

    fn set_ready(&mut self, ready: bool) {
        self.became_ready |= ready && !self.ready;
        self.ready = ready;
        if ready {
            self.sense &= !INTERVENTION_REQUIRED;
        }
    }
}

impl Device for Printer {
    fn execute(&mut self, command: u8, data: &mut dyn DataTransfer) -> u8 {
        const END: u8 = unit::CHANNEL_END | unit::DEVICE_END;
        let first = std::mem::replace(&mut self.first, false);
        if !matches!(command, 0x03 | 0x04) {
            self.sense = 0;
        }
        if !self.ready && command != 0x04 {
            self.sense = INTERVENTION_REQUIRED;
            return unit::UNIT_CHECK;
        }
        match (command & 0x07, motion(command)) {
            // Sense: one byte, not immediate.
            _ if command == 0x04 => {
                data.store(&[self.sense]);
                END
            }
            _ if command == 0x03 => END,
            // Write, then print and move the carriage.
            (0x01, Some(m)) => {
                let mut line = vec![0x40; LINE];
                let n = data.fetch_up_to(&mut line);
                line.truncate(n);
                let mut check = 0;
                if let Some(u) = &self.ucs
                    && !u.print(&mut line)
                    && !u.block
                {
                    self.sense |= DATA_CHECK;
                    check = unit::UNIT_CHECK;
                }
                self.moved();
                self.printed.push(Printed::Line(line));
                let (status, lines) = self.move_carriage(m);
                self.later = Some((write_time(lines), unit::DEVICE_END | status | check));
                unit::CHANNEL_END
            }
            // Immediate space and skip.
            (0x03, Some(m)) => {
                self.moved();
                let (status, lines) = self.move_carriage(m);
                self.later = Some((carriage_time(lines), unit::DEVICE_END | status));
                unit::CHANNEL_END
            }
            _ => self.ucs_command(command, first, data),
        }
    }

    fn deferred(&mut self) -> Option<(u64, u8)> {
        self.later.take()
    }

    /// Device end alone when the printer becomes ready; with unit check and
    /// intervention required if it is not ready again by then
    /// (p. 38).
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
        self.first = true;
        self.after_gate = false;
    }

    fn reset(&mut self) {
        self.later = None;
        self.became_ready = false;
        self.chain_end();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ferrite_ccw::{Ccw, Completion, Start, channel, start};
    use ferrite_mem::MainStorage;

    fn run(p: &mut Printer, command: u8, flags: u8, data: &str) -> Start {
        let mem = MainStorage::new(64 * 1024);
        let bytes = ferrite_media::ebcdic::encode(data);
        mem.write(0x2000, &bytes).unwrap();
        let count = bytes.len().max(1) as u64;
        let ccw = u64::from(command) << 56 | 0x2000u64 << 32 | u64::from(flags) << 24 | count;
        mem.write(0x100, &ccw.to_be_bytes()).unwrap();
        start(&mem, 0x100, p)
    }

    fn completed(s: Start) -> Completion {
        match s {
            Start::Completed(c) => c,
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn prints_lines() {
        let mut p = Printer::default();
        // Write, space 1: channel end, device end later; a short line is
        // no incorrect length.
        let c = completed(run(&mut p, 0x09, 0, "HELLO"));
        assert_eq!((c.unit, c.channel, c.count), (unit::CHANNEL_END, 0, 0));
        assert!(matches!(c.deferred, Some((_, unit::DEVICE_END))));
        completed(run(&mut p, 0x11, 0, "WORLD"));
        // Skip to channel 1 after print.
        completed(run(&mut p, 0x89, 0, "END"));
        assert_eq!(p.text(), "HELLO\nWORLD\n\nEND\x0C");
        assert_eq!(p.line, 0);
        // More than 132 bytes: incorrect length unless SLI.
        let long = "X".repeat(140);
        let c = completed(run(&mut p, 0x01, 0, &long));
        assert_eq!((c.channel, c.count), (channel::INCORRECT_LENGTH, 8));
        let c = completed(run(&mut p, 0x01, Ccw::SLI, &long));
        assert_eq!(c.channel, 0);
    }

    /// Not ready, every printer refuses all but Sense and prints nothing;
    /// ready again, it presents device end once and goes on.
    #[test]
    fn not_ready_and_ready_again() {
        use crate::display::ControlUnit;
        let model = |unit| ibm3287::Ibm3287::new(unit, ibm3287::Settings::default());
        // Each with a command that prints a line, one without data, and
        // its data.
        let line = ferrite_media::ebcdic::encode("HELLO");
        let screen = [&[0xC8 | 0x10][..], &line].concat();
        let printers = [
            (
                Box::new(Printer::default()) as Box<dyn Output>,
                0x09,
                0x0B,
                &line,
            ),
            (Box::new(Printer::with_ucs()), 0x09, 0xEB, &line),
            (Box::new(ibm3211::Ibm3211::default()), 0x09, 0x0B, &line),
            (Box::new(model(ControlUnit::B)), 0x05, 0x0F, &screen),
            (Box::new(model(ControlUnit::D)), 0x05, 0x0F, &screen),
        ];
        for (mut p, write, control, bytes) in printers {
            let run = |p: &mut dyn Output, command: u8, count: u64| {
                let mem = MainStorage::new(64 * 1024);
                mem.write(0x2000, bytes).unwrap();
                let ccw =
                    u64::from(command) << 56 | 0x2000u64 << 32 | u64::from(Ccw::SLI) << 24 | count;
                mem.write(0x100, &ccw.to_be_bytes()).unwrap();
                let s = start(&mem, 0x100, p);
                (s, mem.read_u8(0x2000).unwrap())
            };
            let n = bytes.len() as u64;
            assert_eq!(p.status(), None);
            p.set_ready(false);
            assert_eq!(p.status(), None);
            for command in [write, control, 0x03] {
                let (s, _) = run(&mut *p, command, n);
                assert!(
                    matches!(
                        s,
                        Start::Rejected {
                            unit: unit::UNIT_CHECK,
                            channel: 0
                        }
                    ),
                    "{command:02X}: {s:?}"
                );
                let (s, sense) = run(&mut *p, 0x04, 1);
                assert!(matches!(s, Start::Completed(_)), "{s:?}");
                assert_eq!(sense, INTERVENTION_REQUIRED, "{command:02X}");
            }
            assert_eq!(p.take_text(), "");
            p.set_ready(true);
            // Not ready again before the channel asks: with unit check
            // (GA24-3312-9 p. 38).
            p.set_ready(false);
            assert_eq!(p.status(), Some(unit::DEVICE_END | unit::UNIT_CHECK));
            assert_eq!(p.status(), None);
            assert_eq!(run(&mut *p, 0x04, 1).1, INTERVENTION_REQUIRED);
            p.set_ready(true);
            assert_eq!(p.status(), Some(unit::DEVICE_END));
            assert_eq!(run(&mut *p, 0x04, 1).1, 0);
            let (s, _) = run(&mut *p, control, n);
            assert!(!matches!(s, Start::Rejected { .. }), "{s:?}");
            run(&mut *p, write, n);
            assert!(p.take_text().contains("HELLO"));
            // A reset takes the device end away.
            p.set_ready(false);
            p.set_ready(true);
            p.reset();
            assert_eq!(p.status(), None);
        }
    }

    #[test]
    fn codes_without_a_character_print_as_blanks() {
        // Null, X'FF' and X'3F' between letters; the period X'4B' stays.
        assert_eq!(
            line_text(&[0xC1, 0x00, 0xC2, 0xFF, 0x4B, 0x3F, 0xC3]),
            "A B . C"
        );
        // A line padded with nulls ends at its last character.
        let mut p = Printer::default();
        let mem = MainStorage::new(64 * 1024);
        let mut line = ferrite_media::ebcdic::encode("IEF403I HASP");
        line.resize(40, 0x00);
        mem.write(0x2000, &line).unwrap();
        let ccw = 0x09u64 << 56 | 0x2000u64 << 32 | 40;
        mem.write(0x100, &ccw.to_be_bytes()).unwrap();
        completed(start(&mem, 0x100, &mut p));
        assert_eq!(p.take_text(), "IEF403I HASP\n");
    }

    #[test]
    fn channel_12_and_commands() {
        let mut p = Printer {
            line: 58,
            ..Printer::default()
        };
        // Space 1 to line 59 (channel 12): unit exception with device end.
        let s = run(&mut p, 0x0B, 0, " ");
        assert!(matches!(
            s,
            Start::Immediate { unit: unit::CHANNEL_END, deferred: Some((_, u)), .. } if u == unit::DEVICE_END | unit::UNIT_EXCEPTION
        ));
        // Skip immediately to channel 1.
        run(&mut p, 0x8B, 0, " ");
        assert_eq!(p.line, 0);
        // UCS commands (no UCS feature) are rejected; sense shows it.
        assert_eq!(
            run(&mut p, 0xEB, 0, " "),
            Start::Rejected {
                unit: unit::UNIT_CHECK,
                channel: 0
            }
        );
        let mem = MainStorage::new(64 * 1024);
        mem.write(0x100, &[0x04, 0x00, 0x20, 0x00, 0x00, 0x00, 0x00, 0x01])
            .unwrap();
        completed(start(&mem, 0x100, &mut p));
        assert_eq!(mem.read_u8(0x2000).unwrap(), COMMAND_REJECT);
        // So do the load and block data check.
        for command in [0xFB, 0xF3, 0x73, 0x7B] {
            assert!(matches!(
                run(&mut p, command, 0, " "),
                Start::Rejected {
                    unit: unit::UNIT_CHECK,
                    ..
                }
            ));
            assert_eq!(p.sense(), COMMAND_REJECT);
        }
    }

    /// Runs a chain of commands, each with its data and SLI; the unit
    /// status of its ending, with device end and what comes with it later.
    fn chain(p: &mut Printer, commands: &[(u8, &[u8])]) -> u8 {
        let mem = MainStorage::new(64 * 1024);
        for (i, &(command, bytes)) in commands.iter().enumerate() {
            let at = 0x2000 + 0x200 * i as u64;
            mem.write(at, bytes).unwrap();
            let chained = if i + 1 < commands.len() { Ccw::CC } else { 0 };
            let flags = Ccw::SLI | chained;
            let count = bytes.len().max(1) as u64;
            let ccw = u64::from(command) << 56 | at << 32 | u64::from(flags) << 24 | count;
            mem.write(0x100 + 8 * i as u64, &ccw.to_be_bytes()).unwrap();
        }
        match start(&mem, 0x100, p) {
            Start::Rejected { unit, .. } => unit,
            Start::Immediate { unit, deferred, .. } => unit | deferred.map_or(0, |d| d.1),
            Start::Completed(c) => c.unit | c.deferred.map_or(0, |d| d.1),
            other => panic!("{other:?}"),
        }
    }

    const END: u8 = unit::CHANNEL_END | unit::DEVICE_END;
    const GATE: (u8, &[u8]) = (0xEB, &[0]);
    const NO_OP: (u8, &[u8]) = (0x03, &[0]);
    const SENSE: (u8, &[u8]) = (0x04, &[0]);
    const BLOCK: (u8, &[u8]) = (0x73, &[0]);
    const RESET_BLOCK: (u8, &[u8]) = (0x7B, &[0]);

    /// Whether the chain ended with command reject.
    fn rejected(p: &mut Printer, commands: &[(u8, &[u8])]) -> bool {
        let status = chain(p, commands);
        status & unit::UNIT_CHECK != 0 && p.sense() == COMMAND_REJECT
    }

    #[test]
    fn the_ucs_gate_conditions_one_load() {
        let mut p = Printer::with_ucs();
        let upper = ferrite_media::ebcdic::encode("ABC");
        let load = (0xFB, &upper[..]);
        // A load without the gate is rejected.
        assert!(rejected(&mut p, &[load]));
        assert_eq!(p.ucs.as_ref().unwrap().storage, None);
        // The gate must come first in its chain.
        assert!(rejected(&mut p, &[NO_OP, GATE]));
        assert!(!p.ucs.as_ref().unwrap().gated);
        // Gate and load: channel end, then device end; the first load
        // sets the positions after its count to X'00'.
        assert_eq!(chain(&mut p, &[GATE, load]), END);
        let u = p.ucs.clone().unwrap();
        let mut storage = upper.clone();
        storage.resize(UCS_STORAGE, 0);
        assert_eq!(u.storage.as_deref(), Some(&storage[..]));
        assert!(!u.gated && !u.fold);
        // The conditioning was for one load.
        assert!(rejected(&mut p, &[load]));
        // A gate alone conditions; a sense, a no-op and the end of the
        // chain keep the conditioning, a write ends it.
        assert_eq!(chain(&mut p, &[GATE]), END);
        assert_eq!(chain(&mut p, &[SENSE, NO_OP]), END);
        assert!(p.ucs.as_ref().unwrap().gated);
        // Gate again while conditioned: accepted, no change.
        assert_eq!(chain(&mut p, &[GATE]), END);
        // A shorter load leaves the positions after it.
        assert_eq!(chain(&mut p, &[(0xFB, &[0xC4])]), END);
        storage[0] = 0xC4;
        assert_eq!(
            p.ucs.as_ref().unwrap().storage.as_deref(),
            Some(&storage[..])
        );
        chain(&mut p, &[GATE]);
        chain(&mut p, &[(0x09, &upper)]);
        assert!(rejected(&mut p, &[load]));
        // So does an immediate space.
        chain(&mut p, &[GATE]);
        chain(&mut p, &[(0x0B, &[0])]);
        assert!(rejected(&mut p, &[load]));
        // A load longer than the storage: incorrect length unless SLI.
        chain(&mut p, &[GATE]);
        let c = completed(run(&mut p, 0xFB, 0, &"A".repeat(250)));
        assert_eq!((c.channel, c.count), (channel::INCORRECT_LENGTH, 10));
        assert_eq!(c.unit, unit::CHANNEL_END);
        assert!(matches!(c.deferred, Some((_, unit::DEVICE_END))));
        assert_eq!(p.ucs.as_ref().unwrap().storage.as_ref().unwrap()[239], 0xC1);
        // So does a shorter one (p. 52: SLI recommended), its bytes taken.
        chain(&mut p, &[GATE]);
        let c = completed(run(&mut p, 0xFB, 0, "XYZ"));
        assert_eq!((c.channel, c.count), (channel::INCORRECT_LENGTH, 0));
        assert_eq!(
            p.ucs.as_ref().unwrap().storage.as_ref().unwrap()[..4],
            [0xE7, 0xE8, 0xE9, 0xC1]
        );
    }

    #[test]
    fn the_ucs_compare() {
        let mut p = Printer::with_ucs();
        // Until a load the storage prints every code.
        assert_eq!(
            chain(&mut p, &[(0x09, &ferrite_media::ebcdic::encode("Hello"))]),
            END
        );
        assert_eq!(p.take_text(), "Hello\n");
        // A train of capitals, digits and blank.
        let train = ferrite_media::ebcdic::encode("ABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789 ");
        assert_eq!(chain(&mut p, &[GATE, (0xFB, &train)]), END);
        // A lowercase code is not in it: it prints nothing, and device
        // end comes with unit check and data check.
        let hello = ferrite_media::ebcdic::encode("Hello, 1403");
        assert_eq!(chain(&mut p, &[(0x09, &hello)]), END | unit::UNIT_CHECK);
        assert_eq!(p.sense(), DATA_CHECK);
        assert_eq!(p.take_text(), "H      1403\n");
        // Null and blank never give a data check.
        assert_eq!(chain(&mut p, &[(0x09, &[0xC1, 0x00, 0x40, 0xC2])]), END);
        assert_eq!(p.take_text(), "A  B\n");
        // Nor with a train that has neither: X'80' and X'C0' are null and
        // blank too with folding, not without.
        let capitals: Vec<u8> = (0xC1..=0xC9).cycle().take(UCS_STORAGE).collect();
        assert_eq!(chain(&mut p, &[GATE, (0xFB, &capitals)]), END);
        assert_eq!(chain(&mut p, &[(0x09, &[0x00, 0x40, 0xC1])]), END);
        assert_eq!(chain(&mut p, &[(0x09, &[0x80])]), END | unit::UNIT_CHECK);
        assert_eq!(chain(&mut p, &[GATE, (0xF3, &capitals)]), END);
        assert_eq!(
            chain(&mut p, &[(0x09, &[0x00, 0x40, 0x80, 0xC0, 0x81])]),
            END
        );
        assert_eq!(p.take_text(), "  A\n\n    A\n");
        assert_eq!(chain(&mut p, &[GATE, (0xFB, &train)]), END);
        // Block data check: no data check, the codes still print nothing.
        assert_eq!(chain(&mut p, &[BLOCK]), END);
        assert_eq!(chain(&mut p, &[(0x09, &hello)]), END);
        assert_eq!(p.take_text(), "H      1403\n");
        assert_eq!(chain(&mut p, &[RESET_BLOCK]), END);
        assert_eq!(chain(&mut p, &[(0x09, &hello)]), END | unit::UNIT_CHECK);
        p.take_text();
        // Folding: lowercase prints as its capital; X'80' and X'C0' are
        // blanks, the comma still not in the storage.
        assert_eq!(chain(&mut p, &[GATE, (0xF3, &train)]), END);
        assert!(p.ucs.as_ref().unwrap().fold);
        let folded = [
            ferrite_media::ebcdic::encode("Hello"),
            vec![0x80, 0xC0, 0x89],
        ]
        .concat();
        assert_eq!(chain(&mut p, &[(0x09, &folded)]), END);
        assert_eq!(p.take_text(), "HELLO  I\n");
        assert_eq!(chain(&mut p, &[(0x09, &hello)]), END | unit::UNIT_CHECK);
        assert_eq!(p.take_text(), "HELLO  1403\n");
        // A load without folding ends it.
        assert_eq!(chain(&mut p, &[GATE, (0xFB, &train)]), END);
        assert!(!p.ucs.as_ref().unwrap().fold);
        // The data check comes with the carriage motion's status.
        p.line = 58;
        assert_eq!(
            chain(&mut p, &[(0x09, &hello)]),
            END | unit::UNIT_CHECK | unit::UNIT_EXCEPTION
        );
        assert_eq!(p.line, 59);
    }

    #[test]
    fn block_data_check_alone_first_or_after_the_gate() {
        let mut p = Printer::with_ucs();
        let block = |p: &Printer| p.ucs.as_ref().unwrap().block;
        // Not first and not after the gate: rejected.
        assert!(rejected(&mut p, &[NO_OP, BLOCK]));
        assert!(rejected(&mut p, &[RESET_BLOCK, BLOCK]));
        assert!(!block(&p));
        // First in a chain, then a no-op.
        assert_eq!(chain(&mut p, &[BLOCK, NO_OP]), END);
        assert!(block(&p));
        // After the gate, with a sense and a no-op between.
        assert_eq!(chain(&mut p, &[GATE, SENSE, NO_OP, RESET_BLOCK]), END);
        assert!(!block(&p));
        assert_eq!(chain(&mut p, &[GATE, RESET_BLOCK, BLOCK]), END);
        assert!(block(&p));
        // Neither keeps the gate from conditioning a load.
        assert!(p.ucs.as_ref().unwrap().gated);
        // A write after the gate ends it.
        let a = [0xC1];
        assert!(rejected(&mut p, &[GATE, (0x01, &a), RESET_BLOCK]));
        assert!(block(&p));
        // So does a load.
        chain(&mut p, &[(0x8B, &[0])]);
        assert!(rejected(&mut p, &[GATE, (0xFB, &a), RESET_BLOCK]));
        assert!(block(&p));
    }

    #[test]
    fn a_reset_keeps_the_ucs_state() {
        let mut p = Printer::with_ucs();
        let train = ferrite_media::ebcdic::encode("ABC");
        chain(&mut p, &[GATE, (0xF3, &train)]);
        chain(&mut p, &[BLOCK]);
        chain(&mut p, &[GATE]);
        let before = p.ucs.clone();
        p.reset();
        assert_eq!(p.ucs, before);
        // The reset ends the chain: the gate is first again.
        assert_eq!(chain(&mut p, &[GATE]), END);
    }
}
