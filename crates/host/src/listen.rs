//! The listeners of a CPC on one address and port: the TN3270 server's, a
//! socket reader's, and those of a 2703's telnet and BSC lines.
//!
//! `localhost` is the two loopback addresses 127.0.0.1 and ::1 (D257), as a
//! client that is given the name may try either, and some try ::1 alone.
//! The two are constants: the host's resolver is not asked, so the name
//! never opens a port to another host. 127.0.0.1 is needed, ::1 is not: a
//! host without it is served at 127.0.0.1 alone.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, TcpListener};

/// The name of both loopback addresses, in any case of its letters.
pub const LOCALHOST: &str = "localhost";

/// How often port 0 takes another free port, as ::1 does not have the one
/// that is free on 127.0.0.1.
const TRIES: usize = 16;

/// The listeners of one `bind` and port.
#[derive(Debug)]
pub struct Listeners {
    /// Each is to be served; for `localhost` the first is that of
    /// 127.0.0.1.
    pub all: Vec<TcpListener>,
    /// Where they listen, for the operator: `127.0.0.1:3270 and
    /// [::1]:3270`, with the port the system chose for port 0; another
    /// address than `localhost` as it was given.
    pub at: String,
    /// The host has ::1, but does not give the port there: the address and
    /// why. A client that connects to `localhost` may reach another
    /// program.
    pub refused: Option<String>,
}

/// Whether `bind` is [`LOCALHOST`].
pub fn is_localhost(bind: &str) -> bool {
    bind.eq_ignore_ascii_case(LOCALHOST)
}

/// Listens on the port `port` of `bind`; the address and why, if it cannot.
pub fn listen(bind: &str, port: u16) -> Result<Listeners, String> {
    if is_localhost(bind) {
        return both(Ipv4Addr::LOCALHOST.into(), Ipv6Addr::LOCALHOST.into(), port);
    }
    let refused = |e| format!("{bind}:{port}: {e}");
    let listener = TcpListener::bind((bind, port)).map_err(refused)?;
    let port = listener.local_addr().map_err(refused)?.port();
    Ok(Listeners {
        all: vec![listener],
        at: format!("{bind}:{port}"),
        refused: None,
    })
}

/// Listens on `port` of `first`, and of `second` if the host has it. For
/// port 0 the system chooses one that both have free.
fn both(first: IpAddr, second: IpAddr, port: u16) -> Result<Listeners, String> {
    let mut tries = if port == 0 { TRIES } else { 1 };
    loop {
        tries -= 1;
        let refused = |e| format!("{}: {e}", SocketAddr::new(first, port));
        let listener = TcpListener::bind((first, port)).map_err(refused)?;
        let at = listener.local_addr().map_err(refused)?;
        let beside = SocketAddr::new(second, at.port());
        let why = match TcpListener::bind(beside) {
            Ok(other) => {
                return Ok(Listeners {
                    all: vec![listener, other],
                    at: format!("{at} and {beside}"),
                    refused: None,
                });
            }
            Err(e) => e,
        };
        // The systems have several errors for a host without the address,
        // and Windows two for a port it does not give. So a free port
        // tells whether the host has the address.
        let absent = TcpListener::bind((second, 0)).is_err();
        if absent || tries == 0 {
            return Ok(Listeners {
                all: vec![listener],
                at: at.to_string(),
                refused: (!absent).then(|| format!("{beside}: {why}")),
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::client::ipv6_loopback;
    use std::net::TcpStream;

    const FIRST: IpAddr = IpAddr::V4(Ipv4Addr::LOCALHOST);

    /// ::1 where the host has it, else 127.0.0.2, which Linux and Windows
    /// have without a setting: a second address for [`both`].
    fn second() -> IpAddr {
        let six = IpAddr::from(Ipv6Addr::LOCALHOST);
        match TcpListener::bind((six, 0)) {
            Ok(_) => six,
            Err(_) => Ipv4Addr::new(127, 0, 0, 2).into(),
        }
    }

    /// Each of `l` takes a connection at its own address.
    fn reached(l: &Listeners) {
        for listener in &l.all {
            let client = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
            let (_, peer) = listener.accept().unwrap();
            assert_eq!(peer, client.local_addr().unwrap());
        }
    }

    #[test]
    fn two_addresses_have_one_port() {
        let l = both(FIRST, second(), 0).unwrap();
        let port = l.all[0].local_addr().unwrap().port();
        let (first, beside) = (
            SocketAddr::new(FIRST, port),
            SocketAddr::new(second(), port),
        );
        let at: Vec<SocketAddr> = l.all.iter().map(|l| l.local_addr().unwrap()).collect();
        assert_eq!(at, [first, beside]);
        assert_eq!(l.at, format!("{first} and {beside}"));
        assert_eq!(l.refused, None);
        reached(&l);
        // The first address is needed.
        let e = both(FIRST, second(), port).unwrap_err();
        assert!(e.starts_with(&format!("{first}: ")), "{e}");
    }

    /// The second address has another program on the port: it is told, and
    /// the first one serves. Port 0 takes another port.
    #[test]
    fn a_port_in_use_on_the_second_address() {
        let taken = TcpListener::bind((second(), 0)).unwrap();
        let port = taken.local_addr().unwrap().port();
        let l = both(FIRST, second(), port).unwrap();
        assert_eq!((l.all.len(), l.at), (1, format!("127.0.0.1:{port}")));
        let why = l.refused.unwrap();
        let beside = SocketAddr::new(second(), port);
        assert!(why.starts_with(&format!("{beside}: ")), "{why}");
    }

    /// A host without the second address: 192.0.2.1 is no host's.
    #[test]
    fn a_host_without_the_second_address() {
        let l = both(FIRST, "192.0.2.1".parse().unwrap(), 0).unwrap();
        let at = l.all[0].local_addr().unwrap();
        assert_eq!((l.all.len(), &l.at), (1, &at.to_string()));
        assert_eq!(l.refused, None);
        reached(&l);
    }

    /// `localhost` in any case is the loopback alone, on every host.
    #[test]
    fn localhost_is_the_loopback() {
        for name in ["localhost", "LocalHost"] {
            let l = listen(name, 0).unwrap();
            let port = l.all[0].local_addr().unwrap().port();
            let six = l.all.len() == 2;
            assert_eq!(l.all[0].local_addr().unwrap().ip(), FIRST);
            let mut at = format!("127.0.0.1:{port}");
            if six {
                let other = l.all[1].local_addr().unwrap();
                assert_eq!(other, SocketAddr::new(Ipv6Addr::LOCALHOST.into(), port));
                at += &format!(" and [::1]:{port}");
            }
            assert_eq!((&l.at, &l.refused), (&at, &None));
            reached(&l);
            assert!(!ipv6_loopback("localhost_is_the_loopback") || six);
        }
    }

    /// Another address is taken as it is given, and alone.
    #[test]
    fn an_address_is_taken_as_given() {
        for bind in ["127.0.0.1", "0.0.0.0"] {
            let l = listen(bind, 0).unwrap();
            let at = l.all[0].local_addr().unwrap();
            assert_eq!((l.all.len(), at.ip().to_string()), (1, bind.to_string()));
            assert_eq!((&l.at, &l.refused), (&at.to_string(), &None));
            let e = listen(bind, at.port()).unwrap_err();
            assert!(e.starts_with(&format!("{at}: ")), "{e}");
        }
    }
}
