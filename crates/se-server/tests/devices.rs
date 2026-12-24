//! The devices through the SE (D242 Q5 to Q7, step 3-1): the list and one
//! device of a CPC process of the SE's version, as it says them; a deck
//! and a tape mounted, with the `device` event, the checks of the file,
//! the device and the fit, and the CPC's refusals; the unmount, done also
//! without a tape; the offload; a disk's faults set, replaced, refused and
//! cleared; and the list and the faults of a CPC process of the version
//! before, which has the devices too.

mod common;

use std::sync::atomic::Ordering;

use common::*;
use ferrite_control::{self as control, OrderKind};
use ferrite_se_api::{EventType, ServerFrame};
use serde_json::{Value, json};

const DEVICES: &str = "/api/v1/cpcs/TEST/devices";

fn device(se: &Se, device: &str) -> Got {
    se.get(&format!("{DEVICES}/{device}"))
}

fn mount(se: &Se, device: &str, body: Value) -> Got {
    se.put(&format!("{DEVICES}/{device}/medium"), &body)
}

fn unmount(se: &Se, device: &str) -> Got {
    se.request("DELETE", &format!("{DEVICES}/{device}/medium"), &[], b"")
}

fn faults(se: &Se, device: &str) -> Got {
    se.get(&format!("{DEVICES}/{device}/faults"))
}

fn set_fault(se: &Se, device: &str, body: Value) -> Got {
    se.post(&format!("{DEVICES}/{device}/faults"), &body)
}

fn clear_faults(se: &Se, device: &str, query: &str) -> Got {
    se.request(
        "DELETE",
        &format!("{DEVICES}/{device}/faults{query}"),
        &[],
        b"",
    )
}

/// The status and the problem's type of a reply.
fn refused(g: &Got) -> (u16, Option<&str>) {
    (g.status(), g.problem())
}

/// The pointers or parameters of a 422's errors.
fn at(g: &Got) -> Vec<String> {
    g.body["errors"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| {
            e["pointer"]
                .as_str()
                .or(e["parameter"].as_str())
                .unwrap()
                .to_string()
        })
        .collect()
}

#[test]
fn the_devices_of_a_cpc_process_as_it_says_them() {
    let se = se("devices");
    // Before the power-on reset: none, and no IOCDS in use to look in.
    assert_eq!(se.get(DEVICES).body, json!([]));
    assert_eq!(refused(&device(&se, "180")), (409, Some("wrong-state")));
    se.write("tapes/t1.aws", "");
    let g = mount(&se, "180", json!({"file": {"path": "tapes/t1.aws"}}));
    assert_eq!(refused(&g), (409, Some("wrong-state")), "{}", g.body);
    assert_eq!(se.reset()["state"], "succeeded");
    let all = se.get(DEVICES);
    assert_eq!(all.status(), 200);
    assert_eq!(
        all.body,
        json!([
            {"number": "009", "type": "3215", "control_units": ["000"], "paths": ["00"],
             "attached": true, "backend": "integrated", "ready": true},
            {"number": "00C", "type": "2540R", "control_units": ["000"], "paths": ["00"],
             "attached": true, "backend": "reader", "ready": false},
            {"number": "180", "type": "3420", "control_units": ["000"], "paths": ["00"],
             "attached": true, "backend": "tape", "ready": false},
            {"number": "190", "type": "3350", "control_units": ["000"], "paths": ["00"],
             "attached": true, "backend": "ckd", "ready": true,
             "medium": {"file": {"library": "cpc", "path": "dasd/v190.cckd"},
                        "read_only": false}},
            {"number": "280", "type": "3088", "control_units": ["000"], "paths": ["00"],
             "attached": false,
             "not_attached": "no other side in emio.toml (backend ctca)", "backend": "ctca"},
        ])
    );
    assert_eq!(device(&se, "190").body, all.body[3]);
    assert_eq!(device(&se, "280").body, all.body[4]);
    assert_eq!(device(&se, "0:00C").body, all.body[1]);
    let fake = se.fakes.last();
    assert!(fake.given().contains(&OrderKind::Devices {
        device: Some(0x190)
    }));
    // A device the IOCDS does not have, in the CPC's words; another
    // channel set's.
    let g = device(&se, "1FF");
    assert_eq!(refused(&g), (404, Some("not-found")));
    assert_eq!(g.body["detail"], "device 1FF is not in the IOCDS in use");
    assert_eq!(refused(&device(&se, "1:180")), (404, Some("not-found")));
    // The connection lost: the slot's devices, as the SE knows them.
    fake.lose();
    let g = device(&se, "00C");
    assert_eq!(g.status(), 200);
    assert_eq!(g.body["type"], "2540R");
    assert!(g.body.get("ready").is_none());
}

