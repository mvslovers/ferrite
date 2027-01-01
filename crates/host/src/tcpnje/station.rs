//! The far station of a TCPNJE line: what it puts on the guest's line for
//! the guest's turns, and what of them it sends over the wire, as
//! Hercules' TCPNJE does ([REC]). Pure: the times are given in
//! milliseconds, the connections are the caller's.
//!
//! The guest's line characters fall into turns ([`Parser`]): SOH ENQ,
//! DLE ACK 0, ENQ, NAK, EOT, or a transmission (a block). Each turn after
//! which the guest reads gets one answer on its line, as from a BSC
//! station:
//!
//! - a record from the network, if one is there or comes;
//! - else, after a block of the guest once the link is signed on, the
//!   empty transmission [`EMPTY`]: at once, or for the first block after
//!   an idle turn after [`REPLY_WAIT`] (D184);
//! - else, after [`IDLE`], the empty transmission once signed on, DLE NAK
//!   before ([`NO`]);
//! - after a lost connection, DLE NAK at once to the next turn, and to
//!   each turn after it a signoff made up by the station ([`SIGNOFF`]),
//!   at once, until the guest's SOH ENQ, its signoff or a reset of the
//!   line (D181, as Hercules does, [REC] 2). A new connection
//!   ends the repeated signoffs, but what the loss still owes the guest
//!   comes first, before the partner's records: the DLE NAK if the guest
//!   has not read it, then one signoff if it has read none since (D182,
//!   as Hercules does).
//!
//! A record of the partner that the guest gave up without a Read, as it
//! wrote first or halted its Read, is the answer to its next turn again
//! ([`Station::became`]): a partner on a real line would repeat it. One
//! that the guest read and answered with NAK is lost, as NJE over TCP does
//! not repeat a record, and the operator is told ([`Action::Refused`]).
//!
//! This side connects at the guest's SOH ENQ. After a connect that failed
//! the next one waits ([`REDIAL`], doubled after each failure up to
//! [`REDIAL_MAX`]); a SOH ENQ meanwhile connects nothing and gets DLE NAK
//! after [`IDLE`]. NJE38 writes its next SOH ENQ as soon as it has read
//! the NAK, so without the wait a partner that refuses is dialled many
//! times a second.
//!
//! Before the signon is complete the guest's SOH ENQ, DLE ACK 0 and blocks
//! but null blocks go over the wire as records at once. On a connection the
//! partner opened, the guest's SOH ENQ does not cross until the guest has
//! read a record of the partner: the partner's first record is the answer
//! to it. That record is SOH ENQ from NJE38 behind Hercules' TCPNJE, and
//! SYN NAK from RSCS, which waits for this side's SOH ENQ then ([REC] 3).
//! SYN NAK reaches the guest as DLE NAK ([`NO`]). On either kind of
//! connection no SOH ENQ crosses while a record of the partner waits to be
//! read: the guest reads that record instead. Once signed on (the signon
//! record J has crossed: the guest has sent it, or read the partner's) its
//! DLE ACK 0, ENQ and NAK do not cross; its blocks cross at once, each in a
//! block of the wire of its own (D180; D184), as the 2703 puts a block on
//! the line as it is written; Hercules keeps them until the guest's next
//! DLE ACK 0 or null block (H165) and sends those in one (H164). A null
//! block ([`is_null`]: BCB, FCS and RCB X'00' alone; RSCS answers so while
//! it has nothing to send, about 24 times a second on a live link) does not
//! cross, signed on or not, and the first block that crosses after it has
//! its BCB of type X'80' made X'A0', the reset, with the count of the block
//! after it, so that the partner does not miss the counts of the null
//! blocks ([`resync`]). Hercules' TCPNJE does all three ([REC] 2, with
//! RSCS's pattern), before the signon too (RSCS's null block of the old
//! session after the partner opened the link anew).

use std::collections::VecDeque;
use std::ops::Range;

use ferrite_devices::ibm2703::Turned;
use ferrite_devices::ibm2703::bsc::ebcdic::*;

use super::held::Place;

