//! The CPC's images as its directory has them (D247 step 5a): the CPC's
//! own image, one put on, named as `images/` names it, and one on
//! storage that is not there; the devices with their image; and the
//! entries of the device map that name one, checked where `addImage`
//! writes their paths. The storage that is not there and the base behind a
//! link are Unix's, whose links need no privilege.

mod common;

use common::*;
use ferrite_control::OrderKind;
use ferrite_se_api::{EventType, ServerFrame};
use serde_json::{Value, json};

const CPC: &str = "/api/v1/cpcs/TEST";
const IMAGES: &str = "/api/v1/cpcs/TEST/images";
const MAP: &str = "/api/v1/cpcs/TEST/device-map";

/// What `ferrite image new` writes as MVS1's `image.toml`.
const RECORD: &str = "image = \"MVS1\"\nsystem = \"mvs38j\"\ntitle = \"MVS 3.8J\"\n\
    version = \"1.2.3\"\narchive_sha256 = \"00\"\ntemplate = \"3033\"\nferrite = \"0.0.0\"\n";

/// The volume 150 of MVS1 as its system's entry has it.
const VOLUME: &str = "[device.\"150\"]\nimage = \"MVS1\"\nbackend = \"ckd\"\n\
    path = \"../../media/mvs38j-1.2.3/res.cckd\"\nreadonly = true\n\
    shadow = \"images/MVS1/dasd/res_*.cckd\"\n";

/// An SE of a CPC with the image MVS1, its volume 150 and the volume's
/// base in the shared library.
fn se_of_mvs1(name: &str) -> (Se, Home) {
    se_at_home(name, |dir| {
        std::fs::create_dir_all(dir.join("images/MVS1/dasd")).unwrap();
        std::fs::write(dir.join("images/MVS1/image.toml"), RECORD).unwrap();
        std::fs::write(dir.join("emio.toml"), VOLUME).unwrap();
        let bases = dir.join("../../media/mvs38j-1.2.3");
        std::fs::create_dir_all(&bases).unwrap();
        for file in ["res.cckd", "work.cckd"] {
            std::fs::write(bases.join(file), "").unwrap();
        }
    })
}

/// The status and the problem's type of a reply.
fn refused(g: &Got) -> (u16, Option<&str>) {
    (g.status(), g.problem())
}

fn detail(g: &Got) -> &str {
    g.body["detail"].as_str().unwrap_or_default()
}

fn tag(got: &Got) -> String {
    got.header("etag").expect("an ETag").to_string()
}

/// Writes `entry` as the device map's of `device`.
fn put_entry(se: &Se, device: &str, entry: &Value) -> Got {
    let tag = tag(&se.get(MAP));
    se.request(
        "PUT",
        &format!("{MAP}/{device}"),
        &[("If-Match", &tag)],
        &serde_json::to_vec(entry).unwrap(),
    )
}

/// The one error's pointer of a 422.
fn pointer(g: &Got) -> &str {
    assert_eq!(g.status(), 422, "{}", g.body);
    g.body["errors"][0]["pointer"].as_str().unwrap()
}

/// How often the SE's log has FE0842W.
#[cfg(unix)]
fn unavailable_told(se: &Se) -> usize {
    let log = se.get("/api/v1/cpcs/TEST/log");
    assert_eq!(log.status(), 200, "{}", log.body);
    log.raw
        .windows(b"FE0842W".len())
        .filter(|w| w == b"FE0842W")
        .count()
}

#[test]
fn the_cpcs_own_image() {
    let se = se("images-own");
    let all = se.get(IMAGES).body;
    assert_eq!(all.as_array().unwrap().len(), 1);
    assert_eq!(all[0]["name"], "TEST");
    assert!(all[0].get("system").is_none() && all[0].get("unavailable").is_none());
    // Its name in any case; the reply has the image's own.
    let g = se.get(&format!("{IMAGES}/test"));
    assert_eq!((g.status(), &g.body["name"]), (200, &json!("TEST")));
    let g = se.get(&format!("{IMAGES}/MVS1"));
    assert_eq!(refused(&g), (404, Some("not-found")));
}

