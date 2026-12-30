//! WebSocket (RFC 6455), both ends: the opening handshake on the codec's
//! heads, frames read and written by role, messages from fragments.
//!
//! No extension and no subprotocol: the SE API's two streams are binary
//! frames (TN3270) and JSON text frames (events). A frame or a message
//! beyond [`Limits::message`] closes with 1009, before its payload is
//! read. A reader takes the connection's buffered reader as it stands
//! after the handshake; a writer writes each frame in one write, so that
//! frames from two threads, under the caller's lock, never interleave.

use std::fmt;
use std::io::{self, Read, Write};

use crate::base64;
use crate::head::{Framing, Limits, RequestHead, ResponseHead};
use crate::sha1::sha1;

/// RFC 6455 section 1.3.
const GUID: &str = "258EAFA5-E914-47DA-95CA-C5AB0DC85B11";

/// The close codes Ferrite sends (RFC 6455 section 7.4.1).
pub mod close {
    /// The purpose is fulfilled.
    pub const NORMAL: u16 = 1000;
    /// The end goes away: the SE stops, or the client leaves.
    pub const GOING_AWAY: u16 = 1001;
    /// A frame against the protocol.
    pub const PROTOCOL: u16 = 1002;
    /// A message of a type the end does not take (text on the TN3270
    /// stream, binary on the events).
    pub const UNSUPPORTED: u16 = 1003;
    /// A text message, or a close reason, that is not UTF-8.
    pub const INVALID: u16 = 1007;
    /// A policy violation: reserved for authentication.
    pub const POLICY: u16 = 1008;
    /// A frame or a message beyond the limit.
    pub const TOO_BIG: u16 = 1009;
    /// The end failed.
    pub const INTERNAL: u16 = 1011;
}

/// Whether `code` may be sent in a close frame (RFC 6455 section 7.4):
/// 1004 to 1006 and 1015 never are, nor anything below 1000 or above
/// 4999, nor what IANA has not registered below 3000.
pub fn valid_close_code(code: u16) -> bool {
    matches!(code, 1000..=1003 | 1007..=1014 | 3000..=4999)
}

/// `N` bytes of the system's random source (getrandom, D229 Q8 (a)):
/// masks and handshake keys (RFC 6455 sections 5.3 and 4.1), which RFC
/// 6455 wants from "a strong source of entropy" (section 10.3).
///
/// # Panics
///
/// If the system's random source fails, as `std`'s `RandomState` panics
/// then: no host Ferrite runs on fails it, and a WebSocket cannot be
/// opened or written without these bytes.
pub fn random<const N: usize>() -> [u8; N] {
    let mut out = [0; N];
    if let Err(e) = getrandom::fill(&mut out) {
        panic!("the system's random source: {e}");
    }
    out
}

/// The `Sec-WebSocket-Accept` value for a key (RFC 6455 section 4.2.2).
pub fn accept_key(key: &str) -> String {
    base64::encode(&sha1(format!("{key}{GUID}").as_bytes()))
}

/// Why a server refuses a handshake, and the status it answers with.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Refused {
    /// 400, 405 (not a GET) or 426 (not a WebSocket of version 13).
    pub status: u16,
    /// What was wrong.
    pub what: &'static str,
}

impl Refused {
    /// The answer's head: a 426 names the upgrade, with the connection
    /// option that has to go with it (RFC 9110 section 7.8), and the version.
    pub fn response_head(&self) -> ResponseHead {
        let mut head = ResponseHead::new(self.status);
        match self.status {
            426 => {
                head.headers
                    .add("Upgrade", "websocket")
                    .add("Connection", "Upgrade")
                    .add("Sec-WebSocket-Version", "13");
            }
            405 => {
                head.headers.add("Allow", "GET");
            }
            _ => {}
        }
        head
    }
}

