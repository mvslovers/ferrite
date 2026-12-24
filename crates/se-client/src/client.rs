//! Requests on a connection kept alive.

use std::io::{self, BufReader, Read, Write};
use std::sync::{Arc, Mutex, MutexGuard};

use ferrite_http::body::BodyReader;
use ferrite_http::head::{
    Error as CodecError, Framing, RequestHead, ResponseHead, read_response_head, write_request_head,
};
use ferrite_se_api::{
    ACTING_USER, API, Host, Method, PROBLEM_JSON, Problem, REQUEST_ID, Topic, V1, Version,
};
use serde::de::DeserializeOwned;

use crate::events::{Events, Item};
use crate::request::{Request, Response};
use crate::transport::Connect;
use crate::tunnel::Tunnel;
use crate::{Error, Options, new_request_id};

/// A connection, its reader buffered.
pub(crate) struct Conn {
    pub(crate) reader: BufReader<Box<dyn Read + Send>>,
    pub(crate) writer: Box<dyn Write + Send>,
    pub(crate) shutdown: Arc<dyn Fn() + Send + Sync>,
}

/// How an exchange on a connection failed.
pub(crate) enum Failure {
    /// Before the request's first byte left.
    NotSent(io::Error),
    /// After it, before the answer's head was read whole.
    NoAnswer(io::Error),
    /// After the answer's head: its status, and what is wrong.
    Invalid(u16, String),
}

/// A client of one SE. Requests go on one connection kept alive between
/// them; one sent while another waits opens a connection of its own,
/// and the connection kept is the last one free.
pub struct Client {
    connect: Arc<dyn Connect>,
    options: Options,
    idle: Mutex<Option<Conn>>,
}

impl Client {
    /// A client of the SE that `connect` reaches.
    pub fn new(connect: Arc<dyn Connect>, options: Options) -> Self {
        Self {
            connect,
            options,
            idle: Mutex::new(None),
        }
    }

    /// The options.
    pub fn options(&self) -> &Options {
        &self.options
    }

    /// How the client reaches its SE.
    pub fn connector(&self) -> &Arc<dyn Connect> {
        &self.connect
    }

    pub(crate) fn idle(&self) -> MutexGuard<'_, Option<Conn>> {
        // A connection taken or put back cannot be left half-changed.
        self.idle.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// A new connection.
    pub(crate) fn open(&self) -> io::Result<Conn> {
        let c = self.connect.connect(self.options.read_timeout)?;
        Ok(Conn {
            reader: BufReader::with_capacity(16 << 10, c.reader),
            writer: c.writer,
            shutdown: c.shutdown,
        })
    }

    /// Sends a request and reads its answer. An error status is
    /// [`Error::Status`]; 1xx answers before the final one are skipped.
    pub fn send(&self, request: Request) -> Result<Response, Error> {
        if let Some(why) = request.refused() {
            return Err(refused(why));
        }
        let get = request.method == Method::Get;
        let request_id = match (&request.request_id, get) {
            (Some(id), _) => Some(id.clone()),
            (None, true) => None,
            (None, false) => Some(new_request_id()),
        };
        let message = self.message(&request, request_id.as_deref())?;
        let (conn, head) = self.asked(get, &message, request_id.as_deref())?;
        let answer = self.whole(conn, request.method.as_str(), head)?;
        finish(answer, request_id)
    }

    /// A GET of JSON.
    pub fn get<T: DeserializeOwned>(&self, target: &str) -> Result<T, Error> {
        self.send(Request::get(target))?.json()
    }

    /// Opens the event stream for `topics`, on a thread of its own that
    /// hands each [`Item`] to `sink`. The stream is opened again whenever
    /// it is lost, until [`Events::close`].
    pub fn events(
        &self,
        topics: Vec<Topic>,
        sink: impl FnMut(Item) + Send + 'static,
    ) -> io::Result<Events> {
        Events::open(
            self.connect.clone(),
            self.options.clone(),
            topics,
            None,
            Box::new(sink),
        )
    }