#[test]
fn an_image_put_on_has_its_name_and_its_system() {
    let (se, _home) = se_of_mvs1("images-one");
    let all = se.get(IMAGES).body;
    assert_eq!(all.as_array().unwrap().len(), 1, "{all}");
    let image = &all[0];
    assert_eq!(
        (&image["name"], &image["system"], &image["version"]),
        (&json!("MVS1"), &json!("mvs38j"), &json!("1.2.3"))
    );
    assert_eq!(se.cpc()["images"][0]["name"], "MVS1");
    // The CPC's name is no image's any longer.
    let g = se.get(&format!("{IMAGES}/TEST"));
    assert_eq!(refused(&g), (404, Some("not-found")));

    assert_eq!(se.reset()["state"], "succeeded");
    let g = se.get(&format!("{IMAGES}/mvs1/cpus"));
    assert_eq!((g.status(), g.body.as_array().unwrap().len()), (200, 1));
    // The jobs' targets and the paths the SE makes name it.
    let g = se.post(&format!("{IMAGES}/MVS1/dumps"), &Value::Null);
    assert_eq!(g.status(), 202, "{}", g.body);
    assert_eq!(g.body["target"], format!("{IMAGES}/MVS1/dumps"));
    se.ended(g.body["id"].as_str().unwrap());
    let g = se.post(
        &format!("{IMAGES}/mvs1/compares"),
        &json!({"kind": "instruction", "address": "1000"}),
    );
    assert_eq!(g.status(), 201, "{}", g.body);
    assert_eq!(
        g.header("location"),
        Some(format!("{IMAGES}/MVS1/compares/1").as_str())
    );
    se.write("profiles/load/default.toml", "address = \"180\"\n");
    let g = se.post(&format!("{IMAGES}/MVS1/load"), &Value::Null);
    assert_eq!(g.status(), 202, "{}", g.body);
    assert_eq!(g.body["target"], format!("{IMAGES}/MVS1"));
    se.ended(g.body["id"].as_str().unwrap());
}

/// The operations of the document that answer with an image's state
/// (`responses/ImageState`).
fn answering_with_an_image() -> Vec<&'static str> {
    let mut id = "";
    let mut out = Vec::new();
    for l in include_str!("../../../docs/se-api/openapi.yaml").lines() {
        if let Some(name) = l.trim().strip_prefix("operationId: ") {
            id = name;
        } else if l.contains("components/responses/ImageState") {
            out.push(id);
        }
    }
    out.sort_unstable();
    out
}

/// Every operation that answers with the image names it, with its system
/// and version: one put on and the CPC's own.
#[test]
fn every_answer_with_an_image_names_it() {
    let orders = [
        ("stop", "stop", Value::Null),
        ("storeStatus", "store-status", Value::Null),
        ("setRate", "rate", json!({"rate": "process"})),
        ("start", "start", Value::Null),
        ("interrupt", "interrupt", Value::Null),
        ("restart", "restart", Value::Null),
        ("reset", "reset", json!({"type": "normal"})),
        ("checkstop", "checkstop", Value::Null),
    ];
    let mut tried: Vec<_> = orders.iter().map(|(id, ..)| *id).collect();
    tried.sort_unstable();
    assert_eq!(tried, answering_with_an_image());

    let put_on = se_of_mvs1("images-answers");
    let own = se_at_home("images-answers-own", |_| {});
    for ((se, _home), name, system, version) in [
        (put_on, "MVS1", json!("mvs38j"), json!("1.2.3")),
        (own, "TEST", Value::Null, Value::Null),
    ] {
        assert_eq!(se.reset()["state"], "succeeded");
        let named = |image: &Value, what: &str| {
            assert_eq!(
                (&image["name"], &image["system"], &image["version"]),
                (&json!(name), &system, &version),
                "{what}: {image}"
            );
        };
        named(&se.cpc()["images"][0], "getCpc");
        named(&se.get(IMAGES).body[0], "listImages");
        named(&se.get(&format!("{IMAGES}/{name}")).body, "getImage");
        for (id, path, body) in &orders {
            let method = if *id == "setRate" { "PUT" } else { "POST" };
            let sent = match body {
                Value::Null => Vec::new(),
                body => serde_json::to_vec(body).unwrap(),
            };
            let g = se.request(method, &format!("{IMAGES}/{name}/{path}"), &[], &sent);
            assert_eq!(g.status(), 200, "{id}: {}", g.body);
            named(&g.body, id);
            assert_eq!(g.body["cpus"].as_array().unwrap().len(), 1, "{id}");
        }
    }
}

/// A CPC of a template, before a system is put on it: its own image, which
/// has its CPUs and is loaded as any other, until `images/` has one, and
/// again once that is off.
#[test]
fn a_cpc_with_no_system_put_on() {
    let (se, _home) = se_at_home("images-none", |dir| {
        std::fs::create_dir_all(dir.join("images")).unwrap();
    });
    let all = se.get(IMAGES).body;
    assert_eq!(all.as_array().unwrap().len(), 1, "{all}");
    assert_eq!(all[0]["name"], "TEST");
    assert!(all[0].get("system").is_none(), "{all}");
    // It has no load profile yet: refused with what to do.
    let g = se.post(&format!("{CPC}/activate"), &Value::Null);
    assert_eq!(refused(&g), (404, Some("not-found")), "{}", g.body);
    for said in [
        "no load profile default",
        "without a load",
        "profiles/load/default.toml",
    ] {
        assert!(detail(&g).contains(said), "{}", g.body);
    }
    assert!(!detail(&g).contains("cpcs"), "{}", g.body);
    se.write("profiles/load/IPL.toml", "address = \"180\"\n");
    let g = se.post(&format!("{CPC}/activate"), &json!({"load": "IPL"}));
    assert_eq!(g.status(), 202, "{}", g.body);
    assert_eq!(
        se.ended(g.body["id"].as_str().unwrap())["state"],
        "succeeded"
    );
    let own = se.get(&format!("{IMAGES}/TEST")).body;
    assert_eq!(own["cpus"].as_array().unwrap().len(), 1, "{own}");
    assert_eq!(own["loaded_from"], "IPL", "{own}");

    se.write("images/MVS1/image.toml", RECORD);
    let all = se.get(IMAGES).body;
    assert_eq!(all.as_array().unwrap().len(), 1, "{all}");
    assert_eq!(all[0]["name"], "MVS1");
    std::fs::remove_dir_all(se._dir.0.join("images/MVS1")).unwrap();
    assert_eq!(se.get(IMAGES).body[0]["name"], "TEST");
}

