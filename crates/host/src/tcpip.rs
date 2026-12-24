//! The host side of X'75', the TCP/IP instruction of Hercules (D68): the
//! socket calls a guest's socket library (libc370's `dyn75`) makes, each
//! one function of the instruction's conversation, on the host's sockets.
//! No IBM manual exists; the interface is the one of Hercules (`tcpip.c`,
//! read as the specification by the maintainer's leave) with the
//! maintainer's fixes (SDL Hyperion: hyperion#864, hyperion#870,
//! hyperion#875, hyperion#885, hyperion#895), kept so that the guest
//! library runs unchanged.
//!
//! - Sockets are numbered 1 to 255 for the whole CPC, the lowest free
//!   first; the 256th gets EMFILE. Every socket fits SELECT's set of 256
//!   bits.
//! - Host sockets never block: a call that would wait answers -2 to a
//!   socket the guest has as blocking (its library waits and calls
//!   again) and -1 with EWOULDBLOCK to a non-blocking one, SEND too
//!   (hyperion#864). GETHOSTBYNAME waits for the host's resolver;
//!   GETHOSTBYADDR knows the host's hosts file and the loopback address
//!   only, as this side has no unsafe code for the resolver's reverse
//!   lookup.
//! - Errors are the values of Hercules' table, BSD's numbers; host errors
//!   are mapped by name, and one that is not in the table is EIO (5).
//! - A system reset closes every socket.
//! - IPv4 only, as the interface is.

use std::net::{Ipv4Addr, SocketAddr, ToSocketAddrs};
use std::sync::Mutex;

/// The highest socket number.
pub const SOCKETS: usize = 255;

/// The longest request or result: RECV takes no more, a request is
/// refused above it.
pub const MAX_LENGTH: usize = 1 << 20;

/// The function codes (the low byte of R7).
pub mod function {
    /// INITAPI.
    pub const INIT: u8 = 1;
    /// The error word of a socket.
    pub const SOCKET_ERROR: u8 = 2;
    /// The error word of the calls without a socket.
    pub const GENERAL_ERROR: u8 = 3;
    /// GETHOSTBYNAME: the first IPv4 address of a name.
    pub const HOST_BY_NAME: u8 = 4;
    /// SOCKET.
    pub const SOCKET: u8 = 5;
    /// BIND.
    pub const BIND: u8 = 6;
    /// CONNECT.
    pub const CONNECT: u8 = 7;
    /// LISTEN.
    pub const LISTEN: u8 = 8;
    /// ACCEPT.
    pub const ACCEPT: u8 = 9;
    /// SEND.
    pub const SEND: u8 = 10;
    /// RECV.
    pub const RECV: u8 = 11;
    /// CLOSE.
    pub const CLOSE: u8 = 12;
    /// EBCDIC to ASCII.
    pub const TO_ASCII: u8 = 13;
    /// ASCII to EBCDIC.
    pub const TO_EBCDIC: u8 = 14;
    /// IOCTL: FIONBIO (1) or FIONREAD.
    pub const IOCTL: u8 = 15;
    /// GETSOCKNAME.
    pub const SOCKET_NAME: u8 = 16;
    /// SELECT, in steps.
    pub const SELECT: u8 = 17;
    /// GETHOSTBYADDR: the name of an address.
    pub const HOST_BY_ADDRESS: u8 = 18;
    /// GETPEERNAME.
    pub const PEER_NAME: u8 = 19;
}

/// The error values given to the guest (Hercules' table, BSD's numbers).
pub mod errno {
    #![allow(missing_docs)]
    pub const EPERM: u32 = 1;
    pub const ENOENT: u32 = 2;
    pub const EINTR: u32 = 4;
    pub const EIO: u32 = 5;
    pub const EBADF: u32 = 9;
    pub const ENOMEM: u32 = 12;
    pub const EACCES: u32 = 13;
    pub const EFAULT: u32 = 14;
    pub const EINVAL: u32 = 22;
    pub const EMFILE: u32 = 24;
    pub const EPIPE: u32 = 32;
    pub const EWOULDBLOCK: u32 = 35;
    pub const EINPROGRESS: u32 = 36;
    pub const EALREADY: u32 = 37;
    pub const ENOTSOCK: u32 = 38;
    pub const EDESTADDRREQ: u32 = 39;
    pub const EMSGSIZE: u32 = 40;
    pub const EPROTOTYPE: u32 = 41;
    pub const ENOPROTOOPT: u32 = 42;
    pub const EPROTONOSUPPORT: u32 = 43;
    pub const ESOCKTNOSUPPORT: u32 = 44;
    pub const EOPNOTSUPP: u32 = 45;
    pub const EPFNOSUPPORT: u32 = 46;
    pub const EAFNOSUPPORT: u32 = 47;
    pub const EADDRINUSE: u32 = 48;
    pub const EADDRNOTAVAIL: u32 = 49;
    pub const ENETDOWN: u32 = 50;
    pub const ENETUNREACH: u32 = 51;
    pub const ENETRESET: u32 = 52;
    pub const ECONNABORTED: u32 = 53;
    pub const ECONNRESET: u32 = 54;
    pub const ENOBUFS: u32 = 55;
    pub const EISCONN: u32 = 56;
    pub const ENOTCONN: u32 = 57;
    pub const ESHUTDOWN: u32 = 58;
    pub const ETOOMANYREFS: u32 = 59;
    pub const ETIMEDOUT: u32 = 60;
    pub const ECONNREFUSED: u32 = 61;
    pub const ELOOP: u32 = 62;
    pub const ENAMETOOLONG: u32 = 63;
    pub const EHOSTDOWN: u32 = 64;
    pub const EHOSTUNREACH: u32 = 65;
    pub const ENOTEMPTY: u32 = 66;
    pub const EPROCLIM: u32 = 67;
    pub const EUSERS: u32 = 68;
    pub const EDQUOT: u32 = 69;
    pub const ESTALE: u32 = 70;
    pub const EREMOTE: u32 = 71;
}

/// The result of a call: R4 and the bytes for the guest.
pub type Answer = (u32, Vec<u8>);

/// -1 as R4 gives it.
const FAILED: u32 = u32::MAX;
/// -2: the call would wait, the guest's library calls again.
const WAIT: u32 = u32::MAX - 1;

/// The guest's family for IPv4, PF_INET.
const INET: u32 = 2;
/// The guest's socket types.
const STREAM: u32 = 1;
const DATAGRAM: u32 = 2;

