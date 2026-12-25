//! The TN3270 server: a listener thread, and per session a reader and a writer thread. Devices are assigned from
//! a [`Registry`] by device or group name; a client without a name gets the first free device that has no name of
//! its own (a device with one is reserved for the clients that ask for it); without a device the client sees a
//! notice screen and is disconnected. A client that gives the name of the session menu ([`Registry::menu`])
//! chooses its display there ([`crate::menu`]), and comes back to it by a Telnet IP. A client whose terminal type
//! is no 3270's gets a 3215 or a 1052 with the telnet backend ([`crate::linecon`], D163); one that gives no
//! terminal type is told so and closed. A client whose terminal type is `IBM-DYNAMIC` is asked its size, and it
//! and one whose type ends in `-E` their extended attributes, by a Read Partition Query before it gets a display
//! (D167, D253).

use std::io::{self, Read, Write};
use std::net::{Shutdown, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use ferrite_devices::ds3270::{Attributes, aid, reply_attributes, reply_size};

use crate::linecon::{self, LineConsole};
use crate::menu::{self, Choice};
use crate::tn3270::{Connection, Inbound, Request, frame};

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
        outbound: Sender<Vec<u8>>,
    },
    /// An inbound record from the client of the device.
    Inbound {
        /// The device number.
        device: u16,
        /// The record: AID, cursor address, data.
        record: Vec<u8>,
    },
    /// The client of the device disconnected.
    Disconnected {
        /// The device number.
        device: u16,
    },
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

/// The time a dynamic client has for its query reply (D167, N78).
pub const QUERY_TIME: Duration = Duration::from_secs(5);

/// The time another client with the extended data stream (`-E`) has for
/// it (D253, N127): its size is known, only its extended attributes are
/// lost without a reply.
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
}

impl Timed {
    /// Reads end `time` from now, all together.
    fn limit(&mut self, time: Duration) {
        self.until = Some(Instant::now() + time);
    }

    /// Reads wait for the client again.
    fn unlimited(&mut self) -> io::Result<()> {
        self.until = None;
        self.stream.set_read_timeout(None)
    }
}

impl Read for Timed {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if let Some(until) = self.until {
            let left = until.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Err(io::ErrorKind::TimedOut.into());
            }
            self.stream.set_read_timeout(Some(left))?;
        }
        self.stream.read(buf)
    }
}

impl Write for Timed {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.stream.write(buf)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.stream.flush()
    }
}

/// Asks a client what it is: a Read Partition Query, after an Erase/Write
/// without data, and its query reply within `time`. Other records before the
/// reply are dropped; the reply is the server's, no display sees it.
fn query(
    conn: &mut Connection<Timed>,
    extended: bool,
    time: Duration,
) -> io::Result<Option<Vec<u8>>> {
    let records = [frame(extended, &EMPTY), frame(extended, &QUERY)].concat();
    conn.stream().write_all(&records)?;
    conn.stream().limit(time);
    let reply = loop {
        match conn.read_record() {
            Ok(Some(r)) if r.first() == Some(&aid::STRUCTURED_FIELD) => break Some(r),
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
    Ok(reply)
}

/// The client's next record or interrupt. A query reply is no operator's:
/// it comes too late for the server's query, and the control unit answers a
/// program's query itself, so it is dropped (D253).
fn inbound(conn: &mut Connection<Timed>) -> io::Result<Option<Inbound>> {
    loop {
        match conn.read_inbound()? {
            Some(Inbound::Record(r)) if r.first() == Some(&aid::STRUCTURED_FIELD) => {}
            other => return Ok(other),
        }
    }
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
}

impl Registry {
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

/// Starts the server on `listener`; its events go to `events`, as they
/// are or in the machine's own type of input.
pub fn serve<T: From<Event> + Send + 'static>(
    listener: TcpListener,
    registry: Arc<Mutex<Registry>>,
    events: Sender<T>,
) -> JoinHandle<()> {
    thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let registry = Arc::clone(&registry);
            let events = events.clone();
            thread::spawn(move || {
                let _ = session(stream, &registry, &events);
            });
        }
    })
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