/// An image whose directory is a link to storage that is not there: shown
/// with why, none of its operations, no power-on reset, told once; and
/// back when its storage is.
#[cfg(unix)]
#[test]
fn an_image_on_storage_that_is_not_there() {
    let (se, home) = se_at_home("images-away", |dir| {
        std::fs::create_dir_all(dir.join("images")).unwrap();
        std::os::unix::fs::symlink(dir.join("../../disk/MVS1"), dir.join("images/MVS1")).unwrap();
    });
    let image = format!("{IMAGES}/MVS1");
    // Told at the SE's start, and not at each look.
    assert!(
        se.said.iter().any(|m| m.contains("FE0842W")),
        "{:?}",
        se.said
    );
    for _ in 0..3 {
        let all = se.get(IMAGES).body;
        let why = all[0]["unavailable"].as_str().unwrap();
        assert!(why.starts_with("a link to ../../disk/MVS1: "), "{why}");
        assert_eq!(all[0]["state"], "not-activated");
        assert_eq!(all[0]["cpus"], json!([]));
    }
    assert_eq!(unavailable_told(&se), 1);
    assert_eq!(se.get(&image).status(), 200);
    let g = se.post(&format!("{image}/stop"), &Value::Null);
    assert_eq!(refused(&g), (409, Some("wrong-state")), "{}", g.body);
    assert!(detail(&g).contains("MVS1"), "{}", g.body);
    se.post(&format!("{CPC}/power-on"), &Value::Null);
    let g = se.post(&format!("{CPC}/power-on-reset"), &Value::Null);
    assert_eq!(refused(&g), (409, Some("wrong-state")), "{}", g.body);
    let g = se.post(&format!("{CPC}/activate"), &json!({"load": false}));
    assert_eq!(refused(&g), (409, Some("wrong-state")), "{}", g.body);
    assert_eq!(se.cpc()["busy_job"], Value::Null);

    // The storage is back.
    let disk = home.0.join("disk/MVS1");
    std::fs::create_dir_all(&disk).unwrap();
    std::fs::write(disk.join("image.toml"), RECORD).unwrap();
    let g = se.get(&image);
    assert_eq!(g.body["system"], "mvs38j", "{}", g.body);
    assert!(g.body.get("unavailable").is_none(), "{}", g.body);
    let g = se.post(&format!("{CPC}/power-on-reset"), &Value::Null);
    assert_eq!(g.status(), 202, "{}", g.body);
    let job = se.ended(g.body["id"].as_str().unwrap());
    assert_eq!(job["state"], "succeeded", "{job}");

    // It goes under a CPC that runs, which keeps its CPUs and its
    // operations, and is told again.
    std::fs::rename(&disk, home.0.join("elsewhere")).unwrap();
    // An operation on it does not look at its storage, which may not
    // answer.
    let g = se.post(&format!("{image}/stop"), &Value::Null);
    assert!(g.status() < 300, "{} {}", g.status(), g.body);
    assert_eq!(unavailable_told(&se), 1);
    let g = se.get(&image);
    assert!(g.body["unavailable"].is_string(), "{}", g.body);
    assert_eq!(g.body["cpus"].as_array().unwrap().len(), 1);
    assert_eq!(unavailable_told(&se), 2);
    let g = se.post(&format!("{image}/stop"), &Value::Null);
    assert!(g.status() < 300, "{} {}", g.status(), g.body);
    let g = se.post(&format!("{CPC}/power-on-reset"), &Value::Null);
    assert_eq!(refused(&g), (409, Some("wrong-state")), "{}", g.body);
}

#[test]
fn the_rate_events_name_the_image() {
    let (se, _home) = se_of_mvs1("images-rate");
    assert_eq!(se.reset()["state"], "succeeded");
    se.fakes
        .last()
        .counting
        .store(true, std::sync::atomic::Ordering::SeqCst);
    let mut s = se.stream();
    s.send(&json!({"type": "subscribe", "topics": ["rate"]}));
    let ServerFrame::Subscribed(_) = s.frame() else {
        panic!()
    };
    let image = until(&mut s, |e| {
        (e.kind == EventType::Rate).then(|| e.image.clone())
    });
    assert_eq!(image.as_deref(), Some("MVS1"));
}

