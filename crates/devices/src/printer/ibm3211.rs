//! The IBM 3211 printer on the 3811 printer control unit (GA24-3543-0),
//! with the print position indexing feature (GC28-3830-4 pp. 135, 139).
//!
//! A write transfers up to 132 bytes into the print line buffer (PLB),
//! presenting channel end, then prints and moves the form as the command
//! says, and presents device end. Immediate carriage commands present
//! channel end at initial selection and device end after the motion
//! (Figs. 6 to 8, pp. 13, 14; p. 8). The forms control buffer (FCB) holds
//! the form, one byte per line: the channel code in bits 4 to 7, and a
//! flag in bit 3 that means 8 lines per inch on the first line and the
//! last line of the form on another (pp. 10, 11). A space that reaches a
//! line of channel 12 ends with unit exception, one of channel 9 with unit
//! check and sense bit 7, never on a skip (pp. 17, 19); a skip to a
//! channel not in the form stops when the form passes its first line the
//! second time, with data check and line position (pp. 19, 24). The
//! universal character set buffer (UCSB) holds the 432 characters of the
//! train; a character of the line not on it prints as a blank, with data
//! check and print check unless data checks are blocked (p. 14). Fold
//! compares bits 2 to 7 only (p. 14, Fig. 9). Commands the printer does not
//! know get unit check alone, with command reject (p. 17).
//!
//! Model choices, the manual being silent:
//! - Until a UCSB is loaded the train prints every code: the buffers have
//!   no defined content after power-on (GC26-3902-1 p. 3-7), and JES2
//!   loads none. Until a FCB is loaded the form is 66 lines at 6 lines per
//!   inch, channel 1 on line 1 and channel 12 on line 60.
//! - An index byte, X'80' plus 1 to 32, may come first in Load FCB data;
//!   index n moves the line n - 1 positions right, and positions moved
//!   past the 132nd are not printed. X'80' and an index byte elsewhere get
//!   load check. A FCB or UCSB load that fails with load check leaves the
//!   buffer as it was.
//! - A write longer than the line gets incorrect length unless SLI, as on
//!   the 1403. Read PLB stores the 132 positions of the last line.
//! - Load UCSB takes up to 512 bytes without incorrect length, the length
//!   of IBM's UCS images for the 3211, which JES3's writer loads with that
//!   count and no SLI; the first 432 are the train, the rest is not used
//!   (N83, D175). p. 14 of the 1970 edition gives incorrect length beyond
//!   432.
//! - Skip to channel 0 (X'83', for error recovery) moves nothing; there is
//!   no suppressed motion to complete.
//! - Check Read (X'06') gives the check information of each position of
//!   the PLB: bit 5, the character was found on the train or is a blank or
//!   null code; bits 6 and 7, a print error or wrong parity, never (p. 16).
//! - Diagnostic Gate (X'07') changes the next command alone, and of its five
//!   uses only the one with Check Read is modelled, which then gives the
//!   forms control address register (p. 16). The manual does not say how the
//!   register counts. CP of VM/370 Release 6 does, which reads it before it
//!   loads a FCB (DMKCSB) and gives it to virtual machines (DMKVSP): its
//!   bit 0 is the 1 and its bit 7 the 128, and it is one more than the line,
//!   so X'40' at line 1. Every byte of the 132 has it.
//! - The diagnostic commands Diagnostic Write (X'05') and Raise Cover
//!   (X'6B') are not modelled and get command reject.
//! - Times (pp. 7, 8): the print cycle is 0.4427 ms per character of the
//!   train's array (48 until a UCSB is loaded, else the number of distinct
//!   characters), interlocked at 2,500 lines a minute; a space of one line
//!   takes 8.75 ms, of n > 10 lines 45.6 + 1.86 (n - 10) ms at 6 lines per
//!   inch and 34 + 1.39 (n - 10) ms at 8, between linearly; an immediate
//!   carriage command adds the 11.5 ms of successive ones.
//!
//! # The IBM 3203 printer, models 4 and 5
//!
//! [`Ibm3211::new`] with [`Model::Ibm3203M4`] or [`Model::Ibm3203M5`] is a
//! 3203, which programs drive as a 3211. Its own manuals (GA33-1515,
//! GA33-1529) are not at hand; what other books say of it:
//!
//! - Its commands are the 3211's, without Skip to Channel 0 (X'83') and
//!   Diagnostic Write (X'05'); Raise Cover (X'6B') is taken and does
//!   nothing (GX20-0406-0 p. 39). Its sense bytes are the 3211's
//!   (SC33-6329-00, B.2).
//! - The FCB is the 3211's (GC20-1807-7 p. 223). The printer has no
//!   indexing: it accepts an index byte and discards it (SC26-4567-02,
//!   11.2.1; GC28-3830-4 p. 140). The command reject of GC20-1807-7 p. 223
//!   is CP's answer to an operand of its own commands, in later editions a
//!   message of CP (SC24-5285-0 p. 199).
//! - The UCSB has 304 bytes: the 240 characters of the 1416 train, the
//!   1403's, and an associative field of 64 bytes (GC26-4056-1 pp. 172,
//!   173; SC24-5285-0 p. 195).
//! - It prints 1,200 alphameric lines a minute (GA22-7001-6 p. 7-43 for the
//!   model 4, GA32-0039-2 for both).
//!
//! Model choices for the 3203: where the books are silent it does as the
//! 3211 above, in what its buffers hold until they are loaded and in Check
//! Read and Diagnostic Gate, which it has (GX20-0406-0 p. 39). The
//! associative field is kept and read back, and not used: as on the 3211, a
//! character is compared with the train alone. Load UCSB of the model 5
//! takes 304 bytes, as "must be 304 bytes long" has it (SC24-5285-0 p. 195);
//! fewer get load check and incorrect length, more incorrect length alone.
//! The model 4 may be given fewer (same page), and no book at hand says what
//! comes of it: it takes from 240 bytes, the train, the positions after the
//! load being X'00'. The two sources for the discarded index byte name the
//! model 5 only; that the model 4 does the same is inferred. They do not say
//! what becomes of a first byte with bit 0 that is no index, X'80' or above
//! X'A0': it is discarded too. Times: the carriage is the 3211's; the
//! print cycle makes a line with a space of one take the 50 ms of 1,200
//! lines a minute for up to 48 characters, and grows with the array beyond.

