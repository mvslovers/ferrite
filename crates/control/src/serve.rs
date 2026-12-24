//! The CPC's end of the control connection (D229): any [`Cpc`] and its
//! events, served on a free port of the loopback to one service element
//! at a time.
//!
//! A connection opens with the token within 5 seconds, or is closed
//! without an answer (Q3). An opening with the right token while a service
//! element is connected takes the CPC over: the old connection ends, and
//! the reply to an order it waits for is lost (Q4). While no service
//! element is connected the events are kept, up to [`KEPT`], and given to
//! the next right after its opening (Q5). Neither the CPUs nor the "cpc"
//! thread wait on a service element: each connection is written by a
//! thread of its own from a queue, and one that holds more than
//! [`MAX_QUEUED`] ends its connection (Q9). After the reply to the
//! power-off nothing more is sent, and [`Server::serve`] returns (Q10).
//! A CPC that is powered off without a service element's order, as the
//! CPC process is on a signal (D183), ends the serving with a
//! [`Stopper`]: what was queued before goes out, then the connection ends.
//!
//! The server's own messages (FE07nn) are events, as the CPC's other
//! messages are (D220 Q14): to the service element connected, or kept.

use std::collections::{HashMap, VecDeque};
use std::io::{self, Write};
use std::mem;
use std::net::{Ipv4Addr, Shutdown, TcpListener, TcpStream};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::thread::{self, Scope};
use std::time::{Duration, Instant};

use crate::files::Token;
use crate::number::{
    CLOSED, CONNECTED, NOT_A_FRAME, NOT_OPENED, NOT_READING, TAKEN_OVER, TOO_LONG, UNREADABLE,
};
use crate::wire::{
    FromCpc, MAX_FRAME, MAX_OPENING, OPENING, ReadError, ToCpc, ToCpcFrame, Until, decode_to_cpc,
    frame, read_frame,
};
use crate::{ConsoleOutput, Cpc, Event, Message, Refused, Reply, ReplyKind};

/// The events kept while no service element is connected, besides those
/// never dropped (D229 Q5).
pub const KEPT: usize = 10_000;

/// The bytes that may wait for a service element before its connection
/// is ended (D229 Q9).
pub const MAX_QUEUED: usize = 64 << 20;

/// What a frame is, for the rules of keeping.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Kind {
    /// The opening, a reply or a refusal: for its connection alone.
    Reply,
    /// The reply to the power-off, or the end of the serving by a
    /// [`Stopper`] (no bytes): the last frame.
    Last,
    /// A DIAGNOSE X'008' whose CPU waits for its answer: never dropped.
    Diagnose,
    /// A console's PROCEED: its last one is never dropped.
    Proceed(u16),
    /// A console's count typed ahead (version 5): its last one is never
    /// dropped.
    TypedAhead(u16),
    /// Any other event.
    Other,
}

/// A frame to send.
struct Out {
    frame: Vec<u8>,
    kind: Kind,
}

impl Out {
    /// The frame of the server's message `m`.
    fn message(m: Message) -> Self {
        Self {
            // A message of the server is short.
            frame: frame(&FromCpc::Event(Event::Message(m))).unwrap_or_default(),
            kind: Kind::Other,
        }
    }
}

/// The events kept while no service element is connected (D229 Q5).
#[derive(Default)]
struct Kept {
    events: VecDeque<Out>,
    /// The events dropped.
    lost: u64,
    /// The Diagnose events among them.
    diagnoses: usize,
    /// The PROCEED and typed-ahead events among them, by kind and
    /// console.
    consoles: HashMap<Kind, usize>,
}