#[test]
fn a_device_names_its_image() {
    let (se, _home) = se_of_mvs1("images-devices");
    // The fake's tape drive, for want of a volume in the IOCDS.
    let map = format!(
        "{VOLUME}\n[device.\"180\"]\nimage = \"mvs1\"\nbackend = \"tape\"\npath = \"t.aws\"\n"
    );
    se.write("emio.toml", &map);
    assert_eq!(se.reset()["state"], "succeeded");
    let devices = se.get(&format!("{CPC}/devices")).body;
    for d in devices.as_array().unwrap() {
        let of = if d["number"] == "180" {
            json!("MVS1")
        } else {
            Value::Null
        };
        assert_eq!(d["image"], of, "{d}");
    }
    let one = se.get(&format!("{CPC}/devices/180")).body;
    assert_eq!(one["image"], "MVS1", "{one}");
}

#[test]
fn an_entry_of_an_image_has_its_paths_where_add_image_writes_them() {
    let (se, home) = se_of_mvs1("images-map");
    let good = json!({
        "image": "MVS1", "backend": "ckd", "readonly": true,
        "path": "../../media/mvs38j-1.2.3/work.cckd",
        "shadow": "images/MVS1/dasd/work_*.cckd",
    });
    let with = |changes: Value| {
        let mut entry = good.clone();
        for (k, v) in changes.as_object().unwrap() {
            entry[k] = v.clone();
        }
        entry
    };
    assert_eq!(put_entry(&se, "151", &good).status(), 201);
    // Absolute as well, and the name in any case.
    let absolute = home.0.join("media/mvs38j-1.2.3/work.cckd");
    let absolute = absolute.to_str().unwrap().replace('\\', "/");
    let g = put_entry(
        &se,
        "152",
        &with(json!({"image": "mvs1", "path": absolute})),
    );
    assert_eq!(g.status(), 201, "{}", g.body);

    // A path elsewhere, in the CPC's library, and one that leaves the
    // library; the root itself.
    let outside = (403, Some("outside-media-library"));
    for path in [
        "dasd/own.cckd",
        "/etc/hostname",
        "../../media/../cpcs/TEST/cpc.toml",
        "../../media",
        "../../ferrite.toml",
        "../../media/.hidden",
    ] {
        let g = put_entry(&se, "153", &with(json!({"path": path})));
        assert_eq!(refused(&g), outside, "{path}: {}", g.body);
    }
    for shadow in [
        "dasd/x_*.cckd",
        "images/MVS2/dasd/x_*.cckd",
        "images/MVS1/../../dasd/x_*.cckd",
        "../../media/mvs38j-1.2.3/res_*.cckd",
        "/tmp/x_*.cckd",
    ] {
        let g = put_entry(&se, "153", &with(json!({"shadow": shadow})));
        assert_eq!(refused(&g), outside, "{shadow}: {}", g.body);
    }

    // An image that is not the CPC's: at `/image` of an entry, and at the
    // map's pointer in the map.
    let g = put_entry(&se, "153", &with(json!({"image": "MVS2"})));
    assert_eq!(pointer(&g), "/image", "{}", g.body);
    let map = se.get(MAP);
    let mut body = map.body.clone();
    body["device"]["153"] = with(json!({"image": "MVS2"}));
    let g = se.request(
        "PUT",
        MAP,
        &[("If-Match", &tag(&map))],
        &serde_json::to_vec(&body).unwrap(),
    );
    assert_eq!(pointer(&g), "/device/153/image", "{}", g.body);

    // A base is never written.
    for entry in [
        with(json!({"readonly": false})),
        json!({"image": "MVS1", "backend": "ckd", "path": good["path"]}),
    ] {
        let g = put_entry(&se, "153", &entry);
        assert_eq!(pointer(&g), "/device/153/readonly", "{}", g.body);
    }
    // Nor does an entry of the CPC's own come to name one, though an
    // image's entry does.
    for path in ["../../media/mvs38j-1.2.3/res.cckd", absolute.as_str()] {
        // On Windows the `:` of the drive comes first, which is in no name.
        let here = if path.contains(':') {
            (422, Some("invalid"))
        } else {
            outside
        };
        let g = put_entry(&se, "153", &json!({"backend": "ckd", "path": path}));
        assert_eq!(refused(&g), here, "{path}: {}", g.body);
        let g = put_entry(&se, "150", &json!({"backend": "ckd", "path": path}));
        assert_eq!(refused(&g), here, "{path}: {}", g.body);
    }
    // Any other device of an image has its file in the CPC's library.
    let g = put_entry(
        &se,
        "00E",
        &json!({"image": "MVS1", "backend": "print-file", "path": "print/00E.txt"}),
    );
    assert_eq!(g.status(), 201, "{}", g.body);
}

