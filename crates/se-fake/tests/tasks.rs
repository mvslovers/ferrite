//! The fake SE's CPC tasks and reads of D246 step 2 through se-client:
//! power-on, a power-on reset, power-off and deactivate as jobs, the SE's
//! settings for the CPC, the images, a device, the log and a job
//! cancelled, with the refusals a client tells apart, in the real SE's
//! order (D246 step 2).

use std::sync::Arc;
use std::time::{Duration, Instant};

use ferrite_se_api::{
    Cpc, CpcStateName, CpuStateName, Device, HardwareMessage, Image, ImageStateName, Job, JobState,
    Message, Method, Problem, ProblemType, Severity,
};
use ferrite_se_client::{Client, Error, Options, Request, Response, Tcp};
use ferrite_se_fake::{FakeSe, World};
use serde_json::json;

const MVS1: &str = "/api/v1/cpcs/MVS1";

fn client(se: &FakeSe) -> Client {
    Client::new(
        Arc::new(Tcp::new(se.address())),
        Options {
            token: Some(se.token()),
            read_timeout: Duration::from_secs(5),
            ..Options::default()
        },
    )
}

fn send(c: &Client, method: Method, target: &str, body: Option<serde_json::Value>) -> Response {
    let mut r = Request::new(method, target);
    if let Some(b) = body {
        r = r.json(&b).unwrap();
    }
    c.send(r).unwrap()
}

/// The problem of a request the fake SE refuses, with its status.
fn refused(c: &Client, method: Method, target: &str, body: Option<serde_json::Value>) -> Problem {
    let mut r = Request::new(method, target);
    if let Some(b) = body {
        r = r.json(&b).unwrap();
    }
    match c.send(r) {
        Err(Error::Status {
            problem: Some(p), ..
        }) => *p,
        other => panic!("{target}: {other:?}"),
    }
}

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

/// A job started (202), and its end.
fn run(c: &Client, task: &str, body: serde_json::Value) -> Job {
    let r = send(c, Method::Post, &format!("{MVS1}/{task}"), Some(body));
    assert_eq!(r.status, 202, "{task}");
    let job: Job = r.json().unwrap();
    ended(c, &job.id)
}

fn cpc(c: &Client) -> Cpc {
    c.get(MVS1).unwrap()
}

