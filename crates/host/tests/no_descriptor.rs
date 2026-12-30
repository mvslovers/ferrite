//! The servers of a process that has no file descriptor left: they wait
//! until there is one, without a loop that takes the CPU, and then serve
//! again. Alone in its file, as the limit and the CPU time are those of the
//! process.
#![cfg(unix)]

#[path = "../src/free_port.rs"]
mod free_port;

use std::fs::File;
use std::io::Read;
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::sync::mpsc::channel;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use ferrite_devices::ctca::Ctca;
use ferrite_devices::ibm2703::{Line, Pace};
use ferrite_host::server::{self, Event, Registry};
use ferrite_host::teletype::{self, Station, Terminal};
use ferrite_host::{bsc, ctce};
use rustix::process::{Resource, Rlimit, getrlimit, setrlimit};
use rustix::time::{ClockId, clock_gettime};

/// The CPU time this process takes in a second.
fn cpu_of_a_second() -> Duration {
    let now = || {
        let t = clock_gettime(ClockId::ProcessCPUTime);
        Duration::new(t.tv_sec as u64, t.tv_nsec as u32)
    };
    let start = now();
    thread::sleep(Duration::from_secs(1));
    now() - start
}

/// Takes every descriptor that is left.
fn fill(files: &mut Vec<File>) {
    while let Ok(f) = File::open("/dev/null") {
        files.push(f);
    }
}

fn client(server: SocketAddr) -> TcpStream {
    let client = TcpStream::connect(server).unwrap();
    client
        .set_read_timeout(Some(Duration::from_secs(10)))
        .unwrap();
    client
}

/// A listener, its address, and a client that waits before the server is
/// there.
fn listener() -> (TcpListener, SocketAddr, TcpStream) {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let at = l.local_addr().unwrap();
    (l, at, client(at))
}

fn line() -> Arc<Line> {
    Line::new(true, Pace::Host, Arc::new(|| {}))
}

#[test]
fn a_server_without_a_descriptor_waits() {
    let limit = getrlimit(Resource::Nofile);
    setrlimit(
        Resource::Nofile,
        Rlimit {
            current: Some(100),
            maximum: limit.maximum,
        },
    )
    .unwrap();
    let displays = listener();
    let teletypes = listener();
    let bsc_line = listener();
    // The link listens itself; the connection that it takes with the
    // descriptor it has is made once no other is left.
    let port = free_port::free_port();
    let (_side, receiver) = Ctca::side(Arc::new(|| {}));
    let to_link = socket2::Socket::new(socket2::Domain::IPV4, socket2::Type::STREAM, None).unwrap();
    let _link = ctce::link(
        ctce::Endpoint {
            bind: "127.0.0.1".parse().unwrap(),
            lport: port,
            partner: "127.0.0.1:1".parse().unwrap(),
            device: 0x500,
        },
        receiver,
        |_| {},
    );
    thread::sleep(Duration::from_millis(300));
    let mut files = Vec::new();
    fill(&mut files);
    to_link
        .connect(&SocketAddr::from(([127, 0, 0, 1], port)).into())
        .unwrap();
    let mut took = vec![("a CTCE link", cpu_of_a_second())];
    fill(&mut files);

    let mut registry = Registry::default();
    registry.add(0x240, None, None);
    let (events, _received) = channel::<Event>();
    server::serve(displays.0, Arc::new(Mutex::new(registry)), events);
    took.push(("the 3270 displays", cpu_of_a_second()));
    teletype::serve(
        teletypes.0,
        vec![(line(), Station::Teletype(Terminal::default()))],
    );
    took.push(("the telnet lines", cpu_of_a_second()));
    bsc::serve(
        line(),
        bsc::Endpoints {
            listen: vec![bsc_line.0],
            ..Default::default()
        },
    );
    took.push(("a BSC line", cpu_of_a_second()));
    for (who, time) in &took {
        assert!(*time < Duration::from_millis(300), "{who}: {took:?}");
    }

    drop(files);
    // The telnet negotiation, the lines' answer to a call that nobody takes.
    let served = |mut display: TcpStream, mut teletype: TcpStream, mut bsc: TcpStream| {
        assert_eq!(display.read(&mut [0]).unwrap(), 1);
        let mut busy = Vec::new();
        teletype.read_to_end(&mut busy).unwrap();
        assert_eq!(busy, teletype::BUSY);
        assert_eq!(bsc.read(&mut [0]).unwrap(), 0);
    };
    served(client(displays.1), client(teletypes.1), client(bsc_line.1));
    // macOS closes a waiting connection that it cannot give to the server.
    if cfg!(not(target_os = "macos")) {
        served(displays.2, teletypes.2, bsc_line.2);
    }
}
