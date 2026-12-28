//! A 2703 line with the Synchronous Terminal Control for EBCDIC (#7715),
//! for binary synchronous communication (BSC; [2703] pp. 47-64, the
//! control characters from GA27-3004-2 p. 12).
//!
//! The line's characters cross the host side as the program writes them,
//! as Hercules carries a BSC line over TCP (its published README.COMMADPT,
//! checked by a black-box recording): no SYN, no pad, no block check. What
//! the 2703 adds or takes on a real line besides those, it does here: it
//! doubles a DLE in transparent text when it sends, and when it receives
//! it drops the SYNs and the first DLE of DLE DLE and of DLE SYN, and ends
//! the command at the line-control characters.
//!
//! - Commands ([2703] p. 56): Set Mode, Enable, Disable, Dial (with the
//!   Autocall feature on a switched line), Write, Read, Prepare, Sense,
//!   No-op; the 2702's set-address commands are No-ops. Poll, Search,
//!   Address Prepare, Wrap, Break and Inhibit are rejected.
//! - Set Mode takes one byte; its bit 1 asks for the error index byte
//!   after ETX, ETB and ITB on a Read, which is always zero here (no block
//!   check, model choice). Disable and a reset turn it off again ([2703]
//!   pp. 56-57).
//! - Enable on a switched line waits for a call; on a leased line it ends
//!   at once, whether the other end is there or not ([2703] p. 57).
//!   Disable hangs up a switched line; a leased line keeps its
//!   connection. Write, Read and Prepare need an enabled line
//!   (intervention required otherwise, [OEM] p. 2-30, model choice).
//! - A leased line without a connection is a line whose station does not
//!   answer: a Write is lost, a Read times out. The far end going away
//!   gives intervention required on the command that runs or comes next,
//!   once on a leased line, until the next call on a switched one.
//! - Write ([2703] pp. 48-49, 58-60): the data from storage, to ETX or ETB
//!   (which end it; the rest is not sent). DLE STX begins transparent
//!   text, in which every DLE from storage is sent twice and ETX and ETB
//!   end nothing; its count running out leaves the line in the
//!   Transparent Wait Mode, in which only a Write is taken ([OEM] p.
//!   2-30): that second Write is sent as it is, and leaves transparent
//!   text at DLE ETX, DLE ETB (which end it) or DLE ITB. Without one for
//!   [`TRANSPARENT_WAIT`] the next command ends with timeout (model choice).
//!   What the far station sent before a Write and no Read took is void when the
//!   Write begins (model choice): the 2703 holds no characters outside a Read,
//!   and the answer to a Write is what comes after it. The host side is told
//!   what is void ([`super::Call::voided`]). Between Reads without a Write the
//!   characters are kept, as an answer comes here before its Read begins.
//! - Read ([2703] pp. 48-50, 58-60): see `scan`; it ends with channel
//!   end and device end at ETX, ETB, ENQ, NAK and ACK 0, ACK 1, WACK, RVI,
//!   and between blocks at DLE with ETX, ETB, ENQ or NAK ([2703] p. 58:
//!   "DLE with an ending follower character"), with unit exception at EOT
//!   and DLE EOT (model choice), each stored; with lost data when the
//!   count runs out, the rest of the transmission dropped (model choice);
//!   with timeout after [`RECEIVE`] without SOH, STX or an ending
//!   character, or in a block without a character (model choice); what
//!   came is stored.
//! - Prepare ends when a character comes, which it leaves to the Read
//!   ([2703] pp. 57-58); it has no timer.
//! - Dial (the Autocall feature, a switched line): the digits from
//!   storage are an address as Hercules has it, `N[N[N]]` groups for the
//!   four parts of an IP address and the port, separated by SEP (X'_D'),
//!   optionally ended by EON (X'_C') (a model choice); it ends when the
//!   host side has made the call, with timeout when it could not, or
//!   after [`DIAL`].
//! - Halt I/O ([2703] pp. 62-64, model choice): an Enable, a Prepare or a
//!   Dial that waits ends with unit exception, a Read with lost data, a
//!   Write with channel end and device end (nothing sent).
//!
//! Model choices beyond the manuals (the BSC model choices): the
//! characters that come while no Read runs are kept for the next one, up
//! to [`TYPE_AHEAD`](super::TYPE_AHEAD), or one transmission given whole
//! ([`super::Call::give`]), so a Write never ends with unit
//! exception for a line that receives (g); in a text block EOT and NAK are
//! data and ENQ ends it (b); in transparent text DLE ETX, DLE ETB, DLE ITB
//! and DLE ENQ are stored as the character alone, as [2703] Fig. 15 shows,
//! a SYN is data, and DLE with any other character is data check, the
//! receiving going on (c).

use super::{END, EXCEPTION, Line, Pace, Start, State, Turned, Waits, Wrote, check, sense};
use crate::MILLISECOND;
use ferrite_ccw::{DataTransfer, unit};
use std::sync::Arc;
use std::time::Duration;

/// The EBCDIC control characters of BSC (GA27-3004-2 p. 12; [2703] p.
/// 53).
pub mod ebcdic {
    /// Synchronous idle.
    pub const SYN: u8 = 0x32;
    /// Start of heading.
    pub const SOH: u8 = 0x01;
    /// Start of text.
    pub const STX: u8 = 0x02;
    /// End of text.
    pub const ETX: u8 = 0x03;
    /// End of transmission block (EOB).
    pub const ETB: u8 = 0x26;
    /// Intermediate transmission block (IUS).
    pub const ITB: u8 = 0x1F;
    /// End of transmission.
    pub const EOT: u8 = 0x37;
    /// Enquiry.
    pub const ENQ: u8 = 0x2D;
    /// Negative acknowledgment.
    pub const NAK: u8 = 0x3D;
    /// Data link escape.
    pub const DLE: u8 = 0x10;
    /// DLE X'70': ACK 0.
    pub const ACK0: u8 = 0x70;
    /// DLE X'61': ACK 1.
    pub const ACK1: u8 = 0x61;
    /// DLE X'6B': WACK, wait before transmit.
    pub const WACK: u8 = 0x6B;
    /// DLE X'7C': RVI, reverse interrupt.
    pub const RVI: u8 = 0x7C;
}

use ebcdic::*;

/// One character at 2400 bps, eight bits, in TOD-clock units (the
/// sending time only in the deterministic mode).
pub const CHARACTER: u64 = MILLISECOND * 10 / 3;

/// A Read's timer ([2703] p. 58), in TOD-clock units.
pub const RECEIVE: u64 = 3_000 * MILLISECOND;

/// The longest wait for the second Write in the Transparent Wait Mode
/// ([2703] p. 59), in TOD-clock units.
pub const TRANSPARENT_WAIT: u64 = 3_000 * MILLISECOND;

/// A Dial's timer: no call 40 seconds after the digits ([2703] p. 57), in
/// TOD-clock units.
pub const DIAL: u64 = 40_000 * MILLISECOND;

/// The bit of Set Mode's byte that asks for the error index byte ([2703]
/// p. 56).
const EIB_MODE: u8 = 0x40;

/// Where the receiving side is in a transmission ([2703] pp. 48-49).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Block {
    /// Between blocks: the control mode.
    #[default]
    Control,
    /// After SOH or STX.
    Text,
    /// After DLE STX.
    Transparent,
}

/// A Dial's call, between the device and the host side.
#[derive(Debug)]
pub(super) struct Dialing {
    /// The address, `host:port`.
    address: String,
    /// The host side took it.
    taken: bool,
    /// The host side could not make the call.
    failed: bool,
}

/// The state of a BSC line, besides what every 2703 line has.
#[derive(Debug, Default)]
pub(super) struct Bsc {
    /// Enable came, and no Disable or reset since.
    enabled: bool,
    /// Set Mode's bit 1: the error index byte.
    eib: bool,
    /// Where the receiving side is.
    pub(super) block: Block,
    /// A Read ran out of count: the rest of that transmission is dropped
    /// (model choice).
    pub(super) discard: bool,
    /// The far end went away; the next command is told (a leased line).
    pub(super) dropped: bool,
    /// The Transparent Wait Mode, and when its time runs out.
    wait: Option<u64>,
    /// It has run out.
    waited: bool,
    /// A Dial's call.
    dialing: Option<Dialing>,
}

impl Bsc {
    /// A call begins: the receiving side at its start.
    pub(super) fn called(&mut self) {
        self.block = Block::Control;
        self.discard = false;
        self.dropped = false;
    }
}

/// How a Read ends with the characters it has.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum End {
    /// At an ending character, with this status.
    At(u8),
    /// The count ran out.
    LostData,
}

/// What a Read of `count` bytes finds in the input.
#[derive(Debug)]
struct Scan {
    /// The characters it takes.
    used: usize,
    /// The bytes it stores.
    stored: Vec<u8>,
    /// How it ends, if it does.
    end: Option<End>,
    /// Where the receiving side is after the characters taken.
    block: Block,
    /// Whether the rest of the transmission is dropped after them.
    discard: bool,
    /// DLE with a character that does not follow it in transparent text.
    check: bool,
}