impl Kept {
    /// Keeps `out` if it is an event, and drops the oldest beyond
    /// [`KEPT`]: never a Diagnose, whose CPU waits until it is answered,
    /// at most one per CPU, nor the last PROCEED or count typed ahead of
    /// a console.
    fn push(&mut self, out: Out) {
        match out.kind {
            Kind::Reply | Kind::Last => return,
            Kind::Diagnose => self.diagnoses += 1,
            Kind::Proceed(_) | Kind::TypedAhead(_) => {
                *self.consoles.entry(out.kind).or_default() += 1;
            }
            Kind::Other => {}
        }
        self.events.push_back(out);
        while self.events.len() - self.diagnoses - self.consoles.len() > KEPT {
            let consoles = &self.consoles;
            let Some(at) = self.events.iter().position(|o| match o.kind {
                Kind::Diagnose => false,
                Kind::Proceed(_) | Kind::TypedAhead(_) => consoles[&o.kind] > 1,
                _ => true,
            }) else {
                break;
            };
            if let Some(out) = self.events.remove(at)
                && let Some(n) = self.consoles.get_mut(&out.kind)
            {
                *n -= 1;
            }
            self.lost += 1;
        }
    }

    /// The events kept and the number dropped, for a service element that
    /// opens.
    fn take(&mut self) -> (VecDeque<Out>, u64) {
        let Kept { events, lost, .. } = mem::take(self);
        (events, lost)
    }
}

/// The service element connected.
struct Current {
    /// The connection's number.
    id: u64,
    /// Its peer's port, for the messages.
    port: u16,
    /// Its stream, to end it.
    stream: TcpStream,
    /// What waits to be written to it.
    queue: VecDeque<Out>,
    /// The bytes in the queue.
    bytes: usize,
    /// The bytes the queue may hold: [`MAX_QUEUED`] beyond the events
    /// kept that it was given at its opening, which are no sign that the
    /// service element does not read.
    limit: usize,
}

#[derive(Default)]
struct State {
    current: Option<Current>,
    kept: Kept,
    /// Every connection not ended, by number, to end them at the end.
    open: Vec<(u64, TcpStream)>,
    /// The next connection's number.
    next: u64,
    /// The reply to the power-off is queued: nothing more is.
    ended: bool,
    /// It is written: the server ends.
    finished: bool,
}

/// What the connections and the CPC's events share.
struct Hub {
    /// The server's port, to wake its acceptor at the end.
    port: u16,
    state: Mutex<State>,
    /// A connection's queue grew, or the connection is no longer current.
    changed: Condvar,
}

impl Hub {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// An event of the CPC.
    fn event(&self, event: Event) {
        let kind = match &event {
            Event::Diagnose { .. } => Kind::Diagnose,
            Event::Console {
                device,
                output: ConsoleOutput::Proceed(_),
            } => Kind::Proceed(*device),
            Event::Console {
                device,
                output: ConsoleOutput::TypedAhead(_),
            } => Kind::TypedAhead(*device),
            _ => Kind::Other,
        };
        let out = match frame(&FromCpc::Event(event)) {
            Ok(frame) => Out { frame, kind },
            Err(_) => Out::message(Message::error(
                TOO_LONG,
                "an event of the CPC is longer than the control connection takes and is dropped",
            )),
        };
        let mut st = self.lock();
        self.queue(&mut st, out);
    }

    /// A message of the server.
    fn say(&self, m: Message) {
        let mut st = self.lock();
        self.queue(&mut st, Out::message(m));
    }

    /// Queues the event `out` for the service element connected, or keeps
    /// it; ends a connection that does not read.
    fn queue(&self, st: &mut State, out: Out) {
        if st.ended {
            return;
        }
        let Some(c) = &mut st.current else {
            st.kept.push(out);
            return;
        };
        c.bytes += out.frame.len();
        c.queue.push_back(out);
        if c.bytes > c.limit {
            let port = c.port;
            self.detach_current(
                st,
                Message::warning(
                    NOT_READING,
                    format!(
                        "the service element on port {port} does not read: more than 64 MiB \
                         wait for it; its connection is ended, and the events are kept for \
                         the next one"
                    ),
                ),
            );
        }
        self.changed.notify_all();
    }

    /// Ends the current connection: its events not written are kept, and
    /// `why` after them.
    fn detach_current(&self, st: &mut State, why: Message) {
        if let Some(c) = st.current.take() {
            let _ = c.stream.shutdown(Shutdown::Both);
            for out in c.queue {
                st.kept.push(out);
            }
            self.queue(st, Out::message(why));
            self.changed.notify_all();
        }
    }

