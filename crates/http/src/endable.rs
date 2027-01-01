//! A TCP connection that its own side can end, from any thread, whatever
//! the other end does: on Windows too, where a `shutdown` does not end a
//! `recv` or a `send` of another thread that already waits. There it would
//! wait until the other end closes, which one that hangs never does.
//!
//! On Windows a read therefore waits for the socket to be ready, in
//! pieces of 250 ms, looks after each whether the connection was ended,
//! and calls `recv` only once there is something to take; a write
//! likewise. The wait is a poll and no time-out of the `recv` itself:
//! Windows cancels a `recv` that times out, and its documentation of
//! SO_RCVTIMEO warns of data lost when that meets their arrival.
//! Elsewhere the `shutdown` ends both at once, and nothing wakes meanwhile.

use std::io::{self, Read, Write};
use std::net::{Shutdown, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use rustix::event::{PollFd, PollFlags, Timespec, poll};

/// How long a wait goes on without a look at whether the connection was
/// ended: on Windows. Elsewhere there is no need of one.
const PIECE: Option<Duration> = if cfg!(windows) {
    Some(Duration::from_millis(250))
} else {
    None
};

/// The most that one `send` is given after a wait for room: no more than
/// Windows takes into its own buffer at once, so that the `send` does not
/// wait itself. Other systems take a part and wait with the rest.
const AT_ONCE: usize = 64 << 10;

/// A TCP connection that [`Endable::end`] ends. Its reader and its writer
/// share the one handle, as `&Endable`.
#[derive(Debug)]
pub struct Endable {
    stream: TcpStream,
    ended: AtomicBool,
}

impl Endable {
    /// The connection `stream`, with the time-outs it has. Whoever reads
    /// it, writes it or shuts it down does so through this.
    pub fn new(stream: TcpStream) -> Self {
        Self {
            stream,
            ended: AtomicBool::new(false),
        }
    }

    /// The stream, for its options and its addresses.
    pub fn stream(&self) -> &TcpStream {
        &self.stream
    }

    /// Ends the connection both ways. A read that waits on another thread
    /// returns 0 bytes, a write that waits an error: on Windows within
    /// 250 ms, elsewhere at once.
    pub fn end(&self) {
        self.ended.store(true, Ordering::Release);
        // Already shut down, or the other end gone: nothing more to end.
        let _ = self.stream.shutdown(Shutdown::Both);
    }

    /// Waits for `what`, at most `limit`, looking every `piece` whether
    /// the connection was ended: false then.
    fn ready(&self, what: PollFlags, limit: Option<Duration>, piece: Duration) -> io::Result<bool> {
        let start = Instant::now();
        loop {
            if self.ended.load(Ordering::Acquire) {
                return Ok(false);
            }
            let left = limit.map(|l| l.saturating_sub(start.elapsed()));
            if left.is_some_and(|l| l.is_zero()) {
                return Err(io::ErrorKind::TimedOut.into());
            }
            let wait = left.map_or(piece, |l| l.min(piece));
            // Whole milliseconds, which is what Windows waits in, rounded
            // up so that the last piece is not spent in waits of none.
            let wait = Duration::from_millis(wait.as_micros().div_ceil(1000) as u64);
            let wait = Timespec::try_from(wait).expect("a short time");
            let mut fds = [PollFd::new(&self.stream, what)];
            match poll(&mut fds, Some(&wait)) {
                Ok(0) => {}
                // Ready, or a connection that failed or was closed, which
                // the read or the write tells.
                Ok(_) => return Ok(true),
                Err(e) if e == rustix::io::Errno::INTR => {}
                Err(e) => return Err(e.into()),
            }
        }
    }

    /// A read that waits in pieces of `piece`, if given.
    fn read_in(&self, buf: &mut [u8], piece: Option<Duration>) -> io::Result<usize> {
        if let Some(piece) = piece
            && !self.ready(PollFlags::IN, self.stream.read_timeout()?, piece)?
        {
            return Ok(0);
        }
        (&self.stream).read(buf)
    }

    /// A write that waits in pieces of `piece`, if given.
    fn write_in(&self, buf: &[u8], piece: Option<Duration>) -> io::Result<usize> {
        let Some(piece) = piece else {
            return (&self.stream).write(buf);
        };
        if !self.ready(PollFlags::OUT, self.stream.write_timeout()?, piece)? {
            return Err(io::ErrorKind::BrokenPipe.into());
        }
        (&self.stream).write(&buf[..buf.len().min(AT_ONCE)])
    }
}

impl Read for &Endable {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.read_in(buf, PIECE)
    }
}

impl Write for &Endable {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.write_in(buf, PIECE)
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::{Ipv4Addr, TcpListener};
    use std::sync::{Arc, mpsc};
    use std::thread;

