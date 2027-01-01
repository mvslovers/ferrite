//! `ferrite run --api` (D229 step 3e): the SE API over the CPC of the
//! run, with D227's rules as under `ferrite se`, and its token (D248),
//! which each request presents. The run loads its
//! program as without the API; the API shows the CPC, stops and starts
//! its CPU, which the run's screen shows too, shows what the program
//! wrote to the integrated console and takes a line for it, and dumps it
//! to the CPC directory's dumps/; it refuses a power-on reset, the CPC's
//! being the run's, and a foreign Origin; its power off ends the run as
//! `quit force` does, the media closed. And the run's consoles and its
//! TN3270 server through the SE (D241): the integrated console as the CPC
//! says it, and sessions through the tunnel that name their displays as
//! on the TN3270 port, by TN3270E's CONNECT and by `@` in the terminal
//! type.

mod common;

use std::collections::VecDeque;
use std::io::{Read, Write};
use std::net::TcpStream;
use std::path::Path;
use std::sync::Arc;
use std::sync::mpsc::Receiver;
use std::thread;
use std::time::{Duration, Instant};

use common::directory;
use ferrite_se_client::{ApiToken, Client, Options, Tcp, Tunnel};
use ferrite_tn3270::client::{Agreed, Negotiation, Step, Terminal};
use ferrite_tn3270::telnet::{Event, Parser};

/// The SE API of the run: its port, and its token (D248), which each
/// request presents.
#[derive(Clone, Copy)]
struct Api {
    port: u16,
    token: &'static str,
}

/// A request with a JSON body and more header lines on a connection of
/// its own, with the SE's token; the status and the body.
fn send_with(api: Api, method: &str, path: &str, headers: &str, body: &str) -> (u16, String) {
    let Api { port, token } = api;
    let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
    s.set_read_timeout(Some(Duration::from_secs(30))).unwrap();
    let kind = if body.is_empty() {
        ""
    } else {
        "Content-Type: application/json\r\n"
    };
    write!(
        s,
        "{method} {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nAuthorization: Bearer {token}\r\n\
         {headers}{kind}Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    )
    .unwrap();
    let mut reply = String::new();
    s.read_to_string(&mut reply).unwrap();
    let (head, body) = reply.split_once("\r\n\r\n").unwrap();
    let status = head.split(' ').nth(1).unwrap().parse().unwrap();
    (status, body.to_string())
}

fn send(api: Api, method: &str, path: &str, body: &str) -> (u16, String) {
    send_with(api, method, path, "", body)
}

fn request(api: Api, method: &str, path: &str) -> (u16, String) {
    send(api, method, path, "")
}

/// The value of a JSON string member, the first of its name.
fn member<'a>(body: &'a str, name: &str) -> &'a str {
    let key = format!("\"{name}\":\"");
    let at = body
        .find(&key)
        .unwrap_or_else(|| panic!("{name} in {body}"))
        + key.len();
    &body[at..at + body[at..].find('"').unwrap()]
}

fn cpc_state(api: Api) -> String {
    let (status, body) = request(api, "GET", "/api/v1/cpcs/SIGTERM");
    assert_eq!(status, 200, "{body}");
    member(&body, "state").to_string()
}

/// Waits up to 10 seconds for the CPC's state.
fn until_state(api: Api, state: &str) {
    let end = Instant::now() + Duration::from_secs(10);
    while cpc_state(api) != state {
        assert!(Instant::now() < end, "not {state}: {}", cpc_state(api));
        thread::sleep(Duration::from_millis(20));
    }
}

/// Waits up to 10 seconds for a line of the run that starts with
/// `start`, keeping what it said in `seen`.
fn until_line(said: &Receiver<String>, seen: &mut Vec<String>, start: &str) {
    let end = Instant::now() + Duration::from_secs(10);
    while !seen.iter().any(|l| l.starts_with(start)) {
        match said.recv_timeout(end.saturating_duration_since(Instant::now())) {
            Ok(line) => seen.push(line),
            Err(_) => panic!("no {start}: {seen:?}"),
        }
    }
}

