//! A 3088 pair that carries IP packets between the program and the host, as
//! Hercules' CTCI does (D73). Its behaviour is that of a black-box
//! recording of Hercules' CTCI, cited as [REC] (docs/recordings.md): our
//! own channel programs on SDL Hercules 4.9.1; the block format is also
//! that of mvslovers/nsf370, the TCP/IP stack for MVS 3.8j that uses it.
//!
//! - Both addresses of the pair behave alike and share one [`Interface`]:
//!   one queue of packets from the host, one way out. nsf370 reads on the
//!   even address and writes on the odd one; a Read on either takes the
//!   queue, and with Reads waiting on both, a packet goes to the Read
//!   that began to wait first ([REC]).
//! - Commands by their code ([REC]): Write for every code ending in binary
//!   01; Read for those ending in 10, and X'0C' (Read Backward); No-op
//!   X'03' transfers nothing; the other control codes take their whole
//!   count and end normally; Sense X'04', X'14' and X'34' transfer
//!   nothing, even after a unit check; Sense ID X'E4' gives
//!   [`SENSE_ID`]; the other sense codes take their whole count, leave
//!   storage as it is and end with unit check (X'24', X'44' and X'64'
//!   recorded).
//! - A Read with nothing queued waits, without a limit, attention or
//!   timeout. It takes all that is queued as one block: \[hwOffset\], the
//!   block's length, then per packet [hwLength = the packet's length + 6]
//!   [X'0800'] [X'0000'] [the packet], nothing after it. The queue holds
//!   no more than one block of [`BLOCK_LIMIT`] bytes, whatever the
//!   Read's count; a packet that does not fit waits on the host's side
//!   (back-pressure, [`Network::room`]). A count shorter than the block
//!   takes its first bytes, and the rest of the block is lost: incorrect
//!   length unless suppressed, no unit check ([REC]).
//! - HALT I/O or HALT DEVICE ends a waiting Read with channel end and
//!   device end, its count as the residual count; a packet that comes
//!   after it goes to the next Read. A system reset ends a waiting Read
//!   without an interruption; what is queued stays ([REC]).
//! - A Write takes its whole count and walks the block from offset 2 to
//!   hwOffset: each segment's packet goes to the host as it is reached;
//!   hwType and the reserved halfword are not looked at, a trailing
//!   X'0000' is not needed. A segment header that does not fit before
//!   hwOffset, a segment of 6 bytes or fewer (no packet), one that goes
//!   past hwOffset or past the count, or a count under 2 ends the Write
//!   with unit check; the packets before it have gone ([REC]).
//!
//! Where Ferrite differs from the recording: a packet from the host is
//! queued whole (Hercules cuts packets longer than 2048 bytes to 2048),
//! and a Read data-chained to another carries the block on into it, as
//! data chaining does (Hercules begins a new Read with the second CCW).

use std::collections::VecDeque;
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};

use ferrite_ccw::{DataTransfer, Device, unit};

pub use crate::ctca::Signal;

/// Sense ID of both addresses: control unit 3088 model 08, device 3088
/// model 01 ([REC]).
pub const SENSE_ID: [u8; 7] = [0xFF, 0x30, 0x88, 0x08, 0x30, 0x88, 0x01];

/// The longest block a Read gives: X'5000' less 2 bytes ([REC]: a block
/// of 20478 bytes was given, one of 20479 not).
pub const BLOCK_LIMIT: usize = 0x5000 - 2;

/// The segment header: hwLength, hwType, a reserved halfword.
pub const SEGMENT_HEADER: usize = 6;

/// The hwType of every segment a Read gives, IPv6 too.
pub const IP_TYPE: [u8; 2] = [0x08, 0x00];

/// The longest packet a block holds.
pub const MAX_PACKET: usize = BLOCK_LIMIT - 2 - SEGMENT_HEADER;

const END: u8 = unit::CHANNEL_END | unit::DEVICE_END;

/// The host's side of an interface: where the packets the program writes
/// go.
pub trait Network: Send + Sync {
    /// An IP packet the program wrote. It must not wait.
    fn send(&self, packet: &[u8]);
    /// The queue has room again, after [`Interface::deliver`] refused a
    /// packet.
    fn room(&self) {}
}