/// A server's check of a handshake request: the `101` head to answer
/// with, or why not. The caller has checked `Host` and `Origin`.
pub fn accept(head: &RequestHead) -> Result<ResponseHead, Refused> {
    let refuse = |status, what| Err(Refused { status, what });
    if head.method != "GET" {
        return refuse(405, "a handshake not by GET");
    }
    if !matches!(head.framing(), Ok(Framing::Empty)) {
        return refuse(400, "a handshake with a body");
    }
    if !head.headers.has_token("upgrade", "websocket")
        || !head.headers.has_token("connection", "upgrade")
    {
        return refuse(426, "not an upgrade to a WebSocket");
    }
    if head.headers.count("sec-websocket-version") != 1
        || head.headers.get("sec-websocket-version") != Some("13")
    {
        return refuse(426, "a WebSocket version other than 13");
    }
    let key = match (
        head.headers.count("sec-websocket-key"),
        head.headers.get("sec-websocket-key"),
    ) {
        (1, Some(key)) if base64::decode(key).is_some_and(|k| k.len() == 16) => key,
        _ => return refuse(400, "a Sec-WebSocket-Key that is not 16 bytes in base64"),
    };
    let mut response = ResponseHead::new(101);
    response
        .headers
        .add("Upgrade", "websocket")
        .add("Connection", "Upgrade")
        .add("Sec-WebSocket-Accept", accept_key(key));
    Ok(response)
}

/// A client's handshake: its request, and the check of the answer.
#[derive(Clone, Debug)]
pub struct ClientHandshake {
    key: String,
}

impl Default for ClientHandshake {
    fn default() -> Self {
        Self::new()
    }
}

impl ClientHandshake {
    /// A handshake with a key of 16 random bytes.
    pub fn new() -> Self {
        Self {
            key: base64::encode(&random::<16>()),
        }
    }

    /// The request for `target` on `host` (the `Host` value).
    pub fn request(&self, target: &str, host: &str) -> RequestHead {
        let mut head = RequestHead::new("GET", target);
        head.headers
            .add("Host", host)
            .add("Upgrade", "websocket")
            .add("Connection", "Upgrade")
            .add("Sec-WebSocket-Key", self.key.as_str())
            .add("Sec-WebSocket-Version", "13");
        head
    }

    /// Whether the answer opens the WebSocket (RFC 6455 section 4.1):
    /// 101, the upgrade, this key's accept value, and no extension or
    /// subprotocol, as none was asked for.
    pub fn check(&self, head: &ResponseHead) -> Result<(), &'static str> {
        if head.status != 101 {
            return Err("not 101");
        }
        if !head.headers.has_token("upgrade", "websocket")
            || !head.headers.has_token("connection", "upgrade")
        {
            return Err("no upgrade to a WebSocket");
        }
        if head.headers.count("sec-websocket-accept") != 1
            || head.headers.get("sec-websocket-accept") != Some(accept_key(&self.key).as_str())
        {
            return Err("a Sec-WebSocket-Accept not of this key");
        }
        if head.headers.count("sec-websocket-extensions") > 0
            || head.headers.count("sec-websocket-protocol") > 0
        {
            return Err("an extension or a subprotocol not asked for");
        }
        Ok(())
    }
}

/// Which end: a server reads masked frames and writes them unmasked, a
/// client the other way round.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Role {
    /// The SE.
    Server,
    /// se-client.
    Client,
}

/// A frame's opcode (RFC 6455 section 5.2).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Opcode {
    /// The next fragment of a message.
    Continuation,
    /// A text message, UTF-8.
    Text,
    /// A binary message.
    Binary,
    /// The closing handshake.
    Close,
    /// A ping.
    Ping,
    /// A pong.
    Pong,
}

impl Opcode {
    fn from_bits(bits: u8) -> Option<Self> {
        Some(match bits {
            0 => Self::Continuation,
            1 => Self::Text,
            2 => Self::Binary,
            8 => Self::Close,
            9 => Self::Ping,
            10 => Self::Pong,
            _ => return None,
        })
    }

    fn bits(self) -> u8 {
        match self {
            Self::Continuation => 0,
            Self::Text => 1,
            Self::Binary => 2,
            Self::Close => 8,
            Self::Ping => 9,
            Self::Pong => 10,
        }
    }

