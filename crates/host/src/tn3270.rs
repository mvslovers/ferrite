//! TN3270E (RFC 2355) and TN3270 (RFC 1576), the server side: the
//! negotiation of a session on a blocking stream, and the 3270 records
//! of the session.
//!
//! TN3270E is offered first. A client that refuses it gets TN3270: the
//! terminal type (RFC 1091), end of record (RFC 885) and binary
//! transmission (RFC 856). In TN3270E only basic TN3270E is agreed: no
//! functions, so every record has a header of zeros for 3270 data. The
//! device name the client asks for comes from `CONNECT` in TN3270E, or
//! after an `@` in the terminal type in TN3270 (`IBM-3278-2@0C0`).

use std::collections::VecDeque;
use std::io::{self, Read, Write};

use ferrite_devices::ds3270::{MAX_POSITIONS, aid};

use crate::telnet::{self, DO, DONT, Event, Parser, WILL, WONT, option};

pub use ferrite_tn3270::tn3270e::{HEADER, code, frame};

/// What the client asked for: its terminal type and, if given, a device
/// or group name.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Request {
    /// The terminal type, upper case, such as `IBM-3278-2-E`.
    pub terminal_type: String,
    /// The device or group name.
    pub name: Option<String>,
}

impl Request {
    /// Whether the terminal type is a 3270's (`IBM-327x...`, or
    /// `IBM-DYNAMIC`): any other is a line-mode client's (D163).
    pub fn is_3270(&self) -> bool {
        let t = self.terminal_type.as_str();
        t.starts_with("IBM-327") || t.starts_with("IBM-DYNAMIC")
    }

    /// Whether the terminal type is `IBM-DYNAMIC`: a client whose size
    /// its query reply gives (RFC 2355; D167 Q2).
    pub fn dynamic(&self) -> bool {
        self.terminal_type == "IBM-DYNAMIC"
    }

    /// Whether the server asks the client for its query reply: a 3278, a
    /// 3279 or `IBM-DYNAMIC`, and any other terminal type that ends in
    /// `-E`, the mark of the extended data stream (RFC 2355). Of a 3278 or
    /// a 3279 the mark says nothing: clients that have the extended data
    /// stream leave it out (D253).
    pub fn asked(&self) -> bool {
        self.dynamic() || self.display().is_some() || self.terminal_type.ends_with("-E")
    }

    /// The terminal type of a 3278 or a 3279 from its model on.
    fn display(&self) -> Option<&str> {
        ["IBM-3278-", "IBM-3279-"]
            .iter()
            .find_map(|p| self.terminal_type.strip_prefix(p))
    }

    /// The 3278 model of the terminal type: 2 to 5; 2 if not known.
    pub fn model(&self) -> u8 {
        self.display()
            .and_then(|m| m.chars().next())
            .and_then(|c| c.to_digit(10))
            .filter(|m| (2..=5).contains(m))
            .map_or(2, |m| m as u8)
    }
}

/// A negotiated session.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Negotiated {
    /// TN3270E (with record headers) rather than TN3270.
    pub extended: bool,
    /// What the client asked for.
    pub request: Request,
    /// The device assigned and its name, if any.
    pub device: Option<(u16, String)>,
    /// A line-mode client (D163): its terminal type is no 3270's, and no
    /// display was assigned; the 3270 options were not negotiated.
    pub line: bool,
}

/// A client connection.
#[derive(Debug)]
pub struct Connection<S> {
    stream: S,
    parser: Parser,
    events: VecDeque<Event>,
    record: Vec<u8>,
    extended: bool,
    /// The first bytes of the records as they come, while someone wants
    /// them ([`Connection::listen`]).
    heard: Option<Vec<Vec<u8>>>,
    /// The record began before [`Connection::heard`].
    begun: bool,
}

/// The longest record taken from a client, as it comes (in TN3270E with its
/// header). RFC 1576 and RFC 2355 name no limit. It is 16 bytes for each
/// position of the largest display, where a client sends 11 at most: in
/// character mode an SA order of 3 bytes for each of the three attribute
/// types that changes (GA23-0061-2 pp. 1-34, 1-41), Graphic Escape and the
/// character.
pub const MAX_RECORD: usize = 16 * MAX_POSITIONS as usize;