/// A Read of `count` bytes on the input ([2703] pp. 48-50, 58-60; model
/// choices): SYN is dropped outside transparent text; SOH or STX begins a
/// block, DLE STX transparent text. Outside transparent text ETX and ETB end
/// the Read (and the block), ENQ ends it, ITB does not; EOT ends it with
/// unit exception, and NAK ends it, outside a block (in one they are data);
/// between blocks DLE with X'70', X'61', X'6B', X'7C' (ACK 0, ACK 1, WACK,
/// RVI) ends it, as DLE with an ending character (ETX, ETB, ENQ, NAK; [2703]
/// p. 58) does, DLE EOT with unit exception; another DLE is data with what
/// follows it. In transparent text DLE DLE is one DLE, DLE SYN is dropped,
/// DLE ETX, DLE ETB and DLE ENQ end the Read, stored as the character alone,
/// DLE ITB goes back to the block; DLE with anything else is data check. In
/// EIB mode a zero error index byte follows ETX, ETB and ITB. The ending
/// character is stored. A DLE whose next character has not come waits for
/// it.
fn scan(s: &State, count: usize) -> Scan {
    let mut r = Scan {
        used: s.input.len(),
        stored: Vec::new(),
        end: None,
        block: s.bsc.block,
        discard: s.bsc.discard,
        check: false,
    };
    let eib = s.bsc.eib;
    let input = &s.input;
    let mut i = 0;
    while i < input.len() {
        let c = input[i];
        let next = input.get(i + 1).copied();
        let before = r.block;
        // DLE with a character that does not follow it in transparent
        // text.
        let mut bad = false;
        // What the character (and its follower) stores, how many
        // characters it takes, and the ending.
        let (bytes, took, end) = match r.block {
            Block::Control | Block::Text if c == SYN => (Stored::NONE, 1, None),
            Block::Control | Block::Text if c == DLE => {
                let Some(f) = next else {
                    r.used = i;
                    break;
                };
                match (f, r.block) {
                    (STX, _) => {
                        r.block = Block::Transparent;
                        (Stored::two(DLE, STX), 2, None)
                    }
                    (ACK0 | ACK1 | WACK | RVI | ETX | ETB | ENQ | NAK, Block::Control) => {
                        (Stored::two(DLE, f), 2, Some(END))
                    }
                    (EOT, Block::Control) => (Stored::two(DLE, EOT), 2, Some(EXCEPTION)),
                    _ => (Stored::two(DLE, f), 2, None),
                }
            }
            Block::Control | Block::Text => match (c, r.block) {
                (SOH | STX, Block::Control) => {
                    r.block = Block::Text;
                    (Stored::one(c), 1, None)
                }
                (ETX | ETB, _) => {
                    r.block = Block::Control;
                    (Stored::ending(c, eib), 1, Some(END))
                }
                (ITB, _) => (Stored::ending(c, eib), 1, None),
                (ENQ, _) => {
                    r.block = Block::Control;
                    (Stored::one(c), 1, Some(END))
                }
                (EOT, Block::Control) => (Stored::one(c), 1, Some(EXCEPTION)),
                (NAK, Block::Control) => (Stored::one(c), 1, Some(END)),
                _ => (Stored::one(c), 1, None),
            },
            Block::Transparent if c == DLE => {
                let Some(f) = next else {
                    r.used = i;
                    break;
                };
                match f {
                    DLE => (Stored::one(DLE), 2, None),
                    SYN => (Stored::NONE, 2, None),
                    ETX | ETB => {
                        r.block = Block::Control;
                        (Stored::ending(f, eib), 2, Some(END))
                    }
                    ITB => {
                        r.block = Block::Text;
                        (Stored::ending(f, eib), 2, None)
                    }
                    ENQ => {
                        r.block = Block::Control;
                        (Stored::one(f), 2, Some(END))
                    }
                    _ => {
                        bad = true;
                        (Stored::two(DLE, f), 2, None)
                    }
                }
            }
            Block::Transparent => (Stored::one(c), 1, None),
        };
        if r.discard {
            // The rest of a transmission whose Read ran out of count.
            i += took;
            r.discard = end.is_none();
            continue;
        }
        if r.stored.len() + bytes.bytes().len() > count {
            // The character not taken is dropped as the rest is, by the
            // next Read.
            r.end = Some(End::LostData);
            r.used = i;
            r.discard = true;
            r.block = before;
            break;
        }
        r.stored.extend_from_slice(bytes.bytes());
        r.check |= bad;
        i += took;
        if let Some(status) = end {
            r.end = Some(End::At(status));
            r.used = i;
            break;
        }
    }
    r
}

/// The bytes a character (and its follower) stores: none, one or two.
#[derive(Clone, Copy, Debug)]
struct Stored {
    b: [u8; 2],
    n: usize,
}

impl Stored {
    const NONE: Self = Self { b: [0; 2], n: 0 };

    fn one(c: u8) -> Self {
        Self { b: [c, 0], n: 1 }
    }

    fn two(c: u8, d: u8) -> Self {
        Self { b: [c, d], n: 2 }
    }

    /// ETX, ETB or ITB, with the zero error index byte after it in EIB
    /// mode.
    fn ending(c: u8, eib: bool) -> Self {
        if eib { Self::two(c, 0) } else { Self::one(c) }
    }

    fn bytes(&self) -> &[u8] {
        &self.b[..self.n]
    }
}

/// How a Write sends the bytes from storage ([2703] pp. 48-49, 58-60).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Sending {
    /// Outside transparent text: ETX and ETB end the Write.
    Normal,
    /// In transparent text: each DLE twice.
    Transparent,
    /// The second Write of transparent text: as it is, to DLE ETX or DLE
    /// ETB, which end it, or DLE ITB, after which the text is not
    /// transparent.
    Ending,
}

/// The characters a Write of `bytes` sends, beginning in `mode`, and
/// whether it leaves the line in the Transparent Wait Mode.
fn encode(bytes: &[u8], mut mode: Sending) -> (Vec<u8>, bool) {
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        let b = bytes[i];
        let next = bytes.get(i + 1).copied();
        match mode {
            Sending::Normal => {
                out.push(b);
                if b == DLE && next == Some(STX) {
                    out.push(STX);
                    i += 2;
                    mode = Sending::Transparent;
                    continue;
                }
                if matches!(b, ETX | ETB) {
                    return (out, false);
                }
            }
            Sending::Transparent => {
                out.push(b);
                if b == DLE {
                    out.push(DLE);
                }
            }
            Sending::Ending => {
                out.push(b);
                if b == DLE
                    && let Some(f @ (ETX | ETB | ITB)) = next
                {
                    out.push(f);
                    i += 2;
                    if f == ITB {
                        mode = Sending::Normal;
                        continue;
                    }
                    return (out, false);
                }
            }
        }
        i += 1;
    }
    (out, mode == Sending::Transparent)
}

/// The address of Dial's digits (Hercules' published format):
/// `N[N[N]]` four times for an IP address and `N...` for the port,
/// separated by SEP, optionally ended by EON; only the low four bits
/// of each byte count ([2703] p. 57).
pub fn dial_address(digits: &[u8]) -> Option<String> {
    const SEP: u8 = 0xD;
    const EON: u8 = 0xC;
    let mut nibbles: Vec<u8> = digits.iter().map(|d| d & 0x0F).collect();
    if nibbles.last() == Some(&EON) {
        nibbles.pop();
    }
    let groups: Vec<&[u8]> = nibbles.split(|&n| n == SEP).collect();
    let [a, b, c, d, port] = groups.as_slice() else {
        return None;
    };
    let number = |g: &[u8], most: usize, max: u32| -> Option<u32> {
        if g.is_empty() || g.len() > most || g.iter().any(|&n| n > 9) {
            return None;
        }
        let v = g.iter().fold(0u32, |v, &n| v * 10 + u32::from(n));
        (v <= max).then_some(v)
    };
    let mut parts = Vec::new();
    for g in [a, b, c, d] {
        parts.push(number(g, 3, 255)?.to_string());
    }
    let port = number(port, 5, 65535)?;
    Some(format!("{}:{port}", parts.join(".")))
}

impl Line {
    /// The host side waits up to `timeout` for a Dial's call: its address,
    /// which the host side then calls ([`Self::dialed`] or
    /// [`Self::dial_failed`]).
    pub fn wait_dial(&self, timeout: Duration) -> Option<String> {
        let s = self.state();
        let (mut s, _) = self
            .sending
            .wait_timeout_while(s, timeout, |s| {
                s.bsc.dialing.as_ref().is_none_or(|d| d.taken)
            })
            .unwrap();
        let d = s.bsc.dialing.as_mut().filter(|d| !d.taken)?;
        d.taken = true;
        Some(d.address.clone())
    }

    /// The host side made a Dial's call: the call, if the Dial still
    /// waits for it (a Dial's call is there only while it waits).
    pub fn dialed(self: &Arc<Self>) -> Option<super::Call> {
        let s = self.state();
        let taken = s.bsc.dialing.as_ref().is_some_and(|d| d.taken && !d.failed);
        if s.connected() || !taken {
            return None;
        }
        Some(self.answer(s))
    }

    /// The host side could not make a Dial's call.
    pub fn dial_failed(&self) {
        let mut s = self.state();
        let Some(d) = s.bsc.dialing.as_mut() else {
            return;
        };
        d.failed = true;
        drop(s);
        (self.signal)();
    }
}

/// Whether the line has lost its call so that a command must be told: on
/// a switched line while there is none, on a leased line once.
fn lost(line: &Line, s: &mut State) -> bool {
    std::mem::take(&mut s.bsc.dropped) || (line.switched && !s.connected())
}

/// Whether the command that waits can go on.
pub(super) fn waiting(s: &State, waits: Waits) -> bool {
    // A call that ends while a command waits sets `dropped`; this side
    // hangs up only with no command.
    let lost = s.bsc.dropped;
    let ends = match waits {
        Waits::Enable => s.connected(),
        Waits::Prepare => lost || !s.input.is_empty(),
        Waits::Read { count } => lost || s.expired || scan(s, count).end.is_some(),
        Waits::Send => lost || (s.expired && s.output.len() < super::SENDING),
        Waits::Dial => {
            s.connected() || s.expired || s.bsc.dialing.as_ref().is_some_and(|d| d.failed)
        }
        Waits::Clock => s.expired,
        // A start/stop read's (D168); a BSC line has none.
        Waits::Take => true,
    };
    !ends
}

/// The command's timer, as [`ferrite_ccw::Device::timer`]: a Read's
/// restarts at each character in a block (model choice); the
/// Transparent Wait Mode's runs out by the time a command begins.
pub(super) fn timer(s: &mut State, now: u64) -> Option<u64> {
    let (_, waits) = s.waits?;
    if let Some(start) = s.start.take() {
        match (start, waits) {
            (Start::Time(time), _) => {
                // A Write's or a command's start in the Transparent Wait
                // Mode: whether its time has run out.
                if s.bsc.wait.is_some_and(|t| now >= t) {
                    s.bsc.waited = true;
                }
                s.deadline = Some(now.saturating_add(time));
            }
            (Start::Read, Waits::Read { count }) => {
                if s.deadline.is_none() || scan(s, count).block != Block::Control {
                    s.deadline = Some(now.saturating_add(RECEIVE));
                }
            }
            // Only a Read's timer starts so.
            (Start::Read, _) => {}
        }
    }
    if s.deadline.is_some_and(|t| now >= t) {
        s.expired = true;
    }
    if s.expired { None } else { s.deadline }
}

/// A command on a BSC line, as [`ferrite_ccw::Device::execute`] (see the
/// module).
pub(super) fn execute(
    line: &Line,
    s: &mut State,
    code: u8,
    resumed: bool,
    autocall: bool,
    data: &mut dyn DataTransfer,
) -> u8 {
    // The Transparent Wait Mode rejects these commands ([OEM] p. 2-30);
    // once its time has run out, the next of them, or a Write, ends with
    // timeout instead (model choice). They wait a moment for the time.
    let rejected = matches!(
        code,
        0x02 | 0x06 | 0x09 | 0x0E | 0x1E | 0x23 | 0x27 | 0x29 | 0x2F
    );
    if s.bsc.wait.is_some() && rejected {
        if !resumed {
            s.start = Some(Start::Time(1));
            s.waits = Some((code, Waits::Clock));
            return 0;
        }
        return if std::mem::take(&mut s.bsc.waited) {
            s.bsc.wait = None;
            check(s, sense::TIMEOUT)
        } else {
            s.sense = sense::COMMAND_REJECT;
            unit::UNIT_CHECK
        };
    }
    match code {
        // No-op and the 2702's set-address commands.
        0x03 | 0x13 | 0x17 | 0x1B | 0x1F => END,
        0x04 => {
            data.store(&[s.sense]);
            END
        }
        // Set Mode.
        0x23 => {
            let mut b = [0u8];
            data.fetch(&mut b);
            s.bsc.eib = b[0] & EIB_MODE != 0;
            END
        }
        // Enable: a switched line waits for a call.
        0x27 => {
            s.bsc.enabled = true;
            if line.switched && !s.connected() {
                s.waits = Some((code, Waits::Enable));
                0
            } else {
                END
            }
        }
        // Disable: a switched line hangs up.
        0x2F => {
            s.bsc.enabled = false;
            s.bsc.eib = false;
            s.bsc.block = Block::Control;
            s.bsc.discard = false;
            if line.switched {
                s.hang_up();
            }
            END
        }
        0x29 if autocall && line.switched => dial(s, resumed, data),
        0x01 => send(line, s, resumed, data),
        0x02 => read(line, s, resumed, data),
        0x06 => prepare(line, s),
        // Poll, Search, Address Prepare, Wrap, Break, Inhibit, Dial
        // without the Autocall feature or on a leased line, anything
        // else.
        _ => {
            s.sense = sense::COMMAND_REJECT;
            unit::UNIT_CHECK
        }
    }
}