/// How long the station lets a turn wait for a record from the network
/// before it answers itself, in milliseconds: Hercules answers after 2.9
/// to 3.0 seconds ([REC] 2); the station answers earlier, so that the
/// 2703's own receive timer of 3 seconds ([`RECEIVE`]) never runs out
/// first on a link that is up (a model choice).
///
/// [`RECEIVE`]: ferrite_devices::ibm2703::bsc::RECEIVE
pub const IDLE: u64 = 2_500;

/// How long after a turn of the guest a program is taken to drive the
/// line, in milliseconds ([`Station::driven`]): NJE38 writes its next
/// turn as soon as it has read the answer to the last, which comes after
/// [`IDLE`] at the latest.
pub const DRIVEN: u64 = 2 * IDLE;

/// The empty transmission the station makes up: DLE STX, BCB X'90', FCS
/// X'8FCF', RCB X'00' ([REC] 2).
pub const EMPTY: [u8; 6] = [DLE, STX, 0x90, 0x8F, 0xCF, 0x00];

/// The signoff the station makes up after a lost connection: DLE STX,
/// BCB X'90', FCS X'8FCF', RCB X'F0', SRCB X'C2', X'00' ([REC] 2).
pub const SIGNOFF: [u8; 8] = [DLE, STX, 0x90, 0x8F, 0xCF, 0xF0, 0xC2, 0x00];

/// The station's negative answer, DLE NAK, as Hercules' guest gets it
/// ([REC] 2: `10 3D`, the whole count of NJE38's Read of 2 bytes). The
/// 2703 ends a Read between blocks at DLE with an ending character
/// ([2703] p. 58).
pub const NO: [u8; 2] = [DLE, NAK];

/// SOH ENQ, the start of the handshake.
pub const SOH_ENQ: [u8; 2] = [SOH, ENQ];

/// SYN NAK, as a record of the wire: what RSCS sends first on a
/// connection it opened, and waits 60 seconds for the answer ([REC] 3).
pub const SYN_NAK: [u8; 2] = [SYN, NAK];

/// How long this side's next connect waits after one that failed, in
/// milliseconds; doubled after each further failure (a model choice:
/// Hercules connects once and then only listens, [REC] 2).
pub const REDIAL: u64 = 5_000;

/// The longest wait between two connects of this side, in milliseconds.
pub const REDIAL_MAX: u64 = 60_000;

/// DLE ACK 0.
pub const DLE_ACK0: [u8; 2] = [DLE, ACK0];

/// How long the answer to the guest's first block after an idle turn (a
/// null block or DLE ACK 0 that the empty transmission answered) waits
/// for a record of the partner, in milliseconds of real time, before it
/// is the empty transmission (D184 Q2). RSCS asks another node with a
/// command block after a quiet time and waits 2 seconds after an empty
/// answer before its next turn; a reply that comes within this wait
/// answers the command's own turn. A stream of blocks (a file) is
/// answered at once after its first. Far inside the 2703's receive timer
/// of 3 seconds; a performance choice (N86): Hercules' TCPNJE, as a
/// remote station on a real line, answers at once.
pub const REPLY_WAIT: u64 = 250;

/// A turn of the guest: what it sends before it reads.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Turn {
    /// SOH ENQ.
    SohEnq,
    /// DLE ACK 0 (or DLE ACK 1).
    Ack0,
    /// ENQ.
    Enq,
    /// NAK.
    Nak,
    /// EOT or DLE EOT.
    Eot,
    /// A transmission, as the wire carries it: from SOH, STX or DLE STX
    /// to the last byte before its ending (ETB, ETX, DLE ETB, DLE ETX),
    /// without SYN, and in transparent text without the doubling of DLE.
    Block(Vec<u8>),
}

/// Splits the guest's line characters into turns. What does not make a
/// turn yet is kept for the characters that follow.
#[derive(Debug, Default)]
pub struct Parser {
    pending: Vec<u8>,
}