/// An image with bases of its own (`--standalone`): a base in its
/// directory as in the shared library, one of another image's in none; and
/// its shadow file's base named in the image's library.
#[test]
fn an_entry_of_a_standalone_image() {
    let (se, _home) = se_of_mvs1("images-own-bases");
    let entry = |path: &str| {
        json!({"image": "MVS1", "backend": "ckd", "readonly": true, "path": path,
               "shadow": "images/MVS1/dasd/work_*.cckd"})
    };
    let outside = (403, Some("outside-media-library"));
    let own = "images/MVS1/bases/work.cckd";
    // None without the directory, which the text names.
    let g = put_entry(&se, "151", &entry(own));
    assert_eq!(refused(&g), outside, "{}", g.body);
    assert!(detail(&g).contains("or images/MVS1/bases/"), "{}", g.body);
    se.write("images/MVS1/bases/work.cckd", "CKD_C370");
    se.write("images/MVS2/bases/work.cckd", "CKD_C370");
    let g = put_entry(&se, "151", &entry(own));
    assert_eq!(g.status(), 201, "{}", g.body);
    for path in [
        "images/MVS2/bases/work.cckd",
        "images/MVS1/dasd/base.cckd",
        "images/MVS1/bases",
        "images/MVS1/bases/../../MVS2/bases/work.cckd",
    ] {
        let g = put_entry(&se, "152", &entry(path));
        assert_eq!(refused(&g), outside, "{path}: {}", g.body);
    }

    se.write("images/MVS1/dasd/work_1.cckd", "CKD_S370");
    se.write("images/MVS1/dasd/res_1.cckd", "CKD_S370");
    let g = se.get(&format!("{MEDIA}?library=image"));
    let files = g.body.as_array().unwrap();
    let base = |path: &str| {
        let f = files.iter().find(|f| f["path"] == path).unwrap();
        [f["base"].clone(), f["base_library"].clone()]
    };
    assert_eq!(base("dasd/work_1.cckd"), ["bases/work.cckd", "image"]);
    assert_eq!(base("dasd/res_1.cckd"), ["mvs38j-1.2.3/res.cckd", "shared"]);
    assert_eq!(base("bases/work.cckd"), [Value::Null, Value::Null]);
    let file = format!("{MEDIA}/files?library=image&path=bases/work.cckd");
    let etag = tag(&se.get(&file));
    let g = se.request("DELETE", &file, &[("If-Match", &etag)], b"");
    assert_eq!(refused(&g), (409, Some("has-shadows")), "{}", g.body);
}

/// The entries that are there pass as they are, whatever they name; a
/// change is checked.
#[test]
fn a_stored_entry_of_an_image_passes_unchanged() {
    let (se, _home) = se_of_mvs1("images-stored");
    se.write(
        "emio.toml",
        "[device.\"150\"]\nimage = \"GONE\"\nbackend = \"ckd\"\npath = \"/old/res.cckd\"\n\
         shadow = \"/old/res_*.cckd\"\n",
    );
    let g = put_entry(
        &se,
        "00E",
        &json!({"backend": "print-file", "path": "p.txt"}),
    );
    assert_eq!(g.status(), 201, "{}", g.body);
    let stored = se.get(&format!("{MAP}/150")).body;
    assert_eq!(stored["image"], "GONE");
    assert_eq!(put_entry(&se, "150", &stored).status(), 200);
    // Its image stays its own where the entry changes otherwise.
    let mut changed = stored.clone();
    changed["fsync"] = json!("always");
    let g = put_entry(&se, "150", &changed);
    assert_eq!(pointer(&g), "/device/150/readonly", "{}", g.body);
    changed["readonly"] = json!(true);
    let g = put_entry(&se, "150", &changed);
    assert_eq!(g.status(), 200, "{}", g.body);
    // Not that of another device.
    let g = put_entry(&se, "151", &changed);
    assert_eq!(pointer(&g), "/image", "{}", g.body);
}

/// The CPC's own image has no entries of its own: none may name it, or
/// `addImage` would find one it did not write under that name. A stored
/// one passes; once `images/` has the name, it is an image as any other.
#[test]
fn an_entry_does_not_name_the_cpcs_own_image() {
    let (se, _home) = se_at_home("images-own-entry", |dir| {
        std::fs::create_dir_all(dir.join("images")).unwrap();
    });
    let entry = json!({"image": "TEST", "backend": "print-file", "path": "p.txt"});
    let g = put_entry(&se, "00E", &entry);
    assert_eq!(pointer(&g), "/image", "{}", g.body);
    let message = g.body["errors"][0]["detail"].as_str().unwrap();
    assert_eq!(message, "TEST is no image put on the CPC: it has none");
    se.write(
        "emio.toml",
        "[device.\"00E\"]\nimage = \"TEST\"\nbackend = \"print-file\"\npath = \"p.txt\"\n",
    );
    let mut stored = se.get(&format!("{MAP}/00E")).body;
    stored["path"] = json!("q.txt");
    let g = put_entry(&se, "00E", &stored);
    assert_eq!(g.status(), 200, "{}", g.body);
    assert_eq!(pointer(&put_entry(&se, "00F", &entry)), "/image");
    se.write("images/TEST/image.toml", RECORD);
    assert_eq!(put_entry(&se, "00F", &entry).status(), 201);
}

