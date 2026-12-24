//! Message heads (RFC 9112 sections 2 to 6): the request line or the
//! status line and the header fields, read strictly and within limits,
//! and written.
//!
//! Strict as agreed for the SE (D227): HTTP/1.1 alone, every line ended
//! by CRLF, no folded field, no space before a field's colon, one
//! `Content-Length` and not with `Transfer-Encoding`, `chunked` the only
//! transfer coding, and one `Host` in a request. What a server refuses so
//! it answers with [`Error::status`] and closes.

use std::fmt;
use std::io::{self, BufRead, Write};

/// What a reader allows (D227).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Limits {
    /// A request line or a status line, without its CRLF.
    pub line: usize,
    /// The header fields together, or the trailer fields, with their
    /// CRLFs and the empty line.
    pub fields: usize,
    /// The number of header fields.
    pub count: usize,
    /// A chunk-size line with its extensions, without its CRLF.
    pub chunk_line: usize,
    /// A body read whole (JSON): 413 beyond it, and beyond as many bytes
    /// of a chunked body's own framing (its chunk-size lines and CRLFs),
    /// so that chunks of one byte cannot make a body cost a thousand
    /// times its size. A streamed body (a media file) is not bounded by
    /// it.
    pub body: usize,
    /// A WebSocket frame, and a message with its fragments together.
    pub message: usize,
}

impl Limits {
    /// The limits of the SE API's document (draft.6, as draft.5's): 8 KiB
    /// for a line, 16 KiB and 100 fields, 1 KiB for a chunk-size line,
    /// 1 MiB for a JSON body and for a WebSocket frame or message.
    pub const DEFAULT: Self = Self {
        line: 8 << 10,
        fields: 16 << 10,
        count: 100,
        chunk_line: 1 << 10,
        body: 1 << 20,
        message: 1 << 20,
    };
}

impl Default for Limits {
    fn default() -> Self {
        Self::DEFAULT
    }
}

/// Why a message could not be read.
#[derive(Debug)]
pub enum Error {
    /// The connection failed, or its read timed out.
    Io(io::Error),
    /// The connection ended before the first byte of a message: the peer
    /// closed a connection kept alive. Nothing to answer.
    Closed,
    /// The connection ended within a message.
    Truncated,
    /// The request line is longer than [`Limits::line`]: 414.
    UriTooLong,
    /// The header or trailer fields exceed [`Limits::fields`] or
    /// [`Limits::count`]: 431.
    FieldsTooLarge,
    /// Another version of HTTP than 1.1: 505.
    Version,
    /// A transfer coding the codec does not know, before a last
    /// `chunked`: 501 (RFC 9112 section 6.1). Where `chunked` is not the
    /// last coding the length cannot be known, and the request is
    /// [`Error::Malformed`], 400 (section 6.3).
    Coding,
    /// An `Expect` other than `100-continue`: 417.
    Expectation,
    /// A body to be read whole beyond [`Limits::body`]: 413.
    TooLarge,
    /// Anything else that is not HTTP as this codec takes it, with what:
    /// 400.
    Malformed(&'static str),
}

impl Error {
    /// The status a server answers with before it closes; `None` where
    /// it only closes (the connection failed or ended).
    pub fn status(&self) -> Option<u16> {
        match self {
            Self::Io(_) | Self::Closed => None,
            Self::Truncated | Self::Malformed(_) => Some(400),
            Self::UriTooLong => Some(414),
            Self::FieldsTooLarge => Some(431),
            Self::Version => Some(505),
            Self::Coding => Some(501),
            Self::Expectation => Some(417),
            Self::TooLarge => Some(413),
        }
    }

    /// The codec's error inside an `io::Error` that a body's reader gave
    /// as its `Read` (`crate::body::BodyReader`), if it is one.
    pub fn in_io(e: &io::Error) -> Option<&Self> {
        e.get_ref().and_then(|inner| inner.downcast_ref::<Self>())
    }

