//! How a client reaches its SE: a connection as a reader, a writer and a
//! shutdown, opened through [`Connect`], so that TLS can come in
//! later as another implementation, and tests run on a duplex in memory.

use std::io::{self, Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use ferrite_http::endable::Endable;
use ferrite_se_api::record::{self, Record};

/// One connection to the SE.
pub struct Connection {
    /// What the SE sends; each read waits as long as
    /// [`Connect::connect`] was told, then fails with `WouldBlock` or
    /// `TimedOut` ([`is_timeout`]).
    pub reader: Box<dyn Read + Send>,
    /// To the SE.
    pub writer: Box<dyn Write + Send>,
    /// Ends the connection both ways, from any thread: a read blocked on
    /// another thread returns, whatever the SE does.
    pub shutdown: Arc<dyn Fn() + Send + Sync>,
}

/// Opens connections to one SE.
pub trait Connect: Send + Sync {
    /// A new connection, whose reads and writes wait at most `timeout`
    /// each.
    fn connect(&self, timeout: Duration) -> io::Result<Connection>;

    /// What a request's `Host` names: the SE's host and port as the
    /// client reaches them.
    fn host(&self) -> &str;
}

/// Whether a read or a write failed for its time-out: `WouldBlock` on
/// Unix, `TimedOut` on Windows and in the duplex.
pub fn is_timeout(e: &io::Error) -> bool {
    matches!(
        e.kind(),
        io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
    )
}

/// TCP to an SE's host and port (D227 (3)): `127.0.0.1:9950`,
/// `[::1]:9950`, `se.lab:9950`, or the local end of the user's own
/// `ssh -L`. Each connection has `TCP_NODELAY`: a request's head and an
/// order's answer are small writes that Nagle's algorithm with the
/// peer's delayed acknowledgement would hold back.
#[derive(Clone, Debug)]
pub struct Tcp {
    address: String,
    connect_timeout: Duration,
    /// The CPC directory of the SE, where it was found by its record.
    recorded: Option<PathBuf>,
}

impl Tcp {
    /// The SE at `address`, its host and port; a connection is tried for
    /// at most 5 s per address the host has.
    pub fn new(address: impl Into<String>) -> Self {
        Self {
            address: address.into(),
            connect_timeout: Duration::from_secs(5),
            recorded: None,
        }
    }

    /// The SE of the record `r`, at the address it names: each connection,
    /// once made and before anything is sent on it, is dropped unless the
    /// SE of the CPC directory runs at that address
    /// ([`record::running_at`], D251 Q4). So the SE's token does not go to
    /// a program that took the port after the SE ended, nor after it
    /// started again on another port.
    pub fn recorded(r: &Record) -> Self {
        let mut tcp = Self::new(r.address.clone());
        tcp.recorded = Some(r.directory.clone());
        tcp
    }

    /// How long a connection is tried, per address.
    pub fn connect_timeout(mut self, timeout: Duration) -> Self {
        self.connect_timeout = timeout;
        self
    }
}

impl Connect for Tcp {
    fn connect(&self, timeout: Duration) -> io::Result<Connection> {
        let mut last = None;
        for address in self.address.to_socket_addrs()? {
            match TcpStream::connect_timeout(&address, self.connect_timeout) {
                Ok(stream) => {
                    if let Some(directory) = &self.recorded {
                        record::running_at(directory, stream.peer_addr()?)?;
                    }
                    return connection(stream, timeout);
                }
                Err(e) => last = Some(e),
            }
        }
        Err(last
            .unwrap_or_else(|| io::Error::new(io::ErrorKind::NotFound, "the host has no address")))
    }

    fn host(&self) -> &str {
        &self.address
    }
}

fn connection(stream: TcpStream, timeout: Duration) -> io::Result<Connection> {
    // A time-out of zero is refused by the socket: no wait at all is
    // taken as the shortest one.
    let timeout = Some(timeout.max(Duration::from_millis(1)));
    stream.set_nodelay(true)?;
    stream.set_read_timeout(timeout)?;
    stream.set_write_timeout(timeout)?;
    let stream = Arc::new(Endable::new(stream));
    let ender = Arc::clone(&stream);
    Ok(Connection {
        reader: Box::new(Half(Arc::clone(&stream))),
        writer: Box::new(Half(stream)),
        shutdown: Arc::new(move || ender.end()),
    })
}

/// The reader or the writer of a connection, which share its one handle.
struct Half(Arc<Endable>);

impl Read for Half {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        (&*self.0).read(buf)
    }
}