/// Tells the operator of a block the program wrote that is not valid:
/// the device number and what is wrong with it.
pub type Report = Arc<dyn Fn(u16, String) + Send + Sync>;

/// What the interface holds: the packets from the host for the next Read
/// and the Reads that wait.
#[derive(Debug)]
struct Queue {
    packets: VecDeque<Vec<u8>>,
    /// The length of the block the packets make, hwOffset included.
    length: usize,
    /// The devices whose Read waits, in the order they began to wait.
    armed: VecDeque<u16>,
    /// A packet was refused: the network is told when there is room.
    refused: bool,
}

impl Queue {
    /// All that is queued, as a block.
    fn block(&mut self) -> Vec<u8> {
        let mut b = Vec::with_capacity(self.length);
        b.extend_from_slice(&(self.length as u16).to_be_bytes());
        for p in self.packets.drain(..) {
            b.extend_from_slice(&((p.len() + SEGMENT_HEADER) as u16).to_be_bytes());
            b.extend_from_slice(&IP_TYPE);
            b.extend_from_slice(&[0, 0]);
            b.extend_from_slice(&p);
        }
        self.length = 2;
        b
    }

    fn disarm(&mut self, device: u16) {
        self.armed.retain(|&d| d != device);
    }
}

/// The interface both devices of a pair share.
pub struct Interface {
    queue: Mutex<Queue>,
    signal: Signal,
    network: OnceLock<Box<dyn Network>>,
    report: Option<Report>,
}

impl std::fmt::Debug for Interface {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Interface")
            .field("queue", &self.queue)
            .finish_non_exhaustive()
    }
}

impl Interface {
    /// An interface whose devices signal their I/O system with `signal`
    /// when a packet comes for a Read that waits; a block not valid is
    /// told to `report`.
    pub fn new(signal: Signal, report: Option<Report>) -> Arc<Self> {
        Arc::new(Self {
            queue: Mutex::new(Queue {
                packets: VecDeque::new(),
                length: 2,
                armed: VecDeque::new(),
                refused: false,
            }),
            signal,
            network: OnceLock::new(),
            report,
        })
    }

    /// Where the packets the program writes go; until it is set, they are
    /// dropped. Set once.
    pub fn connect(&self, network: Box<dyn Network>) {
        let _ = self.network.set(network);
    }

    /// A device of the pair, with its device number.
    pub fn device(self: &Arc<Self>, number: u16) -> Ctci {
        Ctci {
            number,
            interface: Arc::clone(self),
            accepted: false,
        }
    }

    fn queue(&self) -> MutexGuard<'_, Queue> {
        self.queue.lock().unwrap()
    }

    /// Queues an IP packet from the host for the next Read. A packet the
    /// block has no room for now is given back: the network keeps it
    /// until [`Network::room`]. A packet longer than [`MAX_PACKET`] never
    /// fits and is dropped.
    pub fn deliver(&self, packet: Vec<u8>) -> Result<(), Vec<u8>> {
        if packet.len() > MAX_PACKET {
            return Ok(());
        }
        let wake = {
            let mut q = self.queue();
            if q.length + SEGMENT_HEADER + packet.len() > BLOCK_LIMIT {
                q.refused = true;
                return Err(packet);
            }
            q.length += SEGMENT_HEADER + packet.len();
            q.packets.push_back(packet);
            !q.armed.is_empty()
        };
        if wake {
            (self.signal)();
        }
        Ok(())
    }

    /// The bytes queued for the next Read, as its block would give them
    /// (hwOffset included); 2 when nothing is queued.
    pub fn queued(&self) -> usize {
        self.queue().length
    }

    fn send(&self, packet: &[u8]) {
        if let Some(n) = self.network.get() {
            n.send(packet);
        }
    }

    fn room(&self) {
        if let Some(n) = self.network.get() {
            n.room();
        }
    }
}

/// One address of the pair.
#[derive(Debug)]
pub struct Ctci {
    number: u16,
    interface: Arc<Interface>,
    /// The last command was accepted to wait: the channel's first question
    /// is answered so, even if a packet has come meanwhile (its signal
    /// makes the channel ask again).
    accepted: bool,
}

/// The commands, by their code ([REC]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Command {
    Write,
    Read,
    NoOp,
    Control,
    Sense,
    SenseId,
    Reject,
}

