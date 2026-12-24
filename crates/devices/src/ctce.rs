//! The wire of Hercules' CTCE (D77): how the events of a channel-to-channel
//! adapter's side ([`crate::ctca`]) cross to a Hercules whose device is a
//! `CTCE`, and back. CTCE has no manual; the wire is that of a black-box
//! recording of Hercules' CTCE, cited as [REC] (docs/recordings.md): two
//! SDL Hercules 4.9.1 with our own channel programs, the TCP segments
//! between them captured, then one Hercules against a partner of our own.
//! The adapter itself stays the manual's: only the wire is Hercules'.
//!
//! - Each side sends its frames on a TCP connection it made to the other
//!   and reads the other's on the one it accepted. The first 16 bytes of
//!   a connection are a [`Hello`].
//! - A frame is a 16-byte header and a Write's data. The numbers are
//!   little-endian, the order of Hercules on its usual hosts; a Hercules on
//!   a big-endian host is not understood.
//! - The header: the command byte; the state ([`CONTROL`], [`READ`],
//!   [`WRITE`]: the command waits; [`DONE`]: it matched, or needs no
//!   partner; [`RESET`]); the count; a counter of the sender's frames on
//!   the connection and `00 00 01`; the frame's length; the sender's
//!   device number; `01 00 00 00`. Hercules does not look at the counter,
//!   the bytes after it, the last four and the device number ([REC]).
//! - A Write ships its data with the Write. The frame's length field has
//!   16 bits: a frame carries at most [`MAX_DATA`] bytes (a longer block
//!   wraps the field on Hercules, and its Read never ends).

use crate::ctca::Event;

/// The bytes of a header, and of a [`Hello`].
pub const HEADER: usize = 16;
/// The most data bytes a frame carries: what fits the 16-bit length.
pub const MAX_DATA: usize = u16::MAX as usize - HEADER;

/// The state of a Control that waits.
pub const CONTROL: u8 = 1;
/// The state of a Read that waits.
pub const READ: u8 = 2;
/// The state of a Write that waits, its data with it.
pub const WRITE: u8 = 3;
/// The state of a command that matched, or needs no partner.
pub const DONE: u8 = 4;
/// The state of a halt, a reset or the device's start ([REC]: X'00').
pub const RESET: u8 = 5;

/// The flags of a first connection: the side that accepts it renews its
/// own connection to the sender ([REC]).
pub const FIRST: u16 = 0x0000;
/// The flags of a renewed connection, made after accepting a first one
/// (in the hello's byte order: `01 80`).
pub const RENEWED: u16 = 0x8001;

/// The first 16 bytes of a connection: two flag bytes, the sender's port
/// (Hercules' `lport`), its IPv4 address, the hello's length, its device
/// number, `01 00 00 00`. Hercules checks only the port, against its
/// `rport` ([REC]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Hello {
    /// [`FIRST`] or [`RENEWED`] (as read little-endian).
    pub flags: u16,
    /// The port the sender listens on.
    pub port: u16,
    /// The sender's IPv4 address.
    pub address: [u8; 4],
    /// The sender's device number.
    pub device: u16,
}

impl Hello {
    /// The hello's bytes.
    pub fn encode(&self) -> [u8; HEADER] {
        let mut b = [0u8; HEADER];
        b[0..2].copy_from_slice(&self.flags.to_le_bytes());
        b[2..4].copy_from_slice(&self.port.to_le_bytes());
        b[4..8].copy_from_slice(&self.address);
        b[8..10].copy_from_slice(&(HEADER as u16).to_le_bytes());
        b[10..12].copy_from_slice(&self.device.to_le_bytes());
        b[12] = 1;
        b
    }

    /// The hello of `b`; nothing in it is checked here.
    pub fn decode(b: &[u8; HEADER]) -> Self {
        Self {
            flags: u16::from_le_bytes([b[0], b[1]]),
            port: u16::from_le_bytes([b[2], b[3]]),
            address: [b[4], b[5], b[6], b[7]],
            device: u16::from_le_bytes([b[10], b[11]]),
        }
    }

    /// Whether the side that accepts the connection renews its own.
    pub fn first(&self) -> bool {
        self.flags == FIRST
    }
}