    /// Close, ping and pong: never fragmented, at most 125 bytes.
    pub fn is_control(self) -> bool {
        matches!(self, Self::Close | Self::Ping | Self::Pong)
    }
}

/// Why a WebSocket could not be read.
#[derive(Debug)]
pub enum WsError {
    /// The connection failed, or its read timed out.
    Io(io::Error),
    /// The connection ended between frames without a closing handshake
    /// (1006, which is never sent).
    Closed,
    /// The connection ended within a frame.
    Truncated,
    /// A frame against the protocol, with what: close with 1002.
    Protocol(&'static str),
    /// A frame or a message beyond [`Limits::message`]: close with 1009.
    TooLarge,
    /// A text message or a close reason that is not UTF-8: close with
    /// 1007.
    NotUtf8,
}

impl WsError {
    /// The code to close with; `None` where the connection is gone.
    pub fn close_code(&self) -> Option<u16> {
        match self {
            Self::Io(_) | Self::Closed | Self::Truncated => None,
            Self::Protocol(_) => Some(close::PROTOCOL),
            Self::TooLarge => Some(close::TOO_BIG),
            Self::NotUtf8 => Some(close::INVALID),
        }
    }
}

impl fmt::Display for WsError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(e) => write!(f, "{e}"),
            Self::Closed => f.write_str("the connection ended without a close frame"),
            Self::Truncated => f.write_str("the connection ended within a frame"),
            Self::Protocol(what) => f.write_str(what),
            Self::TooLarge => f.write_str("a message larger than the limit"),
            Self::NotUtf8 => f.write_str("a text that is not UTF-8"),
        }
    }
}

impl std::error::Error for WsError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io(e) => Some(e),
            _ => None,
        }
    }
}

impl From<io::Error> for WsError {
    fn from(e: io::Error) -> Self {
        Self::Io(e)
    }
}

/// One frame.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Frame {
    /// The last fragment of its message.
    pub fin: bool,
    /// What it carries.
    pub opcode: Opcode,
    /// Its payload, unmasked.
    pub payload: Vec<u8>,
}

fn exact<R: Read>(r: &mut R, buf: &mut [u8]) -> Result<(), WsError> {
    r.read_exact(buf).map_err(|e| {
        if e.kind() == io::ErrorKind::UnexpectedEof {
            WsError::Truncated
        } else {
            WsError::Io(e)
        }
    })
}

fn apply_mask(mask: [u8; 4], data: &mut [u8]) {
    for (i, b) in data.iter_mut().enumerate() {
        *b ^= mask[i & 3];
    }
}

/// Reads one frame as `role` reads it. Its payload is allocated only
/// once its length is known to be within [`Limits::message`].
pub fn read_frame<R: Read>(r: &mut R, role: Role, limits: &Limits) -> Result<Frame, WsError> {
    read_frame_within(r, role, limits.message as u64)
}

/// A frame, a data frame's payload at most `max` bytes, checked before
/// it is read: what is left of a message's limit for a continuation.
fn read_frame_within<R: Read>(r: &mut R, role: Role, max: u64) -> Result<Frame, WsError> {
    let mut b0 = [0];
    loop {
        match r.read(&mut b0) {
            Ok(0) => return Err(WsError::Closed),
            Ok(_) => break,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(WsError::Io(e)),
        }
    }
    let mut b1 = [0];
    exact(r, &mut b1)?;
    let fin = b0[0] & 0x80 != 0;
    if b0[0] & 0x70 != 0 {
        return Err(WsError::Protocol("a reserved bit set"));
    }
    let opcode = Opcode::from_bits(b0[0] & 0x0f).ok_or(WsError::Protocol("a reserved opcode"))?;
    let masked = b1[0] & 0x80 != 0;
    match (role, masked) {
        (Role::Server, false) => return Err(WsError::Protocol("a client's frame not masked")),
        (Role::Client, true) => return Err(WsError::Protocol("a server's frame masked")),
        _ => {}
    }
    let len = match b1[0] & 0x7f {
        126 => {
            let mut b = [0; 2];
            exact(r, &mut b)?;
            let n = u64::from(u16::from_be_bytes(b));
            if n < 126 {
                return Err(WsError::Protocol("a length not in its shortest form"));
            }
            n
        }
        127 => {
            let mut b = [0; 8];
            exact(r, &mut b)?;
            let n = u64::from_be_bytes(b);
            if n >> 63 != 0 {
                return Err(WsError::Protocol("a length with its top bit set"));
            }
            if n <= 0xffff {
                return Err(WsError::Protocol("a length not in its shortest form"));
            }
            n
        }
        n => u64::from(n),
    };
    if opcode.is_control() {
        if !fin {
            return Err(WsError::Protocol("a control frame fragmented"));
        }
        if len > 125 {
            return Err(WsError::Protocol("a control frame beyond 125 bytes"));
        }
    }
    if !opcode.is_control() && len > max {
        return Err(WsError::TooLarge);
    }
    let mut mask = [0; 4];
    if masked {
        exact(r, &mut mask)?;
    }
    let mut payload = vec![0; len as usize];
    exact(r, &mut payload)?;
    if masked {
        apply_mask(mask, &mut payload);
    }
    Ok(Frame {
        fin,
        opcode,
        payload,
    })
}