/// Whether a Write, Read or Prepare finds the line enabled and its call
/// there; otherwise the ending (intervention required).
fn ready(line: &Line, s: &mut State) -> Option<u8> {
    if !s.bsc.enabled || lost(line, s) {
        Some(check(s, sense::INTERVENTION_REQUIRED))
    } else {
        None
    }
}

/// Write: the characters' time first, then their data.
fn send(line: &Line, s: &mut State, resumed: bool, data: &mut dyn DataTransfer) -> u8 {
    if !resumed {
        if let Some(status) = ready(line, s) {
            return status;
        }
        // What came before this Write and no Read took is void (model
        // choice): the line is turned around, and the answer to this
        // Write is what the Read after it gets. As after a Read that was
        // halted, the rest of a block that was coming is dropped.
        if !s.input.is_empty() {
            let r = scan(s, usize::from(u16::MAX));
            s.void();
            s.bsc.block = r.block;
            s.bsc.discard = r.discard || r.block != Block::Control;
        }
        s.turned = Turned {
            received: s.received,
            empty: std::mem::take(&mut s.empty),
        };
        let time = match line.pace {
            Pace::Line => CHARACTER.saturating_mul(data.count().unwrap_or(0) as u64),
            Pace::Host => super::FLOOR,
        };
        s.start = Some(Start::Time(time));
        s.waits = Some((0x01, Waits::Send));
        return 0;
    }
    if lost(line, s) {
        return check(s, sense::INTERVENTION_REQUIRED);
    }
    // A data chain that loops back: sent until the program breaks the
    // loop, as on a start/stop line. A Write that began within the
    // Transparent Wait Mode's time has begun: its later passes do not
    // count against that time.
    if data.chain_loops() {
        if s.bsc.wait.is_some() && !s.bsc.waited {
            s.bsc.wait = Some(u64::MAX);
        }
        s.stop_timer();
        let time = match line.pace {
            Pace::Line => CHARACTER.saturating_mul(data.count().unwrap_or(0) as u64),
            Pace::Host => super::FLOOR,
        };
        s.start = Some(Start::Time(time));
        s.waits = Some((0x01, Waits::Send));
        return 0;
    }
    let mode = match s.bsc.wait.take() {
        Some(_) if std::mem::take(&mut s.bsc.waited) => return check(s, sense::TIMEOUT),
        Some(_) => Sending::Ending,
        None => Sending::Normal,
    };
    let (sent, waits) = encode(&fetch_all(data), mode);
    if waits {
        let ended = s.deadline.unwrap_or(0);
        s.bsc.wait = Some(ended.saturating_add(TRANSPARENT_WAIT));
    }
    // A leased line without its call: the station does not answer.
    if s.connected() {
        let (at, turned) = (s.output.len(), s.turned);
        s.writes.push(Wrote { at, turned });
        s.output.extend_from_slice(&sent);
    }
    END
}

/// Read (see [`scan`]).
fn read(line: &Line, s: &mut State, resumed: bool, data: &mut dyn DataTransfer) -> u8 {
    if !resumed && let Some(status) = ready(line, s) {
        return status;
    }
    let count = data.count().unwrap_or(usize::from(u16::MAX));
    let r = scan(s, count);
    let mut status = match r.end {
        Some(End::At(status)) => status,
        Some(End::LostData) => check(s, sense::LOST_DATA),
        None if lost(line, s) => check(s, sense::INTERVENTION_REQUIRED),
        None if s.expired => check(s, sense::TIMEOUT),
        None => {
            s.start = Some(Start::Read);
            s.waits = Some((0x02, Waits::Read { count }));
            return 0;
        }
    };
    if r.check {
        status |= check(s, sense::DATA_CHECK);
    }
    s.input.drain(..r.used);
    s.empty = r.stored.is_empty();
    s.bsc.block = r.block;
    s.bsc.discard = r.discard;
    data.store(&r.stored);
    status
}

/// Prepare: ends when a character comes, without taking it.
fn prepare(line: &Line, s: &mut State) -> u8 {
    if let Some(status) = ready(line, s) {
        return status;
    }
    if s.input.is_empty() {
        s.waits = Some((0x06, Waits::Prepare));
        0
    } else {
        END
    }
}

/// The data of a write-type command, all of it.
fn fetch_all(data: &mut dyn DataTransfer) -> Vec<u8> {
    let mut bytes = Vec::new();
    let mut piece = [0u8; 256];
    loop {
        let n = data.fetch_up_to(&mut piece);
        bytes.extend_from_slice(&piece[..n]);
        if n < piece.len() {
            return bytes;
        }
    }
}

/// Dial: the call to the digits' address. They are looked at first, so
/// that the command can wait for the call, and taken at its end.
fn dial(s: &mut State, resumed: bool, data: &mut dyn DataTransfer) -> u8 {
    if resumed {
        fetch_all(data);
        let made = s.connected();
        s.bsc.dialing = None;
        if made {
            s.bsc.enabled = true;
            return END;
        }
        return check(s, sense::TIMEOUT);
    }
    let mut digits = [0u8; 64];
    let n = data.peek(&mut digits);
    let address = dial_address(&digits[..n]);
    if s.connected() || address.is_none() {
        fetch_all(data);
        // The data set is off the hook already ([OEM] p. 2-33); or a
        // number no one answers.
        let bit = if s.connected() {
            sense::LOST_DATA
        } else {
            sense::TIMEOUT
        };
        return check(s, bit);
    }
    s.bsc.dialing = address.map(|address| Dialing {
        address,
        taken: false,
        failed: false,
    });
    s.start = Some(Start::Time(DIAL));
    s.waits = Some((0x29, Waits::Dial));
    0
}

/// Halt I/O (see the module).
pub(super) fn halt(s: &mut State) -> u8 {
    match s.waits.take() {
        Some((_, Waits::Enable | Waits::Prepare)) => EXCEPTION,
        Some((_, Waits::Dial)) => {
            s.bsc.dialing = None;
            EXCEPTION
        }
        Some((_, Waits::Read { .. })) => {
            // What came and was not stored is lost, and the rest of its
            // block: to the block's end, whatever the Read's count.
            let r = scan(s, usize::from(u16::MAX));
            s.void();
            s.empty = true;
            s.bsc.block = r.block;
            s.bsc.discard = r.discard || r.block != Block::Control;
            check(s, sense::LOST_DATA)
        }
        _ => END,
    }
}

/// A system or selective reset: the line disabled, Set Mode's byte zero,
/// the receiving side between blocks, no Transparent Wait Mode, nothing
/// to tell.
pub(super) fn reset(s: &mut State) {
    s.bsc = Bsc::default();
}

#[cfg(test)]
mod tests {
    use super::super::tests::{CC, DATA, Run, SLI, UC, UE};
    use super::super::{Call, Ibm2703, Signal, TerminalControl};
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    /// A BSC line, switched or leased, with the Autocall feature or
    /// without it, and the count of its signals.
    fn bsc(switched: bool, autocall: bool, pace: Pace) -> (Ibm2703, Arc<AtomicUsize>) {
        let n = Arc::new(AtomicUsize::new(0));
        let m = Arc::clone(&n);
        let signal: Signal = Arc::new(move || {
            m.fetch_add(1, Ordering::Relaxed);
        });
        let l = Line::new(switched, pace, signal);
        (Ibm2703::new(l, TerminalControl::Bsc { autocall }), n)
    }

    /// A leased line with its call, enabled.
    fn enabled() -> (Ibm2703, Call, Run) {
        let (mut d, _) = bsc(false, false, Pace::Line);
        let c = d.line().call().unwrap();
        let mut r = Run::new();
        assert_eq!(r.start(&mut d, 0, &[(0x23, 0, 1)], &[0]), Some((END, 0)));
        assert_eq!(r.start(&mut d, 0, &[(0x27, SLI, 1)], &[]), Some((END, 0)));
        (d, c, r)
    }

    /// A Read of up to 256 bytes on what came: its ending and what it
    /// stored.
    fn read(d: &mut Ibm2703, r: &mut Run) -> (Option<(u8, u8)>, Vec<u8>) {
        let mut stored = r.bytes(DATA, 0);
        let end = r.start(d, 0, &[(0x02, SLI, 256)], &[0xEE; 256]);
        if end.is_some() {
            stored = r.bytes(DATA, 256);
            let n = stored.iter().rposition(|&b| b != 0xEE).map_or(0, |n| n + 1);
            stored.truncate(n);
        }
        (end, stored)
    }

    #[test]
    fn the_dial_address() {
        let digits = |s: &str| -> Vec<u8> {
            s.bytes()
                .map(|c| match c {
                    b'*' => 0xD,
                    b'#' => 0xC,
                    d => 0xF0 | (d - b'0'),
                })
                .collect()
        };
        assert_eq!(
            dial_address(&digits("192*168*0*1*8888")),
            Some("192.168.0.1:8888".into())
        );
        assert_eq!(
            dial_address(&digits("127*0*0*1*3780#")),
            Some("127.0.0.1:3780".into())
        );
        // Only the low four bits count.
        assert_eq!(
            dial_address(&[1, 0xD, 2, 0xD, 3, 0xD, 4, 0xD, 5]),
            Some("1.2.3.4:5".into())
        );
        for bad in [
            "",
            "1*2*3*4",
            "1*2*3*4*5*6",
            "256*0*0*1*80",
            "1000*0*0*1*80",
            "1*2*3*4*65536",
            "1*2*3*4*123456",
            "1**3*4*5",
            "1*2*3*4*",
            "1*2*3*4*5##",
            "1#2*3*4*5",
        ] {
            assert_eq!(dial_address(&digits(bad)), None, "{bad}");
        }
        // A digit above 9.
        assert_eq!(dial_address(&[0xA, 0xD, 2, 0xD, 3, 0xD, 4, 0xD, 5]), None);
        assert_eq!(
            dial_address(&digits("255*255*255*255*65535")),
            Some("255.255.255.255:65535".into())
        );
    }