    /// As [`Client::events`], resumed after the event `since` of the SE
    /// instance `instance`, as a stream opened again resumes: the SE
    /// sends the events after it, or a `gap` where it cannot ([`Item::Gap`]
    /// for another instance, or events no longer kept). The first
    /// [`Item::Subscribed`] does not ask for the state to be read.
    pub fn events_since(
        &self,
        topics: Vec<Topic>,
        instance: &str,
        since: u64,
        sink: impl FnMut(Item) + Send + 'static,
    ) -> io::Result<Events> {
        Events::open(
            self.connect.clone(),
            self.options.clone(),
            topics,
            Some((instance.to_owned(), since)),
            Box::new(sink),
        )
    }

    /// Opens a TN3270 session through the SE with `cpc`'s TN3270
    /// server (`tn3270Tunnel`). The client names its LU in its own
    /// negotiation, TN3270E's CONNECT or `@` in the terminal type, as on
    /// the TN3270 port (D241 Q2).
    pub fn tn3270(&self, cpc: &str) -> Result<Tunnel, Error> {
        Tunnel::open(&*self.connect, &self.options, cpc)
    }

    /// `GET /api/version`: the major versions the SE serves, and its
    /// instance.
    pub fn version(&self) -> Result<Version, Error> {
        self.get(&format!("{API}/version"))
    }

    /// `GET /api/v1/host`: the host the SE runs on (D249 Q5).
    pub fn host(&self) -> Result<Host, Error> {
        self.get(&format!("{V1}/host"))
    }

    /// The request's head, its framing aside.
    pub(crate) fn head(&self, request: &Request, request_id: Option<&str>) -> RequestHead {
        let mut head = RequestHead::new(request.method.as_str(), request.target.clone());
        head.headers.add("Host", self.connect.host());
        if let Some(token) = &self.options.token {
            head.headers.add("Authorization", token.authorization());
        }
        if let Some(user) = &self.options.acting_user {
            head.headers.add(ACTING_USER, user.clone());
        }
        if let Some(id) = request_id {
            head.headers.add(REQUEST_ID, id);
        }
        for (name, value) in request.headers.iter() {
            head.headers.add(name, value);
        }
        head
    }

    /// The request as it goes on the wire, head and body.
    pub(crate) fn message(
        &self,
        request: &Request,
        request_id: Option<&str>,
    ) -> Result<Vec<u8>, Error> {
        let mut head = self.head(request, request_id);
        match &request.body {
            Some((content_type, bytes)) => {
                head.headers
                    .add("Content-Type", content_type.clone())
                    .add("Content-Length", bytes.len().to_string());
            }
            // A request whose method defines a body says that it has
            // none (RFC 9110 8.6).
            None if request.method != Method::Get => {
                head.headers.add("Content-Length", "0");
            }
            None => {}
        }
        let mut message = Vec::new();
        write_request_head(&mut message, &head).map_err(Error::NotSent)?;
        if let Some((_, bytes)) = &request.body {
            message.extend_from_slice(bytes);
        }
        Ok(message)
    }

    /// `message` sent and its answer's head read. A GET (`reuse`) may go
    /// on the connection kept, and again once on a new one where the SE
    /// had closed the kept one (its idle time-out, or a restart).
    /// Anything else goes on a new connection, so that a connection the
    /// SE closed meanwhile cannot leave its outcome unknown; it is then
    /// the connection kept.
    pub(crate) fn asked(
        &self,
        reuse: bool,
        message: &[u8],
        request_id: Option<&str>,
    ) -> Result<(Conn, ResponseHead), Error> {
        let kept = if reuse { self.idle().take() } else { None };
        if let Some(mut conn) = kept {
            match ask(&mut conn, message, &self.options) {
                Ok(head) => return Ok((conn, head)),
                Err(Failure::NotSent(_) | Failure::NoAnswer(_)) => {}
                Err(Failure::Invalid(status, what)) => {
                    return Err(Error::Invalid { status, what });
                }
            }
        }
        let mut conn = self.open().map_err(Error::NotSent)?;
        match ask(&mut conn, message, &self.options) {
            Ok(head) => Ok((conn, head)),
            Err(Failure::NotSent(e)) => Err(Error::NotSent(e)),
            Err(Failure::NoAnswer(cause)) => Err(Error::NoAnswer {
                request_id: request_id.map(str::to_owned),
                cause,
            }),
            Err(Failure::Invalid(status, what)) => Err(Error::Invalid { status, what }),
        }
    }

