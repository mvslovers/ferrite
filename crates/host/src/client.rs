//! A small blocking TN3270E client, for tests and tools: it negotiates
//! basic TN3270E (RFC 2355) with a device name and exchanges 3270
//! records.

use std::io::{Read, Write};
use std::net::{Ipv6Addr, SocketAddr, TcpListener, TcpStream};
use std::time::Duration;

use crate::telnet::{self, DO, Event, IAC, Parser, WILL, option, sub};
use crate::tn3270::code;

/// A TN3270E client connection.
pub struct Client {
    stream: TcpStream,
    parser: Parser,
    events: Vec<Event>,
    record: Vec<u8>,
    /// An outbound record read already.
    ahead: Option<Vec<u8>>,
}

/// Whether this host has ::1, for the test `test`, which without it leaves
/// out what it cannot try, and says so also where the output of a test that
/// passes is not shown. With `FERRITE_TEST_IPV6` set, as on a host that is
/// known to have ::1, that is a failure.
pub fn ipv6_loopback(test: &str) -> bool {
    let has = TcpListener::bind((Ipv6Addr::LOCALHOST, 0)).is_ok();
    if !has {
        assert!(
            std::env::var_os("FERRITE_TEST_IPV6").is_none(),
            "{test}: FERRITE_TEST_IPV6 is set, and this host does not have ::1"
        );
        let _ = writeln!(
            std::io::stderr(),
            "SKIPPED in {test}: this host does not have ::1"
        );
    }
    has
}

/// The server's first record for a client it asks: an Erase/Write without
/// data.
const ERASE: [u8; 2] = [0xF5, 0xC3];

/// Its second: Write Structured Field with Read Partition Query.
const QUERY: [u8; 6] = [0xF3, 0x00, 0x05, 0x01, 0xFF, 0x02];

/// The query reply of s3270 started with `-model 3279-2`: its colours and
/// highlighting, reply modes, and no loadable character set.
pub const QUERY_REPLY: &str = "88 000E81808081848586878895A1A6 \
     0017818101000050001801000A02E50002006F090C0780 0008818400078000 \
     001B81858200090C000000000700100002B900250100F103C30136 \
     00268186001000F4F1F1F2F2F3F3F4F4F5F5F6F6F7F7F8F8F9F9FAFAFBFBFCFCFDFDFEFEFFFF \
     000F81870500F0F1F1F2F2F4F4F8F8 00078188000102 000C81950000400040000101 \
     001281A1000000000000000006A7F3F2F7F0 001181A600000B01000050001800500018";

/// [`QUERY_REPLY`] of a client that takes Load PS: six loadable storages,
/// those of 04, 05 and 07 with three planes, as a 3279 of model 3B.
pub const LOADABLE_REPLY: &str = "88 000E81808081848586878895A1A6 \
     0017818101000050001801000A02E50002006F090C0780 0008818400078000 \
     00258185B000091040000000030000000100F1 0280FF0380FF04C0FF05C0FF0680FF07C0FF \
     00268186001000F4F1F1F2F2F3F3F4F4F5F5F6F6F7F7F8F8F9F9FAFAFBFBFCFCFDFDFEFEFFFF \
     000F81870500F0F1F1F2F2F4F4F8F8 00078188000102 000C81950000400040000101 \
     001281A1000000000000000006A7F3F2F7F0 001181A600000B01000050001800500018";

/// The bytes of `text` in hexadecimal, its blanks ignored.
pub fn bytes(text: &str) -> Vec<u8> {
    let digits: Vec<char> = text.chars().filter(|c| !c.is_whitespace()).collect();
    digits
        .chunks(2)
        .map(|d| u8::from_str_radix(&d.iter().collect::<String>(), 16).unwrap())
        .collect()
}

impl Client {
    fn next(&mut self) -> Event {
        loop {
            if !self.events.is_empty() {
                return self.events.remove(0);
            }
            let mut buf = [0u8; 4096];
            let n = self.stream.read(&mut buf).unwrap();
            assert!(n > 0, "the server closed the connection");
            self.events = self.parser.feed(&buf[..n]);
        }
    }

