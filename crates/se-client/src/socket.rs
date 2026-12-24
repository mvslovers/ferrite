//! A WebSocket to the SE (`/events`, a TN3270 tunnel): its opening
//! handshake, and a connection whose time-outs are ticks.
//!
//! A stream's connection is opened with a short time-out, a tick, so that
//! its owner wakes between frames to ping a quiet SE and to notice a
//! silent one. Within a frame, and in a write, a tick is waited out until
//! the SE has been silent for [`Options::dead_after`]: a frame half read
//! cannot be read on.

use std::io::{self, BufReader, Read, Write};
use std::sync::Arc;
use std::time::{Duration, Instant};

use ferrite_http::body::BodyReader;
use ferrite_http::head::{read_response_head, write_request_head};
use ferrite_http::ws::ClientHandshake;
use ferrite_se_api::ACTING_USER;

use crate::client::{Answer, finish};
use crate::transport::{Connect, is_timeout};
use crate::{Error, Options};

/// A connection's reader: a time-out between frames is returned, one
/// within a frame waited out until [`dead_after`](Options::dead_after)
/// of silence. An upload's connection has one too, an answer for a frame
/// and its [`read_timeout`](Options::read_timeout) for `dead_after`.
pub(crate) struct Patient {
    inner: Box<dyn Read + Send>,
    dead_after: Duration,
    /// When the last byte came.
    pub(crate) heard: Instant,
    /// Whether a frame, or the handshake's answer, is being read.
    pub(crate) within: bool,
}

impl Patient {
    /// `inner`, within a frame from the start.
    pub(crate) fn new(inner: Box<dyn Read + Send>, dead_after: Duration) -> Self {
        Self {
            inner,
            dead_after,
            heard: Instant::now(),
            within: true,
        }
    }
}

impl Read for Patient {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        loop {
            match self.inner.read(buf) {
                Ok(n) => {
                    if n > 0 {
                        self.heard = Instant::now();
                    }
                    return Ok(n);
                }
                Err(e)
                    if is_timeout(&e) && self.within && self.heard.elapsed() < self.dead_after => {}
                Err(e) => return Err(e),
            }
        }
    }
}

/// A connection's writer: a write's time-out is waited out until
/// [`dead_after`](Options::dead_after) without progress.
pub(crate) struct PatientWriter {
    inner: Box<dyn Write + Send>,
    dead_after: Duration,
}

impl PatientWriter {
    /// `inner`, a write's time-out waited out until `dead_after`.
    pub(crate) fn new(inner: Box<dyn Write + Send>, dead_after: Duration) -> Self {
        Self { inner, dead_after }
    }
}

impl Write for PatientWriter {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let start = Instant::now();
        loop {
            match self.inner.write(buf) {
                Err(e) if is_timeout(&e) && start.elapsed() < self.dead_after => {}
                other => return other,
            }
        }
    }

    fn flush(&mut self) -> io::Result<()> {
        self.inner.flush()
    }
}

/// Writes `bytes` whole; on failure, how many had been written, so that
/// the caller tells a message not sent from one cut off.
pub(crate) fn write_counted(w: &mut dyn Write, bytes: &[u8]) -> Result<(), (usize, io::Error)> {
    let mut sent = 0;
    while sent < bytes.len() {
        match w.write(&bytes[sent..]) {
            Ok(0) => return Err((sent, io::ErrorKind::WriteZero.into())),
            Ok(n) => sent += n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) => return Err((sent, e)),
        }
    }
    w.flush().map_err(|e| (sent, e))
}

/// A write that failed, as a request's error: nothing sent, or cut off.
pub(crate) fn unsent((sent, e): (usize, io::Error)) -> Error {
    if sent == 0 {
        Error::NotSent(e)
    } else {
        Error::NoAnswer {
            request_id: None,
            cause: e,
        }
    }
}

/// An open WebSocket's connection.
pub(crate) struct Socket {
    pub(crate) reader: BufReader<Patient>,
    pub(crate) writer: PatientWriter,
}

/// The tick of a stream: a quarter of the shorter of its two limits,
/// within 1 ms and 1 s.
pub(crate) fn tick(options: &Options) -> Duration {
    (options.ping_after.min(options.dead_after) / 4)
        .clamp(Duration::from_millis(1), Duration::from_secs(1))
}

/// Opens a WebSocket to `target`. `connected` gets the connection's
/// shutdown as soon as there is one, so that a stream being closed can
/// end its handshake too, and refuses to go on by returning false.
pub(crate) fn open(
    connect: &dyn Connect,
    options: &Options,
    target: &str,
    connected: impl FnOnce(&Arc<dyn Fn() + Send + Sync>) -> bool,
) -> Result<Socket, Error> {
    let c = connect.connect(tick(options)).map_err(Error::NotSent)?;
    let shutdown = c.shutdown.clone();
    if !connected(&c.shutdown) {
        shutdown();
        return Err(Error::NotSent(io::Error::new(
            io::ErrorKind::Interrupted,
            "the stream is being closed",
        )));
    }
    let socket = Socket {
        reader: BufReader::with_capacity(16 << 10, Patient::new(c.reader, options.dead_after)),
        writer: PatientWriter::new(c.writer, options.dead_after),
    };
    handshake(socket, connect.host(), options, target).inspect_err(|_| shutdown())
}

fn handshake(
    mut socket: Socket,
    host: &str,
    options: &Options,
    target: &str,
) -> Result<Socket, Error> {
    let handshake = ClientHandshake::new();
    let mut head = handshake.request(target, host);
    if let Some(token) = &options.token {
        head.headers.add("Authorization", token.authorization());
    }
    if let Some(user) = &options.acting_user {
        head.headers.add(ACTING_USER, user.clone());
    }
    let mut bytes = Vec::new();
    write_request_head(&mut bytes, &head).map_err(Error::NotSent)?;
    write_counted(&mut socket.writer, &bytes).map_err(unsent)?;
    let limits = &options.limits;
    let head = loop {
        let head = read_response_head(&mut socket.reader, limits).map_err(|e| Error::NoAnswer {
            request_id: None,
            cause: e.into_io(),
        })?;
        if !(100..=199).contains(&head.status) || head.status == 101 {
            break head;
        }
    };
    let status = head.status;
    if status == 101 {
        handshake.check(&head).map_err(|what| Error::Invalid {
            status,
            what: what.into(),
        })?;
        return Ok(socket);
    }
    let invalid = |e: ferrite_http::head::Error| Error::Invalid {
        status,
        what: format!("a body that {e}"),
    };
    let framing = head.framing("GET").map_err(invalid)?;
    let body = BodyReader::new(&mut socket.reader, framing, limits)
        .read_whole()
        .map_err(invalid)?;
    match finish(
        Answer {
            status,
            headers: head.headers,
            body,
        },
        None,
    ) {
        Err(e) => Err(e),
        Ok(_) => Err(Error::Invalid {
            status,
            what: "an answer without the upgrade".into(),
        }),
    }
}