use ferrite_ccw::{DataTransfer, Device, unit};

use super::{LINE, Output, Printed, text};
use crate::MILLISECOND;

/// Sense byte 0 bit 0 (p. 18): command reject.
pub const COMMAND_REJECT: u8 = 0x80;
/// Sense byte 0, bit 1 (p. 18): intervention required, the printer is not
/// ready.
pub const INTERVENTION_REQUIRED: u8 = 0x40;
/// Sense byte 0 bit 4: data check.
pub const DATA_CHECK: u8 = 0x08;
/// Sense byte 0 bit 6: load check.
pub const LOAD_CHECK: u8 = 0x02;
/// Sense byte 0 bit 7: channel 9 reached during a space.
pub const CHANNEL_9: u8 = 0x01;
/// Sense byte 1 bit 1: print check.
pub const PRINT_CHECK: u8 = 0x40;
/// Sense byte 1 bit 3: line position.
pub const LINE_POSITION: u8 = 0x10;

/// Check Read, bit 5 (p. 16): the character of the position was found on the
/// train, or is a blank or null code.
pub const PRINT_LINE_COMPLETE: u8 = 0x04;

/// The positions of the FCB (p. 10).
pub const FCB_LINES: usize = 180;
/// The bytes of the UCSB (p. 14).
pub const UCSB_BYTES: usize = 432;
/// The most bytes Load UCSB takes before incorrect length: IBM's UCS
/// images for the 3211 carry 512, the train and 80 bytes after it, and
/// JES3 loads them with that count and no SLI (N83, D175).
pub const UCSB_LOAD: usize = 512;
/// The characters of the 3203's train (GC26-4056-1 p. 172).
pub const TRAIN_3203: usize = 240;
/// The bytes of the 3203's UCSB: the train and the associative field
/// (GC26-4056-1 p. 172).
pub const UCSB_3203: usize = 304;
/// The flag bit of a FCB byte.
const FLAG: u8 = 0x10;

const MICROSECOND: u64 = MILLISECOND / 1000;

/// The form in the FCB.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Form {
    /// The channel (1 to 12) of each line, 0 for none.
    pub channels: Vec<u8>,
    /// 8 lines per inch rather than 6.
    pub eight_lpi: bool,
    /// The print position index, 1 to 32, if the image had an index byte.
    pub index: Option<u8>,
}

impl Default for Form {
    /// 66 lines at 6 lines per inch, channel 1 on line 1 and channel 12 on
    /// line 60 (a model choice).
    fn default() -> Self {
        let mut channels = vec![0; 66];
        channels[0] = 1;
        channels[59] = 12;
        Self {
            channels,
            eight_lpi: false,
            index: None,
        }
    }
}

impl Form {
    /// The bytes of the form as Load FCB takes them.
    pub fn image(&self) -> Vec<u8> {
        let last = self.channels.len() - 1;
        let lines = self.channels.iter().enumerate().map(|(i, &c)| {
            let flag = (i == 0 && self.eight_lpi) || (i == last && i > 0);
            c | if flag { FLAG } else { 0 }
        });
        self.index
            .map(|n| 0x80 | n)
            .into_iter()
            .chain(lines)
            .collect()
    }
}

/// The carriage action of a command (Figs. 6 and 7): space 0 to 3 lines,
/// or skip to channel 0 to 12.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Motion {
    Space(u8),
    Skip(u8),
}

fn motion(command: u8) -> Option<Motion> {
    match command >> 3 {
        a @ 0..=3 => Some(Motion::Space(a)),
        a @ 0x10..=0x1C => Some(Motion::Skip(a - 0x10)),
        _ => None,
    }
}

/// The time of a motion of the form over `lines` lines (p. 8).
fn carriage_time(lines: usize, eight_lpi: bool) -> u64 {
    // In microseconds: 8.75 ms for one line, the time for ten, and the
    // time of each line after.
    let (ten, each) = if eight_lpi {
        (34_000, 1_390)
    } else {
        (45_600, 1_860)
    };
    let us = match lines {
        0 => 0,
        1..=10 => 8_750 + (ten - 8_750) * (lines as u64 - 1) / 9,
        _ => ten + each * (lines as u64 - 10),
    };
    us * MICROSECOND
}

/// Which printer it is.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Model {
    /// The 3211 on the 3811.
    #[default]
    Ibm3211,
    /// The 3203 model 4.
    Ibm3203M4,
    /// The 3203 model 5.
    Ibm3203M5,
}

impl Model {
    /// A 3203.
    fn is_3203(self) -> bool {
        self != Model::Ibm3211
    }

