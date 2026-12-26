//! The listeners of a CPC on `localhost`, which is 127.0.0.1 and ::1
//! (D257): the TN3270 server, a socket reader, a telnet and a BSC line of
//! a 2703 say both addresses, with one port, and answer on both. A host
//! without ::1 has 127.0.0.1 alone, as `bind = "127.0.0.1"` has.

mod common;

use std::io::{Read, Write};
use std::net::{Ipv4Addr, Ipv6Addr, SocketAddr, TcpListener, TcpStream};
use std::path::Path;
use std::sync::mpsc::Receiver;
use std::time::{Duration, Instant};

use common::{Scratch, directory, ended, start};
use ferrite_host::client::ipv6_loopback;

/// A CPC with a reader at 00C, a TWX line at 020 and a leased BSC line at
/// 030, their ports free ones, the TN3270 server's `port`; `bind` is a
/// line for each of the four, or none.
fn cpc(name: &str, port: u16, bind: &str) -> Scratch {
    let dir = directory(name);
    let write = |name: &str, text: &str| std::fs::write(dir.join(name), text).unwrap();
    write(
        "cpc.toml",
        &format!(
            "name = \"LOCAL\"\nmodel = \"3033\"\nstorage = 1\n\n[tn3270]\nport = {port}\n{bind}\n\
             [device.\"020\"]\nterminal_control = \"twx\"\n\n\
             [device.\"030\"]\nterminal_control = \"bsc\"\nswitched = false\n"
        ),
    );
    write(
        "emio.toml",
        &format!(
            "[device.\"00C\"]\nbackend = \"socket-reader\"\nport = 0\n{bind}\n\
             [device.\"020\"]\nbackend = \"telnet-line\"\nport = 0\n{bind}\n\
             [device.\"030\"]\nbackend = \"bsc-line\"\nport = 0\n{bind}"
        ),
    );
    write(
        "iocds/A0.iocp",
        "         ID    MSG1='LOCALHOST'\n\
         \x20        CHPID PATH=((00,0,0)),TYPE=BY\n\
         \x20        CNTLUNIT CUNUMBR=000,PATH=00,SHARED=N,UNIT=2821,              X\n\
         \x20              UNITADD=((0C,4))\n\
         \x20        IODEVICE ADDRESS=00C,UNIT=2540R,CUNUMBR=000\n\
         \x20        CNTLUNIT CUNUMBR=002,PATH=00,SHARED=N,UNIT=2703,              X\n\
         \x20              UNITADD=((20,32))\n\
         \x20        IODEVICE ADDRESS=020,UNIT=2703,CUNUMBR=002\n\
         \x20        IODEVICE ADDRESS=030,UNIT=2703,CUNUMBR=002\n",
    );
    std::fs::create_dir_all(dir.join("profiles/reset")).unwrap();
    write("profiles/reset/default.toml", "load = false\n");
    dir
}

/// Waits until `n` lines of standard error contain `text`; the last.
fn line(received: &Receiver<String>, seen: &mut Vec<String>, text: &str, n: usize) -> String {
    let end = Instant::now() + Duration::from_secs(30);
    loop {
        let found: Vec<&String> = seen.iter().filter(|l| l.contains(text)).collect();
        if found.len() >= n {
            return found[n - 1].clone();
        }
        assert!(Instant::now() < end, "no {n} lines with {text:?}: {seen:?}");
        if let Ok(l) = received.recv_timeout(Duration::from_millis(100)) {
            seen.push(l);
        }
    }
}

/// The addresses that `line` names behind `before`.
fn addresses(line: &str, before: &str) -> Vec<SocketAddr> {
    let at = line.find(before).unwrap_or_else(|| panic!("{line}")) + before.len();
    let list = line[at..].split(',').next().unwrap();
    list.split(" and ").map(|a| a.parse().unwrap()).collect()
}

/// The addresses of the TN3270 server, the reader, the telnet line and
/// the BSC line of a run.
fn four(received: &Receiver<String>, seen: &mut Vec<String>) -> [Vec<SocketAddr>; 4] {
    [
        ("FE0201I", "TN3270 on "),
        ("FE0202I", "card reader 00C takes decks on "),
        ("FE0205I", "2703 lines 020 take calls by telnet on "),
        ("FE0206I", "2703 BSC line 030 takes calls on "),
    ]
    .map(|(number, before)| addresses(&line(received, seen, number, 1), before))
}

