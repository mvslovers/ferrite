//! The System/370 channel-to-channel adapter (GA22-6983-0,
//! "Channel-to-Channel Adapter", cited as [CTCA], D67): two channels, X
//! and Y, each seeing the adapter as a control unit with one device. Its
//! commands open a path between the channels and synchronize them; data
//! moves from a Write on one side to a Read on the other.
//!
//! Each side is a [`Ctca`] device with a state of its own ([`Side`]); what
//! one side does that the other must know crosses a [`Link`] as an
//! [`Event`]. The other side may be in the same Ferrite ([`pair`]) or in
//! another, over TCP.
//!
//! - Commands ([CTCA] Fig. 1, p. 6): Write, Write End-of-File, Read, Read
//!   Backward, Control, Sense Adapter State, Sense Command Byte, No-op and
//!   the two Modified No-ops, which set or reset this side's inhibit-
//!   compatibility latch; the adapter is in extended mode while either
//!   latch is set, in compatibility mode otherwise, as after power-up
//!   ([CTCA] pp. 5, 10, 12).
//! - A Read, Write or Control with no partner waiting is accepted and
//!   waits; the other side gets attention, reads the command byte with
//!   Sense Command Byte and issues its partner: a Write for a Read, a Read
//!   for a Write, Sense Command Byte for a Control ([CTCA] pp. 7-9). A
//!   command that does not fit gets busy and attention; the first stays
//!   ([CTCA] pp. 7, 13, Fig. 3).
//! - Data moves from the writer to the reader until either stops; the
//!   writer gives one byte more than the reader takes, so incorrect length
//!   is as [CTCA] p. 13 gives it: equal counts, the writer; the reader's
//!   count one less, the reader; others, both. Both sides end with channel
//!   end and device end.
//! - Control ends with channel end; device end follows when the other
//!   side's Sense Command Byte has read it ([CTCA] p. 8). With command
//!   chaining the channel waits for that device end before it chains: the
//!   Control waits and ends with channel end and device end together (the
//!   channel end of its initial status is not seen by the program). When
//!   the other side halts or is reset before, the device end comes with
//!   unit check in extended mode ([CTCA] p. 11). Write End-of-File
//!   (extended mode) is a No-op on its side and makes the other side's
//!   Read end with unit exception, without data ([CTCA] p. 10).
//! - Sense Adapter State: one byte ([CTCA] pp. 6, 9). HALT I/O or HALT
//!   DEVICE ends this side's command with channel end and device end, and
//!   the other side's with unit check, intervention required and
//!   interface disconnect; a system reset makes this side not ready to the
//!   other in extended mode until it issues a command ([CTCA] pp. 8, 11).
//!
//! Over a link two commands can cross, each side's sent before the other
//! side's came. If they do not fit, the side whose link yields
//! ([`Link::yields`]: of two Ferrites the one that connects) ends its
//! command with busy and attention, and the other side's stays, the
//! manual's first (D173). Over CTCE this side keeps its command: Hercules
//! yields its own (a black box), and two that yielded would end both. The
//! side that keeps its command forgets the other's, which the other side
//! yields: the manual's command that does not fit never becomes
//! outstanding to the first side (D174). Between two Ferrites the side that
//! listens decides the order, as the one adapter does: the connecting
//! side's command that would become outstanding asks it ([`Link::ask`]),
//! and the SIO ends on the answer, accepted or with busy and attention at
//! initial selection (D176); commands then cross only in the greeting of a
//! new connection, or with a Ferrite that does not answer.
//!
//! Model choices: the adapter of high-speed data mode is not modelled, nor
//! the IPL through the adapter, nor the console switches. An attention
//! that has become an interruption condition stays one: a Start I/O
//! before it is taken gets it first in compatibility mode too ([CTCA] p.
//! 13 has that for extended mode only). Test I/O does not answer
//! attention again after it is taken. The 3088, whose manual is not at
//! hand, is this adapter.

use std::sync::{Arc, Mutex, MutexGuard};

use ferrite_ccw::{DataTransfer, Device, unit};

/// Sense bit 1 ([CTCA] p. 6): intervention required, the other side not
/// ready.
pub const INTERVENTION_REQUIRED: u8 = 0x40;
/// Sense bit 7: interface disconnect, normally the other side's HALT I/O
/// or HALT DEVICE.
pub const INTERFACE_DISCONNECT: u8 = 0x01;

/// What one side tells the other.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Event {
    /// A Read, Read Backward, Write or Control waits for its partner: its
    /// command byte, and a read's count.
    Outstanding {
        /// The command byte, modifiers included.
        command: u8,
        /// The bytes a Read can take.
        count: Option<usize>,
    },
    /// A Write's data for the other side's Read; the Write has ended.
    Data(Vec<u8>),
    /// The other side's Sense Command Byte read this side's Control.
    ControlCleared,
    /// Write End-of-File.
    EndOfFile,
    /// The sending side's inhibit-compatibility latch.
    Extended(bool),
    /// HALT I/O or HALT DEVICE on the sending side (interface disconnect).
    Disconnect,
    /// A system or selective reset of the sending side.
    Reset,
    /// The sending side, not ready after a reset, issued a command.
    Ready,
    /// A Write waits for its partner and ships its data ahead, for a link
    /// whose wire carries a Write's data with the Write (CTCE, D77): its
    /// command byte and its data.
    Written {
        /// The command byte.
        command: u8,
        /// The Write's data, as far as the link takes it.
        data: Vec<u8>,
    },
    /// A Read took the data that the other side's waiting Write shipped
    /// ahead ([`Event::Written`]): its command byte and the bytes it could
    /// take. The Write ends.
    Taken {
        /// The command byte.
        command: u8,
        /// The bytes the Read could take.
        count: usize,
    },
    /// The connecting side's command that would become outstanding, asking
    /// the listening side, which decides the order as the one adapter does,
    /// whether it is accepted (D176): as [`Event::Outstanding`], with a
    /// number the answer repeats.
    Ask {
        /// The command byte.
        command: u8,
        /// A Read's count, `None` for other commands.
        count: Option<usize>,
        /// Repeated in the answer.
        seq: u8,
    },
    /// The listening side's answer to [`Event::Ask`]: accepted, or not, as
    /// its own command was there first and does not fit (D176).
    Answer {
        /// The asking frame's number.
        seq: u8,
        /// Whether the command is accepted.
        accepted: bool,
    },
}

/// The first frame of a connection between two Ferrite CPCs: the
/// protocol and its version. Version 2 asks and answers (D176).
pub const HELLO: &[u8] = b"FERRITE CTCA 2";
/// The first frame of a Ferrite whose connecting side does not ask, which
/// a side of version 2 still takes (D173's yield then decides).
pub const HELLO_1: &[u8] = b"FERRITE CTCA 1";

impl Event {
    /// The event as the payload of a frame between two Ferrite CPCs: a tag
    /// byte and its operands, numbers big-endian (D67).
    pub fn encode(&self) -> Vec<u8> {
        match self {
            Event::Outstanding { command, count } => {
                let mut v = vec![1, *command];
                let n = count.map_or(u32::MAX, |c| c.min(u32::MAX as usize - 1) as u32);
                v.extend_from_slice(&n.to_be_bytes());
                v
            }
            Event::Data(d) => {
                let mut v = vec![2];
                v.extend_from_slice(d);
                v
            }
            Event::ControlCleared => vec![3],
            Event::EndOfFile => vec![4],
            Event::Extended(on) => vec![5, u8::from(*on)],
            Event::Disconnect => vec![6],
            Event::Reset => vec![7],
            Event::Ready => vec![8],
            Event::Written { command, data } => {
                let mut v = vec![9, *command];
                v.extend_from_slice(data);
                v
            }
            Event::Taken { command, count } => {
                let mut v = vec![10, *command];
                let n = (*count).min(u32::MAX as usize) as u32;
                v.extend_from_slice(&n.to_be_bytes());
                v
            }
            Event::Ask {
                command,
                count,
                seq,
            } => {
                let mut v = vec![11, *command];
                let n = count.map_or(u32::MAX, |c| c.min(u32::MAX as usize - 1) as u32);
                v.extend_from_slice(&n.to_be_bytes());
                v.push(*seq);
                v
            }
            Event::Answer { seq, accepted } => vec![12, *seq, u8::from(*accepted)],
        }
    }

    /// The event of a frame's payload, `None` if it is not one.
    pub fn decode(b: &[u8]) -> Option<Event> {
        let (&tag, rest) = b.split_first()?;
        Some(match (tag, rest) {
            (1, [command, n @ ..]) if n.len() == 4 => {
                let n = u32::from_be_bytes([n[0], n[1], n[2], n[3]]);
                Event::Outstanding {
                    command: *command,
                    count: (n != u32::MAX).then_some(n as usize),
                }
            }
            (2, d) => Event::Data(d.to_vec()),
            (3, []) => Event::ControlCleared,
            (4, []) => Event::EndOfFile,
            (5, [on]) if *on <= 1 => Event::Extended(*on == 1),
            (6, []) => Event::Disconnect,
            (7, []) => Event::Reset,
            (8, []) => Event::Ready,
            (9, [command, d @ ..]) => Event::Written {
                command: *command,
                data: d.to_vec(),
            },
            (10, [command, n @ ..]) if n.len() == 4 => Event::Taken {
                command: *command,
                count: u32::from_be_bytes([n[0], n[1], n[2], n[3]]) as usize,
            },
            (11, [command, a, b, c, d, seq]) => {
                let n = u32::from_be_bytes([*a, *b, *c, *d]);
                Event::Ask {
                    command: *command,
                    count: (n != u32::MAX).then_some(n as usize),
                    seq: *seq,
                }
            }
            (12, [seq, accepted]) if *accepted <= 1 => Event::Answer {
                seq: *seq,
                accepted: *accepted == 1,
            },
            _ => return None,
        })
    }
}

/// The other side of an adapter.
pub trait Link: Send {
    /// Delivers `event` to the other side.
    fn send(&self, event: Event);

    /// The most bytes a waiting Write ships ahead ([`Event::Written`]),
    /// for a link whose wire carries a Write's data with the Write (CTCE,
    /// D77). `None`: a Write waits for the other side's count, as the
    /// manual's adapter does.
    fn ahead(&self) -> Option<usize> {
        None
    }

    /// The run ends: waits until `until` for what was sent to have gone
    /// out on the connection; the bytes not sent then.
    fn unsent(&self, _until: std::time::Instant) -> usize {
        0
    }

    /// Whether this side yields when its command and the other side's
    /// cross on the link and do not fit (D173): one side of a link must,
    /// or both wait. Not on CTCE, whose Hercules yields itself (the black
    /// box): a Ferrite that yielded too would end both.
    fn yields(&self) -> bool {
        false
    }

    /// Delivers `event`, this side's command that would become outstanding
    /// ([`Event::Outstanding`]), and, where the other side decides the
    /// order (D176: the connecting side of two Ferrites), waits for its
    /// answer: `Some(true)` accepted, `Some(false)` the other side's
    /// command was there first. `None`: the link does not ask, or no answer
    /// came in time; the command is accepted as before.
    fn ask(&self, event: Event) -> Option<bool> {
        self.send(event);
        None
    }

    /// Delivers this side's halt or reset, `event`. It ended a command of
    /// this side that waited (`own`), and one of the other side's
    /// (`theirs`).
    fn end(&self, event: Event, _own: bool, _theirs: bool) {
        self.send(event);
    }

    /// Whether this side answers the other side's asks (D176, the
    /// listening side of two Ferrites): its events are then sent while its
    /// state is locked, which the answer needs too, so that an answer
    /// never overtakes this side's own command that it answers by. Also of a
    /// link that puts its greeting between them ([`Receiver::greet`]). The
    /// link's [`Self::send`] must not wait.
    fn answers(&self) -> bool {
        false
    }
}

/// Signals the I/O system of a side that its device changed: an
/// interruption condition or the end of a wait.
pub type Signal = Arc<dyn Fn() + Send + Sync>;

/// A command of this side that waits for the other.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Waits {
    /// A Read or Read Backward, with its command byte.
    Read(u8),
    /// A Write, with its command byte.
    Write(u8),
    /// A Control with command chaining, with its command byte: the
    /// channel waits for its device end.
    Control(u8),
}

/// This side's Control ([CTCA] p. 8).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Control {
    #[default]
    None,
    /// Not yet read by the other side.
    Uncleared,
    /// Read by the other side: device end to present.
    Cleared,
    /// Ended by the other side's halt or reset before it was read: device
    /// end, with unit check in extended mode, to present ([CTCA] p. 11).
    Ended(u8),
}

/// The state of one side of an adapter.
#[derive(Debug, Default)]
pub struct Side {
    /// This side's command that waits, and a Read's count.
    waits: Option<Waits>,
    count: Option<usize>,
    control: Control,
    /// The command byte of this side's Control.
    control_command: u8,
    /// This side's inhibit-compatibility latch.
    latch: bool,
    sense: u8,
    /// This side was reset or halted in extended mode and is not ready to
    /// the other until it issues a command ([CTCA] p. 6 item 4, p. 11;
    /// D165).
    reset: bool,
    /// The command the other side has outstanding, and a read's count.
    other: Option<(u8, Option<usize>)>,
    /// The other side's data for this side's Read.
    data: Option<Vec<u8>>,
    /// The other side wrote end-of-file.
    end_of_file: bool,
    other_latch: bool,
    other_not_ready: bool,
    /// This side's waiting command was ended by the other side's halt or
    /// reset.
    disconnected: bool,
    attention: bool,
    /// The attention was presented to this side's channel, which keeps it
    /// at its I/O address as the adapter's (D161), and no command of this
    /// side has run since.
    attention_out: bool,
    /// An interface disconnect or a reset from the other side reset that
    /// attention ([CTCA] pp. 13, 14; D165).
    attention_reset: bool,
    /// Channel end and device end for this side's channel after its
    /// interface disconnect with no command, in compatibility mode
    /// ([CTCA] pp. 11, 12; D165).
    halt_status: bool,
    device_end: bool,
    /// This side's command waits and the channel has not yet been told:
    /// the other side's event that ends the wait may come between the
    /// command and the channel's question ([`Device::waiting`]).
    accepted: bool,
    /// The most bytes a waiting Write ships ahead: the link's
    /// ([`Link::ahead`]).
    ahead: Option<usize>,
    /// What this side's waiting Write shipped ahead, for a new connection.
    shipped: Option<Vec<u8>>,
    /// What the other side's waiting Write shipped ahead, for this side's
    /// Read.
    offered: Option<Vec<u8>>,
    /// The count of the other side's Read that took the data this side's
    /// waiting Write shipped ahead: the Write ends. Kept apart from
    /// `other`, which the other side's next command may set before the
    /// channel asks again.
    taken: Option<usize>,
    /// That Read and the Write crossed: the Read waited before the data
    /// came, which may not have arrived yet.
    met: bool,
    /// Over a link, a command of the other side that does not fit came
    /// while this side's waited, and this side yields: its command ends
    /// with busy and attention, the other side's stays (D173).
    crossed: bool,
    /// This side yields when commands cross on its link ([`Link::yields`]).
    yields: bool,
}

