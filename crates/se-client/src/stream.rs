//! Bodies streamed (D231, D241): a download read as it comes, an
//! upload's body read from the caller's reader as it goes. Neither is
//! held in memory, nor bounded by [`Limits::body`]; the SE bounds an
//! upload itself (413).
//!
//! [`Limits::body`]: ferrite_http::head::Limits::body

use std::io::{self, BufRead, BufReader, Read, Write};
use std::sync::Arc;
use std::time::Instant;
use std::{fmt, mem};

use ferrite_http::body::BodyReader;
use ferrite_http::head::{
    Error as CodecError, Framing, Headers, ResponseHead, read_response_head, write_request_head,
};
use ferrite_se_api::Method;

use crate::client::{Answer, Conn, Failure, final_head, finish, refused, status_error};
use crate::socket::{Patient, PatientWriter, write_counted};
use crate::transport::is_timeout;
use crate::{Client, Error, Options, Request, Response, new_request_id};

/// The most of an upload's body read and written at a time.
const CHUNK: usize = 64 << 10;

/// A download: the answer's status and fields, and its body read through
/// `Read` as it comes. A body cut off or malformed fails a read
/// (`UnexpectedEof`, `InvalidData`), and what was read of it is to be
/// dropped. Read to its end, a download gives its connection back to the
/// client to be kept; dropped before, it ends the connection.
pub struct Download<'a> {
    /// The status: 200, or 304 for an `If-None-Match` that matched.
    pub status: u16,
    /// The fields.
    pub headers: Headers,
    /// The request's `Ferrite-Request-Id`, where the caller chose one.
    pub request_id: Option<String>,
    length: Option<u64>,
    client: &'a Client,
    body: Option<BodyReader<BufReader<Box<dyn Read + Send>>>>,
    /// The connection, its reader in `body`.
    conn: Option<Conn>,
    /// Whether the answer leaves the connection open.
    keep: bool,
}

impl Download<'_> {
    /// `ETag`: the file's version, for the `If-Match` of an upload or a
    /// delete.
    pub fn etag(&self) -> Option<&str> {
        self.headers.get("etag")
    }

    /// The body's length, where the answer gives it (`Content-Length`).
    pub fn length(&self) -> Option<u64> {
        self.length
    }
}

impl Read for Download<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        match self.body.as_mut() {
            Some(body) => body.read(buf),
            None => Ok(0),
        }
    }
}

impl Drop for Download<'_> {
    fn drop(&mut self) {
        // A body read to its end leaves the connection at the next
        // answer; any other ends it.
        if let (Some(body), Some(mut conn)) = (self.body.take(), self.conn.take())
            && self.keep
            && body.is_done()
        {
            conn.reader = body.into_inner();
            if conn.reader.buffer().is_empty() {
                *self.client.idle() = Some(conn);
            }
        }
    }
}

impl fmt::Debug for Download<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Download")
            .field("status", &self.status)
            .field("headers", &self.headers)
            .field("request_id", &self.request_id)
            .field("length", &self.length)
            .finish_non_exhaustive()
    }
}

