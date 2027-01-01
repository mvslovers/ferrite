//! The configuration files over a real socket (D242 step 1): cpc.toml,
//! the device map and its entries, the reset and load profiles and the
//! IOCP source, read as JSON or TOML with their ETag and written with
//! `If-Match` or `If-None-Match: *`, checked as the power-on reset and the
//! load read them, the paths they name by `MediaRef`'s rules.

mod common;

use common::*;
use serde_json::{Value, json};

const CPC: &str = "/api/v1/cpcs/TEST";

/// A write of `body` as JSON, with `precondition` (a header and its
/// value).
fn put(se: &Se, target: &str, precondition: Option<(&str, &str)>, body: &Value) -> Got {
    let headers: Vec<(&str, &str)> = precondition.into_iter().collect();
    se.request("PUT", target, &headers, &serde_json::to_vec(body).unwrap())
}

/// A write of `text` as `media`, with `precondition`.
fn put_text(se: &Se, target: &str, precondition: (&str, &str), media: &str, text: &str) -> Got {
    se.request(
        "PUT",
        target,
        &[precondition, ("Content-Type", media)],
        text.as_bytes(),
    )
}

fn delete(se: &Se, target: &str, tag: &str) -> Got {
    se.request("DELETE", target, &[("If-Match", tag)], b"")
}

fn tag(got: &Got) -> String {
    got.header("etag").expect("an ETag").to_string()
}

fn file(se: &Se, path: &str) -> Option<String> {
    std::fs::read_to_string(se._dir.0.join(path)).ok()
}

/// cpc.toml's `[diagnostics] dumps` (D247 Q6): `dumps/`, one in it or a
/// directory of the CPC's library; an absolute one, as `ferrite cpc new`
/// writes it under the storage root `dumps`, passes only unchanged, as a
/// client names no host path (D227 (3) (c)).
#[test]
fn the_dumps_directory_is_one_of_the_library() {
    let se = se("conf-dumps");
    let elsewhere = std::env::temp_dir().join("ferrite-dumps-root").join("TEST");
    let elsewhere = elsewhere.to_str().unwrap().replace('\\', "/");
    se.write(
        "cpc.toml",
        &format!(
            "name = \"TEST\"\nmodel = \"3033\"\nstorage = 1\n[diagnostics]\ndumps = \"{elsewhere}\"\n"
        ),
    );
    let target = format!("{CPC}/configuration");
    let got = se.get(&target);
    assert_eq!(got.body["diagnostics"]["dumps"], elsewhere.as_str());
    let mut etag = tag(&got);
    let mut body = got.body.clone();
    body["storage"] = json!(2);
    let got = put(&se, &target, Some(("If-Match", &etag)), &body);
    assert_eq!(got.status(), 200, "{}", got.body);
    etag = tag(&got);
    for (dumps, status) in [
        ("/tmp/other", 403),
        ("logs/x", 403),
        ("a/../b", 403),
        ("dumps", 200),
        ("dumps/old", 200),
        ("mine", 200),
    ] {
        body["diagnostics"]["dumps"] = json!(dumps);
        let got = put(&se, &target, Some(("If-Match", &etag)), &body);
        assert_eq!(got.status(), status, "{dumps}: {}", got.body);
        if status == 200 {
            etag = tag(&got);
        } else {
            assert_eq!(got.problem(), Some("outside-media-library"), "{dumps}");
        }
    }
    assert!(file(&se, "cpc.toml").unwrap().contains("dumps = \"mine\""));
}

