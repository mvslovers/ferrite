//! The load at power-on that waits for a client (`load_waits_for` of the
//! reset profile): the program runs once a TN3270 client has the display,
//! not while it is at the session menu or owes the answer to the server's
//! query; `load` loads at once, and only once; what else starts or resets
//! the CPUs ends the wait.

mod common;

use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::path::Path;
use std::sync::mpsc::Receiver;
use std::thread;
use std::time::{Duration, Instant};

use common::{Run, Scratch, cpc, directory, ended, printed, start_env, start_with};
use ferrite_host::client::{Client, QUERY_REPLY, bytes};

/// A CPC directory whose load waits for `device`: two displays, 040 and
/// 041, a 3215 for telnet clients, 01F, and the integrated console 009.
fn bed(name: &str, device: &str) -> Scratch {
    let dir = directory(name);
    cpc(&dir);
    let add = |name: &str, text: &str| {
        let path = dir.join(name);
        let before = std::fs::read_to_string(&path).unwrap_or_default();
        std::fs::write(&path, before + text).unwrap();
    };
    add(
        "iocds/A0.iocp",
        "         CNTLUNIT CUNUMBR=040,PATH=00,SHARED=N,UNIT=3274,              X\n\
         \x20              UNITADD=((40,2))\n\
         \x20        CNTLUNIT CUNUMBR=01F,PATH=00,SHARED=N,UNIT=3215,              X\n\
         \x20              UNITADD=((1F,1))\n\
         \x20        CNTLUNIT CUNUMBR=009,PATH=00,SHARED=N,UNIT=3215,              X\n\
         \x20              UNITADD=((09,1))\n\
         \x20        IODEVICE ADDRESS=(040,2),UNIT=3278,MODEL=2,CUNUMBR=040\n\
         \x20        IODEVICE ADDRESS=01F,UNIT=3215,CUNUMBR=01F\n\
         \x20        IODEVICE ADDRESS=009,UNIT=3215,CUNUMBR=009\n",
    );
    add(
        "emio.toml",
        "[device.\"01F\"]\nbackend = \"telnet\"\n\
         [device.\"009\"]\nbackend = \"integrated\"\n",
    );
    std::fs::create_dir_all(dir.join("profiles/reset")).unwrap();
    add(
        "profiles/reset/default.toml",
        &format!("load_waits_for = \"{device}\"\n"),
    );
    dir
}

/// Waits for a line of standard error that contains `text`.
fn line(received: &Receiver<String>, seen: &mut Vec<String>, text: &str) -> String {
    let end = Instant::now() + Duration::from_secs(15);
    loop {
        if let Some(l) = seen.iter().find(|l| l.contains(text)) {
            return l.clone();
        }
        assert!(Instant::now() < end, "no line with {text:?}: {seen:?}");
        if let Ok(l) = received.recv_timeout(Duration::from_millis(100)) {
            seen.push(l);
        }
    }
}

/// The address of the TN3270 server, once the load waits.
fn waiting(received: &Receiver<String>, seen: &mut Vec<String>) -> SocketAddr {
    let m = line(received, seen, "FE0241I");
    let at = m.split(" on ").nth(2).unwrap().split(' ').next().unwrap();
    at.parse().unwrap_or_else(|e| panic!("{m}: {e}"))
}

/// Nothing is loaded within half a second, in which the device is looked
/// at several times.
fn not_loaded(dir: &Path, received: &Receiver<String>, seen: &mut Vec<String>) {
    thread::sleep(Duration::from_millis(500));
    seen.extend(received.try_iter());
    let printed = std::fs::read_to_string(dir.join("prt.txt")).unwrap_or_default();
    assert!(!printed.contains("READY"), "{seen:?}");
    assert!(!seen.iter().any(|l| l.contains("FE0302I")), "{seen:?}");
}

fn command(child: &mut Run, text: &str) {
    writeln!(child.stdin.as_mut().unwrap(), "{text}").unwrap();
}

fn quit(mut child: Run, received: &Receiver<String>, mut seen: Vec<String>) -> Vec<String> {
    command(&mut child, "quit");
    let status = ended(&mut child, &seen);
    seen.extend(received.iter());
    assert!(status.success(), "{status:?}: {seen:?}");
    seen
}

fn count(seen: &[String], text: &str) -> usize {
    seen.iter().filter(|l| l.contains(text)).count()
}

