//! TN3270E (RFC 2355): the subnegotiation codes, the header, and the
//! framing of a 3270 record for the session, with or without TN3270E.

use crate::telnet::{self, IAC};

/// TN3270E subnegotiation codes (RFC 2355, section 3).
pub mod code {
    /// ASSOCIATE.
    pub const ASSOCIATE: u8 = 0;
    /// CONNECT.
    pub const CONNECT: u8 = 1;
    /// DEVICE-TYPE.
    pub const DEVICE_TYPE: u8 = 2;
    /// FUNCTIONS.
    pub const FUNCTIONS: u8 = 3;
    /// IS.
    pub const IS: u8 = 4;
    /// REASON.
    pub const REASON: u8 = 5;
    /// REJECT.
    pub const REJECT: u8 = 6;
    /// REQUEST.
    pub const REQUEST: u8 = 7;
    /// SEND.
    pub const SEND: u8 = 8;
    /// The data type of a 3270 data stream record.
    pub const DATA_3270: u8 = 0;
}

/// The size of the TN3270E header.
pub const HEADER: usize = 5;

/// An outbound 3270 record as sent: the TN3270E header if `extended`,
/// the data with IACs doubled, end of record.
pub fn frame(extended: bool, record: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(record.len() + HEADER + 2);
    if extended {
        out.extend_from_slice(&[code::DATA_3270, 0, 0, 0, 0]);
    }
    out.extend(telnet::escape(record));
    out.extend_from_slice(&[IAC, telnet::EOR]);
    out
}
