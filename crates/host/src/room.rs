//! The room a port has for connections that have nothing of their own yet
//! (D281): no display, no OPEN, no hello. With all of it taken one more
//! connection closes the one that has been silent longest. A client's
//! program sends its first bytes at once, so that the silent one is most
//! likely dead; to refuse the new one, or to let it wait, would let a few
//! silent connections lock the port.

use std::collections::BTreeMap;
use std::io::{self, Read};
use std::net::{IpAddr, Shutdown, SocketAddr, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use crate::outbox;
use crate::seldom::Seldom;

/// The connections that the TN3270 server's port has room for while they
/// negotiate, if it has no more devices than that, and those without a request at the device server's.
pub const MOST: usize = 64;

/// How often a port tells the operator of the connections it closed, or
/// cannot accept: once in this time, with the count of the others.
pub const TOLD_EVERY: Duration = Duration::from_secs(10);

/// How often a pause looks whether its connection was closed.
const LOOK: Duration = Duration::from_millis(100);

#[derive(Debug)]
struct Guest {
    number: u64,
    /// The connection, to end it.
    stream: TcpStream,
    from: SocketAddr,
    /// When something came from it last, or it came itself.
    heard: Instant,
    /// What it has to send first is there: it waits for this side.
    arrived: bool,
    /// It has something of its own: it takes no room.
    seated: bool,
    ended: Arc<AtomicBool>,
}

#[derive(Debug)]
struct State {
    guests: Vec<Guest>,
    numbers: u64,
    closed: Seldom,
}

/// The room of one port, for all its listeners together.
#[derive(Debug)]
pub struct Room {
    most: usize,
    state: Mutex<State>,
}

/// A connection that was closed to make room, for the operator.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Closed {
    /// The client's address.
    pub from: SocketAddr,
    /// The connections that the room is for.
    pub most: usize,
    /// How many more were closed before it and not told.
    pub more: u32,
    /// The address most of the connections are from, and how many: the one
    /// closed may have nothing to do with them.
    pub many: (IpAddr, usize),
}

impl Closed {
    /// Why, and how many more, for the operator.
    pub fn why(&self) -> String {
        let more = match self.more {
            0 => String::new(),
            n => format!(" ({n} more not shown)"),
        };
        format!(
            "it was silent for the longest time of {}, the most there can be, {} of them from \
             {}{more}",
            self.most, self.many.1, self.many.0
        )
    }
}

/// A connection's place in the room. Dropped, it is free: the connection
/// has something of its own now, or has ended.
#[derive(Debug)]
pub struct Stay {
    room: Arc<Room>,
    number: u64,
    ended: Arc<AtomicBool>,
}

/// What a connection has of its own while it still has its [`Stay`]
/// ([`Stay::seat`]).
#[derive(Debug)]
pub struct Seat {
    room: Arc<Room>,
    number: u64,
}

/// The address that most of `guests` are from, and how many; `other` if
/// there are none.
fn most_from(guests: &[Guest], other: SocketAddr) -> (IpAddr, usize) {
    let mut counts = BTreeMap::new();
    for g in guests.iter().filter(|g| !g.seated) {
        *counts.entry(g.from.ip()).or_insert(0) += 1;
    }
    let most = counts.into_iter().max_by_key(|(_, n)| *n);
    most.unwrap_or((other.ip(), 0))
}

