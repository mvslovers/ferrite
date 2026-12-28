//! The fake SE's machine (D246 step 1b) through se-client, against the
//! real SE's answers where a client tells them apart (step 1b-1), and
//! the faults of a disk's medium (step 1b-2).

use std::sync::Arc;
use std::time::{Duration, Instant};

use ferrite_se_api::{
    Cpc, CpuStateName, Device, Fault, Hex, Job, JobState, Method, Problem, ProblemType,
    StorageBlock, StorageKeys,
};
use ferrite_se_client::{Client, Error, Options, Request, Response, Tcp};
use ferrite_se_fake::{FakeSe, World};
use serde_json::json;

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

/// The pointer or parameter of a problem's one error, and its detail.
fn at(p: &Problem) -> (String, String) {
    let errors = p.errors.as_deref().unwrap_or_default();
    assert_eq!(errors.len(), 1, "{p:?}");
    let e = &errors[0];
    (
        e.pointer.clone().or_else(|| e.parameter.clone()).unwrap(),
        e.detail.clone(),
    )
}

/// The texts of the messages the fake said with this id, with their CPU.
fn said(se: &FakeSe, id: &str) -> Vec<(String, Option<u8>)> {
    se.world()
        .events
        .iter()
        .filter_map(|e| e.message.as_ref())
        .filter(|m| m.id == id)
        .map(|m| (m.text.clone(), m.cpu.map(|c| c.0)))
        .collect()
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

const MVS1: &str = "/api/v1/cpcs/MVS1/images/MVS1";

/// F1: a dump makes the CPC busy with no job, and a disruptive task is
/// not refused while it runs, as the real SE's dump.
#[test]
fn a_dump_does_not_make_the_cpc_busy() {
    let mut world = World::default().with_cpc("MVS1", 1);
    world.job_time = Duration::from_millis(300);
    let se = FakeSe::start(world).unwrap();
    let c = client(&se);
    let r = send(&c, Method::Post, &format!("{MVS1}/dumps"), None);
    assert_eq!(r.status, 202);
    let job: Job = r.json().unwrap();
    let cpc: Cpc = c.get("/api/v1/cpcs/MVS1").unwrap();
    assert_eq!(cpc.busy_job, None);
    let r = send(
        &c,
        Method::Post,
        &format!("{MVS1}/reset"),
        Some(json!({ "type": "normal" })),
    );
    assert_eq!(r.status, 200);
    assert_eq!(ended(&c, &job.id).state, JobState::Succeeded);
    // A disruptive job still makes it busy, and its end frees it.
    let r = send(
        &c,
        Method::Post,
        "/api/v1/cpcs/MVS1/power-off",
        Some(json!({})),
    );
    let off: Job = r.json().unwrap();
    let cpc: Cpc = c.get("/api/v1/cpcs/MVS1").unwrap();
    assert_eq!(cpc.busy_job.as_deref(), Some(off.id.as_str()));
    ended(&c, &off.id);
    let cpc: Cpc = c.get("/api/v1/cpcs/MVS1").unwrap();
    assert_eq!(cpc.busy_job, None);
}

/// F2 and F5: an alter of no byte is 422 at `/data` in the real SE's
/// words, and a display answers the address as a number, not as the
/// query wrote it.
#[test]
fn storage_as_the_real_se_answers_it() {
    let se = FakeSe::start(World::default().with_cpc("MVS1", 2)).unwrap();
    let c = client(&se);
    let target = format!("{MVS1}/storage");
    for (data, detail) in [
        // As the API's Hex member, which no digit is not.
        ("", None),
        (
            "ABC",
            Some("the bytes: an even number of hexadecimal digits"),
        ),
        ("00".repeat(4097).as_str(), Some("1 to 4096 bytes")),
    ] {
        let p = refused(
            &c,
            Method::Put,
            &target,
            Some(json!({ "space": "absolute", "address": "100", "data": data })),
        );
        assert_eq!(p.status, Some(422));
        let (pointer, why) = at(&p);
        assert_eq!(pointer, "/data");
        if let Some(d) = detail {
            assert_eq!(why, d);
        }
    }
    // Every CPU stopped, else not-stopped in the real SE's words.
    se.world().cpcs[0].images.as_mut().unwrap()[0].cpus[1].state = CpuStateName::Operating;
    let p = refused(
        &c,
        Method::Put,
        &target,
        Some(json!({ "space": "absolute", "address": "100", "data": "01" })),
    );
    assert_eq!(p.problem_type(), Some(ProblemType::NotStopped));
    assert_eq!(
        p.detail.as_deref(),
        Some("CPU 1 is not stopped: alter needs every CPU stopped")
    );
    se.world().cpcs[0].images.as_mut().unwrap()[0].cpus[1].state = CpuStateName::Stopped;
    let r = send(
        &c,
        Method::Put,
        &target,
        Some(json!({ "space": "real", "address": "0100", "data": "0102" })),
    );
    assert_eq!(r.status, 204);
    assert_eq!(
        said(&se, "FE0315I"),
        [("000100 (absolute 000100)  2 bytes altered".to_owned(), None)]
    );
    let shown: StorageBlock = c
        .get(&format!("{target}?space=absolute&address=0000100&length=2"))
        .unwrap();
    assert_eq!(shown.address.0, "100");
    assert_eq!(shown.data.0, "0102");
}

/// `alterKeys` as the real SE does it: FE0323I for each block, and the
/// refusals' status and place.
#[test]
fn an_alter_of_storage_keys() {
    let se = FakeSe::start(World::default().with_cpc("MVS1", 1)).unwrap();
    let c = client(&se);
    let target = format!("{MVS1}/keys");
    let put = |body| send(&c, Method::Put, &target, Some(body));
    let r = put(json!({ "address": "900", "block_size": 2048, "keys": ["36", "f8"] }));
    assert_eq!(r.status, 200);
    // The keys as the CPC reads them back, not as they were spelled.
    assert_eq!(
        r.json::<serde_json::Value>().unwrap(),
        json!({ "address": "800", "block_size": 2048, "keys": ["36", "F8"] })
    );
    let shown: StorageKeys = c.get(&format!("{target}?address=800&length=4096")).unwrap();
    assert_eq!(shown.address.0, "800");
    assert_eq!(shown.keys, [Hex::new("36"), Hex::new("F8")]);
    assert_eq!(
        said(&se, "FE0323I"),
        [
            (
                "000800 key 3, fetch protection 0, reference 1, change 1".to_owned(),
                None
            ),
            (
                "001000 key F, fetch protection 1, reference 0, change 0".to_owned(),
                None
            ),
        ]
    );
    for body in [
        json!({ "address": "0", "block_size": 4096, "keys": ["00"] }),
        json!({ "address": "0", "block_size": 2048, "keys": ["01"] }),
        json!({ "address": "F800", "block_size": 2048, "keys": ["00", "00"] }),
        json!({ "address": "0", "block_size": 2048, "keys": [] }),
    ] {
        let p = refused(&c, Method::Put, &target, Some(body.clone()));
        assert_eq!(p.status, Some(422), "{body}");
    }
}

/// F3: a compare set is 201 with where it is.
#[test]
fn a_compare_set_says_where_it_is() {
    let se = FakeSe::start(World::default().with_cpc("MVS1", 1)).unwrap();
    let c = client(&se);
    for n in 1..=2 {
        let r = send(
            &c,
            Method::Post,
            &format!("{MVS1}/compares"),
            Some(json!({ "kind": "store", "address": "1000" })),
        );
        assert_eq!(r.status, 201);
        assert_eq!(
            r.location(),
            Some(format!("{MVS1}/compares/{n}").as_str()),
            "{n}"
        );
    }
}

/// F4: FE0322I says the registers altered with what they hold, of the
/// CPU, as `ferrite run`'s console and the real SE say it.
#[test]
fn an_alter_of_registers_says_them() {
    let se = FakeSe::start(World::default().with_cpc("MVS1", 2)).unwrap();
    let c = client(&se);
    let values: Vec<String> = (0..16).map(|n| format!("{n:08X}")).collect();
    let r = send(
        &c,
        Method::Put,
        &format!("{MVS1}/cpus/1/registers/gpr"),
        Some(json!({ "set": "gpr", "values": values })),
    );
    assert_eq!(r.status, 200);
    let r = send(
        &c,
        Method::Put,
        &format!("{MVS1}/cpus/0/registers/psw"),
        Some(json!({ "set": "psw", "values": ["070C000080001000"] })),
    );
    assert_eq!(r.status, 200);
    let gprs: Vec<String> = (0..16).map(|n| format!("{n:X} {n:08X}")).collect();
    assert_eq!(
        said(&se, "FE0322I"),
        [
            (format!("CPU 1 altered: GPR {}", gprs.join(" ")), Some(1)),
            ("CPU 0 altered: PSW 070C0000 80001000".to_owned(), Some(0)),
        ]
    );
}

fn disk(number: &str, kind: &str) -> Device {
    serde_json::from_value(json!({ "number": number, "type": kind })).unwrap()
}

/// The faults of a disk: set (in place of the one at its place and area),
/// listed in the order of their places, and cleared at a place (read as
/// the drive reads it) or all, each said as the CPC says it; refused for its shape, for a place the drive refuses, for a
/// device not in the IOCDS (before the power), for a device that is no
/// disk and without power (D246 step 1b-2).
#[test]
fn the_faults_of_a_disk() {
    let se = FakeSe::start(
        World::default()
            .with_cpc("MVS1", 1)
            .with_device("MVS1", disk("0190", "3350"))
            .with_device("MVS1", disk("00C", "2540R")),
    )
    .unwrap();
    let c = client(&se);
    let faults = "/api/v1/cpcs/MVS1/devices/190/faults";
    let list = |c: &Client| -> Vec<Fault> { c.get(faults).unwrap() };
    assert!(list(&c).is_empty());
    let data = json!({
        "place": { "track": { "cylinder": 10, "head": 3, "record": { "place": 1 } } },
        "area": "data",
        "kind": "correctable",
    });
    let r = send(&c, Method::Post, faults, Some(data.clone()));
    assert_eq!(r.status, 200);
    let set: Fault = r.json().unwrap();
    assert_eq!(
        (set.at, set.pattern.map(|p| p.0)),
        (Some(0), Some("80".into()))
    );
    let mut again = data.clone();
    again["kind"] = json!("permanent");
    again["times"] = json!(2);
    assert_eq!(send(&c, Method::Post, faults, Some(again)).status, 200);
    let ha = json!({
        "place": { "track": { "cylinder": 0, "head": 0 } },
        "area": "ha",
        "kind": "temporary",
    });
    assert_eq!(send(&c, Method::Post, faults, Some(ha)).status, 200);
    let all = list(&c);
    assert_eq!(all.len(), 2);
    // In the order of their places: the home address of 0 0 first.
    assert_eq!(all[0].area.name(), "ha");
    assert_eq!((all[1].times, all[1].at), (Some(2), None));
    assert_eq!(
        said(&se, "FE0232I"),
        [
            (
                "device 190: fault 10 3 1 data correctable at 0 pattern 80".into(),
                None
            ),
            (
                "device 190: fault 10 3 1 data permanent times 2, in place of the one there".into(),
                None
            ),
            ("device 190: fault 0 0 ha temporary".into(), None),
        ]
    );
    // A clear at a place takes the faults there, then all.
    let r = send(&c, Method::Delete, &format!("{faults}?place=10+3"), None);
    assert_eq!(r.status, 204);
    assert_eq!(list(&c).len(), 1);
    assert_eq!(send(&c, Method::Delete, faults, None).status, 204);
    assert!(list(&c).is_empty());
    assert_eq!(
        said(&se, "FE0234I"),
        [
            ("device 190: 1 fault(s) cleared at 10 3".into(), None),
            ("device 190: 1 fault(s) cleared".into(), None),
        ]
    );
    // The shape, at its member.
    for (body, pointer) in [
        (
            json!({ "place": { "block": 7 }, "area": "key", "kind": "permanent" }),
            "/area",
        ),
        (
            json!({ "place": {}, "area": "data", "kind": "permanent" }),
            "/place",
        ),
        (
            json!({ "place": { "block": 7 }, "area": "data", "kind": "permanent", "times": 0 }),
            "/times",
        ),
        (
            json!({ "place": { "block": 7 }, "area": "data", "kind": "temporary", "pattern": "C0" }),
            "/pattern",
        ),
        (
            json!({ "place": { "track": { "cylinder": 1, "head": 0 } }, "area": "count",
                    "kind": "permanent" }),
            "/place/track",
        ),
    ] {
        let p = refused(&c, Method::Post, faults, Some(body));
        assert_eq!(p.status, Some(422));
        assert_eq!(at(&p).0, pointer);
    }
    let p = refused(&c, Method::Delete, &format!("{faults}?place=x"), None);
    assert_eq!(at(&p).0, "place");
    // A place as the drive reads it: numbers with leading zeros, a record
    // by its ID; a place it refuses is 422 at `place`.
    let by_id = json!({
        "place": { "track": { "cylinder": 3, "head": 4, "record": { "id": 2 } } },
        "area": "key",
        "kind": "permanent",
    });
    assert_eq!(send(&c, Method::Post, faults, Some(by_id)).status, 200);
    assert_eq!(
        send(&c, Method::Post, faults, Some(data.clone())).status,
        200
    );
    let r = send(
        &c,
        Method::Delete,
        &format!("{faults}?place=3+4+id+2"),
        None,
    );
    assert_eq!(r.status, 204);
    let r = send(&c, Method::Delete, &format!("{faults}?place=010+03"), None);
    assert_eq!(r.status, 204);
    assert!(list(&c).is_empty());
    for place in ["3", "3+4+2+data+more"] {
        let p = refused(&c, Method::Delete, &format!("{faults}?place={place}"), None);
        assert_eq!(
            (p.status, at(&p).0.as_str()),
            (Some(422), "place"),
            "{place}"
        );
    }
    // No disk: 404 in the CPC's words; no power: 409.
    let p = refused(
        &c,
        Method::Get,
        "/api/v1/cpcs/MVS1/devices/00C/faults",
        None,
    );
    assert_eq!(p.status, Some(404));
    assert_eq!(p.detail.as_deref(), Some("fault 00C: no disk at 00C"));
    let p = refused(
        &c,
        Method::Get,
        "/api/v1/cpcs/MVS1/devices/191/faults",
        None,
    );
    assert_eq!(p.status, Some(404));
    assert_eq!(p.detail.as_deref(), Some("fault 191: no device 191"));
    // Without power: 409, a device not in the IOCDS as well, as the
    // CPC says that (D246 step 2); a number of another channel set
    // is 404 before the power is looked at.
    se.world().cpcs[0].state = ferrite_se_api::CpcStateName::NoPower;
    for device in ["190", "191"] {
        let p = refused(
            &c,
            Method::Get,
            &format!("/api/v1/cpcs/MVS1/devices/{device}/faults"),
            None,
        );
        assert_eq!(p.problem_type(), Some(ProblemType::WrongState), "{device}");
    }
    let p = refused(
        &c,
        Method::Get,
        "/api/v1/cpcs/MVS1/devices/1:190/faults",
        None,
    );
    assert_eq!(
        (p.status, p.detail.as_deref()),
        (Some(404), Some("device 1:190 is not in the IOCDS in use"))
    );
}