impl Parser {
    /// The turns that `characters` complete.
    pub fn feed(&mut self, characters: &[u8]) -> Vec<Turn> {
        self.pending.extend_from_slice(characters);
        let mut turns = Vec::new();
        let mut i = 0;
        let b = std::mem::take(&mut self.pending);
        while i < b.len() {
            let (took, turn) = match b[i] {
                SYN => (1, None),
                SOH if b.get(i + 1) == Some(&ENQ) => (2, Some(Turn::SohEnq)),
                SOH | STX => match plain(&b[i..]) {
                    Some(r) => r,
                    None => break,
                },
                DLE => match b.get(i + 1) {
                    None => break,
                    Some(&(ACK0 | ACK1)) => (2, Some(Turn::Ack0)),
                    Some(&EOT) => (2, Some(Turn::Eot)),
                    Some(&STX) => match transparent(&b[i..]) {
                        Some(r) => r,
                        None => break,
                    },
                    Some(_) => (1, None),
                },
                ENQ => (1, Some(Turn::Enq)),
                NAK => (1, Some(Turn::Nak)),
                EOT => (1, Some(Turn::Eot)),
                _ => (1, None),
            };
            turns.extend(turn);
            i += took;
        }
        self.pending = b[i..].to_vec();
        turns
    }

    /// Drops what was kept (a new call).
    pub fn clear(&mut self) {
        self.pending.clear();
    }
}

/// A block of text from SOH or STX: the characters it takes and its turn
/// (ENQ in it: the block is given up, a turn ENQ); `None` before its end.
fn plain(b: &[u8]) -> Option<(usize, Option<Turn>)> {
    let end = b.iter().position(|&c| matches!(c, ETB | ETX | ENQ))?;
    let turn = if b[end] == ENQ {
        Turn::Enq
    } else {
        Turn::Block(b[..end].iter().copied().filter(|&c| c != SYN).collect())
    };
    Some((end + 1, Some(turn)))
}

/// Transparent text from DLE STX: DLE DLE is one DLE, DLE SYN is dropped,
/// DLE ETB and DLE ETX end it, DLE ENQ gives it up (a turn ENQ); `None`
/// before its end.
fn transparent(b: &[u8]) -> Option<(usize, Option<Turn>)> {
    let mut record = vec![DLE, STX];
    let mut i = 2;
    loop {
        let c = *b.get(i)?;
        if c != DLE {
            record.push(c);
            i += 1;
            continue;
        }
        let f = *b.get(i + 1)?;
        i += 2;
        match f {
            DLE => record.push(DLE),
            SYN => {}
            ETB | ETX => return Some((i, Some(Turn::Block(record)))),
            ENQ => return Some((i, Some(Turn::Enq))),
            _ => {
                record.push(DLE);
                record.push(f);
            }
        }
    }
}

/// A record of the wire as characters on the guest's line: transparent
/// text with DLE doubled and DLE ETB after it, a block of text with ETB
/// after it, a control sequence as it is; but SYN NAK as DLE NAK. The
/// 2703 does not give the guest a SYN, so SYN NAK would be a Read of one
/// byte, which NJE38 takes for an I/O error; DLE NAK is the negative
/// answer it knows ([`NO`]). Hercules' guest reads `32 3D` ([REC] 3).
pub fn on_the_line(record: &[u8]) -> Vec<u8> {
    match record {
        [SYN, NAK] => NO.to_vec(),
        [DLE, STX, data @ ..] => {
            let mut out = vec![DLE, STX];
            for &c in data {
                if c == DLE {
                    out.push(DLE);
                }
                out.push(c);
            }
            out.extend_from_slice(&[DLE, ETB]);
            out
        }
        [SOH | STX, ..] if record != SOH_ENQ => {
            let mut out = record.to_vec();
            out.push(ETB);
            out
        }
        _ => record.to_vec(),
    }
}

/// The record's RCB and SRCB, if it is transparent text of NJE (DLE STX,
/// BCB, FCS of two bytes, RCB, SRCB).
fn rcb(record: &[u8]) -> Option<(u8, u8)> {
    match record {
        [DLE, STX, _, _, _, r, s, ..] => Some((*r, *s)),
        _ => None,
    }
}