/// A client at the session menu has no display, and one that owes the
/// reply to the query has one that is not ready: the load waits on. With
/// the display ready it begins, once.
#[test]
fn the_load_waits_until_a_client_has_the_display() {
    let dir = bed("waits-client", "040");
    let (child, received) = start_with(&dir, &[]);
    let mut seen = Vec::new();
    let at = waiting(&received, &mut seen);
    let m = line(&received, &mut seen, "FE0241I");
    assert!(
        m.contains("waits for a client on 040") && m.contains("LU name 040; `load` loads"),
        "{m}"
    );
    let menu = Client::connect(at, "MENU");
    let other = Client::connect(at, "041");
    not_loaded(&dir, &received, &mut seen);
    // The query is not answered yet, for which there are 5 s.
    let mut client = Client::connect_as(at, "040", "IBM-DYNAMIC");
    client.queried();
    not_loaded(&dir, &received, &mut seen);
    client.send(&bytes(QUERY_REPLY));
    printed(&dir, &received, &mut seen);
    line(&received, &mut seen, "FE0302I load by profile default");
    drop((menu, other, client));
    let seen = quit(child, &received, seen);
    assert_eq!(count(&seen, "FE0242I"), 1, "{seen:?}");
    assert_eq!(count(&seen, "FE0302I"), 1, "{seen:?}");
}

/// `load` ends the wait, one that fails does not; the client that comes
/// then loads nothing.
#[test]
fn a_load_at_the_prompt_does_not_wait() {
    let dir = bed("waits-load", "040");
    let (mut child, received) = start_with(&dir, &[]);
    let mut seen = Vec::new();
    let at = waiting(&received, &mut seen);
    command(&mut child, "load missing");
    line(&received, &mut seen, "FE0300E");
    command(&mut child, "display psw");
    line(&received, &mut seen, "FE0306I");
    not_loaded(&dir, &received, &mut seen);
    assert_eq!(count(&seen, "FE0242I"), 0, "{seen:?}");
    command(&mut child, "load");
    printed(&dir, &received, &mut seen);
    line(&received, &mut seen, "FE0242I");
    let client = Client::connect(at, "040");
    thread::sleep(Duration::from_millis(500));
    drop(client);
    let seen = quit(child, &received, seen);
    assert_eq!(count(&seen, "FE0302I"), 1, "{seen:?}");
}

/// A `load` whose IPL fails has reset the system: the operator has taken
/// over, and the client that comes then loads nothing.
#[test]
fn a_load_that_fails_after_its_reset_ends_the_wait() {
    let dir = bed("waits-fails", "040");
    std::fs::write(dir.join("profiles/load/fails.toml"), "address = \"041\"\n").unwrap();
    let (mut child, received) = start_with(&dir, &[]);
    let mut seen = Vec::new();
    let at = waiting(&received, &mut seen);
    command(&mut child, "load fails");
    let m = line(&received, &mut seen, "FE0300E");
    assert!(m.contains("IPL from 041 failed"), "{m}");
    let m = line(&received, &mut seen, "FE0242I");
    assert!(m.contains("a `load` reset the system and failed"), "{m}");
    let client = Client::connect(at, "040");
    not_loaded(&dir, &received, &mut seen);
    drop(client);
    quit(child, &received, seen);
}

/// The client is found while the loop has not come to the `load` before
/// it: the load is the command's, and the client's arrival loads nothing.
#[test]
fn a_load_and_a_client_together_load_once() {
    let dir = bed("waits-both", "040");
    let (mut child, received) = start_env(&dir, &[], &[("FERRITE_TEST_LOOP_PAUSE", "1500")]);
    let mut seen = Vec::new();
    let at = waiting(&received, &mut seen);
    command(&mut child, "load");
    thread::sleep(Duration::from_millis(200));
    let client = Client::connect(at, "040");
    printed(&dir, &received, &mut seen);
    thread::sleep(Duration::from_millis(500));
    drop(client);
    let seen = quit(child, &received, seen);
    assert_eq!(count(&seen, "FE0302I"), 1, "{seen:?}");
    assert_eq!(count(&seen, "FE0242I"), 1, "{seen:?}");
}

/// A reset and a start at the prompt end the wait without a load.
#[test]
fn a_reset_or_a_start_ends_the_wait() {
    for (command_, why) in [
        ("reset clear", "the system was reset"),
        ("start", "a CPU was started"),
        ("restart", "a CPU was started"),
    ] {
        let dir = bed(&format!("waits-{}", &command_[..5]), "040");
        let (mut child, received) = start_with(&dir, &[]);
        let mut seen = Vec::new();
        let at = waiting(&received, &mut seen);
        command(&mut child, command_);
        let m = line(&received, &mut seen, "FE0242I");
        assert!(m.contains(why), "{command_}: {m}");
        let client = Client::connect(at, "040");
        not_loaded(&dir, &received, &mut seen);
        drop(client);
        quit(child, &received, seen);
    }
}