    #[test]
    fn what_a_write_sends() {
        let n = Sending::Normal;
        // To ETX or ETB; the rest is not sent.
        assert_eq!(
            encode(&[STX, 0xC1, ETX, 0xC2], n),
            (vec![STX, 0xC1, ETX], false)
        );
        assert_eq!(
            encode(&[STX, 0xC1, ETB, 0xC2], n),
            (vec![STX, 0xC1, ETB], false)
        );
        // ITB, ENQ, EOT and DLE DLE outside transparent text end nothing.
        let plain = [STX, 0xC1, ITB, ENQ, EOT, DLE, DLE, 0xC2];
        assert_eq!(encode(&plain, n), (plain.to_vec(), false));
        // Transparent text: each DLE twice, ETX and ETB data, and its end
        // in the Transparent Wait Mode.
        assert_eq!(
            encode(&[DLE, STX, 0xC1, DLE, ETX, ETB], n),
            (vec![DLE, STX, 0xC1, DLE, DLE, ETX, ETB], true)
        );
        assert_eq!(
            encode(&[STX, 0xC1, DLE, STX, DLE], n),
            (vec![STX, 0xC1, DLE, STX, DLE, DLE], true)
        );
        // The second Write: as it is, to DLE ETX or DLE ETB.
        let e = Sending::Ending;
        assert_eq!(
            encode(&[0xC1, DLE, ETX, 0xC2], e),
            (vec![0xC1, DLE, ETX], false)
        );
        assert_eq!(encode(&[DLE, ETB, 0xC2], e), (vec![DLE, ETB], false));
        // DLE ITB leaves transparent text: ETX ends, DLE STX begins it
        // again.
        assert_eq!(
            encode(&[DLE, ITB, 0xC1, ETX, 0xC2], e),
            (vec![DLE, ITB, 0xC1, ETX], false)
        );
        assert_eq!(
            encode(&[DLE, ITB, DLE, STX, DLE], e),
            (vec![DLE, ITB, DLE, STX, DLE, DLE], true)
        );
        // Without its end the count leaves transparent text.
        assert_eq!(encode(&[0xC1, DLE, DLE], e), (vec![0xC1, DLE, DLE], false));
        assert_eq!(encode(&[0xC1, DLE], e), (vec![0xC1, DLE], false));
    }

    #[test]
    fn a_read_ends_at_the_line_control() {
        let (mut d, c, mut r) = enabled();
        for (line, status, stored) in [
            (&[ENQ][..], END, &[ENQ][..]),
            (&[STX, 0xC8, 0xC9, ETX], END, &[STX, 0xC8, 0xC9, ETX]),
            (&[STX, 0xC1, ETB], END, &[STX, 0xC1, ETB]),
            (
                &[STX, 0xC1, ITB, 0xC2, ETX],
                END,
                &[STX, 0xC1, ITB, 0xC2, ETX],
            ),
            (&[EOT], UE, &[EOT]),
            (&[NAK], END, &[NAK]),
            (&[DLE, ACK0], END, &[DLE, ACK0]),
            (&[DLE, ACK1], END, &[DLE, ACK1]),
            (&[DLE, WACK], END, &[DLE, WACK]),
            (&[DLE, RVI], END, &[DLE, RVI]),
            (&[DLE, EOT], UE, &[DLE, EOT]),
            // DLE with an ending character ends between blocks ([2703] p.
            // 58), as Hercules' TCPNJE gives `10 3D`; another DLE is data.
            (&[DLE, NAK], END, &[DLE, NAK]),
            (&[DLE, ENQ], END, &[DLE, ENQ]),
            (&[DLE, ETX], END, &[DLE, ETX]),
            (&[DLE, ETB], END, &[DLE, ETB]),
            (&[DLE, 0xC1, NAK], END, &[DLE, 0xC1, NAK]),
            // SYN is dropped; leading graphics before ACK 0 are data.
            (&[SYN, SYN, STX, 0xC1, SYN, ETX], END, &[STX, 0xC1, ETX]),
            (&[0xC1, 0xC2, DLE, ACK0], END, &[0xC1, 0xC2, DLE, ACK0]),
            // ETX ends between blocks too.
            (&[0xC2, ETX], END, &[0xC2, ETX]),
            // In a block EOT, NAK, DLE ACK 0, DLE EOT are data; ENQ ends it.
            (
                &[STX, 0xC1, EOT, NAK, DLE, ACK0, DLE, EOT, ETX],
                END,
                &[STX, 0xC1, EOT, NAK, DLE, ACK0, DLE, EOT, ETX],
            ),
            (&[STX, 0xC1, ENQ], END, &[STX, 0xC1, ENQ]),
            // SOH begins a block too; STX in it is data.
            (
                &[SOH, 0xC1, STX, EOT, ETX],
                END,
                &[SOH, 0xC1, STX, EOT, ETX],
            ),
            // Transparent text: DLE DLE is one DLE, DLE SYN is dropped, a
            // SYN, ETX, EOT are data, DLE ETX ends it stored as ETX.
            (
                &[
                    DLE, STX, 0xC1, DLE, DLE, 0xC2, DLE, SYN, SYN, ETX, EOT, DLE, ETX,
                ],
                END,
                &[DLE, STX, 0xC1, DLE, 0xC2, SYN, ETX, EOT, ETX],
            ),
            (&[DLE, STX, 0xC1, DLE, ETB], END, &[DLE, STX, 0xC1, ETB]),
            (&[DLE, STX, 0xC1, DLE, ENQ], END, &[DLE, STX, 0xC1, ENQ]),
            // DLE ITB goes back to the block: ETX ends, DLE DLE is data.
            (
                &[DLE, STX, 0xC1, DLE, ITB, DLE, DLE, ETX],
                END,
                &[DLE, STX, 0xC1, ITB, DLE, DLE, ETX],
            ),
            // DLE STX in a block begins transparent text.
            (
                &[STX, 0xC1, DLE, STX, ETX, DLE, ETX],
                END,
                &[STX, 0xC1, DLE, STX, ETX, ETX],
            ),
        ] {
            c.receive(line);
            let (end, got) = read(&mut d, &mut r);
            assert_eq!(end, Some((status, 0)), "{line:02X?}");
            assert_eq!(got, stored, "{line:02X?}");
            assert!(d.line().state().input.is_empty(), "{line:02X?}");
        }
    }

    #[test]
    fn data_check_in_transparent_text() {
        let (mut d, c, mut r) = enabled();
        // DLE with what does not follow it: data check at the end, the
        // receiving goes on.
        c.receive(&[DLE, STX, 0xC1, DLE, 0xC2, 0xC3, DLE, ETX]);
        let (end, got) = read(&mut d, &mut r);
        assert_eq!(end, Some((UC, 0)));
        assert_eq!(got, [DLE, STX, 0xC1, DLE, 0xC2, 0xC3, ETX]);
        assert_eq!(r.sense(&mut d), sense::DATA_CHECK);
        // DLE ITB: not.
        c.receive(&[DLE, STX, DLE, ITB, ETX]);
        assert_eq!(read(&mut d, &mut r).0, Some((END, 0)));
    }

    #[test]
    fn the_error_index_byte() {
        let (mut d, c, mut r) = enabled();
        assert_eq!(r.start(&mut d, 0, &[(0x23, 0, 1)], &[0x40]), Some((END, 0)));
        c.receive(&[STX, 0xC1, ITB, 0xC2, ETX]);
        assert_eq!(read(&mut d, &mut r).1, [STX, 0xC1, ITB, 0, 0xC2, ETX, 0]);
        c.receive(&[DLE, STX, 0xC1, DLE, ITB, 0xC2, ETB]);
        assert_eq!(
            read(&mut d, &mut r).1,
            [DLE, STX, 0xC1, ITB, 0, 0xC2, ETB, 0]
        );
        c.receive(&[DLE, STX, 0xC1, DLE, ETX]);
        assert_eq!(read(&mut d, &mut r).1, [DLE, STX, 0xC1, ETX, 0]);
        // Not after the other endings.
        c.receive(&[ENQ]);
        assert_eq!(read(&mut d, &mut r).1, [ENQ]);
        // Set Mode's other bits, and Disable, turn it off.
        assert_eq!(r.start(&mut d, 0, &[(0x23, 0, 1)], &[0xBF]), Some((END, 0)));
        c.receive(&[STX, ETX]);
        assert_eq!(read(&mut d, &mut r).1, [STX, ETX]);
        assert_eq!(r.start(&mut d, 0, &[(0x23, 0, 1)], &[0x40]), Some((END, 0)));
        assert_eq!(r.start(&mut d, 0, &[(0x2F, SLI, 1)], &[]), Some((END, 0)));
        assert_eq!(r.start(&mut d, 0, &[(0x27, SLI, 1)], &[]), Some((END, 0)));
        c.receive(&[STX, ETX]);
        assert_eq!(read(&mut d, &mut r).1, [STX, ETX]);
    }

    #[test]
    fn a_read_waits_for_its_ending() {
        let (mut d, c, mut r) = enabled();
        // Characters that came before the Read are kept for it.
        c.receive(&[STX, 0xC1]);
        assert_eq!(r.start(&mut d, 0, &[(0x02, SLI, 256)], &[]), None);
        // A DLE waits for what follows it.
        c.receive(&[DLE]);
        assert_eq!(r.poll(&mut d, 0), None);
        c.receive(&[DLE, ETX, ENQ]);
        assert_eq!(r.poll(&mut d, 0), Some((END, 0)));
        assert_eq!(r.bytes(DATA, 5), [STX, 0xC1, DLE, DLE, ETX]);
        // The rest is the next Read's.
        assert_eq!(read(&mut d, &mut r), (Some((END, 0)), vec![ENQ]));
        // Two blocks: two Reads.
        c.receive(&[STX, 0xC1, ETX, STX, 0xC2, ETX]);
        assert_eq!(read(&mut d, &mut r).1, [STX, 0xC1, ETX]);
        assert_eq!(read(&mut d, &mut r).1, [STX, 0xC2, ETX]);
        // Exactly the count with its ending: no lost data.
        c.receive(&[STX, ETX]);
        assert_eq!(r.start(&mut d, 0, &[(0x02, 0, 2)], &[]), Some((END, 0)));
        // A DLE in transparent text waits for its follower.
        c.receive(&[DLE, STX, DLE]);
        assert_eq!(r.start(&mut d, 0, &[(0x02, SLI, 256)], &[]), None);
        c.receive(&[ETX]);
        assert_eq!(r.poll(&mut d, 0), Some((END, 0)));
        assert_eq!(r.bytes(DATA, 3), [DLE, STX, ETX]);
    }

    #[test]
    fn the_count_runs_out() {
        let (mut d, c, mut r) = enabled();
        // Lost data; the rest of the transmission is dropped, to its end.
        c.receive(&[STX, 0xC1, 0xC2, 0xC3, 0xC4]);
        assert_eq!(r.start(&mut d, 0, &[(0x02, SLI, 3)], &[]), Some((UC, 0)));
        assert_eq!(r.bytes(DATA, 3), [STX, 0xC1, 0xC2]);
        assert_eq!(r.sense(&mut d), sense::LOST_DATA);
        c.receive(&[0xC5, EOT, ETX, ENQ]);
        assert_eq!(read(&mut d, &mut r), (Some((END, 0)), vec![ENQ]));
        // In transparent text, an ETX is no end of what is dropped.
        c.receive(&[DLE, STX, 0xC1, 0xC2, ETX, DLE, DLE, 0xC3, DLE, ETX, NAK]);
        assert_eq!(r.start(&mut d, 0, &[(0x02, SLI, 3)], &[]), Some((UC, 0)));
        assert_eq!(r.bytes(DATA, 3), [DLE, STX, 0xC1]);
        assert_eq!(read(&mut d, &mut r), (Some((END, 0)), vec![NAK]));
        // A pair that does not fit is dropped whole, and no data check
        // comes of what is dropped.
        c.receive(&[DLE, STX, 0xC1, DLE, 0xC9, DLE, ETX, ENQ]);
        assert_eq!(r.start(&mut d, 0, &[(0x02, SLI, 4)], &[]), Some((UC, 0)));
        assert_eq!(r.sense(&mut d), sense::LOST_DATA);
        assert_eq!(read(&mut d, &mut r), (Some((END, 0)), vec![ENQ]));
        // The EIB counts.
        assert_eq!(r.start(&mut d, 0, &[(0x23, 0, 1)], &[0x40]), Some((END, 0)));
        c.receive(&[STX, ETX]);
        assert_eq!(r.start(&mut d, 0, &[(0x02, SLI, 2)], &[]), Some((UC, 0)));
        // A Read that waits ends when its count runs out.
        c.receive(&[STX, 0xC1]);
        assert_eq!(r.start(&mut d, 0, &[(0x02, SLI, 3)], &[]), None);
        c.receive(&[0xC2, 0xC3]);
        assert_eq!(r.poll(&mut d, 0), Some((UC, 0)));
    }