    /// Connects to `addr` and negotiates a session with the device or
    /// group `lu`, as a model 2 that answers the server's query with
    /// [`QUERY_REPLY`]. Panics if the negotiation fails.
    pub fn connect(addr: SocketAddr, lu: &str) -> Self {
        let mut c = Self::connect_as(addr, lu, "IBM-3278-2-E");
        let first = c.record();
        if first == ERASE {
            assert_eq!(c.record(), QUERY);
            c.send(&bytes(QUERY_REPLY));
        } else {
            c.ahead = Some(first);
        }
        c
    }

    /// Takes the server's query, which follows an Erase/Write without data.
    /// Panics at another record.
    pub fn queried(&mut self) {
        assert_eq!(self.record(), ERASE);
        assert_eq!(self.record(), QUERY);
    }

    /// Connects and negotiates with the device type `device_type`, such as
    /// `IBM-DYNAMIC`, and leaves the server's query to the caller.
    pub fn connect_as(addr: SocketAddr, lu: &str, device_type: &str) -> Self {
        let stream = TcpStream::connect(addr).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(10)))
            .unwrap();
        let mut c = Self {
            stream,
            parser: Parser::default(),
            events: Vec::new(),
            record: Vec::new(),
            ahead: None,
        };
        assert_eq!(c.next(), Event::Option(DO, option::TN3270E));
        c.stream
            .write_all(&telnet::option(WILL, option::TN3270E))
            .unwrap();
        assert_eq!(
            c.next(),
            Event::Sub(option::TN3270E, vec![code::SEND, code::DEVICE_TYPE])
        );
        let mut req = vec![code::DEVICE_TYPE, code::REQUEST];
        req.extend_from_slice(device_type.as_bytes());
        req.push(code::CONNECT);
        req.extend_from_slice(lu.as_bytes());
        c.stream.write_all(&sub(option::TN3270E, &req)).unwrap();
        let Event::Sub(option::TN3270E, is) = c.next() else {
            panic!("no DEVICE-TYPE IS");
        };
        assert_eq!(is[..2], [code::DEVICE_TYPE, code::IS]);
        c.stream
            .write_all(&sub(option::TN3270E, &[code::FUNCTIONS, code::REQUEST]))
            .unwrap();
        assert_eq!(
            c.next(),
            Event::Sub(option::TN3270E, vec![code::FUNCTIONS, code::IS])
        );
        c
    }

    /// The next outbound 3270 record (command code and data), without its
    /// TN3270E header.
    pub fn record(&mut self) -> Vec<u8> {
        if let Some(r) = self.ahead.take() {
            return r;
        }
        loop {
            match self.next() {
                Event::Data(d) => self.record.extend(d),
                Event::EndOfRecord => {
                    let r = std::mem::take(&mut self.record);
                    assert_eq!(r[0], code::DATA_3270);
                    return r[5..].to_vec();
                }
                _ => {}
            }
        }
    }

    /// Sends a Telnet IP (Interrupt Process).
    pub fn interrupt(&mut self) {
        self.stream.write_all(&[IAC, telnet::IP]).unwrap();
    }

    /// Sends `bytes` as they are: a part of a record, or none.
    pub fn send_bytes(&mut self, bytes: &[u8]) -> std::io::Result<()> {
        self.stream.write_all(bytes)
    }

    /// Goes without closing the connection in order: the server gets a reset.
    pub fn abort(self) {
        socket2::SockRef::from(&self.stream)
            .set_linger(Some(Duration::ZERO))
            .unwrap();
    }

    /// Sends an inbound 3270 record (AID, cursor address, data).
    pub fn send(&mut self, record: &[u8]) {
        let mut out = vec![0, 0, 0, 0, 0];
        out.extend(telnet::escape(record));
        out.extend_from_slice(&[IAC, telnet::EOR]);
        self.stream.write_all(&out).unwrap();
    }
}