/// Power-on, a power-on reset and deactivate: their jobs' effects, and
/// what is refused before a job starts.
#[test]
fn power_on_reset_and_deactivate() {
    let se = FakeSe::start(World::default().with_cpc("MVS1", 2)).unwrap();
    let c = client(&se);
    // Powered: power-on is the wrong state.
    let p = refused(&c, Method::Post, &format!("{MVS1}/power-on"), None);
    assert_eq!(
        (p.status, p.problem_type()),
        (Some(409), Some(ProblemType::WrongState))
    );
    let job = run(&c, "deactivate", json!({}));
    assert_eq!(
        (job.state, job.operation.as_str()),
        (JobState::Succeeded, "deactivate")
    );
    let state = cpc(&c);
    assert_eq!(
        (state.state, state.last_reset),
        (CpcStateName::NoPower, None)
    );
    // Without power, no reset, no power-off and no deactivate; the names
    // are looked at first, then the profile and the slot.
    let p = refused(&c, Method::Post, &format!("{MVS1}/power-on-reset"), None);
    assert_eq!(
        (p.problem_type(), p.detail.as_deref()),
        (
            Some(ProblemType::WrongState),
            Some("the CPC has no power: power it on first")
        )
    );
    for task in ["power-off", "deactivate"] {
        let p = refused(&c, Method::Post, &format!("{MVS1}/{task}"), None);
        assert_eq!(
            (p.problem_type(), p.detail.as_deref()),
            (Some(ProblemType::WrongState), Some("the CPC has no power")),
            "{task}"
        );
    }
    for (body, pointer) in [
        (json!({ "reset_profile": ".x" }), "/reset_profile"),
        (json!({ "iocds": "A123456789" }), "/iocds"),
    ] {
        let p = refused(
            &c,
            Method::Post,
            &format!("{MVS1}/power-on-reset"),
            Some(body),
        );
        assert_eq!(p.status, Some(422), "{pointer}");
        assert_eq!(p.errors.unwrap()[0].pointer.as_deref(), Some(pointer));
    }
    for body in [
        json!({ "reset_profile": "nosuch" }),
        json!({ "iocds": "A1" }),
    ] {
        let p = refused(
            &c,
            Method::Post,
            &format!("{MVS1}/power-on-reset"),
            Some(body.clone()),
        );
        assert_eq!(p.status, Some(404), "{body}");
    }
    let job = run(&c, "power-on", json!({}));
    assert_eq!(job.state, JobState::Succeeded);
    assert_eq!(cpc(&c).state, CpcStateName::Powered);
    // The default profile's slot, A0; then a slot of the request's,
    // which has its source.
    let job = run(&c, "power-on-reset", json!({}));
    assert_eq!(job.state, JobState::Succeeded);
    let reset = cpc(&c).last_reset.unwrap();
    assert_eq!(
        (reset.reset_profile.as_deref(), reset.iocds.as_deref()),
        (Some("default"), Some("A0"))
    );
    se.world()
        .files
        .insert("MVS1/iocds/A1/source".into(), "ID MSG1='TEST'\n".into());
    let job = run(&c, "power-on-reset", json!({ "iocds": "A1" }));
    assert_eq!(job.state, JobState::Succeeded);
    let state = cpc(&c);
    assert_eq!(state.state, CpcStateName::NotOperating);
    let reset = state.last_reset.unwrap();
    assert_eq!(
        (reset.reset_profile.as_deref(), reset.iocds.as_deref()),
        (Some("default"), Some("A1"))
    );
    let images = state.images.unwrap();
    assert_eq!(images[0].state, ImageStateName::NotOperating);
    // A profile's own slot.
    se.world()
        .files
        .insert("MVS1/profiles/reset/vm".into(), "iocds = \"A2\"\n".into());
    let job = run(&c, "power-on-reset", json!({ "reset_profile": "vm" }));
    assert_eq!(job.state, JobState::Succeeded);
    let reset = cpc(&c).last_reset.unwrap();
    assert_eq!(
        (reset.reset_profile.as_deref(), reset.iocds.as_deref()),
        (Some("vm"), Some("A2"))
    );
    // A system up: neither reset nor deactivated unforced.
    se.world().cpc("MVS1").unwrap().images.as_mut().unwrap()[0].cpus[0].state =
        CpuStateName::Operating;
    for task in ["power-on-reset", "deactivate"] {
        let p = refused(&c, Method::Post, &format!("{MVS1}/{task}"), Some(json!({})));
        assert_eq!(
            p.problem_type(),
            Some(ProblemType::SystemOperating),
            "{task}"
        );
    }
    let job = run(&c, "power-on-reset", json!({ "force": true }));
    assert_eq!(job.state, JobState::Succeeded);
    let cpus = &cpc(&c).images.unwrap()[0].cpus;
    assert!(cpus.iter().all(|u| u.state == CpuStateName::Stopped));
    // Busy: a reset is refused; deactivate is not, and the job the CPC
    // was busy with ends, cancelled (D240 Q3).
    se.world().job_time = Duration::from_secs(30);
    let r = send(&c, Method::Post, &format!("{MVS1}/power-on-reset"), None);
    assert_eq!(r.status, 202);
    let reset: Job = r.json().unwrap();
    let p = refused(&c, Method::Post, &format!("{MVS1}/power-on-reset"), None);
    assert_eq!(p.problem_type(), Some(ProblemType::ObjectBusy));
    let r = send(&c, Method::Post, &format!("{MVS1}/deactivate"), None);
    assert_eq!(r.status, 202);
    let off: Job = r.json().unwrap();
    assert_eq!(ended(&c, &reset.id).state, JobState::Cancelled);
    assert_eq!(cpc(&c).busy_job.as_deref(), Some(off.id.as_str()));
    for task in ["power-on", "power-on-reset", "deactivate"] {
        let p = refused(&c, Method::Post, &format!("/api/v1/cpcs/VM1/{task}"), None);
        assert_eq!(p.status, Some(404), "{task}");
    }
}