/// A frame's bytes: its header (the `counter`-th frame of the sender's
/// connection, from `device`) and `data`, at most [`MAX_DATA`] of it.
fn frame(command: u8, state: u8, count: usize, data: &[u8], counter: u8, device: u16) -> Vec<u8> {
    let data = &data[..data.len().min(MAX_DATA)];
    let count = count.min(usize::from(u16::MAX)) as u16;
    let length = (HEADER + data.len()) as u16;
    let mut f = Vec::with_capacity(HEADER + data.len());
    f.extend_from_slice(&[command, state]);
    f.extend_from_slice(&count.to_le_bytes());
    f.extend_from_slice(&[counter, 0, 0, 1]);
    f.extend_from_slice(&length.to_le_bytes());
    f.extend_from_slice(&device.to_le_bytes());
    f.extend_from_slice(&[1, 0, 0, 0]);
    f.extend_from_slice(data);
    f
}

fn is_read(command: u8) -> bool {
    command & 3 == 2 || command & 0x0F == 0x0C
}

fn is_write(command: u8) -> bool {
    command & 3 == 1
}

/// The frame of an event of this side, the `counter`-th of its
/// connection, from the device `device`; `None` for an event that does
/// not cross ([`Event::Ready`]: Hercules has no not-ready side).
pub fn encode(event: &Event, counter: u8, device: u16) -> Option<Vec<u8>> {
    let f =
        |command, state, count, data: &[u8]| frame(command, state, count, data, counter, device);
    Some(match event {
        Event::Outstanding { command, count } if is_read(*command) => {
            f(*command, READ, count.unwrap_or(0), &[])
        }
        Event::Outstanding { command, .. } if is_write(*command) => f(*command, WRITE, 0, &[]),
        Event::Outstanding { command, .. } => f(*command, CONTROL, 1, &[]),
        Event::Written { command, data } => f(*command, WRITE, data.len().min(MAX_DATA), data),
        Event::Taken { command, count } => f(*command, DONE, *count, &[]),
        // The data of a Write that met a waiting Read ([REC]: X'01').
        Event::Data(data) => f(0x01, DONE, data.len().min(MAX_DATA), data),
        // Sense Command Byte read the other side's Control.
        Event::ControlCleared => f(0x14, DONE, 1, &[]),
        Event::EndOfFile => f(0x81, DONE, 1, &[]),
        Event::Extended(on) => f(if *on { 0xC3 } else { 0x43 }, DONE, 1, &[]),
        Event::Disconnect | Event::Reset => f(0x00, RESET, 0, &[]),
        // Hercules has no not-ready side, and asks nothing (D176 is
        // between two Ferrites).
        Event::Ready | Event::Ask { .. } | Event::Answer { .. } => return None,
    })
}

/// The frame's length from its header: header and data; under
/// [`HEADER`] the frame is not one.
pub fn length(header: &[u8; HEADER]) -> usize {
    usize::from(u16::from_le_bytes([header[8], header[9]]))
}

/// The other side's event of a frame (its header and its data); `None`
/// for a frame that tells this side nothing (a No-op, a sense, Sense ID)
/// or that is not understood.
pub fn decode(header: &[u8; HEADER], data: Vec<u8>) -> Option<Event> {
    let (command, state) = (header[0], header[1]);
    let count = usize::from(u16::from_le_bytes([header[2], header[3]]));
    Some(match state {
        CONTROL => Event::Outstanding {
            command,
            count: None,
        },
        READ => Event::Outstanding {
            command,
            count: Some(count),
        },
        WRITE => Event::Written { command, data },
        // Write End-of-File in extended mode carries no data ([REC]); in
        // compatibility mode X'81' is a Write.
        DONE if is_write(command) && data.is_empty() => Event::EndOfFile,
        DONE if is_write(command) => Event::Data(data),
        DONE if is_read(command) => Event::Taken { command, count },
        // The other side's Sense Command Byte read this side's Control
        // ([REC]: only then does X'14' send a frame).
        DONE if command & 0x0F == 0x04 => Event::ControlCleared,
        // The Modified No-ops: X'C3' extended mode, X'43' compatibility
        // mode ([REC]).
        DONE if command & 7 == 3 && command & 0x40 != 0 => Event::Extended(command & 0x80 != 0),
        RESET => Event::Disconnect,
        _ => return None,
    })
}

#[cfg(test)]
mod tests;