/// A message, or a control frame met between or within messages.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Message {
    /// A text message.
    Text(String),
    /// A binary message.
    Binary(Vec<u8>),
    /// A ping; answer with a pong of its payload.
    Ping(Vec<u8>),
    /// A pong.
    Pong(Vec<u8>),
    /// The peer's close, with its code and reason if it gave them;
    /// answer with a close, then end the connection.
    Close(Option<(u16, String)>),
}

/// Reads messages: fragments joined, within [`Limits::message`]
/// together, control frames given as they come.
#[derive(Clone, Debug)]
pub struct MessageReader {
    role: Role,
    limits: Limits,
    partial: Option<(Opcode, Vec<u8>)>,
}

fn complete(opcode: Opcode, data: Vec<u8>) -> Result<Message, WsError> {
    match opcode {
        Opcode::Text => String::from_utf8(data)
            .map(Message::Text)
            .map_err(|_| WsError::NotUtf8),
        _ => Ok(Message::Binary(data)),
    }
}

fn close_message(payload: &[u8]) -> Result<Message, WsError> {
    match payload {
        [] => Ok(Message::Close(None)),
        [_] => Err(WsError::Protocol("a close frame of one byte")),
        [hi, lo, reason @ ..] => {
            let code = u16::from_be_bytes([*hi, *lo]);
            if !valid_close_code(code) {
                return Err(WsError::Protocol("a close code not to be sent"));
            }
            let reason = std::str::from_utf8(reason).map_err(|_| WsError::NotUtf8)?;
            Ok(Message::Close(Some((code, reason.to_owned()))))
        }
    }
}

impl MessageReader {
    /// A reader for `role`'s end.
    pub fn new(role: Role, limits: &Limits) -> Self {
        Self {
            role,
            limits: *limits,
            partial: None,
        }
    }

    /// The next message or control frame.
    pub fn read<R: Read>(&mut self, r: &mut R) -> Result<Message, WsError> {
        loop {
            // A continuation gets what is left of the message's limit,
            // so that its payload is refused before it is read.
            let left =
                self.limits.message - self.partial.as_ref().map_or(0, |(_, data)| data.len());
            let frame = read_frame_within(r, self.role, left as u64)?;
            match frame.opcode {
                Opcode::Ping => return Ok(Message::Ping(frame.payload)),
                Opcode::Pong => return Ok(Message::Pong(frame.payload)),
                Opcode::Close => return close_message(&frame.payload),
                Opcode::Text | Opcode::Binary => {
                    if self.partial.is_some() {
                        return Err(WsError::Protocol("a message within a fragmented one"));
                    }
                    if frame.fin {
                        return complete(frame.opcode, frame.payload);
                    }
                    self.partial = Some((frame.opcode, frame.payload));
                }
                Opcode::Continuation => {
                    let Some((opcode, mut data)) = self.partial.take() else {
                        return Err(WsError::Protocol("a continuation without a message"));
                    };
                    if data.len() + frame.payload.len() > self.limits.message {
                        return Err(WsError::TooLarge);
                    }
                    data.extend_from_slice(&frame.payload);
                    if frame.fin {
                        return complete(opcode, data);
                    }
                    self.partial = Some((opcode, data));
                }
            }
        }
    }
}

