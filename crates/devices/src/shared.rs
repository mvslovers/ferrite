//! Shared DASD between CPCs (D135): the protocol by which a CPC serves its
//! drives to other CPCs ([`Served`]), and the drive of a client CPC that
//! reaches a served one ([`Remote`]).
//!
//! The CPC that has an image serves it, as Hercules' shared device server
//! does (its `SHRDPORT`); the drive, its cache, its writer and who holds it
//! stay in that one process. The protocol works on single commands with
//! their data, at the level of the [`Device`] interface, so that the server
//! can move into a device server of its own later. It is Ferrite's own:
//! Hercules documents no wire format, and its source is not read (D135 Q2).
//!
//! The client's channel does its own storage side. It sends each command
//! with the bytes the command could fetch (looked at, not moved), its
//! count and its chaining; the server executes the command at once under
//! the control unit's lock, with no network I/O while it holds it, and
//! answers with the status, what the device fetched and the bytes it
//! stored; the client then moves exactly those. The first command of a
//! program is one round trip on the CPU's thread, as START I/O waits for
//! the device's answer to it (GA22-7000-10 p. 13-7); every later command
//! and the program's ending go through the channel's waiting path
//! ([`Device::waiting`], [`Device::commit_later`]), so that the CPU goes on
//! meanwhile. A round trip has a bound ([`ANSWER`], and [`RESERVED_ANSWER`]
//! while the client holds the drive reserved): beyond it, or with the
//! connection lost, the client's device is not operational (model choice,
//! N42).
//!
//! The wire: each message is a frame of a four-byte length, a kind byte
//! and its fields, numbers big-endian.

use std::collections::{BTreeMap, VecDeque};
use std::io::{self, Read, Write};
use std::net::{Shutdown, TcpStream, ToSocketAddrs};
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU16, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::time::{Duration, Instant};

use ferrite_ccw::{ControlUnit, DataTransfer, Device, Interface, LOCAL, PATHS, unit};

/// The protocol's version: 2 since the FBA drive's welcome (D213 Q6), 3
/// since a command may get no status, a program whose interruption
/// another interface's Unconditional Reserve lost (D215 Q1, Q5), 4 since
/// a storage director's contingent connection answers busy and status
/// modifier and owes control-unit end (D217 Q1): TEST I/O's answer and
/// the status owed are unit status. The client's version must be the
/// server's.
pub const VERSION: u16 = 4;

/// How long the client waits for an answer it needs at once (the first
/// command of a program, TEST I/O): beyond it the device is not
/// operational (model choice, N42).
pub const ANSWER: Duration = Duration::from_secs(1);

/// [`ANSWER`] while this CPC holds the drive reserved. Giving the
/// connection up gives up the reservation, and the program is not told, so
/// that two CPCs could write; a short silence costs time instead (model
/// choice, N42). Lost packets are sent again after some 0.2, 0.6, 1.4 and
/// 3 s, and a guest misses an interruption of a disk after 15 s. The CPU
/// and the channels of its set stand meanwhile, once for a connection.
pub const RESERVED_ANSWER: Duration = Duration::from_secs(5);

/// Signals the I/O system of a CPC that a device changed.
pub type Signal = Arc<dyn Fn() + Send + Sync>;

/// A request of the client CPC.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Request {
    /// The device number asked for, on the server, and the version.
    Hello {
        /// The protocol's version of the client.
        version: u16,
        /// The device number on the server.
        device: u16,
    },
    /// A command with what the channel tells the device.
    Execute {
        /// The command code.
        command: u8,
        /// The program chains a command to this one.
        chained: bool,
        /// The data chain comes back to a CCW it passed.
        loops: bool,
        /// The bytes the command can transfer.
        count: u32,
        /// The bytes it could fetch, looked at.
        data: Vec<u8>,
    },
    /// TEST I/O, HALT I/O or HALT DEVICE: whether another interface
    /// holds the device.
    Test,
    /// The program's end: commit what it did; `later` if the client's
    /// channel waits for the outcome without its CPU.
    End {
        /// The ending is owed meanwhile.
        later: bool,
    },
    /// A system reset of the client's interface.
    Reset,
}

/// What a command moved: a fetch of some bytes, a fetch of up to some
/// bytes ([`DataTransfer::fetch_up_to`]), or bytes stored.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Moved {
    /// [`DataTransfer::fetch`] of so many bytes.
    Fetch(u32),
    /// [`DataTransfer::fetch_up_to`] of so many bytes.
    FetchUpTo(u32),
    /// [`DataTransfer::store`] of these bytes.
    Store(Vec<u8>),
}

/// An answer of the server, or a device end it owes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Reply {
    /// The CKD drive is served: its image's type byte, cylinders and
    /// heads.
    Welcome {
        /// The type byte of the Hercules image (X'30' a 3330, ...).
        image_type: u8,
        /// The image's cylinders.
        cylinders: u32,
        /// The tracks of a cylinder.
        heads: u32,
    },
    /// The FBA drive is served: its device type and its image's blocks
    /// (D213 Q6).
    FbaWelcome {
        /// The device type (X'3370').
        device_type: u16,
        /// The blocks of the image.
        blocks: u32,
    },
    /// The device is not served, and why.
    Refused(String),
    /// A command's outcome.
    Executed {
        /// The unit status.
        status: u8,
        /// What the device moved, in order.
        moved: Vec<Moved>,
        /// The status the device presents later, and its delay.
        deferred: Option<(u64, u8)>,
        /// The time the command took.
        elapsed: u64,
    },
    /// Whether the device is busy to the client: the unit status TEST
    /// I/O stores, zero when it is not.
    Tested {
        /// Busy alone when another interface holds the device, a device
        /// end then owed; busy and status modifier when its storage
        /// director is busy to the client (D217), a control-unit end owed.
        status: u8,
    },
    /// The program's commit: a unit status to add to its ending.
    Ended {
        /// Unit check if the commit failed.
        status: Option<u8>,
    },
    /// The status owed to the client that is due: device end, the device
    /// free (D135), control-unit end, its storage director free (D217),
    /// or both.
    Owed {
        /// The unit status.
        status: u8,
    },
}

/// Writes `request` or a reply as a frame.
fn frame(kind: u8, fields: &[u8]) -> Vec<u8> {
    let mut f = Vec::with_capacity(5 + fields.len());
    f.extend_from_slice(&(fields.len() as u32 + 1).to_be_bytes());
    f.push(kind);
    f.extend_from_slice(fields);
    f
}

fn bytes(out: &mut Vec<u8>, b: &[u8]) {
    out.extend_from_slice(&(b.len() as u32).to_be_bytes());
    out.extend_from_slice(b);
}

impl Request {
    /// The request as a frame.
    pub fn encode(&self) -> Vec<u8> {
        let mut f = Vec::new();
        let kind = match self {
            Self::Hello { version, device } => {
                f.extend_from_slice(&version.to_be_bytes());
                f.extend_from_slice(&device.to_be_bytes());
                1
            }
            Self::Execute {
                command,
                chained,
                loops,
                count,
                data,
            } => {
                f.push(*command);
                f.push(u8::from(*chained) | u8::from(*loops) << 1);
                f.extend_from_slice(&count.to_be_bytes());
                bytes(&mut f, data);
                2
            }
            Self::Test => 3,
            Self::End { later } => {
                f.push(u8::from(*later));
                4
            }
            Self::Reset => 5,
        };
        frame(kind, &f)
    }

    /// The request of a frame's kind and fields.
    fn decode(kind: u8, f: &mut Fields) -> io::Result<Self> {
        Ok(match kind {
            1 => Self::Hello {
                version: f.u16()?,
                device: f.u16()?,
            },
            2 => {
                let command = f.u8()?;
                let flags = f.u8()?;
                Self::Execute {
                    command,
                    chained: flags & 1 != 0,
                    loops: flags & 2 != 0,
                    count: f.u32()?,
                    data: f.bytes()?,
                }
            }
            3 => Self::Test,
            4 => Self::End {
                later: f.u8()? != 0,
            },
            5 => Self::Reset,
            k => return Err(invalid(&format!("request kind {k}"))),
        })
    }

    /// Reads a request.
    pub fn read(r: &mut impl Read) -> io::Result<Self> {
        let (kind, mut f) = read_frame(r)?;
        Self::decode(kind, &mut f)
    }
}

impl Reply {
    /// The reply as a frame.
    pub fn encode(&self) -> Vec<u8> {
        let mut f = Vec::new();
        let kind = match self {
            Self::Welcome {
                image_type,
                cylinders,
                heads,
            } => {
                f.push(*image_type);
                f.extend_from_slice(&cylinders.to_be_bytes());
                f.extend_from_slice(&heads.to_be_bytes());
                0x81
            }
            Self::FbaWelcome {
                device_type,
                blocks,
            } => {
                f.extend_from_slice(&device_type.to_be_bytes());
                f.extend_from_slice(&blocks.to_be_bytes());
                0x87
            }
            Self::Refused(why) => {
                bytes(&mut f, why.as_bytes());
                0x82
            }
            Self::Executed {
                status,
                moved,
                deferred,
                elapsed,
            } => {
                f.push(*status);
                f.extend_from_slice(&(moved.len() as u32).to_be_bytes());
                for m in moved {
                    match m {
                        Moved::Fetch(n) => {
                            f.push(0);
                            f.extend_from_slice(&n.to_be_bytes());
                        }
                        Moved::FetchUpTo(n) => {
                            f.push(1);
                            f.extend_from_slice(&n.to_be_bytes());
                        }
                        Moved::Store(b) => {
                            f.push(2);
                            bytes(&mut f, b);
                        }
                    }
                }
                match deferred {
                    Some((delay, unit)) => {
                        f.push(1);
                        f.extend_from_slice(&delay.to_be_bytes());
                        f.push(*unit);
                    }
                    None => f.push(0),
                }
                f.extend_from_slice(&elapsed.to_be_bytes());
                0x83
            }
            Self::Tested { status } => {
                f.push(*status);
                0x84
            }
            Self::Ended { status } => {
                f.push(u8::from(status.is_some()));
                f.push(status.unwrap_or(0));
                0x85
            }
            Self::Owed { status } => {
                f.push(*status);
                0x86
            }
        };
        frame(kind, &f)
    }

    fn decode(kind: u8, f: &mut Fields) -> io::Result<Self> {
        Ok(match kind {
            0x81 => Self::Welcome {
                image_type: f.u8()?,
                cylinders: f.u32()?,
                heads: f.u32()?,
            },
            0x87 => Self::FbaWelcome {
                device_type: f.u16()?,
                blocks: f.u32()?,
            },
            0x82 => Self::Refused(String::from_utf8_lossy(&f.bytes()?).into_owned()),
            0x83 => {
                let status = f.u8()?;
                let n = f.u32()?;
                let mut moved = Vec::new();
                for _ in 0..n {
                    moved.push(match f.u8()? {
                        0 => Moved::Fetch(f.u32()?),
                        1 => Moved::FetchUpTo(f.u32()?),
                        2 => Moved::Store(f.bytes()?),
                        k => return Err(invalid(&format!("transfer kind {k}"))),
                    });
                }
                let deferred = match f.u8()? {
                    0 => None,
                    _ => Some((f.u64()?, f.u8()?)),
                };
                Self::Executed {
                    status,
                    moved,
                    deferred,
                    elapsed: f.u64()?,
                }
            }
            0x84 => Self::Tested { status: f.u8()? },
            0x85 => {
                let some = f.u8()? != 0;
                let status = f.u8()?;
                Self::Ended {
                    status: some.then_some(status),
                }
            }
            0x86 => Self::Owed { status: f.u8()? },
            k => return Err(invalid(&format!("reply kind {k}"))),
        })
    }