#[test]
fn a_deck_and_a_tape_mounted_through_the_se() {
    let se = se("devices-mount");
    se.reset();
    let fake = se.fakes.last();
    let mut s = se.stream();
    s.send(&json!({"type": "subscribe", "topics": ["devices"]}));
    let ServerFrame::Subscribed(_) = s.frame() else {
        panic!()
    };
    se.write("decks/job.txt", "//JOB\n");
    let g = mount(&se, "00C", json!({"file": {"path": "decks/job.txt"}}));
    assert_eq!(g.status(), 200, "{}", g.body);
    assert_eq!(g.body["ready"], true);
    assert_eq!(
        g.body["medium"],
        json!({"file": {"library": "cpc", "path": "decks/job.txt"},
               "binary": false, "eof": true})
    );
    assert!(fake.given().contains(&OrderKind::Deck {
        device: 0x00C,
        file: "decks/job.txt".into(),
        binary: false,
        eof: true,
    }));
    let e = s.event();
    assert_eq!(e.kind, EventType::Device);
    assert_eq!(serde_json::to_value(e.device.unwrap()).unwrap(), g.body);
    // A binary deck without the End of File key.
    let g = mount(
        &se,
        "00C",
        json!({"file": {"path": "decks/job.txt"}, "binary": true, "eof": false}),
    );
    assert_eq!(g.status(), 200);
    assert_eq!(g.body["medium"]["binary"], true);
    assert_eq!(g.body["medium"]["eof"], false);
    // A tape without its write ring.
    se.write("tapes/t1.aws", "");
    let g = mount(
        &se,
        "180",
        json!({"file": {"library": "cpc", "path": "tapes/t1.aws"}, "read_only": true}),
    );
    assert_eq!(g.status(), 200, "{}", g.body);
    assert_eq!(
        g.body["medium"],
        json!({"file": {"library": "cpc", "path": "tapes/t1.aws"}, "read_only": true})
    );
    assert!(fake.given().contains(&OrderKind::Mount {
        device: 0x180,
        file: "tapes/t1.aws".into(),
        options: vec!["ro".into()],
    }));
    // The CPC refuses a second tape.
    let g = mount(&se, "180", json!({"file": {"path": "tapes/t1.aws"}}));
    assert_eq!(refused(&g), (409, Some("wrong-state")));
    assert_eq!(
        g.body["detail"],
        "a tape is mounted on 180: unmount it first"
    );
    // Off, and off again: done without a tape, with no order.
    assert_eq!(unmount(&se, "180").status(), 204);
    assert_eq!(device(&se, "180").body["ready"], false);
    assert_eq!(unmount(&se, "180").status(), 204);
    let unmounts = |f: &Fake| {
        f.given()
            .iter()
            .filter(|o| matches!(o, OrderKind::Unmount { .. }))
            .count()
    };
    assert_eq!(unmounts(&fake), 1);
    // A file another process holds locked.
    se.write("tapes/locked.aws", "");
    let g = mount(&se, "180", json!({"file": {"path": "tapes/locked.aws"}}));
    assert_eq!(refused(&g), (409, Some("in-use")), "{}", g.body);
    // The file first: by MediaRef's rules, there, a file; then the device;
    // then the fit.
    std::fs::create_dir_all(se._dir.0.join("decks/sub")).unwrap();
    for (dev, body, status, kind, pointer) in [
        (
            "00C",
            json!({"file": {"path": "decks/none.txt"}}),
            404,
            "not-found",
            None,
        ),
        (
            "00C",
            json!({"file": {"library": "host", "path": "/tmp/x.txt"}}),
            422,
            "invalid",
            Some("/file/library"),
        ),
        (
            "00C",
            json!({"file": {"path": "../x.txt"}}),
            403,
            "outside-media-library",
            None,
        ),
        (
            "00C",
            json!({"file": {"path": "decks/sub"}}),
            422,
            "invalid",
            Some("/file/path"),
        ),
        (
            "1FF",
            json!({"file": {"path": "decks/job.txt"}}),
            404,
            "not-found",
            None,
        ),
        (
            "00C",
            json!({"file": {"path": "decks/job.txt"}, "read_only": true}),
            422,
            "invalid",
            Some("/read_only"),
        ),
        (
            "180",
            json!({"file": {"path": "tapes/t1.aws"}, "binary": true}),
            422,
            "invalid",
            Some("/binary"),
        ),
        (
            "180",
            json!({"file": {"path": "tapes/t1.aws"}, "eof": false}),
            422,
            "invalid",
            Some("/eof"),
        ),
        (
            "190",
            json!({"file": {"path": "tapes/t1.aws"}}),
            422,
            "invalid",
            Some("/file"),
        ),
        (
            "009",
            json!({"file": {"path": "decks/job.txt"}}),
            422,
            "invalid",
            Some("/file"),
        ),
    ] {
        let g = mount(&se, dev, body.clone());
        assert_eq!(
            refused(&g),
            (status, Some(kind)),
            "{dev} {body}: {}",
            g.body
        );
        if let Some(p) = pointer {
            assert_eq!(at(&g), [p], "{body}");
        }
    }
    // Only a tape is unmounted.
    assert_eq!(refused(&unmount(&se, "00C")), (422, Some("invalid")));
    assert_eq!(refused(&unmount(&se, "1FF")), (404, Some("not-found")));
}