    /// As an `io::Error`: a failure of the connection as it was, an end
    /// within the message as `UnexpectedEof`, the rest as `InvalidData`,
    /// each with this error inside.
    pub fn into_io(self) -> io::Error {
        match self {
            Self::Io(e) => e,
            Self::Truncated | Self::Closed => io::Error::new(io::ErrorKind::UnexpectedEof, self),
            other => io::Error::new(io::ErrorKind::InvalidData, other),
        }
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(e) => write!(f, "{e}"),
            Self::Closed => f.write_str("the connection ended"),
            Self::Truncated => f.write_str("the connection ended within a message"),
            Self::UriTooLong => f.write_str("the request line is too long"),
            Self::FieldsTooLarge => f.write_str("the header fields are too large"),
            Self::Version => f.write_str("only HTTP/1.1 is served"),
            Self::Coding => f.write_str("a transfer coding other than chunked"),
            Self::Expectation => f.write_str("an expectation other than 100-continue"),
            Self::TooLarge => f.write_str("the body is larger than the limit"),
            Self::Malformed(what) => f.write_str(what),
        }
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io(e) => Some(e),
            _ => None,
        }
    }
}

impl From<io::Error> for Error {
    fn from(e: io::Error) -> Self {
        Self::Io(e)
    }
}

/// Header fields in their order, names compared without case.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Headers(Vec<(String, String)>);

impl Headers {
    /// None.
    pub fn new() -> Self {
        Self::default()
    }

    /// Adds a field; it is checked when written.
    pub fn add(&mut self, name: impl Into<String>, value: impl Into<String>) -> &mut Self {
        self.0.push((name.into(), value.into()));
        self
    }

    /// The first field's value of `name`.
    pub fn get(&self, name: &str) -> Option<&str> {
        self.0
            .iter()
            .find(|(n, _)| n.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }

    /// Every value of `name`, in order.
    pub fn all<'a>(&'a self, name: &'a str) -> impl Iterator<Item = &'a str> + 'a {
        self.0
            .iter()
            .filter(move |(n, _)| n.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }

    /// How many fields named `name` there are.
    pub fn count(&self, name: &str) -> usize {
        self.all(name).count()
    }

    /// Whether a field named `name` lists `token` among its
    /// comma-separated values, without case (`Connection: close`,
    /// `Upgrade: websocket`).
    pub fn has_token(&self, name: &str, token: &str) -> bool {
        self.all(name)
            .flat_map(|v| v.split(','))
            .any(|t| t.trim_matches([' ', '\t']).eq_ignore_ascii_case(token))
    }

    /// The fields, in order.
    pub fn iter(&self) -> impl Iterator<Item = (&str, &str)> {
        self.0.iter().map(|(n, v)| (n.as_str(), v.as_str()))
    }

    /// The number of fields.
    pub fn len(&self) -> usize {
        self.0.len()
    }

    /// Whether there is none.
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

/// How a message's body is delimited (RFC 9112 section 6.3).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Framing {
    /// No body.
    Empty,
    /// This many bytes.
    Length(u64),
    /// Chunks, then trailer fields.
    Chunked,
    /// Until the connection ends (a response alone).
    UntilClose,
}

/// A request's line and fields.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RequestHead {
    /// The method, `GET`.
    pub method: String,
    /// The request target, `/api/v1/cpcs?x=1`.
    pub target: String,
    /// The fields.
    pub headers: Headers,
}

/// A response's status and fields.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ResponseHead {
    /// The status code.
    pub status: u16,
    /// The reason phrase.
    pub reason: String,
    /// The fields.
    pub headers: Headers,
}

/// Whether `b` may be in a token (RFC 9110 section 5.6.2): a method or
/// a field's name.
pub(crate) fn is_tchar(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(&b)
}

fn is_token(s: &[u8]) -> bool {
    !s.is_empty() && s.iter().all(|&b| is_tchar(b))
}

/// Whether `b` may be in a field's value: tab, space, the visible
/// characters, and the bytes above X'7F' (of UTF-8 as checked).
fn is_value_byte(b: u8) -> bool {
    b == b'\t' || (b' '..=b'~').contains(&b) || b >= 0x80
}