    /// The answer whose head `ask` read, its body read whole within the
    /// limits; `conn` is kept where the answer leaves it open.
    pub(crate) fn whole(
        &self,
        mut conn: Conn,
        method: &str,
        head: ResponseHead,
    ) -> Result<Answer, Error> {
        let status = head.status;
        let limits = &self.options.limits;
        let invalid = |e: CodecError| Error::Invalid {
            status,
            what: format!("a body that {e}"),
        };
        let framing = head.framing(method).map_err(invalid)?;
        let mut body = BodyReader::new(&mut conn.reader, framing, limits);
        let bytes = body.read_whole().map_err(invalid)?;
        if head.keep_alive() && framing != Framing::UntilClose && conn.reader.buffer().is_empty() {
            *self.idle() = Some(conn);
        }
        Ok(Answer {
            status,
            headers: head.headers,
            body: bytes,
        })
    }
}

/// Sends `message` on `conn` and reads its answer's head, 1xx answers
/// before the final one skipped.
fn ask(conn: &mut Conn, message: &[u8], options: &Options) -> Result<ResponseHead, Failure> {
    let mut sent = 0;
    while sent < message.len() {
        match conn.writer.write(&message[sent..]) {
            Ok(0) => return Err(lost(sent, io::ErrorKind::WriteZero.into())),
            Ok(n) => sent += n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) => return Err(lost(sent, e)),
        }
    }
    conn.writer.flush().map_err(Failure::NoAnswer)?;
    final_head(&mut conn.reader, options)
}

/// The next answer's head that is not a 1xx: a 101 is invalid, an
/// upgrade not asked for. A read that fails is [`Failure::NoAnswer`].
pub(crate) fn final_head(
    reader: &mut impl io::BufRead,
    options: &Options,
) -> Result<ResponseHead, Failure> {
    loop {
        let head = read_response_head(reader, &options.limits)
            .map_err(|e| Failure::NoAnswer(e.into_io()))?;
        match head.status {
            101 => return Err(Failure::Invalid(101, "an upgrade not asked for".into())),
            100..=199 => {}
            _ => return Ok(head),
        }
    }
}

/// A request the client does not send, and why.
pub(crate) fn refused(why: impl Into<String>) -> Error {
    Error::NotSent(io::Error::new(io::ErrorKind::InvalidInput, why.into()))
}

/// An answer as read.
pub(crate) struct Answer {
    pub(crate) status: u16,
    pub(crate) headers: ferrite_http::head::Headers,
    pub(crate) body: Vec<u8>,
}

fn lost(sent: usize, e: io::Error) -> Failure {
    if sent == 0 {
        Failure::NotSent(e)
    } else {
        Failure::NoAnswer(e)
    }
}

/// An answer as the caller gets it: an error status as [`Error::Status`],
/// with its problem where the body is one.
pub(crate) fn finish(answer: Answer, request_id: Option<String>) -> Result<Response, Error> {
    if answer.status >= 400 {
        return Err(status_error(&answer));
    }
    Ok(Response {
        status: answer.status,
        headers: answer.headers,
        body: answer.body,
        request_id,
    })
}

/// An error status as [`Error::Status`], with its problem where the
/// body is one.
pub(crate) fn status_error(answer: &Answer) -> Error {
    let problem = answer
        .headers
        .get("content-type")
        .is_some_and(|t| {
            t.split(';')
                .next()
                .unwrap_or("")
                .trim()
                .eq_ignore_ascii_case(PROBLEM_JSON)
        })
        .then(|| serde_json::from_slice::<Problem>(&answer.body).ok())
        .flatten()
        .map(Box::new);
    Error::Status {
        status: answer.status,
        problem,
    }
}

impl Drop for Conn {
    fn drop(&mut self) {
        // The reader and the writer may be clones of one socket that the
        // shutdown's own clone would keep open.
        (self.shutdown)();
    }
}
