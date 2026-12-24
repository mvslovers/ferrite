//! The NAT with a guest made of a second smoltcp stack, and the host's
//! own sockets on the loopback address.

use super::*;
use crate::free_port::free_port;
use smoltcp::socket::tcp::State;
use std::net::{TcpListener as StdListener, TcpStream as StdStream, UdpSocket as StdUdp};

const GUEST: Ipv4Addr = Ipv4Addr::new(192, 168, 200, 1);
const HOST: Ipv4Addr = Ipv4Addr::new(192, 168, 200, 2);
const DEADLINE: Duration = Duration::from_secs(10);

/// The guest's side of the link: what the NAT delivers, with room for
/// `capacity` packets at a time.
struct Wire {
    got: Mutex<VecDeque<Vec<u8>>>,
    capacity: Mutex<usize>,
    refused: AtomicBool,
}

impl Link for Wire {
    fn deliver(&self, packet: Vec<u8>) -> Result<(), Vec<u8>> {
        let mut got = self.got.lock().unwrap();
        if got.len() >= *self.capacity.lock().unwrap() {
            self.refused.store(true, Ordering::Release);
            return Err(packet);
        }
        got.push_back(packet);
        Ok(())
    }
}

fn config(forwards: &[&str]) -> Config {
    Config {
        guest: GUEST,
        host: HOST,
        forwards: forwards
            .iter()
            .map(|f| Forward::parse(f).unwrap())
            .collect(),
        dns: None,
        mtu: 1500,
    }
}

/// A NAT, its wire, and its device side.
struct Bench {
    _nat: Nat,
    port: Box<dyn ctci::Network>,
    wire: Arc<Wire>,
}

impl Bench {
    fn new(config: Config) -> Self {
        let wire = Arc::new(Wire {
            got: Mutex::new(VecDeque::new()),
            capacity: Mutex::new(usize::MAX),
            refused: AtomicBool::new(false),
        });
        let (nat, refused) = Nat::start(config, Arc::clone(&wire) as Arc<dyn Link>).unwrap();
        assert!(refused.is_empty(), "{refused:?}");
        let port = nat.port();
        Self {
            _nat: nat,
            port,
            wire,
        }
    }

    /// The next packet for the guest.
    fn next(&self) -> Option<Vec<u8>> {
        let end = Clock::now() + DEADLINE;
        while Clock::now() < end {
            if let Some(p) = self.wire.got.lock().unwrap().pop_front() {
                return Some(p);
            }
            thread::sleep(Duration::from_millis(2));
        }
        None
    }

    fn quiet(&self, wait: Duration) -> bool {
        thread::sleep(wait);
        self.wire.got.lock().unwrap().is_empty()
    }
}

/// The parts of a UDP datagram for the guest.
fn parse_udp(p: &[u8]) -> (SocketAddrV4, SocketAddrV4, Vec<u8>) {
    let ip = Ipv4Packet::new_checked(p).unwrap();
    assert!(ip.verify_checksum());
    assert_eq!(ip.next_header(), IpProtocol::Udp);
    let udp = UdpPacket::new_checked(ip.payload()).unwrap();
    let (src, dst) = (
        IpAddress::Ipv4(ip.src_addr()),
        IpAddress::Ipv4(ip.dst_addr()),
    );
    assert!(udp.verify_checksum(&src, &dst));
    (
        SocketAddrV4::new(ip.src_addr(), udp.src_port()),
        SocketAddrV4::new(ip.dst_addr(), udp.dst_port()),
        udp.payload().to_vec(),
    )
}

fn udp_from_guest(sport: u16, dst: SocketAddrV4, data: &[u8]) -> Vec<u8> {
    datagram(SocketAddrV4::new(GUEST, sport), dst, data, 65535).unwrap()
}