fn framing_of(headers: &Headers) -> Result<Option<Framing>, Error> {
    let codings = headers.count("transfer-encoding");
    let lengths = headers.count("content-length");
    if codings > 0 && lengths > 0 {
        return Err(Error::Malformed(
            "both Content-Length and Transfer-Encoding",
        ));
    }
    if codings > 1 {
        return Err(Error::Malformed("Transfer-Encoding repeated"));
    }
    if let Some(field) = headers.get("transfer-encoding") {
        // A list: empty elements are ignored (RFC 9110 section 5.6.1).
        let codings: Vec<&str> = field
            .split(',')
            .map(str::trim)
            .filter(|c| !c.is_empty())
            .collect();
        let Some((last, before)) = codings.split_last() else {
            return Err(Error::Malformed("an empty Transfer-Encoding"));
        };
        if !last.eq_ignore_ascii_case("chunked") {
            return Err(Error::Malformed(
                "a transfer coding not ending with chunked",
            ));
        }
        if before.iter().any(|c| c.eq_ignore_ascii_case("chunked")) {
            return Err(Error::Malformed("chunked applied twice"));
        }
        return if before.is_empty() {
            Ok(Some(Framing::Chunked))
        } else {
            Err(Error::Coding)
        };
    }
    if lengths > 1 {
        return Err(Error::Malformed("Content-Length repeated"));
    }
    match headers.get("content-length") {
        None => Ok(None),
        Some(v) if !v.is_empty() && v.len() <= 19 && v.bytes().all(|b| b.is_ascii_digit()) => {
            Ok(Some(Framing::Length(v.parse().expect("19 digits fit"))))
        }
        Some(_) => Err(Error::Malformed("a Content-Length that is not a number")),
    }
}

impl RequestHead {
    /// A request with no fields.
    pub fn new(method: impl Into<String>, target: impl Into<String>) -> Self {
        Self {
            method: method.into(),
            target: target.into(),
            headers: Headers::new(),
        }
    }

    /// How its body is delimited: without `Content-Length` or
    /// `Transfer-Encoding`, none.
    pub fn framing(&self) -> Result<Framing, Error> {
        Ok(framing_of(&self.headers)?.unwrap_or(Framing::Empty))
    }

    /// Whether the client waits for `100 Continue` before it sends the
    /// body; [`Error::Expectation`] for another expectation (417).
    pub fn expects_continue(&self) -> Result<bool, Error> {
        match self.headers.count("expect") {
            0 => Ok(false),
            1 if self
                .headers
                .get("expect")
                .is_some_and(|v| v.eq_ignore_ascii_case("100-continue")) =>
            {
                Ok(true)
            }
            _ => Err(Error::Expectation),
        }
    }

    /// Whether the connection stays open after the response.
    pub fn keep_alive(&self) -> bool {
        !self.headers.has_token("connection", "close")
    }
}

impl ResponseHead {
    /// A response with its status's reason phrase and no fields.
    pub fn new(status: u16) -> Self {
        Self {
            status,
            reason: reason(status).into(),
            headers: Headers::new(),
        }
    }

    /// How its body is delimited, as an answer to a request of `method`.
    pub fn framing(&self, method: &str) -> Result<Framing, Error> {
        if method == "HEAD" || matches!(self.status, 100..=199 | 204 | 304) {
            return Ok(Framing::Empty);
        }
        Ok(framing_of(&self.headers)?.unwrap_or(Framing::UntilClose))
    }

    /// Whether the connection stays open after it.
    pub fn keep_alive(&self) -> bool {
        !self.headers.has_token("connection", "close")
    }
}