#[test]
fn cpc_toml_as_json_and_as_toml_with_one_etag() {
    let se = se("conf-cpc");
    se.write(
        "cpc.toml",
        "# The test's CPC\nname = \"TEST\"\nmodel = \"3033\"\nstorage = 1 # MiB\n",
    );
    let json = se.get(&format!("{CPC}/configuration"));
    assert_eq!(json.status(), 200);
    assert_eq!(json.body["storage"], 1);
    assert_eq!(json.header("vary"), Some("Accept"));
    let toml = se.request(
        "GET",
        &format!("{CPC}/configuration"),
        &[("Accept", "application/toml")],
        b"",
    );
    assert_eq!(toml.header("content-type"), Some("application/toml"));
    assert!(String::from_utf8_lossy(&toml.raw).starts_with("# The test's CPC"));
    assert_eq!(tag(&json), tag(&toml));

    // No precondition, another client's version, a key no reader takes,
    // and a new name.
    let target = format!("{CPC}/configuration");
    let mut body = json.body.clone();
    body["storage"] = json!(16);
    let got = put(&se, &target, None, &body);
    assert_eq!(
        (got.status(), got.problem()),
        (428, Some("precondition-required"))
    );
    let got = put(
        &se,
        &target,
        Some(("If-Match", "\"0000000000000000\"")),
        &body,
    );
    assert_eq!((got.status(), got.problem()), (412, Some("changed")));
    let mut wrong = body.clone();
    wrong["tn3270"] = json!({ "port": "x" });
    let got = put(&se, &target, Some(("If-Match", &tag(&json))), &wrong);
    assert_eq!(got.status(), 422);
    assert_eq!(
        got.body["errors"][0]["pointer"], "/tn3270/port",
        "{}",
        got.body
    );
    let mut renamed = body.clone();
    renamed["name"] = json!("OTHER");
    let got = put(&se, &target, Some(("If-Match", &tag(&json))), &renamed);
    assert_eq!(got.status(), 422);
    assert_eq!(got.body["errors"][0]["pointer"], "/name");

    // A list of served drives that the power-on reset would refuse.
    let mut served = body.clone();
    served["device-server"] = json!({ "devices": ["54", "054"] });
    let got = put(&se, &target, Some(("If-Match", &tag(&json))), &served);
    assert_eq!(got.status(), 422);
    assert_eq!(
        got.body["errors"][0]["pointer"], "/device-server/devices",
        "{}",
        got.body
    );
    // The pointer names the place, so that the text does not.
    assert_eq!(got.body["errors"][0]["detail"], "device 054 is given twice");

    // The JSON write: the old file kept, its comments gone and said so,
    // and the reply's ETag the file's.
    let got = put(&se, &target, Some(("If-Match", &tag(&json))), &body);
    assert_eq!(got.status(), 200, "{}", got.body);
    assert_eq!(
        got.body,
        json!({ "comments_dropped": true, "kept_as": "cpc.toml.1" })
    );
    let now = se.get(&target);
    assert_eq!(now.body["storage"], 16);
    assert_eq!(tag(&got), tag(&now));
    assert!(
        file(&se, "cpc.toml.1")
            .unwrap()
            .starts_with("# The test's CPC")
    );
    assert!(!file(&se, "cpc.toml").unwrap().contains('#'));
    // The old version's write again is refused.
    let got = put(&se, &target, Some(("If-Match", &tag(&json))), &body);
    assert_eq!(got.status(), 412);

    // A TOML write is stored as sent, comments and all; its errors say
    // the line.
    let text = "name = \"TEST\" # kept\nstorage = 8\n";
    let got = put_text(
        &se,
        &target,
        ("If-Match", &tag(&now)),
        "application/toml",
        text,
    );
    assert_eq!(got.status(), 200, "{}", got.body);
    assert_eq!(got.body, json!({}));
    assert_eq!(file(&se, "cpc.toml").unwrap(), text);
    let wrong = "name = \"TEST\"\nstorage = 8\ncolour = 1\n";
    let got = put_text(
        &se,
        &target,
        ("If-Match", &tag(&got)),
        "application/toml",
        wrong,
    );
    assert_eq!(got.status(), 422);
    assert_eq!(got.body["errors"][0]["pointer"], "/colour");
    assert!(
        got.body["errors"][0]["detail"]
            .as_str()
            .unwrap()
            .starts_with("line 3")
    );
    // The backups and the temporary files are no media.
    let media = se.get(&format!("{CPC}/media"));
    assert_eq!(media.status(), 200);
    assert_eq!(media.body, json!([]), "{}", media.body);
}

