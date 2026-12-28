//! A line of the IBM 2703 Transmission Control (GA27-2703-2, cited as
//! [2703], with A27-3012-0 as [OEM] where the 2703's own manual is
//! silent, D69): start/stop lines with the Telegraph Terminal Control
//! Type II, for TWX stations (Teletype Models 33 and 35, 8-level code,
//! 110 bps), with IBM Terminal Control Type I, for the IBM 2741 (below),
//! and with the Synchronous Terminal Control for EBCDIC, for BSC
//! ([`bsc`]).
//!
//! The host side is a [`Line`]: whether the data set is ready (a call is
//! there), the characters that arrive, the ones sent, a break from the
//! terminal. Characters cross it as the channel has them: a TWX character
//! is the USASCII code with its bits in reverse order, the eighth bit in
//! bit 7 ([OEM] Figs. 2-36, 2-37, pp. 2-52, 2-53; [`twx`]); the terminal's
//! emulation on the host side translates.
//!
//! - Commands ([2703] Fig. 7, p. 26): Write, Read, Inhibit, Prepare,
//!   Enable, Disable, Break, Sense, No-op; the 2702's set-address
//!   commands are No-ops. Poll and Search are rejected on a TWX line, as
//!   Dial without the Autocall feature, Reserve and Release without the
//!   Two-Processor Switch.
//! - Channel end and device end come together ([2703] p. 11); the 2703
//!   never presents attention ([OEM] Fig. 2-8, p. 2-26): a line that
//!   drops shows on the command that runs or comes next, as unit check
//!   with intervention required.
//! - Read and Inhibit end on WRU, XON, XOFF (channel end and device end)
//!   and EOT (with unit exception), which are stored; delete is not
//!   stored ([2703] p. 44). A character beyond the count is lost data
//!   ([2703] p. 31). Read ends with timeout when no character comes for
//!   28 seconds ([2703] pp. 24, 34); Inhibit has no timer ([2703] p. 27).
//! - Prepare takes the first character that comes, without storing it,
//!   and ends with channel end and device end, or with unit exception at
//!   EOT; a break ends it as a character ([2703] p. 27).
//! - Enable on a switched line arms the data set's automatic answering
//!   (the enable latch) and ends when a call is answered, without a
//!   timeout; on a leased line it ends at once. Disable hangs up a
//!   switched line ([2703] pp. 21, 28-30).
//! - A break from the terminal holds the line at space for [`BREAK`]
//!   ([`Call::hold`]), from the channel's first ask after it began, by the
//!   channel's time ([`Device::timer`]); while it lasts, every command it
//!   ends ends so, each once the channel has told it the time (D170 Q2).
//!   It ends a Write with unit check and intervention required ([2703] p.
//!   44, as TK5's TCAM takes it; p. 34 and [OEM] Fig. 2-15 have data
//!   check, D170 Q1, N81), a Read or Inhibit with unit check and
//!   intervention required ([2703] pp. 33, 34).
//! - Halt I/O ([2703] pp. 15, 29-31): an Enable whose call has not come
//!   ends with unit exception, and the line no longer answers; a Read or
//!   Inhibit that has received characters ends with unit check and lost
//!   data, and they are lost.
//! - Sense: one byte, reset by every command but No-op, Sense and the
//!   set-address commands ([2703] p. 31).
//!
//! IBM Terminal Control Type I ([2703] pp. 39-42, 46; [OEM] pp. 2-40,
//! 2-41): the characters are six bits B A 8 4 2 1 and an odd check bit C,
//! in bits 1 to 7 of the byte ([`ibm1`]).
//!
//! - The modes: circled C, Disable and a reset put the line in the
//!   control mode; circled D received there begins the text-in mode, sent
//!   there or in the text-in mode the text-out mode. The control mode and
//!   circled D received or sent in it set lower case.
//! - Upper case, lower case, idle and delete received are not stored; in
//!   the text-in mode the shifts set the case, which is bit 0 of each byte
//!   stored. In the text-out mode a byte whose bit 0 differs from the case
//!   sends upper or lower case first; bit 0 itself is not sent.
//! - A Read or Inhibit ends at circled C, stored (with unit exception,
//!   but not with the 2741 Break feature), circled N in the control mode
//!   (unit exception) or in the text-out mode (data check), circled Y in
//!   the control or text-out mode, circled B in the text with the block
//!   check after it; circled D received in the control mode is stored. A
//!   character of even parity, received or sent, sets data check at the
//!   command's end. A Read times out after [`FIRST`] in the control mode,
//!   [`IDLE`] in the text ([2703] p. 32).
//! - Prepare takes a character, which acts as under Read.
//! - Break is rejected without the 2741 Break feature ([2703] p. 32); with
//!   it Break is taken, and a break while the line sends ends the Write
//!   with intervention required ([2703] p. 46). A break during a read ends
//!   it with intervention required and data check.
//!
//! Time: the timer between characters is the line's protocol and runs in
//! both modes, by the time the channel gives ([`Device::timer`]):
//! virtual time, or the host's clock in the real-time mode. A Write or
//! Break takes the time of its characters at the line's speed only in
//! virtual time ([`Pace::Line`]); in the real-time mode, which takes no
//! device times (D38), it ends when the host side has taken what came
//! before it, and [`FLOOR`] after it began at the earliest
//! ([`Pace::Host`]): TCAM's monitor for TSO on a TWX line is an endless
//! chain of Writes (GY30-2029-3 p. 669), which must not spin in the
//! channel.
//!
//! Model choices: the block check after circled B is taken and not
//! compared (no 2741 sends one); a Write sends a character of even parity
//! as given. Characters that come while no read-type command runs
//! are kept for the next one, up to [`TYPE_AHEAD`] (the 2703 has no such
//! buffer; a Teletype user typing during output loses nothing); so a
//! character is never being received when a Write starts, and Write
//! never ends with unit exception. Characters beyond the count of a Read
//! stay for the next one. The ending characters are compared without
//! their eighth bit, which the 2703 does not check. A Write takes its
//! data from storage at its end; Halt I/O ends it with channel end and
//! device end, nothing sent. A Write whose data chain loops back (TCAM's
//! idles, a TIC back to the Write until the message is ready) waits a
//! pass of the loop at a time, and sends its data once the program has
//! broken the loop; the idles of the passes are not sent (D70). Halt I/O ends a Read or Inhibit that has
//! received nothing, and a Prepare, with channel end and device end (the
//! manuals do not say for the Read; for the Prepare they differ: GA27-2703 p. 29). Wrap (the diagnostic
//! loop to the lowest line) is rejected. A system or selective reset ends the command that waits, and
//! hangs up a switched line.

use std::collections::VecDeque;
use std::ops::Range;
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::Instant;

use ferrite_ccw::{DataTransfer, Device, unit};

use crate::MILLISECOND;

pub mod bsc;

/// The sense bits ([2703] pp. 31-34).
pub mod sense {
    /// Bit 0: a command not valid on the line.
    pub const COMMAND_REJECT: u8 = 0x80;
    /// Bit 1: the data set is not ready (no call, or it dropped), or the
    /// line was held at space during a read or a write ([2703] p. 44,
    /// D170).
    pub const INTERVENTION_REQUIRED: u8 = 0x40;
    /// Bit 2.
    pub const BUS_OUT_CHECK: u8 = 0x20;
    /// Bit 3.
    pub const EQUIPMENT_CHECK: u8 = 0x10;
    /// Bit 4: on IBM Terminal Control Type I a character of even parity,
    /// circled N in the text-out mode, a break during a read ([2703] pp.
    /// 32, 41, 46); BSC's block check ([`bsc`](crate::ibm2703::bsc)). [2703] p. 34 and [OEM]
    /// Fig. 2-15 have it for a break during a TWX write too, p. 44
    /// intervention required, which Ferrite takes (D170 Q1, N81).
    pub const DATA_CHECK: u8 = 0x08;
    /// Bit 5.
    pub const OVERRUN: u8 = 0x04;
    /// Bit 6: a character the channel could not take.
    pub const LOST_DATA: u8 = 0x02;
    /// Bit 7: the line was idle too long.
    pub const TIMEOUT: u8 = 0x01;
}

/// The timer between received characters ([2703] p. 24), in TOD-clock
/// units.
pub const IDLE: u64 = 28_000 * MILLISECOND;

/// One character on a TWX line: 11 bits at 110 bps, in TOD-clock units.
pub const CHARACTER: u64 = 100 * MILLISECOND;

/// One character on a 2741 line, about 15 characters a second at 134.5
/// bps, in TOD-clock units: the time a read holds its next characters
/// after data chaining took a CCW with the PCI flag (D168 Q3, a model
/// choice, N80).
pub const CHARACTER_2741: u64 = 67 * MILLISECOND;

/// How long a break holds the line at space, from the channel's first ask
/// after the terminal began it, in TOD-clock units: the 2741's ATTN; a
/// Teletype's lasts as long as its key is down and telnet's BREAK has no
/// length, so the same on TWX (D170 Q2, N81).
pub const BREAK: u64 = 200 * MILLISECOND;

/// The least time of a Write or Break in the real-time mode, in TOD-clock
/// units.
pub const FLOOR: u64 = MILLISECOND;

/// The characters kept for the next read-type command.
pub const TYPE_AHEAD: usize = 4096;

/// The characters sent and not yet taken by the host side at which a
/// Write waits for it.
pub const SENDING: usize = 4096;

/// The TWX characters that end a read-type command ([OEM] Fig. 2-37, p.
/// 2-53), as the channel has them, without the eighth bit (bit 7).
pub mod twx {
    /// WRU (who are you, USASCII ENQ).
    pub const WRU: u8 = 0xA0;
    /// XON (DC1).
    pub const XON: u8 = 0x88;
    /// XOFF (DC3).
    pub const XOFF: u8 = 0xC8;
    /// EOT.
    pub const EOT: u8 = 0x20;
    /// Delete (all marking).
    pub const DELETE: u8 = 0xFE;

    /// A USASCII character as the 2703 gives it to the channel: its bits
    /// in reverse order, the eighth bit `mark` in bit 7.
    pub fn from_ascii(c: u8, mark: bool) -> u8 {
        (c & 0x7F | if mark { 0x80 } else { 0 }).reverse_bits()
    }

    /// The USASCII character of a TWX character from the channel.
    pub fn to_ascii(b: u8) -> u8 {
        b.reverse_bits() & 0x7F
    }
}

/// Signals the I/O system of the line's CPC that the line changed.
pub type Signal = Arc<dyn Fn() + Send + Sync>;

/// How long a Write or Break takes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pace {
    /// The time of its characters at the line's speed (virtual time).
    Line,
    /// Until the host side has taken what was sent before, [`FLOOR`] at
    /// least (the real-time mode, D38).
    Host,
}

/// How the command's timer starts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Start {
    /// With this time.
    Time(u64),
    /// As a Read's timer: by the mode the characters received leave the
    /// line in ([`FIRST`] in the control mode of IBM Terminal Control
    /// Type I, [`IDLE`] otherwise).
    Read,
}

/// What the line's command waits for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Waits {
    /// Enable on a switched line: a call.
    Enable,
    /// A BSC Read: an ending character, or more than `count`
    /// characters.
    Read { count: usize },
    /// A start/stop Read (timed) or Inhibit, which moves its characters
    /// into storage as they arrive (D168): an ending character, no room
    /// left in its data chain, the line's end or break.
    Take,
    /// Prepare: a character.
    Prepare,
    /// Write or Break: the time of its characters.
    Send,
    /// Dial (BSC): the host side's call.
    Dial,
    /// A command of a BSC line in the Transparent Wait Mode: the time,
    /// which tells whether the mode has run out ([`bsc`]).
    Clock,
}

/// A start/stop read's hold after data chaining took a CCW with the PCI
/// flag (D168 Q3): one character time of the line, and the interruption
/// presented, before it moves the next character.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Hold {
    /// No hold.
    #[default]
    No,
    /// The hold begins at the channel's next ask ([`Device::timer`]).
    Arm,
    /// Until this time.
    Until(u64),
    /// The time has passed; the read goes on once the interruption has
    /// been presented.
    Over,
}

#[derive(Debug, Default)]
struct State {
    /// The call there (Data Set Ready).
    call: Option<u64>,
    /// The calls answered so far.
    calls: u64,
    /// A call this side hung up (Disable, a reset) whose host side has
    /// not yet been told: the line answers no other call until then.
    hung_up: Option<u64>,
    /// The characters received and not yet taken.
    input: VecDeque<u8>,
    /// The characters received so far, over all calls.
    received: u64,
    /// The host side gives whole transmissions ([`Call::give`]) and asks
    /// what became of them.
    gives: bool,
    /// Of the characters received, those that a BSC line gave up without
    /// a Read ([`Self::void`]), for a host side that asks.
    voided: Vec<Range<u64>>,
    /// What the program had read when a BSC line's last Write began.
    turned: Turned,
    /// A BSC line's last Read since that Write ended without a character.
    empty: bool,
    /// The Writes whose characters are in `output`, a BSC line's.
    writes: Vec<Wrote>,
    /// IBM Terminal Control Type I: the mode, and the line's case, one for
    /// both directions ([2703] p. 18, MCW-1 "Shift"), set by the shift
    /// characters received in the text-in mode and sent in the text-out
    /// mode ([OEM] pp. 2-40, 2-41).
    mode: Mode,
    upper: bool,
    /// The terminal holds the line at space ([`Call::hold`]), until
    /// `held_until`, which the channel's first ask after the hold began
    /// sets ([`BREAK`], D170 Q2).
    held: bool,
    held_until: Option<u64>,
    /// The channel has told the command that runs the time
    /// ([`Device::timer`]): a command sees a held line only then, so that
    /// the hold ends by the channel's time.
    timed: bool,
    /// The characters sent, for the host side.
    output: Vec<u8>,
    /// Breaks sent, for the host side.
    breaks: u32,
    /// The device was reset and the call goes on (a leased line), for the
    /// host side: the characters of `output` sent before it.
    reset: Option<usize>,
    /// The host side tells when it has acted on what it took
    /// ([`Line::count_acts`]): the end of a run waits for that.
    counts: bool,
    /// The characters the host side took and has not yet acted on.
    unacted: usize,
    /// The command that waits, and for what.
    waits: Option<(u8, Waits)>,
    /// When a command last ended, on the host's clock.
    ended: Option<Instant>,
    /// The command waits and the channel has not yet been told.
    accepted: bool,
    /// The command's timer starts at the channel's next ask
    /// ([`Device::timer`]).
    start: Option<Start>,
    /// When the command's timer runs out.
    deadline: Option<u64>,
    /// It has.
    expired: bool,
    /// A start/stop read holds its next characters after data chaining
    /// took a CCW with the PCI flag (D168 Q3).
    hold: Hold,
    /// The read has moved characters into storage.
    moved: bool,
    /// The read took a character without its odd parity (IBM Terminal
    /// Control Type I): data check at its end.
    vrc: bool,
    sense: u8,
    /// A BSC line's own state.
    bsc: bsc::Bsc,
}

impl State {
    /// Whether a call is there.
    fn connected(&self) -> bool {
        self.call.is_some()
    }