fn session<T: From<Event>>(
    stream: TcpStream,
    registry: &Mutex<Registry>,
    events: &Sender<T>,
) -> io::Result<()> {
    // A read's time limit is set on the handle that reads: on Windows a
    // duplicate does not see one set on the other.
    let mut conn = Connection::new(Timed {
        stream: stream.try_clone()?,
        until: None,
    });
    conn.stream().limit(NEGOTIATION_TIME);
    let peer = stream.peer_addr().ok().map(|a| a.to_string());
    let mut seated = None;
    let negotiated = conn.negotiate(|r| {
        let mut registry = registry.lock().unwrap();
        // A client that asks once more in one negotiation (TN3270E) gives
        // back what it got.
        if let Some(device) = seated.take() {
            registry.release(device);
        }
        match (&registry.menu, &r.name) {
            (Some(m), Some(n)) if m == n => Some((MENU_DEVICE, m.clone())),
            _ => {
                // The client is seated with the assignment, under the one
                // lock (D242): no one sees the display in use without its
                // client.
                let assigned = registry.assign(r.name.as_deref());
                if let Some((device, _)) = &assigned {
                    registry.seat(*device, peer.clone());
                    seated = Some(*device);
                }
                assigned
            }
        }
    });
    let negotiated = match negotiated {
        Ok(n) => n,
        // No terminal type (refused, or none within the time): neither a
        // 3270 nor a line-mode client (D163).
        Err(e) => {
            // A client may go after it got its display (TN3270E).
            if let Some(device) = seated {
                registry.lock().unwrap().release(device);
            }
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
        let (_, parser, pending) = conn.into_parts();
        let Some(console) = console else {
            let mut s = stream;
            let what = match &negotiated.request.name {
                Some(n) => format!("no free console printer-keyboard named {n}"),
                None => "no free console printer-keyboard".to_string(),
            };
            let _ = s.write_all(format!("FERRITE: {what}\r\n").as_bytes());
            thread::sleep(Duration::from_secs(1));
            return s.shutdown(Shutdown::Both);
        };
        linecon::session(console, stream, parser, pending, peer);
        return Ok(());
    }
    let extended = negotiated.extended;
    let (mut assigned, at_menu) = match negotiated.device {
        Some((MENU_DEVICE, _)) => (None, true),
        Some(d) => (Some(d), false),
        None => {
            let mut s = stream;
            s.write_all(&frame(extended, &notice(&negotiated.request)))?;
            thread::sleep(Duration::from_secs(3));
            return s.shutdown(Shutdown::Both);
        }
    };
    let request = &negotiated.request;
    let reply = if request.extended() {
        let time = registry.lock().unwrap().query_time;
        let time = time.unwrap_or(if request.dynamic() {
            QUERY_TIME
        } else {
            ATTRIBUTES_TIME
        });
        match query(&mut conn, extended, time) {
            Ok(reply) => reply,
            Err(e) => {
                // The device assigned in the negotiation is free again.
                if let Some((device, _)) = assigned {
                    registry.lock().unwrap().release(device);
                }
                return Err(e);
            }
        }
    } else {
        None
    };
    let client = if request.dynamic() {
        Client::Dynamic(reply.as_deref().and_then(reply_size))
    } else {
        Client::Model(request.model())
    };
    let attributes = reply.as_deref().and_then(reply_attributes);
    loop {
        let (device, name) = match assigned.take() {
            Some(d) => d,
            None => match choose(&mut conn, &stream, extended, registry, peer.as_deref())? {
                Some(d) => d,
                None => break,
            },
        };
        let (outbound, records) = channel();
        let detached = Arc::new(AtomicBool::new(false));
        let writer = writer(
            stream.try_clone()?,
            extended,
            records,
            Arc::clone(&detached),
        );
        let group = registry.lock().unwrap().group(device);
        let _ = events.send(
            Event::Connected {
                device,
                name,
                group,
                client,
                attributes: attributes.clone(),
                outbound,
            }
            .into(),
        );
        let mut back = false;
        loop {
            match inbound(&mut conn) {
                Ok(Some(Inbound::Record(record))) => {
                    if events
                        .send(Event::Inbound { device, record }.into())
                        .is_err()
                    {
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
        // The machine learns of the end before the device can be assigned
        // again, so that the next session's Connected comes after it: the
        // end is sent and the device released under the registry's lock,
        // which the next session's assignment waits for. Released after
        // the lock is let go, a client that connects in between would
        // find the device in use.
        detached.store(back, Ordering::SeqCst);
        {
            let mut registry = registry.lock().unwrap();
            let _ = events.send(Event::Disconnected { device }.into());
            registry.release(device);
        }
        if !back {
            let _ = stream.shutdown(Shutdown::Both);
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
fn choose(
    conn: &mut Connection<Timed>,
    stream: &TcpStream,
    extended: bool,
    registry: &Mutex<Registry>,
    peer: Option<&str>,
) -> io::Result<Option<(u16, String)>> {
    let mut message = String::new();
    let mut out = stream.try_clone()?;
    loop {
        let screen = {
            let r = registry.lock().unwrap();
            menu::screen(&r.title, r.entries(), &message)
        };
        out.write_all(&frame(extended, &screen))?;
        let record = match inbound(conn)? {
            None => return Ok(None),
            Some(Inbound::Interrupt) => continue,
            Some(Inbound::Record(r)) => r,
        };
        message.clear();
        match menu::choice(&record) {
            Choice::End => return Ok(None),
            Choice::Again => {}
            Choice::Display(text) => {
                let mut r = registry.lock().unwrap();
                let by_number = u16::from_str_radix(&text, 16)
                    .ok()
                    .and_then(|n| r.assign_device(n));
                if let Some(d) = by_number.or_else(|| r.assign(Some(&text))) {
                    r.seat(d.0, peer.map(str::to_owned));
                    return Ok(Some(d));
                }
                message = format!("No free display named {text}");
            }
        }
    }
}

/// Sends the outbound records until the machine drops the sender or the
/// connection fails; then the connection is closed, unless the session
/// went back to the menu (`detached`).
fn writer(
    mut stream: TcpStream,
    extended: bool,
    records: Receiver<Vec<u8>>,
    detached: Arc<AtomicBool>,
) -> JoinHandle<()> {
    thread::spawn(move || {
        for record in records {
            if stream.write_all(&frame(extended, &record)).is_err() {
                break;
            }
        }
        if !detached.load(Ordering::SeqCst) {
            let _ = stream.shutdown(Shutdown::Both);
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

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
        outbound.send(vec![0xF5, 0xC3]).unwrap();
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
        client.send(&[0x6D]);
        match received.recv_timeout(wait).unwrap() {
            Event::Inbound {
                device: 0x240,
                record,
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
        drop((client, outbound));
        assert!(matches!(
            received.recv_timeout(wait).unwrap(),
            Event::Disconnected { device: 0x240 }
        ));
        // Gone while asked: no session, the device free again. While it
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
        assert!(received.try_recv().is_err());
        let _client = crate::client::Client::connect(addr, "240");
        match received.recv_timeout(wait).unwrap() {
            Event::Connected { device, client, .. } => {
                assert_eq!((device, client), (0x240, Client::Model(2)));
            }
            e => panic!("{e:?}"),
        }
    }

    /// A client with the extended data stream is asked for its query reply
    /// too, whose attributes go with Connected, its size by its type
    /// (D253); without a reply in time it is a client without, and the
    /// late reply reaches no display. A client without it is not asked.
    #[test]
    fn an_extended_client_is_asked_its_attributes() {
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
        for (answers, late) in [(true, false), (false, true)] {
            let mut client = Tester::connect_as(addr, "240", "IBM-3278-4-E");
            client.queried();
            if answers {
                client.send(&reply);
            }
            let (kind, attributes, outbound) = connected();
            assert_eq!(kind, Client::Model(4));
            assert_eq!(attributes.is_some(), answers);
            if let Some(a) = attributes {
                assert!(a.color && a.graphic_escape);
                assert_eq!(a.colors[..3], [0x00, 0xF1, 0xF2]);
                assert_eq!(a.highlights, [0x00, 0xF1, 0xF2, 0xF4, 0xF8]);
            }
            if late {
                client.send(&reply);
            }
            client.send(&[aid::CLEAR]);
            match received.recv_timeout(wait).unwrap() {
                Event::Inbound { record, .. } => assert_eq!(record, [aid::CLEAR]),
                e => panic!("{e:?}"),
            }
            drop((client, outbound));
            gone();
        }
        let mut client = Tester::connect_as(addr, "240", "IBM-3278-2");
        let (_, attributes, outbound) = connected();
        assert_eq!(attributes, None);
        outbound.send(vec![0xF5, 0xC3]).unwrap();
        assert_eq!(client.record(), [0xF5, 0xC3]);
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
        for kind in ["IBM-3278-2-E", "IBM-3279-4-E", "IBM-DYNAMIC"] {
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
        use crate::telnet::{IAC, WILL, option, sub};
        use crate::tn3270::code;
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