#[test]
fn the_profiles_reset_and_load() {
    let se = se("conf-profiles");
    let reset = |name: &str| format!("{CPC}/profiles/reset/{name}");
    let load = |name: &str| format!("{CPC}/profiles/load/{name}");
    // `default` is a reset profile always, the activation profile.
    let list = se.get(&format!("{CPC}/profiles/reset"));
    assert_eq!(
        list.body,
        json!([{ "name": "default", "kind": "reset", "in_use": true }])
    );
    let default = se.get(&reset("default"));
    assert_eq!((default.status(), &default.body), (200, &json!({})));
    assert_eq!(se.get(&format!("{CPC}/profiles/load")).body, json!([]));
    assert_eq!(se.get(&load("ipl")).status(), 404);

    // A load profile, created, and a reset profile that loads with it.
    let ipl = json!({ "description": "MVS from 150", "address": "150" });
    let got = put(&se, &load("ipl"), Some(("If-None-Match", "*")), &ipl);
    assert_eq!(got.status(), 201, "{}", got.body);
    assert_eq!(got.body, json!({}));
    let got = put(&se, &load("ipl"), Some(("If-None-Match", "*")), &ipl);
    assert_eq!((got.status(), got.problem()), (412, Some("changed")));
    let mvs = json!({ "description": "MVS", "iocds": "A1", "load": "ipl" });
    let got = put(&se, &reset("mvs"), Some(("If-None-Match", "*")), &mvs);
    assert_eq!(got.status(), 201, "{}", got.body);
    let mvs_tag = tag(&got);
    let bad = json!({ "iocds": "A-1" });
    let got = put(&se, &reset("bad"), Some(("If-None-Match", "*")), &bad);
    assert_eq!(got.status(), 422);
    assert_eq!(got.body["errors"][0]["pointer"], "/iocds");
    let bad = json!({ "adress": "150" });
    let got = put(&se, &load("bad"), Some(("If-None-Match", "*")), &bad);
    assert_eq!(got.status(), 422);
    assert_eq!(got.body["errors"][0]["pointer"], "/adress", "{}", got.body);
    // A name that differs from one there only in case, and one the SE
    // does not take.
    let got = put(&se, &load("IPL"), Some(("If-None-Match", "*")), &ipl);
    assert_eq!(got.status(), 422);
    assert_eq!(got.body["errors"][0]["parameter"], "name");
    // Nor is it read or deleted by that name, whatever the file system.
    assert_eq!(se.get(&load("IPL")).status(), 404);
    let there = tag(&se.get(&load("ipl")));
    assert_eq!(delete(&se, &load("IPL"), &there).status(), 404);
    assert_eq!(se.get(&load("ipl")).status(), 200);
    let got = put(&se, &load(".x"), Some(("If-None-Match", "*")), &ipl);
    assert_eq!(got.status(), 422);

    // Only `<name>.toml` is a profile.
    se.write("profiles/reset/old.toml.1", "iocds = \"A0\"\n");
    se.write("profiles/reset/.ferrite-write-x.toml", "iocds = \"A0\"\n");
    let list = se.get(&format!("{CPC}/profiles/reset"));
    assert_eq!(
        list.body,
        json!([
            { "name": "default", "kind": "reset", "in_use": true },
            { "name": "mvs", "kind": "reset", "description": "MVS", "in_use": false },
        ])
    );
    let list = se.get(&format!("{CPC}/profiles/load"));
    assert_eq!(
        list.body,
        json!([{ "name": "ipl", "kind": "load", "description": "MVS from 150", "in_use": true }])
    );

    // A profile in use is not deleted, nor `default`; one that is not is.
    let ipl_tag = tag(&se.get(&load("ipl")));
    let got = delete(&se, &load("ipl"), &ipl_tag);
    assert_eq!((got.status(), got.problem()), (409, Some("in-use")));
    let got = delete(&se, &reset("default"), &tag(&default));
    assert_eq!((got.status(), got.problem()), (409, Some("in-use")));
    let got = se.request("DELETE", &reset("mvs"), &[], b"");
    assert_eq!(got.status(), 428);
    let got = delete(&se, &reset("mvs"), "\"0000000000000000\"");
    assert_eq!(got.status(), 412);
    let got = delete(&se, &reset("mvs"), &mvs_tag);
    assert_eq!(got.status(), 204);
    assert_eq!(se.get(&reset("mvs")).status(), 404);
    assert_eq!(delete(&se, &reset("mvs"), &mvs_tag).status(), 404);
    let got = delete(&se, &load("ipl"), &ipl_tag);
    assert_eq!(got.status(), 204);

    // The activation profile is in use.
    let got = put(&se, &reset("vm"), Some(("If-None-Match", "*")), &json!({}));
    assert_eq!(got.status(), 201);
    let got = se.patch(CPC, &json!({ "activation_profile": "vm" }));
    assert_eq!(got.status(), 200, "{}", got.body);
    let got = delete(&se, &reset("vm"), &tag(&se.get(&reset("vm"))));
    assert_eq!((got.status(), got.problem()), (409, Some("in-use")));

    // No image profiles without partitions.
    let image = format!("{CPC}/profiles/image");
    let one = format!("{image}/x");
    for got in [
        se.get(&image),
        se.get(&one),
        put(&se, &one, Some(("If-None-Match", "*")), &json!({})),
    ] {
        assert_eq!((got.status(), got.problem()), (422, Some("invalid")));
        assert_eq!(got.body["errors"][0]["parameter"], "kind");
    }
}