    /// Whether the command that runs sees the line held at space: the
    /// terminal holds it, and the channel has told the command the time.
    fn broken(&self) -> bool {
        self.held && self.timed
    }

    /// The characters received and not taken are given up, and the host
    /// side is told which (a BSC line: a Write begins, or a Read is
    /// halted).
    fn void(&mut self) {
        if self.gives && !self.input.is_empty() {
            let from = self.received - self.input.len() as u64;
            self.voided.push(from..self.received);
        }
        self.input.clear();
    }

    /// The call ends from this side: Disable, a reset.
    fn hang_up(&mut self) {
        if let Some(call) = self.call.take() {
            self.hung_up = Some(call);
            self.input.clear();
            self.held = false;
            self.held_until = None;
        }
    }

    /// IBM Terminal Control Type I: the control mode. Its case is lower;
    /// the case is set when circled D begins a text.
    fn enter_control(&mut self) {
        self.mode = Mode::Control;
    }

    /// The command's timer stops.
    fn stop_timer(&mut self) {
        self.start = None;
        self.deadline = None;
        self.expired = false;
    }
}

/// A line between a 2703 and its host side.
pub struct Line {
    state: Mutex<State>,
    /// The host side waits here for what is sent ([`Call::wait`]).
    sending: Condvar,
    /// The end of a run waits here for the host side to have taken and
    /// acted on what was sent ([`Line::acted`]).
    acting: Condvar,
    signal: Signal,
    switched: bool,
    pace: Pace,
}

impl std::fmt::Debug for Line {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Line")
            .field("switched", &self.switched)
            .field("pace", &self.pace)
            .finish()
    }
}

impl Line {
    /// A line with a switched data set (automatic answering) or a leased
    /// one, sending at `pace`; `signal` tells its CPC's I/O system of a
    /// change.
    pub fn new(switched: bool, pace: Pace, signal: Signal) -> Arc<Self> {
        Arc::new(Self {
            state: Mutex::default(),
            sending: Condvar::new(),
            acting: Condvar::new(),
            signal,
            switched,
            pace,
        })
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap()
    }

    fn can_answer(&self, s: &State) -> bool {
        !s.connected()
            && s.hung_up.is_none()
            && (!self.switched || matches!(s.waits, Some((_, Waits::Enable))))
    }

    /// Whether the line answers a call now: a switched line whose Enable
    /// waits for one, a leased line without one.
    pub fn answers(&self) -> bool {
        self.can_answer(&self.state())
    }

    /// A call comes: answered if the line answers ([`Self::answers`]).
    pub fn call(self: &Arc<Self>) -> Option<Call> {
        let s = self.state();
        if !self.can_answer(&s) {
            return None;
        }
        Some(self.answer(s))
    }

    /// The call that comes is answered.
    fn answer(self: &Arc<Self>, mut s: MutexGuard<'_, State>) -> Call {
        s.calls += 1;
        let id = s.calls;
        s.call = Some(id);
        // What the last call left for the Read that saw it end.
        s.input.clear();
        s.voided.clear();
        s.bsc.called();
        drop(s);
        (self.signal)();
        Call {
            line: Arc::clone(self),
            id,
        }
    }

    /// Whether a call is there.
    pub fn connected(&self) -> bool {
        self.state().connected()
    }

    /// Since when no command is on the line, on the host's clock: none
    /// while one waits, as a Read without an end, or before the first. A
    /// line without any for long is one no program drives (D236).
    pub fn unused(&self) -> Option<Instant> {
        let s = self.state();
        if s.waits.is_some() { None } else { s.ended }
    }

    /// The host side may have something to take.
    fn sent(&self) {
        self.sending.notify_all();
    }

    /// The host side sends what it takes over a connection by a thread of
    /// its own, and tells by [`Self::acted`] when it has acted on it, so
    /// that the end of a run waits for that ([`Device::drain`]): TCPNJE's
    /// far station.
    pub fn count_acts(&self) {
        self.state().counts = true;
    }

    /// The host side has acted on `n` characters it took: what it sends
    /// for them has gone out, or will not go.
    pub fn acted(&self, n: usize) {
        let mut s = self.state();
        s.unacted = s.unacted.saturating_sub(n);
        drop(s);
        self.acting.notify_all();
    }

    /// The end of a run waits until `until` for the host side to have
    /// taken what was sent and acted on it ([`Self::count_acts`]): the
    /// characters still not acted on then. Without a host side that
    /// counts, none.
    pub fn unacted(&self, until: Instant) -> usize {
        let mut s = self.state();
        loop {
            if !s.counts {
                return 0;
            }
            // A call's characters not taken yet; those of a call gone
            // with no host side to take them are for no one.
            let untaken = if s.call.is_some() || s.hung_up.is_some() {
                s.output.len()
            } else {
                0
            };
            let left = untaken + s.unacted;
            let now = Instant::now();
            if left == 0 || now >= until {
                return left;
            }
            s = self.acting.wait_timeout(s, until - now).unwrap().0;
        }
    }
}

/// What the host side takes from a call.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Sent {
    /// The characters sent, as the channel had them.
    pub characters: Vec<u8>,
    /// The Writes that sent them, in order; a BSC line's alone.
    pub writes: Vec<Wrote>,
    /// Breaks sent since.
    pub breaks: u32,
    /// The device was reset, and the call goes on, as a leased line's
    /// does: so many of the characters were sent before the (last) reset.
    /// The program that sent them is gone.
    pub reset: Option<usize>,
    /// The call is over: this side hung up, or the terminal did.
    pub ended: bool,
}

/// A Write on a BSC line.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Wrote {
    /// Where its characters begin among those of [`Sent`].
    pub at: usize,
    /// What the program had read when it began.
    pub turned: Turned,
}

/// What the program had read when a Write began: to that its characters
/// are the answer.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Turned {
    /// The characters received by then: of what has a place before this
    /// ([`Call::give`]), the program has read all that is not void.
    pub received: u64,
    /// The last Read before it, if one came after the Write before, ended
    /// without a character: with timeout, or halted.
    pub empty: bool,
}

/// A call on a line, for its host side: the terminal's characters and
/// break in, what the line sends out. Once the call is over, it has no
/// effect on the line.
#[derive(Debug)]
pub struct Call {
    line: Arc<Line>,
    id: u64,
}

impl Call {
    fn current(&self, s: &State) -> bool {
        s.call == Some(self.id)
    }

    /// Characters arrive from the terminal, as the channel has them; what
    /// is beyond [`TYPE_AHEAD`] is lost.
    pub fn receive(&self, characters: &[u8]) {
        let s = self.line.state();
        let room = TYPE_AHEAD.saturating_sub(s.input.len());
        self.arrive(s, &characters[..characters.len().min(room)]);
    }

    /// A transmission arrives whole or not at all: its place among all
    /// that came on the line, by which [`Self::voided`] names it. The place is
    /// empty if the line did not take it: the call is over, or it has no
    /// room beside what waits for a Read ([`TYPE_AHEAD`]); with nothing
    /// there a transmission of any length has room.
    ///
    /// # Errors
    ///
    /// The line did not take it, as earlier ones have become void since
    /// the last [`Self::voided`]: these. The host side may want to give
    /// them first.
    pub fn give(&self, transmission: &[u8]) -> Result<Range<u64>, Vec<Range<u64>>> {
        let mut s = self.line.state();
        s.gives = true;
        if !s.voided.is_empty() {
            return Err(std::mem::take(&mut s.voided));
        }
        if !s.input.is_empty() && s.input.len() + transmission.len() > TYPE_AHEAD {
            return Ok(s.received..s.received);
        }
        Ok(self.arrive(s, transmission))
    }

    /// The places, of what was given ([`Self::give`]), that no Read took
    /// before the program wrote, or halted a Read: the program did not get
    /// them, and will not. Told once.
    pub fn voided(&self) -> Vec<Range<u64>> {
        std::mem::take(&mut self.line.state().voided)
    }

    /// The characters are on the line, if the call is not over: their
    /// place.
    fn arrive(&self, mut s: MutexGuard<'_, State>, characters: &[u8]) -> Range<u64> {
        let from = s.received;
        if !self.current(&s) || characters.is_empty() {
            return from..from;
        }
        s.input.extend(characters);
        s.received += characters.len() as u64;
        let place = from..s.received;
        if matches!(s.waits, Some((0x02, _))) {
            s.start = Some(Start::Read);
        }
        drop(s);
        (self.line.signal)();
        place
    }

    /// The terminal holds the line at space (its BREAK key) for [`BREAK`],
    /// from the channel's next ask; a break while it lasts begins it anew.
    /// While it lasts every command that a break ends ends so, not only the
    /// first (D170 Q2).
    pub fn hold(&self) {
        let mut s = self.line.state();
        if !self.current(&s) {
            return;
        }
        s.held = true;
        s.held_until = None;
        drop(s);
        (self.line.signal)();
    }

    /// The terminal hangs up: what was sent and not taken is lost.
    pub fn end(&self) {
        let mut s = self.line.state();
        if !self.current(&s) {
            return;
        }
        s.call = None;
        s.held = false;
        s.held_until = None;
        s.output.clear();
        s.writes.clear();
        // Its place was among the characters given up.
        s.reset = None;
        s.breaks = 0;
        // A BSC line's next command is told (a switched one also has no
        // call until the next).
        s.bsc.dropped = true;
        drop(s);
        self.line.sent();
        self.line.acting.notify_all();
        (self.line.signal)();
    }

    /// What was sent since the last take, and whether the call is over.
    pub fn take(&self) -> Sent {
        let s = self.line.state();
        self.take_from(s)
    }

    /// As [`Self::take`], waiting up to `timeout` for something to take.
    pub fn wait(&self, timeout: std::time::Duration) -> Sent {
        let s = self.line.state();
        let (s, _) = self
            .line
            .sending
            .wait_timeout_while(s, timeout, |s| {
                self.current(s) && s.output.is_empty() && s.breaks == 0 && s.reset.is_none()
            })
            .unwrap();
        self.take_from(s)
    }

    fn take_from(&self, mut s: MutexGuard<'_, State>) -> Sent {
        let current = self.current(&s);
        let hung_up = s.hung_up == Some(self.id);
        if !current && !hung_up {
            return Sent {
                ended: true,
                ..Sent::default()
            };
        }
        if hung_up {
            s.hung_up = None;
        }
        let full = s.output.len() >= SENDING;
        let sent = Sent {
            characters: std::mem::take(&mut s.output),
            writes: std::mem::take(&mut s.writes),
            breaks: std::mem::take(&mut s.breaks),
            reset: s.reset.take(),
            ended: !current,
        };
        if s.counts {
            s.unacted += sent.characters.len();
        }
        drop(s);
        if full {
            (self.line.signal)();
        }
        sent
    }
}

/// The terminal control of a line's line set ([2703] pp. 9, 35).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TerminalControl {
    /// Telegraph Terminal Control Type II: TWX stations.
    Twx,
    /// IBM Terminal Control Type I: the 2741, with the 2703's 2741 Break
    /// feature or without it ([2703] pp. 35, 46).
    Ibm1 {
        /// The 2741 Break feature.
        break_feature: bool,
    },
    /// The Synchronous Terminal Control for EBCDIC (#7715): BSC, with
    /// the Autocall feature (Dial) or without it ([2703] pp. 20-21).
    Bsc {
        /// The Autocall feature.
        autocall: bool,
    },
}

/// The characters of IBM Terminal Control Type I that the 2703 acts on
/// ([2703] pp. 39, 41; GA24-3415-3 Figs. 6, 8, 10), as the line has them:
/// the bits B A 8 4 2 1 C of the code in bits 1 to 7, bit 0 zero. The
/// channel's byte is the same with the case in bit 0 ([`ibm1::SHIFT`]).
pub mod ibm1 {
    /// Circled C, end of transmission (8 4 2 1 C).
    pub const EOT: u8 = 0x1F;
    /// Circled D, end of address (8 2 1).
    pub const EOA: u8 = 0x16;
    /// Circled B, end of block (A 8 4 2 C).
    pub const EOB: u8 = 0x3D;
    /// Circled N (B).
    pub const N: u8 = 0x40;
    /// Circled Y (B A 8 2 1).
    pub const Y: u8 = 0x76;
    /// Upper case (8 4 2).
    pub const UPSHIFT: u8 = 0x1C;
    /// Lower case (B A 8 4 2).
    pub const DOWNSHIFT: u8 = 0x7C;
    /// Idle (B 8 4 2 1).
    pub const IDLE: u8 = 0x5E;
    /// Delete (all bits).
    pub const DELETE: u8 = 0x7F;
    /// The channel's case bit (bit 0, S): upper case.
    pub const SHIFT: u8 = 0x80;

    /// Whether a character of seven bits has the odd number of bits the
    /// check bit C gives it.
    pub fn odd(c: u8) -> bool {
        c.count_ones() % 2 == 1
    }
}

/// The time without a character after which a Read in the control mode
/// of IBM Terminal Control Type I ends with timeout ([2703] p. 32), in
/// TOD-clock units.
pub const FIRST: u64 = 3_000 * MILLISECOND;

/// The mode of a line with IBM Terminal Control Type I ([2703] p. 41).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Mode {
    /// After circled C, Disable, a reset.
    #[default]
    Control,
    /// After circled D received in the control mode.
    TextIn,
    /// After circled D sent in the control or text-in mode.
    TextOut,
}

/// A 2703 line: the device of its address.
#[derive(Debug)]
pub struct Ibm2703 {
    line: Arc<Line>,
    control: TerminalControl,
}

impl Ibm2703 {
    /// The device of `line`, with the terminal control `control`.
    pub fn new(line: Arc<Line>, control: TerminalControl) -> Self {
        Self { line, control }
    }

    /// The device's line.
    pub fn line(&self) -> &Arc<Line> {
        &self.line
    }
}

const END: u8 = unit::CHANNEL_END | unit::DEVICE_END;
const EXCEPTION: u8 = END | unit::UNIT_EXCEPTION;

fn check(s: &mut State, bit: u8) -> u8 {
    s.sense |= bit;
    END | unit::UNIT_CHECK
}

/// The ending of a TWX read-type command at `c`, if it ends one.
fn ending(c: u8) -> Option<u8> {
    match c & 0xFE {
        twx::WRU | twx::XON | twx::XOFF => Some(END),
        twx::EOT => Some(EXCEPTION),
        _ => None,
    }
}

/// How a read-type command ends with the characters it has.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Ended {
    /// At an ending character, with this status.
    At(u8),
    /// At an ending character, with unit check and these sense bits.
    Check(u8),
    /// A character beyond the count.
    LostData,
}

/// What a start/stop read does with a character (D168).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Step {
    /// Not stored: delete, idle, a shift; the case after it.
    Skip { upper: bool },
    /// Stored, `taken` characters of the input taken (circled B with its
    /// block check: two), the command ending after it if `ended`; the
    /// line's mode and case after it, and whether it lacked its odd
    /// parity.
    Store {
        byte: u8,
        ended: Option<Ended>,
        mode: Mode,
        upper: bool,
        vrc: bool,
        taken: usize,
    },
    /// Circled B before its block check: not yet.
    Later,
}

