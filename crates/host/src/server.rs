//! The TN3270 server: a listener thread, and per session a reader and a writer thread. Devices are assigned from
//! a [`Registry`] by device or group name; a client without a name gets the first free device that has no name of
//! its own (a device with one is reserved for the clients that ask for it); without a device the client sees a
//! notice screen and is disconnected. A client that gives the name of the session menu ([`Registry::menu`])
//! chooses its display there ([`crate::menu`]), and comes back to it by a Telnet IP. A client whose terminal type
//! is no 3270's gets a 3215 or a 1052 with the telnet backend ([`crate::linecon`], D163); one that gives no
//! terminal type is told so and closed. A 3278, a 3279 or an `IBM-DYNAMIC` client is asked its extended
//! attributes, the last its size too, by a Read Partition Query before it gets a display (D167, D253).
//! The port has room for a number of clients without a device; one more closes the one that sent nothing for the
//! longest time. Those at the menu have a room of their own, so that connections which send nothing
//! close no terminal that stands there (D281).

use std::io::{self, Read, Write};
use std::mem::{Discriminant, discriminant};
use std::net::{Shutdown, SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex, PoisonError};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use ferrite_devices::ds3270::{
    Attributes, is_query_reply, reply_attributes, reply_codes, reply_size,
};

use crate::linecon::{self, LineConsole};
use crate::listen::{self, Door};
use crate::menu::{self, Choice};
use crate::outbox::{self, Unread, outbox};
use crate::room::{MOST, Room, Stay};
use crate::seldom::Told;
use crate::tcpnje::keepalive;
use crate::tn3270::{Connection, Inbound, Request, frame, is_structured};
use crate::waiting::{Place, Queue};

/// The device "assigned" to a client of the session menu, so that TN3270E
/// confirms the menu's name; no device has this number.
const MENU_DEVICE: u16 = u16::MAX;

/// What sessions tell the machine.
#[derive(Debug)]
pub enum Event {
    /// A client connected to the device; its outbound records go to the
    /// sender.
    Connected {
        /// The device number.
        device: u16,
        /// The device's name (LU name).
        name: String,
        /// The group of the device, if any.
        group: Option<String>,
        /// The client's screen: its model or its size (D167).
        client: Client,
        /// The client's extended attributes, if it has any (D253).
        attributes: Option<Attributes>,
        /// Outbound records (command code and data) for the client.
        outbound: outbox::Client,
    },
    /// The client of the device gave its extended attributes after the time
    /// for its query reply, after Connected: the display has them from its
    /// next command on, and keeps its contents and its size (D280).
    Attributes {
        /// The device number.
        device: u16,
        /// The client's extended attributes.
        attributes: Attributes,
    },
    /// The client of the device has no extended attributes, or its query
    /// reply came late: for the operator, after Connected (D256). Or it
    /// went when it was asked, and there was no Connected.
    Unattributed {
        /// The device number; none for a client that went before it had a
        /// display.
        device: Option<u16>,
        /// The client, and why.
        client: Unattributed,
    },
    /// An inbound record from the client of the device.
    Inbound {
        /// The device number.
        device: u16,
        /// The record: AID, cursor address, data.
        record: Vec<u8>,
        /// Its place in the queue, free again with the event.
        place: Place,
    },
    /// The client of a display, or of a console by telnet, does not read, and
    /// so much output waited for it that its session is ended
    /// ([`outbox::UNREAD`]): for the operator. A display's Disconnected
    /// follows.
    Unread {
        /// The device number.
        device: u16,
        /// The client's address.
        client: Option<String>,
    },
    /// The client of the device disconnected.
    Disconnected {
        /// The device number.
        device: u16,
    },
    /// The port closed a client without a device to make room for another,
    /// or can take no connection: for the operator.
    Port {
        /// Where, and what.
        text: String,
    },
}

/// The records of a session that wait for the machine at most. No more is
/// read from the client until it has taken one: a client that sends faster
/// would fill the host's storage. An operator does not come near it.
pub const WAITING: usize = 16;

/// How often a session that waits for a place looks whether its client is
/// still there: it does not read meanwhile, so nothing else would tell.
const LOOK: Duration = Duration::from_millis(250);

/// A place for a record of the client of `conn`. One whose client went while
/// the machine took none gets a place beyond the last, and so do those that
/// were read with it. No more is read then ([`Timed::over`]), so these are
/// the records of one read at most. None once the connection was ended
/// because the client does not read.
fn place(queue: &Arc<Queue>, conn: &mut Connection<Timed>) -> Option<Place> {
    while !conn.stream().over {
        if let Some(place) = queue.place(LOOK) {
            return Some(place);
        }
        let gone = conn.stream().gone();
        conn.stream().over = gone;
    }
    let unread = conn.stream().unread.load(Ordering::SeqCst);
    (!unread).then(|| queue.beyond())
}

/// A client's screen, as the server learned it (D167 Q2).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Client {
    /// A 3278 or 3279 of model 2 to 5, by its terminal type; 2 for a 3270
    /// terminal type that names no model.
    Model(u8),
    /// `IBM-DYNAMIC`: the size its query reply gave, rows and columns;
    /// `None` without a reply in time or a size in it.
    Dynamic(Option<(u16, u16)>),
}

/// A client whose display has no extended attributes (D256).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Unattributed {
    /// Its terminal type, as printable characters.
    pub terminal_type: String,
    /// TN3270E rather than TN3270.
    pub extended: bool,
    /// Why.
    pub why: Why,
}

/// Why a client's display has no extended attributes (D256).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Why {
    /// Its terminal type is none of those that are asked.
    NotAsked,
    /// No query reply came in time.
    Silent {
        /// The time it had.
        time: Duration,
        /// The first bytes of the first records that came instead, as the
        /// client sent them (in TN3270E with their header).
        received: Vec<Vec<u8>>,
        /// The bytes of a record whose end did not come.
        part: usize,
    },
    /// Its query reply has neither Color nor Highlighting.
    Unnamed(Reply),
    /// This query reply came after the time for it.
    Late {
        /// The time since the query.
        after: Duration,
        /// It names extended attributes: the display has them now, unless
        /// its control unit is a B unit.
        named: bool,
        /// The reply.
        reply: Reply,
    },
    /// It closed the connection after the server's query.
    Closed,
    /// The connection ended after the server's query by another error, in
    /// the error's words.
    Ended(String),
}

impl Why {
    /// Why a client that was asked has no session.
    fn gone(e: &io::Error) -> Self {
        use io::ErrorKind::{BrokenPipe, ConnectionAborted, ConnectionReset, UnexpectedEof};
        match e.kind() {
            BrokenPipe | ConnectionAborted | ConnectionReset | UnexpectedEof => Self::Closed,
            _ => Self::Ended(e.to_string()),
        }
    }
}

/// What the operator is told of a query reply: not the record, whose length
/// is the client's choice.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Reply {
    /// Its codes, each once.
    pub codes: Vec<u8>,
    /// The bytes at its end that hold no whole structured field.
    pub rest: usize,
    /// The bytes of the record.
    pub length: usize,
}

impl Reply {
    fn of(record: &[u8]) -> Self {
        let (codes, rest) = reply_codes(record);
        Self {
            codes,
            rest,
            length: record.len(),
        }
    }
}

/// A terminal type on a display, in TN3270E or not, and the kind of the
/// reason, and whether the display has the attributes now: told once a
/// minute ([`Told`]).
type Same = (Option<u16>, String, bool, Discriminant<Why>, bool);

/// The time a dynamic client has for its query reply (D167, N78).
pub const QUERY_TIME: Duration = Duration::from_secs(5);

/// The time another client has for it (D253, N127): its size is known,
/// only its extended attributes are lost without a reply.
pub const ATTRIBUTES_TIME: Duration = Duration::from_secs(2);

/// Write Structured Field (the command code of a record) with Read
/// Partition Query ([CU] p. 1-36).
const QUERY: [u8; 6] = [0xF3, 0x00, 0x05, 0x01, 0xFF, 0x02];

/// Erase/Write without data, its write control character resetting the
/// keyboard and the modified data tags: the record before the query. A
/// client's script may begin at the first write: s3270 with the host in its
/// command waits for an input field if the first record is the query, and
/// the connect screen has none.
const EMPTY: [u8; 2] = [0xF5, 0xC3];

/// The time a client has for the whole negotiation.
const NEGOTIATION_TIME: Duration = Duration::from_secs(30);

/// A session's stream, with the time its reads end by: a limit for each
/// read alone would let a client that sends a byte now and then go on
/// without end.
struct Timed {
    stream: TcpStream,
    until: Option<Instant>,
    /// Set once the connection of the display's session was ended.
    ended: Arc<AtomicBool>,
    /// Set if that was because its client does not read.
    unread: Arc<AtomicBool>,
    /// The client went while its records waited: reads give the end. The
    /// host may still have much of what came before a reset.
    over: bool,
    /// Its place among the clients without a device, while it is one.
    stay: Option<Stay>,
}

impl Timed {
    /// The client has no device: it has this place, until the next
    /// [`Self::seated`].
    fn unseated(&mut self, stay: Stay) {
        // The menu has no time of its own, and its client may be gone.
        let _ = keepalive(&self.stream);
        self.ended = Arc::clone(stay.ended());
        self.stay = Some(stay);
    }

    /// The client has a device, which has `client`.
    fn seated(&mut self, client: &outbox::Client) {
        self.ended = client.ended();
        self.unread = client.unread();
        self.stay = None;
        // A session waits for a terminal that is cut off, as long as it takes.
        let _ = socket2::SockRef::from(&self.stream).set_keepalive(false);
    }

    /// Reads end `time` from now, all together.
    fn limit(&mut self, time: Duration) {
        self.until = Some(Instant::now() + time);
    }

    /// Reads wait for the client again.
    fn unlimited(&mut self) -> io::Result<()> {
        #[cfg(test)]
        tests::fault()?;
        self.until = None;
        Ok(())
    }

    /// Whether the client has gone, without taking what it sent. One that
    /// closed in order after more than was read is not seen yet: its data
    /// come before the end. A poll and not a non-blocking read: that would
    /// hold for the writer's handle too.
    fn gone(&self) -> bool {
        if self.unread.load(Ordering::SeqCst) {
            return true;
        }
        if matches!(self.stream.take_error(), Ok(Some(_)) | Err(_)) {
            return true;
        }
        match outbox::ready(&self.stream, Duration::ZERO) {
            Ok(false) => false,
            Ok(true) => match self.stream.peek(&mut [0]) {
                Ok(n) => n == 0,
                Err(e) => e.kind() != io::ErrorKind::Interrupted,
            },
            Err(_) => true,
        }
    }
}