/// The files of a listing: library, path, kind and base.
fn listed(g: &Got) -> Vec<[&str; 4]> {
    assert_eq!(g.status(), 200, "{}", g.body);
    let of = |f: &'_ Value, k: &str| f[k].as_str().unwrap_or("-").to_owned().leak() as &str;
    let files = g.body.as_array().unwrap().iter();
    files
        .map(|f| ["library", "path", "kind", "base"].map(|k| of(f, k)))
        .collect()
}

const MEDIA: &str = "/api/v1/cpcs/TEST/media";

/// The image's library: its directory without its record, its shadow files
/// with their bases in the shared library; read, written and deleted as
/// the others', a DASD job's and a mount's file too.
#[test]
fn the_images_library() {
    let (se, home) = se_of_mvs1("images-library");
    se.write("images/MVS1/README.md", "MVS 3.8J\n");
    se.write("images/MVS1/dasd/res_1.cckd", "CKD_S370");
    se.write("images/MVS1/tapes/sys.aws", "");
    // Another entry is not the image of the CPC's CPUs.
    se.write("images/MVS2/README.md", "");
    let image = [
        ["image", "README.md", "other", "-"],
        [
            "image",
            "dasd/res_1.cckd",
            "shadow",
            "mvs38j-1.2.3/res.cckd",
        ],
        ["image", "tapes/sys.aws", "tape", "-"],
    ];
    assert_eq!(listed(&se.get(&format!("{MEDIA}?library=image"))), image);
    let all = se.get(MEDIA);
    let all = listed(&all);
    assert_eq!(all[all.len() - 3..], image);
    assert!(all.contains(&["shared", "mvs38j-1.2.3/res.cckd", "dasd", "-"]));
    assert!(!all.iter().any(|f| f[1].starts_with("images")), "{all:?}");

    let file = |path: &str| format!("{MEDIA}/files?library=image&path={path}");
    let g = se.get(&file("README.md"));
    assert_eq!((g.status(), g.raw.as_slice()), (200, &b"MVS 3.8J\n"[..]));
    let outside = (403, Some("outside-media-library"));
    for path in ["image.toml", "IMAGE.TOML", "../MVS2/README.md"] {
        let g = se.get(&file(path));
        assert_eq!(refused(&g), outside, "{path}: {}", g.body);
    }
    let g = se.request("PUT", &file("notes/a.txt"), &[("If-None-Match", "*")], b"x");
    assert_eq!(g.status(), 201, "{}", g.body);
    let notes = home.0.join("cpcs/TEST/images/MVS1/notes/a.txt");
    assert!(notes.is_file());
    let g = se.request(
        "DELETE",
        &file("notes/a.txt"),
        &[("If-Match", &tag(&g))],
        b"",
    );
    assert_eq!(g.status(), 204, "{}", g.body);
    assert!(!notes.exists());

    // The base of the image's shadow file stays while that is there.
    let base = format!("{MEDIA}/files?library=shared&path=mvs38j-1.2.3/res.cckd");
    let base_tag = tag(&se.get(&base));
    let changes = |se: &Se| {
        [("DELETE", &b""[..]), ("PUT", b"new")].map(|(method, body)| {
            let g = se.request(method, &base, &[("If-Match", &base_tag)], body);
            (g.status(), g.problem().map(str::to_owned), g.body)
        })
    };
    for (status, problem, body) in changes(&se) {
        let refused = (status, problem.as_deref());
        assert_eq!(refused, (409, Some("has-shadows")), "{body}");
    }
    // Nor is a base that a system's record names, shadow files or not:
    // those of another CPC may rest on it.
    let bases = home.0.join("media/mvs38j-1.2.3");
    std::fs::remove_file(home.0.join("cpcs/TEST/images/MVS1/dasd/res_1.cckd")).unwrap();
    let record = "[[base]]\npath = \"res.cckd\"\nrelease_sha256 = \"0\"\nform = \"cckd\"\n\
                  sha256 = \"0\"\n";
    std::fs::write(bases.join(".ferrite-base.toml"), record).unwrap();
    for (status, problem, body) in changes(&se) {
        let refused = (status, problem.as_deref());
        assert_eq!(refused, (409, Some("wrong-state")), "{body}");
        let why = body["detail"].as_str().unwrap();
        assert!(why.contains("placed for a system"), "{why}");
    }
    let repair = json!({"file": {"library": "shared", "path": "mvs38j-1.2.3/res.cckd"},
                        "repair": true});
    let g = se.post(&format!("{CPC}/dasd/check"), &repair);
    assert_eq!(refused(&g), (409, Some("wrong-state")), "{}", g.body);
    std::fs::write(bases.join(".ferrite-base.toml"), "not a record").unwrap();
    for (status, problem, body) in changes(&se) {
        let refused = (status, problem.as_deref());
        assert_eq!(refused, (409, Some("wrong-state")), "{body}");
        assert!(!body.to_string().contains("not a record"), "{body}");
    }
    assert_eq!(std::fs::read(bases.join("res.cckd")).unwrap(), b"");
    // A file beside the bases that the record does not name is no base.
    std::fs::write(bases.join(".ferrite-base.toml"), record).unwrap();
    let work = format!("{MEDIA}/files?library=shared&path=mvs38j-1.2.3/work.cckd");
    let work_tag = tag(&se.get(&work));
    let g = se.request("PUT", &work, &[("If-Match", &work_tag)], b"new");
    assert_eq!(g.status(), 200, "{}", g.body);
    std::fs::remove_file(bases.join(".ferrite-base.toml")).unwrap();
    se.write("images/MVS1/dasd/res_1.cckd", "CKD_S370");

    // A job names the file by its library, in its target and its messages.
    let g = se.post(
        &format!("{CPC}/dasd/init"),
        &json!({"file": {"library": "image", "path": "dasd/new.cckd"}, "type": "3350",
                "cylinders": 1}),
    );
    assert_eq!(g.status(), 202, "{}", g.body);
    assert_eq!(g.body["target"], file("dasd%2Fnew.cckd"));
    let job = se.ended(g.body["id"].as_str().unwrap());
    assert_eq!(job["state"], "succeeded", "{job}");
    let said = job["messages"][0]["text"].as_str().unwrap();
    assert!(said.starts_with("image:dasd/new.cckd: "), "{said}");

    // A mount's file goes to the CPC by its path on the host, and the
    // device shows it in the image's library.
    se.write("images/MVS1/decks/job.txt", "//JOB\n");
    se.reset();
    let deck = json!({"library": "image", "path": "decks/job.txt"});
    let g = se.put(
        &format!("{CPC}/devices/00C/medium"),
        &json!({"file": deck.clone()}),
    );
    assert_eq!(g.status(), 200, "{}", g.body);
    assert_eq!(g.body["medium"]["file"], deck);
    let given = se.fakes.last().given();
    let file = given.iter().find_map(|k| match k {
        OrderKind::Deck { file, .. } => Some(std::path::PathBuf::from(file)),
        _ => None,
    });
    let file = file.expect("the deck's order");
    assert!(file.is_absolute(), "{}", file.display());
    assert!(
        file.ends_with("images/MVS1/decks/job.txt"),
        "{}",
        file.display()
    );
}

