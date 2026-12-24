//! The client's side of a TN3270 session, without I/O (D128 step 5):
//! the negotiation of TN3270E (RFC 2355) or of TN3270 (RFC 1576), Telnet
//! events in and the bytes to send out, and then the 3270 records of the
//! session.
//!
//! TN3270E is basic TN3270E, as the CPC's server has it: the client asks
//! for no functions and agrees to none, so every record has a header of
//! zeros for 3270 data. Where the server refuses TN3270E, or the client
//! does not offer it, the session is TN3270: the terminal type (RFC 1091),
//! end of record (RFC 885) and binary transmission (RFC 856), each way.
//! Every other option is refused.

use crate::telnet::{self, DO, DONT, Event, WILL, WONT, option};
use crate::tn3270e::{self, HEADER, code};

/// The terminal the client is: what it asks the server for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Terminal {
    /// The terminal type, such as `IBM-3278-2` or `IBM-DYNAMIC`. In
    /// TN3270E the client asks for it with `-E` appended, the extended
    /// data stream's mark (RFC 2355, section 7), unless it ends so or is
    /// `IBM-DYNAMIC`.
    pub terminal_type: String,
    /// The device or group the client asks for: `CONNECT` in TN3270E, and
    /// after an `@` in the terminal type in TN3270, as the CPC's server
    /// reads it.
    pub name: Option<String>,
    /// Whether the client offers TN3270E.
    pub extended: bool,
}

impl Terminal {
    /// The terminal type as the client sends it in TN3270E.
    fn extended_type(&self) -> String {
        let t = self.terminal_type.to_uppercase();
        if t.ends_with("-E") || t == "IBM-DYNAMIC" {
            t
        } else {
            t + "-E"
        }
    }

    /// The terminal type as the client sends it in TN3270.
    fn plain_type(&self) -> String {
        let t = self.terminal_type.to_uppercase();
        match &self.name {
            Some(name) => format!("{t}@{}", name.to_uppercase()),
            None => t,
        }
    }
}

/// The session the server agreed to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Agreed {
    /// TN3270E, with a header on each record, rather than TN3270.
    pub extended: bool,
    /// The terminal type: the server's `DEVICE-TYPE IS` in TN3270E, the
    /// one the client sent in TN3270.
    pub terminal_type: String,
    /// The device the server connected the session to, by `DEVICE-TYPE
    /// IS`'s `CONNECT` in TN3270E; `None` in TN3270, which does not say,
    /// and where the server named none (the CPC's server says `NONE` and
    /// shows its notice screen).
    pub device: Option<String>,
}

/// Why the negotiation failed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Refusal {
    /// `DEVICE-TYPE REJECT` with its reason code (RFC 2355, section 7.1:
    /// 0 CONN-PARTNER to 7 UNSUPPORTED-REQ); `None` without one.
    Rejected(Option<u8>),
    /// The server asked for TN3270E functions twice after the client had
    /// answered that it takes none.
    Functions,
    /// The server refused end of record or binary transmission, without
    /// which there is no TN3270.
    Options,
}

/// Where the negotiation stands after an event.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Step {
    /// Not agreed yet: more events are needed.
    Going,
    /// Agreed: the events after this one are the session's.
    Agreed(Agreed),
    /// Failed.
    Refused(Refusal),
}

/// The state of TN3270E's subnegotiation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Extended {
    /// Not agreed (or not offered).
    No,
    /// WILL TN3270E sent, and DEVICE-TYPE REQUEST once asked.
    Offered,
    /// DEVICE-TYPE IS received and FUNCTIONS REQUEST sent; `true` once
    /// the client has answered a FUNCTIONS REQUEST of the server's.
    Functions(bool),
}

/// The client's negotiation.
#[derive(Clone, Debug)]
pub struct Negotiation {
    terminal: Terminal,
    extended: Extended,
    /// The device type and the device the server said it is.
    device_type: Option<(String, Option<String>)>,
    /// End of record and binary: the client's (WILL), the server's (DO
    /// from the client).
    eor: [bool; 2],
    binary: [bool; 2],
    output: Vec<u8>,
}

impl Negotiation {
    /// A negotiation for `terminal`, before anything was received: the
    /// server speaks first.
    pub fn new(terminal: Terminal) -> Self {
        Self {
            terminal,
            extended: Extended::No,
            device_type: None,
            eor: [false; 2],
            binary: [false; 2],
            output: Vec::new(),
        }
    }