    /// The fewest bytes Load UCSB takes without load check.
    fn ucsb_least(self) -> usize {
        match self {
            Model::Ibm3203M4 => TRAIN_3203,
            _ => self.ucsb(),
        }
    }

    /// The characters of the train, the first bytes of the UCSB.
    fn train(self) -> usize {
        match self {
            Model::Ibm3211 => UCSB_BYTES,
            Model::Ibm3203M4 | Model::Ibm3203M5 => TRAIN_3203,
        }
    }

    /// The bytes of the UCSB.
    fn ucsb(self) -> usize {
        match self {
            Model::Ibm3211 => UCSB_BYTES,
            Model::Ibm3203M4 | Model::Ibm3203M5 => UCSB_3203,
        }
    }

    /// The most bytes Load UCSB takes before incorrect length.
    fn ucsb_load(self) -> usize {
        match self {
            Model::Ibm3211 => UCSB_LOAD,
            Model::Ibm3203M4 | Model::Ibm3203M5 => UCSB_3203,
        }
    }
}

/// The printer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Ibm3211 {
    /// The 3211, or the 3203 that works as one.
    pub model: Model,
    /// The output.
    pub printed: Vec<Printed>,
    /// The form in the FCB.
    pub form: Form,
    /// The line of the form at the print position, from 0: the FCB
    /// address.
    pub line: usize,
    /// The UCSB, once loaded.
    pub ucsb: Option<Vec<u8>>,
    /// Fold: the comparison ignores bits 0 and 1.
    pub fold: bool,
    /// Block Data Check: characters not on the train print as blanks
    /// without data check.
    pub block_data_check: bool,
    plb: Vec<u8>,
    /// The check information of the PLB's positions, for Check Read.
    checks: Vec<u8>,
    /// Diagnostic Gate came before: the next command is modified.
    gate: bool,
    sense: [u8; 6],
    later: Option<(u64, u8)>,
    ready: bool,
    /// The printer became ready: to be presented as device end
    /// ([`Device::status`]).
    became_ready: bool,
}

impl Default for Ibm3211 {
    fn default() -> Self {
        Self {
            model: Model::default(),
            printed: Vec::new(),
            form: Form::default(),
            line: 0,
            ucsb: None,
            fold: false,
            block_data_check: false,
            plb: vec![0x40; LINE],
            checks: vec![PRINT_LINE_COMPLETE; LINE],
            gate: false,
            sense: [0; 6],
            later: None,
            ready: true,
            became_ready: false,
        }
    }
}

impl Ibm3211 {
    /// A printer of this model.
    pub fn new(model: Model) -> Self {
        Self {
            model,
            ..Self::default()
        }
    }

    /// The characters of the train, once loaded.
    fn train(&self) -> Option<&[u8]> {
        self.ucsb.as_deref().map(|u| &u[..self.model.train()])
    }

    /// The output as text (see [`Output::take_text`]).
    pub fn text(&self) -> String {
        text(&self.printed)
    }

    /// The sense bytes.
    pub fn sense(&self) -> [u8; 6] {
        self.sense
    }

    /// The forms control address register, as Check Read gives it after
    /// Diagnostic Gate: the line from 1, plus 1, its low-order bit first.
    fn address_register(&self) -> u8 {
        (self.line as u8 + 2).reverse_bits()
    }

    /// The print cycle (p. 7): 0.4427 ms per character of the array, at
    /// least the 24 ms of 2,500 lines a minute with a space of one line.
    /// The 3203: 1,200 lines a minute with 48 characters or fewer.
    fn print_time(&self) -> u64 {
        let array = match self.train() {
            None => 48,
            Some(u) => {
                let mut seen = [false; 256];
                u.iter().for_each(|&c| seen[usize::from(c)] = true);
                seen.iter().filter(|&&s| s).count() as u64
            }
        };
        let us = match self.model {
            Model::Ibm3211 => (array * 4427 / 10).max(24_000 - 8_750),
            _ => (50_000 - 8_750) * array.max(48) / 48,
        };
        us * MICROSECOND
    }

    /// Prints the PLB; whether a character was not on the train.
    fn print(&mut self) -> bool {
        let shift = usize::from(self.form.index.unwrap_or(1)) - 1;
        let mut line = vec![0x40; LINE];
        let mut missing = false;
        self.checks = vec![PRINT_LINE_COMPLETE; LINE];
        for (i, &c) in self.plb.iter().enumerate() {
            let Some(at) = line.get_mut(i + shift) else {
                break;
            };
            if c == 0x00 || c == 0x40 {
                continue;
            }
            let found = match self.train() {
                None => Some(c),
                Some(u) if self.fold => u.iter().copied().find(|t| t & 0x3F == c & 0x3F),
                Some(u) => u.contains(&c).then_some(c),
            };
            match found {
                Some(t) => *at = t,
                None => {
                    self.checks[i] = 0;
                    missing = true;
                }
            }
        }
        self.printed.push(Printed::Line(line));
        missing
    }