/// How many records [`Connection::listen`] keeps, and bytes of each.
const HEARD: (usize, usize) = (4, 8);

fn invalid(what: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, what.to_string())
}

impl<S: Read + Write> Connection<S> {
    /// A connection on `stream`.
    pub fn new(stream: S) -> Self {
        Self {
            stream,
            parser: Parser::default(),
            events: VecDeque::new(),
            record: Vec::new(),
            extended: false,
            heard: None,
            begun: false,
        }
    }

    /// Keeps the first 8 bytes of the next 4 records from now on, each as
    /// the client sent it: in TN3270E with its header, and those that are
    /// skipped too.
    pub fn listen(&mut self) {
        self.heard = Some(Vec::new());
    }

    /// The records since [`Connection::listen`], which ends with it, and
    /// the bytes of a record whose end has not come yet. That record is
    /// dropped when it ends, as those before it were, unless it is a query
    /// reply: its key was pressed before the client had what comes next.
    pub fn heard(&mut self) -> (Vec<Vec<u8>>, usize) {
        self.begun = !self.record.is_empty();
        (self.heard.take().unwrap_or_default(), self.record.len())
    }

    /// The stream.
    pub fn stream(&mut self) -> &mut S {
        &mut self.stream
    }

    /// Whether something received is not yet taken.
    pub fn waits(&self) -> bool {
        !self.events.is_empty()
    }

    /// The stream, the Telnet receiver and the events received and not
    /// yet taken: a line-mode client goes on from where the negotiation
    /// stopped (D163).
    pub fn into_parts(self) -> (S, Parser, VecDeque<Event>) {
        (self.stream, self.parser, self.events)
    }

    fn send(&mut self, bytes: &[u8]) -> io::Result<()> {
        self.stream.write_all(bytes)?;
        self.stream.flush()
    }

    /// The next event; `None` at the end of the stream.
    fn next(&mut self) -> io::Result<Option<Event>> {
        loop {
            if let Some(e) = self.events.pop_front() {
                return Ok(Some(e));
            }
            let mut buf = [0u8; 4096];
            let n = self.stream.read(&mut buf)?;
            if n == 0 {
                return Ok(None);
            }
            self.events.extend(self.parser.feed(&buf[..n]));
        }
    }

    /// The next option or subnegotiation; data and other commands are
    /// skipped.
    fn negotiation(&mut self) -> io::Result<Event> {
        loop {
            let e = self
                .next()?
                .ok_or_else(|| invalid("closed while negotiating"))?;
            if matches!(e, Event::Option(..) | Event::Sub(..)) {
                return Ok(e);
            }
        }
    }

    /// Negotiates the session. `assign` gets the client's request and
    /// returns the device for it, with its name, or `None`.
    pub fn negotiate(
        &mut self,
        mut assign: impl FnMut(&Request) -> Option<(u16, String)>,
    ) -> io::Result<Negotiated> {
        self.send(&telnet::option(DO, option::TN3270E))?;
        loop {
            match self.negotiation()? {
                Event::Option(WILL, option::TN3270E) => return self.extended(&mut assign),
                Event::Option(WONT, option::TN3270E) => return self.plain(&mut assign),
                Event::Option(verb, opt) => self.refuse(verb, opt)?,
                _ => {}
            }
        }
    }

    /// Refuses an option the client offers or asks for.
    fn refuse(&mut self, verb: u8, opt: u8) -> io::Result<()> {
        match verb {
            WILL => self.send(&telnet::option(DONT, opt)),
            DO => self.send(&telnet::option(WONT, opt)),
            _ => Ok(()),
        }
    }