impl Read for Timed {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        #[cfg(test)]
        tests::fault()?;
        if self.over {
            return Ok(0);
        }
        let n = outbox::read_until(&self.stream, buf, &self.ended, self.until)?;
        // At the menu a key counts ([`choose`]), and not each byte.
        if n > 0
            && self.until.is_some()
            && let Some(stay) = &self.stay
        {
            stay.heard();
        }
        Ok(n)
    }
}

impl Write for Timed {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        #[cfg(test)]
        tests::fault()?;
        self.stream.write(buf)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.stream.flush()
    }
}

/// A second handle of a session's stream.
fn duplicate(stream: &TcpStream) -> io::Result<TcpStream> {
    #[cfg(test)]
    tests::fault()?;
    stream.try_clone()
}

/// Asks a client what it is: a Read Partition Query, after an Erase/Write
/// without data, and its query reply within `time`. Other records before the
/// reply are dropped; the reply is the server's, no display sees it. Without
/// it, or without Color and Highlighting in it, why the client has no
/// extended attributes.
fn query(
    conn: &mut Connection<Timed>,
    extended: bool,
    time: Duration,
) -> io::Result<Result<Vec<u8>, Why>> {
    let records = [frame(extended, &EMPTY), frame(extended, &QUERY)].concat();
    conn.stream().write_all(&records)?;
    conn.stream().limit(time);
    conn.listen();
    let reply = loop {
        match conn.read_record() {
            Ok(Some(r)) if is_query_reply(&r) => break Some(r),
            Ok(Some(_)) => {}
            Ok(None) => return Err(io::ErrorKind::UnexpectedEof.into()),
            Err(e)
                if matches!(
                    e.kind(),
                    io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
                ) =>
            {
                break None;
            }
            Err(e) => return Err(e),
        }
    };
    conn.stream().unlimited()?;
    let (received, part) = conn.heard();
    Ok(reply.ok_or(Why::Silent {
        time,
        received,
        part,
    }))
}

/// What a session knows of its client, and what the operator is told of one
/// without extended attributes (D256). A query reply after the time for it
/// still counts (D280).
struct Known {
    /// The client's screen, for the displays it takes from now on.
    client: Client,
    /// Its extended attributes, for them too.
    attributes: Option<Attributes>,
    /// The client without them, and why.
    missing: Option<Unattributed>,
    /// When it was asked.
    asked: Instant,
    /// A late reply without extended attributes came.
    unnamed: bool,
    /// What is to be told once it has a display: once in a session, not for
    /// each display it takes at the menu.
    untold: Vec<Unattributed>,
}

impl Known {
    fn new(
        client: Client,
        attributes: Option<Attributes>,
        missing: Option<Unattributed>,
        asked: Instant,
    ) -> Self {
        Self {
            client,
            attributes,
            untold: missing.iter().cloned().collect(),
            missing,
            asked,
            unnamed: false,
        }
    }

    /// Takes a record with the AID X'88' after the time for the reply: the
    /// extended attributes for the display that the client has (`seated`),
    /// if it gives them. The first reply that names any counts, and only of
    /// a client that gave none in time. The display keeps its size: a real
    /// one's changes at a power-on alone. A client at the menu has no
    /// display yet, and is one that answered.
    fn late(&mut self, record: &[u8], seated: bool) -> Option<Attributes> {
        let missing = self.missing.as_ref()?;
        if !matches!(missing.why, Why::Silent { .. }) || !is_query_reply(record) {
            return None;
        }
        if self.client == Client::Dynamic(None) {
            self.client = Client::Dynamic(reply_size(record));
        }
        let attributes = reply_attributes(record);
        let named = attributes.is_some();
        if !named && std::mem::replace(&mut self.unnamed, true) {
            return None;
        }
        let reply = Reply::of(record);
        let after = self.asked.elapsed();
        if seated {
            self.untold.push(Unattributed {
                why: Why::Late {
                    after,
                    named,
                    reply,
                },
                ..missing.clone()
            });
        } else {
            self.untold.clear();
            if !named {
                self.untold.push(Unattributed {
                    why: Why::Unnamed(reply),
                    ..missing.clone()
                });
            }
        }
        if named {
            self.missing = None;
            self.attributes.clone_from(&attributes);
        }
        attributes.filter(|_| seated)
    }

    /// Tells it, with the client's display.
    fn tell<T: From<Event>>(
        &mut self,
        registry: &Mutex<Registry>,
        events: &Sender<T>,
        device: u16,
    ) {
        for client in self.untold.drain(..) {
            tell(registry, events, Some(device), client);
        }
    }
}

/// Tells the machine of a client without extended attributes, unless it was
/// told the same within the last minute ([`Told`]).
fn tell<T: From<Event>>(
    registry: &Mutex<Registry>,
    events: &Sender<T>,
    device: Option<u16>,
    client: Unattributed,
) {
    let now = Instant::now();
    let same = (
        device,
        client.terminal_type.clone(),
        client.extended,
        discriminant(&client.why),
        matches!(client.why, Why::Late { named: true, .. }),
    );
    if registry.lock().unwrap().told.takes(same, now) {
        let _ = events.send(Event::Unattributed { device, client }.into());
    }
}

/// A terminal type for the operator: the client chose its bytes.
fn printable(terminal_type: &str) -> String {
    let shown = |c: char| if c.is_ascii_graphic() { c } else { '?' };
    terminal_type.chars().take(40).map(shown).collect()
}

/// A device that TN3270 clients may use.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    /// The device number.
    pub device: u16,
    /// The device name (LU name), upper case.
    pub name: String,
    /// The group the device belongs to, upper case, if any.
    pub group: Option<String>,
    /// The name is the device's own, given in the configuration, not the
    /// device number: only a client that asks for it gets the device.
    pub reserved: bool,
    in_use: bool,
    /// The address of the session's client.
    client: Option<String>,
}

impl Entry {
    /// Whether a session has the device.
    pub fn in_use(&self) -> bool {
        self.in_use
    }

    /// The address of the client whose session has the device (D242 Q5).
    pub fn client(&self) -> Option<&str> {
        self.client.as_deref()
    }
}

/// The devices for TN3270 sessions.
#[derive(Clone, Debug, Default)]
pub struct Registry {
    entries: Vec<Entry>,
    /// The 3215s and 1052s for line-mode clients (D163).
    pub consoles: Vec<Arc<LineConsole>>,
    /// The name the session menu has (an LU name), upper case; none, no
    /// menu.
    pub menu: Option<String>,
    /// The CPC's name, for the menu.
    pub title: String,
    /// The time a client has for its query reply; none, [`QUERY_TIME`] for
    /// a dynamic client and [`ATTRIBUTES_TIME`] for another.
    pub query_time: Option<Duration>,
    told: Told<Same>,
    /// The rooms of the port, once it is served.
    rooms: Option<Rooms>,
}

/// The rooms of the port for clients without a device.
#[derive(Clone, Debug)]
struct Rooms {
    /// Those that negotiate, are asked what they are, or get a notice.
    new: Arc<Room>,
    /// Those at the menu, where a terminal may stand for days.
    menu: Arc<Room>,
}

impl Rooms {
    fn new(new: usize, menu: usize) -> Self {
        Self {
            new: Arc::new(Room::new(new)),
            menu: Arc::new(Room::new(menu)),
        }
    }
}

impl Registry {
    /// The rooms, the same for all listeners of the port. Each has a place
    /// for each device at least: a terminal for each may stand at the menu,
    /// and all may come at once, as at the start of a CPC.
    fn rooms(&mut self) -> Rooms {
        let devices = self.entries.len() + self.consoles.len();
        self.rooms
            .get_or_insert_with(|| Rooms::new(MOST.max(devices), MOST.max(devices)))
            .clone()
    }

    /// Adds a device with its name (by default the device number in
    /// hexadecimal; a name of its own reserves it) and group.
    pub fn add(&mut self, device: u16, name: Option<&str>, group: Option<&str>) {
        let reserved = name.is_some();
        let name = name.map_or_else(|| format!("{device:03X}"), str::to_uppercase);
        self.entries.push(Entry {
            device,
            name,
            group: group.map(str::to_uppercase),
            reserved,
            in_use: false,
            client: None,
        });
        self.entries.sort_by_key(|e| e.device);
    }

    /// The devices.
    pub fn entries(&self) -> &[Entry] {
        &self.entries
    }

    /// Assigns a free device: the one with the name, the first of the
    /// group with the name, or without a name the first by device number
    /// that has no name of its own (as the oracle keeps a device with a
    /// group name for the clients that ask for the group).
    pub fn assign(&mut self, name: Option<&str>) -> Option<(u16, String)> {
        let name = name.map(str::to_uppercase);
        let e = self.entries.iter_mut().find(|e| {
            !e.in_use
                && match &name {
                    None => !e.reserved,
                    Some(n) => e.name == *n || e.group.as_ref() == Some(n),
                }
        })?;
        e.in_use = true;
        Some((e.device, e.name.clone()))
    }

    /// Assigns the device of a number, if it is free.
    pub fn assign_device(&mut self, device: u16) -> Option<(u16, String)> {
        let e = self
            .entries
            .iter_mut()
            .find(|e| e.device == device && !e.in_use)?;
        e.in_use = true;
        Some((e.device, e.name.clone()))
    }

    /// The group of a device.
    pub fn group(&self, device: u16) -> Option<String> {
        self.entries
            .iter()
            .find(|e| e.device == device)
            .and_then(|e| e.group.clone())
    }

    /// The session on the device assigned is the client's at `client`.
    pub fn seat(&mut self, device: u16, client: Option<String>) {
        for e in &mut self.entries {
            if e.device == device && e.in_use {
                e.client = client.clone();
            }
        }
    }

    /// The device is free again.
    pub fn release(&mut self, device: u16) {
        for e in &mut self.entries {
            if e.device == device {
                e.in_use = false;
                e.client = None;
            }
        }
    }
}

/// A display that a session has, from its assignment on. Dropped, it is free
/// again, whatever way the session ends: a client that goes at any step, a
/// call that fails, a panic of the session's thread.
struct Seat<'a, T: From<Event>> {
    registry: &'a Mutex<Registry>,
    events: &'a Sender<T>,
    device: u16,
    name: String,
    /// The machine was told of the session, and is told of its end.
    connected: bool,
}

impl<'a, T: From<Event>> Seat<'a, T> {
    /// The display that `assign` takes from the registry, for the client at
    /// `peer`: seated under the one lock (D242), so that no one sees the
    /// display in use without its client.
    fn take(
        registry: &'a Mutex<Registry>,
        events: &'a Sender<T>,
        peer: Option<&str>,
        assign: impl FnOnce(&mut Registry) -> Option<(u16, String)>,
    ) -> Option<Self> {
        let (device, name) = {
            let mut r = registry.lock().unwrap();
            let assigned = assign(&mut r)?;
            r.seat(assigned.0, peer.map(str::to_owned));
            assigned
        };
        Some(Self {
            registry,
            events,
            device,
            name,
            connected: false,
        })
    }
}