/// The CPC's own image has no library: 404 for it, and the others are
/// listed without it.
#[test]
fn the_cpcs_own_image_has_no_library() {
    let (se, _home) = se_at_home("images-no-library", |dir| {
        std::fs::create_dir_all(dir.join("images")).unwrap();
        std::fs::write(dir.join("a.txt"), "").unwrap();
    });
    for path in ["media?library=image", "media/files?library=image&path=a"] {
        let g = se.get(&format!("{CPC}/{path}"));
        assert_eq!(refused(&g), (404, Some("not-found")), "{path}: {}", g.body);
        assert!(detail(&g).contains("is its own"), "{}", g.body);
    }
    assert_eq!(listed(&se.get(MEDIA)), [["cpc", "a.txt", "other", "-"]]);
}

/// The library of an image on storage that is not there is 409, the
/// others are listed; and a linked one that is there is served.
#[cfg(unix)]
#[test]
fn the_library_of_an_image_on_other_storage() {
    let (se, home) = se_at_home("images-library-away", |dir| {
        std::fs::create_dir_all(dir.join("images")).unwrap();
        std::fs::write(dir.join("a.txt"), "").unwrap();
        std::os::unix::fs::symlink(dir.join("../../disk/MVS1"), dir.join("images/MVS1")).unwrap();
    });
    let image = format!("{MEDIA}?library=image");
    let g = se.get(&image);
    assert_eq!(refused(&g), (409, Some("wrong-state")), "{}", g.body);
    let cpc = [["cpc", "a.txt", "other", "-"]];
    assert_eq!(listed(&se.get(MEDIA)), cpc);
    let disk = home.0.join("disk/MVS1");
    std::fs::create_dir_all(&disk).unwrap();
    std::fs::write(disk.join("image.toml"), RECORD).unwrap();
    std::fs::write(disk.join("README.md"), "").unwrap();
    assert_eq!(
        listed(&se.get(&image)),
        [["image", "README.md", "other", "-"]]
    );
}