/// The program of [`common::program`], which first writes HELLO to the
/// integrated console at 009 and waits for its end: the IPL PSW points to
/// X'C00', which sets the CAW to the console's Write, starts it, tests the
/// device until it is no longer busy, sets the CAW back and goes on at
/// X'800'.
fn program() -> Vec<u8> {
    let mut m = common::program();
    let put = |m: &mut Vec<u8>, at: usize, b: &[u8]| m[at..at + b.len()].copy_from_slice(b);
    put(&mut m, 6, &[0x0C, 0x00]);
    put(&mut m, 0xC00, &[0xD2, 0x03, 0x00, 0x48, 0x0C, 0x20]); //  MVC   72(4),X'C20'
    put(&mut m, 0xC06, &[0x9C, 0x00, 0x00, 0x09]); //              SIO   X'009'
    put(&mut m, 0xC0A, &[0x9D, 0x00, 0x00, 0x09]); //              TIO   X'009'
    put(&mut m, 0xC0E, &[0x47, 0x20, 0x0C, 0x0A]); //              BC    2,X'C0A'
    put(&mut m, 0xC12, &[0xD2, 0x03, 0x00, 0x48, 0x0C, 0x24]); //  MVC   72(4),X'C24'
    put(&mut m, 0xC18, &[0x47, 0xF0, 0x08, 0x00]); //              B     X'800'
    put(&mut m, 0xC20, &[0x00, 0x00, 0x0C, 0x30]);
    put(&mut m, 0xC24, &[0x00, 0x00, 0x20, 0x00]);
    put(
        &mut m,
        0xC30,
        &[0x09, 0x00, 0x0C, 0x40, 0x20, 0x00, 0x00, 0x05],
    );
    put(&mut m, 0xC40, &[0xC8, 0xC5, 0xD3, 0xD3, 0xD6]);
    m
}

/// The SE API once `run/se.port` names its port, its token read from
/// the file that the start message FE0840I names (D248).
fn se_api(dir: &Path, said: &Receiver<String>, seen: &mut Vec<String>) -> Api {
    let end = Instant::now() + Duration::from_secs(30);
    let port = loop {
        if let Some(port) = std::fs::read_to_string(dir.join("run/se.port"))
            .ok()
            .and_then(|p| p.trim().parse().ok())
        {
            break port;
        }
        seen.extend(said.try_iter());
        assert!(Instant::now() < end, "no run/se.port: {seen:?}");
        thread::sleep(Duration::from_millis(5));
    };
    until_line(said, seen, "FE0840I ");
    let file = seen
        .iter()
        .find_map(|l| l.strip_prefix("FE0840I the SE API's token is in "))
        .unwrap_or_else(|| panic!("{seen:?}"));
    let text = std::fs::read_to_string(file).unwrap();
    let token = text.strip_suffix('\n').unwrap_or(&text).to_owned();
    Api {
        port,
        token: Box::leak(token.into_boxed_str()),
    }
}