/// A UDP echo server on the loopback address: its port.
fn echo_udp() -> u16 {
    let s = StdUdp::bind("127.0.0.1:0").unwrap();
    let port = s.local_addr().unwrap().port();
    thread::spawn(move || {
        let mut b = [0u8; 2048];
        while let Ok((n, from)) = s.recv_from(&mut b) {
            let mut answer = b"ECHO ".to_vec();
            answer.extend_from_slice(&b[..n]);
            let _ = s.send_to(&answer, from);
        }
    });
    port
}

#[test]
fn forwards_are_parsed() {
    assert_eq!(
        Forward::parse("tcp:2121:21"),
        Ok(Forward {
            protocol: Protocol::Tcp,
            bind: Ipv4Addr::LOCALHOST,
            port: 2121,
            guest_port: 21
        })
    );
    assert_eq!(
        Forward::parse("udp:0.0.0.0:7777:7"),
        Ok(Forward {
            protocol: Protocol::Udp,
            bind: Ipv4Addr::UNSPECIFIED,
            port: 7777,
            guest_port: 7
        })
    );
    for bad in [
        "tcp:21",
        "icmp:1:2",
        "tcp:x:1:2",
        "tcp:0:21",
        "tcp:21:0",
        "udp:1:2:3:4:5",
        "tcp:70000:1",
    ] {
        assert!(Forward::parse(bad).is_err(), "{bad}");
    }
}

#[test]
fn the_name_server_of_resolv_conf() {
    let text = "# comment\nsearch example\noptions 10.9.9.9\nnameserver ::1\nnameserver 10.0.0.53\nnameserver 10.0.0.54\n";
    assert_eq!(name_server(text), Some("10.0.0.53:53".parse().unwrap()));
    assert_eq!(name_server("search x\n"), None);
}

#[test]
fn a_datagram_longer_than_the_mtu_is_not_made() {
    let (a, b) = (SocketAddrV4::new(HOST, 1), SocketAddrV4::new(GUEST, 2));
    assert_eq!(
        datagram(a, b, &[0; 1472], 1500).map(|p| p.len()),
        Some(1500)
    );
    assert_eq!(datagram(a, b, &[0; 1473], 1500), None);
}

#[test]
fn a_datagram_to_the_hosts_address_goes_to_the_loopback_and_back() {
    let b = Bench::new(config(&[]));
    let echo = echo_udp();
    b.port.send(&udp_from_guest(
        1025,
        SocketAddrV4::new(HOST, echo),
        b"PING",
    ));
    let (src, dst, data) = parse_udp(&b.next().expect("an answer"));
    assert_eq!(src, SocketAddrV4::new(HOST, echo));
    assert_eq!(dst, SocketAddrV4::new(GUEST, 1025));
    assert_eq!(data, b"ECHO PING");
    // The same guest port again: the same flow.
    b.port.send(&udp_from_guest(
        1025,
        SocketAddrV4::new(HOST, echo),
        b"AGAIN",
    ));
    assert_eq!(parse_udp(&b.next().unwrap()).2, b"ECHO AGAIN");
}

#[test]
fn a_datagram_to_port_53_goes_to_the_name_server() {
    let echo = echo_udp();
    let mut c = config(&[]);
    c.dns = Some(SocketAddrV4::new(Ipv4Addr::LOCALHOST, echo));
    let b = Bench::new(c);
    b.port
        .send(&udp_from_guest(3000, SocketAddrV4::new(HOST, 53), b"QUERY"));
    let (src, dst, data) = parse_udp(&b.next().expect("an answer"));
    assert_eq!(
        (src, dst),
        (SocketAddrV4::new(HOST, 53), SocketAddrV4::new(GUEST, 3000))
    );
    assert_eq!(data, b"ECHO QUERY");
}

