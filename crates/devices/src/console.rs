//! The IBM 3215 console printer-keyboard (GA24-3550-1), with the commands,
//! status and sense of its attachment to the System/370 models 145 and
//! 155: GA24-3557-3, "Console Printer-Keyboard", pp. 13-20 and 47, cited
//! as [145], and GA22-6942-1, "Console I/O Unit", pp. 30-34, [155]. Both
//! give the commands of the 1052-7 ([145] p. 15; [155] p. 31).
//!
//! - Write X'01' prints its data; Write with automatic carrier return
//!   X'09' then returns the carrier. A line has 126 print positions
//!   (GA24-3550 p. 5); at its end the carrier returns by itself, and
//!   X'15' (NL) returns it too ([145] p. 16, Fig. 6). The attachment asks
//!   for one more byte after the count is exhausted, so a write without
//!   SLI or data chaining ends with incorrect length ([145] pp. 16-17).
//! - Read X'0A' is accepted with the PROCEED light on and waits until the
//!   operator ends the line with END, or ends it with unit exception by
//!   CANCEL, which prints an asterisk ([145] pp. 16-19); the channel
//!   program waits meanwhile ([`Device::waiting`]). A key after the count
//!   is exhausted ends the read, is neither stored nor printed, and gives
//!   incorrect length unless SLI.
//! - No-op X'03' and Alarm X'0B' are immediate and run when the unit is
//!   not ready; so does Sense X'04', one byte ([145] pp. 16, 17; [155] p.
//!   32). Any other code is rejected with command reject.
//! - Write and Read when the unit is not ready end with unit check and
//!   intervention required, at initial selection, or with channel end and
//!   device end for a read that waits ([145] pp. 15, 17).
//! - REQUEST presents attention when no operation is in progress, else
//!   after the status of the operation has been accepted ([145] p. 18;
//!   [155] p. 33). The unit becoming ready presents device end alone
//!   ([145] p. 18).
//!
//! The operator's side ([`Ibm3215::type_line`], [`Ibm3215::cancel`]): a
//! line typed while a read waits is its input; a line typed while none
//! waits presses REQUEST and is the input of the next read. A line typed
//! while one typed before has not been read yet presses REQUEST again and
//! waits behind it, and after a read that leaves lines waiting REQUEST is
//! pressed again for the next one (D117): a program that took an
//! attention without reading still gets the lines. CANCEL acts on the
//! line held for the next read: that read ends with unit exception, the
//! held line is dropped, and the lines behind it stay.
//!
//! REQUEST for a line typed ahead is pressed when the console has been
//! quiet for [`QUIET`], as an operator presses it when the printing stops
//! and after END, and not at the moment an operation ends. The attention
//! of a REQUEST pressed during an operation is up as soon as the status of
//! the operation has been accepted ([145] p. 18), and a TEST I/O stores it
//! and clears it (p. 18, Attention, item 3). VM/370's CP tests its console
//! so after each interruption: attention after a write it takes for the
//! end of the output, without a read, and after a read as the operator's
//! wish to type the line anew, and the line is lost. While the program
//! goes on printing, REQUEST is pressed after [`PATIENCE`].
//!
//! Model choices:
//! - No print time: the 3215 prints about 85 characters a second
//!   (GA24-3550 Fig. 4, p. 8); channel end and device end come together,
//!   as on the oracle.
//! - The operator types a whole line, then END: its characters go to
//!   storage together, not one by one as they are typed. Up to
//!   [`TYPED_AHEAD`] lines may be typed ahead of the reads (D117).
//! - Codes without a graphic print as on the print files, as a period.
//! - The sense byte stays until a command other than Sense, No-op and
//!   Alarm; the manuals do not say when it is reset.
//! - HALT I/O ends a read that waits with channel end and device end
//!   ([`ferrite_ccw::halt`]).

use std::collections::VecDeque;

use ferrite_ccw::{DataTransfer, Device, unit};

/// Sense bit 0 ([155] p. 32): command reject.
pub const COMMAND_REJECT: u8 = 0x80;
/// Sense bit 1: intervention required.
pub const INTERVENTION_REQUIRED: u8 = 0x40;

/// Print positions of a line, with the 13 5/8 inch platen.
pub const LINE: usize = 126;

/// The lines (and CANCELs) that may wait for reads; a line beyond them
/// is refused (D117).
pub const TYPED_AHEAD: usize = 16;

/// How long no operation ends before the operator presses REQUEST for a
/// line typed ahead: 50 ms, in TOD-clock units (bit 63).
pub const QUIET: u64 = 50_000 << 12;

/// How long the operator waits for [`QUIET`] while the program prints: 1 s,
/// in TOD-clock units.
pub const PATIENCE: u64 = 1_000_000 << 12;

/// The refusal of a line beyond [`TYPED_AHEAD`].
const FULL: &str = "16 lines typed before have not been read yet";

/// The new-line code ([145] Fig. 6, p. 14).
const NL: u8 = 0x15;

const END: u8 = unit::CHANNEL_END | unit::DEVICE_END;

/// What the operator typed for a read.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Typed {
    /// A line (EBCDIC), ended with END.
    Line(Vec<u8>),
    /// CANCEL.
    Cancel,
}

