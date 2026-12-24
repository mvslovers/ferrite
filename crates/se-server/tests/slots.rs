//! The IOCDS slots over a real socket (D242 step 2): the listing, a slot
//! with its ETag, its write protection in the SE's settings, the erase of
//! its IOCDS, buildIocds as a job (with `check` writing nothing), the
//! IOCDS and the report as stored, and the SE's rule for the slot at a
//! power-on reset (D242 Q4): built first where it has its source alone,
//! FE0813W for a changed source, refused where it cannot be used.

mod common;

use common::*;
use serde_json::{Value, json};

const IOCDS: &str = "/api/v1/cpcs/TEST/iocds";

fn tag(got: &Got) -> String {
    got.header("etag").expect("an ETag").to_string()
}

fn file(se: &Se, path: &str) -> Option<String> {
    std::fs::read_to_string(se._dir.0.join(path)).ok()
}

fn patch(se: &Se, slot: &str, tag: Option<&str>, body: &Value) -> Got {
    let headers: Vec<(&str, &str)> = tag.map(|t| ("If-Match", t)).into_iter().collect();
    se.request(
        "PATCH",
        &format!("{IOCDS}/{slot}"),
        &headers,
        &serde_json::to_vec(body).unwrap(),
    )
}

fn erase(se: &Se, slot: &str, tag: Option<&str>) -> Got {
    let headers: Vec<(&str, &str)> = tag.map(|t| ("If-Match", t)).into_iter().collect();
    se.request("DELETE", &format!("{IOCDS}/{slot}"), &headers, b"")
}

/// A build of `slot`, `check` or not, which must be accepted: its job
/// as ended.
fn build(se: &Se, slot: &str, check: bool) -> Value {
    let got = se.post(&format!("{IOCDS}/{slot}/build"), &json!({ "check": check }));
    assert_eq!(got.status(), 202, "{}", got.body);
    assert_eq!(got.body["operation"], "buildIocds");
    assert_eq!(got.body["target"], format!("{IOCDS}/{slot}"));
    se.ended(got.body["id"].as_str().unwrap())
}

