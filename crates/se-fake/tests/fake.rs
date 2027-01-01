//! The fake SE through se-client, as its users meet it: the state, the
//! jobs that change it, and each scripted fault.

#[path = "../../../crates/host/src/free_port.rs"]
mod free_port;

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::{Arc, mpsc};
use std::thread;
use std::time::{Duration, Instant};

use ferrite_se_api::{
    ActivateRequest, Console, ConsoleBackend, ConsoleLine, Cpc, CpcStateName, CpcSummary,
    CpuStateName, Device, DeviceNumber, ImageStateName, Job, JobState, LineSource, LoadChoice,
    LoadRequest, Method, Problem, ProblemType, Tn3270Server,
};
use ferrite_se_client::{Client, Error, Options, Request, Response, Tcp};
use ferrite_se_fake::{FakeSe, Fault, World};

fn client(se: &FakeSe) -> Client {
    Client::new(
        Arc::new(Tcp::new(se.address())),
        Options {
            token: Some(se.token()),
            acting_user: Some("oper".into()),
            read_timeout: Duration::from_secs(5),
            ..Options::default()
        },
    )
}

/// The job, read until it has ended.
fn ended(c: &Client, id: &str) -> Job {
    let start = Instant::now();
    loop {
        let job: Job = c.get(&format!("/api/v1/jobs/{id}")).unwrap();
        if job.state != JobState::Running {
            return job;
        }
        assert!(start.elapsed() < Duration::from_secs(5), "{job:?}");
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[test]
fn the_state_and_a_job_that_changes_it() {
    let se = FakeSe::start(World::default().with_cpc("MVS1", 2)).unwrap();
    let c = client(&se);
    assert_eq!(c.version().unwrap().instance, "fake-1");
    let list: Vec<CpcSummary> = c.get("/api/v1/cpcs").unwrap();
    assert_eq!(list.len(), 1);
    assert_eq!(list[0].state, CpcStateName::NotOperating);
    let r = c
        .send(
            Request::new(Method::Post, "/api/v1/cpcs/MVS1/activate")
                .json(&ActivateRequest {
                    load: Some(LoadChoice::Profile("mvs".into())),
                    ..ActivateRequest::default()
                })
                .unwrap(),
        )
        .unwrap();
    assert_eq!(r.status, 202);
    assert_eq!(r.location(), Some("/api/v1/jobs/1"));
    let job: Job = r.json().unwrap();
    assert_eq!(job.state, JobState::Running);
    assert_eq!(job.acting_user.as_deref(), Some("oper"));
    assert_eq!(job.request_id, r.request_id);
    // Another while it runs: the CPC is busy with it.
    match c.send(Request::new(
        Method::Post,
        "/api/v1/cpcs/MVS1/images/MVS1/load",
    )) {
        Err(e @ Error::Status { status: 409, .. }) => {
            assert_eq!(e.problem_type(), Some(ProblemType::ObjectBusy));
        }
        other => panic!("{other:?}"),
    }
    assert_eq!(ended(&c, "1").state, JobState::Succeeded);
    let cpc: Cpc = c.get("/api/v1/cpcs/MVS1").unwrap();
    assert_eq!(cpc.state, CpcStateName::Operating);
    let image = &cpc.images.as_ref().unwrap()[0];
    assert_eq!(image.state, ImageStateName::Operating);
    assert_eq!(image.loaded_from.as_deref(), Some("mvs"));
    assert_eq!(image.cpus[0].state, CpuStateName::Operating);
    assert_eq!(image.cpus[1].state, CpuStateName::Stopped);
    assert_eq!(cpc.busy_job, None);
    // Each change is an event: the job's start and its end, each a
    // status (the busy job, then the state) and the job.
    assert_eq!(se.world().sequence, 4);
    let r = c.send(Request::get("/api/v1/cpcs/MVS1")).unwrap();
    assert_eq!(r.event_sequence(), Some(4));
}

#[test]
fn a_load_that_fails_and_requests_the_se_refuses() {
    let se = FakeSe::start(World::default().with_cpc("MVS1", 1)).unwrap();
    let c = client(&se);
    let refused = Problem {
        detail: Some("no such load profile".into()),
        ..Problem::new(ProblemType::NotFound, 404)
    };
    se.fault("load", Fault::FailJob(refused.clone()));
    let load = |c: &Client| {
        c.send(
            Request::new(Method::Post, "/api/v1/cpcs/MVS1/images/MVS1/load")
                .json(&LoadRequest {
                    profile: Some("zz".into()),
                    ..LoadRequest::default()
                })
                .unwrap(),
        )
    };
    let job: Job = load(&c).unwrap().json().unwrap();
    let job = ended(&c, &job.id);
    assert_eq!(job.state, JobState::Failed);
    assert_eq!(job.error, Some(refused));
    let cpc: Cpc = c.get("/api/v1/cpcs/MVS1").unwrap();
    assert_eq!(cpc.state, CpcStateName::NotOperating);
    // Refused as the SE refuses: an unknown member, an unknown CPC.
    match c.send(
        Request::new(Method::Post, "/api/v1/cpcs/MVS1/activate")
            .body("application/json", br#"{"loud":1}"#.to_vec()),
    ) {
        Err(e @ Error::Status { status: 422, .. }) => {
            assert_eq!(e.problem_type(), Some(ProblemType::Invalid))
        }
        other => panic!("{other:?}"),
    }
    match c.get::<Cpc>("/api/v1/cpcs/NONE") {
        Err(e @ Error::Status { status: 404, .. }) => {
            assert_eq!(e.problem_type(), Some(ProblemType::NotFound))
        }
        other => panic!("{other:?}"),
    }
    se.fault(
        "load",
        Fault::Refuse(Problem::new(ProblemType::SystemOperating, 409)),
    );
    match load(&c) {
        Err(e @ Error::Status { status: 409, .. }) => {
            assert_eq!(e.problem_type(), Some(ProblemType::SystemOperating));
        }
        other => panic!("{other:?}"),
    }
}

/// A load address of the load's own (draft.9): taken from channel set
/// 0, refused from another and with the script, as the SE refuses them.
#[test]
fn a_load_address_of_its_own() {
    let se = FakeSe::start(World::default().with_cpc("MVS1", 1)).unwrap();
    let c = client(&se);
    let load = |address: &str, script: Option<bool>| {
        c.send(
            Request::new(Method::Post, "/api/v1/cpcs/MVS1/images/MVS1/load")
                .json(&LoadRequest {
                    profile: Some("mvs".into()),
                    address: Some(DeviceNumber(address.into())),
                    script,
                    ..LoadRequest::default()
                })
                .unwrap(),
        )
    };
    for (address, script, member) in [("1:0E0", None, "/address"), ("0C0", Some(true), "/script")] {
        match load(address, script) {
            Err(Error::Status {
                status: 422,
                problem: Some(problem),
            }) => {
                let errors = problem.errors.unwrap_or_default();
                assert_eq!(errors.len(), 1, "{address}");
                assert_eq!(errors[0].pointer.as_deref(), Some(member), "{address}");
            }
            other => panic!("{address}: {other:?}"),
        }
    }
    assert!(se.world().jobs.is_empty());
    for (address, script) in [("0:0C0", None), ("0C0", Some(false))] {
        let job: Job = load(address, script).unwrap().json().unwrap();
        let job = ended(&c, &job.id);
        assert_eq!(job.state, JobState::Succeeded, "{address}");
    }
    let image = c
        .get::<Cpc>("/api/v1/cpcs/MVS1")
        .unwrap()
        .images
        .unwrap()
        .remove(0);
    assert_eq!(image.loaded_from.as_deref(), Some("mvs"));
}

#[test]
fn drops_before_and_after_the_deed_and_a_slow_answer() {
    let se = FakeSe::start(World::default().with_cpc("MVS1", 1)).unwrap();
    let c = client(&se);
    se.fault("activate", Fault::Drop);
    match c.send(Request::new(Method::Post, "/api/v1/cpcs/MVS1/activate")) {
        Err(Error::NoAnswer {
            request_id: Some(_),
            ..
        }) => {}
        other => panic!("{other:?}"),
    }
    assert!(se.world().jobs.is_empty());
    se.fault("activate", Fault::DropAfter);
    let id = match c.send(Request::new(Method::Post, "/api/v1/cpcs/MVS1/activate")) {
        Err(Error::NoAnswer {
            request_id: Some(id),
            ..
        }) => id,
        other => panic!("{other:?}"),
    };
    // The lost POST's job, found by its request id.
    let jobs: Vec<Job> = c.get(&format!("/api/v1/jobs?request_id={id}")).unwrap();
    assert_eq!(jobs.len(), 1);
    assert_eq!(jobs[0].operation, "activate");
    se.fault("getCpc", Fault::Slow(Duration::from_millis(200)));
    let start = Instant::now();
    let _: Cpc = c.get("/api/v1/cpcs/MVS1").unwrap();
    assert!(start.elapsed() >= Duration::from_millis(190));
    // A kept connection that the SE ends: a GET goes again by itself.
    se.drop_connections();
    let _: Cpc = c.get("/api/v1/cpcs/MVS1").unwrap();
    let ops: Vec<_> = se
        .seen()
        .iter()
        .map(|s| s.operation.unwrap_or("-"))
        .collect();
    let expected = ["activate", "activate", "listJobs", "getCpc", "getCpc"];
    // On Windows the SE's read that already waits on the connection it ends
    // goes on, and may take the GET; it cannot answer, and the GET goes
    // again.
    let once_more = cfg!(windows) && ops.last() == Some(&"getCpc");
    let seen = if once_more && ops.len() == expected.len() + 1 {
        &ops[..expected.len()]
    } else {
        &ops[..]
    };
    assert_eq!(seen, expected);
}

#[test]
fn console_output_since_a_number() {
    let se = FakeSe::start(World::default().with_cpc("MVS1", 1)).unwrap();
    {
        let mut w = se.world();
        w.line("MVS1", "009", "IEA101A SPECIFY SYSTEM PARAMETERS");
        w.line("MVS1", "009", "R 00,CLPA");
        w.line("MVS1", "009", "IEE136I LOCAL: TIME=12.00.00");
    }
    let c = client(&se);
    let lines: Vec<ConsoleLine> = c
        .get("/api/v1/cpcs/MVS1/consoles/009/output?since=1")
        .unwrap();
    let texts: Vec<_> = lines.iter().map(|l| l.text.as_str()).collect();
    assert_eq!(texts, ["R 00,CLPA", "IEE136I LOCAL: TIME=12.00.00"]);
    // `since` of another instance of the SE is refused, as the SE does.
    let path = "/api/v1/cpcs/MVS1/consoles/009/output?since=1&instance=fake-0";
    match c.get::<Vec<ConsoleLine>>(path) {
        Err(Error::Status { status: 409, .. }) => {}
        other => panic!("{other:?}"),
    }
    let consoles: Vec<serde_json::Value> = c.get("/api/v1/cpcs/MVS1/consoles").unwrap();
    assert_eq!(consoles[0]["device"], "009");
    match c.get::<Vec<ConsoleLine>>("/api/v1/cpcs/MVS1/consoles/01F/output") {
        Err(Error::Status { status: 404, .. }) => {}
        other => panic!("{other:?}"),
    }
}

/// What the consoles list says of 009: its PROCEED light and its lines
/// typed ahead.
fn console_009(c: &Client) -> (bool, u32) {
    let consoles: Vec<Console> = c.get("/api/v1/cpcs/MVS1/consoles").unwrap();
    let console = &consoles[0];
    assert_eq!(console.backend, ConsoleBackend::Integrated);
    (console.read_waiting, console.typed_ahead.unwrap())
}

fn type_line(c: &Client, device: &str, text: &str) -> Result<u16, Error> {
    let request = Request::new(
        Method::Post,
        format!("/api/v1/cpcs/MVS1/consoles/{device}/input"),
    )
    .json(&serde_json::json!({ "text": text }))
    .unwrap();
    c.send(request).map(|r| {
        assert!(r.body.is_empty());
        r.status
    })
}

fn cancel(c: &Client) -> Result<u16, Error> {
    c.send(Request::new(
        Method::Post,
        "/api/v1/cpcs/MVS1/consoles/009/cancel",
    ))
    .map(|r| r.status)
}

#[test]
fn lines_typed_and_cancel_at_the_integrated_console() {
    let se = FakeSe::start(World::default().with_cpc("MVS1", 1)).unwrap();
    let c = client(&se);
    // No read waits: the line is typed ahead, and read by the next.
    assert_eq!(type_line(&c, "009", "R 00,CLPA").unwrap(), 202);
    assert_eq!(console_009(&c), (false, 1));
    se.world().read("MVS1", "009");
    assert_eq!(console_009(&c), (false, 0));
    // A read that waits takes the line at once.
    se.world().read("MVS1", "009");
    assert_eq!(console_009(&c), (true, 0));
    assert_eq!(type_line(&c, "009", "D T").unwrap(), 202);
    assert_eq!(console_009(&c), (false, 0));
    let lines: Vec<ConsoleLine> = c.get("/api/v1/cpcs/MVS1/consoles/009/output").unwrap();
    let typed: Vec<_> = lines
        .iter()
        .map(|l| (l.text.as_str(), l.source.clone()))
        .collect();
    assert_eq!(
        typed,
        [
            ("R 00,CLPA", LineSource::Operator),
            ("D T", LineSource::Operator),
        ]
    );
    // The events: each change of the count typed ahead or of the
    // PROCEED light a `console-read` with both as they are then (draft.9),
    // and each line read the operator's.
    let events = |w: &World| -> Vec<String> {
        w.events
            .iter()
            .map(|e| match (&e.console_read, &e.console) {
                (Some(r), _) => format!("read {:?} {:?}", r.waiting.unwrap(), r.typed_ahead),
                (_, Some(l)) => format!("line {}", l.text.as_str()),
                _ => format!("{:?}", e.kind),
            })
            .collect()
    };
    assert_eq!(
        events(&se.world()),
        [
            "read false Some(1)",
            "read false Some(0)",
            "line R 00,CLPA",
            "read true Some(0)",
            "read false Some(0)",
            "line D T",
        ]
    );
    // CANCEL: it ends the read that waits, and takes the place of the
    // line held for the next.
    se.world().read("MVS1", "009");
    assert_eq!(cancel(&c).unwrap(), 204);
    assert_eq!(console_009(&c), (false, 0));
    type_line(&c, "009", "HELD").unwrap();
    type_line(&c, "009", "BEHIND").unwrap();
    cancel(&c).unwrap();
    assert_eq!(console_009(&c), (false, 2));
    se.world().read("MVS1", "009");
    se.world().read("MVS1", "009");
    let lines: Vec<ConsoleLine> = c.get("/api/v1/cpcs/MVS1/consoles/009/output").unwrap();
    let last: Vec<_> = lines.iter().map(|l| l.text.as_str()).collect();
    assert_eq!(last, ["R 00,CLPA", "D T", "BEHIND"]);
    // Sixteen typed ahead, and the next refused; the empty line is END.
    for _ in 0..16 {
        type_line(&c, "009", "").unwrap();
    }
    match type_line(&c, "009", "ONE TOO MANY") {
        Err(e @ Error::Status { status: 409, .. }) => {
            assert_eq!(e.problem_type(), Some(ProblemType::WrongState));
        }
        other => panic!("{other:?}"),
    }
    // Not the integrated console, and no body.
    match type_line(&c, "01F", "D T") {
        Err(Error::Status { status: 404, .. }) => {}
        other => panic!("{other:?}"),
    }
    let empty = c.send(Request::new(
        Method::Post,
        "/api/v1/cpcs/MVS1/consoles/009/input",
    ));
    match empty {
        Err(e @ Error::Status { status: 422, .. }) => {
            assert_eq!(e.problem_type(), Some(ProblemType::Invalid));
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn a_cpc_process_that_does_not_tell_the_count_typed_ahead() {
    // A CPC process of the private protocol's version 4: `console-read`
    // for the PROCEED light alone, without the count; the list has it.
    let mut world = World::default().with_cpc("MVS1", 1);
    world.tells_typed_ahead = false;
    let se = FakeSe::start(world).unwrap();
    let c = client(&se);
    type_line(&c, "009", "R 00,CLPA").unwrap();
    assert_eq!(console_009(&c), (false, 1));
    se.world().read("MVS1", "009");
    se.world().read("MVS1", "009");
    assert_eq!(console_009(&c), (true, 0));
    let reads: Vec<_> = se
        .world()
        .events
        .iter()
        .filter_map(|e| e.console_read.as_ref())
        .map(|r| (r.waiting, r.typed_ahead))
        .collect();
    assert_eq!(reads, [(Some(true), None)]);
}

/// The CPC's TN3270 server, as a test holds it: a listener on the
/// loopback, and the CPC's `tn3270` set to its address.
fn tn3270_server(se: &FakeSe, cpc: &str) -> TcpListener {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    se.world().cpc(cpc).unwrap().tn3270 = Some(Tn3270Server {
        address: Some(listener.local_addr().unwrap().to_string()),
    });
    listener
}

#[test]
fn a_tn3270_session_relayed_both_ways() {
    let se = FakeSe::start(World::default().with_cpc("MVS1", 1).with_cpc("MVS2", 1)).unwrap();
    let c = client(&se);
    let server = tn3270_server(&se, "MVS1");
    // The bytes both ways, unchanged; the server's end ends the tunnel.
    let (mut reader, mut writer) = c.tn3270("MVS1").unwrap().split();
    let (mut host, _) = server.accept().unwrap();
    host.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    host.write_all(&[0xFF, 0xFD, 0x28]).unwrap();
    let mut got = [0u8; 3];
    reader.read_exact(&mut got).unwrap();
    assert_eq!(got, [0xFF, 0xFD, 0x28]);
    writer.write_all(&[0xFF, 0xFB, 0x28, 0x7D]).unwrap();
    let mut got = [0u8; 4];
    host.read_exact(&mut got).unwrap();
    assert_eq!(got, [0xFF, 0xFB, 0x28, 0x7D]);
    drop(host);
    // The server's end ends the tunnel; a reader waits for it without a
    // timeout, so on a thread of its own.
    let (ended, end) = mpsc::channel();
    thread::spawn(move || {
        let mut rest = Vec::new();
        let read = reader.read_to_end(&mut rest).map(|_| rest);
        let _ = ended.send(read);
    });
    let rest = end
        .recv_timeout(Duration::from_secs(5))
        .expect("the tunnel did not end")
        .unwrap();
    assert!(rest.is_empty());
    drop(writer);
    // The client's close ends the session at the server.
    let tunnel = c.tn3270("MVS1").unwrap();
    let (mut host, _) = server.accept().unwrap();
    host.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    tunnel.close();
    let mut rest = Vec::new();
    host.read_to_end(&mut rest).unwrap();
    assert!(rest.is_empty());
    // Before the upgrade: no such CPC, no server, a server that does not
    // answer.
    let address = format!("127.0.0.1:{}", free_port::free_port());
    se.world().cpc("MVS2").unwrap().tn3270 = Some(Tn3270Server {
        address: Some(address),
    });
    for (cpc, status, kind) in [
        ("NONE", 404, ProblemType::NotFound),
        ("MVS2", 409, ProblemType::WrongState),
    ] {
        match c.tn3270(cpc) {
            Err(e @ Error::Status { .. }) => {
                assert!(
                    matches!(e, Error::Status { status: s, .. } if s == status),
                    "{e:?}"
                );
                assert_eq!(e.problem_type(), Some(kind));
            }
            Err(other) => panic!("{other:?}"),
            Ok(_) => panic!("{cpc} opened"),
        }
    }
    se.world().cpc("MVS2").unwrap().tn3270 = None;
    assert!(matches!(
        c.tn3270("MVS2"),
        Err(Error::Status { status: 409, .. })
    ));
}

/// The head and body of a request sent on a connection of its own, as
/// text.
fn raw(se: &FakeSe, request: &str) -> String {
    let mut s = TcpStream::connect(se.address()).unwrap();
    s.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    s.write_all(request.as_bytes()).unwrap();
    s.shutdown(std::net::Shutdown::Write).unwrap();
    let mut answer = String::new();
    s.read_to_string(&mut answer).unwrap();
    answer
}

/// As at the real SE (D248): every request but the version's presents
/// the SE's token, or is 401 with the challenge; an upgrade without it is
/// refused; a token set anew refuses the old one.
#[test]
fn a_request_presents_the_se_s_token() {
    let se = FakeSe::start(World::default().with_cpc("MVS1", 1)).unwrap();
    let token = se.token();
    let bare = Client::new(
        Arc::new(Tcp::new(se.address())),
        Options {
            read_timeout: Duration::from_secs(5),
            ..Options::default()
        },
    );
    assert!(bare.get::<serde_json::Value>("/api/version").is_ok());
    match bare.get::<serde_json::Value>("/api/v1/cpcs") {
        Err(e @ Error::Status { status: 401, .. }) => {
            assert_eq!(e.problem_type(), Some(ProblemType::Unauthenticated));
        }
        other => panic!("{other:?}"),
    }
    // Seen, with what it presented.
    let seen = se.seen();
    let last = seen.last().unwrap();
    assert_eq!(last.operation, Some("listCpcs"));
    assert_eq!(last.head.headers.get("authorization"), None);
    // The challenge, and another token's `invalid_token`.
    let host = se.address();
    let answer = raw(
        &se,
        &format!("GET /api/v1/cpcs HTTP/1.1\r\nHost: {host}\r\n\r\n"),
    );
    assert!(answer.starts_with("HTTP/1.1 401 "), "{answer}");
    assert!(
        answer.contains("\r\nWWW-Authenticate: Bearer realm=\"ferrite-se\"\r\n"),
        "{answer}"
    );
    let other = "0".repeat(64);
    let answer = raw(
        &se,
        &format!(
            "GET /api/v1/cpcs HTTP/1.1\r\nHost: {host}\r\nAuthorization: Bearer {other}\r\n\r\n"
        ),
    );
    assert!(
        answer.contains("error=\"invalid_token\"")
            && !answer[answer.find("\r\n\r\n").unwrap()..].contains(&other),
        "{answer}"
    );
    // An upgrade without it: refused, the connection closed.
    let answer = raw(
        &se,
        &format!(
            "GET /api/v1/events HTTP/1.1\r\nHost: {host}\r\nUpgrade: websocket\r\n\
             Connection: Upgrade\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\n\
             Sec-WebSocket-Version: 13\r\n\r\n"
        ),
    );
    assert!(answer.starts_with("HTTP/1.1 401 "), "{answer}");
    assert!(answer.contains("\r\nConnection: close\r\n"), "{answer}");
    // With it, any case of the scheme.
    let lower = format!("bearer {}", token.as_str());
    let answer = raw(
        &se,
        &format!(
            "GET /api/v1/cpcs HTTP/1.1\r\nHost: {host}\r\nAuthorization: {lower}\r\nConnection: close\r\n\r\n"
        ),
    );
    assert!(answer.starts_with("HTTP/1.1 200 "), "{answer}");
    let c = client(&se);
    assert_eq!(c.get::<Vec<CpcSummary>>("/api/v1/cpcs").unwrap().len(), 1);
    // A new token, as after a start with `--new-token`: the old one is
    // refused.
    se.world().token = ferrite_se_api::ApiToken::parse(&"a".repeat(64)).unwrap();
    assert!(matches!(
        c.get::<Vec<CpcSummary>>("/api/v1/cpcs"),
        Err(Error::Status { status: 401, .. })
    ));
}

#[test]
fn a_host_not_the_ses_is_misdirected_and_a_path_of_no_operation_404() {
    let se = FakeSe::start(World::default()).unwrap();
    let mut s = TcpStream::connect(se.address()).unwrap();
    s.write_all(b"GET /api/version HTTP/1.1\r\nHost: evil.example:9950\r\n\r\n")
        .unwrap();
    let mut status = String::new();
    BufReader::new(s).read_line(&mut status).unwrap();
    assert!(status.starts_with("HTTP/1.1 421 "), "{status}");
    // The fake SE serves every operation of the document (D246 step 4).
    match client(&se).get::<serde_json::Value>("/api/v1/cpcs/MVS1/nothing") {
        Err(Error::Status { status: 404, .. }) => {}
        other => panic!("{other:?}"),
    }
}

#[test]
fn the_devices_of_a_cpc_by_number() {
    let device = |number: &str, kind: &str, model: Option<&str>| -> Device {
        serde_json::from_value(serde_json::json!({
            "number": number,
            "type": kind,
            "model": model,
            "lu": format!("L{number}"),
        }))
        .unwrap()
    };
    let se = FakeSe::start(
        World::default()
            .with_cpc("MVS1", 1)
            .with_cpc("VM1", 1)
            .with_device("MVS1", device("0C1", "3277", Some("2")))
            .with_device("MVS1", device("0150", "3350", None))
            .with_device("VM1", device("0C0", "3278", Some("4")))
            .with_device("MVS1", device("009", "3215", None))
            .with_device("MVS1", device("0C0", "3278", Some("4"))),
    )
    .unwrap();
    let c = client(&se);
    let devices: Vec<Device> = c.get("/api/v1/cpcs/MVS1/devices").unwrap();
    let numbers: Vec<&str> = devices.iter().map(|d| d.number.0.as_str()).collect();
    // By device number, not as given nor as text ("0150" < "0C0").
    assert_eq!(numbers, ["009", "0C0", "0C1", "0150"]);
    assert_eq!(devices[1], device("0C0", "3278", Some("4")));
    assert_eq!(devices[3].model, None);
    let devices: Vec<Device> = c.get("/api/v1/cpcs/VM1/devices").unwrap();
    assert_eq!(devices, [device("0C0", "3278", Some("4"))]);
    // Before the power-on reset: none.
    let se = FakeSe::start(World::default().with_cpc("MVS1", 1)).unwrap();
    let devices: Vec<Device> = client(&se).get("/api/v1/cpcs/MVS1/devices").unwrap();
    assert!(devices.is_empty());
    match client(&se).get::<Vec<Device>>("/api/v1/cpcs/MVS2/devices") {
        Err(Error::Status { status: 404, .. }) => {}
        other => panic!("{other:?}"),
    }
}

/// A refusal's status and problem type.
fn refusal(r: Result<Response, Error>) -> (u16, Option<ProblemType>) {
    match r {
        Err(e @ Error::Status { status, .. }) => (status, e.problem_type()),
        other => panic!("{other:?}"),
    }
}

/// A file written as JSON, stored as its TOML without the old file's
/// comments; and what the profiles and the device map's entries refuse.
#[test]
fn a_profile_written_as_json_and_what_the_files_refuse() {
    let map = "[device.00C]\nfile = \"reader.jcl\"\n";
    let se = FakeSe::start(
        World::default()
            .with_cpc("MVS1", 1)
            .with_file("MVS1/profiles/reset/default", "iocds = \"A0\"\n")
            .with_file("MVS1/profiles/reset/day", "# mine\niocds = \"A1\"\n")
            .with_file("MVS1/device-map", map),
    )
    .unwrap();
    let c = client(&se);
    let tag = se.world().etag("MVS1/profiles/reset/day").unwrap();
    let r = c
        .send(
            Request::new(Method::Put, "/api/v1/cpcs/MVS1/profiles/reset/day")
                .header("If-Match", &tag)
                .json(&serde_json::json!({ "iocds": "A2" }))
                .unwrap(),
        )
        .unwrap();
    assert_eq!(r.status, 200);
    let stored: ferrite_se_api::StoreResult = r.json().unwrap();
    assert_eq!(stored.comments_dropped, Some(true));
    assert_eq!(
        se.world().files["MVS1/profiles/reset/day"],
        "iocds = \"A2\"\n"
    );
    // The profiles of a CPC the SE does not have; the default profile,
    // which is not deleted.
    let r = c.send(Request::new(
        Method::Get,
        "/api/v1/cpcs/MVS2/profiles/reset",
    ));
    assert_eq!(refusal(r).0, 404);
    let tag = se.world().etag("MVS1/profiles/reset/default").unwrap();
    let r = c.send(
        Request::new(Method::Delete, "/api/v1/cpcs/MVS1/profiles/reset/default")
            .header("If-Match", &tag),
    );
    assert_eq!(refusal(r), (409, Some(ProblemType::InUse)));
    assert!(se.world().files.contains_key("MVS1/profiles/reset/default"));
    // A device's entry written or deleted with an ETag not the map's.
    let r = c.send(
        Request::new(Method::Put, "/api/v1/cpcs/MVS1/device-map/00C")
            .header("If-Match", "\"stale\"")
            .json(&serde_json::json!({ "file": "other.jcl" }))
            .unwrap(),
    );
    assert_eq!(refusal(r).0, 412);
    let r = c.send(
        Request::new(Method::Delete, "/api/v1/cpcs/MVS1/device-map/00C")
            .header("If-Match", "\"stale\""),
    );
    assert_eq!(refusal(r).0, 412);
    assert_eq!(se.world().files["MVS1/device-map"], map);
}