    /// Ends connection `id` if it is the current one; the server too if
    /// a [`Stopper`] has ended it, as its last frame is not written now.
    fn detach(&self, id: u64, why: impl FnOnce() -> Message) {
        let mut st = self.lock();
        if st.current.as_ref().is_some_and(|c| c.id == id) {
            self.detach_current(&mut st, why());
            if st.ended {
                drop(st);
                self.finish();
            }
        }
    }

    /// Whether connection `id` is the current one.
    fn is_current(&self, id: u64) -> bool {
        self.lock().current.as_ref().is_some_and(|c| c.id == id)
    }

    /// Notes a connection accepted: its number, or none at the end.
    fn accepted(&self, stream: &TcpStream) -> Option<u64> {
        let mut st = self.lock();
        if st.finished {
            return None;
        }
        let id = st.next;
        st.next += 1;
        st.open.push((id, stream.try_clone().ok()?));
        Some(id)
    }

    /// Forgets connection `id`, ended.
    fn forget(&self, id: u64) {
        self.lock().open.retain(|(o, _)| *o != id);
    }

    /// Connection `id` from `port` opened with the right token: it
    /// becomes the current one, with `Opened`, the events kept and those
    /// a connection it takes over had not written (D229 Q4, Q5).
    fn attach(&self, id: u64, port: u16, stream: TcpStream) -> bool {
        let mut st = self.lock();
        if st.ended {
            return false;
        }
        let (kept, lost) = st.kept.take();
        let mut queue = VecDeque::from([Out {
            frame: frame(&FromCpc::Opened { lost }).unwrap_or_default(),
            kind: Kind::Reply,
        }]);
        queue.extend(kept);
        let said = match st.current.take() {
            Some(old) => {
                let _ = old.stream.shutdown(Shutdown::Both);
                queue.extend(
                    old.queue
                        .into_iter()
                        .filter(|o| !matches!(o.kind, Kind::Reply | Kind::Last)),
                );
                Message::warning(
                    TAKEN_OVER,
                    format!(
                        "the service element on port {port} takes the CPC over from the one on \
                         port {}, whose connection is ended; the reply to an order it waits for \
                         is lost",
                        old.port
                    ),
                )
            }
            None => Message::info(
                CONNECTED,
                format!("a service element connected from port {port}"),
            ),
        };
        let bytes = queue.iter().map(|o| o.frame.len()).sum();
        st.current = Some(Current {
            id,
            port,
            stream,
            queue,
            bytes,
            limit: bytes + MAX_QUEUED,
        });
        self.queue(&mut st, Out::message(said));
        true
    }

    /// The reply `out` to an order of connection `id`: lost if another
    /// one has taken over (D229 Q4).
    fn reply(&self, id: u64, out: Out) {
        let mut st = self.lock();
        if st.ended {
            return;
        }
        let last = out.kind == Kind::Last;
        match &mut st.current {
            Some(c) if c.id == id => {
                c.bytes += out.frame.len();
                c.queue.push_back(out);
                self.changed.notify_all();
                st.ended = last;
            }
            _ if last => {
                drop(st);
                self.finish();
            }
            _ => {}
        }
    }

    /// The next frame for connection `id`, waiting for one; none when it
    /// is no longer the current one.
    fn next(&self, id: u64) -> Option<Out> {
        let mut st = self.lock();
        loop {
            match &mut st.current {
                Some(c) if c.id == id => {
                    if let Some(out) = c.queue.pop_front() {
                        c.bytes -= out.frame.len();
                        return Some(out);
                    }
                }
                _ => return None,
            }
            st = self
                .changed
                .wait(st)
                .unwrap_or_else(PoisonError::into_inner);
        }
    }