#[test]
fn a_forwarded_udp_port_reaches_the_guest_and_its_answer_comes_back() {
    let free = free_port();
    let b = Bench::new(config(&[&format!("udp:{free}:7")]));
    let client = StdUdp::bind("127.0.0.1:0").unwrap();
    client.set_read_timeout(Some(DEADLINE)).unwrap();
    client.send_to(b"HELLO", ("127.0.0.1", free)).unwrap();
    let (src, dst, data) = parse_udp(&b.next().expect("the datagram"));
    assert_eq!(*src.ip(), HOST);
    assert!(src.port() >= 49152);
    assert_eq!(dst, SocketAddrV4::new(GUEST, 7));
    assert_eq!(data, b"HELLO");
    // The guest answers to where it came from.
    b.port.send(&udp_from_guest(7, src, b"HELLO BACK"));
    let mut got = [0u8; 64];
    let (n, from) = client.recv_from(&mut got).unwrap();
    assert_eq!(&got[..n], b"HELLO BACK");
    assert_eq!(from.port(), free);
    // The same client: the same port of the host's address.
    client.send_to(b"TWO", ("127.0.0.1", free)).unwrap();
    assert_eq!(parse_udp(&b.next().unwrap()).0, src);
}

#[test]
fn the_nat_answers_a_ping_to_the_hosts_address_only() {
    use smoltcp::wire::{Icmpv4Packet, Icmpv4Repr};
    let b = Bench::new(config(&[]));
    let ping = |to: Ipv4Addr| {
        let icmp = Icmpv4Repr::EchoRequest {
            ident: 7,
            seq_no: 1,
            data: b"abcd",
        };
        let ip = Ipv4Repr {
            src_addr: GUEST,
            dst_addr: to,
            next_header: IpProtocol::Icmp,
            payload_len: icmp.buffer_len(),
            hop_limit: 64,
        };
        let mut p = vec![0; ip.buffer_len() + icmp.buffer_len()];
        let caps = ChecksumCapabilities::default();
        ip.emit(&mut Ipv4Packet::new_unchecked(&mut p[..]), &caps);
        icmp.emit(
            &mut Icmpv4Packet::new_unchecked(&mut p[ip.buffer_len()..]),
            &caps,
        );
        p
    };
    b.port.send(&ping(HOST));
    let answer = b.next().expect("an echo reply");
    let ip = Ipv4Packet::new_checked(&answer[..]).unwrap();
    assert_eq!((ip.src_addr(), ip.dst_addr()), (HOST, GUEST));
    let icmp = Icmpv4Packet::new_checked(ip.payload()).unwrap();
    let repr = Icmpv4Repr::parse(&icmp, &ChecksumCapabilities::default()).unwrap();
    assert_eq!(
        repr,
        Icmpv4Repr::EchoReply {
            ident: 7,
            seq_no: 1,
            data: b"abcd"
        }
    );
    b.port.send(&ping(Ipv4Addr::new(192, 0, 2, 9)));
    assert!(b.quiet(Duration::from_millis(300)));
}

#[test]
fn packets_not_for_the_nat_are_dropped() {
    let b = Bench::new(config(&[]));
    let echo = echo_udp();
    let good = udp_from_guest(1030, SocketAddrV4::new(HOST, echo), b"X");
    // A fragment, a bad header checksum, IPv6, garbage.
    let mut frag = good.clone();
    frag[6] |= 0x20;
    let mut frag = Ipv4Packet::new_unchecked(&mut frag[..]);
    frag.fill_checksum();
    let mut bad = good.clone();
    bad[10] ^= 1;
    let mut v6 = good.clone();
    v6[0] = 0x60;
    for p in [frag.into_inner().to_vec(), bad, v6, vec![0x45, 0, 0]] {
        b.port.send(&p);
    }
    assert!(b.quiet(Duration::from_millis(300)));
    // A broadcast datagram, and one to the unspecified address (which a
    // host would take as its own).
    for to in [Ipv4Addr::BROADCAST, Ipv4Addr::UNSPECIFIED] {
        b.port
            .send(&udp_from_guest(1031, SocketAddrV4::new(to, echo), b"X"));
        assert!(b.quiet(Duration::from_millis(300)), "{to}");
    }
    b.port.send(&good);
    assert_eq!(parse_udp(&b.next().unwrap()).2, b"ECHO X");
}