/// The line's time to send `n` characters at `pace`.
fn sending(pace: Pace, n: usize) -> u64 {
    match pace {
        Pace::Line => CHARACTER.saturating_mul(n as u64),
        Pace::Host => FLOOR,
    }
}

/// The commands of a start/stop line (a BSC line's are in [`bsc`]).
impl Ibm2703 {
    /// One character time of the line: the hold of D168 Q3.
    fn character(&self) -> u64 {
        match self.control {
            TerminalControl::Ibm1 { .. } => CHARACTER_2741,
            TerminalControl::Twx | TerminalControl::Bsc { .. } => CHARACTER,
        }
    }

    /// What a start/stop read does with the next character of the input,
    /// `next` the one after it (D168): skipped (delete, idle, a shift,
    /// whose case it takes), stored with the ending it brings, or not yet
    /// (circled B before its block check). The line's mode, case and
    /// parity as they are after it.
    fn step(&self, s: &State, c: u8, next: Option<u8>) -> Step {
        match self.control {
            TerminalControl::Twx | TerminalControl::Bsc { .. } => {
                if c & 0xFE == twx::DELETE {
                    Step::Skip { upper: s.upper }
                } else {
                    Step::Store {
                        byte: c,
                        ended: ending(c).map(Ended::At),
                        mode: s.mode,
                        upper: s.upper,
                        vrc: false,
                        taken: 1,
                    }
                }
            }
            TerminalControl::Ibm1 { break_feature } => {
                let c = c & 0x7F;
                match c {
                    ibm1::IDLE | ibm1::DELETE => return Step::Skip { upper: s.upper },
                    ibm1::UPSHIFT | ibm1::DOWNSHIFT => {
                        let upper = if s.mode == Mode::TextIn {
                            c == ibm1::UPSHIFT
                        } else {
                            s.upper
                        };
                        return Step::Skip { upper };
                    }
                    _ => {}
                }
                let shift = s.mode == Mode::TextIn && s.upper;
                let byte = c | if shift { ibm1::SHIFT } else { 0 };
                let (mut mode, mut upper, mut taken) = (s.mode, s.upper, 1);
                let ended = match (c, s.mode) {
                    (ibm1::EOT, _) => {
                        mode = Mode::Control;
                        Some(Ended::At(if break_feature { END } else { EXCEPTION }))
                    }
                    (ibm1::EOA, Mode::Control) => {
                        mode = Mode::TextIn;
                        upper = false;
                        None
                    }
                    (ibm1::N, Mode::Control) => Some(Ended::At(EXCEPTION)),
                    (ibm1::N, Mode::TextOut) => Some(Ended::Check(sense::DATA_CHECK)),
                    (ibm1::Y, Mode::Control | Mode::TextOut) => Some(Ended::At(END)),
                    // The block check follows; it is taken, not compared.
                    (ibm1::EOB, Mode::TextIn | Mode::TextOut) => {
                        if next.is_none() {
                            return Step::Later;
                        }
                        taken = 2;
                        Some(Ended::At(END))
                    }
                    _ => None,
                };
                Step::Store {
                    byte,
                    ended,
                    mode,
                    upper,
                    vrc: !ibm1::odd(c),
                    taken,
                }
            }
        }
    }

    /// Whether a start/stop read has a character to take now (D168).
    fn takes(&self, s: &State) -> bool {
        let mut input = s.input.iter();
        match input.next() {
            None => false,
            Some(&c) => !matches!(self.step(s, c, input.next().copied()), Step::Later),
        }
    }

    /// Read or Inhibit on a start/stop line (D168): the characters move
    /// into storage as they arrive, one at a time through the channel,
    /// which data-chains as the chain stands when a count runs out. After
    /// the character that made the channel take a CCW with the PCI flag,
    /// the read holds the next ones for one character time of the line
    /// and until the interruption has been presented (Q3). It ends at an
    /// ending character, when the chain has no room for the next one (lost
    /// data), or as the line ends or breaks.
    fn read(&self, s: &mut State, code: u8, resumed: bool, data: &mut dyn DataTransfer) -> u8 {
        if !resumed {
            s.moved = false;
            s.vrc = false;
            s.hold = Hold::No;
        }
        if s.hold == Hold::Over {
            s.hold = if data.pci_pending() {
                Hold::Arm
            } else {
                Hold::No
            };
        }
        let mut ended = None;
        while s.hold == Hold::No {
            let mut input = s.input.iter().copied();
            let Some(c) = input.next() else { break };
            match self.step(s, c, input.next()) {
                Step::Later => break,
                Step::Skip { upper } => {
                    s.upper = upper;
                    s.input.pop_front();
                }
                Step::Store {
                    byte,
                    ended: end,
                    mode,
                    upper,
                    vrc,
                    taken,
                } => {
                    // No count left and no data chaining: the character is
                    // lost data, not offered to the channel (D69).
                    let pending = data.pci_pending();
                    if data.exhausted() || data.store(&[byte]) == 0 {
                        ended = Some(Ended::LostData);
                        break;
                    }
                    s.input.drain(..taken);
                    (s.mode, s.upper, s.moved) = (mode, upper, true);
                    s.vrc |= vrc;
                    if end.is_some() {
                        ended = end;
                        break;
                    }
                    if !pending && data.pci_pending() {
                        s.hold = Hold::Arm;
                    }
                }
            }
        }
        // A break during a read: intervention required, and on IBM
        // Terminal Control Type I data check ([2703] pp. 33, 34, 46).
        let held = match self.control {
            TerminalControl::Twx | TerminalControl::Bsc { .. } => sense::INTERVENTION_REQUIRED,
            TerminalControl::Ibm1 { .. } => sense::INTERVENTION_REQUIRED | sense::DATA_CHECK,
        };
        let mut status = match ended {
            Some(Ended::At(status)) => status,
            Some(Ended::Check(bits)) => check(s, bits),
            Some(Ended::LostData) => check(s, sense::LOST_DATA),
            None if s.broken() => check(s, held),
            None if !s.connected() => check(s, sense::INTERVENTION_REQUIRED),
            None if s.expired => check(s, sense::TIMEOUT),
            None => {
                if code == 0x02 {
                    s.start = Some(Start::Read);
                }
                s.waits = Some((code, Waits::Take));
                return 0;
            }
        };
        // A character with an even number of bits: data check, at the
        // command's end ([2703] p. 32).
        if std::mem::take(&mut s.vrc) {
            status = check(s, sense::DATA_CHECK);
        }
        s.hold = Hold::No;
        status
    }

    /// Write or Break: the characters' time first, then their data.
    fn send(&self, s: &mut State, code: u8, resumed: bool, data: &mut dyn DataTransfer) -> u8 {
        if s.broken() && self.takes_break() {
            // A break while the line sends: intervention required, on a
            // TWX line ([2703] p. 44, as TK5's TCAM takes it: data check,
            // which p. 34 and [OEM] Fig. 2-15 give, is a line error to it;
            // D170 Q1, N81) and with the 2741 Break feature ([2703] p. 46).
            // Without the feature the 2703 does not see it.
            return check(s, sense::INTERVENTION_REQUIRED);
        }
        if !s.connected() {
            return check(s, sense::INTERVENTION_REQUIRED);
        }
        if !resumed {
            s.start = Some(Start::Time(sending(
                self.line.pace,
                data.count().unwrap_or(0),
            )));
            s.waits = Some((code, Waits::Send));
            return 0;
        }
        // A data chain that loops back (TCAM's idles): the line sends it
        // until the program breaks the loop, so the Write waits a pass
        // more and looks again; it takes its data once the chain no
        // longer loops. The idles are not passed to the terminal.
        if data.chain_loops() {
            s.stop_timer();
            s.start = Some(Start::Time(sending(
                self.line.pace,
                data.count().unwrap_or(0),
            )));
            s.waits = Some((code, Waits::Send));
            return 0;
        }
        let mut sent = Vec::new();
        let mut piece = [0u8; 256];
        loop {
            let n = data.fetch_up_to(&mut piece);
            sent.extend_from_slice(&piece[..n]);
            if n < piece.len() {
                break;
            }
        }
        if code == 0x0D {
            s.breaks += 1;
            return END;
        }
        match self.control {
            TerminalControl::Twx | TerminalControl::Bsc { .. } => {
                s.output.extend_from_slice(&sent);
                END
            }
            TerminalControl::Ibm1 { .. } => {
                let vrc = send_ibm1(s, &sent);
                if vrc {
                    check(s, sense::DATA_CHECK)
                } else {
                    END
                }
            }
        }
    }

    /// Prepare: a character, not stored, which acts as under Read
    /// ([2703] pp. 27, 41, 46); a break.
    fn prepare(&self, s: &mut State, code: u8) -> u8 {
        if let Some(first) = s.input.pop_front() {
            return match self.control {
                TerminalControl::Twx | TerminalControl::Bsc { .. } => {
                    ending(first).filter(|&e| e == EXCEPTION).unwrap_or(END)
                }
                TerminalControl::Ibm1 { break_feature } => match (first & 0x7F, s.mode) {
                    (ibm1::EOT, _) => {
                        s.mode = Mode::Control;
                        if break_feature { END } else { EXCEPTION }
                    }
                    (ibm1::EOA, Mode::Control) => {
                        s.mode = Mode::TextIn;
                        s.upper = false;
                        END
                    }
                    (ibm1::UPSHIFT, Mode::TextIn) => {
                        s.upper = true;
                        END
                    }
                    (ibm1::DOWNSHIFT, Mode::TextIn) => {
                        s.upper = false;
                        END
                    }
                    _ => END,
                },
            };
        }
        if s.broken() {
            END
        } else if !s.connected() {
            check(s, sense::INTERVENTION_REQUIRED)
        } else {
            s.waits = Some((code, Waits::Prepare));
            0
        }
    }

    /// Whether the line takes the Break command: a TWX line, a line with
    /// the 2741 Break feature ([2703] pp. 32, 34.1).
    fn takes_break(&self) -> bool {
        matches!(
            self.control,
            TerminalControl::Twx
                | TerminalControl::Ibm1 {
                    break_feature: true
                }
        )
    }
}

/// A Write's bytes on a line with IBM Terminal Control Type I ([2703] pp.
/// 39, 41): in the text-out mode a change of the case bit sends upper or
/// lower case first; the case bit is not sent; circled D in the control
/// or text-in mode begins the text-out mode in lower case, circled C ends
/// it. Whether a byte without its odd parity was among them.
fn send_ibm1(s: &mut State, bytes: &[u8]) -> bool {
    let mut vrc = false;
    for &b in bytes {
        let c = b & 0x7F;
        let upper = b & ibm1::SHIFT != 0;
        let shift = matches!(c, ibm1::UPSHIFT | ibm1::DOWNSHIFT);
        if s.mode == Mode::TextOut && !shift && upper != s.upper {
            s.output.push(if upper {
                ibm1::UPSHIFT
            } else {
                ibm1::DOWNSHIFT
            });
            s.upper = upper;
        }
        vrc |= !ibm1::odd(c);
        s.output.push(c);
        match (c, s.mode) {
            (ibm1::EOA, Mode::Control) => {
                s.mode = Mode::TextOut;
                s.upper = false;
            }
            (ibm1::EOA, Mode::TextIn) => s.mode = Mode::TextOut,
            (ibm1::EOT, _) => s.enter_control(),
            (ibm1::UPSHIFT, Mode::TextOut) => s.upper = true,
            (ibm1::DOWNSHIFT, Mode::TextOut) => s.upper = false,
            _ => {}
        }
    }
    vrc
}

impl Device for Ibm2703 {
    fn execute(&mut self, code: u8, data: &mut dyn DataTransfer) -> u8 {
        let line = Arc::clone(&self.line);
        let mut s = line.state();
        // The command that waited goes on (the channel executes no other
        // while it waits).
        let resumed = s.waits.take().is_some();
        if !resumed {
            s.timed = false;
            s.stop_timer();
            if !matches!(code, 0x03 | 0x04 | 0x13 | 0x17 | 0x1B | 0x1F) {
                s.sense = 0;
            }
        }
        let status = match (self.control, code) {
            (TerminalControl::Bsc { autocall }, _) => {
                bsc::execute(&line, &mut s, code, resumed, autocall, data)
            }
            // No-op and the 2702's set-address commands.
            (_, 0x03 | 0x13 | 0x17 | 0x1B | 0x1F) => END,
            // Sense.
            (_, 0x04) => {
                data.store(&[s.sense]);
                END
            }
            // Write; Break where the line takes it.
            (_, 0x01) => self.send(&mut s, code, resumed, data),
            (_, 0x0D) if self.takes_break() => self.send(&mut s, code, resumed, data),
            // Read, Inhibit.
            (_, 0x02 | 0x0A) => self.read(&mut s, code, resumed, data),
            (_, 0x06) => self.prepare(&mut s, code),
            // Enable: a switched line waits for a call.
            (_, 0x27) => {
                if line.switched && !s.connected() {
                    s.waits = Some((code, Waits::Enable));
                    0
                } else {
                    END
                }
            }
            // Disable: the control mode; a switched line hangs up.
            (_, 0x2F) => {
                s.enter_control();
                if line.switched {
                    s.hang_up();
                }
                END
            }
            // Wrap (not modelled), Poll, Search, Dial without Autocall,
            // Reserve and Release without the switch, Break on IBM
            // Terminal Control Type I without the 2741 Break feature,
            // anything else.
            _ => {
                s.sense = sense::COMMAND_REJECT;
                unit::UNIT_CHECK
            }
        };
        s.accepted = status == 0 && s.waits.is_some();
        s.ended = Some(Instant::now());
        drop(s);
        // The host side may have something to take: what was sent, a call
        // ended, a Dial's call to make.
        if matches!(code, 0x01 | 0x0D | 0x2F | 0x29) {
            line.sent();
        }
        status
    }

    /// Right after the command: it waits, also if what it waits for came
    /// meanwhile (its signal makes the channel ask again). Then: whether
    /// it still waits.
    fn waiting(&mut self) -> bool {
        let mut s = self.line.state();
        if std::mem::take(&mut s.accepted) {
            return true;
        }
        let Some((_, waits)) = s.waits else {
            return false;
        };
        if let TerminalControl::Bsc { .. } = self.control {
            return bsc::waiting(&s, waits);
        }
        let ends = match waits {
            Waits::Enable => s.connected(),
            Waits::Prepare => !s.connected() || s.broken() || !s.input.is_empty(),
            // A BSC Read is the BSC line's ([`bsc`]).
            Waits::Read { .. } => true,
            // A start/stop read goes on when it can take a character, and
            // not while it holds them (D168 Q3); the hold over, it looks
            // whether the interruption has been presented.
            Waits::Take => {
                let holds = matches!(s.hold, Hold::Arm | Hold::Until(_));
                !s.connected()
                    || s.broken()
                    || s.expired
                    || !holds && (s.hold == Hold::Over || self.takes(&s))
            }
            Waits::Send => {
                !s.connected()
                    || s.broken() && self.takes_break()
                    || (s.expired && s.output.len() < SENDING)
            }
            Waits::Dial | Waits::Clock => true,
        };
        !ends
    }

