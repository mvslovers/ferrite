//! No answer of the SE's names a directory of its host: every
//! operation is asked for what is there and for what is not, and neither a
//! reply, nor a job, an event or the log's entries, may hold the path of
//! the CPC directory or of the home.

mod common;

use common::*;
use ferrite_control::{Event, Message};
use ferrite_se_api::{Method, OPERATIONS, ServerFrame};
use serde_json::{Value, json};

const CPC: &str = "/api/v1/cpcs/TEST";

/// The name of the scratch directory that has the home, the CPC directory
/// and ferrite.toml in it: a part of every path of theirs.
fn host(home: &Home) -> String {
    let name = home.around().file_name().unwrap();
    name.to_str().unwrap().to_owned()
}

/// A path parameter's value that is there, and one that is not.
fn values(parameter: &str) -> (&'static str, &'static str) {
    match parameter {
        "cpc" => ("TEST", "NOSUCH"),
        "image" => ("TEST", "NOSUCH"),
        "device" => ("150", "FFF"),
        "address" => ("0", "F"),
        "set" => ("gpr", "zzz"),
        "kind" => ("reset", "zzz"),
        "name" => ("default", "nosuch"),
        "slot" => ("A0", "Z9"),
        "system" => ("mvsce", "nosuch"),
        "dump" => ("dump-001", "dump-999"),
        "part" => ("storage", "zzz"),
        _ => ("1", "99999"),
    }
}

/// The path of an operation, its parameter `other` with the value that is
/// not there.
fn path(base: &str, path: &str, other: Option<&str>) -> String {
    let parts = path.split('/').map(|part| {
        let Some(name) = part.strip_prefix('{').and_then(|p| p.strip_suffix('}')) else {
            return part.to_owned();
        };
        let (there, not) = values(name);
        if other == Some(name) { not } else { there }.to_owned()
    });
    format!("{base}{}", parts.collect::<Vec<_>>().join("/"))
}

#[test]
fn no_operations_answer_names_a_directory_of_the_host() {
    for power in [false, true] {
        ask_all(power);
    }
}

fn ask_all(power: bool) {
    // A directory for each: Windows may keep that of an SE that still runs.
    let name = if power { "paths-on" } else { "paths-off" };
    let (se, home) = se_at_home(name, |_| ());
    if power {
        se.reset();
    }
    let host = host(&home);
    let asked = std::cell::Cell::new(0);
    let ask = |method: Method, path: &str, body: &[u8]| {
        let json = [("Content-Type", "application/json")];
        let fields = if body.is_empty() { &[][..] } else { &json[..] };
        let g = se.request(method.as_str(), path, fields, body);
        let raw = String::from_utf8_lossy(&g.raw);
        assert!(!raw.contains(&host), "{} {path}: {raw}", method.as_str());
        if let Some(job) = g.body["id"].as_str().filter(|_| g.status() == 202) {
            let job = se.ended(job).to_string();
            assert!(!job.contains(&host), "{} {path}: {job}", method.as_str());
        }
        asked.set(asked.get() + 1);
    };
    for op in OPERATIONS.iter().filter(|op| !op.upgrade) {
        let takes_a_body = !matches!(op.method, Method::Get | Method::Delete);
        let there = path(op.base, op.path, None);
        for other in op.path_parameters() {
            let path = path(op.base, op.path, Some(other));
            ask(op.method, &path, if takes_a_body { b"{}" } else { b"" });
        }
        ask(op.method, &format!("{there}?no_such=1"), b"");
        for name in op.query {
            ask(op.method, &format!("{there}?{name}=%21"), b"");
        }
        ask(op.method, &there, b"");
        if takes_a_body {
            for body in [&b"{"[..], b"{}", b"{\"no_such\": 1}"] {
                ask(op.method, &there, body);
            }
        }
    }
    assert!(asked.get() > 300, "{asked:?}");
    for path in ["jobs", "cpcs/TEST/log", "cpcs/TEST/hardware-messages"] {
        ask(Method::Get, &format!("/api/v1/{path}"), b"");
    }
}

/// What names a file of the CPC directory names it from there on.
#[test]
fn a_file_of_the_cpc_directory_by_its_path_there() {
    let (se, home) = se_at_home("paths-files", |_| ());
    let host = host(&home);
    let there = se._dir.0.join("profiles/reset/nosuch.toml");
    let none = std::fs::read_to_string(there).unwrap_err();
    for task in ["activate", "power-on-reset"] {
        let g = se.post(
            &format!("{CPC}/{task}"),
            &json!({"reset_profile": "nosuch"}),
        );
        assert_eq!(g.status(), 404, "{task}: {}", g.body);
        // Windows takes either separator, and a text may have both.
        let detail = g.body["detail"].as_str().unwrap().replace('\\', "/");
        let file = "profiles/reset/nosuch.toml";
        assert_eq!(detail, format!("{file}: {none}"), "{task}");
    }

    // The log's file keeps the path, for who works on the host; what is
    // read of it, sent and kept as a job does not.
    let mut stream = se.stream();
    stream.send(&json!({"type": "subscribe", "topics": ["messages", "jobs"]}));
    assert!(matches!(stream.frame(), ServerFrame::Subscribed(_)));
    std::fs::create_dir_all(se._dir.0.join("deck.jcl")).unwrap();
    se.reset();
    let said = format!("the deck {}: gone", se._dir.0.join("deck.jcl").display());
    let said = Message::info(505, said);
    se.fakes.last().emit(Event::Message(said));
    let told = until(&mut stream, |e| {
        let text = &e.message.as_ref()?.text;
        text.starts_with("the deck ").then(|| text.clone())
    });
    assert_eq!(told, "the deck deck.jcl: gone");
    let entries = se.get(&format!("{CPC}/log")).body;
    let read = |entries: &Value| {
        let entries = entries.as_array().unwrap().iter();
        entries
            .filter_map(|m| m["text"].as_str())
            .any(|t| t == "the deck deck.jcl: gone")
    };
    assert!(read(&entries), "{entries}");
    assert!(!entries.to_string().contains(&host), "{entries}");
}
