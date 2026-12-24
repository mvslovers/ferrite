//! Message bodies (RFC 9112 sections 6 and 7): read by their framing,
//! written chunked.
//!
//! A [`BodyReader`] reads one body from the connection's reader and
//! leaves it at the next message, so that a connection can be kept
//! alive. A body is read whole within [`Limits::body`]
//! ([`BodyReader::read_whole`], JSON) or streamed through `Read` (a media
//! file).

use std::io::{self, BufRead, Read, Write};

use crate::head::{Error, Framing, Headers, Limits, read_fields, read_line};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum State {
    /// The bytes left of a body of known length.
    Length(u64),
    /// At a chunk-size line.
    ChunkSize,
    /// The bytes left of a chunk, then its CRLF.
    ChunkData(u64),
    /// Until the connection ends.
    UntilClose,
    /// Read to its end, trailer fields included.
    Done,
}

/// One message's body, read from the connection's reader: the reader
/// itself, or `&mut` it where the caller keeps it.
pub struct BodyReader<R> {
    r: R,
    state: State,
    /// The bytes of a chunked body's own framing read so far: its
    /// chunk-size lines and CRLFs.
    framing: u64,
    limits: Limits,
    trailers: Headers,
    line: Vec<u8>,
}

/// The size of a chunk-size line (RFC 9112 section 7.1): hexadecimal
/// digits, then nothing or extensions after a `;`, which are ignored.
fn chunk_size(line: &[u8]) -> Result<u64, Error> {
    let digits = line.iter().take_while(|b| b.is_ascii_hexdigit()).count();
    if digits == 0 {
        return Err(Error::Malformed("a chunk size"));
    }
    let rest = &line[digits..];
    if !rest.is_empty() {
        let at = rest.iter().position(|&b| b != b' ' && b != b'\t');
        if at.is_none_or(|i| rest[i] != b';')
            || !rest
                .iter()
                .all(|&b| b == b'\t' || (b' '..=b'~').contains(&b) || b >= 0x80)
        {
            return Err(Error::Malformed("a chunk extension"));
        }
    }
    let significant = line[..digits]
        .iter()
        .position(|&b| b != b'0')
        .map_or(&[][..], |i| &line[i..digits]);
    if significant.len() > 16 {
        return Err(Error::Malformed("a chunk size beyond 64 bits"));
    }
    Ok(significant.iter().fold(0, |n, &b| {
        (n << 4) | u64::from((b as char).to_digit(16).expect("a hex digit"))
    }))
}

impl<R: BufRead> BodyReader<R> {
    /// The body of a message whose framing is `framing`, read from `r`.
    pub fn new(r: R, framing: Framing, limits: &Limits) -> Self {
        Self {
            r,
            state: match framing {
                Framing::Empty => State::Done,
                Framing::Length(n) => State::Length(n),
                Framing::Chunked => State::ChunkSize,
                Framing::UntilClose => State::UntilClose,
            },
            framing: 0,
            limits: *limits,
            trailers: Headers::new(),
            line: Vec::new(),
        }
    }

    /// Whether the body has been read to its end, and the reader stands
    /// at the next message.
    pub fn is_done(&self) -> bool {
        matches!(self.state, State::Done | State::Length(0))
    }

    /// The trailer fields of a chunked body, once read to its end. A
    /// server ignores them: they are not merged into the header (RFC 9110
    /// section 6.5.1).
    pub fn trailers(&self) -> &Headers {
        &self.trailers
    }

    /// The connection's reader, at the next message once the body
    /// [`is_done`](Self::is_done).
    pub fn into_inner(self) -> R {
        self.r
    }

    /// The rest of the body, at most [`Limits::body`] bytes, and at most
    /// as many bytes of a chunked body's framing: [`Error::TooLarge`]
    /// beyond, before a byte is read where the length is known.
    pub fn read_whole(&mut self) -> Result<Vec<u8>, Error> {
        let limit = self.limits.body;
        if matches!(self.state, State::Length(n) if n > limit as u64) {
            return Err(Error::TooLarge);
        }
        let mut out = Vec::new();
        let mut buf = [0; 8192];
        loop {
            let n = self.read_some(&mut buf)?;
            if n == 0 {
                return Ok(out);
            }
            if out.len() + n > limit || self.framing > limit as u64 {
                return Err(Error::TooLarge);
            }
            out.extend_from_slice(&buf[..n]);
        }
    }