/// Whether `record` is NJE's signon record J (RCB X'F0', SRCB X'D1').
pub fn is_j(record: &[u8]) -> bool {
    rcb(record) == Some((0xF0, 0xD1))
}

/// Whether `record` is NJE's signoff record (RCB X'F0', SRCB X'C2').
pub fn is_signoff(record: &[u8]) -> bool {
    rcb(record) == Some((0xF0, 0xC2))
}

/// Whether `record` is a null block of NJE: transparent text with BCB,
/// FCS and the RCB X'00' that ends a block, and no record.
pub fn is_null(record: &[u8]) -> bool {
    matches!(record, [DLE, STX, _, _, _, 0x00])
}

/// Whether `record` is a transmission of text, not a control sequence.
fn is_block(record: &[u8]) -> bool {
    matches!(record, [DLE, STX, ..] | [SOH | STX, ..]) && record != SOH_ENQ
}

/// The block that crosses first after a null block was not sent: a BCB of
/// type X'80' (a count checked by the partner) becomes X'A0', the reset
/// of the partner's count, with the count of the block after this one
/// (Hercules sends block X'83' after a null block as X'A4'). Other types
/// (bypass X'90', a reset already) are left.
pub fn resync(record: &mut [u8]) {
    if let [DLE, STX, bcb, ..] = record
        && *bcb & 0xF0 == 0x80
    {
        *bcb = 0xA0 | (bcb.wrapping_add(1) & 0x0F);
    }
}

/// What the station does.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Action {
    /// These characters go on the guest's line.
    Line(Vec<u8>),
    /// These records go over the wire, in order, each in a block of its
    /// own ([`super::wire::blocks`], D180).
    Send(Vec<Vec<u8>>),
    /// Connect to the partner (and open the link).
    Connect,
    /// Close the connection.
    Close,
    /// The guest answered a transmission of the partner of this length
    /// with NAK: "the previous block was received in error and the
    /// receiver is ready to accept a retransmission of the erroneous
    /// block" (GA27-3004-2 p. 13). It does not come again, so it is lost.
    Refused(usize),
}

/// Where the link's signon is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Phase {
    /// Before the signon record J has crossed.
    Signon,
    /// Signed on.
    Data,
}

/// The connection.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Link {
    /// None.
    Down,
    /// This side is connecting.
    Connecting,
    /// There, opened by this side (`active`) or the partner.
    Up { active: bool },
}

/// A turn that waits for its answer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Waiting {
    /// When the station answers it itself ([`IDLE`] after the turn, or
    /// [`REPLY_WAIT`]).
    due: u64,
    /// The station's answer is the empty transmission (signed on), not
    /// NAK.
    signed_on: bool,
    /// A null block or DLE ACK 0: the empty transmission as its answer
    /// leaves the line idle.
    idle: bool,
}

/// The far station.
#[derive(Debug)]
pub struct Station {
    link: Link,
    phase: Phase,
    /// The records from the network, for the guest.
    incoming: VecDeque<(Vec<u8>, Option<Place>)>,
    /// A record of them given as the last answer, whose place on the line
    /// is not yet told ([`Self::placed`]).
    given: Option<Vec<u8>>,
    /// The answers given, with their places on the line, of which it is
    /// not yet known whether the guest has read them ([`Self::became`]);
    /// none for one of the station's own.
    placed: VecDeque<(Range<u64>, Option<Vec<u8>>)>,
    /// The record of the partner that the guest read last, if it was the
    /// last answer it read and no turn has come since.
    read: Option<Vec<u8>>,
    /// The guest's turn that waits for its answer.
    waiting: Option<Waiting>,
    /// The guest's SOH ENQ waits for this side's connection.
    soh_enq: bool,
    /// After a lost connection: 3, the next answer is DLE NAK; 2, the
    /// next one the made-up signoff; 1, a signoff was given, and each
    /// answer is one more while there is no connection (D181). A new
    /// connection keeps 3 and 2, and after the signoff they owe ends
    /// at 0 (D182).
    after_loss: u8,
    /// The connection was lost and the guest has not signed off nor
    /// begun again: the side listens, driven or not (D181).
    lost: bool,
    /// The partner is gone, and what it sent before is given first: the
    /// guest learns of the loss at its first turn for which no record is
    /// left.
    left: bool,
    /// The guest has read a record of the partner on this connection.
    heard: bool,
    /// This side connects again not before this time, and the wait after
    /// the next failure.
    redial: (u64, u64),
    /// When the guest's last turn came.
    turned: Option<u64>,
    /// The guest signed off: no program drives the line until its next
    /// SOH ENQ.
    off: bool,
    /// A null block of the guest was not sent: the next block that
    /// crosses resets the partner's count ([`resync`]).
    dropped: bool,
    /// The guest's last turn was a null block or DLE ACK 0 that the empty
    /// transmission answered: the answer to its next block waits
    /// [`REPLY_WAIT`] for the partner (D184).
    idle: bool,
}