/// The reason phrase of the statuses the SE sends (RFC 9110 section 15);
/// empty for another.
pub fn reason(status: u16) -> &'static str {
    match status {
        100 => "Continue",
        101 => "Switching Protocols",
        200 => "OK",
        201 => "Created",
        202 => "Accepted",
        204 => "No Content",
        304 => "Not Modified",
        400 => "Bad Request",
        401 => "Unauthorized",
        403 => "Forbidden",
        404 => "Not Found",
        405 => "Method Not Allowed",
        406 => "Not Acceptable",
        409 => "Conflict",
        410 => "Gone",
        412 => "Precondition Failed",
        413 => "Content Too Large",
        414 => "URI Too Long",
        415 => "Unsupported Media Type",
        417 => "Expectation Failed",
        421 => "Misdirected Request",
        422 => "Unprocessable Content",
        426 => "Upgrade Required",
        428 => "Precondition Required",
        431 => "Request Header Fields Too Large",
        500 => "Internal Server Error",
        501 => "Not Implemented",
        503 => "Service Unavailable",
        505 => "HTTP Version Not Supported",
        _ => "",
    }
}

/// Reads a line ended by CRLF into `line`, without the CRLF: at most
/// `max` bytes before it, else `too_long`. `false` where the stream ends
/// before the line's first byte. The line never holds more than `max`
/// and 2 bytes.
pub(crate) fn read_line<R: BufRead>(
    r: &mut R,
    max: usize,
    line: &mut Vec<u8>,
    too_long: fn() -> Error,
) -> Result<bool, Error> {
    line.clear();
    loop {
        let available = match r.fill_buf() {
            Ok(b) => b,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(Error::Io(e)),
        };
        if available.is_empty() {
            return if line.is_empty() {
                Ok(false)
            } else {
                Err(Error::Truncated)
            };
        }
        let (take, ended) = match available.iter().position(|&b| b == b'\n') {
            Some(i) => (i + 1, true),
            None => (available.len(), false),
        };
        if line.len() + take > max + 2 {
            return Err(too_long());
        }
        line.extend_from_slice(&available[..take]);
        r.consume(take);
        if ended {
            line.pop();
            if line.pop() != Some(b'\r') {
                return Err(Error::Malformed("a line not ended by CRLF"));
            }
            if line.len() > max {
                return Err(too_long());
            }
            if line.contains(&b'\r') {
                return Err(Error::Malformed("a CR within a line"));
            }
            return Ok(true);
        }
    }
}

/// Reads header or trailer fields up to the empty line, within the
/// limits.
pub(crate) fn read_fields<R: BufRead>(r: &mut R, limits: &Limits) -> Result<Headers, Error> {
    let mut headers = Headers::new();
    let mut budget = limits.fields;
    let mut line = Vec::new();
    loop {
        if budget < 2 {
            return Err(Error::FieldsTooLarge);
        }
        if !read_line(r, budget - 2, &mut line, || Error::FieldsTooLarge)? {
            return Err(Error::Truncated);
        }
        budget -= line.len() + 2;
        if line.is_empty() {
            return Ok(headers);
        }
        if headers.len() == limits.count {
            return Err(Error::FieldsTooLarge);
        }
        if matches!(line[0], b' ' | b'\t') {
            return Err(Error::Malformed("a folded header field"));
        }
        let colon = line
            .iter()
            .position(|&b| b == b':')
            .ok_or(Error::Malformed("a header field without a colon"))?;
        if !is_token(&line[..colon]) {
            return Err(Error::Malformed("a header field's name"));
        }
        let value = line[colon + 1..].trim_ascii();
        if !value.iter().all(|&b| is_value_byte(b)) {
            return Err(Error::Malformed("a header field's value"));
        }
        let value = std::str::from_utf8(value)
            .map_err(|_| Error::Malformed("a header field's value not UTF-8"))?;
        let name = std::str::from_utf8(&line[..colon]).expect("a token is ASCII");
        headers.0.push((name.to_owned(), value.to_owned()));
    }
}

fn version(v: &[u8]) -> Result<(), Error> {
    if v == b"HTTP/1.1" {
        return Ok(());
    }
    match v {
        [b'H', b'T', b'T', b'P', b'/', a, b'.', b] if a.is_ascii_digit() && b.is_ascii_digit() => {
            Err(Error::Version)
        }
        _ => Err(Error::Malformed("not an HTTP version")),
    }
}

