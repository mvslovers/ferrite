//! The SE's log and its hardware messages over a real socket (D244 Q1,
//! Q2): the operations and the requests that fail logged as FE0816I with
//! their user and request id, a GET that succeeds not; a job's messages;
//! `getLog` with `since`, `severity` and `last`; the console's lines typed
//! on the event stream; the hardware messages of the CPC's events, their
//! events, their delete and their numbers kept across the SE's restart;
//! and the log kept in memory when `logs/` cannot be written (FE0817W).

mod common;

use std::thread;
use std::time::{Duration, Instant};

use common::*;
use ferrite_control::{self as control, Event};
use ferrite_se_api::{self as api, ServerFrame};
use serde_json::{Value, json};

const LOG: &str = "/api/v1/cpcs/TEST/log";
const HARDWARE: &str = "/api/v1/cpcs/TEST/hardware-messages";

/// The log's entries for `query`, once `found` holds of them: an
/// operation is logged after its reply is written.
fn logged(se: &Se, query: &str, found: impl Fn(&[Value]) -> bool) -> Vec<Value> {
    let end = Instant::now() + Duration::from_secs(10);
    loop {
        let g = se.get(&format!("{LOG}{query}"));
        assert_eq!(g.status(), 200, "{}", g.body);
        let entries = g.body.as_array().unwrap().clone();
        if found(&entries) {
            return entries;
        }
        assert!(Instant::now() < end, "{query}: {entries:?}");
        thread::sleep(Duration::from_millis(5));
    }
}

/// The entries of the operation `text` starts.
fn operations<'a>(entries: &'a [Value], text: &str) -> Vec<&'a Value> {
    entries
        .iter()
        .filter(|e| e["id"] == "FE0816I" && e["text"].as_str().is_some_and(|t| t.starts_with(text)))
        .collect()
}