    /// Reads the rest of the body and drops it, so that the connection
    /// can serve the next message: `false`, with the body not at its end,
    /// where more than `max` bytes are left, or a chunked body's framing
    /// passes `max` bytes; the connection is then to be closed.
    pub fn skip(&mut self, max: u64) -> Result<bool, Error> {
        let mut buf = [0; 8192];
        let mut skipped = 0u64;
        loop {
            let n = self.read_some(&mut buf)?;
            if n == 0 {
                return Ok(true);
            }
            skipped += n as u64;
            if skipped > max || self.framing > max {
                return Ok(false);
            }
        }
    }

    /// Copies what the reader holds, at most `left` bytes.
    fn copy(&mut self, buf: &mut [u8], left: u64, until_close: bool) -> Result<usize, Error> {
        let available = loop {
            match self.r.fill_buf() {
                Ok(b) => break b,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(e) => return Err(Error::Io(e)),
            }
        };
        if available.is_empty() {
            return if until_close {
                Ok(0)
            } else {
                Err(Error::Truncated)
            };
        }
        let n = available
            .len()
            .min(buf.len())
            .min(usize::try_from(left).unwrap_or(usize::MAX));
        buf[..n].copy_from_slice(&available[..n]);
        self.r.consume(n);
        Ok(n)
    }

    fn read_some(&mut self, buf: &mut [u8]) -> Result<usize, Error> {
        if buf.is_empty() {
            return Ok(0);
        }
        loop {
            match self.state {
                State::Done | State::Length(0) => {
                    self.state = State::Done;
                    return Ok(0);
                }
                State::Length(left) => {
                    let n = self.copy(buf, left, false)?;
                    self.state = State::Length(left - n as u64);
                    return Ok(n);
                }
                State::UntilClose => {
                    let n = self.copy(buf, u64::MAX, true)?;
                    if n == 0 {
                        self.state = State::Done;
                    }
                    return Ok(n);
                }
                State::ChunkSize => {
                    let mut line = std::mem::take(&mut self.line);
                    let read = read_line(&mut self.r, self.limits.chunk_line, &mut line, || {
                        Error::Malformed("a chunk-size line too long")
                    });
                    let size = match read {
                        Ok(true) => {
                            self.framing += line.len() as u64 + 2;
                            chunk_size(&line)
                        }
                        Ok(false) => Err(Error::Truncated),
                        Err(e) => Err(e),
                    };
                    self.line = line;
                    match size? {
                        0 => {
                            self.trailers = read_fields(&mut self.r, &self.limits)?;
                            self.state = State::Done;
                        }
                        n => self.state = State::ChunkData(n),
                    }
                }
                State::ChunkData(0) => {
                    let mut line = std::mem::take(&mut self.line);
                    let read = read_line(&mut self.r, 0, &mut line, || {
                        Error::Malformed("a chunk not ended by CRLF")
                    });
                    self.line = line;
                    if !read? {
                        return Err(Error::Truncated);
                    }
                    self.framing += 2;
                    self.state = State::ChunkSize;
                }
                State::ChunkData(left) => {
                    let n = self.copy(buf, left, false)?;
                    self.state = State::ChunkData(left - n as u64);
                    return Ok(n);
                }
            }
        }
    }
}

impl<R: BufRead> Read for BodyReader<R> {
    /// The body's next bytes; a malformed or truncated body is an error
    /// with the codec's [`Error`] inside ([`Error::in_io`]).
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.read_some(buf).map_err(Error::into_io)
    }
}

/// A body written in chunks: each `write` of bytes is one chunk, in one
/// write to the connection. [`ChunkedWriter::finish`] ends the body; one
/// dropped before leaves it unended, and the peer sees it truncated.
pub struct ChunkedWriter<W: Write> {
    w: W,
}

impl<W: Write> ChunkedWriter<W> {
    /// A body written to `w`, after a head with
    /// `Transfer-Encoding: chunked`.
    pub fn new(w: W) -> Self {
        Self { w }
    }