    /// The command's timer: started when it began to wait, or for a Read
    /// at its last character.
    fn timer(&mut self, now: u64) -> Option<u64> {
        let mut s = self.line.state();
        if let TerminalControl::Bsc { .. } = self.control {
            return bsc::timer(&mut s, now);
        }
        let (_, waits) = s.waits?;
        // The break's time runs from the channel's first ask after the
        // terminal began it, and the command that runs now knows the time
        // (D170 Q2).
        s.timed = true;
        if s.held {
            let until = *s.held_until.get_or_insert(now.saturating_add(BREAK));
            if now >= until {
                s.held = false;
                s.held_until = None;
            }
        }
        if let Some(start) = s.start.take() {
            let time = match (start, waits) {
                (Start::Time(time), _) => time,
                (Start::Read, Waits::Take) => match s.mode {
                    Mode::Control if matches!(self.control, TerminalControl::Ibm1 { .. }) => FIRST,
                    _ => IDLE,
                },
                (Start::Read, _) => IDLE,
            };
            s.deadline = Some(now.saturating_add(time));
        }
        if s.deadline.is_some_and(|t| now >= t) {
            s.expired = true;
        }
        // The hold of a start/stop read: one character time from now
        // (D168 Q3).
        match s.hold {
            Hold::Arm => s.hold = Hold::Until(now.saturating_add(self.character())),
            Hold::Until(t) if now >= t => s.hold = Hold::Over,
            _ => {}
        }
        let hold = match s.hold {
            Hold::Until(t) => Some(t),
            _ => None,
        };
        let deadline = if s.expired { None } else { s.deadline };
        // A command the held line ends ends at once.
        let broken = match waits {
            Waits::Send => self.takes_break(),
            Waits::Take | Waits::Prepare => true,
            _ => false,
        };
        let held = (s.held && broken).then_some(now);
        [deadline, hold, held].into_iter().flatten().min()
    }

    /// A command that moved data waits only as a start/stop read (D168).
    fn moves_while_waiting(&mut self) -> bool {
        matches!(self.line.state().waits, Some((_, Waits::Take)))
    }

    /// Halt I/O (see the module).
    fn halt(&mut self) -> u8 {
        let mut s = self.line.state();
        s.ended = Some(Instant::now());
        if let TerminalControl::Bsc { .. } = self.control {
            return bsc::halt(&mut s);
        }
        match s.waits.take() {
            Some((_, Waits::Enable)) => EXCEPTION,
            Some((_, Waits::Take)) if s.moved || !s.input.is_empty() => {
                s.input.clear();
                s.hold = Hold::No;
                check(&mut s, sense::LOST_DATA)
            }
            _ => END,
        }
    }

    /// The 2703 presents no status of its own ([OEM] Fig. 2-8, p. 2-26).
    fn status(&mut self) -> Option<u8> {
        None
    }

    /// A system or selective reset: no command, the control mode, a
    /// switched line hung up, the sense byte zero ([2703] pp. 15, 41). A
    /// leased line keeps its call, and its host side is told
    /// ([`Sent::reset`]).
    fn reset(&mut self) {
        let mut s = self.line.state();
        s.waits = None;
        s.sense = 0;
        s.enter_control();
        bsc::reset(&mut s);
        if self.line.switched {
            s.hang_up();
        } else if s.connected() {
            s.reset = Some(s.output.len());
        }
        drop(s);
        self.line.sent();
    }

