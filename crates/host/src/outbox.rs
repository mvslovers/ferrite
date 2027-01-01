//! What the machine sends to a client, bounded (D267). A device never waits
//! for its client: what it sends is queued for a thread that writes it to
//! the connection.
//!
//! The rule is in one place, [`Outbox::send`]: with [`UNREAD`] bytes
//! waiting it takes no more and gives back what it was given. What follows
//! from that is the caller's: a display or a console ends the session
//! ([`Client`]), as its output cannot be left out; a device whose output
//! must not be lost keeps it and is not ready.

use std::io::{self, Read, Write};
use std::net::{Shutdown, TcpStream};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::{Duration, Instant};

use rustix::event::{PollFd, PollFlags, Timespec, poll};
use rustix::io::Errno;

/// The bytes that wait for a client at most, looked at before the next
/// output, so that a long one alone ends no session. A 3215 here has no
/// print time, and a program can type some MB faster than a good client on
/// a slow line takes them.
pub const UNREAD: usize = 16 << 20;

/// What a piece of output counts beside its bytes, about what it takes in
/// storage.
const PIECE: usize = 64;

/// Why an output was not taken.
#[derive(Debug, PartialEq, Eq)]
pub enum Refused {
    /// Too much waits for the client: the output again.
    Full(Vec<u8>),
    /// Nobody writes to the connection any more.
    Gone,
}

/// The machine's end of the queue.
#[derive(Clone, Debug)]
pub struct Outbox {
    pieces: Sender<Vec<u8>>,
    waiting: Arc<AtomicUsize>,
    /// The writer's end is gone.
    gone: Arc<AtomicBool>,
    most: usize,
}

/// The writer's end of the queue.
#[derive(Debug)]
pub struct Unread {
    pieces: Receiver<Vec<u8>>,
    waiting: Arc<AtomicUsize>,
    gone: Arc<AtomicBool>,
}

impl Drop for Unread {
    fn drop(&mut self) {
        self.gone.store(true, Ordering::SeqCst);
    }
}

/// A queue for one connection, of [`UNREAD`] bytes.
pub fn outbox() -> (Outbox, Unread) {
    outbox_of(UNREAD)
}

/// A queue for one connection, of `most` bytes.
pub fn outbox_of(most: usize) -> (Outbox, Unread) {
    let (sender, receiver) = channel();
    let waiting = Arc::new(AtomicUsize::new(0));
    let gone = Arc::new(AtomicBool::new(false));
    let outbox = Outbox {
        pieces: sender,
        waiting: Arc::clone(&waiting),
        gone: Arc::clone(&gone),
        most,
    };
    let unread = Unread {
        pieces: receiver,
        waiting,
        gone,
    };
    (outbox, unread)
}

impl Outbox {
    /// Queues `bytes`, without waiting.
    ///
    /// # Errors
    ///
    /// They are not queued: too much waits already, or the writer is gone.
    pub fn send(&self, bytes: Vec<u8>) -> Result<(), Refused> {
        // First: what waited for a writer that is gone counts no more.
        if self.gone.load(Ordering::SeqCst) {
            return Err(Refused::Gone);
        }
        if self.waiting.load(Ordering::SeqCst) >= self.most {
            return Err(Refused::Full(bytes));
        }
        let size = bytes.len() + PIECE;
        self.waiting.fetch_add(size, Ordering::SeqCst);
        self.pieces.send(bytes).map_err(|_| Refused::Gone)
    }
}

impl Unread {
    /// Hands each piece to `write` as it comes, until the machine's end is
    /// gone or a write fails. A piece counts until it is written.
    pub fn write_all(self, mut write: impl FnMut(Vec<u8>) -> io::Result<()>) {
        for bytes in &self.pieces {
            let size = bytes.len() + PIECE;
            if write(bytes).is_err() {
                break;
            }
            self.waiting.fetch_sub(size, Ordering::SeqCst);
        }
    }
}

/// How often a read looks whether its connection was ended.
const LOOK: Duration = Duration::from_millis(250);

/// What Windows takes of a write at once when it has any room.
const AT_ONCE: usize = 64 << 10;

/// Ends the connection of `stream`, and with it a read and a write of it that
/// wait on other threads and look at `ended`.
pub fn end(stream: &TcpStream, ended: &AtomicBool) {
    ended.store(true, Ordering::SeqCst);
    let _ = stream.shutdown(Shutdown::Both);
}