#[test]
fn the_se_api_serves_the_cpc_of_the_run_and_its_power_off_ends_the_run() {
    let d = directory("run-api");
    common::cpc(&d);
    let add = |name: &str, text: &str| {
        let mut was = std::fs::read_to_string(d.join(name)).unwrap();
        was.push_str(text);
        std::fs::write(d.join(name), was).unwrap();
    };
    add("cpc.toml", "\n[se]\nlisten = \"127.0.0.1:0\"\n");
    // An integrated console at 009.
    add("emio.toml", "[device.\"009\"]\nbackend = \"integrated\"\n");
    add(
        "iocds/A0.iocp",
        "         CNTLUNIT CUNUMBR=001,PATH=00,SHARED=N,UNIT=3215,              X\n\
         \x20              UNITADD=((09,1))\n\
         \x20        IODEVICE ADDRESS=009,UNIT=3215,CUNUMBR=001\n",
    );
    std::fs::write(d.join("prog.bin"), program()).unwrap();
    let (mut child, said) = common::start_with(&d, &["--api"]);
    let mut seen = Vec::new();
    let api = se_api(&d, &said, &mut seen);
    // The SE listens, open to the local users; the CPC is the run's, not
    // taken over.
    until_line(&said, &mut seen, "FE0801I the SE listens on 127.0.0.1:");
    // The run loads as without the API: the program prints and loops.
    // The image shows the load profile the run loaded with.
    common::printed(&d, &said, &mut seen);
    until_state(api, "operating");
    // The run names its load to the SE once the load has ended, while the
    // CPU already runs: up to 10 seconds for it.
    let at = "/api/v1/cpcs/SIGTERM/images/SIGTERM";
    let end = Instant::now() + Duration::from_secs(10);
    let image = loop {
        let (status, image) = request(api, "GET", at);
        assert_eq!(status, 200, "{image}");
        if image.contains("\"loaded_from\"") || Instant::now() >= end {
            break image;
        }
        thread::sleep(Duration::from_millis(20));
    };
    assert_eq!(member(&image, "loaded_from"), "default", "{image}");

    // A stop through the API, which the run's screen shows, and a start.
    // The reply comes once the CPU has the stop pending; it enters the
    // stopped state at the end of its unit of operation, which the image
    // shows soon after, not always in the reply.
    let (status, image) = request(api, "POST", &format!("{at}/stop"));
    assert_eq!(status, 200, "{image}");
    until_line(&said, &mut seen, "FE0211I the CPU stopped");
    let end = Instant::now() + Duration::from_secs(10);
    loop {
        let (status, image) = request(api, "GET", at);
        assert_eq!(status, 200, "{image}");
        if member(&image, "state") == "stopped" {
            break;
        }
        assert!(Instant::now() < end, "{image}");
        thread::sleep(Duration::from_millis(20));
    }
    let (status, image) = request(api, "POST", &format!("{at}/start"));
    assert_eq!(status, 200, "{image}");
    until_state(api, "operating");

    // What the program wrote to the integrated console: the SE hears the
    // run's CPC's events.
    let console = "/api/v1/cpcs/SIGTERM/consoles/009";
    let (status, body) = request(api, "GET", &format!("{console}/output"));
    assert_eq!(status, 200, "{body}");
    assert!(body.contains("\"text\":\"HELLO\""), "{body}");
    // A line typed at the integrated console: no read waits, so it is
    // REQUEST and the line waits for the next; CANCEL drops it.
    let (status, body) = send(
        api,
        "POST",
        &format!("{console}/input"),
        r#"{"text":"V NET"}"#,
    );
    assert_eq!((status, body.as_str()), (202, ""));
    assert_eq!(request(api, "POST", &format!("{console}/cancel")).0, 204);

    // A dump to the next free dumps/dump-NNN of the CPC directory, read
    // back by its parts.
    let (status, body) = request(api, "POST", &format!("{at}/dumps"));
    assert_eq!(status, 202, "{body}");
    let job = format!("/api/v1/jobs/{}", member(&body, "id"));
    let end = Instant::now() + Duration::from_secs(30);
    let body = loop {
        let (status, body) = request(api, "GET", &job);
        assert_eq!(status, 200, "{body}");
        if member(&body, "state") != "running" {
            break body;
        }
        assert!(Instant::now() < end, "{body}");
        thread::sleep(Duration::from_millis(20));
    };
    assert_eq!(member(&body, "state"), "succeeded", "{body}");
    assert_eq!(member(&body, "dump"), "dump-001", "{body}");
    for f in ["dump-001", "dump-001.keys", "dump-001.txt"] {
        assert!(d.join("dumps").join(f).is_file(), "{f}: {body}");
    }
    let (status, body) = request(api, "GET", &format!("{at}/dumps"));
    assert_eq!(status, 200, "{body}");
    assert_eq!(
        (member(&body, "id"), member(&body, "reason")),
        ("dump-001", "operator")
    );
    let (status, text) = request(api, "GET", &format!("{at}/dumps/dump-001/cpus"));
    assert_eq!(status, 200, "{text}");
    assert_eq!(
        text,
        std::fs::read_to_string(d.join("dumps/dump-001.txt")).unwrap()
    );

    // The CPC has the power-on reset of the run's start.
    let (status, body) = request(api, "POST", "/api/v1/cpcs/SIGTERM/power-on-reset");
    assert_eq!(status, 409, "{body}");
    assert!(
        body.contains("wrong-state") && body.contains("needs `ferrite se`"),
        "{body}"
    );
    // D227's rules hold as under `ferrite se`: a foreign Origin is
    // refused.
    let (status, body) = send_with(
        api,
        "GET",
        "/api/v1/cpcs/SIGTERM",
        "Origin: http://evil.example\r\n",
        "",
    );
    assert_eq!(status, 403, "{body}");
    assert!(body.contains("forbidden"), "{body}");

    // A power off through the API ends the run as `quit force` does: the
    // media written and closed, success.
    let (status, body) = send(
        api,
        "POST",
        "/api/v1/cpcs/SIGTERM/power-off",
        r#"{"force":true}"#,
    );
    assert_eq!(status, 202, "{body}");
    let status = common::ended(&mut child, &seen);
    seen.extend(said.iter());
    assert!(status.success(), "{status}: {seen:?}");
    assert!(
        seen.iter()
            .any(|l| l == "FE0811I the SE powered the CPC off (SE API): the run ends"),
        "{seen:?}"
    );
    assert_eq!(
        common::state(&d.join("vol.cckd")),
        (true, false),
        "{seen:?}"
    );
    // The CPC was the SE's from its start, not taken over.
    assert!(!seen.iter().any(|l| l.starts_with("FE0804I")), "{seen:?}");
}