impl Client {
    /// Sends a GET and streams its answer's body: the [`Download`] reads
    /// it as it comes. The GET goes on the connection kept, as
    /// [`send`](Client::send)'s does. An error status is
    /// [`Error::Status`], its problem read whole.
    pub fn download(&self, request: Request) -> Result<Download<'_>, Error> {
        if request.method != Method::Get || request.body.is_some() {
            return Err(refused("a download is a GET without a body"));
        }
        if let Some(why) = request.refused() {
            return Err(refused(why));
        }
        let request_id = request.request_id.clone();
        let message = self.message(&request, request_id.as_deref())?;
        let (mut conn, head) = self.asked(true, &message, request_id.as_deref())?;
        if head.status >= 400 {
            return Err(status_error(&self.whole(conn, "GET", head)?));
        }
        let status = head.status;
        let framing = head.framing("GET").map_err(|e| Error::Invalid {
            status,
            what: format!("a body that {e}"),
        })?;
        let keep = head.keep_alive() && framing != Framing::UntilClose;
        let reader = mem::replace(&mut conn.reader, BufReader::new(Box::new(io::empty())));
        Ok(Download {
            status,
            headers: head.headers,
            request_id,
            length: match framing {
                Framing::Empty => Some(0),
                Framing::Length(n) => Some(n),
                Framing::Chunked | Framing::UntilClose => None,
            },
            client: self,
            body: Some(BodyReader::new(reader, framing, &self.options().limits)),
            conn: Some(conn),
            keep,
        })
    }

    /// Sends `request`, a PUT or a POST, with a body of `length` bytes of
    /// `content_type` read from `body` as it goes.
    ///
    /// The head goes first, with `Expect: 100-continue`. The SE answers
    /// `100 Continue` once it has checked what needs no body; the client
    /// waits [`continue_wait`](Options::continue_wait) for it, and then
    /// sends the body all the same (RFC 9110 section 10.1.1). A final
    /// answer that comes instead is the answer, and the body is not sent:
    /// a refusal, [`Error::Status`]. A write that fails partway, as when
    /// the SE refuses and closes, is followed by a read of the SE's
    /// answer, which is then the answer; without one, the outcome is
    /// unknown ([`Error::NoAnswer`]). A `body` that fails, or ends before
    /// `length`, ends the connection, and the SE drops what it got as
    /// incomplete: [`Error::NotSent`].
    ///
    /// An upload goes on a connection of its own, which ends with it.
    pub fn upload(
        &self,
        request: Request,
        content_type: &str,
        body: &mut dyn Read,
        length: u64,
    ) -> Result<Response, Error> {
        if request.method == Method::Get || request.body.is_some() {
            return Err(refused(
                "an upload streams its body: not a GET's, nor one given",
            ));
        }
        if let Some(why) = request.refused() {
            return Err(refused(why));
        }
        let options = self.options();
        let request_id = request.request_id.clone().unwrap_or_else(new_request_id);
        let mut head = self.head(&request, Some(&request_id));
        head.headers
            .add("Content-Type", content_type)
            .add("Content-Length", length.to_string());
        if length > 0 {
            head.headers.add("Expect", "100-continue");
        }
        let mut bytes = Vec::new();
        write_request_head(&mut bytes, &head).map_err(Error::NotSent)?;
        // The connection's time-out is the wait for `100 Continue`; past
        // it, a read or a write waits out time-outs until `read_timeout`.
        let wait = options.continue_wait.min(options.read_timeout);
        let c = self.connector().connect(wait).map_err(Error::NotSent)?;
        let _end = End(c.shutdown);
        Upload {
            reader: BufReader::with_capacity(
                16 << 10,
                Patient::new(c.reader, options.read_timeout),
            ),
            writer: PatientWriter::new(c.writer, options.read_timeout),
            options,
            method: request.method,
            request_id,
        }
        .run(&bytes, body, length)
    }
}

/// Ends a connection when dropped.
struct End(Arc<dyn Fn() + Send + Sync>);

impl Drop for End {
    fn drop(&mut self) {
        (self.0)();
    }
}

/// An upload on its connection.
struct Upload<'a> {
    reader: BufReader<Patient>,
    writer: PatientWriter,
    options: &'a Options,
    method: Method,
    request_id: String,
}

/// Why a body was not sent whole.
enum Partway {
    /// The caller's reader failed, or ended before the length.
    Source(io::Error),
    /// The connection.
    Write(io::Error),
}