impl Write for Half {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        (&*self.0).write(buf)
    }

    fn flush(&mut self) -> io::Result<()> {
        (&*self.0).flush()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::{SocketAddr, TcpListener};
    use std::thread;
    use std::time::Instant;

    #[test]
    fn tcp_connects_with_nodelay_and_its_shutdown_ends_a_blocked_read() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap().to_string();
        let tcp = Tcp::new(&address);
        assert_eq!(tcp.host(), address);
        let mut c = tcp.connect(Duration::from_secs(30)).unwrap();
        // The peer does nothing, not even close: it may hang.
        let (_peer, _) = listener.accept().unwrap();
        let shutdown = c.shutdown.clone();
        let t = thread::spawn(move || {
            let mut buf = [0; 8];
            c.reader.read(&mut buf)
        });
        thread::sleep(Duration::from_millis(50));
        shutdown();
        let start = Instant::now();
        assert_eq!(t.join().unwrap().unwrap(), 0);
        assert!(start.elapsed() < Duration::from_secs(15));
        shutdown();
    }

    #[test]
    fn a_silent_peer_times_out() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let tcp = Tcp::new(listener.local_addr().unwrap().to_string());
        let mut c = tcp.connect(Duration::from_millis(100)).unwrap();
        let (_peer, _) = listener.accept().unwrap();
        let start = Instant::now();
        let e = c.reader.read(&mut [0; 8]).unwrap_err();
        assert!(is_timeout(&e), "{e:?}");
        assert!(start.elapsed() >= Duration::from_millis(90));
    }

    /// A listener gets nothing where no SE of the CPC directory runs, or
    /// where one runs at another address, as after its start on another
    /// port; and the connection where the SE that runs is recorded there.
    #[test]
    fn a_recorded_se_has_its_lock_and_its_address() {
        let dir = std::env::temp_dir().join(format!("ferrite-se-client-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let tcp = Tcp::recorded(&Record::of_this_process("MVS1", &dir, address, "0").unwrap());
        let refused = || {
            let Err(e) = tcp.connect(Duration::from_secs(5)) else {
                panic!("connected without the SE")
            };
            assert_eq!(e.kind(), io::ErrorKind::NotConnected, "{e}");
            let (mut peer, _) = listener.accept().unwrap();
            assert_eq!(peer.read(&mut [0; 8]).unwrap(), 0);
        };
        refused();
        let lock = record::open_lock(&dir).unwrap();
        record::write_address(&dir, address).unwrap();
        refused();
        lock.try_lock().unwrap();
        tcp.connect(Duration::from_secs(5)).unwrap();
        listener.accept().unwrap();
        // The SE started again, not listening yet, and then on another port.
        record::clear_address(&dir).unwrap();
        refused();
        let other = TcpListener::bind("127.0.0.1:0").unwrap();
        record::write_address(&dir, other.local_addr().unwrap()).unwrap();
        refused();
        drop(lock);
        refused();
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_refused_connection_is_an_error() {
        // A free port, and not one the system chose: once free again, it
        // may be another test's. These are below the ones it chooses from,
        // and other tests begin at other ones. That it can be bound is not
        // enough: macOS gives 127.0.0.1 also where a program listens at all
        // addresses, and that program then takes the connection.
        let address = (32_512..32_768)
            .map(|port| SocketAddr::from(([127, 0, 0, 1], port)))
            .find(|at| {
                TcpListener::bind(at).is_ok()
                    && TcpStream::connect_timeout(at, Duration::from_secs(1)).is_err()
            })
            .unwrap();
        let connected = Tcp::new(address.to_string()).connect(Duration::from_secs(1));
        assert!(connected.is_err(), "{address} took the connection");
        assert!(Tcp::new("no-port").connect(Duration::from_secs(1)).is_err());
    }
}
