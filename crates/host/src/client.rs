//! A small blocking TN3270E client, for tests and tools: it negotiates
//! basic TN3270E (RFC 2355) with a device name and exchanges 3270
//! records.

use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::time::Duration;

use crate::telnet::{self, DO, Event, IAC, Parser, WILL, option, sub};
use crate::tn3270::code;

/// A TN3270E client connection.
pub struct Client {
    stream: TcpStream,
    parser: Parser,
    events: Vec<Event>,
    record: Vec<u8>,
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
    /// group `lu`, as a 3278 model 2. Panics if the negotiation fails.
    pub fn connect(addr: SocketAddr, lu: &str) -> Self {
        Self::connect_as(addr, lu, "IBM-3278-2-E")
    }

    /// [`Self::connect`] with the device type `device_type`, such as
    /// `IBM-DYNAMIC`.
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

    /// Sends an inbound 3270 record (AID, cursor address, data).
    pub fn send(&mut self, record: &[u8]) {
        let mut out = vec![0, 0, 0, 0, 0];
        out.extend(telnet::escape(record));
        out.extend_from_slice(&[IAC, telnet::EOR]);
        self.stream.write_all(&out).unwrap();
    }
}