impl Default for Station {
    fn default() -> Self {
        Self::new()
    }
}

impl Station {
    /// A station without a connection.
    pub fn new() -> Self {
        Self {
            link: Link::Down,
            phase: Phase::Signon,
            incoming: VecDeque::new(),
            given: None,
            placed: VecDeque::new(),
            read: None,
            waiting: None,
            soh_enq: false,
            after_loss: 0,
            lost: false,
            left: false,
            heard: false,
            redial: (0, REDIAL),
            turned: None,
            off: false,
            dropped: false,
            idle: false,
        }
    }

    /// Whether a program drives the guest's line at `now`: a turn of it
    /// waits for its answer, or its last turn came less than [`DRIVEN`]
    /// ago; not from its signoff to its next SOH ENQ, as a program that
    /// signs off is one that stops (NJE38 at its stop command; RSCS, its
    /// link started again, connected a tenth of a second later, [REC] 3).
    /// Only then does this side listen and take the partner's OPEN: a
    /// partner that opens a link no program drives gets no answer to what
    /// it sends, and RSCS deactivates its link after a minute of that.
    ///
    /// After a lost connection the line counts as driven, a turn or not,
    /// until the guest signs off, begins again with SOH ENQ, or the line
    /// is reset (D181): the program that was on the link may wait for the
    /// partner with a Read alone, which is no turn (RSCS's RETRY, seen
    /// with njord), and Hercules takes the partner's OPEN then too.
    pub fn driven(&self, now: u64) -> bool {
        !self.off
            && (self.lost
                || self.left
                || self.waiting.is_some()
                || self.turned.is_some_and(|t| now < t + DRIVEN))
    }

    /// Whether the guest has signed off, and sent no SOH ENQ since.
    pub fn signed_off(&self) -> bool {
        self.off
    }

    /// Whether this side is connecting.
    pub fn connecting(&self) -> bool {
        self.link == Link::Connecting
    }

    /// Whether the link has a connection.
    pub fn connected(&self) -> bool {
        matches!(self.link, Link::Up { .. })
    }

