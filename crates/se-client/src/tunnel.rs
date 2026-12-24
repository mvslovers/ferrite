//! A TN3270 session through the SE (`/cpcs/{cpc}/tn3270`, Q5): the
//! Telnet byte stream of one session with the CPC's TN3270 server, in
//! binary messages, as a reader and a writer that two threads may hold.
//!
//! The reader blocks until bytes come, however long the session is idle:
//! it pings an SE quiet for [`Options::ping_after`], answers the SE's
//! pings, and fails with `TimedOut` only where the SE stays silent for
//! [`Options::dead_after`]. Its end of file is the session's end: the
//! SE's close, or the client's own once the SE has answered it or 2 s
//! have passed. The connection ends when both halves are dropped.

use std::io::{self, BufRead, Read, Write};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use ferrite_http::ws::{self, FrameWriter, Message, MessageReader, Opcode, Role, WsError};
use ferrite_se_api::operation;

use crate::socket::{self, Patient, PatientWriter, Socket, write_counted};
use crate::transport::{Connect, is_timeout};
use crate::{Error, Options};

/// How long the reader waits for the SE's answer to the client's close.
const CLOSE_WAIT: Duration = Duration::from_secs(2);

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// What the two halves share: the writer, and the connection's end.
struct Shared {
    writer: Mutex<PatientWriter>,
    shutdown: Arc<dyn Fn() + Send + Sync>,
    /// When the client sent its close.
    closing: Mutex<Option<Instant>>,
}

impl Shared {
    /// One frame, written whole. A frame cut off ends the connection,
    /// which cannot go on after it.
    fn send(&self, opcode: Opcode, payload: &[u8]) -> io::Result<()> {
        let mut bytes = Vec::with_capacity(payload.len() + 14);
        FrameWriter::new(Role::Client).write_frame(&mut bytes, true, opcode, payload)?;
        write_counted(&mut *lock(&self.writer), &bytes).map_err(|(sent, e)| {
            if sent > 0 {
                (self.shutdown)();
            }
            e
        })
    }

    fn closing(&self) -> Option<Instant> {
        *lock(&self.closing)
    }

    /// Sends the client's close (1000), once.
    fn close(&self) -> io::Result<()> {
        let mut closing = lock(&self.closing);
        if closing.is_some() {
            return Ok(());
        }
        *closing = Some(Instant::now());
        drop(closing);
        self.send(Opcode::Close, &ws::close::NORMAL.to_be_bytes())
    }
}

impl Drop for Shared {
    fn drop(&mut self) {
        (self.shutdown)();
    }
}

/// One TN3270 session through the SE.
pub struct Tunnel {
    reader: TunnelReader,
    writer: TunnelWriter,
}

/// The bytes the TN3270 server sends.
pub struct TunnelReader {
    reader: io::BufReader<Patient>,
    messages: MessageReader,
    data: Vec<u8>,
    at: usize,
    ended: bool,
    pinged: Option<Instant>,
    ping_after: Duration,
    dead_after: Duration,
    shared: Arc<Shared>,
}

/// The bytes to the TN3270 server; each write a binary message of at
/// most [`Limits::message`](ferrite_http::head::Limits::message) bytes.
pub struct TunnelWriter {
    max: usize,
    shared: Arc<Shared>,
}

impl Tunnel {
    /// Opens the session with `cpc`'s TN3270 server.
    pub(crate) fn open(connect: &dyn Connect, options: &Options, cpc: &str) -> Result<Self, Error> {
        let op = operation("tn3270Tunnel").expect("the document's operation");
        let target = op.target(&[cpc]);
        let mut shutdown = None;
        let Socket { reader, writer } = socket::open(connect, options, &target, |s| {
            shutdown = Some(s.clone());
            true
        })?;
        let shared = Arc::new(Shared {
            writer: Mutex::new(writer),
            shutdown: shutdown.expect("given when connected"),
            closing: Mutex::new(None),
        });
        Ok(Self {
            reader: TunnelReader {
                reader,
                messages: MessageReader::new(Role::Client, &options.limits),
                data: Vec::new(),
                at: 0,
                ended: false,
                pinged: None,
                ping_after: options.ping_after,
                dead_after: options.dead_after,
                shared: shared.clone(),
            },
            writer: TunnelWriter {
                max: options.limits.message.max(1),
                shared,
            },
        })
    }

    /// The reader and the writer, for two threads.
    pub fn split(self) -> (TunnelReader, TunnelWriter) {
        (self.reader, self.writer)
    }

    /// Ends the session: the client's close, then what the SE still
    /// sends read and dropped until its close, 2 s at most.
    pub fn close(mut self) {
        if self.writer.close().is_ok() {
            let mut buf = [0; 4096];
            while matches!(self.reader.read(&mut buf), Ok(n) if n > 0) {}
        }
    }
}