    /// Writing `out` to connection `id` failed: it is kept for the next
    /// service element, if it is an event, and the connection ends; the
    /// server too once its last frame is queued, which is not written now.
    fn unwritten(&self, id: u64, out: Out, e: &io::Error) {
        let ended = {
            let mut st = self.lock();
            if let Some(c) = st.current.as_mut().filter(|c| c.id == id) {
                let port = c.port;
                c.bytes += out.frame.len();
                c.queue.push_front(out);
                self.detach_current(
                    &mut st,
                    Message::info(
                        CLOSED,
                        format!(
                            "the connection of the service element on port {port} ended ({e}); \
                             the CPC runs on"
                        ),
                    ),
                );
            }
            st.ended
        };
        if ended {
            self.finish();
        }
    }

    /// The end of the serving without a power-off order ([`Stopper`]):
    /// the current connection gets what is queued for it, then its end;
    /// without one, the server ends now. Nothing once the reply to a
    /// power-off is queued.
    fn stop(&self) {
        let mut st = self.lock();
        if st.ended {
            return;
        }
        st.ended = true;
        match &mut st.current {
            Some(c) => {
                c.queue.push_back(Out {
                    frame: Vec::new(),
                    kind: Kind::Last,
                });
                self.changed.notify_all();
            }
            None => {
                drop(st);
                self.finish();
            }
        }
    }

    /// The end, after the reply to the power-off: every connection is shut
    /// down, and the acceptor woken.
    fn finish(&self) {
        let mut st = self.lock();
        if st.finished {
            return;
        }
        st.finished = true;
        st.ended = true;
        st.current = None;
        for (_, s) in &st.open {
            let _ = s.shutdown(Shutdown::Both);
        }
        self.changed.notify_all();
        drop(st);
        let _ = TcpStream::connect((Ipv4Addr::LOCALHOST, self.port));
    }

    fn finished(&self) -> bool {
        self.lock().finished
    }
}

/// Where the CPC's events go ([`Server::events`]): give
/// [`Events::send`] to the CPC as its sink.
#[derive(Clone)]
pub struct Events(Arc<Hub>);

impl Events {
    /// The CPC's event `event`, in its order.
    pub fn send(&self, event: Event) {
        self.0.event(event);
    }
}

/// Ends the serving without a service element's power-off
/// ([`Server::stopper`]): for a CPC that its process powers off itself,
/// as `ferrite cpc` does on a signal (D229 step 2, D183).
#[derive(Clone)]
pub struct Stopper(Arc<Hub>);

impl Stopper {
    /// The CPC is powered off: the service element connected gets the
    /// events sent before this call, then its connection is shut down,
    /// and [`Server::serve`] returns once they are written. An order read
    /// meanwhile is carried out, but its reply is not sent; no service
    /// element opens any more. Nothing once the reply to a power-off is
    /// queued, as the serving ends with it.
    pub fn stop(&self) {
        self.0.stop();
    }
}

/// The CPC's end of the control connection, bound and not yet serving.
pub struct Server {
    listener: TcpListener,
    token: Token,
    hub: Arc<Hub>,
}

impl Server {
    /// Binds a free port of the loopback, `127.0.0.1:0`, IPv4 alone, with
    /// a new token (D229 Q7). The caller writes them to the CPC's files
    /// ([`crate::files::Files::write`]).
    pub fn bind() -> io::Result<Self> {
        let token = Token::new()?;
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
        let port = listener.local_addr()?.port();
        Ok(Self {
            listener,
            token,
            hub: Arc::new(Hub {
                port,
                state: Mutex::default(),
                changed: Condvar::new(),
            }),
        })
    }

    /// The port.
    pub fn port(&self) -> u16 {
        self.hub.port
    }

    /// The token.
    pub fn token(&self) -> &Token {
        &self.token
    }

    /// Where the CPC's events go, to be given to the CPC before it makes
    /// any, so that a reply comes after every event before it (D224 note
    /// 2).
    pub fn events(&self) -> Events {
        Events(Arc::clone(&self.hub))
    }

    /// What ends the serving without a power-off order ([`Stopper`]).
    pub fn stopper(&self) -> Stopper {
        Stopper(Arc::clone(&self.hub))
    }

