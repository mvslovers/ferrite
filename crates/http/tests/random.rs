//! L2 (D227): the codec's readers over a million seeded random inputs.
//!
//! Request heads, response heads, chunked bodies and WebSocket frames of
//! both roles, each from valid messages mutated or from random bytes,
//! read in pieces of 1 to 7 bytes with interruptions between. None may
//! panic or hang, nothing read may pass its limit, and every refusal
//! carries a status or a close code of the agreed set. The limits are
//! small, so that the inputs reach them, and the lengths that the
//! mutations write are large, so that a reader that allocated by a
//! length it was told before checking it would abort.

use std::io::{self, BufRead, BufReader, Read, Write};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::thread;
use std::time::Duration;

use ferrite_http::body::{BodyReader, ChunkedWriter};
use ferrite_http::head::{Error, Framing, Limits, read_request_head, read_response_head};
use ferrite_http::ws::{FrameWriter, Message, MessageReader, Opcode, close, valid_close_code};
use ferrite_http::ws::{Role, WsError};

const SEED: u64 = 0xC227_5EED_0000_0001;
const INPUTS: u64 = 1_000_000;
/// Reads of one input, at most: a reader that loops without consuming
/// its input fails here instead of hanging.
const STEPS: usize = 10_000;

const LIMITS: Limits = Limits {
    line: 64,
    fields: 256,
    count: 8,
    chunk_line: 16,
    body: 512,
    message: 512,
};

#[derive(Clone)]
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }

    fn pick<'a, T>(&mut self, items: &'a [T]) -> &'a T {
        &items[self.below(items.len())]
    }
}

/// The input in pieces of 1 to 7 bytes, with an interruption now and
/// then.
struct Trickle<'a> {
    data: &'a [u8],
    rng: Rng,
}

impl Read for Trickle<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if self.rng.below(16) == 0 {
            return Err(io::ErrorKind::Interrupted.into());
        }
        let n = (1 + self.rng.below(7)).min(buf.len()).min(self.data.len());
        buf[..n].copy_from_slice(&self.data[..n]);
        self.data = &self.data[n..];
        Ok(n)
    }
}

/// A reader that counts what its user consumed: a refusal for length
/// comes before the reader takes more than the limit.
struct Counted<R> {
    inner: R,
    consumed: usize,
}

impl<R: Read> Read for Counted<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let n = self.inner.read(buf)?;
        self.consumed += n;
        Ok(n)
    }
}

impl<R: BufRead> BufRead for Counted<R> {
    fn fill_buf(&mut self) -> io::Result<&[u8]> {
        self.inner.fill_buf()
    }

    fn consume(&mut self, n: usize) {
        self.consumed += n;
        self.inner.consume(n);
    }
}

/// What a head may take before its line is refused: four empty lines,
/// the line's limit and its CRLF.
const LINE_BOUND: usize = 4 * 2 + LIMITS.line + 2;

const TOKENS: &[&[u8]] = &[
    b"\r\n",
    b"\n",
    b"\r",
    b" ",
    b"\t",
    b":",
    b";",
    b"0",
    b"F",
    b"ffffffffffffffffff",
    b"7fffffffffffffff",
    b"HTTP/1.1",
    b"HTTP/1.0",
    b"Host: h\r\n",
    b"Content-Length: 99999999999999\r\n",
    b"Content-Length: 4\r\n",
    b"Transfer-Encoding: chunked\r\n",
    b"Expect: 100-continue\r\n",
    b"\r\n\r\n",
    b"\x7e",
    b"\x7f",
    b"\x7f\xff\xff\xff\xff\xff\xff\xff",
    b"\x00\x00\x00\x00\x7f\xff\xff\xff",
    b"\xff\xff",
    b"\x80",
    b"\x88",
    b"\x00",
    b"\xe2\x82",
];

