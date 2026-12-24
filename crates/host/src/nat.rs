//! The built-in NAT between a guest's IP interface and the host's sockets
//! (D73): the guest's IP packets, as a CTCI pair carries them, become
//! connections and datagrams of the host's own sockets, and what the host
//! receives on them becomes IP packets for the guest. No privileges,
//! nothing installed, the same on every host.
//!
//! - The guest's TCP connections end in a TCP stack of the NAT (smoltcp,
//!   taking IP packets with no link layer): when the guest's SYN comes,
//!   the NAT connects to the destination from the host; once that
//!   connection is made, the guest's SYN is answered, and the data is
//!   copied both ways; a connection the host cannot make is reset
//!   ([`CONNECT_TIMEOUT`]). Back-pressure both ways: what the host does not
//!   take stays in the NAT's receive window, what the guest does not take
//!   stays in the host's socket.
//! - The guest's UDP datagrams go out on a host socket per guest port;
//!   the answers come back from the address they came from.
//! - The host's address as the guest sees it ([`Config::host`]) is the
//!   NAT's own: a connection or datagram to it goes to the host's loopback
//!   address (127.0.0.1), a datagram to its port 53 to the name server
//!   ([`Config::dns`]), and the NAT answers its pings. The loopback
//!   address of the host is shown to the guest as this address.
//! - Ports of the host forwarded to the guest ([`Forward`]): a connection
//!   or datagram to such a port comes to the guest from the host's
//!   address and a port of its own (49152 to 65535).
//! - Not in this step: ICMP to other addresses (dropped), IP fragments
//!   (dropped), IPv6, TCP urgent data (passed as ordinary data); a
//!   datagram longer than the guest's MTU is dropped.

use std::collections::{HashMap, HashSet, VecDeque};
use std::io::{self, ErrorKind, Read, Write};
use std::net::{Ipv4Addr, SocketAddr, SocketAddrV4};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant as Clock};

use mio::net::{TcpListener, TcpStream, UdpSocket};
use mio::{Events, Interest, Poll, Token, Waker};
use smoltcp::iface::{Config as Setup, Interface, SocketHandle, SocketSet};
use smoltcp::phy::{self, ChecksumCapabilities, DeviceCapabilities, Medium};
use smoltcp::socket::tcp;
use smoltcp::time::Instant;
use smoltcp::wire::{
    HardwareAddress, IpAddress, IpCidr, IpListenEndpoint, IpProtocol, Ipv4Packet, Ipv4Repr,
    TcpControl, TcpPacket, TcpRepr, UdpPacket, UdpRepr,
};

use ferrite_devices::ctci;

/// How long the NAT tries to make a connection the guest asked for before
/// it resets the guest's.
pub const CONNECT_TIMEOUT: Duration = Duration::from_secs(30);

/// How long a UDP flow lives without a datagram either way.
pub const UDP_IDLE: Duration = Duration::from_secs(120);

/// The most TCP connections and UDP flows at a time, each.
pub const MAX_FLOWS: usize = 1024;

/// The first port of the host's address the NAT gives connections and
/// datagrams forwarded to the guest.
const FIRST_PORT: u16 = 49152;

/// The receive and send buffers of each TCP connection in the NAT.
const TCP_BUFFER: usize = 64 * 1024;

/// The packets for the guest the NAT holds while the guest does not take
/// them.
const OUT_LIMIT: usize = 256;

/// The protocol of a forwarded port.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Protocol {
    /// TCP.
    Tcp,
    /// UDP.
    Udp,
}

/// A port of the host forwarded to a port of the guest.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Forward {
    /// TCP or UDP.
    pub protocol: Protocol,
    /// The host's address the port is bound to.
    pub bind: Ipv4Addr,
    /// The host's port.
    pub port: u16,
    /// The guest's port.
    pub guest_port: u16,
}

impl Forward {
    /// Parses `PROTOCOL:[ADDRESS:]PORT:GUEST-PORT`, as `tcp:2121:21` or
    /// `udp:0.0.0.0:7777:7`; the address is 127.0.0.1 if not given.
    pub fn parse(s: &str) -> Result<Self, String> {
        let bad = || format!("forward {s:?}: not PROTOCOL:[ADDRESS:]PORT:GUEST-PORT");
        let parts: Vec<&str> = s.split(':').collect();
        let (protocol, bind, port, guest) = match parts[..] {
            [p, port, guest] => (p, "127.0.0.1", port, guest),
            [p, bind, port, guest] => (p, bind, port, guest),
            _ => return Err(bad()),
        };
        let protocol = match protocol {
            "tcp" => Protocol::Tcp,
            "udp" => Protocol::Udp,
            _ => return Err(format!("forward {s:?}: the protocol is tcp or udp")),
        };
        let bind = bind
            .parse()
            .map_err(|_| format!("forward {s:?}: {bind:?} is not an IPv4 address"))?;
        let port: u16 = port.parse().map_err(|_| bad())?;
        let guest_port: u16 = guest.parse().map_err(|_| bad())?;
        if port == 0 || guest_port == 0 {
            return Err(format!("forward {s:?}: port 0"));
        }
        Ok(Self {
            protocol,
            bind,
            port,
            guest_port,
        })
    }
}