    /// Reads a reply.
    pub fn read(r: &mut impl Read) -> io::Result<Self> {
        let (kind, mut f) = read_frame(r)?;
        Self::decode(kind, &mut f)
    }
}

fn invalid(what: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, format!("shared DASD: {what}"))
}

/// The largest frame taken: a track's data and some.
const LARGEST: u32 = 1 << 20;

fn read_frame(r: &mut impl Read) -> io::Result<(u8, Fields)> {
    read_frame_of(r, LARGEST)
}

/// A frame of `largest` bytes at most.
fn read_frame_of(r: &mut impl Read, largest: u32) -> io::Result<(u8, Fields)> {
    let mut len = [0u8; 4];
    r.read_exact(&mut len)?;
    let len = u32::from_be_bytes(len);
    if len == 0 || len > largest {
        return Err(invalid(&format!("frame of {len} bytes")));
    }
    let mut body = vec![0u8; len as usize];
    r.read_exact(&mut body)?;
    let kind = body[0];
    Ok((kind, Fields { body, at: 1 }))
}

/// The fields of a frame, read in order.
struct Fields {
    body: Vec<u8>,
    at: usize,
}

impl Fields {
    fn take(&mut self, n: usize) -> io::Result<&[u8]> {
        let end = self
            .at
            .checked_add(n)
            .filter(|&e| e <= self.body.len())
            .ok_or_else(|| invalid("frame too short"))?;
        let b = &self.body[self.at..end];
        self.at = end;
        Ok(b)
    }

    fn u8(&mut self) -> io::Result<u8> {
        Ok(self.take(1)?[0])
    }

    fn u16(&mut self) -> io::Result<u16> {
        Ok(u16::from_be_bytes(self.take(2)?.try_into().unwrap()))
    }

    fn u32(&mut self) -> io::Result<u32> {
        Ok(u32::from_be_bytes(self.take(4)?.try_into().unwrap()))
    }

    fn u64(&mut self) -> io::Result<u64> {
        Ok(u64::from_be_bytes(self.take(8)?.try_into().unwrap()))
    }

    fn bytes(&mut self) -> io::Result<Vec<u8>> {
        let n = self.u32()? as usize;
        Ok(self.take(n)?.to_vec())
    }
}

// ----------------------------------------------------------------------
// The server's side
// ----------------------------------------------------------------------

/// The channel's side of a command executed for a client: the bytes the
/// client looked at for it, its count and its chaining; what the device
/// moves is noted for the client.
struct Transfer<'a> {
    data: &'a [u8],
    at: usize,
    count: usize,
    chained: bool,
    loops: bool,
    moved: Vec<Moved>,
}

impl Transfer<'_> {
    fn take(&mut self, buf: &mut [u8]) -> usize {
        let n = buf.len().min(self.data.len() - self.at).min(self.count);
        buf[..n].copy_from_slice(&self.data[self.at..self.at + n]);
        self.at += n;
        self.count -= n;
        n
    }
}

impl DataTransfer for Transfer<'_> {
    fn fetch(&mut self, buf: &mut [u8]) -> usize {
        let n = self.take(buf);
        self.moved.push(Moved::Fetch(n as u32));
        n
    }

    fn fetch_up_to(&mut self, buf: &mut [u8]) -> usize {
        let n = self.take(buf);
        self.moved.push(Moved::FetchUpTo(n as u32));
        n
    }

    fn store(&mut self, data: &[u8]) -> usize {
        let n = data.len().min(self.count);
        self.count -= n;
        self.moved.push(Moved::Store(data[..n].to_vec()));
        n
    }

    fn command_chained(&self) -> bool {
        self.chained
    }

    fn count(&self) -> Option<usize> {
        Some(self.count)
    }

    fn chain_loops(&self) -> bool {
        self.loops
    }

    fn peek(&self, buf: &mut [u8]) -> usize {
        let n = buf.len().min(self.data.len() - self.at).min(self.count);
        buf[..n].copy_from_slice(&self.data[self.at..self.at + n]);
        n
    }
}

/// A drive of this CPC served to others: its control unit and unit
/// address, what a client is told of it, and the clients connected, by
/// interface.
pub struct Served {
    unit: Arc<ControlUnit>,
    address: u8,
    welcome: Reply,
    clients: Arc<Mutex<BTreeMap<Interface, Sender<()>>>>,
    next: AtomicU16,
}

/// The clients that a drive has at most (D281). A CPC has one connection for
/// each drive it uses.
pub const CLIENTS: usize = 16;

/// A client's interface to the drive, and what wakes the thread that tells it
/// of device ends.
type Joined = (Interface, Receiver<()>);

/// How often the server looks whether the writer has made a client's
/// commit.
const COMMIT_POLL: Duration = Duration::from_micros(200);

impl Served {
    /// The drive at `address` of `unit`, of whose image a client is told
    /// `image`; `local` signals this CPC's I/O system, for a device end
    /// due to its own channel. The drive
    /// learns whom to tell of device ends due, and its control unit is
    /// marked shared, so that TEST I/O and HALT I/O ask it whether another
    /// interface holds it.
    pub fn new(unit: Arc<ControlUnit>, address: u8, image: Image, local: Signal) -> Self {
        let clients: Arc<Mutex<BTreeMap<Interface, Sender<()>>>> = Arc::default();
        let tell = Arc::clone(&clients);
        unit.share();
        if let Some(paths) = unit.device(address).paths() {
            paths.on_due(Arc::new(move |interface| {
                // Its own channel paths, the first and the further ones
                // (D211), are this CPC's.
                if interface == LOCAL || interface >= PATHS {
                    local();
                } else if let Some(tx) = tell
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .get(&interface)
                {
                    let _ = tx.send(());
                }
            }));
        }
        Self {
            unit,
            address,
            welcome: image.welcome(),
            clients,
            next: AtomicU16::new(0),
        }
    }

    /// Serves a client that asked for this drive: replies `Welcome`, then
    /// takes its requests until the connection ends, which is a system
    /// reset of its interface. A second thread sends the device ends due.
    /// Whether the client held a reservation that its end released.
    fn serve<S>(
        &self,
        (interface, rx): Joined,
        reader: S,
        writer: impl Write + Send + 'static,
    ) -> bool
    where
        S: Read,
    {
        let writer = Arc::new(Mutex::new(writer));
        if send(&writer, &self.welcome).is_err() {
            return self.gone(interface);
        }
        // The device ends due to this client.
        let notifier = {
            let (unit, address, writer) =
                (Arc::clone(&self.unit), self.address, Arc::clone(&writer));
            std::thread::Builder::new().spawn(move || {
                while rx.recv().is_ok() {
                    let status = unit
                        .device(address)
                        .paths()
                        .map_or(0, |p| p.owed_from(interface));
                    if status != 0 && send(&writer, &Reply::Owed { status }).is_err() {
                        break;
                    }
                }
            })
        };
        // Without a thread the client goes, and its place is free again.
        let Ok(notifier) = notifier else {
            return self.gone(interface);
        };
        let mut reader = reader;
        while let Ok(request) = Request::read(&mut reader) {
            if let Some(reply) = self.answer(interface, request)
                && send(&writer, &reply).is_err()
            {
                break;
            }
        }
        let released = self.gone(interface);
        let _ = notifier.join();
        released
    }

    /// A new client's interface; none if the drive has [`CLIENTS`].
    fn join(&self) -> Option<Joined> {
        let mut clients = self.clients.lock().unwrap_or_else(PoisonError::into_inner);
        if clients.len() >= CLIENTS {
            return None;
        }
        // The clients are 1 to PATHS - 1, from 1 again after the last: the
        // interfaces from PATHS up are this CPC's further channel paths
        // (D211).
        let interface = loop {
            let next = 1 + self.next.fetch_add(1, Ordering::Relaxed) % (PATHS - 1);
            if !clients.contains_key(&next) {
                break next;
            }
        };
        let (tx, rx) = channel();
        clients.insert(interface, tx);
        Some((interface, rx))
    }

    /// A client's connection ended: the system reset of its interface
    /// (model choice, N42). Whether a reservation of it ended so.
    fn gone(&self, interface: Interface) -> bool {
        self.clients
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(&interface);
        self.unit
            .device(self.address)
            .paths()
            .is_some_and(|paths| paths.reset_from(interface))
    }

    /// The answer to a request, if it has one. The control unit is held
    /// only while the drive works; never while the network is waited on.
    fn answer(&self, interface: Interface, request: Request) -> Option<Reply> {
        match request {
            Request::Execute {
                command,
                chained,
                loops,
                count,
                data,
            } => {
                let mut held = self.unit.device(self.address);
                let mut t = Transfer {
                    data: &data,
                    at: 0,
                    count: count as usize,
                    chained,
                    loops,
                    moved: Vec::new(),
                };
                let status = match held.paths() {
                    Some(p) => p.execute_from(interface, command, &mut t),
                    None => unit::UNIT_CHECK,
                };
                let deferred = if status & unit::CHANNEL_END != 0 && status & unit::DEVICE_END == 0
                {
                    held.deferred()
                } else {
                    None
                };
                let elapsed = held.elapsed();
                Some(Reply::Executed {
                    status,
                    moved: t.moved,
                    deferred,
                    elapsed,
                })
            }
            Request::Test => {
                let status = self
                    .unit
                    .device(self.address)
                    .paths()
                    .map_or(0, |p| p.busy_from(interface));
                Some(Reply::Tested { status })
            }
            Request::End { later } => {
                let mut held = self.unit.device(self.address);
                let Some(p) = held.paths() else {
                    return Some(Reply::Ended { status: None });
                };
                if later && p.commit_later_from(interface) {
                    p.chain_end_from(interface);
                    drop(held);
                    // The writer makes the commit; the control unit is not
                    // held meanwhile.
                    loop {
                        std::thread::sleep(COMMIT_POLL);
                        if let Some(status) = self.unit.device(self.address).committed() {
                            return Some(Reply::Ended { status });
                        }
                    }
                }
                let status = p.commit_from(interface);
                p.chain_end_from(interface);
                Some(Reply::Ended { status })
            }
            Request::Reset => {
                if let Some(p) = self.unit.device(self.address).paths() {
                    p.reset_from(interface);
                }
                None
            }
            Request::Hello { .. } => Some(Reply::Refused("hello twice".into())),
        }
    }
}

fn send(writer: &Mutex<impl Write>, reply: &Reply) -> io::Result<()> {
    let mut w = writer.lock().unwrap_or_else(PoisonError::into_inner);
    w.write_all(&reply.encode())?;
    w.flush()
}

/// The drives this CPC serves, by device number.
pub type Drives = BTreeMap<u16, Served>;

/// Told of a client of a served drive: the device number, a text, and
/// whether it is a warning.
pub type Tell = Arc<dyn Fn(u16, String, bool) + Send + Sync>;

/// The bytes of a `Hello` frame at most.
const HELLO: u32 = 64;

/// A client's first request, which has to be a `Hello`.
///
/// # Errors
///
/// The host's, or it is no request, or too long for a `Hello`.
pub fn first(r: &mut impl Read) -> io::Result<Request> {
    let (kind, mut f) = read_frame_of(r, HELLO)?;
    Request::decode(kind, &mut f)
}

