//! A connection in memory for tests: two blocking pipes, one each way, so
//! that a client and a server (or a test and either) run on threads of
//! their own as they would on a socket. Each end is a reader and a writer
//! apart, as the codec takes them, with what a socket gives besides: a
//! read time-out, and a shutdown that ends a read blocked on another
//! thread.

use std::collections::VecDeque;
use std::io::{self, Read, Write};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};

#[derive(Debug, Default)]
struct State {
    bytes: VecDeque<u8>,
    writer_gone: bool,
    reader_gone: bool,
}

#[derive(Debug, Default)]
struct Shared {
    state: Mutex<State>,
    changed: Condvar,
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, State> {
        // A test thread that panicked holding the lock leaves the bytes as
        // they were; the other side goes on with them.
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }
}

/// A pipe's reading end: blocks until bytes come, or its time-out
/// passes (`TimedOut`); end of file once the writer is dropped and its
/// bytes are read, or at once after a [`Shutdown`].
#[derive(Debug)]
pub struct PipeReader {
    shared: Arc<Shared>,
    timeout: Option<Duration>,
}

/// A pipe's writing end: blocks while the pipe holds `capacity` bytes;
/// `BrokenPipe` once the reader is dropped, or after a [`Shutdown`].
#[derive(Debug)]
pub struct PipeWriter {
    shared: Arc<Shared>,
    capacity: usize,
}

/// A pipe holding at most `capacity` bytes (at least 1).
pub fn pipe(capacity: usize) -> (PipeWriter, PipeReader) {
    let shared = Arc::new(Shared::default());
    (
        PipeWriter {
            shared: shared.clone(),
            capacity: capacity.max(1),
        },
        PipeReader {
            shared,
            timeout: None,
        },
    )
}

impl PipeReader {
    /// How long a read waits for a byte; `None`, the default, without end.
    pub fn set_read_timeout(&mut self, timeout: Option<Duration>) {
        self.timeout = timeout;
    }
}

impl Read for PipeReader {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if buf.is_empty() {
            return Ok(0);
        }
        let deadline = self.timeout.map(|t| Instant::now() + t);
        let mut state = self.shared.lock();
        while state.bytes.is_empty() && !state.writer_gone {
            if state.reader_gone {
                return Ok(0);
            }
            state = match deadline {
                None => self
                    .shared
                    .changed
                    .wait(state)
                    .unwrap_or_else(|e| e.into_inner()),
                Some(deadline) => {
                    let left = deadline.saturating_duration_since(Instant::now());
                    if left.is_zero() {
                        return Err(io::ErrorKind::TimedOut.into());
                    }
                    self.shared
                        .changed
                        .wait_timeout(state, left)
                        .unwrap_or_else(|e| e.into_inner())
                        .0
                }
            };
        }
        if state.reader_gone {
            return Ok(0);
        }
        let n = buf.len().min(state.bytes.len());
        for (b, v) in buf.iter_mut().zip(state.bytes.drain(..n)) {
            *b = v;
        }
        self.shared.changed.notify_all();
        Ok(n)
    }
}