/// A running script cancelled: it ends at once, its effect not done, the
/// CPC no longer busy; a job whose operation cannot be cancelled, one
/// that has ended, is the wrong state, an unknown one 404.
#[test]
fn a_job_cancelled() {
    let se = FakeSe::start(World::default().with_cpc("MVS1", 1)).unwrap();
    se.world().job_time = Duration::from_secs(30);
    let c = client(&se);
    let r = send(&c, Method::Post, &format!("{MVS1}/deactivate"), None);
    let off: Job = r.json().unwrap();
    let p = refused(
        &c,
        Method::Delete,
        &format!("/api/v1/jobs/{}", off.id),
        None,
    );
    assert_eq!(
        (p.problem_type(), p.detail.as_deref()),
        (
            Some(ProblemType::WrongState),
            Some("a deactivate cannot be cancelled")
        )
    );
    se.world().end_job(&off.id);
    ended(&c, &off.id);
    se.world().cpc("MVS1").unwrap().state = CpcStateName::NotOperating;
    let r = send(
        &c,
        Method::Post,
        &format!("{MVS1}/images/MVS1/scripts"),
        Some(json!({ "file": "ipl.script" })),
    );
    let job: Job = r.json().unwrap();
    assert_eq!(cpc(&c).busy_job.as_deref(), Some(job.id.as_str()));
    let r = send(
        &c,
        Method::Delete,
        &format!("/api/v1/jobs/{}", job.id),
        None,
    );
    assert_eq!((r.status, r.body.len()), (202, 0));
    let now = ended(&c, &job.id);
    assert_eq!(now.state, JobState::Cancelled);
    let state = cpc(&c);
    assert_eq!(
        (state.busy_job, state.state),
        (None, CpcStateName::NotOperating)
    );
    let p = refused(
        &c,
        Method::Delete,
        &format!("/api/v1/jobs/{}", job.id),
        None,
    );
    assert_eq!(
        (p.status, p.problem_type()),
        (Some(409), Some(ProblemType::WrongState))
    );
    let p = refused(&c, Method::Delete, "/api/v1/jobs/99", None);
    assert_eq!(p.status, Some(404));
    let kinds: Vec<_> = se
        .world()
        .events
        .iter()
        .filter_map(|e| e.job.as_ref())
        .filter(|j| j.id == job.id)
        .map(|j| j.state.clone())
        .collect();
    assert_eq!(kinds, [JobState::Running, JobState::Cancelled]);
}