/// What became of a line or a CANCEL the operator typed (D117).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Entered {
    /// The input of the read that waits.
    Read,
    /// REQUEST pressed: the input of the next read.
    Request,
    /// REQUEST pressed again: it waits behind lines typed and not yet
    /// read.
    Queued {
        /// The lines and CANCELs waiting now, this one included.
        waiting: usize,
    },
    /// CANCEL in the place of what was held for the next read; REQUEST
    /// pressed again.
    Replaced {
        /// The line dropped (EBCDIC), or `None` when a CANCEL was held.
        line: Option<Vec<u8>>,
        /// The lines and CANCELs waiting now.
        waiting: usize,
    },
}

/// Text the console printed: what the program wrote, or what the operator
/// typed, as the keyboard prints it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Printed {
    /// The text: the lines in ASCII, each carrier return a new line.
    pub text: String,
    /// Typed by the operator.
    pub typed: bool,
}

/// The console printer-keyboard.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Ibm3215 {
    /// The output printed and not yet taken, in the order printed.
    printed: Vec<Printed>,
    /// What prints now comes from the keyboard.
    typing: bool,
    /// The print position of the carrier, from 0.
    column: usize,
    /// What the operator typed for the next reads, in order: the first
    /// is the input of the read that waits, or held for the next one.
    typed: VecDeque<Typed>,
    /// REQUEST was pressed: attention to present.
    request: bool,
    /// An operation ended since the channel last asked for status.
    operated: bool,
    /// When the channel first asked after the last operation.
    quiet_since: Option<u64>,
    /// When the channel first asked with REQUEST outstanding, or after the
    /// last read that took a line.
    request_since: Option<u64>,
    /// REQUEST is pressed now: the attention is up. Only
    /// [`Device::status_due`] says so, so that a line typed right after it
    /// was asked waits until it is asked again.
    pressed: bool,
    /// A read was accepted and waits: the PROCEED light.
    proceed: bool,
    /// The read waits and the channel has not yet been told: the
    /// operator's line may come between the read and the channel's
    /// question ([`Device::waiting`]).
    accepted: bool,
    /// The unit is ready.
    ready: bool,
    /// The unit became ready since its status was last asked for.
    became_ready: bool,
    /// Alarms sounded and not yet taken.
    alarms: u32,
    sense: u8,
}

impl Default for Ibm3215 {
    /// A unit that is ready, with the carrier at the left margin.
    fn default() -> Self {
        Self {
            printed: Vec::new(),
            typing: false,
            column: 0,
            typed: VecDeque::new(),
            request: false,
            operated: false,
            quiet_since: None,
            request_since: None,
            pressed: false,
            proceed: false,
            accepted: false,
            ready: true,
            became_ready: false,
            alarms: 0,
            sense: 0,
        }
    }
}

