//! The fake SE's IOCDS slots of D246 step 3 through se-client: the slots
//! listed and read with their ETags, a slot's write protection, an erase,
//! a build as a job and a check, the report and the IOCDS as stored, with
//! the refusals a client tells apart.

use std::sync::Arc;
use std::time::{Duration, Instant};

use ferrite_se_api::{IocdsSlot, Job, JobState, Method, Problem, ProblemType};
use ferrite_se_client::{Client, Error, Options, Request, Response, Tcp};
use ferrite_se_fake::{FakeSe, World};
use serde_json::json;

const SLOTS: &str = "/api/v1/cpcs/MVS1/iocds";

/// An IOCP source with a name in its `ID` statement.
const SOURCE: &str = "         ID    MSG1='TEST BED',SYSTEM=(3033,1)\n";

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

fn request(method: Method, target: &str, body: Option<serde_json::Value>) -> Request {
    let r = Request::new(method, target);
    match body {
        Some(b) => r.json(&b).unwrap(),
        None => r,
    }
}

fn refused(c: &Client, r: Request) -> Problem {
    match c.send(r) {
        Err(Error::Status {
            problem: Some(p), ..
        }) => *p,
        other => panic!("{other:?}"),
    }
}

fn slot(c: &Client, name: &str) -> (IocdsSlot, String) {
    let r = c
        .send(request(Method::Get, &format!("{SLOTS}/{name}"), None))
        .unwrap();
    (r.json().unwrap(), r.etag().unwrap().to_owned())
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

fn build(c: &Client, name: &str, body: serde_json::Value) -> Response {
    c.send(request(
        Method::Post,
        &format!("{SLOTS}/{name}/build"),
        Some(body),
    ))
    .unwrap()
}

/// The slots: A0 to A3, those with files and the reset profiles', each
/// with its ETag; 422 for no slot's name and for one that differs from a
/// slot's file only in case, 404 for a slot the CPC does not have.
#[test]
fn the_slots_and_their_etags() {
    let se = FakeSe::start(
        World::default()
            .with_cpc("MVS1", 1)
            .with_file("MVS1/iocds/B1/source", SOURCE)
            .with_file("MVS1/profiles/reset/vm", "iocds = \"C7\"\n"),
    )
    .unwrap();
    let c = client(&se);
    let list: Vec<IocdsSlot> = c.get(SLOTS).unwrap();
    let names: Vec<_> = list.iter().map(|s| s.slot.as_str()).collect();
    assert_eq!(names, ["A0", "A1", "A2", "A3", "B1", "C7"]);
    assert!(list.iter().all(|s| !s.write_protected));
    let (a0, tag) = slot(&c, "A0");
    assert_eq!((a0.active, a0.built), (false, None));
    assert_eq!(slot(&c, "A0").1, tag);
    for (name, status) in [("A0-1", 422), ("b1", 422), ("Z9", 404)] {
        let p = refused(&c, request(Method::Get, &format!("{SLOTS}/{name}"), None));
        assert_eq!(p.status, Some(status), "{name}");
    }
    // The slot of the last power-on reset is active.
    se.world().cpc("MVS1").unwrap().last_reset =
        serde_json::from_value(json!({ "iocds": "A0" })).unwrap();
    let (a0, next) = slot(&c, "A0");
    assert!(a0.active);
    assert_ne!(next, tag);
}

/// A slot's write protection, with If-Match: 428 without it, 412 for
/// another ETag; the slot and its new ETag answered.
#[test]
fn a_slot_write_protected() {
    let se = FakeSe::start(World::default().with_cpc("MVS1", 1)).unwrap();
    let c = client(&se);
    let target = format!("{SLOTS}/A1");
    let on = json!({ "write_protected": true });
    let p = refused(&c, request(Method::Patch, &target, Some(on.clone())));
    assert_eq!(p.status, Some(428));
    let p = refused(
        &c,
        request(Method::Patch, &target, Some(on.clone())).header("If-Match", "\"0\""),
    );
    assert_eq!(p.problem_type(), Some(ProblemType::Changed));
    let (_, tag) = slot(&c, "A1");
    let r = c
        .send(request(Method::Patch, &target, Some(on)).header("If-Match", tag.clone()))
        .unwrap();
    let shown: IocdsSlot = r.json().unwrap();
    assert!(shown.write_protected);
    assert_ne!(r.etag(), Some(tag.as_str()));
    assert_eq!(
        se.world().write_protected,
        [("MVS1".to_string(), "A1".to_string())]
    );
    // A protected slot is listed even without files.
    se.world()
        .write_protected
        .push(("MVS1".into(), "Q1".into()));
    let list: Vec<IocdsSlot> = c.get(SLOTS).unwrap();
    assert!(list.iter().any(|s| s.slot == "Q1"));
}

/// A build: a job of the slot, which does not make the CPC busy and
/// cannot be cancelled, writing the IOCDS and the report; a check writes
/// nothing and gives the report in its result. An erase removes them and
/// keeps the source.
#[test]
fn a_slot_built_checked_and_erased() {
    let se = FakeSe::start(
        World::default()
            .with_cpc("MVS1", 1)
            .with_file("MVS1/iocds/A1/source", SOURCE),
    )
    .unwrap();
    let c = client(&se);
    // No source: 404; nothing built: no report, no IOCDS.
    let p = refused(
        &c,
        request(Method::Post, &format!("{SLOTS}/A2/build"), None),
    );
    assert_eq!(p.status, Some(404));
    for part in ["report", "data"] {
        let p = refused(
            &c,
            request(Method::Get, &format!("{SLOTS}/A1/{part}"), None),
        );
        assert_eq!(p.status, Some(404), "{part}");
    }
    // A check: the report in the result, nothing written.
    let r = build(&c, "A1", json!({ "check": true }));
    assert_eq!(r.status, 202);
    let job: Job = r.json().unwrap();
    assert_eq!(
        (job.operation.as_str(), job.target.as_deref()),
        ("buildIocds", Some("/api/v1/cpcs/MVS1/iocds/A1"))
    );
    let job = ended(&c, &job.id);
    let result = serde_json::to_value(job.result.unwrap()).unwrap();
    assert_eq!(result["return_code"], 0);
    assert!(result["report"].as_str().unwrap().contains("TEST BED"));
    assert_eq!(slot(&c, "A1").0.built, None);
    // A build that runs: the CPC is not busy, a second build of the slot
    // is, and the build cannot be cancelled.
    se.world().job_time = Duration::from_secs(30);
    let job: Job = build(&c, "A1", json!({})).json().unwrap();
    assert!(se.world().cpcs[0].busy_job.is_none());
    let p = refused(
        &c,
        request(Method::Post, &format!("{SLOTS}/A1/build"), None),
    );
    assert_eq!(
        (p.problem_type(), p.job.as_deref()),
        (Some(ProblemType::ObjectBusy), Some(job.id.as_str()))
    );
    let p = refused(
        &c,
        request(Method::Delete, &format!("/api/v1/jobs/{}", job.id), None),
    );
    assert_eq!(
        p.detail.as_deref(),
        Some("a buildIocds cannot be cancelled")
    );
    se.world().end_job(&job.id);
    let job = ended(&c, &job.id);
    assert_eq!(job.state, JobState::Succeeded);
    let result = serde_json::to_value(job.result.unwrap()).unwrap();
    assert_eq!(result, json!({ "return_code": 0 }));
    let (a1, _) = slot(&c, "A1");
    assert_eq!(
        (a1.name.as_deref(), a1.current, a1.unusable),
        (Some("TEST BED"), Some(true), None)
    );
    assert!(a1.built.is_some() && a1.source_checksum.is_some());
    let r = c
        .send(request(Method::Get, &format!("{SLOTS}/A1/data"), None))
        .unwrap();
    assert!(
        String::from_utf8(r.body)
            .unwrap()
            .starts_with("[generated]")
    );
    let r = c
        .send(request(Method::Get, &format!("{SLOTS}/A1/report"), None))
        .unwrap();
    assert!(String::from_utf8(r.body).unwrap().contains("TEST BED"));
    // Another source: the IOCDS is no longer current.
    se.world()
        .files
        .insert("MVS1/iocds/A1/source".into(), format!("{SOURCE}*\n"));
    assert_eq!(slot(&c, "A1").0.current, Some(false));
    // Protected: no build, no erase; a check still.
    se.world()
        .write_protected
        .push(("MVS1".into(), "A1".into()));
    let p = refused(
        &c,
        request(Method::Post, &format!("{SLOTS}/A1/build"), None),
    );
    assert_eq!(p.problem_type(), Some(ProblemType::WriteProtected));
    let erase =
        |tag: &str| request(Method::Delete, &format!("{SLOTS}/A1"), None).header("If-Match", tag);
    let (_, tag) = slot(&c, "A1");
    let p = refused(&c, erase(&tag));
    assert_eq!(p.problem_type(), Some(ProblemType::WriteProtected));
    se.world().write_protected.clear();
    // Active: no erase.
    se.world().cpc("MVS1").unwrap().last_reset =
        serde_json::from_value(json!({ "iocds": "A1" })).unwrap();
    let (_, tag) = slot(&c, "A1");
    let p = refused(&c, erase(&tag));
    assert_eq!(p.problem_type(), Some(ProblemType::WrongState));
    se.world().cpc("MVS1").unwrap().last_reset = None;
    // Without If-Match 428, another ETag 412; then erased, the source
    // kept; erased again: 404.
    let p = refused(&c, request(Method::Delete, &format!("{SLOTS}/A1"), None));
    assert_eq!(p.status, Some(428));
    assert_eq!(refused(&c, erase("\"0\"")).status, Some(412));
    let (_, tag) = slot(&c, "A1");
    assert_eq!(c.send(erase(&tag)).unwrap().status, 204);
    let w = se.world();
    assert!(w.files.contains_key("MVS1/iocds/A1/source"));
    assert!(!w.files.contains_key("MVS1/iocds/A1/iocds"));
    assert!(!w.files.contains_key("MVS1/iocds/A1/report"));
    drop(w);
    let (_, tag) = slot(&c, "A1");
    assert_eq!(refused(&c, erase(&tag)).status, Some(404));
}

/// A source with errors (a card the fake's IOCP refuses: one that starts
/// with `ERROR`): its check succeeds, IOCP's return code 8 and the report
/// in the result; its build fails as the real SE's, FE0815E, the return
/// code in the result and the slot as it was. A body is read before the
/// slot's name, as the real SE reads them (D246 step 3).
#[test]
fn a_source_with_errors() {
    let se = FakeSe::start(
        World::default()
            .with_cpc("MVS1", 1)
            .with_file("MVS1/iocds/A1/source", &format!("{SOURCE}ERROR CARD\n")),
    )
    .unwrap();
    let c = client(&se);
    let job: Job = build(&c, "A1", json!({ "check": true })).json().unwrap();
    let job = ended(&c, &job.id);
    assert_eq!(job.state, JobState::Succeeded);
    let result = serde_json::to_value(job.result.unwrap()).unwrap();
    assert_eq!(result["return_code"], 8);
    let report = result["report"].as_str().unwrap();
    assert!(report.contains("card 2: ERROR CARD: an error"), "{report}");
    assert!(report.ends_with("return code 8\n"), "{report}");

    let job: Job = build(&c, "A1", json!({})).json().unwrap();
    let job = ended(&c, &job.id);
    assert_eq!(job.state, JobState::Failed);
    let error = job.error.unwrap();
    assert_eq!(
        (error.message_id.as_deref(), error.detail.as_deref()),
        (
            Some("FE0815E"),
            Some("IOCDS A1 has errors: it was not built, and the slot is as it was")
        )
    );
    let result = serde_json::to_value(job.result.unwrap()).unwrap();
    assert_eq!(result, json!({ "return_code": 8 }));
    assert_eq!(slot(&c, "A1").0.built, None);

    // A bad body before a bad slot's name: the body's 422.
    for (method, target, body) in [
        (Method::Post, "Z!/build", json!({ "check": 1 })),
        (Method::Patch, "Z!", json!({ "write_protected": "yes" })),
    ] {
        let r =
            request(method, &format!("{SLOTS}/{target}"), Some(body)).header("If-Match", "\"0\"");
        let p = refused(&c, r);
        assert_eq!(p.status, Some(422), "{target}");
        let detail = p.detail.unwrap_or_default();
        assert!(
            detail.starts_with("a body that is not the operation's"),
            "{target}: {detail}"
        );
    }
    let p = refused(
        &c,
        request(Method::Post, &format!("{SLOTS}/Z!/build"), None),
    );
    assert_eq!(p.errors.unwrap()[0].parameter.as_deref(), Some("slot"));
}