/// The same through the SE API of the run: a reset or a start of a CPU
/// ends the wait, without an input at the prompt, and the client that
/// comes then loads nothing.
#[test]
fn a_reset_through_the_api_ends_the_wait() {
    for (order, body, why) in [
        ("reset", r#"{"type":"normal"}"#, "the system was reset"),
        ("reset", r#"{"type":"clear"}"#, "the system was reset"),
        ("restart", "", "a CPU was started"),
    ] {
        let dir = bed("waits-api", "040");
        let cpc = std::fs::read_to_string(dir.join("cpc.toml")).unwrap();
        std::fs::write(
            dir.join("cpc.toml"),
            cpc + "\n[se]\nlisten = \"127.0.0.1:0\"\n",
        )
        .unwrap();
        let (child, received) = start_with(&dir, &["--api"]);
        let mut seen = Vec::new();
        let at = waiting(&received, &mut seen);
        let status = post(
            &dir,
            &received,
            &mut seen,
            &format!("/api/v1/cpcs/SIGTERM/images/SIGTERM/{order}"),
            body,
        );
        assert_eq!(status, 200, "{order} {body}");
        let m = line(&received, &mut seen, "FE0242I");
        assert!(m.contains(why), "{order} {body}: {m}");
        let client = Client::connect(at, "040");
        not_loaded(&dir, &received, &mut seen);
        drop(client);
        quit(child, &received, seen);
    }
}

/// The SE API of the run gives the CPC no load, by itself or in a script:
/// refused, it leaves the wait.
#[test]
fn a_load_through_the_api_is_refused() {
    let dir = bed("waits-api-load", "040");
    let cpc = std::fs::read_to_string(dir.join("cpc.toml")).unwrap();
    std::fs::write(
        dir.join("cpc.toml"),
        cpc + "\n[se]\nlisten = \"127.0.0.1:0\"\n",
    )
    .unwrap();
    std::fs::write(dir.join("load.script"), "load\n").unwrap();
    let (child, received) = start_with(&dir, &["--api"]);
    let mut seen = Vec::new();
    let at = waiting(&received, &mut seen);
    for (path, body) in [
        ("images/SIGTERM/load", "{}"),
        ("images/SIGTERM/scripts", r#"{"file":"load.script"}"#),
        ("activate", "{}"),
    ] {
        let status = post(
            &dir,
            &received,
            &mut seen,
            &format!("/api/v1/cpcs/SIGTERM/{path}"),
            body,
        );
        assert_eq!(status, 409, "{path}");
    }
    not_loaded(&dir, &received, &mut seen);
    assert_eq!(count(&seen, "FE0242I"), 0, "{seen:?}");
    let client = Client::connect(at, "040");
    printed(&dir, &received, &mut seen);
    drop(client);
    quit(child, &received, seen);
}

/// POST `path` with `body` to the SE API of the run, whose token is in the
/// file that FE0840I names: on Windows not in the CPC directory. The status.
fn post(
    dir: &Path,
    received: &Receiver<String>,
    seen: &mut Vec<String>,
    path: &str,
    body: &str,
) -> u16 {
    let m = line(received, seen, "FE0840I");
    let file = m.split_once("token is in ").unwrap().1;
    let token = std::fs::read_to_string(file).unwrap_or_else(|e| panic!("{m}: {e}"));
    let token = token.trim();
    let end = Instant::now() + Duration::from_secs(15);
    let port = loop {
        if let Ok(text) = std::fs::read_to_string(dir.join("run/se.port"))
            && !text.trim().is_empty()
        {
            break text.trim().to_string();
        }
        assert!(Instant::now() < end, "no run/se.port: {seen:?}");
        thread::sleep(Duration::from_millis(20));
    };
    let mut s = TcpStream::connect(format!("127.0.0.1:{port}")).unwrap();
    s.set_read_timeout(Some(Duration::from_secs(15))).unwrap();
    write!(
        s,
        "POST {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nAuthorization: Bearer {token}\r\n\
         Content-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    )
    .unwrap();
    let mut reply = String::new();
    s.read_to_string(&mut reply).unwrap();
    reply
        .split(' ')
        .nth(1)
        .and_then(|n| n.parse().ok())
        .unwrap_or_else(|| panic!("{reply}"))
}

/// With standard input at its end the run waits on, and a client starts
/// the system; a signal while it waits ends the run with 0.
#[test]
fn the_wait_outlasts_standard_input() {
    let dir = bed("waits-stdin", "040");
    let (mut child, received) = start_with(&dir, &[]);
    let mut seen = Vec::new();
    let at = waiting(&received, &mut seen);
    drop(child.stdin.take());
    not_loaded(&dir, &received, &mut seen);
    assert!(child.try_wait().unwrap().is_none(), "{seen:?}");
    let client = Client::connect(at, "040");
    printed(&dir, &received, &mut seen);
    drop((client, child));
    #[cfg(unix)]
    {
        let dir = bed("waits-signal", "040");
        let (mut child, received) = start_with(&dir, &[]);
        let mut seen = Vec::new();
        waiting(&received, &mut seen);
        common::sigterm(&child);
        let status = ended(&mut child, &seen);
        assert_eq!(status.code(), Some(0), "{seen:?}");
    }
}

/// A 3215 for telnet clients is waited for as a display is.
#[test]
fn the_load_waits_for_a_telnet_console() {
    let dir = bed("waits-telnet", "01F");
    let (child, received) = start_with(&dir, &[]);
    let mut seen = Vec::new();
    let at = waiting(&received, &mut seen);
    not_loaded(&dir, &received, &mut seen);
    let mut client = std::net::TcpStream::connect(at).unwrap();
    // A line-mode client: WONT TN3270E, WILL TERMINAL-TYPE and, once it
    // is asked, IS UNKNOWN.
    let expect = |client: &mut std::net::TcpStream, want: &[u8]| {
        let mut got = Vec::new();
        while !got.windows(want.len()).any(|w| w == want) {
            let mut byte = [0];
            client.read_exact(&mut byte).unwrap();
            got.push(byte[0]);
        }
    };
    expect(&mut client, &[0xFF, 0xFD, 0x28]);
    client.write_all(&[0xFF, 0xFC, 0x28]).unwrap();
    expect(&mut client, &[0xFF, 0xFD, 0x18]);
    client.write_all(&[0xFF, 0xFB, 0x18]).unwrap();
    expect(&mut client, &[0xFF, 0xFA, 0x18, 0x01, 0xFF, 0xF0]);
    client
        .write_all(b"\xFF\xFA\x18\x00UNKNOWN\xFF\xF0")
        .unwrap();
    printed(&dir, &received, &mut seen);
    drop(client);
    quit(child, &received, seen);
}

/// What cannot be waited for: refused before the power-on reset, or told
/// after it, the CPC not loaded. Without a load nothing waits.
#[test]
fn a_device_without_clients_is_refused() {
    let run = |device: &str, args: &[&str]| {
        let dir = bed(&format!("waits-no-{device}"), device);
        let (mut child, received) = start_with(&dir, args);
        drop(child.stdin.take());
        let status = ended(&mut child, &[]);
        let seen: Vec<String> = received.iter().collect();
        (status.code(), seen.join("\n"))
    };
    for (device, why) in [
        ("009", "the integrated console, which needs no client"),
        ("190", "has the backend ckd"),
        ("XYZ", "not a device number"),
    ] {
        let (code, said) = run(device, &[]);
        assert_eq!(code, Some(1), "{said}");
        assert!(said.contains(why) && !said.contains("FE0201I"), "{said}");
    }
    let (_, said) = run("ABC", &[]);
    assert!(said.contains("FE0243E") && said.contains("ABC"), "{said}");
    assert!(!said.contains("FE0302I"), "{said}");
    let (code, said) = run("009", &["--no-load"]);
    assert_eq!(code, Some(0), "{said}");
    assert!(said.contains("FE0204I"), "{said}");
}

/// A mistake in `emio.toml` is told as that file's, not as one of the
/// reset profile.
#[test]
fn a_mistake_in_the_device_map_is_not_the_profile_s() {
    let dir = bed("waits-map", "040");
    let map = dir.join("emio.toml");
    let mut text = std::fs::read_to_string(&map).unwrap();
    text.push_str("[device.\"9\"]\nbackend = \"integrated\"\n");
    std::fs::write(&map, text).unwrap();
    let (mut child, received) = start_with(&dir, &[]);
    drop(child.stdin.take());
    let status = ended(&mut child, &[]);
    let said = received.iter().collect::<Vec<_>>().join("\n");
    assert_eq!(status.code(), Some(1), "{said}");
    assert!(
        said.contains("FE0001E emio.toml: two entries for device 009"),
        "{said}"
    );
}
