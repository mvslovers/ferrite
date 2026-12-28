//! The Support Element's process, `ferrite se` (D229 step 3a), with its
//! real CPC process: power on, a power-on reset that starts `ferrite cpc`
//! detached, an order, the displays and the alter of storage, a compare
//! and the trace, a line typed at the integrated console and CANCEL (step
//! 3b), the devices, a deck and a disk's fault (D242 step 3-1), an SE
//! that ends and starts again and takes the CPC over, and a power off
//! that ends the CPC process as its SE's power-off does, its media free
//! once the job has ended; each request
//! with the SE's token, which the SE's start message names the file of,
//! kept across its starts and new with `--new-token` (D248); the CPC's
//! counters of D249: a CPU's utilization in a loop and in a disabled
//! wait, its busy time, the image's host time and the devices' starts.
//! The bases of a power-on reset checked by the SE's job before the
//! CPC process starts (D246 Part 2). The SE's record and its lock (D251).

mod common;

use std::io::{BufRead, BufReader, ErrorKind, Read, Write};
use std::net::TcpStream;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{Receiver, channel};
use std::thread;
use std::time::{Duration, Instant};

use common::directory;
use ferrite_control::files::Files;
use ferrite_control::{Cpc, Order, OrderKind, Remote};
#[cfg(unix)]
use ferrite_se_api::record;

/// Powers off a CPC process that a failed test left running: it runs in
/// a process group of its own, and outlives its SE.
struct PowerOffAtEnd<'a>(&'a Path);

impl Drop for PowerOffAtEnd<'_> {
    fn drop(&mut self) {
        if let Ok((remote, _)) = Files::of(self.0)
            .and_then(|f| Remote::open(&f).map_err(|m| std::io::Error::other(m.to_string())))
        {
            let _ = remote.order(Order::new(1, OrderKind::PowerOff));
        }
    }
}

/// A `ferrite se` process, killed at its end, so that a failed test
/// leaves none.
struct Se(Child);