    fn extended(
        &mut self,
        assign: &mut impl FnMut(&Request) -> Option<(u16, String)>,
    ) -> io::Result<Negotiated> {
        self.send(&telnet::sub(
            option::TN3270E,
            &[code::SEND, code::DEVICE_TYPE],
        ))?;
        let mut negotiated = None;
        loop {
            let Event::Sub(option::TN3270E, p) = self.negotiation()? else {
                continue;
            };
            match (p.first(), p.get(1)) {
                (Some(&code::DEVICE_TYPE), Some(&code::REQUEST)) => {
                    let rest = &p[2..];
                    let end = rest
                        .iter()
                        .position(|&b| b <= code::CONNECT)
                        .unwrap_or(rest.len());
                    let terminal_type = String::from_utf8_lossy(&rest[..end]).to_uppercase();
                    let name = match rest.get(end) {
                        Some(&code::CONNECT) => {
                            Some(String::from_utf8_lossy(&rest[end + 1..]).to_uppercase())
                        }
                        _ => None,
                    };
                    let request = Request {
                        terminal_type,
                        name,
                    };
                    let device = assign(&request);
                    // Without a device the session still starts, for the
                    // notice screen.
                    let shown = device.as_ref().map_or("NONE", |(_, n)| n.as_str());
                    let mut is = vec![code::DEVICE_TYPE, code::IS];
                    is.extend_from_slice(request.terminal_type.as_bytes());
                    is.push(code::CONNECT);
                    is.extend_from_slice(shown.as_bytes());
                    self.send(&telnet::sub(option::TN3270E, &is))?;
                    negotiated = Some(Negotiated {
                        extended: true,
                        request,
                        device,
                        line: false,
                    });
                }
                // Basic TN3270E: no functions.
                (Some(&code::FUNCTIONS), Some(&code::REQUEST)) if negotiated.is_some() => {
                    if p.len() == 2 {
                        self.send(&telnet::sub(option::TN3270E, &[code::FUNCTIONS, code::IS]))?;
                        break;
                    }
                    self.send(&telnet::sub(
                        option::TN3270E,
                        &[code::FUNCTIONS, code::REQUEST],
                    ))?;
                }
                (Some(&code::FUNCTIONS), Some(&code::IS)) if negotiated.is_some() => break,
                _ => {}
            }
        }
        self.extended = true;
        Ok(negotiated.unwrap())
    }

    fn plain(
        &mut self,
        assign: &mut impl FnMut(&Request) -> Option<(u16, String)>,
    ) -> io::Result<Negotiated> {
        self.send(&telnet::option(DO, option::TERMINAL_TYPE))?;
        loop {
            match self.negotiation()? {
                Event::Option(WILL, option::TERMINAL_TYPE) => break,
                Event::Option(WONT, option::TERMINAL_TYPE) => {
                    return Err(invalid("the client has no terminal type"));
                }
                _ => {}
            }
        }
        // SEND is 1, IS is 0 (RFC 1091).
        self.send(&telnet::sub(option::TERMINAL_TYPE, &[1]))?;
        let reply = loop {
            if let Event::Sub(option::TERMINAL_TYPE, p) = self.negotiation()?
                && p.first() == Some(&0)
            {
                break String::from_utf8_lossy(&p[1..]).to_uppercase();
            }
        };
        let (terminal_type, name) = match reply.split_once('@') {
            Some((t, n)) => (t.to_string(), Some(n.to_string())),
            None => (reply, None),
        };
        let request = Request {
            terminal_type,
            name,
        };
        // A terminal type that is no 3270's: a line-mode client, for a
        // 3215 or a 1052 (D163); the 3270's options are not offered.
        if !request.is_3270() {
            return Ok(Negotiated {
                extended: false,
                request,
                device: None,
                line: true,
            });
        }
        let mut out = Vec::new();
        for (verb, opt) in [
            (DO, option::EOR),
            (WILL, option::EOR),
            (DO, option::BINARY),
            (WILL, option::BINARY),
        ] {
            out.extend_from_slice(&telnet::option(verb, opt));
        }
        self.send(&out)?;
        // The four answers, in any order.
        let mut answers = 0;
        while answers < 4 {
            match self.negotiation()? {
                Event::Option(WILL | DO, option::EOR | option::BINARY) => answers += 1,
                Event::Option(WONT | DONT, option::EOR | option::BINARY) => {
                    return Err(invalid("the client refuses binary or end of record"));
                }
                _ => {}
            }
        }
        let device = assign(&request);
        Ok(Negotiated {
            extended: false,
            request,
            device,
            line: false,
        })
    }

    /// The next inbound 3270 record of the session; `None` when the client
    /// has closed the connection. In TN3270E, records other than 3270 data
    /// are skipped, and so is a Telnet IP.
    pub fn read_record(&mut self) -> io::Result<Option<Vec<u8>>> {
        loop {
            match self.read_inbound()? {
                None => return Ok(None),
                Some(Inbound::Record(r)) => return Ok(Some(r)),
                Some(Inbound::Interrupt) => {}
            }
        }
    }