    #[test]
    fn the_read_timer() {
        let (mut d, c, mut r) = enabled();
        let t0 = 1_000_000;
        assert_eq!(r.start(&mut d, t0, &[(0x02, SLI, 256)], &[]), None);
        assert_eq!(r.until, Some(t0 + RECEIVE));
        // Characters outside a block do not start it again.
        c.receive(&[0xC1]);
        assert_eq!(r.poll(&mut d, t0 + 10), None);
        assert_eq!(r.until, Some(t0 + RECEIVE));
        // In a block each does.
        c.receive(&[STX]);
        assert_eq!(r.poll(&mut d, t0 + 20), None);
        assert_eq!(r.until, Some(t0 + 20 + RECEIVE));
        c.receive(&[0xC2]);
        let t1 = t0 + 2 * RECEIVE;
        assert_eq!(r.poll(&mut d, t1), None);
        assert_eq!(r.until, Some(t1 + RECEIVE));
        // Another ask does not.
        assert_eq!(r.poll(&mut d, t1 + 5), None);
        assert_eq!(r.until, Some(t1 + RECEIVE));
        // At the timer: timeout; what came is stored, the block goes on.
        assert_eq!(r.poll(&mut d, t1 + RECEIVE), Some((UC, 0)));
        assert_eq!(r.bytes(DATA, 3), [0xC1, STX, 0xC2]);
        assert_eq!(r.sense(&mut d), sense::TIMEOUT);
        c.receive(&[EOT, ETX]);
        assert_eq!(read(&mut d, &mut r).1, [EOT, ETX]);
        // Nothing comes: timeout.
        assert_eq!(r.start(&mut d, 0, &[(0x02, SLI, 256)], &[]), None);
        assert_eq!(r.poll(&mut d, RECEIVE - 1), None);
        assert_eq!(r.poll(&mut d, RECEIVE), Some((UC, 0)));
        assert_eq!(r.sense(&mut d), sense::TIMEOUT);
    }

    #[test]
    fn prepare_leaves_the_data_to_the_read() {
        let (mut d, c, mut r) = enabled();
        assert_eq!(
            r.start(&mut d, 0, &[(0x06, CC | SLI, 1), (0x02, SLI, 256)], &[]),
            None
        );
        assert_eq!(r.until, None, "no timer");
        assert_eq!(r.poll(&mut d, u64::MAX / 2), None);
        c.receive(&[STX, 0xC1]);
        assert_eq!(r.poll(&mut d, 0), None, "the Read waits for its end");
        c.receive(&[ETX]);
        assert_eq!(r.poll(&mut d, 0), Some((END, 0)));
        assert_eq!(r.bytes(DATA + 0x100, 3), [STX, 0xC1, ETX]);
        // Data there: it ends at once.
        c.receive(&[ENQ]);
        assert_eq!(r.start(&mut d, 0, &[(0x06, SLI, 1)], &[]), Some((END, 0)));
        assert_eq!(read(&mut d, &mut r).1, [ENQ]);
    }

    #[test]
    fn writes_on_the_line() {
        let (mut d, c, mut r) = enabled();
        let data = [STX, 0xC1, DLE, ETX, 0xC2];
        assert_eq!(r.start(&mut d, 0, &[(0x01, 0, 5)], &data), None);
        // The characters' time at 2400 bps (virtual time).
        assert_eq!(r.until, Some(5 * CHARACTER));
        assert_eq!(r.poll(&mut d, 5 * CHARACTER - 1), None);
        assert!(c.take().characters.is_empty(), "sent at its end");
        assert_eq!(r.poll(&mut d, 5 * CHARACTER), Some((END, 0)));
        assert_eq!(c.take().characters, [STX, 0xC1, DLE, ETX]);
        // Chained Writes, back to back.
        let mut data = vec![0; 0x101];
        data[0] = ENQ;
        data[0x100] = EOT;
        assert_eq!(
            r.start(&mut d, 0, &[(0x01, CC, 1), (0x01, 0, 1)], &data),
            None
        );
        assert_eq!(r.poll(&mut d, CHARACTER), None);
        assert_eq!(r.poll(&mut d, 2 * CHARACTER), Some((END, 0)));
        assert_eq!(c.take().characters, [ENQ, EOT]);
    }

    #[test]
    fn transparent_text_in_two_writes() {
        let (mut d, c, mut r) = enabled();
        let mut data = vec![0; 0x102];
        data[..5].copy_from_slice(&[DLE, STX, 0xC1, DLE, 0xC2]);
        data[0x100..0x102].copy_from_slice(&[DLE, ETX]);
        assert_eq!(
            r.start(&mut d, 0, &[(0x01, CC, 5), (0x01, 0, 2)], &data),
            None
        );
        assert_eq!(r.poll(&mut d, 5 * CHARACTER), None);
        assert_eq!(r.poll(&mut d, 7 * CHARACTER), Some((END, 0)));
        assert_eq!(
            c.take().characters,
            [DLE, STX, 0xC1, DLE, DLE, 0xC2, DLE, ETX]
        );
        // The line is out of the Transparent Wait Mode: a Read goes.
        c.receive(&[DLE, ACK1]);
        assert_eq!(read(&mut d, &mut r).0, Some((END, 0)));
    }

    #[test]
    fn the_transparent_wait_mode() {
        let (mut d, c, mut r) = enabled();
        let t0 = 1_000_000;
        assert_eq!(
            r.start(&mut d, t0, &[(0x01, 0, 3)], &[DLE, STX, 0xC1]),
            None
        );
        let t1 = t0 + 3 * CHARACTER;
        assert_eq!(r.poll(&mut d, t1), Some((END, 0)));
        // Read, Prepare, Enable, Disable, Set Mode, Dial, Poll, Search and
        // Address Prepare are rejected; Sense and No-op are not.
        for code in [0x02, 0x06, 0x27, 0x2F, 0x23, 0x29, 0x09, 0x0E, 0x1E] {
            assert_eq!(r.start(&mut d, t1, &[(code, SLI, 1)], &[0]), None);
            // A moment, for the channel to give the time.
            assert_eq!(r.until, Some(t1 + 1));
            assert_eq!(
                r.poll(&mut d, t1 + 1),
                Some((unit::UNIT_CHECK, 0)),
                "{code:02X}"
            );
            assert_eq!(r.sense(&mut d), sense::COMMAND_REJECT);
        }
        assert_eq!(r.start(&mut d, t1, &[(0x03, SLI, 1)], &[]), Some((END, 0)));
        // The second Write in time.
        let t2 = t1 + TRANSPARENT_WAIT - 1;
        assert_eq!(
            r.start(&mut d, t2, &[(0x01, 0, 3)], &[DLE, DLE, 0xC2]),
            None
        );
        assert_eq!(r.poll(&mut d, t2 + 3 * CHARACTER), Some((END, 0)));
        // Without its end it leaves the mode too.
        assert_eq!(c.take().characters, [DLE, STX, 0xC1, DLE, DLE, 0xC2]);
        c.receive(&[ENQ]);
        assert_eq!(read(&mut d, &mut r).0, Some((END, 0)));
    }

    #[test]
    fn the_transparent_wait_runs_out() {
        for code in [0x01, 0x02, 0x06, 0x09, 0x0E, 0x1E, 0x23, 0x27, 0x29, 0x2F] {
            let (mut d, c, mut r) = enabled();
            let t0 = 1_000_000;
            assert_eq!(r.start(&mut d, t0, &[(0x01, 0, 2)], &[DLE, STX]), None);
            let t1 = t0 + 2 * CHARACTER;
            assert_eq!(r.poll(&mut d, t1), Some((END, 0)));
            assert_eq!(c.take().characters, [DLE, STX]);
            // The next command after the time: timeout, nothing sent, and
            // the mode is over.
            let t2 = t1 + TRANSPARENT_WAIT;
            assert_eq!(r.start(&mut d, t2, &[(code, SLI, 2)], &[DLE, ETX]), None);
            assert_eq!(
                r.poll(&mut d, t2 + 2 * CHARACTER),
                Some((UC, 0)),
                "{code:02X}"
            );
            assert_eq!(r.sense(&mut d), sense::TIMEOUT);
            assert!(c.take().characters.is_empty());
            c.receive(&[ENQ]);
            assert_eq!(read(&mut d, &mut r).0, Some((END, 0)), "{code:02X}");
        }
    }

    #[test]
    fn enable_and_disable() {
        // A switched line: Enable waits for a call, with no timer.
        let (mut d, _) = bsc(true, false, Pace::Line);
        let mut r = Run::new();
        assert!(!d.line().answers());
        assert_eq!(r.start(&mut d, 0, &[(0x27, SLI, 1)], &[]), None);
        assert_eq!(r.until, None);
        let c = d.line().call().unwrap();
        assert_eq!(r.poll(&mut d, 0), Some((END, 0)));
        c.receive(&[ENQ]);
        assert_eq!(read(&mut d, &mut r).0, Some((END, 0)));
        // Disable hangs up.
        assert_eq!(r.start(&mut d, 0, &[(0x2F, SLI, 1)], &[]), Some((END, 0)));
        assert!(!d.line().connected());
        assert!(c.take().ended);
        // The line is not enabled: Write, Read, Prepare are intervention
        // required.
        for code in [0x01, 0x02, 0x06] {
            assert_eq!(r.start(&mut d, 0, &[(code, SLI, 1)], &[0]), Some((UC, 0)));
            assert_eq!(r.sense(&mut d), sense::INTERVENTION_REQUIRED);
        }
        // A leased line: Enable ends at once, with a call or without;
        // Disable keeps the call.
        let (mut d, _) = bsc(false, false, Pace::Line);
        assert_eq!(r.start(&mut d, 0, &[(0x27, SLI, 1)], &[]), Some((END, 0)));
        let c = d.line().call().unwrap();
        assert_eq!(r.start(&mut d, 0, &[(0x2F, SLI, 1)], &[]), Some((END, 0)));
        assert!(d.line().connected());
        assert!(!c.take().ended);
        assert_eq!(r.start(&mut d, 0, &[(0x02, SLI, 1)], &[]), Some((UC, 0)));
        assert_eq!(r.sense(&mut d), sense::INTERVENTION_REQUIRED);
        // Disable puts the receiving side between blocks.
        assert_eq!(r.start(&mut d, 0, &[(0x27, SLI, 1)], &[]), Some((END, 0)));
        c.receive(&[STX, 0xC1, 0xC2]);
        assert_eq!(r.start(&mut d, 0, &[(0x02, SLI, 2)], &[]), Some((UC, 0)));
        assert_eq!(r.start(&mut d, 0, &[(0x2F, SLI, 1)], &[]), Some((END, 0)));
        assert_eq!(r.start(&mut d, 0, &[(0x27, SLI, 1)], &[]), Some((END, 0)));
        assert_eq!(d.line().state().bsc.block, Block::Control);
        assert!(!d.line().state().bsc.discard);
    }