/// Takes a client's first request, `Hello`, and serves the drive it asks
/// for, or refuses it; `tell` learns when a client begins and ends.
pub fn accept<S: Read>(
    drives: &Drives,
    first: Request,
    reader: S,
    mut writer: impl Write + Send + 'static,
    tell: &Tell,
) {
    let refuse = |w: &mut dyn Write, why: String| {
        let _ = w.write_all(&Reply::Refused(why).encode());
        let _ = w.flush();
    };
    match first {
        Request::Hello { version, device } if version == VERSION => match drives.get(&device) {
            Some(drive) => {
                let Some(joined) = drive.join() else {
                    return refuse(
                        &mut writer,
                        format!("device {device:03X} has {CLIENTS} clients, the most it can have"),
                    );
                };
                tell(device, "served to another CPC".into(), false);
                let ended = if drive.serve(joined, reader, writer) {
                    "another CPC's connection ended; its reservation released"
                } else {
                    "another CPC's connection ended"
                };
                tell(device, ended.into(), false);
            }
            None => refuse(&mut writer, format!("device {device:03X} is not served")),
        },
        Request::Hello { version, .. } => refuse(
            &mut writer,
            format!("protocol version {version}, served is {VERSION}"),
        ),
        _ => {}
    }
}

// ----------------------------------------------------------------------
// The client's side
// ----------------------------------------------------------------------

/// Connects a client to its server at `server` ("host:port"): each of
/// its addresses tried for at most [`ANSWER`], so that connecting again
/// at an I/O instruction (N42) does not hold the CPU for the system's
/// own bound of minutes when the server's host does not answer at all.
///
/// # Errors
///
/// Why no address could be connected; the name's lookup is the system's
/// and has no bound of its own.
pub fn connect(server: &str) -> io::Result<TcpStream> {
    let mut why = io::Error::new(io::ErrorKind::InvalidInput, "no address");
    for address in server.to_socket_addrs()? {
        match TcpStream::connect_timeout(&address, ANSWER) {
            Ok(stream) => return Ok(stream),
            Err(e) => why = e,
        }
    }
    Err(why)
}

/// The client's side of its connection for the requests: a request the
/// server does not take within [`ANSWER`] ends the connection both ways,
/// as a lost one (N42). Without the bound, a server that stops reading
/// would hold the thread of the I/O instruction in its write once the
/// connection's buffers are full, and with it the CPU; the shutdown ends
/// the client's reader and tells the server the connection's end, which
/// releases its interface, where a request half written would leave the
/// server waiting for the rest.
pub struct Requests(TcpStream);

impl Requests {
    /// The writing side of `stream`, its writes bounded by [`ANSWER`].
    ///
    /// # Errors
    ///
    /// The bound could not be set.
    pub fn new(stream: TcpStream) -> io::Result<Self> {
        stream.set_write_timeout(Some(ANSWER))?;
        Ok(Self(stream))
    }

    fn ended<T>(&self, result: io::Result<T>) -> io::Result<T> {
        if result.is_err() {
            self.end();
        }
        result
    }

    /// Ends the connection both ways, for the reader's handle too.
    fn end(&self) {
        // Already ended, or the server gone: nothing more to end.
        let _ = self.0.shutdown(Shutdown::Both);
    }
}

impl Write for Requests {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let written = self.0.write(bytes);
        self.ended(written)
    }

    fn flush(&mut self) -> io::Result<()> {
        let flushed = self.0.flush();
        self.ended(flushed)
    }
}

/// The answers of the server, which come in the order of the requests.
#[derive(Default)]
struct Replies {
    /// Those that have come and are not taken yet.
    come: VecDeque<Reply>,
    /// How many are still to come.
    due: usize,
    /// How many of these, the first ones, a reset has made void.
    void: usize,
}

impl Replies {
    /// Notes `request`, about to be sent. A reset has no answer, and nobody
    /// waits any more for the answers to what was sent before it: left in
    /// the queue, each would be taken for the next request's.
    fn expect(&mut self, request: &Request) {
        if matches!(request, Request::Reset) {
            self.come.clear();
            self.void = self.due;
        } else {
            self.due += 1;
        }
    }

    /// Takes an answer that has come, unless a reset made it void.
    fn arrive(&mut self, reply: Reply) {
        self.due = self.due.saturating_sub(1);
        if self.void > 0 {
            self.void -= 1;
        } else {
            self.come.push_back(reply);
        }
    }
}

/// The connection of a client's device to its server: the writer, the
/// replies the reader thread has taken, the status owed (device end,
/// control-unit end), and whether the connection holds.
pub struct Link {
    writer: Mutex<Requests>,
    replies: Mutex<Replies>,
    arrived: Condvar,
    owed: AtomicU8,
    connected: AtomicBool,
    signal: Mutex<Option<Signal>>,
}

impl Link {
    /// A link that writes to `writer`.
    pub fn new(writer: Requests) -> Arc<Self> {
        Arc::new(Self {
            writer: Mutex::new(writer),
            replies: Mutex::default(),
            arrived: Condvar::new(),
            owed: AtomicU8::new(0),
            connected: AtomicBool::new(true),
            signal: Mutex::new(None),
        })
    }

    fn send(&self, request: &Request) -> bool {
        self.replies
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .expect(request);
        let mut w = self.writer.lock().unwrap_or_else(PoisonError::into_inner);
        let sent = w.write_all(&request.encode()).and_then(|()| w.flush());
        if sent.is_err() {
            self.connected.store(false, Ordering::SeqCst);
        }
        sent.is_ok()
    }

    /// Gives the connection up, as a lost one (N42). It has to end, and
    /// not only be used no more: the reader's thread holds it too, and a
    /// server that runs again would serve it on, with the reservation it
    /// has, which then locks out this CPC's next connection as well.
    fn end(&self) {
        self.connected.store(false, Ordering::SeqCst);
        self.writer
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .end();
    }

    /// The next reply, waiting for it up to `limit`. Without one the
    /// connection is ended: the reply that comes later would be taken for
    /// the next request's.
    fn wait(&self, limit: Duration) -> Option<Reply> {
        let deadline = Instant::now() + limit;
        let mut replies = self.replies.lock().unwrap_or_else(PoisonError::into_inner);
        loop {
            if let Some(r) = replies.come.pop_front() {
                return Some(r);
            }
            let now = Instant::now();
            if now >= deadline || !self.connected.load(Ordering::SeqCst) {
                drop(replies);
                self.end();
                return None;
            }
            replies = self
                .arrived
                .wait_timeout(replies, deadline - now)
                .unwrap_or_else(PoisonError::into_inner)
                .0;
        }
    }

    /// The next reply, if one has come.
    fn ready(&self) -> Option<Reply> {
        self.replies
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .come
            .pop_front()
    }

    fn signal(&self) {
        let s = self
            .signal
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        if let Some(s) = s {
            s();
        }
    }

    /// Takes the server's replies from `reader` until the connection ends:
    /// a device end owed is noted for [`Device::status`], an answer is
    /// queued; either signals the client's I/O system. The answer to
    /// `Hello` is queued without a signal: [`Remote::hello`] waits for it,
    /// and it is nothing the I/O system has to look at. Run it on a thread
    /// of its own.
    pub fn pump(&self, mut reader: impl Read) {
        loop {
            match Reply::read(&mut reader) {
                Ok(Reply::Owed { status }) => {
                    self.owed.fetch_or(status, Ordering::SeqCst);
                }
                Ok(reply) => {
                    let hello = matches!(
                        reply,
                        Reply::Welcome { .. } | Reply::FbaWelcome { .. } | Reply::Refused(_)
                    );
                    self.replies
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner)
                        .arrive(reply);
                    self.arrived.notify_all();
                    if hello {
                        continue;
                    }
                }
                Err(_) => {
                    self.connected.store(false, Ordering::SeqCst);
                    self.arrived.notify_all();
                    self.signal();
                    return;
                }
            }
            self.signal();
        }
    }
}

/// Sense byte 0, intervention required: the server could not be reached
/// during a program.
const INTERVENTION_REQUIRED: u8 = 0x40;

/// A drive of another CPC, reached through its server (D135): the client's
/// side of the protocol.
pub struct Remote {
    link: Arc<Link>,
    /// The server's device number, for messages.
    pub device: u16,
    /// A program is under way on the server: a command was executed there.
    started: bool,
    /// A command of the program waits for its answer.
    awaiting: bool,
    /// The command sent last.
    command: u8,
    /// The drive is reserved to this CPC: Device Reserve or Unconditional
    /// Reserve ended well, and no Device Release, reset or new connection
    /// came after it.
    reserved: bool,
    /// The command just sent: the channel's first look finds it waiting,
    /// even if its answer is already there; the answer's signal makes the
    /// channel look again.
    fresh: bool,
    /// The program's commit was left to the server's writer.
    committing: bool,
    deferred: Option<(u64, u8)>,
    elapsed: u64,
    /// Sense of a program cut off by the lost connection.
    lost: bool,
    /// The server answered a command with no status: another interface's
    /// Unconditional Reserve ended the program, whose interruption is lost
    /// (D215 Q1). The command waits until it is halted or reset, or the
    /// connection ends.
    unanswered: bool,
    /// Connects again after the connection was lost: a new link, told
    /// `Hello` (D135 Q7).
    reconnect: Option<Reconnect>,
    /// When it was last tried.
    tried: Option<Instant>,
}

/// What a server says of a drive's image.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Image {
    /// A CKD drive's: the type byte of its Hercules image, its cylinders
    /// and heads.
    Ckd {
        /// The type byte (X'30' a 3330, ...).
        image_type: u8,
        /// The image's cylinders.
        cylinders: u32,
        /// The tracks of a cylinder.
        heads: u32,
    },
    /// An FBA drive's: its device type and its image's blocks (D213 Q6).
    Fba {
        /// The device type (X'3370').
        device_type: u16,
        /// The blocks of the image.
        blocks: u32,
    },
}

impl Image {
    /// The server's welcome that tells a client of the image.
    fn welcome(self) -> Reply {
        match self {
            Self::Ckd {
                image_type,
                cylinders,
                heads,
            } => Reply::Welcome {
                image_type,
                cylinders,
                heads,
            },
            Self::Fba {
                device_type,
                blocks,
            } => Reply::FbaWelcome {
                device_type,
                blocks,
            },
        }
    }
}

/// Connects a client's drive to its server again: the new link, or why
/// not.
pub type Reconnect = Box<dyn FnMut() -> Result<Arc<Link>, String> + Send>;

/// How often a lost connection is tried again, at most.
const RETRY: Duration = Duration::from_secs(1);

impl Remote {
    /// The device `device` of the server that `link` reaches; `signal`
    /// signals the client's I/O system.
    pub fn new(link: Arc<Link>, device: u16, signal: Signal) -> Self {
        *link.signal.lock().unwrap_or_else(PoisonError::into_inner) = Some(signal);
        Self {
            link,
            device,
            started: false,
            awaiting: false,
            command: 0,
            reserved: false,
            fresh: false,
            committing: false,
            deferred: None,
            elapsed: 0,
            lost: false,
            unanswered: false,
            reconnect: None,
            tried: None,
        }
    }

    /// The drive with the way to connect again after its connection is
    /// lost: at the next I/O instruction, at most once a second, the
    /// device not operational until then.
    pub fn with_reconnect(mut self, reconnect: Reconnect) -> Self {
        self.reconnect = Some(reconnect);
        self
    }