fn invalid(what: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, format!("not sent: {what}"))
}

/// Writes frames as `role` writes them, each in one write.
#[derive(Clone, Copy, Debug)]
pub struct FrameWriter {
    role: Role,
}

impl FrameWriter {
    /// A writer for `role`'s end.
    pub fn new(role: Role) -> Self {
        Self { role }
    }

    /// One frame; a control frame fragmented or beyond 125 bytes is not
    /// sent (`InvalidInput`).
    pub fn write_frame<W: Write>(
        &self,
        w: &mut W,
        fin: bool,
        opcode: Opcode,
        payload: &[u8],
    ) -> io::Result<()> {
        if opcode.is_control() && (!fin || payload.len() > 125) {
            return Err(invalid("a control frame fragmented or beyond 125 bytes"));
        }
        let masked = self.role == Role::Client;
        let mask_bit = if masked { 0x80 } else { 0 };
        let mut out = Vec::with_capacity(payload.len() + 14);
        out.push((u8::from(fin) << 7) | opcode.bits());
        match payload.len() {
            n if n < 126 => out.push(mask_bit | n as u8),
            n if n <= 0xffff => {
                out.push(mask_bit | 126);
                out.extend_from_slice(&(n as u16).to_be_bytes());
            }
            n => {
                out.push(mask_bit | 127);
                out.extend_from_slice(&(n as u64).to_be_bytes());
            }
        }
        if masked {
            let mask = random::<4>();
            out.extend_from_slice(&mask);
            let start = out.len();
            out.extend_from_slice(payload);
            apply_mask(mask, &mut out[start..]);
        } else {
            out.extend_from_slice(payload);
        }
        w.write_all(&out)
    }

    /// A text message in one frame.
    pub fn text<W: Write>(&self, w: &mut W, text: &str) -> io::Result<()> {
        self.write_frame(w, true, Opcode::Text, text.as_bytes())
    }

    /// A binary message in one frame.
    pub fn binary<W: Write>(&self, w: &mut W, data: &[u8]) -> io::Result<()> {
        self.write_frame(w, true, Opcode::Binary, data)
    }

    /// A ping.
    pub fn ping<W: Write>(&self, w: &mut W, data: &[u8]) -> io::Result<()> {
        self.write_frame(w, true, Opcode::Ping, data)
    }

    /// A pong, with the ping's payload.
    pub fn pong<W: Write>(&self, w: &mut W, data: &[u8]) -> io::Result<()> {
        self.write_frame(w, true, Opcode::Pong, data)
    }

    /// A close with a code and a reason of at most 123 bytes.
    pub fn close<W: Write>(&self, w: &mut W, code: u16, reason: &str) -> io::Result<()> {
        if !valid_close_code(code) {
            return Err(invalid("a close code not to be sent"));
        }
        let mut payload = code.to_be_bytes().to_vec();
        payload.extend_from_slice(reason.as_bytes());
        self.write_frame(w, true, Opcode::Close, &payload)
    }
}

#[cfg(test)]
mod tests {
    use std::io::BufReader;
    use std::sync::mpsc;
    use std::thread;

    use super::*;
    use crate::duplex::duplex;
    use crate::head::{
        Headers, read_request_head, read_response_head, write_request_head, write_response_head,
    };

    #[test]
    fn random_bytes_differ() {
        // 128 bits twice alike, or a 4 KiB block of one byte value, is a
        // source that does not work (2^-128 and 2^-32760 by chance).
        assert_ne!(random::<16>(), random::<16>());
        let block = random::<4096>();
        assert!(block.iter().any(|&b| b != block[0]));
    }

    fn frame(input: &[u8], role: Role) -> Result<Frame, WsError> {
        read_frame(&mut &input[..], role, &Limits::DEFAULT)
    }

