//! A pair of addresses that carries byte streams between the program and
//! TCP partners, as Hercules' CTCT does (D76). CTCT has no manual: its
//! behaviour is that of a black-box recording of Hercules' CTCT, cited as
//! [REC] (docs/recordings.md): our own channel programs on SDL Hercules
//! 4.9.1 against a TCP peer per address. TK5 configures its MVSDDT pair
//! 610/611 so.
//!
//! - It is not an adapter: there is no matching and no attention. Each
//!   address has a TCP connection of its own, and both addresses behave
//!   alike ([REC]): the program writes CTCI's blocks ([`crate::ctci`]) to
//!   an address's connection and reads the stream that comes on it in
//!   blocks of the same format. MVSDDT reads on the even address (610)
//!   and writes on the odd one (611), README.NETWORKING's "even read, odd
//!   write address".
//! - A Write (every code ending in binary 01) takes its whole count and
//!   walks the block as CTCI's Write does ([REC]): the payloads of its
//!   segments go to the address's connection back to back, with nothing of
//!   the segment headers; hwType and the reserved halfword are not looked
//!   at; a segment of 6 bytes passes and sends nothing; a payload longer
//!   than `bufsize` goes whole. A count under 2 or under hwOffset, a
//!   segment length under 6 and a segment past hwOffset end it with unit
//!   check.
//! - Before the address's first connection a Write ends with unit check
//!   and a Read waits. When the partner closes the connection, a Read that
//!   waits ends at once with [`EMPTY_BLOCK`], and so does every Read until
//!   the next connection; the first Write after the close ends normally,
//!   its data lost, later ones with unit check. When the connection is
//!   reset or fails, a Read that waits ends with unit check, later Reads
//!   get [`EMPTY_BLOCK`], and Writes end with unit check ([REC]). What the
//!   stream held is dropped then (a model choice). A new connection (the
//!   host's side listens again) ends that state, but not for a Read that
//!   waited when the old one ended. A Write with nothing to send ends
//!   normally.
//! - A Read (codes ending in binary 10, and X'0C') completes only when the
//!   address's `bufsize` bytes of its stream are there; data that came
//!   before it is kept for it. It takes the next `bufsize` bytes as one
//!   block: hwOffset = `bufsize` + 8, one segment of `bufsize` + 6 with
//!   type X'0800' and X'0000', the bytes, then X'0000', `bufsize` + 10
//!   bytes in all ([REC]). A count shorter than the block takes its first
//!   bytes and the rest is lost, incorrect length unless suppressed; a Read
//!   data-chained to another carries the block on into it, as on CTCI (N12,
//!   N13).
//! - Hercules' oddities, kept as model choices (H49): HALT I/O and HALT
//!   DEVICE on a Read that waits are refused (cc 2,
//!   [`Device::refuses_halt`]); the Read goes on and ends with status zero
//!   when its data has come. Sense X'04' ends with unit check, its count
//!   taken and storage left as it is, as the other sense codes ([REC]).
//! - Not modelled (N13): Hercules ends a Read that waits on one address
//!   with status zero when a command comes on the other one, but only the
//!   first time in a run; later the third command or refused halt ends it
//!   ([REC]). A Read here waits for its data; data, the end of the
//!   connection, a system reset or CLEAR I/O end it.
//! - Other commands ([REC]): No-op X'03' transfers nothing; Sense X'14'
//!   and X'34' transfer nothing; Sense ID X'E4' gives [`SENSE_ID`]; X'43',
//!   and the sense codes but X'14', X'34' and X'E4', take their whole count
//!   and end with unit check (X'04', X'24', X'44', X'64' recorded); the
//!   other control codes take their count and end normally.
//! - A system reset ends a Read that waits without an interruption; the
//!   streams stay.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use std::time::Instant;

use ferrite_ccw::{DataTransfer, Device, unit};

use crate::ctci::{IP_TYPE, SEGMENT_HEADER, take, walk};
pub use crate::ctci::{Report, SENSE_ID, Signal};

const END: u8 = unit::CHANNEL_END | unit::DEVICE_END;

/// The default of `bufsize`, Hercules' and TK5's ([REC]).
pub const DEFAULT_BUFSIZE: usize = 1024;