impl Ibm3215 {
    /// The operator types a line (EBCDIC) and presses END: the input of
    /// the read that waits, or, if none waits, REQUEST is pressed and the
    /// line is the input of the next read; behind lines typed before and
    /// not yet read it waits for a read of its own, and REQUEST is
    /// pressed again (D117). Fails when [`TYPED_AHEAD`] lines wait.
    pub fn type_line(&mut self, line: Vec<u8>) -> Result<Entered, &'static str> {
        self.type_ahead(Typed::Line(line))
    }

    /// The operator presses CANCEL: the read that waits, or the next read,
    /// ends with unit exception. With a line held for the next read, the
    /// CANCEL takes its place: the line is dropped, the lines behind it
    /// stay, and REQUEST is pressed again (D117).
    pub fn cancel(&mut self) -> Result<Entered, &'static str> {
        self.type_ahead(Typed::Cancel)
    }

    fn type_ahead(&mut self, typed: Typed) -> Result<Entered, &'static str> {
        let before = self.typed.len();
        let entered = if typed == Typed::Cancel && before > 0 && !self.proceed {
            // The first is held for the next read: CANCEL acts on it.
            let held = std::mem::replace(&mut self.typed[0], Typed::Cancel);
            Entered::Replaced {
                line: match held {
                    Typed::Line(line) => Some(line),
                    Typed::Cancel => None,
                },
                waiting: before,
            }
        } else if before >= TYPED_AHEAD {
            return Err(FULL);
        } else {
            self.typed.push_back(typed);
            match (before, self.proceed) {
                (0, true) => Entered::Read,
                (0, false) => Entered::Request,
                _ => Entered::Queued {
                    waiting: before + 1,
                },
            }
        };
        // REQUEST, again if it was pressed before: attention when no read
        // waits. While one waits, a read that leaves lines presses it.
        if !self.proceed {
            self.request = true;
        }
        Ok(entered)
    }

    /// The unit becomes ready (the READY key) or not ready (NOT READY);
    /// becoming ready presents device end.
    pub fn set_ready(&mut self, ready: bool) {
        self.became_ready |= ready && !self.ready;
        self.ready = ready;
    }

    /// The operator goes (the session of a telnet console ends, D163): the
    /// unit is not ready, and what was typed ahead and not read is gone.
    pub fn hang_up(&mut self) {
        self.set_ready(false);
        self.typed.clear();
        self.request = false;
        self.pressed = false;
    }

    /// A read waits for the operator: the PROCEED light is on.
    pub fn proceed(&self) -> bool {
        self.proceed
    }

    /// The lines and CANCELs typed ahead of the reads, at most
    /// [`TYPED_AHEAD`]: typed and not yet read, the one held for the next
    /// read among them, but not the input of the read that waits. That
    /// one waits only until the channel carries out the read again, a
    /// moment later.
    pub fn typed_ahead(&self) -> usize {
        let input = usize::from(self.proceed && !self.typed.is_empty());
        self.typed.len() - input
    }

    /// The output printed since the last call, as text: the lines in
    /// ASCII, each carrier return a new line.
    pub fn take_printed(&mut self) -> String {
        self.take_output().into_iter().map(|p| p.text).collect()
    }

    /// The output printed since the last call, in parts written by the
    /// program and typed by the operator.
    pub fn take_output(&mut self) -> Vec<Printed> {
        std::mem::take(&mut self.printed)
    }

    /// Puts a character on the paper, in the part of whom it comes from.
    fn put(&mut self, c: char) {
        match self.printed.last_mut() {
            Some(p) if p.typed == self.typing => p.text.push(c),
            _ => self.printed.push(Printed {
                text: c.to_string(),
                typed: self.typing,
            }),
        }
    }

    /// The alarms sounded since the last call.
    pub fn take_alarms(&mut self) -> u32 {
        std::mem::take(&mut self.alarms)
    }

    fn new_line(&mut self) {
        self.put('\n');
        self.column = 0;
    }

    /// Prints a character; at the end of the line the carrier returns.
    fn print(&mut self, b: u8) {
        if b == NL {
            self.new_line();
            return;
        }
        self.put(char::from(ferrite_media::ebcdic::to_ascii(b)));
        self.column += 1;
        if self.column == LINE {
            self.new_line();
        }
    }

    fn reject(&mut self, sense: u8) -> u8 {
        self.sense = sense;
        unit::UNIT_CHECK
    }

    /// Write: the data until the channel ends the transfer.
    fn write(&mut self, data: &mut dyn DataTransfer) {
        let mut buf = [0u8; 256];
        loop {
            let n = data.fetch(&mut buf);
            for &b in &buf[..n] {
                self.print(b);
            }
            if n < buf.len() {
                break;
            }
        }
    }

    /// Read: the line typed, or wait for it.
    fn read(&mut self, data: &mut dyn DataTransfer) -> u8 {
        if !self.ready {
            if std::mem::take(&mut self.proceed) {
                self.sense = INTERVENTION_REQUIRED;
                return unit::UNIT_CHECK | END;
            }
            return self.reject(INTERVENTION_REQUIRED);
        }
        let typed = self.typed.pop_front();
        if typed.is_some() {
            self.request_since = None;
        }
        // Lines wait behind this one: REQUEST again for the next (D117).
        // None: a REQUEST not pressed yet is not needed any more, and its
        // attention would bring a read that nobody asked for.
        if typed.is_some() {
            self.request = !self.typed.is_empty();
        }
        match typed {
            None => {
                self.proceed = true;
                self.accepted = true;
                0
            }
            Some(Typed::Line(line)) => {
                self.proceed = false;
                // The characters print as they are typed; a key after the
                // count ends the read and is not printed.
                let n = data.store(&line);
                self.typing = true;
                for &b in &line[..n] {
                    self.print(b);
                }
                if self.column != 0 || n == 0 {
                    self.new_line();
                }
                self.typing = false;
                END
            }
            Some(Typed::Cancel) => {
                self.proceed = false;
                self.print(0x5C);
                self.new_line();
                END | unit::UNIT_EXCEPTION
            }
        }
    }
}

impl Device for Ibm3215 {
    fn execute(&mut self, command: u8, data: &mut dyn DataTransfer) -> u8 {
        if !matches!(command, 0x03 | 0x04 | 0x0B) {
            self.sense = 0;
        }
        self.operated = true;
        match command {
            0x03 => END,
            0x0B => {
                self.alarms += 1;
                END
            }
            0x04 => {
                data.store(&[self.sense]);
                END
            }
            0x01 | 0x09 if !self.ready => self.reject(INTERVENTION_REQUIRED),
            0x01 | 0x09 => {
                self.write(data);
                if command == 0x09 {
                    self.new_line();
                }
                END
            }
            0x0A => self.read(data),
            _ => self.reject(COMMAND_REJECT),
        }
    }

    /// Right after the read: it waits, also if the operator's line came
    /// meanwhile (its signal makes the channel ask again). Then: whether
    /// it still waits.
    fn waiting(&mut self) -> bool {
        if std::mem::take(&mut self.accepted) {
            return true;
        }
        self.proceed && self.ready && self.typed.is_empty()
    }

    /// A read halted: it no longer waits. A line typed for it and not
    /// taken is held for the next read and presses REQUEST, as no
    /// operation is in progress now ([145] p. 18; D117).
    fn halt(&mut self) -> u8 {
        self.operated = true;
        self.proceed = false;
        self.accepted = false;
        if !self.typed.is_empty() {
            self.request = true;
        }
        END
    }

    /// REQUEST waits until the console has been [`QUIET`], for
    /// [`PATIENCE`] at most. The channel asks when no status is pending,
    /// so the time counts from when the status of the last operation has
    /// been accepted.
    fn status_due(&mut self, now: u64) -> Option<u64> {
        if std::mem::take(&mut self.operated) {
            self.quiet_since = Some(now);
        }
        self.pressed = false;
        if !self.request || self.proceed {
            self.request_since = None;
            return None;
        }
        // The clock may be behind the one of the last time: another CPU's,
        // or set back. The time then counts from now, once.
        let since = self.request_since.map_or(now, |t| t.min(now));
        self.request_since = Some(since);
        let Some(quiet) = self.quiet_since.map(|t| t.min(now)) else {
            self.pressed = true;
            return None;
        };
        self.quiet_since = Some(quiet);
        let due = quiet
            .saturating_add(QUIET)
            .min(since.saturating_add(PATIENCE));
        self.pressed = now >= due;
        (!self.pressed).then_some(due)
    }