#[test]
fn the_offload_and_a_disks_faults() {
    let se = se("devices-faults");
    se.reset();
    let fake = se.fakes.last();
    let offload = |dev: &str| se.post(&format!("{DEVICES}/{dev}/offload"), &Value::Null);
    assert_eq!(offload("190").status(), 204);
    let g = offload("00C");
    assert_eq!(refused(&g), (409, Some("wrong-state")));
    assert_eq!(
        g.body["detail"],
        "offload 00C: no disk with usage counts at 00C"
    );
    assert_eq!(refused(&offload("1FF")), (404, Some("not-found")));

    assert_eq!(faults(&se, "190").body, json!([]));
    let g = faults(&se, "00C");
    assert_eq!(refused(&g), (404, Some("not-found")));
    assert_eq!(g.body["detail"], "fault 00C: no disk at 00C");
    // Set: new, then in place of the one at its place and area.
    let place = json!({"track": {"cylinder": 5, "head": 1, "record": {"place": 3}}});
    let g = set_fault(
        &se,
        "190",
        json!({"place": place, "area": "data", "kind": "correctable", "times": 2}),
    );
    assert_eq!(g.status(), 200, "{}", g.body);
    assert_eq!(
        g.body,
        json!({"place": place, "area": "data", "kind": "correctable", "times": 2,
               "at": 0, "pattern": "80"})
    );
    let g = set_fault(
        &se,
        "190",
        json!({"place": place, "area": "data", "kind": "permanent"}),
    );
    assert_eq!(g.status(), 200, "{}", g.body);
    assert_eq!(
        g.body,
        json!({"place": place, "area": "data", "kind": "permanent"})
    );
    assert!(
        fake.given().contains(&OrderKind::Fault {
            device: 0x190,
            operands: ["5", "1", "3", "data", "permanent"]
                .map(String::from)
                .to_vec(),
            by_number: true,
        })
    );
    let block = json!({"place": {"block": 7}, "area": "id", "kind": "temporary"});
    assert_eq!(set_fault(&se, "190", block.clone()).status(), 200);
    assert_eq!(
        faults(&se, "190").body,
        json!([{"place": place, "area": "data", "kind": "permanent"}, block])
    );
    // Refused: by the SE, by the drive (FE0235W), for a device without
    // faults.
    let g = set_fault(
        &se,
        "190",
        json!({"place": {"block": 7}, "area": "id", "kind": "temporary", "times": 0}),
    );
    assert_eq!(refused(&g), (422, Some("invalid")));
    assert_eq!(at(&g), ["/times"]);
    let g = set_fault(
        &se,
        "190",
        json!({"place": {"track": {"cylinder": 600, "head": 0}}, "area": "ha",
               "kind": "permanent"}),
    );
    assert_eq!(refused(&g), (422, Some("invalid")), "{}", g.body);
    assert_eq!(at(&g), [""]);
    assert_eq!(
        g.body["errors"][0]["detail"],
        "fault 190: cylinder 600 head 0 is outside the drive (555 cylinders of 30 heads)"
    );
    assert_eq!(
        refused(&set_fault(&se, "00C", block.clone())),
        (404, Some("not-found"))
    );
    // Cleared: at a place with none, at a place, refused, all.
    assert_eq!(clear_faults(&se, "190", "?place=9%200").status(), 204);
    assert_eq!(faults(&se, "190").body.as_array().unwrap().len(), 2);
    assert_eq!(clear_faults(&se, "190", "?place=5%201").status(), 204);
    assert_eq!(faults(&se, "190").body, json!([block]));
    let g = clear_faults(&se, "190", "?place=x");
    assert_eq!(refused(&g), (422, Some("invalid")));
    assert_eq!(at(&g), ["place"]);
    assert_eq!(clear_faults(&se, "190", "").status(), 204);
    assert_eq!(faults(&se, "190").body, json!([]));
    assert_eq!(
        refused(&clear_faults(&se, "00C", "")),
        (404, Some("not-found"))
    );
    assert!(fake.given().contains(&OrderKind::Fault {
        device: 0x190,
        operands: vec!["clear".into()],
        by_number: true,
    }));
    // Without a CPC process: 409.
    let se = se_with("devices-faults-none", &[], None);
    assert_eq!(refused(&faults(&se, "190")), (409, Some("wrong-state")));
}

#[test]
fn the_devices_of_a_cpc_process_of_the_version_before() {
    // Version 3 brought the devices (D242); the version before the SE's
    // has them too, so its list and its faults are the CPC's.
    let se = se("devices-v3");
    se.fakes
        .protocol
        .store(control::VERSION - 1, Ordering::SeqCst);
    assert_eq!(se.reset()["state"], "succeeded");
    assert_eq!(se.cpc()["cpc_protocol"], json!(control::VERSION - 1));
    let all = se.get(DEVICES);
    assert_eq!(all.status(), 200, "{}", all.body);
    let all = all.body.as_array().unwrap().clone();
    assert_eq!(all.len(), 5);
    assert_eq!(all[3]["number"], "190");
    assert_eq!(all[3]["ready"], true);
    assert_eq!(device(&se, "190").body, all[3]);
    let fake = se.fakes.last();
    assert!(fake.given().contains(&OrderKind::Devices { device: None }));
    let g = faults(&se, "190");
    assert_eq!(g.status(), 200, "{}", g.body);
    assert_eq!(g.body, json!([]));
}