/// Writes `bytes` to `stream`, until `ended` is set ([`write_some`]).
///
/// # Errors
///
/// The host's.
pub fn write(stream: &TcpStream, mut bytes: &[u8], ended: &AtomicBool) -> io::Result<()> {
    while !bytes.is_empty() {
        match write_some(stream, bytes, ended) {
            Ok(0) => return Err(io::ErrorKind::WriteZero.into()),
            Ok(n) => bytes = &bytes[n..],
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
    }
    Ok(())
}

/// Writes what the host takes of `bytes`; an error once `ended` is set. A
/// shutdown of another handle ends a write that waits, but not on Windows,
/// where it stood until the partner read or went (tried). There it waits in a
/// poll, and writes no more than the host takes at once when it has room.
///
/// # Errors
///
/// The host's.
pub fn write_some(mut stream: &TcpStream, bytes: &[u8], ended: &AtomicBool) -> io::Result<usize> {
    if cfg!(not(windows)) {
        return stream.write(bytes);
    }
    loop {
        if ended.load(Ordering::SeqCst) {
            return Err(io::ErrorKind::BrokenPipe.into());
        }
        if wait(stream, PollFlags::OUT, LOOK)? {
            return stream.write(&bytes[..bytes.len().min(AT_ONCE)]);
        }
    }
}

/// Reads from `stream`, until there is something or `ended` is set: then the
/// end. A shutdown of another handle does it alone on Linux; on Windows the
/// thread that reads stayed in its read (seen in CI), so whoever ends the
/// connection does it by [`end`].
///
/// # Errors
///
/// The host's.
pub fn read(stream: &TcpStream, buf: &mut [u8], ended: &AtomicBool) -> io::Result<usize> {
    read_until(stream, buf, ended, None)
}

/// [`read`], that waits until `until` at most.
///
/// The wait is a poll and no time limit of the read itself: Windows cancels a
/// read that runs out of time, and its documentation of `SO_RCVTIMEO` warns of
/// data lost when that meets their arrival. So the connection's own error at
/// the end of its keepalive is told from a wait that is over, too.
///
/// # Errors
///
/// The host's; [`io::ErrorKind::TimedOut`] when the time is over, or when the
/// other end's host gives no answer.
pub fn read_until(
    mut stream: &TcpStream,
    buf: &mut [u8],
    ended: &AtomicBool,
    until: Option<Instant>,
) -> io::Result<usize> {
    loop {
        let left = until.map_or(LOOK, |u| u.saturating_duration_since(Instant::now()));
        if left.is_zero() {
            return Err(io::ErrorKind::TimedOut.into());
        }
        if ready(stream, left.min(LOOK))? {
            return stream.read(buf);
        }
        if ended.load(Ordering::SeqCst) {
            return Ok(0);
        }
    }
}

/// Whether a read of `stream` has something to give within `time`: data, the
/// end, or an error.
///
/// # Errors
///
/// The host's.
pub fn ready(stream: &TcpStream, time: Duration) -> io::Result<bool> {
    wait(stream, PollFlags::IN, time)
}

/// Waits for `what` of `stream`, at most `time`: whether it is there.
fn wait(stream: &TcpStream, what: PollFlags, time: Duration) -> io::Result<bool> {
    // Whole milliseconds, which is what Windows waits in, rounded up so that
    // the last piece is not spent in waits of none.
    let wait = Duration::from_millis(time.as_micros().div_ceil(1000) as u64);
    let wait = Timespec::try_from(wait).expect("a short time");
    match poll(&mut [PollFd::new(stream, what)], Some(&wait)) {
        Ok(n) => Ok(n > 0),
        Err(Errno::INTR) => Ok(false),
        Err(e) => Err(e.into()),
    }
}

/// Closes the connection with a reset: its client gets an error, and not
/// the end of a connection that did what it was for. Other handles of it
/// have to be closed before.
pub fn reset(stream: TcpStream) {
    let _ = socket2::SockRef::from(&stream).set_linger(Some(Duration::ZERO));
}

/// The client of a display or a console, for the device. When too much waits
/// for it, its connection is ended, which ends its session.
#[derive(Debug)]
pub struct Client {
    outbox: Outbox,
    stream: TcpStream,
    ended: Arc<AtomicBool>,
    unread: Arc<AtomicBool>,
}

impl Client {
    /// The client of `stream`, a handle of its connection.
    pub fn new(outbox: Outbox, stream: TcpStream) -> Self {
        Self {
            outbox,
            stream,
            ended: Arc::default(),
            unread: Arc::default(),
        }
    }

    /// Set once its connection was ended because it does not read.
    pub fn unread(&self) -> Arc<AtomicBool> {
        Arc::clone(&self.unread)
    }

    /// For [`end`]: set once this side has ended its connection.
    pub fn ended(&self) -> Arc<AtomicBool> {
        Arc::clone(&self.ended)
    }

    /// Queues `bytes` for the client, without waiting for it. False if it
    /// gets no more: it went, or it does not read, and its connection is
    /// ended.
    pub fn send(&self, bytes: Vec<u8>) -> bool {
        if self.ended.load(Ordering::SeqCst) {
            return false;
        }
        match self.outbox.send(bytes) {
            Ok(()) => true,
            Err(Refused::Gone) => false,
            Err(Refused::Full(_)) => {
                self.unread.store(true, Ordering::SeqCst);
                end(&self.stream, &self.ended);
                false
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;
    use std::sync::mpsc::channel;
    use std::thread;
    use std::time::Instant;

    /// What waits is bounded, and one long piece is taken whatever its
    /// length; what is written makes room again.
    #[test]
    fn takes_no_more_than_may_wait() {
        let (outbox, unread) = outbox_of(1000);
        assert_eq!(outbox.send(vec![1; 5000]), Ok(()));
        assert_eq!(outbox.send(vec![2]), Err(Refused::Full(vec![2])));
        let (written, pieces) = channel();
        let writer = thread::spawn(move || {
            unread.write_all(|b| {
                written.send(b.len()).unwrap();
                Ok(())
            });
        });
        assert_eq!(pieces.recv(), Ok(5000));
        let end = Instant::now() + Duration::from_secs(10);
        while outbox.send(vec![3; 7]).is_err() {
            assert!(Instant::now() < end, "no room again");
            thread::sleep(Duration::from_millis(1));
        }
        assert_eq!(pieces.recv(), Ok(7));
        drop(outbox);
        writer.join().unwrap();
        // Pieces without a byte take storage too.
        let (outbox, unread) = outbox_of(1000);
        let taken = (0..1000).take_while(|_| outbox.send(vec![]).is_ok());
        assert_eq!(taken.count(), 1000_usize.div_ceil(PIECE));
        drop(unread);
        let (outbox, _) = outbox_of(1000);
        assert_eq!(outbox.send(vec![1]), Err(Refused::Gone));
        // A writer that fails with much waiting is gone too.
        let (outbox, unread) = outbox_of(1000);
        assert_eq!(outbox.send(vec![1; 5000]), Ok(()));
        unread.write_all(|_| Err(io::ErrorKind::BrokenPipe.into()));
        assert_eq!(outbox.send(vec![2]), Err(Refused::Gone));
    }

    /// A client that does not read: its connection ends, and the writer
    /// that waits in its write comes back.
    #[test]
    fn a_client_that_does_not_read_is_ended() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let client = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        let (stream, _) = listener.accept().unwrap();
        let (outbox, unread) = outbox_of(1 << 20);
        let device = Client::new(outbox, stream.try_clone().unwrap());
        let ended = device.ended();
        let (done, writer) = channel();
        let writing = Arc::clone(&ended);
        thread::spawn(move || {
            unread.write_all(|b| write(&stream, &b, &writing));
            done.send(()).unwrap();
        });
        // More than the two sockets hold, slowly enough that the writer is
        // in its write when the limit comes.
        let mut sent = 0;
        while device.send(vec![0x40; 1 << 16]) {
            sent += 1;
            assert!(sent < 10_000, "{sent} pieces of 64 KiB");
            thread::sleep(Duration::from_millis(1));
        }
        assert!(ended.load(Ordering::SeqCst));
        writer.recv_timeout(Duration::from_secs(10)).unwrap();
        assert!(!device.send(vec![1]));
        drop(client);
    }

    /// A read gives what comes, the end when it is ended, and an error when
    /// its time is over, and sets the connection no time limit, which on
    /// Windows can lose data.
    #[test]
    fn a_read_waits_without_a_time_limit_of_the_connection() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let mut client = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        let (stream, _) = listener.accept().unwrap();
        let ended = AtomicBool::new(false);
        let mut buf = [0; 8];
        let late = Instant::now() + LOOK + Duration::from_millis(50);
        let e = read_until(&stream, &mut buf, &ended, Some(late)).unwrap_err();
        assert_eq!(e.kind(), io::ErrorKind::TimedOut);
        assert!(Instant::now() >= late);
        assert_eq!(stream.read_timeout().unwrap(), None);
        let sender = thread::spawn(move || {
            thread::sleep(LOOK + Duration::from_millis(50));
            client.write_all(&[1, 2, 3]).unwrap();
            client
        });
        assert_eq!(read(&stream, &mut buf, &ended).unwrap(), 3);
        assert_eq!(buf[..3], [1, 2, 3]);
        let client = sender.join().unwrap();
        ended.store(true, Ordering::SeqCst);
        assert_eq!(read(&stream, &mut buf, &ended).unwrap(), 0);
        ended.store(false, Ordering::SeqCst);
        drop(client);
        assert_eq!(read(&stream, &mut buf, &ended).unwrap(), 0);
    }

    /// A write that stands for long ends with the connection, whose other end
    /// neither reads nor goes. For long: Windows takes more some seconds
    /// after a write began to stand.
    #[test]
    fn the_end_ends_a_write_that_stands() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let client = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        let (stream, _) = listener.accept().unwrap();
        let (ended, taken) = (
            Arc::new(AtomicBool::new(false)),
            Arc::new(AtomicUsize::new(0)),
        );
        let (done, writer) = channel();
        let (own, flag, count) = (
            stream.try_clone().unwrap(),
            Arc::clone(&ended),
            Arc::clone(&taken),
        );
        thread::spawn(move || {
            while let Ok(n) = write_some(&own, &[0x40; 1 << 16], &flag) {
                count.fetch_add(n, Ordering::SeqCst);
            }
            done.send(()).unwrap();
        });
        let (mut last, mut since) = (0, Instant::now());
        while since.elapsed() < Duration::from_secs(4) {
            let now = taken.load(Ordering::SeqCst);
            if now != last {
                (last, since) = (now, Instant::now());
            }
            thread::sleep(Duration::from_millis(20));
        }
        end(&stream, &ended);
        writer.recv_timeout(Duration::from_secs(5)).unwrap();
        drop(client);
    }
}