impl Side {
    fn extended(&self) -> bool {
        self.latch || self.other_latch
    }

    /// This side's HALT I/O or HALT DEVICE "terminates any operation in
    /// effect on either side of the adapter" ([CTCA] p. 11). The other
    /// side's command, which the interface disconnect ends there, is no
    /// longer outstanding to this side: no Sense Command Byte reports it,
    /// and this side's next command does not meet it; what it offered goes,
    /// and the end-of-file with it (p. 10). This side's Control not yet
    /// read, or read and its device end not yet taken, ends (no busy
    /// after, p. 10, Test I/O item 2). True if there was one (D174).
    fn terminate(&mut self) -> bool {
        self.other = None;
        self.offered = None;
        self.data = None;
        self.end_of_file = false;
        let control = matches!(self.control, Control::Uncleared | Control::Cleared);
        if control {
            self.control = Control::None;
        }
        control
    }

    /// The other side's command `command` came while this side's waits,
    /// over a link: the two crossed, each sent before it learned of the
    /// other's. Unless they fit (a Read and a Write), the manual's command
    /// that does not fit gets busy and attention and the first stays
    /// ([CTCA] pp. 7, 13): the side that yields takes the other's as the
    /// first (D173). Its command ends so, as Hercules' CTCE ends its own
    /// (the black box); a Control that has ended with channel end and is
    /// not yet read gets that status in the place of its device end. The
    /// other side's command stays, as this side's does on a side that does
    /// not yield.
    ///
    /// True when the other side's command is to be forgotten: it crossed
    /// this side's on a side that does not yield, so the other side yields
    /// it (Hercules' CTCE yields its own, the black box). The manual's
    /// command that does not fit never becomes outstanding to the first
    /// side ([CTCA] pp. 7, 13), so it is not this side's `other`: no Sense
    /// Command Byte reports it, and this side's next command does not meet
    /// it (D174).
    fn cross(&mut self, command: u8) -> bool {
        // A command whose ending has come already, and the channel not yet
        // asked: not crossed (the other side's next command after it).
        if self.ended() {
            return false;
        }
        let fits = match self.waits {
            Some(Waits::Read(_)) => command & 3 == 1,
            Some(Waits::Write(_)) => is_read(command),
            Some(Waits::Control(_)) => false,
            None if self.control == Control::Uncleared => {
                if self.yields {
                    self.control = Control::Ended(unit::BUSY | unit::ATTENTION);
                }
                return !self.yields;
            }
            None => return false,
        };
        if fits {
            return false;
        }
        if self.yields {
            self.crossed = true;
        }
        !self.yields
    }

    /// This side's waiting command has had its ending already, and the
    /// channel has not yet asked: its data, the other side's taking or
    /// matching command, its Control read, or the other side's halt.
    fn ended(&self) -> bool {
        self.disconnected
            || match self.waits {
                Some(Waits::Read(_)) => self.data.is_some() || self.end_of_file,
                Some(Waits::Write(_)) => {
                    self.taken.is_some() || matches!(self.other, Some((c, Some(_))) if is_read(c))
                }
                Some(Waits::Control(_)) => self.control == Control::Cleared,
                None => false,
            }
    }

    /// The waiting command has ended ([`Self::ended`]) in a way that the
    /// other side knows of: it is not to be told of it again. Not a Write
    /// that a Read has met and whose data may not have arrived.
    fn over(&self) -> bool {
        let write = matches!(self.waits, Some(Waits::Write(_)));
        self.ended() && (!write || self.disconnected || (self.taken.is_some() && !self.met))
    }

    /// The waiting command moved its data, and the channel has not yet asked:
    /// it has ended on both sides, and a halt or reset of the other side that
    /// comes after ends it no more.
    fn done(&self) -> bool {
        match self.waits {
            Some(Waits::Read(_)) => self.data.is_some(),
            Some(Waits::Write(_)) => self.taken.is_some() && !self.met,
            _ => false,
        }
    }

    /// This side has no command outstanding, to which the other side's
    /// command gives attention ([CTCA] pp. 5, 11): none waits, or the one
    /// that waits has had its ending, which on the one adapter comes with
    /// the other side's matching command (D174), and no Control is unread.
    fn idle(&self) -> bool {
        match self.waits {
            Some(_) => self.ended(),
            None => self.control != Control::Uncleared,
        }
    }

    /// Takes an event of the other side. False for a command of the other
    /// side that this side does not keep: it crossed this side's, which
    /// stays (D174), the answer to an [`Event::Ask`] (D176).
    fn receive(&mut self, event: Event) -> bool {
        match event {
            Event::Outstanding { command, count } | Event::Ask { command, count, .. } => {
                // Attention, unless this side has a command outstanding
                // ([CTCA] pp. 5, 11).
                let idle = self.idle();
                if self.cross(command) {
                    return false;
                }
                self.attention |= idle;
                // The Read takes what this side's waiting Write shipped
                // ahead: the Write has ended. Kept apart from `other`, as
                // the next Read may come before the channel asks again.
                if matches!(self.waits, Some(Waits::Write(_)))
                    && self.shipped.is_some()
                    && !self.ended()
                    && let Some(count) = count
                {
                    self.taken = Some(count);
                    self.met = true;
                    return true;
                }
                self.other = Some((command, count));
            }
            // For the link that asked; nothing for the side.
            Event::Answer { .. } => {}
            Event::Written { command, data } => {
                let idle = self.idle();
                if self.cross(command) {
                    return false;
                }
                // The Write and this side's waiting Read crossed: the Read
                // has its data, and its frame has ended the Write. The next
                // Write may come before the channel asks again.
                if matches!(self.waits, Some(Waits::Read(_))) && !self.ended() {
                    self.data = Some(data);
                    self.other = None;
                    return true;
                }
                self.attention |= idle;
                self.other = Some((command, None));
                self.offered = Some(data);
            }
            // Only for a Write that waits: over CTCE it shipped its data.
            Event::Taken { count, .. } => {
                if matches!(self.waits, Some(Waits::Write(_))) {
                    self.taken = Some(count);
                    self.met = false;
                }
            }
            // Only for a Read that waits: one halted since (over a
            // network, data may cross the halt) takes none.
            Event::Data(d) => {
                if matches!(self.waits, Some(Waits::Read(_))) {
                    self.data = Some(d);
                }
                self.other = None;
            }
            Event::ControlCleared => {
                if self.control == Control::Uncleared {
                    self.control = Control::Cleared;
                }
            }
            Event::EndOfFile => self.end_of_file = true,
            Event::Extended(on) => self.other_latch = on,
            Event::Disconnect | Event::Reset => {
                let reset = event == Event::Reset;
                if self.waits.is_some() {
                    self.disconnected = !self.done();
                } else if self.control == Control::Uncleared {
                    let check = if self.extended() { unit::UNIT_CHECK } else { 0 };
                    self.control = Control::Ended(unit::DEVICE_END | check);
                }
                self.other = None;
                self.offered = None;
                // A pending or stacked attention is reset, also one this
                // side's channel keeps as the adapter's ([CTCA] pp. 13,
                // 14; D165).
                self.attention = false;
                self.attention_reset = self.attention_out;
                self.end_of_file = false;
                self.sense = INTERVENTION_REQUIRED | if reset { 0 } else { INTERFACE_DISCONNECT };
                if reset {
                    self.other_latch = false;
                    // Not ready while this side's latch keeps the adapter
                    // in extended mode ([CTCA] p. 11).
                    self.other_not_ready = self.latch;
                } else {
                    // The halting side is not ready to this one in
                    // extended mode until its next command ([CTCA] p. 6
                    // item 4, p. 11; D165).
                    self.other_not_ready = self.extended();
                }
            }
            Event::Ready => {
                if self.other_not_ready {
                    self.other_not_ready = false;
                    self.device_end = true;
                }
                self.sense &= !INTERVENTION_REQUIRED;
            }
        }
        true
    }
}

/// One side of an adapter: the device its channel sees.
pub struct Ctca {
    side: Arc<Mutex<Side>>,
    link: Box<dyn Link>,
}

impl std::fmt::Debug for Ctca {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Ctca").field("side", &self.side).finish()
    }
}

/// The receiving end of a side: its state and the signal of its I/O
/// system, for a link to deliver the other side's events to.
#[derive(Clone)]
pub struct Receiver {
    side: Arc<Mutex<Side>>,
    signal: Signal,
}

impl Receiver {
    /// Delivers an event of the other side and signals this side.
    pub fn receive(&self, event: Event) {
        self.receive_then(event, || ());
    }

    /// [`Self::receive`], and calls `then` while this side's state is still
    /// locked: of a link that [`Link::answers`], each event of a command is
    /// sent before the event came, or after `then`.
    pub fn receive_then(&self, event: Event, then: impl FnOnce()) {
        let mut side = self.side.lock().unwrap();
        side.receive(event);
        then();
        drop(side);
        (self.signal)();
    }

    /// Answers the connecting side's command that asks (D176), as the
    /// side that decides the order: true if it is accepted, and so
    /// outstanding to this side; false if this side's own command was
    /// there first and does not fit, the manual's second command, which
    /// the adapter does not accept ([CTCA] pp. 7, 13).
    pub fn answer(&self, command: u8, count: Option<usize>) -> bool {
        let accepted = self
            .side
            .lock()
            .unwrap()
            .receive(Event::Outstanding { command, count });
        (self.signal)();
        accepted
    }

    /// What a new other side must learn of this one when a connection is
    /// made: this side's latch and the command it has outstanding.
    pub fn greeting(&self) -> Vec<Event> {
        self.greet(|greeting| greeting)
    }

    /// Gives `take` the [`Self::greeting`] while this side's state is
    /// locked: of a link that [`Link::answers`], each event of a command is
    /// either sent before, and the greeting has what came of it, or after.
    pub fn greet<T>(&self, take: impl FnOnce(Vec<Event>) -> T) -> T {
        let s = self.side.lock().unwrap();
        let mut v = vec![Event::Extended(s.latch)];
        match s.waits {
            _ if s.over() => {}
            Some(Waits::Write(command)) => v.push(match &s.shipped {
                Some(data) => Event::Written {
                    command,
                    data: data.clone(),
                },
                None => Event::Outstanding {
                    command,
                    count: None,
                },
            }),
            Some(Waits::Read(command)) => v.push(Event::Outstanding {
                command,
                count: s.count,
            }),
            Some(Waits::Control(command)) => v.push(Event::Outstanding {
                command,
                count: None,
            }),
            None if s.control == Control::Uncleared => v.push(Event::Outstanding {
                command: s.control_command,
                count: None,
            }),
            None => {}
        }
        take(v)
    }
}

/// A link to a side in the same Ferrite.
struct Local(Receiver);

impl Link for Local {
    fn send(&self, event: Event) {
        self.0.receive(event);
    }
}

impl Ctca {
    /// A side whose other side is reached through `link`, with the state
    /// [`Self::side`] made.
    pub fn new(link: Box<dyn Link>, side: Arc<Mutex<Side>>) -> Self {
        {
            let mut s = side.lock().unwrap();
            s.ahead = link.ahead();
            s.yields = link.yields();
        }
        Self { side, link }
    }

    /// A side's state and receiving end for its signal: what the other
    /// side's link delivers to.
    pub fn side(signal: Signal) -> (Arc<Mutex<Side>>, Receiver) {
        let side = Arc::new(Mutex::new(Side::default()));
        (Arc::clone(&side), Receiver { side, signal })
    }

    fn state(&self) -> MutexGuard<'_, Side> {
        self.side.lock().unwrap()
    }

    /// This side's halt or reset, `event`: `change` makes it of the state.
    fn end(&self, event: Event, change: impl FnOnce(&mut Side)) {
        let mut s = self.state();
        let own = s.waits.is_some() || s.control == Control::Uncleared;
        let theirs = s.other.is_some() || (s.taken.is_some() && s.met);
        change(&mut s);
        // Its place is among the events of the commands.
        if !self.link.answers() {
            drop(s);
        }
        self.link.end(event, own, theirs);
    }
}

/// An adapter between two channels of the same Ferrite: its sides, the
/// first signalling with `x`, the second with `y`.
pub fn pair(x: Signal, y: Signal) -> (Ctca, Ctca) {
    let (sx, rx) = Ctca::side(x);
    let (sy, ry) = Ctca::side(y);
    (
        Ctca::new(Box::new(Local(ry)), sx),
        Ctca::new(Box::new(Local(rx)), sy),
    )
}

/// The commands ([CTCA] Fig. 1, p. 6).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Command {
    Write,
    WriteEndOfFile,
    Read,
    NoOp,
    /// A Modified No-op: `true` disables compatibility (X'C3').
    Modified(bool),
    Control,
    SenseAdapterState,
    SenseCommandByte,
    Invalid,
}

fn decode(code: u8, extended: bool) -> Command {
    match code {
        c if c & 3 == 1 && c & 0x80 != 0 && extended => Command::WriteEndOfFile,
        c if c & 3 == 1 => Command::Write,
        c if c & 3 == 2 || c & 0x0F == 0x0C => Command::Read,
        c if c & 7 == 3 && c & 0x40 != 0 => Command::Modified(c & 0x80 != 0),
        c if c & 7 == 3 => Command::NoOp,
        c if c & 7 == 7 => Command::Control,
        c if c & 0x1F == 0x04 && extended => Command::SenseAdapterState,
        c if c & 0x0F == 0x04 => Command::SenseCommandByte,
        _ => Command::Invalid,
    }
}

const END: u8 = unit::CHANNEL_END | unit::DEVICE_END;
const MISMATCH: u8 = unit::BUSY | unit::ATTENTION;

impl Device for Ctca {
    /// What this side sent goes to the other before the run ends.
    fn drain(&mut self, until: std::time::Instant) -> usize {
        self.link.unsent(until)
    }