/// A job's messages' identifiers.
fn ids(job: &Value) -> Vec<String> {
    job["messages"]
        .as_array()
        .map(|said| {
            said.iter()
                .filter_map(|m| m["id"].as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default()
}

/// A power-on reset, with `iocds` where it names a slot: its job as
/// ended.
fn reset(se: &Se, iocds: Option<&str>) -> Value {
    let body = iocds.map_or(Value::Null, |slot| json!({ "iocds": slot }));
    let por = se.post("/api/v1/cpcs/TEST/power-on-reset", &body);
    assert_eq!(por.status(), 202, "{}", por.body);
    se.ended(por.body["id"].as_str().unwrap())
}

#[test]
fn the_slots_are_listed() {
    let se = se("slots-list");
    se.write("iocds/b7.iocp", SOURCE);
    let list = se.get(IOCDS);
    assert_eq!(list.status(), 200);
    let names: Vec<&str> = list
        .body
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s["slot"].as_str().unwrap())
        .collect();
    assert_eq!(names, ["A0", "A1", "A2", "A3", "b7"]);
    let a0 = &list.body[0];
    assert_eq!(a0["name"], "ECHO EXA", "{a0}");
    assert_eq!(a0["active"], false);
    assert_eq!(a0["write_protected"], false);
    assert_eq!(a0["current"], true);
    assert_eq!(a0["built"], "2025-12-12T09:30:00Z");
    assert!(a0["source_checksum"].is_string(), "{a0}");
    // A slot without an IOCDS has none of its members, and a source
    // alone is not yet current with anything.
    for empty in [&list.body[1], &list.body[4]] {
        for member in ["name", "built", "source_checksum", "current", "unusable"] {
            assert!(empty.get(member).is_none(), "{empty}");
        }
    }
    let one = se.get(&format!("{IOCDS}/A0"));
    assert_eq!(one.status(), 200);
    assert_eq!(&one.body, a0);
    assert!(one.header("etag").is_some());
    // No such slot; no slot's name; a slot's name that differs from a
    // file's there only in case.
    assert_eq!(se.get(&format!("{IOCDS}/C9")).problem(), Some("not-found"));
    for bad in ["TOOLONGNAME", "a0", "B7"] {
        let got = se.get(&format!("{IOCDS}/{bad}"));
        assert_eq!(got.status(), 422, "{bad}: {}", got.body);
        assert_eq!(got.body["errors"][0]["parameter"], "slot", "{}", got.body);
    }
    // An IOCDS edited by hand is told.
    let text = file(&se, "iocds/A0.iocds").unwrap();
    se.write("iocds/A0.iocds", &text.replace("ECHO EXA", "ECHO EXB"));
    let a0 = se.get(&format!("{IOCDS}/A0")).body;
    assert!(
        a0["unusable"]
            .as_str()
            .unwrap()
            .starts_with("FE0118E IOCDS A0 not used: "),
        "{a0}"
    );
    assert!(a0.get("built").is_none(), "{a0}");
}

#[test]
fn a_slot_s_write_protection() {
    let se = se("slots-protect");
    let a1 = se.get(&format!("{IOCDS}/A1"));
    let first = tag(&a1);
    let on = json!({ "write_protected": true });
    assert_eq!(
        patch(&se, "A1", None, &on).problem(),
        Some("precondition-required")
    );
    assert_eq!(
        patch(&se, "A1", Some("\"other\""), &on).problem(),
        Some("changed")
    );
    assert_eq!(patch(&se, "C9", Some(&first), &on).status(), 404);
    let got = patch(&se, "A1", Some(&first), &on);
    assert_eq!(got.status(), 200, "{}", got.body);
    assert_eq!(got.body["write_protected"], true);
    let second = tag(&got);
    assert_ne!(second, first);
    assert_eq!(tag(&se.get(&format!("{IOCDS}/A1"))), second);
    let settings = file(&se, "run/settings.toml").unwrap();
    assert!(
        settings.contains("[iocds]\nwrite_protected = [\"A1\"]"),
        "{settings}"
    );
    // A protected slot is not built, but checked; its IOCDS is not
    // erased.
    se.write("iocds/A1.iocp", SOURCE);
    let got = se.post(&format!("{IOCDS}/A1/build"), &Value::Null);
    assert_eq!(got.problem(), Some("write-protected"), "{}", got.body);
    let job = build(&se, "A1", true);
    assert_eq!(job["state"], "succeeded", "{job}");
    assert_eq!(job["result"]["return_code"], 0, "{job}");
    let report = job["result"]["report"].as_str().unwrap();
    assert!(report.contains("I/O DEVICE REPORT"), "{report}");
    assert!(file(&se, "iocds/A1.iocds").is_none());
    assert!(file(&se, "iocds/A1.report").is_none());
    let now = tag(&se.get(&format!("{IOCDS}/A1")));
    assert_eq!(
        erase(&se, "A1", Some(&now)).problem(),
        Some("write-protected")
    );
    // A protected slot is listed though nothing else names it.
    let got = patch(&se, "A2", Some(&tag(&se.get(&format!("{IOCDS}/A2")))), &on);
    assert_eq!(got.status(), 200);
    std::fs::remove_file(se._dir.0.join("iocds/A1.iocp")).unwrap();
    let got = patch(&se, "A1", Some(&now), &json!({ "write_protected": false }));
    assert_eq!(got.body["write_protected"], false, "{}", got.body);
    let settings = file(&se, "run/settings.toml").unwrap();
    assert!(
        settings.contains("[iocds]\nwrite_protected = [\"A2\"]"),
        "{settings}"
    );
    let got = patch(
        &se,
        "A2",
        Some(&tag(&se.get(&format!("{IOCDS}/A2")))),
        &json!({}),
    );
    assert_eq!(got.body["write_protected"], true, "{}", got.body);
    let got = patch(
        &se,
        "A2",
        Some(&tag(&got)),
        &json!({ "write_protected": false }),
    );
    assert_eq!(got.status(), 200);
    let settings = file(&se, "run/settings.toml").unwrap();
    assert!(!settings.contains("[iocds]"), "{settings}");
}

#[test]
fn a_slot_s_build_its_iocds_and_its_report() {
    let se = se("slots-build");
    let got = se.post(&format!("{IOCDS}/A1/build"), &Value::Null);
    assert_eq!(got.problem(), Some("not-found"), "{}", got.body);
    for kind in ["data", "report"] {
        let got = se.get(&format!("{IOCDS}/A1/{kind}"));
        assert_eq!(got.problem(), Some("not-found"), "{}", got.body);
    }
    se.write("iocds/A1.iocp", SOURCE);
    let job = build(&se, "A1", false);
    assert_eq!(job["state"], "succeeded", "{job}");
    assert_eq!(job["result"], json!({ "return_code": 0 }));
    assert_eq!(ids(&job), ["FE0814I"]);
    let a1 = se.get(&format!("{IOCDS}/A1")).body;
    assert_eq!(a1["current"], true, "{a1}");
    assert_eq!(a1["name"], "ECHO EXA", "{a1}");
    let data = se.get(&format!("{IOCDS}/A1/data"));
    assert_eq!(data.header("content-type"), Some("application/toml"));
    let text = String::from_utf8(data.raw).unwrap();
    assert!(
        text.starts_with("# IOCDS A1, built by ferrite iocp"),
        "{text}"
    );
    assert_eq!(Some(text), file(&se, "iocds/A1.iocds"));
    let report = se.get(&format!("{IOCDS}/A1/report"));
    assert_eq!(report.status(), 200);
    assert!(
        report
            .header("content-type")
            .unwrap()
            .starts_with("text/plain"),
        "{:?}",
        report.header("content-type")
    );
    let text = String::from_utf8(report.raw).unwrap();
    assert!(text.contains("I/O DEVICE REPORT"), "{text}");
    // A changed source.
    se.write("iocds/A1.iocp", &format!("{SOURCE}* changed\n"));
    assert_eq!(se.get(&format!("{IOCDS}/A1")).body["current"], false);
    // A source with errors: not built, the slot as it was.
    se.write("iocds/A2.iocp", "* only a comment\n");
    let job = build(&se, "A2", false);
    assert_eq!(job["state"], "failed", "{job}");
    assert_eq!(job["error"]["message_id"], "FE0815E", "{job}");
    assert_eq!(job["result"], json!({ "return_code": 8 }));
    assert!(ids(&job).iter().all(|id| id == "FE0815E"), "{job}");
    // "no statements" is a check after all input: no source line.
    assert!(
        job["messages"]
            .as_array()
            .unwrap()
            .iter()
            .all(|m| m.get("line").is_none()),
        "{job}"
    );
    assert!(file(&se, "iocds/A2.iocds").is_none());
    assert!(file(&se, "iocds/A2.report").is_none());
    // A message about a statement names its source line, from 1.
    let bogus = SOURCE.lines().count() + 1;
    se.write("iocds/A3.iocp", &format!("{SOURCE}         BOGUS X\n"));
    let job = build(&se, "A3", false);
    assert_eq!(job["state"], "failed", "{job}");
    assert!(
        job["messages"]
            .as_array()
            .unwrap()
            .iter()
            .any(|m| m["id"] == "FE0815E" && m["line"] == bogus),
        "{job}"
    );
    // The erase keeps the source; a slot without an IOCDS and a report
    // has nothing to erase.
    let a1 = tag(&se.get(&format!("{IOCDS}/A1")));
    assert_eq!(
        erase(&se, "A1", None).problem(),
        Some("precondition-required")
    );
    assert_eq!(
        erase(&se, "A1", Some("\"other\"")).problem(),
        Some("changed")
    );
    assert_eq!(erase(&se, "A1", Some(&a1)).status(), 204);
    assert!(file(&se, "iocds/A1.iocds").is_none());
    assert!(file(&se, "iocds/A1.report").is_none());
    assert!(file(&se, "iocds/A1.iocp").is_some());
    let a1 = tag(&se.get(&format!("{IOCDS}/A1")));
    assert_eq!(erase(&se, "A1", Some(&a1)).problem(), Some("not-found"));
}

#[test]
fn the_slot_at_a_power_on_reset() {
    let se = se("slots-reset");
    assert_eq!(
        se.post("/api/v1/cpcs/TEST/power-on", &Value::Null).status(),
        202
    );
    // A changed source: the IOCDS as built, said.
    se.write("iocds/A0.iocp", &format!("{SOURCE}* changed\n"));
    let job = reset(&se, None);
    assert_eq!(job["state"], "succeeded", "{job}");
    assert_eq!(ids(&job)[0], "FE0813W", "{job}");
    let text = job["messages"][0]["text"].as_str().unwrap();
    assert!(text.contains("(ferritectl iocds TEST build A0)"), "{text}");
    let a0 = se.get(&format!("{IOCDS}/A0"));
    assert_eq!(a0.body["active"], true);
    assert_eq!(a0.body["current"], false);
    assert_eq!(
        erase(&se, "A0", Some(&tag(&a0))).problem(),
        Some("wrong-state")
    );
    let state = se.state();
    let starts = || se.fakes.starts.load(std::sync::atomic::Ordering::SeqCst);
    let before = starts();
    // A slot that cannot be used leaves the CPC as it is: with neither
    // file (refused before the job), with an IOCDS without a header and
    // no source, without an IOCDS and protected, edited by hand.
    let por = se.post(
        "/api/v1/cpcs/TEST/power-on-reset",
        &json!({ "iocds": "A3" }),
    );
    assert_eq!(por.problem(), Some("not-found"), "{}", por.body);
    se.write("iocds/A3.iocds", "# an IOCDS of before D223\n");
    let a3 = reset(&se, Some("A3"));
    assert_eq!(a3["state"], "failed", "{a3}");
    let detail = a3["error"]["detail"].as_str().unwrap();
    assert!(detail.contains("no source iocds/A3.iocp"), "{detail}");
    se.write("iocds/A2.iocp", SOURCE);
    let a2 = se.get(&format!("{IOCDS}/A2"));
    let on = json!({ "write_protected": true });
    assert_eq!(patch(&se, "A2", Some(&tag(&a2)), &on).status(), 200);
    let a2 = reset(&se, Some("A2"));
    assert_eq!(a2["state"], "failed", "{a2}");
    let detail = a2["error"]["detail"].as_str().unwrap();
    assert!(detail.contains("write-protected"), "{detail}");
    let text = file(&se, "iocds/A0.iocds").unwrap();
    se.write("iocds/A0.iocds", &text.replace("ECHO EXA", "ECHO EXB"));
    let a0 = reset(&se, None);
    assert_eq!(a0["state"], "failed", "{a0}");
    let detail = a0["error"]["detail"].as_str().unwrap();
    assert!(
        detail.starts_with("FE0118E IOCDS A0 not used: "),
        "{detail}"
    );
    assert_eq!(starts(), before);
    assert_eq!(se.state(), state);
    assert_eq!(se.cpc()["last_reset"]["iocds"], "A0");
    // An empty slot with its source is built first.
    se.write("iocds/A0.iocds", &text);
    se.write("iocds/A3.iocp", SOURCE);
    let a3 = reset(&se, Some("A3"));
    assert_eq!(a3["state"], "succeeded", "{a3}");
    assert!(ids(&a3).contains(&"FE0814I".to_string()), "{a3}");
    assert!(file(&se, "iocds/A3.iocds").is_some());
    assert_eq!(starts(), before + 1);
    assert_eq!(se.get(&format!("{IOCDS}/A0")).body["active"], false);
    assert_eq!(se.get(&format!("{IOCDS}/A3")).body["active"], true);
}