impl<T: From<Event>> Drop for Seat<'_, T> {
    /// The machine learns of the end before the device can be assigned
    /// again, so that the next session's Connected comes after it: the end
    /// is sent and the device released under the registry's lock, which the
    /// next session's assignment waits for. Released after the lock is let
    /// go, a client that connects in between would find the device in use.
    fn drop(&mut self) {
        let lock = self.registry.lock();
        let mut registry = lock.unwrap_or_else(PoisonError::into_inner);
        if self.connected {
            let device = self.device;
            let _ = self.events.send(Event::Disconnected { device }.into());
        }
        registry.release(self.device);
    }
}

/// Starts the server on `listener`; its events go to `events`, as they
/// are or in the machine's own type of input.
pub fn serve<T: From<Event> + Send + 'static>(
    listener: TcpListener,
    registry: Arc<Mutex<Registry>>,
    events: Sender<T>,
) -> JoinHandle<()> {
    let at = name(&listener);
    let (to, server) = (events.clone(), at.clone());
    let mut door = Door::new(listener, move |why| {
        let text = format!("{server}: {why}");
        let _ = to.send(Event::Port { text }.into());
    });
    let room = registry.lock().unwrap().rooms().new;
    thread::spawn(move || {
        loop {
            let (stream, from) = door.accept();
            // Here, so that there are no more threads than places.
            let stay = match enter(&room, &stream, from, &at, &events) {
                Ok(stay) => stay,
                Err(e) => {
                    door.failed(&e);
                    continue;
                }
            };
            let registry = Arc::clone(&registry);
            let (events, at) = (events.clone(), at.clone());
            let served = listen::start("tn3270 session", move || {
                let _ = session(stream, stay, &at, &registry, &events);
            });
            if let Err(e) = served {
                door.failed(&e);
            }
        }
    })
}

/// The server of `listener` for the operator.
fn name(listener: &TcpListener) -> String {
    match listener.local_addr() {
        Ok(at) => format!("the TN3270 server on {at}"),
        Err(_) => "the TN3270 server".into(),
    }
}

/// The place of a client without a device. A client closed for it is told,
/// `at` the server.
fn enter<T: From<Event>>(
    room: &Arc<Room>,
    stream: &TcpStream,
    from: SocketAddr,
    at: &str,
    events: &Sender<T>,
) -> io::Result<Stay> {
    let (stay, closed) = room.enter(stream, from)?;
    if let Some(c) = closed {
        let text = format!(
            "{at}: the connection from {}, without a display or console, is closed for a new \
             one: {}",
            c.from,
            c.why()
        );
        let _ = events.send(Event::Port { text }.into());
    }
    Ok(stay)
}

/// The notice for a client without a device, as an Erase/Write record.
fn notice(request: &Request) -> Vec<u8> {
    let what = match &request.name {
        Some(n) => format!("FERRITE: NO FREE DEVICE NAMED {n}"),
        None => "FERRITE: NO FREE DEVICE".to_string(),
    };
    // Erase/Write, WCC with keyboard restore, SBA row 2, the text.
    let mut record = vec![0xF5, 0xC3, 0x11, 0xC1, 0x50];
    record.extend(ferrite_media::ebcdic::encode(&what));
    record
}

/// The session of a client, which begins without a device and with this
/// place, at the server `at`.
fn session<T: From<Event>>(
    stream: TcpStream,
    stay: Stay,
    at: &str,
    registry: &Mutex<Registry>,
    events: &Sender<T>,
) -> io::Result<()> {
    // A read's time limit is set on the handle that reads: on Windows a
    // duplicate does not see one set on the other.
    let mut conn = Connection::new(Timed {
        stream: duplicate(&stream)?,
        until: None,
        ended: Arc::clone(stay.ended()),
        unread: Arc::default(),
        stay: Some(stay),
        over: false,
    });
    conn.stream().limit(NEGOTIATION_TIME);
    let peer = stream.peer_addr().ok().map(|a| a.to_string());
    let menu = registry.lock().unwrap().menu.clone();
    let mut seated: Option<Seat<T>> = None;
    let seat = conn.stream().stay.as_ref().map(Stay::seat);
    let taken = |taken| seat.iter().for_each(|s| s.taken(taken));
    let negotiated = conn.negotiate(|r| {
        // A client that asks once more in one negotiation (TN3270E) gives
        // back what it got.
        seated = None;
        taken(false);
        if menu.is_some() && menu == r.name {
            return menu.clone().map(|name| (MENU_DEVICE, name));
        }
        // Before it has one, so that it is not closed once it has.
        taken(true);
        seated = Seat::take(registry, events, peer.as_deref(), |registry| {
            registry.assign(r.name.as_deref())
        });
        // Of these there are no more than devices.
        taken(seated.is_some());
        seated.as_ref().map(|s| (s.device, s.name.clone()))
    });
    let negotiated = match negotiated {
        Ok(n) => n,
        // No terminal type (refused, or none within the time): neither a
        // 3270 nor a line-mode client (D163).
        Err(e) => {
            // A client may go after it got its display (TN3270E).
            drop(seated);
            let mut s = stream;
            let _ = s.write_all(
                b"\r\nFERRITE: no terminal type; a TN3270 client, or a telnet client that \
                  sends its terminal type, is needed\r\n",
            );
            let _ = s.shutdown(Shutdown::Both);
            return Err(e);
        }
    };
    conn.stream().unlimited()?;
    if negotiated.line {
        let console = {
            let r = registry.lock().unwrap();
            linecon::assign(&r.consoles, negotiated.request.name.as_deref())
        };
        let stay = conn.stream().stay.take();
        let (_, parser, pending) = conn.into_parts();
        let Some(console) = console else {
            let mut s = stream;
            let what = match &negotiated.request.name {
                Some(n) => format!("no free console printer-keyboard named {n}"),
                None => "no free console printer-keyboard".to_string(),
            };
            let _ = s.write_all(format!("FERRITE: {what}\r\n").as_bytes());
            if let Some(stay) = stay {
                stay.pause(Duration::from_secs(1));
            }
            return s.shutdown(Shutdown::Both);
        };
        drop(stay);
        let device = console.device;
        if linecon::session(console, stream, parser, pending, peer.clone()) {
            let client = peer;
            let _ = events.send(Event::Unread { device, client }.into());
        }
        return Ok(());
    }
    let extended = negotiated.extended;
    let at_menu = match negotiated.device {
        Some((device, _)) => device == MENU_DEVICE,
        None => {
            let mut s = stream;
            s.write_all(&frame(extended, &notice(&negotiated.request)))?;
            if let Some(stay) = &conn.stream().stay {
                stay.pause(Duration::from_secs(3));
            }
            return s.shutdown(Shutdown::Both);
        }
    };
    let request = &negotiated.request;
    let unattributed = |why| Unattributed {
        terminal_type: printable(&request.terminal_type),
        extended,
        why,
    };
    let asked = Instant::now();
    let reply = if request.asked() {
        let time = registry.lock().unwrap().query_time;
        let time = time.unwrap_or(if request.dynamic() {
            QUERY_TIME
        } else {
            ATTRIBUTES_TIME
        });
        query(&mut conn, extended, time).inspect_err(|e| {
            // Whatever the error: the connection is gone.
            let device = seated.as_ref().map(|s| s.device);
            tell(registry, events, device, unattributed(Why::gone(e)));
        })?
    } else {
        Err(Why::NotAsked)
    };
    let client = if request.dynamic() {
        Client::Dynamic(reply.as_deref().ok().and_then(reply_size))
    } else {
        Client::Model(request.model())
    };
    let attributes = reply.as_deref().ok().and_then(reply_attributes);
    let missing = attributes
        .is_none()
        .then(|| unattributed(reply.map_or_else(|why| why, |r| Why::Unnamed(Reply::of(&r)))));
    let mut known = Known::new(client, attributes, missing, asked);
    let queue = Queue::new(WAITING);
    loop {
        let mut seat = match seated.take() {
            Some(s) => s,
            None => {
                let room = registry.lock().unwrap().rooms().menu;
                let from = stream.peer_addr()?;
                let Ok(stay) = enter(&room, &stream, from, at, events) else {
                    break;
                };
                conn.stream().unseated(stay);
                let peer = peer.as_deref();
                match choose(
                    &mut conn, &stream, extended, registry, events, peer, &mut known,
                )? {
                    Some(s) => s,
                    None => break,
                }
            }
        };
        let device = seat.device;
        let (outbound, records) = outbox();
        let outbound = outbox::Client::new(outbound, duplicate(&stream)?);
        let (ended, unread) = (outbound.ended(), outbound.unread());
        conn.stream().seated(&outbound);
        let detached = Arc::new(AtomicBool::new(false));
        let writer = writer(
            duplicate(&stream)?,
            extended,
            records,
            Arc::clone(&ended),
            Arc::clone(&detached),
        );
        let group = registry.lock().unwrap().group(device);
        seat.connected = true;
        let _ = events.send(
            Event::Connected {
                device,
                name: seat.name.clone(),
                group,
                client: known.client,
                attributes: known.attributes.clone(),
                outbound,
            }
            .into(),
        );
        known.tell(registry, events, device);
        let mut back = false;
        loop {
            match conn.read_inbound() {
                Ok(Some(Inbound::Record(reply))) if is_structured(&reply) => {
                    if let Some(attributes) = known.late(&reply, true) {
                        let _ = events.send(Event::Attributes { device, attributes }.into());
                    }
                    known.tell(registry, events, device);
                }
                Ok(Some(Inbound::Record(record))) => {
                    let Some(place) = place(&queue, &mut conn) else {
                        break;
                    };
                    let inbound = Event::Inbound {
                        device,
                        record,
                        place,
                    };
                    if events.send(inbound.into()).is_err() {
                        break;
                    }
                }
                // Telnet IP: back to the menu, for a session begun there.
                Ok(Some(Inbound::Interrupt)) if at_menu => {
                    back = true;
                    break;
                }
                Ok(Some(Inbound::Interrupt)) => {}
                _ => break,
            }
        }
        detached.store(back, Ordering::SeqCst);
        if unread.load(Ordering::SeqCst) {
            let client = peer.clone();
            let _ = events.send(Event::Unread { device, client }.into());
        }
        // Free again, before the writer is waited for: it goes on until the
        // machine has learned of the end.
        drop(seat);
        if !back {
            outbox::end(&stream, &ended);
            let _ = writer.join();
            return Ok(());
        }
        // The device's last records are sent before the menu.
        let _ = writer.join();
    }
    stream.shutdown(Shutdown::Both)
}