fn mutate(rng: &mut Rng, mut data: Vec<u8>) -> Vec<u8> {
    for _ in 0..rng.below(5) {
        let at = rng.below(data.len() + 1);
        match rng.below(7) {
            0 if at < data.len() => data[at] = rng.next() as u8,
            1 if at < data.len() => data[at] ^= 1 << rng.below(8),
            2 => {
                let token = rng.pick(TOKENS);
                data.splice(at..at, token.iter().copied());
            }
            3 if at < data.len() => {
                let end = (at + 1 + rng.below(16)).min(data.len());
                data.drain(at..end);
            }
            4 if at < data.len() => {
                let end = (at + 1 + rng.below(32)).min(data.len());
                let piece = data[at..end].to_vec();
                data.splice(at..at, piece);
            }
            5 => data.truncate(at),
            _ => data.insert(at, rng.next() as u8),
        }
    }
    data
}

fn requests() -> Vec<Vec<u8>> {
    [
        &b"GET / HTTP/1.1\r\nHost: h\r\n\r\n"[..],
        b"POST /api/v1/x HTTP/1.1\r\nHost: 127.0.0.1:9950\r\nContent-Length: 4\r\n\r\nbody",
        b"PUT /a?b=c HTTP/1.1\r\nHost: h\r\nTransfer-Encoding: chunked\r\n\r\n\
          4\r\nbody\r\n0\r\nX: y\r\n\r\nGET / HTTP/1.1\r\nHost: h\r\n\r\n",
        b"\r\nPOST / HTTP/1.1\r\nHost: h\r\nExpect: 100-continue\r\nContent-Length: 2\r\n\r\nok",
    ]
    .iter()
    .map(|s| s.to_vec())
    .collect()
}

fn responses() -> Vec<Vec<u8>> {
    [
        &b"HTTP/1.1 200 OK\r\nContent-Length: 3\r\n\r\nabc"[..],
        b"HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\n\r\n",
        b"HTTP/1.1 500 \r\nTransfer-Encoding: chunked\r\n\r\n3\r\nabc\r\n0\r\n\r\n",
        b"HTTP/1.1 404 Not Found\r\nConnection: close\r\n\r\nuntil the end",
        b"HTTP/1.1 100 Continue\r\n\r\nHTTP/1.1 204 No Content\r\n\r\n",
    ]
    .iter()
    .map(|s| s.to_vec())
    .collect()
}

fn chunked(rng: &mut Rng) -> Vec<u8> {
    let mut w = ChunkedWriter::new(Vec::new());
    for _ in 0..rng.below(4) {
        let len = 1 + rng.below(200);
        w.write_all(&vec![b'c'; len]).unwrap();
    }
    let mut out = w.finish().unwrap();
    if rng.below(4) == 0 {
        // Extensions and trailer fields.
        let at = out.iter().position(|&b| b == b'\r').expect("a size line");
        out.splice(at..at, b";e=1".iter().copied());
        let at = out.len() - 2;
        out.splice(at..at, b"T: v\r\n".iter().copied());
    }
    out
}

fn frames(rng: &mut Rng, role: Role) -> Vec<u8> {
    let w = FrameWriter::new(role);
    let mut out = Vec::new();
    for _ in 0..1 + rng.below(4) {
        let len = *rng.pick(&[0, 1, 125, 126, 300, 512, 513, 600]);
        match rng.below(6) {
            0 => w.text(&mut out, &"é".repeat(len / 2)).unwrap(),
            1 => w.binary(&mut out, &vec![0x5a; len]).unwrap(),
            2 => w.ping(&mut out, &vec![1; len.min(125)]).unwrap(),
            3 => w.close(&mut out, close::NORMAL, "bye").unwrap(),
            4 => {
                w.write_frame(&mut out, false, Opcode::Binary, &vec![2; len])
                    .unwrap();
                w.pong(&mut out, b"").unwrap();
                w.write_frame(&mut out, true, Opcode::Continuation, &vec![3; len])
                    .unwrap();
            }
            _ => w.pong(&mut out, b"x").unwrap(),
        }
    }
    out
}