#[test]
fn a_load_profile_names_files_of_the_cpc_directory() {
    let se = se("conf-load-paths");
    let load = format!("{CPC}/profiles/load/ipl");
    for (path, status) in [
        ("/etc/passwd", 403),
        ("../x.ins", 403),
        ("run/cpc.token", 403),
        ("cpc.toml.1", 403),
        ("ipl/a\u{7}.ins", 422),
    ] {
        let got = put(
            &se,
            &load,
            Some(("If-None-Match", "*")),
            &json!({ "ldipl": path }),
        );
        assert_eq!(got.status(), status, "{path}: {}", got.body);
        assert_eq!(
            got.body["errors"][0]["pointer"]
                .as_str()
                .unwrap_or("/ldipl"),
            "/ldipl"
        );
    }
    let got = put(
        &se,
        &load,
        Some(("If-None-Match", "*")),
        &json!({ "script": "ipl.txt" }),
    );
    assert_eq!(got.status(), 201, "{}", got.body);
    // A file there differs from the new name only in case.
    se.write("IPL.INS", "x\n");
    let got = put(
        &se,
        &load,
        Some(("If-Match", &tag(&got))),
        &json!({ "ldipl": "ipl.ins" }),
    );
    assert_eq!(got.status(), 422, "{}", got.body);
    assert!(
        got.body["errors"][0]["detail"]
            .as_str()
            .unwrap()
            .contains("IPL.INS")
    );
}