    /// A turn of the guest, at `now`.
    pub fn turn(&mut self, turn: Turn, now: u64) -> Vec<Action> {
        let mut out = Vec::new();
        // A NAK is the guest's answer to what it read last. One to a
        // control sequence refuses no transmission, and a NAK that repeats
        // another none again.
        if let Some(record) = self.read.take()
            && turn == Turn::Nak
            && is_block(&record)
        {
            out.push(Action::Refused(record.len()));
        }
        self.waiting = None;
        if self.left && self.incoming.is_empty() {
            out.extend(self.lost());
        }
        let phase = self.phase;
        let up = self.connected();
        // A turn while a connection is there and the signon is not
        // complete crosses at once.
        let signon = phase != Phase::Data;
        // The guest's last turn left the line idle (D184 Q2).
        let idle = std::mem::take(&mut self.idle);
        let wait = |signed_on: bool, idle: bool| {
            Some(Waiting {
                due: now + IDLE,
                signed_on,
                idle,
            })
        };
        self.turned = Some(now);
        // A record of the partner that waits to be read is the answer to
        // this turn: no SOH ENQ crosses before the guest has read it.
        // Hercules sends the SOH ENQ ([REC] 3), and RSCS, with a SOH ENQ
        // where it expects the signon record, deactivates its link.
        let unread = !self.incoming.is_empty();
        match turn {
            Turn::SohEnq => {
                self.off = false;
                self.lost = false;
                self.after_loss = 0;
                match self.link {
                    // After a connect that failed, the next one waits.
                    Link::Down if now < self.redial.0 => {}
                    Link::Down => {
                        self.restart();
                        self.link = Link::Connecting;
                        self.soh_enq = true;
                        out.push(Action::Connect);
                    }
                    Link::Connecting => self.soh_enq = true,
                    Link::Up { .. } if phase != Phase::Signon => {
                        // The guest begins again: so does the link
                        // (Hercules' guest has disabled the line, which
                        // closes it).
                        self.restart();
                        self.link = Link::Connecting;
                        self.soh_enq = true;
                        out.push(Action::Close);
                        out.push(Action::Connect);
                    }
                    Link::Up { .. } if unread => {}
                    Link::Up { active: true } => out.push(Action::Send(vec![SOH_ENQ.to_vec()])),
                    // The partner opened the link, and the guest has read
                    // a record of it: RSCS's SYN NAK asks for this SOH
                    // ENQ.
                    Link::Up { active: false } if self.heard => {
                        out.push(Action::Send(vec![SOH_ENQ.to_vec()]));
                    }
                    // The partner opened the link: its first record is
                    // the answer.
                    Link::Up { active: false } => {}
                }
                self.waiting = wait(false, false);
            }
            Turn::Ack0 => {
                if signon && up {
                    out.push(Action::Send(vec![DLE_ACK0.to_vec()]));
                }
                self.waiting = wait(!signon, !signon);
            }
            Turn::Enq | Turn::Nak => self.waiting = wait(!signon, false),
            Turn::Eot => {}
            Turn::Block(record) => {
                if is_signoff(&record) {
                    self.off = true;
                    self.lost = false;
                }
                if signon && is_null(&record) {
                    // Before the signon a null block does not cross either
                    // (Hercules: a block of the old session on a link the
                    // partner opened anew); its turn waits for the
                    // partner, as any turn before the signon.
                    self.dropped = true;
                    self.waiting = wait(false, false);
                } else if signon {
                    if is_j(&record) {
                        self.phase = Phase::Data;
                    }
                    if up {
                        let mut record = record;
                        if std::mem::take(&mut self.dropped) {
                            resync(&mut record);
                        }
                        out.push(Action::Send(vec![record]));
                    }
                    self.waiting = wait(self.phase == Phase::Data, false);
                } else if is_null(&record) {
                    // It does not cross, and is answered at once: the
                    // empty transmission leaves the line idle.
                    self.dropped = true;
                    self.waiting = wait(true, true);
                    out.extend(self.answer_now(true));
                } else {
                    // A block crosses at once, in a block of the wire of
                    // its own (D180, D184 Q1).
                    let mut record = record;
                    if std::mem::take(&mut self.dropped) {
                        resync(&mut record);
                    }
                    out.push(Action::Send(vec![record.clone()]));
                    if idle && !is_signoff(&record) {
                        // The first block after an idle turn: its answer
                        // waits a little for the partner's reply, in real
                        // time (D184 Q2, N86).
                        self.waiting = Some(Waiting {
                            due: now + REPLY_WAIT,
                            signed_on: true,
                            idle: false,
                        });
                    } else {
                        // A signoff, or a block of a stream: answered at
                        // once.
                        self.waiting = wait(true, false);
                        out.extend(self.answer_now(true));
                    }
                }
            }
        }
        if self.waiting.is_some() {
            out.extend(self.answer_waiting());
        }
        out
    }