    #[test]
    fn a_leased_line_without_its_station() {
        let (mut d, _) = bsc(false, false, Pace::Line);
        let mut r = Run::new();
        assert_eq!(r.start(&mut d, 0, &[(0x27, SLI, 1)], &[]), Some((END, 0)));
        // A Write is lost; a Read times out.
        assert_eq!(r.start(&mut d, 0, &[(0x01, 0, 1)], &[ENQ]), None);
        assert_eq!(r.poll(&mut d, CHARACTER), Some((END, 0)));
        assert!(d.line().state().output.is_empty());
        assert_eq!(r.start(&mut d, 0, &[(0x02, SLI, 256)], &[]), None);
        assert_eq!(r.poll(&mut d, RECEIVE), Some((UC, 0)));
        assert_eq!(r.sense(&mut d), sense::TIMEOUT);
        // The station comes; Prepare waits for it.
        assert_eq!(r.start(&mut d, 0, &[(0x06, SLI, 1)], &[]), None);
        let c = d.line().call().unwrap();
        assert_eq!(r.poll(&mut d, 0), None);
        c.receive(&[ENQ]);
        assert_eq!(r.poll(&mut d, 0), Some((END, 0)));
        assert_eq!(read(&mut d, &mut r).1, [ENQ]);
        // It goes away while a Read runs: intervention required, once.
        assert_eq!(r.start(&mut d, 0, &[(0x02, SLI, 256)], &[]), None);
        c.end();
        assert_eq!(r.poll(&mut d, 0), Some((UC, 0)));
        assert_eq!(r.sense(&mut d), sense::INTERVENTION_REQUIRED);
        assert_eq!(r.start(&mut d, 0, &[(0x01, 0, 1)], &[ENQ]), None);
        assert_eq!(r.poll(&mut d, CHARACTER), Some((END, 0)));
        // It goes away with no command: the next is told, once.
        let c = d.line().call().unwrap();
        c.end();
        assert_eq!(r.start(&mut d, 0, &[(0x01, SLI, 1)], &[ENQ]), Some((UC, 0)));
        assert_eq!(r.sense(&mut d), sense::INTERVENTION_REQUIRED);
        assert_eq!(r.start(&mut d, 0, &[(0x01, 0, 1)], &[ENQ]), None);
        // Or the Prepare that waits.
        let c = d.line().call().unwrap();
        assert_eq!(r.poll(&mut d, CHARACTER), Some((END, 0)));
        assert_eq!(r.start(&mut d, 0, &[(0x06, SLI, 1)], &[]), None);
        c.end();
        assert_eq!(r.poll(&mut d, 0), Some((UC, 0)));
        // Or the Write.
        let c = d.line().call().unwrap();
        assert_eq!(r.start(&mut d, 0, &[(0x01, SLI, 1)], &[ENQ]), None);
        c.end();
        assert_eq!(r.poll(&mut d, 0), Some((UC, 0)));
        // A new call begins between blocks, with nothing to tell.
        let c = d.line().call().unwrap();
        c.receive(&[STX]);
        assert_eq!(r.start(&mut d, 0, &[(0x02, SLI, 256)], &[]), None);
        c.end();
        assert_eq!(r.poll(&mut d, 0), Some((UC, 0)));
        assert_eq!(d.line().state().bsc.block, Block::Text);
        let c = d.line().call().unwrap();
        assert_eq!(d.line().state().bsc.block, Block::Control);
        c.receive(&[ETX]);
        assert_eq!(read(&mut d, &mut r).1, [ETX]);
    }

    #[test]
    fn a_switched_line_that_drops() {
        let (mut d, _) = bsc(true, false, Pace::Line);
        let mut r = Run::new();
        assert_eq!(r.start(&mut d, 0, &[(0x27, SLI, 1)], &[]), None);
        let c = d.line().call().unwrap();
        assert_eq!(r.poll(&mut d, 0), Some((END, 0)));
        assert_eq!(r.start(&mut d, 0, &[(0x02, SLI, 256)], &[]), None);
        c.end();
        assert_eq!(r.poll(&mut d, 0), Some((UC, 0)));
        // Until the next call.
        for _ in 0..2 {
            assert_eq!(r.start(&mut d, 0, &[(0x01, SLI, 1)], &[ENQ]), Some((UC, 0)));
            assert_eq!(r.sense(&mut d), sense::INTERVENTION_REQUIRED);
        }
        assert!(!d.line().state().bsc.dropped);
    }

    #[test]
    fn dial() {
        let digits = [1, 2, 7, 0xD, 0, 0xD, 0, 0xD, 1, 0xD, 3, 7, 8, 0, 0xC];
        // Without the Autocall feature, or on a leased line: rejected.
        for (switched, autocall) in [(true, false), (false, true)] {
            let (mut d, _) = bsc(switched, autocall, Pace::Line);
            let mut r = Run::new();
            assert_eq!(
                r.start(&mut d, 0, &[(0x29, 0, 15)], &digits),
                Some((unit::UNIT_CHECK, 0))
            );
            assert_eq!(r.sense(&mut d), sense::COMMAND_REJECT);
        }
        let (mut d, _) = bsc(true, true, Pace::Line);
        let line = Arc::clone(d.line());
        let mut r = Run::new();
        // The host side makes the call.
        assert!(line.wait_dial(Duration::ZERO).is_none());
        assert_eq!(r.start(&mut d, 0, &[(0x29, 0, 15)], &digits), None);
        assert_eq!(r.until, Some(DIAL));
        assert!(line.dialed().is_none(), "not taken");
        assert_eq!(
            line.wait_dial(Duration::ZERO).as_deref(),
            Some("127.0.0.1:3780")
        );
        assert!(line.wait_dial(Duration::ZERO).is_none(), "taken once");
        assert!(line.call().is_none(), "it answers no call meanwhile");
        let c = line.dialed().unwrap();
        assert!(line.dialed().is_none());
        assert_eq!(r.poll(&mut d, 0), Some((END, 0)));
        // The line is enabled by it.
        c.receive(&[DLE, ACK0]);
        assert_eq!(read(&mut d, &mut r).0, Some((END, 0)));
        // A Dial on a line with its call: lost data.
        assert_eq!(r.start(&mut d, 0, &[(0x29, 0, 15)], &digits), Some((UC, 0)));
        assert_eq!(r.sense(&mut d), sense::LOST_DATA);
        assert_eq!(r.start(&mut d, 0, &[(0x2F, SLI, 1)], &[]), Some((END, 0)));
        // The call cannot be made: timeout.
        assert_eq!(r.start(&mut d, 0, &[(0x29, 0, 15)], &digits), None);
        assert!(line.wait_dial(Duration::ZERO).is_some());
        assert_eq!(r.poll(&mut d, 0), None);
        line.dial_failed();
        assert!(line.dialed().is_none());
        assert_eq!(r.poll(&mut d, 0), Some((UC, 0)));
        assert_eq!(r.sense(&mut d), sense::TIMEOUT);
        line.dial_failed();
        // No call in 40 seconds: timeout.
        assert_eq!(r.start(&mut d, 0, &[(0x29, 0, 15)], &digits), None);
        assert_eq!(r.poll(&mut d, DIAL - 1), None);
        assert_eq!(r.poll(&mut d, DIAL), Some((UC, 0)));
        assert_eq!(r.sense(&mut d), sense::TIMEOUT);
        assert!(line.wait_dial(Duration::ZERO).is_none(), "the Dial is over");
        // Digits that are no address: timeout at once.
        assert_eq!(
            r.start(&mut d, 0, &[(0x29, 0, 3)], &[1, 2, 3]),
            Some((UC, 0))
        );
        assert_eq!(r.sense(&mut d), sense::TIMEOUT);
    }

    #[test]
    fn the_host_side_waits_for_a_dial() {
        let (mut d, _) = bsc(true, true, Pace::Line);
        let line = Arc::clone(d.line());
        let host = std::thread::spawn(move || {
            let begun = std::time::Instant::now();
            (line.wait_dial(Duration::from_secs(60)), begun.elapsed())
        });
        std::thread::sleep(Duration::from_millis(20));
        let mut r = Run::new();
        let digits = [1, 0xD, 2, 0xD, 3, 0xD, 4, 0xD, 5];
        assert_eq!(r.start(&mut d, 0, &[(0x29, 0, 9)], &digits), None);
        let (address, took) = host.join().unwrap();
        assert_eq!(address.as_deref(), Some("1.2.3.4:5"));
        assert!(took < Duration::from_secs(20), "{took:?}");
    }

    #[test]
    fn halt_io() {
        // Enable, Prepare, Dial: unit exception.
        let (mut d, _) = bsc(true, true, Pace::Line);
        let mut r = Run::new();
        assert_eq!(r.start(&mut d, 0, &[(0x27, SLI, 1)], &[]), None);
        assert_eq!(r.halt(&mut d), (UE, 0));
        assert!(!d.line().answers());
        let digits = [1, 0xD, 2, 0xD, 3, 0xD, 4, 0xD, 5];
        assert_eq!(r.start(&mut d, 0, &[(0x29, SLI, 9)], &digits), None);
        assert_eq!(r.halt(&mut d), (UE, 0));
        assert!(d.line().wait_dial(Duration::ZERO).is_none());
        let (mut d, c, mut r) = enabled();
        assert_eq!(r.start(&mut d, 0, &[(0x06, SLI, 1)], &[]), None);
        assert_eq!(r.halt(&mut d), (UE, 0));
        // A Read: lost data, what came is lost and the rest of its block.
        assert_eq!(r.start(&mut d, 0, &[(0x02, SLI, 256)], &[]), None);
        assert_eq!(r.halt(&mut d), (UC, 0));
        assert_eq!(r.sense(&mut d), sense::LOST_DATA);
        c.receive(&[STX, 0xC1]);
        assert_eq!(r.start(&mut d, 0, &[(0x02, SLI, 256)], &[]), None);
        assert_eq!(r.halt(&mut d), (UC, 0));
        c.receive(&[0xC2, ETX, ENQ]);
        assert_eq!(read(&mut d, &mut r).1, [ENQ]);
        // A whole block longer than the Read's count: nothing of it is
        // still to come, and what comes next is read.
        assert_eq!(r.start(&mut d, 0, &[(0x02, SLI, 2)], &[]), None);
        c.receive(&[STX, 0xC1, 0xC2, 0xC3, ETX]);
        assert_eq!(r.halt(&mut d), (UC, 0));
        c.receive(&[ENQ]);
        assert_eq!(read(&mut d, &mut r).1, [ENQ]);
        // A Write: nothing sent.
        assert_eq!(r.start(&mut d, 0, &[(0x01, SLI, 1)], &[ENQ]), None);
        assert_eq!(r.halt(&mut d), (END, 0));
        assert!(c.take().characters.is_empty());
    }