/// The SE's settings for the CPC: each member given changes, an empty
/// description removes it, an activation profile that does not exist is
/// 422 at its member; the CPC's status is an event.
#[test]
fn the_settings_of_a_cpc() {
    let se = FakeSe::start(
        World::default()
            .with_cpc("MVS1", 1)
            .with_file("MVS1/profiles/reset/night", "description = \"x\"\n"),
    )
    .unwrap();
    let c = client(&se);
    let r = send(
        &c,
        Method::Patch,
        MVS1,
        Some(json!({ "lockout_disruptive_tasks": true, "description": "test bed" })),
    );
    assert_eq!(r.status, 200);
    let shown: Cpc = r.json().unwrap();
    assert_eq!(
        (shown.lockout_disruptive_tasks, shown.description.as_deref()),
        (Some(true), Some("test bed"))
    );
    let r = send(
        &c,
        Method::Patch,
        MVS1,
        Some(json!({ "description": "", "activation_profile": "night" })),
    );
    let shown: Cpc = r.json().unwrap();
    assert_eq!(
        (
            shown.lockout_disruptive_tasks,
            shown.description,
            shown.activation_profile.as_deref()
        ),
        (Some(true), None, Some("night"))
    );
    let p = refused(
        &c,
        Method::Patch,
        MVS1,
        Some(json!({ "activation_profile": "nosuch" })),
    );
    assert_eq!(p.status, Some(422));
    assert_eq!(
        p.errors.unwrap()[0].pointer.as_deref(),
        Some("/activation_profile")
    );
    // What changes nothing publishes no status.
    let r = send(
        &c,
        Method::Patch,
        MVS1,
        Some(json!({ "lockout_disruptive_tasks": true })),
    );
    assert_eq!(r.status, 200);
    let statuses = se
        .world()
        .events
        .iter()
        .filter(|e| e.status.is_some())
        .count();
    assert_eq!(statuses, 2);
}

/// A release fetched, alone and by `addImage`: refused, cancelled and
/// done as at the real SE (D247 step 5e).
#[test]
fn a_release_fetched() {
    let mut w = World::default().with_cpc("MVS1", 1);
    w.systems = serde_json::from_value(json!([
        {"name": "mine", "version": "1", "image": "MINE", "source": "home"},
        {"name": "tk4", "version": "8", "image": "TK4", "source": "built-in", "fetchable": true},
        {"name": "tk5", "version": "6", "image": "TK5", "source": "built-in", "fetchable": true}
    ]))
    .unwrap();
    w.job_time = Duration::from_secs(60);
    let se = FakeSe::start(w).unwrap();
    let c = client(&se);
    let of = |system: &str| format!("/api/v1/systems/{system}/fetch");
    let cancel = |id: &str| {
        send(&c, Method::Delete, &format!("/api/v1/jobs/{id}"), None);
        assert_eq!(ended(&c, id).state, JobState::Cancelled);
    };
    for (system, status, kind) in [
        ("nosuch", 404, ProblemType::NotFound),
        ("mine", 409, ProblemType::WrongState),
    ] {
        let p = refused(&c, Method::Post, &of(system), None);
        assert_eq!((p.status, p.problem_type()), (Some(status), Some(kind)));
    }
    let job: Job = send(&c, Method::Post, &of("tk5"), None).json().unwrap();
    assert_eq!(job.target.as_deref(), Some("/api/v1/systems/tk5"));
    // The CPC isn't busy with it; another fetch of the same waits.
    let cpc: Cpc = c.get(MVS1).unwrap();
    assert_eq!(cpc.busy_job, None);
    let p = refused(&c, Method::Post, &of("tk5"), None);
    assert_eq!(p.problem_type(), Some(ProblemType::ObjectBusy));
    assert_eq!(p.job.as_deref(), Some(job.id.as_str()));

    // With an image: while that job fetches it, refused; then cancelled.
    se.world().cpcs[0].state = CpcStateName::NoPower;
    let images = format!("{MVS1}/images");
    let body = |system: &str| Some(json!({ "system": system, "fetch": true }));
    let p = refused(&c, Method::Post, &images, body("tk5"));
    assert_eq!(p.problem_type(), Some(ProblemType::ObjectBusy));
    cancel(&job.id);
    let p = refused(&c, Method::Post, &images, body("mine"));
    assert_eq!(p.problem_type(), Some(ProblemType::ReleaseMissing));
    let r = send(&c, Method::Post, &images, body("tk5"));
    cancel(&r.json::<Job>().unwrap().id);
    assert!(se.world().releases.is_empty());

    // Done: the release is there, and no fetch is asked for with it.
    se.world().job_time = Duration::from_millis(20);
    let job: Job = send(&c, Method::Post, &of("tk5"), None).json().unwrap();
    assert_eq!(ended(&c, &job.id).state, JobState::Succeeded);
    let p = refused(&c, Method::Post, &of("tk5"), None);
    assert_eq!(p.problem_type(), Some(ProblemType::Exists));
    let r = send(&c, Method::Post, &images, Some(json!({ "system": "tk5" })));
    let job = ended(&c, &r.json::<Job>().unwrap().id);
    assert_eq!(job.state, JobState::Succeeded);
    assert_eq!(se.world().releases, ["tk5"]);
}