/// The largest `bufsize`: its block's hwOffset, `bufsize` + 8, is a
/// halfword.
pub const MAX_BUFSIZE: usize = 0xFFFF - 8;

/// The bytes of a stream held for the address's Reads; the host's side
/// reads no more from its connection until a Read takes some
/// ([`Link::room`]). At least two blocks of the largest `bufsize`.
pub const STREAM_LIMIT: usize = 1 << 17;

/// The block of every Read once the partner has closed the connection
/// ([REC]): hwOffset 8, one segment of 6 bytes, X'0000'.
pub const EMPTY_BLOCK: [u8; 10] = [0x00, 0x08, 0x00, 0x06, 0x08, 0x00, 0x00, 0x00, 0x00, 0x00];

/// The host's side of one address: its TCP connection.
pub trait Link: Send + Sync {
    /// Bytes the program wrote, for the stream; false if the connection
    /// has just gone. It must not wait.
    fn send(&self, bytes: &[u8]) -> bool;
    /// The address's stream has room again after [`Pair::deliver`] took
    /// less than it was given.
    fn room(&self) {}
    /// The run ends: waits until `until` for the bytes sent to have gone
    /// out on the connection; the bytes not sent then.
    fn unsent(&self, _until: Instant) -> usize {
        0
    }
}

/// An address's connection, as its commands see it ([REC]).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Conn {
    /// None yet: Writes end with unit check, Reads wait.
    #[default]
    Never,
    Up,
    /// The partner closed it: Reads give [`EMPTY_BLOCK`]; the first Write
    /// ends normally (`wrote` after it), later ones with unit check.
    Closed {
        wrote: bool,
    },
    /// Reset or failed: Reads give [`EMPTY_BLOCK`], Writes unit check.
    Reset,
}

/// One address of the pair: its stream and its outstanding Read.
#[derive(Debug, Default)]
struct Side {
    /// The bytes that came on the address's connection.
    stream: VecDeque<u8>,
    /// The host's side was given less room than it had bytes: it is told
    /// when there is room.
    refused: bool,
    /// A Read waits.
    armed: bool,
    /// A halt was refused while the Read waited: it ends with status zero
    /// (H49).
    halted: bool,
    /// The connection was lost while the Read waited, by a reset (true) or
    /// a close: it ends with unit check or [`EMPTY_BLOCK`], also if a new
    /// connection comes before the channel asks again.
    ended: Option<bool>,
    conn: Conn,
}

impl Side {
    /// The Read is over: what it had outstanding goes; the stream stays.
    fn disarm(&mut self) {
        self.armed = false;
        self.halted = false;
        self.ended = None;
    }

    fn lost(&self) -> bool {
        matches!(self.conn, Conn::Closed { .. } | Conn::Reset)
    }
}

/// The pair's state, which both addresses and the host's sides share.
pub struct Pair {
    sides: Mutex<[Side; 2]>,
    bufsize: [usize; 2],
    signal: Signal,
    links: [OnceLock<Box<dyn Link>>; 2],
    report: Option<Report>,
}

impl std::fmt::Debug for Pair {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Pair")
            .field("sides", &self.sides)
            .field("bufsize", &self.bufsize)
            .finish_non_exhaustive()
    }
}

impl Pair {
    /// A pair whose even and odd address's Reads take `bufsize` bytes
    /// each (1 to [`MAX_BUFSIZE`]), whose devices signal their I/O system
    /// with `signal` when a Read that waits can go on, and that tells
    /// `report` of a block not valid.
    pub fn new(bufsize: [usize; 2], signal: Signal, report: Option<Report>) -> Arc<Self> {
        for b in bufsize {
            assert!((1..=MAX_BUFSIZE).contains(&b), "bufsize {b}");
        }
        Arc::new(Self {
            sides: Mutex::new([Side::default(), Side::default()]),
            bufsize,
            signal,
            links: [OnceLock::new(), OnceLock::new()],
            report,
        })
    }

    /// The connection of the even (`odd` false) or odd address. Set once;
    /// until it is set, the address has no connection.
    pub fn connect(&self, odd: bool, link: Box<dyn Link>) {
        let _ = self.links[usize::from(odd)].set(link);
    }