#[test]
fn the_device_map_and_its_entries() {
    let se = se("conf-map");
    let map = format!("{CPC}/device-map");
    let entry = |d: &str| format!("{CPC}/device-map/{d}");
    // No emio.toml is an empty map, there to be written.
    let got = se.get(&map);
    assert_eq!((got.status(), &got.body), (200, &json!({})));
    let empty = tag(&got);
    assert_eq!(se.get(&entry("00E")).status(), 404);

    // An entry, created; the map's ETag changes with it.
    let printer = json!({ "backend": "print-file", "path": "prt/00E.txt" });
    let got = put(&se, &entry("00E"), Some(("If-None-Match", "*")), &printer);
    assert_eq!(got.status(), 201, "{}", got.body);
    assert_eq!(got.body, json!({}));
    let after = tag(&got);
    assert_ne!(after, empty);
    let got = se.get(&entry("00e"));
    assert_eq!((got.status(), &got.body), (200, &printer));
    assert_eq!(tag(&got), after);
    let got = put(&se, &entry("00E"), Some(("If-None-Match", "*")), &printer);
    assert_eq!(got.status(), 412);
    let got = put(&se, &entry("00C"), Some(("If-Match", &empty)), &printer);
    assert_eq!(got.status(), 412);

    // Paths by MediaRef's rules; a key no reader takes.
    for (path, status) in [
        ("/tmp/x", 403),
        ("logs/x", 403),
        ("a/../b", 403),
        ("con.txt", 422),
    ] {
        let body = json!({ "backend": "print-file", "path": path });
        let got = put(&se, &entry("00F"), Some(("If-Match", &after)), &body);
        assert_eq!(got.status(), status, "{path}: {}", got.body);
    }
    let body = json!({ "backend": "print-file", "path": "p", "colour": 1 });
    let got = put(&se, &entry("00F"), Some(("If-Match", &after)), &body);
    assert_eq!(got.status(), 422);
    assert_eq!(
        got.body["errors"][0]["pointer"], "/device/00F",
        "{}",
        got.body
    );
    // A shadow file of the template that is a link.
    #[cfg(unix)]
    {
        std::fs::create_dir_all(se._dir.0.join("dasd")).unwrap();
        se.write("dasd/vol.cckd", "");
        std::os::unix::fs::symlink("/tmp", se._dir.0.join("dasd/vol_3.cckd")).unwrap();
        let body =
            json!({ "backend": "ckd", "path": "dasd/vol.cckd", "shadow": "dasd/vol_*.cckd" });
        let got = put(&se, &entry("150"), Some(("If-Match", &after)), &body);
        assert_eq!(
            (got.status(), got.problem()),
            (403, Some("outside-media-library"))
        );
        let body = json!({ "backend": "ckd", "path": "dasd/vol.cckd" });
        let got = put(&se, &entry("150"), Some(("If-Match", &after)), &body);
        assert_eq!(got.status(), 201, "{}", got.body);
    }

    // The map's JSON write keeps the old file, not a medium.
    se.write(
        "emio.toml",
        "# imported\n[device.\"00C\"]\nbackend = \"card-reader\"\npath = \"/abs/deck.txt\"\n",
    );
    let got = se.get(&map);
    let imported = tag(&got);
    // An unchanged absolute path passes: the map is written back.
    let mut body = got.body.clone();
    body["device"]["00E"] = printer.clone();
    let got = put(&se, &map, Some(("If-Match", &imported)), &body);
    assert_eq!(got.status(), 200, "{}", got.body);
    assert_eq!(
        got.body,
        json!({ "comments_dropped": true, "kept_as": "emio.toml.1" })
    );
    assert!(file(&se, "emio.toml.1").unwrap().starts_with("# imported"));
    let now = tag(&got);
    // A changed one does not.
    let got = put(
        &se,
        &entry("00C"),
        Some(("If-Match", &now)),
        &json!({ "backend": "card-reader", "path": "/abs/other.txt" }),
    );
    assert_eq!(got.status(), 403);
    // An entry deleted.
    assert_eq!(
        delete(&se, &entry("00C"), "\"0000000000000000\"").status(),
        412
    );
    assert_eq!(delete(&se, &entry("00D"), &now).status(), 404);
    assert_eq!(delete(&se, &entry("00C"), &now).status(), 204);
    let got = se.get(&map);
    assert_eq!(got.body, json!({ "device": { "00E": printer } }));
    let media = se.get(&format!("{CPC}/media"));
    let shown: Vec<&str> = media
        .body
        .as_array()
        .unwrap()
        .iter()
        .map(|m| m["path"].as_str().unwrap())
        .collect();
    assert!(
        !shown
            .iter()
            .any(|p| p.starts_with("emio") || p.starts_with('.')),
        "{shown:?}"
    );
}

#[test]
fn the_iocp_source_is_text() {
    let se = se("conf-iocp");
    let source = format!("{CPC}/iocds/A1/source");
    assert_eq!(se.get(&source).status(), 404);
    let text = "ID MSG1='TEST'\n";
    let got = put_text(&se, &source, ("If-None-Match", "*"), "text/plain", text);
    assert_eq!(got.status(), 201, "{}", got.body);
    let got = se.get(&source);
    assert_eq!(got.header("content-type"), Some("text/plain"));
    assert_eq!(got.raw, text.as_bytes());
    assert_eq!(file(&se, "iocds/A1.iocp").unwrap(), text);
    // Not checked at the write; not JSON; a slot's name.
    let got = put_text(
        &se,
        &source,
        ("If-Match", &tag(&got)),
        "text/plain",
        "not IOCP\n",
    );
    assert_eq!(got.status(), 200, "{}", got.body);
    let got = put_text(
        &se,
        &source,
        ("If-Match", &tag(&got)),
        "application/json",
        "{}",
    );
    assert_eq!(got.status(), 422);
    let got = put_text(
        &se,
        &format!("{CPC}/iocds/A-0/source"),
        ("If-None-Match", "*"),
        "text/plain",
        text,
    );
    assert_eq!(got.status(), 422);
    // A slot that differs from one there only in case.
    let got = put_text(
        &se,
        &format!("{CPC}/iocds/a1/source"),
        ("If-None-Match", "*"),
        "text/plain",
        text,
    );
    assert_eq!(got.status(), 422, "{}", got.body);
    assert_eq!(got.body["errors"][0]["parameter"], "slot");
}