/// The session menu until the client chooses a free display (`Some`),
/// seated for the client at `peer`, or ends (`None`).
fn choose<'a, T: From<Event>>(
    conn: &mut Connection<Timed>,
    stream: &TcpStream,
    extended: bool,
    registry: &'a Mutex<Registry>,
    events: &'a Sender<T>,
    peer: Option<&str>,
    known: &mut Known,
) -> io::Result<Option<Seat<'a, T>>> {
    let mut message = String::new();
    let mut out = duplicate(stream)?;
    loop {
        let screen = {
            let r = registry.lock().unwrap();
            menu::screen(&r.title, r.entries(), &message)
        };
        out.write_all(&frame(extended, &screen))?;
        let record = loop {
            match conn.read_inbound()? {
                None => return Ok(None),
                Some(Inbound::Interrupt) => break None,
                Some(Inbound::Record(r)) if is_structured(&r) => {
                    known.late(&r, false);
                }
                Some(Inbound::Record(r)) => break Some(r),
            }
        };
        if let Some(stay) = &conn.stream().stay {
            stay.heard();
        }
        let Some(record) = record else { continue };
        message.clear();
        match menu::choice(&record) {
            Choice::End => return Ok(None),
            Choice::Again => {}
            Choice::Display(text) => {
                let place = conn.stream().stay.as_ref().map(Stay::seat);
                let taken = |taken| place.iter().for_each(|s| s.taken(taken));
                // Before it has one, so that it is not closed once it has.
                taken(true);
                let seat = Seat::take(registry, events, peer, |r| {
                    let number = u16::from_str_radix(&text, 16).ok();
                    let by_number = number.and_then(|n| r.assign_device(n));
                    by_number.or_else(|| r.assign(Some(&text)))
                });
                if seat.is_some() {
                    return Ok(seat);
                }
                taken(false);
                message = format!("No free display named {text}");
            }
        }
    }
}