    /// Asks the server for `device` over `link`, whose replies a thread
    /// pumps: what it says of the drive's image, or why not.
    pub fn hello(link: &Link, device: u16) -> Result<Image, String> {
        if !link.send(&Request::Hello {
            version: VERSION,
            device,
        }) {
            return Err("the server cannot be reached".into());
        }
        match link.wait(ANSWER) {
            Some(Reply::Welcome {
                image_type,
                cylinders,
                heads,
            }) => Ok(Image::Ckd {
                image_type,
                cylinders,
                heads,
            }),
            Some(Reply::FbaWelcome {
                device_type,
                blocks,
            }) => Ok(Image::Fba {
                device_type,
                blocks,
            }),
            Some(Reply::Refused(why)) => Err(why),
            _ => Err("the server does not answer".into()),
        }
    }

    /// How long an answer that is needed at once is waited for.
    fn patience(&self) -> Duration {
        if self.reserved {
            RESERVED_ANSWER
        } else {
            ANSWER
        }
    }

    /// Notes what the command sent last, ended with `status`, did to this
    /// CPC's reservation. All three commands read the sense bytes too.
    fn note_reservation(&mut self, status: u8) {
        if status & unit::CHANNEL_END != 0 && status & unit::UNIT_CHECK == 0 {
            match self.command {
                0xB4 | 0x14 => self.reserved = true,
                0x94 => self.reserved = false,
                _ => {}
            }
        }
    }

    /// Moves what the device moved on the server, as it did, and takes the
    /// status.
    fn apply(&mut self, reply: Reply, data: &mut dyn DataTransfer) -> u8 {
        let Reply::Executed {
            status,
            moved,
            deferred,
            elapsed,
        } = reply
        else {
            return self.cut_off();
        };
        self.note_reservation(status);
        for m in moved {
            match m {
                Moved::Fetch(n) => {
                    let mut buf = vec![0u8; n as usize];
                    data.fetch(&mut buf);
                }
                Moved::FetchUpTo(n) => {
                    let mut buf = vec![0u8; n as usize];
                    data.fetch_up_to(&mut buf);
                }
                Moved::Store(b) => {
                    data.store(&b);
                }
            }
        }
        self.deferred = deferred;
        self.elapsed = elapsed;
        self.unanswered = status == 0;
        status
    }

    /// The connection was lost during a program: unit check with channel
    /// end and device end, intervention required in the sense (model
    /// choice, N42).
    fn cut_off(&mut self) -> u8 {
        self.lost = true;
        self.started = false;
        unit::CHANNEL_END | unit::DEVICE_END | unit::UNIT_CHECK
    }

    /// The connection was lost at the program's ending: unit check in it,
    /// with the sense of [`Remote::cut_off`].
    fn not_ended(&mut self) -> u8 {
        self.lost = true;
        unit::UNIT_CHECK
    }
}

impl Device for Remote {
    fn execute(&mut self, command: u8, data: &mut dyn DataTransfer) -> u8 {
        // The command left with no status is driven again only when the
        // connection ended ([`Device::waiting`]): the program ends as one
        // the lost connection cut off (N42).
        if std::mem::take(&mut self.unanswered) {
            return self.cut_off();
        }
        // The answer to a command that waited.
        if self.awaiting {
            return match self.link.ready() {
                Some(reply) => {
                    self.awaiting = false;
                    self.apply(reply, data)
                }
                None if self.link.connected.load(Ordering::SeqCst) => 0,
                None => {
                    self.awaiting = false;
                    self.cut_off()
                }
            };
        }
        // The sense of a program the lost connection cut off.
        if self.lost && command == 0x04 {
            self.lost = false;
            data.store(&[INTERVENTION_REQUIRED]);
            return unit::CHANNEL_END | unit::DEVICE_END;
        }
        // The bytes a write or control command could fetch (bit 7 of its
        // code one; GA22-7000-10 p. 13-38); a read or sense command fetches
        // none.
        let count = data.count().unwrap_or(0);
        let mut bytes = Vec::new();
        if command & 1 == 1 {
            bytes.resize(count.min(LARGEST as usize / 2), 0);
            let n = data.peek(&mut bytes);
            bytes.truncate(n);
        }
        let request = Request::Execute {
            command,
            chained: data.command_chained(),
            loops: data.chain_loops(),
            count: count as u32,
            data: bytes,
        };
        self.command = command;
        if !self.link.send(&request) {
            return self.cut_off();
        }
        if !self.started {
            // The first command: START I/O waits for the device's answer.
            match self.link.wait(self.patience()) {
                Some(reply) => {
                    let status = self.apply(reply, data);
                    // Busy, the device's or its storage director's (D217),
                    // is no program started on the server.
                    self.started = status & unit::BUSY == 0;
                    status
                }
                None => self.cut_off(),
            }
        } else {
            self.awaiting = true;
            self.fresh = true;
            0
        }
    }

    fn deferred(&mut self) -> Option<(u64, u8)> {
        self.deferred.take()
    }

    /// The served drive keeps no position in time for this client's
    /// programs: the time base is not passed over the connection, and the
    /// time base of a drive several CPCs reach is a question of its own
    /// (D232 Q10). The drive does not rotate for them.
    fn started(&mut self, now: Option<u64>) {
        let _ = now;
    }

    fn chain_end(&mut self) {
        self.started = false;
        self.awaiting = false;
        self.unanswered = false;
    }

    fn status(&mut self) -> Option<u8> {
        let owed = self.link.owed.swap(0, Ordering::SeqCst);
        (owed != 0).then_some(owed)
    }

    fn elapsed(&mut self) -> u64 {
        std::mem::take(&mut self.elapsed)
    }

    fn waiting(&mut self) -> bool {
        if std::mem::take(&mut self.fresh) {
            return true;
        }
        // A command with no status waits until it is halted or reset, or
        // the connection ends (D215 Q1).
        if self.unanswered {
            return self.link.connected.load(Ordering::SeqCst);
        }
        self.awaiting
            && self.link.connected.load(Ordering::SeqCst)
            && self
                .link
                .replies
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .come
                .is_empty()
    }

    fn halt(&mut self) -> u8 {
        // The answer of the command halted is not wanted.
        if self.awaiting {
            self.awaiting = false;
            if let Some(Reply::Executed { status, .. }) = self.link.wait(self.patience()) {
                self.note_reservation(status);
            }
        }
        unit::CHANNEL_END | unit::DEVICE_END
    }

    fn reset(&mut self) {
        self.started = false;
        self.awaiting = false;
        self.committing = false;
        self.lost = false;
        self.unanswered = false;
        self.reserved = false;
        self.link.send(&Request::Reset);
    }

    fn commit(&mut self) -> Option<u8> {
        if !std::mem::take(&mut self.started) {
            return None;
        }
        if !self.link.send(&Request::End { later: false }) {
            return None;
        }
        match self.link.wait(self.patience()) {
            Some(Reply::Ended { status }) => status,
            _ => Some(self.not_ended()),
        }
    }

    fn commit_later(&mut self) -> bool {
        if !self.started || !self.link.send(&Request::End { later: true }) {
            return false;
        }
        self.started = false;
        self.committing = true;
        true
    }

    fn committed(&mut self) -> Option<Option<u8>> {
        if !self.committing {
            return Some(None);
        }
        match self.link.ready() {
            Some(Reply::Ended { status }) => {
                self.committing = false;
                Some(status)
            }
            Some(_) => None,
            None if self.link.connected.load(Ordering::SeqCst) => None,
            None => {
                self.committing = false;
                Some(Some(self.not_ended()))
            }
        }
    }

    fn busy_elsewhere(&mut self) -> u8 {
        if !self.link.send(&Request::Test) {
            return 0;
        }
        match self.link.wait(self.patience()) {
            Some(Reply::Tested { status }) => status,
            _ => 0,
        }
    }

    fn operational(&mut self) -> bool {
        if self.link.connected.load(Ordering::SeqCst) {
            return true;
        }
        let due = self.tried.is_none_or(|t| t.elapsed() >= RETRY);
        if let (true, Some(reconnect)) = (due, self.reconnect.as_mut()) {
            self.tried = Some(Instant::now());
            if let Ok(link) = reconnect() {
                let signal = self
                    .link
                    .signal
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .clone();
                *link.signal.lock().unwrap_or_else(PoisonError::into_inner) = signal;
                self.link = link;
                self.started = false;
                self.awaiting = false;
                self.committing = false;
                self.reserved = false;
                return true;
            }
        }
        false
    }
}

/// A further channel path of this CPC to a drive (D211): the drive at a
/// unit address of its control unit, reached at the S/370 address of
/// another channel as one more of its interfaces.
///
/// In 370 mode the control program chooses the path: a device on several
/// channels answers at an address on each ("the alternate channel address
/// 69A is generated in addition to the primary address", GC26-3792-8 p.
/// 64), and VM's CP starts an I/O at the path's address and on condition
/// code 2 tries another. The drive's own channel path, the lowest channel,
/// is [`LOCAL`]; each further one is an interface from [`PATHS`] up, with
/// D135's rules: while one interface's program runs on the drive, or the
/// drive is reserved to it, or holds its unit check, the drive is busy to
/// the others, and each interface presented busy is owed a device end.
///
/// It does in the same process what a drive's server does for a client
/// ([`Served`]): each call of the channel is made on the drive at once,
/// under the drive's control unit's lock, which is taken while the
/// channel holds this path's own control unit. The drive never takes this
/// one's, so the order of the two locks is always the same.
pub struct Alternate {
    unit: Arc<ControlUnit>,
    address: u8,
    interface: Interface,
    /// A program of this path holds the drive: a command was executed for
    /// it that was not refused busy.
    started: bool,
    /// The program's commit was left to the drive's writer.
    committing: bool,
    /// The drive answered a command with no status: another interface's
    /// Unconditional Reserve ended the program, whose interruption is lost
    /// (D215 Q1). The command waits until it is halted or reset.
    unanswered: bool,
    deferred: Option<(u64, u8)>,
    elapsed: u64,
}

impl Alternate {
    /// The path `interface` (from [`PATHS`] up) to the drive at `address`
    /// of `unit`.
    pub fn new(unit: Arc<ControlUnit>, address: u8, interface: Interface) -> Self {
        Self {
            unit,
            address,
            interface,
            started: false,
            committing: false,
            unanswered: false,
            deferred: None,
            elapsed: 0,
        }
    }

    /// Makes the drive at `address` of `unit` one reached through several
    /// interfaces, before its further paths are attached: it learns that a
    /// device end due to one of them signals this CPC's I/O system,
    /// `local`, and its control unit is marked shared, so that TEST I/O
    /// and HALT I/O at its own address ask it whether another interface
    /// holds it. Whether the drive takes interfaces: a CKD drive does.
    pub fn enable(unit: &Arc<ControlUnit>, address: u8, local: Signal) -> bool {
        let mut held = unit.device(address);
        let Some(paths) = held.paths() else {
            return false;
        };
        paths.on_due(Arc::new(move |_| local()));
        drop(held);
        unit.share();
        true
    }
}