/// Reads a request's head. Empty lines before the request line are
/// ignored, a few (RFC 9112 section 2.2). [`Error::Closed`] where the
/// connection ends before a request. The target is taken in any of its
/// forms, as a server must take the absolute form (section 3.2.2);
/// which it serves is the server's, and the SE routes the origin form
/// alone (`/api/...`, 400 otherwise).
pub fn read_request_head<R: BufRead>(r: &mut R, limits: &Limits) -> Result<RequestHead, Error> {
    let mut line = Vec::new();
    let mut empty = 0;
    loop {
        if !read_line(r, limits.line, &mut line, || Error::UriTooLong)? {
            return Err(Error::Closed);
        }
        if !line.is_empty() {
            break;
        }
        empty += 1;
        if empty > 4 {
            return Err(Error::Malformed("empty lines before the request line"));
        }
    }
    let mut parts = line.split(|&b| b == b' ');
    let (Some(method), Some(target), Some(v), None) =
        (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        return Err(Error::Malformed("a request line not of three parts"));
    };
    if !is_token(method) {
        return Err(Error::Malformed("a method"));
    }
    if target.is_empty() || !target.iter().all(|&b| (b'!'..=b'~').contains(&b)) {
        return Err(Error::Malformed("a request target"));
    }
    version(v)?;
    let head = RequestHead {
        method: String::from_utf8(method.to_vec()).expect("a token is ASCII"),
        target: String::from_utf8(target.to_vec()).expect("checked ASCII"),
        headers: read_fields(r, limits)?,
    };
    head.framing()?;
    // A Host missing, repeated or not a host and port is 400 (RFC 9112
    // section 3.2); whether it names the server is the server's (421).
    match (head.headers.count("host"), head.headers.get("host")) {
        (1, Some(host)) if crate::host::split(host).is_some() => Ok(head),
        (1, _) => Err(Error::Malformed("a Host that is not a host and port")),
        _ => Err(Error::Malformed("Host missing or repeated")),
    }
}

/// Reads a response's head; [`Error::Closed`] where the connection ends
/// before one.
pub fn read_response_head<R: BufRead>(r: &mut R, limits: &Limits) -> Result<ResponseHead, Error> {
    let mut line = Vec::new();
    if !read_line(r, limits.line, &mut line, || {
        Error::Malformed("a status line too long")
    })? {
        return Err(Error::Closed);
    }
    let (Some(v), Some(b' '), Some(code), Some(b' ')) =
        (line.get(..8), line.get(8), line.get(9..12), line.get(12))
    else {
        return Err(Error::Malformed("a status line"));
    };
    version(v)?;
    if !code.iter().all(u8::is_ascii_digit) || code[0] == b'0' || code[0] > b'5' {
        return Err(Error::Malformed("a status code"));
    }
    let reason = &line[13..];
    if !reason.iter().all(|&b| is_value_byte(b)) {
        return Err(Error::Malformed("a reason phrase"));
    }
    let head = ResponseHead {
        status: std::str::from_utf8(code)
            .expect("digits")
            .parse()
            .expect("three digits"),
        reason: String::from_utf8(reason.to_vec())
            .map_err(|_| Error::Malformed("a reason phrase not UTF-8"))?,
        headers: read_fields(r, limits)?,
    };
    framing_of(&head.headers)?;
    Ok(head)
}

fn invalid(what: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, format!("not sent: {what}"))
}

fn put_fields(out: &mut Vec<u8>, headers: &Headers) -> io::Result<()> {
    for (name, value) in headers.iter() {
        if !is_token(name.as_bytes()) {
            return Err(invalid("a header field's name"));
        }
        if !value.bytes().all(is_value_byte) || value.trim_ascii() != value {
            return Err(invalid("a header field's value"));
        }
        out.extend_from_slice(name.as_bytes());
        out.extend_from_slice(b": ");
        out.extend_from_slice(value.as_bytes());
        out.extend_from_slice(b"\r\n");
    }
    out.extend_from_slice(b"\r\n");
    Ok(())
}