    /// The bytes to send, as far as the events so far made them.
    pub fn take_output(&mut self) -> Vec<u8> {
        std::mem::take(&mut self.output)
    }

    fn send_option(&mut self, verb: u8, opt: u8) {
        self.output.extend_from_slice(&telnet::option(verb, opt));
    }

    fn send_tn3270e(&mut self, parameters: &[u8]) {
        self.output.extend(telnet::sub(option::TN3270E, parameters));
    }

    /// Takes the next event of the server's; returns where the
    /// negotiation stands. Data and commands before the agreement are
    /// ignored.
    pub fn event(&mut self, event: &Event) -> Step {
        match event {
            Event::Option(verb, opt) => self.option(*verb, *opt),
            Event::Sub(option::TN3270E, p) => self.tn3270e(p),
            Event::Sub(option::TERMINAL_TYPE, p) => {
                // SEND is 1, IS is 0 (RFC 1091).
                if p.first() == Some(&1) {
                    let mut is = vec![0];
                    is.extend_from_slice(self.terminal.plain_type().as_bytes());
                    self.output.extend(telnet::sub(option::TERMINAL_TYPE, &is));
                }
                Step::Going
            }
            _ => Step::Going,
        }
    }

    fn option(&mut self, verb: u8, opt: u8) -> Step {
        match (verb, opt) {
            (DO, option::TN3270E) => {
                if self.terminal.extended && self.extended == Extended::No {
                    self.extended = Extended::Offered;
                    self.send_option(WILL, opt);
                } else if !self.terminal.extended {
                    self.send_option(WONT, opt);
                }
            }
            (DONT, option::TN3270E) => {
                if self.extended != Extended::No {
                    self.extended = Extended::No;
                    self.send_option(WONT, opt);
                }
            }
            (DO, option::TERMINAL_TYPE) => self.send_option(WILL, opt),
            (DO, option::EOR | option::BINARY) => {
                let mine = &mut self.flags(opt)[0];
                if !*mine {
                    *mine = true;
                    self.send_option(WILL, opt);
                }
                return self.plain_agreed();
            }
            (WILL, option::EOR | option::BINARY) => {
                let theirs = &mut self.flags(opt)[1];
                if !*theirs {
                    *theirs = true;
                    self.send_option(DO, opt);
                }
                return self.plain_agreed();
            }
            (DONT | WONT, option::EOR | option::BINARY) => {
                // Without TN3270E they are TN3270 itself; within it they
                // are not needed.
                let i = usize::from(verb == WONT);
                let flag = &mut self.flags(opt)[i];
                let was = std::mem::replace(flag, false);
                if was {
                    self.send_option(if verb == WONT { DONT } else { WONT }, opt);
                }
                if self.extended == Extended::No {
                    return Step::Refused(Refusal::Options);
                }
            }
            (DO, _) => self.send_option(WONT, opt),
            (WILL, _) => self.send_option(DONT, opt),
            _ => {}
        }
        Step::Going
    }

    fn flags(&mut self, opt: u8) -> &mut [bool; 2] {
        if opt == option::EOR {
            &mut self.eor
        } else {
            &mut self.binary
        }
    }

    /// TN3270 is agreed once end of record and binary hold both ways.
    fn plain_agreed(&self) -> Step {
        if self.extended == Extended::No && self.eor == [true; 2] && self.binary == [true; 2] {
            Step::Agreed(Agreed {
                extended: false,
                terminal_type: self.terminal.terminal_type.to_uppercase(),
                device: None,
            })
        } else {
            Step::Going
        }
    }