#[test]
fn the_guest_takes_packets_when_it_has_room_again() {
    let b = Bench::new(config(&[]));
    *b.wire.capacity.lock().unwrap() = 1;
    let echo = echo_udp();
    for i in 0..3u8 {
        b.port.send(&udp_from_guest(
            1040,
            SocketAddrV4::new(HOST, echo),
            &[b'0' + i],
        ));
    }
    thread::sleep(Duration::from_millis(300));
    assert!(b.wire.refused.load(Ordering::Acquire));
    assert_eq!(b.wire.got.lock().unwrap().len(), 1);
    *b.wire.capacity.lock().unwrap() = 100;
    b.wire.got.lock().unwrap().clear();
    b.port.room();
    let mut got = Vec::new();
    for _ in 0..2 {
        got.push(parse_udp(&b.next().expect("the rest")).2);
    }
    assert_eq!(got, [b"ECHO 1".to_vec(), b"ECHO 2".to_vec()]);
}

/// The guest: a smoltcp stack whose packets go to the NAT and come from
/// the wire.
struct Guest {
    iface: Interface,
    sockets: SocketSet<'static>,
    phy: Phy,
}

impl Guest {
    fn new() -> Self {
        let mut phy = Phy {
            rx: VecDeque::new(),
            tx: VecDeque::new(),
            mtu: 1500,
        };
        let mut iface = Interface::new(Setup::new(HardwareAddress::Ip), &mut phy, now());
        iface.update_ip_addrs(|a| {
            let _ = a.push(IpCidr::new(IpAddress::Ipv4(GUEST), 24));
        });
        let _ = iface.routes_mut().add_default_ipv4_route(HOST);
        Self {
            iface,
            sockets: SocketSet::new(Vec::new()),
            phy,
        }
    }

    /// Runs the guest's stack and the packets both ways until `done`.
    fn until(&mut self, b: &Bench, mut done: impl FnMut(&mut Self) -> bool) -> bool {
        let end = Clock::now() + DEADLINE;
        while Clock::now() < end {
            self.phy.rx.extend(b.wire.got.lock().unwrap().drain(..));
            self.iface.poll(now(), &mut self.phy, &mut self.sockets);
            for p in self.phy.tx.drain(..) {
                b.port.send(&p);
            }
            if done(self) {
                return true;
            }
            thread::sleep(Duration::from_millis(1));
        }
        false
    }

    fn tcp(&mut self, h: SocketHandle) -> &mut tcp::Socket<'static> {
        self.sockets.get_mut::<tcp::Socket>(h)
    }
}

#[test]
fn a_connection_of_the_guest_to_the_host_carries_data_both_ways() {
    let b = Bench::new(config(&[]));
    let server = StdListener::bind("127.0.0.1:0").unwrap();
    let port = server.local_addr().unwrap().port();
    let host = thread::spawn(move || {
        let (mut s, _) = server.accept().unwrap();
        let mut got = Vec::new();
        s.read_to_end(&mut got).unwrap();
        s.write_all(b"THANKS FOR ").unwrap();
        s.write_all(&got[..10]).unwrap();
        got.len()
    });
    let mut g = Guest::new();
    let h = g.sockets.add(new_socket());
    let cx = g.iface.context();
    g.sockets
        .get_mut::<tcp::Socket>(h)
        .connect(cx, (IpAddress::Ipv4(HOST), port), 1500)
        .unwrap();
    assert!(g.until(&b, |g| g.tcp(h).state() == State::Established));
    // 200 KiB, more than the buffers hold.
    let data: Vec<u8> = (0..200 * 1024).map(|i| (i % 251) as u8).collect();
    let mut sent = 0;
    assert!(g.until(&b, |g| {
        let s = g.tcp(h);
        if sent < data.len() && s.can_send() {
            sent += s.send_slice(&data[sent..]).unwrap();
        }
        sent == data.len()
    }));
    g.tcp(h).close();
    let mut answer = Vec::new();
    assert!(g.until(&b, |g| {
        let s = g.tcp(h);
        if s.can_recv() {
            s.recv(|d| {
                answer.extend_from_slice(d);
                (d.len(), ())
            })
            .unwrap();
        }
        !s.may_recv() && s.state() != State::FinWait1 && s.state() != State::FinWait2
    }));
    assert_eq!(host.join().unwrap(), data.len());
    let mut want = b"THANKS FOR ".to_vec();
    want.extend_from_slice(&data[..10]);
    assert_eq!(answer, want);
    // The connection ends in the NAT too.
    assert!(g.until(&b, |g| matches!(
        g.tcp(h).state(),
        State::Closed | State::TimeWait
    )));
}

