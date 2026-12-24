//! The Telnet protocol (RFC 854) with option negotiation and
//! subnegotiation (RFC 855), without I/O: bytes in, events out.

/// Interpret as command.
pub const IAC: u8 = 255;
/// Refuse an option.
pub const DONT: u8 = 254;
/// Request an option.
pub const DO: u8 = 253;
/// Refuse to perform an option.
pub const WONT: u8 = 252;
/// Offer an option.
pub const WILL: u8 = 251;
/// Begin subnegotiation.
pub const SB: u8 = 250;
/// End subnegotiation.
pub const SE: u8 = 240;
/// End of record (RFC 885).
pub const EOR: u8 = 239;
/// Interrupt process (RFC 854).
pub const IP: u8 = 244;
/// Break (RFC 854).
pub const BREAK: u8 = 243;

/// Option codes.
pub mod option {
    /// Binary transmission (RFC 856).
    pub const BINARY: u8 = 0;
    /// Terminal type (RFC 1091).
    pub const TERMINAL_TYPE: u8 = 24;
    /// End of record (RFC 885).
    pub const EOR: u8 = 25;
    /// TN3270E (RFC 2355).
    pub const TN3270E: u8 = 40;
}

/// What arrived.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Event {
    /// Data bytes, with doubled IACs undone.
    Data(Vec<u8>),
    /// DO, DONT, WILL or WONT for an option.
    Option(u8, u8),
    /// A subnegotiation: the option and its parameters.
    Sub(u8, Vec<u8>),
    /// End of record.
    EndOfRecord,
    /// Another command (NOP, IP, AO, ...).
    Command(u8),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum State {
    Data,
    Iac,
    Option(u8),
    Sub,
    SubIac,
}

/// A Telnet receiver.
#[derive(Clone, Debug)]
pub struct Parser {
    state: State,
    data: Vec<u8>,
    sub: Vec<u8>,
}

impl Default for Parser {
    fn default() -> Self {
        Self {
            state: State::Data,
            data: Vec::new(),
            sub: Vec::new(),
        }
    }
}

impl Parser {
    /// Takes the bytes received; returns the events they complete.
    pub fn feed(&mut self, bytes: &[u8]) -> Vec<Event> {
        let mut events = Vec::new();
        for &b in bytes {
            self.state = match (self.state, b) {
                (State::Data, IAC) => State::Iac,
                (State::Data, _) => {
                    self.data.push(b);
                    State::Data
                }
                (State::Iac, IAC) => {
                    self.data.push(IAC);
                    State::Data
                }
                (State::Iac, DO | DONT | WILL | WONT) => State::Option(b),
                (State::Iac, SB) => {
                    self.sub.clear();
                    State::Sub
                }
                (State::Iac, _) => {
                    self.flush(&mut events);
                    events.push(if b == EOR {
                        Event::EndOfRecord
                    } else {
                        Event::Command(b)
                    });
                    State::Data
                }
                (State::Option(verb), _) => {
                    self.flush(&mut events);
                    events.push(Event::Option(verb, b));
                    State::Data
                }
                (State::Sub, IAC) => State::SubIac,
                (State::Sub, _) => {
                    self.sub.push(b);
                    State::Sub
                }
                (State::SubIac, IAC) => {
                    self.sub.push(IAC);
                    State::Sub
                }
                (State::SubIac, SE) => {
                    self.flush(&mut events);
                    if let Some((&option, parameters)) = self.sub.split_first() {
                        events.push(Event::Sub(option, parameters.to_vec()));
                    }
                    State::Data
                }
                // An unexpected command within a subnegotiation: ignored.
                (State::SubIac, _) => State::Sub,
            };
        }
        self.flush(&mut events);
        events
    }

    fn flush(&mut self, events: &mut Vec<Event>) {
        if !self.data.is_empty() {
            events.push(Event::Data(std::mem::take(&mut self.data)));
        }
    }
}

/// An option command.
pub fn option(verb: u8, option: u8) -> [u8; 3] {
    [IAC, verb, option]
}

/// A subnegotiation with its parameters, IACs doubled.
pub fn sub(option: u8, parameters: &[u8]) -> Vec<u8> {
    let mut out = vec![IAC, SB, option];
    out.extend(escape(parameters));
    out.extend_from_slice(&[IAC, SE]);
    out
}

/// Data with IACs doubled.
pub fn escape(data: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(data.len());
    for &b in data {
        out.push(b);
        if b == IAC {
            out.push(IAC);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_commands_options_and_subnegotiations() {
        let mut p = Parser::default();
        let mut input = vec![b'A', IAC, IAC, b'B', IAC, WILL, option::TN3270E];
        input.extend(sub(option::TERMINAL_TYPE, &[0, b'X', IAC]));
        input.extend_from_slice(&[0xF5, IAC, EOR, IAC, 244]);
        assert_eq!(
            p.feed(&input),
            [
                Event::Data(vec![b'A', IAC, b'B']),
                Event::Option(WILL, option::TN3270E),
                Event::Sub(option::TERMINAL_TYPE, vec![0, b'X', IAC]),
                Event::Data(vec![0xF5]),
                Event::EndOfRecord,
                Event::Command(244),
            ]
        );
        // Split over two reads.
        assert_eq!(p.feed(&[IAC]), []);
        assert_eq!(p.feed(&[DO, option::EOR]), [Event::Option(DO, option::EOR)]);
    }
}