    /// Serves `cpc` until its reply to the power-off is sent: each
    /// connection on threads of its own, one service element at a time.
    pub fn serve<C: Cpc + ?Sized>(self, cpc: &C) {
        let (hub, token) = (&*self.hub, &self.token);
        thread::scope(|s| {
            loop {
                let accepted = self.listener.accept();
                if hub.finished() {
                    break;
                }
                let (stream, peer) = match accepted {
                    Ok(a) => a,
                    Err(e) => {
                        hub.say(Message::warning(
                            NOT_OPENED,
                            format!("a connection could not be accepted: {e}"),
                        ));
                        thread::sleep(Duration::from_millis(100));
                        continue;
                    }
                };
                let Some(id) = hub.accepted(&stream) else {
                    break;
                };
                let port = peer.port();
                let spawned = thread::Builder::new()
                    .name(format!("se-{port}"))
                    .spawn_scoped(s, move || {
                        connection(s, hub, cpc, token, &stream, port, id);
                        hub.forget(id);
                    });
                if spawned.is_err() {
                    hub.forget(id);
                }
            }
        });
    }
}

/// A connection from `port`: its opening, then its orders, until it ends.
fn connection<'scope, 'env, C: Cpc + ?Sized>(
    s: &'scope Scope<'scope, 'env>,
    hub: &'env Hub,
    cpc: &'env C,
    token: &Token,
    stream: &TcpStream,
    port: u16,
    id: u64,
) {
    let _ = stream.set_nodelay(true);
    let opening = read_frame(
        &mut Until::new(stream, Instant::now() + OPENING),
        MAX_OPENING,
    );
    let refused = match opening.as_deref().map(decode_to_cpc) {
        Ok(ToCpcFrame::Known(ToCpc::Open { token: t })) if token.matches(&t) => None,
        Ok(ToCpcFrame::Known(ToCpc::Open { .. })) => Some("a wrong token".to_string()),
        Ok(_) => Some("a first frame that is not the opening".into()),
        Err(e) if e.timed_out() => Some("no opening within 5 seconds".into()),
        Err(ReadError::Closed) => Some("no opening before the connection ended".into()),
        Err(e) => Some(format!("no opening: {e}")),
    };
    let writer = (
        stream.set_read_timeout(None),
        stream.try_clone(),
        stream.try_clone(),
    );
    let (None, (Ok(()), Ok(writer), Ok(current))) = (&refused, writer) else {
        // Said before the close, so that a service element that opens
        // once it has seen the close finds the warning before its own
        // FE0702I.
        let why = refused.unwrap_or_else(|| "the host's error".into());
        hub.say(Message::warning(
            NOT_OPENED,
            format!("a connection from port {port} is closed without an answer: {why}"),
        ));
        let _ = stream.shutdown(Shutdown::Both);
        return;
    };
    if !hub.attach(id, port, current) {
        let _ = stream.shutdown(Shutdown::Both);
        return;
    }
    let spawned = thread::Builder::new()
        .name(format!("se-{port}-out"))
        .spawn_scoped(s, move || write(hub, id, writer));
    if spawned.is_err() {
        hub.detach(id, || {
            Message::error(
                CLOSED,
                format!("the service element on port {port}: no thread to write"),
            )
        });
        return;
    }
    orders(hub, cpc, stream, port, id);
}