    /// The next inbound 3270 record, or a Telnet IP or BREAK (x3270 and
    /// c3270 send IP by their action Interrupt); `None` when the client has
    /// closed the connection. A record longer than [`MAX_RECORD`] is an
    /// error, which ends the session: no display needs one, and a client that
    /// never ends its record would take all of the host's storage.
    pub fn read_inbound(&mut self) -> io::Result<Option<Inbound>> {
        loop {
            match self.next()? {
                None => return Ok(None),
                Some(Event::Data(d)) => {
                    if self.record.len() + d.len() > MAX_RECORD {
                        return Err(invalid(&format!(
                            "a record of more than {MAX_RECORD} bytes"
                        )));
                    }
                    self.record.extend(d);
                }
                Some(Event::EndOfRecord) => {
                    let record = std::mem::take(&mut self.record);
                    if let Some(heard) = &mut self.heard
                        && heard.len() < HEARD.0
                    {
                        heard.push(record.iter().take(HEARD.1).copied().collect());
                    }
                    let begun = std::mem::take(&mut self.begun);
                    let record = if !self.extended {
                        record
                    } else if record.len() >= HEADER && record[0] == code::DATA_3270 {
                        record[HEADER..].to_vec()
                    } else {
                        continue;
                    };
                    if !begun || is_reply(&record) {
                        return Ok(Some(Inbound::Record(record)));
                    }
                }
                Some(Event::Command(telnet::IP | telnet::BREAK)) => {
                    return Ok(Some(Inbound::Interrupt));
                }
                Some(Event::Option(verb, opt)) => self.refuse(verb, opt)?,
                Some(_) => {}
            }
        }
    }
}

/// Whether the client's record is a query reply. After the server's query
/// it is no operator's: it comes too late, and the control unit answers a
/// program's query itself, so no display sees it (D253).
pub(crate) fn is_reply(record: &[u8]) -> bool {
    record.first() == Some(&aid::STRUCTURED_FIELD)
}

