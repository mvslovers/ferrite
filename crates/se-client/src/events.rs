//! The event stream (`/events`, the SE API document's draft.6): one
//! WebSocket, opened again whenever it is lost, resumed where it was.
//!
//! The stream runs on a thread of its own, which hands each item to the
//! caller's sink in the order it came. It pings an SE that has been quiet
//! for [`Options::ping_after`], and takes one silent for
//! [`Options::dead_after`] as gone, as the SE does with its clients
//! (75 s). A stream lost is opened again after a wait that doubles from
//! [`Options::retry_first`] to [`Options::retry_max`], with equal jitter
//! (half of it random), so that the HMCs of an SE that restarts do not
//! all come back in the same instant; the wait begins again from its
//! first once the SE has answered a `subscribe`.
//!
//! A stream opened again names the SE instance and the last sequence
//! number it saw (`instance`, `since`), and the SE sends what was missed,
//! or a `gap`. The client keeps that number: `subscribed`'s on a new
//! subscription, each event's, and a gap's, which is `subscribed`'s.

use std::collections::VecDeque;
use std::io;
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};
use std::{error, fmt};

use ferrite_http::ws::{self, FrameWriter, Message, MessageReader, Opcode, Role, WsError};
use ferrite_se_api::{
    ClientFrame, ConsoleInputFrame, DeviceNumber, ErrorFrame, Event, EventSubscribe, EventType,
    Extra, Gap, ServerFrame, Subscribed, Topic,
};

use crate::socket::{self, PatientWriter, Socket, unsent, write_counted};
use crate::transport::{Connect, is_timeout};
use crate::{Error, Options};

/// The event stream's target.
const TARGET: &str = "/api/v1/events";

/// How long [`Events::close`] waits for the SE's answer to its close.
const CLOSE_WAIT: Duration = Duration::from_secs(2);

/// What the stream hands its sink.
#[derive(Debug)]
pub enum Item {
    /// The SE's answer to a `subscribe`: its instance, its last event's
    /// number, the topics in effect. Where `read_state` is true the
    /// client reads the state it shows now, after this item and not
    /// before (the stream is new, or its topics changed), and ignores the
    /// status events not above the read's `Ferrite-Event-Sequence`. Where
    /// it is false the stream resumed: what was missed follows, or a
    /// [`Item::Gap`].
    Subscribed {
        /// The frame.
        subscribed: Subscribed,
        /// Whether the client reads the state.
        read_state: bool,
    },
    /// An event, of a type the client may not know yet.
    Event(Box<Event>),
    /// The events since the stream was lost cannot be had (`gap`): the
    /// client reads the state again.
    Gap {
        /// The gap's sequence number: `subscribed`'s.
        sequence: u64,
        /// Why, and which events, where the SE said.
        gap: Option<Gap>,
    },
    /// A frame of the client's that the SE did not act on (`error`). A
    /// refused `subscribe` leaves the topics that were in effect, and
    /// those are what the stream asks for when it is opened again.
    Refused(ErrorFrame),
    /// A frame the client cannot read. It may have been an event, so the
    /// client reads the state again.
    Unreadable {
        /// The frame.
        text: String,
        /// Why it cannot be read.
        error: String,
    },
    /// The stream was lost, and is opened again in `retry_in`.
    Dropped {
        /// Why.
        cause: Lost,
        /// The wait.
        retry_in: Duration,
    },
}

/// Why the stream was lost.
#[derive(Debug)]
pub enum Lost {
    /// It could not be opened: no connection, or the SE answered the
    /// upgrade with an error, as a request's.
    Open(Error),
    /// The SE closed it, with its code and reason: 1001 when it stops.
    Closed(Option<(u16, String)>),
    /// Nothing came for [`Options::dead_after`], a ping included.
    Silent,
    /// The connection failed, or ended without a close.
    Failed(io::Error),
    /// The SE sent what the stream does not have; the client closed it
    /// with `code` (RFC 6455 section 7.4.1).
    Protocol {
        /// The close code sent.
        code: u16,
        /// What was wrong.
        what: String,
    },
}