/// Writes a request's head in one write; what this codec would refuse
/// to read is not sent (`InvalidInput`).
pub fn write_request_head<W: Write>(w: &mut W, head: &RequestHead) -> io::Result<()> {
    if !is_token(head.method.as_bytes()) {
        return Err(invalid("a method"));
    }
    if head.target.is_empty() || !head.target.bytes().all(|b| (b'!'..=b'~').contains(&b)) {
        return Err(invalid("a request target"));
    }
    let mut out = Vec::with_capacity(256);
    out.extend_from_slice(head.method.as_bytes());
    out.push(b' ');
    out.extend_from_slice(head.target.as_bytes());
    out.extend_from_slice(b" HTTP/1.1\r\n");
    put_fields(&mut out, &head.headers)?;
    w.write_all(&out)
}

/// Writes a response's head in one write; what this codec would refuse
/// to read is not sent (`InvalidInput`).
pub fn write_response_head<W: Write>(w: &mut W, head: &ResponseHead) -> io::Result<()> {
    if !(100..=599).contains(&head.status) {
        return Err(invalid("a status code"));
    }
    if !head.reason.bytes().all(is_value_byte) {
        return Err(invalid("a reason phrase"));
    }
    let mut out = Vec::with_capacity(256);
    out.extend_from_slice(format!("HTTP/1.1 {} {}\r\n", head.status, head.reason).as_bytes());
    put_fields(&mut out, &head.headers)?;
    w.write_all(&out)
}