#[test]
fn a_connection_the_host_cannot_make_is_reset() {
    let b = Bench::new(config(&[]));
    let port = free_port();
    let mut g = Guest::new();
    let h = g.sockets.add(new_socket());
    let cx = g.iface.context();
    g.sockets
        .get_mut::<tcp::Socket>(h)
        .connect(cx, (IpAddress::Ipv4(HOST), port), 1501)
        .unwrap();
    assert!(g.until(&b, |g| g.tcp(h).state() == State::Closed));
}

#[test]
fn a_forwarded_tcp_port_reaches_the_guest() {
    let free = free_port();
    let b = Bench::new(config(&[&format!("tcp:{free}:23")]));
    let mut g = Guest::new();
    let h = g.sockets.add(new_socket());
    g.tcp(h).listen(23).unwrap();
    let client = thread::spawn(move || {
        let mut s = StdStream::connect(("127.0.0.1", free)).unwrap();
        s.set_read_timeout(Some(DEADLINE)).unwrap();
        s.write_all(b"LOGON").unwrap();
        let mut got = [0u8; 32];
        let n = s.read(&mut got).unwrap();
        got[..n].to_vec()
    });
    assert!(g.until(&b, |g| g.tcp(h).can_recv()));
    let s = g.tcp(h);
    let remote = s.remote_endpoint().unwrap();
    assert_eq!(remote.addr, IpAddress::Ipv4(HOST));
    assert!(remote.port >= 49152);
    let mut got = Vec::new();
    s.recv(|d| {
        got.extend_from_slice(d);
        (d.len(), ())
    })
    .unwrap();
    assert_eq!(got, b"LOGON");
    s.send_slice(b"READY").unwrap();
    s.close();
    assert!(g.until(&b, |g| g.tcp(h).state() != State::FinWait1));
    assert_eq!(client.join().unwrap(), b"READY");
}

#[test]
fn a_port_in_use_is_not_forwarded() {
    let taken = StdListener::bind("127.0.0.1:0").unwrap();
    let port = taken.local_addr().unwrap().port();
    let wire = Arc::new(Wire {
        got: Mutex::new(VecDeque::new()),
        capacity: Mutex::new(usize::MAX),
        refused: AtomicBool::new(false),
    });
    let (_nat, refused) = Nat::start(config(&[&format!("tcp:{port}:21")]), wire).unwrap();
    assert_eq!(refused.len(), 1);
    assert!(
        refused[0].contains(&format!("127.0.0.1:{port}")),
        "{refused:?}"
    );
}