    #[test]
    fn rejected_and_kept_commands() {
        let (mut d, c, mut r) = enabled();
        // Poll, Search, Address Prepare, Wrap, Break, Inhibit, and what
        // is no command.
        for code in [0x09, 0x0E, 0x1E, 0x05, 0x0D, 0x0A, 0x07, 0xF4] {
            assert_eq!(
                r.start(&mut d, 0, &[(code, SLI, 1)], &[0]),
                Some((unit::UNIT_CHECK, 0)),
                "{code:02X}"
            );
            assert_eq!(r.sense(&mut d), sense::COMMAND_REJECT);
        }
        // No-op and the set-address commands keep the sense byte; others
        // reset it.
        for code in [0x03, 0x13, 0x17, 0x1B, 0x1F] {
            assert_eq!(
                r.start(&mut d, 0, &[(0x09, SLI, 1)], &[0]),
                Some((unit::UNIT_CHECK, 0))
            );
            assert_eq!(r.start(&mut d, 0, &[(code, SLI, 1)], &[0]), Some((END, 0)));
            assert_eq!(r.sense(&mut d), sense::COMMAND_REJECT);
        }
        c.receive(&[ENQ]);
        assert_eq!(read(&mut d, &mut r).0, Some((END, 0)));
        assert_eq!(r.sense(&mut d), 0);
    }

    #[test]
    fn a_reset() {
        let (mut d, c, mut r) = enabled();
        assert_eq!(r.start(&mut d, 0, &[(0x23, 0, 1)], &[0x40]), Some((END, 0)));
        assert_eq!(r.start(&mut d, 0, &[(0x01, 0, 2)], &[DLE, STX]), None);
        assert_eq!(r.poll(&mut d, 2 * CHARACTER), Some((END, 0)));
        c.receive(&[STX, 0xC1]);
        ferrite_ccw::Device::reset(&mut d);
        let s = d.line().state();
        assert!(!s.bsc.enabled && !s.bsc.eib && s.bsc.wait.is_none());
        assert!(s.connected(), "a leased line keeps its call");
        drop(s);
        assert_eq!(r.start(&mut d, 0, &[(0x02, SLI, 1)], &[]), Some((UC, 0)));
        assert_eq!(r.sense(&mut d), sense::INTERVENTION_REQUIRED);
        // A switched line hangs up.
        let (mut d, _) = bsc(true, false, Pace::Line);
        assert_eq!(r.start(&mut d, 0, &[(0x27, SLI, 1)], &[]), None);
        let c = d.line().call().unwrap();
        assert_eq!(r.poll(&mut d, 0), Some((END, 0)));
        ferrite_ccw::Device::reset(&mut d);
        assert!(c.take().ended);
    }

    #[test]
    fn in_real_time() {
        let (mut d, _) = bsc(false, false, Pace::Host);
        let c = d.line().call().unwrap();
        let mut r = Run::new();
        assert_eq!(r.start(&mut d, 0, &[(0x27, SLI, 1)], &[]), Some((END, 0)));
        assert_eq!(
            r.start(&mut d, 0, &[(0x01, 0, 4)], &[STX, 0xC1, 0xC2, ETX]),
            None
        );
        assert_eq!(r.until, Some(super::super::FLOOR));
        assert_eq!(r.poll(&mut d, super::super::FLOOR), Some((END, 0)));
        assert_eq!(c.take().characters, [STX, 0xC1, 0xC2, ETX]);
    }

    #[test]
    fn more_read_endings() {
        let (mut d, c, mut r) = enabled();
        for (line, status, stored) in [
            // In a block DLE with an ending character is data.
            (
                &[STX, 0xC1, DLE, ETX, 0xC2, ETX][..],
                END,
                &[STX, 0xC1, DLE, ETX, 0xC2, ETX][..],
            ),
            // SOH begins a block: EOT in it is data.
            (&[SOH, 0xC1, EOT, ETX], END, &[SOH, 0xC1, EOT, ETX]),
            // ENQ ends the block: EOT then ends a Read.
            (&[STX, 0xC1, ENQ], END, &[STX, 0xC1, ENQ]),
            (&[EOT], UE, &[EOT]),
            // After DLE ITB the text is a block: EOT is data.
            (
                &[DLE, STX, 0xC1, DLE, ITB, EOT, ETX],
                END,
                &[DLE, STX, 0xC1, ITB, EOT, ETX],
            ),
        ] {
            c.receive(line);
            let (end, got) = read(&mut d, &mut r);
            assert_eq!(end, Some((status, 0)), "{line:02X?}");
            assert_eq!(got, stored, "{line:02X?}");
        }
    }

    #[test]
    fn lost_data_and_a_new_call() {
        let (mut d, c, mut r) = enabled();
        // At DLE ETX: the end of what is dropped is still the block's.
        c.receive(&[DLE, STX, 0xC1, 0xC2, DLE, ETX, ENQ]);
        assert_eq!(r.start(&mut d, 0, &[(0x02, SLI, 4)], &[]), Some((UC, 0)));
        assert_eq!(r.bytes(DATA, 4), [DLE, STX, 0xC1, 0xC2]);
        assert_eq!(read(&mut d, &mut r), (Some((END, 0)), vec![ENQ]));
        // A new call drops nothing of the last one's, and has nothing to
        // tell.
        c.receive(&[STX, 0xC1, 0xC2]);
        assert_eq!(r.start(&mut d, 0, &[(0x02, SLI, 1)], &[]), Some((UC, 0)));
        c.end();
        let c = d.line().call().unwrap();
        c.receive(&[ENQ]);
        assert_eq!(read(&mut d, &mut r), (Some((END, 0)), vec![ENQ]));
    }

    #[test]
    fn a_dle_waits_through_a_timeout() {
        let (mut d, c, mut r) = enabled();
        // A DLE whose follower has not come stays for the next Read.
        for (first, then) in [(&[DLE][..], ACK0), (&[DLE, STX, 0xC1, DLE], ETX)] {
            c.receive(first);
            assert_eq!(r.start(&mut d, 0, &[(0x02, SLI, 256)], &[]), None);
            assert_eq!(r.poll(&mut d, RECEIVE), Some((UC, 0)));
            assert_eq!(r.sense(&mut d), sense::TIMEOUT);
            c.receive(&[then]);
            assert_eq!(read(&mut d, &mut r).0, Some((END, 0)), "{first:02X?}");
        }
    }

    #[test]
    fn the_line_times() {
        // In TOD-clock units: 3 seconds, 40 seconds, a character at 2400
        // bps.
        assert_eq!(RECEIVE, 12_288_000_000);
        assert_eq!(TRANSPARENT_WAIT, 12_288_000_000);
        assert_eq!(DIAL, 163_840_000_000);
        assert_eq!(CHARACTER, 13_653_333);
    }

    /// What came before a Write and was not read is void when the Write
    /// begins (model choice): the Read after the Write gets its answer.
    /// Without a Write between them, Reads get what came in its order.
    #[test]
    #[allow(clippy::single_range_in_vec_init)] // a list of one place
    fn a_write_voids_what_was_not_read() {
        let (mut d, c, mut r) = enabled();
        // An answer nobody read, then the program writes anew.
        assert_eq!(c.give(&[DLE, STX, 0x90, DLE, ETB]), Ok(0..5));
        assert_eq!(c.voided(), []);
        assert_eq!(r.start(&mut d, 0, &[(0x01, 0, 2)], &[SOH, ENQ]), None);
        assert!(d.line().state().input.is_empty());
        assert_eq!(r.poll(&mut d, 2 * CHARACTER), Some((END, 0)));
        // The host side is told, by the place of what it gave, once.
        let turned = |received, empty| Turned { received, empty };
        let sent = c.take();
        assert_eq!(sent.characters, [SOH, ENQ]);
        let (at, turned) = (0, turned(5, false));
        assert_eq!(sent.writes, [Wrote { at, turned }]);
        assert_eq!(c.voided(), [0..5]);
        assert_eq!(c.voided(), []);
        assert_eq!(c.give(&[DLE, NAK]), Ok(5..7));
        assert_eq!(read(&mut d, &mut r), (Some((END, 0)), vec![DLE, NAK]));
        // The first part of a block that was coming: its rest is
        // dropped too, and what follows it is read.
        c.receive(&[STX, 0xC1]);
        assert_eq!(r.start(&mut d, 0, &[(0x01, 0, 1)], &[ENQ]), None);
        assert_eq!(r.poll(&mut d, CHARACTER), Some((END, 0)));
        c.take();
        c.receive(&[0xC2, ETX, DLE, ACK0]);
        assert_eq!(read(&mut d, &mut r), (Some((END, 0)), vec![DLE, ACK0]));
        // So is the rest of transparent text, in which an ETX is data.
        c.receive(&[DLE, STX, 0xC1]);
        assert_eq!(r.start(&mut d, 0, &[(0x01, 0, 1)], &[ENQ]), None);
        assert_eq!(r.poll(&mut d, CHARACTER), Some((END, 0)));
        c.take();
        c.receive(&[ETX, 0xC2, DLE, ETB, DLE, ACK0]);
        assert_eq!(read(&mut d, &mut r), (Some((END, 0)), vec![DLE, ACK0]));
        // A Write that is not taken (the line not enabled) voids nothing.
        assert_eq!(r.start(&mut d, 0, &[(0x2F, SLI, 1)], &[]), Some((END, 0)));
        c.receive(&[ENQ]);
        assert!(r.start(&mut d, 0, &[(0x01, 0, 1)], &[ENQ]).is_some());
        assert_eq!(d.line().state().input.len(), 1);
    }

    /// A Read halted after its answer came and before it ended: the host
    /// side is told of that answer too.
    #[test]
    #[allow(clippy::single_range_in_vec_init)] // a list of one place
    fn a_halted_read_voids_what_came() {
        let (mut d, c, mut r) = enabled();
        assert_eq!(r.start(&mut d, 0, &[(0x02, SLI, 256)], &[0; 256]), None);
        assert_eq!(c.give(&[DLE, ACK0]), Ok(0..2));
        ferrite_ccw::Device::halt(&mut d);
        assert!(d.line().state().input.is_empty());
        // No Write has begun.
        assert_eq!(c.voided(), [0..2]);
        assert_eq!(c.take().writes, []);
        // The next one tells that this Read gave nothing.
        assert_eq!(r.start(&mut d, 0, &[(0x01, 0, 1)], &[NAK]), None);
        assert_eq!(r.poll(&mut d, CHARACTER), Some((END, 0)));
        let (received, empty) = (2, true);
        let turned = Turned { received, empty };
        assert_eq!(c.take().writes, [Wrote { at: 0, turned }]);
    }