    fn tn3270e(&mut self, p: &[u8]) -> Step {
        if self.extended == Extended::No {
            return Step::Going;
        }
        match p {
            [code::SEND, code::DEVICE_TYPE, ..] => {
                let mut request = vec![code::DEVICE_TYPE, code::REQUEST];
                request.extend_from_slice(self.terminal.extended_type().as_bytes());
                if let Some(name) = &self.terminal.name {
                    request.push(code::CONNECT);
                    request.extend_from_slice(name.to_uppercase().as_bytes());
                }
                self.send_tn3270e(&request);
                Step::Going
            }
            [code::DEVICE_TYPE, code::IS, rest @ ..] => {
                let end = rest
                    .iter()
                    .position(|&b| b <= code::CONNECT)
                    .unwrap_or(rest.len());
                let device = match rest.get(end) {
                    Some(&code::CONNECT) => {
                        Some(String::from_utf8_lossy(&rest[end + 1..]).into_owned())
                    }
                    _ => None,
                };
                let device_type = String::from_utf8_lossy(&rest[..end]).into_owned();
                self.device_type = Some((device_type, device.filter(|d| d != "NONE")));
                self.send_tn3270e(&[code::FUNCTIONS, code::REQUEST]);
                self.extended = Extended::Functions(false);
                Step::Going
            }
            [code::DEVICE_TYPE, code::REJECT, rest @ ..] => {
                let reason = match rest {
                    [code::REASON, reason, ..] => Some(*reason),
                    _ => None,
                };
                Step::Refused(Refusal::Rejected(reason))
            }
            [code::FUNCTIONS, code::IS, functions @ ..] => {
                if !functions.is_empty() {
                    // More than the client asked for (none).
                    return Step::Refused(Refusal::Functions);
                }
                self.agreed_extended()
            }
            [code::FUNCTIONS, code::REQUEST, functions @ ..] => {
                let Extended::Functions(answered) = self.extended else {
                    return Step::Going;
                };
                if functions.is_empty() {
                    self.send_tn3270e(&[code::FUNCTIONS, code::IS]);
                    return self.agreed_extended();
                }
                if answered {
                    return Step::Refused(Refusal::Functions);
                }
                // None of them: the client asks again for none.
                self.send_tn3270e(&[code::FUNCTIONS, code::REQUEST]);
                self.extended = Extended::Functions(true);
                Step::Going
            }
            _ => Step::Going,
        }
    }

    fn agreed_extended(&self) -> Step {
        match (&self.extended, &self.device_type) {
            (Extended::Functions(_), Some((terminal_type, device))) => Step::Agreed(Agreed {
                extended: true,
                terminal_type: terminal_type.clone(),
                device: device.clone(),
            }),
            _ => Step::Going,
        }
    }
}

/// The 3270 records of an agreed session, from the server's events.
#[derive(Clone, Debug, Default)]
pub struct Records {
    extended: bool,
    record: Vec<u8>,
}

impl Records {
    /// The records of a session agreed as `agreed`.
    pub fn new(agreed: &Agreed) -> Self {
        Self {
            extended: agreed.extended,
            record: Vec::new(),
        }
    }

    /// Takes the next event of the session; returns the 3270 record it
    /// ends, if any. In TN3270E, records of another data type than 3270
    /// data are skipped.
    pub fn event(&mut self, event: &Event) -> Option<Vec<u8>> {
        match event {
            Event::Data(d) => {
                self.record.extend_from_slice(d);
                None
            }
            Event::EndOfRecord => {
                let record = std::mem::take(&mut self.record);
                if !self.extended {
                    return Some(record);
                }
                (record.len() >= HEADER && record[0] == code::DATA_3270)
                    .then(|| record[HEADER..].to_vec())
            }
            _ => None,
        }
    }