impl Upload<'_> {
    fn run(mut self, head: &[u8], body: &mut dyn Read, length: u64) -> Result<Response, Error> {
        write_counted(&mut self.writer, head).map_err(|(sent, e)| {
            if sent == 0 {
                Error::NotSent(e)
            } else {
                self.no_answer(e)
            }
        })?;
        if length > 0
            && let Some(head) = self.interim()?
        {
            // A final answer before the body: the body is not sent.
            return self.answer(head);
        }
        match send_body(&mut self.writer, body, length) {
            Ok(()) => {}
            Err(Partway::Source(e)) => return Err(Error::NotSent(e)),
            Err(Partway::Write(e)) => {
                // The SE may have refused partway and closed: its
                // answer, where it came, is the answer.
                return match self.final_head() {
                    Ok(head) => self.answer(head),
                    Err(Failure::Invalid(status, what)) => Err(Error::Invalid { status, what }),
                    Err(_) => Err(self.no_answer(e)),
                };
            }
        }
        match self.final_head() {
            Ok(head) => self.answer(head),
            Err(Failure::Invalid(status, what)) => Err(Error::Invalid { status, what }),
            Err(Failure::NotSent(e) | Failure::NoAnswer(e)) => Err(self.no_answer(e)),
        }
    }

    /// Waits for `100 Continue` as long as the connection's time-out:
    /// `None` where it came, or nothing did; the final answer's head
    /// where one came instead.
    fn interim(&mut self) -> Result<Option<ResponseHead>, Error> {
        self.reader.get_mut().within = false;
        let first = self.reader.fill_buf().map(|b| b.is_empty());
        // Once a byte came, the head is read whole.
        self.reader.get_mut().within = true;
        match first {
            Ok(false) => {}
            Ok(true) => return Err(self.no_answer(io::ErrorKind::UnexpectedEof.into())),
            Err(e) if is_timeout(&e) => return Ok(None),
            Err(e) => return Err(self.no_answer(e)),
        }
        loop {
            let head = read_response_head(&mut self.reader, &self.options.limits)
                .map_err(|e| self.no_answer(e.into_io()))?;
            match head.status {
                100 => return Ok(None),
                101 => {
                    return Err(Error::Invalid {
                        status: 101,
                        what: "an upgrade not asked for".into(),
                    });
                }
                102..=199 => {}
                _ => return Ok(Some(head)),
            }
        }
    }

    /// The final answer's head once the body is sent, a `100 Continue`
    /// that came late skipped: the SE may be silent `read_timeout` from
    /// now.
    fn final_head(&mut self) -> Result<ResponseHead, Failure> {
        let patient = self.reader.get_mut();
        patient.within = true;
        patient.heard = Instant::now();
        final_head(&mut self.reader, self.options)
    }

    /// The answer whose head is read, its body read whole within the
    /// limits.
    fn answer(&mut self, head: ResponseHead) -> Result<Response, Error> {
        let status = head.status;
        let invalid = |e: CodecError| Error::Invalid {
            status,
            what: format!("a body that {e}"),
        };
        let framing = head.framing(self.method.as_str()).map_err(invalid)?;
        let body = BodyReader::new(&mut self.reader, framing, &self.options.limits)
            .read_whole()
            .map_err(invalid)?;
        finish(
            Answer {
                status,
                headers: head.headers,
                body,
            },
            Some(self.request_id.clone()),
        )
    }

    fn no_answer(&self, cause: io::Error) -> Error {
        Error::NoAnswer {
            request_id: Some(self.request_id.clone()),
            cause,
        }
    }
}

/// `length` bytes of `body` written to `w`.
fn send_body(w: &mut dyn Write, body: &mut dyn Read, length: u64) -> Result<(), Partway> {
    let mut buf = vec![0; usize::try_from(length).map_or(CHUNK, |n| n.min(CHUNK))];
    let mut sent = 0;
    while sent < length {
        let want = usize::try_from(length - sent).map_or(buf.len(), |n| n.min(buf.len()));
        let n = match body.read(&mut buf[..want]) {
            Ok(0) => {
                return Err(Partway::Source(io::Error::new(
                    io::ErrorKind::UnexpectedEof,
                    format!("the body ended after {sent} of {length} bytes"),
                )));
            }
            Ok(n) => n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(Partway::Source(e)),
        };
        w.write_all(&buf[..n]).map_err(Partway::Write)?;
        sent += n as u64;
    }
    w.flush().map_err(Partway::Write)
}