    /// The device with the number `number`: the even or odd address by its
    /// last bit.
    pub fn device(self: &Arc<Self>, number: u16) -> Ctct {
        Ctct {
            number,
            side: usize::from(number & 1),
            pair: Arc::clone(self),
            accepted: false,
        }
    }

    fn sides(&self) -> MutexGuard<'_, [Side; 2]> {
        self.sides.lock().unwrap()
    }

    /// Bytes that came on the connection of the even (`odd` false) or odd
    /// address, for its Reads: the number of them taken, up to
    /// [`STREAM_LIMIT`] held. The rest is given back, and the link is told
    /// when there is room.
    pub fn deliver(&self, odd: bool, bytes: &[u8]) -> usize {
        let at = usize::from(odd);
        let (n, wake) = {
            let mut sides = self.sides();
            let s = &mut sides[at];
            let n = bytes.len().min(STREAM_LIMIT - s.stream.len());
            s.stream.extend(&bytes[..n]);
            if n < bytes.len() {
                s.refused = true;
            }
            (n, n > 0 && s.armed && s.stream.len() >= self.bufsize[at])
        };
        if wake {
            (self.signal)();
        }
        n
    }

    /// The bytes held for the Reads of the even (`odd` false) or odd
    /// address.
    pub fn buffered(&self, odd: bool) -> usize {
        self.sides()[usize::from(odd)].stream.len()
    }

    /// The address has a connection (again): its commands go to it.
    pub fn up(&self, odd: bool) {
        self.sides()[usize::from(odd)].conn = Conn::Up;
    }

    /// The address's connection is gone: closed by the partner, or reset
    /// or failed (`reset`). A Read that waits ends ([REC]); what the
    /// stream held is dropped.
    pub fn lost(&self, odd: bool, reset: bool) {
        let wake = {
            let mut sides = self.sides();
            let s = &mut sides[usize::from(odd)];
            s.conn = if reset {
                Conn::Reset
            } else {
                Conn::Closed { wrote: false }
            };
            s.stream.clear();
            s.refused = false;
            if s.armed {
                // Its first loss is the Read's.
                s.ended.get_or_insert(reset);
            }
            s.armed
        };
        if wake {
            (self.signal)();
        }
    }

    fn send(&self, side: usize, bytes: &[u8]) -> bool {
        self.links[side].get().is_some_and(|l| l.send(bytes))
    }
}

/// One address of the pair.
#[derive(Debug)]
pub struct Ctct {
    number: u16,
    /// 0 the even address, 1 the odd one.
    side: usize,
    pair: Arc<Pair>,
    /// The last command was accepted to wait: the channel's first question
    /// is answered so, even if its data has come meanwhile (the signal
    /// makes the channel ask again).
    accepted: bool,
}

/// The commands, by their code ([REC]).
#[derive(Clone, Copy, Debug)]
enum Command {
    Write,
    Read,
    NoOp,
    Control,
    /// Sense X'14' and X'34': nothing transferred.
    Nothing,
    SenseId,
    Reject,
}

fn decode(code: u8) -> Command {
    match code {
        0x03 => Command::NoOp,
        0x14 | 0x34 => Command::Nothing,
        0xE4 => Command::SenseId,
        0x43 => Command::Reject,
        c if c & 3 == 1 => Command::Write,
        c if c & 3 == 2 || c & 0x0F == 0x0C => Command::Read,
        c if c & 3 == 3 => Command::Control,
        _ => Command::Reject,
    }
}

impl Ctct {
    /// The block of the next `bufsize` bytes of `stream`.
    fn block(&self, stream: &mut VecDeque<u8>) -> Vec<u8> {
        let n = self.pair.bufsize[self.side];
        let mut b = Vec::with_capacity(n + 10);
        b.extend_from_slice(&((n + 8) as u16).to_be_bytes());
        b.extend_from_slice(&((n + SEGMENT_HEADER) as u16).to_be_bytes());
        b.extend_from_slice(&IP_TYPE);
        b.extend_from_slice(&[0, 0]);
        b.extend(stream.drain(..n));
        b.extend_from_slice(&[0, 0]);
        b
    }

