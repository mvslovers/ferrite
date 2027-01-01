//! The service element's end of the control connection (D229): a
//! [`Cpc`] whose orders go to a CPC process over TCP on the loopback, with
//! the receiver of its events.
//!
//! It opens with the token of the CPC's files (Q3), waiting 5 seconds for
//! the connection and 5 for the CPC's opening, so that a port a dead CPC
//! left, now another program's, gives "no CPC" rather than a hang (Q6).
//! An order out when the connection ends, and each one after it, is
//! refused with FE0711E; the receiver ends, and [`Remote::ending`] says
//! whether by the power-off or by a lost connection. It does not open
//! again by itself.

use std::collections::VecDeque;
use std::io::Write;
use std::mem;
use std::net::{Ipv4Addr, SocketAddr, TcpStream};
use std::sync::mpsc::{self, Receiver, Sender, SyncSender};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread::{self, JoinHandle};
use std::time::Instant;

use ferrite_http::endable::Endable;

use crate::files::Files;
use crate::number::{
    ENDED, EVENT_SKIPPED, LOST, NO_CPC, NOT_A_FRAME, OUTCOME_UNKNOWN, TOO_LONG, UNREADABLE,
};
use crate::wire::{
    FromCpc, FromCpcFrame, MAX_FRAME, MAX_OPENING, OPENING, ReadError, ToCpc, Until,
    decode_from_cpc, frame, read_frame,
};
use crate::{Cpc, Event, Message, Order, Refused, Reply, ReplyKind};

/// How a connection to a CPC ended.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Ending {
    /// After the reply to the power-off (D224 note 6).
    PoweredOff,
    /// Without a power-off: the CPC may run on (D229 Q6). The message is
    /// also the last event.
    Lost(Message),
}

/// What the reader shares with the orders.
struct Shared {
    /// The orders out, in the order they were sent, which is the order
    /// of their replies, as the CPC carries out one connection's orders
    /// one at a time.
    waiting: VecDeque<(u64, SyncSender<Result<Reply, Refused>>)>,
    /// How the connection ended.
    ending: Option<Ending>,
    /// The service element closes it ([`Remote`]'s drop): no message.
    closing: bool,
}

/// A CPC process, under the control of this service element.
pub struct Remote {
    /// The connection. Its reader and its writer share the one handle: a
    /// clone of it is one that, on Windows, a CPC process started later
    /// inherits. A CPC process that hangs does not keep its drop from
    /// ending the reader.
    stream: Arc<Endable>,
    /// Held while an order's frame is written, which is written whole.
    writing: Mutex<()>,
    shared: Arc<Mutex<Shared>>,
    reader: Option<JoinHandle<()>>,
}

/// The message that no CPC answers.
fn no_cpc(why: impl std::fmt::Display) -> Message {
    Message::error(NO_CPC, format!("no CPC answers: {why}"))
}

/// The refusal of an order out when the connection ended (D229 Q6).
fn outcome_unknown(id: u64) -> Refused {
    Refused {
        id,
        text: Message::error(
            OUTCOME_UNKNOWN,
            "the connection to the CPC ended; whether the order was carried out is not known",
        )
        .to_string(),
    }
}

fn lock(shared: &Mutex<Shared>) -> MutexGuard<'_, Shared> {
    shared.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Remote {
    /// Opens the CPC process of the files `files` (D229 Q7): reads its
    /// port and token, and connects ([`Remote::connect`]).
    pub fn open(files: &Files) -> Result<(Self, Receiver<Event>), Message> {
        let (port, token) = files
            .read()
            .map_err(|e| no_cpc(format!("its files ({}): {e}", files.port.display())))?;
        Self::connect(port, &token)
    }

    /// Connects to the CPC process listening on `port` of the loopback
    /// and opens with `token`; gives its events from then on, the ones it
    /// kept while no service element was connected first (D229 Q5), after
    /// FE0709W if it dropped some.
    pub fn connect(port: u16, token: &str) -> Result<(Self, Receiver<Event>), Message> {
        let at = SocketAddr::from((Ipv4Addr::LOCALHOST, port));
        let stream = TcpStream::connect_timeout(&at, OPENING)
            .map_err(|e| no_cpc(format!("port {port}: {e}")))?;
        let _ = stream.set_nodelay(true);
        let open = frame(&ToCpc::Open {
            token: token.to_string(),
        })
        .map_err(|_| no_cpc("its token is too long"))?;
        (&stream)
            .write_all(&open)
            .map_err(|e| no_cpc(format!("port {port}: {e}")))?;
        let opening = read_frame(
            &mut Until::new(&stream, Instant::now() + OPENING),
            MAX_OPENING,
        );
        let lost = match opening.as_deref().map(decode_from_cpc) {
            Ok(FromCpcFrame::Known(FromCpc::Opened { lost })) => lost,
            Ok(_) => return Err(no_cpc(format!("port {port} answers, but not as a CPC"))),
            Err(e) if e.timed_out() => {
                return Err(no_cpc(format!(
                    "port {port} gave no opening within 5 seconds"
                )));
            }
            Err(ReadError::Closed) => {
                return Err(no_cpc(format!(
                    "port {port} closed the connection without an opening (not this CPC's token?)"
                )));
            }
            Err(e) => return Err(no_cpc(format!("port {port}: {e}"))),
        };
        stream
            .set_read_timeout(None)
            .map_err(|e| no_cpc(format!("port {port}: {e}")))?;
        let (events, received) = mpsc::channel();
        if lost > 0 {
            let _ = events.send(Event::Message(Message::warning(
                LOST,
                format!("the CPC dropped {lost} events while no service element was connected"),
            )));
        }
        let shared = Arc::new(Mutex::new(Shared {
            waiting: VecDeque::new(),
            ending: None,
            closing: false,
        }));
        let stream = Arc::new(Endable::new(stream));
        let reader = thread::Builder::new()
            .name(format!("cpc-{port}"))
            .spawn({
                let (stream, shared) = (Arc::clone(&stream), Arc::clone(&shared));
                move || read(&stream, &shared, &events)
            })
            .map_err(|e| no_cpc(format!("its reader: {e}")))?;
        Ok((
            Self {
                stream,
                writing: Mutex::new(()),
                shared,
                reader: Some(reader),
            },
            received,
        ))
    }

    /// How the connection ended, once it has.
    pub fn ending(&self) -> Option<Ending> {
        lock(&self.shared).ending.clone()
    }
}

