//! The listeners of a CPC on one address and port: the TN3270 server's, a
//! socket reader's, and those of a 2703's telnet and BSC lines.
//!
//! `localhost` is the two loopback addresses 127.0.0.1 and ::1 (D257), as a
//! client that is given the name may try either, and some try ::1 alone.
//! The two are constants: the host's resolver is not asked, so the name
//! never opens a port to another host. 127.0.0.1 is needed, ::1 is not: a
//! host without it is served at 127.0.0.1 alone.

use std::collections::BTreeSet;
use std::io::{self, ErrorKind};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, TcpListener, TcpStream};
use std::thread;
use std::time::{Duration, Instant};

use crate::room::TOLD_EVERY;

/// The name of both loopback addresses, in any case of its letters.
pub const LOCALHOST: &str = "localhost";

/// How often port 0 takes another free port, as ::1 does not have the one
/// that is free on 127.0.0.1.
const TRIES: usize = 16;

/// How long a server waits when its listener gives no connection but an
/// error.
pub const PAUSE: Duration = Duration::from_millis(250);

/// A listener, and what is told of it.
pub struct Door {
    listener: TcpListener,
    failures: Failures,
    /// The last connection could not be held ([`Self::failed`]).
    failed: bool,
    tell: Box<dyn Fn(String) + Send>,
}

impl Door {
    /// `tell` gets the text for the operator when `listener` can give no
    /// connection, without where it listens.
    pub fn new(listener: TcpListener, tell: impl Fn(String) + Send + 'static) -> Self {
        Self {
            listener,
            failures: Failures::default(),
            failed: false,
            tell: Box::new(tell),
        }
    }

    /// The next connection, waited for. After an error that can last the
    /// listener is asked again after a [`PAUSE`]: without a free file
    /// descriptor each call gives it at once.
    pub fn accept(&mut self) -> (TcpStream, SocketAddr) {
        let Self {
            listener,
            failures,
            failed,
            tell,
        } = self;
        if !std::mem::take(failed) {
            failures.over();
        }
        accepted(
            || listener.accept(),
            |e| {
                if let Some(text) = failures.text(e) {
                    tell(text);
                }
                thread::sleep(PAUSE);
            },
        )
    }

    /// The host gave the last connection and cannot hold it, as without a
    /// free file descriptor or a thread: it is closed, and told as one not accepted.
    pub fn failed(&mut self, e: &io::Error) {
        self.failed = true;
        if let Some(text) = self.failures.text(e) {
            (self.tell)(text);
        }
    }
}

/// Does `work` on a thread of its own, called `name`. Not
/// [`std::thread::spawn`], which panics without a thread: in the thread that
/// accepts connections that would end the port.
///
/// # Errors
///
/// The host's, if it gives no thread. `work` is dropped then, and the
/// connection with it.
pub fn start(name: &str, work: impl FnOnce() + Send + 'static) -> io::Result<()> {
    thread::Builder::new()
        .name(name.into())
        .spawn(work)
        .map(drop)
}

/// The errors of a listener that gives no connection: told once until it gives
/// one, and at most once in [`TOLD_EVERY`].
#[derive(Debug, Default)]
pub struct Failures {
    told: Option<Instant>,
    /// It was told, and no connection was taken since.
    lasts: bool,
}

impl Failures {
    /// The text for the operator, if this one is told. The others are not
    /// counted: it is one trouble, asked again and again.
    pub fn text(&mut self, e: &io::Error) -> Option<String> {
        if self.lasts || self.told.is_some_and(|t| t.elapsed() < TOLD_EVERY) {
            return None;
        }
        self.lasts = true;
        self.told = Some(Instant::now());
        Some(format!(
            "connections cannot be accepted ({e}); tried again until they can"
        ))
    }

    /// A connection was taken.
    pub fn over(&mut self) {
        self.lasts = false;
    }
}

/// What `accept` gives at last, with a `pause` after each error that is not
/// of one connection alone.
fn accepted<T>(mut accept: impl FnMut() -> io::Result<T>, mut pause: impl FnMut(&io::Error)) -> T {
    loop {
        match accept() {
            Ok(connection) => return connection,
            Err(e) if of_one(&e) => {}
            Err(e) => pause(&e),
        }
    }
}

/// Whether accept() failed for one connection alone, whose client went
/// before it was accepted: the next one may wait.
pub fn of_one(e: &io::Error) -> bool {
    matches!(
        e.kind(),
        ErrorKind::ConnectionAborted | ErrorKind::ConnectionReset | ErrorKind::Interrupted
    )
}