/// EBCDIC to ASCII as the interface has it: IBM-1047 with Latin-1, but
/// EBCDIC X'15' is ASCII LF (X'0A') and X'25' is NEL (X'85').
pub const TO_ASCII: [u8; 256] = [
    0x00, 0x01, 0x02, 0x03, 0x9C, 0x09, 0x86, 0x7F, 0x97, 0x8D, 0x8E, 0x0B, 0x0C, 0x0D, 0x0E, 0x0F,
    0x10, 0x11, 0x12, 0x13, 0x9D, 0x0A, 0x08, 0x87, 0x18, 0x19, 0x92, 0x8F, 0x1C, 0x1D, 0x1E, 0x1F,
    0x80, 0x81, 0x82, 0x83, 0x84, 0x85, 0x17, 0x1B, 0x88, 0x89, 0x8A, 0x8B, 0x8C, 0x05, 0x06, 0x07,
    0x90, 0x91, 0x16, 0x93, 0x94, 0x95, 0x96, 0x04, 0x98, 0x99, 0x9A, 0x9B, 0x14, 0x15, 0x9E, 0x1A,
    0x20, 0xA0, 0xE2, 0xE4, 0xE0, 0xE1, 0xE3, 0xE5, 0xE7, 0xF1, 0xA2, 0x2E, 0x3C, 0x28, 0x2B, 0x7C,
    0x26, 0xE9, 0xEA, 0xEB, 0xE8, 0xED, 0xEE, 0xEF, 0xEC, 0xDF, 0x21, 0x24, 0x2A, 0x29, 0x3B, 0x5E,
    0x2D, 0x2F, 0xC2, 0xC4, 0xC0, 0xC1, 0xC3, 0xC5, 0xC7, 0xD1, 0xA6, 0x2C, 0x25, 0x5F, 0x3E, 0x3F,
    0xF8, 0xC9, 0xCA, 0xCB, 0xC8, 0xCD, 0xCE, 0xCF, 0xCC, 0x60, 0x3A, 0x23, 0x40, 0x27, 0x3D, 0x22,
    0xD8, 0x61, 0x62, 0x63, 0x64, 0x65, 0x66, 0x67, 0x68, 0x69, 0xAB, 0xBB, 0xF0, 0xFD, 0xFE, 0xB1,
    0xB0, 0x6A, 0x6B, 0x6C, 0x6D, 0x6E, 0x6F, 0x70, 0x71, 0x72, 0xAA, 0xBA, 0xE6, 0xB8, 0xC6, 0xA4,
    0xB5, 0x7E, 0x73, 0x74, 0x75, 0x76, 0x77, 0x78, 0x79, 0x7A, 0xA1, 0xBF, 0xD0, 0x5B, 0xDE, 0xAE,
    0xAC, 0xA3, 0xA5, 0xB7, 0xA9, 0xA7, 0xB6, 0xBC, 0xBD, 0xBE, 0xDD, 0xA8, 0xAF, 0x5D, 0xB4, 0xD7,
    0x7B, 0x41, 0x42, 0x43, 0x44, 0x45, 0x46, 0x47, 0x48, 0x49, 0xAD, 0xF4, 0xF6, 0xF2, 0xF3, 0xF5,
    0x7D, 0x4A, 0x4B, 0x4C, 0x4D, 0x4E, 0x4F, 0x50, 0x51, 0x52, 0xB9, 0xFB, 0xFC, 0xF9, 0xFA, 0xFF,
    0x5C, 0xF7, 0x53, 0x54, 0x55, 0x56, 0x57, 0x58, 0x59, 0x5A, 0xB2, 0xD4, 0xD6, 0xD2, 0xD3, 0xD5,
    0x30, 0x31, 0x32, 0x33, 0x34, 0x35, 0x36, 0x37, 0x38, 0x39, 0xB3, 0xDB, 0xDC, 0xD9, 0xDA, 0x9F,
];

/// ASCII to EBCDIC, the inverse of [`TO_ASCII`].
pub static TO_EBCDIC: [u8; 256] = {
    let mut t = [0u8; 256];
    let mut e = 0;
    while e < 256 {
        t[TO_ASCII[e] as usize] = e as u8;
        e += 1;
    }
    t
};

/// The steps of a SELECT, by the socket the guest names for it.
struct Select {
    /// The sets given: read, write, exception, by socket number.
    sets: [[bool; 256]; 3],
    /// The sets ready after the run.
    ready: [[bool; 256]; 3],
    /// The length of the guest's set, as given last.
    length: usize,
    /// A set named a socket that is not open.
    invalid: bool,
}

impl Default for Select {
    fn default() -> Self {
        Self {
            sets: [[false; 256]; 3],
            ready: [[false; 256]; 3],
            length: 0,
            invalid: false,
        }
    }
}

/// What a numbered socket is.
struct Socket {
    host: imp::Host,
    /// The guest has it as blocking (FIONBIO not set).
    blocking: bool,
    /// Its error word (function 2).
    error: u32,
    /// A CONNECT in progress.
    connecting: bool,
    select: Option<Box<Select>>,
}

impl Socket {
    fn new(host: imp::Host) -> Self {
        Self {
            host,
            blocking: true,
            error: 0,
            connecting: false,
            select: None,
        }
    }
}

struct Table {
    /// Index 0 unused: numbers 1 to 255.
    sockets: Vec<Option<Socket>>,
    /// The error word of the calls without a socket (function 3).
    general: u32,
}

impl Table {
    fn new() -> Self {
        Self {
            sockets: (0..=SOCKETS).map(|_| None).collect(),
            general: 0,
        }
    }

    fn free(&self) -> Option<usize> {
        (1..=SOCKETS).find(|&n| self.sockets[n].is_none())
    }

    fn get(&mut self, n: u32) -> Option<&mut Socket> {
        usize::try_from(n)
            .ok()
            .filter(|&n| (1..=SOCKETS).contains(&n))
            .and_then(|n| self.sockets[n].as_mut())
    }
}

/// The sockets of a CPC, for X'75'.
pub struct Sockets {
    table: Mutex<Table>,
    /// The address a BIND to INADDR_ANY binds instead (`[tcpip] bind`).
    bind: Option<Ipv4Addr>,
}

impl Sockets {
    /// No sockets; a BIND to INADDR_ANY binds `bind` if given, all
    /// host interfaces otherwise.
    pub fn new(bind: Option<Ipv4Addr>) -> Self {
        Self {
            table: Mutex::new(Table::new()),
            bind,
        }
    }

    /// A system reset: every socket closed, the error words and the
    /// SELECT steps gone.
    pub fn reset(&self) {
        *self.table.lock().unwrap() = Table::new();
    }

    /// One call: the function code (R7: the function in its low byte, a
    /// socket in its high half for BIND, CONNECT, IOCTL and SELECT), the
    /// arguments (R8, R9) and the request's bytes.
    pub fn call(&self, function: u32, aux1: u32, aux2: u32, request: &[u8]) -> Answer {
        let socket = function >> 16;
        match function as u8 {
            function::INIT => (0, Vec::new()),
            function::HOST_BY_NAME => self.host_by_name(request),
            function::HOST_BY_ADDRESS => self.host_by_address(aux1),
            function::TO_ASCII => translate(request, &TO_ASCII),
            function::TO_EBCDIC => translate(request, &TO_EBCDIC),
            _ => {
                let mut t = self.table.lock().unwrap();
                match function as u8 {
                    function::SOCKET_ERROR => match t.get(aux1) {
                        Some(s) => (s.error, Vec::new()),
                        None => (errno::ENOTSOCK, Vec::new()),
                    },
                    function::GENERAL_ERROR => (t.general, Vec::new()),
                    function::SOCKET => socket_call(&mut t, aux1, aux2),
                    function::BIND => self.bind_call(&mut t, socket, aux1, aux2),
                    function::CONNECT => connect(&mut t, socket, aux1, aux2),
                    function::LISTEN => listen(&mut t, aux1, aux2),
                    function::ACCEPT => accept(&mut t, aux1),
                    function::SEND => send(&mut t, aux1, request),
                    function::RECV => recv(&mut t, aux1, aux2),
                    function::CLOSE => {
                        if let Ok(n) = usize::try_from(aux1)
                            && (1..=SOCKETS).contains(&n)
                        {
                            t.sockets[n] = None;
                        }
                        (0, Vec::new())
                    }
                    function::IOCTL => ioctl(&mut t, socket, aux1, aux2),
                    function::SOCKET_NAME => name(&mut t, aux1, false),
                    function::PEER_NAME => name(&mut t, aux1, true),
                    function::SELECT => select(&mut t, socket, aux1, aux2, request),
                    _ => (0, Vec::new()),
                }
            }
        }
    }

    /// The first IPv4 address of a name: EBCDIC, to its first blank or
    /// X'00'; as an integer, 0 if there is none.
    fn host_by_name(&self, request: &[u8]) -> Answer {
        let name: String = request
            .iter()
            .take_while(|&&b| b != 0)
            .map(|&b| TO_ASCII[usize::from(b)])
            .take_while(|&b| b != b' ')
            .map(char::from)
            .collect();
        let first = (name.as_str(), 0).to_socket_addrs().ok().and_then(|mut a| {
            a.find_map(|a| match a {
                SocketAddr::V4(v4) => Some(*v4.ip()),
                SocketAddr::V6(_) => None,
            })
        });
        match first {
            Some(ip) => (u32::from(ip), Vec::new()),
            None => {
                self.table.lock().unwrap().general = errno::EHOSTUNREACH;
                (0, Vec::new())
            }
        }
    }