#[derive(Default, Debug)]
struct Tally {
    /// Messages read.
    ok: u64,
    /// Inputs that ended between messages.
    ended: u64,
    /// Inputs refused, with a status or a close code.
    refused: u64,
}

fn status_agreed(e: &Error) -> bool {
    match e {
        Error::Closed => e.status().is_none(),
        Error::Io(_) => false,
        _ => matches!(e.status(), Some(400 | 413 | 414 | 417 | 431 | 501 | 505)),
    }
}

/// Reads a body by one of the three ways a caller does; its bytes
/// within the limit where read whole.
fn body<R: io::BufRead>(rng: &mut Rng, r: &mut R, framing: Framing) -> Result<(), Error> {
    let mut b = BodyReader::new(r, framing, &LIMITS);
    match rng.below(3) {
        0 => {
            let whole = b.read_whole()?;
            assert!(whole.len() <= LIMITS.body);
        }
        1 => {
            b.skip(rng.below(1024) as u64)?;
        }
        _ => {
            let mut buf = [0; 5];
            for _ in 0..STEPS {
                match b.read(&mut buf) {
                    Ok(0) => return Ok(()),
                    Ok(_) => {}
                    Err(e) => {
                        let inner = Error::in_io(&e).expect("the codec's error inside");
                        assert!(status_agreed(inner), "{inner:?}");
                        return Ok(());
                    }
                }
            }
            panic!("a body read without end");
        }
    }
    Ok(())
}

fn requests_read(rng: &mut Rng, input: &[u8], tally: &mut Tally) {
    let mut r = Counted {
        inner: BufReader::with_capacity(
            1 + rng.below(64),
            Trickle {
                data: input,
                rng: Rng(rng.next()),
            },
        ),
        consumed: 0,
    };
    for _ in 0..STEPS {
        let start = r.consumed;
        let result = read_request_head(&mut r, &LIMITS).and_then(|head| {
            assert!(head.target.len() <= LIMITS.line);
            assert!(head.headers.len() <= LIMITS.count);
            let size: usize = head.headers.iter().map(|(n, v)| n.len() + v.len()).sum();
            assert!(size <= LIMITS.fields);
            head.expects_continue()?;
            let framing = head.framing()?;
            body(rng, &mut r, framing)
        });
        match result {
            Ok(()) => tally.ok += 1,
            Err(Error::Closed) => {
                tally.ended += 1;
                return;
            }
            Err(e) => {
                assert!(status_agreed(&e), "{e:?}");
                let taken = r.consumed - start;
                match e {
                    Error::UriTooLong => assert!(taken <= LINE_BOUND, "{taken}"),
                    Error::FieldsTooLarge => {
                        assert!(taken <= LINE_BOUND + LIMITS.fields, "{taken}");
                    }
                    _ => {}
                }
                tally.refused += 1;
                return;
            }
        }
    }
    panic!("requests read without end");
}

fn responses_read(rng: &mut Rng, input: &[u8], tally: &mut Tally) {
    let mut r = BufReader::with_capacity(
        1 + rng.below(64),
        Trickle {
            data: input,
            rng: Rng(rng.next()),
        },
    );
    let method = *rng.pick(&["GET", "HEAD"]);
    for _ in 0..STEPS {
        let result = read_response_head(&mut r, &LIMITS).and_then(|head| {
            assert!((100..=599).contains(&head.status));
            assert!(head.headers.len() <= LIMITS.count);
            let framing = head.framing(method)?;
            body(rng, &mut r, framing)
        });
        match result {
            Ok(()) => tally.ok += 1,
            Err(Error::Closed) => {
                tally.ended += 1;
                return;
            }
            Err(e) => {
                assert!(status_agreed(&e), "{e:?}");
                tally.refused += 1;
                return;
            }
        }
    }
    panic!("responses read without end");
}