#[test]
fn the_operations_and_the_requests_that_fail_are_logged() {
    let se = se("log-operations");
    // The SE's start is logged: its listening (FE0801I).
    let start = logged(&se, "", |e| !e.is_empty());
    assert_eq!(start[0]["id"], "FE0801I", "{start:?}");
    assert!(start[0]["time"].as_str().is_some(), "{start:?}");

    // An operation: its user, its request id, its job.
    let g = se.request(
        "POST",
        "/api/v1/cpcs/TEST/power-on",
        &[(api::ACTING_USER, "oper"), (api::REQUEST_ID, "r-1")],
        b"",
    );
    assert_eq!(g.status(), 202, "{}", g.body);
    let job = g.body["id"].as_str().unwrap().to_string();
    let entries = logged(&se, "", |e| {
        !operations(e, "POST /api/v1/cpcs/TEST/power-on").is_empty()
    });
    let done = operations(&entries, "POST /api/v1/cpcs/TEST/power-on");
    assert_eq!(done.len(), 1, "{entries:?}");
    let e = done[0];
    assert_eq!(
        (&e["severity"], &e["acting_user"], &e["request_id"]),
        (&json!("I"), &json!("oper"), &json!("r-1"))
    );
    let text = e["text"].as_str().unwrap();
    assert!(text.contains(" from 127.0.0.1:"), "{text}");
    assert!(text.ends_with(&format!(": 202, job {job}")), "{text}");

    // A GET that succeeds is not logged; one that fails is, and a request
    // id that is not one, which fails it, is left out.
    assert_eq!(se.get("/api/v1/cpcs/TEST").status(), 200);
    assert_eq!(se.get("/api/v1/cpcs/NONE").status(), 404);
    let g = se.request("GET", "/api/v1/jobs", &[(api::REQUEST_ID, "not one")], b"");
    assert_eq!(g.status(), 422);
    // Each is logged by its connection's thread: in any order.
    let entries = logged(&se, "", |e| {
        ["GET /api/v1/cpcs/NONE", "GET /api/v1/jobs"]
            .iter()
            .all(|text| !operations(e, text).is_empty())
    });
    let failed = operations(&entries, "GET /api/v1/cpcs/NONE")[0];
    assert!(
        failed["text"].as_str().unwrap().ends_with(": 404"),
        "{failed}"
    );
    let failed = operations(&entries, "GET /api/v1/jobs")[0];
    assert!(
        failed["text"].as_str().unwrap().ends_with(": 422"),
        "{failed}"
    );
    assert!(failed.get("request_id").is_none(), "{failed}");
    assert!(
        operations(&entries, "GET /api/v1/cpcs/TEST ").is_empty(),
        "{entries:?}"
    );
    assert!(
        operations(&entries, "GET /api/v1/cpcs/TEST/log").is_empty(),
        "{entries:?}"
    );

    // A job's end: its messages, with the job's user and request id.
    assert_eq!(se.ended(&job)["state"], "succeeded");
    let g = se.request(
        "POST",
        "/api/v1/cpcs/TEST/power-on-reset",
        &[(api::ACTING_USER, "anna"), (api::REQUEST_ID, "r-2")],
        b"",
    );
    assert_eq!(g.status(), 202, "{}", g.body);
    let por = se.ended(g.body["id"].as_str().unwrap());
    let id = por["messages"][0]["id"].as_str().unwrap();
    let entries = logged(&se, "", |e| e.iter().any(|e| e["id"] == id));
    let ended = entries.iter().find(|e| e["id"] == id).unwrap();
    assert_eq!(
        (&ended["acting_user"], &ended["request_id"]),
        (&json!("anna"), &json!("r-2")),
        "{ended}"
    );

    // getLog's query: the severity, the last, since; 422 for what is not.
    let warned = se.request("PUT", "/api/v1/cpcs/TEST", &[], b"{}");
    assert!(warned.status() >= 400, "{}", warned.body);
    let all = logged(&se, "", |e| {
        !operations(e, "PUT /api/v1/cpcs/TEST").is_empty()
    });
    assert!(all.len() >= 5, "{all:?}");
    let last = se.get(&format!("{LOG}?last=2")).body;
    assert_eq!(last.as_array().unwrap()[..], all[all.len() - 2..], "{last}");
    let w = se.get(&format!("{LOG}?severity=W")).body;
    assert!(
        w.as_array().unwrap().iter().all(|e| e["severity"] != "I"),
        "{w}"
    );
    let since = all[all.len() - 1]["time"]
        .as_str()
        .unwrap()
        .replace('+', "%2B");
    let tail = se.get(&format!("{LOG}?since={since}")).body;
    assert_eq!(tail.as_array().unwrap().last(), all.last(), "{tail}");
    let later = se.get(&format!("{LOG}?since=2999-01-01T00:00:00Z")).body;
    assert_eq!(later, json!([]));
    for query in [
        "since=yesterday",
        "since=2026-12-15T12:00:00",
        "severity=X",
        "last=0",
    ] {
        let g = se.get(&format!("{LOG}?{query}"));
        assert_eq!(
            (g.status(), g.problem()),
            (422, Some("invalid")),
            "{query}: {}",
            g.body
        );
    }
    // The log's file: a JSON line each.
    let file = std::fs::read_to_string(se._dir.0.join("logs/se.log")).unwrap();
    for line in file.lines() {
        let m: api::Message = serde_json::from_str(line).unwrap();
        assert!(m.id.starts_with("FE"), "{line}");
    }
}

#[test]
fn a_console_line_typed_on_the_event_stream_is_logged_without_its_text() {
    let se = se("log-console");
    let mut s = se.stream();
    // No CPC: refused (409); a device that is not one: refused (422).
    for device in ["009", "XYZ"] {
        s.send(&json!({"type": "console-input", "device": device, "text": "SECRET"}));
        let ServerFrame::Error(_) = s.frame() else {
            panic!("{device}")
        };
    }
    let entries = logged(&se, "", |e| operations(e, "console-input").len() == 2);
    let typed = operations(&entries, "console-input");
    let texts: Vec<_> = typed.iter().map(|e| e["text"].as_str().unwrap()).collect();
    assert!(
        texts[0].starts_with("console-input for 009 on /api/v1/events from 127.0.0.1:"),
        "{texts:?}"
    );
    assert!(texts[0].ends_with(": refused, 409"), "{texts:?}");
    assert!(texts[1].starts_with("console-input for XYZ "), "{texts:?}");
    assert!(texts[1].ends_with(": refused, 422"), "{texts:?}");
    assert!(texts.iter().all(|t| !t.contains("SECRET")), "{texts:?}");
    // The stream's upgrade, a GET that succeeds, is not logged.
    assert!(
        operations(&entries, "GET /api/v1/events").is_empty(),
        "{entries:?}"
    );
}

