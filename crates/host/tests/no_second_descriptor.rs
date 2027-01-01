//! A call that the host can accept but not serve: Linux has kept a file
//! descriptor for the accept() that waits, and has none for the second handle
//! of the connection. (macOS has none for the connection either.) The
//! operator is told. Alone in its file, as the limit is that of the process.
#![cfg(unix)]

use std::fs::File;
use std::net::TcpListener;
use std::sync::Arc;
use std::sync::mpsc::channel;
use std::thread;
use std::time::Duration;

use ferrite_devices::ibm2703::{Line, Pace};
use ferrite_host::teletype::{self, Station};
use ferrite_host::{bsc, ibm2741};
use rustix::process::{Resource, Rlimit, getrlimit, setrlimit};

#[test]
fn a_call_that_cannot_be_served_is_told() {
    let limit = getrlimit(Resource::Nofile);
    let few = Rlimit {
        current: Some(100),
        maximum: limit.maximum,
    };
    setrlimit(Resource::Nofile, few).unwrap();
    let (tell, told) = channel::<String>();
    let line = || Line::new(false, Pace::Host, Arc::new(|| {}));
    let mut ports = Vec::new();
    for station in [
        Some(Station::Teletype(teletype::Terminal::default())),
        Some(Station::Ibm2741(ibm2741::Terminal::new(
            ibm2741::Code::default(),
        ))),
        None,
    ] {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let at = listener.local_addr().unwrap();
        let caller =
            socket2::Socket::new(socket2::Domain::IPV4, socket2::Type::STREAM, None).unwrap();
        let tell = tell.clone();
        let tell = move |text| tell.send(text).unwrap();
        match station {
            Some(s) => teletype::serve(listener, vec![(line(), s)], tell),
            None => {
                let listen = vec![listener];
                let only = bsc::Endpoints {
                    listen,
                    ..Default::default()
                };
                bsc::serve(line(), only, tell);
            }
        }
        ports.push((at, caller));
    }
    let mut files = Vec::new();
    for (at, caller) in ports {
        // The servers wait in accept(), each with its descriptor.
        thread::sleep(Duration::from_millis(100));
        while let Ok(f) = File::open("/dev/null") {
            files.push(f);
        }
        caller.connect(&at.into()).unwrap();
        let text = told.recv_timeout(Duration::from_secs(10)).unwrap();
        assert!(text.contains("connections cannot be accepted ("), "{text}");
    }
}
