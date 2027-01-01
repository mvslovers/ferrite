//! The SE API of steps 3a to 3c (D229) over a real socket, with a CPC
//! that answers as the control connection does: the checks before an
//! operation, power on, the power-on reset and power off as jobs, the
//! busy CPC, a lost connection, the takeover at the SE's start, the
//! power-off that the SE waits for while it goes on, or kills past its
//! limit (D240 B3), the event stream, and the image's orders: the CPU
//! orders, a CPU that acts later, an order whose outcome is unknown, the
//! rate control kept across a power-on reset, the displays and the alter
//! of storage, and the compares, kept across a power-on reset in their
//! numbers, and their trace; the integrated console; the load with its
//! script, the scripts as jobs, their cancel and power off, a program's
//! commands, of which the SE carries out `script`, and activation.

mod common;

use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::thread;
use std::time::{Duration, Instant};

use common::*;
use ferrite_control::{
    self as control, CompareAction, CompareHit, CompareSpace, ConsoleOutput, ConsoleState, Ended,
    Event, OrderKind, Rate, Reference, ReferenceKind, Report, Source, StoppedBy,
};
use ferrite_http::ws::{self, FrameWriter, Role};
use ferrite_media::ebcdic;
use ferrite_se_api::{self as api, ServerFrame};
use ferrite_se_server::{Config, Server};
use serde_json::{Value, json};

#[test]
fn the_checks_before_an_operation() {
    let se = se_with("checks", &["http://127.0.0.1:8080"], None);
    let v = se.get("/api/version");
    assert_eq!(v.status(), 200);
    assert_eq!(v.body["versions"], json!(["v1"]));
    assert_eq!(
        v.body["cpc_protocols"],
        json!([control::VERSION, control::VERSION - 1])
    );
    assert!(v.body["instance"].as_str().is_some_and(|i| !i.is_empty()));
    assert_eq!(v.sequence(), 0);
    assert_eq!(v.header("Content-Type"), Some("application/json"));
    // Host and Origin.
    let g = se.request("GET", "/api/v1/cpcs", &[("Host", "evil.example:9950")], b"");
    assert_eq!((g.status(), g.problem()), (421, Some("misdirected")));
    assert_eq!(g.header("Content-Type"), Some("application/problem+json"));
    let g = se.request("GET", "/api/v1/cpcs", &[("Host", "localhost:1")], b"");
    assert_eq!(g.status(), 200);
    let g = se.request(
        "GET",
        "/api/v1/cpcs",
        &[("Origin", "http://evil.example")],
        b"",
    );
    assert_eq!((g.status(), g.problem()), (403, Some("forbidden")));
    let g = se.request(
        "GET",
        "/api/v1/cpcs",
        &[("Origin", "http://127.0.0.1:8080")],
        b"",
    );
    assert_eq!(g.status(), 200);
    assert_eq!(
        g.header("Access-Control-Allow-Origin"),
        Some("http://127.0.0.1:8080")
    );
    assert_eq!(g.header("Vary"), Some("Origin"));
    assert_eq!(
        g.header("Access-Control-Expose-Headers"),
        Some("ETag, Location, Ferrite-Event-Sequence")
    );
    let g = se.request(
        "OPTIONS",
        "/api/v1/cpcs/TEST/power-off",
        &[
            ("Origin", "http://127.0.0.1:8080"),
            ("Access-Control-Request-Method", "POST"),
            ("Access-Control-Request-Private-Network", "true"),
        ],
        b"",
    );
    assert_eq!(g.status(), 204);
    assert_eq!(g.header("Content-Length"), None);
    assert_eq!(g.header("Access-Control-Max-Age"), Some("600"));
    assert_eq!(
        g.header("Access-Control-Allow-Private-Network"),
        Some("true")
    );
    assert!(
        g.header("Access-Control-Allow-Headers")
            .unwrap()
            .contains("Ferrite-Request-Id")
    );
    // Path and method.
    let g = se.get("/api/v1/nothing");
    assert_eq!((g.status(), g.problem()), (404, Some("not-found")));
    let g = se.request("DELETE", "/api/v1/cpcs/TEST", &[], b"");
    assert_eq!((g.status(), g.header("Allow")), (405, Some("GET, PATCH")));
    // Parameters, the request's id, the CPC, the image.
    let g = se.get("/api/v1/cpcs?x=1");
    assert_eq!((g.status(), g.problem()), (422, Some("invalid")));
    assert_eq!(g.body["errors"][0]["parameter"], "x");
    let g = se.get("/api/v1/jobs?request_id=a%20b");
    assert_eq!(g.status(), 422);
    let g = se.request("GET", "/api/v1/jobs", &[(api::REQUEST_ID, "a b")], b"");
    assert_eq!(g.body["errors"][0]["parameter"], api::REQUEST_ID);
    let g = se.get("/api/v1/cpcs/OTHER");
    assert_eq!((g.status(), g.problem()), (404, Some("not-found")));
    // The CPC in any case, answered by its own name.
    let g = se.get("/api/v1/cpcs/test");
    assert_eq!((g.status(), &g.body["name"]), (200, &json!("TEST")));
    let g = se.get("/api/v1/cpcs/TEST/images/OTHER");
    assert_eq!(g.status(), 404);
    let g = se.get("/api/v1/cpcs/TEST/images/TEST/cpus/16");
    assert_eq!(g.status(), 422);
    // Every operation is built (D244 step 2): a body the operation does
    // not take is 422, before the CPC is asked.
    let g = se.put(
        "/api/v1/cpcs/TEST/images/TEST/cpus/0/registers/gpr",
        &json!({"registers": {}}),
    );
    assert_eq!(
        (g.status(), g.problem()),
        (422, Some("invalid")),
        "{}",
        g.body
    );
    // The body: unknown members, wrong types, one where none is taken,
    // one too large.
    let g = se.post("/api/v1/cpcs/TEST/power-off", &json!({"forse": true}));
    assert_eq!(
        (g.status(), g.body["errors"][0]["pointer"].as_str()),
        (422, Some("/forse"))
    );
    let g = se.post("/api/v1/cpcs/TEST/power-off", &json!({"force": 1}));
    assert_eq!(g.status(), 422);
    let g = se.post("/api/v1/cpcs/TEST/power-on", &json!({}));
    assert_eq!(g.status(), 422);
    // Refused by its length before it is sent.
    let g = se.request(
        "POST",
        "/api/v1/cpcs/TEST/power-off",
        &[("Content-Length", "1048577")],
        b"",
    );
    assert_eq!(g.status(), 413);
    assert_eq!(g.header("Connection"), Some("close"));
    // Nothing of these changed the CPC.
    assert_eq!(se.state(), "no-power");
    assert_eq!(se.get("/api/v1/jobs").body, json!([]));
}