    /// Device end alone when the unit becomes ready; attention when
    /// REQUEST was pressed and no read waits.
    fn status(&mut self) -> Option<u8> {
        if std::mem::take(&mut self.became_ready) {
            return Some(unit::DEVICE_END);
        }
        if std::mem::take(&mut self.pressed) {
            self.request = false;
            self.request_since = None;
            return Some(unit::ATTENTION);
        }
        None
    }

    /// The I/O-system reset: no read waits, no attention is pending, and
    /// what was typed ahead is gone.
    fn reset(&mut self) {
        self.proceed = false;
        self.accepted = false;
        self.request = false;
        self.operated = false;
        self.quiet_since = None;
        self.request_since = None;
        self.pressed = false;
        self.typed.clear();
        self.sense = 0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ferrite_ccw::{Ccw, Completion, Start, Waiting, channel, resume, start};
    use ferrite_media::ebcdic::encode;
    use ferrite_mem::MainStorage;

    /// Storage with the CCWs at X'100' and `data` at X'2000'.
    fn program(ccws: &[(u8, u8, u16)], data: &[u8]) -> MainStorage {
        let mem = MainStorage::new(64 * 1024);
        for (i, &(command, flags, count)) in ccws.iter().enumerate() {
            let ccw = u64::from(command) << 56
                | 0x2000u64 << 32
                | u64::from(flags) << 24
                | u64::from(count);
            mem.write(0x100 + 8 * i as u64, &ccw.to_be_bytes()).unwrap();
        }
        mem.write(0x2000, data).unwrap();
        mem
    }

    fn completed(s: Start) -> Completion {
        match s {
            Start::Completed(c) => c,
            other => panic!("not completed: {other:?}"),
        }
    }

    fn waiting(s: Start) -> Waiting {
        match s {
            Start::Waiting(w) => w,
            other => panic!("not waiting: {other:?}"),
        }
    }

    fn write(c: &mut Ibm3215, command: u8, flags: u8, text: &str) -> Completion {
        let data = encode(text);
        let mem = program(&[(command, flags, data.len() as u16)], &data);
        completed(start(&mem, 0x100, c))
    }

    #[test]
    fn writes_print_and_end_with_incorrect_length_without_sli() {
        let mut c = Ibm3215::default();
        // Without a carrier return, then with one: one line.
        let w = write(&mut c, 0x01, Ccw::SLI, "IEA101A ");
        assert_eq!((w.unit, w.channel, w.count), (END, 0, 0));
        let w = write(&mut c, 0x09, 0, "SPECIFY");
        // The attachment asks for one more byte: incorrect length.
        assert_eq!(
            (w.unit, w.channel, w.count),
            (END, channel::INCORRECT_LENGTH, 0)
        );
        assert_eq!(c.take_printed(), "IEA101A SPECIFY\n");
        // NL in the data returns the carrier; codes without a graphic.
        let data = [0xC1, NL, 0xC2, 0x00];
        let mem = program(&[(0x09, Ccw::SLI, 4)], &data);
        assert_eq!(completed(start(&mem, 0x100, &mut c)).channel, 0);
        assert_eq!(c.take_printed(), "A\nB.\n");
        // Data chaining: no incorrect length on the first CCW's count.
        let mem = program(&[(0x09, Ccw::CD, 2), (0x00, Ccw::SLI, 2)], &encode("AB"));
        let w = completed(start(&mem, 0x100, &mut c));
        assert_eq!((w.ccw_address, w.channel), (0x110, 0));
        assert_eq!(c.take_printed(), "ABAB\n");
    }

    #[test]
    fn the_carrier_returns_at_the_end_of_the_line() {
        let mut c = Ibm3215::default();
        let long = "X".repeat(LINE + 4);
        write(&mut c, 0x09, Ccw::SLI, &long);
        assert_eq!(c.take_printed(), format!("{}\nXXXX\n", "X".repeat(LINE)));
        // A full line with a carrier return: two new lines.
        write(&mut c, 0x09, Ccw::SLI, &"Y".repeat(LINE));
        assert_eq!(c.take_printed(), format!("{}\n\n", "Y".repeat(LINE)));
    }

    #[test]
    fn a_read_waits_for_the_line() {
        let mut c = Ibm3215::default();
        let mem = program(&[(0x0A, 0, 10)], &[]);
        let w = waiting(start(&mem, 0x100, &mut c));
        assert!(c.proceed() && c.waiting());
        // No attention while the read waits.
        c.type_line(encode("R 0")).unwrap();
        assert!(!c.waiting());
        assert_eq!(quiet(&mut c), None);
        let r = completed(resume(&mem, w, &mut c));
        // CE DE; the count not exhausted: incorrect length.
        assert_eq!(
            (r.unit, r.channel, r.count),
            (END, channel::INCORRECT_LENGTH, 7)
        );
        assert_eq!(mem.read_u32(0x2000).unwrap() >> 8, 0xD9_40_F0);
        assert_eq!(
            c.take_output(),
            [Printed {
                text: "R 0\n".into(),
                typed: true
            }]
        );
        assert!(!c.proceed());
        // END alone: nothing stored, and the carrier returns.
        let mem = program(&[(0x0A, Ccw::SLI, 10)], &[]);
        let w = waiting(start(&mem, 0x100, &mut c));
        c.type_line(Vec::new()).unwrap();
        let r = completed(resume(&mem, w, &mut c));
        assert_eq!((r.unit, r.channel, r.count), (END, 0, 10));
        assert_eq!(c.take_printed(), "\n");
    }

    #[test]
    fn a_line_typed_ahead_presses_request() {
        let mut c = Ibm3215::default();
        // What the program writes and what the operator types, apart.
        write(&mut c, 0x09, Ccw::SLI, "IEE612I");
        assert_eq!(c.type_line(encode("D A,L")), Ok(Entered::Request));
        assert_eq!(quiet(&mut c), Some(unit::ATTENTION));
        assert_eq!(quiet(&mut c), None);
        // The read takes the line at once. More keys than the count: the
        // read ends, and the key after the count is not printed.
        let mem = program(&[(0x0A, 0, 3)], &[]);
        let r = completed(start(&mem, 0x100, &mut c));
        assert_eq!(
            (r.unit, r.channel, r.count),
            (END, channel::INCORRECT_LENGTH, 0)
        );
        let parts: Vec<(String, bool)> = c
            .take_output()
            .into_iter()
            .map(|p| (p.text, p.typed))
            .collect();
        assert_eq!(parts, [("IEE612I\n".into(), false), ("D A\n".into(), true)]);
        // With SLI, no incorrect length.
        c.type_line(encode("D A,L")).unwrap();
        let mem = program(&[(0x0A, Ccw::SLI, 3)], &[]);
        assert_eq!(completed(start(&mem, 0x100, &mut c)).channel, 0);
    }

    /// Reads `count` bytes with SLI; the bytes stored and the unit status.
    fn read_line(c: &mut Ibm3215, count: u16) -> (Vec<u8>, u8) {
        let mem = program(&[(0x0A, Ccw::SLI, count)], &[]);
        let r = completed(start(&mem, 0x100, c));
        let mut got = vec![0; usize::from(count - r.count)];
        mem.read(0x2000, &mut got).unwrap();
        (got, r.unit)
    }

    /// Lines typed while one typed before has not been read wait behind it
    /// in order, each pressing REQUEST again, and a read that leaves lines
    /// presses it for the next (D117; GA24-3557-3 p. 18).
    #[test]
    fn lines_typed_ahead_wait_in_order() {
        let mut c = Ibm3215::default();
        assert_eq!(c.type_line(encode("D A,L")), Ok(Entered::Request));
        assert_eq!(
            c.type_line(encode("D T")),
            Ok(Entered::Queued { waiting: 2 })
        );
        assert_eq!(
            c.type_line(encode("D U")),
            Ok(Entered::Queued { waiting: 3 })
        );
        assert_eq!(quiet(&mut c), Some(unit::ATTENTION));
        assert_eq!(quiet(&mut c), None);
        assert_eq!(read_line(&mut c, 16), (encode("D A,L"), END));
        assert_eq!(quiet(&mut c), Some(unit::ATTENTION));
        assert_eq!(read_line(&mut c, 16), (encode("D T"), END));
        assert_eq!(quiet(&mut c), Some(unit::ATTENTION));
        assert_eq!(read_line(&mut c, 16), (encode("D U"), END));
        // None left: no attention, and the next read waits.
        assert_eq!(quiet(&mut c), None);
        let mem = program(&[(0x0A, 0, 10)], &[]);
        waiting(start(&mem, 0x100, &mut c));
        assert!(c.waiting());
    }

    /// The program takes the attention of a line typed ahead and does not
    /// read (NIP, woken from a stall by it). A later line presses REQUEST
    /// again, so the console is not blocked: both lines are read, in
    /// order.
    #[test]
    fn an_attention_taken_without_a_read_does_not_block_the_console() {
        let mut c = Ibm3215::default();
        assert_eq!(c.type_line(Vec::new()), Ok(Entered::Request));
        assert_eq!(quiet(&mut c), Some(unit::ATTENTION));
        // No read. The operator types again.
        assert_eq!(quiet(&mut c), None);
        assert_eq!(
            c.type_line(encode("S NJE38")),
            Ok(Entered::Queued { waiting: 2 })
        );
        assert_eq!(quiet(&mut c), Some(unit::ATTENTION));
        assert_eq!(read_line(&mut c, 16), (Vec::new(), END));
        assert_eq!(quiet(&mut c), Some(unit::ATTENTION));
        assert_eq!(read_line(&mut c, 16), (encode("S NJE38"), END));
        assert_eq!(quiet(&mut c), None);
    }

    /// A line typed while a read waits is its input; a second one before
    /// the read has taken it waits behind it, and the read presses REQUEST
    /// for it when it ends.
    #[test]
    fn a_line_behind_the_input_of_the_read_that_waits() {
        let mut c = Ibm3215::default();
        let mem = program(&[(0x0A, Ccw::SLI, 16)], &[]);
        let w = waiting(start(&mem, 0x100, &mut c));
        assert_eq!(c.type_line(encode("R 0")), Ok(Entered::Read));
        // The read's input is not typed ahead of it.
        assert_eq!(c.typed_ahead(), 0);
        assert_eq!(
            c.type_line(encode("D T")),
            Ok(Entered::Queued { waiting: 2 })
        );
        assert_eq!(c.typed_ahead(), 1);
        // While the read waits, no attention.
        assert_eq!(quiet(&mut c), None);
        let r = completed(resume(&mem, w, &mut c));
        assert_eq!(c.typed_ahead(), 1);
        assert_eq!(r.unit, END);
        let mut got = [0; 3];
        mem.read(0x2000, &mut got).unwrap();
        assert_eq!(got.to_vec(), encode("R 0"));
        assert_eq!(quiet(&mut c), Some(unit::ATTENTION));
        assert_eq!(read_line(&mut c, 16), (encode("D T"), END));
    }

    /// What the channel gets when it asks once the console is quiet.
    fn quiet(c: &mut Ibm3215) -> Option<u8> {
        if let Some(due) = c.status_due(0) {
            assert_eq!(c.status(), None);
            assert_eq!(c.status_due(due), None);
        }
        c.status()
    }

    /// What the channel gets when it asks at `now`, with no status pending.
    fn asked(c: &mut Ibm3215, now: u64) -> (Option<u64>, Option<u8>) {
        (c.status_due(now), c.status())
    }

    /// A line typed while the program writes, or just after: no attention
    /// for the TEST I/O that VM/370's CP issues after the interruption,
    /// which would clear it ([145] p. 18). It comes once the console has
    /// been quiet, counted from the last operation.
    #[test]
    fn request_waits_for_the_end_of_the_output() {
        let mut c = Ibm3215::default();
        // Nothing printed yet: at once.
        c.type_line(encode("D T")).unwrap();
        assert_eq!(asked(&mut c, 500), (None, Some(unit::ATTENTION)));
        assert_eq!(read_line(&mut c, 16), (encode("D T"), END));
        assert_eq!(asked(&mut c, 600), (None, None));

        let t = 1_000 * QUIET;
        write(&mut c, 0x09, Ccw::SLI, "TIME IS");
        c.type_line(encode("SHUTDOWN")).unwrap();
        assert_eq!(asked(&mut c, t), (Some(t + QUIET), None));
        // The next line of the answer: the wait begins again.
        write(&mut c, 0x09, Ccw::SLI, "CONNECT");
        let u = t + QUIET / 2;
        assert_eq!(asked(&mut c, u), (Some(u + QUIET), None));
        assert_eq!(asked(&mut c, u + QUIET - 1), (Some(u + QUIET), None));
        assert_eq!(asked(&mut c, u + QUIET), (None, Some(unit::ATTENTION)));
        assert_eq!(asked(&mut c, u + 9 * QUIET), (None, None));
        // Quiet since long: at once.
        assert_eq!(read_line(&mut c, 16), (encode("SHUTDOWN"), END));
        assert_eq!(asked(&mut c, 2 * t), (None, None));
        c.type_line(encode("D U")).unwrap();
        assert_eq!(asked(&mut c, 3 * t), (None, Some(unit::ATTENTION)));
    }

    /// The read of the first of two lines ends: the attention for the
    /// second comes when the console is quiet, not with the read's end,
    /// where CP takes it as the wish to type the first anew and drops it.
    /// A read that comes before takes the line without an attention.
    #[test]
    fn request_for_the_next_line_does_not_follow_a_read_at_once() {
        let t = 1_000 * QUIET;
        let mut c = Ibm3215::default();
        c.type_line(encode("Q T")).unwrap();
        c.type_line(encode("Q N")).unwrap();
        c.type_line(encode("Q F")).unwrap();
        assert_eq!(asked(&mut c, t), (None, Some(unit::ATTENTION)));
        assert_eq!(read_line(&mut c, 16), (encode("Q T"), END));
        assert_eq!(asked(&mut c, t + 1), (Some(t + 1 + QUIET), None));
        assert_eq!(read_line(&mut c, 16), (encode("Q N"), END));
        let u = t + 2;
        assert_eq!(asked(&mut c, u), (Some(u + QUIET), None));
        assert_eq!(asked(&mut c, u + QUIET), (None, Some(unit::ATTENTION)));
        assert_eq!(read_line(&mut c, 16), (encode("Q F"), END));
        assert_eq!(asked(&mut c, u + 9 * QUIET), (None, None));
    }

    /// A read takes the last line while its REQUEST still waits, and an
    /// operator goes before it was pressed: no attention for a line that is
    /// not there. A line typed between the channel's two questions waits
    /// for the next ones.
    #[test]
    fn no_request_without_a_line() {
        let t = 1_000 * QUIET;
        let mut c = Ibm3215::default();
        write(&mut c, 0x09, Ccw::SLI, "X");
        c.type_line(encode("R 0")).unwrap();
        assert_eq!(asked(&mut c, t), (Some(t + QUIET), None));
        assert_eq!(read_line(&mut c, 16), (encode("R 0"), END));
        assert_eq!(asked(&mut c, 2 * t), (None, None));
        assert_eq!(asked(&mut c, 3 * t), (None, None));

        write(&mut c, 0x09, Ccw::SLI, "X");
        c.type_line(encode("D T")).unwrap();
        c.hang_up();
        assert_eq!(asked(&mut c, 4 * t), (None, None));
        assert_eq!(asked(&mut c, 5 * t), (None, None));
        c.set_ready(true);
        assert_eq!(asked(&mut c, 5 * t), (None, Some(unit::DEVICE_END)));

        write(&mut c, 0x09, Ccw::SLI, "X");
        assert_eq!(c.status_due(6 * t), None);
        c.type_line(encode("D T")).unwrap();
        assert_eq!(c.status(), None);
        assert_eq!(asked(&mut c, 6 * t), (Some(6 * t + QUIET), None));
    }

    /// The CPU that asks has a clock behind the one of the last operation,
    /// or it was set back: the wait counts from the first question by that
    /// clock, and further questions do not put it off.
    #[test]
    fn request_comes_with_a_clock_set_back() {
        let mut c = Ibm3215::default();
        let t = 1_000 * QUIET;
        write(&mut c, 0x09, Ccw::SLI, "X");
        c.type_line(encode("D T")).unwrap();
        assert_eq!(asked(&mut c, 9 * t), (Some(9 * t + QUIET), None));
        assert_eq!(asked(&mut c, t), (Some(t + QUIET), None));
        assert_eq!(asked(&mut c, t + QUIET / 2), (Some(t + QUIET), None));
        assert_eq!(asked(&mut c, t + QUIET), (None, Some(unit::ATTENTION)));
    }

    /// A program that prints without a pause gets the attention after
    /// [`PATIENCE`], so that the operator can interrupt it; a read that
    /// takes a line begins that time anew. A reset forgets both times.
    #[test]
    fn request_comes_in_endless_output_too() {
        let mut c = Ibm3215::default();
        let t = 1_000 * QUIET;
        let step = QUIET / 2;
        write(&mut c, 0x09, Ccw::SLI, "X");
        c.type_line(encode("A")).unwrap();
        c.type_line(encode("B")).unwrap();
        let mut now = t;
        loop {
            let (due, status) = asked(&mut c, now);
            if status.is_some() {
                break;
            }
            assert!(due.unwrap() <= t + PATIENCE);
            now += step;
            write(&mut c, 0x09, Ccw::SLI, "X");
        }
        assert_eq!(now, t + PATIENCE);
        assert_eq!(read_line(&mut c, 16), (encode("A"), END));
        assert_eq!(asked(&mut c, now), (Some(now + QUIET), None));
        c.reset();
        c.type_line(encode("C")).unwrap();
        assert_eq!(asked(&mut c, now + 1), (None, Some(unit::ATTENTION)));
    }

    /// A read halted after the operator's line came and before the read
    /// took it: the line is held for the next read and presents attention
    /// (D117).
    #[test]
    fn a_halted_read_leaves_its_line_with_attention() {
        let mut c = Ibm3215::default();
        let mem = program(&[(0x0A, Ccw::SLI, 16)], &[]);
        waiting(start(&mem, 0x100, &mut c));
        assert_eq!(c.type_line(encode("R 0")), Ok(Entered::Read));
        assert_eq!(quiet(&mut c), None);
        assert_eq!(c.typed_ahead(), 0);
        assert_eq!(c.halt(), END);
        // Held for the next read now: typed ahead of it.
        assert_eq!(c.typed_ahead(), 1);
        // The halt ended an operation: REQUEST waits from then on.
        let t = 1_000 * QUIET;
        assert_eq!(asked(&mut c, t), (Some(t + QUIET), None));
        assert_eq!(asked(&mut c, t + QUIET), (None, Some(unit::ATTENTION)));
        assert_eq!(read_line(&mut c, 16), (encode("R 0"), END));
        assert_eq!(quiet(&mut c), None);
        assert_eq!(c.typed_ahead(), 0);
    }

    /// CANCEL acts on the line held for the next read (D117): that read
    /// ends with unit exception, the line is dropped, the lines behind it
    /// stay; again on a CANCEL held, it stays one.
    #[test]
    fn cancel_takes_the_place_of_the_line_held() {
        let mut c = Ibm3215::default();
        c.type_line(encode("D A,L")).unwrap();
        c.type_line(encode("D T")).unwrap();
        assert_eq!(quiet(&mut c), Some(unit::ATTENTION));
        assert_eq!(
            c.cancel(),
            Ok(Entered::Replaced {
                line: Some(encode("D A,L")),
                waiting: 2
            })
        );
        assert_eq!(
            c.cancel(),
            Ok(Entered::Replaced {
                line: None,
                waiting: 2
            })
        );
        assert_eq!(quiet(&mut c), Some(unit::ATTENTION));
        assert_eq!(
            read_line(&mut c, 16),
            (Vec::new(), END | unit::UNIT_EXCEPTION)
        );
        assert_eq!(c.take_printed(), "*\n");
        assert_eq!(quiet(&mut c), Some(unit::ATTENTION));
        assert_eq!(read_line(&mut c, 16), (encode("D T"), END));
        assert_eq!(quiet(&mut c), None);
        // With nothing typed and no read waiting: REQUEST, as a line.
        assert_eq!(c.cancel(), Ok(Entered::Request));
        assert_eq!(read_line(&mut c, 16).1, END | unit::UNIT_EXCEPTION);
    }

    /// At most sixteen wait; the seventeenth is refused, and CANCEL still
    /// takes the place of the first.
    #[test]
    fn sixteen_lines_wait_at_most() {
        let mut c = Ibm3215::default();
        for i in 0..TYPED_AHEAD {
            c.type_line(encode(&format!("L{i}"))).unwrap();
        }
        assert_eq!(c.type_line(encode("LAST")), Err(FULL));
        assert!(FULL.starts_with(&format!("{TYPED_AHEAD} lines")));
        assert_eq!(
            c.cancel(),
            Ok(Entered::Replaced {
                line: Some(encode("L0")),
                waiting: TYPED_AHEAD
            })
        );
        assert_eq!(read_line(&mut c, 16).1, END | unit::UNIT_EXCEPTION);
        assert_eq!(
            c.type_line(encode("LAST")),
            Ok(Entered::Queued {
                waiting: TYPED_AHEAD
            })
        );
        for i in 1..TYPED_AHEAD {
            assert_eq!(read_line(&mut c, 16), (encode(&format!("L{i}")), END));
        }
        assert_eq!(read_line(&mut c, 16), (encode("LAST"), END));
    }

    #[test]
    fn cancel_ends_the_read_with_unit_exception() {
        let mut c = Ibm3215::default();
        let mem = program(&[(0x0A, 0, 10)], &[]);
        let w = waiting(start(&mem, 0x100, &mut c));
        c.cancel().unwrap();
        let r = completed(resume(&mem, w, &mut c));
        assert_eq!(
            (r.unit, r.channel, r.count),
            (END | unit::UNIT_EXCEPTION, channel::INCORRECT_LENGTH, 10)
        );
        assert_eq!(c.take_printed(), "*\n");
    }

    #[test]
    fn not_ready_rejects_and_commands_without_motion_run() {
        let mut c = Ibm3215::default();
        c.set_ready(false);
        // Write: unit check at initial selection, intervention required.
        let mem = program(&[(0x09, 0, 1), (0x04, 0, 1)], &[0xC1]);
        assert_eq!(
            start(&mem, 0x100, &mut c),
            Start::Rejected {
                unit: unit::UNIT_CHECK,
                channel: 0
            }
        );
        // Sense runs when not ready: one byte.
        let mem = program(&[(0x04, 0, 1)], &[]);
        let r = completed(start(&mem, 0x100, &mut c));
        assert_eq!((r.unit, r.channel), (END, 0));
        assert_eq!(mem.read_u8(0x2000).unwrap(), INTERVENTION_REQUIRED);
        // No-op and Alarm: immediate, without unit check.
        for command in [0x03, 0x0B] {
            let mem = program(&[(command, 0, 1)], &[]);
            assert_eq!(
                start(&mem, 0x100, &mut c),
                Start::Immediate {
                    unit: END,
                    channel: 0,
                    deferred: None
                }
            );
        }
        assert_eq!(c.take_alarms(), 1);
        // Ready again: device end alone.
        c.set_ready(true);
        assert_eq!(quiet(&mut c), Some(unit::DEVICE_END));
        assert_eq!(quiet(&mut c), None);
        // A read that waits when the unit becomes not ready ends with unit
        // check, channel end and device end.
        let mem = program(&[(0x0A, 0, 10)], &[]);
        let w = waiting(start(&mem, 0x100, &mut c));
        c.set_ready(false);
        assert!(!c.waiting());
        let r = completed(resume(&mem, w, &mut c));
        assert_eq!(r.unit, END | unit::UNIT_CHECK);
    }

    #[test]
    fn other_commands_are_rejected() {
        let mut c = Ibm3215::default();
        for command in [0x02, 0x05, 0x0C, 0x13, 0x1A, 0x07] {
            let mem = program(&[(command, 0, 1), (0x04, 0, 1)], &[]);
            assert_eq!(
                start(&mem, 0x100, &mut c),
                Start::Rejected {
                    unit: unit::UNIT_CHECK,
                    channel: 0
                },
                "{command:02X}"
            );
            assert_eq!(c.sense, COMMAND_REJECT);
        }
    }

    #[test]
    fn a_reset_ends_the_wait_and_forgets_the_request() {
        let mut c = Ibm3215::default();
        c.type_line(encode("X")).unwrap();
        c.type_line(encode("Y")).unwrap();
        c.reset();
        assert_eq!(quiet(&mut c), None);
        assert!(c.typed.is_empty());
        let mem = program(&[(0x0A, 0, 10)], &[]);
        waiting(start(&mem, 0x100, &mut c));
        c.reset();
        assert!(!c.proceed() && !c.waiting());
    }

    /// The operator's line may come between the read and the channel's
    /// question whether it waits (the line is typed on another thread):
    /// the read still waits, and takes the line when asked again.
    #[test]
    fn a_line_before_the_channel_asks() {
        struct Buffer(Vec<u8>);
        impl ferrite_ccw::DataTransfer for Buffer {
            fn fetch(&mut self, _: &mut [u8]) -> usize {
                0
            }
            fn store(&mut self, data: &[u8]) -> usize {
                self.0.extend_from_slice(data);
                data.len()
            }
        }
        let mut c = Ibm3215::default();
        let mut buf = Buffer(Vec::new());
        assert_eq!(c.execute(0x0A, &mut buf), 0);
        c.type_line(encode("LOGON")).unwrap();
        assert!(c.waiting());
        assert!(!c.waiting());
        assert_eq!(c.execute(0x0A, &mut buf), END);
        assert_eq!(buf.0, encode("LOGON"));
        // Halted before the question: no longer waits.
        assert_eq!(c.execute(0x0A, &mut buf), 0);
        c.halt();
        assert!(!c.waiting());
        // Reset before the question: likewise.
        assert_eq!(c.execute(0x0A, &mut buf), 0);
        c.reset();
        assert!(!c.waiting());
    }
}