impl Drop for Se {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// `ferrite se` on the directory, with `more` arguments, and the lines of
/// its standard error; its port once `run/se.port` names it.
fn start_se(dir: &Path, more: &[&str]) -> (Se, Receiver<String>, u16) {
    let mut ferrite = Command::new(env!("CARGO_BIN_EXE_ferrite"));
    common::at_home(&mut ferrite, dir)
        .args(["se", dir.to_str().unwrap()])
        .args(more);
    started(ferrite, dir)
}

/// As [`start_se`], by the command `ferrite`, whose CPC directory is
/// `dir`.
fn started(mut ferrite: Command, dir: &Path) -> (Se, Receiver<String>, u16) {
    let port_file = dir.join("run/se.port");
    let _ = std::fs::remove_file(&port_file);
    let child = ferrite
        .env("XDG_STATE_HOME", dir.join("run/state"))
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut se = Se(child);
    let (lines, received) = channel();
    let stderr = se.0.stderr.take().unwrap();
    thread::spawn(move || {
        for line in BufReader::new(stderr).lines().map_while(Result::ok) {
            let _ = lines.send(line);
        }
    });
    let end = Instant::now() + Duration::from_secs(30);
    let port = loop {
        if let Some(port) = std::fs::read_to_string(&port_file)
            .ok()
            .and_then(|p| p.trim().parse().ok())
        {
            break port;
        }
        if let Some(status) = se.0.try_wait().unwrap() {
            panic!(
                "ferrite se ended ({status}): {:?}",
                received.try_iter().collect::<Vec<_>>()
            );
        }
        assert!(Instant::now() < end, "no run/se.port");
        thread::sleep(Duration::from_millis(5));
    };
    (se, received, port)
}

/// The SE API of a `ferrite se`: its port, and its token (D248), which
/// each request presents; none, for an empty one.
#[derive(Clone, Copy)]
struct Api {
    port: u16,
    token: &'static str,
}

/// The SE API at `port`, its token read from the file that its start
/// message FE0840I, among the lines `seen`, names.
fn api(port: u16, seen: &[String]) -> Api {
    let file = seen
        .iter()
        .find_map(|l| l.strip_prefix("FE0840I the SE API's token is in "))
        .unwrap_or_else(|| panic!("no FE0840I: {seen:?}"));
    let text = std::fs::read_to_string(file).unwrap();
    let token = text.strip_suffix('\n').unwrap_or(&text).to_owned();
    Api {
        port,
        token: Box::leak(token.into_boxed_str()),
    }
}

/// The first `n` lines of a standard error, within 10 seconds.
fn lines(said: &Receiver<String>, n: usize) -> Vec<String> {
    let end = Instant::now() + Duration::from_secs(10);
    let mut seen = Vec::new();
    while seen.len() < n {
        match said.recv_timeout(end.saturating_duration_since(Instant::now())) {
            Ok(line) => seen.push(line),
            Err(_) => panic!("{seen:?}"),
        }
    }
    seen
}

/// A request on a connection of its own; the status and the body.
fn request(api: Api, method: &str, path: &str) -> (u16, String) {
    send(api, method, path, "")
}

/// A request with a JSON body on a connection of its own; the status and
/// the body.
fn send(api: Api, method: &str, path: &str, body: &str) -> (u16, String) {
    let port = api.port;
    let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
    s.set_read_timeout(Some(Duration::from_secs(30))).unwrap();
    let kind = if body.is_empty() {
        ""
    } else {
        "Content-Type: application/json\r\n"
    };
    let token = match api.token {
        "" => String::new(),
        token => format!("Authorization: Bearer {token}\r\n"),
    };
    write!(
        s,
        "{method} {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n{token}{kind}Content-Length: {}\r\n\
         Connection: close\r\n\r\n{body}",
        body.len()
    )
    .unwrap();
    let mut reply = String::new();
    s.read_to_string(&mut reply).unwrap();
    let (head, body) = reply.split_once("\r\n\r\n").unwrap();
    let status = head.split(' ').nth(1).unwrap().parse().unwrap();
    (status, body.to_string())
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

/// The value of a JSON number member, the first of its name, if any.
fn number(body: &str, name: &str) -> Option<f64> {
    let key = format!("\"{name}\":");
    let at = body.find(&key)? + key.len();
    let end = body[at..]
        .find(|c: char| !(c.is_ascii_digit() || c == '.'))
        .map_or(body.len(), |n| at + n);
    body[at..end].parse().ok()
}

/// Starts an operation's job and waits for its end; its last form.
fn job(api: Api, path: &str) -> String {
    let (status, body) = request(api, "POST", path);
    assert_eq!(status, 202, "{path}: {body}");
    let id = member(&body, "id").to_string();
    let end = Instant::now() + Duration::from_secs(60);
    loop {
        let (_, job) = request(api, "GET", &format!("/api/v1/jobs/{id}"));
        if member(&job, "state") != "running" {
            return job;
        }
        assert!(Instant::now() < end, "{path}: {job}");
        thread::sleep(Duration::from_millis(20));
    }
}

fn cpc_state(api: Api) -> String {
    let (status, body) = request(api, "GET", "/api/v1/cpcs/SIGTERM");
    assert_eq!(status, 200, "{body}");
    member(&body, "state").to_string()
}

#[test]
fn the_se_starts_its_cpc_takes_it_over_again_and_powers_it_off() {
    let d = directory("se-cpc");
    common::cpc(&d);
    let mut toml = std::fs::read_to_string(d.join("cpc.toml")).unwrap();
    toml.push_str("\n[se]\nlisten = \"127.0.0.1:0\"\n");
    std::fs::write(d.join("cpc.toml"), toml).unwrap();
    // An integrated console at 009.
    let add = |name: &str, text: &str| {
        let mut was = std::fs::read_to_string(d.join(name)).unwrap();
        was.push_str(text);
        std::fs::write(d.join(name), was).unwrap();
    };
    add("emio.toml", "[device.\"009\"]\nbackend = \"integrated\"\n");
    add(
        "iocds/A0.iocp",
        "         CNTLUNIT CUNUMBR=001,PATH=00,SHARED=N,UNIT=3215,              X\n\
         \x20              UNITADD=((09,1))\n\
         \x20        IODEVICE ADDRESS=009,UNIT=3215,CUNUMBR=001\n",
    );
    let _guard = PowerOffAtEnd(&d);
    let files = Files::of(&d).unwrap();
    let log = || std::fs::read_to_string(d.join("logs/cpc.log")).unwrap();

    let (se, said, port) = start_se(&d, &[]);
    let seen = lines(&said, 3);
    assert!(seen[0].starts_with("FE0004I ferrite "), "{seen:?}");
    assert!(
        seen[1].starts_with("FE0801I the SE listens on 127.0.0.1:"),
        "{seen:?}"
    );
    // A request presents the SE's token, which its start message names
    // the file of (D248).
    let api = api(port, &seen);
    let none = Api { token: "", ..api };
    assert_eq!(request(none, "GET", "/api/v1/cpcs").0, 401);
    assert_eq!(cpc_state(api), "no-power");
    let on = job(api, "/api/v1/cpcs/SIGTERM/power-on");
    assert_eq!(member(&on, "state"), "succeeded");
    assert_eq!(cpc_state(api), "powered");
    assert!(!files.port.exists(), "no CPC process at power on");
    // The locks of the CPC process and of its disk are free.
    let free = |file: &Path| std::fs::File::open(file).unwrap().try_lock().is_ok();
    let vol = d.join("vol.cckd");
    // A client's connection from before the CPC process.
    let mut held = TcpStream::connect(("127.0.0.1", port)).unwrap();
    held.set_read_timeout(Some(Duration::from_secs(10)))
        .unwrap();
    write!(
        held,
        "GET /api/version HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n\r\n"
    )
    .unwrap();
    assert_eq!(held.read(&mut [0; 8]).unwrap(), 8);
    let por = job(api, "/api/v1/cpcs/SIGTERM/power-on-reset");
    assert_eq!(member(&por, "state"), "succeeded", "{por}");
    assert_eq!(cpc_state(api), "not-operating");
    assert!(files.port.exists());
    assert!(!free(&files.lock) && !free(&vol));
    // Another CPC process of the directory does not start.
    let second = Command::new(env!("CARGO_BIN_EXE_ferrite"))
        .args(["cpc", d.to_str().unwrap()])
        .stdin(Stdio::null())
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&second.stderr);
    assert!(!second.status.success(), "{text}");
    assert!(
        text.contains("a CPC process runs for this CPC directory already"),
        "{text}"
    );
    // The CPC process's messages are in its log.
    assert!(
        log().contains("FE0714I CPC SIGTERM powered on"),
        "{}",
        log()
    );
    // The SE built the slot, which had its source alone, and the CPC
    // process took it as built (D242 Q4).
    assert!(por.contains("FE0814I"), "{por}");
    assert!(d.join("iocds/A0.iocds").is_file());
    assert!(!log().contains("FE0116I"), "{}", log());
    // An order of the image goes to the CPC process, which counts each
    // CPU's instructions (D229 step 3b).
    let (status, image) = request(api, "POST", "/api/v1/cpcs/SIGTERM/images/SIGTERM/stop");
    assert_eq!(status, 200, "{image}");
    assert!(image.contains("\"instructions\":0"), "{image}");
    // The displays and the alter of storage, every CPU stopped; an address
    // beyond storage is refused, nothing altered.
    let at = "/api/v1/cpcs/SIGTERM/images/SIGTERM";
    let (status, cpu) = request(api, "GET", &format!("{at}/cpus/0"));
    assert_eq!(status, 200, "{cpu}");
    assert!(cpu.contains("\"gpr\":[\"00000000\","), "{cpu}");
    let (status, body) = send(
        api,
        "PUT",
        &format!("{at}/storage"),
        r#"{"space":"absolute","address":"2000","data":"C6C5D9D9"}"#,
    );
    assert_eq!(status, 204, "{body}");
    let (status, block) = request(
        api,
        "GET",
        &format!("{at}/storage?space=absolute&address=2001&length=3"),
    );
    assert_eq!(status, 200, "{block}");
    assert_eq!(member(&block, "data"), "C5D9D9");
    let (status, body) = send(
        api,
        "PUT",
        &format!("{at}/storage"),
        r#"{"space":"absolute","address":"FFFFFF","data":"0000"}"#,
    );
    assert_eq!(status, 422, "{body}");
    assert!(
        body.contains("\"pointer\":\"/address\"") && body.contains("nothing altered"),
        "{body}"
    );
    let (status, keys) = request(api, "GET", &format!("{at}/keys?address=2000"));
    assert_eq!(status, 200, "{keys}");
    assert!(keys.contains("\"block_size\":2048"), "{keys}");
    // A compare set, listed and cleared; the trace, empty.
    let (status, set) = send(
        api,
        "POST",
        &format!("{at}/compares"),
        r#"{"kind":"store","address":"2000","action":"trace"}"#,
    );
    assert_eq!(status, 201, "{set}");
    assert!(set.contains("\"number\":1"), "{set}");
    let (status, list) = request(api, "GET", &format!("{at}/compares"));
    assert_eq!(status, 200, "{list}");
    assert!(list.contains("\"hits\":0"), "{list}");
    assert_eq!(
        request(api, "GET", &format!("{at}/trace")),
        (200, "[]".into())
    );
    let one = format!("{at}/compares/1");
    assert_eq!(request(api, "DELETE", &one).0, 204);
    assert_eq!(request(api, "DELETE", &one).0, 404);
    // A line typed at the integrated console, which the CPC process named;
    // no read waits, so it is REQUEST and the line waits for the next.
    let console = "/api/v1/cpcs/SIGTERM/consoles/009";
    let (status, body) = send(
        api,
        "POST",
        &format!("{console}/input"),
        r#"{"text":"V NET"}"#,
    );
    assert_eq!((status, body.as_str()), (202, ""));
    assert_eq!(request(api, "POST", &format!("{console}/cancel")).0, 204);
    let (status, body) = request(api, "GET", &format!("{console}/output"));
    assert_eq!(status, 200, "{body}");
    let (status, body) = send(
        api,
        "POST",
        "/api/v1/cpcs/SIGTERM/consoles/01F/input",
        r#"{"text":"x"}"#,
    );
    assert_eq!(status, 404, "{body}");
    assert!(body.contains("not the integrated console, 009"), "{body}");
    // The devices as the CPC process holds them (D242 Q5 to Q7): the
    // disk's image named by its path in the CPC's library, a deck into
    // the reader, a fault on the disk set, listed and cleared.
    let devices = "/api/v1/cpcs/SIGTERM/devices";
    let (status, list) = request(api, "GET", devices);
    assert_eq!(status, 200, "{list}");
    assert!(
        list.contains(r#""medium":{"file":{"library":"cpc","path":"vol.cckd"},"read_only":false}"#),
        "{list}"
    );
    std::fs::write(d.join("deck.txt"), "CARD\n").unwrap();
    let (status, body) = send(
        api,
        "PUT",
        &format!("{devices}/00C/medium"),
        r#"{"file":{"path":"deck.txt"}}"#,
    );
    assert_eq!(status, 200, "{body}");
    assert!(
        body.contains(r#""ready":true"#) && body.contains(r#""path":"deck.txt""#),
        "{body}"
    );
    let faults = format!("{devices}/190/faults");
    let ha = r#"{"place":{"track":{"cylinder":1,"head":0}},"area":"ha","kind":"permanent"}"#;
    let (status, body) = send(api, "POST", &faults, ha);
    assert_eq!(status, 200, "{body}");
    // The same fault again is in place of the first.
    let (status, body) = send(api, "POST", &faults, ha);
    assert_eq!(status, 200, "{body}");
    let (status, body) = request(api, "GET", &faults);
    assert_eq!(status, 200, "{body}");
    assert!(body.contains(r#""area":"ha""#), "{body}");
    // A pattern beyond the 3350's code is the drive's refusal (FE0235W).
    let (status, body) = send(
        api,
        "POST",
        &faults,
        r#"{"place":{"track":{"cylinder":1,"head":0,"record":{"place":1}}},"area":"data","kind":"correctable","pattern":"01020304"}"#,
    );
    assert_eq!(status, 422, "{body}");
    assert!(body.contains("beyond the code's reach of 3"), "{body}");
    // Cleared at its place, then all.
    assert_eq!(
        request(api, "DELETE", &format!("{faults}?place=1%200")).0,
        204
    );
    assert_eq!(request(api, "GET", &faults), (200, "[]".into()));
    assert_eq!(request(api, "DELETE", &faults).0, 204);
    assert_eq!(request(api, "GET", &faults), (200, "[]".into()));

    // The CPC's counters of D249. A restart takes the new PSW at 0, to a
    // branch to itself at 200: the CPU is busy, its utilization above
    // nought, at most 100. Then a load of the disabled wait PSW at 208:
    // nought, once the sampler's interval is all of the wait.
    let alter = |address: &str, data: &str| {
        let body = format!(r#"{{"space":"absolute","address":"{address}","data":"{data}"}}"#);
        let (status, body) = send(api, "PUT", &format!("{at}/storage"), &body);
        assert_eq!(status, 204, "{body}");
    };
    alter("0", "0000000000000200");
    alter("200", "47F00200");
    alter("208", "0002000000000000");
    let (status, body) = request(api, "POST", &format!("{at}/restart"));
    assert_eq!(status, 200, "{body}");
    let cpu_until = |found: &dyn Fn(f64, &str) -> bool| {
        let end = Instant::now() + Duration::from_secs(10);
        loop {
            let (status, cpu) = request(api, "GET", &format!("{at}/cpus/0"));
            assert_eq!(status, 200, "{cpu}");
            if number(&cpu, "utilization").is_some_and(|u| found(u, &cpu)) {
                return cpu;
            }
            assert!(Instant::now() < end, "{cpu}");
            thread::sleep(Duration::from_millis(100));
        }
    };
    let cpu = cpu_until(&|u, _| u > 0.0);
    let busy = number(&cpu, "utilization").unwrap();
    assert!(busy <= 100.0, "{cpu}");
    assert!(number(&cpu, "busy_ms").is_some(), "{cpu}");
    let (status, body) = request(api, "POST", &format!("{at}/stop"));
    assert_eq!(status, 200, "{body}");
    alter("200", "82000208");
    let (status, body) = request(api, "POST", &format!("{at}/start"));
    assert_eq!(status, 200, "{body}");
    cpu_until(&|u, cpu| u == 0.0 && cpu.contains(r#""disabled_wait":true"#));
    let (status, body) = request(api, "POST", &format!("{at}/stop"));
    assert_eq!(status, 200, "{body}");
    // At instruction step the answer to the restart has what the CPU did in
    // the step (D263): the interruption and the LPSW, which loads the wait.
    // A start in the wait state executes nothing.
    let rate = |to: &str| {
        let body = format!(r#"{{"rate":"{to}"}}"#);
        let (status, body) = send(api, "PUT", &format!("{at}/rate"), &body);
        assert!(status < 300, "{status} {body}");
    };
    rate("step");
    let (status, body) = request(api, "POST", &format!("{at}/restart"));
    assert_eq!(status, 200, "{body}");
    assert!(
        body.contains(
            r#""step":["restart interruption, new PSW 00000000 00000200","000200  82000208      LPSW  520(0)"]"#
        ),
        "{body}"
    );
    let (status, body) = request(api, "POST", &format!("{at}/start"));
    assert_eq!(status, 200, "{body}");
    assert!(
        body.contains(r#""step":["no instruction executed, wait state"]"#),
        "{body}"
    );
    rate("process");
    // The image's host time since the power-on reset and its device
    // starts; the reader's, which no program started.
    let (status, image) = request(api, "GET", at);
    assert_eq!(status, 200, "{image}");
    assert!(
        number(&image, "elapsed_ms").is_some_and(|ms| ms > 0.0),
        "{image}"
    );
    assert!(number(&image, "io_starts").is_some(), "{image}");
    let (status, reader) = request(api, "GET", &format!("{devices}/00C"));
    assert_eq!(status, 200, "{reader}");
    assert_eq!(number(&reader, "starts"), Some(0.0), "{reader}");

    // The SE ends; its CPC runs on, and the next SE takes it over. The
    // connection from before ends with the SE: the CPC process has no part
    // in it (crates/se-server/tests/inherit.rs has each kind of them).
    drop(se);
    let ended = held.read_to_end(&mut Vec::new());
    assert!(
        !matches!(&ended, Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut)),
        "{ended:?}"
    );
    assert!(files.port.exists());
    let (se, said, port) = start_se(&d, &[]);
    let seen = lines(&said, 4);
    assert!(seen[3].starts_with("FE0804I "), "{seen:?}");
    // The token kept across the starts.
    let kept = api;
    let api = self::api(port, &seen);
    assert_eq!(api.token, kept.token);
    assert_eq!(cpc_state(api), "not-operating");

    // Power off ends the CPC process after its power-off, its files gone.
    let off = job(api, "/api/v1/cpcs/SIGTERM/power-off");
    // The SE did not start the process, and has waited for its end all the
    // same: at once the media are free, and its last message is written.
    assert!(free(&vol) && free(&files.lock));
    assert_eq!(member(&off, "state"), "succeeded", "{off}");
    assert_eq!(cpc_state(api), "no-power");
    assert!(!files.port.exists() && !files.token.exists());
    assert!(log().contains("FE0715I "), "{}", log());
    // Another CPC right after it, which this SE starts, and its end.
    let on = job(api, "/api/v1/cpcs/SIGTERM/power-on");
    assert_eq!(member(&on, "state"), "succeeded");
    let por = job(api, "/api/v1/cpcs/SIGTERM/power-on-reset");
    assert_eq!(member(&por, "state"), "succeeded", "{por}");
    assert!(!free(&vol));
    let off = job(api, "/api/v1/cpcs/SIGTERM/deactivate");
    assert!(free(&vol) && free(&files.lock));
    assert_eq!(member(&off, "state"), "succeeded", "{off}");
    drop(se);

    // A start with --new-token: the token before is refused.
    let (se, said, port) = start_se(&d, &["--new-token"]);
    let new = self::api(port, &lines(&said, 3));
    assert_ne!(new.token, api.token);
    let before = Api {
        token: api.token,
        ..new
    };
    assert_eq!(request(before, "GET", "/api/v1/cpcs").0, 401);
    assert_eq!(request(new, "GET", "/api/v1/cpcs").0, 200);
    drop(se);
}

/// A CPC process that the SE does not have, as one that was still in its
/// power-on reset when the SE started: a power-on reset fails and leaves
/// it its files, by which the next SE takes it over.
#[test]
fn a_cpc_process_the_se_does_not_have_keeps_its_files() {
    let d = directory("se-other");
    common::cpc(&d);
    let mut toml = std::fs::read_to_string(d.join("cpc.toml")).unwrap();
    toml.push_str("\n[se]\nlisten = \"127.0.0.1:0\"\n");
    std::fs::write(d.join("cpc.toml"), toml).unwrap();
    let files = Files::of(&d).unwrap();
    let (se, said, port) = start_se(&d, &[]);
    let api = self::api(port, &lines(&said, 3));
    let on = job(api, "/api/v1/cpcs/SIGTERM/power-on");
    assert_eq!(member(&on, "state"), "succeeded");
    let other = Command::new(env!("CARGO_BIN_EXE_ferrite"))
        .args(["cpc", d.to_str().unwrap()])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    // Killed at the end of a test that failed.
    let mut other = Se(other);
    let end = Instant::now() + Duration::from_secs(30);
    let served = loop {
        if let Ok(served) = files.read() {
            break served;
        }
        assert!(Instant::now() < end, "the CPC process does not serve");
        thread::sleep(Duration::from_millis(5));
    };
    let por = job(api, "/api/v1/cpcs/SIGTERM/power-on-reset");
    assert_eq!(member(&por, "state"), "failed", "{por}");
    assert!(
        por.contains("FE0806E") && por.contains("a CPC process that this SE does not have runs"),
        "{por}"
    );
    assert_eq!(files.read().unwrap(), served, "its port and token");
    drop(se);
    let (_se, said, port) = start_se(&d, &[]);
    let seen = lines(&said, 4);
    assert!(seen[3].starts_with("FE0804I "), "{seen:?}");
    let off = job(self::api(port, &seen), "/api/v1/cpcs/SIGTERM/power-off");
    assert_eq!(member(&off, "state"), "succeeded", "{off}");
    assert!(other.0.wait().unwrap().success());
}

/// The step "checking the bases" of a power-on reset (D246 Part 2): a
/// base that the record of `ferrite cpc new` names, without a stamp, is
/// hashed by the SE's job before the CPC process starts, which then
/// takes it by its stamp, unread, and serves its CPC within its bound.
/// The CPC directory keeps the stamp, `run/base-stamps.toml` (D246), and
/// nothing is written beside the base (D251 M4).
#[test]
fn the_se_checks_the_bases_before_the_cpc_process() {
    let d = directory("se-bases");
    common::cpc_with(&d, "readonly = true\n", "cckd");
    let mut toml = std::fs::read_to_string(d.join("cpc.toml")).unwrap();
    toml.push_str("\n[se]\nlisten = \"127.0.0.1:0\"\n");
    std::fs::write(d.join("cpc.toml"), toml).unwrap();
    let vol = d.join("vol.cckd");
    let hex =
        ferrite_media::sha256::hex(&ferrite_media::sha256::file(&vol, &mut |_| {}).unwrap().0);
    std::fs::write(
        d.join(".ferrite-base.toml"),
        format!(
            "[[base]]\npath = \"vol.cckd\"\nrelease_sha256 = \"{hex}\"\nform = \"cckd\"\n\
             sha256 = \"{hex}\"\n"
        ),
    )
    .unwrap();
    let read_only = |on: bool| {
        let mut perm = std::fs::metadata(&vol).unwrap().permissions();
        #[allow(clippy::permissions_set_readonly_false)]
        perm.set_readonly(on);
        std::fs::set_permissions(&vol, perm).unwrap();
    };
    read_only(true);
    let stamps = d.join(".ferrite-base-stamp.toml");
    let _guard = PowerOffAtEnd(&d);
    let log = || std::fs::read_to_string(d.join("logs/cpc.log")).unwrap();
    let (se, said, port) = start_se(&d, &[]);
    let api = api(port, &lines(&said, 3));
    let on = job(api, "/api/v1/cpcs/SIGTERM/power-on");
    assert_eq!(member(&on, "state"), "succeeded", "{on}");
    let por = job(api, "/api/v1/cpcs/SIGTERM/power-on-reset");
    assert_eq!(member(&por, "state"), "succeeded", "{por}");
    assert!(
        por.contains("\"FE0826I\"")
            && por.contains("device 190: ")
            && por.contains("hashed in full"),
        "{por}"
    );
    assert!(!por.contains("FE0836W"), "{por}");
    let kept = d.join("run").join("base-stamps.toml");
    assert!(kept.is_file());
    assert!(!stamps.exists());
    // The CPC process took the base by its stamp: no hash, no refusal.
    assert!(
        log().contains("FE0714I CPC SIGTERM powered on"),
        "{}",
        log()
    );
    assert!(
        !log().contains("FE0826I") && !log().contains("FE0819E") && !log().contains("FE0836W"),
        "{}",
        log()
    );
    let off = job(api, "/api/v1/cpcs/SIGTERM/power-off");
    assert_eq!(member(&off, "state"), "succeeded", "{off}");
    // The base changed: the job succeeds, its drive not attached, and says
    // so, as the CPC process did.
    let mut bytes = std::fs::read(&vol).unwrap();
    let at = bytes.len() - 10;
    bytes[at] ^= 1;
    read_only(false);
    common::rewrite(&vol, &bytes);
    read_only(true);
    let on = job(api, "/api/v1/cpcs/SIGTERM/power-on");
    assert_eq!(member(&on, "state"), "succeeded", "{on}");
    let por = job(api, "/api/v1/cpcs/SIGTERM/power-on-reset");
    assert_eq!(member(&por, "state"), "succeeded", "{por}");
    assert!(log().contains("FE0819E device 190: "), "{}", log());
    assert_eq!(por.matches("\"FE0819E\"").count(), 1, "{por}");
    let off = job(api, "/api/v1/cpcs/SIGTERM/power-off");
    assert_eq!(member(&off, "state"), "succeeded", "{off}");
    drop(se);
    read_only(false);
}

/// An SE started in `$FERRITE_HOME/cpcs` by the CPC's name, where the home
/// is a link, names a disk of the shared library by the library and a file
/// of its directory from there on, as one given its full path does.
#[cfg(unix)]
#[test]
fn the_se_of_a_relative_directory_in_a_linked_home() {
    let around = directory("se-linked");
    let (home, link) = (around.join("home"), around.join("link"));
    let dir = home.join("cpcs/T1");
    std::fs::create_dir_all(dir.join("iocds")).unwrap();
    std::fs::create_dir_all(dir.join("profiles/load")).unwrap();
    std::fs::create_dir_all(home.join("media/m")).unwrap();
    std::os::unix::fs::symlink(&home, &link).unwrap();
    common::cpc(&dir);
    let mut toml = std::fs::read_to_string(dir.join("cpc.toml")).unwrap();
    toml.push_str("\n[se]\nlisten = \"127.0.0.1:0\"\n");
    std::fs::write(dir.join("cpc.toml"), toml).unwrap();
    std::fs::rename(dir.join("vol.cckd"), home.join("media/m/vol.cckd")).unwrap();
    let emio = std::fs::read_to_string(dir.join("emio.toml")).unwrap();
    assert!(emio.contains("\"vol.cckd\""), "{emio}");
    let emio = emio.replace("\"vol.cckd\"", "\"../../media/m/vol.cckd\"");
    std::fs::write(dir.join("emio.toml"), emio).unwrap();
    let _guard = PowerOffAtEnd(&dir);

    let mut ferrite = Command::new(env!("CARGO_BIN_EXE_ferrite"));
    ferrite
        .args(["se", "T1"])
        .current_dir(link.join("cpcs"))
        .env("FERRITE_HOME", &link)
        .env("XDG_CONFIG_HOME", around.join("config"));
    let (_se, said, port) = started(ferrite, &dir);
    let api = api(port, &lines(&said, 3));
    let on = job(api, "/api/v1/cpcs/SIGTERM/power-on");
    assert_eq!(member(&on, "state"), "succeeded", "{on}");
    let por = job(api, "/api/v1/cpcs/SIGTERM/power-on-reset");
    assert_eq!(member(&por, "state"), "succeeded", "{por}");
    let (status, disk) = request(api, "GET", "/api/v1/cpcs/SIGTERM/devices/190");
    assert_eq!(status, 200, "{disk}");
    assert!(
        disk.contains(r#""file":{"library":"shared","path":"m/vol.cckd"}"#),
        "{disk}"
    );
    let (status, refused) = send(
        api,
        "POST",
        "/api/v1/cpcs/SIGTERM/power-on-reset",
        r#"{"reset_profile":"nosuch"}"#,
    );
    assert!(status >= 400, "{refused}");
    assert!(
        refused.contains("\"detail\":\"profiles/reset/nosuch.toml"),
        "{refused}"
    );
    let off = job(api, "/api/v1/cpcs/SIGTERM/power-off");
    assert_eq!(member(&off, "state"), "succeeded", "{off}");
}

/// The SE is recorded while it runs, with the address that reaches it; a
/// second one for its CPC does not start and changes nothing; SIGTERM
/// ends the SE and removes the record, SIGKILL leaves it, but not the
/// lock (D251 M2, Q4).
#[cfg(unix)]
#[test]
fn the_se_is_recorded_while_it_runs() {
    use std::os::unix::process::ExitStatusExt;
    let dir = directory("se-record");
    common::cpc(&dir);
    let mut toml = std::fs::read_to_string(dir.join("cpc.toml")).unwrap();
    toml.push_str("\n[se]\nlisten = \"127.0.0.1:0\"\n");
    std::fs::write(dir.join("cpc.toml"), toml).unwrap();
    let state = dir.join("run/state/ferrite/run");
    let (mut se, said, port) = start_se(&dir, &[]);
    let seen = lines(&said, 3);
    let api = api(port, &seen);
    let end = Instant::now() + Duration::from_secs(10);
    let record = loop {
        if let [record] = &record::all(&state).unwrap()[..] {
            break record.clone();
        }
        assert!(Instant::now() < end, "no record");
        thread::sleep(Duration::from_millis(5));
    };
    assert_eq!(record.address, format!("127.0.0.1:{port}"));
    assert_eq!(record.pid, se.0.id());
    assert_eq!(record.here(), Ok(()));
    record::running(&record.directory).unwrap();
    // A second SE, with a new token at that.
    let second = common::at_home(&mut Command::new(env!("CARGO_BIN_EXE_ferrite")), &dir)
        .args(["se", dir.to_str().unwrap(), "--new-token"])
        .stdin(Stdio::null())
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&second.stderr);
    assert!(!second.status.success(), "{text}");
    assert!(text.contains("FE0843E "), "{text}");
    assert_eq!(request(api, "GET", "/api/v1/cpcs").0, 200);
    // The answer of the SE says that its signals are taken.
    let kill = |se: &Se, signal: &str| {
        let status = Command::new("kill")
            .args([signal, &se.0.id().to_string()])
            .status()
            .unwrap();
        assert!(status.success());
    };
    kill(&se, "-TERM");
    assert_eq!(se.0.wait().unwrap().signal(), Some(15));
    assert_eq!(record::all(&state).unwrap(), []);
    assert!(record::running(&record.directory).is_err());
    // Killed: the record stays, and the next SE of the CPC takes its place.
    let (mut se, _said, _) = start_se(&dir, &[]);
    while record::all(&state).unwrap().is_empty() {
        assert!(se.0.try_wait().unwrap().is_none());
        thread::sleep(Duration::from_millis(5));
    }
    kill(&se, "-KILL");
    se.0.wait().unwrap();
    assert_eq!(record::all(&state).unwrap().len(), 1);
    assert!(record::running(&record.directory).is_err());
    let (_se, _said, port) = start_se(&dir, &[]);
    let end = Instant::now() + Duration::from_secs(10);
    loop {
        let all = record::all(&state).unwrap();
        assert_eq!(all.len(), 1);
        if all[0].address == format!("127.0.0.1:{port}") {
            break;
        }
        assert!(Instant::now() < end, "{all:?}");
        thread::sleep(Duration::from_millis(5));
    }
}