/// The NAT's settings.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Config {
    /// The guest's address.
    pub guest: Ipv4Addr,
    /// The host's address as the guest sees it: the NAT's own, the guest's
    /// gateway and name server.
    pub host: Ipv4Addr,
    /// The host's ports forwarded to the guest.
    pub forwards: Vec<Forward>,
    /// Where the guest's datagrams to port 53 of the host's address go;
    /// none: to 127.0.0.1.
    pub dns: Option<SocketAddrV4>,
    /// The longest IP packet the NAT gives the guest.
    pub mtu: usize,
}

/// The first IPv4 name server of `/etc/resolv.conf`, on hosts that have
/// one.
pub fn host_name_server() -> Option<SocketAddrV4> {
    let text = std::fs::read_to_string("/etc/resolv.conf").ok()?;
    name_server(&text)
}

fn name_server(resolv_conf: &str) -> Option<SocketAddrV4> {
    resolv_conf.lines().find_map(|l| {
        let mut w = l.split_whitespace();
        if w.next() != Some("nameserver") {
            return None;
        }
        let ip: Ipv4Addr = w.next()?.parse().ok()?;
        Some(SocketAddrV4::new(ip, 53))
    })
}

/// Where the NAT's packets for the guest go: a CTCI interface, or a test.
pub trait Link: Send + Sync {
    /// Gives a packet to the guest; a packet there is no room for now is
    /// given back, and the link calls [`ctci::Network::room`] later.
    fn deliver(&self, packet: Vec<u8>) -> Result<(), Vec<u8>>;
}

impl Link for ctci::Interface {
    fn deliver(&self, packet: Vec<u8>) -> Result<(), Vec<u8>> {
        ctci::Interface::deliver(self, packet)
    }
}

/// What the device side and the NAT's thread share.
struct Shared {
    inbox: Mutex<VecDeque<Vec<u8>>>,
    room: AtomicBool,
    stop: AtomicBool,
    waker: Waker,
}

/// The device side of a NAT: the guest's packets go in.
struct Port(Arc<Shared>);

impl ctci::Network for Port {
    fn send(&self, packet: &[u8]) {
        self.0.inbox.lock().unwrap().push_back(packet.to_vec());
        let _ = self.0.waker.wake();
    }

    fn room(&self) {
        self.0.room.store(true, Ordering::Release);
        let _ = self.0.waker.wake();
    }
}

/// A running NAT; it stops when dropped.
pub struct Nat {
    shared: Arc<Shared>,
    thread: Option<JoinHandle<()>>,
}

impl Nat {
    /// Starts a NAT whose packets for the guest go to `link`. The ports it
    /// could not bind are told in the second part, and left out.
    pub fn start(config: Config, link: Arc<dyn Link>) -> io::Result<(Self, Vec<String>)> {
        let poll = Poll::new()?;
        let waker = Waker::new(poll.registry(), WAKER)?;
        let shared = Arc::new(Shared {
            inbox: Mutex::new(VecDeque::new()),
            room: AtomicBool::new(false),
            stop: AtomicBool::new(false),
            waker,
        });
        let (engine, refused) = Engine::new(config, link, Arc::clone(&shared), poll)?;
        let thread = thread::Builder::new()
            .name("nat".into())
            .spawn(move || engine.run())?;
        Ok((
            Self {
                shared,
                thread: Some(thread),
            },
            refused,
        ))
    }

    /// The device side: where the guest's packets go in.
    pub fn port(&self) -> Box<dyn ctci::Network> {
        Box::new(Port(Arc::clone(&self.shared)))
    }
}

impl Drop for Nat {
    fn drop(&mut self) {
        self.shared.stop.store(true, Ordering::Release);
        let _ = self.shared.waker.wake();
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

const WAKER: Token = Token(0);

/// smoltcp's view of the guest: the packets from it, those for it.
struct Phy {
    rx: VecDeque<Vec<u8>>,
    tx: VecDeque<Vec<u8>>,
    mtu: usize,
}

struct Rx(Vec<u8>);

struct Tx<'a>(&'a mut VecDeque<Vec<u8>>);

impl phy::RxToken for Rx {
    fn consume<R, F: FnOnce(&[u8]) -> R>(self, f: F) -> R {
        f(&self.0)
    }
}

impl phy::TxToken for Tx<'_> {
    fn consume<R, F: FnOnce(&mut [u8]) -> R>(self, len: usize, f: F) -> R {
        let mut b = vec![0; len];
        let r = f(&mut b);
        self.0.push_back(b);
        r
    }
}