    /// The name of an IPv4 address, in EBCDIC; its length, 0 if there is
    /// none.
    fn host_by_address(&self, address: u32) -> Answer {
        match imp::name_of(Ipv4Addr::from(address)) {
            Some(name) if !name.is_empty() => (
                name.len() as u32,
                name.bytes().map(|b| TO_EBCDIC[usize::from(b)]).collect(),
            ),
            _ => {
                self.table.lock().unwrap().general = errno::EHOSTUNREACH;
                (0, Vec::new())
            }
        }
    }

    fn bind_call(&self, t: &mut Table, n: u32, address: u32, family_port: u32) -> Answer {
        let bind = self.bind;
        let Some(s) = t.get(n) else {
            return (FAILED, Vec::new());
        };
        if (family_port >> 16) & 0xFF != INET {
            s.error = errno::EAFNOSUPPORT;
            return (FAILED, Vec::new());
        }
        let ip = match (address, bind) {
            (0, Some(ip)) => ip,
            _ => Ipv4Addr::from(address),
        };
        match s.host.bind(ip, family_port as u16) {
            Ok(()) => (0, Vec::new()),
            Err(e) => {
                s.error = e;
                (FAILED, Vec::new())
            }
        }
    }
}

impl ferrite_arch_s370::SocketCalls for Sockets {
    fn call(&self, function: u32, aux1: u32, aux2: u32, request: &[u8]) -> (u32, Vec<u8>) {
        Sockets::call(self, function, aux1, aux2, request)
    }

    fn reset(&self) {
        Sockets::reset(self);
    }
}

fn translate(request: &[u8], table: &[u8; 256]) -> Answer {
    let out: Vec<u8> = request.iter().map(|&b| table[usize::from(b)]).collect();
    (out.len() as u32, out)
}

/// A socket address as the guest has it: the family X'0002', the port and
/// the address in network order, eight bytes of zeros.
pub fn guest_address(ip: Ipv4Addr, port: u16) -> Vec<u8> {
    let mut v = vec![0, INET as u8];
    v.extend_from_slice(&port.to_be_bytes());
    v.extend_from_slice(&ip.octets());
    v.extend_from_slice(&[0; 8]);
    v
}

fn socket_call(t: &mut Table, family_type: u32, protocol: u32) -> Answer {
    let Some(n) = t.free() else {
        t.general = errno::EMFILE;
        return (FAILED, Vec::new());
    };
    if family_type >> 16 != INET {
        t.general = errno::EAFNOSUPPORT;
        return (FAILED, Vec::new());
    }
    let stream = match family_type & 0xFFFF {
        STREAM => true,
        DATAGRAM => false,
        _ => {
            t.general = errno::ESOCKTNOSUPPORT;
            return (FAILED, Vec::new());
        }
    };
    match imp::Host::new(stream, protocol) {
        Ok(host) => {
            t.sockets[n] = Some(Socket::new(host));
            (n as u32, Vec::new())
        }
        Err(e) => {
            t.general = e;
            (FAILED, Vec::new())
        }
    }
}

/// -2 for a blocking guest socket, else -1 with `error`.
fn would_wait(s: &mut Socket, error: u32) -> Answer {
    if s.blocking {
        (WAIT, Vec::new())
    } else {
        s.error = error;
        (FAILED, Vec::new())
    }
}

fn failed(s: &mut Socket, error: u32) -> Answer {
    s.error = error;
    (FAILED, Vec::new())
}

fn connect(t: &mut Table, n: u32, address: u32, family_port: u32) -> Answer {
    let Some(s) = t.get(n) else {
        return (FAILED, Vec::new());
    };
    if s.connecting {
        // In progress: done when the socket can be written, with the
        // error the connection ended with, if any.
        return match s.host.ready(false, true, false) {
            Ok((_, false, _)) => would_wait(s, errno::EALREADY),
            Ok(_) => {
                s.connecting = false;
                match s.host.pending_error() {
                    0 => (0, Vec::new()),
                    e => failed(s, e),
                }
            }
            Err(e) => {
                s.connecting = false;
                failed(s, e)
            }
        };
    }
    if (family_port >> 16) & 0xFF != INET {
        return failed(s, errno::EAFNOSUPPORT);
    }
    match s.host.connect(Ipv4Addr::from(address), family_port as u16) {
        Ok(()) => (0, Vec::new()),
        Err(errno::EISCONN) => (0, Vec::new()),
        Err(errno::EINPROGRESS | errno::EWOULDBLOCK | errno::EALREADY) => {
            s.connecting = true;
            would_wait(s, errno::EINPROGRESS)
        }
        Err(e) => failed(s, e),
    }
}

fn listen(t: &mut Table, n: u32, backlog: u32) -> Answer {
    let Some(s) = t.get(n) else {
        return (FAILED, Vec::new());
    };
    match s.host.listen(backlog) {
        Ok(()) => (0, Vec::new()),
        Err(e) => failed(s, e),
    }
}

fn accept(t: &mut Table, n: u32) -> Answer {
    let free = t.free();
    let Some(s) = t.get(n) else {
        return (FAILED, Vec::new());
    };
    let Some(free) = free else {
        return failed(s, errno::EMFILE);
    };
    match s.host.accept() {
        Ok((host, ip, port)) => {
            t.sockets[free] = Some(Socket::new(host));
            (free as u32, guest_address(ip, port))
        }
        Err(errno::EWOULDBLOCK) => would_wait(s, errno::EWOULDBLOCK),
        Err(e) => failed(s, e),
    }
}

fn send(t: &mut Table, n: u32, data: &[u8]) -> Answer {
    let Some(s) = t.get(n) else {
        return (FAILED, Vec::new());
    };
    match s.host.send(data) {
        Ok(sent) => (sent as u32, Vec::new()),
        Err(errno::EWOULDBLOCK) => would_wait(s, errno::EWOULDBLOCK),
        Err(e) => failed(s, e),
    }
}

fn recv(t: &mut Table, n: u32, count: u32) -> Answer {
    let Some(s) = t.get(n) else {
        return (FAILED, Vec::new());
    };
    let mut buf = vec![0u8; (count as usize).min(MAX_LENGTH)];
    match s.host.recv(&mut buf) {
        Ok(got) => {
            buf.truncate(got);
            (got as u32, buf)
        }
        Err(errno::EWOULDBLOCK) => would_wait(s, errno::EWOULDBLOCK),
        Err(e) => failed(s, e),
    }
}

fn ioctl(t: &mut Table, n: u32, command: u32, value: u32) -> Answer {
    let Some(s) = t.get(n) else {
        return (FAILED, Vec::new());
    };
    // FIONBIO is 1 in the interface; any other command is FIONREAD.
    if command == 1 {
        s.blocking = value == 0;
        return (0, Vec::new());
    }
    match s.host.readable() {
        Ok(bytes) => (bytes, Vec::new()),
        Err(e) => failed(s, e),
    }
}

fn name(t: &mut Table, n: u32, peer: bool) -> Answer {
    let Some(s) = t.get(n) else {
        return (FAILED, Vec::new());
    };
    match s.host.name(peer) {
        Ok((ip, port)) => (0, guest_address(ip, port)),
        Err(e) => failed(s, e),
    }
}