/// The listeners of one `bind` and port.
#[derive(Debug)]
pub struct Listeners {
    /// Each is to be served; for `localhost` the first is that of
    /// 127.0.0.1.
    pub all: Vec<TcpListener>,
    /// Where they listen, for the operator: `127.0.0.1:3270 and
    /// [::1]:3270`, with the port the system chose for port 0; another
    /// address than `localhost` as it was given ([`address`]).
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

/// Whether `bind` is [`LOCALHOST`] or one of its two addresses.
pub fn is_part_of_localhost(bind: &str) -> bool {
    is_localhost(bind)
        || bind.parse().is_ok_and(|a: IpAddr| {
            [Ipv4Addr::LOCALHOST.into(), Ipv6Addr::LOCALHOST.into()].contains(&a)
        })
}

/// Puts the telnet lines of one port together, each given by its `bind` and
/// its port: where one of the port is on [`LOCALHOST`], those on 127.0.0.1
/// and ::1 are on it too, as these are parts of it (D257). The `bind` of
/// each line of such a group becomes [`LOCALHOST`]; the others stay as they
/// are. The CPC listens so, and the import tells of ports so.
pub fn group_telnet_lines<'a>(lines: impl IntoIterator<Item = (&'a mut String, u16)>) {
    let lines: Vec<_> = lines.into_iter().collect();
    let on_localhost: BTreeSet<u16> = lines
        .iter()
        .filter(|(bind, _)| is_localhost(bind))
        .map(|(_, port)| *port)
        .collect();
    for (bind, port) in lines {
        if on_localhost.contains(&port) && is_part_of_localhost(bind) {
            *bind = LOCALHOST.into();
        }
    }
}

/// `bind` and `port` for the operator, an IPv6 address in brackets.
pub fn address(bind: &str, port: u16) -> String {
    if bind.contains(':') && !bind.starts_with('[') {
        format!("[{bind}]:{port}")
    } else {
        format!("{bind}:{port}")
    }
}