    /// The pieces of the tests, on every host.
    const SHORT: Option<Duration> = Some(Duration::from_millis(20));

    /// A connection and its other end, which does nothing by itself.
    fn pair() -> (Arc<Endable>, TcpStream) {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let near = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        (Arc::new(Endable::new(near)), listener.accept().unwrap().0)
    }

    /// What `act` gives on a thread of its own, once `end` was called
    /// while it waited.
    fn ended<T: Send + 'static>(
        c: &Arc<Endable>,
        act: impl FnOnce(&Endable) -> T + Send + 'static,
        end: impl FnOnce(&Endable),
    ) -> T {
        let (tx, rx) = mpsc::channel();
        let theirs = Arc::clone(c);
        thread::spawn(move || tx.send(act(&theirs)));
        assert!(
            rx.recv_timeout(Duration::from_millis(200)).is_err(),
            "it waits"
        );
        end(c);
        rx.recv_timeout(Duration::from_secs(10))
            .expect("it does not end")
    }

    /// Writes until an error, which it gives.
    fn fill(mut write: impl FnMut(&[u8]) -> io::Result<usize>) -> io::Error {
        loop {
            if let Err(e) = write(&[0x55; 200 << 10]) {
                return e;
            }
        }
    }

    /// The other end neither sends, reads nor closes: the connection's
    /// own end ends what waits.
    #[test]
    fn the_end_ends_a_waiting_read_and_a_waiting_write() {
        let (c, _other) = pair();
        let read = ended(&c, |mut c| c.read(&mut [0; 8]), Endable::end);
        assert_eq!(read.unwrap(), 0);
        assert_eq!((&*c).read(&mut [0; 8]).unwrap(), 0);
        let (c, _other) = pair();
        ended(&c, |mut c| fill(|b| c.write(b)), Endable::end);
        assert!((&*c).write(&[0; 8]).is_err());
    }

    /// As on Windows, on every host: the flag alone ends a read that waits,
    /// without the `shutdown`. A write, on Windows alone.
    #[test]
    fn a_wait_in_pieces_sees_the_end() {
        let flag = |c: &Endable| c.ended.store(true, Ordering::Release);
        let (c, _other) = pair();
        let read = ended(&c, |c| c.read_in(&mut [0; 8], SHORT), flag);
        assert_eq!(read.unwrap(), 0);
        // Elsewhere a `send` itself waits once there is some room, but not
        // for all it is given: seen on macOS.
        if cfg!(windows) {
            let (c, _other) = pair();
            let e = ended(&c, |c| fill(|b| c.write_in(b, SHORT)), flag);
            assert_eq!(e.kind(), io::ErrorKind::BrokenPipe);
        }
    }

    /// In pieces too, what comes is read whole, in order, and the other
    /// end's close is 0 bytes.
    #[test]
    fn a_wait_in_pieces_loses_nothing() {
        let (c, other) = pair();
        let data: Vec<u8> = (0..1_000_000u32).map(|n| (n % 251) as u8).collect();
        let sent = data.clone();
        let sender = thread::spawn(move || {
            let c = Endable::new(other);
            let mut at = 0;
            while at < sent.len() {
                if at > 500_000 && at < 600_000 {
                    thread::sleep(Duration::from_millis(50));
                }
                at += c.write_in(&sent[at..], SHORT).unwrap();
            }
        });
        let mut got = Vec::new();
        let mut buf = [0; 5000];
        loop {
            match c.read_in(&mut buf, SHORT).unwrap() {
                0 => break,
                n => got.extend_from_slice(&buf[..n]),
            }
        }
        sender.join().unwrap();
        assert!(got == data, "{} of {} bytes", got.len(), data.len());
    }

    /// The stream's own time-outs hold, in pieces or not.
    #[test]
    fn the_time_outs_of_the_stream_hold() {
        let (c, _other) = pair();
        let limit = Duration::from_millis(90);
        c.stream().set_read_timeout(Some(limit)).unwrap();
        c.stream().set_write_timeout(Some(limit)).unwrap();
        for piece in [PIECE, SHORT] {
            let start = Instant::now();
            let e = c.read_in(&mut [0; 8], piece).unwrap_err();
            assert!(
                matches!(
                    e.kind(),
                    io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
                ),
                "{e:?}"
            );
            let took = start.elapsed();
            assert!(took >= Duration::from_millis(80), "{took:?}");
            assert!(took < Duration::from_secs(5), "{took:?}");
            let e = fill(|b| c.write_in(b, piece));
            assert!(
                matches!(
                    e.kind(),
                    io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
                ),
                "{e:?}"
            );
        }
    }
}