/// SELECT in steps on the socket `n` (R7's high half; the guest names its
/// highest): 0 starts, 1 to 3 give the read, write and exception sets, 4
/// runs, 5 to 7 return the sets ready, 8 ends. A set is the guest's
/// fd_set: words in big-endian order, socket i the bit 2**(i mod 32) of
/// word i/32; `count` is the number of sockets it covers (R9).
fn select(t: &mut Table, n: u32, step: u32, count: u32, request: &[u8]) -> Answer {
    let count = (count as usize).min(MAX_LENGTH);
    let Some(m) = t.get(n).map(|_| n as usize) else {
        return (FAILED, Vec::new());
    };
    let step = step & 0xFF;
    match step {
        0 => {
            t.sockets[m].as_mut().unwrap().select = Some(Box::default());
            return (0, Vec::new());
        }
        8 => {
            t.sockets[m].as_mut().unwrap().select = None;
            return (0, Vec::new());
        }
        // Without a start (hyperion#875).
        1..=7 if t.sockets[m].as_ref().unwrap().select.is_none() => {
            return (FAILED, Vec::new());
        }
        _ => {}
    }
    let open: Vec<bool> = t.sockets.iter().map(Option::is_some).collect();
    match step {
        1..=3 => {
            let sel = t.sockets[m].as_mut().unwrap().select.as_mut().unwrap();
            sel.length = request.len();
            for i in 0..count.min(request.len() * 8) {
                if bit(request, i) {
                    if i == 0 || !open.get(i).copied().unwrap_or(false) {
                        sel.invalid = true;
                    } else {
                        sel.sets[step as usize - 1][i] = true;
                    }
                }
            }
            (0, Vec::new())
        }
        4 => {
            let (sets, invalid) = {
                let sel = t.sockets[m].as_ref().unwrap().select.as_ref().unwrap();
                (sel.sets, sel.invalid)
            };
            if invalid {
                return failed(t.sockets[m].as_mut().unwrap(), errno::ENOTSOCK);
            }
            // The sockets of the sets, asked without waiting.
            let mut ready = [[false; 256]; 3];
            let mut total = 0u32;
            for i in 1..=SOCKETS {
                let want = [sets[0][i], sets[1][i], sets[2][i]];
                let Some(socket) = t.sockets[i].as_ref() else {
                    continue;
                };
                if !want.iter().any(|&w| w) {
                    continue;
                }
                let got = socket
                    .host
                    .ready(want[0], want[1], want[2])
                    .map_or([want[0], want[1], false], |(r, w, e)| [r, w, e]);
                for k in 0..3 {
                    if want[k] && got[k] {
                        ready[k][i] = true;
                        total += 1;
                    }
                }
            }
            t.sockets[m]
                .as_mut()
                .unwrap()
                .select
                .as_mut()
                .unwrap()
                .ready = ready;
            if total == 0 {
                (WAIT, Vec::new())
            } else {
                (total, Vec::new())
            }
        }
        5..=7 => {
            let sel = t.sockets[m].as_ref().unwrap().select.as_ref().unwrap();
            let mut out = vec![0u8; sel.length];
            let ready = &sel.ready[step as usize - 5];
            for (i, &r) in ready.iter().enumerate().take(count.min(sel.length * 8)) {
                if open.get(i).copied().unwrap_or(false) && r {
                    set_bit(&mut out, i);
                }
            }
            (0, out)
        }
        _ => (0, Vec::new()),
    }
}

/// Socket i of a guest's set: the bit 2**(i mod 32) of the big-endian
/// word i/32.
fn bit(set: &[u8], i: usize) -> bool {
    let byte = (i / 32) * 4 + 3 - (i % 32) / 8;
    set.get(byte).is_some_and(|b| b & (1 << (i % 8)) != 0)
}

fn set_bit(set: &mut [u8], i: usize) {
    let byte = (i / 32) * 4 + 3 - (i % 32) / 8;
    if let Some(b) = set.get_mut(byte) {
        *b |= 1 << (i % 8);
    }
}

mod imp {
    //! The host's sockets, by rustix (no unsafe code here), which has
    //! Winsock's as well. On Windows socket2 makes them, and a few calls
    //! answer otherwise than on Unix; the guest sees Unix' answers on
    //! both.

    use super::errno;
    use rustix::event::{PollFd, PollFlags, Timespec, poll};
    use rustix::fd::OwnedFd;
    use rustix::io::Errno;
    use rustix::net::{RecvFlags, SendFlags, SocketFlags, sockopt};
    use std::cell::Cell;
    use std::net::{Ipv4Addr, SocketAddrV4};

    /// A host socket, always non-blocking.
    pub struct Host {
        fd: OwnedFd,
        stream: bool,
        /// The error of a connection that failed, which [`Host::ready`]
        /// found and [`Host::pending_error`] has not told yet; 0 if none.
        failed: Cell<u32>,
    }

    /// A host error by its name: Hercules' table, BSD's numbers; EIO for
    /// any other.
    pub fn map(e: Errno) -> u32 {
        use errno::*;
        let table: &[(Errno, u32)] = &[
            #[cfg(unix)]
            (Errno::PERM, EPERM),
            #[cfg(unix)]
            (Errno::NOENT, ENOENT),
            (Errno::INTR, EINTR),
            #[cfg(unix)]
            (Errno::IO, EIO),
            (Errno::BADF, EBADF),
            #[cfg(unix)]
            (Errno::NOMEM, ENOMEM),
            (Errno::ACCESS, EACCES),
            (Errno::FAULT, EFAULT),
            (Errno::INVAL, EINVAL),
            (Errno::MFILE, EMFILE),
            #[cfg(unix)]
            (Errno::PIPE, EPIPE),
            (Errno::AGAIN, EWOULDBLOCK),
            (Errno::WOULDBLOCK, EWOULDBLOCK),
            (Errno::INPROGRESS, EINPROGRESS),
            (Errno::ALREADY, EALREADY),
            (Errno::NOTSOCK, ENOTSOCK),
            (Errno::DESTADDRREQ, EDESTADDRREQ),
            (Errno::MSGSIZE, EMSGSIZE),
            (Errno::PROTOTYPE, EPROTOTYPE),
            (Errno::NOPROTOOPT, ENOPROTOOPT),
            (Errno::PROTONOSUPPORT, EPROTONOSUPPORT),
            (Errno::SOCKTNOSUPPORT, ESOCKTNOSUPPORT),
            (Errno::OPNOTSUPP, EOPNOTSUPP),
            (Errno::PFNOSUPPORT, EPFNOSUPPORT),
            (Errno::AFNOSUPPORT, EAFNOSUPPORT),
            (Errno::ADDRINUSE, EADDRINUSE),
            (Errno::ADDRNOTAVAIL, EADDRNOTAVAIL),
            (Errno::NETDOWN, ENETDOWN),
            (Errno::NETUNREACH, ENETUNREACH),
            (Errno::NETRESET, ENETRESET),
            (Errno::CONNABORTED, ECONNABORTED),
            (Errno::CONNRESET, ECONNRESET),
            (Errno::NOBUFS, ENOBUFS),
            (Errno::ISCONN, EISCONN),
            (Errno::NOTCONN, ENOTCONN),
            (Errno::SHUTDOWN, ESHUTDOWN),
            (Errno::TOOMANYREFS, ETOOMANYREFS),
            (Errno::TIMEDOUT, ETIMEDOUT),
            (Errno::CONNREFUSED, ECONNREFUSED),
            (Errno::LOOP, ELOOP),
            (Errno::NAMETOOLONG, ENAMETOOLONG),
            (Errno::HOSTDOWN, EHOSTDOWN),
            (Errno::HOSTUNREACH, EHOSTUNREACH),
            (Errno::NOTEMPTY, ENOTEMPTY),
            #[cfg(not(any(target_os = "linux", target_os = "android", windows)))]
            (Errno::PROCLIM, EPROCLIM),
            (Errno::USERS, EUSERS),
            (Errno::DQUOT, EDQUOT),
            (Errno::STALE, ESTALE),
            (Errno::REMOTE, EREMOTE),
        ];
        table
            .iter()
            .find(|(host, _)| *host == e)
            .map_or(EIO, |&(_, guest)| guest)
    }

