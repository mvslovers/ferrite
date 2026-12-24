//! The wire of a TCPNJE line (as recorded). One TCP connection per
//! link, used both ways:
//!
//! - The side that connects sends a control record of 33 bytes
//!   ([`Control`]): its kind (`OPEN`), its own node, its IPv4 address, the
//!   other node, the other's address, a reason byte. The other side
//!   answers `ACK` or `NAK`, the OPEN's nodes and addresses swapped (the
//!   answering side's first); a NAK's reason tells why ([`NAMES`],
//!   [`ACTIVE`], [`OPENING`]).
//! - After that, blocks: a header of 8 bytes (two zero bytes, the block's
//!   length, header included, big-endian, four zero bytes), then records,
//!   each behind a header of 4 bytes (two zero bytes, the record's
//!   length), and a record header of length zero at the end
//!   ([`block`], [`records`]).
//!
//! The names are EBCDIC, eight bytes, padded with blanks ([`node`]).

/// The length of a control record.
pub const CONTROL: usize = 33;

/// The length of a block's header.
pub const HEADER: usize = 8;

/// The most bytes a block takes, header included (its length field has
/// 16 bits).
pub const BLOCK_MAX: usize = u16::MAX as usize;

/// A NAK's reason: the OPEN's nodes are not this link's ([REC] 2).
pub const NAMES: u8 = 1;

/// A NAK's reason: the link has its connection already ([REC] 2).
pub const ACTIVE: u8 = 2;

/// A NAK's reason: this side's own OPEN waits for its answer ([REC] 2).
pub const OPENING: u8 = 3;

/// The kind of a control record.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// The connecting side opens the link.
    Open,
    /// The other side takes it.
    Ack,
    /// The other side refuses it.
    Nak,
}

impl Kind {
    fn bytes(self) -> [u8; 8] {
        node(match self {
            Self::Open => "OPEN",
            Self::Ack => "ACK",
            Self::Nak => "NAK",
        })
        .expect("a kind is a name")
    }
}

/// A control record.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Control {
    /// Its kind.
    pub kind: Kind,
    /// The sender's node (RHOST).
    pub rhost: [u8; 8],
    /// The sender's IPv4 address (RIP).
    pub rip: [u8; 4],
    /// The other node (OHOST).
    pub ohost: [u8; 8],
    /// The other's IPv4 address (OIP).
    pub oip: [u8; 4],
    /// The reason (zero but in a NAK).
    pub reason: u8,
}

impl Control {
    /// Its 33 bytes.
    pub fn encode(&self) -> [u8; CONTROL] {
        let mut b = [0u8; CONTROL];
        b[0..8].copy_from_slice(&self.kind.bytes());
        b[8..16].copy_from_slice(&self.rhost);
        b[16..20].copy_from_slice(&self.rip);
        b[20..28].copy_from_slice(&self.ohost);
        b[28..32].copy_from_slice(&self.oip);
        b[32] = self.reason;
        b
    }

    /// The record of these bytes; `None` for an unknown kind.
    pub fn decode(b: &[u8; CONTROL]) -> Option<Self> {
        let kind = [Kind::Open, Kind::Ack, Kind::Nak]
            .into_iter()
            .find(|k| k.bytes() == b[0..8])?;
        let take = |r: std::ops::Range<usize>| -> Vec<u8> { b[r].to_vec() };
        Some(Self {
            kind,
            rhost: take(8..16).try_into().ok()?,
            rip: take(16..20).try_into().ok()?,
            ohost: take(20..28).try_into().ok()?,
            oip: take(28..32).try_into().ok()?,
            reason: b[32],
        })
    }

    /// The answer to this OPEN: its nodes and addresses swapped.
    pub fn answer(&self, kind: Kind, reason: u8) -> Self {
        Self {
            kind,
            rhost: self.ohost,
            rip: self.oip,
            ohost: self.rhost,
            oip: self.rip,
            reason,
        }
    }
}

/// The blocks that carry `records`, one record in each, one after the
/// other (D180): a TCP send or receive is at most 8,192 bytes
/// (SA22-7539-02 12.1) and a job header, data set header or job trailer
/// is the first record of its transmission block (SC23-0070-03 3.1.1);
/// RSCS sends one record in each block on a TCPNJE link of its own.
/// Hercules' TCPNJE puts the records it kept in one block (H164).
pub fn blocks(records: &[Vec<u8>]) -> Vec<u8> {
    records
        .iter()
        .flat_map(|r| block(std::slice::from_ref(r)))
        .collect()
}

/// A block of `records`.
pub fn block(records: &[Vec<u8>]) -> Vec<u8> {
    let length = HEADER + records.iter().map(|r| 4 + r.len()).sum::<usize>() + 4;
    let mut b = Vec::with_capacity(length);
    b.extend_from_slice(&[0, 0]);
    b.extend_from_slice(&(length.min(BLOCK_MAX) as u16).to_be_bytes());
    b.extend_from_slice(&[0; 4]);
    for r in records {
        b.extend_from_slice(&[0, 0]);
        b.extend_from_slice(&(r.len() as u16).to_be_bytes());
        b.extend_from_slice(r);
    }
    b.extend_from_slice(&[0; 4]);
    b
}

/// The length of the block whose header this is, header included.
pub fn length(header: &[u8; HEADER]) -> usize {
    usize::from(u16::from_be_bytes([header[2], header[3]]))
}

/// The records of a block's body (what follows its header): `None` for
/// a record that runs past the body.
pub fn records(body: &[u8]) -> Option<Vec<Vec<u8>>> {
    let mut out = Vec::new();
    let mut i = 0;
    while i + 4 <= body.len() {
        let n = usize::from(u16::from_be_bytes([body[i + 2], body[i + 3]]));
        if n == 0 {
            return Some(out);
        }
        let r = body.get(i + 4..i + 4 + n)?;
        out.push(r.to_vec());
        i += 4 + n;
    }
    // No end marker: the records there are taken.
    Some(out)
}

/// A node name in EBCDIC, eight bytes padded with blanks: one to eight
/// letters, digits and national characters (`@`, `#`, `$`); `None`
/// otherwise.
pub fn node(name: &str) -> Option<[u8; 8]> {
    if name.is_empty() || name.len() > 8 {
        return None;
    }
    let mut b = [0x40u8; 8];
    for (i, c) in name.bytes().enumerate() {
        b[i] = match c.to_ascii_uppercase() {
            c @ b'A'..=b'I' => 0xC1 + (c - b'A'),
            c @ b'J'..=b'R' => 0xD1 + (c - b'J'),
            c @ b'S'..=b'Z' => 0xE2 + (c - b'S'),
            c @ b'0'..=b'9' => 0xF0 + (c - b'0'),
            b'@' => 0x7C,
            b'#' => 0x7B,
            b'$' => 0x5B,
            _ => return None,
        };
    }
    Some(b)
}

/// A node name of the wire as text, for the operator: blanks at the end
/// dropped, what is not a letter, digit or national character shown as
/// `?`.
pub fn name(b: &[u8; 8]) -> String {
    let mut s: String = b
        .iter()
        .map(|&c| match c {
            0xC1..=0xC9 => char::from(b'A' + (c - 0xC1)),
            0xD1..=0xD9 => char::from(b'J' + (c - 0xD1)),
            0xE2..=0xE9 => char::from(b'S' + (c - 0xE2)),
            0xF0..=0xF9 => char::from(b'0' + (c - 0xF0)),
            0x7C => '@',
            0x7B => '#',
            0x5B => '$',
            0x40 => ' ',
            _ => '?',
        })
        .collect();
    s.truncate(s.trim_end().len());
    s
}