    fn execute(&mut self, code: u8, data: &mut dyn DataTransfer) -> u8 {
        let mut events = Vec::new();
        let status = {
            let mut s = self.state();
            let extended = s.extended();
            let command = decode(code, extended);
            // A command of this side, reset before, makes it ready again
            // ([CTCA] pp. 8, 11).
            if s.reset && command != Command::SenseAdapterState {
                s.reset = false;
                events.push(Event::Ready);
            }
            // The program has had its attention.
            s.attention_out = false;
            s.attention_reset = false;
            // The sense byte is reset by all commands but No-op, Write
            // End-of-File and Sense Adapter State ([CTCA] p. 6), and Write
            // End-of-File is lost to any command but Read ([CTCA] p. 10).
            if !matches!(
                command,
                Command::NoOp | Command::WriteEndOfFile | Command::SenseAdapterState
            ) && s.waits.is_none()
            {
                s.sense = 0;
            }
            if command != Command::Read {
                s.end_of_file = false;
            }
            // An attention not yet presented is dropped by a command that
            // proceeds ([CTCA] p. 13, compatibility mode; in extended mode
            // an attention already presented comes first). Not by a waiting
            // command taken up again: the other side's command that came
            // after its ending gives attention (D174).
            if s.waits.is_none()
                && matches!(
                    command,
                    Command::Read | Command::Write | Command::Control | Command::SenseCommandByte
                )
            {
                s.attention = false;
            }
            let status = execute(&mut s, command, code, data, &mut events);
            s.accepted = status == 0 && s.waits.is_some();
            if self.link.answers() {
                for e in events.drain(..) {
                    self.link.send(e);
                }
            }
            status
        };
        // The command that becomes outstanding: where the other side
        // decides the order (D176), it is accepted on its answer.
        let mut asked = None;
        for e in events {
            match e {
                Event::Outstanding { command, .. } if command == code && asked.is_none() => {
                    asked = Some(self.link.ask(e));
                }
                e => self.link.send(e),
            }
        }
        if asked == Some(Some(false)) {
            // Not accepted: the other side's command was there first. The
            // manual's answer to the second command at initial selection:
            // busy and attention, the command not taken ([CTCA] p. 7; p.
            // 8, Control item 3; p. 13). The other side's command, which
            // came before the answer, stays this side's to sense.
            let mut s = self.state();
            // A Control (B'xxxxx111', [CTCA] Fig. 1) is not taken, nor the
            // ending a crossing gave it while it asked.
            if code & 7 == 7 {
                s.control = Control::None;
            }
            s.waits = None;
            s.count = None;
            s.shipped = None;
            s.crossed = false;
            s.accepted = false;
            return MISMATCH;
        }
        status
    }

    /// Right after the command: it waits, also if what it waits for has
    /// come meanwhile (its signal makes the channel ask again). Then:
    /// whether it still waits.
    fn waiting(&mut self) -> bool {
        let mut s = self.state();
        if std::mem::take(&mut s.accepted) {
            return true;
        }
        if s.crossed {
            return false;
        }
        match s.waits {
            Some(Waits::Read(_)) => s.data.is_none() && !s.end_of_file && !s.disconnected,
            Some(Waits::Write(_)) => {
                !matches!(s.other, Some((_, Some(_)))) && s.taken.is_none() && !s.disconnected
            }
            Some(Waits::Control(_)) => s.control != Control::Cleared && !s.disconnected,
            None => false,
        }
    }

    /// The adapter holds its attention itself, as a status bit apart from
    /// the interruption condition ([CTCA] pp. 5, 13, 14): HALT I/O and
    /// HALT DEVICE select it (D161).
    fn holds_status(&mut self) -> bool {
        true
    }

    /// HALT I/O or HALT DEVICE: this side's command ends with channel end
    /// and device end, the other side's with unit check ([CTCA] p. 11).
    fn halt(&mut self) -> u8 {
        self.end(Event::Disconnect, |s| {
            s.waits = None;
            s.shipped = None;
            s.taken = None;
            s.disconnected = false;
            s.accepted = false;
            s.terminate();
            // Not ready to the other side in extended mode (D165).
            s.reset = s.extended();
        });
        END
    }

    /// HALT I/O or HALT DEVICE with no command of this side: the
    /// interface disconnect ([CTCA] p. 11; D165). This side's attention
    /// is reset (its I/O address drops the one it keeps), in extended
    /// mode this side is not ready to the other until its next command
    /// but Sense Adapter State (p. 6 item 4), in compatibility mode the
    /// halting channel gets channel end and device end (p. 12); the other
    /// side's attention is reset and its sense shows the disconnect. This
    /// side's Control not yet read ends: its channel end, the initial
    /// status of a control immediate command, was accepted, so the halting
    /// channel gets channel end and device end in extended mode too (p.
    /// 13: "only if initial status was accepted before the adapter was
    /// halted"; "the normal initial status for that command is sent";
    /// D174).
    fn halted(&mut self) {
        self.end(Event::Disconnect, |s| {
            s.attention = false;
            // The attention presented, which this side's I/O address
            // keeps, is no longer held ([`Device::still_holds`]).
            s.attention_reset = s.attention_out;
            let control = s.terminate();
            let extended = s.extended();
            s.reset = extended;
            s.halt_status = !extended || control;
        });
    }

    /// Status this side presented and its I/O address keeps: an
    /// attention reset by the other side's interface disconnect or reset
    /// is no longer held (D165).
    fn still_holds(&mut self, status: u8) -> bool {
        let mut s = self.state();
        if status & unit::ATTENTION != 0 && s.attention_reset {
            s.attention_reset = false;
            s.attention_out = false;
            return false;
        }
        true
    }

    /// Device end when this side's Control has been read, or the other
    /// side became ready; attention when the other side has a command
    /// outstanding ([CTCA] pp. 8, 10, 11).
    fn status(&mut self) -> Option<u8> {
        let mut s = self.state();
        // A chained Control's device end ends it, not an interruption.
        let chained = matches!(s.waits, Some(Waits::Control(_)));
        if s.control == Control::Cleared && !chained {
            s.control = Control::None;
            return Some(unit::DEVICE_END);
        }
        if let Control::Ended(status) = s.control {
            s.control = Control::None;
            return Some(status);
        }
        if s.halt_status {
            s.halt_status = false;
            return Some(END);
        }
        if s.device_end {
            s.device_end = false;
            return Some(unit::DEVICE_END);
        }
        // An attention that came after this side's command had its ending
        // follows that ending: it is presented once no command waits
        // (D174).
        if s.attention && s.waits.is_none() {
            s.attention = false;
            s.attention_out = true;
            s.attention_reset = false;
            return Some(unit::ATTENTION);
        }
        None
    }

    /// A system or selective reset: this side's state and latch are reset,
    /// and the other side's command ends, as at an interface disconnect;
    /// this side is not ready to the other while the other's latch keeps
    /// extended mode ([CTCA] p. 11).
    fn reset(&mut self) {
        self.end(Event::Reset, |s| {
            let still_extended = s.other_latch;
            // What the link is stays: how much a Write ships ahead, and
            // whether this side yields when commands cross (D173).
            *s = Side {
                other_latch: s.other_latch,
                other_not_ready: s.other_not_ready,
                ahead: s.ahead,
                yields: s.yields,
                ..Side::default()
            };
            s.reset = still_extended;
        });
    }
}

/// A command of a side, its state locked; the events for the other side
/// are added to `events`.
fn execute(
    s: &mut Side,
    command: Command,
    code: u8,
    data: &mut dyn DataTransfer,
    events: &mut Vec<Event>,
) -> u8 {
    let extended = s.extended();
    // A command that waited, ended by the other side's halt or reset:
    // channel end and device end, with unit check in extended mode
    // ([CTCA] p. 11).
    if s.disconnected && s.waits.is_some() {
        if matches!(s.waits, Some(Waits::Control(_))) {
            s.control = Control::None;
        }
        s.waits = None;
        s.shipped = None;
        s.taken = None;
        s.disconnected = false;
        return if extended {
            END | unit::UNIT_CHECK
        } else {
            END
        };
    }
    // Crossed by the other side's command that does not fit (D173): busy
    // and attention, the other side's command stays. A Write's data were
    // shipped ahead (CTCE): they count as sent, as on Hercules.
    if s.crossed && s.waits.is_some() {
        s.crossed = false;
        if let Some(Waits::Write(_)) = s.waits {
            let mut buf = vec![0u8; data.count().unwrap_or(0)];
            data.fetch(&mut buf);
        }
        if matches!(s.waits, Some(Waits::Control(_))) {
            s.control = Control::None;
        }
        s.waits = None;
        s.shipped = None;
        s.taken = None;
        return MISMATCH;
    }
    s.crossed = false;
    // The other side not ready: unit check, but for Sense Adapter State
    // ([CTCA] p. 8). Not for a command that ended before the other side was
    // halted or reset.
    if extended && s.other_not_ready && s.waits.is_none() && command != Command::SenseAdapterState {
        s.sense |= INTERVENTION_REQUIRED;
        return unit::UNIT_CHECK;
    }
    match command {
        Command::Read => {
            if let Some(Waits::Read(_)) = s.waits {
                // Taken up again: data or end-of-file. Data shipped ahead
                // that crossed the Read on the wire it takes without a
                // word: its own frame ended the other side's Write (CTCE:
                // a Read sends one frame).
                if let Some(d) = s.data.take() {
                    s.waits = None;
                    data.store(&d);
                    return END;
                }
                if s.end_of_file {
                    s.end_of_file = false;
                    s.waits = None;
                    return END | unit::UNIT_EXCEPTION;
                }
                return 0;
            }
            // End-of-file before the Read: unit exception alone.
            if s.end_of_file {
                s.end_of_file = false;
                return unit::UNIT_EXCEPTION;
            }
            if s.other.is_some() && !is_write(s.other) {
                return MISMATCH;
            }
            // The other side's Write waits and shipped its data ahead
            // (CTCE): the Read takes them at once.
            if s.offered.is_some() {
                return take_offered(s, code, data, events);
            }
            s.waits = Some(Waits::Read(code));
            s.count = Some(data.count().unwrap_or(usize::from(u16::MAX)));
            events.push(Event::Outstanding {
                command: code,
                count: s.count,
            });
            0
        }
        Command::Write => {
            // The other side's Read took the data shipped ahead: they are
            // fetched for its count, one byte more ([CTCA] pp. 10, 13).
            if let Some(count) = s.taken.take() {
                let mut buf = vec![0u8; count + 1];
                data.fetch(&mut buf);
                s.waits = None;
                s.shipped = None;
                return END;
            }
            match s.other {
                Some((c, Some(count))) if is_read(c) => {
                    // One byte more than the reader takes, if there is one
                    // ([CTCA] pp. 10, 13). Data shipped ahead has gone
                    // already; it is fetched for the count.
                    let mut buf = vec![0u8; count + 1];
                    let n = data.fetch(&mut buf);
                    buf.truncate(n);
                    s.waits = None;
                    s.other = None;
                    if s.shipped.take().is_none() {
                        events.push(Event::Data(buf));
                    }
                    END
                }
                None if s.waits.is_none() => {
                    s.waits = Some(Waits::Write(code));
                    match s.ahead {
                        // Shipped ahead: looked at, fetched when the Write
                        // ends.
                        Some(most) => {
                            let mut buf = vec![0u8; data.count().unwrap_or(most).min(most)];
                            let n = data.peek(&mut buf);
                            buf.truncate(n);
                            s.shipped = Some(buf.clone());
                            events.push(Event::Written {
                                command: code,
                                data: buf,
                            });
                        }
                        None => events.push(Event::Outstanding {
                            command: code,
                            count: None,
                        }),
                    }
                    0
                }
                // Taken up again before the other side's Read came.
                None => 0,
                _ => MISMATCH,
            }
        }
        Command::Control => {
            // Taken up again with command chaining: read by the other side.
            if let Some(Waits::Control(_)) = s.waits {
                if s.control != Control::Cleared {
                    return 0;
                }
                s.waits = None;
                s.control = Control::None;
                return END;
            }
            if let Some(status) = busy(s) {
                return status;
            }
            if s.other.is_some() {
                return MISMATCH;
            }
            s.control = Control::Uncleared;
            s.control_command = code;
            events.push(Event::Outstanding {
                command: code,
                count: None,
            });
            if data.command_chained() {
                s.waits = Some(Waits::Control(code));
                return 0;
            }
            unit::CHANNEL_END
        }
        Command::SenseCommandByte | Command::SenseAdapterState => {
            if let Some(status) = busy(s) {
                return status;
            }
            if command == Command::SenseAdapterState {
                data.store(&[s.sense]);
                return END;
            }
            let byte = s.other.map_or(0, |(c, _)| c);
            data.store(&[byte]);
            // A Control read is cleared ([CTCA] p. 8).
            if byte & 7 == 7 {
                s.other = None;
                events.push(Event::ControlCleared);
            }
            END
        }
        Command::WriteEndOfFile => {
            // As a No-op on this side ([CTCA] p. 10): its count is taken
            // without effect, so that no incorrect length follows. A Read
            // of the other side that waits ends with it: no longer
            // outstanding.
            let mut buf = vec![0u8; data.count().unwrap_or(0)];
            data.fetch_up_to(&mut buf);
            if matches!(s.other, Some((c, _)) if is_read(c)) {
                s.other = None;
            }
            events.push(Event::EndOfFile);
            END
        }
        Command::NoOp => END,
        Command::Modified(disable) => {
            s.latch = disable;
            events.push(Event::Extended(disable));
            END
        }
        Command::Invalid => unit::UNIT_CHECK,
    }
}

/// A Read takes the data the other side's Write shipped ahead (CTCE):
/// the channel stores what the Read can take, with incorrect length if
/// there is more or less, as from a Write ([CTCA] p. 13). The other side
/// learns its count ([`Event::Taken`]), which ends its Write.
fn take_offered(
    s: &mut Side,
    code: u8,
    data: &mut dyn DataTransfer,
    events: &mut Vec<Event>,
) -> u8 {
    let d = s.offered.take().unwrap_or_default();
    let count = data.count().unwrap_or(usize::from(u16::MAX));
    s.other = None;
    data.store(&d);
    events.push(Event::Taken {
        command: code,
        count,
    });
    END
}

/// Busy while this side's Control is not read, busy and device end once
/// it is read and its device end not taken, which clears it; or the device
/// end of a Control ended by the other side, likewise ([CTCA] pp. 8, 9).
fn busy(s: &mut Side) -> Option<u8> {
    match s.control {
        Control::Uncleared => Some(unit::BUSY),
        Control::Cleared => {
            s.control = Control::None;
            Some(unit::BUSY | unit::DEVICE_END)
        }
        Control::Ended(status) => {
            s.control = Control::None;
            Some(unit::BUSY | status)
        }
        Control::None => None,
    }
}

fn is_read(code: u8) -> bool {
    code & 3 == 2 || code & 0x0F == 0x0C
}