/// Listens on the port `port` of `bind`; the address and why, if it cannot.
pub fn listen(bind: &str, port: u16) -> Result<Listeners, String> {
    if is_localhost(bind) {
        return both(Ipv4Addr::LOCALHOST.into(), Ipv6Addr::LOCALHOST.into(), port);
    }
    let refused = |e| format!("{}: {e}", address(bind, port));
    let listener = TcpListener::bind((bind, port)).map_err(refused)?;
    let port = listener.local_addr().map_err(refused)?.port();
    Ok(Listeners {
        all: vec![listener],
        at: address(bind, port),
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

    /// A second address for [`both`] in the test `test`: ::1 where the host
    /// has it, else 127.0.0.2, which Linux and Windows have without a
    /// setting. macOS does not: a host with neither leaves the test out,
    /// and says so.
    fn second(test: &str) -> Option<IpAddr> {
        let other = IpAddr::from(Ipv4Addr::new(127, 0, 0, 2));
        let has = |a: &IpAddr| TcpListener::bind((*a, 0)).is_ok();
        [Ipv6Addr::LOCALHOST.into(), other]
            .into_iter()
            .find(has)
            .or_else(|| {
                assert!(!ipv6_loopback(test));
                None
            })
    }

    /// Each of `l` takes a connection at its own address.
    fn reached(l: &Listeners) {
        for listener in &l.all {
            let client = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
            let (_, peer) = listener.accept().unwrap();
            assert_eq!(peer, client.local_addr().unwrap());
        }
    }

    /// Each error that can last has its pause, one of a single connection
    /// none.
    #[test]
    fn an_error_that_lasts_is_not_asked_again_at_once() {
        let mut answers = [
            Err(ErrorKind::Other),
            Err(ErrorKind::ConnectionAborted),
            Err(ErrorKind::OutOfMemory),
            Ok(7),
            Ok(8),
        ]
        .into_iter();
        let mut pauses = 0;
        let got = accepted(
            || answers.next().unwrap().map_err(io::Error::from),
            |_| pauses += 1,
        );
        assert_eq!((got, pauses), (7, 2));
        assert_eq!(answers.next(), Some(Ok(8)));
    }

    #[test]
    fn errors_of_a_listener_are_told_seldom() {
        let mut f = Failures::default();
        let e = io::Error::other("no descriptor");
        let want = "connections cannot be accepted (no descriptor); tried again until they can";
        assert_eq!(f.text(&e).as_deref(), Some(want));
        assert_eq!(f.text(&e), None);
        // A time later too, until a connection came; and then not at once.
        f.told = Instant::now().checked_sub(TOLD_EVERY);
        assert_eq!(f.text(&e), None);
        f.over();
        assert_eq!(f.text(&e).as_deref(), Some(want));
        f.over();
        assert_eq!(f.text(&e), None);
    }

    #[test]
    fn two_addresses_have_one_port() {
        let Some(second) = second("two_addresses_have_one_port") else {
            return;
        };
        let l = both(FIRST, second, 0).unwrap();
        let port = l.all[0].local_addr().unwrap().port();
        let (first, beside) = (SocketAddr::new(FIRST, port), SocketAddr::new(second, port));
        let at: Vec<SocketAddr> = l.all.iter().map(|l| l.local_addr().unwrap()).collect();
        assert_eq!(at, [first, beside]);
        assert_eq!(l.at, format!("{first} and {beside}"));
        assert_eq!(l.refused, None);
        reached(&l);
        // The first address is needed.
        let e = both(FIRST, second, port).unwrap_err();
        assert!(e.starts_with(&format!("{first}: ")), "{e}");
    }

    /// The second address has another program on the port: it is told, and
    /// the first one serves. The port is not one the system chose: on the
    /// first address that one may be another socket's. It is below those,
    /// and free on both.
    #[test]
    fn a_port_in_use_on_the_second_address() {
        let Some(second) = second("a_port_in_use_on_the_second_address") else {
            return;
        };
        let taken = (32_000..32_768)
            .find_map(|port| {
                let taken = TcpListener::bind((second, port)).ok()?;
                TcpListener::bind((FIRST, port)).ok()?;
                Some(taken)
            })
            .unwrap();
        let port = taken.local_addr().unwrap().port();
        let l = both(FIRST, second, port).unwrap();
        assert_eq!((l.all.len(), l.at), (1, format!("127.0.0.1:{port}")));
        let why = l.refused.unwrap();
        let beside = SocketAddr::new(second, port);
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

    /// An IPv6 address is told in brackets, whether the host has it or not.
    #[test]
    fn an_address_for_the_operator() {
        for (bind, at) in [
            ("127.0.0.1", "127.0.0.1:3505"),
            ("localhost", "localhost:3505"),
            ("::1", "[::1]:3505"),
            ("::", "[::]:3505"),
        ] {
            assert_eq!(address(bind, 3505), at);
        }
        // 2001:db8::1 is no host's.
        let e = listen("2001:db8::1", 3505).unwrap_err();
        assert!(e.starts_with("[2001:db8::1]:3505: "), "{e}");
    }

    #[test]
    fn what_is_part_of_localhost() {
        for bind in [
            "localhost",
            "LocalHost",
            "127.0.0.1",
            "::1",
            "0:0:0:0:0:0:0:1",
        ] {
            assert!(is_part_of_localhost(bind), "{bind}");
        }
        for bind in ["127.0.0.2", "0.0.0.0", "::", "192.0.2.1", "myhost"] {
            assert!(!is_part_of_localhost(bind), "{bind}");
        }
    }

    /// A line on `localhost` takes those of its port on 127.0.0.1 and ::1
    /// with it, wherever it stands among them, and no others.
    #[test]
    fn telnet_lines_of_one_port() {
        let mut lines = [
            ("127.0.0.1", 4000, "localhost"),
            ("0:0:0:0:0:0:0:1", 4000, "localhost"),
            ("::ffff:127.0.0.1", 4000, "::ffff:127.0.0.1"),
            ("0.0.0.0", 4000, "0.0.0.0"),
            ("LocalHost", 4000, "localhost"),
            ("::1", 4000, "localhost"),
            // No line of this port is on `localhost`.
            ("127.0.0.1", 4001, "127.0.0.1"),
            ("::1", 4001, "::1"),
        ]
        .map(|(bind, port, group)| (bind.to_string(), port, group));
        group_telnet_lines(lines.iter_mut().map(|(bind, port, _)| (bind, *port)));
        for (bind, port, group) in &lines {
            assert_eq!(bind, group, "{port}");
        }
    }

    /// Another address is taken as it is given, and alone.
    #[test]
    fn an_address_is_taken_as_given() {
        let six = ipv6_loopback("an_address_is_taken_as_given").then_some("::1");
        for bind in ["127.0.0.1", "0.0.0.0"].into_iter().chain(six) {
            let l = listen(bind, 0).unwrap();
            let at = l.all[0].local_addr().unwrap();
            assert_eq!((l.all.len(), at.ip().to_string()), (1, bind.to_string()));
            assert_eq!((&l.at, &l.refused), (&at.to_string(), &None));
            let e = listen(bind, at.port()).unwrap_err();
            assert!(e.starts_with(&format!("{at}: ")), "{e}");
        }
    }
}