/// What the server at `address` says first.
fn greeting(address: SocketAddr) -> Vec<u8> {
    let mut client = TcpStream::connect(address).unwrap();
    client
        .set_read_timeout(Some(Duration::from_secs(10)))
        .unwrap();
    let mut buffer = [0u8; 64];
    let n = client.read(&mut buffer).unwrap();
    buffer[..n].to_vec()
}

/// A run of the CPC `dir`, whose listeners answer at each address they
/// say; the addresses, and what the run said.
fn run(dir: &Path) -> ([Vec<SocketAddr>; 4], Vec<String>) {
    let (mut child, received) = start(dir);
    let mut seen = Vec::new();
    let all = four(&received, &mut seen);
    let [tn3270, reader, telnet, bsc] = &all;
    for at in tn3270 {
        // The server's first Telnet command.
        assert_eq!(greeting(*at).first(), Some(&0xFF), "{at}");
    }
    for (i, at) in reader.iter().enumerate() {
        let mut deck = TcpStream::connect(at).unwrap();
        deck.write_all(b"A CARD\n").unwrap();
        drop(deck);
        line(&received, &mut seen, "the hopper of 00C", i + 1);
    }
    for at in telnet {
        let said = greeting(*at);
        assert_eq!(said, ferrite_host::teletype::BUSY, "{at}");
    }
    for at in bsc {
        // A leased line takes one call, and the next is hung up.
        drop(TcpStream::connect(at).unwrap());
    }
    writeln!(child.stdin.as_mut().unwrap(), "quit").unwrap();
    ended(&mut child, &seen);
    seen.extend(received.iter());
    (all, seen)
}

#[test]
fn the_listeners_on_localhost() {
    let six = ipv6_loopback("the_listeners_on_localhost");
    for bind in ["", "bind = \"localhost\"\n", "bind = \"LOCALHOST\"\n"] {
        let (all, seen) = run(&cpc("localhost", 0, bind));
        for at in all {
            assert_eq!(at[0].ip().to_string(), "127.0.0.1", "{seen:?}");
            let mut expected = vec![at[0]];
            if six {
                expected.push(SocketAddr::new(Ipv6Addr::LOCALHOST.into(), at[0].port()));
            }
            assert_eq!(at, expected, "{bind}: {seen:?}");
        }
        assert!(!seen.iter().any(|l| l.contains("FE0847W")), "{seen:?}");
    }
}

/// An address is taken as it is, and nothing listens on ::1 beside it.
#[test]
fn the_listeners_on_one_address() {
    let (all, seen) = run(&cpc("one-address", 0, "bind = \"127.0.0.1\"\n"));
    for at in &all {
        assert_eq!((at.len(), at[0].ip().to_string()), (1, "127.0.0.1".into()));
    }
    assert!(!seen.iter().any(|l| l.contains("::1")), "{seen:?}");
}

/// ::1 has another program on the port: the CPC says so, and starts.
#[test]
fn another_program_on_the_ipv6_loopback() {
    if !ipv6_loopback("another_program_on_the_ipv6_loopback") {
        return;
    }
    // Not a port the system chose: on 127.0.0.1 that one may be another
    // socket's. These are below the ones it chooses from, and other tests
    // begin at other ones.
    let other = (32_256..32_512)
        .find_map(|port| {
            let other = TcpListener::bind((Ipv6Addr::LOCALHOST, port)).ok()?;
            TcpListener::bind((Ipv4Addr::LOCALHOST, port)).ok()?;
            Some(other)
        })
        .unwrap();
    let port = other.local_addr().unwrap().port();
    let (all, seen) = run(&cpc("other-on-ipv6", port, ""));
    assert_eq!(all[0], [SocketAddr::from(([127, 0, 0, 1], port))]);
    let told = format!("FE0847W the TN3270 server: not on [::1]:{port}: ");
    let line = seen.iter().find(|l| l.contains(&told)).unwrap();
    assert!(
        line.ends_with(&format!(
            "; it is on 127.0.0.1:{port} alone, and a client that connects to localhost may \
             reach another program"
        )),
        "{line}"
    );
}