fn is_write(other: Option<(u8, Option<usize>)>) -> bool {
    matches!(other, Some((c, _)) if c & 3 == 1)
}

#[cfg(test)]
mod tests {
    use super::*;
    use ferrite_ccw::{Ccw, Start, Waiting, channel, halt, resume, start};
    use ferrite_mem::MainStorage;
    use std::sync::atomic::{AtomicUsize, Ordering};

    const SLI: u8 = Ccw::SLI;

    /// One side's program: its storage and the program that waits.
    struct Run {
        mem: MainStorage,
        waiting: Option<Waiting>,
    }

    impl Run {
        fn new() -> Self {
            Self {
                mem: MainStorage::new(64 * 1024),
                waiting: None,
            }
        }

        /// Starts one CCW at X'100' with `data` at X'2000'.
        fn start(
            &mut self,
            d: &mut Ctca,
            command: u8,
            flags: u8,
            count: u16,
            data: &[u8],
        ) -> Start {
            let [c0, c1] = count.to_be_bytes();
            self.mem
                .write(0x100, &[command, 0, 0x20, 0, flags, 0, c0, c1])
                .unwrap();
            self.mem.write(0x2000, data).unwrap();
            self.settle(start(&self.mem, 0x100, d))
        }

        fn settle(&mut self, s: Start) -> Start {
            match s {
                Start::Waiting(w) => {
                    self.waiting = Some(w);
                    Start::Immediate {
                        unit: 0,
                        channel: 0,
                        deferred: None,
                    }
                }
                other => other,
            }
        }

        /// The program goes on if its device no longer waits.
        fn resume(&mut self, d: &mut Ctca) -> Option<(u8, u8)> {
            if d.waiting() {
                return None;
            }
            let w = self.waiting.take().expect("a program that waits");
            match resume(&self.mem, w, d) {
                Start::Completed(c) => Some((c.unit, c.channel)),
                other => panic!("{other:?}"),
            }
        }

        fn bytes(&self, n: usize) -> Vec<u8> {
            let mut b = vec![0; n];
            self.mem.read(0x2000, &mut b).unwrap();
            b
        }
    }

    fn counted() -> (Signal, Arc<AtomicUsize>) {
        let n = Arc::new(AtomicUsize::new(0));
        let m = Arc::clone(&n);
        (
            Arc::new(move || {
                m.fetch_add(1, Ordering::Relaxed);
            }),
            n,
        )
    }

    fn adapter() -> (Ctca, Ctca) {
        pair(counted().0, counted().0)
    }

    fn completed(s: Start) -> (u8, u8) {
        match s {
            Start::Completed(c) => (c.unit, c.channel),
            Start::Immediate { unit, .. } => (unit, 0),
            Start::Rejected { unit, channel } => (unit, channel),
            other => panic!("{other:?}"),
        }
    }

    fn waits(s: &Start) -> bool {
        matches!(s, Start::Immediate { unit: 0, .. })
    }

    #[test]
    fn events_on_the_wire() {
        for e in [
            Event::Outstanding {
                command: 0x02,
                count: Some(80),
            },
            Event::Outstanding {
                command: 0x01,
                count: None,
            },
            Event::Data(b"DATA".to_vec()),
            Event::Data(Vec::new()),
            Event::ControlCleared,
            Event::EndOfFile,
            Event::Extended(true),
            Event::Extended(false),
            Event::Disconnect,
            Event::Reset,
            Event::Ready,
            Event::Written {
                command: 0x01,
                data: b"DATA".to_vec(),
            },
            Event::Taken {
                command: 0x02,
                count: 0x0102_0304,
            },
        ] {
            assert_eq!(Event::decode(&e.encode()), Some(e.clone()), "{e:?}");
        }
        for bad in [
            &[][..],
            &[0],
            &[1, 2, 3],
            &[3, 0],
            &[5, 2],
            &[9],
            &[10, 2, 0, 0],
        ] {
            assert_eq!(Event::decode(bad), None, "{bad:?}");
        }
    }

    /// A read that waits for the other side's write, its data above 16
    /// MiB through two 31-bit IDAWs: the IDAW format is part of the
    /// program, kept across the wait (D137; GA22-7000-10, pp. 13-45,
    /// 13-46). With 24-bit IDAWs the first IDAW is a program check.
    #[test]
    fn a_waiting_read_through_31_bit_idaws() {
        use ferrite_ccw::{Idaws, start_with};
        let (mut x, mut y) = adapter();
        let mut rx = Run::new();
        let ry = MainStorage::new(32 << 20);
        // Read 5 bytes, IDA and SLI, the IDAW list at X'2000': 2 bytes at
        // the end of the 2K block at X'1000000', 3 at the next one.
        let ccw = [0x02, 0, 0x20, 0, Ccw::IDA | SLI, 0, 0, 5];
        ry.write(0x100, &ccw).unwrap();
        ry.write(0x2000, &0x0100_07FEu32.to_be_bytes()).unwrap();
        ry.write(0x2004, &0x0100_0800u32.to_be_bytes()).unwrap();
        assert_eq!(
            completed(start_with(&ry, 0x100, &mut y, Idaws::Bits24)),
            (0, channel::PROGRAM_CHECK)
        );
        let Start::Waiting(w) = start_with(&ry, 0x100, &mut y, Idaws::Bits31) else {
            panic!("the read waits");
        };
        assert_eq!(x.status(), Some(unit::ATTENTION));
        rx.start(&mut x, 0x14, 0, 1, &[]);
        assert_eq!(
            completed(rx.start(&mut x, 0x01, SLI, 5, b"HELLO")).0,
            unit::CHANNEL_END | unit::DEVICE_END
        );
        assert!(!y.waiting());
        match resume(&ry, w, &mut y) {
            Start::Completed(c) => {
                assert_eq!(
                    (c.unit, c.channel),
                    (unit::CHANNEL_END | unit::DEVICE_END, 0)
                );
            }
            other => panic!("{other:?}"),
        }
        let mut got = [0u8; 5];
        ry.read(0x0100_07FE, &mut got[..2]).unwrap();
        ry.read(0x0100_0800, &mut got[2..]).unwrap();
        assert_eq!(&got, b"HELLO");
    }

    #[test]
    fn a_read_meets_a_write() {
        let (mut x, mut y) = adapter();
        let (mut rx, mut ry) = (Run::new(), Run::new());
        // Y reads first: accepted, it waits; X gets attention and the
        // command byte (pp. 7-9).
        assert!(waits(&ry.start(&mut y, 0x02, 0, 5, &[])));
        assert_eq!(x.status(), Some(unit::ATTENTION));
        assert_eq!(x.status(), None);
        rx.start(&mut x, 0x14, 0, 1, &[]);
        assert_eq!(rx.bytes(1), [0x02]);
        // X writes as many: both end; the writer has incorrect length
        // (p. 13).
        assert_eq!(
            completed(rx.start(&mut x, 0x01, 0, 5, b"HELLO")),
            (
                unit::CHANNEL_END | unit::DEVICE_END,
                channel::INCORRECT_LENGTH
            )
        );
        assert_eq!(
            ry.resume(&mut y),
            Some((unit::CHANNEL_END | unit::DEVICE_END, 0))
        );
        assert_eq!(ry.bytes(5), b"HELLO");
        // Nothing outstanding now.
        rx.start(&mut x, 0x14, 0, 1, &[0xFF]);
        assert_eq!(rx.bytes(1), [0]);
    }

    /// Incorrect length by the counts of reader and writer ([CTCA] p. 13),
    /// the write first.
    #[test]
    fn incorrect_length_by_the_counts() {
        const IL: u8 = channel::INCORRECT_LENGTH;
        for (read, write, reader, writer, moved) in [
            (5u16, 5u16, 0, IL, 5usize),
            (8, 5, IL, IL, 5),
            (3, 5, IL, IL, 3),
            (4, 5, IL, 0, 4),
        ] {
            let (mut x, mut y) = adapter();
            let (mut rx, mut ry) = (Run::new(), Run::new());
            assert!(waits(&rx.start(&mut x, 0x01, 0, write, b"ABCDE")));
            assert_eq!(y.status(), Some(unit::ATTENTION));
            // The Read finds the Write waiting: it waits for the data.
            assert!(waits(&ry.start(&mut y, 0x02, 0, read, &[])));
            assert_eq!(
                rx.resume(&mut x),
                Some((unit::CHANNEL_END | unit::DEVICE_END, writer)),
                "{read} {write}"
            );
            assert_eq!(
                ry.resume(&mut y),
                Some((unit::CHANNEL_END | unit::DEVICE_END, reader)),
                "{read} {write}"
            );
            assert_eq!(ry.bytes(moved), &b"ABCDE"[..moved], "{read} {write}");
            // The Write is no longer outstanding for Y.
            ry.start(&mut y, 0x14, 0, 1, &[0xFF]);
            assert_eq!(ry.bytes(1), [0], "{read} {write}");
        }
    }

    #[test]
    fn control_and_mismatch() {
        let (mut x, mut y) = adapter();
        let (mut rx, mut ry) = (Run::new(), Run::new());
        // Control: channel end; Y gets attention, reads the command byte,
        // and X gets device end (p. 8).
        assert_eq!(
            completed(rx.start(&mut x, 0x07, 0, 1, &[])),
            (unit::CHANNEL_END, 0)
        );
        assert_eq!(
            completed(rx.start(&mut x, 0x07, 0, 1, &[])),
            (unit::BUSY, 0)
        );
        assert_eq!(y.status(), Some(unit::ATTENTION));
        assert_eq!(x.status(), None);
        ry.start(&mut y, 0x14, 0, 1, &[]);
        assert_eq!(ry.bytes(1), [0x07]);
        assert_eq!(x.status(), Some(unit::DEVICE_END));
        // A Write against a Write: busy and attention; the first stays
        // (p. 7, Fig. 3).
        assert!(waits(&rx.start(&mut x, 0x01, SLI, 3, b"ABC")));
        assert_eq!(
            completed(ry.start(&mut y, 0x01, SLI, 3, b"XYZ")),
            (unit::BUSY | unit::ATTENTION, 0)
        );
        assert_eq!(
            completed(ry.start(&mut y, 0x07, 0, 1, &[])),
            (unit::BUSY | unit::ATTENTION, 0)
        );
        assert!(waits(&ry.start(&mut y, 0x02, SLI, 3, &[])));
        assert!(rx.resume(&mut x).is_some());
        assert!(ry.resume(&mut y).is_some());
        assert_eq!(ry.bytes(3), b"ABC");
    }

    #[test]
    fn write_end_of_file() {
        let (mut x, mut y) = adapter();
        let (mut rx, mut ry) = (Run::new(), Run::new());
        // In compatibility mode Write EOF is a Write: it waits.
        assert!(waits(&rx.start(&mut x, 0x81, SLI, 1, &[0])));
        Device::reset(&mut x);
        Device::reset(&mut y);
        rx.waiting = None;
        // Extended mode (the Modified No-op of either side); Write EOF is
        // a No-op on its side, then a Read gets unit exception alone
        // (p. 10).
        assert_eq!(
            completed(rx.start(&mut x, 0xC3, 0, 1, &[])).0,
            unit::CHANNEL_END | unit::DEVICE_END
        );
        assert_eq!(
            completed(rx.start(&mut x, 0x81, 0, 4, b"EOF!")),
            (unit::CHANNEL_END | unit::DEVICE_END, 0)
        );
        assert!(matches!(
            ry.start(&mut y, 0x02, SLI, 8, &[]),
            Start::Rejected {
                unit: unit::UNIT_EXCEPTION,
                ..
            }
        ));
        // A Read waiting when the EOF comes: channel end, device end and
        // unit exception, no data.
        assert!(waits(&ry.start(&mut y, 0x02, SLI, 8, &[])));
        assert_eq!(x.status(), Some(unit::ATTENTION));
        rx.start(&mut x, 0x81, SLI, 1, &[0]);
        assert_eq!(
            ry.resume(&mut y),
            Some((
                unit::CHANNEL_END | unit::DEVICE_END | unit::UNIT_EXCEPTION,
                0
            ))
        );
        // That Read is over: X's Read is no mismatch, it waits.
        assert!(waits(&rx.start(&mut x, 0x02, SLI, 8, &[])));
        // A Write of the other side that waits stays outstanding over a
        // Write EOF.
        let (mut x, mut y) = adapter();
        let (mut rx, mut ry) = (Run::new(), Run::new());
        rx.start(&mut x, 0xC3, 0, 1, &[]);
        assert!(waits(&ry.start(&mut y, 0x01, SLI, 2, b"YW")));
        rx.start(&mut x, 0x81, SLI, 1, &[0]);
        rx.start(&mut x, 0x14, 0, 1, &[0xFF]);
        assert_eq!(rx.bytes(1), [0x01]);
    }

    #[test]
    fn halt_reset_and_ready() {
        let (mut x, mut y) = adapter();
        let (mut rx, mut ry) = (Run::new(), Run::new());
        // HALT I/O of X's Read: channel end and device end on X; Y's sense
        // shows intervention required and interface disconnect (p. 11).
        rx.start(&mut x, 0xC3, 0, 1, &[]);
        assert!(waits(&rx.start(&mut x, 0x02, SLI, 8, &[])));
        let c = halt(rx.waiting.take().unwrap(), &mut x);
        assert_eq!(c.unit, unit::CHANNEL_END | unit::DEVICE_END);
        y.status();
        ry.start(&mut y, 0x04, 0, 1, &[]);
        assert_eq!(ry.bytes(1), [INTERVENTION_REQUIRED | INTERFACE_DISCONNECT]);
        // In extended mode X is not ready to Y until its next command but
        // Sense Adapter State (p. 6 item 4, p. 11; D165): Y's No-op gets
        // unit check; X's No-op makes X ready, device end to Y, whose
        // sense byte loses intervention required.
        assert_eq!(
            completed(ry.start(&mut y, 0x03, 0, 1, &[])),
            (unit::UNIT_CHECK, 0)
        );
        rx.start(&mut x, 0x04, 0, 1, &[]);
        assert_eq!(y.status(), None);
        rx.start(&mut x, 0x03, 0, 1, &[]);
        assert_eq!(y.status(), Some(unit::DEVICE_END));
        // A No-op keeps the sense byte, Sense Command Byte resets it (p. 6).
        ry.start(&mut y, 0x03, 0, 1, &[]);
        ry.start(&mut y, 0x04, 0, 1, &[0xFF]);
        assert_eq!(ry.bytes(1), [INTERFACE_DISCONNECT]);
        ry.start(&mut y, 0x14, 0, 1, &[]);
        ry.start(&mut y, 0x04, 0, 1, &[0xFF]);
        assert_eq!(ry.bytes(1), [0]);
        // Y waits for a Write; a system reset of X ends it with unit check,
        // and X is not ready to Y until it issues a command (pp. 8, 11).
        assert!(waits(&ry.start(&mut y, 0x02, SLI, 8, &[])));
        // Y's latch keeps extended mode.
        ry.waiting.take();
        let (mut x, mut y) = adapter();
        let (mut rx, mut ry) = (Run::new(), Run::new());
        ry.start(&mut y, 0xC3, 0, 1, &[]);
        assert!(waits(&ry.start(&mut y, 0x02, SLI, 8, &[])));
        x.status();
        Device::reset(&mut x);
        assert_eq!(
            ry.resume(&mut y),
            Some((unit::CHANNEL_END | unit::DEVICE_END | unit::UNIT_CHECK, 0))
        );
        assert!(matches!(
            ry.start(&mut y, 0x01, SLI, 1, &[0]),
            Start::Rejected {
                unit: unit::UNIT_CHECK,
                ..
            }
        ));
        ry.start(&mut y, 0x04, 0, 1, &[]);
        assert_eq!(
            ry.bytes(1)[0] & INTERVENTION_REQUIRED,
            INTERVENTION_REQUIRED
        );
        // X's Sense Adapter State leaves it not ready; its No-op makes it
        // ready: device end to Y, whose sense byte loses intervention
        // required.
        rx.start(&mut x, 0x04, 0, 1, &[]);
        assert_eq!(y.status(), None);
        rx.start(&mut x, 0x03, 0, 1, &[]);
        assert_eq!(y.status(), Some(unit::DEVICE_END));
        ry.start(&mut y, 0x04, 0, 1, &[0xFF]);
        assert_eq!(ry.bytes(1), [0]);
        assert!(waits(&ry.start(&mut y, 0x02, SLI, 8, &[])));
    }