fn chunked_read(rng: &mut Rng, input: &[u8], tally: &mut Tally) {
    let mut r = BufReader::with_capacity(
        1 + rng.below(64),
        Trickle {
            data: input,
            rng: Rng(rng.next()),
        },
    );
    match body(rng, &mut r, Framing::Chunked) {
        Ok(()) => tally.ok += 1,
        Err(e) => {
            assert!(status_agreed(&e), "{e:?}");
            tally.refused += 1;
        }
    }
}

fn frames_read(rng: &mut Rng, input: &[u8], role: Role, tally: &mut Tally) {
    let mut r = BufReader::with_capacity(
        1 + rng.below(64),
        Trickle {
            data: input,
            rng: Rng(rng.next()),
        },
    );
    let mut reader = MessageReader::new(role, &LIMITS);
    for _ in 0..STEPS {
        let message = reader.read(&mut r);
        tally.ok += u64::from(message.is_ok());
        match message {
            Ok(Message::Text(t)) => assert!(t.len() <= LIMITS.message),
            Ok(Message::Binary(b) | Message::Ping(b) | Message::Pong(b)) => {
                assert!(b.len() <= LIMITS.message);
            }
            Ok(Message::Close(c)) => {
                if let Some((code, reason)) = c {
                    assert!(valid_close_code(code));
                    assert!(reason.len() <= 123);
                }
            }
            Err(e) => {
                assert!(
                    matches!(e.close_code(), None | Some(1002 | 1007 | 1009)),
                    "{e:?}"
                );
                assert!(!matches!(e, WsError::Io(_)), "{e:?}");
                if matches!(e, WsError::Closed) {
                    tally.ended += 1;
                } else {
                    tally.refused += 1;
                }
                return;
            }
        }
    }
    panic!("frames read without end");
}

fn run() -> [Tally; 5] {
    let mut rng = Rng(SEED);
    let (requests, responses) = (requests(), responses());
    let mut tallies: [Tally; 5] = Default::default();
    for i in 0..INPUTS {
        let target = (i % 5) as usize;
        let random = rng.below(8) == 0;
        let input = if random {
            let len = rng.below(300);
            (0..len).map(|_| rng.next() as u8).collect()
        } else {
            let valid = match target {
                0 => rng.pick(&requests).clone(),
                1 => rng.pick(&responses).clone(),
                2 => chunked(&mut rng),
                3 => frames(&mut rng, Role::Client),
                _ => frames(&mut rng, Role::Server),
            };
            mutate(&mut rng, valid)
        };
        let tally = &mut tallies[target];
        match target {
            0 => requests_read(&mut rng, &input, tally),
            1 => responses_read(&mut rng, &input, tally),
            2 => chunked_read(&mut rng, &input, tally),
            3 => frames_read(&mut rng, &input, Role::Server, tally),
            _ => frames_read(&mut rng, &input, Role::Client, tally),
        }
    }
    tallies
}

#[test]
fn a_million_random_inputs() {
    // A reader that loops at the end of its input would hang the test:
    // it fails instead, after ten times the time the test takes.
    let (done, finished) = mpsc::channel();
    let worker = thread::spawn(move || {
        let tallies = run();
        let _ = done.send(());
        tallies
    });
    match finished.recv_timeout(Duration::from_secs(120)) {
        Err(RecvTimeoutError::Timeout) => panic!("a reader hangs"),
        Ok(()) | Err(RecvTimeoutError::Disconnected) => {}
    }
    let tallies = worker.join().expect("no reader panics");
    // Both ways out are taken often, so the inputs reach the readers'
    // depths and not only their first check.
    for (name, t) in ["requests", "responses", "chunked", "server", "client"]
        .iter()
        .zip(&tallies)
    {
        println!("{name}: {t:?}");
        assert!(
            t.ok > INPUTS / 50 && t.refused > INPUTS / 50,
            "{name}: {t:?}"
        );
    }
}