    fn messages(input: &[u8], role: Role) -> Vec<Result<Message, String>> {
        let mut r = input;
        let mut reader = MessageReader::new(role, &Limits::DEFAULT);
        let mut out = Vec::new();
        loop {
            match reader.read(&mut r) {
                Err(WsError::Closed) => return out,
                Err(e) => {
                    out.push(Err(format!("{:?}", e.close_code())));
                    return out;
                }
                Ok(m) => out.push(Ok(m)),
            }
        }
    }

    #[test]
    fn the_rfc_examples() {
        assert_eq!(
            accept_key("dGhlIHNhbXBsZSBub25jZQ=="),
            "s3pPLMBiTxaQ9kYGzzhZRbK+xOo="
        );
        // RFC 6455 section 5.7.
        let hello = b"\x81\x05\x48\x65\x6c\x6c\x6f";
        let masked = b"\x81\x85\x37\xfa\x21\x3d\x7f\x9f\x4d\x51\x58";
        assert_eq!(frame(hello, Role::Client).unwrap().payload, b"Hello");
        assert_eq!(frame(masked, Role::Server).unwrap().payload, b"Hello");
        assert!(matches!(
            frame(hello, Role::Server),
            Err(WsError::Protocol(_))
        ));
        assert!(matches!(
            frame(masked, Role::Client),
            Err(WsError::Protocol(_))
        ));
        let fragmented = b"\x01\x03\x48\x65\x6c\x80\x02\x6c\x6f";
        assert_eq!(
            messages(fragmented, Role::Client),
            [Ok(Message::Text("Hello".into()))]
        );
        let pings = b"\x89\x05Hello\x8a\x85\x37\xfa\x21\x3d\x7f\x9f\x4d\x51\x58";
        assert_eq!(
            messages(&pings[..7], Role::Client),
            [Ok(Message::Ping(b"Hello".to_vec()))]
        );
        assert_eq!(
            messages(&pings[7..], Role::Server),
            [Ok(Message::Pong(b"Hello".to_vec()))]
        );
        let mut long = b"\x82\x7e\x01\x00".to_vec();
        long.extend_from_slice(&[7; 256]);
        assert_eq!(frame(&long, Role::Client).unwrap().payload, [7; 256]);
        let mut long = b"\x82\x7f\x00\x00\x00\x00\x00\x01\x00\x00".to_vec();
        long.extend_from_slice(&[7; 65536]);
        assert_eq!(frame(&long, Role::Client).unwrap().payload.len(), 65536);
    }

    #[test]
    fn frames_against_the_protocol_close_with_their_codes() {
        let p = Some(close::PROTOCOL);
        for (input, code) in [
            (&b"\x91\x00"[..], p),
            (b"\xc1\x00", p),
            (b"\x83\x00", p),
            (b"\x8b\x00", p),
            (b"\x82\x7e\x00\x7d", p),
            (b"\x82\x7f\x00\x00\x00\x00\x00\x00\xff\xff", p),
            (b"\x82\x7f\x80\x00\x00\x00\x00\x01\x00\x00", p),
            (b"\x09\x00", p),
            (b"\x89\x7e\x00\x7e", p),
            (b"\x80\x00", p),
            (b"\x01\x01a\x81\x01b", p),
            (b"\x88\x01\x03", p),
            (b"\x88\x02\x03\xed", p),
            (b"\x88\x02\x03\xee", p),
            (b"\x88\x02\x0b\xb7", p),
            (b"\x88\x02\x13\x88", p),
            (b"\x81\x01\xff", Some(close::INVALID)),
            (b"\x01\x01\xe2\x80\x01\x82", Some(close::INVALID)),
            (b"\x88\x03\x03\xe8\xff", Some(close::INVALID)),
            (
                b"\x82\x7f\x00\x00\x00\x00\x00\x10\x00\x01",
                Some(close::TOO_BIG),
            ),
            (b"\x81", None),
            (b"\x81\x05Hel", None),
        ] {
            let got = messages(input, Role::Client);
            assert_eq!(
                got.last().cloned(),
                Some(Err(format!("{code:?}"))),
                "{input:x?}"
            );
        }
        // A text in fragments that split a character is whole at its end.
        assert_eq!(
            messages(b"\x01\x02\xe2\x82\x80\x01\xac", Role::Client),
            [Ok(Message::Text("\u{20ac}".into()))]
        );
        // Control frames within a fragmented message.
        assert_eq!(
            messages(
                b"\x02\x01a\x89\x00\x00\x01b\x8a\x01p\x80\x01c\x88\x00",
                Role::Client
            ),
            [
                Ok(Message::Ping(vec![])),
                Ok(Message::Pong(b"p".to_vec())),
                Ok(Message::Binary(b"abc".to_vec())),
                Ok(Message::Close(None)),
            ]
        );
        assert_eq!(
            messages(b"\x88\x05\x03\xe8bye", Role::Client),
            [Ok(Message::Close(Some((1000, "bye".into()))))]
        );
    }