    /// Each Write is told with what the program had read when it began, also
    /// where the host side takes more than one together.
    #[test]
    fn each_write_tells_what_was_read_before_it() {
        let (mut d, c, mut r) = enabled();
        let write = |r: &mut Run, d: &mut Ibm2703, bytes: &[u8]| {
            let n = bytes.len() as u16;
            assert_eq!(r.start(d, 0, &[(0x01, 0, n)], bytes), None);
            assert_eq!(r.poll(d, u64::from(n) * CHARACTER), Some((END, 0)));
        };
        // A Read that times out, then a Write.
        assert_eq!(r.start(&mut d, 0, &[(0x02, SLI, 256)], &[]), None);
        assert_eq!(r.poll(&mut d, RECEIVE), Some((UC, 0)));
        write(&mut r, &mut d, &[DLE, ACK0]);
        // An answer read, then a Write.
        assert_eq!(c.give(&[DLE, NAK]), Ok(0..2));
        assert_eq!(read(&mut d, &mut r).0, Some((END, 0)));
        write(&mut r, &mut d, &[NAK]);
        // Neither, then a Write.
        write(&mut r, &mut d, &[ENQ]);
        let sent = c.take();
        assert_eq!(sent.characters, [DLE, ACK0, NAK, ENQ]);
        let wrote = |at, received, empty| Wrote {
            at,
            turned: Turned { received, empty },
        };
        assert_eq!(
            sent.writes,
            [wrote(0, 0, true), wrote(2, 2, false), wrote(3, 2, false)]
        );
    }

    /// A transmission is on the line whole or not at all, and not after
    /// one that became void without the host side knowing. A host side
    /// that gives none is told of none.
    #[test]
    #[allow(clippy::single_range_in_vec_init)] // a list of one place
    fn a_transmission_is_given_whole() {
        let (mut d, c, mut r) = enabled();
        let text = |n: usize| [&[STX][..], &vec![0xC1; n - 2], &[ETX]].concat();
        c.receive(&[ENQ]);
        assert_eq!(r.start(&mut d, 0, &[(0x01, 0, 1)], &[ENQ]), None);
        assert_eq!(r.poll(&mut d, CHARACTER), Some((END, 0)));
        assert_eq!(c.voided(), []);
        // Longer than what is kept of single characters.
        let long = text(super::super::TYPE_AHEAD + 100);
        let n = long.len() as u64;
        assert_eq!(c.give(&long), Ok(1..1 + n));
        // No room beside it.
        assert_eq!(c.give(&[ENQ]), Ok(1 + n..1 + n));
        assert_eq!(d.line().state().input.len(), long.len());
        assert_eq!(
            r.start(&mut d, 0, &[(0x02, SLI, 8192)], &[]),
            Some((END, 0))
        );
        assert_eq!(r.bytes(DATA, long.len()), long);
        // Two that fill the line, and none beside them.
        let half = text(super::super::TYPE_AHEAD / 2);
        let k = half.len() as u64;
        assert_eq!(c.give(&half), Ok(1 + n..1 + n + k));
        assert_eq!(c.give(&half), Ok(1 + n + k..1 + n + 2 * k));
        assert_eq!(c.give(&[ENQ]), Ok(1 + n + 2 * k..1 + n + 2 * k));
        // A Write voids both: that is told before another is taken.
        assert_eq!(r.start(&mut d, 0, &[(0x01, 0, 1)], &[ENQ]), None);
        assert_eq!(c.give(&[ENQ]), Err(vec![1 + n..1 + n + 2 * k]));
        assert_eq!(c.give(&[ENQ]), Ok(1 + n + 2 * k..2 + n + 2 * k));
    }

    #[test]
    fn a_write_whose_data_chain_loops_waits_for_the_program() {
        // SYNs data-chained to a TIC back to them: the Write waits a pass
        // at a time until the program breaks the loop.
        let (mut d, c, mut r) = enabled();
        r.write(0x108, &[0x08, 0, 0x01, 0x00, 0, 0, 0, 0]);
        assert_eq!(
            r.start(&mut d, 0, &[(0x01, ferrite_ccw::Ccw::CD, 2)], &[SYN, SYN]),
            None
        );
        assert_eq!(r.until, Some(2 * CHARACTER));
        assert_eq!(r.poll(&mut d, 2 * CHARACTER), None);
        assert_eq!(r.until, Some(4 * CHARACTER));
        assert!(c.take().characters.is_empty());
        let [_, a1, a2, a3] = (DATA as u32 + 0x100).to_be_bytes();
        r.write(DATA + 0x100, &[ENQ]);
        r.write(0x110, &[0x01, a1, a2, a3, SLI, 0, 0, 1]);
        r.write(0x108, &[0x08, 0, 0x01, 0x10, 0, 0, 0, 0]);
        assert_eq!(r.poll(&mut d, 4 * CHARACTER), Some((END, 0)));
        assert_eq!(c.take().characters, [SYN, SYN, ENQ]);
    }

    #[test]
    fn a_looping_write_in_the_transparent_wait_mode() {
        // The second Write of transparent text begins in time; the later
        // passes of its loop do not time it out.
        let (mut d, c, mut r) = enabled();
        let t0 = 1_000_000;
        assert_eq!(r.start(&mut d, t0, &[(0x01, 0, 2)], &[DLE, STX]), None);
        let t1 = t0 + 2 * CHARACTER;
        assert_eq!(r.poll(&mut d, t1), Some((END, 0)));
        assert_eq!(c.take().characters, [DLE, STX]);
        r.write(0x108, &[0x08, 0, 0x01, 0x00, 0, 0, 0, 0]);
        let cd = ferrite_ccw::Ccw::CD;
        assert_eq!(r.start(&mut d, t1, &[(0x01, cd, 2)], &[SYN, SYN]), None);
        let late = t1 + TRANSPARENT_WAIT + 1;
        assert_eq!(r.poll(&mut d, late), None);
        let [_, a1, a2, a3] = (DATA as u32 + 0x100).to_be_bytes();
        r.write(DATA + 0x100, &[0xC2, DLE, ETX]);
        r.write(0x110, &[0x01, a1, a2, a3, SLI, 0, 0, 3]);
        r.write(0x108, &[0x08, 0, 0x01, 0x10, 0, 0, 0, 0]);
        assert_eq!(r.poll(&mut d, late + 2 * CHARACTER), Some((END, 0)));
        assert_eq!(c.take().characters, [SYN, SYN, 0xC2, DLE, ETX]);
    }

    #[test]
    fn a_write_waits_for_the_host_side() {
        let (mut d, c, mut r) = enabled();
        // What the host side has not taken: a Write waits for it, without
        // a timer, once its time is over.
        let big = vec![0xC1; super::super::SENDING];
        let n = big.len() as u16;
        assert_eq!(r.start(&mut d, 0, &[(0x01, 0, n)], &big), None);
        assert_eq!(r.poll(&mut d, u64::from(n) * CHARACTER), Some((END, 0)));
        assert_eq!(r.start(&mut d, 0, &[(0x01, 0, 1)], &[ENQ]), None);
        assert_eq!(r.poll(&mut d, u64::MAX / 2), None);
        assert_eq!(r.until, None);
        assert_eq!(c.take().characters.len(), big.len());
        assert_eq!(r.poll(&mut d, u64::MAX / 2), Some((END, 0)));
        assert_eq!(c.take().characters, [ENQ]);
    }

    #[test]
    fn the_transparent_wait_mode_once_more() {
        let (mut d, c, mut r) = enabled();
        let t0 = 1_000_000;
        assert_eq!(r.start(&mut d, t0, &[(0x01, 0, 2)], &[DLE, STX]), None);
        let t1 = t0 + 2 * CHARACTER;
        assert_eq!(r.poll(&mut d, t1), Some((END, 0)));
        // A rejected command waits for its moment.
        assert_eq!(r.start(&mut d, t1, &[(0x02, SLI, 1)], &[]), None);
        assert_eq!(r.poll(&mut d, t1), None);
        assert_eq!(r.poll(&mut d, t1 + 1), Some((unit::UNIT_CHECK, 0)));
        // The second Write sends as it is: ETX in it is data.
        let second = [0xC2, ETX, 0xC3];
        assert_eq!(r.start(&mut d, t1, &[(0x01, 0, 3)], &second), None);
        let t2 = t1 + 3 * CHARACTER;
        assert_eq!(r.poll(&mut d, t2), Some((END, 0)));
        assert_eq!(c.take().characters, [DLE, STX, 0xC2, ETX, 0xC3]);
        // A timeout by a rejected command, then transparent text again,
        // whose second Write is in time.
        assert_eq!(r.start(&mut d, t2, &[(0x01, 0, 2)], &[DLE, STX]), None);
        let t3 = t2 + 2 * CHARACTER;
        assert_eq!(r.poll(&mut d, t3), Some((END, 0)));
        let t4 = t3 + TRANSPARENT_WAIT;
        assert_eq!(r.start(&mut d, t4, &[(0x2F, SLI, 1)], &[]), None);
        assert_eq!(r.poll(&mut d, t4 + 1), Some((UC, 0)));
        assert_eq!(r.start(&mut d, t4, &[(0x01, 0, 2)], &[DLE, STX]), None);
        let t5 = t4 + 2 * CHARACTER;
        assert_eq!(r.poll(&mut d, t5), Some((END, 0)));
        assert_eq!(r.start(&mut d, t5, &[(0x01, 0, 2)], &[DLE, ETX]), None);
        assert_eq!(r.poll(&mut d, t5 + 2 * CHARACTER), Some((END, 0)));
        assert_eq!(c.take().characters, [DLE, STX, DLE, STX, DLE, ETX]);
    }

    #[test]
    fn enable_waits_for_its_call() {
        let (mut d, _) = bsc(true, false, Pace::Line);
        let mut r = Run::new();
        assert_eq!(r.start(&mut d, 0, &[(0x27, SLI, 1)], &[]), None);
        assert_eq!(r.poll(&mut d, u64::MAX / 2), None);
        let _c = d.line().call().unwrap();
        assert_eq!(r.poll(&mut d, 0), Some((END, 0)));
    }

    #[test]
    fn more_dial_addresses() {
        // Four digits in a group, six in the port: no address.
        let four = [0, 0, 0, 1, 0xD, 0, 0xD, 0, 0xD, 1, 0xD, 8, 0];
        let six = [1, 0xD, 2, 0xD, 3, 0xD, 4, 0xD, 0, 0, 0, 0, 8, 0];
        assert_eq!(dial_address(&four), None);
        assert_eq!(dial_address(&six), None);
    }

    #[test]
    fn a_dial_that_fails_signals() {
        let (mut d, signals) = bsc(true, true, Pace::Line);
        let mut r = Run::new();
        let digits = [1, 0xD, 2, 0xD, 3, 0xD, 4, 0xD, 5];
        assert_eq!(r.start(&mut d, 0, &[(0x29, 0, 9)], &digits), None);
        assert!(d.line().wait_dial(Duration::ZERO).is_some());
        let before = signals.load(Ordering::Relaxed);
        d.line().dial_failed();
        assert!(signals.load(Ordering::Relaxed) > before);
        assert_eq!(r.poll(&mut d, 0), Some((UC, 0)));
    }

    #[test]
    fn halt_io_drops_what_came() {
        let (mut d, c, mut r) = enabled();
        // What came between blocks is lost too.
        c.receive(&[0xC1, 0xC2]);
        assert_eq!(r.start(&mut d, 0, &[(0x02, SLI, 256)], &[]), None);
        assert_eq!(r.halt(&mut d), (UC, 0));
        c.receive(&[ENQ]);
        assert_eq!(read(&mut d, &mut r).1, [ENQ]);
    }
}