/// What a client sent in a session.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Inbound {
    /// A 3270 record: the AID, the cursor, the data.
    Record(Vec<u8>),
    /// A Telnet IP or BREAK: a signal of the connection, which the display
    /// does not see.
    Interrupt,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::telnet::{IAC, sub};
    use std::io::Cursor;

    /// A stream that reads scripted client bytes and records what the
    /// server writes.
    struct Script {
        input: Cursor<Vec<u8>>,
        output: Vec<u8>,
    }

    impl Read for Script {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            self.input.read(buf)
        }
    }

    impl Write for Script {
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            self.output.extend_from_slice(buf);
            Ok(buf.len())
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    fn script(input: Vec<u8>) -> Connection<Script> {
        Connection::new(Script {
            input: Cursor::new(input),
            output: Vec::new(),
        })
    }

    #[test]
    fn negotiates_tn3270e_with_connect() {
        let mut client = telnet::option(WILL, option::TN3270E).to_vec();
        let mut req = vec![code::DEVICE_TYPE, code::REQUEST];
        req.extend_from_slice(b"IBM-3278-4-E");
        req.push(code::CONNECT);
        req.extend_from_slice(b"0c0");
        client.extend(sub(option::TN3270E, &req));
        client.extend(sub(
            option::TN3270E,
            &[code::FUNCTIONS, code::REQUEST, 2, 4],
        ));
        client.extend(sub(option::TN3270E, &[code::FUNCTIONS, code::IS]));
        // An inbound record: header, ENTER, cursor; a record of another
        // data type is skipped.
        client.extend_from_slice(&[2, 0, 0, 0, 0, IAC, telnet::EOR]);
        client.extend_from_slice(&[0, 0, 0, 0, 0, 0x7D, 0x40, 0x40, IAC, telnet::EOR]);
        let mut c = script(client);
        let n = c
            .negotiate(|r| {
                assert_eq!(r.name.as_deref(), Some("0C0"));
                Some((0x0C0, "0C0".into()))
            })
            .unwrap();
        assert!(n.extended);
        assert_eq!(n.request.model(), 4);
        assert_eq!(n.device, Some((0x0C0, "0C0".into())));
        assert_eq!(c.read_record().unwrap(), Some(vec![0x7D, 0x40, 0x40]));
        assert_eq!(c.read_record().unwrap(), None);
        // What the server said: DO TN3270E, SEND DEVICE-TYPE, IS with the
        // name, FUNCTIONS REQUEST (none).
        let mut expected = telnet::option(DO, option::TN3270E).to_vec();
        expected.extend(sub(option::TN3270E, &[code::SEND, code::DEVICE_TYPE]));
        let mut is = vec![code::DEVICE_TYPE, code::IS];
        is.extend_from_slice(b"IBM-3278-4-E");
        is.push(code::CONNECT);
        is.extend_from_slice(b"0C0");
        expected.extend(sub(option::TN3270E, &is));
        expected.extend(sub(option::TN3270E, &[code::FUNCTIONS, code::REQUEST]));
        assert_eq!(c.stream().output, expected);
    }

    /// A record of which a part came before [`Connection::heard`] is
    /// dropped, the next one is not; a query reply is not either.
    #[test]
    fn a_record_begun_before_is_dropped() {
        let key = [0x7D, 0x40, 0x40];
        for (extended, begun, kept) in [
            (false, &[0x6D][..], false),
            (false, &[0x88, 0x00, 0x04], true),
            (true, &[0, 0, 0, 0, 0, 0x6D], false),
            (true, &[0, 0, 0, 0, 0, 0x88], true),
            (true, &[2, 0, 0, 0, 0], false),
            (true, &[0, 0], false),
        ] {
            let mut c = script(begun.to_vec());
            c.extended = extended;
            c.listen();
            assert_eq!(c.read_inbound().unwrap(), None);
            assert_eq!(c.heard(), (vec![], begun.len()));
            let mut rest = vec![0x81, 0x80, IAC, telnet::EOR];
            let header: &[u8] = if extended { &[0; HEADER] } else { &[] };
            rest.extend([header, &key, &[IAC, telnet::EOR]].concat());
            c.stream().input = Cursor::new(rest);
            if kept {
                let mut whole = begun[header.len()..].to_vec();
                whole.extend([0x81, 0x80]);
                assert_eq!(c.read_record().unwrap(), Some(whole));
            }
            assert_eq!(c.read_record().unwrap(), Some(key.to_vec()), "{begun:X?}");
            assert_eq!(c.read_record().unwrap(), None);
        }
    }

    /// The longest record is taken, whole and in pieces; a longer one, with
    /// an end or without, is an error once it is too long.
    #[test]
    fn a_record_has_a_longest_length() {
        for extended in [false, true] {
            let header: &[u8] = if extended { &[0; HEADER] } else { &[] };
            let data = vec![0x40; MAX_RECORD - header.len()];
            let mut c = script([header, &data, &[IAC, telnet::EOR]].concat());
            c.extended = extended;
            assert_eq!(c.read_record().unwrap().map(|r| r.len()), Some(data.len()));
            assert_eq!(c.read_record().unwrap(), None);
            for end in [&[IAC, telnet::EOR][..], &[0x40; 100_000]] {
                let mut c = script([header, &data, &[0x40], end].concat());
                c.extended = extended;
                let e = c.read_record().unwrap_err();
                assert_eq!(e.kind(), io::ErrorKind::InvalidData);
                assert!(c.record.len() <= MAX_RECORD);
            }
        }
    }

    /// The terminal types whose client is asked for its query reply (D253).
    #[test]
    fn the_clients_that_are_asked() {
        for (terminal_type, asked) in [
            ("IBM-3278-2", true),
            ("IBM-3278-4", true),
            ("IBM-3279-4", true),
            ("IBM-3278-2-E", true),
            ("IBM-3279-5-E", true),
            ("IBM-DYNAMIC", true),
            ("IBM-3277-2-E", true),
            ("IBM-3277-2", false),
            ("IBM-3287-1", false),
            ("IBM-3278", false),
            ("XTERM", false),
        ] {
            let r = Request {
                terminal_type: terminal_type.into(),
                name: None,
            };
            assert_eq!(r.asked(), asked, "{terminal_type}");
        }
    }

    /// The terminal types and what the server takes from them (D167 Q2).
    #[test]
    fn models_and_dynamic_terminal_types() {
        for (terminal_type, model, dynamic) in [
            ("IBM-3278-2", 2, false),
            ("IBM-3279-3-E", 3, false),
            ("IBM-3278-4-E", 4, false),
            ("IBM-3279-5", 5, false),
            ("IBM-3278-6", 2, false),
            ("IBM-DYNAMIC", 2, true),
        ] {
            let r = Request {
                terminal_type: terminal_type.into(),
                name: None,
            };
            assert_eq!(
                (r.model(), r.dynamic(), r.is_3270()),
                (model, dynamic, true)
            );
        }
    }

    /// The client's side of a session over the loopback, by
    /// `ferrite_tn3270::client`.
    struct ClientSide {
        stream: std::net::TcpStream,
        parser: Parser,
        events: VecDeque<Event>,
        agreed: ferrite_tn3270::client::Agreed,
        records: ferrite_tn3270::client::Records,
    }

    impl ClientSide {
        fn next(
            stream: &mut std::net::TcpStream,
            parser: &mut Parser,
            events: &mut VecDeque<Event>,
        ) -> Event {
            loop {
                if let Some(e) = events.pop_front() {
                    return e;
                }
                let mut buf = [0u8; 4096];
                let n = stream.read(&mut buf).unwrap();
                assert!(n > 0, "the server closed the connection");
                events.extend(parser.feed(&buf[..n]));
            }
        }

        /// Connects as `terminal` and negotiates; panics on a refusal.
        fn connect(addr: std::net::SocketAddr, terminal: ferrite_tn3270::client::Terminal) -> Self {
            use ferrite_tn3270::client::{Negotiation, Records, Step};
            let mut stream = std::net::TcpStream::connect(addr).unwrap();
            stream
                .set_read_timeout(Some(std::time::Duration::from_secs(10)))
                .unwrap();
            let (mut parser, mut events) = (Parser::default(), VecDeque::new());
            let mut negotiation = Negotiation::new(terminal);
            let agreed = loop {
                let e = Self::next(&mut stream, &mut parser, &mut events);
                let step = negotiation.event(&e);
                stream.write_all(&negotiation.take_output()).unwrap();
                match step {
                    Step::Going => {}
                    Step::Agreed(a) => break a,
                    Step::Refused(r) => panic!("refused: {r:?}"),
                }
            };
            let records = Records::new(&agreed);
            Self {
                stream,
                parser,
                events,
                agreed,
                records,
            }
        }

        fn record(&mut self) -> Vec<u8> {
            loop {
                let e = Self::next(&mut self.stream, &mut self.parser, &mut self.events);
                if let Some(r) = self.records.event(&e) {
                    return r;
                }
            }
        }

        fn send(&mut self, record: &[u8]) {
            self.stream.write_all(&self.records.frame(record)).unwrap();
        }
    }

    fn terminal(extended: bool, name: Option<&str>) -> ferrite_tn3270::client::Terminal {
        ferrite_tn3270::client::Terminal {
            terminal_type: "IBM-3278-2".into(),
            name: name.map(Into::into),
            extended,
        }
    }

    /// The client's side of the negotiation (`ferrite_tn3270::client`)
    /// against this server, over the loopback: TN3270E with a device and
    /// without one, and TN3270 with the device after an `@`; then a
    /// record each way.
    #[test]
    fn the_client_negotiates_with_the_server() {
        use std::net::TcpListener;
        use std::time::Duration;

        for (extended, name, device) in [
            (true, Some("0c0"), Some((0x0C0, "0C0"))),
            (true, None, None),
            (false, Some("tso"), Some((0x0C1, "0C1"))),
        ] {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let addr = listener.local_addr().unwrap();
            let server = std::thread::spawn(move || {
                let (stream, _) = listener.accept().unwrap();
                stream
                    .set_read_timeout(Some(Duration::from_secs(10)))
                    .unwrap();
                let mut c = Connection::new(stream);
                let n = c
                    .negotiate(|_| device.map(|(d, s)| (d, s.to_string())))
                    .unwrap();
                c.stream()
                    .write_all(&frame(n.extended, &[0xF5, 0xC3]))
                    .unwrap();
                let inbound = c.read_record().unwrap();
                (n, inbound)
            });
            let mut client = ClientSide::connect(addr, terminal(extended, name));
            assert_eq!(client.record(), [0xF5, 0xC3]);
            client.send(&[0x7D, 0x40, 0x40]);
            let (n, inbound) = server.join().unwrap();
            let agreed = &client.agreed;
            assert_eq!(inbound, Some(vec![0x7D, 0x40, 0x40]));
            assert_eq!((n.extended, agreed.extended), (extended, extended));
            assert_eq!(n.request.name, name.map(str::to_uppercase));
            assert_eq!(n.request.terminal_type, agreed.terminal_type);
            let shown = if extended {
                device.map(|(_, s)| s)
            } else {
                None
            };
            assert_eq!(agreed.device.as_deref(), shown);
        }
    }

    /// A client of the CPC's server for whom no device is free: TN3270E
    /// agreed with `CONNECT NONE`, TN3270 as usual, and then the notice
    /// screen.
    #[test]
    fn the_client_without_a_device_reads_the_notice() {
        use crate::server::{Event as ServerEvent, Registry, serve};
        use std::sync::{Arc, Mutex, mpsc::channel};

        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let mut registry = Registry::default();
        registry.add(0x010, Some("console"), None);
        let (events, _received) = channel::<ServerEvent>();
        serve(listener, Arc::new(Mutex::new(registry)), events);
        for (extended, name, text) in [
            (true, None, "FERRITE: NO FREE DEVICE"),
            (true, Some("tso"), "FERRITE: NO FREE DEVICE NAMED TSO"),
            (false, None, "FERRITE: NO FREE DEVICE"),
        ] {
            let mut client = ClientSide::connect(addr, terminal(extended, name));
            assert_eq!(client.agreed.extended, extended);
            assert_eq!(client.agreed.device, None);
            let mut notice = vec![0xF5, 0xC3, 0x11, 0xC1, 0x50];
            notice.extend(ferrite_media::ebcdic::encode(text));
            assert_eq!(client.record(), notice);
        }
    }

    /// A TN3270 client, whose type has no `-E`, is asked for its query reply
    /// as a TN3270E client is (D253).
    #[test]
    fn a_tn3270_client_is_asked_its_attributes() {
        use crate::client::{QUERY_REPLY, bytes};
        use crate::server::{Event as ServerEvent, Registry, serve};
        use std::sync::{Arc, Mutex, mpsc::channel};

        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let mut registry = Registry::default();
        registry.add(0x0C0, None, None);
        let (events, received) = channel::<ServerEvent>();
        serve(listener, Arc::new(Mutex::new(registry)), events);
        let mut client = ClientSide::connect(addr, terminal(false, Some("0C0")));
        assert_eq!(client.agreed.terminal_type, "IBM-3278-2");
        assert_eq!(client.record(), [0xF5, 0xC3]);
        assert_eq!(client.record(), [0xF3, 0x00, 0x05, 0x01, 0xFF, 0x02]);
        client.send(&bytes(QUERY_REPLY));
        let wait = std::time::Duration::from_secs(10);
        match received.recv_timeout(wait).unwrap() {
            ServerEvent::Connected {
                device, attributes, ..
            } => {
                assert_eq!(device, 0x0C0);
                assert!(attributes.unwrap().color);
            }
            e => panic!("{e:?}"),
        }
    }

    #[test]
    fn falls_back_to_tn3270() {
        let mut client = telnet::option(WONT, option::TN3270E).to_vec();
        client.extend_from_slice(&telnet::option(WILL, option::TERMINAL_TYPE));
        let mut is = vec![0];
        is.extend_from_slice(b"IBM-3278-2@TSO");
        client.extend(sub(option::TERMINAL_TYPE, &is));
        for (v, o) in [
            (WILL, option::EOR),
            (DO, option::EOR),
            (WILL, option::BINARY),
            (DO, option::BINARY),
        ] {
            client.extend_from_slice(&telnet::option(v, o));
        }
        client.extend_from_slice(&[0x6C, IAC, telnet::EOR]);
        let mut c = script(client);
        let n = c.negotiate(|_| None).unwrap();
        assert!(!n.extended);
        assert_eq!(n.request.terminal_type, "IBM-3278-2");
        assert_eq!(n.request.name.as_deref(), Some("TSO"));
        assert_eq!(n.device, None);
        assert_eq!(c.read_record().unwrap(), Some(vec![0x6C]));
        assert_eq!(
            frame(true, &[0xF5, 0xFF]),
            [0, 0, 0, 0, 0, 0xF5, 0xFF, 0xFF, IAC, telnet::EOR]
        );
    }
}
