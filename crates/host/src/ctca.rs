//! The other side of a channel-to-channel adapter in another Ferrite, over
//! TCP (D67). Each event of [`ferrite_devices::ctca`] is a frame: a length
//! of four bytes, big-endian, and the event's encoding; the first frame of
//! each direction is [`HELLO`]. One side listens, the other connects, and
//! tries again every second while the other is not there. Sending never
//! waits for the network: a thread of its own writes the frames. A
//! connection lost is a reset of the other side; what was sent meanwhile
//! is dropped, and a new connection begins with each side's latch and
//! outstanding command.
//!
//! The listening side decides the order of the two sides' commands, as the
//! one adapter does (D176): the connecting side's command that would become
//! outstanding asks ([`Event::Ask`]), and its SIO ends on the answer, at
//! most [`ASK_TIME`] later; without an answer in time the command is taken
//! as accepted, told once a connection (FE0218W). A Ferrite of version 1
//! (`FERRITE CTCA 1`) answers nothing and is not asked: D173's yield then
//! decides.

use std::io::{self, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::sync::mpsc::{self, Receiver as Queue, Sender};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use crate::outbound::Outbound;

use ferrite_devices::ctca::{Event, HELLO, HELLO_1, Link, Receiver};

/// The longest the connecting side's SIO waits for the listening side's
/// answer (D176): over the loopback an answer takes microseconds, over a
/// network a round trip.
pub const ASK_TIME: Duration = Duration::from_millis(500);

/// What the link tells the operator: the text, and whether it is a warning
/// (FE0218W) rather than a note (FE0217I).
pub type Tell = Arc<dyn Fn(String, bool) + Send + Sync>;

/// How a side reaches the other.
pub enum Endpoint {
    /// Waits for the other side to connect.
    Listen(TcpListener),
    /// Connects to the other side at this address (`host:port`).
    Connect(String),
}

/// The longest frame taken: a Write's data and a little more.
const MAX_FRAME: usize = 1 << 20;

enum Message {
    /// An event, and the bytes of its frame counted as outbound.
    Event(Event, usize),
    /// The reading thread lost the connection.
    Lost,
}

/// What the connecting side shares with the thread that reads: whether the
/// listening side answers (it greeted with [`HELLO`] on this connection),
/// its answers, and whether a missing answer was told on this connection.
#[derive(Default)]
struct Asking {
    answers: AtomicBool,
    told: AtomicBool,
}

/// The link: the frames to send, what is outbound, whether this side
/// connects (and so asks, D176, or yields when commands cross, D173), and
/// what asking needs.
struct Tcp {
    tx: Sender<Message>,
    outbound: Arc<Outbound>,
    connects: bool,
    asking: Arc<Asking>,
    seq: AtomicU8,
    answers: Mutex<Queue<(u8, bool)>>,
    tell: Tell,
}

impl Link for Tcp {
    fn send(&self, event: Event) {
        let counted = self.outbound.queued(4 + event.encode().len());
        if self.tx.send(Message::Event(event, counted)).is_err() {
            self.outbound.written(counted);
        }
    }

    fn unsent(&self, until: Instant) -> usize {
        self.outbound.unsent(until)
    }

    /// The side that connects yields when commands cross (D173): one of
    /// two Ferrites must, or both wait. With a listener that answers, a
    /// crossing comes only in a greeting (D176).
    fn yields(&self) -> bool {
        self.connects
    }

    /// The listening side answers (D176); its sending only queues.
    fn answers(&self) -> bool {
        !self.connects
    }

    /// The connecting side's command asks the listening side, if it
    /// answers, and waits for the answer at most [`ASK_TIME`] (D176).
    fn ask(&self, event: Event) -> Option<bool> {
        let Event::Outstanding { command, count } = event else {
            self.send(event);
            return None;
        };
        if !self.connects || !self.asking.answers.load(Ordering::Acquire) {
            self.send(event);
            return None;
        }
        let answers = self.answers.lock().unwrap();
        // An answer that came too late for an earlier command.
        while answers.try_recv().is_ok() {}
        let seq = self.seq.fetch_add(1, Ordering::Relaxed).wrapping_add(1);
        self.send(Event::Ask {
            command,
            count,
            seq,
        });
        let end = Instant::now() + ASK_TIME;
        loop {
            let left = end.saturating_duration_since(Instant::now());
            match answers.recv_timeout(left) {
                Ok((s, accepted)) if s == seq => return Some(accepted),
                Ok(_) => continue,
                Err(_) => break,
            }
        }
        if !self.asking.told.swap(true, Ordering::AcqRel) {
            (self.tell)(
                format!(
                    "ctca: no answer from the other side within {} ms; the command is \
                     taken as accepted",
                    ASK_TIME.as_millis()
                ),
                true,
            );
        }
        None
    }
}

/// A link to the other side through `endpoint`; what comes from it is
/// delivered to `receiver`, and what the operator learns of the
/// connection goes to `tell`.
pub fn link(endpoint: Endpoint, receiver: Receiver, tell: Tell) -> Box<dyn Link> {
    let (tx, rx) = mpsc::channel();
    let lost = tx.clone();
    let outbound = Arc::new(Outbound::default());
    let counted = Arc::clone(&outbound);
    let connects = matches!(endpoint, Endpoint::Connect(_));
    let asking = Arc::new(Asking::default());
    let (answered, answers) = mpsc::channel();
    let shared = (Arc::clone(&asking), Arc::clone(&tell));
    thread::spawn(move || {
        run(
            endpoint, receiver, rx, lost, &counted, &shared.0, &answered, &shared.1,
        )
    });
    Box::new(Tcp {
        tx,
        outbound,
        connects,
        asking,
        seq: AtomicU8::new(0),
        answers: Mutex::new(answers),
        tell,
    })
}

fn frame(payload: &[u8]) -> Vec<u8> {
    let mut f = (payload.len() as u32).to_be_bytes().to_vec();
    f.extend_from_slice(payload);
    f
}

fn read_frame(r: &mut impl Read) -> io::Result<Vec<u8>> {
    let mut n = [0u8; 4];
    r.read_exact(&mut n)?;
    let n = u32::from_be_bytes(n) as usize;
    if n > MAX_FRAME {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "frame too long"));
    }
    let mut b = vec![0u8; n];
    r.read_exact(&mut b)?;
    Ok(b)
}