    fn read(&mut self, data: &mut dyn DataTransfer) -> u8 {
        let me = self.side;
        let mut sides = self.pair.sides();
        if sides[me].ended == Some(true) {
            sides[me].disarm();
            return END | unit::UNIT_CHECK;
        }
        if sides[me].ended.is_some() || sides[me].lost() {
            sides[me].disarm();
            drop(sides);
            data.store(&EMPTY_BLOCK);
            return END;
        }
        if sides[me].stream.len() < self.pair.bufsize[me] {
            sides[me].armed = true;
            self.accepted = true;
            return 0;
        }
        let halted = sides[me].halted;
        sides[me].disarm();
        let block = self.block(&mut sides[me].stream);
        let refused = std::mem::take(&mut sides[me].refused);
        drop(sides);
        if refused && let Some(l) = self.pair.links[me].get() {
            l.room();
        }
        data.store(&block);
        if halted { 0 } else { END }
    }

    fn write(&mut self, data: &mut dyn DataTransfer) -> u8 {
        let count = data.count().unwrap_or(0xFFFF).min(1 << 20);
        let mut block = vec![0u8; count];
        let n = data.fetch_up_to(&mut block);
        block.truncate(n);
        let mut out = Vec::new();
        let walked = walk(&block, true, |p| out.extend_from_slice(p));
        let ending = if out.is_empty() { END } else { self.send(&out) };
        match walked {
            Err(why) => {
                if let Some(r) = &self.pair.report {
                    r(self.number, why);
                }
                END | unit::UNIT_CHECK
            }
            Ok(()) => ending,
        }
    }

    /// The payloads of a Write to the connection: the Write's ending by
    /// the connection's state ([REC]).
    fn send(&self, out: &[u8]) -> u8 {
        let conn = {
            let mut sides = self.pair.sides();
            let s = &mut sides[self.side];
            let conn = s.conn;
            if conn == (Conn::Closed { wrote: false }) {
                s.conn = Conn::Closed { wrote: true };
            }
            conn
        };
        match conn {
            // Sent; or lost with a connection that has just gone, which
            // the host's side tells the pair next.
            Conn::Up => {
                self.pair.send(self.side, out);
                END
            }
            Conn::Closed { wrote: false } => END,
            Conn::Never | Conn::Closed { wrote: true } | Conn::Reset => END | unit::UNIT_CHECK,
        }
    }
}

impl Device for Ctct {
    /// What the program wrote goes to the partner before the run
    /// ends.
    fn drain(&mut self, until: Instant) -> usize {
        self.pair.links[self.side]
            .get()
            .map_or(0, |l| l.unsent(until))
    }

    fn execute(&mut self, code: u8, data: &mut dyn DataTransfer) -> u8 {
        self.accepted = false;
        match decode(code) {
            Command::Write => self.write(data),
            Command::Read => self.read(data),
            Command::NoOp | Command::Nothing => END,
            Command::Control => {
                take(data);
                END
            }
            Command::SenseId => {
                data.store(&SENSE_ID);
                END
            }
            Command::Reject => {
                take(data);
                END | unit::UNIT_CHECK
            }
        }
    }

    /// Right after a Read is accepted: it waits. Then: until its data has
    /// come.
    fn waiting(&mut self) -> bool {
        if std::mem::take(&mut self.accepted) {
            return true;
        }
        let sides = self.pair.sides();
        let me = &sides[self.side];
        me.armed
            && me.ended.is_none()
            && !me.lost()
            && me.stream.len() < self.pair.bufsize[self.side]
    }

    /// H49: a Read that waits refuses the halt and remembers it.
    fn refuses_halt(&mut self) -> bool {
        let mut sides = self.pair.sides();
        let me = &mut sides[self.side];
        if me.armed {
            me.halted = true;
            return true;
        }
        false
    }

    fn halt(&mut self) -> u8 {
        self.accepted = false;
        self.pair.sides()[self.side].disarm();
        END
    }

    fn reset(&mut self) {
        self.accepted = false;
        self.pair.sides()[self.side].disarm();
    }
}

#[cfg(test)]
mod tests;