#[test]
fn an_answer_from_another_port_of_the_loopback_comes_from_the_hosts_address() {
    let b = Bench::new(config(&[]));
    // The server answers from a socket of its own.
    let s = StdUdp::bind("127.0.0.1:0").unwrap();
    let other = StdUdp::bind("127.0.0.1:0").unwrap();
    let (port, other_port) = (
        s.local_addr().unwrap().port(),
        other.local_addr().unwrap().port(),
    );
    thread::spawn(move || {
        let mut buf = [0u8; 64];
        let (n, from) = s.recv_from(&mut buf).unwrap();
        other.send_to(&buf[..n], from).unwrap();
    });
    b.port
        .send(&udp_from_guest(1050, SocketAddrV4::new(HOST, port), b"WHO"));
    let (src, dst, data) = parse_udp(&b.next().expect("the answer"));
    assert_eq!(src, SocketAddrV4::new(HOST, other_port));
    assert_eq!(
        (dst, data),
        (SocketAddrV4::new(GUEST, 1050), b"WHO".to_vec())
    );
}

#[test]
fn a_connection_of_the_guest_to_another_address() {
    // The loopback address as the guest's destination: an address that is
    // not the NAT's own, which the NAT's TCP takes for the guest.
    let b = Bench::new(config(&[]));
    let server = StdListener::bind("127.0.0.1:0").unwrap();
    let port = server.local_addr().unwrap().port();
    let host = thread::spawn(move || {
        let (mut s, peer) = server.accept().unwrap();
        s.write_all(b"HI").unwrap();
        peer
    });
    let mut g = Guest::new();
    let h = g.sockets.add(new_socket());
    let cx = g.iface.context();
    g.sockets
        .get_mut::<tcp::Socket>(h)
        .connect(cx, (IpAddress::Ipv4(Ipv4Addr::LOCALHOST), port), 1502)
        .unwrap();
    assert!(g.until(&b, |g| g.tcp(h).can_recv()));
    let mut got = Vec::new();
    g.tcp(h)
        .recv(|d| {
            got.extend_from_slice(d);
            (d.len(), ())
        })
        .unwrap();
    assert_eq!(got, b"HI");
    assert!(host.join().unwrap().ip().is_loopback());
}

#[test]
fn a_syn_with_a_bad_checksum_makes_no_connection() {
    let b = Bench::new(config(&[]));
    let server = StdListener::bind("127.0.0.1:0").unwrap();
    server.set_nonblocking(true).unwrap();
    let port = server.local_addr().unwrap().port();
    let repr = TcpRepr {
        src_port: 1503,
        dst_port: port,
        control: TcpControl::Syn,
        seq_number: smoltcp::wire::TcpSeqNumber(1000),
        ack_number: None,
        window_len: 1000,
        window_scale: None,
        max_seg_size: Some(1460),
        sack_permitted: false,
        sack_ranges: [None; 3],
        timestamp: None,
        payload: &[],
    };
    let ip = Ipv4Repr {
        src_addr: GUEST,
        dst_addr: HOST,
        next_header: IpProtocol::Tcp,
        payload_len: repr.header_len(),
        hop_limit: 64,
    };
    let mut p = vec![0; ip.buffer_len() + repr.header_len()];
    let caps = ChecksumCapabilities::default();
    ip.emit(&mut Ipv4Packet::new_unchecked(&mut p[..]), &caps);
    repr.emit(
        &mut TcpPacket::new_unchecked(&mut p[ip.buffer_len()..]),
        &IpAddress::Ipv4(GUEST),
        &IpAddress::Ipv4(HOST),
        &caps,
    );
    let mut bad = p.clone();
    bad[ip.buffer_len() + 16] ^= 0xFF;
    b.port.send(&bad);
    assert!(b.quiet(Duration::from_millis(300)));
    assert!(server.accept().is_err());
    // The good one is answered (SYN-ACK) once the host's connection is made.
    b.port.send(&p);
    let answer = b.next().expect("an answer");
    let ipa = Ipv4Packet::new_checked(&answer[..]).unwrap();
    let tcp = TcpPacket::new_checked(ipa.payload()).unwrap();
    assert!(tcp.syn() && tcp.ack());
    assert!(server.accept().is_ok());
}