impl Room {
    /// Room for `most` connections, one at least.
    pub fn new(most: usize) -> Self {
        Self {
            most,
            state: Mutex::new(State {
                guests: Vec::new(),
                numbers: 0,
                closed: Seldom::new(TOLD_EVERY),
            }),
        }
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The place of the connection `stream`, and the one closed for it, if
    /// the operator is to be told of that.
    ///
    /// # Errors
    ///
    /// The host's, as without a free file descriptor: the connection cannot
    /// be held.
    pub fn enter(
        self: &Arc<Self>,
        stream: &TcpStream,
        from: SocketAddr,
    ) -> io::Result<(Stay, Option<Closed>)> {
        let stream = stream.try_clone()?;
        let ended = Arc::new(AtomicBool::new(false));
        let mut s = self.state();
        let mut closed = None;
        // More than one may have to go, as one that gave back what it had
        // takes room again.
        while s.guests.iter().filter(|g| !g.seated).count() >= self.most
            && let Some(at) = (0..s.guests.len())
                .filter(|&i| !s.guests[i].seated)
                .min_by_key(|&i| (s.guests[i].arrived, s.guests[i].heard))
        {
            let many = most_from(&s.guests, from);
            let guest = s.guests.remove(at);
            guest.ended.store(true, Ordering::SeqCst);
            let _ = guest.stream.shutdown(Shutdown::Both);
            if s.closed.tells(Instant::now()) {
                closed = Some(Closed {
                    from: guest.from,
                    most: self.most,
                    more: s.closed.rest().unwrap_or(0),
                    many,
                });
            }
        }
        s.numbers += 1;
        let number = s.numbers;
        s.guests.push(Guest {
            number,
            stream,
            from,
            heard: Instant::now(),
            arrived: false,
            seated: false,
            ended: Arc::clone(&ended),
        });
        drop(s);
        let stay = Stay {
            room: Arc::clone(self),
            number,
            ended,
        };
        Ok((stay, closed))
    }
}

impl Stay {
    /// Something came from the connection.
    pub fn heard(&self) {
        let mut s = self.room.state();
        if let Some(g) = s.guests.iter_mut().find(|g| g.number == self.number) {
            g.heard = Instant::now();
        }
    }

    /// What the connection has to send first is there, and is not answered
    /// yet: a silent one goes before it.
    pub fn arrived(&self) {
        let mut s = self.room.state();
        if let Some(g) = s.guests.iter_mut().find(|g| g.number == self.number) {
            g.arrived = true;
        }
    }

    /// To tell the room that the connection has something of its own.
    pub fn seat(&self) -> Seat {
        Seat {
            room: Arc::clone(&self.room),
            number: self.number,
        }
    }

    /// Set once the connection was closed to make room.
    pub fn ended(&self) -> &Arc<AtomicBool> {
        &self.ended
    }

    /// Waits for `time`, or until the connection is closed to make room.
    pub fn pause(&self, time: Duration) {
        let end = Instant::now() + time;
        while !self.ended.load(Ordering::SeqCst) {
            let left = end.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return;
            }
            thread::sleep(left.min(LOOK));
        }
    }

    /// Reads from the connection `stream` until `until`, all together: a
    /// limit for each read alone would let one that sends a byte now and
    /// then go on.
    pub fn first<'a>(&'a self, stream: &'a TcpStream, until: Instant) -> Bytes<'a> {
        Bytes {
            stream,
            until: Some(until),
            stay: self,
        }
    }

    /// Reads from the connection `stream` until it ends or is closed to make
    /// room. What comes does not count here as heard.
    pub fn rest<'a>(&'a self, stream: &'a TcpStream) -> Bytes<'a> {
        Bytes {
            stream,
            until: None,
            stay: self,
        }
    }
}

impl Seat {
    /// Whether the connection has something of its own: then it takes no
    /// room, and is not closed to make some.
    pub fn taken(&self, taken: bool) {
        let mut s = self.room.state();
        if let Some(g) = s.guests.iter_mut().find(|g| g.number == self.number) {
            g.seated = taken;
        }
    }

    /// Closes the connection.
    pub fn close(&self) {
        let s = self.room.state();
        if let Some(g) = s.guests.iter().find(|g| g.number == self.number) {
            crate::outbox::end(&g.stream, &g.ended);
        }
    }
}

impl Drop for Stay {
    fn drop(&mut self) {
        let number = self.number;
        self.room.state().guests.retain(|g| g.number != number);
    }
}

/// The bytes of a connection ([`Stay::first`], [`Stay::rest`]).
#[derive(Debug)]
pub struct Bytes<'a> {
    stream: &'a TcpStream,
    until: Option<Instant>,
    stay: &'a Stay,
}