    /// An inbound record as the client sends it.
    pub fn frame(&self, record: &[u8]) -> Vec<u8> {
        tn3270e::frame(self.extended, record)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::telnet::{IAC, Parser, sub};

    fn terminal(extended: bool, name: Option<&str>) -> Terminal {
        Terminal {
            terminal_type: "IBM-3278-2".into(),
            name: name.map(Into::into),
            extended,
        }
    }

    /// Feeds the server's bytes; returns the last step and what the
    /// client sent.
    fn feed(n: &mut Negotiation, server: &[u8]) -> (Step, Vec<u8>) {
        let mut step = Step::Going;
        for e in Parser::default().feed(server) {
            step = n.event(&e);
            if step != Step::Going {
                break;
            }
        }
        (step, n.take_output())
    }

    fn tn3270e_sub(p: &[u8]) -> Vec<u8> {
        sub(option::TN3270E, p)
    }

    #[test]
    fn tn3270e_with_a_device_named() {
        let mut n = Negotiation::new(terminal(true, Some("0c0")));
        let (step, out) = feed(&mut n, &telnet::option(DO, option::TN3270E));
        assert_eq!(
            (step, out),
            (Step::Going, telnet::option(WILL, option::TN3270E).to_vec())
        );
        // A request that confirms what holds is not answered (RFC 854);
        // nor are functions or the device type's IS before their time.
        let (step, out) = feed(
            &mut n,
            &[
                telnet::option(DO, option::TN3270E).to_vec(),
                tn3270e_sub(&[code::FUNCTIONS, code::REQUEST]),
                tn3270e_sub(&[code::FUNCTIONS, code::IS]),
            ]
            .concat(),
        );
        assert_eq!((step, out), (Step::Going, vec![]));
        let (step, out) = feed(&mut n, &tn3270e_sub(&[code::SEND, code::DEVICE_TYPE]));
        let mut request = vec![code::DEVICE_TYPE, code::REQUEST];
        request.extend_from_slice(b"IBM-3278-2-E");
        request.push(code::CONNECT);
        request.extend_from_slice(b"0C0");
        assert_eq!((step, out), (Step::Going, tn3270e_sub(&request)));
        let mut is = vec![code::DEVICE_TYPE, code::IS];
        is.extend_from_slice(b"IBM-3278-2-E");
        is.push(code::CONNECT);
        is.extend_from_slice(b"0C0");
        let (step, out) = feed(&mut n, &tn3270e_sub(&is));
        assert_eq!(
            (step, out),
            (Step::Going, tn3270e_sub(&[code::FUNCTIONS, code::REQUEST]))
        );
        let (step, out) = feed(&mut n, &tn3270e_sub(&[code::FUNCTIONS, code::IS]));
        let agreed = Agreed {
            extended: true,
            terminal_type: "IBM-3278-2-E".into(),
            device: Some("0C0".into()),
        };
        assert_eq!((step, out), (Step::Agreed(agreed.clone()), vec![]));
        // The session's records: the header stripped, other data types
        // skipped; an inbound record framed with its header.
        let mut records = Records::new(&agreed);
        let mut got = Vec::new();
        for e in Parser::default().feed(
            &[
                &[1, 0, 0, 0, 0, 0x40, IAC, telnet::EOR][..],
                &tn3270e::frame(true, &[0xF5, 0xC3, IAC]),
            ]
            .concat(),
        ) {
            got.extend(records.event(&e));
        }
        assert_eq!(got, [vec![0xF5, 0xC3, IAC]]);
        // A record of the header alone is an empty 3270 record.
        let e = Parser::default().feed(&tn3270e::frame(true, &[]));
        assert_eq!(
            e.iter()
                .filter_map(|e| records.event(e))
                .collect::<Vec<_>>(),
            [vec![]]
        );
        assert_eq!(
            records.frame(&[0x7D, 0x40, 0x40]),
            [0, 0, 0, 0, 0, 0x7D, 0x40, 0x40, IAC, telnet::EOR]
        );
    }

    /// The CPC's server connects a session to no device with `NONE`, for
    /// its notice screen; a server that asks for functions gets none.
    #[test]
    fn tn3270e_without_a_device_and_the_functions_answered() {
        let mut n = Negotiation::new(terminal(true, None));
        feed(&mut n, &telnet::option(DO, option::TN3270E));
        let (_, out) = feed(&mut n, &tn3270e_sub(&[code::SEND, code::DEVICE_TYPE]));
        let mut request = vec![code::DEVICE_TYPE, code::REQUEST];
        request.extend_from_slice(b"IBM-3278-2-E");
        assert_eq!(out, tn3270e_sub(&request));
        let mut is = vec![code::DEVICE_TYPE, code::IS];
        is.extend_from_slice(b"IBM-3278-2-E");
        is.push(code::CONNECT);
        is.extend_from_slice(b"NONE");
        feed(&mut n, &tn3270e_sub(&is));
        // The server proposes functions: the client asks again for none,
        // and agrees when the server does.
        let (step, out) = feed(
            &mut n,
            &tn3270e_sub(&[code::FUNCTIONS, code::REQUEST, 2, 4]),
        );
        assert_eq!(
            (step, out),
            (Step::Going, tn3270e_sub(&[code::FUNCTIONS, code::REQUEST]))
        );
        let (step, out) = feed(&mut n, &tn3270e_sub(&[code::FUNCTIONS, code::REQUEST]));
        assert_eq!(out, tn3270e_sub(&[code::FUNCTIONS, code::IS]));
        assert_eq!(
            step,
            Step::Agreed(Agreed {
                extended: true,
                terminal_type: "IBM-3278-2-E".into(),
                device: None,
            })
        );
    }

    #[test]
    fn tn3270e_refused_by_the_server() {
        // REJECT with a reason.
        let mut n = Negotiation::new(terminal(true, Some("X")));
        feed(&mut n, &telnet::option(DO, option::TN3270E));
        feed(&mut n, &tn3270e_sub(&[code::SEND, code::DEVICE_TYPE]));
        let (step, _) = feed(
            &mut n,
            &tn3270e_sub(&[code::DEVICE_TYPE, code::REJECT, code::REASON, 3]),
        );
        assert_eq!(step, Step::Refused(Refusal::Rejected(Some(3))));
        // Functions twice after the client's none.
        let mut n = Negotiation::new(terminal(true, None));
        feed(&mut n, &telnet::option(DO, option::TN3270E));
        feed(&mut n, &tn3270e_sub(&[code::SEND, code::DEVICE_TYPE]));
        feed(&mut n, &tn3270e_sub(&[code::DEVICE_TYPE, code::IS, b'X']));
        feed(&mut n, &tn3270e_sub(&[code::FUNCTIONS, code::REQUEST, 2]));
        let (step, out) = feed(&mut n, &tn3270e_sub(&[code::FUNCTIONS, code::REQUEST, 2]));
        assert_eq!((step, out), (Step::Refused(Refusal::Functions), vec![]));
        // Functions the client did not ask for, in IS.
        let mut n = Negotiation::new(terminal(true, None));
        feed(&mut n, &telnet::option(DO, option::TN3270E));
        feed(&mut n, &tn3270e_sub(&[code::SEND, code::DEVICE_TYPE]));
        feed(&mut n, &tn3270e_sub(&[code::DEVICE_TYPE, code::IS, b'X']));
        let (step, _) = feed(&mut n, &tn3270e_sub(&[code::FUNCTIONS, code::IS, 2]));
        assert_eq!(step, Step::Refused(Refusal::Functions));
    }

    /// TN3270 as the CPC's server negotiates it when the client does not
    /// offer TN3270E; the device after an `@`; other options refused.
    #[test]
    fn tn3270_when_tn3270e_is_not_offered() {
        let mut n = Negotiation::new(terminal(false, Some("tso")));
        let (step, out) = feed(&mut n, &telnet::option(DO, option::TN3270E));
        assert_eq!(
            (step, out),
            (Step::Going, telnet::option(WONT, option::TN3270E).to_vec())
        );
        let (_, out) = feed(&mut n, &telnet::option(DO, option::TERMINAL_TYPE));
        assert_eq!(out, telnet::option(WILL, option::TERMINAL_TYPE));
        let (_, out) = feed(&mut n, &sub(option::TERMINAL_TYPE, &[1]));
        let mut is = vec![0];
        is.extend_from_slice(b"IBM-3278-2@TSO");
        assert_eq!(out, sub(option::TERMINAL_TYPE, &is));
        // A terminal type's IS, and TN3270E's subnegotiation outside it,
        // are not answered.
        let (_, out) = feed(
            &mut n,
            &[
                sub(option::TERMINAL_TYPE, &is),
                tn3270e_sub(&[code::SEND, code::DEVICE_TYPE]),
            ]
            .concat(),
        );
        assert_eq!(out, []);
        // An option the client does not know, either way.
        let (_, out) = feed(
            &mut n,
            &[telnet::option(DO, 1), telnet::option(WILL, 3)].concat(),
        );
        assert_eq!(
            out,
            [telnet::option(WONT, 1), telnet::option(DONT, 3)].concat()
        );
        let mut server = Vec::new();
        for (v, o) in [(DO, option::EOR), (WILL, option::EOR), (DO, option::BINARY)] {
            server.extend_from_slice(&telnet::option(v, o));
        }
        let (step, out) = feed(&mut n, &server);
        assert_eq!(step, Step::Going);
        assert_eq!(
            out,
            [
                telnet::option(WILL, option::EOR),
                telnet::option(DO, option::EOR),
                telnet::option(WILL, option::BINARY),
            ]
            .concat()
        );
        let (step, out) = feed(&mut n, &telnet::option(WILL, option::EOR));
        assert_eq!((step, out), (Step::Going, vec![]));
        let (step, out) = feed(&mut n, &telnet::option(WILL, option::BINARY));
        assert_eq!(out, telnet::option(DO, option::BINARY));
        let agreed = Agreed {
            extended: false,
            terminal_type: "IBM-3278-2".into(),
            device: None,
        };
        assert_eq!(step, Step::Agreed(agreed.clone()));
        // A record without a header.
        let mut records = Records::new(&agreed);
        let got: Vec<_> = Parser::default()
            .feed(&[0xF5, 0xC3, IAC, telnet::EOR])
            .iter()
            .filter_map(|e| records.event(e))
            .collect();
        assert_eq!(got, [vec![0xF5, 0xC3]]);
        assert_eq!(records.frame(&[0x6C]), [0x6C, IAC, telnet::EOR]);
    }

    /// Within TN3270E, end of record and binary may be negotiated too,
    /// and refused: the session is agreed by FUNCTIONS IS alone.
    #[test]
    fn tn3270e_with_end_of_record_and_binary() {
        let mut n = Negotiation::new(terminal(true, None));
        feed(&mut n, &telnet::option(DO, option::TN3270E));
        let mut server = Vec::new();
        for (v, o) in [
            (DO, option::EOR),
            (WILL, option::EOR),
            (DO, option::BINARY),
            (WILL, option::BINARY),
            (DONT, option::BINARY),
        ] {
            server.extend_from_slice(&telnet::option(v, o));
        }
        let (step, _) = feed(&mut n, &server);
        assert_eq!(step, Step::Going);
        feed(&mut n, &tn3270e_sub(&[code::SEND, code::DEVICE_TYPE]));
        feed(&mut n, &tn3270e_sub(&[code::DEVICE_TYPE, code::IS, b'X']));
        let (step, _) = feed(&mut n, &tn3270e_sub(&[code::FUNCTIONS, code::IS]));
        assert!(matches!(step, Step::Agreed(Agreed { extended: true, .. })));
    }

    /// A server that offers TN3270E and then withdraws it, and one that
    /// refuses binary transmission; a request confirmed is not answered.
    #[test]
    fn tn3270e_offered_again_after_it_was_withdrawn() {
        let mut n = Negotiation::new(terminal(true, None));
        feed(&mut n, &telnet::option(DO, option::TN3270E));
        // Binary does not hold, so its refusal is not acknowledged; nor
        // is it a failure within TN3270E.
        let (step, out) = feed(&mut n, &telnet::option(WONT, option::BINARY));
        assert_eq!((step, out), (Step::Going, vec![]));
        let is = |device: &[u8]| {
            let mut is = vec![code::DEVICE_TYPE, code::IS];
            is.extend_from_slice(b"IBM-3278-2-E");
            is.push(code::CONNECT);
            is.extend_from_slice(device);
            tn3270e_sub(&is)
        };
        feed(&mut n, &is(b"0C0"));
        feed(&mut n, &telnet::option(DONT, option::TN3270E));
        let (_, out) = feed(&mut n, &telnet::option(DO, option::TN3270E));
        assert_eq!(out, telnet::option(WILL, option::TN3270E));
        // The first offer's device type does not hold for the second.
        let (step, out) = feed(&mut n, &tn3270e_sub(&[code::FUNCTIONS, code::IS]));
        assert_eq!((step, out), (Step::Going, vec![]));
        feed(&mut n, &is(b"0C1"));
        let (step, _) = feed(&mut n, &tn3270e_sub(&[code::FUNCTIONS, code::IS]));
        let agreed = Agreed {
            extended: true,
            terminal_type: "IBM-3278-2-E".into(),
            device: Some("0C1".into()),
        };
        assert_eq!(step, Step::Agreed(agreed));
    }

    #[test]
    fn tn3270e_withdrawn_and_binary_refused() {
        let mut n = Negotiation::new(terminal(true, None));
        feed(&mut n, &telnet::option(DO, option::TN3270E));
        let (_, out) = feed(&mut n, &telnet::option(DONT, option::TN3270E));
        assert_eq!(out, telnet::option(WONT, option::TN3270E));
        let (_, out) = feed(&mut n, &telnet::option(DONT, option::TN3270E));
        assert_eq!(out, []);
        feed(&mut n, &telnet::option(DO, option::EOR));
        let (_, out) = feed(&mut n, &telnet::option(DO, option::EOR));
        assert_eq!(out, []);
        let (step, out) = feed(&mut n, &telnet::option(DONT, option::EOR));
        assert_eq!(out, telnet::option(WONT, option::EOR));
        assert_eq!(step, Step::Refused(Refusal::Options));
        let mut n = Negotiation::new(terminal(false, None));
        feed(&mut n, &telnet::option(WILL, option::BINARY));
        let (step, out) = feed(&mut n, &telnet::option(WONT, option::BINARY));
        assert_eq!(out, telnet::option(DONT, option::BINARY));
        assert_eq!(step, Step::Refused(Refusal::Options));
        // The type the client asked for ends in -E already, or is
        // IBM-DYNAMIC: sent as it is.
        for t in ["IBM-3279-3-E", "IBM-DYNAMIC"] {
            let terminal = Terminal {
                terminal_type: t.into(),
                name: None,
                extended: true,
            };
            assert_eq!(terminal.extended_type(), t);
        }
    }
}