    #[test]
    fn a_message_in_fragments_stays_within_the_limit() {
        let limits = Limits {
            message: 4,
            ..Limits::DEFAULT
        };
        let read = |input: &[u8]| MessageReader::new(Role::Client, &limits).read(&mut &input[..]);
        assert!(read(b"\x02\x02ab\x80\x02cd").is_ok());
        assert!(matches!(
            read(b"\x02\x02ab\x80\x03cde"),
            Err(WsError::TooLarge)
        ));
        assert!(matches!(read(b"\x82\x05abcde"), Err(WsError::TooLarge)));
        // The continuation is refused by its length, before its payload,
        // which is not there to be read.
        assert!(matches!(
            read(b"\x02\x02ab\x80\x03"),
            Err(WsError::TooLarge)
        ));
        assert!(matches!(
            read(b"\x02\x02ab\x80\x02"),
            Err(WsError::Truncated)
        ));
        // A control frame between the fragments is bounded by its own 125.
        let ping = [&b"\x02\x03abc\x89\x05"[..], &[b'p'; 5], b"\x80\x01d"].concat();
        let mut r = &ping[..];
        let mut reader = MessageReader::new(Role::Client, &limits);
        assert_eq!(
            reader.read(&mut r).unwrap(),
            Message::Ping(b"ppppp".to_vec())
        );
        assert_eq!(
            reader.read(&mut r).unwrap(),
            Message::Binary(b"abcd".to_vec())
        );
    }

    #[test]
    fn what_either_end_writes_the_other_reads() {
        for (writer, reader) in [(Role::Client, Role::Server), (Role::Server, Role::Client)] {
            let w = FrameWriter::new(writer);
            let mut out = Vec::new();
            for len in [0, 1, 125, 126, 65535, 65536] {
                w.binary(&mut out, &vec![0x5a; len]).unwrap();
            }
            w.text(&mut out, "Grüße").unwrap();
            w.ping(&mut out, b"p").unwrap();
            w.pong(&mut out, b"q").unwrap();
            w.write_frame(&mut out, false, Opcode::Text, b"a").unwrap();
            w.write_frame(&mut out, true, Opcode::Continuation, b"b")
                .unwrap();
            w.close(&mut out, close::GOING_AWAY, "stop").unwrap();
            let got = messages(&out, reader);
            assert_eq!(got.len(), 11);
            for (m, len) in got.iter().zip([0, 1, 125, 126, 65535, 65536]) {
                assert_eq!(m, &Ok(Message::Binary(vec![0x5a; len])));
            }
            assert_eq!(
                got[6..],
                [
                    Ok(Message::Text("Grüße".into())),
                    Ok(Message::Ping(b"p".to_vec())),
                    Ok(Message::Pong(b"q".to_vec())),
                    Ok(Message::Text("ab".into())),
                    Ok(Message::Close(Some((1001, "stop".into())))),
                ]
            );
        }
        let w = FrameWriter::new(Role::Server);
        let mut out = Vec::new();
        assert!(w.ping(&mut out, &[0; 126]).is_err());
        assert!(w.write_frame(&mut out, false, Opcode::Ping, b"").is_err());
        assert!(w.close(&mut out, 1005, "").is_err());
        assert!(out.is_empty());
    }