impl Device for Alternate {
    fn execute(&mut self, command: u8, data: &mut dyn DataTransfer) -> u8 {
        let mut held = self.unit.device(self.address);
        let Some(paths) = held.paths() else {
            return unit::CHANNEL_END | unit::DEVICE_END | unit::UNIT_CHECK;
        };
        let status = paths.execute_from(self.interface, command, data);
        self.deferred = if status & unit::CHANNEL_END != 0 && status & unit::DEVICE_END == 0 {
            held.deferred()
        } else {
            None
        };
        self.elapsed = held.elapsed();
        // Busy, the drive's or its storage director's (D217), is no
        // program started on the drive.
        if !self.started {
            self.started = status & unit::BUSY == 0;
        }
        self.unanswered = status == 0;
        status
    }

    fn deferred(&mut self) -> Option<(u64, u8)> {
        self.deferred.take()
    }

    /// The drive keeps its position in time for the programs of its own
    /// channel only: this path's programs pass it no time base, as a
    /// served drive's clients do not ([`Remote`]), and the drive does not
    /// rotate for them (D232 Q10).
    fn started(&mut self, now: Option<u64>) {
        let _ = now;
    }

    fn chain_end(&mut self) {
        self.started = false;
        self.unanswered = false;
    }

    fn waiting(&mut self) -> bool {
        self.unanswered
    }

    fn status(&mut self) -> Option<u8> {
        let owed = self
            .unit
            .device(self.address)
            .paths()
            .map_or(0, |p| p.owed_from(self.interface));
        (owed != 0).then_some(owed)
    }

    fn elapsed(&mut self) -> u64 {
        std::mem::take(&mut self.elapsed)
    }

    fn reset(&mut self) {
        self.started = false;
        self.committing = false;
        self.unanswered = false;
        self.deferred = None;
        if let Some(p) = self.unit.device(self.address).paths() {
            p.reset_from(self.interface);
        }
    }

    fn commit(&mut self) -> Option<u8> {
        if !std::mem::take(&mut self.started) {
            return None;
        }
        let mut held = self.unit.device(self.address);
        let p = held.paths()?;
        let status = p.commit_from(self.interface);
        p.chain_end_from(self.interface);
        status
    }

    fn commit_later(&mut self) -> bool {
        if !self.started {
            return false;
        }
        let mut held = self.unit.device(self.address);
        let Some(p) = held.paths() else {
            return false;
        };
        if !p.commit_later_from(self.interface) {
            return false;
        }
        p.chain_end_from(self.interface);
        self.started = false;
        self.committing = true;
        true
    }

    fn committed(&mut self) -> Option<Option<u8>> {
        if !self.committing {
            return Some(None);
        }
        let done = self.unit.device(self.address).committed();
        if done.is_some() {
            self.committing = false;
        }
        done
    }

    fn busy_elsewhere(&mut self) -> u8 {
        self.unit
            .device(self.address)
            .paths()
            .map_or(0, |p| p.busy_from(self.interface))
    }
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;
    use std::sync::atomic::AtomicUsize;

    use ferrite_ccw::{Start, Waiting, halt, resume, start};
    use ferrite_media::ckd::{CkdImage, Header};
    use ferrite_mem::MainStorage;

    use super::*;
    use crate::dasd::{Dasd, IBM_3350};

    /// Serves the client of `stream`, as the server does.
    fn serve(drives: &Drives, mut stream: TcpStream, tell: &Tell) {
        let first = first(&mut stream).unwrap();
        accept(drives, first, stream.try_clone().unwrap(), stream, tell);
    }

    /// A connected pair of TCP streams on the loopback, the server's end
    /// first: the device server's connections are TCP, and every host has
    /// them (a Unix socket pair Windows has not).
    fn pair() -> (TcpStream, TcpStream) {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let client = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        let (server, _) = listener.accept().unwrap();
        for stream in [&server, &client] {
            stream.set_nodelay(true).unwrap();
        }
        (server, client)
    }

    const CC: u8 = 0x40;
    const SLI: u8 = 0x20;
    const END: u8 = unit::CHANNEL_END | unit::DEVICE_END;

    fn ccw(command: u8, address: u32, flags: u8, count: u16) -> [u8; 8] {
        let [_, a1, a2, a3] = address.to_be_bytes();
        let [c0, c1] = count.to_be_bytes();
        [command, a1, a2, a3, flags, 0, c0, c1]
    }

    /// Storage with the CCWs at X'100' and `data`.
    fn storage(ccws: &[[u8; 8]], data: &[(u64, &[u8])]) -> MainStorage {
        let mem = MainStorage::new(64 * 1024);
        mem.write(0x100, &ccws.concat()).unwrap();
        for (a, b) in data {
            mem.write(*a, b).unwrap();
        }
        mem
    }