/// The orders of connection `id`, each carried out and its reply queued.
fn orders<C: Cpc + ?Sized>(hub: &Hub, cpc: &C, stream: &TcpStream, port: u16, id: u64) {
    let not_a_frame = |why: &dyn std::fmt::Display| {
        Message::error(
            NOT_A_FRAME,
            format!(
                "the service element on port {port} sent what is not a frame of the control \
                 connection ({why}); its connection is ended"
            ),
        )
    };
    loop {
        let bytes = match read_frame(&mut &*stream, MAX_FRAME) {
            Ok(bytes) => bytes,
            Err(ReadError::Closed) => {
                return hub.detach(id, || {
                    Message::info(
                        CLOSED,
                        format!(
                            "the service element on port {port} closed its connection; the CPC \
                             runs on"
                        ),
                    )
                });
            }
            Err(ReadError::Io(e)) => {
                return hub.detach(id, || {
                    Message::info(
                        CLOSED,
                        format!(
                            "the connection of the service element on port {port} ended ({e}); \
                             the CPC runs on"
                        ),
                    )
                });
            }
            Err(e) => return hub.detach(id, || not_a_frame(&e)),
        };
        let (order, answer) = match decode_to_cpc(&bytes) {
            // An order read after another service element took over is
            // not carried out.
            _ if !hub.is_current(id) => return,
            ToCpcFrame::Known(ToCpc::Order(order)) => (order.id, cpc.order(order)),
            ToCpcFrame::UnreadableOrder { id: order, why } => (
                order,
                Err(Refused {
                    id: order,
                    text: Message::error(
                        UNREADABLE,
                        format!(
                            "the CPC cannot read the order (a service element of a newer \
                             Ferrite?): {why}"
                        ),
                    )
                    .to_string(),
                }),
            ),
            ToCpcFrame::Known(ToCpc::Open { .. }) => {
                return hub.detach(id, || not_a_frame(&"a second opening"));
            }
            ToCpcFrame::Malformed(why) => return hub.detach(id, || not_a_frame(&why)),
        };
        let last = matches!(
            &answer,
            Ok(Reply {
                kind: ReplyKind::PoweredOff { .. },
                ..
            })
        );
        let reply = match answer {
            Ok(r) => FromCpc::Reply(r),
            Err(r) => FromCpc::Refused(r),
        };
        let frame = frame(&reply).unwrap_or_else(|_| {
            frame(&FromCpc::Refused(Refused {
                id: order,
                text: Message::error(
                    TOO_LONG,
                    "the reply is longer than the control connection takes; ask for less",
                )
                .to_string(),
            }))
            .unwrap_or_default()
        });
        let kind = if last { Kind::Last } else { Kind::Reply };
        hub.reply(id, Out { frame, kind });
        if last {
            return;
        }
    }
}

/// The writer of connection `id`: its queue, in order, until it is no
/// longer the current one or has written the reply to the power-off.
fn write(hub: &Hub, id: u64, mut stream: TcpStream) {
    while let Some(out) = hub.next(id) {
        if let Err(e) = stream.write_all(&out.frame) {
            return hub.unwritten(id, out, &e);
        }
        if out.kind == Kind::Last {
            let _ = stream.shutdown(Shutdown::Write);
            return hub.finish();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn event(kind: Kind) -> Out {
        Out {
            frame: vec![0; 10],
            kind,
        }
    }

    #[test]
    fn the_oldest_events_are_dropped_beyond_the_limit_but_not_a_diagnose_or_a_consoles_last() {
        let mut kept = Kept::default();
        kept.push(event(Kind::Proceed(9)));
        kept.push(event(Kind::TypedAhead(9)));
        kept.push(event(Kind::Diagnose));
        kept.push(event(Kind::Proceed(9)));
        kept.push(event(Kind::TypedAhead(9)));
        kept.push(event(Kind::Proceed(0x1F)));
        kept.push(event(Kind::Reply));
        for _ in 0..KEPT + 6 {
            kept.push(event(Kind::Other));
        }
        let (events, lost) = kept.take();
        // The first PROCEED and count of 009 went, and the six oldest
        // others; the Diagnose and the last PROCEED and count of each
        // console stayed.
        assert_eq!(lost, 8);
        assert_eq!(events.len(), KEPT + 4);
        let kinds: Vec<Kind> = events.iter().take(5).map(|o| o.kind).collect();
        assert_eq!(
            kinds,
            [
                Kind::Diagnose,
                Kind::Proceed(9),
                Kind::TypedAhead(9),
                Kind::Proceed(0x1F),
                Kind::Other
            ]
        );
        let (events, lost) = Kept::default().take();
        assert!(events.is_empty() && lost == 0);
    }
}