    /// Moves the form: the status of channel 12 or channel 9 reached on a
    /// space, or of a skip that found no line of its channel; and the
    /// lines moved.
    fn move_form(&mut self, m: Motion) -> (u8, usize) {
        let page = self.form.channels.len();
        match m {
            Motion::Space(0) | Motion::Skip(0) => (0, 0),
            Motion::Space(n) => {
                let mut status = 0;
                for _ in 0..n {
                    self.line = (self.line + 1) % page;
                    match self.form.channels[self.line] {
                        12 => status |= unit::UNIT_EXCEPTION,
                        9 => {
                            self.sense[0] |= CHANNEL_9;
                            status |= unit::UNIT_CHECK;
                        }
                        _ => {}
                    }
                }
                self.printed.push(Printed::Space(n));
                (status, usize::from(n))
            }
            Motion::Skip(channel) => {
                let mut lines = 0;
                let mut passes = 0;
                let found = loop {
                    self.line = (self.line + 1) % page;
                    lines += 1;
                    if self.form.channels[self.line] == channel {
                        break true;
                    }
                    if self.line == 0 {
                        passes += 1;
                        if passes == 2 {
                            break false;
                        }
                    }
                };
                self.printed.push(Printed::Skip { channel, lines });
                if found {
                    (0, lines)
                } else {
                    self.sense[0] |= DATA_CHECK;
                    self.sense[1] |= LINE_POSITION;
                    (unit::UNIT_CHECK, lines)
                }
            }
        }
    }

    /// Load FCB (p. 14): the bytes up to the flag of the last line, after
    /// an index byte if one comes first. The 3203 discards that byte.
    fn load_fcb(&mut self, data: &mut dyn DataTransfer) -> Option<Form> {
        let mut form = Form {
            channels: Vec::new(),
            eight_lpi: false,
            index: None,
        };
        let mut indexed = false;
        loop {
            let mut b = [0u8];
            if data.fetch(&mut b) == 0 {
                return None;
            }
            let b = b[0];
            let first = form.channels.is_empty();
            if first && !indexed && b & 0x80 != 0 {
                match (self.model, b & 0x7F) {
                    (Model::Ibm3203M4 | Model::Ibm3203M5, _) => {}
                    (Model::Ibm3211, n @ 1..=32) => form.index = Some(n),
                    _ => return None,
                }
                indexed = true;
                continue;
            }
            let channel = b & 0x0F;
            if b & 0xE0 != 0 || channel > 12 {
                return None;
            }
            form.channels.push(channel);
            match (first, b & FLAG != 0) {
                (true, flag) => form.eight_lpi = flag,
                (false, true) => return Some(form),
                (false, false) if form.channels.len() == FCB_LINES => return None,
                (false, false) => {}
            }
        }
    }
}