impl phy::Device for Phy {
    type RxToken<'a> = Rx;
    type TxToken<'a> = Tx<'a>;

    fn receive(&mut self, _: Instant) -> Option<(Rx, Tx<'_>)> {
        let p = self.rx.pop_front()?;
        Some((Rx(p), Tx(&mut self.tx)))
    }

    fn transmit(&mut self, _: Instant) -> Option<Tx<'_>> {
        if self.tx.len() < OUT_LIMIT {
            Some(Tx(&mut self.tx))
        } else {
            None
        }
    }

    fn capabilities(&self) -> DeviceCapabilities {
        let mut c = DeviceCapabilities::default();
        c.medium = Medium::Ip;
        c.max_transmission_unit = self.mtu;
        c
    }
}

/// A TCP connection of the guest: its end in the NAT and the host's.
struct TcpFlow {
    handle: SocketHandle,
    stream: TcpStream,
    /// The guest's port and the address the guest sees on the other end.
    tuple: (u16, SocketAddrV4),
    /// Data from the guest the host has not taken yet.
    to_host: Vec<u8>,
    readable: bool,
    host_eof: bool,
    host_shut: bool,
    /// A port of the host's address this connection holds (forwarded).
    port: Option<u16>,
}

/// A connection the guest asked for, while the host makes it.
struct Pending {
    stream: TcpStream,
    syn: Vec<u8>,
    since: Clock,
    /// What the poll said of it: made or failed, and nothing yet.
    event: Option<Made>,
}

/// The end of a connect as the poll tells it.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Made {
    /// The connection can be written to; the socket says whether it was made.
    Writable,
    /// The connect failed.
    Failed,
}

/// The datagrams of one guest port to the outside.
struct UdpFlow {
    socket: UdpSocket,
    guest_port: u16,
    /// Where a datagram went on the host, and the address the guest sent
    /// it to: answers come back from that.
    seen: HashMap<SocketAddr, SocketAddrV4>,
    last: Clock,
    readable: bool,
}

/// A forwarded UDP port of the host.
struct UdpForward {
    socket: UdpSocket,
    forward: Forward,
    readable: bool,
}

/// A peer of a forwarded UDP port, as the guest sees it: a port of the
/// host's address.
struct UdpPeer {
    forward: Token,
    peer: SocketAddr,
    last: Clock,
}

struct Engine {
    config: Config,
    link: Arc<dyn Link>,
    shared: Arc<Shared>,
    poll: Poll,
    iface: Interface,
    sockets: SocketSet<'static>,
    phy: Phy,
    next: usize,
    listeners: HashMap<Token, (TcpListener, Forward)>,
    tcp: HashMap<Token, TcpFlow>,
    tuples: HashMap<(u16, SocketAddrV4), Token>,
    pending: HashMap<Token, Pending>,
    pending_tuples: HashMap<(u16, SocketAddrV4), Token>,
    udp: HashMap<Token, UdpFlow>,
    udp_ports: HashMap<u16, Token>,
    forwards: HashMap<Token, UdpForward>,
    peers: HashMap<u16, UdpPeer>,
    peer_ports: HashMap<(Token, SocketAddr), u16>,
    ports_used: HashSet<u16>,
    next_port: u16,
    /// The link has given a packet back: wait for room.
    blocked: bool,
}

fn now() -> Instant {
    Instant::now()
}

fn v4(a: SocketAddr) -> Option<SocketAddrV4> {
    match a {
        SocketAddr::V4(a) => Some(a),
        SocketAddr::V6(_) => None,
    }
}