/// The shared library is the storage root `bases` where ferrite.toml sets
/// one, looked at with each use.
#[test]
fn the_shared_library_at_the_storage_root() {
    let (se, home) = se_of_mvs1("images-shared-root");
    let shared = format!("{MEDIA}?library=shared");
    assert_eq!(listed(&se.get(&shared)).len(), 2);
    let bases = home.0.join("bases").to_str().unwrap().replace('\\', "/");
    std::fs::create_dir_all(format!("{bases}/tapes")).unwrap();
    std::fs::write(format!("{bases}/tapes/t.aws"), "").unwrap();
    let settings = home.settings();
    std::fs::write(&settings, format!("[storage]\nbases = \"{bases}\"\n")).unwrap();
    assert_eq!(
        listed(&se.get(&shared)),
        [["shared", "tapes/t.aws", "tape", "-"]]
    );
    let g = se.request(
        "PUT",
        &format!("{MEDIA}/files?library=shared&path=new.aws"),
        &[("If-None-Match", "*")],
        b"x",
    );
    assert_eq!(g.status(), 201, "{}", g.body);
    assert!(home.0.join("bases/new.aws").is_file());
    // One that does not read is said, never taken for none.
    std::fs::write(&settings, "[storage]\nbases = \"here\"\n").unwrap();
    assert_eq!(se.get(MEDIA).status(), 500);
}

/// The storage roots of ferrite.toml: the bases in one, the shadow files
/// of the image in its directory of the other.
#[test]
fn the_storage_roots_of_an_images_entries() {
    let (se, home) = se_of_mvs1("images-roots");
    let root = |name: &str| {
        let root = home.0.join(name).to_str().unwrap().replace('\\', "/");
        std::fs::create_dir_all(&root).unwrap();
        root
    };
    let (bases, volumes) = (root("bases"), root("volumes"));
    let settings = home.settings();
    std::fs::write(
        &settings,
        format!("[storage]\nbases = \"{bases}\"\nvolumes = \"{volumes}\"\n"),
    )
    .unwrap();
    let entry = |path: &str, shadow: &str| {
        json!({"image": "MVS1", "backend": "ckd", "readonly": true, "path": path,
               "shadow": shadow})
    };
    let base = format!("{bases}/mvs38j-1.2.3/work.cckd");
    let own = "images/MVS1/dasd/work_*.cckd";
    let g = put_entry(
        &se,
        "151",
        &entry(&base, &format!("{volumes}/TEST/MVS1/work_*.cckd")),
    );
    assert_eq!(g.status(), 201, "{}", g.body);
    assert_eq!(put_entry(&se, "152", &entry(&base, own)).status(), 201);
    let outside = (403, Some("outside-media-library"));
    // The default's place is none with a root set; another image's or
    // CPC's shadow files.
    let g = put_entry(
        &se,
        "153",
        &entry("../../media/mvs38j-1.2.3/work.cckd", own),
    );
    assert_eq!(refused(&g), outside, "{}", g.body);
    for of in ["TEST/MVS2", "OTHER/MVS1", "TEST"] {
        let g = put_entry(
            &se,
            "153",
            &entry(&base, &format!("{volumes}/{of}/work_*.cckd")),
        );
        assert_eq!(refused(&g), outside, "{of}: {}", g.body);
    }
    // A ferrite.toml that does not read: said, and nothing written.
    std::fs::write(&settings, "[storage]\nbases = \"here\"\n").unwrap();
    let new = format!("{bases}/mvs38j-1.2.3/new.cckd");
    let g = put_entry(&se, "153", &entry(&new, own));
    assert_eq!(g.status(), 500, "{}", g.body);
    // Without a path of the host: neither the settings' nor the home's.
    assert!(detail(&g).starts_with("ferrite.toml: "), "{}", g.body);
    let host = home.around().file_name().unwrap().to_str().unwrap();
    assert!(!g.body.to_string().contains(host), "{}", g.body);
}

/// A CPC directory that is a link: `..` of a path goes by the names to one
/// file and on the host to another, which is refused.
#[cfg(unix)]
#[test]
fn a_base_the_host_finds_elsewhere() {
    let (se, home) = se_of_mvs1("images-links");
    let real = home.0.join("far/away/data");
    std::fs::create_dir_all(real.parent().unwrap()).unwrap();
    std::fs::rename(&se._dir.0, &real).unwrap();
    std::os::unix::fs::symlink(&real, &se._dir.0).unwrap();
    std::fs::create_dir_all(home.0.join("far/media/mvs38j-1.2.3")).unwrap();
    std::fs::write(home.0.join("far/media/mvs38j-1.2.3/work.cckd"), "").unwrap();
    let entry = json!({"image": "MVS1", "backend": "ckd", "readonly": true,
        "path": "../../media/mvs38j-1.2.3/work.cckd"});
    let g = put_entry(&se, "151", &entry);
    assert_eq!(
        refused(&g),
        (403, Some("outside-media-library")),
        "{}",
        g.body
    );
}
