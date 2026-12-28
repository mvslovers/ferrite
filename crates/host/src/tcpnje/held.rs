//! How a TCPNJE connection holds its partner back (D267): of the partner's
//! records at most [`WAITING`] wait for the guest, and then no more is read,
//! so that TCP holds the partner back and nothing is lost.
//!
//! Two sides that hold each other back while both write would stand for
//! good, as the station that writes takes no turn of its guest, which alone
//! makes room. So while this side writes, it reads on, up to [`MOST`]; a
//! partner that sends more and does not read itself loses the connection.
//!
//! A partner that does not read keeps this side in its write, and with it
//! the station's thread. [`Held::give_up`] ends that from outside: at a
//! reset of the line, and when no program drives it any more.

use std::io::{self, Read, Write};
use std::net::{Shutdown, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

use crate::outbox;
use crate::server::WAITING;

/// The bytes of the partner's records that wait at most, while this side
/// writes.
pub const MOST: usize = 16 << 20;

/// What a record counts beside its bytes, about what it takes in storage.
const RECORD: usize = 64;

#[derive(Debug, Default)]
struct State {
    /// The records that wait for the guest, and their bytes.
    records: usize,
    bytes: usize,
    /// This side is in a write.
    writing: bool,
    /// Why the connection was given up in a write.
    why: Option<String>,
}

/// A connection's records that wait, and its write.
#[derive(Debug)]
pub struct Held {
    state: Mutex<State>,
    changed: Condvar,
    /// The connection, to end it.
    stream: TcpStream,
    /// It was ended, for its reader.
    ended: AtomicBool,
    most: usize,
}

/// The place of a record that waits; dropped, it is free.
#[derive(Debug)]
pub struct Place {
    held: Arc<Held>,
    bytes: usize,
}

impl Drop for Place {
    fn drop(&mut self) {
        let mut s = self.held.state.lock().unwrap();
        s.records -= 1;
        s.bytes -= self.bytes;
        drop(s);
        self.held.changed.notify_all();
    }
}

impl Held {
    /// Of the connection with this handle; `most` is [`MOST`].
    pub fn new(stream: TcpStream, most: usize) -> Arc<Self> {
        Arc::new(Self {
            state: Mutex::default(),
            changed: Condvar::new(),
            stream,
            ended: AtomicBool::new(false),
            most,
        })
    }

    /// A place for a record of this length, once there is one. None if the
    /// connection is given up: this side writes, and too much waits. The
    /// write that fails tells why.
    pub fn place(self: &Arc<Self>, length: usize) -> Option<Place> {
        let bytes = length + RECORD;
        let mut s = self.state.lock().unwrap();
        while s.records >= WAITING {
            if !s.writing {
                s = self.changed.wait(s).unwrap();
            } else if s.bytes + bytes <= self.most {
                break;
            } else {
                let why = format!(
                    "the partner does not read, and {} of its records wait",
                    s.records
                );
                self.end(&mut s, &why);
                return None;
            }
        }
        s.records += 1;
        s.bytes += bytes;
        Some(Place {
            held: Arc::clone(self),
            bytes,
        })
    }

    /// Writes `bytes` to the connection.
    ///
    /// # Errors
    ///
    /// Why the connection is lost: it was given up meanwhile, or the host's
    /// error.
    pub fn write(&self, stream: &mut TcpStream, bytes: &[u8]) -> Result<(), String> {
        self.state.lock().unwrap().writing = true;
        self.changed.notify_all();
        let written = stream.write_all(bytes);
        let mut s = self.state.lock().unwrap();
        s.writing = false;
        match (s.why.take(), written) {
            (Some(why), _) => Err(why),
            (None, written) => written.map_err(|e: io::Error| e.to_string()),
        }
    }

    /// Whether this side is in a write.
    pub fn writing(&self) -> bool {
        self.state.lock().unwrap().writing
    }

    /// Gives the connection up if this side is in a write, which fails then
    /// and tells `why`.
    pub fn give_up(&self, why: &str) {
        let mut s = self.state.lock().unwrap();
        if s.writing {
            self.end(&mut s, why);
        }
    }

    fn end(&self, s: &mut State, why: &str) {
        s.why.get_or_insert_with(|| why.to_string());
        self.ended.store(true, Ordering::SeqCst);
        let _ = self.stream.shutdown(Shutdown::Both);
    }
}

/// Reads from the connection, until it is given up.
pub struct Reading<'a> {
    /// The connection.
    pub stream: TcpStream,
    /// Its records that wait.
    pub held: &'a Held,
}