    /// Ends the body: the last chunk and no trailer fields.
    pub fn finish(mut self) -> io::Result<W> {
        self.w.write_all(b"0\r\n\r\n")?;
        self.w.flush()?;
        Ok(self.w)
    }
}

impl<W: Write> Write for ChunkedWriter<W> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        if buf.is_empty() {
            return Ok(0);
        }
        let mut chunk = Vec::with_capacity(buf.len() + 20);
        chunk.extend_from_slice(format!("{:X}\r\n", buf.len()).as_bytes());
        chunk.extend_from_slice(buf);
        chunk.extend_from_slice(b"\r\n");
        self.w.write_all(&chunk)?;
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        self.w.flush()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn whole(input: &[u8], framing: Framing) -> (Result<Vec<u8>, Error>, Vec<u8>) {
        let mut r = input;
        let body = BodyReader::new(&mut r, framing, &Limits::DEFAULT).read_whole();
        (body, r.to_vec())
    }

    #[test]
    fn an_owned_reader_stands_at_the_next_message_after_its_body() {
        let r = io::Cursor::new(b"3\r\nabc\r\n0\r\n\r\nNEXT".to_vec());
        let mut body = BodyReader::new(r, Framing::Chunked, &Limits::DEFAULT);
        assert_eq!(body.read_whole().unwrap(), b"abc");
        assert!(body.is_done());
        let mut rest = String::new();
        body.into_inner().read_to_string(&mut rest).unwrap();
        assert_eq!(rest, "NEXT");
    }

    #[test]
    fn a_body_of_known_length_leaves_the_next_message() {
        let (body, rest) = whole(b"hello worldGET", Framing::Length(11));
        assert_eq!(
            (body.unwrap(), rest),
            (b"hello world".to_vec(), b"GET".to_vec())
        );
        let (body, rest) = whole(b"GET", Framing::Empty);
        assert_eq!((body.unwrap(), rest), (vec![], b"GET".to_vec()));
        let (body, _) = whole(b"hello", Framing::Length(11));
        assert!(matches!(body, Err(Error::Truncated)));
        let (body, rest) = whole(b"until the end", Framing::UntilClose);
        assert_eq!((body.unwrap(), rest), (b"until the end".to_vec(), vec![]));
    }

    #[test]
    fn a_chunked_body_with_extensions_and_trailers() {
        let input = b"5\r\nhello\r\n06 ; ext=\"a b\"\r\n world\r\n000\r\nX-T: 1\r\n\r\nGET";
        let mut r = &input[..];
        let mut body = BodyReader::new(&mut r, Framing::Chunked, &Limits::DEFAULT);
        assert_eq!(body.read_whole().unwrap(), b"hello world");
        assert!(body.is_done());
        assert_eq!(body.trailers().get("x-t"), Some("1"));
        assert_eq!(r, b"GET");
        let (body, _) = whole(
            b"a\r\n0123456789\r\nA\r\n0123456789\r\n0\r\n\r\n",
            Framing::Chunked,
        );
        assert_eq!(body.unwrap().len(), 20);
        let (body, _) = whole(
            b"000000000000000000000000000001\r\nx\r\n0\r\n\r\n",
            Framing::Chunked,
        );
        assert_eq!(body.unwrap(), b"x");
    }

    #[test]
    fn a_malformed_chunked_body_is_refused() {
        for bad in [
            &b"g\r\n"[..],
            b"5 \r\nhello\r\n0\r\n\r\n",
            b"5x\r\nhello\r\n0\r\n\r\n",
            b"5\r\nhelloX\r\n0\r\n\r\n",
            b"5\nhello\r\n0\r\n\r\n",
            b"5\r\nhello\n0\r\n\r\n",
            // 2 to the 64th: wrapped it would be the last chunk, 0.
            b"10000000000000000\r\n\r\n",
            b"5\r\nhello\r\n0\r\n",
            b"5\r\nhel",
            b"",
            b"0\r\nX-T 1\r\n\r\n",
        ] {
            let (body, _) = whole(bad, Framing::Chunked);
            assert!(body.is_err(), "{:?}", String::from_utf8_lossy(bad));
            assert_eq!(body.unwrap_err().status(), Some(400));
        }
        let long = format!(
            "1;{}\r\nx\r\n0\r\n\r\n",
            "e".repeat(Limits::DEFAULT.chunk_line)
        );
        assert!(whole(long.as_bytes(), Framing::Chunked).0.is_err());
        let fits = format!(
            "1;{}\r\nx\r\n0\r\n\r\n",
            "e".repeat(Limits::DEFAULT.chunk_line - 2)
        );
        assert!(whole(fits.as_bytes(), Framing::Chunked).0.is_ok());
    }

    #[test]
    fn a_body_read_whole_stays_within_its_limit() {
        let limits = Limits {
            body: 10,
            ..Limits::DEFAULT
        };
        let read = |input: &[u8], framing| {
            let mut r = input;
            BodyReader::new(&mut r, framing, &limits).read_whole()
        };
        assert!(read(b"0123456789", Framing::Length(10)).is_ok());
        // Refused before a byte is read: nothing follows the head here.
        assert!(matches!(
            read(b"", Framing::Length(11)),
            Err(Error::TooLarge)
        ));
        assert!(read(b"5\r\n01234\r\n5\r\n56789\r\n0\r\n\r\n", Framing::Chunked).is_ok());
        // Chunks of one byte: the framing passes the limit before the
        // data does.
        let small = b"1\r\nx\r\n".repeat(3);
        assert!(matches!(
            read(&small, Framing::Chunked),
            Err(Error::TooLarge)
        ));
        let mut r = &small[..];
        let mut body = BodyReader::new(&mut r, Framing::Chunked, &limits);
        assert!(!body.skip(10).unwrap());
        let too_large = read(b"5\r\n01234\r\n6\r\n56789A\r\n0\r\n\r\n", Framing::Chunked);
        assert_eq!(too_large.unwrap_err().status(), Some(413));
        assert!(matches!(
            read(&[b'x'; 11], Framing::UntilClose),
            Err(Error::TooLarge)
        ));
    }

    #[test]
    fn what_is_written_in_chunks_is_read_back_and_skipped() {
        let mut w = ChunkedWriter::new(Vec::new());
        w.write_all(b"hello").unwrap();
        w.write_all(b"").unwrap();
        w.write_all(&[b'x'; 300]).unwrap();
        let mut out = w.finish().unwrap();
        assert!(out.starts_with(b"5\r\nhello\r\n12C\r\n"));
        assert!(out.ends_with(b"\r\n0\r\n\r\n"));
        out.extend_from_slice(b"GET");
        let mut r = out.as_slice();
        let mut text = String::new();
        BodyReader::new(&mut r, Framing::Chunked, &Limits::DEFAULT)
            .read_to_string(&mut text)
            .unwrap();
        assert_eq!(text.len(), 305);
        assert_eq!(r, b"GET");
        let mut r = &out[..out.len() - 3];
        let mut body = BodyReader::new(&mut r, Framing::Chunked, &Limits::DEFAULT);
        assert!(!body.skip(100).unwrap());
        assert!(!body.is_done());
        let mut r = &out[..out.len() - 3];
        assert!(
            BodyReader::new(&mut r, Framing::Chunked, &Limits::DEFAULT)
                .skip(305)
                .unwrap()
        );
    }

    #[test]
    fn errors_reach_a_reader_through_io() {
        let mut r = &b"5\r\nhel"[..];
        let mut text = Vec::new();
        let e = BodyReader::new(&mut r, Framing::Chunked, &Limits::DEFAULT)
            .read_to_end(&mut text)
            .unwrap_err();
        assert_eq!(e.kind(), io::ErrorKind::UnexpectedEof);
        assert!(matches!(Error::in_io(&e), Some(Error::Truncated)));
        let mut r = &b"z\r\n"[..];
        let e = BodyReader::new(&mut r, Framing::Chunked, &Limits::DEFAULT)
            .read_to_end(&mut text)
            .unwrap_err();
        assert_eq!(e.kind(), io::ErrorKind::InvalidData);
        assert_eq!(Error::in_io(&e).and_then(Error::status), Some(400));
    }
}