impl Cpc for Remote {
    fn order(&self, order: Order) -> Result<Reply, Refused> {
        let id = order.id;
        let bytes = frame(&ToCpc::Order(order)).map_err(|_| Refused {
            id,
            text: Message::error(
                TOO_LONG,
                "the order is longer than the control connection takes (64 MiB)",
            )
            .to_string(),
        })?;
        let (tx, rx) = mpsc::sync_channel(1);
        {
            // The order's place among those out is its place on the wire.
            let _writing = self.writing.lock().unwrap_or_else(PoisonError::into_inner);
            {
                let mut shared = lock(&self.shared);
                match &shared.ending {
                    Some(Ending::PoweredOff) => {
                        return Err(Refused {
                            id,
                            text: "the CPC is powered off".into(),
                        });
                    }
                    Some(Ending::Lost(_)) => return Err(outcome_unknown(id)),
                    None => shared.waiting.push_back((id, tx)),
                }
            }
            if (&*self.stream).write_all(&bytes).is_err() {
                // The reader sees the end and refuses what is out.
                self.stream.end();
            }
        }
        rx.recv().unwrap_or_else(|_| Err(outcome_unknown(id)))
    }
}

impl Drop for Remote {
    /// Closes the connection; the CPC runs on (D229 Q10).
    fn drop(&mut self) {
        lock(&self.shared).closing = true;
        self.stream.end();
        if let Some(r) = self.reader.take() {
            let _ = r.join();
        }
    }
}

/// The connection's reader: the events to `events` in their order, each
/// reply to its order, until the connection ends.
fn read(stream: &Endable, shared: &Mutex<Shared>, events: &Sender<Event>) {
    let mut skipped = false;
    let mut off = false;
    let ending = loop {
        let bytes = match read_frame(&mut &*stream, MAX_FRAME) {
            // After the reply to the power-off the CPC sends nothing more.
            _ if off => break Ending::PoweredOff,
            Ok(bytes) => bytes,
            Err(ReadError::Closed) => {
                break Ending::Lost(Message::error(ENDED, "the CPC closed the connection"));
            }
            Err(e) => {
                break Ending::Lost(Message::error(
                    ENDED,
                    format!("the connection to the CPC ended: {e}"),
                ));
            }
        };
        let answer = match decode_from_cpc(&bytes) {
            FromCpcFrame::Known(FromCpc::Event(e)) => {
                let _ = events.send(e);
                continue;
            }
            FromCpcFrame::UnknownEvent(why) => {
                if !skipped {
                    skipped = true;
                    let _ = events.send(Event::Message(Message::warning(
                        EVENT_SKIPPED,
                        format!(
                            "an event of the CPC cannot be read and is skipped, as are further \
                             ones without this message (a CPC of a newer Ferrite?): {why}"
                        ),
                    )));
                }
                continue;
            }
            FromCpcFrame::Known(FromCpc::Reply(r)) => Ok(r),
            FromCpcFrame::Known(FromCpc::Refused(r)) => Err(r),
            FromCpcFrame::UnreadableReply { id, why } => Err(Refused {
                id,
                text: Message::error(
                    UNREADABLE,
                    format!("the CPC's reply cannot be read (a CPC of a newer Ferrite?): {why}"),
                )
                .to_string(),
            }),
            FromCpcFrame::Known(FromCpc::Opened { .. }) => {
                break Ending::Lost(not_a_frame("a second opening"));
            }
            FromCpcFrame::Malformed(why) => break Ending::Lost(not_a_frame(&why)),
        };
        let id = match &answer {
            Ok(r) => r.id,
            Err(r) => r.id,
        };
        let waiter = {
            let mut shared = lock(shared);
            match shared.waiting.front() {
                Some((w, _)) if *w == id => shared.waiting.pop_front(),
                _ => None,
            }
        };
        let Some((_, tx)) = waiter else {
            break Ending::Lost(not_a_frame(&format!(
                "a reply to order {id}, which is not the one out"
            )));
        };
        off = matches!(
            &answer,
            Ok(Reply {
                kind: ReplyKind::PoweredOff { .. },
                ..
            })
        );
        let _ = tx.send(answer);
    };
    let waiting = {
        let mut shared = lock(shared);
        if let (Ending::Lost(m), false) = (&ending, shared.closing) {
            let _ = events.send(Event::Message(m.clone()));
        }
        shared.ending = Some(ending);
        mem::take(&mut shared.waiting)
    };
    for (id, tx) in waiting {
        let _ = tx.send(Err(outcome_unknown(id)));
    }
    stream.end();
}

/// The message that the CPC sent what is not a frame of its kind.
fn not_a_frame(why: &str) -> Message {
    Message::error(
        NOT_A_FRAME,
        format!(
            "the CPC sent what is not a frame of the control connection ({why}); the connection ends"
        ),
    )
}
