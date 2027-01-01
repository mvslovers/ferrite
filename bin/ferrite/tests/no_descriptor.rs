//! The device server in a process that has no file descriptor left: it waits
//! until there is one, without a loop that takes the CPU, says so, and then
//! serves again. Alone in its file, as the limit and the CPU time are those of
//! the process.
#![cfg(unix)]

#[path = "common/scratch.rs"]
mod scratch;

use std::fs::File;
use std::io::Write;
use std::net::{SocketAddr, TcpStream};
use std::sync::mpsc::channel;
use std::thread;
use std::time::Duration;

use ferrite::power_on_reset;
use ferrite_cpc::Input;
use ferrite_devices::shared::{Reply, Request, VERSION};
use ferrite_se::config::CpcDirectory;
use rustix::process::{Resource, Rlimit, getrlimit, setrlimit};
use rustix::time::{ClockId, clock_gettime};
use scratch::Scratch;

#[test]
fn a_device_server_without_a_descriptor_waits() {
    let dir = Scratch::new("no-descriptor");
    for d in ["iocds", "profiles/load"] {
        std::fs::create_dir_all(dir.join(d)).unwrap();
    }
    let write = |name: &str, text: &str| std::fs::write(dir.join(name), text).unwrap();
    write(
        "cpc.toml",
        "name = \"TEST\"\nmodel = \"3033\"\nstorage = 1\n\n[tn3270]\nport = 0\n\n\
         [device-server]\nport = 0\n",
    );
    write("profiles/load/default.toml", "address = \"00C\"\n");
    write(
        "iocds/A0.iocp",
        concat!(
            "         ID    MSG1='TEST'\n",
            "         CHPID PATH=((00,0,0)),TYPE=BY\n",
            "         CNTLUNIT CUNUMBR=000,PATH=00,SHARED=N,UNIT=2821,              X\n",
            "               UNITADD=((0C,1))\n",
            "         IODEVICE ADDRESS=00C,UNIT=3505,CUNUMBR=000\n",
        ),
    );
    write("emio.toml", "");
    let limit = getrlimit(Resource::Nofile);
    let few = Rlimit {
        current: Some(100),
        maximum: limit.maximum,
    };
    setrlimit(Resource::Nofile, few).unwrap();
    let (reports, inputs) = channel();
    let on = power_on_reset(&CpcDirectory::open(&dir).unwrap(), "default", reports).unwrap();
    let notes: Vec<String> = on.notes.iter().map(ToString::to_string).collect();
    let server: SocketAddr = notes
        .iter()
        .find_map(|n| n.strip_prefix("FE0111I device server on "))
        .and_then(|n| n.split_once(": ")?.0.parse().ok())
        .unwrap();
    let waiting = socket2::Socket::new(socket2::Domain::IPV4, socket2::Type::STREAM, None).unwrap();
    let mut files = Vec::new();
    while let Ok(f) = File::open("/dev/null") {
        files.push(f);
    }
    waiting.connect(&server.into()).unwrap();
    let cpu = || {
        let t = clock_gettime(ClockId::ProcessCPUTime);
        Duration::new(t.tv_sec as u64, t.tv_nsec as u32)
    };
    let start = cpu();
    thread::sleep(Duration::from_secs(1));
    let took = cpu() - start;
    assert!(took < Duration::from_millis(300), "{took:?}");
    drop((files, TcpStream::from(waiting)));

    let mut client = TcpStream::connect(server).unwrap();
    client
        .set_read_timeout(Some(Duration::from_secs(10)))
        .unwrap();
    let hello = Request::Hello {
        version: VERSION,
        device: 0x148,
    };
    client.write_all(&hello.encode()).unwrap();
    let reply = Reply::read(&mut client).unwrap();
    assert_eq!(reply, Reply::Refused("device 148 is not served".into()));
    let told: Vec<String> = inputs
        .try_iter()
        .filter_map(|i| match i {
            Input::Port { text } => Some(text),
            _ => None,
        })
        .collect();
    let want = format!("the device server on {server}: connections cannot be accepted (");
    assert!(told.len() == 1 && told[0].starts_with(&want), "{told:?}");
}