/// The connection to the other side, once made.
fn connect(endpoint: &Endpoint) -> TcpStream {
    loop {
        let made = match endpoint {
            Endpoint::Listen(l) => l.accept().map(|(s, _)| s),
            Endpoint::Connect(a) => TcpStream::connect(a),
        };
        match made {
            Ok(s) => return s,
            Err(_) => thread::sleep(Duration::from_secs(1)),
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn run(
    endpoint: Endpoint,
    receiver: Receiver,
    rx: Queue<Message>,
    lost: Sender<Message>,
    outbound: &Arc<Outbound>,
    asking: &Arc<Asking>,
    answered: &Sender<(u8, bool)>,
    tell: &Tell,
) {
    let connects = matches!(endpoint, Endpoint::Connect(_));
    loop {
        let mut stream = connect(&endpoint);
        let _ = stream.set_nodelay(true);
        let peer = stream
            .peer_addr()
            .map_or_else(|_| "the other side".to_owned(), |a| a.to_string());
        // What was queued while there was no connection is for no one.
        while let Ok(m) = rx.try_recv() {
            if let Message::Event(_, counted) = m {
                outbound.written(counted);
            }
        }
        let mut greeting = frame(HELLO);
        for e in receiver.greeting() {
            greeting.extend(frame(&e.encode()));
        }
        if stream.write_all(&greeting).is_err() {
            continue;
        }
        let Ok(mut reading) = stream.try_clone() else {
            continue;
        };
        outbound.up();
        let (r, l) = (receiver.clone(), lost.clone());
        let (asking, answered, tell) = (Arc::clone(asking), answered.clone(), Arc::clone(tell));
        let counted = Arc::clone(outbound);
        thread::spawn(move || {
            let hello = read_frame(&mut reading).ok();
            let version = match hello.as_deref() {
                Some(h) if h == HELLO => Some(2),
                Some(h) if h == HELLO_1 => Some(1),
                _ => None,
            };
            if let Some(version) = version {
                asking.told.store(false, Ordering::Release);
                asking.answers.store(version == 2, Ordering::Release);
                let how = if connects {
                    "connected to"
                } else {
                    "connection from"
                };
                let older = if version == 1 {
                    ", a Ferrite that does not answer: the connecting side yields where \
                     commands cross"
                } else {
                    ""
                };
                tell(format!("ctca {how} {peer}{older}"), false);
                while let Ok(f) = read_frame(&mut reading) {
                    match Event::decode(&f) {
                        // The connecting side asks: this side answers, as
                        // the one adapter decides the order (D176).
                        Some(Event::Ask {
                            command,
                            count,
                            seq,
                        }) => {
                            let accepted = r.answer(command, count);
                            let answer = Event::Answer { seq, accepted };
                            let n = counted.queued(4 + answer.encode().len());
                            if l.send(Message::Event(answer, n)).is_err() {
                                counted.written(n);
                            }
                        }
                        Some(Event::Answer { seq, accepted }) => {
                            let _ = answered.send((seq, accepted));
                        }
                        Some(e) => r.receive(e),
                        None => break,
                    }
                }
                tell(format!("ctca connection with {peer} lost"), true);
            }
            asking.answers.store(false, Ordering::Release);
            // Also ends a write the other thread may be blocked in.
            let _ = reading.shutdown(std::net::Shutdown::Both);
            r.receive(Event::Reset);
            let _ = l.send(Message::Lost);
        });
        loop {
            match rx.recv() {
                Ok(Message::Event(e, counted)) => {
                    let written = stream.write_all(&frame(&e.encode())).is_ok();
                    outbound.written(counted);
                    if !written {
                        let _ = stream.shutdown(std::net::Shutdown::Both);
                        // The reading thread reports the loss.
                    }
                }
                Ok(Message::Lost) => {
                    outbound.down();
                    break;
                }
                Err(_) => return,
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ferrite_devices::ctca::{Ctca, Signal};
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::Instant;

    /// Of two Ferrites the side that connects yields when commands cross,
    /// for the life of the link; the side that listens does not (D173).
    #[test]
    fn the_connecting_side_yields() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap().to_string();
        let (_, rx) = Ctca::side(signal().0);
        let (_, ry) = Ctca::side(signal().0);
        assert!(!link(Endpoint::Listen(listener), rx, quiet()).yields());
        assert!(link(Endpoint::Connect(address), ry, quiet()).yields());
    }

    /// A link's operator, who is told nothing.
    fn quiet() -> Tell {
        Arc::new(|_, _| {})
    }

    fn signal() -> (Signal, Arc<AtomicUsize>) {
        let n = Arc::new(AtomicUsize::new(0));
        let m = Arc::clone(&n);
        (
            Arc::new(move || {
                m.fetch_add(1, Ordering::Relaxed);
            }),
            n,
        )
    }

    fn until(mut what: impl FnMut() -> bool) {
        let end = Instant::now() + Duration::from_secs(10);
        while !what() {
            assert!(Instant::now() < end, "timed out");
            thread::sleep(Duration::from_millis(5));
        }
    }

    /// Two chained Controls started at once on the two sides (TK4-'s
    /// JES3): the listening side decides the order (D176), so one of them
    /// gets busy and attention at once, at initial selection, and the
    /// other waits; none is accepted and then ends with busy and attention
    /// later, as D173's yield had it.
    #[test]
    fn two_chained_controls_at_once() {
        use ferrite_ccw::{DataTransfer, Device, unit};
        struct Chained;
        impl DataTransfer for Chained {
            fn fetch(&mut self, _: &mut [u8]) -> usize {
                0
            }
            fn store(&mut self, _: &[u8]) -> usize {
                0
            }
            fn count(&self) -> Option<usize> {
                Some(1)
            }
            fn command_chained(&self) -> bool {
                true
            }
        }
        let busy = unit::BUSY | unit::ATTENTION;
        for _ in 0..50 {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let address = listener.local_addr().unwrap().to_string();
            let (sx, nx) = signal();
            let (sy, ny) = signal();
            let (side_x, rx) = Ctca::side(sx);
            let (side_y, ry) = Ctca::side(sy);
            let mut x = Ctca::new(link(Endpoint::Listen(listener), rx, quiet()), side_x);
            let mut y = Ctca::new(link(Endpoint::Connect(address), ry, quiet()), side_y);
            until(|| nx.load(Ordering::Relaxed) > 0 && ny.load(Ordering::Relaxed) > 0);
            // The greeting has told each side that the other answers.
            thread::sleep(Duration::from_millis(20));
            let started = thread::spawn(move || {
                let s = x.execute(0x0F, &mut Chained);
                (x, s)
            });
            let sy0 = y.execute(0x0F, &mut Chained);
            let (mut x, sx0) = started.join().unwrap();
            assert!(
                matches!((sx0, sy0), (0, s) | (s, 0) if s == busy),
                "{sx0:02X} {sy0:02X}"
            );
            let (waiting, other) = if sx0 == 0 {
                (&mut x, &mut y)
            } else {
                (&mut y, &mut x)
            };
            assert!(waiting.waiting());
            thread::sleep(Duration::from_millis(50));
            assert!(waiting.waiting(), "accepted, then ended");
            // The side that got busy and attention reads the other's.
            assert_eq!(other.status(), None);
        }
    }

    /// An answer that comes after [`ASK_TIME`] does not act (D176): the
    /// command was taken as accepted, as before, and the next command's
    /// answer is its own. Played by the test as the listening side.
    #[test]
    fn a_late_answer_does_not_act() {
        use ferrite_ccw::{DataTransfer, Device, unit};
        struct Count(usize);
        impl DataTransfer for Count {
            fn fetch(&mut self, _: &mut [u8]) -> usize {
                0
            }
            fn store(&mut self, _: &[u8]) -> usize {
                0
            }
            fn count(&self) -> Option<usize> {
                Some(self.0)
            }
        }
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap().to_string();
        let (s, _) = signal();
        let (side, receiver) = Ctca::side(s);
        let told = Arc::new(AtomicUsize::new(0));
        let t = Arc::clone(&told);
        let tell: Tell = Arc::new(move |_, warning| {
            if warning {
                t.fetch_add(1, Ordering::Relaxed);
            }
        });
        let mut y = Ctca::new(link(Endpoint::Connect(address), receiver, tell), side);
        let (mut peer, _) = listener.accept().unwrap();
        peer.set_read_timeout(Some(Duration::from_secs(10)))
            .unwrap();
        peer.write_all(&frame(HELLO)).unwrap();
        assert_eq!(read_frame(&mut peer).unwrap(), HELLO);
        assert_eq!(
            Event::decode(&read_frame(&mut peer).unwrap()),
            Some(Event::Extended(false))
        );
        // The greeting has been read by the side.
        thread::sleep(Duration::from_millis(100));
        // No answer in time: the Read is taken as accepted, told once.
        let asked = thread::spawn(move || {
            let s = y.execute(0x02, &mut Count(8));
            (y, s)
        });
        let Some(Event::Ask { seq, .. }) = Event::decode(&read_frame(&mut peer).unwrap()) else {
            panic!("the Read asks");
        };
        let (mut y, status) = asked.join().unwrap();
        assert_eq!(status, 0);
        assert_eq!(told.load(Ordering::Relaxed), 1);
        // The late answer, a refusal: the Read still waits.
        peer.write_all(&frame(
            &Event::Answer {
                seq,
                accepted: false,
            }
            .encode(),
        ))
        .unwrap();
        thread::sleep(Duration::from_millis(100));
        assert!(y.waiting());
        assert!(y.waiting());
        // The listening side's Write ends it.
        peer.write_all(&frame(&Event::Data(b"LATE".to_vec()).encode()))
            .unwrap();
        until(|| !y.waiting());
        assert_eq!(
            y.execute(0x02, &mut Count(8)),
            unit::CHANNEL_END | unit::DEVICE_END
        );
        // The next command asks again, and its own answer counts.
        let asked = thread::spawn(move || {
            let s = y.execute(0x07, &mut Count(1));
            (y, s)
        });
        let Some(Event::Ask { seq, .. }) = Event::decode(&read_frame(&mut peer).unwrap()) else {
            panic!("the Control asks");
        };
        peer.write_all(&frame(
            &Event::Answer {
                seq,
                accepted: false,
            }
            .encode(),
        ))
        .unwrap();
        let (_, status) = asked.join().unwrap();
        assert_eq!(status, unit::BUSY | unit::ATTENTION);
        assert_eq!(told.load(Ordering::Relaxed), 1);
    }

    /// The end of a run waits for what a side sent: nothing is counted
    /// before the connection; once connected, the events go out and the
    /// drain finds none left.
    #[test]
    fn the_end_of_a_run_waits_for_what_was_sent() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap().to_string();
        let (sx, nx) = signal();
        let (sy, ny) = signal();
        let (_side_x, rx) = Ctca::side(sx);
        let (_side_y, ry) = Ctca::side(sy);
        let x = link(Endpoint::Listen(listener), rx, quiet());
        // Before a connection: for no one, not waited for.
        x.send(Event::Data(vec![0x5A; 100]));
        assert_eq!(x.unsent(Instant::now()), 0);
        let _y = link(Endpoint::Connect(address), ry, quiet());
        until(|| nx.load(Ordering::Relaxed) > 0 && ny.load(Ordering::Relaxed) > 0);
        for _ in 0..200 {
            x.send(Event::Data(vec![0x5A; 60_000]));
        }
        assert_eq!(x.unsent(Instant::now() + Duration::from_secs(10)), 0);
    }

    /// Two sides over TCP: attention for a Read, the Write's data, and a
    /// lost connection as a reset of the other side.
    #[test]
    fn two_sides_over_tcp() {
        use ferrite_ccw::{DataTransfer, Device, unit};

        /// A transfer for direct calls of `execute`: data to fetch, and
        /// what was stored.
        struct Plain {
            fetch: Vec<u8>,
            count: usize,
            stored: Vec<u8>,
        }
        impl DataTransfer for Plain {
            fn fetch(&mut self, buf: &mut [u8]) -> usize {
                let n = buf.len().min(self.fetch.len());
                buf[..n].copy_from_slice(&self.fetch[..n]);
                self.fetch.drain(..n);
                n
            }
            fn store(&mut self, data: &[u8]) -> usize {
                self.stored.extend_from_slice(data);
                data.len()
            }
            fn count(&self) -> Option<usize> {
                Some(self.count)
            }
        }
        let plain = |fetch: &[u8], count| Plain {
            fetch: fetch.to_vec(),
            count,
            stored: Vec::new(),
        };

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap().to_string();
        let (sx, nx) = signal();
        let (sy, ny) = signal();
        let (side_x, rx) = Ctca::side(sx);
        let (side_y, ry) = Ctca::side(sy);
        let mut x = Ctca::new(link(Endpoint::Listen(listener), rx, quiet()), side_x);
        let mut y = Ctca::new(link(Endpoint::Connect(address), ry, quiet()), side_y);
        // Connected: each side has the other's greeting.
        until(|| nx.load(Ordering::Relaxed) > 0 && ny.load(Ordering::Relaxed) > 0);
        // Y's Read waits; X gets attention.
        let mut read = plain(&[], 5);
        assert_eq!(y.execute(0x02, &mut read), 0);
        assert!(y.waiting());
        until(|| x.status() == Some(unit::ATTENTION));
        // X's Write: its data go to Y, whose Read ends.
        assert_eq!(
            x.execute(0x01, &mut plain(b"HELLO", 5)),
            unit::CHANNEL_END | unit::DEVICE_END
        );
        until(|| !y.waiting());
        assert_eq!(
            y.execute(0x02, &mut read),
            unit::CHANNEL_END | unit::DEVICE_END
        );
        assert_eq!(read.stored, b"HELLO");
    }

    /// The protocol as another Ferrite sees it, played by the test: the
    /// greeting first and nothing queued from before; frames both ways; a
    /// lost connection resets the other side and the side listens again;
    /// a frame too long ends the connection.
    #[test]
    fn the_protocol_on_the_wire() {
        use ferrite_ccw::{DataTransfer, Device, unit};

        struct Plain(Vec<u8>, usize);
        impl DataTransfer for Plain {
            fn fetch(&mut self, buf: &mut [u8]) -> usize {
                let n = buf.len().min(self.0.len());
                buf[..n].copy_from_slice(&self.0[..n]);
                n
            }
            fn store(&mut self, data: &[u8]) -> usize {
                self.0.extend_from_slice(data);
                data.len()
            }
            fn count(&self) -> Option<usize> {
                Some(self.1)
            }
        }
        fn next(peer: &mut TcpStream) -> Event {
            Event::decode(&read_frame(peer).unwrap()).unwrap()
        }

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let (s, _) = signal();
        let (side, receiver) = Ctca::side(s);
        let mut x = Ctca::new(link(Endpoint::Listen(listener), receiver, quiet()), side);
        // X's Read waits before the other side is there.
        let mut read = Plain(Vec::new(), 5);
        assert_eq!(x.execute(0x02, &mut read), 0);
        let mut peer = TcpStream::connect(address).unwrap();
        peer.set_read_timeout(Some(Duration::from_secs(10)))
            .unwrap();
        assert_eq!(read_frame(&mut peer).unwrap(), HELLO);
        assert_eq!(next(&mut peer), Event::Extended(false));
        assert_eq!(
            next(&mut peer),
            Event::Outstanding {
                command: 0x02,
                count: Some(5)
            }
        );
        // What X sent before the connection is not sent after it.
        peer.set_read_timeout(Some(Duration::from_millis(300)))
            .unwrap();
        assert!(read_frame(&mut peer).is_err());
        peer.set_read_timeout(Some(Duration::from_secs(10)))
            .unwrap();
        // The other side's Write: its data end X's Read.
        let mut f = frame(HELLO);
        f.extend(frame(&Event::Data(b"HI".to_vec()).encode()));
        peer.write_all(&f).unwrap();
        until(|| !x.waiting());
        assert_eq!(
            x.execute(0x02, &mut read),
            unit::CHANNEL_END | unit::DEVICE_END
        );
        assert_eq!(read.0, b"HI");
        // X's Write waits; the connection lost, it ends (compatibility
        // mode: channel end and device end).
        let mut write = Plain(b"ABC".to_vec(), 3);
        assert_eq!(x.execute(0x01, &mut write), 0);
        assert_eq!(
            next(&mut peer),
            Event::Outstanding {
                command: 0x01,
                count: None
            }
        );
        drop(peer);
        until(|| !x.waiting());
        assert_eq!(
            x.execute(0x01, &mut write),
            unit::CHANNEL_END | unit::DEVICE_END
        );
        // X listens again; a frame that is no event, or one too long (its
        // length alone), ends the connection.
        let too_long = (MAX_FRAME as u32 + 1).to_be_bytes().to_vec();
        for bad in [frame(&[9]), too_long] {
            let mut peer = TcpStream::connect(address).unwrap();
            peer.set_read_timeout(Some(Duration::from_secs(10)))
                .unwrap();
            assert_eq!(read_frame(&mut peer).unwrap(), HELLO);
            assert_eq!(next(&mut peer), Event::Extended(false));
            let mut f = frame(HELLO);
            f.extend_from_slice(&bad);
            peer.write_all(&f).unwrap();
            let mut rest = Vec::new();
            assert_eq!(peer.read_to_end(&mut rest).unwrap(), 0);
        }
    }
}