    /// Runs a program on `device` to its end, as a channel does: resumed
    /// when it no longer waits, its owed ending taken when committed.
    fn program(mem: &MainStorage, device: &mut dyn Device) -> Start {
        let mut s = start(mem, 0x100, device);
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            assert!(Instant::now() < deadline, "the program does not end");
            match s {
                Start::Waiting(w) => {
                    if !device.waiting() {
                        s = resume(mem, w, device);
                    } else {
                        std::thread::sleep(Duration::from_millis(1));
                    }
                }
                Start::Owed(mut c) => match device.committed() {
                    Some(failed) => {
                        c.unit |= failed.unwrap_or(0);
                        return Start::Completed(c);
                    }
                    None => std::thread::sleep(Duration::from_millis(1)),
                },
                other => return other,
            }
        }
    }

    fn quiet() -> Tell {
        Arc::new(|_, _, _| {})
    }

    fn ended(s: Start) -> u8 {
        match s {
            Start::Completed(c) => c.unit,
            other => panic!("{other:?}"),
        }
    }

    fn eventually(what: &str, mut cond: impl FnMut() -> bool) {
        let deadline = Instant::now() + Duration::from_secs(10);
        while !cond() {
            assert!(Instant::now() < deadline, "{what}");
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    /// A 3350 of three cylinders with a channel-switch feature, served at
    /// device X'148', and a client device connected to it.
    fn served() -> (Arc<ControlUnit>, Remote, Arc<AtomicBool>) {
        let (cu, remote, local, _) = served_telling(quiet());
        (cu, remote, local)
    }

    /// [`served`] with the server's messages to `tell`, and the client's
    /// end of the connection.
    fn served_telling(tell: Tell) -> (Arc<ControlUnit>, Remote, Arc<AtomicBool>, TcpStream) {
        let header = Header {
            heads: 30,
            track_size: 19456,
            device_type: 0x50,
            serial: *b"000000000148",
        };
        let image = CkdImage::create(Cursor::new(Vec::new()), header, 3).unwrap();
        let drive = Dasd::new(image, IBM_3350, 0).unwrap().with_channel_switch();
        let cu = ControlUnit::new(None);
        cu.attach(0, Box::new(drive));
        let local = Arc::new(AtomicBool::new(false));
        let told = Arc::clone(&local);
        let mut drives = Drives::new();
        drives.insert(
            0x148,
            Served::new(
                Arc::clone(&cu),
                0,
                Image::Ckd {
                    image_type: 0x50,
                    cylinders: 3,
                    heads: 30,
                },
                Arc::new(move || told.store(true, Ordering::SeqCst)),
            ),
        );
        let (server, client) = pair();
        std::thread::spawn(move || serve(&drives, server, &tell));
        let link = Link::new(Requests::new(client.try_clone().unwrap()).unwrap());
        let end = client.try_clone().unwrap();
        let pumped = Arc::clone(&link);
        std::thread::spawn(move || pumped.pump(client));
        assert_eq!(
            Remote::hello(&link, 0x148),
            Ok(Image::Ckd {
                image_type: 0x50,
                cylinders: 3,
                heads: 30
            })
        );
        let remote = Remote::new(link, 0x148, Arc::new(|| {}));
        (cu, remote, local, end)
    }

    /// The server tells the end of another CPC's connection, and that its
    /// reservation was released only when it held one (FE0217I).
    #[test]
    fn a_connection_ends_with_or_without_a_reservation() {
        let reserve = storage(&[ccw(0xB4, 0x2000, 0, 24)], &[]);
        for reserves in [false, true] {
            let told = Arc::new(Mutex::new(Vec::new()));
            let into = Arc::clone(&told);
            let tell: Tell = Arc::new(move |device, text, _| {
                into.lock().unwrap().push((device, text));
            });
            let (_cu, mut remote, _local, end) = served_telling(tell);
            if reserves {
                assert_eq!(ended(program(&reserve, &mut remote)), END);
            }
            end.shutdown(std::net::Shutdown::Both).unwrap();
            eventually("the end of the connection", || {
                told.lock().unwrap().len() == 2
            });
            let expected = if reserves {
                "another CPC's connection ended; its reservation released"
            } else {
                "another CPC's connection ended"
            };
            assert_eq!(told.lock().unwrap()[1], (0x148, expected.to_string()));
        }
    }

    /// Two CPCs on one drive (D135): a program of the client reads through
    /// the server; a reservation of either side makes the drive busy to the
    /// other, whose device end comes when it is released; TEST I/O's
    /// question; the client's reset releases its reservation; a device not
    /// served is refused.
    #[test]
    fn a_drive_served_to_another_cpc() {
        let (cu, mut remote, local) = served();
        // Seek, then a chained Read Home Address (through the waiting
        // path): cylinder 0, head 1.
        let mem = storage(
            &[ccw(0x07, 0x1000, CC, 6), ccw(0x1A, 0x2000, 0, 5)],
            &[(0x1000, &[0, 0, 0, 0, 0, 1])],
        );
        assert_eq!(ended(program(&mem, &mut remote)), END);
        let mut ha = [0u8; 5];
        mem.read(0x2000, &mut ha).unwrap();
        assert_eq!(ha, [0, 0, 0, 0, 1]);
        // The client reserves the drive: busy alone to this CPC's channel,
        // whose device end comes with the client's release.
        let reserve = storage(&[ccw(0xB4, 0x2000, 0, 24)], &[]);
        let release = storage(&[ccw(0x94, 0x2000, 0, 24)], &[]);
        let seek = storage(&[ccw(0x07, 0x1000, 0, 6)], &[(0x1000, &[0, 0, 0, 0, 0, 1])]);
        assert_eq!(ended(program(&reserve, &mut remote)), END);
        let s = start(&seek, 0x100, &mut *cu.device(0));
        assert!(
            matches!(
                s,
                Start::Rejected {
                    unit: unit::BUSY,
                    ..
                }
            ),
            "{s:?}"
        );
        assert_eq!(cu.device(0).status(), None);
        assert_eq!(ended(program(&release, &mut remote)), END);
        assert!(local.load(Ordering::SeqCst));
        assert_eq!(cu.device(0).status(), Some(unit::DEVICE_END));
        // This CPC reserves it: the client's SIO is busy, TEST I/O's
        // question too, and the client's device end follows the release.
        assert_eq!(ended(program(&reserve, &mut *cu.device(0))), END);
        let s = start(&seek, 0x100, &mut remote);
        assert!(
            matches!(
                s,
                Start::Rejected {
                    unit: unit::BUSY,
                    ..
                }
            ),
            "{s:?}"
        );
        assert_eq!(remote.busy_elsewhere(), unit::BUSY);
        assert_eq!(remote.status(), None);
        assert_eq!(ended(program(&release, &mut *cu.device(0))), END);
        eventually("the client's device end", || {
            remote.status() == Some(unit::DEVICE_END)
        });
        assert_eq!(remote.busy_elsewhere(), 0);
        // The client's system reset releases its reservation.
        assert_eq!(ended(program(&reserve, &mut remote)), END);
        remote.reset();
        eventually("the reset's release", || {
            !matches!(
                start(&seek, 0x100, &mut *cu.device(0)),
                Start::Rejected {
                    unit: unit::BUSY,
                    ..
                }
            )
        });
        assert!(remote.operational());
    }

    /// The 3880's storage director lives on the server (D217 Q1 (a)): a
    /// unit check of this CPC's channel holds it, so the client's START
    /// I/O gets busy and status modifier as initial status (X'50'), TEST
    /// I/O's question too, and the client is owed a control-unit end
    /// alone when this CPC's Sense ends the connection (protocol version
    /// 4). And the other way round.
    #[test]
    fn a_client_and_the_storage_directors_contingent_connection() {
        const CU_BUSY: u8 = unit::BUSY | unit::STATUS_MODIFIER;
        let (cu, mut remote, local) = served();
        let rejected = storage(&[ccw(0xFF, 0x2000, SLI, 1)], &[]);
        let sense = storage(&[ccw(0x04, 0x2000, SLI, 24)], &[]);
        let seek = storage(&[ccw(0x07, 0x1000, 0, 6)], &[(0x1000, &[0, 0, 0, 0, 0, 1])]);
        let unit_check = |s: Start| {
            matches!(
                s,
                Start::Rejected {
                    unit: unit::UNIT_CHECK,
                    ..
                }
            )
        };
        let busy = |s: Start| {
            matches!(
                s,
                Start::Rejected {
                    unit: CU_BUSY,
                    channel: 0
                }
            )
        };
        assert!(unit_check(start(&rejected, 0x100, &mut *cu.device(0))));
        let s = start(&seek, 0x100, &mut remote);
        assert!(busy(s), "{s:?}");
        assert_eq!(remote.busy_elsewhere(), CU_BUSY);
        assert_eq!(remote.status(), None);
        assert_eq!(ended(program(&sense, &mut *cu.device(0))), END);
        eventually("the client's control-unit end", || {
            remote.status() == Some(unit::CONTROL_UNIT_END)
        });
        assert_eq!(remote.status(), None);
        assert_eq!(ended(program(&seek, &mut remote)), END);
        // The client's unit check holds the director from this CPC.
        assert!(unit_check(start(&rejected, 0x100, &mut remote)));
        let s = start(&seek, 0x100, &mut *cu.device(0));
        assert!(busy(s), "{s:?}");
        assert_eq!(ended(program(&sense, &mut remote)), END);
        assert!(local.load(Ordering::SeqCst));
        assert_eq!(cu.device(0).status(), Some(unit::CONTROL_UNIT_END));
        assert_eq!(ended(program(&seek, &mut *cu.device(0))), END);
    }

    /// A device end and a control-unit end owed in two replies before the
    /// client's I/O system asks: both are presented, in one status (D217).
    #[test]
    fn owed_replies_add_up() {
        let link = Link::new(Requests::new(pair().1).unwrap());
        let replies = [
            Reply::Owed {
                status: unit::DEVICE_END,
            }
            .encode(),
            Reply::Owed {
                status: unit::CONTROL_UNIT_END,
            }
            .encode(),
        ]
        .concat();
        link.pump(Cursor::new(replies));
        let mut remote = Remote::new(link, 0x240, Arc::new(|| {}));
        assert_eq!(
            remote.status(),
            Some(unit::DEVICE_END | unit::CONTROL_UNIT_END)
        );
        assert_eq!(remote.status(), None);
    }

    /// A command's argument, or the bytes it stores, for a command given
    /// outside a channel program.
    struct Args(Vec<u8>);

    impl DataTransfer for Args {
        fn fetch(&mut self, buf: &mut [u8]) -> usize {
            let n = self.peek(buf);
            self.0.drain(..n);
            n
        }

        fn store(&mut self, data: &[u8]) -> usize {
            let n = data.len().min(self.0.len());
            self.0[..n].copy_from_slice(&data[..n]);
            n
        }

        fn count(&self) -> Option<usize> {
            Some(self.0.len())
        }

        fn peek(&self, buf: &mut [u8]) -> usize {
            let n = buf.len().min(self.0.len());
            buf[..n].copy_from_slice(&self.0[..n]);
            n
        }
    }

    /// D215 Q1 between two CPCs: the client's program, between its
    /// commands when the serving CPC's Unconditional Reserve takes the
    /// drive, loses its interruption. Its next command gets no status and
    /// waits, its subchannel working, until HALT I/O ends it with channel
    /// end and device end; its next program is busy until the release,
    /// whose device end it gets, and then runs with no unit check, as the
    /// 3880 gives none (D215 Q3).
    #[test]
    fn unconditional_reserve_between_the_clients_commands() {
        let (cu, mut remote, _local) = served();
        // The program's first command, a Seek, answered: the program goes
        // on.
        let status = remote.execute(0x07, &mut Args(vec![0, 0, 0, 0, 0, 1]));
        assert_ne!(status & unit::CHANNEL_END, 0);
        let _ = remote.deferred();
        // This CPC's Unconditional Reserve takes the drive.
        let reserve = storage(&[ccw(0x14, 0x2000, 0, 24)], &[]);
        assert_eq!(ended(program(&reserve, &mut *cu.device(0))), END);
        // The program's next command, a Read Home Address: no status.
        let ha = storage(&[ccw(0x1A, 0x2000, 0, 5)], &[]);
        let waiting = unanswered(&ha, &mut remote);
        std::thread::sleep(Duration::from_millis(20));
        assert!(remote.waiting());
        let c = halt(waiting, &mut remote);
        assert_eq!((c.ccw_address, c.unit), (0x108, END));
        assert!(!remote.waiting());
        // Busy while this CPC holds the reservation; its device end comes
        // with the release.
        let seek = storage(&[ccw(0x07, 0x1000, 0, 6)], &[(0x1000, &[0, 0, 0, 0, 0, 1])]);
        let s = start(&seek, 0x100, &mut remote);
        assert!(
            matches!(
                s,
                Start::Rejected {
                    unit: unit::BUSY,
                    ..
                }
            ),
            "{s:?}"
        );
        let release = storage(&[ccw(0x94, 0x2000, 0, 24)], &[]);
        assert_eq!(ended(program(&release, &mut *cu.device(0))), END);
        eventually("the client's device end", || {
            remote.status() == Some(unit::DEVICE_END)
        });
        assert_eq!(ended(program(&seek, &mut remote)), END);
    }

    /// Starts the program of `mem` on `remote`, whose drive another
    /// interface's Unconditional Reserve took between the program's
    /// commands, until the server answered its command with no status.
    fn unanswered(mem: &MainStorage, remote: &mut Remote) -> Waiting {
        let mut s = start(mem, 0x100, remote);
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            let Start::Waiting(w) = s else {
                panic!("{s:?}")
            };
            if remote.unanswered {
                return w;
            }
            assert!(Instant::now() < deadline, "no answer");
            if remote.waiting() {
                std::thread::sleep(Duration::from_millis(1));
                s = Start::Waiting(w);
            } else {
                s = resume(mem, w, remote);
            }
        }
    }

    /// D215 Q1 and N42: the command left with no status waits until the
    /// connection ends; the channel then drives it again, and the program
    /// ends as one the lost connection cut off, unit check with channel
    /// end and device end, intervention required in the sense.
    #[test]
    fn the_end_of_the_connection_ends_the_wait() {
        let (cu, mut remote, _local, end) = served_telling(quiet());
        let status = remote.execute(0x07, &mut Args(vec![0, 0, 0, 0, 0, 1]));
        assert_ne!(status & unit::CHANNEL_END, 0);
        let _ = remote.deferred();
        let reserve = storage(&[ccw(0x14, 0x2000, 0, 24)], &[]);
        assert_eq!(ended(program(&reserve, &mut *cu.device(0))), END);
        let ha = storage(&[ccw(0x1A, 0x2000, 0, 5)], &[]);
        let w = unanswered(&ha, &mut remote);
        assert!(remote.waiting());
        end.shutdown(std::net::Shutdown::Both).unwrap();
        eventually("the end of the connection", || !remote.waiting());
        let c = match resume(&ha, w, &mut remote) {
            Start::Completed(c) => c,
            other => panic!("{other:?}"),
        };
        assert_eq!((c.ccw_address, c.unit), (0x108, END | unit::UNIT_CHECK));
        let mut sense = Args(vec![0xFF]);
        assert_eq!(remote.execute(0x04, &mut sense), END);
        assert_eq!(sense.0, [INTERVENTION_REQUIRED]);
    }

    /// D215 Q1 at a further channel path of one CPC (D211), whose program
    /// runs on another CPU than the drive's own channel's: between its
    /// commands when the own channel's Unconditional Reserve takes the
    /// drive, it loses its interruption, and waits until HALT I/O.
    #[test]
    fn unconditional_reserve_between_an_alternate_paths_commands() {
        let header = Header {
            heads: 30,
            track_size: 19456,
            device_type: 0x50,
            serial: *b"000000000148",
        };
        let image = CkdImage::create(Cursor::new(Vec::new()), header, 3).unwrap();
        let drive = Dasd::new(image, IBM_3350, 0).unwrap().with_channel_switch();
        let cu = ControlUnit::new(None);
        cu.attach(0, Box::new(drive));
        assert!(Alternate::enable(&cu, 0, Arc::new(|| {})));
        let mut path = Alternate::new(Arc::clone(&cu), 0, PATHS);
        let status = path.execute(0x07, &mut Args(vec![0, 0, 0, 0, 0, 1]));
        assert_ne!(status & unit::CHANNEL_END, 0);
        let _ = path.deferred();
        let reserve = storage(&[ccw(0x14, 0x2000, 0, 24)], &[]);
        assert_eq!(ended(program(&reserve, &mut *cu.device(0))), END);
        let ha = storage(&[ccw(0x1A, 0x2000, 0, 5)], &[]);
        let Start::Waiting(w) = start(&ha, 0x100, &mut path) else {
            panic!("the lost interruption")
        };
        assert!(path.waiting());
        let c = halt(w, &mut path);
        assert_eq!((c.ccw_address, c.unit), (0x108, END));
        assert!(!path.waiting());
        let seek = storage(&[ccw(0x07, 0x1000, 0, 6)], &[(0x1000, &[0, 0, 0, 0, 0, 1])]);
        let s = start(&seek, 0x100, &mut path);
        assert!(
            matches!(
                s,
                Start::Rejected {
                    unit: unit::BUSY,
                    ..
                }
            ),
            "{s:?}"
        );
        let release = storage(&[ccw(0x94, 0x2000, 0, 24)], &[]);
        assert_eq!(ended(program(&release, &mut *cu.device(0))), END);
        assert_eq!(path.status(), Some(unit::DEVICE_END));
        assert_eq!(ended(program(&seek, &mut path)), END);
    }

    /// A 3370 with a channel-switch feature served to another CPC (D213
    /// Q6): the FBA welcome with its device type and blocks; the client
    /// writes and reads its blocks, and its reservation makes the drive
    /// busy to this CPC's channel, whose device end comes with the
    /// release.
    #[test]
    fn a_3370_served_to_another_cpc() {
        use crate::fba::{FbaDrive, Model};
        use ferrite_media::fba::FbaImage;
        let image = FbaImage::open(Cursor::new(vec![0u8; 1000 * 512]), 0, None).unwrap();
        let drive = FbaDrive::new(image, Model::A1).with_channel_switch();
        let cu = ControlUnit::new(None);
        cu.attach(0, Box::new(drive));
        let local = Arc::new(AtomicBool::new(false));
        let told = Arc::clone(&local);
        let mut drives = Drives::new();
        drives.insert(
            0x240,
            Served::new(
                Arc::clone(&cu),
                0,
                Image::Fba {
                    device_type: 0x3370,
                    blocks: 1000,
                },
                Arc::new(move || told.store(true, Ordering::SeqCst)),
            ),
        );
        let (server, client) = pair();
        std::thread::spawn(move || serve(&drives, server, &quiet()));
        let link = Link::new(Requests::new(client.try_clone().unwrap()).unwrap());
        let pumped = Arc::clone(&link);
        std::thread::spawn(move || pumped.pump(client));
        assert_eq!(
            Remote::hello(&link, 0x240),
            Ok(Image::Fba {
                device_type: 0x3370,
                blocks: 1000
            })
        );
        let mut remote = Remote::new(link, 0x240, Arc::new(|| {}));
        // Define Extent over the device, writes permitted; Locate one
        // block (write data, then read) at block 7.
        let extent = |mask: u8| {
            let mut p = [0u8; 16];
            p[0] = mask;
            p[2..4].copy_from_slice(&512u16.to_be_bytes());
            p[12..16].copy_from_slice(&999u32.to_be_bytes());
            p
        };
        let locate = |operation: u8| [operation, 0, 0, 1, 0, 0, 0, 7];
        let (dx, loc) = (extent(0xC0), locate(0x01));
        let write = storage(
            &[
                ccw(0x63, 0x1000, CC, 16),
                ccw(0x43, 0x1010, CC, 8),
                ccw(0x41, 0x2000, 0, 512),
            ],
            &[(0x1000, &dx), (0x1010, &loc), (0x2000, &[0xA5; 512])],
        );
        assert_eq!(ended(program(&write, &mut remote)), END);
        let (dx, loc) = (extent(0x40), locate(0x06));
        let read = storage(
            &[
                ccw(0x63, 0x1000, CC, 16),
                ccw(0x43, 0x1010, CC, 8),
                ccw(0x42, 0x2000, 0, 512),
            ],
            &[(0x1000, &dx), (0x1010, &loc)],
        );
        assert_eq!(ended(program(&read, &mut *cu.device(0))), END);
        let mut block = [0u8; 512];
        read.read(0x2000, &mut block).unwrap();
        assert_eq!(block, [0xA5; 512]);
        // The client reserves the drive: busy alone to this CPC's channel.
        let reserve = storage(&[ccw(0xB4, 0x2000, 0, 24)], &[]);
        let release = storage(&[ccw(0x94, 0x2000, 0, 24)], &[]);
        let noop = storage(&[ccw(0x03, 0, 0, 1)], &[]);
        assert_eq!(ended(program(&reserve, &mut remote)), END);
        let s = start(&noop, 0x100, &mut *cu.device(0));
        assert!(
            matches!(
                s,
                Start::Rejected {
                    unit: unit::BUSY,
                    ..
                }
            ),
            "{s:?}"
        );
        assert_eq!(ended(program(&release, &mut remote)), END);
        assert!(local.load(Ordering::SeqCst));
        assert_eq!(cu.device(0).status(), Some(unit::DEVICE_END));
        // This CPC reserves it: the client is busy, its device end follows
        // the release.
        assert_eq!(ended(program(&reserve, &mut *cu.device(0))), END);
        assert_eq!(remote.busy_elsewhere(), unit::BUSY);
        assert_eq!(ended(program(&release, &mut *cu.device(0))), END);
        eventually("the client's device end", || {
            remote.status() == Some(unit::DEVICE_END)
        });
    }

    /// A drive has a most of clients; one that goes makes room for another.
    #[test]
    fn a_drive_has_a_most_of_clients() {
        use crate::fba::{FbaDrive, Model};
        use ferrite_media::fba::FbaImage;
        let fba = FbaImage::open(Cursor::new(vec![0u8; 512]), 0, None).unwrap();
        let cu = ControlUnit::new(None);
        let drive = FbaDrive::new(fba, Model::A1).with_channel_switch();
        cu.attach(0, Box::new(drive));
        let image = Image::Fba {
            device_type: 0x3310,
            blocks: 1,
        };
        let drive = Served::new(cu, 0, image, Arc::new(|| {}));
        let mut joined: Vec<_> = (0..CLIENTS).map(|_| drive.join().unwrap()).collect();
        assert!(drive.join().is_none());
        let drives = Drives::from([(0x148, drive)]);
        let (server, mut client) = pair();
        let hello = Request::Hello {
            version: VERSION,
            device: 0x148,
        };
        accept(&drives, hello, io::empty(), server, &quiet());
        let want = "device 148 has 16 clients, the most it can have";
        assert!(matches!(Reply::read(&mut client), Ok(Reply::Refused(why)) if why == want));
        let (first, _) = joined.remove(0);
        drives[&0x148].gone(first);
        assert!(drives[&0x148].join().is_some());
    }

    /// A device the server does not serve is refused, and so is another
    /// version of the protocol.
    #[test]
    fn a_device_not_served() {
        for (version, why) in [
            (VERSION, "device 149 is not served"),
            (9, "protocol version 9, served is 4"),
            // A client of before D213 (D213 Q6), of before D215 (Q5), and
            // of before D217 (Q1).
            (1, "protocol version 1, served is 4"),
            (2, "protocol version 2, served is 4"),
            (3, "protocol version 3, served is 4"),
        ] {
            let (server, client) = pair();
            std::thread::spawn(move || serve(&Drives::new(), server, &quiet()));
            let link = Link::new(Requests::new(client.try_clone().unwrap()).unwrap());
            let pumped = Arc::clone(&link);
            std::thread::spawn(move || pumped.pump(client));
            link.send(&Request::Hello {
                version,
                device: 0x149,
            });
            match link.wait(ANSWER) {
                Some(Reply::Refused(r)) => assert!(r.contains(why), "{r}"),
                other => panic!("{other:?}"),
            }
        }
    }

    /// The connection lost: the client's device is not operational.
    #[test]
    fn a_lost_server() {
        let (server, client) = pair();
        let link = Link::new(Requests::new(client.try_clone().unwrap()).unwrap());
        let pumped = Arc::clone(&link);
        let pump = std::thread::spawn(move || pumped.pump(client));
        let mut remote = Remote::new(Arc::clone(&link), 0x148, Arc::new(|| {}));
        assert!(remote.operational());
        drop(server);
        pump.join().unwrap();
        assert!(!remote.operational());
        assert!(Remote::hello(&link, 0x148).is_err());
    }

    /// A server that stops reading (N42): the client's requests fill the
    /// connection's buffers, and the write that the server does not take
    /// within ANSWER ends the connection instead of holding the client's
    /// thread. The client's reader sees the end, the drive is not
    /// operational, and the server is told the end after the bytes it
    /// had, so it releases the interface instead of waiting for the rest
    /// of a request half written.
    #[test]
    fn a_server_that_stops_reading() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap().to_string();
        let stream = connect(&address).unwrap();
        let (mut server, _) = listener.accept().unwrap();
        let reader = stream.try_clone().unwrap();
        let link = Link::new(Requests::new(stream).unwrap());
        let (pumped, (ended, end)) = (Arc::clone(&link), channel());
        std::thread::spawn(move || {
            pumped.pump(reader);
            let _ = ended.send(());
        });
        let mut remote = Remote::new(Arc::clone(&link), 0x148, Arc::new(|| {}));
        let track = Request::Execute {
            command: 0x05,
            chained: false,
            loops: false,
            count: 56_664,
            data: vec![0x5A; 56_664],
        };
        // On a thread of its own, so that a write held for good fails the
        // test instead of hanging it.
        let (done, sending) = channel();
        let sender = Arc::clone(&link);
        std::thread::spawn(move || {
            let mut sent = 0;
            while sender.send(&track) {
                sent += 1;
            }
            let _ = done.send(sent);
        });
        let sent = sending
            .recv_timeout(Duration::from_secs(60))
            .expect("a write the server does not take ends the connection");
        assert!(sent > 0);
        let reader_ended = || {
            end.recv_timeout(Duration::from_secs(10))
                .expect("the client's reader sees the connection's end");
        };
        // On Windows a read that waits is not ended by its own side's
        // shutdown, only by the server's end.
        if !cfg!(windows) {
            reader_ended();
        }
        // The server takes what was sent, then the connection's end.
        server
            .set_read_timeout(Some(Duration::from_secs(30)))
            .unwrap();
        let mut rest = Vec::new();
        server.read_to_end(&mut rest).unwrap();
        assert!(!rest.is_empty());
        drop(server);
        if cfg!(windows) {
            reader_ended();
        }
        assert!(!link.connected.load(Ordering::SeqCst));
        assert!(!remote.operational());
    }

    /// A server that takes a request and does not answer it within ANSWER
    /// (N42), at each place where the client waits for the answer: the
    /// client ends the connection, so that the server learns of it and
    /// releases the interface, and the drive is not operational. The
    /// answer that comes too late is none to the next request.
    #[test]
    fn a_server_that_does_not_answer() {
        const HOME: u8 = 0x1A;
        let answered = |status| Reply::Executed {
            status,
            moved: Vec::new(),
            deferred: None,
            elapsed: 0,
        };
        let check = END | unit::UNIT_CHECK;
        // What the client does, and the requests answered before.
        type Case = (&'static str, usize, fn(&mut Remote) -> u8, u8);
        let cases: [Case; 5] = [
            (
                "hello",
                0,
                |r| u8::from(Remote::hello(&r.link, 0x148).is_err()),
                1,
            ),
            (
                "the first command",
                0,
                |r| r.execute(HOME, &mut Args(vec![])),
                check,
            ),
            ("TEST I/O", 0, Device::busy_elsewhere, 0),
            (
                "the commit",
                1,
                |r| {
                    assert_eq!(r.execute(HOME, &mut Args(vec![])), END);
                    let status = r.commit().unwrap_or(0);
                    let mut sense = Args(vec![0xFF]);
                    assert_eq!(r.execute(0x04, &mut sense), END);
                    assert_eq!(sense.0, [INTERVENTION_REQUIRED]);
                    status
                },
                unit::UNIT_CHECK,
            ),
            (
                "a later command's halt",
                1,
                |r| {
                    assert_eq!(r.execute(HOME, &mut Args(vec![])), END);
                    assert_eq!(r.execute(HOME, &mut Args(vec![])), 0);
                    r.halt()
                },
                END,
            ),
        ];
        std::thread::scope(|all| {
            for (what, before, act, status) in cases {
                all.spawn(move || {
                    let (mut server, client) = pair();
                    let link = Link::new(Requests::new(client.try_clone().unwrap()).unwrap());
                    let pumped = Arc::clone(&link);
                    std::thread::spawn(move || pumped.pump(client));
                    let serving = std::thread::spawn(move || {
                        for _ in 0..before {
                            Request::read(&mut server).unwrap();
                            server.write_all(&answered(END).encode()).unwrap();
                        }
                        Request::read(&mut server).unwrap();
                        server
                            .set_read_timeout(Some(Duration::from_secs(10)))
                            .unwrap();
                        // The connection's end comes, and no request.
                        let end = server.read(&mut [0]);
                        let _ = server.write_all(&answered(END).encode());
                        end
                    });
                    let mut remote = Remote::new(Arc::clone(&link), 0x148, Arc::new(|| {}));
                    assert_eq!(act(&mut remote), status, "{what}");
                    assert!(!remote.operational(), "{what}");
                    let end = serving.join().unwrap();
                    assert!(matches!(end, Ok(0)), "{what}: {end:?}");
                    assert!(link.ready().is_none(), "{what}");
                });
            }
        });
    }

    /// A client connected to a server that answers each request well, and
    /// after `late` the one that comes `before` others.
    fn late(before: usize, late: Duration) -> Remote {
        let (mut server, client) = pair();
        let link = Link::new(Requests::new(client.try_clone().unwrap()).unwrap());
        let pumped = Arc::clone(&link);
        std::thread::spawn(move || pumped.pump(client));
        std::thread::spawn(move || {
            let mut n = 0;
            while let Ok(request) = Request::read(&mut server) {
                let reply = match request {
                    Request::Execute { .. } => Reply::Executed {
                        status: END,
                        moved: Vec::new(),
                        deferred: None,
                        elapsed: 0,
                    },
                    Request::Test => Reply::Tested { status: 0 },
                    Request::End { .. } => Reply::Ended { status: None },
                    _ => continue,
                };
                if n == before {
                    std::thread::sleep(late);
                }
                n += 1;
                if server.write_all(&reply.encode()).is_err() {
                    return;
                }
            }
        });
        Remote::new(link, 0x148, Arc::new(|| {}))
    }

    /// An answer that comes after two seconds (N42): while this CPC holds
    /// the drive reserved it is waited for, at a program's first command,
    /// TEST I/O, the ending and the halt of a later command, and the
    /// connection stays. Without a reservation, and after a release or a
    /// reset, the connection is given up after [`ANSWER`]; with one, after
    /// [`RESERVED_ANSWER`].
    #[test]
    fn a_reservation_makes_the_client_patient() {
        let run = |r: &mut Remote, command: u8| {
            assert_eq!(r.execute(command, &mut Args(vec![0; 24])), END);
            assert_eq!(r.commit(), None);
            r.chain_end();
        };
        let home = |r: &mut Remote| {
            r.execute(0x1A, &mut Args(vec![0; 5]));
        };
        let test = |r: &mut Remote| {
            r.busy_elsewhere();
        };
        let commit = |r: &mut Remote| {
            r.execute(0x1A, &mut Args(vec![0; 5]));
            r.commit();
        };
        let halt = |r: &mut Remote| {
            r.execute(0x1A, &mut Args(vec![0; 5]));
            assert_eq!(r.execute(0x1A, &mut Args(vec![0; 5])), 0);
            r.halt();
        };
        // The commands run before, each with its ending; whether a reset
        // follows them; what waits for the late answer, and the requests
        // it sends before that one.
        type Act<'a> = &'a (dyn Fn(&mut Remote) + Sync);
        type Case<'a> = (&'a [u8], bool, Act<'a>, usize);
        let held: [Case<'_>; 5] = [
            (&[0xB4], false, &home, 0),
            (&[0x14], false, &test, 0),
            (&[0xB4], false, &commit, 1),
            (&[0xB4], false, &halt, 1),
            (&[0x94, 0xB4, 0x1A], false, &home, 0),
        ];
        let free: [Case<'_>; 4] = [
            (&[], false, &home, 0),
            (&[0x1A], false, &test, 0),
            (&[0xB4, 0x94], false, &commit, 1),
            (&[0xB4], true, &home, 0),
        ];
        std::thread::scope(|all| {
            let try_one = |(first, reset, act, within): Case<'_>,
                           by: Duration,
                           gives_up: Option<Duration>| {
                let what = format!("{first:02X?} reset {reset} {by:?}");
                let mut r = late(2 * first.len() + within, by);
                for &command in first {
                    run(&mut r, command);
                }
                if reset {
                    r.reset();
                }
                let began = Instant::now();
                act(&mut r);
                let took = began.elapsed();
                assert!(took >= gives_up.unwrap_or(by), "{what}: {took:?}");
                assert_eq!(r.operational(), gives_up.is_none(), "{what}");
            };
            let two = Duration::from_secs(2);
            for case in held {
                all.spawn(move || try_one(case, two, None));
            }
            for case in free {
                all.spawn(move || try_one(case, two, Some(ANSWER)));
            }
            let never = Duration::from_secs(8);
            all.spawn(move || try_one(held[0], never, Some(RESERVED_ANSWER)));
        });
    }

    /// A system reset while the server's answer is outstanding, to a later
    /// command or to the program's ending, whether it has come already or
    /// comes after the reset: it is not taken for the answer to the next
    /// request, and the connection stays. The reset releases the
    /// reservation, as the server takes it after what was sent before.
    #[test]
    fn a_reset_makes_the_answers_outstanding_void() {
        const READ_HOME_ADDRESS: u8 = 0x1A;
        const SENSE_ID: u8 = 0xE4;
        let reserve = storage(&[ccw(0xB4, 0x2000, 0, 24)], &[]);
        let id = [0xFF, 0x38, 0x80, 0x01, 0x33, 0x50, 0x00];
        for ending in [false, true] {
            for come in [false, true] {
                let what = format!("ending {ending}, come {come}");
                let (cu, mut remote, _local, _end) = served_telling(quiet());
                assert_eq!(ended(program(&reserve, &mut remote)), END, "{what}");
                let held = || cu.device(0).busy_elsewhere() != 0;
                assert!(held(), "{what}");
                remote.execute(0x07, &mut Args(vec![0, 0, 0, 0, 0, 1]));
                let _ = remote.deferred();
                // The server cannot answer while its control unit is held.
                let unit = (!come).then(|| cu.device(0));
                if ending {
                    assert!(remote.commit_later(), "{what}");
                    remote.chain_end();
                } else {
                    let status = remote.execute(READ_HOME_ADDRESS, &mut Args(vec![0; 5]));
                    assert_eq!(status, 0, "{what}");
                }
                let link = Arc::clone(&remote.link);
                let queued = || link.replies.lock().unwrap().come.len();
                if come {
                    eventually("the answer", || queued() == 1);
                }
                remote.reset();
                assert_eq!(queued(), 0, "{what}");
                drop(unit);
                for _ in 0..2 {
                    let mut data = Args(vec![0; 7]);
                    assert_eq!(remote.execute(SENSE_ID, &mut data), END, "{what}");
                    assert_eq!(data.0, id, "{what}");
                    assert_eq!(remote.commit(), None, "{what}");
                    remote.chain_end();
                }
                assert!(!held(), "{what}");
                assert!(Arc::ptr_eq(&link, &remote.link) && remote.operational());
            }
        }
    }

    /// The connection ends while the program's ending waits for the
    /// server's writer: unit check, intervention required in the sense.
    #[test]
    fn the_end_of_the_connection_ends_the_wait_for_the_commit() {
        let (cu, mut remote, _local, end) = served_telling(quiet());
        remote.execute(0x07, &mut Args(vec![0, 0, 0, 0, 0, 1]));
        let unit = cu.device(0);
        assert!(remote.commit_later());
        remote.chain_end();
        assert_eq!(remote.committed(), None);
        end.shutdown(Shutdown::Both).unwrap();
        // Windows ends the reader's wait only when the server closes.
        drop(unit);
        eventually("the connection's end", || {
            !remote.link.connected.load(Ordering::SeqCst)
        });
        // On Windows the server's answer may come before its end.
        let committed = remote.committed().expect("no wait goes on");
        if !cfg!(windows) {
            assert_eq!(committed, Some(unit::UNIT_CHECK));
            let mut sense = Args(vec![0xFF]);
            assert_eq!(remote.execute(0x04, &mut sense), END);
            assert_eq!(sense.0, [INTERVENTION_REQUIRED]);
        }
    }

    /// A server that does not run: connecting fails at once, and the
    /// drive's first connection with it.
    #[test]
    fn a_server_that_does_not_run() {
        let address = format!("127.0.0.1:{}", crate::free_port::free_port());
        let began = Instant::now();
        assert!(connect(&address).is_err());
        assert!(began.elapsed() <= ANSWER + Duration::from_millis(500));
        assert!(connect("127.0.0.1").is_err());
    }

    /// The answer to `Hello`, a welcome or a refusal, signals nothing: a
    /// signal the client's I/O system counted as a command's answer would
    /// come before the server executed the command. The connection's end
    /// signals.
    #[test]
    fn the_answer_to_hello_signals_nothing() {
        let answers = [
            Reply::Welcome {
                image_type: 0x50,
                cylinders: 3,
                heads: 30,
            },
            Reply::FbaWelcome {
                device_type: 0x3370,
                blocks: 1000,
            },
            Reply::Refused("not served".into()),
        ];
        for answer in answers {
            let (server, client) = pair();
            let link = Link::new(Requests::new(client.try_clone().unwrap()).unwrap());
            let signals = Arc::new(AtomicUsize::new(0));
            let counted = Arc::clone(&signals);
            *link.signal.lock().unwrap() = Some(Arc::new(move || {
                counted.fetch_add(1, Ordering::SeqCst);
            }));
            let pumped = Arc::clone(&link);
            let pump = std::thread::spawn(move || pumped.pump(client));
            let expected = answer.clone();
            let serving = std::thread::spawn(move || {
                let mut s = server;
                assert!(matches!(Request::read(&mut s), Ok(Request::Hello { .. })));
                s.write_all(&answer.encode()).unwrap();
                s
            });
            let image = Remote::hello(&link, 0x148);
            match &expected {
                Reply::Refused(why) => assert_eq!(image, Err(why.clone())),
                _ => assert!(image.is_ok(), "{image:?}"),
            }
            // The connection ends once the answer was taken: its end
            // alone signals.
            drop(serving.join().unwrap());
            pump.join().unwrap();
            assert_eq!(signals.load(Ordering::SeqCst), 1, "{expected:?}");
        }
    }

    #[test]
    fn frames_round_trip() {
        let requests = [
            Request::Hello {
                version: VERSION,
                device: 0x153,
            },
            Request::Execute {
                command: 0x1D,
                chained: true,
                loops: false,
                count: 13,
                data: vec![1, 2, 3],
            },
            Request::Test,
            Request::End { later: true },
            Request::Reset,
        ];
        for r in requests {
            let f = r.encode();
            assert_eq!(Request::read(&mut f.as_slice()).unwrap(), r);
        }
        let replies = [
            Reply::Welcome {
                image_type: 0x30,
                cylinders: 411,
                heads: 19,
            },
            Reply::FbaWelcome {
                device_type: 0x3370,
                blocks: 558_000,
            },
            Reply::Refused("no".into()),
            Reply::Executed {
                status: 0x0C,
                moved: vec![
                    Moved::Fetch(8),
                    Moved::FetchUpTo(3),
                    Moved::Store(vec![9; 5]),
                ],
                deferred: Some((1234, 4)),
                elapsed: 77,
            },
            Reply::Tested { status: 0x50 },
            Reply::Tested { status: 0 },
            Reply::Ended { status: Some(2) },
            Reply::Ended { status: None },
            Reply::Owed { status: 0x04 },
            Reply::Owed { status: 0x24 },
        ];
        for r in replies {
            let f = r.encode();
            assert_eq!(Reply::read(&mut f.as_slice()).unwrap(), r);
        }
        // A frame too long or of no kind is refused.
        assert!(Reply::read(&mut [0, 0x10, 0, 0, 1].as_slice()).is_err());
        assert!(Request::read(&mut [0, 0, 0, 1, 0x77].as_slice()).is_err());
    }
}
