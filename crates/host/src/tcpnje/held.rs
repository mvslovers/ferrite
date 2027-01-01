//! How a TCPNJE connection holds its partner back (D267): of the partner's
//! records at most [`WAITING`] wait for the guest, and then no more is read,
//! so that TCP holds the partner back and nothing is lost.
//!
//! Two sides that hold each other back while both write would stand for
//! good, as the station that writes takes no turn of its guest, which alone
//! makes room. So while this side writes, it reads on, up to [`MOST`]; then
//! the partner is held back in a write too. One that does not read either
//! would hold this side for good: when its write has stood for [`STUCK`], the
//! connection is given up.
//!
//! A partner that does not read keeps this side in its write, and with it
//! the station's thread. [`Held::give_up`] ends that from outside: at a
//! reset of the line, when no program drives it any more, and when one write
//! has stood for [`STANDING`].

use std::io::{self, Read};
use std::net::{Shutdown, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use crate::outbox;
use crate::server::WAITING;

/// The bytes of the partner's records that wait at most, while this side
/// writes.
pub const MOST: usize = 16 << 20;

/// How long one write may stand with [`MOST`] waiting. A write is a block of
/// 64 KiB at most, so that a partner which reads takes it, if it takes more
/// than about 1 KB a second.
pub const STUCK: Duration = Duration::from_secs(60);

/// How long a write may stand without the host taking any of it: with a partner that neither reads
/// nor sends nothing else ends it while a program drives the line, and the
/// station does not come to the partner's next OPEN (D281). Some minutes, as
/// a partner that its operator has stopped does not read either. One
/// that reads slowly is not one that stands.
pub const STANDING: Duration = Duration::from_secs(300);

/// What is written at a time, whose time [`STUCK`] is.
const BLOCK: usize = 1 << 16;

/// How often a write that waits tries again. Linux wakes a writer only when a
/// third of the connection's buffer is free, which with a slow partner can
/// take minutes; a new write takes what is free. Not on Windows, where a
/// connection cannot be used any more once a write ran out of time.
#[cfg(unix)]
const AGAIN: Duration = Duration::from_millis(500);

/// What a record counts beside its bytes, about what it takes in storage.
const RECORD: usize = 64;

/// A write of a [`BLOCK`].
#[derive(Clone, Copy, Debug)]
struct Writing {
    since: Instant,
    /// When the host took some of it last.
    taken: Instant,
}

#[derive(Debug, Default)]
struct State {
    /// The records that wait for the guest, and their bytes.
    records: usize,
    bytes: usize,
    /// This side is in a write.
    writing: Option<Writing>,
    /// Why the connection was given up in a write.
    why: Option<String>,
}

/// Why a write failed, and with it the connection.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Failed {
    /// It was given up meanwhile: why.
    GivenUp(String),
    /// The host's error: the partner is gone, and what it sent before can
    /// still be read.
    Broken(String),
}

/// A connection's records that wait, and its write.
#[derive(Debug)]
pub struct Held {
    state: Mutex<State>,
    changed: Condvar,
    /// The connection, to end it.
    stream: TcpStream,
    /// It was ended, or broke in a write: its reader takes what the host
    /// still has, and waits for no more.
    ended: AtomicBool,
    most: usize,
    stuck: Duration,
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
    /// Of the connection with this handle; `most` is [`MOST`], `stuck`
    /// [`STUCK`].
    pub fn new(stream: TcpStream, most: usize, stuck: Duration) -> Arc<Self> {
        // It holds for all handles of the connection.
        #[cfg(unix)]
        let _ = stream.set_write_timeout(Some(AGAIN));
        Arc::new(Self {
            state: Mutex::default(),
            changed: Condvar::new(),
            stream,
            ended: AtomicBool::new(false),
            most,
            stuck,
        })
    }