    #[test]
    fn a_client_masks_each_frame_anew() {
        let w = FrameWriter::new(Role::Client);
        let mut a = Vec::new();
        let mut b = Vec::new();
        w.binary(&mut a, &[0; 8]).unwrap();
        w.binary(&mut b, &[0; 8]).unwrap();
        assert_eq!(a[1], 0x88);
        assert_ne!(a[2..6], b[2..6]);
        assert_eq!(a[2..6], a[6..10], "a zero payload shows the mask");
    }

    #[test]
    fn the_handshake_both_ways() {
        let client = ClientHandshake::new();
        let mut out = Vec::new();
        write_request_head(
            &mut out,
            &client.request("/api/v1/events", "127.0.0.1:9950"),
        )
        .unwrap();
        let request = read_request_head(&mut out.as_slice(), &Limits::DEFAULT).unwrap();
        let response = accept(&request).unwrap();
        let mut out = Vec::new();
        write_response_head(&mut out, &response).unwrap();
        let response = read_response_head(&mut out.as_slice(), &Limits::DEFAULT).unwrap();
        assert_eq!(client.check(&response), Ok(()));
        assert!(ClientHandshake::new().check(&response).is_err());

        let refused = |edit: fn(&mut RequestHead)| {
            let mut head = client.request("/", "h");
            edit(&mut head);
            accept(&head).map(|_| ()).map_err(|r| r.status)
        };
        assert_eq!(refused(|_| ()), Ok(()));
        assert_eq!(refused(|h| h.method = "POST".into()), Err(405));
        assert_eq!(refused(|h| h.headers = Headers::new()), Err(426));
        assert_eq!(
            refused(|h| {
                h.headers.add("Content-Length", "1");
            }),
            Err(400)
        );
        let without = |name: &'static str, value: &'static str| {
            let mut head = RequestHead::new("GET", "/");
            for (n, v) in client.request("/", "h").headers.iter() {
                if !n.eq_ignore_ascii_case(name) {
                    head.headers.add(n, v);
                }
            }
            if !value.is_empty() {
                head.headers.add(name, value);
            }
            accept(&head).map(|_| ()).map_err(|r| r.status)
        };
        assert_eq!(without("Sec-WebSocket-Version", "8"), Err(426));
        assert_eq!(without("Sec-WebSocket-Version", ""), Err(426));
        assert_eq!(without("Sec-WebSocket-Key", ""), Err(400));
        assert_eq!(without("Sec-WebSocket-Key", "c2hvcnQ="), Err(400));
        assert_eq!(without("Connection", "keep-alive, Upgrade"), Ok(()));
        assert_eq!(without("Connection", "keep-alive"), Err(426));
        assert_eq!(without("Upgrade", "h2c"), Err(426));
        let head = Refused {
            status: 426,
            what: "",
        }
        .response_head();
        assert_eq!(head.headers.get("sec-websocket-version"), Some("13"));
        assert_eq!(head.headers.get("upgrade"), Some("websocket"));
        assert!(head.headers.has_token("connection", "upgrade"));
    }

    #[test]
    fn a_reader_blocked_on_the_connection_ends_when_the_peer_goes() {
        let (near, far) = duplex(64);
        let (seen, saw) = mpsc::channel();
        let server = thread::spawn(move || {
            let mut r = BufReader::new(far.reader);
            let mut reader = MessageReader::new(Role::Server, &Limits::DEFAULT);
            let first = reader.read(&mut r);
            seen.send(()).unwrap();
            (first.unwrap(), reader.read(&mut r))
        });
        let mut w = near.writer;
        FrameWriter::new(Role::Client)
            .text(&mut w, &"x".repeat(200))
            .unwrap();
        saw.recv().unwrap();
        drop(w);
        let (first, second) = server.join().unwrap();
        assert_eq!(first, Message::Text("x".repeat(200)));
        assert!(matches!(second, Err(WsError::Closed)));
    }
}