    /// What the program wrote goes out by the host side before the run
    /// ends, where the host side counts it ([`Line::count_acts`]).
    fn drain(&mut self, until: Instant) -> usize {
        self.line.unacted(until)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ferrite_ccw::{Ccw, Start, Waiting, channel, halt, resume, start};
    use ferrite_mem::MainStorage;
    use std::sync::atomic::{AtomicUsize, Ordering};

    pub(super) const CC: u8 = Ccw::CC;
    pub(super) const SLI: u8 = Ccw::SLI;
    pub(super) const UC: u8 = END | unit::UNIT_CHECK;
    pub(super) const UE: u8 = END | unit::UNIT_EXCEPTION;
    /// Where the tests' data is.
    pub(super) const DATA: u64 = 0x2000;

    /// A channel program on the line, run as the I/O system runs it: the
    /// device's timer asked when the program begins to wait and before
    /// each ask whether it still waits.
    pub(super) struct Run {
        mem: MainStorage,
        waiting: Option<Waiting>,
        pub(super) until: Option<u64>,
    }

    impl Run {
        pub(super) fn new() -> Self {
            Self {
                mem: MainStorage::new(64 * 1024),
                waiting: None,
                until: None,
            }
        }

        /// Starts the CCWs at X'100' at `now`, each (command, flags,
        /// count) with its data at DATA + 0x100 * its index; `data` at
        /// DATA. The ending, or None if it waits.
        pub(super) fn start(
            &mut self,
            d: &mut Ibm2703,
            now: u64,
            ccws: &[(u8, u8, u16)],
            data: &[u8],
        ) -> Option<(u8, u8)> {
            for (i, &(command, flags, count)) in ccws.iter().enumerate() {
                let at = DATA as u32 + 0x100 * i as u32;
                let [_, a1, a2, a3] = at.to_be_bytes();
                let [c0, c1] = count.to_be_bytes();
                let ccw = [command, a1, a2, a3, flags, 0, c0, c1];
                self.mem.write(0x100 + 8 * i as u64, &ccw).unwrap();
            }
            self.mem.write(DATA, data).unwrap();
            let started = start(&self.mem, 0x100, d);
            self.settle(d, now, started)
        }

        fn settle(&mut self, d: &mut Ibm2703, now: u64, s: Start) -> Option<(u8, u8)> {
            match s {
                Start::Waiting(w) => {
                    self.waiting = Some(w);
                    self.until = d.timer(now);
                    None
                }
                Start::Completed(c) => Some((c.unit, c.channel)),
                Start::Immediate { unit, .. } => Some((unit, 0)),
                Start::Rejected { unit, channel } => Some((unit, channel)),
                Start::Owed(c) => panic!("a line leaves no commit for later: {c:?}"),
            }
        }

        /// The I/O system asks the device at `now`, as after a signal or
        /// at its timer: the ending, if the program ended.
        pub(super) fn poll(&mut self, d: &mut Ibm2703, now: u64) -> Option<(u8, u8)> {
            let w = self.waiting.take().expect("a program that waits");
            self.until = d.timer(now);
            if d.waiting() {
                self.waiting = Some(w);
                return None;
            }
            let resumed = resume(&self.mem, w, d);
            self.settle(d, now, resumed)
        }

        /// HALT I/O.
        pub(super) fn halt(&mut self, d: &mut Ibm2703) -> (u8, u8) {
            let c = halt(self.waiting.take().expect("a program that waits"), d);
            (c.unit, c.channel)
        }

        /// The program changes storage while its channel program runs.
        pub(super) fn write(&self, at: u64, bytes: &[u8]) {
            self.mem.write(at, bytes).unwrap();
        }

        pub(super) fn bytes(&self, at: u64, n: usize) -> Vec<u8> {
            let mut b = vec![0; n];
            self.mem.read(at, &mut b).unwrap();
            b
        }

        /// The sense byte, by a Sense command.
        pub(super) fn sense(&mut self, d: &mut Ibm2703) -> u8 {
            assert_eq!(self.start(d, 0, &[(0x04, 0, 1)], &[0xEE]), Some((END, 0)));
            self.bytes(DATA, 1)[0]
        }
    }

    fn line(switched: bool, pace: Pace) -> (Ibm2703, Arc<AtomicUsize>) {
        let n = Arc::new(AtomicUsize::new(0));
        let m = Arc::clone(&n);
        let signal: Signal = Arc::new(move || {
            m.fetch_add(1, Ordering::Relaxed);
        });
        let l = Line::new(switched, pace, signal);
        (Ibm2703::new(l, TerminalControl::Twx), n)
    }

    /// A leased line with a call.
    fn called() -> (Ibm2703, Call) {
        let (d, _) = line(false, Pace::Line);
        let c = d.line().call().unwrap();
        (d, c)
    }

    /// Text in TWX code, the eighth bit one (TCAM's TTYC).
    fn twx(text: &str) -> Vec<u8> {
        text.bytes().map(|c| twx::from_ascii(c, true)).collect()
    }

    const XOFF: u8 = 0xC9;
    const EOT: u8 = 0x21;
    const DEL: u8 = 0xFF;

    #[test]
    fn the_twx_code() {
        // A27-3012 Fig. 2-37 and TCAM's ID sequences (GC30-2024-3 pp.
        // 596-597), the eighth bit one.
        for (ascii, code) in [
            (0x05, 0xA1),
            (0x11, 0x89),
            (0x13, 0xC9),
            (0x04, 0x21),
            (0x7F, 0xFF),
            (0x0D, 0xB1),
            (0x0A, 0x51),
            (0x00, 0x01),
        ] {
            assert_eq!(twx::from_ascii(ascii, true), code, "{ascii:02X}");
            assert_eq!(twx::to_ascii(code), ascii);
            assert_eq!(twx::to_ascii(code & 0xFE), ascii);
        }
        // The endings without the eighth bit.
        assert_eq!(twx::from_ascii(0x05, false), twx::WRU);
        assert_eq!(twx::from_ascii(0x11, false), twx::XON);
        assert_eq!(twx::from_ascii(0x13, false), twx::XOFF);
        assert_eq!(twx::from_ascii(0x04, false), twx::EOT);
        assert_eq!(twx::from_ascii(0x7F, false), twx::DELETE);
        // The eighth bit of the USASCII code is not taken.
        assert_eq!(twx::from_ascii(0x85, false), twx::WRU);
        // ACK does not end a read (GA27-2703 p. 44).
        assert_eq!(ending(twx::from_ascii(0x06, true)), None);
    }

    #[test]
    fn enable_answers_a_call() {
        let (mut d, signals) = line(true, Pace::Line);
        let mut r = Run::new();
        // A switched line answers only while its Enable waits.
        assert!(!d.line().answers());
        assert!(d.line().call().is_none());
        assert_eq!(r.start(&mut d, 0, &[(0x27, SLI, 1)], &[]), None);
        assert_eq!(r.until, None, "no timeout");
        assert_eq!(r.poll(&mut d, 0), None);
        assert!(d.line().answers());
        let before = signals.load(Ordering::Relaxed);
        let c = d.line().call().unwrap();
        assert!(signals.load(Ordering::Relaxed) > before);
        assert!(!d.line().answers());
        assert!(d.line().call().is_none(), "one call at a time");
        assert_eq!(r.poll(&mut d, 0), Some((END, 0)));
        assert!(d.line().connected());
        // On a line with a call, Enable ends at once.
        assert_eq!(r.start(&mut d, 0, &[(0x27, SLI, 1)], &[]), Some((END, 0)));
        // The terminal hangs up: the call is over; the next needs an
        // Enable that waits.
        c.end();
        assert!(!d.line().connected());
        assert!(c.take().ended);
        assert!(!d.line().answers());
        assert_eq!(r.start(&mut d, 0, &[(0x27, SLI, 1)], &[]), None);
        let next = d.line().call().unwrap();
        // The old call has no effect on the new one.
        c.receive(&twx("OLD"));
        c.hold();
        c.end();
        assert!(d.line().connected());
        assert!(d.line().state().input.is_empty());
        assert!(!d.line().state().held);
        assert!(!next.take().ended);
        // A leased line answers whenever it has no call.
        let (d, _) = line(false, Pace::Line);
        assert!(d.line().answers());
        let c = d.line().call().unwrap();
        assert!(!d.line().answers());
        c.end();
        assert!(d.line().answers());
    }

    #[test]
    fn a_read_ends_on_its_characters() {
        let (mut d, c) = called();
        let mut r = Run::new();
        let read = [(0x02, SLI, 80)];
        // Read waits for an ending character; delete is not stored; the
        // eighth bit does not matter.
        assert_eq!(r.start(&mut d, 0, &read, &[]), None);
        let mut text = twx("LIST");
        text.insert(2, DEL);
        c.receive(&text);
        assert_eq!(r.poll(&mut d, 0), None);
        c.receive(&[XOFF & 0xFE]);
        assert_eq!(r.poll(&mut d, 0), Some((END, 0)));
        let mut want = twx("LIST");
        want.push(XOFF & 0xFE);
        assert_eq!(r.bytes(DATA, 6), [&want[..], &[0][..]].concat());
        // WRU and XON end it too; EOT with unit exception.
        for (end, status) in [(0xA1, END), (0x89, END), (EOT, UE)] {
            c.receive(&[twx("X")[0], end]);
            assert_eq!(r.start(&mut d, 0, &read, &[]), Some((status, 0)));
            assert_eq!(r.bytes(DATA, 2), [twx("X")[0], end]);
        }
        // Without SLI, a short line is incorrect length.
        c.receive(&[XOFF]);
        assert_eq!(
            r.start(&mut d, 0, &[(0x02, 0, 80)], &[]),
            Some((END, channel::INCORRECT_LENGTH))
        );
        // Inhibit ends as Read does.
        c.receive(&twx("A\x13"));
        assert_eq!(r.start(&mut d, 0, &[(0x0A, SLI, 80)], &[]), Some((END, 0)));
        assert_eq!(r.bytes(DATA, 2), twx("A\x13"));
    }

    #[test]
    fn characters_typed_ahead_wait_for_the_read() {
        let (mut d, c) = called();
        let mut r = Run::new();
        // Two lines typed before any read: one for each.
        c.receive(&twx("ONE\x13TWO\x13"));
        let read = [(0x02, SLI, 80)];
        assert_eq!(r.start(&mut d, 0, &read, &[]), Some((END, 0)));
        assert_eq!(r.bytes(DATA, 4), twx("ONE\x13"));
        assert_eq!(r.start(&mut d, 0, &read, &[]), Some((END, 0)));
        assert_eq!(r.bytes(DATA, 4), twx("TWO\x13"));
        assert_eq!(r.start(&mut d, 0, &read, &[]), None);
        // Beyond the type-ahead, characters are lost.
        let (d, c) = called();
        c.receive(&vec![twx("A")[0]; TYPE_AHEAD + 10]);
        assert_eq!(d.line().state().input.len(), TYPE_AHEAD);
    }

    #[test]
    fn a_character_beyond_the_count_is_lost_data() {
        let (mut d, c) = called();
        let mut r = Run::new();
        // Three bytes, then a fourth character: lost data.
        c.receive(&twx("ABCD\x13"));
        assert_eq!(r.start(&mut d, 0, &[(0x02, 0, 3)], &[]), Some((UC, 0)));
        assert_eq!(r.bytes(DATA, 4), [&twx("ABC")[..], &[0][..]].concat());
        assert_eq!(r.sense(&mut d), sense::LOST_DATA);
        // The rest stays for the next read.
        assert_eq!(r.start(&mut d, 0, &[(0x02, SLI, 80)], &[]), Some((END, 0)));
        assert_eq!(r.bytes(DATA, 2), twx("D\x13"));
        // Exactly the count with its ending: no lost data.
        c.receive(&twx("AB\x13"));
        assert_eq!(r.start(&mut d, 0, &[(0x02, 0, 3)], &[]), Some((END, 0)));
        // The count reached without an ending: it waits for the next.
        c.receive(&twx("ABC"));
        assert_eq!(r.start(&mut d, 0, &[(0x02, 0, 3)], &[]), None);
        assert_eq!(r.poll(&mut d, 0), None);
        c.receive(&twx("D"));
        assert_eq!(r.poll(&mut d, 0), Some((UC, 0)));
        assert_eq!(r.sense(&mut d), sense::LOST_DATA);
    }

    #[test]
    fn a_read_times_out_after_28_seconds() {
        let (mut d, c) = called();
        let mut r = Run::new();
        let t0 = 1_000_000;
        assert_eq!(r.start(&mut d, t0, &[(0x02, SLI, 80)], &[]), None);
        assert_eq!(r.until, Some(t0 + IDLE));
        assert_eq!(r.poll(&mut d, t0 + IDLE - 1), None);
        // A character starts the timer again.
        c.receive(&twx("A"));
        let t1 = t0 + IDLE - 1;
        assert_eq!(r.poll(&mut d, t1), None);
        assert_eq!(r.until, Some(t1 + IDLE));
        // Another ask, as for another device's signal, does not.
        assert_eq!(r.poll(&mut d, t1 + 5), None);
        assert_eq!(r.until, Some(t1 + IDLE));
        // At the timer: unit check, timeout; what came is stored.
        assert_eq!(r.poll(&mut d, t1 + IDLE), Some((UC, 0)));
        assert_eq!(r.bytes(DATA, 1), twx("A"));
        assert_eq!(r.sense(&mut d), sense::TIMEOUT);
        assert!(d.line().state().input.is_empty());
        // The next Read has a timer of its own.
        assert_eq!(r.start(&mut d, t1 + IDLE, &[(0x02, SLI, 80)], &[]), None);
        assert_eq!(r.until, Some(t1 + 2 * IDLE));
    }

    #[test]
    fn inhibit_and_prepare_have_no_timer() {
        let (mut d, c) = called();
        let mut r = Run::new();
        assert_eq!(r.start(&mut d, 0, &[(0x0A, SLI, 80)], &[]), None);
        assert_eq!(r.until, None);
        c.receive(&twx("A"));
        assert_eq!(r.poll(&mut d, 10 * IDLE), None);
        assert_eq!(r.until, None);
        c.receive(&[XOFF]);
        assert_eq!(r.poll(&mut d, 10 * IDLE), Some((END, 0)));
        assert_eq!(r.start(&mut d, 0, &[(0x06, SLI, 1)], &[]), None);
        assert_eq!(r.until, None);
    }

    #[test]
    fn prepare_takes_a_character() {
        let (mut d, c) = called();
        let mut r = Run::new();
        // Prepare, command chained to a Read: the first character ends
        // the Prepare and is lost (GA27-2703 p. 27).
        assert_eq!(
            r.start(&mut d, 0, &[(0x06, CC | SLI, 1), (0x02, SLI, 80)], &[]),
            None
        );
        assert_eq!(r.poll(&mut d, 0), None);
        c.receive(&twx("H"));
        assert_eq!(r.poll(&mut d, 0), None);
        assert!(d.line().state().input.is_empty());
        c.receive(&twx("I\x13"));
        assert_eq!(r.poll(&mut d, 0), Some((END, 0)));
        assert_eq!(
            r.bytes(DATA + 0x100, 3),
            [&twx("I\x13")[..], &[0][..]].concat()
        );
        // With a character there, Prepare ends at once; EOT with unit
        // exception, as under Read.
        c.receive(&twx("X\x04Y"));
        assert_eq!(r.start(&mut d, 0, &[(0x06, SLI, 1)], &[]), Some((END, 0)));
        assert_eq!(r.start(&mut d, 0, &[(0x06, SLI, 1)], &[]), Some((UE, 0)));
        assert_eq!(d.line().state().input.len(), 1);
        // A break ends it, and each Prepare while the line is held, once
        // the channel has told it the time; from BREAK on the next waits
        // (D170 Q2).
        c.receive(&twx("\x13"));
        r.start(&mut d, 0, &[(0x02, SLI, 80)], &[]);
        assert_eq!(r.start(&mut d, 0, &[(0x06, SLI, 1)], &[]), None);
        c.hold();
        assert_eq!(r.poll(&mut d, 0), Some((END, 0)));
        assert_eq!(r.start(&mut d, 1, &[(0x06, SLI, 1)], &[]), None);
        assert_eq!(r.until, Some(1));
        assert_eq!(r.poll(&mut d, 1), Some((END, 0)));
        assert_eq!(r.start(&mut d, BREAK, &[(0x06, SLI, 1)], &[]), None);
        assert_eq!(r.poll(&mut d, BREAK), None);
        // Halt I/O: channel end and device end.
        assert_eq!(r.halt(&mut d), (END, 0));
    }

    #[test]
    fn a_new_call_starts_clean() {
        let (mut d, signals) = line(false, Pace::Line);
        let mut r = Run::new();
        let c = d.line().call().unwrap();
        // Each character signals.
        let before = signals.load(Ordering::Relaxed);
        c.receive(&twx("A"));
        assert!(signals.load(Ordering::Relaxed) > before);
        // The terminal holds the line and hangs up: the hold ends with
        // the call, and a Prepare finds intervention required.
        assert_eq!(r.start(&mut d, 0, &[(0x06, SLI, 1)], &[]), Some((END, 0)));
        c.hold();
        c.end();
        assert_eq!(r.start(&mut d, 0, &[(0x06, SLI, 1)], &[]), Some((UC, 0)));
        // Characters of a call that ended do not reach the next.
        let c = d.line().call().unwrap();
        c.receive(&twx("Z"));
        c.end();
        let c = d.line().call().unwrap();
        assert_eq!(r.start(&mut d, 0, &[(0x02, SLI, 80)], &[]), None);
        c.receive(&twx("C\x13"));
        assert_eq!(r.poll(&mut d, 0), Some((END, 0)));
        assert_eq!(r.bytes(DATA, 3), [&twx("C\x13")[..], &[0][..]].concat());
        // Nor what was sent and not taken, nor a break.
        assert_eq!(r.start(&mut d, 0, &[(0x01, SLI, 2)], b"XY"), None);
        assert_eq!(r.poll(&mut d, 2 * CHARACTER), Some((END, 0)));
        assert_eq!(r.start(&mut d, 0, &[(0x0D, SLI, 1)], &[0]), None);
        assert_eq!(r.poll(&mut d, CHARACTER), Some((END, 0)));
        c.end();
        let c = d.line().call().unwrap();
        assert_eq!(c.take(), Sent::default());
        // Characters beyond the type-ahead are dropped.
        c.receive(&vec![twx("A")[0]; TYPE_AHEAD - 2]);
        c.receive(&twx("BCD"));
        assert_eq!(d.line().state().input.len(), TYPE_AHEAD);
    }

    #[test]
    fn a_line_that_drops() {
        let (mut d, c) = called();
        let mut r = Run::new();
        // While a Read waits: unit check, intervention required; what
        // came is stored.
        assert_eq!(r.start(&mut d, 0, &[(0x02, SLI, 80)], &[]), None);
        c.receive(&twx("AB"));
        assert_eq!(r.poll(&mut d, 0), None);
        c.end();
        assert_eq!(r.poll(&mut d, 0), Some((UC, 0)));
        assert_eq!(r.bytes(DATA, 2), twx("AB"));
        assert_eq!(r.sense(&mut d), sense::INTERVENTION_REQUIRED);
        // And on each command that comes next, but No-op and Sense.
        for command in [0x01, 0x02, 0x0A, 0x06, 0x0D] {
            assert_eq!(
                r.start(&mut d, 0, &[(command, SLI, 4)], b"TEXT"),
                Some((UC, 0)),
                "{command:02X}"
            );
        }
        assert_eq!(r.start(&mut d, 0, &[(0x03, 0, 1)], &[]), Some((END, 0)));
        assert_eq!(r.sense(&mut d), sense::INTERVENTION_REQUIRED);
        assert_eq!(r.sense(&mut d), sense::INTERVENTION_REQUIRED);
        // Characters do not come without a call.
        c.receive(&twx("X"));
        assert!(d.line().state().input.is_empty());
        // While a Write waits, a Prepare: the same.
        let (mut d, c) = called();
        assert_eq!(r.start(&mut d, 0, &[(0x01, 0, 4)], b"TEXT"), None);
        c.end();
        assert_eq!(r.poll(&mut d, 0), Some((UC, channel::INCORRECT_LENGTH)));
        assert!(c.take().characters.is_empty());
        let (mut d, c) = called();
        assert_eq!(r.start(&mut d, 0, &[(0x06, SLI, 1)], &[]), None);
        c.end();
        assert_eq!(r.poll(&mut d, 0), Some((UC, 0)));
    }

    #[test]
    fn a_write_takes_the_time_of_its_characters() {
        // In virtual time: 100 ms a character.
        let (mut d, c) = called();
        let mut r = Run::new();
        let text = twx("HELLO");
        assert_eq!(r.start(&mut d, 7, &[(0x01, 0, 5)], &text), None);
        assert_eq!(r.until, Some(7 + 5 * CHARACTER));
        assert!(c.take().characters.is_empty());
        assert_eq!(r.poll(&mut d, 6 + 5 * CHARACTER), None);
        assert_eq!(r.poll(&mut d, 7 + 5 * CHARACTER), Some((END, 0)));
        assert_eq!(c.take().characters, text);
        // A long line, in pieces.
        let long: Vec<u8> = (0..300).map(|i| i as u8).collect();
        assert_eq!(r.start(&mut d, 0, &[(0x01, 0, 300)], &long), None);
        assert_eq!(r.poll(&mut d, 300 * CHARACTER), Some((END, 0)));
        assert_eq!(c.take().characters, long);
        // Data chaining: the count of the chain.
        assert_eq!(
            r.start(&mut d, 0, &[(0x01, Ccw::CD, 2), (0x01, 0, 3)], &text),
            None
        );
        assert_eq!(r.until, Some(5 * CHARACTER));
        // In the real-time mode: FLOOR, and the host side's pace.
        let (mut d, signals) = line(false, Pace::Host);
        let c = d.line().call().unwrap();
        assert_eq!(r.start(&mut d, 0, &[(0x01, 0, 5)], &text), None);
        assert_eq!(r.until, Some(FLOOR));
        assert_eq!(r.poll(&mut d, FLOOR), Some((END, 0)));
        d.line().state().output.resize(SENDING, 0);
        assert_eq!(r.start(&mut d, 0, &[(0x01, 0, 5)], &text), None);
        assert_eq!(r.poll(&mut d, FLOOR), None);
        assert_eq!(r.until, None);
        let before = signals.load(Ordering::Relaxed);
        assert_eq!(c.take().characters.len(), SENDING);
        assert!(signals.load(Ordering::Relaxed) > before);
        assert_eq!(r.poll(&mut d, FLOOR), Some((END, 0)));
        assert_eq!(c.take().characters, text);
    }

    /// The end of a run waits for what was sent until the host side has
    /// taken it and acted on it, where the host side counts (TCPNJE's
    /// far station); the characters not acted on by then are told.
    #[test]
    fn the_end_of_a_run_waits_for_the_host_side() {
        use std::time::Duration;
        let (mut d, _) = line(false, Pace::Host);
        let l = Arc::clone(d.line());
        let c = l.call().unwrap();
        let soon = |ms| Instant::now() + Duration::from_millis(ms);
        // A host side that does not count is not waited for.
        l.state().output.extend_from_slice(b"ABC");
        assert_eq!(d.drain(soon(5_000)), 0);
        // Not taken: told once the time is up.
        l.count_acts();
        let begun = Instant::now();
        assert_eq!(d.drain(soon(50)), 3);
        assert!(begun.elapsed() >= Duration::from_millis(50));
        // Taken and not acted on: told as well.
        assert_eq!(c.take().characters, b"ABC");
        assert_eq!(d.drain(soon(20)), 3);
        // Acted on while the end waits: the end goes on at once.
        let acting = Arc::clone(&l);
        let t = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(50));
            acting.acted(3);
        });
        let begun = Instant::now();
        assert_eq!(d.drain(soon(5_000)), 0);
        assert!(begun.elapsed() < Duration::from_secs(2));
        t.join().unwrap();
        // Characters of a call that ended are for no one.
        l.state().output.extend_from_slice(b"DE");
        c.end();
        assert_eq!(d.drain(soon(5_000)), 0);
    }

    #[test]
    fn a_write_whose_data_chain_loops_waits_for_the_program() {
        // TCAM's idles: Write DF DF DF data-chained to a TIC back to it,
        // until the program points the TIC at the message (GY30-2029-3
        // App. D); a pass of the loop at a time, nothing sent meanwhile.
        for pace in [Pace::Line, Pace::Host] {
            let (mut d, _) = line(false, pace);
            let c = d.line().call().unwrap();
            let mut r = Run::new();
            r.write(0x108, &[0x08, 0, 0x01, 0x00, 0, 0, 0, 0]);
            let idles = [0xDF; 3];
            assert_eq!(r.start(&mut d, 0, &[(0x01, Ccw::CD, 3)], &idles), None);
            let pass = match pace {
                Pace::Line => 3 * CHARACTER,
                Pace::Host => FLOOR,
            };
            assert_eq!(r.until, Some(pass));
            assert_eq!(r.poll(&mut d, pass), None);
            assert_eq!(r.until, Some(2 * pass));
            assert!(c.take().characters.is_empty());
            // The program breaks the loop: the TIC to the message.
            let message = twx("HI");
            let [_, a1, a2, a3] = (DATA as u32 + 0x100).to_be_bytes();
            r.write(DATA + 0x100, &message);
            r.write(0x110, &[0x01, a1, a2, a3, SLI, 0, 0, 2]);
            r.write(0x108, &[0x08, 0, 0x01, 0x10, 0, 0, 0, 0]);
            assert_eq!(r.poll(&mut d, 2 * pass), Some((END, 0)));
            let mut sent = idles.to_vec();
            sent.extend_from_slice(&message);
            assert_eq!(c.take().characters, sent, "{pace:?}");
        }
    }

    #[test]
    fn the_tso_monitor_does_not_spin() {
        // TCAM's monitor: Write XON XOFF, TIC back (GY30-2029-3 p. 669).
        let (mut d, c) = called();
        let mut r = Run::new();
        r.mem
            .write(0x108, &[0x08, 0, 0x01, 0x00, 0, 0, 0, 0])
            .unwrap();
        let noise = [0x89, 0xC9, 0x89, 0xC9];
        assert_eq!(r.start(&mut d, 0, &[(0x01, CC, 4)], &noise), None);
        r.mem
            .write(0x108, &[0x08, 0, 0x01, 0x00, 0, 0, 0, 0])
            .unwrap();
        for k in 1..=3u64 {
            assert_eq!(r.poll(&mut d, k * 4 * CHARACTER), None);
            assert_eq!(c.take().characters, noise);
        }
        // The terminal's break ends it: intervention required, as TK5's
        // TCAM takes it (D170 Q1).
        c.hold();
        assert_eq!(
            r.poll(&mut d, 13 * CHARACTER),
            Some((UC, channel::INCORRECT_LENGTH))
        );
        assert_eq!(r.sense(&mut d), sense::INTERVENTION_REQUIRED);
        assert!(c.take().characters.is_empty());
    }

    #[test]
    fn a_break_from_the_terminal() {
        // During an Inhibit: unit check, intervention required.
        let (mut d, c) = called();
        let mut r = Run::new();
        assert_eq!(r.start(&mut d, 0, &[(0x0A, SLI, 80)], &[]), None);
        c.hold();
        assert_eq!(r.poll(&mut d, 0), Some((UC, 0)));
        assert_eq!(r.sense(&mut d), sense::INTERVENTION_REQUIRED);
        // The line stays held for BREAK from the channel's first ask after
        // the break began (D170 Q2): a command that starts meanwhile waits
        // for the channel's time, and then ends so too.
        assert_eq!(r.start(&mut d, 1, &[(0x0A, SLI, 80)], &[]), None);
        assert_eq!(r.until, Some(1));
        assert_eq!(r.poll(&mut d, BREAK - 1), Some((UC, 0)));
        // Once it is over, the next Inhibit waits.
        assert_eq!(r.start(&mut d, BREAK, &[(0x0A, SLI, 80)], &[]), None);
        assert_eq!(r.poll(&mut d, BREAK + 1), None);
        assert!(!d.line().state().held);
        // A break while nothing runs ends the next Write with intervention
        // required, not data check (D170 Q1), and each Write while it
        // lasts.
        let (mut d, c) = called();
        let mut r = Run::new();
        c.hold();
        assert_eq!(r.start(&mut d, 0, &[(0x01, SLI, 2)], b"AB"), None);
        assert_eq!(r.poll(&mut d, 0), Some((UC, 0)));
        assert_eq!(r.sense(&mut d), sense::INTERVENTION_REQUIRED);
        assert_eq!(r.start(&mut d, BREAK / 2, &[(0x01, SLI, 2)], b"AB"), None);
        assert_eq!(r.poll(&mut d, BREAK / 2), Some((UC, 0)));
        // A break while it lasts begins it anew.
        c.hold();
        assert_eq!(r.start(&mut d, BREAK, &[(0x01, SLI, 2)], b"AB"), None);
        assert_eq!(r.poll(&mut d, BREAK), Some((UC, 0)));
        let later = 2 * BREAK - 1;
        assert_eq!(r.start(&mut d, later, &[(0x01, SLI, 2)], b"AB"), None);
        assert_eq!(r.poll(&mut d, later), Some((UC, 0)));
        // Over: the Write takes its characters' time and sends them.
        assert_eq!(r.start(&mut d, 2 * BREAK, &[(0x01, SLI, 2)], b"AB"), None);
        assert_eq!(r.poll(&mut d, 2 * BREAK), None);
        assert_eq!(r.poll(&mut d, 2 * BREAK + 2 * CHARACTER), Some((END, 0)));
        assert_eq!(c.take().characters, b"AB");
        // A break while a Write waits for its characters' time ends it.
        let t = 3 * BREAK;
        assert_eq!(r.start(&mut d, t, &[(0x01, SLI, 2)], b"AB"), None);
        c.hold();
        assert_eq!(r.poll(&mut d, t + 1), Some((UC, 0)));
        assert_eq!(r.sense(&mut d), sense::INTERVENTION_REQUIRED);
        assert!(c.take().characters.is_empty());
        // Without the call, no break.
        c.end();
        c.hold();
        assert!(!d.line().state().held);
    }

    #[test]
    fn halt_io_across_a_held_break() {
        // A Write waits and the terminal's break comes. HALT I/O before the
        // channel asks, or after it asked and before the Write ended: the
        // halt's own ending, channel end and device end, without unit check
        // or intervention required (D170).
        for asked in [false, true] {
            let (mut d, c) = called();
            let mut r = Run::new();
            assert_eq!(r.start(&mut d, 0, &[(0x01, SLI, 2)], b"AB"), None);
            c.hold();
            if asked {
                assert_eq!(d.timer(1), Some(1));
            }
            assert_eq!(r.halt(&mut d), (END, 0), "asked {asked}");
            assert_eq!(r.sense(&mut d), 0);
            assert!(c.take().characters.is_empty());
            // The line is still held: the next Write ends with the break,
            // and there is nothing for a halt.
            assert_eq!(r.start(&mut d, 2, &[(0x01, SLI, 2)], b"AB"), None);
            assert_eq!(r.poll(&mut d, 2), Some((UC, 0)));
            assert_eq!(r.sense(&mut d), sense::INTERVENTION_REQUIRED);
        }
    }

    #[test]
    fn break_and_disable_from_this_side() {
        let (mut d, _) = line(true, Pace::Line);
        let mut r = Run::new();
        assert_eq!(r.start(&mut d, 0, &[(0x27, SLI, 1)], &[]), None);
        let c = d.line().call().unwrap();
        assert_eq!(r.poll(&mut d, 0), Some((END, 0)));
        // Break: a space for each byte of the count.
        assert_eq!(r.start(&mut d, 0, &[(0x0D, 0, 3)], &[0; 3]), None);
        assert_eq!(r.until, Some(3 * CHARACTER));
        assert_eq!(r.poll(&mut d, 3 * CHARACTER), Some((END, 0)));
        assert_eq!(
            c.take(),
            Sent {
                characters: Vec::new(),
                writes: Vec::new(),
                breaks: 1,
                reset: None,
                ended: false
            }
        );
        // Disable hangs up a switched line; what was sent before still
        // goes to the terminal, and until the host side has it, the line
        // answers no other call.
        assert_eq!(r.start(&mut d, 0, &[(0x01, SLI, 3)], b"BYE"), None);
        assert_eq!(r.poll(&mut d, 3 * CHARACTER), Some((END, 0)));
        c.receive(&twx("X"));
        assert_eq!(r.start(&mut d, 0, &[(0x2F, SLI, 1)], &[]), Some((END, 0)));
        assert!(!d.line().connected());
        assert!(d.line().state().input.is_empty());
        assert_eq!(r.start(&mut d, 0, &[(0x27, SLI, 1)], &[]), None);
        assert!(!d.line().answers());
        assert_eq!(
            c.wait(std::time::Duration::from_secs(5)),
            Sent {
                characters: b"BYE".to_vec(),
                writes: Vec::new(),
                breaks: 0,
                reset: None,
                ended: true
            }
        );
        assert!(d.line().answers());
        assert!(c.take().ended);
        assert!(c.take().characters.is_empty());
        // A hold ends with the call this side hangs up.
        let c = d.line().call().unwrap();
        assert_eq!(r.poll(&mut d, 0), Some((END, 0)));
        c.hold();
        assert_eq!(r.start(&mut d, 0, &[(0x2F, SLI, 1)], &[]), Some((END, 0)));
        assert!(c.wait(std::time::Duration::from_secs(5)).ended);
        assert_eq!(r.start(&mut d, 0, &[(0x27, SLI, 1)], &[]), None);
        let _c = d.line().call().unwrap();
        assert_eq!(r.poll(&mut d, 0), Some((END, 0)));
        assert_eq!(r.start(&mut d, 0, &[(0x01, SLI, 1)], b"A"), None);
        assert_eq!(r.poll(&mut d, CHARACTER), Some((END, 0)));
        // Not a leased one.
        let (mut d, c) = called();
        assert_eq!(r.start(&mut d, 0, &[(0x2F, SLI, 1)], &[]), Some((END, 0)));
        assert!(d.line().connected());
        assert!(!c.take().ended);
    }

    #[test]
    fn the_host_side_waits_for_what_is_sent() {
        /// What the host side's wait gives when `act` is done while it
        /// waits: it must not wait for its timeout.
        fn woken(c: &Arc<Call>, act: impl FnOnce()) -> Sent {
            let host = {
                let c = Arc::clone(c);
                std::thread::spawn(move || {
                    let begun = std::time::Instant::now();
                    (c.wait(std::time::Duration::from_secs(60)), begun.elapsed())
                })
            };
            std::thread::sleep(std::time::Duration::from_millis(50));
            act();
            let (sent, took) = host.join().unwrap();
            assert!(took < std::time::Duration::from_secs(20), "{took:?}");
            sent
        }
        let (mut d, c) = called();
        let mut r = Run::new();
        let c = Arc::new(c);
        // A Write, a Break.
        assert_eq!(r.start(&mut d, 0, &[(0x01, SLI, 4)], b"TEXT"), None);
        let sent = woken(&c, || {
            assert_eq!(r.poll(&mut d, 4 * CHARACTER), Some((END, 0)));
        });
        assert_eq!(sent.characters, b"TEXT");
        assert_eq!(r.start(&mut d, 0, &[(0x0D, SLI, 1)], &[0]), None);
        let sent = woken(&c, || {
            assert_eq!(r.poll(&mut d, CHARACTER), Some((END, 0)));
        });
        assert_eq!(sent.breaks, 1);
        // The terminal hangs up.
        assert!(woken(&c, || c.end()).ended);
        // A switched line: Disable, a reset hang up.
        for disable in [true, false] {
            let (mut d, _) = line(true, Pace::Line);
            assert_eq!(r.start(&mut d, 0, &[(0x27, SLI, 1)], &[]), None);
            let c = Arc::new(d.line().call().unwrap());
            assert_eq!(r.poll(&mut d, 0), Some((END, 0)));
            let sent = woken(&c, || {
                if disable {
                    assert_eq!(r.start(&mut d, 0, &[(0x2F, SLI, 1)], &[]), Some((END, 0)));
                } else {
                    d.reset();
                }
            });
            assert!(sent.ended);
        }
        // Nothing comes: the wait times out.
        let (_d, c) = called();
        assert_eq!(
            c.wait(std::time::Duration::from_millis(10)),
            Sent::default()
        );
    }

    #[test]
    fn halt_io_while_the_line_waits() {
        // Enable before the call: unit exception; the line no longer
        // answers.
        let (mut d, _) = line(true, Pace::Line);
        let mut r = Run::new();
        assert_eq!(r.start(&mut d, 0, &[(0x27, SLI, 1)], &[]), None);
        assert_eq!(r.halt(&mut d), (UE, 0));
        assert!(!d.line().answers());
        // A Read that has received characters: unit check, lost data
        // (GA27-2703 p. 31); what it moved is in storage (D168).
        let (mut d, c) = called();
        assert_eq!(r.start(&mut d, 0, &[(0x02, SLI, 80)], &[]), None);
        c.receive(&twx("AB"));
        assert_eq!(r.poll(&mut d, 0), None);
        assert_eq!(r.halt(&mut d), (UC, 0));
        assert_eq!(r.bytes(DATA, 2), twx("AB"));
        assert_eq!(r.sense(&mut d), sense::LOST_DATA);
        c.receive(&[XOFF]);
        assert_eq!(r.start(&mut d, 0, &[(0x02, SLI, 80)], &[]), Some((END, 0)));
        assert_eq!(r.bytes(DATA, 1), [XOFF]);
        // An Inhibit that has received nothing: channel end and device
        // end.
        assert_eq!(r.start(&mut d, 0, &[(0x0A, SLI, 80)], &[]), None);
        assert_eq!(r.halt(&mut d), (END, 0));
        assert_eq!(r.sense(&mut d), 0);
        // A Write: nothing sent.
        assert_eq!(r.start(&mut d, 0, &[(0x01, SLI, 2)], b"AB"), None);
        assert_eq!(r.halt(&mut d), (END, 0));
        assert!(c.take().characters.is_empty());
        assert_eq!(d.timer(0), None, "no command, no timer");
        // A Read ended before its timer: no timer.
        assert_eq!(r.start(&mut d, 0, &[(0x02, SLI, 80)], &[]), None);
        c.receive(&[XOFF]);
        assert_eq!(r.poll(&mut d, 5), Some((END, 0)));
        assert_eq!(d.timer(6), None);
        // A Read halted after a character, before the channel asked for
        // its timer again: the next command has none of it.
        assert_eq!(r.start(&mut d, 0, &[(0x02, SLI, 80)], &[]), None);
        c.receive(&twx("A"));
        assert_eq!(r.halt(&mut d), (UC, 0));
        assert_eq!(r.start(&mut d, 0, &[(0x06, SLI, 1)], &[]), None);
        assert_eq!(r.until, None);
    }

    /// Data for a command executed without the channel.
    struct Count(usize);

    impl DataTransfer for Count {
        fn fetch(&mut self, _: &mut [u8]) -> usize {
            0
        }
        fn store(&mut self, data: &[u8]) -> usize {
            data.len()
        }
        fn count(&self) -> Option<usize> {
            Some(self.0)
        }
    }

    #[test]
    fn an_event_before_the_channel_asks() {
        // A Read: the line ends it before the channel asks whether it
        // waits; it waits, and the signal makes the channel ask again.
        let (mut d, c) = called();
        assert_eq!(d.execute(0x02, &mut Count(80)), 0);
        c.receive(&[XOFF]);
        assert!(d.waiting());
        assert!(!d.waiting());
        assert_eq!(d.execute(0x02, &mut Count(80)), END);
        // An Enable: the call comes in between.
        let (mut d, _) = line(true, Pace::Line);
        assert_eq!(d.execute(0x27, &mut Count(1)), 0);
        let _c = d.line().call().unwrap();
        assert!(d.waiting());
        assert!(!d.waiting());
        // An Enable that has no call waits.
        let (mut d, _) = line(true, Pace::Line);
        assert_eq!(d.execute(0x27, &mut Count(1)), 0);
        assert!(d.waiting());
        assert!(d.waiting());
        // A reset ends it: the line no longer answers.
        d.reset();
        assert!(!d.line().answers());
        // On a leased line Enable ends at once, call or not.
        let (mut d, _) = line(false, Pace::Line);
        assert_eq!(d.execute(0x27, &mut Count(1)), END);
    }

    #[test]
    fn commands_sense_and_reset() {
        let (mut d, _c) = called();
        let mut r = Run::new();
        // Not on a TWX line: Wrap, Poll, Search, Dial, Reserve, Release,
        // Set Mode, Address Prepare.
        for command in [0x05, 0x09, 0x0E, 0x29, 0xF4, 0xD4, 0x23, 0x1E] {
            assert_eq!(
                r.start(&mut d, 0, &[(command, 0, 1)], &[]),
                Some((unit::UNIT_CHECK, 0)),
                "{command:02X}"
            );
            assert_eq!(r.sense(&mut d), sense::COMMAND_REJECT);
        }
        // No-op and the set-address commands keep the sense byte; any
        // other command resets it.
        r.start(&mut d, 0, &[(0x09, 0, 1)], &[]);
        for command in [0x03, 0x13, 0x17, 0x1B, 0x1F] {
            assert_eq!(r.start(&mut d, 0, &[(command, 0, 1)], &[]), Some((END, 0)));
            assert_eq!(r.sense(&mut d), sense::COMMAND_REJECT);
        }
        assert_eq!(r.start(&mut d, 0, &[(0x27, SLI, 1)], &[]), Some((END, 0)));
        assert_eq!(r.sense(&mut d), 0);
        // A reset: the sense, the command that waits; a switched line
        // hangs up.
        let (mut d, _) = line(true, Pace::Line);
        assert_eq!(r.start(&mut d, 0, &[(0x27, SLI, 1)], &[]), None);
        let c = d.line().call().unwrap();
        assert_eq!(r.poll(&mut d, 0), Some((END, 0)));
        assert_eq!(r.start(&mut d, 0, &[(0x02, 0, 80)], &[]), None);
        d.reset();
        r.waiting = None;
        assert!(!d.line().connected());
        assert!(c.take().ended);
        assert!(!d.waiting());
        assert_eq!(d.timer(0), None);
        assert!(!d.line().answers());
        // A leased line keeps its call.
        let (mut d, c) = called();
        r.start(&mut d, 0, &[(0x09, 0, 1)], &[]);
        assert_eq!(c.take(), Sent::default());
        d.reset();
        assert!(d.line().connected());
        // Its host side is told once, without waiting for a character.
        let begun = std::time::Instant::now();
        let told = c.wait(std::time::Duration::from_secs(60));
        assert_eq!((told.reset, told.ended), (Some(0), false));
        assert!(begun.elapsed().as_secs() < 30);
        assert_eq!(c.take(), Sent::default());
        assert_eq!(r.sense(&mut d), 0);
        assert_eq!(d.status(), None);
    }

    /// TCAM's read on TK5 (D168): one byte with CD, then a buffer of 221
    /// with CD+SLI+PCI, then a CCW TCAM fills on the PCI (its
    /// placeholder, invalid as it stands). The CCWs at X'100'; the data
    /// at DATA, DATA + X'100'.
    pub(super) fn tcam_read(r: &mut Run, d: &mut Ibm2703, command: u8) -> Option<(u8, u8)> {
        r.write(0x110, &[0x88, 0, 0, 2, 0x01, 0x10, 0xD4, 0xC0]);
        r.start(
            d,
            0,
            &[(command, Ccw::CD, 1), (0x00, Ccw::CD | SLI | Ccw::PCI, 221)],
            &[],
        )
    }

    /// TCAM's second buffer: 221 bytes at DATA + X'200'.
    pub(super) const SECOND: [u8; 8] = [0x00, 0x00, 0x22, 0x00, 0x20, 0x00, 0x00, 0xDD];

    #[test]
    fn a_long_line_goes_into_the_buffer_tcam_adds_on_its_pci() {
        let (mut d, c) = called();
        let mut r = Run::new();
        assert_eq!(tcam_read(&mut r, &mut d, 0x0A), None);
        // 260 characters and X-OFF at once, as a telnet client sends a
        // line.
        let line: Vec<u8> = (0..260u32)
            .map(|i| b"ABCDEFGHIJ"[(i % 10) as usize])
            .collect();
        c.receive(&[twx(std::str::from_utf8(&line).unwrap()), vec![XOFF]].concat());
        // The second character takes the buffer's CCW: its PCI, and the read
        // holds the rest for one character time.
        assert_eq!(r.poll(&mut d, 0), None);
        let pci = r.waiting.as_ref().and_then(Waiting::pci);
        assert_eq!(
            pci.map(|p| (p.ccw_address, p.channel)),
            Some((0x110, channel::PCI))
        );
        assert_eq!(r.until, Some(CHARACTER));
        assert_eq!(r.bytes(DATA + 0x100, 2), [twx("B")[0], 0]);
        assert_eq!(r.poll(&mut d, CHARACTER - 1), None);
        assert_eq!(r.bytes(DATA + 0x101, 1), [0]);
        // The time over, the PCI not yet presented: another character time.
        assert_eq!(r.poll(&mut d, CHARACTER), None);
        assert_eq!(r.until, Some(2 * CHARACTER));
        assert_eq!(r.bytes(DATA + 0x101, 1), [0]);
        // TCAM's PCI appendage: presented, the next buffer in the chain.
        r.waiting.as_mut().unwrap().pci_presented();
        r.write(0x110, &SECOND);
        assert_eq!(r.poll(&mut d, 2 * CHARACTER), Some((END, 0)));
        assert_eq!(r.bytes(DATA, 1), twx("A"));
        assert_eq!(
            r.bytes(DATA + 0x100, 221),
            twx(std::str::from_utf8(&line[1..222]).unwrap())
        );
        assert_eq!(
            r.bytes(DATA + 0x200, 39),
            [twx(std::str::from_utf8(&line[222..]).unwrap()), vec![XOFF]].concat()
        );
        assert_eq!(r.bytes(DATA + 0x227, 1), [0]);
    }

    #[test]
    fn the_hold_lasts_a_character_time_when_the_pci_is_presented_at_once() {
        let (mut d, c) = called();
        let mut r = Run::new();
        assert_eq!(tcam_read(&mut r, &mut d, 0x0A), None);
        c.receive(&twx("ABCDEF\x13"));
        assert_eq!(r.poll(&mut d, 0), None);
        // TCAM's appendage at once: presented, the next buffer in place.
        r.waiting.as_mut().unwrap().pci_presented();
        r.write(0x110, &SECOND);
        // Within the character time nothing more moves (D168 Q3).
        assert_eq!(r.poll(&mut d, CHARACTER - 1), None);
        assert_eq!(r.bytes(DATA + 0x101, 1), [0]);
        let end = (END, channel::INCORRECT_LENGTH);
        assert_eq!(r.poll(&mut d, CHARACTER), Some(end));
        assert_eq!(r.bytes(DATA + 0x100, 6), twx("BCDEF\x13"));
    }

    #[test]
    fn without_tcams_buffer_the_chain_ends_in_a_program_check() {
        // The placeholder as it stands: reached, a program check (p.
        // 13-40); the read ends with lost data.
        let (mut d, c) = called();
        let mut r = Run::new();
        assert_eq!(tcam_read(&mut r, &mut d, 0x02), None);
        let line = vec![b'A'; 230];
        c.receive(&twx(std::str::from_utf8(&line).unwrap()));
        assert_eq!(r.poll(&mut d, 0), None);
        r.waiting.as_mut().unwrap().pci_presented();
        assert_eq!(
            r.poll(&mut d, CHARACTER),
            Some((UC, channel::PROGRAM_CHECK))
        );
        assert_eq!(r.sense(&mut d), sense::LOST_DATA);
        // A short line (on a new call: the characters beyond the room
        // stay for the next read): the hold after its second character
        // too, then the rest in the first buffer.
        let (mut d, c) = called();
        assert_eq!(tcam_read(&mut r, &mut d, 0x0A), None);
        c.receive(&twx("TIME\x13"));
        assert_eq!(r.poll(&mut d, 0), None);
        r.waiting.as_mut().unwrap().pci_presented();
        // The buffer's CCW chains data: incorrect length, as TK5's reads
        // end.
        let short = (END, channel::INCORRECT_LENGTH);
        assert_eq!(r.poll(&mut d, CHARACTER), Some(short));
        assert_eq!(r.bytes(DATA + 0x100, 4), twx("IME\x13"));
    }

    #[test]
    fn a_break_or_hang_up_ends_a_read_that_holds() {
        let (mut d, c) = called();
        let mut r = Run::new();
        assert_eq!(tcam_read(&mut r, &mut d, 0x0A), None);
        c.receive(&twx("ABCD"));
        assert_eq!(r.poll(&mut d, 0), None);
        c.hold();
        // The PCI not presented goes with the ending (D164 Q2); the
        // buffer's CCW chains data, so its SLI does not count.
        let status = channel::PCI | channel::INCORRECT_LENGTH;
        assert_eq!(r.poll(&mut d, 1), Some((UC, status)));
        assert_eq!(r.sense(&mut d), sense::INTERVENTION_REQUIRED);
        // The break is over (D170 Q2), which a Write sees.
        assert_eq!(r.start(&mut d, 1 + BREAK, &[(0x01, SLI, 1)], b"A"), None);
        assert_eq!(r.poll(&mut d, 1 + BREAK + CHARACTER), Some((END, 0)));
        c.take();
        // What the hold kept back stays for the next read, as characters
        // typed while no read runs (N80): its C and D come first.
        // HALT I/O on a read that holds: what it moved is in storage, lost
        // data, the CCW in control where it stands (D168).
        assert_eq!(tcam_read(&mut r, &mut d, 0x0A), None);
        c.receive(&twx("ABCD"));
        assert_eq!(r.poll(&mut d, 0), None);
        assert_eq!(r.bytes(DATA, 1), twx("C"));
        assert_eq!(r.bytes(DATA + 0x100, 2), [twx("D")[0], 0]);
        assert_eq!(r.halt(&mut d), (UC, status));
        assert_eq!(r.sense(&mut d), sense::LOST_DATA);
        // The rest is lost (GA27-2703 p. 31): the next read moves nothing.
        assert_eq!(tcam_read(&mut r, &mut d, 0x0A), None);
        assert_eq!(r.poll(&mut d, 1), None);
        assert!(r.waiting.as_ref().and_then(Waiting::pci).is_none());
    }

    /// IBM Terminal Control Type I: the 2741.
    mod tc1 {
        use super::*;

        /// A 2741 line with a call: IBM Terminal Control Type I, with the
        /// 2741 Break feature or without it.
        fn tc1(break_feature: bool) -> (Ibm2703, Call) {
            let signal: Signal = Arc::new(|| {});
            let l = Line::new(false, Pace::Line, signal);
            let c = l.call().unwrap();
            (Ibm2703::new(l, TerminalControl::Ibm1 { break_feature }), c)
        }

        /// Correspondence characters on the line (GA24-3415-3 Fig. 6).
        mod corr {
            pub const A: u8 = 0x4F;
            pub const B: u8 = 0x37;
            pub const C: u8 = 0x2F;
            pub const NL: u8 = 0x5B;
            /// Even parity: not a character.
            pub const BAD: u8 = 0x4E;
        }
        use super::ibm1::{DOWNSHIFT as DNS, EOA, EOB, EOT, UPSHIFT as UPS};
        const S: u8 = ibm1::SHIFT;

        #[test]
        fn a_2741_line_holds_for_its_own_character_time() {
            // In the text-in mode, TCAM's read: the hold is 1/15 s (D168
            // Q3, N80); the rest goes into the buffer TCAM adds.
            let (mut d, c) = tc1(true);
            let mut r = Run::new();
            assert_eq!(r.start(&mut d, 0, &[(0x06, SLI, 1)], &[]), None);
            c.receive(&[EOA]);
            assert_eq!(r.poll(&mut d, 0), Some((END, 0)));
            assert_eq!(super::tcam_read(&mut r, &mut d, 0x0A), None);
            let mut line = vec![corr::A; 250];
            line.extend([corr::NL, EOT]);
            c.receive(&line);
            assert_eq!(r.poll(&mut d, 0), None);
            assert_eq!(r.until, Some(CHARACTER_2741));
            r.waiting.as_mut().unwrap().pci_presented();
            r.write(0x110, &super::SECOND);
            assert_eq!(r.poll(&mut d, CHARACTER_2741), Some((END, 0)));
            assert_eq!(
                r.bytes(DATA + 0x200, 31),
                [vec![corr::A; 28], vec![corr::NL, EOT, 0]].concat()
            );
        }

        #[test]
        fn a_2741_line_in_text_in() {
            for feature in [false, true] {
                let (mut d, c) = tc1(feature);
                let mut r = Run::new();
                // Prepare takes circled D: the text-in mode, lower case.
                assert_eq!(r.start(&mut d, 0, &[(0x06, SLI, 1)], &[]), None);
                c.receive(&[EOA]);
                assert_eq!(r.poll(&mut d, 0), Some((END, 0)));
                // Inhibit: the shifts set bit 0 and are not stored, nor idle
                // and delete; circled C ends it, stored.
                assert_eq!(r.start(&mut d, 0, &[(0x0A, SLI, 80)], &[]), None);
                c.receive(&[
                    corr::A,
                    UPS,
                    corr::A,
                    ibm1::IDLE,
                    DNS,
                    corr::B,
                    ibm1::DELETE,
                ]);
                assert_eq!(r.poll(&mut d, 0), None);
                c.receive(&[corr::NL, EOT]);
                let end = if feature { END } else { UE };
                assert_eq!(r.poll(&mut d, 0), Some((end, 0)), "feature {feature}");
                assert_eq!(
                    r.bytes(DATA, 6),
                    [corr::A, corr::A | S, corr::B, corr::NL, EOT, 0]
                );
                // The control mode again: the shifts do not count, the case is
                // lower; circled D read in the control mode is stored and
                // begins the text-in mode.
                c.receive(&[UPS, corr::C, EOA, UPS, corr::C, EOT]);
                assert_eq!(r.start(&mut d, 0, &[(0x02, SLI, 80)], &[]), Some((end, 0)));
                // The case goes into every byte of the text, circled C's too.
                assert_eq!(r.bytes(DATA, 4), [corr::C, EOA, corr::C | S, EOT | S]);
            }
        }

        #[test]
        fn the_other_endings_of_a_2741_read() {
            let (mut d, c) = tc1(false);
            let mut r = Run::new();
            // Circled N in the control mode: unit exception; circled Y: end.
            c.receive(&[corr::A, ibm1::N]);
            assert_eq!(r.start(&mut d, 0, &[(0x02, SLI, 80)], &[]), Some((UE, 0)));
            assert_eq!(r.bytes(DATA, 2), [corr::A, ibm1::N]);
            c.receive(&[ibm1::Y]);
            assert_eq!(r.start(&mut d, 0, &[(0x02, SLI, 80)], &[]), Some((END, 0)));
            // Circled N in the text-out mode: data check.
            assert_eq!(r.start(&mut d, 0, &[(0x01, SLI, 1)], &[EOA]), None);
            assert_eq!(r.poll(&mut d, CHARACTER), Some((END, 0)));
            c.receive(&[ibm1::N]);
            assert_eq!(r.start(&mut d, 0, &[(0x02, SLI, 80)], &[]), Some((UC, 0)));
            assert_eq!(r.sense(&mut d), sense::DATA_CHECK);
            // Circled B in the text-in mode: the block check after it is
            // taken, not stored.
            let (mut d, c) = tc1(false);
            c.receive(&[EOA, corr::A, EOB]);
            assert_eq!(r.start(&mut d, 0, &[(0x02, SLI, 80)], &[]), None);
            assert_eq!(r.poll(&mut d, 0), None);
            c.receive(&[0x55, corr::B]);
            assert_eq!(r.poll(&mut d, 0), Some((END, 0)));
            assert_eq!(r.bytes(DATA, 4), [EOA, corr::A, EOB, 0]);
            assert_eq!(d.line().state().input, [corr::B]);
            // A character of even parity: data check at the end, stored.
            c.receive(&[corr::BAD, EOT]);
            assert_eq!(r.start(&mut d, 0, &[(0x02, SLI, 80)], &[]), Some((UC, 0)));
            assert_eq!(r.bytes(DATA, 3), [corr::B, corr::BAD, EOT]);
            assert_eq!(r.sense(&mut d), sense::DATA_CHECK);
        }

        #[test]
        fn a_2741_read_has_3_seconds_in_the_control_mode() {
            let (mut d, c) = tc1(false);
            let mut r = Run::new();
            assert_eq!(r.start(&mut d, 0, &[(0x02, SLI, 80)], &[]), None);
            assert_eq!(r.until, Some(FIRST));
            // Circled D: the text-in mode, 28 seconds.
            c.receive(&[EOA]);
            assert_eq!(r.poll(&mut d, 100), None);
            assert_eq!(r.until, Some(100 + IDLE));
            assert_eq!(r.poll(&mut d, 100 + IDLE), Some((UC, 0)));
            assert_eq!(r.sense(&mut d), sense::TIMEOUT);
            // The text-in mode stays: 28 seconds from the start.
            assert_eq!(r.start(&mut d, 0, &[(0x02, SLI, 80)], &[]), None);
            assert_eq!(r.until, Some(IDLE));
            // A character in the control mode: 3 seconds again.
            let (mut d, c) = tc1(false);
            assert_eq!(r.start(&mut d, 0, &[(0x02, SLI, 80)], &[]), None);
            c.receive(&[corr::A]);
            assert_eq!(r.poll(&mut d, 7), None);
            assert_eq!(r.until, Some(7 + FIRST));
            // Inhibit has no timer.
            let (mut d, _c) = tc1(false);
            assert_eq!(r.start(&mut d, 0, &[(0x0A, SLI, 80)], &[]), None);
            assert_eq!(r.until, None);
        }

        /// A Write of `bytes`, to its end: its status.
        fn write(r: &mut Run, d: &mut Ibm2703, bytes: &[u8]) -> (u8, u8) {
            let n = bytes.len() as u16;
            assert_eq!(r.start(d, 0, &[(0x01, SLI, n)], bytes), None);
            r.poll(d, u64::from(n) * CHARACTER).unwrap()
        }

        #[test]
        fn a_2741_write_sends_the_case() {
            let (mut d, c) = tc1(false);
            let mut r = Run::new();
            // In the control mode no case is sent; circled D begins the
            // text-out mode in lower case; a change of bit 0 sends the shift
            // first; circled C in the other case too.
            let line = [
                corr::A | S,
                EOA,
                corr::A | S,
                corr::B | S,
                corr::C,
                corr::A | S,
                EOT,
            ];
            assert_eq!(write(&mut r, &mut d, &line), (END, 0));
            assert_eq!(
                c.take().characters,
                [
                    corr::A,
                    EOA,
                    UPS,
                    corr::A,
                    corr::B,
                    DNS,
                    corr::C,
                    UPS,
                    corr::A,
                    DNS,
                    EOT
                ]
            );
            // A shift sent in the text-out mode is the case; no other is
            // sent for it.
            assert_eq!(
                write(&mut r, &mut d, &[EOA, UPS, corr::A | S, DNS | S, corr::B]),
                (END, 0)
            );
            assert_eq!(c.take().characters, [EOA, UPS, corr::A, DNS, corr::B]);
            // A character of even parity is sent, and the Write ends with
            // data check.
            assert_eq!(write(&mut r, &mut d, &[corr::BAD]), (UC, 0));
            assert_eq!(c.take().characters, [corr::BAD]);
            assert_eq!(r.sense(&mut d), sense::DATA_CHECK);
            // After circled D read in the text-in mode with upper case,
            // circled D sent keeps the case.
            let (mut d, c) = tc1(false);
            c.receive(&[EOA, UPS, corr::A, EOT]);
            assert_eq!(r.start(&mut d, 0, &[(0x02, SLI, 80)], &[]), Some((UE, 0)));
            c.receive(&[EOA, UPS]);
            assert_eq!(r.start(&mut d, 0, &[(0x06, SLI, 1)], &[]), Some((END, 0)));
            assert_eq!(r.start(&mut d, 0, &[(0x06, SLI, 1)], &[]), Some((END, 0)));
            assert_eq!(write(&mut r, &mut d, &[EOA, corr::A | S]), (END, 0));
            assert_eq!(c.take().characters, [EOA, corr::A]);
            // Disable: the control mode, lower case.
            assert_eq!(r.start(&mut d, 0, &[(0x2F, SLI, 1)], &[]), Some((END, 0)));
            assert_eq!(write(&mut r, &mut d, &[EOA, corr::A | S]), (END, 0));
            assert_eq!(c.take().characters, [EOA, UPS, corr::A]);
        }

        #[test]
        fn the_2741_break_feature() {
            let mut r = Run::new();
            // Without it: Break is rejected; a break while sending is not
            // seen.
            let (mut d, c) = tc1(false);
            assert_eq!(
                r.start(&mut d, 0, &[(0x0D, SLI, 1)], &[0]),
                Some((unit::UNIT_CHECK, 0))
            );
            assert_eq!(r.sense(&mut d), sense::COMMAND_REJECT);
            assert_eq!(r.start(&mut d, 0, &[(0x01, SLI, 1)], &[corr::A]), None);
            c.hold();
            assert_eq!(r.poll(&mut d, 0), None);
            assert_eq!(r.until, Some(CHARACTER));
            assert_eq!(r.poll(&mut d, CHARACTER), Some((END, 0)));
            // With it: Break is taken; a break while sending ends the Write
            // with intervention required.
            let (mut d, c) = tc1(true);
            assert_eq!(r.start(&mut d, 0, &[(0x0D, SLI, 3)], &[0; 3]), None);
            assert_eq!(r.poll(&mut d, 3 * CHARACTER), Some((END, 0)));
            assert_eq!(c.take().breaks, 1);
            assert_eq!(r.start(&mut d, 0, &[(0x01, SLI, 1)], &[corr::A]), None);
            c.hold();
            assert_eq!(r.poll(&mut d, 0), Some((UC, 0)));
            assert_eq!(r.sense(&mut d), sense::INTERVENTION_REQUIRED);
            // And each Write while the line is held; from BREAK on the next
            // is sent (D170 Q2).
            let a = [corr::A];
            assert_eq!(r.start(&mut d, BREAK - 1, &[(0x01, SLI, 1)], &a), None);
            assert_eq!(r.poll(&mut d, BREAK - 1), Some((UC, 0)));
            assert_eq!(r.start(&mut d, BREAK, &[(0x01, SLI, 1)], &a), None);
            assert_eq!(r.poll(&mut d, BREAK + CHARACTER), Some((END, 0)));
            // On every IBM Type I line a break during a read: intervention
            // required and data check.
            for feature in [false, true] {
                let (mut d, c) = tc1(feature);
                assert_eq!(r.start(&mut d, 0, &[(0x0A, SLI, 80)], &[]), None);
                c.hold();
                assert_eq!(r.poll(&mut d, 0), Some((UC, 0)));
                assert_eq!(
                    r.sense(&mut d),
                    sense::INTERVENTION_REQUIRED | sense::DATA_CHECK
                );
            }
        }

        #[test]
        fn a_2741_prepare_acts_on_its_character() {
            for feature in [false, true] {
                let (mut d, c) = tc1(feature);
                let mut r = Run::new();
                // TCAM's monitor after a Write: Prepare waits; ATTN in the
                // transmit state sends circled C.
                assert_eq!(r.start(&mut d, 0, &[(0x06, SLI, 1)], &[]), None);
                c.receive(&[EOT]);
                let end = if feature { END } else { UE };
                assert_eq!(r.poll(&mut d, 0), Some((end, 0)));
                // Circled D and the shifts set the mode and the case.
                c.receive(&[EOA, UPS, corr::A, EOT]);
                for _ in 0..2 {
                    assert_eq!(r.start(&mut d, 0, &[(0x06, SLI, 1)], &[]), Some((END, 0)));
                }
                assert_eq!(r.start(&mut d, 0, &[(0x02, SLI, 80)], &[]), Some((end, 0)));
                assert_eq!(r.bytes(DATA, 2), [corr::A | S, EOT | S]);
                c.receive(&[EOA, UPS, DNS, corr::A, EOT]);
                for _ in 0..3 {
                    assert_eq!(r.start(&mut d, 0, &[(0x06, SLI, 1)], &[]), Some((END, 0)));
                }
                assert_eq!(r.start(&mut d, 0, &[(0x02, SLI, 80)], &[]), Some((end, 0)));
                assert_eq!(r.bytes(DATA, 2), [corr::A, EOT]);
                // A shift in the control mode does nothing.
                c.receive(&[UPS, EOA, corr::A, EOT]);
                for _ in 0..2 {
                    assert_eq!(r.start(&mut d, 0, &[(0x06, SLI, 1)], &[]), Some((END, 0)));
                }
                assert_eq!(r.start(&mut d, 0, &[(0x02, SLI, 80)], &[]), Some((end, 0)));
                assert_eq!(r.bytes(DATA, 2), [corr::A, EOT]);
            }
        }

        #[test]
        fn the_case_follows_the_modes() {
            let mut r = Run::new();
            // In the text-out mode the shifts received do not change the
            // case, and no case is stored; circled Y ends the read.
            for prepare in [false, true] {
                let (mut d, c) = tc1(false);
                assert_eq!(write(&mut r, &mut d, &[EOA, corr::A | S]), (END, 0));
                c.receive(&[DNS, corr::B, ibm1::Y]);
                if prepare {
                    assert_eq!(r.start(&mut d, 0, &[(0x06, SLI, 1)], &[]), Some((END, 0)));
                    assert_eq!(r.start(&mut d, 0, &[(0x02, SLI, 80)], &[]), Some((END, 0)));
                    assert_eq!(r.bytes(DATA, 2), [corr::B, ibm1::Y]);
                } else {
                    assert_eq!(r.start(&mut d, 0, &[(0x02, SLI, 80)], &[]), Some((END, 0)));
                    assert_eq!(r.bytes(DATA, 2), [corr::B, ibm1::Y]);
                }
                assert_eq!(write(&mut r, &mut d, &[corr::C | S]), (END, 0));
                assert_eq!(c.take().characters, [EOA, UPS, corr::A, corr::C]);
            }
            // Circled C sent: the control mode, where circled D read
            // begins a text in lower case.
            let (mut d, c) = tc1(false);
            assert_eq!(
                write(&mut r, &mut d, &[EOA, corr::A | S, EOT | S]),
                (END, 0)
            );
            c.receive(&[EOA, corr::A, UPS, corr::B, EOT]);
            assert_eq!(r.start(&mut d, 0, &[(0x02, SLI, 80)], &[]), Some((UE, 0)));
            assert_eq!(r.bytes(DATA, 5), [EOA, corr::A, corr::B | S, EOT | S, 0]);
            // Circled D sent in the control mode: lower case again.
            c.take();
            assert_eq!(write(&mut r, &mut d, &[EOA, corr::A]), (END, 0));
            assert_eq!(c.take().characters, [EOA, corr::A]);
            // In the text-in mode circled D is a character; it keeps the
            // case.
            let (mut d, c) = tc1(false);
            c.receive(&[EOA, UPS, corr::A, EOA, corr::B, EOT]);
            assert_eq!(r.start(&mut d, 0, &[(0x02, SLI, 80)], &[]), Some((UE, 0)));
            assert_eq!(
                r.bytes(DATA, 5),
                [EOA, corr::A | S, EOA | S, corr::B | S, EOT | S]
            );
            // The case of the text stays from one read to the next.
            c.receive(&[EOA, UPS, corr::A, corr::B]);
            assert_eq!(r.start(&mut d, 0, &[(0x02, SLI, 2)], &[]), Some((UC, 0)));
            assert_eq!(r.sense(&mut d), sense::LOST_DATA);
            c.receive(&[EOT]);
            assert_eq!(r.start(&mut d, 0, &[(0x02, SLI, 80)], &[]), Some((UE, 0)));
            assert_eq!(r.bytes(DATA, 2), [corr::B | S, EOT | S]);
            // Circled D sent in the text-in mode begins the text-out
            // mode, where the case is sent.
            // (in upper case: the next character in lower case sends
            // lower case first).
            c.receive(&[EOA, UPS, corr::A]);
            for _ in 0..3 {
                assert_eq!(r.start(&mut d, 0, &[(0x06, SLI, 1)], &[]), Some((END, 0)));
            }
            c.take();
            assert_eq!(write(&mut r, &mut d, &[EOA, corr::B]), (END, 0));
            assert_eq!(c.take().characters, [EOA, DNS, corr::B]);
            // Prepare: circled D in the control mode begins a text in
            // lower case; a shift in the text-out mode does nothing.
            let (mut d, c) = tc1(false);
            assert_eq!(
                write(&mut r, &mut d, &[EOA, corr::A | S, EOT | S]),
                (END, 0)
            );
            c.receive(&[EOA, corr::A, EOT]);
            assert_eq!(r.start(&mut d, 0, &[(0x06, SLI, 1)], &[]), Some((END, 0)));
            assert_eq!(r.start(&mut d, 0, &[(0x02, SLI, 80)], &[]), Some((UE, 0)));
            assert_eq!(r.bytes(DATA, 2), [corr::A, EOT]);
            c.take();
            assert_eq!(write(&mut r, &mut d, &[EOA, corr::A]), (END, 0));
            c.receive(&[UPS]);
            assert_eq!(r.start(&mut d, 0, &[(0x06, SLI, 1)], &[]), Some((END, 0)));
            assert_eq!(write(&mut r, &mut d, &[corr::B]), (END, 0));
            assert_eq!(c.take().characters, [EOA, corr::A, corr::B]);
            // A shift sent in the text-out mode is not preceded by another.
            let (mut d, c) = tc1(false);
            assert_eq!(
                write(&mut r, &mut d, &[EOA, UPS | S, corr::A | S]),
                (END, 0)
            );
            assert_eq!(c.take().characters, [EOA, UPS, corr::A]);
            // Prepare takes circled C: the control mode, where circled N
            // ends a read.
            let (mut d, c) = tc1(false);
            c.receive(&[EOA, EOT, ibm1::N]);
            for _ in 0..2 {
                r.start(&mut d, 0, &[(0x06, SLI, 1)], &[]);
            }
            assert_eq!(r.start(&mut d, 0, &[(0x02, SLI, 80)], &[]), Some((UE, 0)));
            // Circled C sent, a reset: the control mode.
            for reset in [false, true] {
                let (mut d, c) = tc1(false);
                if reset {
                    assert_eq!(write(&mut r, &mut d, &[EOA]), (END, 0));
                    d.reset();
                } else {
                    assert_eq!(write(&mut r, &mut d, &[EOA, EOT]), (END, 0));
                }
                c.receive(&[ibm1::N]);
                assert_eq!(r.start(&mut d, 0, &[(0x02, SLI, 80)], &[]), Some((UE, 0)));
            }
        }

        #[test]
        fn a_line_that_drops_after_circled_b() {
            let (mut d, c) = tc1(false);
            let mut r = Run::new();
            assert_eq!(r.start(&mut d, 0, &[(0x02, SLI, 80)], &[]), None);
            c.receive(&[EOA, corr::A, EOB]);
            assert_eq!(r.poll(&mut d, 0), None);
            c.end();
            assert_eq!(r.poll(&mut d, 0), Some((UC, 0)));
            assert_eq!(r.bytes(DATA, 3), [EOA, corr::A, 0]);
        }
    }
}