    /// A place for a record of this length, once there is one. None if the
    /// connection is given up: this side's write does not end, and too much
    /// waits. The write that fails tells why.
    pub fn place(self: &Arc<Self>, length: usize) -> Option<Place> {
        let bytes = length + RECORD;
        let mut s = self.state.lock().unwrap();
        while s.records >= WAITING {
            let Some(Writing { since, .. }) = s.writing else {
                s = self.changed.wait(s).unwrap();
                continue;
            };
            if s.bytes + bytes <= self.most {
                break;
            }
            let left = self.stuck.saturating_sub(since.elapsed());
            if !left.is_zero() {
                s = self.changed.wait_timeout(s, left).unwrap().0;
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
    pub fn write(&self, stream: &mut TcpStream, bytes: &[u8]) -> Result<(), Failed> {
        let written = bytes.chunks(BLOCK).try_for_each(|block| {
            let now = Instant::now();
            self.state.lock().unwrap().writing = Some(Writing {
                since: now,
                taken: now,
            });
            self.changed.notify_all();
            self.write_block(stream, block)
        });
        let mut s = self.state.lock().unwrap();
        s.writing = None;
        match (s.why.take(), written) {
            (Some(why), _) => Err(Failed::GivenUp(why)),
            (None, written) => written.map_err(|e: io::Error| {
                // Nothing else need end the reader: the partner may be out of
                // reach, and a shutdown does not wake it on Windows.
                self.ended.store(true, Ordering::SeqCst);
                Failed::Broken(e.to_string())
            }),
        }
    }

    fn write_block(&self, stream: &mut TcpStream, mut block: &[u8]) -> io::Result<()> {
        while !block.is_empty() {
            match outbox::write_some(stream, block, &self.ended) {
                Ok(0) => return Err(io::ErrorKind::WriteZero.into()),
                Ok(n) => {
                    block = &block[n..];
                    if let Some(w) = &mut self.state.lock().unwrap().writing {
                        w.taken = Instant::now();
                    }
                }
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                // Nothing of it in [`AGAIN`].
                #[cfg(unix)]
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => {}
                Err(e) => return Err(e),
            }
        }
        Ok(())
    }

    /// When the host took something last of the write that this side is in.
    pub fn writing(&self) -> Option<Instant> {
        self.state.lock().unwrap().writing.map(|w| w.taken)
    }

    /// Gives the connection up if this side is in a write, which fails then
    /// and tells `why`.
    pub fn give_up(&self, why: &str) {
        let mut s = self.state.lock().unwrap();
        if s.writing.is_some() {
            self.end(&mut s, why);
        }
    }

    fn end(&self, s: &mut State, why: &str) {
        s.why.get_or_insert_with(|| why.to_string());
        outbox::end(&self.stream, &self.ended);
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
    /// The link has this connection now; none if it cannot be held.
    pub fn connected(&self, held: Option<Arc<Held>>) {
        *self.held.lock().unwrap() = held;
    }

    /// Ends the link's latest connection, `stream`, and its reader with it.
    pub fn close(&self, stream: &TcpStream) {
        match self.held() {
            Some(held) => outbox::end(stream, &held.ended),
            None => drop(stream.shutdown(Shutdown::Both)),
        }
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
    use std::io::Write;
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
            let Failed::GivenUp(why) = e else {
                panic!("{e:?}");
            };
            done.send(why).unwrap();
        });
        // In the write that does not come back.
        let mut seen = 0;
        while seen < 5 {
            thread::sleep(Duration::from_millis(20));
            seen = if held.writing().is_some() {
                seen + 1
            } else {
                0
            };
        }
        end
    }

    const SOON: Duration = Duration::from_secs(10);

    /// Longer than two looks of a reader.
    const LOOKS: Duration = Duration::from_millis(600);

    #[test]
    fn the_partner_is_held_back_until_a_record_is_taken() {
        let (stream, _partner) = connection();
        let held = Held::new(stream, MOST, STUCK);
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
        let stuck_for = Duration::from_secs(1);
        let most = 100 * (936 + RECORD);
        let held = Held::new(stream.try_clone().unwrap(), most, stuck_for);
        let end = stuck(&held, stream);
        let places: Vec<Place> = std::iter::from_fn(|| held.place(936)).collect();
        assert_eq!(places.len(), 100);
        assert_eq!(
            end.recv_timeout(SOON).unwrap(),
            "the partner does not read, and 100 of its records wait"
        );
        // Not in a write any more: held back as before.
        assert!(held.writing().is_none());
    }

    /// With the most waiting, a partner that reads is held back and not given
    /// up, however many writes there are.
    #[test]
    fn a_partner_that_reads_is_held_back_at_the_most() {
        let (mut stream, mut partner) = connection();
        let stuck_for = Duration::from_millis(500);
        let held = Held::new(stream.try_clone().unwrap(), 20 * (936 + RECORD), stuck_for);
        thread::spawn(move || io::copy(&mut partner, &mut io::sink()));
        let (got, next) = channel();
        let reader = Arc::clone(&held);
        thread::spawn(move || while got.send(reader.place(936)).is_ok() {});
        let end = Instant::now() + 3 * stuck_for;
        while Instant::now() < end {
            held.write(&mut stream, &[0; 1 << 16]).unwrap();
        }
        let places: Vec<_> = next.try_iter().collect();
        assert!((WAITING..=20).contains(&places.len()), "{}", places.len());
        assert!(places.iter().all(Option::is_some));
    }

    /// A write that breaks while the partner keeps the connection: the
    /// reader gets what came before, and then the end.
    #[test]
    fn a_write_that_breaks_ends_the_reader() {
        let (mut stream, mut partner) = connection();
        let held = Held::new(stream.try_clone().unwrap(), MOST, STUCK);
        partner.write_all(b"before").unwrap();
        let reading = stream.try_clone().unwrap();
        let reader = Arc::clone(&held);
        let (got, all) = channel();
        thread::spawn(move || {
            let mut s = Reading {
                stream: reading,
                held: &reader,
            };
            let mut bytes = Vec::new();
            let read = s.read_to_end(&mut bytes).map_err(|e| e.kind());
            got.send((read, bytes)).unwrap();
        });
        // While the connection is good, the reader waits.
        assert!(all.recv_timeout(LOOKS).is_err());
        stream.shutdown(Shutdown::Write).unwrap();
        let broken = held.write(&mut stream, b"after");
        assert!(matches!(broken, Err(Failed::Broken(_))), "{broken:?}");
        let (read, bytes) = all.recv_timeout(SOON).unwrap();
        assert_eq!((read, &bytes[..]), (Ok(6), &b"before"[..]));
        drop(partner);
    }

    /// A write that does not come back is ended from outside; a connection
    /// that is in none is left.
    #[test]
    fn a_write_is_given_up() {
        let (stream, _partner) = connection();
        let held = Held::new(stream.try_clone().unwrap(), MOST, STUCK);
        held.give_up("not in a write");
        let end = stuck(&held, stream);
        held.give_up("the line was reset");
        assert_eq!(end.recv_timeout(SOON).unwrap(), "the line was reset");
    }
}