#[test]
fn a_run_whose_se_cannot_listen_ends() {
    let d = directory("run-api-taken");
    common::cpc(&d);
    // The port is taken.
    let taken = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = taken.local_addr().unwrap().port();
    let mut toml = std::fs::read_to_string(d.join("cpc.toml")).unwrap();
    toml.push_str(&format!("\n[se]\nlisten = \"127.0.0.1:{port}\"\n"));
    std::fs::write(d.join("cpc.toml"), toml).unwrap();
    let (mut child, said) = common::start_with(&d, &["--api"]);
    let mut seen = Vec::new();
    until_line(
        &said,
        &mut seen,
        "FE0803E the SE cannot listen on 127.0.0.1:",
    );
    let status = common::ended(&mut child, &seen);
    seen.extend(said.iter());
    assert_eq!(status.code(), Some(1), "{seen:?}");
    // It ended before the load: nothing printed, the volume closed.
    assert!(
        !d.join("prt.txt").exists()
            || std::fs::read_to_string(d.join("prt.txt"))
                .unwrap()
                .is_empty(),
        "{seen:?}"
    );
    assert_eq!(
        common::state(&d.join("vol.cckd")),
        (false, false),
        "{seen:?}"
    );
}

/// A TN3270 session through the SE's tunnel, negotiated as `terminal`
/// by crates/tn3270's client: what the server agreed to, or refused, and
/// the tunnel, which holds the session while it lives.
fn session(client: &Client, terminal: Terminal) -> (Step, Tunnel) {
    let mut tunnel = client.tn3270("SIGTERM").unwrap();
    let (mut parser, mut events) = (Parser::default(), VecDeque::<Event>::new());
    let mut negotiation = Negotiation::new(terminal);
    loop {
        while events.is_empty() {
            let mut buf = [0u8; 4096];
            let n = tunnel.read(&mut buf).unwrap();
            assert!(n > 0, "the session ended in its negotiation");
            events.extend(parser.feed(&buf[..n]));
        }
        let step = negotiation.event(&events.pop_front().unwrap());
        tunnel.write_all(&negotiation.take_output()).unwrap();
        if step != Step::Going {
            return (step, tunnel);
        }
    }
}