/// The images, a device, and the log by time, severity and count.
#[test]
fn images_a_device_and_the_log() {
    let device: Device =
        serde_json::from_value(json!({ "number": "0190", "type": "3350" })).unwrap();
    let se = FakeSe::start(
        World::default()
            .with_cpc("MVS1", 2)
            .with_device("MVS1", device),
    )
    .unwrap();
    let c = client(&se);
    let images: Vec<Image> = c.get(&format!("{MVS1}/images")).unwrap();
    assert_eq!((images.len(), images[0].cpus.len()), (1, 2));
    let d: Device = c.get(&format!("{MVS1}/devices/0190")).unwrap();
    assert_eq!(d.kind, "3350");
    let p = refused(&c, Method::Get, &format!("{MVS1}/devices/0191"), None);
    assert_eq!(p.status, Some(404));
    // Before the power-on reset there is no IOCDS in use: no devices, and
    // 409 for one of them, as the real SE answers.
    for state in [CpcStateName::NoPower, CpcStateName::Powered] {
        let of = |w: &mut World, s: CpcStateName| {
            std::mem::replace(&mut w.cpc("MVS1").unwrap().state, s)
        };
        let before = of(&mut se.world(), state);
        let p = refused(&c, Method::Get, &format!("{MVS1}/devices/0190"), None);
        assert_eq!(p.status, Some(409));
        assert_eq!(p.problem_type(), Some(ProblemType::WrongState));
        let all: Vec<Device> = c.get(&format!("{MVS1}/devices")).unwrap();
        assert!(all.is_empty());
        of(&mut se.world(), before);
    }
    let entry = |id: &str, severity: Severity, time: &str| Message {
        id: id.into(),
        severity,
        text: id.into(),
        time: Some(time.into()),
        cpu: None,
        device: None,
        acting_user: None,
        request_id: None,
        line: None,
    };
    {
        let mut w = se.world();
        w.log.push((
            "MVS1".into(),
            entry("FE0001I", Severity::Info, "2026-12-16T10:00:00Z"),
        ));
        w.log.push((
            "MVS1".into(),
            entry("FE0002W", Severity::Warning, "2026-12-16T11:00:00Z"),
        ));
        w.log.push((
            "MVS1".into(),
            entry("FE0003E", Severity::Error, "2026-12-16T12:00:00Z"),
        ));
        w.log.push((
            "VM1".into(),
            entry("FE0004E", Severity::Error, "2026-12-16T12:00:00Z"),
        ));
    }
    let ids = |query: &str| -> Vec<String> {
        let log: Vec<Message> = c.get(&format!("{MVS1}/log{query}")).unwrap();
        log.into_iter().map(|m| m.id).collect()
    };
    assert_eq!(ids(""), ["FE0001I", "FE0002W", "FE0003E"]);
    assert_eq!(ids("?severity=W"), ["FE0002W", "FE0003E"]);
    assert_eq!(ids("?since=2026-12-16T11:00:00Z"), ["FE0002W", "FE0003E"]);
    assert_eq!(ids("?last=1"), ["FE0003E"]);
    let p = refused(&c, Method::Get, &format!("{MVS1}/log?last=0"), None);
    assert_eq!(p.status, Some(422));
    // The hardware messages stay as they were served before.
    let kept: Vec<HardwareMessage> = c.get(&format!("{MVS1}/hardware-messages")).unwrap();
    assert!(kept.is_empty());
}