impl Engine {
    fn new(
        config: Config,
        link: Arc<dyn Link>,
        shared: Arc<Shared>,
        poll: Poll,
    ) -> io::Result<(Self, Vec<String>)> {
        let mut phy = Phy {
            rx: VecDeque::new(),
            tx: VecDeque::new(),
            mtu: config.mtu,
        };
        let mut setup = Setup::new(HardwareAddress::Ip);
        setup.random_seed = Clock::now().elapsed().as_nanos() as u64
            ^ std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |d| d.as_nanos() as u64);
        let mut iface = Interface::new(setup, &mut phy, now());
        iface.update_ip_addrs(|a| {
            let _ = a.push(IpCidr::new(IpAddress::Ipv4(config.host), 32));
        });
        let _ = iface.routes_mut().add_default_ipv4_route(config.host);
        // The NAT takes the guest's packets to any address.
        iface.set_any_ip(true);
        let mut e = Self {
            config,
            link,
            shared,
            poll,
            iface,
            sockets: SocketSet::new(Vec::new()),
            phy,
            next: 1,
            listeners: HashMap::new(),
            tcp: HashMap::new(),
            tuples: HashMap::new(),
            pending: HashMap::new(),
            pending_tuples: HashMap::new(),
            udp: HashMap::new(),
            udp_ports: HashMap::new(),
            forwards: HashMap::new(),
            peers: HashMap::new(),
            peer_ports: HashMap::new(),
            ports_used: HashSet::new(),
            next_port: FIRST_PORT,
            blocked: false,
        };
        let mut refused = Vec::new();
        for f in e.config.forwards.clone() {
            let at = SocketAddr::V4(SocketAddrV4::new(f.bind, f.port));
            let token = e.token();
            let bound = match f.protocol {
                Protocol::Tcp => TcpListener::bind(at).and_then(|mut l| {
                    e.poll
                        .registry()
                        .register(&mut l, token, Interest::READABLE)?;
                    e.listeners.insert(token, (l, f));
                    Ok(())
                }),
                Protocol::Udp => UdpSocket::bind(at).and_then(|mut s| {
                    e.poll
                        .registry()
                        .register(&mut s, token, Interest::READABLE)?;
                    e.forwards.insert(
                        token,
                        UdpForward {
                            socket: s,
                            forward: f,
                            readable: true,
                        },
                    );
                    Ok(())
                }),
            };
            if let Err(err) = bound {
                let p = if f.protocol == Protocol::Tcp {
                    "tcp"
                } else {
                    "udp"
                };
                refused.push(format!("{p} port {at} not forwarded: {err}"));
            }
        }
        Ok((e, refused))
    }

    fn token(&mut self) -> Token {
        self.next += 1;
        Token(self.next)
    }

    /// A port of the host's address for a forwarded connection or peer.
    fn port(&mut self) -> Option<u16> {
        for _ in FIRST_PORT..=u16::MAX {
            let p = self.next_port;
            self.next_port = if p == u16::MAX { FIRST_PORT } else { p + 1 };
            if self.ports_used.insert(p) {
                return Some(p);
            }
        }
        None
    }

    fn run(mut self) {
        let mut events = Events::with_capacity(256);
        loop {
            let timeout = if !self.shared.inbox.lock().unwrap().is_empty()
                || (!self.blocked && !self.phy.tx.is_empty())
            {
                Duration::ZERO
            } else {
                let smol = self
                    .iface
                    .poll_delay(now(), &self.sockets)
                    .map_or(Duration::from_secs(1), |d| {
                        Duration::from_micros(d.total_micros())
                    });
                smol.min(Duration::from_secs(1))
            };
            if self.poll.poll(&mut events, Some(timeout)).is_err() {
                thread::sleep(Duration::from_millis(10));
            }
            if self.shared.stop.load(Ordering::Acquire) {
                return;
            }
            for ev in &events {
                if let Some(p) = self.pending.get_mut(&ev.token()) {
                    if ev.is_error() || ev.is_write_closed() {
                        p.event = Some(Made::Failed);
                    } else if ev.is_writable() && p.event.is_none() {
                        p.event = Some(Made::Writable);
                    }
                }
                self.ready(ev.token(), ev.is_readable() || ev.is_read_closed());
            }
            if self.shared.room.swap(false, Ordering::AcqRel) {
                self.blocked = false;
            }
            self.step();
        }
    }

    /// Marks what an event made ready.
    fn ready(&mut self, token: Token, readable: bool) {
        if let Some(f) = self.tcp.get_mut(&token) {
            f.readable |= readable;
        } else if let Some(f) = self.udp.get_mut(&token) {
            f.readable = true;
        } else if let Some(f) = self.forwards.get_mut(&token) {
            f.readable = true;
        }
    }

    /// One round: the guest's packets, the host's sockets, the NAT's TCP.
    fn step(&mut self) {
        let packets: Vec<Vec<u8>> = self.shared.inbox.lock().unwrap().drain(..).collect();
        for p in packets {
            self.guest_packet(p);
        }
        self.accept();
        self.connected();
        self.poll_iface();
        self.pump();
        self.poll_iface();
        self.udp_in();
        self.expire();
        self.flush();
    }

    fn poll_iface(&mut self) {
        while {
            self.iface.poll(now(), &mut self.phy, &mut self.sockets);
            !self.phy.rx.is_empty()
        } {}
    }

    /// Gives the packets for the guest to the link, until it has no room.
    fn flush(&mut self) {
        if self.blocked {
            return;
        }
        while let Some(p) = self.phy.tx.pop_front() {
            if let Err(p) = self.link.deliver(p) {
                self.phy.tx.push_front(p);
                self.blocked = true;
                // Room may have come between the refusal and now.
                if self.shared.room.swap(false, Ordering::AcqRel) {
                    self.blocked = false;
                    continue;
                }
                return;
            }
        }
    }

    /// Where a packet the guest sent to `dst` goes on the host.
    fn outward(&self, dst: Ipv4Addr, port: u16, udp: bool) -> SocketAddr {
        if dst == self.config.host {
            if udp
                && port == 53
                && let Some(dns) = self.config.dns
            {
                return SocketAddr::V4(dns);
            }
            return SocketAddr::V4(SocketAddrV4::new(Ipv4Addr::LOCALHOST, port));
        }
        SocketAddr::V4(SocketAddrV4::new(dst, port))
    }

    /// The address the guest sees for a host's address.
    fn inward(&self, a: SocketAddrV4) -> SocketAddrV4 {
        if a.ip().is_loopback() {
            SocketAddrV4::new(self.config.host, a.port())
        } else {
            a
        }
    }

    fn guest_packet(&mut self, mut p: Vec<u8>) {
        let Ok(ip) = Ipv4Packet::new_checked(&p[..]) else {
            return;
        };
        if ip.version() != 4 || !ip.verify_checksum() || ip.more_frags() || ip.frag_offset() != 0 {
            return;
        }
        let total = usize::from(ip.total_len());
        let (src, dst, protocol) = (ip.src_addr(), ip.dst_addr(), ip.next_header());
        let header = usize::from(ip.header_len());
        p.truncate(total);
        match protocol {
            IpProtocol::Udp => {
                let Ok(udp) = UdpPacket::new_checked(&p[header..]) else {
                    return;
                };
                let (sport, dport) = (udp.src_port(), udp.dst_port());
                let data = udp.payload().to_vec();
                self.udp_out(dst, sport, dport, &data);
            }
            IpProtocol::Tcp => {
                let Ok(tcp) = TcpPacket::new_checked(&p[header..]) else {
                    return;
                };
                let tuple = (tcp.src_port(), SocketAddrV4::new(dst, tcp.dst_port()));
                // A SYN from a guest port whose last connection the NAT still
                // ends (the guest has closed and uses the port again at once,
                // as a TIME-WAIT reclaim does): that connection is over for
                // the guest, and the SYN makes a new one. A SYN again while
                // the connection is being made or is up is the NAT's TCP's.
                if tcp.syn()
                    && !tcp.ack()
                    && let Some(&old) = self.tuples.get(&tuple)
                    && !matches!(
                        self.sockets
                            .get::<tcp::Socket>(self.tcp[&old].handle)
                            .state(),
                        tcp::State::SynReceived | tcp::State::Established
                    )
                {
                    self.end_flow(old);
                }
                if tcp.syn() && !tcp.ack() && !self.tuples.contains_key(&tuple) {
                    // A SYN the NAT's TCP would drop makes no connection.
                    let (s, d) = (IpAddress::Ipv4(src), IpAddress::Ipv4(dst));
                    if !self.pending_tuples.contains_key(&tuple) && tcp.verify_checksum(&s, &d) {
                        let (seq, to) = (tcp.seq_number(), tcp.dst_port());
                        self.connect(tuple, src, seq, to, p);
                    }
                    return;
                }
                self.phy.rx.push_back(p);
            }
            IpProtocol::Icmp if dst == self.config.host => self.phy.rx.push_back(p),
            _ => {}
        }
    }

    /// The guest's SYN: the host makes the connection first.
    fn connect(
        &mut self,
        tuple: (u16, SocketAddrV4),
        src: Ipv4Addr,
        seq: smoltcp::wire::TcpSeqNumber,
        port: u16,
        syn: Vec<u8>,
    ) {
        let to = self.outward(*tuple.1.ip(), port, false);
        let made = (self.tcp.len() + self.pending.len() < MAX_FLOWS)
            .then(|| TcpStream::connect(to))
            .and_then(Result::ok);
        let Some(mut stream) = made else {
            self.reset(src, tuple, seq);
            return;
        };
        let token = self.token();
        if self
            .poll
            .registry()
            .register(&mut stream, token, Interest::READABLE | Interest::WRITABLE)
            .is_err()
        {
            self.reset(src, tuple, seq);
            return;
        }
        self.pending_tuples.insert(tuple, token);
        self.pending.insert(
            token,
            Pending {
                stream,
                syn,
                since: Clock::now(),
                event: None,
            },
        );
    }

    /// A reset for the guest's SYN, from the address it was sent to.
    fn reset(
        &mut self,
        guest: Ipv4Addr,
        tuple: (u16, SocketAddrV4),
        seq: smoltcp::wire::TcpSeqNumber,
    ) {
        let repr = TcpRepr {
            src_port: tuple.1.port(),
            dst_port: tuple.0,
            control: TcpControl::Rst,
            seq_number: smoltcp::wire::TcpSeqNumber(0),
            ack_number: Some(seq + 1),
            window_len: 0,
            window_scale: None,
            max_seg_size: None,
            sack_permitted: false,
            sack_ranges: [None; 3],
            timestamp: None,
            payload: &[],
        };
        let ip = Ipv4Repr {
            src_addr: *tuple.1.ip(),
            dst_addr: guest,
            next_header: IpProtocol::Tcp,
            payload_len: repr.header_len(),
            hop_limit: 64,
        };
        let mut b = vec![0; ip.buffer_len() + repr.header_len()];
        let caps = ChecksumCapabilities::default();
        ip.emit(&mut Ipv4Packet::new_unchecked(&mut b[..]), &caps);
        repr.emit(
            &mut TcpPacket::new_unchecked(&mut b[ip.buffer_len()..]),
            &IpAddress::Ipv4(ip.src_addr),
            &IpAddress::Ipv4(ip.dst_addr),
            &caps,
        );
        self.phy.tx.push_back(b);
    }

    /// The host's connections the guest asked for that are made or failed.
    /// The poll tells both. A socket asked before the poll has said
    /// anything is not believed, and the poll's word for a failure is enough:
    /// not every host keeps the error for the socket's own answer.
    fn connected(&mut self) {
        let tokens: Vec<Token> = self.pending.keys().copied().collect();
        for token in tokens {
            let p = &self.pending[&token];
            let late = (p.since.elapsed() > CONNECT_TIMEOUT).then_some(false);
            let state = match p.event {
                None => late,
                Some(Made::Failed) => Some(false),
                Some(Made::Writable) => match p.stream.take_error() {
                    Ok(Some(_)) | Err(_) => Some(false),
                    Ok(None) => match p.stream.peer_addr() {
                        Ok(_) => Some(true),
                        Err(e) if e.kind() == ErrorKind::NotConnected => late,
                        Err(_) => Some(false),
                    },
                },
            };
            let Some(made) = state else {
                continue;
            };
            let p = self.pending.remove(&token).unwrap();
            let Ok(ip) = Ipv4Packet::new_checked(&p.syn[..]) else {
                continue;
            };
            let header = usize::from(ip.header_len());
            let src = ip.src_addr();
            let Ok(tcp) = TcpPacket::new_checked(&p.syn[header..]) else {
                continue;
            };
            let tuple = (
                tcp.src_port(),
                SocketAddrV4::new(ip.dst_addr(), tcp.dst_port()),
            );
            let seq = tcp.seq_number();
            self.pending_tuples.remove(&tuple);
            if !made {
                let mut s = p.stream;
                let _ = self.poll.registry().deregister(&mut s);
                self.reset(src, tuple, seq);
                continue;
            }
            // A socket of the NAT listening at the address and port the guest
            // called takes the SYN, now, before any other SYN to them.
            let mut socket = new_socket();
            if socket
                .listen(IpListenEndpoint {
                    addr: Some(IpAddress::Ipv4(*tuple.1.ip())),
                    port: tuple.1.port(),
                })
                .is_err()
            {
                self.reset(src, tuple, seq);
                continue;
            }
            let handle = self.sockets.add(socket);
            self.phy.rx.push_back(p.syn);
            self.poll_iface();
            // A guard: a SYN the listener did not take (its checksum was
            // checked before) must not leave a listener for the next SYN.
            let s = self.sockets.get_mut::<tcp::Socket>(handle);
            if s.state() == tcp::State::Listen {
                self.sockets.remove(handle);
                self.reset(src, tuple, seq);
                continue;
            }
            self.tuples.insert(tuple, token);
            self.tcp.insert(
                token,
                TcpFlow {
                    handle,
                    stream: p.stream,
                    tuple,
                    to_host: Vec::new(),
                    readable: true,
                    host_eof: false,
                    host_shut: false,
                    port: None,
                },
            );
        }
    }

    /// Connections to the forwarded TCP ports: the NAT connects to the
    /// guest.
    fn accept(&mut self) {
        let tokens: Vec<Token> = self.listeners.keys().copied().collect();
        for lt in tokens {
            loop {
                let accepted = self.listeners[&lt].0.accept();
                let (mut stream, _) = match accepted {
                    Ok(s) => s,
                    Err(e) if e.kind() == ErrorKind::Interrupted => continue,
                    Err(_) => break,
                };
                let forward = self.listeners[&lt].1;
                if self.tcp.len() + self.pending.len() >= MAX_FLOWS {
                    continue;
                }
                let Some(port) = self.port() else {
                    continue;
                };
                let mut socket = new_socket();
                let token = self.token();
                let to = (IpAddress::Ipv4(self.config.guest), forward.guest_port);
                let from = IpListenEndpoint {
                    addr: Some(IpAddress::Ipv4(self.config.host)),
                    port,
                };
                let cx = self.iface.context();
                if socket.connect(cx, to, from).is_err()
                    || self
                        .poll
                        .registry()
                        .register(&mut stream, token, Interest::READABLE | Interest::WRITABLE)
                        .is_err()
                {
                    self.ports_used.remove(&port);
                    continue;
                }
                let handle = self.sockets.add(socket);
                let tuple = (
                    forward.guest_port,
                    SocketAddrV4::new(self.config.host, port),
                );
                self.tuples.insert(tuple, token);
                self.tcp.insert(
                    token,
                    TcpFlow {
                        handle,
                        stream,
                        tuple,
                        to_host: Vec::new(),
                        readable: true,
                        host_eof: false,
                        host_shut: false,
                        port: Some(port),
                    },
                );
            }
        }
    }

    /// Copies what the TCP connections have each way, and ends those that
    /// have ended.
    fn pump(&mut self) {
        let mut ended = Vec::new();
        let mut buf = vec![0u8; 16 * 1024];
        for (&token, f) in &mut self.tcp {
            let s = self.sockets.get_mut::<tcp::Socket>(f.handle);
            let mut dead = false;
            // The guest's data to the host.
            loop {
                if f.to_host.is_empty() && s.can_recv() {
                    let _ = s.recv(|b| {
                        f.to_host.extend_from_slice(b);
                        (b.len(), ())
                    });
                }
                if f.to_host.is_empty() {
                    break;
                }
                match f.stream.write(&f.to_host) {
                    Ok(0) => break,
                    Ok(n) => {
                        f.to_host.drain(..n);
                    }
                    Err(e) if e.kind() == ErrorKind::Interrupted => {}
                    Err(e) if e.kind() == ErrorKind::WouldBlock => break,
                    Err(_) => {
                        dead = true;
                        break;
                    }
                }
            }
            // The guest has closed its side: so does the host's, once all
            // is written.
            let guest_fin = matches!(
                s.state(),
                tcp::State::CloseWait
                    | tcp::State::LastAck
                    | tcp::State::Closing
                    | tcp::State::TimeWait
            );
            if guest_fin && f.to_host.is_empty() && !f.host_shut {
                let _ = f.stream.shutdown(std::net::Shutdown::Write);
                f.host_shut = true;
            }
            // The host's data to the guest, as far as the NAT's send buffer
            // has room.
            while !dead && f.readable && !f.host_eof && s.may_send() {
                let room = s.send_capacity() - s.send_queue();
                if room == 0 {
                    break;
                }
                let n = room.min(buf.len());
                match f.stream.read(&mut buf[..n]) {
                    Ok(0) => {
                        f.host_eof = true;
                        s.close();
                    }
                    Ok(n) => {
                        let _ = s.send_slice(&buf[..n]);
                    }
                    Err(e) if e.kind() == ErrorKind::Interrupted => {}
                    Err(e) if e.kind() == ErrorKind::WouldBlock => f.readable = false,
                    Err(_) => dead = true,
                }
            }
            if dead {
                s.abort();
            }
            if s.state() == tcp::State::Closed {
                ended.push(token);
            }
        }
        for token in ended {
            self.end_flow(token);
        }
    }

    /// Ends a TCP connection in the NAT: its socket goes without a word to
    /// the guest, the host's connection is closed after what the host has
    /// not taken yet is offered once more.
    fn end_flow(&mut self, token: Token) {
        let Some(mut f) = self.tcp.remove(&token) else {
            return;
        };
        if !f.to_host.is_empty() {
            let _ = f.stream.write(&f.to_host);
        }
        let _ = self.poll.registry().deregister(&mut f.stream);
        self.sockets.remove(f.handle);
        self.tuples.remove(&f.tuple);
        if let Some(p) = f.port {
            self.ports_used.remove(&p);
        }
    }

    /// A datagram of the guest.
    fn udp_out(&mut self, dst: Ipv4Addr, sport: u16, dport: u16, data: &[u8]) {
        if dst.is_broadcast() || dst.is_multicast() || dst.is_unspecified() {
            return;
        }
        // An answer to a peer of a forwarded port.
        if dst == self.config.host
            && let Some(peer) = self.peers.get_mut(&dport)
        {
            peer.last = Clock::now();
            if let Some(f) = self.forwards.get(&peer.forward) {
                let _ = f.socket.send_to(data, peer.peer);
            }
            return;
        }
        let to = self.outward(dst, dport, true);
        let token = match self.udp_ports.get(&sport) {
            Some(&t) => t,
            None => {
                if self.udp.len() >= MAX_FLOWS {
                    return;
                }
                let any = SocketAddr::V4(SocketAddrV4::new(Ipv4Addr::UNSPECIFIED, 0));
                let Ok(mut socket) = UdpSocket::bind(any) else {
                    return;
                };
                let token = self.token();
                if self
                    .poll
                    .registry()
                    .register(&mut socket, token, Interest::READABLE)
                    .is_err()
                {
                    return;
                }
                self.udp_ports.insert(sport, token);
                self.udp.insert(
                    token,
                    UdpFlow {
                        socket,
                        guest_port: sport,
                        seen: HashMap::new(),
                        last: Clock::now(),
                        readable: true,
                    },
                );
                token
            }
        };
        let f = self.udp.get_mut(&token).unwrap();
        f.last = Clock::now();
        f.seen.insert(to, SocketAddrV4::new(dst, dport));
        let _ = f.socket.send_to(data, to);
    }

    /// The datagrams the host's sockets have for the guest, while the
    /// guest takes them.
    fn udp_in(&mut self) {
        let mut buf = vec![0u8; 65536];
        let mut out = Vec::new();
        for f in self.udp.values_mut() {
            while f.readable && self.phy.tx.len() + out.len() < OUT_LIMIT {
                match f.socket.recv_from(&mut buf) {
                    Ok((n, from)) => {
                        let Some(from4) = v4(from) else { continue };
                        let src = f.seen.get(&from).copied().unwrap_or(from4);
                        f.last = Clock::now();
                        out.push((src, f.guest_port, buf[..n].to_vec()));
                    }
                    Err(e) if e.kind() == ErrorKind::Interrupted => {}
                    Err(_) => f.readable = false,
                }
            }
        }
        let tokens: Vec<Token> = self.forwards.keys().copied().collect();
        for t in tokens {
            while self.forwards[&t].readable && self.phy.tx.len() + out.len() < OUT_LIMIT {
                let got = self.forwards[&t].socket.recv_from(&mut buf);
                match got {
                    Ok((n, peer)) => {
                        let port = match self.peer_ports.get(&(t, peer)) {
                            Some(&p) => p,
                            None => {
                                if self.peers.len() >= MAX_FLOWS {
                                    continue;
                                }
                                let Some(p) = self.port() else { continue };
                                self.peer_ports.insert((t, peer), p);
                                self.peers.insert(
                                    p,
                                    UdpPeer {
                                        forward: t,
                                        peer,
                                        last: Clock::now(),
                                    },
                                );
                                p
                            }
                        };
                        self.peers.get_mut(&port).unwrap().last = Clock::now();
                        let guest_port = self.forwards[&t].forward.guest_port;
                        out.push((
                            SocketAddrV4::new(self.config.host, port),
                            guest_port,
                            buf[..n].to_vec(),
                        ));
                    }
                    Err(e) if e.kind() == ErrorKind::Interrupted => {}
                    Err(_) => self.forwards.get_mut(&t).unwrap().readable = false,
                }
            }
        }
        for (src, port, data) in out {
            let src = self.inward(src);
            if let Some(p) = datagram(
                src,
                SocketAddrV4::new(self.config.guest, port),
                &data,
                self.config.mtu,
            ) {
                self.phy.tx.push_back(p);
            }
        }
    }

    /// Ends UDP flows and peers idle for [`UDP_IDLE`].
    fn expire(&mut self) {
        let old: Vec<Token> = self
            .udp
            .iter()
            .filter(|(_, f)| f.last.elapsed() > UDP_IDLE)
            .map(|(&t, _)| t)
            .collect();
        for t in old {
            let mut f = self.udp.remove(&t).unwrap();
            let _ = self.poll.registry().deregister(&mut f.socket);
            self.udp_ports.remove(&f.guest_port);
        }
        let old: Vec<u16> = self
            .peers
            .iter()
            .filter(|(_, p)| p.last.elapsed() > UDP_IDLE)
            .map(|(&n, _)| n)
            .collect();
        for n in old {
            let p = self.peers.remove(&n).unwrap();
            self.peer_ports.remove(&(p.forward, p.peer));
            self.ports_used.remove(&n);
        }
    }
}