/// The next hardware-message event of `s`: what it added and deleted.
fn changed(s: &mut Stream) -> (Option<api::HardwareMessage>, Option<u64>) {
    until(s, |e| {
        let c = e.hardware_message.as_ref()?;
        Some((c.added.clone(), c.deleted))
    })
}

#[test]
fn what_the_cpc_says_at_its_power_on_reset_is_the_job_s_too() {
    let se = se("reset-says");
    *se.fakes.says.lock().unwrap() = vec![
        control::Message::info(106, "device 140: a volume"),
        control::Message::error(819, "device 151: its base has changed"),
        control::Message::warning(107, "device 152: no volume"),
    ];
    let ids = |list: &Value| -> Vec<String> {
        let list = list.as_array().unwrap().iter();
        list.map(|m| m["id"].as_str().unwrap().to_string())
            .collect()
    };
    // An activation's, of a CPC without power, and a power-on reset's.
    let tasks = [
        ("activate", json!({"load": false})),
        ("power-on-reset", json!({})),
    ];
    for (n, (operation, request)) in tasks.iter().enumerate() {
        let g = se.post(&format!("/api/v1/cpcs/TEST/{operation}"), request);
        assert_eq!(g.status(), 202, "{}", g.body);
        let job = se.ended(g.body["id"].as_str().unwrap());
        assert_eq!(job["state"], "succeeded", "{job}");
        assert_eq!(ids(&job["messages"])[..2], ["FE0819E", "FE0107W"], "{job}");
        // Hardware messages as well, and each once in the log, the last
        // of them the W.
        let kept = logged(&se, "", |e| {
            e.iter().filter(|e| e["id"] == "FE0107W").count() > n
        });
        for id in ["FE0106I", "FE0819E", "FE0107W"] {
            let found = kept.iter().filter(|e| e["id"] == id).count();
            assert_eq!(found, n + 1, "{id}: {kept:?}");
        }
        assert_eq!(se.get(HARDWARE).body.as_array().unwrap().len(), 2 * (n + 1));
    }
}

