//! The SE's listeners on `[se] listen`.
//!
//! An SE that listens on every address, `0.0.0.0` or `[::]`, is reached
//! on this host by the loopback one, and its clients send their token
//! there (D251 Q4). Linux refuses any other listener on the port then. On
//! macOS and the BSDs, though, another program can listen on
//! `127.0.0.1:<port>` beside one on `0.0.0.0:<port>`, and gets the
//! connections to the loopback address, as the more specific. So the SE
//! listens on the loopback address itself first, and then on every
//! address, wherever the host is not Linux, which refuses the two
//! listeners of one program as well.

use std::io;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, TcpListener, TcpStream};

/// The loopback address of the family of `ip`, where `ip` is that of
/// every address.
fn loopback_of(ip: IpAddr) -> Option<IpAddr> {
    ip.is_unspecified().then_some(match ip {
        IpAddr::V4(_) => Ipv4Addr::LOCALHOST.into(),
        IpAddr::V6(_) => Ipv6Addr::LOCALHOST.into(),
    })
}

/// Where a client on this host reaches a listener on `address`: itself, or
/// the loopback address for one of every address.
pub(crate) fn reached(address: SocketAddr) -> SocketAddr {
    loopback_of(address.ip()).map_or(address, |ip| SocketAddr::new(ip, address.port()))
}

/// Listens on the first of `addresses` it can: the listener, and that of
/// the loopback address beside it where the host wants one.
pub(crate) fn listen(addresses: &[SocketAddr]) -> io::Result<(TcpListener, Option<TcpListener>)> {
    let mut last = io::Error::new(io::ErrorKind::NotFound, "the host has no address");
    for address in addresses {
        match on(*address) {
            Ok(listeners) => return Ok(listeners),
            Err(e) => last = e,
        }
    }
    Err(last)
}

/// The next connection to `listener`, which no process that the SE starts
/// inherits, or a CPC process, which outlives its SE, would hold it open.
/// std's `accept` gives such a handle on Windows 11, but one that is
/// inherited on Wine; socket2 clears the flag itself, whatever the host.
/// What a clone does is told in [`crate::socket`].
pub(crate) fn accept(listener: &TcpListener) -> io::Result<TcpStream> {
    let (stream, _) = socket2::SockRef::from(listener).accept()?;
    Ok(stream.into())
}

/// Whether accept() failed for one connection alone, whose client went
/// before it was accepted.
pub(crate) fn of_one(e: &io::Error) -> bool {
    use io::ErrorKind::{ConnectionAborted, ConnectionReset, Interrupted};
    matches!(e.kind(), ConnectionAborted | ConnectionReset | Interrupted)
}

/// How often a free port is taken anew that the loopback address had free
/// and another address had not.
const TRIES: usize = 16;

fn on(address: SocketAddr) -> io::Result<(TcpListener, Option<TcpListener>)> {
    let Some(ip) = loopback_of(address.ip()).filter(|_| !cfg!(target_os = "linux")) else {
        return Ok((TcpListener::bind(address)?, None));
    };
    let mut tries = if address.port() == 0 { TRIES } else { 1 };
    loop {
        tries -= 1;
        let loopback = match TcpListener::bind((ip, address.port())) {
            Ok(l) => l,
            // A host without the loopback address of this family: nobody
            // else has it either.
            Err(e) if e.kind() == io::ErrorKind::AddrNotAvailable => {
                return Ok((TcpListener::bind(address)?, None));
            }
            Err(e) => return Err(e),
        };
        let port = loopback.local_addr()?.port();
        match TcpListener::bind((address.ip(), port)) {
            Ok(every) => return Ok((every, Some(loopback))),
            Err(e) if e.kind() == io::ErrorKind::AddrInUse && tries > 0 => {}
            Err(e) => return Err(e),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// On every host: with the SE on every address no other program gets
    /// the loopback one, and a connection there comes to the SE.
    #[test]
    fn no_other_listener_gets_the_loopback_address() {
        for (every, loopback) in [
            (
                IpAddr::from(Ipv4Addr::UNSPECIFIED),
                IpAddr::from(Ipv4Addr::LOCALHOST),
            ),
            (Ipv6Addr::UNSPECIFIED.into(), Ipv6Addr::LOCALHOST.into()),
        ] {
            // A host without IPv6 has nothing to look at.
            if every.is_ipv6() && TcpListener::bind((loopback, 0)).is_err() {
                continue;
            }
            let (listener, beside) = listen(&[SocketAddr::new(every, 0)]).unwrap();
            let address = listener.local_addr().unwrap();
            assert_eq!(address.ip(), every);
            let at = reached(address);
            assert_eq!(at, SocketAddr::new(loopback, address.port()));
            let e = TcpListener::bind(at).expect_err("another listener on the loopback address");
            assert_eq!(e.kind(), io::ErrorKind::AddrInUse, "{e}");
            let client = TcpStream::connect(at).unwrap();
            let own = beside.as_ref().unwrap_or(&listener);
            let (_, peer) = own.accept().unwrap();
            assert_eq!(peer, client.local_addr().unwrap());
        }
    }

    #[test]
    fn one_address_has_one_listener() {
        let (listener, beside) = listen(&["127.0.0.1:0".parse().unwrap()]).unwrap();
        assert!(beside.is_none());
        let address = listener.local_addr().unwrap();
        assert_eq!(reached(address), address);
        assert!(listen(&[address]).is_err());
        assert!(listen(&[]).is_err());
    }
}