impl Write for PipeWriter {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        if buf.is_empty() {
            return Ok(0);
        }
        let mut state = self.shared.lock();
        loop {
            if state.reader_gone || state.writer_gone {
                return Err(io::ErrorKind::BrokenPipe.into());
            }
            if state.bytes.len() < self.capacity {
                break;
            }
            state = self
                .shared
                .changed
                .wait(state)
                .unwrap_or_else(|e| e.into_inner());
        }
        let n = buf.len().min(self.capacity - state.bytes.len());
        state.bytes.extend(&buf[..n]);
        self.shared.changed.notify_all();
        Ok(n)
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl Drop for PipeReader {
    fn drop(&mut self) {
        self.shared.lock().reader_gone = true;
        self.shared.changed.notify_all();
    }
}

impl Drop for PipeWriter {
    fn drop(&mut self) {
        self.shared.lock().writer_gone = true;
        self.shared.changed.notify_all();
    }
}

/// One end of a [`duplex`]: what it reads and what it writes.
#[derive(Debug)]
pub struct End {
    /// What the other end wrote.
    pub reader: PipeReader,
    /// To the other end.
    pub writer: PipeWriter,
}

impl End {
    /// A handle that shuts this end down from any thread.
    pub fn shutdown_handle(&self) -> Shutdown {
        Shutdown {
            reading: self.reader.shared.clone(),
            writing: self.writer.shared.clone(),
        }
    }
}

/// Shuts an [`End`] down, as `shutdown(Both)` a socket: its reader, a
/// read blocked on it included, gets end of file at once, and the other
/// end's writes `BrokenPipe`; its writer gets `BrokenPipe`, and the other
/// end reads end of file after what was written.
#[derive(Clone, Debug)]
pub struct Shutdown {
    reading: Arc<Shared>,
    writing: Arc<Shared>,
}

impl Shutdown {
    /// Shuts the end down; again is harmless.
    pub fn shutdown(&self) {
        self.reading.lock().reader_gone = true;
        self.reading.changed.notify_all();
        self.writing.lock().writer_gone = true;
        self.writing.changed.notify_all();
    }
}

/// A connection: two ends, each pipe holding at most `capacity` bytes.
pub fn duplex(capacity: usize) -> (End, End) {
    let (a_writer, b_reader) = pipe(capacity);
    let (b_writer, a_reader) = pipe(capacity);
    (
        End {
            reader: a_reader,
            writer: a_writer,
        },
        End {
            reader: b_reader,
            writer: b_writer,
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::thread;

    #[test]
    fn bytes_cross_in_order_both_ways_and_the_writer_waits_for_room() {
        let (a, b) = duplex(7);
        let data: Vec<u8> = (0..10_000u32).map(|i| (i % 251) as u8).collect();
        let (mut a_writer, mut a_reader) = (a.writer, a.reader);
        let sent = data.clone();
        // A: writes all of it through a pipe of 7 bytes, then ends, then
        // reads B's answer.
        let t = thread::spawn(move || {
            a_writer.write_all(&sent).unwrap();
            drop(a_writer);
            let mut answer = Vec::new();
            a_reader.read_to_end(&mut answer).unwrap();
            answer
        });
        let (mut b_reader, mut b_writer) = (b.reader, b.writer);
        let mut got = Vec::new();
        b_reader.read_to_end(&mut got).unwrap();
        assert_eq!(got, data);
        b_writer.write_all(b"thanks").unwrap();
        drop(b_writer);
        assert_eq!(t.join().unwrap(), b"thanks");
    }

    #[test]
    fn a_read_times_out_and_then_takes_what_comes() {
        let (mut w, mut r) = pipe(4);
        r.set_read_timeout(Some(Duration::from_millis(20)));
        let mut buf = [0; 4];
        assert_eq!(
            r.read(&mut buf).unwrap_err().kind(),
            io::ErrorKind::TimedOut
        );
        w.write_all(b"ab").unwrap();
        assert_eq!(r.read(&mut buf).unwrap(), 2);
    }

    #[test]
    fn a_shutdown_ends_a_blocked_read_and_both_ways() {
        let (a, b) = duplex(4);
        let shutdown = a.shutdown_handle();
        let (mut a_reader, mut a_writer) = (a.reader, a.writer);
        let (mut b_reader, mut b_writer) = (b.reader, b.writer);
        a_writer.write_all(b"xy").unwrap();
        let t = thread::spawn(move || {
            let mut buf = [0; 4];
            a_reader.read(&mut buf).unwrap()
        });
        thread::sleep(Duration::from_millis(20));
        shutdown.shutdown();
        assert_eq!(t.join().unwrap(), 0);
        assert_eq!(
            a_writer.write(b"z").unwrap_err().kind(),
            io::ErrorKind::BrokenPipe
        );
        assert_eq!(
            b_writer.write(b"z").unwrap_err().kind(),
            io::ErrorKind::BrokenPipe
        );
        let mut got = Vec::new();
        b_reader.read_to_end(&mut got).unwrap();
        assert_eq!(got, b"xy");
        shutdown.shutdown();
    }

    #[test]
    fn a_dropped_reader_breaks_the_pipe() {
        let (mut w, r) = pipe(4);
        drop(r);
        assert_eq!(w.write(b"x").unwrap_err().kind(), io::ErrorKind::BrokenPipe);
    }
}