impl Read for Bytes<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let n = outbox::read_until(self.stream, buf, &self.stay.ended, self.until)?;
        if n > 0 && self.until.is_some() {
            self.stay.heard();
        }
        Ok(n)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;

    /// Connections to one listener: this side's stream and the client's.
    fn connections(n: usize) -> Vec<(TcpStream, SocketAddr, TcpStream)> {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        (0..n)
            .map(|_| {
                let client = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
                client
                    .set_read_timeout(Some(Duration::from_millis(100)))
                    .unwrap();
                let (stream, from) = listener.accept().unwrap();
                (stream, from, client)
            })
            .collect()
    }

    /// Whether the client sees its connection closed.
    fn closed(client: &TcpStream) -> bool {
        matches!((&mut &*client).read(&mut [0]), Ok(0))
    }

    #[test]
    fn the_one_silent_for_the_longest_time_makes_room() {
        let room = Arc::new(Room::new(2));
        let c = connections(4);
        let enter = |i: usize| {
            thread::sleep(Duration::from_millis(5));
            room.enter(&c[i].0, c[i].1).unwrap()
        };
        let (first, told) = enter(0);
        assert_eq!(told, None);
        let (second, told) = enter(1);
        assert_eq!(told, None);
        thread::sleep(Duration::from_millis(5));
        first.heard();
        let (third, told) = enter(2);
        let want = Closed {
            from: c[1].1,
            most: 2,
            more: 0,
            many: (c[1].1.ip(), 2),
        };
        assert_eq!(told, Some(want));
        assert!(second.ended().load(Ordering::SeqCst));
        assert!(!closed(&c[0].2) && closed(&c[1].2) && !closed(&c[2].2));
        // The place of one that went is free, and the one that was closed
        // has none any more.
        drop((first, second));
        let (_fourth, told) = enter(3);
        assert_eq!(told, None);
        assert!(!closed(&c[2].2) && !third.ended().load(Ordering::SeqCst));
    }

    #[test]
    fn one_whose_request_is_there_is_not_silent() {
        let room = Arc::new(Room::new(2));
        let c = connections(3);
        let enter = |i: usize| room.enter(&c[i].0, c[i].1).unwrap().0;
        let first = enter(0);
        first.arrived();
        thread::sleep(Duration::from_millis(5));
        let (second, _third) = (enter(1), enter(2));
        assert!(second.ended().load(Ordering::SeqCst));
        assert!(!first.ended().load(Ordering::SeqCst));
    }

    #[test]
    fn one_with_a_seat_takes_no_room() {
        let room = Arc::new(Room::new(1));
        let c = connections(4);
        let enter = |i: usize| room.enter(&c[i].0, c[i].1).unwrap().0;
        let ended = |s: &Stay| s.ended().load(Ordering::SeqCst);
        let first = enter(0);
        first.seat().taken(true);
        let second = enter(1);
        assert!(!ended(&first) && !ended(&second));
        // It gives its seat back: both go for the next one.
        first.seat().taken(false);
        let third = enter(2);
        assert!(ended(&first) && ended(&second) && !ended(&third));
    }

    #[test]
    fn closed_connections_are_told_seldom() {
        let room = Arc::new(Room::new(1));
        let mut told = Vec::new();
        let mut stays = Vec::new();
        for (stream, from, _client) in &connections(4) {
            let (stay, closed) = room.enter(stream, *from).unwrap();
            stays.push(stay);
            told.push(closed.is_some());
        }
        assert_eq!(told, [false, true, false, false]);
        let why = Closed {
            from: "127.0.0.1:1".parse().unwrap(),
            most: 64,
            more: 2,
            many: ("192.0.2.1".parse().unwrap(), 60),
        }
        .why();
        let want = "it was silent for the longest time of 64, the most there can be, 60 of them \
                    from 192.0.2.1 (2 more not shown)";
        assert_eq!(why, want);
    }

    /// The time is for all of the first bytes, and a pause ends with the
    /// connection.
    #[test]
    fn the_first_bytes_have_one_time() {
        use std::io::Write;
        let room = Arc::new(Room::new(1));
        let mut c = connections(2);
        let (stream, from, mut client) = c.remove(0);
        let (stay, _) = room.enter(&stream, from).unwrap();
        let drips = thread::spawn(move || {
            while client.write_all(&[0]).is_ok() {
                thread::sleep(Duration::from_millis(20));
            }
        });
        let start = Instant::now();
        let mut first = stay.first(&stream, start + Duration::from_millis(300));
        let e = first.read_exact(&mut [0; 1 << 16]).unwrap_err();
        assert_eq!(e.kind(), io::ErrorKind::TimedOut);
        assert!(start.elapsed() >= Duration::from_millis(300));
        let pauses = thread::spawn(move || stay.pause(Duration::from_secs(60)));
        let _next = room.enter(&c[0].0, c[0].1).unwrap();
        pauses.join().unwrap();
        drop(stream);
        drips.join().unwrap();
    }
}