impl fmt::Display for Lost {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Open(e) => write!(f, "not opened: {e}"),
            Self::Closed(None) => f.write_str("closed by the SE"),
            Self::Closed(Some((code, reason))) if reason.is_empty() => {
                write!(f, "closed by the SE ({code})")
            }
            Self::Closed(Some((code, reason))) => write!(f, "closed by the SE ({code}: {reason})"),
            Self::Silent => f.write_str("the SE fell silent"),
            Self::Failed(e) => write!(f, "the connection failed: {e}"),
            Self::Protocol { code, what } => write!(f, "closed ({code}): {what}"),
        }
    }
}

impl error::Error for Lost {
    fn source(&self) -> Option<&(dyn error::Error + 'static)> {
        match self {
            Self::Open(e) => Some(e),
            Self::Failed(e) => Some(e),
            _ => None,
        }
    }
}

/// What the stream's thread and its handle share.
struct State {
    /// The handle is closing the stream.
    closing: bool,
    /// The thread has ended.
    ended: bool,
    /// The topics the stream asks for when it is opened.
    wanted: Vec<Topic>,
    /// The topics of the last `subscribed`.
    in_effect: Option<Vec<Topic>>,
    /// The `subscribe` frames sent on this connection and not answered
    /// yet, in order: whether each resumed.
    pending: VecDeque<bool>,
    /// The connection's shutdown, from its connect on.
    shutdown: Option<Arc<dyn Fn() + Send + Sync>>,
    /// The stream's writer, once it is open.
    writer: Option<Arc<Mutex<PatientWriter>>>,
}

struct Shared {
    state: Mutex<State>,
    changed: Condvar,
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, State> {
        lock(&self.state)
    }
}

/// A lock whose holder cannot leave its data half changed.
fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// One client frame, written whole.
fn send(writer: &mut PatientWriter, opcode: Opcode, payload: &[u8]) -> Result<(), Error> {
    let mut bytes = Vec::with_capacity(payload.len() + 14);
    FrameWriter::new(Role::Client)
        .write_frame(&mut bytes, true, opcode, payload)
        .map_err(Error::NotSent)?;
    write_counted(writer, &bytes).map_err(unsent)
}

fn send_json(writer: &mut PatientWriter, frame: &ClientFrame) -> Result<(), Error> {
    let text = serde_json::to_string(frame).expect("a client frame is JSON");
    send(writer, Opcode::Text, text.as_bytes())
}

fn close_payload(code: Option<u16>) -> Vec<u8> {
    code.map_or_else(Vec::new, |c| c.to_be_bytes().to_vec())
}

/// The event stream of one SE, open until [`Events::close`] or its drop.
pub struct Events {
    shared: Arc<Shared>,
    thread: Option<JoinHandle<()>>,
}

impl Events {
    /// Opens the stream on its own thread, for `topics`; each item goes
    /// to `sink` on that thread. `last`: the SE instance and the last
    /// sequence number a client saw before, from which the stream resumes
    /// as one opened again does; `None`: a new stream.
    pub(crate) fn open(
        connect: Arc<dyn Connect>,
        options: Options,
        topics: Vec<Topic>,
        last: Option<(String, u64)>,
        sink: Box<dyn FnMut(Item) + Send>,
    ) -> io::Result<Self> {
        let shared = Arc::new(Shared {
            state: Mutex::new(State {
                closing: false,
                ended: false,
                wanted: topics,
                in_effect: None,
                pending: VecDeque::new(),
                shutdown: None,
                writer: None,
            }),
            changed: Condvar::new(),
        });
        let stream = Stream {
            connect,
            options,
            shared: shared.clone(),
            last,
            backoff: Duration::ZERO,
            sink,
        };
        let thread = thread::Builder::new()
            .name("se-events".into())
            .spawn(move || stream.run())?;
        Ok(Self {
            shared,
            thread: Some(thread),
        })
    }

