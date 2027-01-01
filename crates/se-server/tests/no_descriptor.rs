//! The SE in a process that has no file descriptor left: it waits until there
//! is one, without a loop that takes the CPU, says so, and then serves again.
//! Alone in its file, as the limit and the CPU time are those of the process.
#![cfg(unix)]

mod common;

use std::fs::File;
use std::net::TcpStream;
use std::thread;
use std::time::Duration;

use common::se_with;
use rustix::process::{Resource, Rlimit, getrlimit, setrlimit};
use rustix::time::{ClockId, clock_gettime};

#[test]
fn an_se_without_a_descriptor_waits() {
    let limit = getrlimit(Resource::Nofile);
    let few = Rlimit {
        current: Some(100),
        maximum: limit.maximum,
    };
    setrlimit(Resource::Nofile, few).unwrap();
    let se = se_with("no-descriptor", &[], None);
    let address = se.address.into();
    let waiting = socket2::Socket::new(socket2::Domain::IPV4, socket2::Type::STREAM, None).unwrap();
    let mut files = Vec::new();
    // The SE has served once, and what it opened for its start and for that
    // request it gives back a little later: until then the connection below
    // would be taken.
    se.get("/api/v1/cpcs/TEST/hardware-messages");
    for _ in 0..10 {
        while let Ok(f) = File::open("/dev/null") {
            files.push(f);
        }
        thread::sleep(Duration::from_millis(50));
    }
    waiting.connect(&address).unwrap();
    let cpu = || {
        let t = clock_gettime(ClockId::ProcessCPUTime);
        Duration::new(t.tv_sec as u64, t.tv_nsec as u32)
    };
    let start = cpu();
    thread::sleep(Duration::from_secs(1));
    let took = cpu() - start;
    assert!(took < Duration::from_millis(300), "{took:?}");
    drop((files, TcpStream::from(waiting)));
    let log = se.get("/api/v1/cpcs/TEST/hardware-messages").body;
    let messages = log.as_array().unwrap();
    let told: Vec<&str> = messages
        .iter()
        .filter(|m| m["id"] == "FE0848W")
        .map(|m| m["text"].as_str().unwrap())
        .collect();
    let want = format!("the SE on {}: connections cannot be accepted (", se.address);
    assert!(told.len() == 1 && told[0].starts_with(&want), "{log}");
}