    /// A halt "terminates any operation in effect on either side of the
    /// adapter" ([CTCA] p. 11; D174), as TK4-'s JES3 meets it on 500: B's
    /// Control waits for A's Sense Command Byte, A varies 500 online with
    /// HALT DEVICE and starts its own Control. B's Control ends at the
    /// disconnect (device end; unit check is deleted in compatibility mode,
    /// p. 12), so A's Sense Command Byte finds no command of B and A's
    /// Control is accepted. A's Control, not yet read, ends at A's next
    /// halt, which gives the halting channel channel end and device end,
    /// and A's next Control is not busy.
    #[test]
    fn a_halt_ends_the_operations_of_both_sides() {
        for extended in [false, true] {
            let (mut x, mut y) = adapter();
            let (mut rx, mut ry) = (Run::new(), Run::new());
            let unit_check = if extended { unit::UNIT_CHECK } else { 0 };
            if extended {
                ry.start(&mut y, 0xC3, 0, 1, &[]);
            }
            assert_eq!(
                completed(ry.start(&mut y, 0xC7, SLI, 1, &[])),
                (unit::CHANNEL_END, 0)
            );
            assert_eq!(x.status(), Some(unit::ATTENTION));
            Device::halted(&mut x);
            assert_eq!(x.status(), if extended { None } else { Some(END) });
            assert_eq!(y.status(), Some(unit::DEVICE_END | unit_check));
            assert_eq!(y.status(), None);
            // In extended mode A's Sense Command Byte is X'14' (X'04' is
            // Sense Adapter State); it makes A ready again.
            assert_eq!(completed(rx.start(&mut x, 0x14, 0, 1, &[])), (END, 0));
            assert_eq!(rx.bytes(1), [0x00]);
            if extended {
                assert_eq!(y.status(), Some(unit::DEVICE_END));
            }
            assert_eq!(
                completed(rx.start(&mut x, 0xF7, SLI, 1, &[])),
                (unit::CHANNEL_END, 0)
            );
            assert_eq!(y.status(), Some(unit::ATTENTION));
            Device::halted(&mut x);
            assert_eq!(x.status(), Some(END));
            assert_eq!(x.status(), None);
            assert!(!Device::still_holds(&mut y, unit::ATTENTION));
            if extended {
                // Not ready to B until A's next command.
                assert_eq!(
                    completed(ry.start(&mut y, 0x14, 0, 1, &[])),
                    (unit::UNIT_CHECK, 0)
                );
            } else {
                // B finds no command of A.
                assert_eq!(completed(ry.start(&mut y, 0x14, 0, 1, &[])), (END, 0));
                assert_eq!(ry.bytes(1), [0x00]);
            }
            assert_eq!(
                completed(rx.start(&mut x, 0xF7, SLI, 1, &[])),
                (unit::CHANNEL_END, 0)
            );
            // A's Control read by B, its device end not yet taken: the
            // halt gives the halting channel channel end and device end
            // once, and no device end of its own follows.
            if extended {
                // A's command made A ready again: B's device end first
                // (p. 11).
                assert_eq!(y.status(), Some(unit::DEVICE_END));
            }
            assert_eq!(y.status(), Some(unit::ATTENTION));
            assert_eq!(completed(ry.start(&mut y, 0x14, 0, 1, &[])), (END, 0));
            assert_eq!(ry.bytes(1), [0xF7]);
            Device::halted(&mut x);
            assert_eq!(x.status(), Some(END));
            assert_eq!(x.status(), None);
        }
    }

    /// A side whose link asks, as the connecting side of two Ferrites
    /// (D176): its answer, and the listening side's command delivered
    /// before the answer, as the wire orders them.
    fn asking(
        answer: Option<bool>,
        first: Option<Event>,
    ) -> (Ctca, Receiver, Arc<Mutex<Vec<Event>>>) {
        struct Wire(
            Arc<Mutex<Vec<Event>>>,
            Receiver,
            Mutex<Option<bool>>,
            Mutex<Option<Event>>,
        );
        impl Link for Wire {
            fn send(&self, event: Event) {
                self.0.lock().unwrap().push(event);
            }
            fn yields(&self) -> bool {
                true
            }
            fn ask(&self, event: Event) -> Option<bool> {
                self.0.lock().unwrap().push(event);
                if let Some(e) = self.3.lock().unwrap().take() {
                    self.1.receive(e);
                }
                // The first command's answer; then none.
                self.2.lock().unwrap().take()
            }
        }
        let sent = Arc::new(Mutex::new(Vec::new()));
        let (side, receiver) = Ctca::side(counted().0);
        let wire = Wire(
            Arc::clone(&sent),
            receiver.clone(),
            Mutex::new(answer),
            Mutex::new(first),
        );
        (Ctca::new(Box::new(wire), side), receiver, sent)
    }

    /// The connecting side's command that would become outstanding asks
    /// the listening side, which decides the order as the one adapter does
    /// (D176). Accepted: it waits, as before. Not accepted, the listening
    /// side's command being there first: busy and attention at once, the
    /// manual's answer to the second command at initial selection ([CTCA]
    /// p. 7; p. 8, Control item 3; p. 13), the command not taken; the
    /// listening side's command, which came before the answer, is sensed.
    /// No answer: accepted, as before.
    #[test]
    fn the_connecting_side_asks() {
        let control = Event::Outstanding {
            command: 0x0F,
            count: None,
        };
        let busy = unit::BUSY | unit::ATTENTION;
        // Accepted, and no answer: a Read waits.
        for answer in [Some(true), None] {
            let (mut x, _, sent) = asking(answer, None);
            let mut rx = Run::new();
            assert!(waits(&rx.start(&mut x, 0x02, SLI, 8, &[])));
            assert!(x.waiting());
            assert_eq!(
                *sent.lock().unwrap(),
                [Event::Outstanding {
                    command: 0x02,
                    count: Some(8)
                }]
            );
        }
        // Not accepted: a Read, a Write, an unchained Control.
        for (code, data) in [(0x02, &[][..]), (0x01, &b"DATA"[..]), (0x07, &[][..])] {
            let (mut x, _, _) = asking(Some(false), Some(control.clone()));
            let mut rx = Run::new();
            assert_eq!(
                completed(rx.start(&mut x, code, SLI, 4, data)),
                (busy, 0),
                "{code:02X}"
            );
            assert_eq!(x.status(), None);
            assert_eq!(completed(rx.start(&mut x, 0x14, 0, 1, &[])), (END, 0));
            assert_eq!(rx.bytes(1), [0x0F]);
            // The listening side's Control is read: nothing of this side
            // is outstanding, and its next command is taken.
            assert!(waits(&rx.start(&mut x, 0x02, SLI, 8, &[])), "{code:02X}");
        }
        // Not accepted: a Control chained to a Write (JES3's start) ends at
        // the Control, at initial selection.
        let (mut x, _, sent) = asking(Some(false), Some(control.clone()));
        let rx = Run::new();
        rx.mem
            .write(0x100, &[0x0F, 0, 0, 0, Ccw::CC | SLI, 0, 0, 1])
            .unwrap();
        rx.mem
            .write(0x108, &[0x05, 0, 0x20, 0, SLI, 0, 0, 8])
            .unwrap();
        let s = start(&rx.mem, 0x100, &mut x);
        assert!(
            matches!(s, Start::Rejected { unit, .. } if unit == busy),
            "{s:?}"
        );
        assert_eq!(sent.lock().unwrap().len(), 1);
        assert!(!x.waiting());
        // Not accepted, reached by command chaining: the chain ends there,
        // busy and attention in the interruption's status, the CSW past
        // that CCW ([CTCA] p. 7); never accepted first.
        let (mut x, _, _) = asking(Some(false), Some(control.clone()));
        let rx = Run::new();
        rx.mem
            .write(0x100, &[0x03, 0, 0, 0, Ccw::CC | SLI, 0, 0, 1])
            .unwrap();
        rx.mem
            .write(0x108, &[0x0F, 0, 0, 0, Ccw::CC | SLI, 0, 0, 1])
            .unwrap();
        rx.mem
            .write(0x110, &[0x05, 0, 0x20, 0, SLI, 0, 0, 8])
            .unwrap();
        let Start::Completed(c) = start(&rx.mem, 0x100, &mut x) else {
            panic!("the chain ends at the Control");
        };
        assert_eq!((c.unit, c.ccw_address), (busy, 0x110));
        assert!(!x.waiting());
    }

    /// The listening side answers (D176): accepted when it has no command
    /// outstanding, with attention (pp. 5, 11), or when its own had its
    /// ending; not accepted when its own waits and does not fit, which
    /// stays, and the asking command is not kept.
    #[test]
    fn the_listening_side_answers() {
        let (_, wire, _) = alone();
        assert!(wire.answer(0x0F, None));
        let (mut x, wire, _) = alone();
        assert!(wire.answer(0x0F, None));
        assert_eq!(x.status(), Some(unit::ATTENTION));
        // Its own chained Control waits: a Control that asks is second.
        let (mut x, wire, _) = alone();
        let rx = Run::new();
        rx.mem
            .write(0x100, &[0x0F, 0, 0, 0, Ccw::CC | SLI, 0, 0, 1])
            .unwrap();
        rx.mem
            .write(0x108, &[0x05, 0, 0x20, 0, SLI, 0, 0, 8])
            .unwrap();
        let Start::Waiting(_) = start(&rx.mem, 0x100, &mut x) else {
            panic!("the Control waits");
        };
        assert!(x.waiting());
        assert!(!wire.answer(0x0F, None));
        assert_eq!(x.status(), None);
        assert!(x.waiting());
        // Its Read had its data: the Control that asks comes after it.
        let (mut x, wire, _) = alone();
        let mut rx = Run::new();
        assert!(waits(&rx.start(&mut x, 0x02, SLI, 2, &[])));
        wire.receive(Event::Data(vec![0, 0]));
        assert!(wire.answer(0x0F, None));
        assert_eq!(rx.resume(&mut x), Some((END, 0)));
        assert_eq!(x.status(), Some(unit::ATTENTION));
    }

    /// The frames of asking (D176) as encoded and decoded.
    #[test]
    fn asking_on_the_wire() {
        for e in [
            Event::Ask {
                command: 0x02,
                count: Some(260),
                seq: 7,
            },
            Event::Ask {
                command: 0x0F,
                count: None,
                seq: 255,
            },
            Event::Answer {
                seq: 7,
                accepted: true,
            },
            Event::Answer {
                seq: 0,
                accepted: false,
            },
        ] {
            assert_eq!(Event::decode(&e.encode()), Some(e.clone()));
        }
        assert_eq!(Event::decode(&[12, 1, 2]), None);
    }

    /// The other side's command that comes after this side's command had
    /// its ending, the channel not yet asking: this side has no command
    /// outstanding (p. 11: attention "if there was not an outstanding
    /// command already on the opposite side"), so it gets attention
    /// ([CTCA] pp. 5, 11; D174), which taking the ending does not clear
    /// (p. 5 item 3: TIO, SIO, an I/O interruption, HIO, HDV or a reset
    /// do). TK4-'s JES3 connect met it: B's Write ended A's Read, and B's
    /// chained Control came before A's channel took the Read's ending. The
    /// order: the Read's ending first, the attention after it.
    #[test]
    fn a_command_after_an_ending_gives_attention() {
        for yields in [false, true] {
            let (mut x, wire, _) = if yields { yielding() } else { alone() };
            let mut rx = Run::new();
            assert!(waits(&rx.start(&mut x, 0x02, SLI, 2, &[])));
            wire.receive(Event::Data(vec![0, 0]));
            wire.receive(Event::Outstanding {
                command: 0x0F,
                count: None,
            });
            assert_eq!(x.status(), None);
            assert_eq!(rx.resume(&mut x), Some((END, 0)));
            assert_eq!(x.status(), Some(unit::ATTENTION));
            assert_eq!(x.status(), None);
            assert_eq!(completed(rx.start(&mut x, 0x14, 0, 1, &[])), (END, 0));
            assert_eq!(rx.bytes(1), [0x0F]);
        }
    }