#[test]
fn a_guest_port_used_again_at_once_makes_a_new_connection() {
    // The guest closes first and connects again from the same port at once,
    // as nsf370's TSTTCPW does (TIME_WAIT reclaim): each SYN is a new
    // connection of the host, also while the NAT still ends the last one.
    let b = Bench::new(config(&[]));
    let server = StdListener::bind("127.0.0.1:0").unwrap();
    let port = server.local_addr().unwrap().port();
    let cycles = 20;
    let host = thread::spawn(move || {
        let mut served = 0;
        for _ in 0..cycles {
            let (mut s, _) = server.accept().unwrap();
            s.set_read_timeout(Some(DEADLINE)).unwrap();
            let mut got = Vec::new();
            s.read_to_end(&mut got).unwrap();
            assert_eq!(got, b"CYCLE");
            served += 1;
        }
        served
    });
    let mut g = Guest::new();
    for i in 0..cycles {
        let h = g.sockets.add(new_socket());
        let cx = g.iface.context();
        g.sockets
            .get_mut::<tcp::Socket>(h)
            .connect(cx, (IpAddress::Ipv4(HOST), port), 1600)
            .unwrap();
        assert!(
            g.until(&b, |g| g.tcp(h).state() == State::Established),
            "cycle {i}: no connection"
        );
        g.tcp(h).send_slice(b"CYCLE").unwrap();
        g.tcp(h).close();
        // Until the host has closed too: the guest's side in TIME-WAIT.
        assert!(
            g.until(&b, |g| matches!(
                g.tcp(h).state(),
                State::TimeWait | State::Closed
            )),
            "cycle {i}: no close"
        );
        g.sockets.remove(h);
    }
    assert_eq!(host.join().unwrap(), cycles);
}

#[test]
fn a_syn_again_while_the_connection_is_made_is_not_a_new_one() {
    // The guest sends its SYN again (its SYN-ACK was late): the NAT's TCP
    // answers it, and the host has one connection.
    let b = Bench::new(config(&[]));
    let server = StdListener::bind("127.0.0.1:0").unwrap();
    server.set_nonblocking(true).unwrap();
    let port = server.local_addr().unwrap().port();
    let repr = TcpRepr {
        src_port: 1700,
        dst_port: port,
        control: TcpControl::Syn,
        seq_number: smoltcp::wire::TcpSeqNumber(5000),
        ack_number: None,
        window_len: 1000,
        window_scale: None,
        max_seg_size: Some(1460),
        sack_permitted: false,
        sack_ranges: [None; 3],
        timestamp: None,
        payload: &[],
    };
    let ip = Ipv4Repr {
        src_addr: GUEST,
        dst_addr: HOST,
        next_header: IpProtocol::Tcp,
        payload_len: repr.header_len(),
        hop_limit: 64,
    };
    let mut p = vec![0; ip.buffer_len() + repr.header_len()];
    let caps = ChecksumCapabilities::default();
    ip.emit(&mut Ipv4Packet::new_unchecked(&mut p[..]), &caps);
    repr.emit(
        &mut TcpPacket::new_unchecked(&mut p[ip.buffer_len()..]),
        &IpAddress::Ipv4(GUEST),
        &IpAddress::Ipv4(HOST),
        &caps,
    );
    let syn_ack = |b: &Bench| {
        let answer = b.next().expect("an answer");
        let ipa = Ipv4Packet::new_checked(&answer[..]).unwrap();
        let tcp = TcpPacket::new_checked(ipa.payload()).unwrap();
        tcp.syn() && tcp.ack()
    };
    b.port.send(&p);
    assert!(syn_ack(&b));
    b.port.send(&p);
    thread::sleep(Duration::from_millis(300));
    let mut accepted = 0;
    while server.accept().is_ok() {
        accepted += 1;
    }
    assert_eq!(accepted, 1);
}