impl Read for Reading<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        outbox::read(&self.stream, buf, &self.held.ended)
    }
}

/// What the threads of a link have together.
#[derive(Debug, Default)]
pub struct Shared {
    /// The link's latest connection.
    held: Mutex<Option<Arc<Held>>>,
    /// The resets of the line that the station has not acted on.
    resets: Mutex<usize>,
    acted: Condvar,
}

impl Shared {
    /// The link has this connection now.
    pub fn connected(&self, held: Arc<Held>) {
        *self.held.lock().unwrap() = Some(held);
    }

    /// The link's latest connection.
    pub fn held(&self) -> Option<Arc<Held>> {
        self.held.lock().unwrap().clone()
    }

    /// The station is about to be told of a reset.
    pub fn resetting(&self) {
        *self.resets.lock().unwrap() += 1;
    }

    /// The station has acted on it.
    pub fn reset(&self) {
        *self.resets.lock().unwrap() -= 1;
        self.acted.notify_all();
    }

    /// Whether the station acts on every reset within `time`.
    pub fn resets_done(&self, time: Duration) -> bool {
        let resets = self.resets.lock().unwrap();
        let (resets, _) = self
            .acted
            .wait_timeout_while(resets, time, |n| *n > 0)
            .unwrap();
        *resets == 0
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;
    use std::sync::mpsc::channel;
    use std::thread;

    /// A connection: this side's stream, and the partner's.
    fn connection() -> (TcpStream, TcpStream) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let partner = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        (listener.accept().unwrap().0, partner)
    }

    /// A write that the partner does not read, on a thread of its own: what
    /// comes of it.
    fn stuck(held: &Arc<Held>, mut stream: TcpStream) -> std::sync::mpsc::Receiver<String> {
        let (done, end) = channel();
        let writer = Arc::clone(held);
        thread::spawn(move || {
            let e = loop {
                if let Err(e) = writer.write(&mut stream, &[0; 1 << 20]) {
                    break e;
                }
            };
            done.send(e).unwrap();
        });
        // In the write that does not come back.
        let mut seen = 0;
        while seen < 5 {
            thread::sleep(Duration::from_millis(20));
            seen = if held.writing() { seen + 1 } else { 0 };
        }
        end
    }

    const SOON: Duration = Duration::from_secs(10);

    #[test]
    fn the_partner_is_held_back_until_a_record_is_taken() {
        let (stream, _partner) = connection();
        let held = Held::new(stream, MOST);
        let mut places: Vec<Place> = (0..WAITING).map(|_| held.place(9).unwrap()).collect();
        let (got, next) = channel();
        let reader = Arc::clone(&held);
        thread::spawn(move || got.send(reader.place(9).is_some()).unwrap());
        assert!(next.recv_timeout(Duration::from_millis(100)).is_err());
        places.pop();
        assert_eq!(next.recv_timeout(SOON), Ok(true));
    }

    /// While this side writes, the partner is read on, up to the most; then
    /// the connection is given up, and the write tells why.
    #[test]
    fn a_partner_is_read_on_while_this_side_writes() {
        let (stream, _partner) = connection();
        let held = Held::new(stream.try_clone().unwrap(), 100 * (936 + RECORD));
        let end = stuck(&held, stream);
        let places: Vec<Place> = std::iter::from_fn(|| held.place(936)).collect();
        assert_eq!(places.len(), 100);
        assert_eq!(
            end.recv_timeout(SOON).unwrap(),
            "the partner does not read, and 100 of its records wait"
        );
        // Not in a write any more: held back as before.
        assert!(!held.writing());
    }

    /// A write that does not come back is ended from outside; a connection
    /// that is in none is left.
    #[test]
    fn a_write_is_given_up() {
        let (stream, _partner) = connection();
        let held = Held::new(stream.try_clone().unwrap(), MOST);
        held.give_up("not in a write");
        let end = stuck(&held, stream);
        held.give_up("the line was reset");
        assert_eq!(end.recv_timeout(SOON).unwrap(), "the line was reset");
    }
}