    /// Changes the topics. The SE answers with [`Item::Subscribed`], or
    /// [`Item::Refused`]. While the stream is lost the topics are kept
    /// for its next opening, and so they are where the frame could not be
    /// sent, which ends the connection.
    pub fn subscribe(&self, topics: Vec<Topic>) -> Result<(), Error> {
        let mut state = self.shared.lock();
        state.wanted = topics.clone();
        let Some(writer) = state.writer.clone() else {
            return Ok(());
        };
        state.pending.push_back(false);
        // The writer is taken before the state is let go, so that the
        // frames go out in the order the topics were wanted.
        let mut w = lock(&writer);
        let shutdown = state.shutdown.clone();
        drop(state);
        let frame = ClientFrame::Subscribe(EventSubscribe {
            topics,
            ..EventSubscribe::default()
        });
        send_json(&mut w, &frame).inspect_err(|_| shutdown.into_iter().for_each(|s| s()))
    }

    /// A line at the integrated console `device` (`console-input`). The
    /// SE does not answer it: its line comes as a `console` event, or an
    /// [`Item::Refused`]. While the stream is lost it is not sent; a
    /// frame cut off ends the connection, and its outcome is unknown.
    pub fn console_input(&self, device: DeviceNumber, text: &str) -> Result<(), Error> {
        let state = self.shared.lock();
        let (Some(writer), shutdown) = (state.writer.clone(), state.shutdown.clone()) else {
            return Err(Error::NotSent(io::Error::new(
                io::ErrorKind::NotConnected,
                "the event stream is not open",
            )));
        };
        let mut w = lock(&writer);
        drop(state);
        let frame = ClientFrame::ConsoleInput(ConsoleInputFrame {
            device,
            text: text.to_owned(),
            extra: Extra::default(),
        });
        send_json(&mut w, &frame).inspect_err(|_| shutdown.into_iter().for_each(|s| s()))
    }

    /// Closes the stream: a close frame (1000), a short wait for the
    /// SE's, then the connection's end, and the thread's.
    pub fn close(mut self) {
        self.end();
    }

    fn end(&mut self) {
        let Some(thread) = self.thread.take() else {
            return;
        };
        let (writer, shutdown) = {
            let mut state = self.shared.lock();
            state.closing = true;
            self.shared.changed.notify_all();
            (state.writer.clone(), state.shutdown.clone())
        };
        if let Some(writer) = writer {
            let sent = send(
                &mut lock(&writer),
                Opcode::Close,
                &close_payload(Some(ws::close::NORMAL)),
            );
            if sent.is_ok() {
                let deadline = Instant::now() + CLOSE_WAIT;
                let mut state = self.shared.lock();
                while !state.ended && state.writer.is_some() {
                    let now = Instant::now();
                    if now >= deadline {
                        break;
                    }
                    state = self
                        .shared
                        .changed
                        .wait_timeout(state, deadline - now)
                        .unwrap_or_else(|e| e.into_inner())
                        .0;
                }
            }
        }
        if let Some(shutdown) = shutdown {
            shutdown();
        }
        // A sink that panicked has ended the thread already.
        let _ = thread.join();
    }
}

impl Drop for Events {
    fn drop(&mut self) {
        self.end();
    }
}

/// The stream's thread.
struct Stream {
    connect: Arc<dyn Connect>,
    options: Options,
    shared: Arc<Shared>,
    /// The SE instance and the last sequence number seen.
    last: Option<(String, u64)>,
    /// The next wait before the stream is opened again.
    backoff: Duration,
    sink: Box<dyn FnMut(Item) + Send>,
}

impl Stream {
    fn run(mut self) {
        self.backoff = self.options.retry_first;
        while let Some(cause) = self.connection() {
            let retry_in = self.next_wait();
            (self.sink)(Item::Dropped { cause, retry_in });
            if !self.wait(retry_in) {
                break;
            }
        }
        let mut state = self.shared.lock();
        state.ended = true;
        self.shared.changed.notify_all();
    }