/// Sends the outbound records until the machine drops the sender or the
/// connection fails; then the connection is closed, unless the session
/// went back to the menu (`detached`).
fn writer(
    stream: TcpStream,
    extended: bool,
    records: Unread,
    ended: Arc<AtomicBool>,
    detached: Arc<AtomicBool>,
) -> JoinHandle<()> {
    thread::spawn(move || {
        records.write_all(|record| outbox::write(&stream, &frame(extended, &record), &ended));
        if !detached.load(Ordering::SeqCst) {
            outbox::end(&stream, &ended);
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::telnet::{self, IAC, WILL, WONT, option, sub};
    use crate::tn3270::code;
    use ferrite_devices::console::Ibm3215;
    use ferrite_devices::ds3270::aid;
    use std::cell::Cell;
    use std::panic::{AssertUnwindSafe, catch_unwind};
    use std::sync::mpsc::channel;

    /// What a call of a session does in place of its work.
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    enum Fault {
        /// It fails, as a socket option does on macOS once the client has
        /// reset the connection.
        Error,
        Panic,
    }

    thread_local! {
        /// The calls of this thread's session before the one with the fault.
        static FAULT: Cell<Option<(u32, Fault)>> = const { Cell::new(None) };
    }

    /// Called at each call of a session on its stream that can fail.
    pub(super) fn fault() -> io::Result<()> {
        match FAULT.take() {
            None => Ok(()),
            Some((0, Fault::Error)) => Err(io::ErrorKind::InvalidInput.into()),
            Some((0, Fault::Panic)) => panic!("the test's panic"),
            Some((n, fault)) => {
                FAULT.set(Some((n - 1, fault)));
                Ok(())
            }
        }
    }

    /// How a scripted client goes when it has sent its steps.
    #[derive(Clone, Copy, Debug)]
    enum End {
        /// It sends no more, and takes what comes until the session ends.
        Quiet,
        /// It is gone at once: what the server sends then is answered by a
        /// reset.
        Gone,
    }

    /// Runs a session in this thread with a client that sends `steps`
    /// without waiting and goes. Whether the session panicked.
    fn scripted(
        registry: &Mutex<Registry>,
        events: &Sender<Event>,
        steps: &[Vec<u8>],
        end: End,
    ) -> bool {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let mut client = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        let (stream, from) = listener.accept().unwrap();
        let room = registry.lock().unwrap().rooms().new;
        let stay = enter(&room, &stream, from, "", events).unwrap();
        client.write_all(&steps.concat()).unwrap();
        let client = match end {
            End::Quiet => {
                client.shutdown(Shutdown::Write).unwrap();
                Some(client)
            }
            End::Gone => {
                drop(client);
                None
            }
        };
        let ended = catch_unwind(AssertUnwindSafe(|| {
            session(stream, stay, "", registry, events)
        }));
        drop(client);
        ended.is_err()
    }

    /// What clients of each kind send, step by step: with TN3270E, one that
    /// asks for a second display in the negotiation, answers the query, and
    /// types; one of the session menu that takes a display, goes back and
    /// takes another; one with TN3270; and a line-mode client.
    fn scripts() -> Vec<(&'static str, Vec<Vec<u8>>)> {
        use crate::client::{QUERY_REPLY, bytes};
        use ferrite_devices::ds3270::{Model, Screen, Start, WriteCommand};
        let request = |name: &str| {
            let mut r = vec![code::DEVICE_TYPE, code::REQUEST];
            r.extend_from_slice(b"IBM-3278-2-E");
            r.push(code::CONNECT);
            r.extend_from_slice(name.as_bytes());
            sub(option::TN3270E, &r)
        };
        let functions = sub(option::TN3270E, &[code::FUNCTIONS, code::REQUEST]);
        let reply = frame(true, &bytes(QUERY_REPLY));
        let enter = [aid::ENTER, 0x40, 0x40];
        let interrupt = vec![IAC, telnet::IP];
        // The entry of a display in the menu.
        let entry = |name: &str| {
            let mut s = Screen::new(Model::M2);
            let menu = menu::screen("", &[], "");
            s.write(WriteCommand::EraseWrite, Start::Cursor, &menu[1..])
                .unwrap();
            s.type_text(name).unwrap();
            s.press(aid::ENTER);
            frame(true, &s.read_modified())
        };
        let tn3270e = vec![
            telnet::option(WILL, option::TN3270E).to_vec(),
            request("240"),
            request("241"),
            functions.clone(),
            reply.clone(),
            frame(true, &enter),
        ];
        let menu = vec![
            telnet::option(WILL, option::TN3270E).to_vec(),
            request("MENU"),
            functions,
            reply,
            entry("240"),
            frame(true, &enter),
            interrupt,
            entry("241"),
            frame(true, &enter),
        ];
        let terminal = |t: &[u8]| {
            vec![
                telnet::option(WONT, option::TN3270E).to_vec(),
                telnet::option(WILL, option::TERMINAL_TYPE).to_vec(),
                sub(option::TERMINAL_TYPE, &[&[0], t].concat()),
            ]
        };
        let mut tn3270 = terminal(b"IBM-3278-2@240");
        for opt in [option::EOR, option::BINARY] {
            tn3270.push(telnet::option(WILL, opt).to_vec());
            tn3270.push(telnet::option(telnet::DO, opt).to_vec());
        }
        tn3270.push(frame(false, &enter));
        let mut line = terminal(b"ansi");
        line.push(b"hello\r\n".to_vec());
        vec![
            ("TN3270E", tn3270e),
            ("menu", menu),
            ("TN3270", tn3270),
            ("line", line),
        ]
    }

    /// The registry of the scripted clients, their console, and a machine
    /// that lets go of a display's records when it learns of the end. It
    /// gives the number of sessions it was told of, each with its end before
    /// the next one's begin on the same display.
    #[allow(clippy::type_complexity)]
    fn scene() -> (
        Mutex<Registry>,
        Arc<Mutex<Ibm3215>>,
        Sender<Event>,
        JoinHandle<usize>,
    ) {
        let mut registry = Registry::default();
        registry.add(0x240, None, None);
        registry.add(0x241, None, None);
        registry.menu = Some("MENU".into());
        let unit = Arc::new(Mutex::new(Ibm3215::default()));
        registry.consoles.push(Arc::new(LineConsole::new(
            0x01F,
            None,
            None,
            Arc::clone(&unit),
            ferrite_arch_s370::Io::default(),
            "console".into(),
            None,
        )));
        let (events, received) = channel();
        let machine = thread::spawn(move || {
            let mut sessions = 0;
            let mut connected = std::collections::BTreeMap::new();
            for event in received {
                match event {
                    Event::Connected {
                        device, outbound, ..
                    } => {
                        sessions += 1;
                        assert!(connected.insert(device, outbound).is_none());
                    }
                    Event::Attributes { device, .. } => assert!(connected.contains_key(&device)),
                    Event::Inbound { device, .. } => assert!(connected.contains_key(&device)),
                    // One that went when it was asked was not connected.
                    Event::Unattributed { device, client } => assert_eq!(
                        device.is_some_and(|d| connected.contains_key(&d)),
                        !matches!(client.why, Why::Closed | Why::Ended(_))
                    ),
                    Event::Unread { device, .. } => panic!("{device:03X} is read"),
                    Event::Port { text } => panic!("{text}"),
                    Event::Disconnected { device } => {
                        assert!(connected.remove(&device).is_some());
                    }
                }
            }
            assert!(connected.is_empty(), "{connected:?}");
            sessions
        });
        (Mutex::new(registry), unit, events, machine)
    }

    /// No session has a display or the console.
    fn all_free(registry: &Mutex<Registry>, unit: &Mutex<Ibm3215>, when: &str) {
        let r = registry.lock().unwrap();
        for e in r.entries() {
            assert!(!e.in_use() && e.client().is_none(), "{when}: {e:?}");
        }
        let console = &r.consoles[0];
        assert!(!console.in_use() && console.peer().is_none(), "{when}");
        assert_eq!(unit.lock().unwrap().typed_ahead(), 0, "{when}");
    }

    /// A client that goes after any part of what it has to send leaves no
    /// display and no console in use.
    #[test]
    fn a_client_that_goes_at_any_step_leaves_nothing_in_use() {
        let (registry, unit, events, machine) = scene();
        for (kind, steps) in scripts() {
            for n in 0..=steps.len() {
                // After the step, and within the next one.
                let mut parts = vec![steps[..n].to_vec()];
                if let Some(next) = steps.get(n) {
                    let mut part = steps[..n].to_vec();
                    part.push(next[..next.len() - 1].to_vec());
                    parts.push(part);
                }
                for part in parts {
                    for end in [End::Quiet, End::Gone, End::Gone] {
                        assert!(!scripted(&registry, &events, &part, end));
                        let sent = part.concat().len();
                        let when = format!("{kind}, {n} steps, {sent} bytes, {end:?}");
                        all_free(&registry, &unit, &when);
                    }
                }
            }
        }
        drop(events);
        assert!(machine.join().unwrap() > 0);
    }

    /// Whichever call of a session on its stream fails, or panics, the
    /// display and the console are free after it, and the machine has
    /// learned of the end of each session it was told of.
    #[test]
    fn a_session_that_fails_at_any_call_leaves_nothing_in_use() {
        let (registry, unit, events, machine) = scene();
        for (kind, steps) in scripts() {
            for fault in [Fault::Error, Fault::Panic] {
                let mut calls = 0;
                loop {
                    FAULT.set(Some((calls, fault)));
                    let panicked = scripted(&registry, &events, &steps, End::Quiet);
                    let left = FAULT.take();
                    all_free(&registry, &unit, &format!("{kind}, {fault:?} at {calls}"));
                    // The session made fewer calls.
                    if left.is_some() {
                        assert!(!panicked);
                        break;
                    }
                    assert_eq!(panicked, fault == Fault::Panic);
                    calls += 1;
                }
                assert!(calls > 5, "{kind}: {calls} calls");
            }
        }
        drop(events);
        assert!(machine.join().unwrap() > 0);
    }

    /// A client that sends a record without an end loses its connection, in
    /// its session and when it is asked, and its display is free again.
    #[test]
    fn a_record_without_an_end_ends_the_session() {
        use crate::client::Client as Tester;
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let mut registry = Registry::default();
        registry.add(0x240, None, None);
        // The time for the reply does not end the query first.
        registry.query_time = Some(Duration::from_secs(60));
        let registry = Arc::new(Mutex::new(registry));
        let (events, received) = channel::<Event>();
        serve(listener, Arc::clone(&registry), events);
        let wait = Duration::from_secs(10);
        for in_session in [true, false] {
            let mut client = if in_session {
                let client = Tester::connect(addr, "240");
                let told = received.recv_timeout(wait).unwrap();
                assert!(matches!(told, Event::Connected { .. }), "{told:?}");
                client
            } else {
                let mut client = Tester::connect_as(addr, "240", "IBM-3278-2-E");
                client.queried();
                client
            };
            // The client stays: it is the server that ends the connection.
            let mut sent = 0;
            while client.send_bytes(&[0x40; 4096]).is_ok() {
                sent += 4096;
                assert!(sent < 1 << 28, "the server takes a record without an end");
            }
            match received.recv_timeout(wait).unwrap() {
                Event::Disconnected { device: 0x240 } if in_session => {}
                Event::Unattributed { client, .. } if !in_session => {
                    assert!(matches!(client.why, Why::Ended(_)), "{client:?}");
                }
                e => panic!("{e:?}"),
            }
            let end = Instant::now() + wait;
            while registry.lock().unwrap().entries()[0].in_use() {
                assert!(Instant::now() < end, "the display is in use");
                thread::sleep(Duration::from_millis(5));
            }
        }
    }

    /// Of a client that sends faster than the machine takes, [`WAITING`]
    /// records wait and the others stay with the client; all come, in their
    /// order. A session that waits ends with the machine.
    #[test]
    fn few_records_wait_for_the_machine() {
        use crate::client::Client as Tester;
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let mut registry = Registry::default();
        registry.add(0x240, None, None);
        let registry = Arc::new(Mutex::new(registry));
        let (events, received) = channel::<Event>();
        serve(listener, Arc::clone(&registry), events);
        let wait = Duration::from_secs(10);
        let mut client = Tester::connect(addr, "240");
        let told = received.recv_timeout(wait).unwrap();
        assert!(matches!(told, Event::Connected { .. }), "{told:?}");
        for n in 0..100 {
            client.send(&[aid::ENTER, 0x40, 0x40, n]);
        }
        let mut waiting = std::collections::VecDeque::new();
        for n in 0..84 {
            while waiting.len() < WAITING {
                waiting.push_back(received.recv_timeout(wait).unwrap());
            }
            if n < 3 {
                let more = received.recv_timeout(Duration::from_millis(100));
                assert!(more.is_err(), "{more:?}");
            }
            match waiting.pop_front() {
                Some(Event::Inbound { record, .. }) => assert_eq!(record[3], n),
                e => panic!("{e:?}"),
            }
        }
        // Sixteen wait, one more is read: the session waits for a place.
        client.send(&[aid::CLEAR]);
        while waiting.len() < WAITING {
            waiting.push_back(received.recv_timeout(wait).unwrap());
        }
        drop((received, waiting));
        let end = Instant::now() + wait;
        while registry.lock().unwrap().entries()[0].in_use() {
            assert!(Instant::now() < end, "the display is in use");
            thread::sleep(Duration::from_millis(5));
        }
    }

    /// A client that goes while its records wait and the machine takes none:
    /// its display is free, and the records come before its end.
    #[test]
    fn a_client_that_goes_while_its_records_wait_leaves_the_display() {
        use crate::client::Client as Tester;
        let wait = Duration::from_secs(20);
        // The seventeenth is held by the session; none follows. It was sent
        // as the others were, and is given with them.
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let mut registry = Registry::default();
        registry.add(0x240, None, None);
        let registry = Arc::new(Mutex::new(registry));
        let (events, received) = channel::<Event>();
        serve(listener, Arc::clone(&registry), events);
        let mut client = Tester::connect(addr, "240");
        for n in 0..=WAITING as u8 {
            client.send(&[aid::ENTER, 0x40, 0x40, n]);
        }
        // The machine takes nothing, for longer than one look.
        thread::sleep(LOOK * 2);
        let in_use = || registry.lock().unwrap().entries()[0].in_use();
        assert!(in_use());
        drop(client);
        let end = Instant::now() + wait;
        while in_use() {
            assert!(Instant::now() < end, "the display is in use");
            thread::sleep(Duration::from_millis(5));
        }
        let events: Vec<Event> = received.try_iter().collect();
        let [
            Event::Connected { .. },
            records @ ..,
            Event::Disconnected { device: 0x240 },
        ] = &events[..]
        else {
            panic!("{events:?}");
        };
        assert_eq!(records.len(), WAITING + 1);
        for (n, e) in records.iter().enumerate() {
            let Event::Inbound { record, .. } = e else {
                panic!("{e:?}");
            };
            assert_eq!(usize::from(record[3]), n);
        }
    }

    /// Records that came together, more than wait: all are given, also if
    /// the client goes before the machine takes one, and its display is free
    /// before that.
    #[test]
    fn records_that_were_read_come_after_their_client_went() {
        use crate::client::Client as Tester;
        const COUNT: usize = WAITING + 4;
        let wait = Duration::from_secs(10);
        for go in [|c: Tester| drop(c), Tester::abort] {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let addr = listener.local_addr().unwrap();
            let mut registry = Registry::default();
            registry.add(0x240, None, None);
            let registry = Arc::new(Mutex::new(registry));
            let (events, received) = channel::<Event>();
            serve(listener, Arc::clone(&registry), events);
            let mut client = Tester::connect(addr, "240");
            let told = received.recv_timeout(wait).unwrap();
            assert!(matches!(told, Event::Connected { .. }), "{told:?}");
            let record = |n| [0, 0, 0, 0, 0, aid::ENTER, 0x40, 0x40, n, 0xFF, 0xEF];
            let together: Vec<u8> = (0..COUNT as u8).flat_map(record).collect();
            client.send_bytes(&together).unwrap();
            // The session has read them: a reset takes back what it has not.
            thread::sleep(LOOK * 2);
            go(client);
            // The machine takes nothing.
            let end = Instant::now() + wait;
            while registry.lock().unwrap().entries()[0].in_use() {
                assert!(Instant::now() < end, "the display is in use");
                thread::sleep(Duration::from_millis(5));
            }
            for n in 0..COUNT as u8 {
                match received.recv_timeout(wait) {
                    Ok(Event::Inbound { record, .. }) => assert_eq!(record[3], n),
                    e => panic!("record {n}: {e:?}"),
                }
            }
            let end = received.recv_timeout(wait).unwrap();
            assert!(matches!(end, Event::Disconnected { .. }), "{end:?}");
        }
    }

    /// Of a client that sends without end and then resets its connection, no
    /// more is given beyond the places than one read holds, though the host
    /// still has the rest.
    #[test]
    fn a_client_that_floods_and_resets_leaves_few_records() {
        use crate::client::Client as Tester;
        const RECORD: [u8; 8] = [0, 0, 0, 0, 0, aid::CLEAR, 0xFF, 0xEF];
        let wait = Duration::from_secs(10);
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let mut registry = Registry::default();
        registry.add(0x240, None, None);
        let registry = Arc::new(Mutex::new(registry));
        let (events, received) = channel::<Event>();
        serve(listener, Arc::clone(&registry), events);
        let mut client = Tester::connect(addr, "240");
        let told = received.recv_timeout(wait).unwrap();
        assert!(matches!(told, Event::Connected { .. }), "{told:?}");
        // Twelve reads; the host takes them, the session the first.
        client.send_bytes(&RECORD.repeat(12 * 512)).unwrap();
        thread::sleep(LOOK * 2);
        client.abort();
        // The machine takes nothing.
        let end = Instant::now() + wait;
        while registry.lock().unwrap().entries()[0].in_use() {
            assert!(Instant::now() < end, "the display is in use");
            thread::sleep(Duration::from_millis(5));
        }
        let mut records = 0;
        loop {
            match received.recv_timeout(wait) {
                Ok(Event::Inbound { .. }) => records += 1,
                Ok(Event::Disconnected { .. }) => break,
                e => panic!("{e:?}"),
            }
        }
        assert!(
            (WAITING..=WAITING + 4096 / RECORD.len() + 1).contains(&records),
            "{records}"
        );
    }

    /// A client that does not read: its session ends once so much waits for
    /// it, the machine is told why, and the display is free.
    #[test]
    fn a_client_that_does_not_read_loses_its_display() {
        use crate::client::Client as Tester;
        let wait = Duration::from_secs(20);
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let mut registry = Registry::default();
        registry.add(0x240, None, None);
        let registry = Arc::new(Mutex::new(registry));
        let (events, received) = channel::<Event>();
        serve(listener, Arc::clone(&registry), events);
        let client = Tester::connect(addr, "240");
        let Ok(Event::Connected { outbound, .. }) = received.recv_timeout(wait) else {
            panic!("not connected");
        };
        // What the sockets hold comes on top of the limit.
        let sent = (0..4096).take_while(|_| outbound.send(vec![0x40; 1 << 16]));
        let sent = sent.count();
        assert!((outbox::UNREAD >> 16..4096).contains(&sent), "{sent}");
        let told = received.recv_timeout(wait).unwrap();
        let Event::Unread {
            device: 0x240,
            client: Some(at),
        } = told
        else {
            panic!("{told:?}");
        };
        assert!(at.starts_with("127.0.0.1:"), "{at}");
        let told = received.recv_timeout(wait).unwrap();
        assert!(
            matches!(told, Event::Disconnected { device: 0x240 }),
            "{told:?}"
        );
        assert!(!registry.lock().unwrap().entries()[0].in_use());
        drop(client);
    }

    #[test]
    fn assigns_by_name_group_and_first_free() {
        let mut r = Registry::default();
        r.add(0x0C1, None, Some("tso"));
        r.add(0x0C0, Some("master"), None);
        r.add(0x0C2, None, Some("TSO"));
        assert_eq!(r.assign(Some("master")), Some((0x0C0, "MASTER".into())));
        assert_eq!(r.assign(Some("master")), None);
        assert_eq!(r.assign(Some("tso")), Some((0x0C1, "0C1".into())));
        assert_eq!(r.assign(None), Some((0x0C2, "0C2".into())));
        assert_eq!(r.assign(None), None);
        r.release(0x0C1);
        assert_eq!(r.assign(Some("0c1")), Some((0x0C1, "0C1".into())));
    }

    /// A device with a name of its own, as the console of MVS/CE, goes
    /// only to a client that asks for it, though it is first by number
    /// and free.
    #[test]
    fn a_name_of_its_own_reserves_the_device() {
        let mut r = Registry::default();
        r.add(0x010, Some("console"), None);
        r.add(0x400, None, Some("tso"));
        r.add(0x401, None, None);
        assert_eq!(r.assign(None), Some((0x400, "400".into())));
        assert_eq!(r.assign(None), Some((0x401, "401".into())));
        assert_eq!(r.assign(None), None);
        assert_eq!(r.assign(Some("CONSOLE")), Some((0x010, "CONSOLE".into())));
    }

    /// As many clients as there are devices come at once, as at the start of
    /// a CPC: none is closed for another.
    #[test]
    fn the_clients_of_all_devices_have_room() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let mut registry = Registry::default();
        let devices = MOST as u16 + 6;
        for i in 0..devices {
            registry.add(0x400 + i, None, None);
        }
        let (events, received) = channel::<Event>();
        serve(listener, Arc::new(Mutex::new(registry)), events);
        let clients: Vec<_> = (0..devices)
            .map(|_| TcpStream::connect(addr).unwrap())
            .collect();
        let told = || received.recv_timeout(Duration::from_secs(1)).ok();
        assert!(told().is_none());
        let _one_more = TcpStream::connect(addr).unwrap();
        assert!(matches!(told(), Some(Event::Port { .. })));
        drop(clients);
    }

    /// Clients that send nothing are closed for the ones that come; a
    /// terminal at the menu stands in a room of its own, and the one there
    /// without a key for the longest time goes when that is full.
    #[test]
    fn clients_without_a_device_make_room() {
        use crate::client::Client;
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let mut registry = Registry::default();
        registry.add(0x400, None, None);
        registry.menu = Some("MENU".into());
        registry.rooms = Some(Rooms::new(2, 2));
        let (events, received) = channel();
        serve(listener, Arc::new(Mutex::new(registry)), events);
        let told = || loop {
            let event = received.recv_timeout(Duration::from_secs(10)).unwrap();
            if let Event::Port { text } = event {
                break text;
            }
        };
        let at_menu = || {
            let mut c = Client::connect(addr, "MENU");
            c.record();
            c
        };
        let mut first = at_menu();
        let second = at_menu();
        let mut silent: Vec<TcpStream> = (0..3)
            .map(|_| {
                let s = TcpStream::connect(addr).unwrap();
                s.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
                s
            })
            .collect();
        let from = silent[0].local_addr().unwrap();
        let start = format!(
            "the TN3270 server on {addr}: the connection from {from}, without a display or \
             console, is closed for a new one: "
        );
        let text = told();
        assert!(text.starts_with(&start), "{text}");
        // What the server asked, then the end.
        let mut asked = Vec::new();
        silent[0].read_to_end(&mut asked).unwrap();
        // A key at the menu, which is shown again; then the other terminal
        // there is the one to go.
        first.send(&[aid::ENTER, 0x40, 0x40]);
        first.record();
        let _third = at_menu();
        let text = told();
        assert!(text.contains("the most there can be, 2 of them from 127.0.0.1"));
        first.send(&[aid::ENTER, 0x40, 0x40]);
        first.record();
        drop(second);
    }

    /// A client of the session menu chooses a display, and comes back to
    /// the menu by a Telnet IP; the machine sees the display connected and
    /// disconnected.
    #[test]
    fn the_session_menu_and_back_by_interrupt() {
        use ferrite_devices::ds3270::{Model, Screen, Start, WriteCommand, aid};
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let mut registry = Registry::default();
        registry.add(0x010, Some("console"), None);
        registry.add(0x400, None, Some("tso"));
        registry.add(0x401, None, Some("tso"));
        registry.menu = Some("MENU".into());
        registry.title = "TEST".into();
        let (events, received) = channel();
        serve(listener, Arc::new(Mutex::new(registry)), events);
        let wait = Duration::from_secs(10);
        let mut client = crate::client::Client::connect(addr, "menu");
        // The menu, and the operator's entry in its input field.
        let enter = |client: &mut crate::client::Client, text: &str| {
            let record = client.record();
            let mut s = Screen::new(Model::M2);
            s.write(WriteCommand::EraseWrite, Start::Cursor, &record[1..])
                .unwrap();
            let shown = s.text();
            s.type_text(text).unwrap();
            s.press(aid::ENTER);
            client.send(&s.read_modified());
            shown
        };
        let menu = enter(&mut client, "XYZ");
        assert!(menu.contains("Ferrite  TEST") && menu.contains("401 401      TSO      free"));
        assert!(received.recv_timeout(Duration::from_millis(300)).is_err());
        let menu = enter(&mut client, "401");
        assert!(menu.contains("No free display named XYZ"), "{menu}");
        let outbound = match received.recv_timeout(wait).unwrap() {
            Event::Connected {
                device,
                name,
                group,
                outbound,
                ..
            } => {
                assert_eq!(
                    (device, name.as_str(), group.as_deref()),
                    (0x401, "401", Some("TSO"))
                );
                outbound
            }
            e => panic!("{e:?}"),
        };
        assert!(outbound.send(vec![0xF5, 0xC3]));
        assert_eq!(client.record(), [0xF5, 0xC3]);
        client.send(&[aid::ENTER, 0x40, 0x40]);
        assert!(matches!(
            received.recv_timeout(wait).unwrap(),
            Event::Inbound { device: 0x401, .. }
        ));
        // Telnet IP: the display is disconnected, and when the machine has
        // let it go, the menu is back with 401 free again.
        client.interrupt();
        assert!(matches!(
            received.recv_timeout(wait).unwrap(),
            Event::Disconnected { device: 0x401 }
        ));
        drop(outbound);
        let menu = enter(&mut client, "console");
        assert!(menu.contains("401 401      TSO      free"), "{menu}");
        assert!(matches!(
            received.recv_timeout(wait).unwrap(),
            Event::Connected { device: 0x010, .. }
        ));
    }

    /// A Telnet IP outside the menu does nothing: the session goes on.
    #[test]
    fn interrupt_without_the_menu_is_ignored() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let mut registry = Registry::default();
        registry.add(0x240, None, None);
        registry.menu = Some("MENU".into());
        let (events, received) = channel();
        serve(listener, Arc::new(Mutex::new(registry)), events);
        let wait = Duration::from_secs(10);
        let mut client = crate::client::Client::connect(addr, "240");
        // The machine keeps the session's sender.
        let _outbound = match received.recv_timeout(wait).unwrap() {
            Event::Connected {
                device: 0x240,
                outbound,
                ..
            } => outbound,
            e => panic!("{e:?}"),
        };
        client.interrupt();
        client.send(&[0x7D, 0x40, 0x40]);
        assert!(matches!(
            received.recv_timeout(wait).unwrap(),
            Event::Inbound { device: 0x240, .. }
        ));
    }

    /// A dynamic client is asked its size before it gets its display
    /// (D167 Q2): the size goes with Connected and no display sees the
    /// reply or a record before it; without a reply in time, no size; a
    /// client that goes while asked leaves its device free.
    #[test]
    fn a_dynamic_client_is_asked_its_size() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let mut registry = Registry::default();
        registry.add(0x240, None, None);
        registry.query_time = Some(Duration::from_millis(500));
        let registry = Arc::new(Mutex::new(registry));
        let (events, received) = channel();
        serve(listener, Arc::clone(&registry), events);
        let wait = Duration::from_secs(10);
        // s3270's Usable Area for 40x100, the Usable Area alone.
        let reply = [
            &[
                0x88, 0x00, 0x17, 0x81, 0x81, 0x01, 0x00, 0x00, 0x64, 0x00, 0x28,
            ][..],
            &[
                0x01, 0x00, 0x0A, 0x02, 0xE5, 0x00, 0x02, 0x00, 0x6F, 0x09, 0x0C, 0x0F, 0xA0,
            ],
        ]
        .concat();
        let mut client = crate::client::Client::connect_as(addr, "240", "IBM-DYNAMIC");
        client.queried();
        client.send(&[0x7D, 0x40, 0x40]);
        client.send(&reply);
        let outbound = match received.recv_timeout(wait).unwrap() {
            Event::Connected {
                device: 0x240,
                client: Client::Dynamic(Some((40, 100))),
                outbound,
                ..
            } => outbound,
            e => panic!("{e:?}"),
        };
        assert!(matches!(
            received.recv_timeout(wait).unwrap(),
            Event::Unattributed { .. }
        ));
        client.send(&[0x6D]);
        match received.recv_timeout(wait).unwrap() {
            Event::Inbound {
                device: 0x240,
                record,
                ..
            } => assert_eq!(record, [0x6D]),
            e => panic!("{e:?}"),
        }
        drop((client, outbound));
        assert!(matches!(
            received.recv_timeout(wait).unwrap(),
            Event::Disconnected { device: 0x240 }
        ));
        // No reply: no size, after the time.
        let mut client = crate::client::Client::connect_as(addr, "240", "IBM-DYNAMIC");
        client.queried();
        let outbound = match received.recv_timeout(wait).unwrap() {
            Event::Connected {
                device: 0x240,
                client: Client::Dynamic(None),
                outbound,
                ..
            } => outbound,
            e => panic!("{e:?}"),
        };
        assert!(matches!(
            received.recv_timeout(wait).unwrap(),
            Event::Unattributed { .. }
        ));
        drop((client, outbound));
        assert!(matches!(
            received.recv_timeout(wait).unwrap(),
            Event::Disconnected { device: 0x240 }
        ));
        // Gone while asked: no session, the device free again, and the
        // operator is told (D256). While it
        // is asked, the display is in use with its client (D242).
        let mut client = crate::client::Client::connect_as(addr, "240", "IBM-DYNAMIC");
        client.queried();
        {
            let r = registry.lock().unwrap();
            let e = &r.entries()[0];
            assert!(e.in_use());
            assert!(
                e.client().is_some_and(|c| c.starts_with("127.0.0.1:")),
                "{e:?}"
            );
        }
        drop(client);
        let free = Instant::now() + wait;
        while registry.lock().unwrap().entries()[0].in_use() {
            assert!(Instant::now() < free, "the device stays in use");
            thread::sleep(Duration::from_millis(10));
        }
        assert!(matches!(
            received.try_recv().unwrap(),
            Event::Unattributed { device: Some(0x240), client } if client.why == Why::Closed
        ));
        assert!(received.try_recv().is_err());
        let _client = crate::client::Client::connect(addr, "240");
        match received.recv_timeout(wait).unwrap() {
            Event::Connected { device, client, .. } => {
                assert_eq!((device, client), (0x240, Client::Model(2)));
            }
            e => panic!("{e:?}"),
        }
    }

    /// A client of a named model is asked for its query reply too, whether
    /// its type ends in `-E` or not: the attributes go with Connected, its
    /// size by its type, also if the reply gives another (D253). Without a
    /// reply in time it is a client without until the late reply comes, which
    /// gives them to the display (D280); a key pressed meanwhile does not
    /// reach it. A type that is no
    /// 3278's or 3279's is not asked.
    #[test]
    fn a_client_is_asked_its_attributes() {
        use crate::client::{Client as Tester, QUERY_REPLY, bytes};
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let mut registry = Registry::default();
        registry.add(0x240, None, None);
        registry.query_time = Some(Duration::from_millis(500));
        let (events, received) = channel();
        serve(listener, Arc::new(Mutex::new(registry)), events);
        let wait = Duration::from_secs(10);
        let connected = || match received.recv_timeout(wait).unwrap() {
            Event::Connected {
                client,
                attributes,
                outbound,
                ..
            } => (client, attributes, outbound),
            e => panic!("{e:?}"),
        };
        let gone = || {
            assert!(matches!(
                received.recv_timeout(wait).unwrap(),
                Event::Disconnected { device: 0x240 }
            ));
        };
        let reply = bytes(QUERY_REPLY);
        let names = ["IBM-3278-4-E", "IBM-3278-4", "IBM-3279-4"];
        for (name, answers) in names.iter().flat_map(|n| [(n, true), (n, false)]) {
            let mut client = Tester::connect_as(addr, "240", name);
            client.queried();
            // ENTER, before the reply.
            client.send(&[aid::ENTER, 0x40, 0x40]);
            if answers {
                // QUERY_REPLY gives 24 by 80.
                client.send(&reply);
            }
            let (kind, attributes, outbound) = connected();
            assert_eq!(kind, Client::Model(4));
            assert_eq!(attributes.is_some(), answers, "{name}");
            if let Some(a) = attributes {
                assert!(a.color && a.graphic_escape);
                assert_eq!(a.colors[..3], [0x00, 0xF1, 0xF2]);
                assert_eq!(a.highlights, [0x00, 0xF1, 0xF2, 0xF4, 0xF8]);
            }
            if !answers {
                let told = received.recv_timeout(wait).unwrap();
                assert!(matches!(told, Event::Unattributed { .. }), "{told:?}");
                client.send(&reply);
                let given = received.recv_timeout(wait).unwrap();
                assert!(
                    matches!(&given, Event::Attributes { device: 0x240, attributes } if attributes.color),
                    "{given:?}"
                );
                let told = received.recv_timeout(wait).unwrap();
                assert!(matches!(told, Event::Unattributed { .. }), "{told:?}");
            }
            client.send(&[aid::CLEAR]);
            match received.recv_timeout(wait).unwrap() {
                Event::Inbound { record, .. } => assert_eq!(record, [aid::CLEAR]),
                e => panic!("{e:?}"),
            }
            drop((client, outbound));
            gone();
        }
        let mut client = Tester::connect_as(addr, "240", "IBM-3277-2");
        let (_, attributes, outbound) = connected();
        assert_eq!(attributes, None);
        assert!(outbound.send(vec![0xF5, 0xC3]));
        assert_eq!(client.record(), [0xF5, 0xC3]);
    }

    /// The same type, for the same kind of reason, on the same display is
    /// told once a minute ([`Told`]).
    #[test]
    fn the_operator_is_not_told_the_same_again_at_once() {
        let registry = Mutex::new(Registry::default());
        let (events, received) = channel::<Event>();
        let told = |device, terminal_type: &str, why| {
            let client = Unattributed {
                terminal_type: terminal_type.into(),
                extended: false,
                why,
            };
            tell(&registry, &events, device, client);
            received.try_recv().is_ok()
        };
        let reply = |code| Why::Unnamed(Reply::of(&[0x88, 0, 4, 0x81, code]));
        assert!(told(Some(0x240), "IBM-3277-2", Why::NotAsked));
        assert!(!told(Some(0x240), "IBM-3277-2", Why::NotAsked));
        assert!(told(Some(0x241), "IBM-3277-2", Why::NotAsked));
        assert!(told(None, "IBM-3277-2", Why::Closed));
        // Two replies with other codes are the same reason.
        assert!(told(None, "IBM-3278-2", reply(0x80)));
        assert!(!told(None, "IBM-3278-2", reply(0x81)));
    }

    /// Only what a client's close gives is told as one; another error in
    /// its own words.
    #[test]
    fn the_operator_is_told_how_the_connection_ended() {
        for kind in [
            io::ErrorKind::UnexpectedEof,
            io::ErrorKind::ConnectionReset,
            io::ErrorKind::BrokenPipe,
        ] {
            assert_eq!(Why::gone(&kind.into()), Why::Closed);
        }
        let other = io::Error::new(io::ErrorKind::InvalidData, "not a record");
        assert_eq!(Why::gone(&other), Why::Ended("not a record".into()));
    }

    /// The machine is told of a client without extended attributes, after
    /// Connected: what came in place of the query reply, what the reply
    /// names, a late reply (once, and also one that comes at the menu), and
    /// a type that is not asked. Of one that has them it is told nothing.
    #[test]
    fn the_operator_is_told_why_a_client_has_no_attributes() {
        use crate::client::{Client as Tester, QUERY_REPLY, bytes};
        use ferrite_devices::ds3270::{Model, Screen, Start, WriteCommand};
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let mut registry = Registry::default();
        registry.add(0x240, None, None);
        registry.add(0x241, None, None);
        registry.menu = Some("MENU".into());
        let time = Duration::from_millis(500);
        registry.query_time = Some(time);
        let (events, received) = channel();
        serve(listener, Arc::new(Mutex::new(registry)), events);
        let next = || received.recv_timeout(Duration::from_secs(10)).unwrap();
        // Holds the session's sender: without it the session ends.
        let connected = || match next() {
            Event::Connected { outbound, .. } => outbound,
            e => panic!("{e:?}"),
        };
        let told = || match next() {
            Event::Unattributed {
                device: Some(0x240),
                client,
            } => client,
            e => panic!("{e:?}"),
        };
        let given = || {
            let e = next();
            assert!(
                matches!(e, Event::Attributes { device: 0x240, .. }),
                "{e:?}"
            );
        };
        let gone = || {
            let e = next();
            assert!(matches!(e, Event::Disconnected { .. }), "{e:?}");
        };
        let reply = bytes(QUERY_REPLY);
        let plain = bytes("88 0017818101000050001801000A02E50002006F090C0780");

        // A key, a TN3270E record of another data type, and a part of a
        // record instead of the reply; then the reply, twice.
        let mut client = Tester::connect_as(addr, "240", "IBM-3279-4-E");
        client.queried();
        client.send(&[aid::ENTER, 0x40, 0x40]);
        client
            .send_bytes(&[2, 0, 0, 0, 0, IAC, crate::telnet::EOR, 0, 0, 0])
            .unwrap();
        let outbound = connected();
        let silent = Unattributed {
            terminal_type: "IBM-3279-4-E".into(),
            extended: true,
            why: Why::Silent {
                time,
                received: vec![bytes("00000000007D4040"), bytes("0200000000")],
                part: 3,
            },
        };
        assert_eq!(told(), silent);
        // The rest of the record begun: a key from before the display was
        // there, dropped as the one before it.
        client
            .send_bytes(&[0, 0, aid::CLEAR, IAC, crate::telnet::EOR])
            .unwrap();
        client.send(&reply);
        client.send(&reply);
        client.send(&[aid::ENTER, 0x40, 0x40]);
        given();
        let late = told();
        assert_eq!(late.terminal_type, "IBM-3279-4-E");
        let Why::Late {
            after,
            named: true,
            reply: r,
        } = late.why
        else {
            panic!("{late:?}");
        };
        assert!(after >= time && r == Reply::of(&reply));
        assert_eq!(r.codes.len(), 10);
        let e = next();
        assert!(
            matches!(&e, Event::Inbound { record, .. } if record[..] == [aid::ENTER, 0x40, 0x40]),
            "{e:?}"
        );
        drop((client, outbound));
        gone();

        // A reply whose end comes late is a late one, not a key.
        let mut client = Tester::connect_as(addr, "240", "IBM-3279-3");
        client.queried();
        let sent = frame(true, &reply);
        client.send_bytes(&sent[..9]).unwrap();
        let outbound = connected();
        assert!(matches!(told().why, Why::Silent { part: 9, .. }));
        client.send_bytes(&sent[9..]).unwrap();
        given();
        assert!(matches!(told().why, Why::Late { reply: r, .. } if r == Reply::of(&reply)));
        drop((client, outbound));
        gone();

        // A reply without Color and Highlighting. The next is not late:
        // this one was in time.
        let mut client = Tester::connect_as(addr, "240", "IBM-3278-2");
        client.queried();
        client.send(&plain);
        let outbound = connected();
        assert_eq!(told().why, Why::Unnamed(Reply::of(&plain)));
        client.send(&reply);
        client.send(&[aid::CLEAR]);
        let e = next();
        assert!(matches!(e, Event::Inbound { .. }), "{e:?}");
        drop((client, outbound));
        gone();

        // Not asked, and a type with a control character.
        let client = Tester::connect_as(addr, "240", "IBM-3277-2\u{1b}");
        let outbound = connected();
        let other = told();
        assert_eq!(
            (other.why, &*other.terminal_type),
            (Why::NotAsked, "IBM-3277-2?")
        );
        drop((client, outbound));
        gone();

        // At the menu: silent, then the reply before the choice, which is
        // in time for the display.
        let mut client = Tester::connect_as(addr, "MENU", "IBM-3278-2");
        client.queried();
        let menu = client.record();
        let mut screen = Screen::new(Model::M2);
        screen
            .write(WriteCommand::EraseWrite, Start::Cursor, &menu[1..])
            .unwrap();
        screen.type_text("240").unwrap();
        screen.press(aid::ENTER);
        client.send(&reply);
        client.send(&screen.read_modified());
        let outbound = connected();
        // Back, and another display: not told again.
        client.interrupt();
        gone();
        drop(outbound);
        let menu = client.record();
        screen
            .write(WriteCommand::EraseWrite, Start::Cursor, &menu[1..])
            .unwrap();
        screen.type_text("241").unwrap();
        screen.press(aid::ENTER);
        client.send(&screen.read_modified());
        let outbound = connected();
        client.send(&[aid::CLEAR]);
        let e = next();
        assert!(matches!(e, Event::Inbound { device: 0x241, .. }), "{e:?}");
        drop((client, outbound));
        gone();

        // A new session within the minute: the same is not told again, but
        // another reason is, here at the menu, before it has a display.
        let mut client = Tester::connect_as(addr, "240", "IBM-3278-2");
        client.queried();
        drop(connected());
        assert!(matches!(told().why, Why::Silent { received, part: 0, .. } if received.is_empty()));
        gone();
        let mut client = Tester::connect_as(addr, "240", "IBM-3278-2");
        client.queried();
        let outbound = connected();
        client.send(&[aid::CLEAR]);
        let e = next();
        assert!(matches!(e, Event::Inbound { .. }), "{e:?}");
        drop((client, outbound));
        gone();
        let mut client = Tester::connect_as(addr, "MENU", "IBM-3278-2");
        client.queried();
        drop(client);
        let e = next();
        assert!(
            matches!(&e, Event::Unattributed { device: None, client } if client.why == Why::Closed),
            "{e:?}"
        );

        // With attributes: the next is its key.
        let mut client = Tester::connect_as(addr, "240", "IBM-3279-4");
        client.queried();
        client.send(&reply);
        let _outbound = connected();
        client.send(&reply);
        client.send(&[aid::CLEAR]);
        assert!(matches!(next(), Event::Inbound { .. }));
    }

    /// A reply after its time: the first that names extended attributes
    /// gives them to the display, and no other record with the AID X'88'
    /// uses that up. The size of a dynamic client, and its attributes, go to
    /// the display it takes next at the menu (D280).
    #[test]
    fn a_late_reply_counts_for_the_rest_of_the_session() {
        use crate::client::{Client as Tester, bytes};
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let mut registry = Registry::default();
        registry.add(0x240, None, None);
        registry.menu = Some("MENU".into());
        registry.query_time = Some(Duration::from_millis(300));
        let (events, received) = channel();
        serve(listener, Arc::new(Mutex::new(registry)), events);
        let next = || received.recv_timeout(Duration::from_secs(10)).unwrap();
        let connected = || match next() {
            Event::Connected {
                client,
                attributes,
                outbound,
                ..
            } => (client, attributes.is_some(), outbound),
            e => panic!("{e:?}"),
        };
        let told = || match next() {
            Event::Unattributed { client, .. } => client.why,
            e => panic!("{e:?}"),
        };
        // The display 240 is chosen: its number typed at the menu's field.
        let take = |client: &mut Tester| {
            client.record();
            let [a, b] = ferrite_devices::ds3270::encode_address(menu::INPUT);
            client.send(&[aid::ENTER, a, b, 0x11, a, b, 0xF2, 0xF4, 0xF0]);
        };
        // Usable Area alone, 40 by 100; then Highlighting.
        let plain = "0017 8181 0100 0064 0028 01000A02E50002006F090C 0FA0";
        let sized = bytes(&format!("88 {plain}"));
        let whole = bytes(&format!("88 {plain} 0000 8187 01 F1F1"));
        // No query replies: another structured field, and a cut one.
        let others = [bytes("88 0005 0E0000"), bytes("88 0009 8187")];
        for at_menu in [true, false] {
            let mut client = Tester::connect_as(addr, "MENU", "IBM-DYNAMIC");
            client.queried();
            // Nor in time.
            client.send(&others[0]);
            if !at_menu {
                take(&mut client);
                let (size, with, outbound) = connected();
                assert_eq!((size, with), (Client::Dynamic(None), false));
                let why = told();
                assert!(
                    matches!(&why, Why::Silent { received, .. } if received.len() == 1),
                    "{why:?}"
                );
                for r in [&others[0], &others[1], &sized, &sized, &whole, &whole] {
                    client.send(r);
                }
                client.send(&[aid::CLEAR]);
                let why = told();
                assert!(matches!(why, Why::Late { named: false, .. }), "{why:?}");
                let e = next();
                assert!(
                    matches!(&e, Event::Attributes { attributes, .. } if !attributes.color),
                    "{e:?}"
                );
                let why = told();
                assert!(matches!(why, Why::Late { named: true, .. }), "{why:?}");
                let e = next();
                assert!(matches!(e, Event::Inbound { .. }), "{e:?}");
                client.interrupt();
                assert!(matches!(next(), Event::Disconnected { .. }));
                drop(outbound);
            } else {
                client.record();
                client.send(&others[1]);
                client.send(&sized);
                client.send(&whole);
                client.send(&[aid::CLEAR]);
            }
            take(&mut client);
            let (size, with, _outbound) = connected();
            assert_eq!((size, with), (Client::Dynamic(Some((40, 100))), true));
            client.send(&[aid::CLEAR]);
            let e = next();
            assert!(matches!(e, Event::Inbound { .. }), "{at_menu}: {e:?}");
            drop(client);
            assert!(matches!(next(), Event::Disconnected { .. }));
        }
    }

    /// The first record a client gets is a write, never the query (s3270
    /// 4.1 with the host in its command takes no commands else): for a
    /// display, for the session menu, and for the notice that no display is
    /// free, which comes without a query.
    #[test]
    fn the_first_record_is_a_write() {
        use crate::client::{Client as Tester, QUERY_REPLY, bytes};
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let mut registry = Registry::default();
        registry.add(0x240, None, None);
        registry.menu = Some("MENU".into());
        let (events, received) = channel();
        serve(listener, Arc::new(Mutex::new(registry)), events);
        for kind in ["IBM-3278-2-E", "IBM-3279-4-E", "IBM-3279-4", "IBM-DYNAMIC"] {
            let mut display = Tester::connect_as(addr, "240", kind);
            assert_eq!(display.record(), EMPTY);
            assert_eq!(display.record(), QUERY);
            display.send(&bytes(QUERY_REPLY));
            let connected = received.recv_timeout(Duration::from_secs(10)).unwrap();
            assert!(
                matches!(connected, Event::Connected { device: 0x240, .. }),
                "{connected:?}"
            );

            let mut menu = Tester::connect_as(addr, "MENU", kind);
            assert_eq!(menu.record(), EMPTY);
            assert_eq!(menu.record(), QUERY);
            menu.send(&bytes(QUERY_REPLY));
            let screen = menu.record();
            assert_eq!(screen[..2], EMPTY);
            assert!(screen.len() > 100, "{screen:02X?}");

            let mut none = Tester::connect_as(addr, "240", kind);
            let screen = none.record();
            assert_eq!(screen[..5], [0xF5, 0xC3, 0x11, 0xC1, 0x50]);

            drop((display, connected));
            assert!(matches!(
                received.recv_timeout(Duration::from_secs(10)).unwrap(),
                Event::Disconnected { device: 0x240 }
            ));
        }
    }

    /// A client that sends its answer a byte at a time, without end, gets
    /// its display when the time for the query reply is over.
    #[test]
    fn a_dripping_client_gets_its_display_in_time() {
        use crate::client::Client as Tester;
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let mut registry = Registry::default();
        registry.add(0x240, None, None);
        registry.query_time = Some(Duration::from_millis(500));
        let (events, received) = channel();
        serve(listener, Arc::new(Mutex::new(registry)), events);
        for (kind, size) in [
            ("IBM-3278-4-E", Client::Model(4)),
            ("IBM-DYNAMIC", Client::Dynamic(None)),
        ] {
            let mut client = Tester::connect_as(addr, "240", kind);
            client.queried();
            // Bytes at a shorter distance than the time, for longer than
            // the test waits.
            let end = Instant::now() + Duration::from_secs(10);
            let connected = loop {
                client.send_bytes(&[0x00]).unwrap();
                match received.recv_timeout(Duration::from_millis(50)) {
                    Ok(e) => break e,
                    Err(_) => assert!(Instant::now() < end, "no display for {kind}"),
                }
            };
            assert!(
                matches!(&connected, Event::Connected { client, attributes: None, .. }
                    if *client == size),
                "{connected:?}"
            );
            let told = received.recv_timeout(Duration::from_secs(10)).unwrap();
            assert!(
                matches!(&told, Event::Unattributed { client, .. }
                    if matches!(client.why, Why::Silent { part: 1.., .. })),
                "{told:?}"
            );
            drop((client, connected));
            assert!(matches!(
                received.recv_timeout(Duration::from_secs(10)).unwrap(),
                Event::Disconnected { device: 0x240 }
            ));
        }
    }

    /// The displays a client got in a negotiation that it does not end are
    /// free again: the one before at its next request, the last when it
    /// goes.
    #[test]
    fn a_broken_negotiation_leaves_no_display_in_use() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let mut registry = Registry::default();
        registry.add(0x240, None, None);
        registry.add(0x241, None, None);
        let registry = Arc::new(Mutex::new(registry));
        let (events, received) = channel::<Event>();
        serve(listener, Arc::clone(&registry), events);
        let in_use = || -> Vec<u16> {
            let r = registry.lock().unwrap();
            let used = r.entries().iter().filter(|e| e.in_use());
            used.map(|e| e.device).collect()
        };
        let until = |devices: &[u16]| {
            let end = Instant::now() + Duration::from_secs(10);
            while in_use() != devices {
                assert!(Instant::now() < end, "{:X?} in use", in_use());
                thread::sleep(Duration::from_millis(10));
            }
        };
        let mut client = TcpStream::connect(addr).unwrap();
        client.write_all(&[IAC, WILL, option::TN3270E]).unwrap();
        for (name, device) in [("240", 0x240), ("241", 0x241)] {
            let mut request = vec![code::DEVICE_TYPE, code::REQUEST];
            request.extend_from_slice(b"IBM-3278-2-E");
            request.push(code::CONNECT);
            request.extend_from_slice(name.as_bytes());
            client.write_all(&sub(option::TN3270E, &request)).unwrap();
            until(&[device]);
        }
        drop(client);
        until(&[]);
        assert!(received.try_recv().is_err());
    }

    /// A client disconnects and the next gets the same device; the
    /// machine sees the end of the first session before the second.
    #[test]
    fn a_device_is_free_again_after_a_session() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let mut registry = Registry::default();
        registry.add(0x240, None, None);
        let (events, received) = channel();
        serve(listener, Arc::new(Mutex::new(registry)), events);
        let wait = Duration::from_secs(10);
        for _ in 0..3 {
            let client = crate::client::Client::connect(addr, "240");
            match received.recv_timeout(wait).unwrap() {
                Event::Connected { device, client, .. } => {
                    assert_eq!((device, client), (0x240, Client::Model(2)));
                }
                e => panic!("{e:?}"),
            }
            drop(client);
            match received.recv_timeout(wait).unwrap() {
                Event::Disconnected { device } => assert_eq!(device, 0x240),
                e => panic!("{e:?}"),
            }
        }
    }
}