    /// The link is open: this side's connection got ACK (`active`), or
    /// this side answered the partner's OPEN with ACK.
    pub fn opened(&mut self, active: bool, now: u64) -> Vec<Action> {
        let mut out = Vec::new();
        // The partner is back before the guest has read all it sent on the
        // old connection: the rest of that is lost.
        if self.left {
            out.extend(self.lost());
        }
        // What the loss still owes the guest comes before the new
        // connection's records (D182).
        let owed = if self.after_loss > 1 {
            self.after_loss
        } else {
            0
        };
        self.restart();
        self.after_loss = owed;
        self.lost = false;
        self.link = Link::Up { active };
        self.redial = (0, REDIAL);
        if active && std::mem::take(&mut self.soh_enq) {
            out.push(Action::Send(vec![SOH_ENQ.to_vec()]));
            if let Some(w) = &mut self.waiting {
                w.due = now + IDLE;
            }
        }
        if self.waiting.is_some() {
            out.extend(self.answer_waiting());
        }
        out
    }

    /// This side's connection could not be made, or was refused, at
    /// `now`: the next connect waits, twice as long after the next
    /// failure.
    pub fn refused(&mut self, now: u64) -> Vec<Action> {
        self.link = Link::Down;
        let wait = self.redial.1;
        self.redial = (now + wait, (wait * 2).min(REDIAL_MAX));
        if std::mem::take(&mut self.soh_enq) && self.waiting.take().is_some() {
            return vec![Action::Line(NO.to_vec())];
        }
        Vec::new()
    }

    /// A record from the network.
    pub fn record(&mut self, record: Vec<u8>) -> Vec<Action> {
        self.placed_record(record, None)
    }

    /// A record from the network, with its place among those that wait: free
    /// once the record is on its way to the guest. One that comes back from
    /// there ([`Self::became`]) needs none: there are a few at most.
    pub fn placed_record(&mut self, record: Vec<u8>, place: Option<Place>) -> Vec<Action> {
        if !self.connected() {
            return Vec::new();
        }
        self.incoming.push_back((record, place));
        self.answer_waiting()
    }

    /// The last answer has this place on the guest's line; an empty one
    /// if the line did not take it: a record of the partner is then the
    /// answer to the guest's next turn.
    pub fn placed(&mut self, place: Range<u64>) {
        let record = self.given.take();
        if !place.is_empty() {
            self.placed.push_back((place, record));
        } else if let Some(record) = record {
            self.incoming.push_front((record, None));
        }
    }

    /// The line did not take the last answer, as earlier ones have become
    /// void, at these places: the characters to give instead. A record of
    /// the partner among those comes first; an answer of the station's own
    /// is given as it is, and the record at the next turn.
    pub fn overtaken(&mut self, voided: &[Range<u64>], answer: Vec<u8>) -> Vec<u8> {
        let Some(record) = self.given.take() else {
            self.void(voided);
            return answer;
        };
        self.incoming.push_front((record, None));
        self.void(voided);
        self.given = self.incoming.pop_front().map(|(record, _)| record);
        self.given.as_deref().map_or(answer, on_the_line)
    }

    /// What became of the answers given, before the guest's next turn. It
    /// gave up those at the places `voided` without a Read (it wrote
    /// first, or halted its Read): a record of the partner there is the
    /// next answer again, as NJE over TCP does not repeat it. One the guest
    /// has read a part of is not: it had it. Of the others the guest has
    /// read each with a place before `turned`, what it had read when its
    /// Write began. If its last Read before that ended empty, the turn is no
    /// answer to a record.
    pub fn became(&mut self, voided: &[Range<u64>], turned: Turned) {
        self.void(voided);
        let read = self
            .placed
            .partition_point(|(place, _)| place.start < turned.received);
        if let Some((_, record)) = self.placed.drain(..read).next_back() {
            self.read = record;
        }
        if turned.empty {
            self.read = None;
        }
    }

    /// The records at these places are to be given again, in their order.
    fn void(&mut self, voided: &[Range<u64>]) {
        let mut again = Vec::new();
        self.placed.retain_mut(|(place, record)| {
            let void = voided
                .iter()
                .any(|v| v.start <= place.start && place.end <= v.end);
            if void {
                again.extend(record.take());
            }
            !void
        });
        for record in again.into_iter().rev() {
            self.incoming.push_front((record, None));
        }
    }