    /// The wait before the next opening, with equal jitter.
    fn next_wait(&mut self) -> Duration {
        let wait = self.backoff;
        self.backoff = (wait * 2).min(self.options.retry_max);
        let half = wait / 2;
        let random = u64::from_le_bytes(ws::random::<8>());
        let nanos = u64::try_from(half.as_nanos()).unwrap_or(u64::MAX);
        half + Duration::from_nanos(random % nanos.saturating_add(1))
    }

    /// Waits `wait` unless the stream is closed meanwhile: false then.
    fn wait(&self, wait: Duration) -> bool {
        let deadline = Instant::now() + wait;
        let mut state = self.shared.lock();
        while !state.closing {
            let now = Instant::now();
            if now >= deadline {
                return true;
            }
            state = self
                .shared
                .changed
                .wait_timeout(state, deadline - now)
                .unwrap_or_else(|e| e.into_inner())
                .0;
        }
        false
    }

    /// One connection, from its opening to its loss; `None` where the
    /// stream is being closed.
    fn connection(&mut self) -> Option<Lost> {
        let shared = self.shared.clone();
        let opened = socket::open(&*self.connect, &self.options, TARGET, |shutdown| {
            let mut state = shared.lock();
            if state.closing {
                return false;
            }
            state.shutdown = Some(shutdown.clone());
            true
        });
        let lost = match opened {
            Ok(socket) => self.session(socket),
            Err(e) => Lost::Open(e),
        };
        let mut state = self.shared.lock();
        let shutdown = state.shutdown.take();
        state.writer = None;
        state.pending.clear();
        let closing = state.closing;
        self.shared.changed.notify_all();
        drop(state);
        if let Some(shutdown) = shutdown {
            shutdown();
        }
        (!closing).then_some(lost)
    }

    /// The open stream: its `subscribe`, then frames until it is lost.
    fn session(&mut self, socket: Socket) -> Lost {
        let Socket { mut reader, writer } = socket;
        let writer = Arc::new(Mutex::new(writer));
        {
            let mut state = self.shared.lock();
            let frame = ClientFrame::Subscribe(EventSubscribe {
                topics: state.wanted.clone(),
                since: self.last.as_ref().map(|(_, sequence)| *sequence),
                instance: self.last.as_ref().map(|(instance, _)| instance.clone()),
                extra: Extra::default(),
            });
            state.pending.push_back(self.last.is_some());
            state.writer = Some(writer.clone());
            let mut w = lock(&writer);
            drop(state);
            if let Err(e) = send_json(&mut w, &frame) {
                return Lost::Failed(io_error(e));
            }
        }
        let mut messages = MessageReader::new(Role::Client, &self.options.limits);
        let mut pinged: Option<Instant> = None;
        let reply = |opcode, payload: &[u8]| send(&mut lock(&writer), opcode, payload);
        loop {
            reader.get_mut().within = false;
            match io::BufRead::fill_buf(&mut reader) {
                Ok([]) => {
                    return Lost::Failed(io::Error::new(
                        io::ErrorKind::UnexpectedEof,
                        "the SE ended the connection without a close",
                    ));
                }
                Ok(_) => {}
                Err(e) if is_timeout(&e) => {
                    let heard = reader.get_ref().heard;
                    let quiet = heard.elapsed();
                    if quiet >= self.options.dead_after {
                        return Lost::Silent;
                    }
                    if quiet >= self.options.ping_after && pinged != Some(heard) {
                        pinged = Some(heard);
                        if let Err(e) = reply(Opcode::Ping, b"") {
                            return Lost::Failed(io_error(e));
                        }
                    }
                    continue;
                }
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(e) => return Lost::Failed(e),
            }
            reader.get_mut().within = true;
            match messages.read(&mut reader) {
                Ok(Message::Text(text)) => self.frame(text),
                Ok(Message::Ping(payload)) => {
                    if let Err(e) = reply(Opcode::Pong, &payload) {
                        return Lost::Failed(io_error(e));
                    }
                }
                Ok(Message::Pong(_)) => {}
                Ok(Message::Close(close)) => {
                    // The SE's close is answered with its code; one that
                    // answers the client's own is not. The connection ends
                    // either way.
                    if !self.shared.lock().closing {
                        let _ = reply(Opcode::Close, &close_payload(close.as_ref().map(|c| c.0)));
                    }
                    return Lost::Closed(close);
                }
                Ok(Message::Binary(_)) => {
                    let code = ws::close::UNSUPPORTED;
                    let _ = reply(Opcode::Close, &close_payload(Some(code)));
                    return Lost::Protocol {
                        code,
                        what: "a binary message on the event stream".into(),
                    };
                }
                Err(WsError::Io(e)) if is_timeout(&e) => return Lost::Silent,
                Err(WsError::Io(e)) => return Lost::Failed(e),
                Err(e @ (WsError::Closed | WsError::Truncated)) => {
                    return Lost::Failed(io::Error::new(
                        io::ErrorKind::UnexpectedEof,
                        e.to_string(),
                    ));
                }
                Err(e) => {
                    let code = e.close_code().unwrap_or(ws::close::PROTOCOL);
                    let _ = reply(Opcode::Close, &close_payload(Some(code)));
                    return Lost::Protocol {
                        code,
                        what: e.to_string(),
                    };
                }
            }
        }
    }