fn new_socket() -> tcp::Socket<'static> {
    let mut s = tcp::Socket::new(
        tcp::SocketBuffer::new(vec![0; TCP_BUFFER]),
        tcp::SocketBuffer::new(vec![0; TCP_BUFFER]),
    );
    s.set_nagle_enabled(false);
    s.set_keep_alive(Some(smoltcp::time::Duration::from_secs(60)));
    s.set_timeout(Some(smoltcp::time::Duration::from_secs(300)));
    s
}

/// An IPv4 UDP datagram; none if it is longer than `mtu`.
fn datagram(src: SocketAddrV4, dst: SocketAddrV4, data: &[u8], mtu: usize) -> Option<Vec<u8>> {
    let udp = UdpRepr {
        src_port: src.port(),
        dst_port: dst.port(),
    };
    let ip = Ipv4Repr {
        src_addr: *src.ip(),
        dst_addr: *dst.ip(),
        next_header: IpProtocol::Udp,
        payload_len: udp.header_len() + data.len(),
        hop_limit: 64,
    };
    let length = ip.buffer_len() + ip.payload_len;
    if length > mtu {
        return None;
    }
    let mut b = vec![0; length];
    let caps = ChecksumCapabilities::default();
    ip.emit(&mut Ipv4Packet::new_unchecked(&mut b[..]), &caps);
    udp.emit(
        &mut UdpPacket::new_unchecked(&mut b[ip.buffer_len()..]),
        &IpAddress::Ipv4(*src.ip()),
        &IpAddress::Ipv4(*dst.ip()),
        data.len(),
        |p| p.copy_from_slice(data),
        &caps,
    );
    Some(b)
}

#[cfg(test)]
mod tests;
