//! The servers of a process that has no file descriptor left: they wait
//! until there is one, without a loop that takes the CPU, and then serve
//! again. Alone in its file, as the limit and the CPU time are those of the
//! process.
#![cfg(unix)]

#[path = "../src/free_port.rs"]
mod free_port;

use std::fs::File;
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::sync::mpsc::channel;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use ferrite_devices::ctca::Ctca;
use ferrite_devices::ctce::HEADER;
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
    let socket = || socket2::Socket::new(socket2::Domain::IPV4, socket2::Type::STREAM, None);
    let to_link = socket().unwrap();
    let waiting = socket().unwrap();
    let notes = Arc::new(Mutex::new(Vec::new()));
    let to = Arc::clone(&notes);
    let _link = ctce::link(
        ctce::Endpoint {
            bind: "127.0.0.1".parse().unwrap(),
            lport: port,
            partner: "127.0.0.1:1".parse().unwrap(),
            device: 0x500,
        },
        receiver,
        move |note| to.lock().unwrap().push(note),
    );
    thread::sleep(Duration::from_millis(300));
    let mut files = Vec::new();
    fill(&mut files);
    let link_at = SocketAddr::from(([127, 0, 0, 1], port)).into();
    to_link.connect(&link_at).unwrap();
    waiting.connect(&link_at).unwrap();
    let mut took = vec![("a CTCE link", cpu_of_a_second())];
    fill(&mut files);

    let mut registry = Registry::default();
    registry.add(0x240, None, None);
    let (events, received) = channel::<Event>();
    let (tell, told) = channel::<String>();
    let tells = || {
        let tell = tell.clone();
        move |text| tell.send(text).unwrap()
    };
    server::serve(displays.0, Arc::new(Mutex::new(registry)), events);
    took.push(("the 3270 displays", cpu_of_a_second()));
    teletype::serve(
        teletypes.0,
        vec![(line(), Station::Teletype(Terminal::default()))],
        tells(),
    );
    took.push(("the telnet lines", cpu_of_a_second()));
    bsc::serve(
        line(),
        bsc::Endpoints {
            listen: vec![bsc_line.0],
            ..Default::default()
        },
        tells(),
    );
    took.push(("a BSC line", cpu_of_a_second()));
    for (who, time) in &took {
        assert!(*time < Duration::from_millis(300), "{who}: {took:?}");
    }

    // Each tells it, and once, however often it tries.
    let ports = received.try_iter().map(|e| match e {
        Event::Port { text } => text,
        e => panic!("{e:?}"),
    });
    let texts: Vec<String> = ports.chain(told.try_iter()).collect();
    assert_eq!(texts.len(), 3, "{texts:?}");
    for text in &texts {
        assert!(text.contains("connections cannot be accepted ("), "{text}");
    }
    let server = format!("the TN3270 server on {}: ", displays.1);
    assert!(texts[0].starts_with(&server), "{texts:?}");
    let notes = notes.lock().unwrap();
    let of_link = |n: &&ctce::Note| matches!(n, ctce::Note::NotAccepted(_));
    assert_eq!(notes.iter().filter(of_link).count(), 1, "{notes:?}");
    drop(notes);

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
        // The link kept its listener, and with it the connection that
        // waited: it reads the hello, which is not the partner's, and ends
        // the connection in order. One of a closed listener is reset.
        let mut waiting = TcpStream::from(waiting);
        waiting
            .set_read_timeout(Some(Duration::from_secs(10)))
            .unwrap();
        waiting.write_all(&[0; HEADER]).unwrap();
        assert_eq!(waiting.read(&mut [0]).unwrap(), 0);
    }
}