fn terminal(extended: bool, name: &str) -> Terminal {
    Terminal {
        terminal_type: "IBM-3278-2".into(),
        name: Some(name.into()),
        extended,
    }
}

#[test]
fn the_consoles_and_the_tn3270_sessions_of_the_run_through_its_se() {
    let d = directory("run-api-tn3270");
    common::cpc(&d);
    let add = |name: &str, text: &str| {
        let mut was = std::fs::read_to_string(d.join(name)).unwrap();
        was.push_str(text);
        std::fs::write(d.join(name), was).unwrap();
    };
    add("cpc.toml", "\n[se]\nlisten = \"127.0.0.1:0\"\n");
    // An integrated console at 009, and the displays TSO1 and TSO2 at 1C0
    // and 1C1, each reserved for a client that names it; TSO2 a model 4,
    // so that a 24x80 client's session with it is told (FE0504W).
    add(
        "emio.toml",
        "[device.\"009\"]\nbackend = \"integrated\"\n\
         [device.\"1C0\"]\nbackend = \"tn3270\"\nlu = \"TSO1\"\n\
         [device.\"1C1\"]\nbackend = \"tn3270\"\nlu = \"TSO2\"\n",
    );
    add(
        "iocds/A0.iocp",
        "         CNTLUNIT CUNUMBR=001,PATH=00,SHARED=N,UNIT=3215,              X\n\
         \x20              UNITADD=((09,1))\n\
         \x20        IODEVICE ADDRESS=009,UNIT=3215,CUNUMBR=001\n\
         \x20        CNTLUNIT CUNUMBR=020,PATH=01,SHARED=N,UNIT=3274,              X\n\
         \x20              UNITADD=((C0,2))\n\
         \x20        IODEVICE ADDRESS=1C0,UNIT=3278,MODEL=2,CUNUMBR=020\n\
         \x20        IODEVICE ADDRESS=1C1,UNIT=3278,MODEL=4,CUNUMBR=020\n",
    );
    std::fs::write(d.join("prog.bin"), program()).unwrap();
    let (mut child, said) = common::start_with(&d, &["--api"]);
    let mut seen = Vec::new();
    let api = se_api(&d, &said, &mut seen);
    until_line(&said, &mut seen, "FE0801I the SE listens on 127.0.0.1:");
    common::printed(&d, &said, &mut seen);
    until_state(api, "operating");

    // The CPC says its consoles, and where its TN3270 server listens:
    // the api it was given, api 0's.
    let (status, body) = request(api, "GET", "/api/v1/cpcs/SIGTERM/consoles");
    assert_eq!(status, 200, "{body}");
    assert_eq!(
        body,
        r#"[{"device":"009","type":"3215","backend":"integrated","read_waiting":false,"typed_ahead":0}]"#
    );
    let (status, body) = request(api, "GET", "/api/v1/cpcs/SIGTERM");
    assert_eq!(status, 200, "{body}");
    let address = member(&body, "address");
    assert!(
        !address.ends_with(":0")
            && seen
                .iter()
                .any(|l| l.contains(&format!("TN3270 on {address}"))),
        "{address}: {seen:?}"
    );

    // Sessions through the tunnel name their displays in their own
    // negotiation: TN3270E's CONNECT, as the server says it back, and
    // the terminal type's `@`, which holds TSO2, so that a CONNECT of it
    // gets no display.
    let client = Client::new(
        Arc::new(Tcp::new(format!("127.0.0.1:{}", api.port))),
        Options {
            token: ApiToken::parse(api.token),
            ..Options::default()
        },
    );
    let (step, _tso1) = session(&client, terminal(true, "TSO1"));
    let Step::Agreed(Agreed {
        extended, device, ..
    }) = step
    else {
        panic!("TSO1: {step:?}");
    };
    assert_eq!((extended, device.as_deref()), (true, Some("TSO1")));
    let (step, _tso2) = session(&client, terminal(false, "TSO2"));
    assert!(
        matches!(&step, Step::Agreed(a) if !a.extended),
        "TSO2: {step:?}"
    );
    // TN3270 does not say the device: the server's message does, once
    // it has given the session TSO2.
    until_line(&said, &mut seen, "FE0504W 1C1: the client is 24x80");
    // Neither session answers the server's query.
    until_line(
        &said,
        &mut seen,
        "FE0511I 1C1: the display has no color or highlighting: the client IBM-3278-2 (TN3270) \
         did not answer the query within 2 seconds (received: nothing)",
    );
    // A display in use is not given again: the server names none.
    for name in ["TSO2", "TSO1"] {
        let (step, _) = session(&client, terminal(true, name));
        assert!(
            matches!(&step, Step::Agreed(a) if a.device.is_none()),
            "{name}: {step:?}"
        );
    }

    let (status, body) = send(
        api,
        "POST",
        "/api/v1/cpcs/SIGTERM/power-off",
        r#"{"force":true}"#,
    );
    assert_eq!(status, 202, "{body}");
    let status = common::ended(&mut child, &seen);
    seen.extend(said.iter());
    assert!(status.success(), "{status}: {seen:?}");
}