#[test]
fn the_hardware_messages_are_kept_until_deleted_and_across_the_restart() {
    let se = se("hardware");
    assert_eq!(se.get(HARDWARE).body, json!([]));
    se.reset();
    let mut s = se.stream();
    s.send(&json!({"type": "subscribe", "topics": ["messages", "hardware-messages"]}));
    assert!(matches!(s.frame(), ServerFrame::Subscribed(_)));

    // A W, E or F message of the CPC is one: the message first, then the
    // hardware message; an I message is not.
    let fake = se.fakes.last();
    fake.emit(Event::Message(control::Message::info(505, "told")));
    fake.emit(Event::Message(control::Message::warning(505, "warned")));
    fake.emit(Event::Message(control::Message::error(506, "failed")));
    let first = s.event();
    assert_eq!(first.message.unwrap().id, "FE0505I");
    let next = s.event();
    assert_eq!(next.message.unwrap().id, "FE0505W");
    let (added, deleted) = changed(&mut s);
    let added = added.unwrap();
    assert_eq!(
        (added.number, added.message.id.as_str(), deleted),
        (1, "FE0505W", None)
    );
    let (added, _) = changed(&mut s);
    assert_eq!(added.unwrap().number, 2);
    let list = se.get(HARDWARE).body;
    assert_eq!(list.as_array().unwrap().len(), 2, "{list}");
    assert_eq!(
        (&list[0]["number"], &list[0]["text"]),
        (&json!(1), &json!("warned"))
    );
    assert_eq!(
        (&list[1]["number"], &list[1]["id"]),
        (&json!(2), &json!("FE0506E"))
    );
    assert_eq!(se.get("/api/v1/cpcs").body[0]["hardware_messages"], 2);

    // Deleted: an event; a number not kept is 404, one that is no number
    // 422.
    let g = se.request("DELETE", &format!("{HARDWARE}/1"), &[], b"");
    assert_eq!(g.status(), 204, "{}", g.body);
    assert_eq!(changed(&mut s), (None, Some(1)));
    let g = se.request("DELETE", &format!("{HARDWARE}/1"), &[], b"");
    assert_eq!(
        (g.status(), g.problem()),
        (404, Some("not-found")),
        "{}",
        g.body
    );
    let g = se.request("DELETE", &format!("{HARDWARE}/x"), &[], b"");
    assert_eq!(g.status(), 422, "{}", g.body);
    assert_eq!(se.get("/api/v1/cpcs").body[0]["hardware_messages"], 1);
    // The log has them all, the I message too; the delete as an operation.
    let entries = logged(&se, "", |e| !operations(e, "DELETE").is_empty());
    for id in ["FE0505I", "FE0505W", "FE0506E"] {
        assert!(entries.iter().any(|e| e["id"] == id), "{id}: {entries:?}");
    }

    // A new SE of the directory keeps them and their next number; a
    // warning of the SE itself at its start is one (FE0812W).
    let file = std::fs::read_to_string(se._dir.0.join("logs/hardware-messages.json")).unwrap();
    let stored: Value = serde_json::from_str(&file).unwrap();
    assert_eq!(stored["next"], 3, "{file}");
    se.write("run/settings.toml", "lockout_disruptive_tasks = \"yes\"\n");
    let dir = ended(se);
    let again = se_on(dir, &[], None, None);
    let list = again.get(HARDWARE).body;
    let numbers: Vec<_> = list
        .as_array()
        .unwrap()
        .iter()
        .map(|m| (m["number"].clone(), m["id"].clone()))
        .collect();
    assert_eq!(
        numbers,
        [(json!(2), json!("FE0506E")), (json!(3), json!("FE0812W"))],
        "{list}"
    );
    // The old log is read on: both SEs' start.
    let entries = logged(&again, "", |e| {
        e.iter().filter(|e| e["id"] == "FE0801I").count() == 2
    });
    assert!(entries.iter().any(|e| e["id"] == "FE0812W"), "{entries:?}");
}

#[test]
fn an_unreadable_file_of_hardware_messages_is_told_and_passed_over() {
    let dir = Scratch::new("hardware-unread");
    std::fs::create_dir_all(dir.0.join("logs")).unwrap();
    std::fs::write(dir.0.join("logs/hardware-messages.json"), "{not json").unwrap();
    let se = se_on(dir, &[], None, None);
    let list = se.get(HARDWARE).body;
    let list = list.as_array().unwrap();
    assert_eq!(list.len(), 1, "{list:?}");
    assert_eq!(
        (&list[0]["id"], &list[0]["number"]),
        (&json!("FE0818W"), &json!(1))
    );
    assert!(
        list[0]["text"]
            .as_str()
            .unwrap()
            .contains("hardware-messages.json"),
        "{list:?}"
    );
    assert!(
        se.said.iter().any(|m| m.starts_with("FE0818W ")),
        "{:?}",
        se.said
    );
}

#[test]
fn a_log_that_cannot_be_written_is_kept_in_memory() {
    let dir = Scratch::new("log-memory");
    // `logs` is a file: neither the log nor the hardware messages can be
    // written.
    std::fs::write(dir.0.join("logs"), "").unwrap();
    let se = se_on(dir, &[], None, None);
    assert_eq!(
        se.post("/api/v1/cpcs/TEST/power-on", &Value::Null).status(),
        202
    );
    // FE0817W comes through the log's thread after the write that failed,
    // so it may follow the request's entry.
    let entries = logged(&se, "", |e| {
        !operations(e, "POST").is_empty() && e.iter().any(|e| e["id"] == "FE0817W")
    });
    assert_eq!(entries[0]["id"], "FE0801I", "{entries:?}");
    let warned: Vec<_> = entries.iter().filter(|e| e["id"] == "FE0817W").collect();
    assert_eq!(warned.len(), 1, "{entries:?}");
    // FE0817W is a hardware message, kept in memory.
    let list = se.get(HARDWARE).body;
    assert_eq!(list[0]["id"], "FE0817W", "{list}");
}