    /// Over CTCE, Hercules' command that crossed this side's, which Hercules
    /// yields itself (the black box, a Read against a Control): this
    /// side's Control stays and Hercules' Sense Command Byte reads it; this
    /// side's Sense Command Byte then reads zero (D174 Q2). The frames are
    /// the recording's (`ctce::tests::hercules_frames_as_events`).
    #[test]
    fn a_yielded_command_of_hercules_is_not_outstanding() {
        let frame = |s: &str| {
            let b: Vec<u8> = (0..s.len())
                .step_by(2)
                .map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap())
                .collect();
            let mut h = [0u8; crate::ctce::HEADER];
            h.copy_from_slice(&b[..crate::ctce::HEADER]);
            crate::ctce::decode(&h, b[crate::ctce::HEADER..].to_vec()).unwrap()
        };
        let (mut x, wire, _) = alone();
        let mut rx = Run::new();
        assert_eq!(
            completed(rx.start(&mut x, 0x07, SLI, 1, &[])),
            (unit::CHANNEL_END, 0)
        );
        // Hercules' Read, sent before it learned of the Control.
        wire.receive(frame("02020800020000011000000501000000"));
        assert_eq!(x.status(), None);
        // Hercules' Sense Command Byte reads the Control.
        wire.receive(frame("14040800030000011000000501000000"));
        assert_eq!(x.status(), Some(unit::DEVICE_END));
        assert_eq!(x.status(), None);
        assert_eq!(completed(rx.start(&mut x, 0x14, 0, 1, &[])), (END, 0));
        assert_eq!(rx.bytes(1), [0x00]);
    }

    /// HALT I/O or HALT DEVICE on a side with no command: the interface
    /// disconnect ([CTCA] pp. 6, 11-14; D165). In compatibility mode the
    /// halting channel gets channel end and device end; in extended mode
    /// none, and the side is not ready to the other until its next
    /// command but Sense Adapter State. An attention is reset on either
    /// side, also one presented and kept at the other side's I/O address.
    #[test]
    fn an_idle_halt_is_an_interface_disconnect() {
        // Compatibility mode: Y's Write waits and gives X an attention
        // that X's halt resets; X gets channel end and device end.
        let (mut x, mut y) = adapter();
        let mut ry = Run::new();
        assert!(waits(&ry.start(&mut y, 0x01, SLI, 1, &[0])));
        Device::halted(&mut x);
        assert_eq!(x.status(), Some(END));
        assert_eq!(x.status(), None);
        // Y's Write ends, channel end and device end (compatibility mode
        // has no Sense Adapter State). No not ready in compatibility mode:
        // Y's next Write is accepted.
        assert_eq!(ry.resume(&mut y), Some((END, 0)));
        assert!(waits(&ry.start(&mut y, 0x01, SLI, 1, &[0])));
        // X's attention presented; Y's halt: X no longer holds it, once.
        assert_eq!(x.status(), Some(unit::ATTENTION));
        assert!(Device::still_holds(&mut x, unit::ATTENTION));
        halt(ry.waiting.take().unwrap(), &mut y);
        assert!(!Device::still_holds(&mut x, unit::ATTENTION));
        assert!(Device::still_holds(&mut x, unit::ATTENTION));
        // Extended mode: no status for the halting channel; Y's commands
        // but Sense Adapter State get unit check until X's next command
        // but Sense Adapter State, which gives Y device end.
        let (mut x, mut y) = adapter();
        let (mut rx, mut ry) = (Run::new(), Run::new());
        rx.start(&mut x, 0xC3, 0, 1, &[]);
        Device::halted(&mut x);
        assert_eq!(x.status(), None);
        assert_eq!(
            completed(ry.start(&mut y, 0x03, 0, 1, &[])),
            (unit::UNIT_CHECK, 0)
        );
        ry.start(&mut y, 0x04, 0, 1, &[]);
        assert_eq!(ry.bytes(1), [INTERVENTION_REQUIRED | INTERFACE_DISCONNECT]);
        rx.start(&mut x, 0x04, 0, 1, &[]);
        assert_eq!(y.status(), None);
        assert_eq!(completed(rx.start(&mut x, 0x03, 0, 1, &[])), (END, 0));
        assert_eq!(y.status(), Some(unit::DEVICE_END));
        assert_eq!(completed(ry.start(&mut y, 0x03, 0, 1, &[])), (END, 0));
    }

    /// A side alone: the events it sends, and its receiving end for the
    /// events of the other side.
    fn alone() -> (Ctca, Receiver, Arc<Mutex<Vec<Event>>>) {
        struct Wire(Arc<Mutex<Vec<Event>>>);
        impl Link for Wire {
            fn send(&self, event: Event) {
                self.0.lock().unwrap().push(event);
            }
        }
        let sent = Arc::new(Mutex::new(Vec::new()));
        let (side, receiver) = Ctca::side(counted().0);
        (
            Ctca::new(Box::new(Wire(Arc::clone(&sent))), side),
            receiver,
            sent,
        )
    }

    /// A side whose link yields: the connecting side of two Ferrites
    /// (D173).
    fn yielding() -> (Ctca, Receiver, Arc<Mutex<Vec<Event>>>) {
        struct Wire(Arc<Mutex<Vec<Event>>>);
        impl Link for Wire {
            fn send(&self, event: Event) {
                self.0.lock().unwrap().push(event);
            }
            fn yields(&self) -> bool {
                true
            }
        }
        let sent = Arc::new(Mutex::new(Vec::new()));
        let (side, receiver) = Ctca::side(counted().0);
        (
            Ctca::new(Box::new(Wire(Arc::clone(&sent))), side),
            receiver,
            sent,
        )
    }

    /// Commands of the two sides that cross on a link, each sent before
    /// the other side's came (D173): unless they fit, the command of the
    /// side that yields ends with busy and attention and the other side's
    /// stays, as Hercules' CTCE ends its own (the black box); a Read and
    /// a Write still fit. A side that does not yield (CTCE, whose
    /// Hercules yields) keeps its command.
    #[test]
    fn commands_that_cross_on_a_link() {
        let busy = (unit::BUSY | unit::ATTENTION, 0);
        let read = |count| Event::Outstanding {
            command: 0x02,
            count: Some(count),
        };
        let write = Event::Outstanding {
            command: 0x01,
            count: None,
        };
        let control = Event::Outstanding {
            command: 0x07,
            count: None,
        };
        // A side that does not yield: its Read waits on, and the other
        // side's Read, which that side yields, is not outstanding to it
        // (D174): the other side's Write then meets the Read.
        let (mut x, wire, _) = alone();
        let mut rx = Run::new();
        assert!(waits(&rx.start(&mut x, 0x02, SLI, 8, &[])));
        wire.receive(read(8));
        assert!(x.waiting());
        assert_eq!(x.status(), None);
        wire.receive(write.clone());
        assert!(x.waiting());
        wire.receive(Event::Data(b"DATA".to_vec()));
        assert_eq!(rx.resume(&mut x), Some((END, 0)));
        assert_eq!(rx.bytes(4), b"DATA");
        // XNET's start on both sides at once: a Control chained to a Read
        // against the other side's Control, which it yields. The other side
        // reads this side's Control; this side's Read then waits for the
        // other side's Write, rather than meeting the Control it yielded.
        let (mut x, wire, sent) = alone();
        let rx = Run::new();
        rx.mem
            .write(0x100, &[0x07, 0, 0, 0, Ccw::CC | SLI, 0, 0, 1])
            .unwrap();
        rx.mem
            .write(0x108, &[0x02, 0, 0x20, 0, SLI, 0, 0, 1])
            .unwrap();
        let Start::Waiting(w) = start(&rx.mem, 0x100, &mut x) else {
            panic!("the Control waits");
        };
        wire.receive(control.clone());
        assert!(x.waiting());
        assert_eq!(x.status(), None);
        wire.receive(Event::ControlCleared);
        assert!(!x.waiting());
        let Start::Waiting(w) = resume(&rx.mem, w, &mut x) else {
            panic!("the Read waits");
        };
        assert!(x.waiting());
        wire.receive(Event::Outstanding {
            command: 0x01,
            count: None,
        });
        wire.receive(Event::Data(vec![0]));
        let Start::Completed(c) = resume(&rx.mem, w, &mut x) else {
            panic!("the chain ends");
        };
        assert_eq!((c.unit, c.ccw_address), (END, 0x110));
        assert_eq!(x.status(), None);
        assert_eq!(
            *sent.lock().unwrap(),
            [
                Event::Outstanding {
                    command: 0x07,
                    count: None
                },
                Event::Outstanding {
                    command: 0x02,
                    count: Some(1)
                }
            ]
        );
        // Its unchained Control, not yet read, against the other side's
        // Write: Sense Command Byte, once the Control is read, finds no
        // command of the other side.
        let (mut x, wire, _) = alone();
        let mut rx = Run::new();
        assert_eq!(
            completed(rx.start(&mut x, 0x07, SLI, 1, &[])),
            (unit::CHANNEL_END, 0)
        );
        wire.receive(write.clone());
        wire.receive(Event::ControlCleared);
        assert_eq!(x.status(), Some(unit::DEVICE_END));
        assert_eq!(x.status(), None);
        assert_eq!(completed(rx.start(&mut x, 0x14, 0, 1, &[])), (END, 0));
        assert_eq!(rx.bytes(1), [0x00]);
        // A Read against a Read: the Read ends, the other side's stays for
        // Sense Command Byte; the frame of its own went before.
        let (mut x, wire, sent) = yielding();
        let mut rx = Run::new();
        assert!(waits(&rx.start(&mut x, 0x02, SLI, 8, &[])));
        wire.receive(read(8));
        assert_eq!(rx.resume(&mut x), Some(busy));
        assert_eq!(x.status(), None);
        assert_eq!(completed(rx.start(&mut x, 0x14, 0, 1, &[])), (END, 0));
        assert_eq!(rx.bytes(1), [0x02]);
        assert_eq!(sent.lock().unwrap().len(), 1);
        // Its Write now meets that Read.
        assert_eq!(completed(rx.start(&mut x, 0x01, SLI, 2, b"OK")), (END, 0));
        // A system or selective reset (an IPL) leaves the link as it is:
        // the side still yields (TK4-'s JES3 between A and B stalled when
        // the reset dropped it).
        let (mut x, wire, _) = yielding();
        Device::reset(&mut x);
        let mut rx = Run::new();
        assert!(waits(&rx.start(&mut x, 0x02, SLI, 8, &[])));
        wire.receive(read(8));
        assert_eq!(rx.resume(&mut x), Some(busy));
        // A Write against a Write: its data count as sent.
        let (mut x, wire, _) = yielding();
        let mut rx = Run::new();
        assert!(waits(&rx.start(&mut x, 0x01, 0, 8, b"MACHINEW")));
        wire.receive(write.clone());
        assert_eq!(rx.resume(&mut x), Some(busy));
        // A Read against a Control, and a Write against one.
        let (mut x, wire, _) = yielding();
        let mut rx = Run::new();
        assert!(waits(&rx.start(&mut x, 0x02, SLI, 8, &[])));
        wire.receive(control.clone());
        assert_eq!(rx.resume(&mut x), Some(busy));
        assert_eq!(completed(rx.start(&mut x, 0x14, 0, 1, &[])), (END, 0));
        assert_eq!(rx.bytes(1), [0x07]);
        let (mut x, wire, _) = yielding();
        let mut rx = Run::new();
        assert!(waits(&rx.start(&mut x, 0x01, SLI, 8, b"MACHINEW")));
        wire.receive(control.clone());
        assert_eq!(rx.resume(&mut x), Some(busy));
        // A Control chained to a Read (XNET's start) against a Control, a
        // Read or a Write: the chain ends at the Control.
        for other in [control.clone(), read(8), write.clone()] {
            let (mut x, wire, _) = yielding();
            let rx = Run::new();
            rx.mem
                .write(0x100, &[0x07, 0, 0, 0, Ccw::CC | SLI, 0, 0, 1])
                .unwrap();
            rx.mem
                .write(0x108, &[0x02, 0, 0x20, 0, SLI, 0, 0, 8])
                .unwrap();
            let Start::Waiting(w) = start(&rx.mem, 0x100, &mut x) else {
                panic!("the Control waits");
            };
            assert!(x.waiting());
            wire.receive(other);
            assert!(!x.waiting());
            let Start::Completed(c) = resume(&rx.mem, w, &mut x) else {
                panic!("the chain ends");
            };
            assert_eq!(
                (c.unit, c.ccw_address),
                (unit::BUSY | unit::ATTENTION, 0x108)
            );
            assert_eq!(x.status(), None);
        }
        // A Control without chaining, ended with channel end and not yet
        // read: busy and attention in the place of its device end.
        let (mut x, wire, _) = yielding();
        let mut rx = Run::new();
        assert_eq!(
            completed(rx.start(&mut x, 0x07, SLI, 1, &[])),
            (unit::CHANNEL_END, 0)
        );
        wire.receive(control);
        assert_eq!(x.status(), Some(unit::BUSY | unit::ATTENTION));
        assert_eq!(x.status(), None);
        assert_eq!(completed(rx.start(&mut x, 0x14, 0, 1, &[])), (END, 0));
        assert_eq!(rx.bytes(1), [0x07]);
        // A Read and a Write fit: the Read waits on, the data come.
        let (mut x, wire, _) = yielding();
        let mut rx = Run::new();
        assert!(waits(&rx.start(&mut x, 0x02, SLI, 8, &[])));
        wire.receive(write);
        assert!(x.waiting());
        wire.receive(Event::Data(b"DATA".to_vec()));
        assert_eq!(rx.resume(&mut x), Some((END, 0)));
        assert_eq!(rx.bytes(4), b"DATA");
    }

    /// What the other side tells, as it may arrive over a network: a
    /// command crossing this side's, data and a cleared Control that do
    /// not fit, and what a new connection learns.
    #[test]
    fn what_the_other_side_tells() {
        let (mut x, wire, sent) = alone();
        let mut rx = Run::new();
        // No Control of X: the other side's clearing is nothing.
        wire.receive(Event::ControlCleared);
        assert_eq!(x.status(), None);
        // Data without a Read waiting are dropped.
        wire.receive(Event::Data(b"OLD".to_vec()));
        assert!(waits(&rx.start(&mut x, 0x02, SLI, 5, &[])));
        assert!(x.waiting());
        // A new connection learns the latch and the Read with its count.
        assert_eq!(
            wire.greeting(),
            [
                Event::Extended(false),
                Event::Outstanding {
                    command: 0x02,
                    count: Some(5)
                }
            ]
        );
        Device::halt(&mut x);
        rx.waiting = None;
        // A command of the other side crossing X's Control or Write: no
        // attention, X has its own outstanding (pp. 5, 11); a side that
        // does not yield keeps its command (D173).
        rx.start(&mut x, 0xC3, 0, 1, &[]);
        assert_eq!(
            completed(rx.start(&mut x, 0x07, 0, 1, &[])),
            (unit::CHANNEL_END, 0)
        );
        wire.receive(Event::Outstanding {
            command: 0x01,
            count: None,
        });
        assert_eq!(x.status(), None);
        wire.receive(Event::ControlCleared);
        assert_eq!(x.status(), Some(unit::DEVICE_END));
        sent.lock().unwrap().clear();
        wire.receive(Event::Disconnect);
        // In extended mode the halting side is not ready to X until its
        // next command: unit check; then its Ready, device end (D165).
        assert_eq!(
            completed(rx.start(&mut x, 0x01, SLI, 3, b"ABC")),
            (unit::UNIT_CHECK, 0)
        );
        wire.receive(Event::Ready);
        assert_eq!(x.status(), Some(unit::DEVICE_END));
        assert!(waits(&rx.start(&mut x, 0x01, SLI, 3, b"ABC")));
        assert_eq!(
            wire.greeting(),
            [
                Event::Extended(true),
                Event::Outstanding {
                    command: 0x01,
                    count: None
                }
            ]
        );
        // Started again while it waits, the Write still waits and is not
        // announced twice.
        assert!(waits(&rx.start(&mut x, 0x01, SLI, 3, b"ABC")));
        wire.receive(Event::Outstanding {
            command: 0x02,
            count: Some(3),
        });
        assert_eq!(x.status(), None);
        assert_eq!(
            rx.resume(&mut x),
            Some((unit::CHANNEL_END | unit::DEVICE_END, 0))
        );
        assert_eq!(
            *sent.lock().unwrap(),
            [
                Event::Outstanding {
                    command: 0x01,
                    count: None
                },
                Event::Data(b"ABC".to_vec())
            ]
        );
    }

    /// The commands by mode: Sense Command Byte for X'04' in compatibility
    /// mode, also after a Modified No-op resets the latch; a reset keeps
    /// the other side's latch (pp. 6, 10, 12).
    #[test]
    fn commands_by_mode() {
        for latch in [false, true] {
            let (mut x, mut y) = adapter();
            let (mut rx, mut ry) = (Run::new(), Run::new());
            if latch {
                rx.start(&mut x, 0xC3, 0, 1, &[]);
                rx.start(&mut x, 0x43, 0, 1, &[]);
            }
            ry.start(&mut y, 0x07, 0, 1, &[]);
            x.status();
            rx.start(&mut x, 0x04, 0, 1, &[]);
            assert_eq!(rx.bytes(1), [0x07], "{latch}");
            assert_eq!(y.status(), Some(unit::DEVICE_END), "{latch}");
        }
        let (mut x, mut y) = adapter();
        let (mut rx, mut ry) = (Run::new(), Run::new());
        rx.start(&mut x, 0xC3, 0, 1, &[]);
        Device::reset(&mut y);
        assert_eq!(
            completed(ry.start(&mut y, 0x81, SLI, 1, &[0])),
            (unit::CHANNEL_END | unit::DEVICE_END, 0)
        );
    }

    /// Mismatches and partners: a Read against a Read, a Read Backward
    /// for a Write; a command that proceeds drops a pending attention, a
    /// halt the other side's; a halted Read waits no more (pp. 7-9, 11,
    /// 13).
    #[test]
    fn partners_and_attention() {
        let (mut x, mut y) = adapter();
        let (mut rx, mut ry) = (Run::new(), Run::new());
        // Halted, Y's Read takes X's attention with it.
        assert!(waits(&ry.start(&mut y, 0x02, SLI, 3, &[])));
        halt(ry.waiting.take().unwrap(), &mut y);
        assert_eq!(x.status(), None);
        assert!(waits(&ry.start(&mut y, 0x02, SLI, 3, &[])));
        assert_eq!(
            completed(rx.start(&mut x, 0x02, SLI, 3, &[])),
            (unit::BUSY | unit::ATTENTION, 0)
        );
        // X's Write after a halted Read waits and gives Y attention.
        halt(ry.waiting.take().unwrap(), &mut y);
        assert!(waits(&rx.start(&mut x, 0x01, SLI, 3, b"ABC")));
        assert_eq!(y.status(), Some(unit::ATTENTION));
        rx.waiting = None;

        let (mut x, mut y) = adapter();
        let (mut rx, mut ry) = (Run::new(), Run::new());
        assert!(waits(&ry.start(&mut y, 0x0C, SLI, 3, &[])));
        // X's Write proceeds without taking its attention: none after.
        assert_eq!(
            completed(rx.start(&mut x, 0x01, SLI, 3, b"ABC")).0,
            unit::CHANNEL_END | unit::DEVICE_END
        );
        assert_eq!(x.status(), None);
        assert!(ry.resume(&mut y).is_some());
    }

    /// Write End-of-File is lost to a command of the reading side other
    /// than Read (p. 10).
    #[test]
    fn end_of_file_lost() {
        let (mut x, mut y) = adapter();
        let (mut rx, mut ry) = (Run::new(), Run::new());
        rx.start(&mut x, 0xC3, 0, 1, &[]);
        rx.start(&mut x, 0x81, SLI, 1, &[0]);
        ry.start(&mut y, 0x03, 0, 1, &[]);
        assert!(waits(&ry.start(&mut y, 0x02, SLI, 8, &[])));
        assert!(y.waiting());
    }

    /// A Control with command chaining to a Read (as XNET starts an
    /// adapter): the channel waits for the Control's device end, which
    /// comes when the other side's Sense Command Byte reads it; then the
    /// Read waits for the other side's Write ([CTCA] p. 8).
    #[test]
    fn a_chained_control_waits_for_its_device_end() {
        let (mut x, mut y) = adapter();
        let (mut rx, mut ry) = (Run::new(), Run::new());
        rx.mem
            .write(0x100, &[0x07, 0, 0, 0, Ccw::CC | SLI, 0, 0, 1])
            .unwrap();
        rx.mem
            .write(0x108, &[0x02, 0, 0x20, 0, 0, 0, 0, 1])
            .unwrap();
        let Start::Waiting(w) = start(&rx.mem, 0x100, &mut x) else {
            panic!("the Control waits");
        };
        assert!(x.waiting());
        assert_eq!(y.status(), Some(unit::ATTENTION));
        ry.start(&mut y, 0x14, 0, 1, &[]);
        assert_eq!(ry.bytes(1), [0x07]);
        // No interruption for the Control's device end: the chain goes on
        // to the Read, which waits.
        assert_eq!(x.status(), None);
        assert!(!x.waiting());
        let Start::Waiting(w) = resume(&rx.mem, w, &mut x) else {
            panic!("the Read waits");
        };
        rx.waiting = Some(w);
        assert_eq!(y.status(), Some(unit::ATTENTION));
        ry.start(&mut y, 0x14, 0, 1, &[]);
        assert_eq!(ry.bytes(1), [0x02]);
        assert_eq!(
            completed(ry.start(&mut y, 0x01, SLI, 1, &[0x5A])).0,
            unit::CHANNEL_END | unit::DEVICE_END
        );
        assert_eq!(
            rx.resume(&mut x),
            Some((unit::CHANNEL_END | unit::DEVICE_END, 0))
        );
        assert_eq!(rx.bytes(1), [0x5A]);
        // The other side's halt ends a chained Control: channel end and
        // device end, unit check in extended mode.
        rx.start(&mut x, 0xC3, 0, 1, &[]);
        rx.mem
            .write(0x100, &[0x07, 0, 0, 0, Ccw::CC | SLI, 0, 0, 1])
            .unwrap();
        let Start::Waiting(w) = start(&rx.mem, 0x100, &mut x) else {
            panic!("the Control waits");
        };
        Device::halt(&mut y);
        assert_eq!(x.status(), None);
        rx.waiting = Some(w);
        assert_eq!(
            rx.resume(&mut x),
            Some((unit::CHANNEL_END | unit::DEVICE_END | unit::UNIT_CHECK, 0))
        );
        // Y is not ready until its next command (D165).
        assert_eq!(
            completed(rx.start(&mut x, 0x07, 0, 1, &[])),
            (unit::UNIT_CHECK, 0)
        );
        ry.start(&mut y, 0x03, 0, 1, &[]);
        assert_eq!(x.status(), Some(unit::DEVICE_END));
        assert_eq!(
            completed(rx.start(&mut x, 0x07, 0, 1, &[])),
            (unit::CHANNEL_END, 0)
        );
    }

    /// A Control without chaining, ended by the other side's halt before
    /// it is read: its device end with unit check in extended mode, alone
    /// in compatibility mode; or with busy to the next Control. A new
    /// connection learns of an unread Control ([CTCA] pp. 8, 11).
    #[test]
    fn a_control_ended_by_the_other_side() {
        for (latch, status) in [
            (false, unit::DEVICE_END),
            (true, unit::DEVICE_END | unit::UNIT_CHECK),
        ] {
            let (mut x, mut y) = adapter();
            let mut rx = Run::new();
            if latch {
                rx.start(&mut x, 0xC3, 0, 1, &[]);
            }
            rx.start(&mut x, 0x07, 0, 1, &[]);
            Device::halt(&mut y);
            assert_eq!(x.status(), Some(status), "{latch}");
            // In extended mode Y is not ready until its next command
            // (D165): its No-op gives X device end.
            let mut ry = Run::new();
            if latch {
                ry.start(&mut y, 0x03, 0, 1, &[]);
                assert_eq!(x.status(), Some(unit::DEVICE_END));
            }
            assert_eq!(
                completed(rx.start(&mut x, 0x07, 0, 1, &[])),
                (unit::CHANNEL_END, 0),
                "{latch}"
            );
            Device::halt(&mut y);
            if latch {
                ry.start(&mut y, 0x03, 0, 1, &[]);
            }
            assert_eq!(
                completed(rx.start(&mut x, 0x07, 0, 1, &[])),
                (unit::BUSY | status, 0),
                "{latch}"
            );
        }
        let (mut x, wire, _) = alone();
        let mut rx = Run::new();
        rx.start(&mut x, 0x17, 0, 1, &[]);
        assert_eq!(
            wire.greeting(),
            [
                Event::Extended(false),
                Event::Outstanding {
                    command: 0x17,
                    count: None
                }
            ]
        );
    }

    /// The other side's event may come between a command that waits and
    /// the channel's question whether it waits (two Ferrite CPCs, or two
    /// CPUs): the command still waits, and goes on when asked again.
    #[test]
    fn an_event_before_the_channel_asks() {
        use ferrite_ccw::DataTransfer;
        struct Plain(Vec<u8>, usize);
        impl DataTransfer for Plain {
            fn fetch(&mut self, buf: &mut [u8]) -> usize {
                let n = buf.len().min(self.0.len());
                buf[..n].copy_from_slice(&self.0[..n]);
                n
            }
            fn store(&mut self, data: &[u8]) -> usize {
                self.0.extend_from_slice(data);
                data.len()
            }
            fn count(&self) -> Option<usize> {
                Some(self.1)
            }
        }
        let (mut x, wire, sent) = alone();
        // A Read: the data come before the question.
        let mut read = Plain(Vec::new(), 4);
        assert_eq!(x.execute(0x02, &mut read), 0);
        wire.receive(Event::Data(b"DATA".to_vec()));
        assert!(x.waiting());
        assert!(!x.waiting());
        assert_eq!(x.execute(0x02, &mut read), END);
        assert_eq!(read.0, b"DATA");
        // A Write: the other side's Read comes before the question.
        let mut write = Plain(b"ABC".to_vec(), 3);
        assert_eq!(x.execute(0x01, &mut write), 0);
        wire.receive(Event::Outstanding {
            command: 0x02,
            count: Some(3),
        });
        assert!(x.waiting());
        assert!(!x.waiting());
        assert_eq!(x.execute(0x01, &mut write), END);
        assert_eq!(
            sent.lock().unwrap().last(),
            Some(&Event::Data(b"ABC".to_vec()))
        );
        // Halted before the question: no longer waits.
        assert_eq!(x.execute(0x01, &mut write), 0);
        Device::halt(&mut x);
        assert!(!x.waiting());
    }

    /// A chained Control on its own: executed again while it waits, it
    /// still waits and is not announced twice; a new connection learns of
    /// it; read by the other side, it ends.
    #[test]
    fn a_chained_control_alone() {
        use ferrite_ccw::DataTransfer;
        struct Chained;
        impl DataTransfer for Chained {
            fn fetch(&mut self, _: &mut [u8]) -> usize {
                0
            }
            fn store(&mut self, _: &[u8]) -> usize {
                0
            }
            fn command_chained(&self) -> bool {
                true
            }
        }
        let (mut x, wire, sent) = alone();
        assert_eq!(x.execute(0x07, &mut Chained), 0);
        assert!(x.waiting());
        assert!(x.waiting());
        assert_eq!(x.execute(0x07, &mut Chained), 0);
        let control = Event::Outstanding {
            command: 0x07,
            count: None,
        };
        assert_eq!(wire.greeting(), [Event::Extended(false), control.clone()]);
        wire.receive(Event::ControlCleared);
        assert!(x.waiting());
        assert!(!x.waiting());
        assert_eq!(x.execute(0x07, &mut Chained), END);
        assert_eq!(*sent.lock().unwrap(), [control]);
    }

    /// A side alone whose link takes a Write's data ahead, at most `most`
    /// bytes (CTCE, D77).
    fn ahead(most: usize) -> (Ctca, Receiver, Arc<Mutex<Vec<Event>>>) {
        struct Wire(Arc<Mutex<Vec<Event>>>, usize);
        impl Link for Wire {
            fn send(&self, event: Event) {
                self.0.lock().unwrap().push(event);
            }
            fn ahead(&self) -> Option<usize> {
                Some(self.1)
            }
        }
        let sent = Arc::new(Mutex::new(Vec::new()));
        let (side, receiver) = Ctca::side(counted().0);
        (
            Ctca::new(Box::new(Wire(Arc::clone(&sent), most)), side),
            receiver,
            sent,
        )
    }

    /// Over a link that takes a Write's data ahead, a Write that waits
    /// ships its data (at most the link's bytes) and a new connection
    /// learns them; the other side's Read that took them ends it, with
    /// incorrect length by the manual's table and nothing sent again.
    #[test]
    fn a_write_ships_its_data_ahead() {
        const IL: u8 = channel::INCORRECT_LENGTH;
        for (read, writer) in [(5usize, IL), (4, 0), (3, IL), (8, IL)] {
            let (mut x, wire, sent) = ahead(64);
            let mut rx = Run::new();
            assert!(waits(&rx.start(&mut x, 0x01, 0, 5, b"ABCDE")));
            let written = Event::Written {
                command: 0x01,
                data: b"ABCDE".to_vec(),
            };
            assert_eq!(*sent.lock().unwrap(), std::slice::from_ref(&written));
            assert_eq!(wire.greeting(), [Event::Extended(false), written]);
            assert!(x.waiting());
            wire.receive(Event::Taken {
                command: 0x02,
                count: read,
            });
            assert_eq!(rx.resume(&mut x), Some((END, writer)), "{read}");
            assert_eq!(sent.lock().unwrap().len(), 1, "{read}");
            assert_eq!(wire.greeting(), [Event::Extended(false)]);
        }
        // The link's most.
        let (mut x, _, sent) = ahead(3);
        let mut rx = Run::new();
        assert!(waits(&rx.start(&mut x, 0x01, 0, 5, b"ABCDE")));
        assert_eq!(
            *sent.lock().unwrap(),
            [Event::Written {
                command: 0x01,
                data: b"ABC".to_vec(),
            }]
        );
    }

    /// The other side's Write that shipped its data ahead: attention, its
    /// command byte, and a Read takes the data at once, one byte more than
    /// it can take, so incorrect length is the manual's table; the other
    /// side learns the Read's count.
    #[test]
    fn a_read_takes_data_shipped_ahead() {
        const IL: u8 = channel::INCORRECT_LENGTH;
        for (read, reader, moved) in [(5u16, 0, 5usize), (8, IL, 5), (4, IL, 4), (3, IL, 3)] {
            let (mut x, wire, sent) = ahead(64);
            let mut rx = Run::new();
            wire.receive(Event::Written {
                command: 0x01,
                data: b"ABCDE".to_vec(),
            });
            assert_eq!(x.status(), Some(unit::ATTENTION));
            rx.start(&mut x, 0x14, 0, 1, &[]);
            assert_eq!(rx.bytes(1), [0x01]);
            assert_eq!(
                completed(rx.start(&mut x, 0x02, 0, read, &[0; 8])),
                (END, reader),
                "{read}"
            );
            assert_eq!(rx.bytes(moved), &b"ABCDE"[..moved], "{read}");
            assert_eq!(
                *sent.lock().unwrap(),
                [Event::Taken {
                    command: 0x02,
                    count: usize::from(read),
                }]
            );
            // Taken: nothing waits on the other side.
            rx.start(&mut x, 0x14, 0, 1, &[0xFF]);
            assert_eq!(rx.bytes(1), [0], "{read}");
        }
    }

    /// Over a link that takes a Write's data ahead: a Write that meets a
    /// waiting Read sends its data as before; a Taken that no shipped
    /// Write waits for is nothing; a halt or the other side's halt drops
    /// what was shipped; a reset keeps the link's way.
    #[test]
    fn data_shipped_ahead_that_does_not_fit() {
        let (mut x, wire, sent) = ahead(64);
        let mut rx = Run::new();
        // The other side's Read waits: the Write's data go as Data.
        wire.receive(Event::Outstanding {
            command: 0x02,
            count: Some(3),
        });
        assert_eq!(x.status(), Some(unit::ATTENTION));
        assert_eq!(
            completed(rx.start(&mut x, 0x01, 0, 5, b"ABCDE")),
            (END, channel::INCORRECT_LENGTH)
        );
        assert_eq!(
            std::mem::take(&mut *sent.lock().unwrap()),
            [Event::Data(b"ABCD".to_vec())]
        );
        // A Taken with no shipped Write: the next Write ships its data.
        wire.receive(Event::Taken {
            command: 0x02,
            count: 5,
        });
        assert!(waits(&rx.start(&mut x, 0x01, 0, 2, b"AB")));
        // Halted, the Write's data are no longer shipped; a late Taken is
        // nothing.
        Device::halt(&mut x);
        wire.receive(Event::Taken {
            command: 0x02,
            count: 5,
        });
        assert_eq!(wire.greeting(), [Event::Extended(false)]);
        assert!(!x.waiting());
        // The other side's halt drops the data it shipped: a Read waits.
        sent.lock().unwrap().clear();
        wire.receive(Event::Written {
            command: 0x01,
            data: b"OLD".to_vec(),
        });
        wire.receive(Event::Disconnect);
        assert!(waits(&rx.start(&mut x, 0x02, 0, 3, &[])));
        assert_eq!(
            *sent.lock().unwrap(),
            [Event::Outstanding {
                command: 0x02,
                count: Some(3),
            }]
        );
        // After a reset a Write still ships its data.
        Device::reset(&mut x);
        sent.lock().unwrap().clear();
        let mut ry = Run::new();
        assert!(waits(&ry.start(&mut x, 0x01, 0, 2, b"XY")));
        assert_eq!(
            *sent.lock().unwrap(),
            [Event::Written {
                command: 0x01,
                data: b"XY".to_vec(),
            }]
        );
    }

    /// The other side's Write, its data shipped ahead, crosses this side's
    /// Read on the wire: no attention; the waiting Read takes the data and
    /// the other side learns its count.
    #[test]
    fn data_shipped_ahead_cross_a_waiting_read() {
        let (mut x, wire, sent) = ahead(64);
        let mut rx = Run::new();
        assert!(waits(&rx.start(&mut x, 0x02, SLI, 8, &[0; 8])));
        assert!(x.waiting());
        wire.receive(Event::Written {
            command: 0x01,
            data: b"CROSS".to_vec(),
        });
        assert_eq!(x.status(), None);
        assert_eq!(rx.resume(&mut x), Some((END, 0)));
        assert_eq!(rx.bytes(5), b"CROSS");
        // Its announcement ended the other side's Write: no Taken, which
        // would reach the other side after its next command (found with
        // ctc-mainframe-api).
        assert_eq!(
            *sent.lock().unwrap(),
            [Event::Outstanding {
                command: 0x02,
                count: Some(8),
            }]
        );
        // The Read is over: the next one is announced.
        sent.lock().unwrap().clear();
        assert!(waits(&rx.start(&mut x, 0x02, SLI, 4, &[])));
        assert_eq!(
            *sent.lock().unwrap(),
            [Event::Outstanding {
                command: 0x02,
                count: Some(4),
            }]
        );
    }

    /// After a shipped Write has ended, by the other side's Read, by a
    /// halt, or by the other side's halt, a Write that meets a waiting
    /// Read sends its data again.
    #[test]
    fn a_write_after_one_shipped_sends_its_data() {
        for how in ["taken", "halt", "other side's halt"] {
            let (mut x, wire, sent) = ahead(64);
            let mut rx = Run::new();
            assert!(waits(&rx.start(&mut x, 0x01, SLI, 3, b"OLD")), "{how}");
            assert!(x.waiting());
            match how {
                "taken" => {
                    wire.receive(Event::Taken {
                        command: 0x02,
                        count: 3,
                    });
                    assert_eq!(rx.resume(&mut x), Some((END, 0)), "{how}");
                }
                "halt" => {
                    Device::halt(&mut x);
                }
                _ => {
                    wire.receive(Event::Disconnect);
                    assert_eq!(rx.resume(&mut x), Some((END, 0)), "{how}");
                }
            }
            sent.lock().unwrap().clear();
            wire.receive(Event::Outstanding {
                command: 0x02,
                count: Some(3),
            });
            assert_eq!(
                completed(rx.start(&mut x, 0x01, SLI, 3, b"NEW")),
                (END, 0),
                "{how}"
            );
            assert_eq!(
                *sent.lock().unwrap(),
                [Event::Data(b"NEW".to_vec())],
                "{how}"
            );
        }
    }

    /// The other side's Read takes the data shipped ahead, and at once
    /// its next command, a Write with data shipped ahead, comes too (as
    /// XNET's Y side reads the X side's name and then writes its own):
    /// this side's Write still ends, and its next Read takes those data.
    #[test]
    fn taken_and_the_next_command_at_once() {
        let (mut x, wire, sent) = ahead(64);
        let mut rx = Run::new();
        assert!(waits(&rx.start(&mut x, 0x01, 0, 5, b"HOST1")));
        assert!(x.waiting());
        wire.receive(Event::Taken {
            command: 0x02,
            count: 5,
        });
        wire.receive(Event::Written {
            command: 0x01,
            data: b"HOST2".to_vec(),
        });
        assert_eq!(rx.resume(&mut x), Some((END, channel::INCORRECT_LENGTH)));
        sent.lock().unwrap().clear();
        assert_eq!(completed(rx.start(&mut x, 0x02, 0, 5, &[0; 5])), (END, 0));
        assert_eq!(rx.bytes(5), b"HOST2");
        assert_eq!(
            *sent.lock().unwrap(),
            [Event::Taken {
                command: 0x02,
                count: 5,
            }]
        );
    }

    /// A taking that came before this side's halt or the other side's
    /// halt is dropped with the Write: the next Write ships its data and
    /// waits.
    #[test]
    fn a_taking_before_a_halt_is_dropped() {
        for how in ["halt", "other side's halt"] {
            let (mut x, wire, sent) = ahead(64);
            let mut rx = Run::new();
            assert!(waits(&rx.start(&mut x, 0x01, SLI, 3, b"OLD")), "{how}");
            assert!(x.waiting());
            wire.receive(Event::Taken {
                command: 0x02,
                count: 3,
            });
            if how == "halt" {
                Device::halt(&mut x);
            } else {
                wire.receive(Event::Disconnect);
                assert_eq!(rx.resume(&mut x), Some((END, 0)), "{how}");
            }
            sent.lock().unwrap().clear();
            assert!(waits(&rx.start(&mut x, 0x01, SLI, 3, b"NEW")), "{how}");
            assert_eq!(
                *sent.lock().unwrap(),
                [Event::Written {
                    command: 0x01,
                    data: b"NEW".to_vec(),
                }],
                "{how}"
            );
        }
    }

    /// An engine that does not give the count: a Write ships what it can
    /// look at, up to the link's most; a Read of data shipped ahead tells
    /// the most a count can be.
    #[test]
    fn data_shipped_ahead_without_a_count() {
        use ferrite_ccw::DataTransfer;
        struct NoCount(Vec<u8>, Vec<u8>);
        impl DataTransfer for NoCount {
            fn fetch(&mut self, buf: &mut [u8]) -> usize {
                let n = buf.len().min(self.0.len());
                buf[..n].copy_from_slice(&self.0[..n]);
                self.0.drain(..n);
                n
            }
            fn store(&mut self, data: &[u8]) -> usize {
                self.1.extend_from_slice(data);
                data.len()
            }
            fn peek(&self, buf: &mut [u8]) -> usize {
                let n = buf.len().min(self.0.len());
                buf[..n].copy_from_slice(&self.0[..n]);
                n
            }
        }
        let (mut x, wire, sent) = ahead(64);
        assert_eq!(
            x.execute(0x01, &mut NoCount(b"ABCDE".to_vec(), Vec::new())),
            0
        );
        assert_eq!(
            std::mem::take(&mut *sent.lock().unwrap()),
            [Event::Written {
                command: 0x01,
                data: b"ABCDE".to_vec(),
            }]
        );
        Device::halt(&mut x);
        sent.lock().unwrap().clear();
        wire.receive(Event::Written {
            command: 0x01,
            data: b"XY".to_vec(),
        });
        let mut read = NoCount(Vec::new(), Vec::new());
        assert_eq!(x.execute(0x02, &mut read), END);
        assert_eq!(read.1, b"XY");
        assert_eq!(
            *sent.lock().unwrap(),
            [Event::Taken {
                command: 0x02,
                count: usize::from(u16::MAX),
            }]
        );
    }

    /// Blocks back to back over CTCE: the next frame of the other side comes
    /// before this side's channel has asked what became of its command.
    #[test]
    fn the_next_command_leaves_a_block_that_has_come() {
        let written = |data: &[u8]| Event::Written {
            command: 0x01,
            data: data.to_vec(),
        };
        let read = |count| Event::Outstanding {
            command: 0x02,
            count: Some(count),
        };
        // The Read's block, then the next Write's.
        let (mut x, wire, sent) = ahead(64);
        let mut rx = Run::new();
        assert!(waits(&rx.start(&mut x, 0x02, SLI, 3, &[0; 3])));
        assert!(x.waiting());
        wire.receive(written(b"ONE"));
        wire.receive(written(b"TWO"));
        // The Read has its block: it is not announced again.
        assert_eq!(wire.greeting(), [Event::Extended(false)]);
        assert_eq!(rx.resume(&mut x), Some((END, 0)));
        assert_eq!(rx.bytes(3), b"ONE");
        assert_eq!(x.status(), Some(unit::ATTENTION));
        sent.lock().unwrap().clear();
        assert_eq!(completed(rx.start(&mut x, 0x02, SLI, 3, &[0; 3])), (END, 0));
        assert_eq!(rx.bytes(3), b"TWO");
        assert_eq!(
            *sent.lock().unwrap(),
            [Event::Taken {
                command: 0x02,
                count: 3,
            }]
        );
        // The Read that takes the Write, then the next Read.
        let (mut x, wire, sent) = ahead(64);
        let mut rx = Run::new();
        assert!(waits(&rx.start(&mut x, 0x01, SLI, 3, b"ONE")));
        assert!(x.waiting());
        wire.receive(read(3));
        wire.receive(read(4));
        // A new connection carries the block again: it may not have arrived.
        assert_eq!(wire.greeting(), [Event::Extended(false), written(b"ONE")]);
        assert_eq!(rx.resume(&mut x), Some((END, 0)));
        sent.lock().unwrap().clear();
        assert_eq!(completed(rx.start(&mut x, 0x01, SLI, 3, b"TWO")), (END, 0));
        assert_eq!(*sent.lock().unwrap(), [Event::Data(b"TWO".to_vec())]);
    }

    /// A Read or Write that has moved its data has ended on both sides: a
    /// halt or reset of the other side after it leaves it so, and shows in
    /// the sense byte of the next command.
    #[test]
    fn a_halt_after_the_data_leaves_the_command() {
        for (extended, end) in [
            (false, Event::Disconnect),
            (true, Event::Disconnect),
            (true, Event::Reset),
        ] {
            for write in [false, true] {
                let (mut x, wire, _) = ahead(64);
                let mut rx = Run::new();
                if extended {
                    assert_eq!(completed(rx.start(&mut x, 0xC3, SLI, 1, &[])), (END, 0));
                }
                if write {
                    assert!(waits(&rx.start(&mut x, 0x01, SLI, 3, b"ONE")));
                    assert!(x.waiting());
                    wire.receive(Event::Taken {
                        command: 0x02,
                        count: 3,
                    });
                } else {
                    assert!(waits(&rx.start(&mut x, 0x02, SLI, 3, &[0; 3])));
                    assert!(x.waiting());
                    wire.receive(Event::Written {
                        command: 0x01,
                        data: b"ONE".to_vec(),
                    });
                }
                wire.receive(end.clone());
                let what = format!("extended {extended}, write {write}, {end:?}");
                assert_eq!(rx.resume(&mut x), Some((END, 0)), "{what}");
                if !write {
                    assert_eq!(rx.bytes(3), b"ONE", "{what}");
                }
                if extended {
                    let next = completed(rx.start(&mut x, 0x02, SLI, 3, &[0; 3]));
                    assert_eq!(next, (unit::UNIT_CHECK, 0), "{what}");
                }
            }
        }
    }
}