/// A signal while the SE powers the CPC off, which lasts longer than the
/// end of the run waits for it: somebody ordered this end, so the exit
/// code is 0 and FE0240W does not come (D266), whether the signal begins
/// the end or a `quit` did before it. CPU 0 is held to make it last: the
/// loop of the commands waits 2 s for it, the end 5 s more (`SETTLE`).
#[cfg(unix)]
#[test]
fn a_signal_while_the_se_powers_the_cpc_off_leaves_exit_code_0() {
    let run = |quit: bool| {
        let d = directory(&format!("run-api-signal-{quit}"));
        common::cpc(&d);
        let toml = std::fs::read_to_string(d.join("cpc.toml")).unwrap();
        std::fs::write(
            d.join("cpc.toml"),
            toml + "\n[se]\nlisten = \"127.0.0.1:0\"\n",
        )
        .unwrap();
        let hold = Duration::from_millis(9_000);
        let (mut child, said) =
            common::start_env(&d, &["--api"], &[("FERRITE_TEST_HOLD", "0:9000")]);
        let mut seen = Vec::new();
        let api = se_api(&d, &said, &mut seen);
        until_line(&said, &mut seen, "FE0321I ");
        let held = Instant::now();
        let (status, body) = send(
            api,
            "POST",
            "/api/v1/cpcs/SIGTERM/power-off",
            r#"{"force":true}"#,
        );
        assert_eq!(status, 202, "{body}");
        thread::sleep(Duration::from_millis(300));
        if quit {
            writeln!(child.stdin.as_mut().unwrap(), "quit").unwrap();
            thread::sleep(Duration::from_millis(300));
        }
        common::sigterm(&child);
        let status = common::ended(&mut child, &seen);
        seen.extend(said.iter());
        // The power-off did last that long.
        assert!(held.elapsed() + Duration::from_millis(500) > hold);
        assert_eq!(status.code(), Some(0), "quit {quit}: {seen:?}");
        let has = |m: &str| seen.iter().any(|l| l.starts_with(m));
        assert!(!has("FE0240W"), "quit {quit}: {seen:?}");
        assert_eq!(has("FE0224W SIGTERM"), quit, "{seen:?}");
        assert_eq!(has("FE0223I SIGTERM"), !quit, "{seen:?}");
    };
    // Side by side, as each waits for its CPU.
    thread::scope(|s| {
        s.spawn(|| run(false));
        s.spawn(|| run(true));
    });
}