    /// The partner closed the connection, or it broke: no more records come.
    /// Those that came are given first, as Hercules does (black box), and as
    /// on a real line, where the partner ends the call after its
    /// transmissions; then the connection is lost ([`Self::lost`]). What the
    /// guest sends meanwhile goes nowhere.
    pub fn left(&mut self) -> Vec<Action> {
        if self.waiting.is_some() || !self.connected() {
            return self.lost();
        }
        self.left = true;
        Vec::new()
    }

    /// The connection is lost, and what came on it with it.
    pub fn lost(&mut self) -> Vec<Action> {
        self.restart();
        self.link = Link::Down;
        self.soh_enq = false;
        self.after_loss = 3;
        self.lost = true;
        self.answer_waiting()
    }

    /// No program drives the line any more, and its connection is given
    /// up (D236 Q2): a loss for the guest as any other, if it comes back;
    /// but the side does not listen for it, as nobody may be there.
    pub fn abandoned(&mut self) -> Vec<Action> {
        let out = self.lost();
        self.lost = false;
        self.turned = None;
        out
    }

    /// The guest's line was reset: the station starts over, without a
    /// connection.
    pub fn reset(&mut self) -> Vec<Action> {
        let close = self.link != Link::Down;
        *self = Self::new();
        if close {
            vec![Action::Close]
        } else {
            Vec::new()
        }
    }

    /// When the station answers a waiting turn itself, if one waits.
    pub fn deadline(&self) -> Option<u64> {
        self.waiting.map(|w| w.due)
    }

    /// The time has come to `now`. A SOH ENQ still waiting for this
    /// side's connection gets DLE NAK too, and is not sent when the
    /// connection comes: the guest sends its next one.
    pub fn due(&mut self, now: u64) -> Vec<Action> {
        match self.deadline() {
            Some(d) if now >= d => {
                self.soh_enq = false;
                let w = self.waiting.take();
                self.empty(w.is_some_and(|w| w.signed_on), w.is_some_and(|w| w.idle))
            }
            _ => Vec::new(),
        }
    }

    /// The signon and what was queued begin again.
    fn restart(&mut self) {
        self.phase = Phase::Signon;
        self.left = false;
        self.incoming.clear();
        self.given = None;
        self.placed.clear();
        self.read = None;
        self.after_loss = 0;
        self.idle = false;
        self.heard = false;
        self.dropped = false;
    }

    /// Answers the waiting turn if an answer is there: after a loss, NAK
    /// or the made-up signoff; a record from the network.
    fn answer_waiting(&mut self) -> Vec<Action> {
        if self.waiting.is_none() {
            return Vec::new();
        }
        if self.after_loss > 0 {
            self.waiting = None;
            let first = self.after_loss == 3;
            self.after_loss = match self.after_loss {
                3 => 2,
                // On a new connection one signoff is all the loss owes.
                _ if self.connected() => 0,
                _ => 1,
            };
            return vec![Action::Line(if first {
                NO.to_vec()
            } else {
                on_the_line(&SIGNOFF)
            })];
        }
        let Some((record, _)) = self.incoming.pop_front() else {
            return Vec::new();
        };
        self.waiting = None;
        self.heard = true;
        if is_j(&record) {
            self.phase = Phase::Data;
        }
        let out = vec![Action::Line(on_the_line(&record))];
        self.given = Some(record);
        out
    }

    /// Answers the waiting turn at once: with what is there, else, signed
    /// on, the empty transmission.
    fn answer_now(&mut self, signed_on: bool) -> Vec<Action> {
        let out = self.answer_waiting();
        if !out.is_empty() {
            return out;
        }
        let Some(w) = self.waiting.take() else {
            return out;
        };
        self.empty(signed_on, w.idle)
    }

    /// The station's own answer: the empty transmission once signed on,
    /// DLE NAK before. `idle`: the answered turn was a null block or DLE
    /// ACK 0, and the empty transmission leaves the line idle (D184 Q2).
    fn empty(&mut self, signed_on: bool, idle: bool) -> Vec<Action> {
        if !signed_on {
            return vec![Action::Line(NO.to_vec())];
        }
        self.idle = idle;
        vec![Action::Line(on_the_line(&EMPTY))]
    }
}