impl Read for Tunnel {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.reader.read(buf)
    }
}

impl Write for Tunnel {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.writer.write(buf)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.writer.flush()
    }
}

impl TunnelWriter {
    /// Sends the client's close (1000): the reader ends at the SE's
    /// answer, or 2 s after, and nothing more is written.
    pub fn close(&self) -> io::Result<()> {
        self.shared.close()
    }
}

impl Write for TunnelWriter {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        if self.shared.closing().is_some() {
            return Err(io::Error::new(
                io::ErrorKind::NotConnected,
                "the tunnel is closed",
            ));
        }
        if buf.is_empty() {
            return Ok(0);
        }
        let n = buf.len().min(self.max);
        self.shared.send(Opcode::Binary, &buf[..n])?;
        Ok(n)
    }

    /// Each write is sent whole: nothing waits.
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl TunnelReader {
    /// Ends the reader with `e`, the connection with it.
    fn fail(&mut self, e: io::Error) -> io::Result<usize> {
        self.ended = true;
        (self.shared.shutdown)();
        Err(e)
    }

    /// Closes with `code` for what the SE sent, and fails with `what`.
    fn refuse(&mut self, code: u16, what: String) -> io::Result<usize> {
        // The connection ends whether or not the close goes out.
        let _ = self.shared.send(Opcode::Close, &code.to_be_bytes());
        self.fail(io::Error::new(io::ErrorKind::InvalidData, what))
    }

    /// Waits for the next frame's first byte: false where the session
    /// ended meanwhile (the client's close unanswered).
    fn wait_for_frame(&mut self) -> io::Result<bool> {
        self.reader.get_mut().within = false;
        loop {
            match self.reader.fill_buf() {
                Ok([]) => {
                    return if self.shared.closing().is_some() {
                        Ok(false)
                    } else {
                        Err(io::Error::new(
                            io::ErrorKind::UnexpectedEof,
                            "the SE ended the connection without a close",
                        ))
                    };
                }
                Ok(_) => return Ok(true),
                Err(e) if is_timeout(&e) => {
                    // Once the client has closed, only the wait for the
                    // SE's answer counts, and nothing more is sent.
                    if let Some(at) = self.shared.closing() {
                        if at.elapsed() >= CLOSE_WAIT {
                            return Ok(false);
                        }
                        continue;
                    }
                    let heard = self.reader.get_ref().heard;
                    let quiet = heard.elapsed();
                    if quiet >= self.dead_after {
                        return Err(io::Error::new(
                            io::ErrorKind::TimedOut,
                            "the SE fell silent",
                        ));
                    }
                    if quiet >= self.ping_after && self.pinged != Some(heard) {
                        self.pinged = Some(heard);
                        self.shared.send(Opcode::Ping, b"")?;
                    }
                }
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(e) => return Err(e),
            }
        }
    }
}

impl Read for TunnelReader {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        loop {
            if self.at < self.data.len() {
                let n = buf.len().min(self.data.len() - self.at);
                buf[..n].copy_from_slice(&self.data[self.at..self.at + n]);
                self.at += n;
                return Ok(n);
            }
            if self.ended || buf.is_empty() {
                return Ok(0);
            }
            match self.wait_for_frame() {
                Ok(true) => {}
                Ok(false) => {
                    self.ended = true;
                    (self.shared.shutdown)();
                    return Ok(0);
                }
                Err(e) => return self.fail(e),
            }
            self.reader.get_mut().within = true;
            match self.messages.read(&mut self.reader) {
                Ok(Message::Binary(data)) => {
                    self.data = data;
                    self.at = 0;
                }
                Ok(Message::Ping(payload)) => {
                    if let Err(e) = self.shared.send(Opcode::Pong, &payload) {
                        return self.fail(e);
                    }
                }
                Ok(Message::Pong(_)) => {}
                Ok(Message::Close(close)) => {
                    // The SE's close is answered with its code; one that
                    // answers the client's own is not.
                    if self.shared.closing().is_none() {
                        let payload =
                            close.map_or_else(Vec::new, |(code, _)| code.to_be_bytes().to_vec());
                        let _ = self.shared.send(Opcode::Close, &payload);
                    }
                    self.ended = true;
                    (self.shared.shutdown)();
                    return Ok(0);
                }
                Ok(Message::Text(_)) => {
                    return self.refuse(
                        ws::close::UNSUPPORTED,
                        "a text message on a TN3270 tunnel".into(),
                    );
                }
                Err(WsError::Io(e)) => return self.fail(e),
                Err(e) => match e.close_code() {
                    Some(code) => return self.refuse(code, e.to_string()),
                    None => {
                        return self
                            .fail(io::Error::new(io::ErrorKind::UnexpectedEof, e.to_string()));
                    }
                },
            }
        }
    }
}