/// Writes `100 Continue` (RFC 9110 section 10.1.1).
pub fn write_continue<W: Write>(w: &mut W) -> io::Result<()> {
    w.write_all(b"HTTP/1.1 100 Continue\r\n\r\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn request(text: &str) -> Result<RequestHead, Error> {
        read_request_head(&mut text.as_bytes(), &Limits::DEFAULT)
    }

    fn status(text: &str) -> Option<u16> {
        request(text).err().and_then(|e| e.status())
    }

    #[test]
    fn a_request_head_is_read() {
        let head = request(
            "\r\nPOST /api/v1/cpcs/C/images/C/load?x=1 HTTP/1.1\r\nHost: 127.0.0.1:9950\r\n\
             Content-Type:application/json\r\nContent-Length: 12\r\nX-A:  b c \t\r\n\r\nrest",
        )
        .unwrap();
        assert_eq!(head.method, "POST");
        assert_eq!(head.target, "/api/v1/cpcs/C/images/C/load?x=1");
        assert_eq!(head.headers.get("content-type"), Some("application/json"));
        assert_eq!(head.headers.get("X-a"), Some("b c"));
        assert_eq!(head.framing().unwrap(), Framing::Length(12));
        assert!(head.keep_alive());
        assert!(!head.expects_continue().unwrap());
    }

    #[test]
    fn what_is_refused_and_with_which_status() {
        let ok = "GET / HTTP/1.1\r\nHost: h\r\n";
        for (text, code) in [
            ("GET / HTTP/1.0\r\nHost: h\r\n\r\n", 505),
            ("GET / HTTP/2.0\r\nHost: h\r\n\r\n", 505),
            ("GET / HTTX/1.1\r\nHost: h\r\n\r\n", 400),
            ("GET /  HTTP/1.1\r\nHost: h\r\n\r\n", 400),
            ("GET / HTTP/1.1\nHost: h\r\n\r\n", 400),
            ("GET / HTTP/1.1\r\nHost: h\n\r\n", 400),
            ("GET / HTTP/1.1\r\nHost: h\r\n x\r\n\r\n", 400),
            ("GET / HTTP/1.1\r\nHost : h\r\n\r\n", 400),
            ("GET / HTTP/1.1\r\nHost: h\rx\r\n\r\n", 400),
            ("GET / HTTP/1.1\r\n\r\n", 400),
            ("GET / HTTP/1.1\r\nHost: a\r\nHost: b\r\n\r\n", 400),
            ("G(T / HTTP/1.1\r\nHost: h\r\n\r\n", 400),
            ("GET /\x7f HTTP/1.1\r\nHost: h\r\n\r\n", 400),
            ("GET / HTTP/1.1\r\nHost: h\x01\r\n\r\n", 400),
            ("GET / HTTP/1.1\r\nHost: h\r\n", 400),
        ] {
            assert_eq!(status(text), Some(code), "{text:?}");
        }
        for (fields, code) in [
            ("Content-Length: 1\r\nTransfer-Encoding: chunked\r\n", 400),
            ("Content-Length: 1\r\nContent-Length: 1\r\n", 400),
            ("Content-Length: 1, 1\r\n", 400),
            ("Content-Length: -1\r\n", 400),
            ("Content-Length: 99999999999999999999\r\n", 400),
            ("Transfer-Encoding: gzip, chunked\r\n", 501),
            ("Transfer-Encoding: gzip,chunked\r\n", 501),
            ("Transfer-Encoding: chunked, gzip\r\n", 400),
            ("Transfer-Encoding: gzip\r\n", 400),
            ("Transfer-Encoding: identity\r\n", 400),
            ("Transfer-Encoding: chunked, chunked\r\n", 400),
            ("Transfer-Encoding: chunked;x=1\r\n", 400),
            ("Transfer-Encoding: ,\r\n", 400),
            (
                "Transfer-Encoding: chunked\r\nTransfer-Encoding: chunked\r\n",
                400,
            ),
        ] {
            assert_eq!(
                status(&format!("{ok}{fields}\r\n")),
                Some(code),
                "{fields:?}"
            );
        }
        for coding in ["Chunked", ", chunked", "chunked ,"] {
            let head = request(&format!("{ok}Transfer-Encoding: {coding}\r\n\r\n")).unwrap();
            assert!(matches!(head.framing(), Ok(Framing::Chunked)), "{coding}");
        }
        for host in [
            "[::1",
            "127.0.0.1:+9950",
            ":9950",
            "",
            "a b",
            "a/b",
            "h:65536",
            "[x]",
        ] {
            let text = format!("GET / HTTP/1.1\r\nHost: {host}\r\n\r\n");
            assert_eq!(status(&text), Some(400), "{host:?}");
        }
        for host in ["evil.example", "[::1]:9950", "se.lab:1", "a%41b", "h:"] {
            request(&format!("GET / HTTP/1.1\r\nHost: {host}\r\n\r\n")).unwrap();
        }
        let head = request(&format!("{ok}Expect: 100-Continue\r\n\r\n")).unwrap();
        assert!(head.expects_continue().unwrap());
        let head = request(&format!("{ok}Expect: x\r\n\r\n")).unwrap();
        assert_eq!(head.expects_continue().unwrap_err().status(), Some(417));
        assert!(matches!(request(""), Err(Error::Closed)));
        assert!(matches!(request("GET / HT"), Err(Error::Truncated)));
    }

    #[test]
    fn the_limits_hold() {
        let l = Limits::DEFAULT;
        let target = "/".repeat(l.line - "GET  HTTP/1.1".len());
        assert!(request(&format!("GET {target} HTTP/1.1\r\nHost: h\r\n\r\n")).is_ok());
        assert_eq!(
            status(&format!("GET {target}/ HTTP/1.1\r\nHost: h\r\n\r\n")),
            Some(414)
        );
        let many: String = (0..l.count - 1).map(|i| format!("X-{i}: v\r\n")).collect();
        assert!(request(&format!("GET / HTTP/1.1\r\nHost: h\r\n{many}\r\n")).is_ok());
        assert_eq!(
            status(&format!("GET / HTTP/1.1\r\nHost: h\r\n{many}X: v\r\n\r\n")),
            Some(431)
        );
        let big = "v".repeat(l.fields);
        assert_eq!(
            status(&format!("GET / HTTP/1.1\r\nHost: h\r\nX: {big}\r\n\r\n")),
            Some(431)
        );
        // Exactly the limit: "Host: h\r\n" and the empty line included.
        let fill = "v".repeat(l.fields - "Host: h\r\nX: \r\n\r\n".len());
        assert!(request(&format!("GET / HTTP/1.1\r\nHost: h\r\nX: {fill}\r\n\r\n")).is_ok());
        let fill = fill + "v";
        assert_eq!(
            status(&format!("GET / HTTP/1.1\r\nHost: h\r\nX: {fill}\r\n\r\n")),
            Some(431)
        );
    }

    #[test]
    fn a_response_head_is_read_and_its_framing_follows_status_and_method() {
        let read = |t: &str| read_response_head(&mut t.as_bytes(), &Limits::DEFAULT);
        let head = read("HTTP/1.1 200 OK\r\nContent-Length: 3\r\n\r\n").unwrap();
        assert_eq!((head.status, head.reason.as_str()), (200, "OK"));
        assert_eq!(head.framing("GET").unwrap(), Framing::Length(3));
        assert_eq!(head.framing("HEAD").unwrap(), Framing::Empty);
        let head = read("HTTP/1.1 204 \r\n\r\n").unwrap();
        assert_eq!(head.framing("GET").unwrap(), Framing::Empty);
        let head = read("HTTP/1.1 500 \r\nConnection: close\r\n\r\n").unwrap();
        assert_eq!(head.framing("GET").unwrap(), Framing::UntilClose);
        assert!(!head.keep_alive());
        for bad in [
            "HTTP/1.1 200\r\n\r\n",
            "HTTP/1.1 600 X\r\n\r\n",
            "HTTP/1.1 099 X\r\n\r\n",
            "HTTP/1.1 2x0 X\r\n\r\n",
            "HTTP/1.1 200 OK\r\nContent-Length: 1\r\nTransfer-Encoding: chunked\r\n\r\n",
        ] {
            assert!(read(bad).is_err(), "{bad:?}");
        }
        assert!(matches!(
            read("HTTP/1.0 200 OK\r\n\r\n"),
            Err(Error::Version)
        ));
    }

    #[test]
    fn what_is_written_is_read_back() {
        let mut head = RequestHead::new("PUT", "/api/v1/x?a=%20");
        head.headers
            .add("Host", "localhost:9950")
            .add("Content-Length", "0")
            .add("Ferrite-Acting-User", "Jörg");
        let mut out = Vec::new();
        write_request_head(&mut out, &head).unwrap();
        assert_eq!(
            read_request_head(&mut out.as_slice(), &Limits::DEFAULT).unwrap(),
            head
        );
        let mut response = ResponseHead::new(422);
        response
            .headers
            .add("Content-Type", "application/problem+json");
        let mut out = Vec::new();
        write_response_head(&mut out, &response).unwrap();
        assert_eq!(
            read_response_head(&mut out.as_slice(), &Limits::DEFAULT).unwrap(),
            response
        );
        let mut out = Vec::new();
        write_continue(&mut out).unwrap();
        assert_eq!(
            read_response_head(&mut out.as_slice(), &Limits::DEFAULT)
                .unwrap()
                .status,
            100
        );
    }

    #[test]
    fn what_could_not_be_read_is_not_written() {
        let mut out = Vec::new();
        let mut head = RequestHead::new("GET", "/");
        head.headers.add("X", "a\r\nInjected: 1");
        assert!(write_request_head(&mut out, &head).is_err());
        let mut head = RequestHead::new("GET", "/ x");
        head.headers.add("Host", "h");
        assert!(write_request_head(&mut out, &head).is_err());
        let mut head = RequestHead::new("GET", "/");
        head.headers.add("Bad Name", "v");
        assert!(write_request_head(&mut out, &head).is_err());
        assert!(write_response_head(&mut out, &ResponseHead::new(99)).is_err());
        assert!(out.is_empty());
    }
}