    fn mapped<T>(r: rustix::io::Result<T>) -> Result<T, u32> {
        r.map_err(map)
    }

    /// [`mapped`] for a call of socket2.
    #[cfg(windows)]
    fn named<T>(r: std::io::Result<T>) -> Result<T, u32> {
        r.map_err(|e| {
            e.raw_os_error()
                .map_or(errno::EIO, |code| map(Errno::from_raw_os_error(code)))
        })
    }

    /// Non-blocking, closed on exec (on Windows: not inherited by child
    /// processes, one accepted neither), no SIGPIPE, which Windows has
    /// not.
    fn prepare(fd: &OwnedFd) -> Result<(), u32> {
        mapped(rustix::io::ioctl_fionbio(fd, true))?;
        #[cfg(unix)]
        mapped(rustix::io::fcntl_setfd(fd, rustix::io::FdFlags::CLOEXEC))?;
        #[cfg(windows)]
        named(socket2::SockRef::from(fd).set_no_inherit(true))?;
        #[cfg(any(
            target_os = "macos",
            target_os = "ios",
            target_os = "freebsd",
            target_os = "netbsd",
            target_os = "dragonfly"
        ))]
        mapped(sockopt::set_socket_nosigpipe(fd, true))?;
        Ok(())
    }

    #[cfg(any(target_os = "linux", target_os = "android"))]
    const NO_SIGNAL: SendFlags = SendFlags::NOSIGNAL;
    #[cfg(not(any(target_os = "linux", target_os = "android")))]
    const NO_SIGNAL: SendFlags = SendFlags::empty();

    /// Data to read, as [`Host::ready`] asks for it. Windows' `IN` has
    /// the urgent data in it.
    #[cfg(unix)]
    const READ: PollFlags = PollFlags::IN;
    #[cfg(windows)]
    const READ: PollFlags = PollFlags::RDNORM;
    /// Exceptional data. Windows refuses to be asked for `PRI`.
    #[cfg(unix)]
    const URGENT: PollFlags = PollFlags::PRI;
    #[cfg(windows)]
    const URGENT: PollFlags = PollFlags::RDBAND;

    #[cfg(unix)]
    fn socket(stream: bool, protocol: u32) -> Result<OwnedFd, u32> {
        use rustix::net::{AddressFamily, Protocol, SocketType};
        let kind = if stream {
            SocketType::STREAM
        } else {
            SocketType::DGRAM
        };
        let protocol = std::num::NonZeroU32::new(protocol).map(Protocol::from_raw);
        mapped(rustix::net::socket_with(
            AddressFamily::INET,
            kind,
            SocketFlags::empty(),
            protocol,
        ))
    }

    /// By socket2, which starts Winsock: rustix leaves that to its caller.
    #[cfg(windows)]
    fn socket(stream: bool, protocol: u32) -> Result<OwnedFd, u32> {
        use socket2::{Domain, Protocol, Socket, Type};
        let kind = if stream { Type::STREAM } else { Type::DGRAM };
        let protocol = match i32::try_from(protocol) {
            Ok(0) => None,
            Ok(n) => Some(Protocol::from(n)),
            Err(_) => return Err(errno::EPROTONOSUPPORT),
        };
        named(Socket::new(Domain::IPV4, kind, protocol)).map(OwnedFd::from)
    }

    impl Host {
        /// A stream or datagram IPv4 socket.
        pub fn new(stream: bool, protocol: u32) -> Result<Self, u32> {
            let fd = socket(stream, protocol)?;
            prepare(&fd)?;
            Ok(Self {
                fd,
                stream,
                failed: Cell::new(0),
            })
        }

        /// With SO_REUSEADDR on Unix, so that a server can be started
        /// again while connections of its last run are in TIME_WAIT. Not
        /// on Windows, which hinders no such server, and where the option
        /// would let two programs have one port at the same time.
        pub fn bind(&self, ip: Ipv4Addr, port: u16) -> Result<(), u32> {
            if cfg!(unix) && self.stream {
                // hyperion#870; a failure is not the guest's.
                let _ = sockopt::set_socket_reuseaddr(&self.fd, true);
            }
            mapped(rustix::net::bind(&self.fd, &SocketAddrV4::new(ip, port)))
        }

        /// Never waits: Windows takes 2 s to tell of a port where nobody
        /// listens, which [`Self::ready`] shows once it is known.
        pub fn connect(&self, ip: Ipv4Addr, port: u16) -> Result<(), u32> {
            mapped(rustix::net::connect(&self.fd, &SocketAddrV4::new(ip, port)))
        }

        /// The error a connection in progress ended with, 0 if none.
        pub fn pending_error(&self) -> u32 {
            let failed = self.failed.take();
            if failed != 0 {
                return failed;
            }
            match sockopt::socket_error(&self.fd) {
                Ok(Ok(())) => 0,
                Ok(Err(e)) | Err(e) => map(e),
            }
        }

        pub fn listen(&self, backlog: u32) -> Result<(), u32> {
            // SOMAXCONN for 0, as Hercules has it; the host caps the rest.
            let backlog = match backlog {
                0 => i32::MAX,
                n => i32::try_from(n).unwrap_or(i32::MAX),
            };
            mapped(rustix::net::listen(&self.fd, backlog))
        }

        pub fn accept(&self) -> Result<(Host, Ipv4Addr, u16), u32> {
            let (fd, from) = mapped(rustix::net::acceptfrom_with(&self.fd, SocketFlags::empty()))?;
            prepare(&fd)?;
            let peer = from
                .and_then(|a| SocketAddrV4::try_from(a).ok())
                .unwrap_or(SocketAddrV4::new(Ipv4Addr::UNSPECIFIED, 0));
            let host = Host {
                fd,
                stream: true,
                failed: Cell::new(0),
            };
            Ok((host, *peer.ip(), peer.port()))
        }

        pub fn send(&self, data: &[u8]) -> Result<usize, u32> {
            mapped(rustix::net::send(&self.fd, data, NO_SIGNAL))
        }

        pub fn recv(&self, buf: &mut [u8]) -> Result<usize, u32> {
            match rustix::net::recv(&self.fd, &mut *buf, RecvFlags::empty()) {
                // A datagram longer than `buf`: its first bytes are there
                // and the rest is lost, which Windows tells as an error.
                Err(Errno::MSGSIZE) if cfg!(windows) && !self.stream => Ok(buf.len()),
                got => mapped(got).map(|(got, _)| got),
            }
        }

        /// The bytes that can be read at once (FIONREAD).
        pub fn readable(&self) -> Result<u32, u32> {
            mapped(rustix::io::ioctl_fionread(&self.fd)).map(|n| n.min(u64::from(u32::MAX)) as u32)
        }

        pub fn name(&self, peer: bool) -> Result<(Ipv4Addr, u16), u32> {
            let a = if peer {
                mapped(rustix::net::getpeername(&self.fd))?
            } else {
                match rustix::net::getsockname(&self.fd) {
                    // Not bound: no address and no port, which Windows
                    // tells as an error.
                    Err(Errno::INVAL) if cfg!(windows) => {
                        return Ok((Ipv4Addr::UNSPECIFIED, 0));
                    }
                    own => Some(mapped(own)?),
                }
            };
            let a = a
                .and_then(|a| SocketAddrV4::try_from(a).ok())
                .ok_or(errno::EAFNOSUPPORT)?;
            Ok((*a.ip(), a.port()))
        }

        /// Whether it can be read, written or has exceptional data now,
        /// for the conditions asked (as select(2) counts: an end of file
        /// or an error is readable, a hang-up writable).
        pub fn ready(
            &self,
            read: bool,
            write: bool,
            except: bool,
        ) -> Result<(bool, bool, bool), u32> {
            let mut events = PollFlags::empty();
            if read {
                events |= READ;
            }
            if write {
                events |= PollFlags::OUT;
            }
            if except {
                events |= URGENT;
            }
            let mut fds = [PollFd::new(&self.fd, events)];
            mapped(poll(&mut fds, Some(&Timespec::default())))?;
            let r = fds[0].revents();
            let mut trouble = r.intersects(PollFlags::ERR | PollFlags::HUP);
            // The poll of a Windows before Windows 10, version 2004, says
            // nothing of a connection that failed: its error does, once,
            // so it is kept for `pending_error`.
            if cfg!(windows) && write && r.is_empty() {
                self.failed.set(self.pending_error());
                trouble = self.failed.get() != 0;
            }
            Ok((
                read && (r.contains(READ) || trouble),
                write && (r.contains(PollFlags::OUT) || trouble),
                except && r.contains(URGENT),
            ))
        }
    }

    fn hosts_file() -> std::path::PathBuf {
        if cfg!(windows) {
            let system = std::env::var_os("SystemRoot").unwrap_or_else(|| r"C:\Windows".into());
            std::path::Path::new(&system).join(r"System32\drivers\etc\hosts")
        } else {
            "/etc/hosts".into()
        }
    }

    /// The name of an address: the host's hosts file only (no reverse
    /// lookup of the resolver without unsafe code here); `localhost` for
    /// the loopback addresses.
    pub fn name_of(ip: Ipv4Addr) -> Option<String> {
        if let Ok(hosts) = std::fs::read_to_string(hosts_file()) {
            for line in hosts.lines() {
                let line = line.split('#').next().unwrap_or("");
                let mut words = line.split_whitespace();
                if words.next().and_then(|a| a.parse::<Ipv4Addr>().ok()) == Some(ip)
                    && let Some(name) = words.next()
                {
                    return Some(name.to_string());
                }
            }
        }
        ip.is_loopback().then(|| "localhost".to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Read;
    use std::time::{Duration, Instant};

    const NEG1: u32 = u32::MAX;
    const NEG2: u32 = u32::MAX - 1;
    const STREAM_SOCKET: u32 = INET << 16 | STREAM;
    const LOOPBACK: u32 = 0x7F00_0001;

    /// Calls again while the answer is -2, as the guest's library does.
    fn until_done(s: &Sockets, f: u32, a1: u32, a2: u32, req: &[u8]) -> Answer {
        let end = Instant::now() + Duration::from_secs(10);
        loop {
            let a = s.call(f, a1, a2, req);
            if a.0 != NEG2 || Instant::now() > end {
                return a;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    fn f(code: u8, socket: u32) -> u32 {
        socket << 16 | u32::from(code)
    }

    #[test]
    fn numbers_lowest_first_to_255() {
        let s = Sockets::new(None);
        let socket = |s: &Sockets| s.call(f(function::SOCKET, 0), STREAM_SOCKET, 0, &[]).0;
        assert_eq!(socket(&s), 1);
        assert_eq!(socket(&s), 2);
        assert_eq!(s.call(f(function::CLOSE, 0), 1, 0, &[]).0, 0);
        assert_eq!(socket(&s), 1);
        // Not a socket: -1, its error word ENOTSOCK.
        assert_eq!(s.call(f(function::LISTEN, 0), 7, 0, &[]).0, NEG1);
        assert_eq!(
            s.call(f(function::SOCKET_ERROR, 0), 7, 0, &[]).0,
            errno::ENOTSOCK
        );
        assert_eq!(
            s.call(f(function::SOCKET_ERROR, 0), 0, 0, &[]).0,
            errno::ENOTSOCK
        );
        // IPv4 stream and datagram sockets only.
        assert_eq!(
            s.call(f(function::SOCKET, 0), 10 << 16 | STREAM, 0, &[]).0,
            NEG1
        );
        assert_eq!(
            s.call(f(function::GENERAL_ERROR, 0), 0, 0, &[]).0,
            errno::EAFNOSUPPORT
        );
        assert_eq!(
            s.call(f(function::SOCKET, 0), INET << 16 | 3, 0, &[]).0,
            NEG1
        );
        assert_eq!(
            s.call(f(function::GENERAL_ERROR, 0), 0, 0, &[]).0,
            errno::ESOCKTNOSUPPORT
        );
        assert_eq!(
            s.call(f(function::SOCKET, 0), INET << 16 | DATAGRAM, 0, &[])
                .0,
            3
        );
        // Up to 255, then EMFILE.
        for n in 4..=255 {
            assert_eq!(socket(&s), n);
        }
        assert_eq!(socket(&s), NEG1);
        assert_eq!(
            s.call(f(function::GENERAL_ERROR, 0), 0, 0, &[]).0,
            errno::EMFILE
        );
        // A reset closes them all.
        s.reset();
        assert_eq!(socket(&s), 1);
        assert_eq!(s.call(f(function::GENERAL_ERROR, 0), 0, 0, &[]).0, 0);
    }

    #[test]
    fn a_server_and_a_client() {
        let s = Sockets::new(None);
        let server = s.call(f(function::SOCKET, 0), STREAM_SOCKET, 0, &[]).0;
        assert_eq!(
            s.call(f(function::BIND, server), LOOPBACK, INET << 16, &[])
                .0,
            0
        );
        assert_eq!(s.call(f(function::LISTEN, 0), server, 0, &[]).0, 0);
        let (rc, name) = s.call(f(function::SOCKET_NAME, 0), server, 0, &[]);
        assert_eq!(rc, 0);
        assert_eq!(&name[..2], [0, 2]);
        assert_eq!(&name[4..8], [127, 0, 0, 1]);
        assert_eq!(&name[8..], [0; 8]);
        let port = u32::from(u16::from_be_bytes([name[2], name[3]]));
        // Nothing to accept: -2 for a blocking socket.
        assert_eq!(s.call(f(function::ACCEPT, 0), server, 0, &[]).0, NEG2);
        let client = s.call(f(function::SOCKET, 0), STREAM_SOCKET, 0, &[]).0;
        let rc = until_done(
            &s,
            f(function::CONNECT, client),
            LOOPBACK,
            INET << 16 | port,
            &[],
        )
        .0;
        assert_eq!(rc, 0);
        let (accepted, peer) = until_done(&s, f(function::ACCEPT, 0), server, 0, &[]);
        assert_eq!(accepted, client + 1);
        assert_eq!(&peer[..2], [0, 2]);
        assert_eq!(&peer[4..8], [127, 0, 0, 1]);
        let (rc, peer_name) = s.call(f(function::PEER_NAME, 0), client, 0, &[]);
        assert_eq!((rc, peer_name), (0, name.clone()));
        // Nothing to read yet: -2; non-blocking (FIONBIO): -1, EWOULDBLOCK.
        assert_eq!(s.call(f(function::RECV, 0), accepted, 16, &[]).0, NEG2);
        assert_eq!(s.call(f(function::IOCTL, accepted), 1, 1, &[]).0, 0);
        assert_eq!(s.call(f(function::RECV, 0), accepted, 16, &[]).0, NEG1);
        assert_eq!(
            s.call(f(function::SOCKET_ERROR, 0), accepted, 0, &[]).0,
            errno::EWOULDBLOCK
        );
        assert_eq!(s.call(f(function::IOCTL, accepted), 1, 0, &[]).0, 0);
        // SELECT: read on the accepted socket, write on the client.
        let select =
            |step: u32, set: &[u8]| s.call(f(function::SELECT, accepted), step, accepted + 1, set);
        let mut read = [0u8; 32];
        set_bit(&mut read, accepted as usize);
        let mut write = [0u8; 32];
        set_bit(&mut write, client as usize);
        assert_eq!(select(0, &[]).0, 0);
        assert_eq!(select(1, &read).0, 0);
        assert_eq!(select(4, &[]).0, NEG2);
        assert_eq!(select(2, &write).0, 0);
        assert_eq!(select(4, &[]).0, 1);
        assert_eq!(s.call(f(function::SEND, 0), client, 0, b"PING").0, 4);
        let end = Instant::now() + Duration::from_secs(10);
        while select(4, &[]).0 != 2 {
            assert!(Instant::now() < end);
        }
        assert_eq!(select(5, &[]), (0, read.to_vec()));
        assert_eq!(select(6, &[]), (0, write.to_vec()));
        assert_eq!(select(7, &[]), (0, vec![0; 32]));
        assert_eq!(select(8, &[]).0, 0);
        assert_eq!(select(5, &[]).0, NEG1);
        // FIONREAD, then the data.
        assert_eq!(s.call(f(function::IOCTL, accepted), 0, 0, &[]).0, 4);
        assert_eq!(
            s.call(f(function::RECV, 0), accepted, 3, &[]),
            (3, b"PIN".to_vec())
        );
        assert_eq!(
            s.call(f(function::RECV, 0), accepted, 256, &[]),
            (1, b"G".to_vec())
        );
        // The client closes: an end of file.
        assert_eq!(s.call(f(function::CLOSE, 0), client, 0, &[]).0, 0);
        assert_eq!(
            until_done(&s, f(function::RECV, 0), accepted, 16, &[]),
            (0, Vec::new())
        );
    }

    #[test]
    fn connection_refused_and_select_errors() {
        let s = Sockets::new(None);
        // A port nobody listens on.
        let port = {
            let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            u32::from(l.local_addr().unwrap().port())
        };
        // Windows takes 2 s to refuse; no call of the guest waits for it.
        let c = s.call(f(function::SOCKET, 0), STREAM_SOCKET, 0, &[]).0;
        let end = Instant::now() + Duration::from_secs(30);
        let rc = loop {
            let begun = Instant::now();
            let (rc, _) = s.call(f(function::CONNECT, c), LOOPBACK, INET << 16 | port, &[]);
            assert!(begun.elapsed() < Duration::from_secs(1), "CONNECT waits");
            if rc != NEG2 || Instant::now() > end {
                break rc;
            }
            std::thread::sleep(Duration::from_millis(5));
        };
        assert_eq!(rc, NEG1);
        assert_eq!(
            s.call(f(function::SOCKET_ERROR, 0), c, 0, &[]).0,
            errno::ECONNREFUSED
        );
        // BIND and CONNECT with another family.
        assert_eq!(
            s.call(f(function::BIND, c), LOOPBACK, 10 << 16, &[]).0,
            NEG1
        );
        assert_eq!(
            s.call(f(function::SOCKET_ERROR, 0), c, 0, &[]).0,
            errno::EAFNOSUPPORT
        );
        // SELECT naming a socket that is not open: -1, ENOTSOCK.
        let mut set = [0u8; 32];
        set_bit(&mut set, 9);
        assert_eq!(s.call(f(function::SELECT, c), 1, 10, &set).0, NEG1);
        assert_eq!(s.call(f(function::SELECT, c), 0, 10, &[]).0, 0);
        assert_eq!(s.call(f(function::SELECT, c), 1, 10, &set).0, 0);
        assert_eq!(s.call(f(function::SELECT, c), 4, 10, &[]).0, NEG1);
        assert_eq!(
            s.call(f(function::SOCKET_ERROR, 0), c, 0, &[]).0,
            errno::ENOTSOCK
        );
        // A CLOSE ends the SELECT's steps (hyperion#875), and the
        // number's next socket starts with its error word clean
        // (hyperion#895).
        assert_eq!(s.call(f(function::CLOSE, 0), c, 0, &[]).0, 0);
        assert_eq!(s.call(f(function::SOCKET, 0), STREAM_SOCKET, 0, &[]).0, c);
        assert_eq!(s.call(f(function::SOCKET_ERROR, 0), c, 0, &[]).0, 0);
        assert_eq!(s.call(f(function::SELECT, c), 5, 10, &[]).0, NEG1);
        // SELECT on a socket that is not open, or no socket: -1.
        assert_eq!(s.call(f(function::SELECT, 99), 0, 10, &[]).0, NEG1);
        assert_eq!(s.call(f(function::SELECT, 300), 0, 10, &[]).0, NEG1);
        // An unknown function: 0.
        assert_eq!(s.call(99, 0, 0, &[]), (0, Vec::new()));
    }

    /// What Windows answers otherwise, and the guest does not see: the
    /// name of a socket that is not bound, and a datagram longer than
    /// the buffer.
    #[test]
    fn an_unbound_name_and_a_long_datagram() {
        let s = Sockets::new(None);
        for kind in [STREAM, DATAGRAM] {
            let c = s.call(f(function::SOCKET, 0), INET << 16 | kind, 0, &[]).0;
            assert_eq!(
                s.call(f(function::SOCKET_NAME, 0), c, 0, &[]),
                (0, guest_address(Ipv4Addr::UNSPECIFIED, 0))
            );
            // Its peer's name: none, on every host.
            assert_eq!(s.call(f(function::PEER_NAME, 0), c, 0, &[]).0, NEG1);
            assert_eq!(
                s.call(f(function::SOCKET_ERROR, 0), c, 0, &[]).0,
                errno::ENOTCONN
            );
        }
        let peer = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
        let port = u32::from(peer.local_addr().unwrap().port());
        // The datagram socket, connected to the peer.
        let c = 2;
        assert_eq!(
            s.call(f(function::CONNECT, c), LOOPBACK, INET << 16 | port, &[])
                .0,
            0
        );
        let (_, name) = s.call(f(function::SOCKET_NAME, 0), c, 0, &[]);
        let own = u16::from_be_bytes([name[2], name[3]]);
        peer.send_to(b"A LONG ONE", ("127.0.0.1", own)).unwrap();
        peer.send_to(b"NEXT", ("127.0.0.1", own)).unwrap();
        // The first bytes; the rest is lost, and the next one follows.
        assert_eq!(
            until_done(&s, f(function::RECV, 0), c, 6, &[]),
            (6, b"A LONG".to_vec())
        );
        assert_eq!(
            until_done(&s, f(function::RECV, 0), c, 6, &[]),
            (4, b"NEXT".to_vec())
        );
    }

    #[test]
    fn bind_to_the_configured_address() {
        let s = Sockets::new(Some(Ipv4Addr::LOCALHOST));
        let n = s.call(f(function::SOCKET, 0), STREAM_SOCKET, 0, &[]).0;
        assert_eq!(s.call(f(function::BIND, n), 0, INET << 16, &[]).0, 0);
        let (_, name) = s.call(f(function::SOCKET_NAME, 0), n, 0, &[]);
        assert_eq!(&name[4..8], [127, 0, 0, 1]);
    }

    #[test]
    fn names_and_translation() {
        let s = Sockets::new(None);
        let ebcdic = |t: &str| {
            t.bytes()
                .map(|b| TO_EBCDIC[usize::from(b)])
                .collect::<Vec<u8>>()
        };
        assert_eq!(
            s.call(
                u32::from(function::HOST_BY_NAME),
                0,
                0,
                &ebcdic("127.0.0.1 ")
            )
            .0,
            LOOPBACK
        );
        let mut name = ebcdic("localhost");
        name.extend_from_slice(&[0, 0xC1]);
        assert_eq!(
            s.call(u32::from(function::HOST_BY_NAME), 0, 0, &name).0,
            LOOPBACK
        );
        assert_eq!(
            s.call(
                u32::from(function::HOST_BY_NAME),
                0,
                0,
                &ebcdic("no.such.host.invalid")
            )
            .0,
            0
        );
        assert_eq!(
            s.call(u32::from(function::GENERAL_ERROR), 0, 0, &[]).0,
            errno::EHOSTUNREACH
        );
        let (n, back) = s.call(u32::from(function::HOST_BY_ADDRESS), LOOPBACK, 0, &[]);
        assert!(n > 0, "{n}");
        assert_eq!(back.len(), n as usize);
        assert_eq!(
            s.call(u32::from(function::HOST_BY_ADDRESS), 0x0A0B_0C0D, 0, &[])
                .0,
            0
        );
        // The tables: inverse to each other; IBM-1047, LF and NEL swapped.
        for b in 0..=255u8 {
            assert_eq!(TO_EBCDIC[usize::from(TO_ASCII[usize::from(b)])], b);
        }
        for (e, a) in [
            (0x15, 0x0A),
            (0x25, 0x85),
            (0x5F, b'^'),
            (0xAD, b'['),
            (0xBD, b']'),
            (0xB0, 0xAC),
            (0xC1, b'A'),
            (0x81, b'a'),
            (0x40, b' '),
        ] {
            assert_eq!(TO_ASCII[e], a, "{e:02X}");
        }
        assert_eq!(
            s.call(u32::from(function::TO_ASCII), 0, 0, &[0xC8, 0x89, 0x15]),
            (3, b"Hi\n".to_vec())
        );
        assert_eq!(
            s.call(u32::from(function::TO_EBCDIC), 0, 0, b"Hi\n"),
            (3, vec![0xC8, 0x89, 0x15])
        );
        assert_eq!(
            s.call(u32::from(function::INIT), 0, 0, &[]),
            (0, Vec::new())
        );
    }

    #[test]
    fn the_guests_set_layout() {
        // Big-endian words; socket i the bit 2**(i mod 32) of word i/32.
        let mut set = [0u8; 8];
        set_bit(&mut set, 1);
        assert_eq!(set, [0, 0, 0, 2, 0, 0, 0, 0]);
        set_bit(&mut set, 9);
        set_bit(&mut set, 31);
        set_bit(&mut set, 32);
        assert_eq!(set, [0x80, 0, 2, 2, 0, 0, 0, 1]);
        assert!(bit(&set, 9) && bit(&set, 32) && !bit(&set, 33) && !bit(&set, 99));
    }

    #[test]
    fn a_full_send_buffer_and_the_limits() {
        let s = Sockets::new(None);
        let server = s.call(f(function::SOCKET, 0), STREAM_SOCKET, 0, &[]).0;
        assert_eq!(
            s.call(f(function::BIND, server), LOOPBACK, INET << 16, &[])
                .0,
            0
        );
        assert_eq!(s.call(f(function::LISTEN, 0), server, 5, &[]).0, 0);
        let (_, name) = s.call(f(function::SOCKET_NAME, 0), server, 0, &[]);
        let port = u16::from_be_bytes([name[2], name[3]]);
        let client = s.call(f(function::SOCKET, 0), STREAM_SOCKET, 0, &[]).0;
        until_done(
            &s,
            f(function::CONNECT, client),
            LOOPBACK,
            INET << 16 | u32::from(port),
            &[],
        );
        let accepted = until_done(&s, f(function::ACCEPT, 0), server, 0, &[]).0;
        // The peer does not read: SEND gets -2 at last, nothing waits
        // (hyperion#864); -1 with EWOULDBLOCK when non-blocking.
        let chunk = vec![0x5Au8; 1 << 16];
        let mut sent = 0usize;
        let end = Instant::now() + Duration::from_secs(10);
        loop {
            match s.call(f(function::SEND, 0), client, 0, &chunk).0 {
                NEG2 => break,
                n => sent += n as usize,
            }
            assert!(Instant::now() < end);
        }
        assert!(sent > 0);
        assert_eq!(s.call(f(function::IOCTL, client), 1, 1, &[]).0, 0);
        // A host may make room again a moment after it was full (macOS
        // grows a full send buffer by itself): sends until it is full
        // once more, when a non-blocking socket gets -1.
        let end = Instant::now() + Duration::from_secs(10);
        loop {
            match s.call(f(function::SEND, 0), client, 0, &chunk).0 {
                NEG1 => break,
                n => assert!(n != NEG2 && n > 0, "{n}"),
            }
            assert!(Instant::now() < end);
        }
        assert_eq!(
            s.call(f(function::SOCKET_ERROR, 0), client, 0, &[]).0,
            errno::EWOULDBLOCK
        );
        // RECV takes at most MAX_LENGTH, whatever the guest asks.
        let (n, got) = until_done(&s, f(function::RECV, 0), accepted, u32::MAX, &[]);
        assert!(n > 0 && got.len() == n as usize && got.len() <= MAX_LENGTH);
        // Socket numbers beyond 255: not sockets.
        for n in [0, 256, 300, u32::MAX] {
            assert_eq!(s.call(f(function::SEND, 0), n, 0, b"x").0, NEG1, "{n}");
        }
        s.call(f(function::CLOSE, 0), accepted, 0, &[]);
        s.call(f(function::CLOSE, 0), client, 0, &[]);
        s.call(f(function::CLOSE, 0), server, 0, &[]);
        // A connection the server closes first leaves its port in
        // TIME_WAIT: a new socket binds the port again at once
        // (SO_REUSEADDR, hyperion#870; on Windows without it).
        let server = s.call(f(function::SOCKET, 0), STREAM_SOCKET, 0, &[]).0;
        assert_eq!(
            s.call(f(function::BIND, server), LOOPBACK, INET << 16, &[])
                .0,
            0
        );
        assert_eq!(s.call(f(function::LISTEN, 0), server, 5, &[]).0, 0);
        let (_, name) = s.call(f(function::SOCKET_NAME, 0), server, 0, &[]);
        let port = u16::from_be_bytes([name[2], name[3]]);
        let mut peer = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
        let accepted = until_done(&s, f(function::ACCEPT, 0), server, 0, &[]).0;
        s.call(f(function::CLOSE, 0), accepted, 0, &[]);
        let _ = peer.read(&mut [0u8; 1]);
        drop(peer);
        std::thread::sleep(Duration::from_millis(50));
        s.call(f(function::CLOSE, 0), server, 0, &[]);
        let again = s.call(f(function::SOCKET, 0), STREAM_SOCKET, 0, &[]).0;
        assert_eq!(
            s.call(
                f(function::BIND, again),
                LOOPBACK,
                INET << 16 | u32::from(port),
                &[]
            )
            .0,
            0
        );
        // ACCEPT with all numbers in use: -1, EMFILE, nothing accepted.
        assert_eq!(s.call(f(function::LISTEN, 0), again, 5, &[]).0, 0);
        let _peer = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
        while s.call(f(function::SOCKET, 0), STREAM_SOCKET, 0, &[]).0 != NEG1 {}
        std::thread::sleep(Duration::from_millis(50));
        assert_eq!(s.call(f(function::ACCEPT, 0), again, 0, &[]).0, NEG1);
        assert_eq!(
            s.call(f(function::SOCKET_ERROR, 0), again, 0, &[]).0,
            errno::EMFILE
        );
        s.call(f(function::CLOSE, 0), 200, 0, &[]);
        let (n, _) = until_done(&s, f(function::ACCEPT, 0), again, 0, &[]);
        assert_eq!(n, 200);
    }

    #[test]
    fn host_errors_by_name() {
        use rustix::io::Errno;
        assert_eq!(imp::map(Errno::ADDRINUSE), errno::EADDRINUSE);
        assert_eq!(imp::map(Errno::AGAIN), errno::EWOULDBLOCK);
        assert_eq!(imp::map(Errno::CONNREFUSED), errno::ECONNREFUSED);
        #[cfg(unix)]
        assert_eq!(imp::map(Errno::PIPE), errno::EPIPE);
        // Not in the table: EIO.
        #[cfg(unix)]
        assert_eq!(imp::map(Errno::NOSPC), errno::EIO);
    }
}