impl Device for Ibm3211 {
    fn execute(&mut self, command: u8, data: &mut dyn DataTransfer) -> u8 {
        const END: u8 = unit::CHANNEL_END | unit::DEVICE_END;
        if !matches!(command, 0x03 | 0x04) {
            self.sense = [0; 6];
        }
        // The gate is for this command, also one that is rejected.
        let gate = std::mem::take(&mut self.gate);
        // Not ready: intervention required for all but Sense (pp. 17, 18).
        if !self.ready && command != 0x04 {
            self.sense = [INTERVENTION_REQUIRED, 0, 0, 0, 0, 0];
            return unit::UNIT_CHECK;
        }
        let check = |sense: &mut [u8; 6], byte: usize, bits: u8| {
            sense[byte] |= bits;
            END | unit::UNIT_CHECK
        };
        match (command, command & 0x07, motion(command)) {
            (0x03, ..) => END,
            (0x07, ..) => {
                self.gate = true;
                END
            }
            (0x06, ..) if gate => {
                data.store(&[self.address_register(); LINE]);
                END
            }
            (0x06, ..) => {
                data.store(&self.checks);
                END
            }
            (0x04, ..) => {
                data.store(&self.sense);
                END
            }
            (0x63, ..) => match self.load_fcb(data) {
                Some(form) => {
                    self.form = form;
                    self.line = 0;
                    END
                }
                None => check(&mut self.sense, 0, LOAD_CHECK),
            },
            (0xFB, ..) => {
                // The train, on the 3211 then up to 80 bytes taken and not
                // used (N83), on the 3203 the associative field.
                let mut ucsb = vec![0; self.model.ucsb_load()];
                // The printer asks for the least it needs: with fewer the
                // channel indicates incorrect length too (GA22-7000-10
                // p. 13-70). What may follow it takes if it is there.
                let (least, rest) = ucsb.split_at_mut(self.model.ucsb_least());
                if data.fetch(least) < least.len() {
                    return check(&mut self.sense, 0, LOAD_CHECK);
                }
                data.fetch_up_to(rest);
                ucsb.truncate(self.model.ucsb());
                self.ucsb = Some(ucsb);
                END
            }
            // Raise Cover: no action occurs on the 3203 (GX20-0406-0 p. 39).
            (0x6B, ..) if self.model.is_3203() => END,
            (0x73, ..) => {
                self.block_data_check = true;
                END
            }
            (0x7B, ..) => {
                self.block_data_check = false;
                END
            }
            (0x43, ..) => {
                self.fold = true;
                END
            }
            (0x23, ..) => {
                self.fold = false;
                END
            }
            (0x02, ..) => {
                data.store(&self.plb);
                END
            }
            (0x0A, ..) => {
                match &self.ucsb {
                    Some(ucsb) => data.store(ucsb),
                    None => data.store(&vec![0; self.model.ucsb()]),
                };
                END
            }
            (0x12, ..) => {
                data.store(&self.form.image());
                self.line = 0;
                END
            }
            // Write: print, then move the form. Skip to channel 0 is no
            // write command.
            (_, 0x01, Some(m)) if m != Motion::Skip(0) => {
                let mut line = vec![0x40; LINE];
                data.fetch_up_to(&mut line);
                self.plb = line;
                let mut status = 0;
                if self.print() && !self.block_data_check {
                    self.sense[0] |= DATA_CHECK;
                    self.sense[1] |= PRINT_CHECK;
                    status |= unit::UNIT_CHECK;
                }
                let (moved, lines) = self.move_form(m);
                let time = self.print_time() + carriage_time(lines, self.form.eight_lpi);
                self.later = Some((time, unit::DEVICE_END | status | moved));
                unit::CHANNEL_END
            }
            // Immediate carriage. The 3203 has no skip to channel 0
            // (GX20-0406-0 p. 39).
            (_, 0x03, Some(m)) if !self.model.is_3203() || m != Motion::Skip(0) => {
                let (status, lines) = self.move_form(m);
                let time = carriage_time(lines, self.form.eight_lpi) + 11_500 * MICROSECOND;
                self.later = Some((time, unit::DEVICE_END | status));
                unit::CHANNEL_END
            }
            _ => {
                self.sense[0] = COMMAND_REJECT;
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
        self.sense = [INTERVENTION_REQUIRED, 0, 0, 0, 0, 0];
        Some(unit::DEVICE_END | unit::UNIT_CHECK)
    }

    fn reset(&mut self) {
        self.later = None;
        self.became_ready = false;
        self.gate = false;
        self.sense = [0; 6];
    }
}

impl Output for Ibm3211 {
    fn take_text(&mut self) -> String {
        text(&std::mem::take(&mut self.printed))
    }

    fn set_ready(&mut self, ready: bool) {
        self.became_ready |= ready && !self.ready;
        self.ready = ready;
        if ready {
            self.sense[0] &= !INTERVENTION_REQUIRED;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ferrite_ccw::{Ccw, Completion, Start, channel, start};
    use ferrite_mem::MainStorage;

    /// Runs one command on `bytes` at X'2000'.
    fn run(p: &mut Ibm3211, command: u8, flags: u8, bytes: &[u8]) -> (Start, MainStorage) {
        let mem = MainStorage::new(64 * 1024);
        mem.write(0x2000, bytes).unwrap();
        let count = bytes.len().max(1) as u64;
        let ccw = u64::from(command) << 56 | 0x2000u64 << 32 | u64::from(flags) << 24 | count;
        mem.write(0x100, &ccw.to_be_bytes()).unwrap();
        (start(&mem, 0x100, p), mem)
    }

    fn write(p: &mut Ibm3211, command: u8, line: &str) -> Completion {
        completed(run(p, command, 0, &ferrite_media::ebcdic::encode(line)).0)
    }

    /// Runs a control command without data: channel end and device end at
    /// initial selection.
    fn control(p: &mut Ibm3211, command: u8) {
        let (s, _) = run(p, command, 0, &[0]);
        assert_eq!(
            s,
            Start::Immediate {
                unit: unit::CHANNEL_END | unit::DEVICE_END,
                channel: 0,
                deferred: None
            }
        );
    }

    fn completed(s: Start) -> Completion {
        match s {
            Start::Completed(c) => c,
            other => panic!("{other:?}"),
        }
    }

    /// The form of FCB2STD1 as JES2 loads it on MVS/CE: index 1, 66
    /// lines, channels 1 to 8 every 6 lines, 10, 11, 12 and 9 on 63.
    fn std1() -> Vec<u8> {
        let mut lines = vec![0u8; 66];
        for (channel, line) in [
            (1, 1),
            (2, 7),
            (3, 13),
            (4, 19),
            (5, 25),
            (6, 31),
            (7, 37),
            (8, 43),
            (10, 49),
            (11, 55),
            (12, 61),
            (9, 63),
        ] {
            lines[line - 1] = channel;
        }
        lines[65] |= FLAG;
        [vec![0x81], lines].concat()
    }

    #[test]
    fn prints_lines_and_skips_by_the_fcb() {
        let mut p = Ibm3211::default();
        let c = completed(run(&mut p, 0x63, Ccw::SLI, &std1()).0);
        assert_eq!(c.unit, unit::CHANNEL_END | unit::DEVICE_END);
        assert_eq!(p.form.channels.len(), 66);
        assert_eq!(p.form.index, Some(1));
        assert_eq!(p.form.image(), std1());
        let c = write(&mut p, 0x09, "HELLO");
        assert_eq!((c.unit, c.channel, c.count), (unit::CHANNEL_END, 0, 0));
        assert!(matches!(c.deferred, Some((_, unit::DEVICE_END))));
        // Skip to channel 2 on line 7: five lines.
        write(&mut p, 0x91, "WORLD");
        assert_eq!(p.line, 6);
        // Skip to channel 1: a form feed.
        write(&mut p, 0x89, "END");
        assert_eq!(p.text(), "HELLO\nWORLD\n\n\n\n\nEND\x0C");
        assert_eq!(p.line, 0);
        // Longer than the line: incorrect length unless SLI.
        let long = "X".repeat(140);
        assert_eq!(
            write(&mut p, 0x01, &long).channel,
            channel::INCORRECT_LENGTH
        );
    }

    #[test]
    fn index_moves_the_line_right() {
        let mut p = Ibm3211::default();
        let mut image = std1();
        image[0] = 0x80 | 15;
        completed(run(&mut p, 0x63, Ccw::SLI, &image).0);
        write(&mut p, 0x01, &format!("AB{}YZ", "-".repeat(126)));
        let Printed::Line(l) = &p.printed[0] else {
            panic!()
        };
        assert_eq!(l.len(), LINE);
        assert_eq!(&l[..14], &[0x40; 14][..]);
        assert_eq!(&l[14..16], &ferrite_media::ebcdic::encode("AB")[..]);
        // YZ moved past the line.
        assert_eq!(l[131], ferrite_media::ebcdic::encode("-")[0]);
    }

    #[test]
    fn channels_9_and_12_on_a_space() {
        let mut p = Ibm3211::default();
        completed(run(&mut p, 0x63, Ccw::SLI, &std1()).0);
        p.line = 59;
        // Immediate space 1 to line 61, channel 12: unit exception.
        let (s, _) = run(&mut p, 0x0B, 0, &[0]);
        assert!(
            matches!(s, Start::Immediate { unit: unit::CHANNEL_END, deferred: Some((_, u)), .. } if u == unit::DEVICE_END | unit::UNIT_EXCEPTION)
        );
        // Write and space 2 to line 63, channel 9: unit check, sense bit 7.
        let c = write(&mut p, 0x11, "X");
        assert!(matches!(c.deferred, Some((_, u)) if u == unit::DEVICE_END | unit::UNIT_CHECK));
        assert_eq!(p.sense()[0], CHANNEL_9);
        // A skip passes channels 9 and 12 without either.
        p.line = 50;
        let (s, _) = run(&mut p, 0x8B, 0, &[0]);
        assert!(
            matches!(
                s,
                Start::Immediate {
                    deferred: Some((_, unit::DEVICE_END)),
                    ..
                }
            ),
            "{s:?}"
        );
        assert_eq!(p.line, 0);
    }

    #[test]
    fn a_skip_to_a_channel_not_in_the_form() {
        let mut p = Ibm3211 {
            line: 10,
            ..Ibm3211::default()
        };
        // Channel 5 is not in the default form: the form stops at line 1
        // the second time, 56 + 66 lines on.
        let (s, _) = run(&mut p, 0xAB, 0, &[0]);
        assert!(
            matches!(s, Start::Immediate { deferred: Some((_, u)), .. } if u == unit::DEVICE_END | unit::UNIT_CHECK)
        );
        assert_eq!(p.line, 0);
        assert_eq!(
            p.printed,
            vec![Printed::Skip {
                channel: 5,
                lines: 122
            }]
        );
        assert_eq!(p.sense()[..2], [DATA_CHECK, LINE_POSITION]);
    }

    #[test]
    fn load_checks_of_the_fcb() {
        let mut p = Ibm3211::default();
        let unit_check = |p: &mut Ibm3211, image: &[u8]| {
            let c = completed(run(p, 0x63, Ccw::SLI, image).0);
            assert_eq!(
                c.unit,
                unit::CHANNEL_END | unit::DEVICE_END | unit::UNIT_CHECK
            );
            assert_eq!(p.sense()[0], LOAD_CHECK);
        };
        // No flag on the last byte; a channel code of 13; an index byte
        // not first; index 0.
        unit_check(&mut p, &[0x01, 0x00, 0x00]);
        unit_check(&mut p, &[0x01, 0x0D, 0x10]);
        unit_check(&mut p, &[0x01, 0x81, 0x10]);
        unit_check(&mut p, &[0x80, 0x01, 0x10]);
        // More than 180 lines.
        let mut long = vec![0u8; 181];
        long[180] = FLAG;
        unit_check(&mut p, &long);
        // The form is the one before.
        assert_eq!(p.form, Form::default());
        // 8 lines per inch on the first line; two lines.
        completed(run(&mut p, 0x63, 0, &[0x11, 0x1C]).0);
        assert!(p.form.eight_lpi);
        assert_eq!(p.form.channels, vec![1, 12]);
    }

    #[test]
    fn the_ucsb_and_folding() {
        let mut p = Ibm3211::default();
        // A train of upper case letters and digits, repeated.
        let set = ferrite_media::ebcdic::encode("ABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789");
        let ucsb: Vec<u8> = set.iter().copied().cycle().take(UCSB_BYTES).collect();
        // Fewer than 432 bytes: load check.
        let c = completed(run(&mut p, 0xFB, 0, &ucsb[..400]).0);
        assert_eq!(c.unit & unit::UNIT_CHECK, unit::UNIT_CHECK);
        assert_eq!(c.channel, channel::INCORRECT_LENGTH);
        assert!(p.ucsb.is_none());
        // IBM's image, the train and 80 bytes, without SLI: no incorrect
        // length (N83); one byte more: incorrect length.
        let image = [ucsb.clone(), b"T11".to_vec(), vec![0x30; 77]].concat();
        let c = completed(run(&mut p, 0xFB, 0, &image).0);
        assert_eq!(
            (c.unit, c.channel),
            (unit::CHANNEL_END | unit::DEVICE_END, 0)
        );
        assert_eq!(p.ucsb.as_deref(), Some(&ucsb[..]));
        let c = completed(run(&mut p, 0xFB, 0, &[image.clone(), vec![0]].concat()).0);
        assert_eq!(c.channel, channel::INCORRECT_LENGTH);
        // The train alone: no incorrect length (p. 14).
        let c = completed(run(&mut p, 0xFB, 0, &ucsb).0);
        assert_eq!(
            (c.unit, c.channel),
            (unit::CHANNEL_END | unit::DEVICE_END, 0)
        );
        // Lower case is not on the train: blanks and a data check.
        let c = write(&mut p, 0x09, "Hello 42");
        assert!(matches!(c.deferred, Some((_, u)) if u == unit::DEVICE_END | unit::UNIT_CHECK));
        assert_eq!(p.sense()[..2], [DATA_CHECK, PRINT_CHECK]);
        // Blocked, no data check.
        control(&mut p, 0x73);
        let c = write(&mut p, 0x09, "Hello 42");
        assert!(matches!(c.deferred, Some((_, unit::DEVICE_END))));
        // Folded: lower case prints as upper case.
        control(&mut p, 0x7B);
        control(&mut p, 0x43);
        let c = write(&mut p, 0x09, "Hello 42");
        assert!(matches!(c.deferred, Some((_, unit::DEVICE_END))));
        assert_eq!(p.text(), "H     42\nH     42\nHELLO 42\n");
        // Read UCSB gives the train back.
        let (s, mem) = run(&mut p, 0x0A, 0, &[0; UCSB_BYTES]);
        completed(s);
        let mut back = vec![0; UCSB_BYTES];
        mem.read(0x2000, &mut back).unwrap();
        assert_eq!(back, ucsb);
    }

    /// Check Read: the bytes stored.
    fn check_read(p: &mut Ibm3211) -> Vec<u8> {
        let (s, mem) = run(p, 0x06, 0, &[0xFF; LINE]);
        let c = completed(s);
        assert_eq!(
            (c.unit, c.channel),
            (unit::CHANNEL_END | unit::DEVICE_END, 0)
        );
        let mut bytes = vec![0; LINE];
        mem.read(0x2000, &mut bytes).unwrap();
        bytes
    }

    #[test]
    fn the_diagnostic_gate_and_check_read() {
        for model in [Model::Ibm3211, Model::Ibm3203M4, Model::Ibm3203M5] {
            let mut p = Ibm3211::new(model);
            // The line plus 1, the low-order bit first: X'40' at line 1, as
            // CP of VM/370 looks for it.
            let mut register = |line: usize| {
                p.line = line - 1;
                control(&mut p, 0x07);
                let bytes = check_read(&mut p);
                assert!(bytes.iter().all(|&b| b == bytes[0]));
                bytes[0]
            };
            let values = [1, 2, 3, 7, 66, 180].map(&mut register);
            assert_eq!(values, [2u8, 3, 4, 8, 67, 181].map(u8::reverse_bits));
            assert_eq!(values[0], 0x40);
            // The gate is for the next command alone.
            p.line = 0;
            assert_eq!(check_read(&mut p), [PRINT_LINE_COMPLETE; LINE]);
            control(&mut p, 0x07);
            control(&mut p, 0x03);
            assert_eq!(check_read(&mut p), [PRINT_LINE_COMPLETE; LINE]);
            control(&mut p, 0x07);
            p.set_ready(false);
            let (rejected, _) = run(&mut p, 0x06, 0, &[0; LINE]);
            assert!(matches!(rejected, Start::Rejected { .. }));
            p.set_ready(true);
            assert_eq!(check_read(&mut p), [PRINT_LINE_COMPLETE; LINE]);
            control(&mut p, 0x07);
            p.reset();
            assert_eq!(check_read(&mut p), [PRINT_LINE_COMPLETE; LINE]);
        }
    }

    #[test]
    fn check_read_tells_what_is_not_on_the_train() {
        let mut p = Ibm3211::default();
        let set = ferrite_media::ebcdic::encode("ABC");
        let ucsb: Vec<u8> = set.iter().copied().cycle().take(UCSB_BYTES).collect();
        completed(run(&mut p, 0xFB, 0, &ucsb).0);
        write(&mut p, 0x09, "A B?C");
        let checks = check_read(&mut p);
        assert_eq!(checks[..6], [4, 4, 4, 0, 4, 4]);
        write(&mut p, 0x09, "ABC");
        assert_eq!(check_read(&mut p), [PRINT_LINE_COMPLETE; LINE]);
    }

    #[test]
    fn rejects_unknown_commands() {
        let mut p = Ibm3211::default();
        for command in [0x81, 0xE4, 0xE9, 0x05, 0x6B] {
            let (s, _) = run(&mut p, command, 0, &[0]);
            assert_eq!(
                s,
                Start::Rejected {
                    unit: unit::UNIT_CHECK,
                    channel: 0
                },
                "{command:02X}"
            );
            assert_eq!(p.sense()[0], COMMAND_REJECT);
        }
        // Sense: six bytes, kept by no-op and sense.
        control(&mut p, 0x03);
        let (s, mem) = run(&mut p, 0x04, 0, &[0; 6]);
        assert_eq!(completed(s).count, 0);
        assert_eq!(mem.read_u8(0x2000).unwrap(), COMMAND_REJECT);
    }

    #[test]
    fn times() {
        assert_eq!(carriage_time(1, false), 8_750 * MICROSECOND);
        assert_eq!(carriage_time(10, false), 45_600 * MICROSECOND);
        assert_eq!(carriage_time(12, false), 49_320 * MICROSECOND);
        assert_eq!(carriage_time(11, true), 35_390 * MICROSECOND);
        // 48 characters: 21.25 ms, 2,000 lines a minute with a space.
        let p = Ibm3211::default();
        assert_eq!(p.print_time(), 21_249 * MICROSECOND);
        // The 3203: 1,200 lines a minute with a space.
        let mut p = Ibm3211::new(Model::Ibm3203M5);
        let line = |p: &Ibm3211| p.print_time() + carriage_time(1, false);
        assert_eq!(line(&p), 50 * MILLISECOND);
        // 60 characters on the train; the associative field does not count.
        let train: Vec<u8> = (0x41..0x7D).cycle().take(TRAIN_3203).collect();
        p.ucsb = Some([train, (0x80..0xC0).collect()].concat());
        assert_eq!(p.print_time(), 41_250 * 60 / 48 * MICROSECOND);
    }

    #[test]
    fn the_3203_discards_the_index_byte() {
        let mut p = Ibm3211::new(Model::Ibm3203M5);
        for index in [0x81, 0x80 | 15, 0x80 | 33, 0x80] {
            let mut image = std1();
            image[0] = index;
            let c = completed(run(&mut p, 0x63, 0, &image).0);
            assert_eq!(
                (c.unit, c.channel),
                (unit::CHANNEL_END | unit::DEVICE_END, 0),
                "{index:02X}"
            );
            // The form is there, without the index.
            assert_eq!(p.form.index, None);
            assert_eq!(p.form.image(), std1()[1..]);
        }
        write(&mut p, 0x91, "LEFT");
        assert_eq!(p.line, 6);
        assert_eq!(p.text(), "LEFT\n\n\n\n\n\n");
        // One index byte only, and only first.
        for image in [&[0x81, 0x81, 0x01, 0x10][..], &[0x01, 0x81, 0x10]] {
            let c = completed(run(&mut p, 0x63, Ccw::SLI, image).0);
            assert_eq!(c.unit & unit::UNIT_CHECK, unit::UNIT_CHECK);
            assert_eq!(p.sense()[0], LOAD_CHECK);
        }
    }

    #[test]
    fn the_ucsb_of_the_3203() {
        const END: u8 = unit::CHANNEL_END | unit::DEVICE_END;
        let mut p = Ibm3211::new(Model::Ibm3203M5);
        // Until a load every code prints, and the buffer reads as zeros.
        write(&mut p, 0x09, "Hello 42");
        let (s, _) = run(&mut p, 0x0A, 0, &[0xFF; UCSB_3203]);
        assert_eq!(completed(s).count, 0);
        let set = ferrite_media::ebcdic::encode("ABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789");
        let train: Vec<u8> = set.iter().copied().cycle().take(TRAIN_3203).collect();
        // Too few bytes, load check: for a model 5 fewer than the buffer,
        // for a model 4 fewer than the train.
        let mut m4 = Ibm3211::new(Model::Ibm3203M4);
        for (p, load) in [
            (&mut p, [train.clone(), vec![0; 63]].concat()),
            (&mut m4, train[..239].to_vec()),
        ] {
            let c = completed(run(p, 0xFB, 0, &load).0);
            assert_eq!(c.unit, END | unit::UNIT_CHECK);
            assert_eq!(c.channel, channel::INCORRECT_LENGTH);
            assert_eq!(p.sense()[0], LOAD_CHECK);
            assert!(p.ucsb.is_none());
        }
        let c = completed(run(&mut m4, 0xFB, 0, &train).0);
        assert_eq!((c.unit, c.channel), (END, 0));
        assert_eq!(m4.ucsb, Some([train.clone(), vec![0; 64]].concat()));
        // IBM's image, the train and the associative field, here with a
        // code that is not on the train; one byte more, incorrect length.
        let image = [train, vec![0x81; 64]].concat();
        let c = completed(run(&mut p, 0xFB, 0, &image).0);
        assert_eq!((c.unit, c.channel), (END, 0));
        let c = completed(run(&mut p, 0xFB, 0, &[image.clone(), vec![0]].concat()).0);
        assert_eq!(c.channel, channel::INCORRECT_LENGTH);
        let c = write(&mut p, 0x09, "aB");
        assert!(matches!(c.deferred, Some((_, u)) if u == unit::DEVICE_END | unit::UNIT_CHECK));
        assert_eq!(p.sense()[..2], [DATA_CHECK, PRINT_CHECK]);
        assert_eq!(p.text(), "Hello 42\n B\n");
        // Read UCSB gives all 304 bytes back.
        let (s, mem) = run(&mut p, 0x0A, 0, &[0; UCSB_3203]);
        assert_eq!(completed(s).count, 0);
        let mut back = vec![0; UCSB_3203];
        mem.read(0x2000, &mut back).unwrap();
        assert_eq!(back, image);
    }

    #[test]
    fn the_commands_of_the_3203() {
        let mut p = Ibm3211::new(Model::Ibm3203M5);
        // Raise Cover does nothing; the 3203 has no skip to channel 0 and
        // no Diagnostic Write, nor the 1403's gate and load with fold.
        control(&mut p, 0x6B);
        for command in [0x83, 0x05, 0xEB, 0xF3, 0xE4] {
            let (s, _) = run(&mut p, command, 0, &[0]);
            assert_eq!(
                s,
                Start::Rejected {
                    unit: unit::UNIT_CHECK,
                    channel: 0
                },
                "{command:02X}"
            );
            assert_eq!(p.sense()[0], COMMAND_REJECT);
        }
        assert!(p.printed.is_empty());
        // The 3211 takes the skip, which moves nothing.
        let (s, _) = run(&mut Ibm3211::default(), 0x83, 0, &[0]);
        assert!(matches!(
            s,
            Start::Immediate {
                unit: unit::CHANNEL_END,
                ..
            }
        ));
    }
}