    /// A text frame from the SE.
    fn frame(&mut self, text: String) {
        let item = match serde_json::from_str::<ServerFrame>(&text) {
            Ok(ServerFrame::Subscribed(subscribed)) => {
                let resumed = {
                    let mut state = self.shared.lock();
                    state.in_effect = Some(subscribed.topics.clone());
                    state.pending.pop_front().unwrap_or(false)
                };
                let same = self
                    .last
                    .as_ref()
                    .is_some_and(|(instance, _)| *instance == subscribed.instance);
                if !resumed || !same {
                    self.last = Some((subscribed.instance.clone(), subscribed.sequence));
                }
                self.backoff = self.options.retry_first;
                Item::Subscribed {
                    subscribed,
                    read_state: !resumed,
                }
            }
            Ok(ServerFrame::Error(error)) => {
                if error.frame.as_deref() == Some("subscribe") {
                    let mut state = self.shared.lock();
                    state.pending.pop_front();
                    // Where no later `subscribe` waits for its answer,
                    // the topics wanted are those in effect.
                    if state.pending.is_empty()
                        && let Some(topics) = state.in_effect.clone()
                    {
                        state.wanted = topics;
                    }
                }
                Item::Refused(error)
            }
            Ok(ServerFrame::Event(event)) => {
                self.seen(event.sequence);
                if event.kind == EventType::Gap {
                    Item::Gap {
                        sequence: event.sequence,
                        gap: event.gap,
                    }
                } else {
                    Item::Event(event)
                }
            }
            Err(e) => {
                let sequence = serde_json::from_str::<serde_json::Value>(&text)
                    .ok()
                    .and_then(|v| v.get("sequence")?.as_u64());
                if let Some(sequence) = sequence {
                    self.seen(sequence);
                }
                Item::Unreadable {
                    text,
                    error: e.to_string(),
                }
            }
        };
        (self.sink)(item);
    }

    /// An event's number, as the last seen.
    fn seen(&mut self, sequence: u64) {
        if let Some((_, last)) = &mut self.last {
            *last = (*last).max(sequence);
        }
    }
}

/// A client frame not sent, as the connection's failure.
fn io_error(e: Error) -> io::Error {
    match e {
        Error::NotSent(e) | Error::NoAnswer { cause: e, .. } => e,
        other => io::Error::other(other.to_string()),
    }
}