#[test]
fn power_on_the_power_on_reset_and_power_off() {
    let se = se("power");
    let cpc = se.cpc();
    assert_eq!(cpc["state"], "no-power");
    assert_eq!(cpc["images"][0]["state"], "not-activated");
    let g = se.post("/api/v1/cpcs/TEST/power-on-reset", &Value::Null);
    assert_eq!((g.status(), g.problem()), (409, Some("wrong-state")));
    let g = se.request(
        "POST",
        "/api/v1/cpcs/Test/power-on",
        &[(api::REQUEST_ID, "on-1"), (api::ACTING_USER, "op")],
        b"",
    );
    assert_eq!(g.status(), 202);
    let id = g.body["id"].as_str().unwrap();
    assert_eq!(
        g.header("Location"),
        Some(format!("/api/v1/jobs/{id}").as_str())
    );
    assert_eq!(g.body["state"], "succeeded");
    assert_eq!(g.body["target"], "/api/v1/cpcs/TEST");
    assert_eq!(g.body["acting_user"], "op");
    let found = se.get("/api/v1/jobs?request_id=on-1").body;
    assert_eq!(found.as_array().unwrap().len(), 1);
    assert_eq!(found[0]["id"], id);
    assert_eq!(se.state(), "powered");
    assert_eq!(
        se.fakes.starts.load(Ordering::SeqCst),
        0,
        "no process at power on"
    );
    let g = se.post("/api/v1/cpcs/TEST/power-on", &Value::Null);
    assert_eq!((g.status(), g.problem()), (409, Some("wrong-state")));
    // The reset profile must exist, and so must an IOCDS slot named
    // instead of the profile's, by its IOCDS or its source (step 3c).
    let g = se.post(
        "/api/v1/cpcs/TEST/power-on-reset",
        &json!({"reset_profile": "NOPE"}),
    );
    assert_eq!((g.status(), g.problem()), (404, Some("not-found")));
    let g = se.post(
        "/api/v1/cpcs/TEST/power-on-reset",
        &json!({"reset_profile": "../x"}),
    );
    assert_eq!(g.status(), 422);
    let g = se.post("/api/v1/cpcs/TEST/power-on-reset", &json!({"iocds": "A1"}));
    assert_eq!((g.status(), g.problem()), (404, Some("not-found")));
    assert!(
        g.body["detail"].as_str().unwrap().contains("iocds/A1.iocp"),
        "{}",
        g.body
    );
    for slot in ["../A1", "", "A123456789"] {
        let g = se.post(
            "/api/v1/cpcs/TEST/power-on-reset",
            &json!({ "iocds": slot }),
        );
        assert_eq!(g.status(), 422, "{slot}");
    }
    assert_eq!(se.fakes.starts.load(Ordering::SeqCst), 0);
    let por = se.post("/api/v1/cpcs/TEST/power-on-reset", &Value::Null);
    assert_eq!(por.status(), 202);
    let job = se.ended(por.body["id"].as_str().unwrap());
    assert_eq!(job["state"], "succeeded", "{job}");
    assert_eq!(job["messages"][0]["id"], "FE0805I");
    let cpc = se.cpc();
    assert_eq!(cpc["state"], "not-operating");
    assert_eq!(cpc["cpc_protocol"], control::VERSION);
    assert_eq!(cpc["last_reset"]["reset_profile"], "default");
    assert_eq!(cpc["last_reset"]["iocds"], "A0");
    assert!(cpc.get("busy_job").is_none());
    let cpus = se.get("/api/v1/cpcs/TEST/images/TEST/cpus").body;
    assert_eq!(cpus[0]["state"], "stopped");
    assert_eq!(cpus[0]["stopped_by"], "program");
    assert_eq!(cpus[0]["psw"], "0000000000000000");
    assert_eq!(
        se.get("/api/v1/cpcs/TEST/images").body[0]["state"],
        "not-operating"
    );
    assert_eq!(
        se.get("/api/v1/cpcs").body,
        json!([{"name": "TEST", "state": "not-operating", "hardware_messages": 0}])
    );
    // A system up: power off asks for force (D183), as the reset does.
    let fake = se.fakes.last();
    fake.run();
    let end = Instant::now() + Duration::from_secs(10);
    while se.state() != "operating" {
        assert!(Instant::now() < end);
        thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(
        se.get("/api/v1/cpcs/TEST/images/TEST").body["state"],
        "operating"
    );
    let g = se.post("/api/v1/cpcs/TEST/power-off", &Value::Null);
    assert_eq!((g.status(), g.problem()), (409, Some("system-operating")));
    let g = se.post("/api/v1/cpcs/TEST/power-on-reset", &Value::Null);
    assert_eq!((g.status(), g.problem()), (409, Some("system-operating")));
    assert!(!fake.powered_off.load(Ordering::SeqCst));
    let off = se.post("/api/v1/cpcs/TEST/power-off", &json!({"force": true}));
    assert_eq!(off.status(), 202);
    let job = se.ended(off.body["id"].as_str().unwrap());
    assert_eq!(job["state"], "succeeded");
    assert_eq!(job["messages"][0]["id"], "FE0714I");
    assert!(fake.powered_off.load(Ordering::SeqCst));
    let cpc = se.cpc();
    assert_eq!(cpc["state"], "no-power");
    assert!(cpc.get("cpc_protocol").is_none() && cpc.get("last_reset").is_none());
    let g = se.post("/api/v1/cpcs/TEST/power-off", &Value::Null);
    assert_eq!((g.status(), g.problem()), (409, Some("wrong-state")));
}

/// A power-on reset that names an IOCDS slot gives it to the CPC process
/// instead of the reset profile's (D229 step 3c); one that names none
/// gives none, and the profile's is the one shown. A slot with its source
/// alone the SE builds first (D242 Q4); one with its IOCDS alone is used.
#[test]
fn a_power_on_reset_with_another_iocds_slot() {
    let se = se("slot");
    let iocds = se._dir.0.join("iocds");
    std::fs::write(iocds.join("A1.iocp"), common::SOURCE).unwrap();
    std::fs::copy(iocds.join("A0.iocds"), iocds.join("B2.iocds")).unwrap();
    assert_eq!(
        se.post("/api/v1/cpcs/TEST/power-on", &Value::Null).status(),
        202
    );
    for (slot, built) in [("A1", true), ("B2", false)] {
        let por = se.post(
            "/api/v1/cpcs/TEST/power-on-reset",
            &json!({ "iocds": slot }),
        );
        assert_eq!(por.status(), 202, "{}", por.body);
        let job = se.ended(por.body["id"].as_str().unwrap());
        assert_eq!(job["state"], "succeeded", "{job}");
        let said: Vec<&str> = job["messages"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|m| m["id"].as_str())
            .collect();
        assert_eq!(said.contains(&"FE0814I"), built, "{job}");
        assert_eq!(se.cpc()["last_reset"]["iocds"], slot);
    }
    assert!(iocds.join("A1.iocds").is_file() && iocds.join("A1.report").is_file());
    let por = se.post("/api/v1/cpcs/TEST/power-on-reset", &Value::Null);
    assert_eq!(
        se.ended(por.body["id"].as_str().unwrap())["state"],
        "succeeded"
    );
    assert_eq!(se.cpc()["last_reset"]["iocds"], "A0");
    let named = |iocds: Option<&str>| ("default".to_string(), iocds.map(str::to_string));
    assert_eq!(
        *se.fakes.resets.lock().unwrap(),
        [named(Some("A1")), named(Some("B2")), named(None)]
    );
}

/// The dumps (D229 step 3c): each to the next free `dumps/dump-NNN`,
/// taken at the order, its job naming it; listed with those at a disabled
/// wait, and read back by their parts.
#[test]
fn the_dumps_the_se_keeps() {
    let se = se("dumps");
    let dumps = "/api/v1/cpcs/TEST/images/TEST/dumps";
    let g = se.post(dumps, &Value::Null);
    assert_eq!((g.status(), g.problem()), (409, Some("wrong-state")));
    assert_eq!(se.get(dumps).body, json!([]));
    assert_eq!(se.reset()["state"], "succeeded");
    // A number taken already (by a dump not written yet, or another SE's)
    // is passed over, and not listed.
    let dir = se._dir.0.clone();
    std::fs::create_dir_all(dir.join("dumps")).unwrap();
    std::fs::write(dir.join("dumps/dump-001"), b"").unwrap();
    for n in ["dump-002", "dump-003"] {
        let g = se.post(dumps, &Value::Null);
        assert_eq!(g.status(), 202, "{}", g.body);
        let job = se.ended(g.body["id"].as_str().unwrap());
        assert_eq!(job["state"], "succeeded", "{job}");
        assert_eq!(job["operation"], "dump");
        assert_eq!(job["result"], json!({ "dump": n }));
        assert_eq!(job["messages"][0]["id"], "FE0308I");
    }
    assert_eq!(
        se.fakes.last().given(),
        [
            OrderKind::Dump {
                file: "dumps/dump-002".into()
            },
            OrderKind::Dump {
                file: "dumps/dump-003".into()
            }
        ]
    );
    // The disabled waits' dumps, in the directory cpc.toml names.
    let mut toml = std::fs::read_to_string(dir.join("cpc.toml")).unwrap();
    toml.push_str("[diagnostics]\ndump_on_disabled_wait = \"waits\"\n");
    std::fs::write(dir.join("cpc.toml"), toml).unwrap();
    std::fs::create_dir_all(dir.join("waits")).unwrap();
    std::fs::write(dir.join("waits/wait-001"), [1u8; 16]).unwrap();
    std::fs::write(dir.join("waits/wait-001.txt"), "STORAGE 00000010\n").unwrap();
    let listed = se.get(dumps).body;
    let ids: Vec<_> = listed
        .as_array()
        .unwrap()
        .iter()
        .map(|d| (d["id"].clone(), d["reason"].clone(), d["size"].clone()))
        .collect();
    assert_eq!(
        ids,
        [
            (json!("dump-002"), json!("operator"), json!(0x1000)),
            (json!("dump-003"), json!("operator"), json!(0x1000)),
            (json!("wait-001"), json!("disabled-wait"), json!(16)),
        ]
    );
    assert!(listed[0]["time"].as_str().unwrap().ends_with('Z'));
    // The parts, by their types; a trace only with compares set.
    let part = |id: &str, part: &str| se.get(&format!("{dumps}/{id}/{part}"));
    let g = part("dump-002", "storage");
    assert_eq!(g.status(), 200);
    assert_eq!(g.header("Content-Type"), Some("application/octet-stream"));
    assert_eq!(g.raw.len(), 0x1000);
    assert_eq!(part("dump-002", "keys").raw, [0xE6, 0x10]);
    let g = part("dump-002", "cpus");
    assert_eq!(g.header("Content-Type"), Some("text/plain"));
    assert_eq!(g.raw, b"STORAGE 00001000\n");
    let g = part("dump-002", "trace");
    assert_eq!((g.status(), g.problem()), (404, Some("not-found")));
    assert_eq!(part("wait-001", "storage").raw, [1u8; 16]);
    for (id, p) in [
        ("dump-001", "storage"),
        ("dump-009", "cpus"),
        ("core", "storage"),
    ] {
        let g = part(id, p);
        assert_eq!((g.status(), g.problem()), (404, Some("not-found")), "{id}");
    }
    assert_ne!(part("dump-002", "nope").status(), 200);
}

/// The dumps' directory that cpc.toml's `[diagnostics] dumps` names
/// (D247 Q6), here outside the CPC directory as under the storage root
/// `dumps`: made at the first dump, whose order names it by its absolute
/// path, and listed and read back from there, with the dumps at a
/// disabled wait that `dumps/` puts there too.
#[test]
fn the_dumps_go_where_cpc_toml_names() {
    let se = se("dumps-root");
    let dir = se._dir.0.clone();
    let root = std::env::temp_dir().join(format!("ferrite-se-dumps-root-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    // As TOML takes it on every host.
    let written = root.join("TEST").to_str().unwrap().replace('\\', "/");
    let elsewhere = std::path::PathBuf::from(&written);
    let mut toml = std::fs::read_to_string(dir.join("cpc.toml")).unwrap();
    toml.push_str(&format!(
        "[diagnostics]\ndumps = \"{written}\"\ndump_on_disabled_wait = \"dumps/waits\"\n"
    ));
    std::fs::write(dir.join("cpc.toml"), toml).unwrap();
    assert_eq!(se.reset()["state"], "succeeded");
    let dumps = "/api/v1/cpcs/TEST/images/TEST/dumps";
    assert_eq!(se.get(dumps).body, json!([]));
    let g = se.post(dumps, &Value::Null);
    assert_eq!(g.status(), 202, "{}", g.body);
    let job = se.ended(g.body["id"].as_str().unwrap());
    assert_eq!(job["state"], "succeeded", "{job}");
    assert_eq!(job["result"], json!({ "dump": "dump-001" }));
    assert_eq!(
        se.fakes.last().given(),
        [OrderKind::Dump {
            file: elsewhere.join("dump-001").to_string_lossy().into_owned()
        }]
    );
    assert!(elsewhere.join("dump-001.txt").is_file());
    assert!(!dir.join("dumps").exists());
    std::fs::create_dir_all(elsewhere.join("waits")).unwrap();
    std::fs::write(elsewhere.join("waits/wait-001"), [1u8; 16]).unwrap();
    std::fs::write(elsewhere.join("waits/wait-001.txt"), "STORAGE 00000010\n").unwrap();
    let ids: Vec<_> = se
        .get(dumps)
        .body
        .as_array()
        .unwrap()
        .iter()
        .map(|d| (d["id"].clone(), d["reason"].clone()))
        .collect();
    assert_eq!(
        ids,
        [
            (json!("dump-001"), json!("operator")),
            (json!("wait-001"), json!("disabled-wait")),
        ]
    );
    let part = |id: &str, part: &str| se.get(&format!("{dumps}/{id}/{part}"));
    assert_eq!(part("dump-001", "storage").raw.len(), 0x1000);
    assert_eq!(part("wait-001", "storage").raw, [1u8; 16]);
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn a_power_on_reset_ends_the_cpc_that_runs_first() {
    let se = se("again");
    assert_eq!(se.reset()["state"], "succeeded");
    let first = se.fakes.last();
    let por = se.post("/api/v1/cpcs/TEST/power-on-reset", &Value::Null);
    let job = se.ended(por.body["id"].as_str().unwrap());
    assert_eq!(job["state"], "succeeded", "{job}");
    assert!(first.powered_off.load(Ordering::SeqCst));
    assert_eq!(se.fakes.starts.load(Ordering::SeqCst), 2);
    assert_eq!(se.state(), "not-operating");
}

#[test]
fn a_disruptive_job_makes_the_cpc_busy_and_power_off_ends_it() {
    let se = se("busy");
    assert_eq!(
        se.post("/api/v1/cpcs/TEST/power-on", &Value::Null).status(),
        202
    );
    se.fakes.hold.store(true, Ordering::SeqCst);
    let por = se.post("/api/v1/cpcs/TEST/power-on-reset", &Value::Null);
    assert_eq!(por.status(), 202);
    let id = por.body["id"].as_str().unwrap().to_string();
    assert_eq!(se.cpc()["busy_job"], id.as_str());
    let g = se.post("/api/v1/cpcs/TEST/power-on-reset", &Value::Null);
    assert_eq!((g.status(), g.problem()), (409, Some("object-busy")));
    assert_eq!(g.body["job"], id.as_str());
    // The detail says the way out: a power-on reset cannot be cancelled.
    assert_eq!(
        g.body["detail"],
        format!(
            "the disruptive job {id} (powerOnReset) runs on the CPC: wait for its end, or \
             power off, which ends it"
        )
    );
    // A power-on reset cannot be cancelled; power off ends it (D240 Q3).
    let g = se.request("DELETE", &format!("/api/v1/jobs/{id}"), &[], b"");
    assert_eq!((g.status(), g.problem()), (409, Some("wrong-state")));
    let g = se.request("DELETE", "/api/v1/jobs/99", &[], b"");
    assert_eq!(g.status(), 404);
    let off = se.post("/api/v1/cpcs/TEST/power-off", &Value::Null);
    assert_eq!(off.status(), 202);
    assert_eq!(se.ended(&id)["state"], "cancelled");
    assert_eq!(
        se.ended(off.body["id"].as_str().unwrap())["state"],
        "succeeded"
    );
    let cpc = se.cpc();
    assert_eq!(cpc["state"], "no-power");
    assert!(cpc.get("busy_job").is_none());
}

/// Deactivate (D229 step 3c): as power-off, its job named by its operation;
/// it ends a disruptive job as power-off does.
#[test]
fn deactivate_is_a_power_off() {
    let se = se("deactivate");
    let g = se.post("/api/v1/cpcs/TEST/deactivate", &json!({"forse": true}));
    assert_eq!((g.status(), g.problem()), (422, Some("invalid")));
    assert_eq!(
        se.post("/api/v1/cpcs/TEST/power-on", &Value::Null).status(),
        202
    );
    se.fakes.hold.store(true, Ordering::SeqCst);
    let por = se.post("/api/v1/cpcs/TEST/power-on-reset", &Value::Null);
    let id = por.body["id"].as_str().unwrap().to_string();
    assert_eq!(se.cpc()["busy_job"], id.as_str());
    let off = se.post("/api/v1/cpcs/TEST/deactivate", &json!({"force": false}));
    assert_eq!(off.status(), 202, "{}", off.body);
    assert_eq!(se.ended(&id)["state"], "cancelled");
    let job = se.ended(off.body["id"].as_str().unwrap());
    assert_eq!(
        (&job["operation"], &job["state"]),
        (&json!("deactivate"), &json!("succeeded"))
    );
    let cpc = se.cpc();
    assert_eq!(cpc["state"], "no-power");
    assert!(cpc.get("busy_job").is_none());
}

#[test]
fn a_cpc_whose_connection_is_lost_is_status_check() {
    let se = se("lost");
    se.reset();
    se.fakes.last().lose();
    let end = Instant::now() + Duration::from_secs(10);
    loop {
        let g = se.get("/api/v1/cpcs/TEST");
        // A read of the state never gets 502: it shows the SE's own.
        assert_eq!(g.status(), 200);
        if g.body["state"] == "status-check" {
            assert_eq!(g.body["images"][0]["cpus"][0]["state"], "stopped");
            break;
        }
        assert!(Instant::now() < end, "{}", g.body);
        thread::sleep(Duration::from_millis(5));
    }
    // Power off from status-check: the SE lets the CPC go.
    let off = se.post("/api/v1/cpcs/TEST/power-off", &Value::Null);
    assert_eq!(
        se.ended(off.body["id"].as_str().unwrap())["state"],
        "succeeded"
    );
    assert_eq!(se.state(), "no-power");
}

#[test]
fn a_power_off_that_tells_its_progress_is_waited_for() {
    let se = se_limited("slow", &[], None, None);
    se.fakes.processes.store(true, Ordering::SeqCst);
    *se.fakes.slow.lock().unwrap() = (Duration::from_millis(300), Duration::from_millis(20));
    assert_eq!(se.reset()["state"], "succeeded");
    let mut s = se.stream();
    s.send(&json!({"type": "subscribe", "topics": ["messages"]}));
    assert!(matches!(s.frame(), ServerFrame::Subscribed(_)));
    let began = Instant::now();
    let off = se.post("/api/v1/cpcs/TEST/power-off", &Value::Null);
    assert_eq!(off.status(), 202);
    // Its progress reaches the operator while the SE waits.
    let progress = loop {
        if let Some(m) = s.event().message {
            break m;
        }
    };
    assert_eq!(progress.id, "FE0717I");
    assert!(
        progress.text.ends_with("not closed yet: 140 v140.cckd"),
        "{}",
        progress.text
    );
    let job = se.ended(off.body["id"].as_str().unwrap());
    assert!(began.elapsed() >= Duration::from_millis(300));
    assert_eq!(job["state"], "succeeded", "{job}");
    assert_eq!(job["messages"][0]["id"], "FE0714I", "{job}");
    assert_eq!(job["messages"].as_array().unwrap().len(), 1, "{job}");
    assert!(se.fakes.last().powered_off.load(Ordering::SeqCst));
    assert_eq!(se.fakes.kills.load(Ordering::SeqCst), 0);
    assert_eq!(se.state(), "no-power");
}

#[test]
fn a_power_off_past_its_limit_is_killed_naming_its_progress() {
    let se = se_limited("limit", &[], None, Some(Duration::from_secs(1)));
    se.fakes.processes.store(true, Ordering::SeqCst);
    *se.fakes.slow.lock().unwrap() = (Duration::from_secs(30), Duration::from_millis(20));
    assert_eq!(se.reset()["state"], "succeeded");
    let began = Instant::now();
    let off = se.post("/api/v1/cpcs/TEST/power-off", &Value::Null);
    let job = se.ended(off.body["id"].as_str().unwrap());
    let took = began.elapsed();
    assert!(
        took >= Duration::from_secs(1) && took < Duration::from_secs(10),
        "{took:?}"
    );
    assert_eq!(job["state"], "succeeded", "{job}");
    let killed = &job["messages"][0];
    assert_eq!(killed["id"], "FE0807W", "{job}");
    let text = killed["text"].as_str().unwrap();
    assert!(
        text.starts_with(
            "the CPC process was killed: its power-off took longer than [se] \
             power_off_limit, 1 s; its media may not have taken their last changes; the \
             last progress it told (FE0717I): the power-off goes on"
        ),
        "{text}"
    );
    assert!(text.ends_with("not closed yet: 140 v140.cckd"), "{text}");
    assert_eq!(se.fakes.kills.load(Ordering::SeqCst), 1);
    assert!(!se.fakes.last().powered_off.load(Ordering::SeqCst));
    assert_eq!(se.state(), "no-power");
}

/// The image's path below the CPC's.
const IMAGE: &str = "/api/v1/cpcs/TEST/images/TEST";

#[test]
fn the_cpu_orders() {
    let se = se("orders");
    // No CPC process serves before the power-on reset: the order is not
    // sent, its outcome known.
    let g = se.post(&format!("{IMAGE}/start"), &Value::Null);
    assert_eq!((g.status(), g.problem()), (409, Some("wrong-state")));
    assert_eq!(se.reset()["state"], "succeeded");
    let fake = se.fakes.last();
    let g = se.post(&format!("{IMAGE}/start"), &Value::Null);
    assert_eq!(g.status(), 200, "{}", g.body);
    assert_eq!(g.body["state"], "operating", "{}", g.body);
    assert_eq!(g.body["cpus"][0]["state"], "operating");
    assert_eq!(g.body["cpus"][0]["instructions"], 1234);
    assert_eq!(g.body["cpus"][0]["pending"], false);
    // Store status needs the stopped state.
    let g = se.post(&format!("{IMAGE}/store-status"), &Value::Null);
    assert_eq!((g.status(), g.problem()), (409, Some("not-stopped")));
    let g = se.post(&format!("{IMAGE}/stop"), &json!({"cpu": 0}));
    assert_eq!(g.status(), 200);
    assert_eq!(g.body["cpus"][0]["state"], "stopped");
    assert_eq!(g.body["cpus"][0]["stopped_by"], "operator");
    let mut s = se.stream();
    s.send(&json!({"type": "subscribe", "topics": ["messages"]}));
    assert!(matches!(s.frame(), ServerFrame::Subscribed(_)));
    let g = se.post(&format!("{IMAGE}/store-status"), &Value::Null);
    assert_eq!(g.status(), 200, "{}", g.body);
    // The CPC's message reaches the operator.
    let said = loop {
        if let Some(m) = s.event().message {
            break m;
        }
    };
    assert_eq!(said.id, "FE0218I");
    // A CPU the image does not have, and a body of another type.
    let g = se.post(&format!("{IMAGE}/interrupt"), &json!({"cpu": 1}));
    assert_eq!(
        (g.status(), g.body["errors"][0]["pointer"].as_str()),
        (422, Some("/cpu"))
    );
    let g = se.post(&format!("{IMAGE}/interrupt"), &json!({"cpu": 0}));
    assert_eq!(g.status(), 200);
    // A reset needs its type.
    let g = se.post(&format!("{IMAGE}/reset"), &Value::Null);
    assert_eq!(g.status(), 422);
    let g = se.post(&format!("{IMAGE}/reset"), &json!({"type": "warm"}));
    assert_eq!(
        (g.status(), g.body["errors"][0]["pointer"].as_str()),
        (422, Some("/type"))
    );
    let g = se.post(&format!("{IMAGE}/reset"), &json!({"type": "clear"}));
    assert_eq!(g.status(), 200, "{}", g.body);
    let g = se.post(&format!("{IMAGE}/checkstop"), &Value::Null);
    assert_eq!(g.status(), 200);
    assert_eq!(g.body["state"], "check-stopped");
    assert_eq!(
        fake.given(),
        vec![
            OrderKind::Start { cpu: None },
            OrderKind::Stop { cpu: Some(0) },
            OrderKind::StoreStatus { cpu: 0 },
            OrderKind::Interrupt { cpu: 0 },
            OrderKind::Reset { clear: true },
            OrderKind::CheckStop { cpu: 0 },
        ]
    );
}

#[test]
fn a_cpu_that_acts_later_is_pending_until_the_cpc_says_so() {
    let se = se("later");
    se.reset();
    se.fakes.last().later.store(true, Ordering::SeqCst);
    let g = se.post(&format!("{IMAGE}/restart"), &Value::Null);
    assert_eq!(g.status(), 200, "{}", g.body);
    assert_eq!(g.body["cpus"][0]["pending"], true, "{}", g.body);
    let end = Instant::now() + Duration::from_secs(10);
    loop {
        let image = se.get(IMAGE).body;
        if image["cpus"][0]["pending"] == false {
            break;
        }
        assert!(Instant::now() < end, "{image}");
        thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn an_order_whose_connection_ends_is_502_and_one_after_it_409() {
    let se = se("unknown");
    se.reset();
    se.fakes.last().drop_next.store(true, Ordering::SeqCst);
    let g = se.post(&format!("{IMAGE}/interrupt"), &Value::Null);
    assert_eq!((g.status(), g.problem()), (502, Some("outcome-unknown")));
    assert_eq!(g.body["message_id"], "FE0711E");
    let end = Instant::now() + Duration::from_secs(10);
    while se.state() != "status-check" {
        assert!(Instant::now() < end);
        thread::sleep(Duration::from_millis(5));
    }
    // An order after the end is not sent: its outcome is known.
    let g = se.post(&format!("{IMAGE}/interrupt"), &Value::Null);
    assert_eq!((g.status(), g.problem()), (409, Some("wrong-state")));
    assert_eq!(se.fakes.last().given().len(), 1);
}

/// The values of a set, as JSON.
fn set(name: &str, values: &[&str]) -> Value {
    json!({"set": name, "values": values})
}

#[test]
fn the_alter_of_registers() {
    let se = se("alter-registers");
    assert_eq!(se.reset()["state"], "succeeded");
    let fake = se.fakes.last();
    let gpr = format!("{IMAGE}/cpus/0/registers/gpr");
    let mut s = se.stream();
    s.send(&json!({"type": "subscribe", "topics": ["messages"]}));
    assert!(matches!(s.frame(), ServerFrame::Subscribed(_)));

    // The whole set, as displayed; the set as displayed after it, and
    // FE0322I.
    let values: Vec<String> = (0..16).map(|i| format!("{:08X}", 0xA0 + i)).collect();
    let values: Vec<&str> = values.iter().map(String::as_str).collect();
    let g = se.put(&gpr, &set("gpr", &values));
    assert_eq!(g.status(), 200, "{}", g.body);
    assert_eq!(g.body["set"], "gpr");
    assert_eq!(g.body["values"][3], "000000A3");
    assert!(fake.given().contains(&OrderKind::AlterRegisters {
        cpu: 0,
        set: control::RegisterSet::Gpr,
        first: 0,
        values: (0..16).map(|i| 0xA0 + i).collect(),
    }));
    let said = loop {
        if let Some(m) = s.event().message {
            break m;
        }
    };
    assert_eq!(said.id, "FE0322I");
    assert!(
        said.text
            .starts_with("CPU 0 altered: GPR 0 000000A0 1 000000A1 2 000000A2"),
        "{}",
        said.text
    );
    assert!(said.text.ends_with("F 000000AF"), "{}", said.text);
    let g = se.get(&gpr);
    assert_eq!(g.body["values"][15], "000000AF");

    // The prefix masked, the PSW as given, the floating-point registers
    // the CPU has: S/370's four.
    let g = se.put(
        &format!("{IMAGE}/cpus/0/registers/prefix"),
        &set("prefix", &["80000FFF"]),
    );
    assert_eq!((g.status(), &g.body["values"]), (200, &json!(["00000000"])));
    let g = se.put(
        &format!("{IMAGE}/cpus/0/registers/psw"),
        &set("psw", &["070C000000001000"]),
    );
    assert_eq!(g.body["values"], json!(["070C000000001000"]), "{}", g.body);
    let fprs = ["4120000000000000", "0", "0", "0"];
    let g = se.put(&format!("{IMAGE}/cpus/0/registers/fpr"), &set("fpr", &fprs));
    assert_eq!(g.status(), 200, "{}", g.body);
    assert_eq!(g.body["values"][0], "4120000000000000");

    // Refused, nothing altered: the set not the path's, a count not the
    // set's, a value too wide, a prefix area beyond storage.
    let refused = |path: &str, body: Value| {
        let g = se.put(&format!("{IMAGE}/cpus/0/registers/{path}"), &body);
        assert_eq!(g.status(), 422, "{}", g.body);
        g.body["errors"][0]["pointer"]
            .as_str()
            .unwrap_or_default()
            .to_string()
    };
    assert_eq!(refused("gpr", set("cr", &values)), "/set");
    assert_eq!(refused("gpr", set("gpr", &values[..15])), "/values");
    assert_eq!(refused("fpr", set("fpr", &[fprs[0]; 16])), "/values");
    let mut wide = values.clone();
    wide[3] = "100000000";
    assert_eq!(refused("gpr", set("gpr", &wide)), "/values/3");
    assert_eq!(refused("cr", set("cr", &["X"; 16])), "/values/0");
    assert_eq!(refused("prefix", set("prefix", &["00001000"])), "/values/0");
    let g = se.get(&gpr);
    assert_eq!(g.body["values"][3], "000000A3");
    // No CPU 1; a CPU not stopped.
    let g = se.put(
        &format!("{IMAGE}/cpus/1/registers/gpr"),
        &set("gpr", &values),
    );
    assert_eq!((g.status(), g.problem()), (404, Some("not-found")));
    fake.run();
    let end = Instant::now() + Duration::from_secs(10);
    loop {
        let g = se.put(&gpr, &set("gpr", &values));
        if g.status() == 409 {
            assert_eq!(g.problem(), Some("not-stopped"), "{}", g.body);
            break;
        }
        assert!(Instant::now() < end, "{}", g.body);
        thread::sleep(Duration::from_millis(5));
    }
}

/// A CPC process of version 3, which had no alter of registers (D244),
/// is one the SE no longer speaks (version 5): 409 `wrong-state`, no
/// order given.
#[test]
fn no_alter_of_registers_with_version_3() {
    let se = se("alter-registers-v3");
    se.fakes.protocol.store(3, Ordering::SeqCst);
    se.reset();
    assert_eq!(se.state(), "incompatible");
    let values = ["00000000"; 16];
    let g = se.put(
        &format!("{IMAGE}/cpus/0/registers/gpr"),
        &set("gpr", &values),
    );
    assert_eq!((g.status(), g.problem()), (409, Some("wrong-state")));
    let fake = se.fakes.last();
    assert!(
        !fake
            .given()
            .iter()
            .any(|o| matches!(o, OrderKind::AlterRegisters { .. }))
    );
}

#[test]
fn the_displays_and_the_alter_of_storage() {
    let se = se("display");
    // No CPC process serves before the power-on reset.
    let g = se.get(&format!("{IMAGE}/cpus/0"));
    assert_eq!((g.status(), g.problem()), (409, Some("wrong-state")));
    assert_eq!(se.reset()["state"], "succeeded");
    let fake = se.fakes.last();

    // A CPU: its state as listCpus has it, its registers as displayed.
    let g = se.get(&format!("{IMAGE}/cpus/0"));
    assert_eq!(g.status(), 200, "{}", g.body);
    assert_eq!(g.body["address"], 0);
    assert_eq!(g.body["state"], "stopped");
    assert_eq!(g.body["instructions"], 1234);
    assert_eq!(g.body["psw"], "0002000000001234");
    assert_eq!(g.body["gpr"].as_array().unwrap().len(), 16);
    assert_eq!(g.body["gpr"][15], "0000000F");
    assert_eq!(g.body["cr"][1], "00000101");
    assert_eq!(
        g.body["fpr"],
        json!([
            "4110000000000000",
            "0000000000000002",
            "0000000000000004",
            "0000000000000006"
        ])
    );
    assert_eq!(g.body["prefix"], "00002000");
    assert_eq!(g.body["timer"], "FFFFFFFF00000000");
    assert_eq!(g.body["ckc"], "8000000000000000");
    let g = se.get(&format!("{IMAGE}/cpus/1"));
    assert_eq!((g.status(), g.problem()), (404, Some("not-found")));
    let g = se.get(&format!("{IMAGE}/cpus/0/registers/gpr"));
    assert_eq!(g.status(), 200, "{}", g.body);
    assert_eq!(g.body["set"], "gpr");
    assert_eq!(g.body["values"][2], "00000002");
    let g = se.get(&format!("{IMAGE}/cpus/0/registers/psw"));
    assert_eq!(g.body["values"], json!(["0002000000001234"]));
    let g = se.get(&format!("{IMAGE}/cpus/0/registers/ckc"));
    assert_eq!(g.body["values"], json!(["8000000000000000"]));
    let g = se.get(&format!("{IMAGE}/cpus/0/registers/ar"));
    assert_eq!(
        (g.status(), g.body["errors"][0]["parameter"].as_str()),
        (422, Some("set"))
    );

    // An alter, with every CPU stopped; the console's message.
    let mut s = se.stream();
    s.send(&json!({"type": "subscribe", "topics": ["messages"]}));
    assert!(matches!(s.frame(), ServerFrame::Subscribed(_)));
    let block = json!({"space": "absolute", "address": "100", "data": "C1C2C3"});
    let g = se.put(&format!("{IMAGE}/storage"), &block);
    assert_eq!(g.status(), 204, "{}", g.body);
    assert_eq!(&fake.storage.lock().unwrap()[0x100..0x103], b"\xC1\xC2\xC3");
    let said = loop {
        if let Some(m) = s.event().message {
            break m;
        }
    };
    assert_eq!(
        (said.id.as_str(), said.text.as_str()),
        ("FE0315I", "000100  3 bytes altered")
    );

    // Storage from the address asked, as JSON and as bytes.
    let g = se.get(&format!(
        "{IMAGE}/storage?space=absolute&address=101&length=2"
    ));
    assert_eq!(g.status(), 200, "{}", g.body);
    assert_eq!(
        g.body,
        json!({"space": "absolute", "address": "101", "data": "C2C3"})
    );
    assert_eq!(g.header("vary"), Some("Accept"));
    let g = se.request(
        "GET",
        &format!("{IMAGE}/storage?space=real&address=FF&length=4"),
        &[("Accept", "application/json;q=0.5, application/octet-stream")],
        b"",
    );
    assert_eq!(g.status(), 200);
    assert_eq!(g.header("content-type"), Some("application/octet-stream"));
    assert_eq!(g.raw, b"\0\xC1\xC2\xC3");
    // JSON where the client takes both alike.
    let g = se.request(
        "GET",
        &format!("{IMAGE}/storage?space=real&address=100&length=1"),
        &[("Accept", "*/*")],
        b"",
    );
    assert_eq!(
        g.body,
        json!({"space": "real", "address": "100", "cpu": 0, "data": "C1"})
    );
    // The bytes end with storage; none at all is 422.
    let g = se.get(&format!(
        "{IMAGE}/storage?space=absolute&address=FF8&length=20"
    ));
    assert_eq!(g.body["data"].as_str().unwrap().len(), 16, "{}", g.body);
    for (query, parameter, detail) in [
        (
            "space=absolute&address=1000",
            "address",
            "1000 is beyond storage",
        ),
        (
            "space=virtual&address=0",
            "address",
            "0 has no real address: segment-translation exception",
        ),
        (
            "space=absolute&address=0&length=65537",
            "length",
            "65537 is outside 1 to 65536",
        ),
        (
            "space=absolute&address=FFFFFFFF&length=2",
            "length",
            "the bytes go past the end of the address space",
        ),
        (
            "space=absolute&address=100000000",
            "address",
            "above X'FFFFFFFF'",
        ),
        (
            "space=real&address=0&cpu=1",
            "cpu",
            "the image has no CPU 1 (0 to 0)",
        ),
        ("address=0", "space", "required"),
    ] {
        let g = se.get(&format!("{IMAGE}/storage?{query}"));
        assert_eq!(g.status(), 422, "{query}: {}", g.body);
        assert_eq!(
            g.body["errors"][0]["parameter"], parameter,
            "{query}: {}",
            g.body
        );
        assert_eq!(g.body["errors"][0]["detail"], detail, "{query}: {}", g.body);
    }

    // The keys of the 2K blocks.
    let g = se.get(&format!("{IMAGE}/keys?address=0&length=4096"));
    assert_eq!(
        g.body,
        json!({"address": "0", "block_size": 2048, "keys": ["E6", "10"]})
    );
    let g = se.get(&format!("{IMAGE}/keys?address=900"));
    assert_eq!(
        g.body,
        json!({"address": "800", "block_size": 2048, "keys": ["10"]})
    );
    let g = se.get(&format!("{IMAGE}/keys?address=1000"));
    assert_eq!(
        (g.status(), g.body["errors"][0]["parameter"].as_str()),
        (422, Some("address"))
    );

    // An alter refused before the CPC is asked, and one the CPC cannot map.
    for (body, pointer) in [
        (
            json!({"space": "absolute", "address": "0", "data": "ABC"}),
            "/data",
        ),
        (
            json!({"space": "absolute", "address": "0", "data": "00".repeat(4097)}),
            "/data",
        ),
        (
            json!({"space": "absolute", "address": "0", "data": "00", "cpu": 1}),
            "/cpu",
        ),
        (
            json!({"space": "absolute", "address": "FFF", "data": "0102"}),
            "/address",
        ),
    ] {
        let g = se.put(&format!("{IMAGE}/storage"), &body);
        assert_eq!(
            (g.status(), g.body["errors"][0]["pointer"].as_str()),
            (422, Some(pointer)),
            "{body}: {}",
            g.body
        );
    }
    let g = se.request("PUT", &format!("{IMAGE}/storage"), &[], b"");
    assert_eq!(g.status(), 422);
    // Not while a CPU operates.
    assert_eq!(
        se.post(&format!("{IMAGE}/start"), &Value::Null).status(),
        200
    );
    let g = se.put(&format!("{IMAGE}/storage"), &block);
    assert_eq!((g.status(), g.problem()), (409, Some("not-stopped")));
    // A display does not need the stopped state.
    let g = se.get(&format!("{IMAGE}/cpus/0"));
    assert_eq!(g.body["state"], "operating");
    let alters = fake
        .given()
        .into_iter()
        .filter(|o| matches!(o, OrderKind::Alter { .. }))
        .count();
    assert_eq!(alters, 2);
}

/// `alterKeys` (D268): the keys as `displayKeys` gives them, FE0323I for
/// each, and what is refused with nothing altered.
#[test]
fn the_alter_of_the_storage_keys() {
    let se = se("alter-keys");
    assert_eq!(se.reset()["state"], "succeeded");
    let fake = se.fakes.last();
    let path = format!("{IMAGE}/keys");
    let keys = |address: &str, keys: &[&str]| json!({"address": address, "block_size": 2048, "keys": keys});
    let mut s = se.stream();
    s.send(&json!({"type": "subscribe", "topics": ["messages"]}));
    assert!(matches!(s.frame(), ServerFrame::Subscribed(_)));

    // The block that holds the address; the reply names its address.
    let g = se.put(&path, &keys("900", &["36"]));
    assert_eq!((g.status(), &g.body), (200, &keys("800", &["36"])));
    // What displayKeys gives goes back as it is.
    let shown = se.get(&format!("{path}?address=0&length=4096")).body;
    assert_eq!(shown, keys("0", &["E6", "36"]));
    let g = se.put(&path, &keys("0", &["34", "32"]));
    assert_eq!((g.status(), &g.body), (200, &keys("0", &["34", "32"])));
    assert!(fake.given().contains(&OrderKind::AlterKeys {
        address: 0,
        keys: vec![0x34, 0x32],
    }));
    let mut said = Vec::new();
    while said.len() < 3 {
        if let Some(m) = s.event().message {
            said.push((m.id, m.text));
        }
    }
    let line = |text: &str| ("FE0323I".to_string(), text.to_string());
    assert_eq!(
        said,
        [
            line("000800 key 3, fetch protection 0, reference 1, change 1"),
            line("000000 key 3, fetch protection 0, reference 1, change 0"),
            line("000800 key 3, fetch protection 0, reference 0, change 1"),
        ]
    );

    let mut other_size = keys("0", &["00"]);
    other_size["block_size"] = json!(4096);
    for (body, pointer) in [
        (other_size, "/block_size"),
        (keys("0", &[]), "/keys"),
        (keys("0", &["00"; 33]), "/keys"),
        (keys("0", &["00", "F1"]), "/keys/1"),
        (keys("0", &["F"]), "/keys/0"),
        (keys("0", &["F0F0"]), "/keys/0"),
        (keys("100000000", &["00"]), "/address"),
        // The CPC's refusals.
        (keys("800", &["00", "00"]), "/address"),
        (keys("0", &["10", "20"]), "/keys"),
    ] {
        let g = se.put(&path, &body);
        assert_eq!(
            (g.status(), g.body["errors"][0]["pointer"].as_str()),
            (422, Some(pointer)),
            "{body}: {}",
            g.body
        );
    }
    // A CPU started after the SE looked: the CPC refuses, of storage too.
    fake.started_since.store(true, Ordering::SeqCst);
    let bytes = json!({"address": "0", "space": "absolute", "data": "00"});
    for (path, body) in [
        (&path, &keys("0", &["00"])),
        (&format!("{IMAGE}/storage"), &bytes),
    ] {
        let g = se.put(path, body);
        assert_eq!((g.status(), g.problem()), (409, Some("not-stopped")));
    }
    fake.started_since.store(false, Ordering::SeqCst);
    let start = se.post(&format!("{IMAGE}/start"), &Value::Null);
    assert_eq!(start.status(), 200);
    let g = se.put(&path, &keys("0", &["00"]));
    assert_eq!((g.status(), g.problem()), (409, Some("not-stopped")));
    let shown = se.get(&format!("{path}?address=0&length=4096")).body;
    assert_eq!(shown, keys("0", &["34", "32"]));
}

/// A CPC process of the version before, of Ferrite 1.0.0 or 1.1.0, has no
/// alter of the keys: 409 `wrong-state`, no order given; the rest it has.
#[test]
fn no_alter_of_the_storage_keys_with_version_5() {
    let se = se("alter-keys-v5");
    se.fakes.protocol.store(5, Ordering::SeqCst);
    assert_eq!(se.reset()["state"], "succeeded");
    let g = se.put(
        &format!("{IMAGE}/keys"),
        &json!({"address": "0", "block_size": 2048, "keys": ["00"]}),
    );
    assert_eq!((g.status(), g.problem()), (409, Some("wrong-state")));
    let given = se.fakes.last().given();
    let altered = |o: &OrderKind| matches!(o, OrderKind::AlterKeys { .. });
    assert!(!given.iter().any(altered), "{given:?}");
    let g = se.get(&format!("{IMAGE}/keys?address=0"));
    assert_eq!(g.body["keys"], json!(["E6"]));
}

#[test]
fn the_rate_control_is_kept_across_a_power_on_reset() {
    let se = se("rate");
    se.reset();
    let g = se.request("PUT", &format!("{IMAGE}/rate"), &[], br#"{"rate": "step"}"#);
    assert_eq!(g.status(), 200, "{}", g.body);
    assert_eq!(g.body["cpus"][0]["rate"], "step");
    let por = se.post("/api/v1/cpcs/TEST/power-on-reset", &Value::Null);
    assert_eq!(
        se.ended(por.body["id"].as_str().unwrap())["state"],
        "succeeded"
    );
    // The new CPC process takes the position the SE keeps.
    let fake = se.fakes.last();
    assert_eq!(
        fake.given(),
        vec![OrderKind::Rate {
            cpu: None,
            rate: Rate::Step
        }]
    );
    assert_eq!(se.get(IMAGE).body["cpus"][0]["rate"], "step");
}

#[test]
fn the_compares_and_the_trace() {
    let se = se("compares");
    se.reset();
    let compares = format!("{IMAGE}/compares");
    let g = se.get(&compares);
    assert_eq!((g.status(), &g.body), (200, &json!([])));
    // Set, each in the first number free, with the defaults applied.
    let g = se.post(
        &compares,
        &json!({"kind": "instruction", "address": "1000"}),
    );
    assert_eq!(g.status(), 201, "{}", g.body);
    assert_eq!(
        g.body,
        json!({"number": 1, "kind": "instruction", "address": "1000", "space": "logical",
               "action": "stop", "hits": 0})
    );
    assert_eq!(
        g.header("location"),
        Some("/api/v1/cpcs/TEST/images/TEST/compares/1")
    );
    let g = se.post(
        &compares,
        &json!({"kind": "store", "address": "2000", "space": "real", "action": "trace",
                "cpu": 0}),
    );
    assert_eq!((g.status(), &g.body["number"]), (201, &json!(2)));
    let g = se.post(
        &compares,
        &json!({"kind": "io", "address": "3000", "action": "stop-all"}),
    );
    assert_eq!(g.status(), 201, "{}", g.body);
    assert_eq!(
        (&g.body["number"], &g.body["space"]),
        (&json!(3), &json!("absolute"))
    );
    let g = se.get(&compares);
    assert_eq!(g.body.as_array().map(Vec::len), Some(3));
    assert_eq!(g.body[1]["hits"], 4);
    assert_eq!(g.body[1]["cpu"], 0);

    // Refused before the CPC is asked, and by the CPC.
    for (body, pointer) in [
        (
            json!({"kind": "instruction", "address": "1001"}),
            "/address",
        ),
        (json!({"kind": "fetch", "address": "1000000"}), "/address"),
        (
            json!({"kind": "io", "address": "1000", "space": "real"}),
            "/space",
        ),
        (json!({"kind": "any", "address": "1000", "cpu": 1}), "/cpu"),
        (
            json!({"kind": "any", "address": "1000", "number": 4}),
            "/number",
        ),
        (
            json!({"kind": "any", "address": "1000000", "space": "real"}),
            "/address",
        ),
    ] {
        let g = se.post(&compares, &body);
        assert_eq!(
            (g.status(), g.body["errors"][0]["pointer"].as_str()),
            (422, Some(pointer)),
            "{body}: {}",
            g.body
        );
    }

    // Cleared, with the CPC's message; a number not set is not found.
    let mut s = se.stream();
    s.send(&json!({"type": "subscribe", "topics": ["messages"]}));
    assert!(matches!(s.frame(), ServerFrame::Subscribed(_)));
    let one = format!("{compares}/2");
    assert_eq!(se.request("DELETE", &one, &[], b"").status(), 204);
    let said = loop {
        if let Some(m) = s.event().message {
            break m;
        }
    };
    assert_eq!(
        (said.id.as_str(), said.text.as_str()),
        ("FE0317I", "compare 2 ended")
    );
    let g = se.request("DELETE", &one, &[], b"");
    assert_eq!((g.status(), g.problem()), (404, Some("not-found")));
    assert_eq!(g.body["detail"], "no compare 2 is set");
    let g = se.request("DELETE", &format!("{compares}/9"), &[], b"");
    assert_eq!(
        (g.status(), g.body["errors"][0]["parameter"].as_str()),
        (422, Some("number"))
    );

    // Eight at most.
    for _ in 0..6 {
        let g = se.post(&compares, &json!({"kind": "any", "address": "4000"}));
        assert_eq!(g.status(), 201, "{}", g.body);
    }
    let g = se.post(&compares, &json!({"kind": "any", "address": "4000"}));
    assert_eq!((g.status(), g.problem()), (409, Some("full")));

    // The trace, oldest first, each entry in its compare's space; a
    // channel's references by absolute address.
    let g = se.get(&format!("{IMAGE}/trace"));
    assert_eq!(g.status(), 200, "{}", g.body);
    assert_eq!(g.body.as_array().map(Vec::len), Some(2));
    assert_eq!(g.body[0]["cpu"], 0);
    assert_eq!(g.body[0]["kind"], "store");
    assert_eq!(g.body[0]["space"], "real");
    assert_eq!(g.body[0]["psw"], "070D000000001002");
    assert_eq!(g.body[0]["gpr"][15], "000000C1");
    assert_eq!(
        g.body[1],
        json!({"sequence": 2, "compare": 2, "device": "00C", "kind": "io-write",
               "space": "absolute", "address": "3000"})
    );
    let g = se.get(&format!("{IMAGE}/trace?last=1"));
    assert_eq!(g.body.as_array().map(Vec::len), Some(1));
    assert_eq!(g.body[0]["sequence"], 2);
    let g = se.get(&format!("{IMAGE}/trace?last=0"));
    assert_eq!(
        (g.status(), g.body["errors"][0]["parameter"].as_str()),
        (422, Some("last"))
    );

    // Every compare ends, and is no longer kept.
    assert_eq!(se.request("DELETE", &compares, &[], b"").status(), 204);
    assert_eq!(se.get(&compares).body, json!([]));
}

#[test]
fn a_compare_hit_comes_before_its_message_and_the_stop() {
    let se = se("compare-hit");
    se.reset();
    let fake = se.fakes.last();
    let mut s = se.stream();
    s.send(&json!({"type": "subscribe", "topics": ["compare", "messages", "status"]}));
    assert!(matches!(s.frame(), ServerFrame::Subscribed(_)));
    let mut quiet = se.stream();
    quiet.send(&json!({"type": "subscribe", "topics": ["messages"]}));
    assert!(matches!(quiet.frame(), ServerFrame::Subscribed(_)));

    // A CPU's reference, as the CPC process reports it: the hit, its
    // message, the CPU's stop (D242).
    fake.emit(Event::CompareHit(CompareHit {
        compare: 1,
        source: Source::Cpu(0),
        kind: ReferenceKind::Store,
        address: 0x800,
        space: Some(CompareSpace::Real),
        psw: Some([0x07, 0x0D, 0, 0, 0, 0, 0x10, 0x04]),
        at_stop: Some([0x07, 0x0D, 0, 0, 0, 0, 0x10, 0x08]),
        stopped: vec![0],
    }));
    fake.emit(Event::Message(control::Message::info(
        236,
        "CPU stopped by compare 1: store 000800 real",
    )));
    fake.report(Report::Ended(Ended::Stopped {
        by: StoppedBy::Compare,
        psw: None,
        step: None,
    }));
    let hit = s.event();
    assert_eq!(hit.kind, api::EventType::CompareHit);
    assert_eq!(
        serde_json::to_value(hit.compare_hit.unwrap()).unwrap(),
        json!({"compare": 1, "cpu": 0, "kind": "store", "space": "real", "address": "800",
               "psw": "070D000000001004", "psw_at_stop": "070D000000001008",
               "stopped": [0]})
    );
    let m = s.event().message.unwrap();
    assert_eq!(m.id, "FE0236I");
    let status = s.event().status.unwrap();
    assert_eq!(
        status.images.unwrap()[0].cpus[0].stopped_by,
        Some(api::StoppedBy::Compare)
    );

    // A channel's: by its device, in absolute storage, without PSWs.
    fake.emit(Event::CompareHit(CompareHit {
        compare: 3,
        source: Source::Device {
            set: 0,
            address: 0x00C,
        },
        kind: ReferenceKind::IoRead,
        address: 0x3000,
        space: Some(CompareSpace::Absolute),
        psw: None,
        at_stop: None,
        stopped: vec![0],
    }));
    let hit = s.event().compare_hit.unwrap();
    assert_eq!(
        serde_json::to_value(hit).unwrap(),
        json!({"compare": 3, "device": "00C", "kind": "io-read", "space": "absolute",
               "address": "3000", "stopped": [0]})
    );

    // A stream without the topic `compare` has the message alone.
    assert_eq!(quiet.event().message.unwrap().id, "FE0236I");
    fake.emit(Event::Message(control::Message::info(505, "after")));
    assert_eq!(quiet.event().message.unwrap().id, "FE0505I");
}

#[test]
fn the_compares_are_kept_across_a_power_on_reset_in_their_numbers() {
    let se = se("compares-kept");
    se.reset();
    let compares = format!("{IMAGE}/compares");
    for body in [
        json!({"kind": "instruction", "address": "1000"}),
        json!({"kind": "store", "address": "2000"}),
        json!({"kind": "io", "address": "3000", "action": "trace"}),
    ] {
        assert_eq!(se.post(&compares, &body).status(), 201);
    }
    assert_eq!(
        se.request("DELETE", &format!("{compares}/2"), &[], b"")
            .status(),
        204
    );
    let por = se.post("/api/v1/cpcs/TEST/power-on-reset", &Value::Null);
    assert_eq!(
        se.ended(por.body["id"].as_str().unwrap())["state"],
        "succeeded"
    );
    // The new CPC process takes them in their numbers: number 2 is held
    // until compare 3 is set.
    let fake = se.fakes.last();
    let given = fake.given();
    let set = |kind, address, space, action| {
        OrderKind::SetCompare(control::Compare {
            kind,
            address,
            space,
            action,
            cpu: None,
        })
    };
    assert_eq!(
        given,
        vec![
            set(
                Reference::Instruction,
                0x1000,
                CompareSpace::Logical,
                CompareAction::Stop
            ),
            set(
                Reference::Instruction,
                0,
                CompareSpace::Absolute,
                CompareAction::Trace
            ),
            set(
                Reference::Io,
                0x3000,
                CompareSpace::Absolute,
                CompareAction::Trace
            ),
            OrderKind::ClearCompare { number: Some(2) },
        ]
    );
    let g = se.get(&compares);
    let numbers: Vec<_> = g
        .body
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["number"].clone())
        .collect();
    assert_eq!(numbers, [json!(1), json!(3)]);
}

#[test]
fn a_disruptive_order_waits_for_no_disruptive_job() {
    let se = se("disruptive");
    assert_eq!(
        se.post("/api/v1/cpcs/TEST/power-on", &Value::Null).status(),
        202
    );
    se.fakes.hold.store(true, Ordering::SeqCst);
    let por = se.post("/api/v1/cpcs/TEST/power-on-reset", &Value::Null);
    let id = por.body["id"].as_str().unwrap().to_string();
    // Start without a CPU is disruptive (D240 Q1): the CPC is busy.
    let g = se.post(&format!("{IMAGE}/start"), &Value::Null);
    assert_eq!((g.status(), g.problem()), (409, Some("object-busy")));
    assert_eq!(g.body["job"], id.as_str());
    // For one CPU it is not; no CPC process serves yet.
    let g = se.post(&format!("{IMAGE}/start"), &json!({"cpu": 0}));
    assert_eq!((g.status(), g.problem()), (409, Some("wrong-state")));
    se.fakes.hold.store(false, Ordering::SeqCst);
    assert_eq!(se.ended(&id)["state"], "succeeded");
}

#[test]
fn the_se_takes_over_the_cpc_that_runs() {
    let (fake, _events) = Fake::new();
    // A read waits at its console, and a line is typed ahead of the next.
    *fake.consoles.lock().unwrap() = vec![ConsoleState {
        read_waiting: true,
        typed_ahead: 1,
        ..integrated()
    }];
    let se = se_with("takeover", &[], Some(Arc::clone(&fake)));
    assert!(se.said[0].starts_with("FE0801I "), "{:?}", se.said);
    assert!(se.said[1].starts_with("FE0840I "), "{:?}", se.said);
    assert!(se.said[2].starts_with("FE0804I "), "{:?}", se.said);
    let cpc = se.cpc();
    assert_eq!(cpc["state"], "not-operating");
    assert_eq!(cpc["images"][0]["cpus"][0]["state"], "stopped");
    assert_eq!(se.fakes.starts.load(Ordering::SeqCst), 0);
    // The SE knows the console's keyboard by the consoles the CPC process
    // said as it took it over: what changed before went to the SE before.
    assert!(fake.given().contains(&OrderKind::Consoles));
    let mut s = se.stream();
    s.send(&json!({"type": "subscribe", "topics": ["console"]}));
    assert!(matches!(s.frame(), ServerFrame::Subscribed(_)));
    fake.emit(Event::Console {
        device: 0x009,
        output: ConsoleOutput::Proceed(false),
    });
    let read = s.event().console_read.unwrap();
    assert_eq!((read.waiting, read.typed_ahead), (Some(false), Some(1)));
}

#[test]
fn the_integrated_console() {
    let se = se("console");
    let console = "/api/v1/cpcs/TEST/consoles/009";
    let input = format!("{console}/input");
    let output = format!("{console}/output");
    // No CPC process has named its console yet; none serves.
    let g = se.get(&output);
    assert_eq!((g.status(), g.problem()), (404, Some("not-found")));
    let g = se.post(&input, &json!({"text": "x"}));
    assert_eq!(g.status(), 409, "{}", g.body);
    se.reset();
    let fake = se.fakes.last();
    let mut s = se.stream();
    s.send(&json!({"type": "subscribe", "topics": ["console", "messages"]}));
    assert!(matches!(s.frame(), ServerFrame::Subscribed(_)));

    // A carrier return ends a line; a read that waits gives the line
    // begun.
    let printed = |text: &str| Event::Console {
        device: 0x009,
        output: ConsoleOutput::Printed {
            text: text.into(),
            typed: false,
        },
    };
    fake.emit(printed("IEA101A SPECIFY"));
    fake.emit(printed(" SYSTEM PARAMETERS\nR 00,"));
    fake.emit(Event::Console {
        device: 0x009,
        output: ConsoleOutput::Proceed(true),
    });
    let (text, source, first) = line(&mut s);
    assert_eq!(
        (text.as_str(), source),
        ("IEA101A SPECIFY SYSTEM PARAMETERS", api::LineSource::System)
    );
    assert_eq!(line(&mut s).0, "R 00,");
    let read = s.event().console_read.unwrap();
    // The CPC process the SE started has had nothing typed ahead.
    assert_eq!(
        (
            read.device.unwrap().0.as_str(),
            read.waiting,
            read.typed_ahead
        ),
        ("009", Some(true), Some(0))
    );
    // The count typed ahead, when it changes (draft.9), with the PROCEED
    // light as it is.
    fake.emit(Event::Console {
        device: 0x009,
        output: ConsoleOutput::Proceed(false),
    });
    let read = s.event().console_read.unwrap();
    assert_eq!((read.waiting, read.typed_ahead), (Some(false), Some(0)));
    fake.emit(Event::Console {
        device: 0x009,
        output: ConsoleOutput::TypedAhead(2),
    });
    let read = s.event().console_read.unwrap();
    assert_eq!(
        (
            read.device.unwrap().0.as_str(),
            read.waiting,
            read.typed_ahead
        ),
        ("009", Some(false), Some(2))
    );

    // A line typed, by the operation and by the stream's frame: the
    // console prints it, the operator's.
    let g = se.post(&input, &json!({"text": "CLPA"}));
    assert_eq!((g.status(), &g.raw[..]), (202, &b""[..]), "{}", g.body);
    let (text, source, _) = line(&mut s);
    assert_eq!((text.as_str(), source), ("CLPA", api::LineSource::Operator));
    s.send(&json!({"type": "console-input", "device": "009", "text": "IPL"}));
    assert_eq!(line(&mut s).0, "IPL");
    for (device, status) in [("01F", 404), ("XYZ", 422)] {
        s.send(&json!({"type": "console-input", "device": device, "text": "x"}));
        let ServerFrame::Error(e) = s.frame() else {
            panic!("{device}")
        };
        assert_eq!(
            (e.frame.as_deref(), e.problem.status),
            (Some("console-input"), Some(status)),
            "{device}"
        );
    }
    let g = se.post(
        "/api/v1/cpcs/TEST/consoles/01F/input",
        &json!({"text": "x"}),
    );
    assert_eq!((g.status(), g.problem()), (404, Some("not-found")));
    assert_eq!(g.body["detail"], "01F is not the integrated console, 009");
    // Without its text, or with a number for it, the whole body is named
    // (draft.8's known limitation, FieldError); a member it does not know
    // by its own pointer.
    for (body, pointer) in [
        (json!({}), ""),
        (json!({"text": 5}), ""),
        (json!({"text": "x", "colour": "red"}), "/colour"),
    ] {
        let g = se.post(&input, &body);
        assert_eq!(
            (g.status(), g.body["errors"][0]["pointer"].as_str()),
            (422, Some(pointer)),
            "{body}"
        );
    }

    // CANCEL, with the CPC process's message.
    assert_eq!(
        se.post(&format!("{console}/cancel"), &Value::Null).status(),
        204
    );
    assert_eq!(
        said(&mut s, "FE0510I").text,
        "CANCEL replaces the line held for the next read: CLPA"
    );
    assert_eq!(
        fake.given()
            .iter()
            .filter(|o| matches!(o, OrderKind::Console { .. } | OrderKind::Cancel))
            .count(),
        3
    );

    // The alarm.
    fake.emit(Event::Console {
        device: 0x009,
        output: ConsoleOutput::Alarm,
    });
    let alarm = said(&mut s, "FE0503I");
    assert_eq!(
        (alarm.text.as_str(), alarm.device.map(|d| d.0)),
        ("009: audible alarm", Some("009".to_string()))
    );

    // The lines kept, also when no CPC process serves.
    let g = se.get(&output);
    assert_eq!(g.status(), 200, "{}", g.body);
    let texts = |g: &Got| -> Vec<String> {
        g.body
            .as_array()
            .unwrap()
            .iter()
            .map(|l| l["text"].as_str().unwrap().to_string())
            .collect()
    };
    assert_eq!(
        texts(&g),
        ["IEA101A SPECIFY SYSTEM PARAMETERS", "R 00,", "CLPA", "IPL"]
    );
    assert_eq!(g.body[0]["sequence"], first);
    assert_eq!(g.body[2]["source"], "operator");
    assert_eq!(
        texts(&se.get(&format!("{output}?since={first}"))),
        ["R 00,", "CLPA", "IPL"]
    );
    let off = se.post("/api/v1/cpcs/TEST/power-off", &Value::Null);
    assert_eq!(off.status(), 202);
    se.ended(off.body["id"].as_str().unwrap());
    assert_eq!(texts(&se.get(&output)).len(), 4);
    // `since` is an event of an instance: this SE's is read after it,
    // another's refused; without `since` there is nothing to refuse.
    let instance = se.get("/api/version").body["instance"].clone();
    let own = format!(
        "{output}?since={first}&instance={}",
        instance.as_str().unwrap()
    );
    assert_eq!(
        texts(&se.get(&own)),
        texts(&se.get(&format!("{output}?since={first}")))
    );
    let g = se.get(&format!("{output}?since={first}&instance=another"));
    assert_eq!((g.status(), g.problem()), (409, Some("other-instance")));
    assert_eq!(
        texts(&se.get(&format!("{output}?instance=another"))).len(),
        4
    );
    assert_eq!(se.post(&input, &json!({"text": "x"})).status(), 409);
}

#[test]
fn the_event_stream() {
    let se = se("events");
    let mut s = se.stream();
    s.send(&json!({"type": "subscribe", "topics": ["status", "jobs"]}));
    let ServerFrame::Subscribed(subscribed) = s.frame() else {
        panic!()
    };
    assert_eq!(subscribed.sequence, 0);
    let instance = se.get("/api/version").body["instance"]
        .as_str()
        .unwrap()
        .to_string();
    assert_eq!(subscribed.instance, instance);
    let on = se.post("/api/v1/cpcs/TEST/power-on", &Value::Null);
    let mut last = 0;
    let mut seen = Vec::new();
    for _ in 0..3 {
        let e = s.event();
        assert!(e.sequence > last);
        last = e.sequence;
        seen.push(e.kind.name().to_string());
        if let Some(job) = &e.job {
            assert_eq!(job.id, on.body["id"].as_str().unwrap());
        }
        if let Some(status) = &e.status {
            assert_eq!(status.state, api::CpcStateName::Powered);
        }
    }
    assert_eq!(seen, ["job", "status", "job"]);
    assert!(on.sequence() < last);
    assert!(se.get("/api/v1/cpcs/TEST").sequence() >= last);
    // Frames the SE cannot act on: an error frame, and the stream goes on.
    for (frame, kind, status) in [
        (
            json!({"type": "subscribe", "topics": ["weather"]}),
            Some("subscribe"),
            422,
        ),
        (json!({"type": "dance"}), Some("dance"), 422),
        (json!([1]), None, 422),
        (
            json!({"type": "console-input", "device": "009", "text": "x"}),
            Some("console-input"),
            409,
        ),
    ] {
        s.send(&frame);
        let ServerFrame::Error(e) = s.frame() else {
            panic!("{frame}")
        };
        assert_eq!(
            (e.frame.as_deref(), e.problem.status),
            (kind, Some(status)),
            "{frame}"
        );
    }
    FrameWriter::new(Role::Client)
        .ping(&mut s.w, b"hi")
        .unwrap();
    assert_eq!(
        s.reader.read(&mut s.r).unwrap(),
        ws::Message::Pong(b"hi".to_vec())
    );
    // A client that resumes gets what it missed; another instance a gap.
    let mut again = se.stream();
    again.send(&json!({"type": "subscribe", "topics": ["jobs"], "since": 0, "instance": instance}));
    assert!(matches!(again.frame(), ServerFrame::Subscribed(_)));
    assert_eq!(again.event().kind, api::EventType::Job);
    assert_eq!(again.event().kind, api::EventType::Job);
    again.send(&json!({"type": "subscribe", "topics": ["jobs"], "since": 1, "instance": "other"}));
    assert!(matches!(again.frame(), ServerFrame::Subscribed(_)));
    let gap = again.event();
    assert_eq!(gap.gap.unwrap().reason, api::GapReason::Instance);
    // A binary message closes the stream with 1003; a close is answered.
    FrameWriter::new(Role::Client)
        .binary(&mut again.w, b"x")
        .unwrap();
    assert!(matches!(again.next(), ws::Message::Close(Some((1003, _)))));
    FrameWriter::new(Role::Client)
        .close(&mut s.w, 1000, "")
        .unwrap();
    assert!(matches!(s.next(), ws::Message::Close(Some((1000, _)))));
}

#[test]
fn the_port_file_is_written_only_for_port_0() {
    let dir = Scratch::new("fixed");
    let probe = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = probe.local_addr().unwrap().port();
    drop(probe);
    let config = Config {
        name: "TEST".into(),
        model: String::new(),
        dir: dir.0.clone(),
        settings: None,
        listen: format!("127.0.0.1:{port}"),
        host_names: Vec::new(),
        allow_origins: Vec::new(),
        serial: None,
        power_off_limit: None,
        version: "0".into(),
        commit: None,
        new_token: false,
        show_token: false,
        records: None,
    };
    let (server, _) = Server::bind(&config, Box::new(Shared(Arc::default()))).unwrap();
    assert_eq!(server.address().unwrap().port(), port);
    assert!(!Path::new(&dir.0.join("run/se.port")).exists());
    // A port in use is an error at the start (FE0803E).
    let other = Scratch::new("fixed-other");
    let config = Config {
        dir: other.0.clone(),
        ..config
    };
    let Err(m) = Server::bind(&config, Box::new(Shared(Arc::default()))) else {
        panic!("bound twice")
    };
    assert!(m.to_string().starts_with("FE0803E "), "{m}");
}

#[test]
fn the_host_names_are_accepted_besides_the_loopback_names() {
    let dir = Scratch::new("host-names");
    let mut config = Config {
        name: "TEST".into(),
        model: String::new(),
        dir: dir.0.clone(),
        settings: None,
        listen: "127.0.0.1:0".into(),
        host_names: vec!["myhost".into(), "MYhost.lan".into()],
        allow_origins: Vec::new(),
        serial: None,
        power_off_limit: None,
        version: "0".into(),
        commit: None,
        new_token: false,
        show_token: false,
        records: None,
    };
    let fakes = Arc::new(Fakes::default());
    *fakes.dir.lock().unwrap() = Some(dir.0.clone());
    let (server, said) = Server::bind(&config, Box::new(Shared(Arc::clone(&fakes)))).unwrap();
    // FE0801I names them.
    let said: Vec<String> = said.iter().map(ToString::to_string).collect();
    assert!(
        said.iter()
            .any(|m| m.starts_with("FE0801I ") && m.contains(" (also as myhost, MYhost.lan): ")),
        "{said:?}"
    );
    let address = server.address().unwrap();
    let token = server.token().as_str().to_string();
    let running = Arc::clone(server.running());
    thread::spawn(move || server.serve());
    let se = Se {
        address,
        fakes,
        said,
        token,
        running,
        _dir: dir,
    };
    // Each, on any port and in any case; the loopback names still.
    for host in ["myhost:9950", "myhost.lan", "MYHOST.LAN:1", "localhost:1"] {
        let g = se.request("GET", "/api/v1/cpcs", &[("Host", host)], b"");
        assert_eq!(g.status(), 200, "{host}");
    }
    // A name not listed is still refused, as one the list's names begin.
    for host in ["other:9950", "myhost.lan.example", "my:9950"] {
        let g = se.request("GET", "/api/v1/cpcs", &[("Host", host)], b"");
        assert_eq!(
            (g.status(), g.problem()),
            (421, Some("misdirected")),
            "{host}"
        );
    }
    // A name with a port, or not a name, refuses the start (FE0803E).
    se.running.release();
    for bad in ["myhost:9950", "my host", ""] {
        config.host_names = vec![bad.into()];
        let Err(m) = Server::bind(&config, Box::new(Shared(Arc::default()))) else {
            panic!("bound with {bad:?}")
        };
        let m = m.to_string();
        assert!(
            m.starts_with("FE0803E ") && m.contains("[se] host_names"),
            "{m}"
        );
    }
}

/// The load's path.
const LOAD: &str = "/api/v1/cpcs/TEST/images/TEST/load";

/// `runScript`'s path.
const SCRIPTS: &str = "/api/v1/cpcs/TEST/images/TEST/scripts";

/// A job's messages, as `ID text`.
fn told(job: &Value) -> Vec<String> {
    job["messages"]
        .as_array()
        .map(|said| {
            said.iter()
                .map(|m| {
                    format!(
                        "{} {}",
                        m["id"].as_str().unwrap(),
                        m["text"].as_str().unwrap()
                    )
                })
                .collect()
        })
        .unwrap_or_default()
}

/// Starts the job of `g`, a 202; its id.
fn started(g: &Got) -> String {
    assert_eq!(g.status(), 202, "{}", g.body);
    g.body["id"].as_str().unwrap().to_string()
}

/// Waits until the job `id` tells `progress`.
fn progressed(se: &Se, id: &str, progress: &str) {
    let end = Instant::now() + Duration::from_secs(10);
    loop {
        let job = se.get(&format!("/api/v1/jobs/{id}")).body;
        if job["progress"]
            .as_str()
            .is_some_and(|p| p.contains(progress))
        {
            return;
        }
        assert!(
            Instant::now() < end,
            "job {id} did not get to {progress:?}: {job}"
        );
        thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn a_load_runs_its_script() {
    let se = se("load");
    se.reset();
    se.write(
        "profiles/load/default.toml",
        "address = \"180\"\nscript = \"ipl.script\"\n",
    );
    se.write("ipl.script", "# the IPL\nwait IEA101A 10\n/r 00,clpa\n");
    let g = se.post(LOAD, &Value::Null);
    assert_eq!(g.body["operation"], "load");
    assert_eq!(g.body["target"], "/api/v1/cpcs/TEST/images/TEST");
    let job = se.ended(&started(&g));
    assert_eq!(job["state"], "succeeded", "{job}");
    let m = told(&job);
    assert_eq!(
        m,
        [
            "FE0302I load by profile default, script ipl.script",
            "FE0311I load profile default: script ipl.script started, 2 steps",
            "FE0311I script ipl.script ended",
        ],
        "{job}"
    );
    let given = se.fakes.last().given();
    let load = given
        .iter()
        .position(|o| {
            *o == OrderKind::Load {
                from: control::LoadFrom::Device(0x180),
                clear: false,
                stop: false,
            }
        })
        .expect("the load");
    assert_eq!(
        given[load + 1],
        OrderKind::Console {
            text: "r 00,clpa".into()
        }
    );
    let image = se.get("/api/v1/cpcs/TEST/images/TEST").body;
    assert_eq!(image["loaded_from"], "default");
    assert_eq!(image["cpus"][0]["state"], "operating");
    // A load without its script, and with what the request says for it.
    let job = se.ended(&started(&se.post(
        LOAD,
        &json!({"script": false, "type": "clear", "stop": true}),
    )));
    assert_eq!(job["state"], "succeeded", "{job}");
    assert_eq!(
        told(&job),
        ["FE0302I load by profile default, clear, stopped after the load, without its script"]
    );
    assert_eq!(
        se.fakes.last().given().last(),
        Some(&OrderKind::Load {
            from: control::LoadFrom::Device(0x180),
            clear: true,
            stop: true,
        })
    );
    // A load from an address of its own (draft.9): the profile's type and
    // stop as the request overrides them, not its script (D185 Q4).
    let job = se.ended(&started(
        &se.post(LOAD, &json!({"address": "0:0181", "type": "clear"})),
    ));
    assert_eq!(job["state"], "succeeded", "{job}");
    assert_eq!(
        told(&job),
        ["FE0302I load from device 181 by profile default, clear, without its script"]
    );
    assert_eq!(
        se.fakes.last().given().last(),
        Some(&OrderKind::Load {
            from: control::LoadFrom::Device(0x181),
            clear: true,
            stop: false,
        })
    );
    let image = se.get("/api/v1/cpcs/TEST/images/TEST").body;
    assert_eq!(image["loaded_from"], "default");
}

#[test]
fn what_a_load_refuses_and_a_load_that_fails() {
    let se = se("load-refused");
    se.write("profiles/load/default.toml", "address = \"180\"\n");
    se.write("profiles/load/nowhere.toml", "address = \"FFF\"\n");
    let g = se.post(LOAD, &Value::Null);
    assert_eq!((g.status(), g.problem()), (409, Some("wrong-state")));
    se.reset();
    for (body, status, pointer) in [
        (json!({"profile": "a b"}), 422, Some("/profile")),
        (
            json!({"type": "clear", "store_status": true}),
            422,
            Some("/store_status"),
        ),
        (json!({"profile": "missing"}), 404, None),
        (json!({"address": "18G"}), 422, Some("/address")),
        (json!({"address": "1:181"}), 422, Some("/address")),
        (
            json!({"address": "181", "script": true}),
            422,
            Some("/script"),
        ),
        // The S/370 has no load parameter (GA22-7000-10, p. 4-36).
        (json!({"parameter": "0120"}), 422, Some("/parameter")),
        (json!({"profile": "missing", "address": "181"}), 404, None),
    ] {
        let g = se.post(LOAD, &body);
        assert_eq!(
            (g.status(), g.body["errors"][0]["pointer"].as_str()),
            (status, pointer),
            "{body}: {}",
            g.body
        );
    }
    // Store status before a normal load: CPU 0 stopped, then its status.
    let job = se.ended(&started(&se.post(LOAD, &json!({"store_status": true}))));
    assert_eq!(job["state"], "succeeded", "{job}");
    let given = se.fakes.last().given();
    assert_eq!(
        given[given.len() - 3..],
        [
            OrderKind::Stop { cpu: Some(0) },
            OrderKind::StoreStatus { cpu: 0 },
            OrderKind::Load {
                from: control::LoadFrom::Device(0x180),
                clear: false,
                stop: false,
            },
        ]
    );
    assert!(
        told(&job)[0].starts_with("FE0218I CPU 0: status stored"),
        "{job}"
    );
    // A load the CPC refuses fails its job.
    let job = se.ended(&started(&se.post(LOAD, &json!({"profile": "nowhere"}))));
    assert_eq!(job["state"], "failed", "{job}");
    assert_eq!(job["error"]["title"], "The load failed");
    assert!(
        job["error"]["detail"]
            .as_str()
            .unwrap()
            .starts_with("load by profile nowhere: "),
        "{job}"
    );
    let job = se.ended(&started(&se.post(LOAD, &json!({"address": "FFF"}))));
    assert_eq!(job["state"], "failed", "{job}");
    assert!(
        job["error"]["detail"]
            .as_str()
            .unwrap()
            .starts_with("load from device FFF by profile default: "),
        "{job}"
    );
    // The CPC is no longer busy with it.
    assert_eq!(se.cpc()["busy_job"], Value::Null);
}

#[test]
fn a_load_script_that_fails_and_one_that_resets() {
    let se = se("load-script");
    se.reset();
    se.write(
        "profiles/load/default.toml",
        "address = \"180\"\nscript = \"ipl.script\"\n",
    );
    se.write(
        "profiles/load/reset.toml",
        "address = \"180\"\nscript = \"reset.script\"\n",
    );
    se.write(
        "profiles/load/broken.toml",
        "address = \"180\"\nscript = \"load.script\"\n",
    );
    // A step that fails, then a wait that times out, which ends it.
    se.write("ipl.script", "frobnicate\nwait NEVER 0.2\n/r 00,clpa\n");
    // A system reset ends a load script.
    se.write("reset.script", "reset normal\n/never typed\n");
    // A load script may not load: the load goes on without it.
    se.write("load.script", "load default\n");
    let job = se.ended(&started(&se.post(LOAD, &Value::Null)));
    assert_eq!(job["state"], "failed", "{job}");
    assert_eq!(job["error"]["title"], "A step of the script failed");
    assert_eq!(job["error"]["message_id"], "FE0300E");
    let m = told(&job);
    assert!(
        m[2].starts_with("FE0300E script ipl.script, line 1: unknown command"),
        "{job}"
    );
    assert_eq!(
        m[3],
        "FE0312E script ipl.script, line 2: \"NEVER\" not seen in 0.2 s; the script ends"
    );
    assert_eq!(m.len(), 4, "{job}");
    assert!(
        !se.fakes
            .last()
            .given()
            .iter()
            .any(|o| matches!(o, OrderKind::Console { .. }))
    );
    let job = se.ended(&started(&se.post(LOAD, &json!({"profile": "reset"}))));
    assert_eq!(job["state"], "succeeded", "{job}");
    assert_eq!(
        told(&job)[2..],
        [
            "FE0206I system reset normal",
            "FE0316W script reset.script of the load by profile reset ended: a system reset",
        ]
    );
    let job = se.ended(&started(&se.post(LOAD, &json!({"profile": "broken"}))));
    assert_eq!(job["state"], "succeeded", "{job}");
    let m = told(&job);
    assert!(
        m[0].starts_with("FE0312E load profile broken: the script does not start: "),
        "{job}"
    );
    assert_eq!(m[1], "FE0302I load by profile broken, without its script");
}

#[test]
fn a_script_runs_as_a_job_until_its_cancel() {
    let se = se("script");
    let text = [("Content-Type", "text/plain; charset=utf-8")];
    let g = se.request("POST", SCRIPTS, &text, b"wait NEVER\n");
    assert_eq!((g.status(), g.problem()), (409, Some("wrong-state")));
    se.reset();
    // What runScript refuses.
    for (headers, body, status, pointer) in [
        (&text[..], &b"pause soon\n"[..], 422, Some("")),
        (&text[..], b"\n# nothing\n", 422, Some("")),
        (&[][..], br#"{"file": "../ipl.script"}"#, 422, Some("/file")),
        (&[][..], br#"{"file": "/etc/passwd"}"#, 422, Some("/file")),
        (&[][..], br#"{}"#, 422, Some("")),
        (&[][..], br#"{"file": "missing.script"}"#, 404, None),
        (
            &[("Content-Type", "application/xml")][..],
            b"<script/>",
            422,
            Some(""),
        ),
    ] {
        let g = se.request("POST", SCRIPTS, headers, body);
        assert_eq!(
            (g.status(), g.body["errors"][0]["pointer"].as_str()),
            (status, pointer),
            "{}: {}",
            String::from_utf8_lossy(body),
            g.body
        );
    }
    // A script of a file: its commands, and a wait for a message.
    se.write(
        "scripts/hello.script",
        "/hello\nreset normal\nwait \"system reset normal\" 10\n",
    );
    let job = se.ended(&started(
        &se.post(SCRIPTS, &json!({"file": "scripts/hello.script"})),
    ));
    assert_eq!(job["operation"], "runScript");
    assert_eq!(job["state"], "succeeded", "{job}");
    assert_eq!(
        told(&job),
        [
            "FE0311I script scripts/hello.script started, 3 steps",
            "FE0206I system reset normal",
            "FE0311I script scripts/hello.script ended",
        ]
    );
    // One of the body, which waits until its job is cancelled; the CPC is
    // busy with it meanwhile.
    se.write("profiles/load/default.toml", "address = \"180\"\n");
    let id = started(&se.request("POST", SCRIPTS, &text, b"pause 0\nwait NEVER\n"));
    progressed(&se, &id, "wait for \"NEVER\"");
    let g = se.post(LOAD, &Value::Null);
    assert_eq!((g.status(), g.problem()), (409, Some("object-busy")));
    assert!(
        g.body["detail"]
            .as_str()
            .unwrap()
            .contains("which ends its script"),
        "{}",
        g.body
    );
    let g = se.request("DELETE", &format!("/api/v1/jobs/{id}"), &[], b"");
    assert_eq!(g.status(), 202, "{}", g.body);
    let job = se.ended(&id);
    assert_eq!(job["state"], "cancelled", "{job}");
    assert_eq!(
        told(&job),
        [
            format!("FE0311I script of job {id} started, 2 steps"),
            format!("FE0316W script of job {id} ended: its job was cancelled"),
        ]
    );
    // A power off ends a script.
    let id = started(&se.request("POST", SCRIPTS, &text, b"pause 3600\n"));
    progressed(&se, &id, "pause 3600");
    let off = started(&se.post("/api/v1/cpcs/TEST/power-off", &Value::Null));
    let job = se.ended(&id);
    assert_eq!(job["state"], "cancelled", "{job}");
    assert_eq!(
        told(&job)[1],
        format!("FE0316W script of job {id} ended: a power off")
    );
    assert_eq!(se.ended(&off)["state"], "succeeded");
}

/// A script's `reply` answers the system's question while the script
/// waits, and the wait still sees what its command brought.
#[test]
fn a_script_answers_a_question() {
    let se = se("script-reply");
    se.reset();
    let fake = se.fakes.last();
    let text = [("Content-Type", "text/plain; charset=utf-8")];
    let steps = b"reply IKT010D FSTOP\n/stop tso\nwait \"TCAS ENDED\" 10\n";
    let id = started(&se.request("POST", SCRIPTS, &text, steps));
    progressed(&se, &id, "wait for \"TCAS ENDED\"");
    let printed = |text: &str| Event::Console {
        device: 0x009,
        output: ConsoleOutput::Printed {
            text: text.into(),
            typed: false,
        },
    };
    let typed = || -> Vec<String> {
        let given = fake.given().into_iter();
        given
            .filter_map(|o| match o {
                OrderKind::Console { text } => Some(text),
                _ => None,
            })
            .collect()
    };
    fake.emit(printed("*07 IKT010D 00001 USERS ACTIVE\n"));
    let end = Instant::now() + Duration::from_secs(10);
    while typed().len() < 2 {
        assert!(Instant::now() < end, "no answer: {:?}", typed());
        thread::sleep(Duration::from_millis(5));
    }
    fake.emit(printed("IKT006I  TCAS ENDED\n"));
    let job = se.ended(&id);
    assert_eq!(job["state"], "succeeded", "{job}");
    assert_eq!(typed(), ["stop tso", "R 07,FSTOP"]);
}

/// A program's DIAGNOSE X'008' number `id` with `commands`, separated by
/// X'15'; `buffer`, whether it gives a response buffer.
fn diagnose(id: u64, commands: &[&str], buffer: bool) -> Event {
    let text: Vec<Vec<u8>> = commands.iter().map(|c| ebcdic::encode(c)).collect();
    Event::Diagnose {
        cpu: 0,
        id,
        text: text.join(&0x15),
        buffer: buffer.then_some(400),
    }
}

/// The return code and the response of the answer to the DIAGNOSE X'008'
/// number `id`, once it is given.
fn answered(fake: &Fake, id: u64) -> (u32, Vec<String>) {
    let end = Instant::now() + Duration::from_secs(10);
    loop {
        let answer = fake.given().into_iter().find_map(|o| match o {
            OrderKind::Answer {
                cpu: 0,
                id: n,
                code,
                response,
            } if n == id => Some((code, response)),
            _ => None,
        });
        if let Some((code, response)) = answer {
            assert!(response.last().is_none_or(|b| *b == 0x15));
            let lines = response
                .split_inclusive(|b| *b == 0x15)
                .map(|l| ebcdic::decode(&l[..l.len() - 1]).to_string())
                .collect();
            return (code, lines);
        }
        assert!(Instant::now() < end, "no answer to {id}");
        thread::sleep(Duration::from_millis(5));
    }
}

/// The last job of the SE.
fn last_job(se: &Se) -> String {
    let jobs = se.get("/api/v1/jobs").body;
    let ids = jobs.as_array().unwrap().iter();
    ids.map(|j| j["id"].as_str().unwrap().parse::<u64>().unwrap())
        .max()
        .unwrap()
        .to_string()
}

/// A system shuts itself down: its program starts a script of
/// the CPC directory by DIAGNOSE X'008', which waits for the disabled
/// wait and ends with `quit`.
#[test]
fn a_program_shuts_its_system_down() {
    let se = se("shutdown");
    se.reset();
    let fake = se.fakes.last();
    fake.run();
    let mut s = se.stream();
    s.send(&json!({"type": "subscribe", "topics": ["messages"]}));
    let ServerFrame::Subscribed(_) = s.frame() else {
        panic!()
    };
    se.write(
        "scripts/shutdown",
        "wait \"disabled wait\" 10\nstop\nreset clear\nquit\n/never\n",
    );
    fake.emit(diagnose(1, &["script scripts/shutdown"], true));
    // The program enters its wait right after the answer: the script,
    // which may not have begun, sees it.
    let begun = "FE0311I script scripts/shutdown started by CPU 0, 5 steps";
    assert_eq!(answered(&fake, 1), (0, vec![begun.to_string()]));
    let psw = [0, 2, 0, 0, 0, 0, 0, 0x0F];
    fake.report(Report::Ended(Ended::DisabledWait { psw }));
    let shown = said(&mut s, "FE0309I");
    assert_eq!(shown.text, "DIAGNOSE X'008': script scripts/shutdown");
    assert_eq!(shown.cpu, Some(api::CpuAddress(0)));
    let wait = said(&mut s, "FE0210W");
    assert_eq!(wait.text, "disabled wait, PSW 000200000000000F");
    let job = se.ended(&last_job(&se));
    assert_eq!(job["operation"], "runScript");
    assert_eq!(job["state"], "succeeded", "{job}");
    assert!(job.get("acting_user").is_none(), "{job}");
    let m = told(&job);
    assert_eq!(m[0], begun);
    assert_eq!(
        m.last().unwrap(),
        "FE0311I script scripts/shutdown ended by its quit, line 4; the CPC keeps its power, \
         which deactivate or power off ends"
    );
    assert!(
        !fake
            .given()
            .iter()
            .any(|o| matches!(o, OrderKind::PowerOff | OrderKind::Console { .. }))
    );
    // The wait is no hardware message; the CPC is powered on, and is
    // deactivated without force.
    let kept = se.get("/api/v1/cpcs/TEST/hardware-messages").body;
    assert!(!kept.to_string().contains("FE0210W"), "{kept}");
    assert_ne!(se.state(), "no-power");
    let off = started(&se.post("/api/v1/cpcs/TEST/deactivate", &Value::Null));
    assert_eq!(se.ended(&off)["state"], "succeeded");
}

/// What the SE does not carry out for a program, and the return codes.
#[test]
fn a_program_s_commands_that_fail() {
    let se = se("program");
    se.reset();
    let fake = se.fakes.last();
    fake.run();
    let mut s = se.stream();
    s.send(&json!({"type": "subscribe", "topics": ["messages"]}));
    let ServerFrame::Subscribed(_) = s.frame() else {
        panic!()
    };
    se.write("scripts/long", "wait NEVER\n");
    se.write("scripts/empty", "# nothing\n");
    se.write("scripts/wrong", "pause soon\n");
    for (id, line, code, why) in [
        (1, "display psw", 810, "FE0810E the SE carries out"),
        (2, "sh ls", 810, "FE0810E the SE carries out"),
        (3, "quit", 810, "FE0810E the SE carries out"),
        (4, "/d t", 810, "FE0810E the SE carries out"),
        (5, "script ../x", 310, "FE0310E script ../x: "),
        (6, "SCRIPT /etc/passwd", 310, "FE0310E script /etc/passwd: "),
        (7, "script missing", 300, "FE0300E script missing: "),
        (8, "script scripts/wrong", 300, "FE0300E "),
        (
            9,
            "script scripts/empty",
            300,
            "FE0300E script scripts/empty: ",
        ),
        (10, "script", 300, "FE0300E "),
    ] {
        fake.emit(diagnose(id, &[line], true));
        let (got, response) = answered(&fake, id);
        assert_eq!((got, response.len()), (code, 1), "{line}: {response:?}");
        assert!(response[0].starts_with(why), "{line}: {response:?}");
        let m = said(&mut s, "FE0810E");
        let start = format!("CPU 0: DIAGNOSE X'008', return code {code}: ");
        assert!(m.text.starts_with(&start), "{line}: {}", m.text);
        assert_eq!(m.severity, api::Severity::Error);
    }
    // Several commands, in order until one fails: the second finds the
    // first one's script running, and the third is not carried out.
    let three = ["script scripts/long", "script scripts/long", "sh ls"];
    fake.emit(diagnose(20, &three, true));
    let (code, response) = answered(&fake, 20);
    assert_eq!((code, response.len()), (810, 2), "{response:?}");
    let job = last_job(&se);
    assert!(response[0].starts_with("FE0311I "), "{response:?}");
    assert!(
        response[1].starts_with("FE0810E script scripts/long does not start: ")
            && response[1].contains(&format!("job {job}")),
        "{response:?}"
    );
    // Without a buffer, no response; no commands, nothing to carry out.
    fake.emit(diagnose(21, &["script scripts/long"], false));
    assert_eq!(answered(&fake, 21), (810, vec![]));
    fake.emit(diagnose(22, &[" ", ""], true));
    assert_eq!(answered(&fake, 22), (0, vec![]));
    let g = se.request("DELETE", &format!("/api/v1/jobs/{job}"), &[], b"");
    assert_eq!(g.status(), 202, "{}", g.body);
    assert_eq!(se.ended(&job)["state"], "cancelled");
    fake.emit(diagnose(23, &["script scripts/long"], false));
    assert_eq!(answered(&fake, 23), (0, vec![]));
}

/// The check-stop state is the machine's own: a hardware message.
#[test]
fn a_check_stop_is_a_hardware_message() {
    let se = se("checkstop");
    se.reset();
    let fake = se.fakes.last();
    let mut s = se.stream();
    s.send(&json!({"type": "subscribe", "topics": ["messages", "hardware-messages"]}));
    let ServerFrame::Subscribed(_) = s.frame() else {
        panic!()
    };
    fake.report(Report::Ended(Ended::CheckStop));
    assert_eq!(said(&mut s, "FE0226W").text, "the CPU: check stop");
    let kept = until(&mut s, |e| e.hardware_message.clone());
    assert_eq!(kept.added.unwrap().message.id, "FE0226W");
}

/// `quit` ends a load's script too; a step that failed before it fails
/// the job.
#[test]
fn a_quit_ends_a_load_script() {
    let se = se("quit");
    se.reset();
    se.write(
        "profiles/load/default.toml",
        "address = \"180\"\nscript = \"ipl.script\"\n",
    );
    for (script, state) in [
        ("quit\n/never\n", "succeeded"),
        ("sh ls\nquit force\n/never\n", "failed"),
    ] {
        se.write("ipl.script", script);
        let job = se.ended(&started(&se.post(LOAD, &Value::Null)));
        assert_eq!(job["state"], state, "{job}");
        let m = told(&job);
        assert!(m.last().unwrap().contains(" ended by its quit, "), "{m:?}");
    }
    let given = se.fakes.last().given();
    let typed = |o: &OrderKind| matches!(o, OrderKind::Console { .. } | OrderKind::PowerOff);
    assert!(!given.iter().any(typed), "{given:?}");
}

#[test]
fn an_activation_powers_on_resets_and_loads() {
    let se = se("activate");
    let activate = "/api/v1/cpcs/TEST/activate";
    se.write("profiles/load/default.toml", "address = \"180\"\n");
    for (body, status, pointer) in [
        (json!({"reset_profile": "a b"}), 422, Some("/reset_profile")),
        (json!({"load": "a b"}), 422, Some("/load")),
        (json!({"load": true}), 422, Some("/load")),
        (json!({"reset_profile": "missing"}), 404, None),
        (json!({"load": "missing"}), 404, None),
    ] {
        let g = se.post(activate, &body);
        assert_eq!(
            (g.status(), g.body["errors"][0]["pointer"].as_str()),
            (status, pointer),
            "{body}: {}",
            g.body
        );
    }
    assert_eq!(se.state(), "no-power");
    let g = se.post(activate, &Value::Null);
    assert_eq!(g.body["operation"], "activate");
    assert_eq!(g.body["target"], "/api/v1/cpcs/TEST");
    let job = se.ended(&started(&g));
    assert_eq!(job["state"], "succeeded", "{job}");
    let m = told(&job);
    assert!(m[0].starts_with("FE0805I "), "{job}");
    assert_eq!(m[1], "FE0302I load by profile default");
    assert_eq!(se.state(), "operating");
    assert_eq!(
        *se.fakes.resets.lock().unwrap(),
        [("default".to_string(), None)]
    );
    let image = se.get("/api/v1/cpcs/TEST/images/TEST").body;
    assert_eq!(image["loaded_from"], "default");
    // A system is up.
    let g = se.post(activate, &Value::Null);
    assert_eq!((g.status(), g.problem()), (409, Some("system-operating")));
    // With the CPC reset by the same profile, no power-on reset; without a
    // load, nothing more.
    let stop = se.post("/api/v1/cpcs/TEST/images/TEST/stop", &Value::Null);
    assert_eq!(stop.status(), 200, "{}", stop.body);
    let job = se.ended(&started(&se.post(activate, &json!({"load": false}))));
    assert_eq!(job["state"], "succeeded", "{job}");
    assert_eq!(told(&job), Vec::<String>::new());
    assert_eq!(se.fakes.starts.load(Ordering::SeqCst), 1);
}

const ACTIVATE: &str = "/api/v1/cpcs/TEST/activate";

/// An SE whose CPC is reset by a profile whose load waits for a client on
/// the display 040, which has none.
fn se_with_display(name: &str) -> (Se, Arc<Fake>) {
    let se = se(name);
    se.write("profiles/load/default.toml", "address = \"180\"\n");
    se.write("profiles/reset/default.toml", "load_waits_for = \"040\"\n");
    se.reset();
    let fake = se.fakes.last();
    let mut display = common::device(0x040, "3278", "tn3270", false);
    display.lu = Some("040".into());
    fake.devices.lock().unwrap().push(display);
    *fake.tn3270.lock().unwrap() = Some("127.0.0.1:3270".into());
    (se, fake)
}

/// A client comes to the display 040, or goes.
fn client(fake: &Fake, there: bool) {
    let mut all = fake.devices.lock().unwrap();
    all.iter_mut().find(|d| d.number == 0x040).unwrap().ready = Some(there);
}

/// Starts an activation, and waits until its load waits.
fn waits(se: &Se) -> String {
    let job = started(&se.post(ACTIVATE, &Value::Null));
    let end = Instant::now() + Duration::from_secs(10);
    loop {
        let now = se.get(&format!("/api/v1/jobs/{job}")).body;
        if now["progress"] == "waiting for a client on 040" {
            return job;
        }
        assert!(Instant::now() < end, "{now}");
        thread::sleep(Duration::from_millis(5));
    }
}

fn loads(fake: &Fake) -> usize {
    let given = fake.given();
    let load = |o: &&OrderKind| matches!(o, OrderKind::Load { .. });
    given.iter().filter(load).count()
}

/// The load of an activation waits for the client; what the SE refuses
/// meanwhile leaves it waiting.
#[test]
fn an_activation_waits_for_a_client() {
    let (se, fake) = se_with_display("waits");
    se.write("profiles/load/nowhere.toml", "address = \"FFF\"\n");
    se.write("profiles/load/detached.toml", "address = \"280\"\n");
    se.write("profiles/load/nofile.toml", "ldipl = \"no.ctl\"\n");
    // A control file that names no file there; one beyond the 1 MiB.
    se.write("profiles/load/nocode.toml", "ldipl = \"code.ctl\"\n");
    se.write("code.ctl", "code.bin 0x0\n");
    se.write("profiles/load/beyond.toml", "ldipl = \"far.ctl\"\n");
    se.write("far.ctl", "far.bin 0xFFFFF\n");
    se.write("far.bin", "AB");
    // A disk of the other channel set.
    se.write("profiles/load/other.toml", "address = \"1A0\"\n");
    let mut other = common::device(0x1A0, "3350", "ckd", true);
    other.channel_set = Some(1);
    fake.devices.lock().unwrap().push(other);
    let job = waits(&se);
    for (path, body, status) in [
        ("/api/v1/cpcs/TEST/power-on-reset", Value::Null, 409),
        (ACTIVATE, Value::Null, 409),
        (LOAD, json!({"profile": "missing"}), 404),
        (LOAD, json!({"profile": "nowhere"}), 422),
        (LOAD, json!({"profile": "detached"}), 422),
        (LOAD, json!({"profile": "nofile"}), 422),
        (LOAD, json!({"profile": "nocode"}), 422),
        (LOAD, json!({"profile": "beyond"}), 422),
        (LOAD, json!({"profile": "other"}), 422),
        (LOAD, json!({"address": "FFF"}), 422),
    ] {
        let g = se.post(path, &body);
        assert_eq!(g.status(), status, "{path} {body}: {}", g.body);
    }
    let now = se.get(&format!("/api/v1/jobs/{job}")).body;
    assert_eq!(now["state"], "running", "{now}");
    let m = told(&now);
    assert!(
        m.last().unwrap().starts_with(
            "FE0241I the load by profile default waits for a client on 040: connect one"
        ),
        "{m:?}"
    );
    assert_eq!(loads(&fake), 0);
    client(&fake, true);
    let job = se.ended(&job);
    assert_eq!(job["state"], "succeeded", "{job}");
    let m = told(&job);
    assert_eq!(
        m[m.len() - 2..],
        [
            "FE0242I the load no longer waits for a client on 040: one is connected, the load \
             begins",
            "FE0302I load by profile default"
        ]
    );
    assert_eq!(loads(&fake), 1);
}

/// With a client there already nothing waits, nor without a load.
#[test]
fn an_activation_does_not_wait_where_it_need_not() {
    let (se, fake) = se_with_display("waits-not");
    let job = se.ended(&started(&se.post(ACTIVATE, &json!({"load": false}))));
    assert_eq!((&job["state"], loads(&fake)), (&json!("succeeded"), 0));
    client(&fake, true);
    let job = se.ended(&started(&se.post(ACTIVATE, &Value::Null)));
    assert_eq!(job["state"], "succeeded", "{job}");
    assert_eq!(told(&job), ["FE0302I load by profile default"]);
}

/// A load takes the place of the one that waits, whose job is cancelled
/// and says so; the client that comes then loads nothing.
#[test]
fn a_load_takes_the_place_of_one_that_waits() {
    let (se, fake) = se_with_display("waits-load");
    let waiting = waits(&se);
    let load = started(&se.post(LOAD, &Value::Null));
    let ended = se.ended(&waiting);
    assert_eq!(ended["state"], "cancelled", "{ended}");
    assert_eq!(
        *told(&ended).last().unwrap(),
        format!(
            "FE0242I the load of job {waiting} no longer waits for a client: the load of job \
             {load} takes its place"
        )
    );
    assert_eq!(se.ended(&load)["state"], "succeeded");
    client(&fake, true);
    thread::sleep(Duration::from_millis(300));
    assert_eq!(loads(&fake), 1);
    assert_eq!(se.cpc()["busy_job"], Value::Null);
}

/// The client and a `load` at the same time: one of them has the wait.
#[test]
fn a_client_and_a_load_together_load_once() {
    let (se, fake) = se_with_display("waits-both");
    let mut by_load = 0;
    for round in 0..12 {
        let before = loads(&fake);
        let waiting = waits(&se);
        let g = thread::scope(|s| {
            s.spawn(|| {
                thread::sleep(Duration::from_millis(round * 10));
                client(&fake, true);
            });
            thread::sleep(Duration::from_millis(60));
            se.post(LOAD, &Value::Null)
        });
        let ended = se.ended(&waiting);
        let loaded = g.status() == 202;
        if loaded {
            assert_eq!(se.ended(&started(&g))["state"], "succeeded");
        } else {
            assert_eq!(g.problem(), Some("object-busy"), "{}", g.body);
        }
        // The activation has loaded, or the load has in its place; a load
        // after the activation's end is one of its own.
        let waited = ended["state"] == "succeeded";
        assert!(
            waited || (loaded && ended["state"] == "cancelled"),
            "{ended}"
        );
        assert_eq!(
            loads(&fake) - before,
            usize::from(waited) + usize::from(loaded),
            "{ended}"
        );
        by_load += usize::from(!waited);
        client(&fake, false);
        let stop = se.post("/api/v1/cpcs/TEST/images/TEST/stop", &Value::Null);
        assert_eq!(stop.status(), 200, "{}", stop.body);
    }
    assert!(by_load > 0);
}

/// The cancel, a start and a power off end the wait without a load.
#[test]
fn what_else_ends_the_wait_of_a_load() {
    let (se, fake) = se_with_display("waits-ends");
    let ended = |job: &str, why: &str| {
        let job = se.ended(job);
        assert_eq!(job["state"], "cancelled", "{job}");
        assert_eq!(
            *told(&job).last().unwrap(),
            format!("FE0242I the load no longer waits for a client on 040: {why}")
        );
    };
    let job = waits(&se);
    let g = se.request("DELETE", &format!("/api/v1/jobs/{job}"), &[], b"");
    assert_eq!(g.status(), 202, "{}", g.body);
    ended(&job, "its job was cancelled");
    let job = waits(&se);
    let g = se.post("/api/v1/cpcs/TEST/images/TEST/start", &Value::Null);
    assert_eq!(g.problem(), Some("object-busy"), "{}", g.body);
    // A restart is a disruptive operation, of one CPU too.
    let at = "/api/v1/cpcs/TEST/images/TEST/restart";
    let g = se.post(at, &json!({"cpu": 0}));
    assert_eq!(g.problem(), Some("object-busy"), "{}", g.body);
    // A start of one CPU is none.
    let g = se.post("/api/v1/cpcs/TEST/images/TEST/start", &json!({"cpu": 0}));
    assert_eq!(g.status(), 200, "{}", g.body);
    let g = se.post("/api/v1/cpcs/TEST/images/TEST/stop", &json!({"cpu": 0}));
    assert_eq!(g.status(), 200, "{}", g.body);
    // The CPU is stopped again, and the wait is over all the same.
    ended(&job, "a CPU was started");
    let job = waits(&se);
    let off = started(&se.post("/api/v1/cpcs/TEST/power-off", &Value::Null));
    ended(&job, "the CPC is powered off");
    assert_eq!(se.ended(&off)["state"], "succeeded");
    assert_eq!(loads(&fake), 0);
}

/// A client that comes while a start is out at the CPC: the load waits for
/// the CPC's reply. Done, the start has ended the wait; refused, it has
/// not, and the load begins.
#[test]
fn a_start_that_is_out_holds_the_load() {
    for refused in [false, true] {
        let (se, fake) = se_with_display(&format!("waits-start-{refused}"));
        let job = waits(&se);
        *fake.start.lock().unwrap() = (Duration::from_millis(600), refused);
        let state = thread::scope(|s| {
            let start = s.spawn(|| {
                let at = "/api/v1/cpcs/TEST/images/TEST/start";
                se.post(at, &json!({"cpu": 0})).status()
            });
            thread::sleep(Duration::from_millis(100));
            client(&fake, true);
            thread::sleep(Duration::from_millis(300));
            assert!(!start.is_finished());
            assert_eq!(loads(&fake), 0);
            let now = se.get(&format!("/api/v1/jobs/{job}")).body;
            assert_eq!(now["state"], "running", "{now}");
            assert_eq!(start.join().unwrap(), if refused { 409 } else { 200 });
            se.ended(&job)["state"].clone()
        });
        assert_eq!(state, if refused { "succeeded" } else { "cancelled" });
        assert_eq!(loads(&fake), usize::from(refused));
    }
}

/// The CPC no longer says how the device is while a start is out whose CPU
/// runs already: the activation fails with that, and is not told as ended
/// by the start.
#[test]
fn a_look_that_fails_is_told_as_its_failure() {
    let (se, fake) = se_with_display("waits-lost");
    let job = waits(&se);
    let start = || {
        let at = "/api/v1/cpcs/TEST/images/TEST/start";
        se.post(at, &json!({"cpu": 0})).status()
    };
    thread::scope(|s| {
        *fake.start.lock().unwrap() = (Duration::from_millis(900), false);
        s.spawn(start);
        thread::sleep(Duration::from_millis(100));
        // The CPU runs, as the CPC reports before it replies.
        fake.cpu.lock().unwrap().state = control::State::Operating;
        fake.report(Report::Running);
        thread::sleep(Duration::from_millis(400));
        fake.devices.lock().unwrap().clear();
        let job = se.ended(&job);
        assert_eq!(job["state"], "failed", "{job}");
        assert_eq!(job["error"]["message_id"], "FE0243E", "{job}");
    });
    assert_eq!(loads(&fake), 0);
}

/// A device that no client connects to: refused before the power-on
/// reset where `emio.toml` tells, else once the CPC has its devices.
#[test]
fn a_load_waits_for_no_other_device() {
    let (se, fake) = se_with_display("waits-wrong");
    se.write("emio.toml", "[device.\"009\"]\nbackend = \"integrated\"\n");
    let profile = |n: &str| {
        let text = format!("load_waits_for = \"{n}\"\n");
        se.write("profiles/reset/default.toml", &text);
    };
    profile("009");
    let g = se.post(ACTIVATE, &Value::Null);
    assert_eq!(g.status(), 422, "{}", g.body);
    assert!(g.body.to_string().contains("needs no client"), "{}", g.body);
    for (n, why) in [
        ("190", "the load waits for device 190, a 3350: neither"),
        (
            "280",
            "which the power-on reset did not attach: no other side",
        ),
        ("ABC", "device ABC is not in the IOCDS"),
    ] {
        profile(n);
        let job = se.ended(&started(&se.post(ACTIVATE, &Value::Null)));
        assert_eq!(job["state"], "failed", "{job}");
        let detail = job["error"]["detail"].as_str().unwrap();
        assert!(detail.contains(why), "{detail}");
        assert_eq!(job["error"]["message_id"], "FE0243E", "{job}");
    }
    assert_eq!(loads(&fake), 0);
}

/// Two entries of `emio.toml` for one device: the activation is refused
/// for that file, not for its reset profile, and with or without a device
/// to wait for.
#[test]
fn a_mistake_in_the_device_map_is_not_the_profile_s() {
    let (se, fake) = se_with_display("waits-map");
    se.write(
        "emio.toml",
        "[device.\"9\"]\nbackend = \"integrated\"\n\
         [device.\"009\"]\nbackend = \"integrated\"\n",
    );
    for profile in ["load_waits_for = \"040\"\n", ""] {
        se.write("profiles/reset/default.toml", profile);
        let g = se.post(ACTIVATE, &Value::Null);
        assert_eq!(g.status(), 422, "{}", g.body);
        assert!(g.body.get("errors").is_none(), "{}", g.body);
        let detail = g.body["detail"].as_str().unwrap();
        assert!(
            detail.starts_with("emio.toml: two entries for device 009"),
            "{detail}"
        );
    }
    assert_eq!(loads(&fake), 0);
}

#[test]
fn the_settings_are_kept_across_the_se_s_restart() {
    let se = se("settings");
    let target = "/api/v1/cpcs/TEST";
    let cpc = se.cpc();
    assert_eq!(cpc["activation_profile"], "default");
    assert_eq!(cpc["lockout_disruptive_tasks"], false);
    assert!(cpc.get("description").is_none(), "{cpc}");
    for (body, pointer) in [
        (json!({"activation_profile": "a b"}), "/activation_profile"),
        (
            json!({"activation_profile": "missing"}),
            "/activation_profile",
        ),
        (json!({"lockout": true}), "/lockout"),
    ] {
        let g = se.patch(target, &body);
        assert_eq!(
            (g.status(), g.body["errors"][0]["pointer"].as_str()),
            (422, Some(pointer)),
            "{body}: {}",
            g.body
        );
    }
    let g = se.request("PATCH", target, &[], b"");
    assert_eq!(g.status(), 422, "{}", g.body);
    assert!(!se._dir.0.join("run/settings.toml").exists());
    // A change is stored, answered with the CPC and published.
    let mut s = se.stream();
    s.send(&json!({"type": "subscribe", "topics": ["status"]}));
    let ServerFrame::Subscribed(_) = s.frame() else {
        panic!()
    };
    se.write("profiles/reset/mvs.toml", "");
    let g = se.patch(
        target,
        &json!({"description": "The lab's 3033", "lockout_disruptive_tasks": true,
                "activation_profile": "mvs"}),
    );
    assert_eq!(g.status(), 200, "{}", g.body);
    assert_eq!(g.body["description"], "The lab's 3033");
    assert_eq!(g.body["lockout_disruptive_tasks"], true);
    assert_eq!(g.body["activation_profile"], "mvs");
    let shown = until(&mut s, |e| e.status.clone());
    assert_eq!(shown.lockout_disruptive_tasks, Some(true));
    assert_eq!(se.cpc()["activation_profile"], "mvs");
    let file = std::fs::read_to_string(se._dir.0.join("run/settings.toml")).unwrap();
    assert!(file.contains("lockout_disruptive_tasks = true"), "{file}");
    // The lockout refuses nothing at the SE; activate takes the profile.
    let job = se.ended(&started(
        &se.post("/api/v1/cpcs/TEST/activate", &json!({"load": false})),
    ));
    assert_eq!(job["state"], "succeeded", "{job}");
    assert_eq!(
        *se.fakes.resets.lock().unwrap(),
        [("mvs".to_string(), None)]
    );
    // So does a power-on reset that names no profile.
    let job = se.ended(&started(
        &se.post("/api/v1/cpcs/TEST/power-on-reset", &Value::Null),
    ));
    assert_eq!(job["state"], "succeeded", "{job}");
    assert_eq!(se.cpc()["last_reset"]["reset_profile"], "mvs");
    assert_eq!(
        *se.fakes.resets.lock().unwrap(),
        [("mvs".to_string(), None), ("mvs".to_string(), None)]
    );
    // Only what a change gives changes; an empty description removes it.
    let g = se.patch(target, &json!({"description": ""}));
    assert_eq!(g.status(), 200, "{}", g.body);
    assert!(g.body.get("description").is_none(), "{}", g.body);
    assert_eq!(g.body["lockout_disruptive_tasks"], true);
    // A new SE of the directory has them.
    let dir = ended(se);
    let again = se_on(dir, &[], None, None);
    assert!(again.said.iter().all(|m| !m.starts_with("FE0812W")));
    let cpc = again.cpc();
    assert_eq!(cpc["lockout_disruptive_tasks"], true);
    assert_eq!(cpc["activation_profile"], "mvs");
    assert!(cpc.get("description").is_none(), "{cpc}");
    // A file that is not the settings is passed over, with a warning.
    again.write("run/settings.toml", "lockout_disruptive_tasks = \"yes\"\n");
    let dir = ended(again);
    let third = se_on(dir, &[], None, None);
    let warned: Vec<_> = third
        .said
        .iter()
        .filter(|m| m.starts_with("FE0812W "))
        .collect();
    assert_eq!(warned.len(), 1, "{:?}", third.said);
    assert!(warned[0].contains("run/settings.toml"), "{}", warned[0]);
    assert_eq!(third.cpc()["lockout_disruptive_tasks"], false);
    assert_eq!(third.cpc()["activation_profile"], "default");
}