fn decode(code: u8) -> Command {
    match code {
        0x03 => Command::NoOp,
        0xE4 => Command::SenseId,
        0x04 | 0x14 | 0x34 => Command::Sense,
        c if c & 3 == 1 => Command::Write,
        c if c & 3 == 2 || c & 0x0F == 0x0C => Command::Read,
        c if c & 3 == 3 => Command::Control,
        _ => Command::Reject,
    }
}

/// Takes the command's whole count from storage without using it.
pub(crate) fn take(data: &mut dyn DataTransfer) {
    let mut buf = [0u8; 256];
    while data.fetch_up_to(&mut buf) == buf.len() {}
}

/// The packets of a block the program wrote, each given to `each` as it is
/// reached; an error ends the walk with what is wrong. A segment of 6
/// bytes, a header without a packet, is an error unless `empty` (CTCT: it
/// passes and sends nothing).
pub(crate) fn walk(block: &[u8], empty: bool, mut each: impl FnMut(&[u8])) -> Result<(), String> {
    let half = |at: usize| usize::from(u16::from_be_bytes([block[at], block[at + 1]]));
    if block.len() < 2 {
        return Err(format!("count {} is shorter than hwOffset", block.len()));
    }
    let end = half(0);
    let mut at = 2;
    while at < end {
        if at + SEGMENT_HEADER > end {
            return Err(format!(
                "the segment header at offset {at} does not fit before hwOffset {end}"
            ));
        }
        if at + 2 > block.len() {
            return Err(format!("the count ends at {at} before hwOffset {end}"));
        }
        let length = half(at);
        if length < SEGMENT_HEADER || (length == SEGMENT_HEADER && !empty) {
            return Err(format!("segment length {length} at offset {at}"));
        }
        if at + length > end {
            return Err(format!(
                "the segment of {length} bytes at offset {at} goes past hwOffset {end}"
            ));
        }
        if at + length > block.len() {
            return Err(format!(
                "the segment of {length} bytes at offset {at} goes past the count {}",
                block.len()
            ));
        }
        if length > SEGMENT_HEADER {
            each(&block[at + SEGMENT_HEADER..at + length]);
        }
        at += length;
    }
    Ok(())
}

impl Ctci {
    fn read(&mut self, data: &mut dyn DataTransfer) -> u8 {
        let (block, refused) = {
            let mut q = self.interface.queue();
            let first = q.armed.front().is_none_or(|&d| d == self.number);
            if q.packets.is_empty() || !first {
                if !q.armed.contains(&self.number) {
                    q.armed.push_back(self.number);
                }
                self.accepted = true;
                return 0;
            }
            q.disarm(self.number);
            let block = q.block();
            (block, std::mem::take(&mut q.refused))
        };
        if refused {
            self.interface.room();
        }
        data.store(&block);
        END
    }

    fn write(&mut self, data: &mut dyn DataTransfer) -> u8 {
        let count = data.count().unwrap_or(0xFFFF).min(1 << 20);
        let mut block = vec![0u8; count];
        let n = data.fetch_up_to(&mut block);
        block.truncate(n);
        match walk(&block, false, |p| self.interface.send(p)) {
            Ok(()) => END,
            Err(why) => {
                if let Some(r) = &self.interface.report {
                    r(self.number, why);
                }
                END | unit::UNIT_CHECK
            }
        }
    }
}

impl Device for Ctci {
    fn execute(&mut self, code: u8, data: &mut dyn DataTransfer) -> u8 {
        self.accepted = false;
        match decode(code) {
            Command::Write => self.write(data),
            Command::Read => self.read(data),
            Command::NoOp | Command::Sense => END,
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

    /// Right after a Read is accepted: it waits. Then: until a packet is
    /// queued and this Read is the first that waits.
    fn waiting(&mut self) -> bool {
        if std::mem::take(&mut self.accepted) {
            return true;
        }
        let q = self.interface.queue();
        q.armed.contains(&self.number)
            && (q.packets.is_empty() || q.armed.front() != Some(&self.number))
    }

    fn halt(&mut self) -> u8 {
        self.accepted = false;
        self.interface.queue().disarm(self.number);
        END
    }

    fn reset(&mut self) {
        self.accepted = false;
        self.interface.queue().disarm(self.number);
    }
}

#[cfg(test)]
mod tests;
