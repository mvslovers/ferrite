//! A system put on the CPC as its image and taken off again (D247 step
//! 5c): `addImage` and `removeImage`, what each refuses before its job
//! starts and writes nothing for, the job's messages and result, and the
//! CPC's images and device map after it. A system of one volume, whose
//! base is one byte, stands for the systems of ferrite. The tests of a
//! job under way (a FIFO as the base) and of an image whose directory is
//! not there (a link) are for Unix only.

mod common;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use common::*;
use ferrite_se_api::ServerFrame;
use serde_json::{Value, json};

const CPC: &str = "/api/v1/cpcs/TEST";
const IMAGES: &str = "/api/v1/cpcs/TEST/images";

/// The SHA-256 of `x`, the base's one byte.
const X: &str = "2d711642b726b04401627ca9fbac32f5c8530fb1903cc4db02258717921a4881";

/// A CPC's own entry of emio.toml, with its comment.
const OWN: &str =
    "# The reader.\n[device.\"00C\"]\nbackend = \"card-reader\"\npath = \"deck.txt\"\n";

/// The system `mine`: a volume at 241, one CPU and `storage` MiB.
fn manifest(storage: u32) -> String {
    format!(
        "system = \"mine\"\ntitle = \"My system\"\nversion = \"1\"\npublisher = \"P\"\n\
         page = \"https://example.invalid/\"\narchive = \"x.tar\"\n\
         archive_sha256 = \"{X}\"\nunpacks_to = \"X\"\ntemplate = \"3033-tk5\"\n\
         image = \"MINE\"\n\
         volume = [{{ device = \"241\", type = \"3278-2\", file = \"a.3350\" }}]\n\
         [requires]\narchitecture = \"S/370\"\ncpus = {{ min = 1 }}\n\
         storage = {{ min = {storage} }}\n\
         [[file]]\npath = \"a.3350\"\nsize = 1\nsha256 = \"{X}\"\nform = \"cckd\"\n"
    )
}

fn write(path: PathBuf, text: &str) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

/// An SE of a CPC without an image, with the system `mine` in its home;
/// its base placed where `placed`.
fn se_of_mine(name: &str, placed: bool) -> (Se, Home) {
    let (se, home) = se_at_home(name, |dir| {
        std::fs::create_dir_all(dir.join("images")).unwrap();
        std::fs::write(dir.join("emio.toml"), OWN).unwrap();
    });
    let system = home.0.join("systems/mine");
    write(system.join("system.toml"), &manifest(1));
    write(system.join("README.md"), "# Mine\n");
    write(
        system.join("profiles/load/mine.toml"),
        "address = \"241\"\n",
    );
    if placed {
        write(home.0.join("media/mine-1/a.3350"), "x");
    }
    (se, home)
}

fn text(se: &Se, path: &str) -> String {
    std::fs::read_to_string(se._dir.0.join(path)).unwrap()
}

fn there(se: &Se, path: &str) -> bool {
    se._dir.0.join(path).exists()
}

fn add(se: &Se, body: &Value) -> Got {
    se.post(IMAGES, body)
}

fn remove(se: &Se, target: &str) -> Got {
    se.request("DELETE", &format!("{IMAGES}/{target}"), &[], b"")
}

fn refused(g: &Got) -> (u16, Option<&str>) {
    (g.status(), g.problem())
}

fn detail(g: &Got) -> &str {
    g.body["detail"].as_str().unwrap_or_default()
}

/// The end of the job of a 202, which has no path of the SE's host.
fn done(se: &Se, home: &Home, g: &Got) -> Value {
    assert_eq!(g.status(), 202, "{}", g.body);
    let job = se.ended(g.body["id"].as_str().unwrap());
    no_path(&job, home);
    job
}

fn no_path(body: &Value, home: &Home) {
    let name = home.around().file_name().unwrap().to_str().unwrap();
    assert!(!body.to_string().contains(name), "{body}");
}

/// The ids of a job's messages.
fn ids(job: &Value) -> Vec<&str> {
    let all = job["messages"].as_array();
    all.into_iter()
        .flatten()
        .map(|m| m["id"].as_str().unwrap())
        .collect()
}

/// Every file of `dir` but the logs, with its text.
fn files(dir: &Path) -> BTreeMap<PathBuf, Vec<u8>> {
    let mut all = BTreeMap::new();
    for e in std::fs::read_dir(dir).unwrap().flatten() {
        let p = e.path();
        if p.is_dir() {
            all.extend(files(&p));
        } else if p.extension().is_none_or(|x| x != "log") {
            all.insert(p.clone(), std::fs::read(&p).unwrap_or_default());
        }
    }
    all
}

#[test]
fn a_system_put_on_and_taken_off() {
    let (se, home) = se_of_mine("put-on", true);
    let mut stream = se.stream();
    stream.send(&json!({"type": "subscribe", "topics": ["status", "jobs"]}));
    assert!(matches!(stream.frame(), ServerFrame::Subscribed(_)));
    let g = add(&se, &json!({"system": "mine"}));
    assert_eq!(g.body["target"], IMAGES);
    let job = done(&se, &home, &g);
    assert_eq!(job["state"], "succeeded", "{job}");
    assert_eq!(job["result"], json!({"image": "MINE"}));
    assert_eq!(ids(&job), ["FE0833I", "FE0834I"], "{job}");
    let said = job["messages"][1]["text"].as_str().unwrap();
    assert!(
        said.contains("image MINE on CPC TEST in the CPC directory: ")
            && said.contains("1 bases in bases"),
        "{said}"
    );

    // The status has the image, before the job's end.
    until(&mut stream, |e| {
        let cpc = e.status.as_ref()?;
        (cpc.images.as_ref()?[0].name == "MINE").then_some(())
    });
    until(&mut stream, |e| {
        let job = e.job.as_ref()?;
        (job.operation == "addImage" && job.ended.is_some()).then_some(())
    });
    let cpc = se.cpc();
    assert!(cpc.get("busy_job").is_none(), "{cpc}");
    assert_eq!(
        (&cpc["images"][0]["name"], &cpc["images"][0]["system"]),
        (&json!("MINE"), &json!("mine"))
    );
    // The CPC directory, and its emio.toml as it was beside the new one.
    let emio = text(&se, "emio.toml");
    assert!(emio.starts_with(OWN) && emio.contains("image = \"MINE\""));
    assert_eq!(text(&se, "emio.toml.1"), OWN);
    assert!(there(&se, "images/MINE/image.toml"));
    assert_eq!(text(&se, "profiles/load/mine.toml"), "address = \"241\"\n");

    // One image is all it has.
    let g = add(&se, &json!({"system": "mine", "image": "other"}));
    assert_eq!(refused(&g), (409, Some("exists")));
    assert!(detail(&g).contains("MINE"), "{}", g.body);

    // Its changes: refused, then discarded with it.
    let shadow = se._dir.0.join("images/MINE/dasd/a_1.3350");
    std::fs::write(&shadow, "changes").unwrap();
    let g = remove(&se, "MINE");
    assert_eq!(refused(&g), (409, Some("has-shadows")));
    assert_eq!(g.body["shadows"], json!(["a_1.3350"]));
    assert!(g.body.get("files").is_none(), "{}", g.body);
    // And what else is in its directory, alone or with them.
    se.write("images/MINE/tapes/a.aws", "mine");
    se.write("images/MINE/notes.txt", "mine");
    let g = remove(&se, "MINE");
    assert_eq!(refused(&g), (409, Some("has-shadows")));
    assert_eq!(g.body["shadows"], json!(["a_1.3350"]));
    assert_eq!(g.body["files"], json!(["notes.txt", "tapes/a.aws"]));
    std::fs::remove_file(&shadow).unwrap();
    let before = files(&home.0);
    let g = remove(&se, "MINE");
    assert_eq!(refused(&g), (409, Some("has-shadows")));
    assert!(g.body.get("shadows").is_none(), "{}", g.body);
    assert_eq!(
        detail(&g),
        "the image MINE has 2 files in its directory that no system put there: \
         discard_changes=true removes them with it"
    );
    no_path(&g.body, &home);
    let g = remove(&se, "MINE?discard_changes=perhaps");
    assert_eq!(refused(&g), (422, Some("invalid")));
    assert_eq!(files(&home.0), before);

    let g = remove(&se, "mine?discard_changes=true");
    assert_eq!(g.body["target"], format!("{IMAGES}/MINE"));
    let job = done(&se, &home, &g);
    assert_eq!(job["state"], "succeeded", "{job}");
    assert_eq!(ids(&job), ["FE0835I"]);
    assert_eq!(text(&se, "emio.toml"), OWN);
    assert!(!there(&se, "images/MINE") && there(&se, "profiles/load/mine.toml"));
    assert!(home.0.join("media/mine-1/a.3350").exists());
    assert_eq!(se.cpc()["images"][0]["name"], "TEST");
    assert_eq!(remove(&se, "MINE").status(), 404);

    // On again under another name, folded: its files are there already.
    let g = add(&se, &json!({"system": "mine", "image": "mvs1"}));
    let job = done(&se, &home, &g);
    assert_eq!(job["result"], json!({"image": "MVS1"}), "{job}");

    // Bases of its own (`ferrite image new --standalone`): never replaced
    // or deleted as files, and taken off with it, which asks for nothing,
    // as the release has them.
    let record = "[[base]]\npath = \"a.3350\"\nrelease_sha256 = \"0\"\nform = \"ckd\"\n\
                  sha256 = \"0\"\n";
    se.write("images/MVS1/bases/.ferrite-base.toml", record);
    se.write("images/MVS1/bases/a.3350", "x");
    let base = "/api/v1/cpcs/TEST/media/files?library=image&path=bases/a.3350";
    let etag = se.get(base).header("etag").unwrap().to_owned();
    let g = se.request("DELETE", base, &[("If-Match", &etag)], b"");
    assert_eq!(refused(&g), (409, Some("wrong-state")), "{}", g.body);
    assert!(detail(&g).contains("of its image's own"), "{}", g.body);
    assert!(!detail(&g).contains("other CPCs"), "{}", g.body);
    se.write("images/MVS1/bases/mine.3350", "mine");
    let g = remove(&se, "MVS1");
    assert_eq!(refused(&g), (409, Some("has-shadows")));
    assert_eq!(g.body["files"], json!(["bases/mine.3350"]));
    std::fs::remove_file(se._dir.0.join("images/MVS1/bases/mine.3350")).unwrap();
    let job = done(&se, &home, &remove(&se, "MVS1"));
    let said = job["messages"][0]["text"].as_str().unwrap();
    assert!(
        said.contains("; 1 base of its own, 1 MiB, removed with it"),
        "{said}"
    );
    assert!(!there(&se, "images/MVS1"));
}

/// `standalone`: the bases in the image's own directory, copied from the
/// storage root where they are there, and taken off with it.
#[test]
fn a_system_with_bases_of_its_own() {
    let (se, home) = se_of_mine("put-on-own", true);
    let g = add(&se, &json!({"system": "mine", "standalone": "yes"}));
    assert_eq!(refused(&g), (422, Some("invalid")), "{}", g.body);
    let body = json!({"system": "mine", "image": "own", "standalone": true});
    let job = done(&se, &home, &add(&se, &body));
    assert_eq!(job["state"], "succeeded", "{job}");
    let said = job["messages"][1]["text"].as_str().unwrap();
    assert!(
        said.contains("1 bases in images/OWN/bases, 1 placed now"),
        "{said}"
    );
    assert_eq!(text(&se, "images/OWN/bases/a.3350"), "x");
    assert!(there(&se, "images/OWN/bases/.ferrite-base.toml"));
    let emio = text(&se, "emio.toml");
    assert!(
        emio.contains("path = \"images/OWN/bases/a.3350\""),
        "{emio}"
    );
    let base = home.0.join("media/mine-1/a.3350");
    assert!(base.exists());
    let job = done(&se, &home, &remove(&se, "OWN"));
    assert_eq!(job["state"], "succeeded", "{job}");
    assert!(!there(&se, "images/OWN") && base.exists());

    // Neither placed nor a release there.
    std::fs::remove_dir_all(home.0.join("media")).unwrap();
    let g = add(&se, &body);
    assert_eq!(refused(&g), (409, Some("release-missing")));
    // The room is looked at where they go.
    let mine = home.0.join("systems/mine/system.toml");
    let huge = manifest(1).replace("size = 1\n", "size = 1152921504606846976\n");
    write(mine.clone(), &huge);
    let release = home.0.join("downloads/X");
    write(release.join("ferrite-system.toml"), &huge);
    let g = add(&se, &body);
    assert_eq!(refused(&g), (507, Some("no-space")));
    let needs = "images/OWN/bases: placing the bases of mine needs ";
    assert!(detail(&g).starts_with(needs), "{}", g.body);
    no_path(&g.body, &home);
    // From the release, the storage root not touched.
    write(mine, &manifest(1));
    write(release.join("ferrite-system.toml"), &manifest(1));
    write(release.join("a.3350"), "x");
    let job = done(&se, &home, &add(&se, &body));
    assert_eq!(job["state"], "succeeded", "{job}");
    assert_eq!(text(&se, "images/OWN/bases/a.3350"), "x");
    assert!(!home.0.join("media").exists());
}

#[test]
fn what_is_refused_before_a_system_is_put_on() {
    let (se, home) = se_of_mine("put-on-refused", false);
    let before = files(&home.0);
    let asked = |body: Value| {
        let g = add(&se, &body);
        no_path(&g.body, &home);
        g
    };
    // No base is placed, and no release is there.
    let g = asked(json!({"system": "mine"}));
    assert_eq!(refused(&g), (409, Some("release-missing")));
    for named in [
        "https://example.invalid/",
        "ferrite image new",
        "--system mine",
    ] {
        assert!(detail(&g).contains(named), "{named}: {}", g.body);
    }
    // A release there whose bases have no room on the disk.
    let mine = home.0.join("systems/mine/system.toml");
    let huge = manifest(1).replace("size = 1\n", "size = 1152921504606846976\n");
    write(mine.clone(), &huge);
    std::fs::create_dir_all(home.0.join("downloads/mine-1")).unwrap();
    let g = asked(json!({"system": "mine"}));
    assert_eq!(refused(&g), (507, Some("no-space")));
    let needs = "bases: placing the bases of mine needs 1099511627776 MiB, and ";
    assert!(detail(&g).starts_with(needs), "{}", g.body);
    std::fs::remove_dir_all(home.0.join("downloads")).unwrap();
    write(mine, &manifest(1));

    // The SE fetches the release of no system of the home's.
    let g = asked(json!({"system": "mine", "fetch": true}));
    assert_eq!(refused(&g), (409, Some("release-missing")));
    assert!(!detail(&g).contains("fetchRelease"), "{}", g.body);
    let g = asked(json!({"system": "nosuch"}));
    assert_eq!(refused(&g), (404, Some("not-found")));
    for (body, at) in [
        (json!({"system": "NO SUCH"}), "/system"),
        (json!({"system": "mine", "image": "9TOOLONG9"}), "/image"),
    ] {
        let g = asked(body);
        assert_eq!(refused(&g), (422, Some("invalid")));
        assert_eq!(g.body["errors"][0]["pointer"], at);
    }

    // The CPC's own image is nothing to take off.
    let g = remove(&se, "TEST?discard_changes=true");
    assert_eq!(refused(&g), (409, Some("wrong-state")));
    assert_eq!(files(&home.0), before);

    // More storage than the CPC has: the check with the problem.
    let system = home.0.join("systems/mine/system.toml");
    write(system.clone(), &manifest(64));
    let g = asked(json!({"system": "mine"}));
    assert_eq!(refused(&g), (422, Some("hardware-mismatch")));
    assert_eq!(g.body["check"]["errors"], 1);
    assert_eq!(g.body["check"]["lines"][0]["code"], "storage");
    write(system, &manifest(1));

    // A file of the user's where the system has one.
    se.write("profiles/load/mine.toml", "address = \"150\"\n");
    let g = asked(json!({"system": "mine"}));
    assert_eq!(refused(&g), (409, Some("exists")));
    assert!(detail(&g).starts_with("profiles/"), "{}", g.body);
    std::fs::remove_file(se._dir.0.join("profiles/load/mine.toml")).unwrap();

    // A CPC with power, and one of its own devices alone (Q9).
    let on = se.post(&format!("{CPC}/power-on"), &Value::Null);
    assert_eq!(on.status(), 202);
    let g = asked(json!({"system": "mine"}));
    assert_eq!(refused(&g), (409, Some("wrong-state")));
    let g = remove(&se, "TEST");
    assert_eq!(refused(&g), (409, Some("wrong-state")));
    let off = se.post(&format!("{CPC}/power-off"), &Value::Null);
    se.ended(off.body["id"].as_str().unwrap());
    std::fs::remove_dir(se._dir.0.join("images")).unwrap();
    let g = asked(json!({"system": "mine"}));
    assert_eq!(refused(&g), (409, Some("exists")));
    assert_eq!(text(&se, "emio.toml"), OWN);
    assert!(!there(&se, "emio.toml.1") && !there(&se, "images"));
}

/// A release in `downloads` that carries its system, its base placed by
/// the job, for the hardware of the activation profile's slot; and a base
/// that is not the release's ends the job, nothing written.
#[test]
fn a_system_of_a_release() {
    let (se, home) = se_of_mine("put-on-release", false);
    let release = home.0.join("downloads/X");
    write(release.join("ferrite-system.toml"), &manifest(1));
    write(release.join("a.3350"), "y");
    let before = text(&se, "emio.toml");
    let job = done(&se, &home, &add(&se, &json!({"system": "mine"})));
    assert_eq!(job["state"], "failed", "{job}");
    assert_eq!(ids(&job), ["FE0833I"]);
    let why = job["error"]["detail"].as_str().unwrap();
    assert!(why.contains("another release under the same name"), "{why}");
    assert!(job.get("result").is_none(), "{job}");
    assert_eq!(text(&se, "emio.toml"), before);
    assert!(!there(&se, "images/MINE"));
    assert!(se.cpc().get("busy_job").is_none());

    // The slot of the activation profile has not the volume's device.
    write(release.join("a.3350"), "x");
    se.write("profiles/reset/other.toml", "iocds = \"A1\"\n");
    se.write("iocds/A1.iocp", &SOURCE.replace("(240,8)", "(242,6)"));
    let profile = |name: &str| {
        let g = se.patch(CPC, &json!({"activation_profile": name}));
        assert_eq!(g.status(), 200, "{}", g.body);
    };
    profile("other");
    let g = add(&se, &json!({"system": "mine"}));
    assert_eq!(refused(&g), (422, Some("hardware-mismatch")));
    assert_eq!(g.body["check"]["slot"], "A1");
    // The default profile's has not, and the activation profile's has.
    se.write("iocds/A1.iocp", SOURCE);
    se.write("iocds/A0.iocp", &SOURCE.replace("(240,8)", "(242,6)"));
    let job = done(&se, &home, &add(&se, &json!({"system": "mine"})));
    assert_eq!(job["state"], "succeeded", "{job}");
    assert!(home.0.join("media/mine-1/a.3350").exists());
}

/// While the job runs, power on and the other image operation are refused
/// for it: a base that is a FIFO holds the job at its hash.
#[test]
#[cfg(unix)]
fn a_cpc_whose_image_changes_is_busy() {
    let (se, home) = se_of_mine("put-on-busy", false);
    let base = home.0.join("media/mine-1/a.3350");
    std::fs::create_dir_all(base.parent().unwrap()).unwrap();
    let made = std::process::Command::new("mkfifo").arg(&base).status();
    assert!(made.unwrap().success());
    let release = home.0.join("downloads/X");
    write(release.join("ferrite-system.toml"), &manifest(1));
    let g = add(&se, &json!({"system": "mine"}));
    assert_eq!(g.status(), 202, "{}", g.body);
    let id = g.body["id"].as_str().unwrap();
    assert_eq!(se.cpc()["busy_job"], json!(id));
    for g in [
        se.post(&format!("{CPC}/power-on"), &Value::Null),
        add(&se, &json!({"system": "mine"})),
        remove(&se, "TEST"),
    ] {
        assert_eq!(refused(&g), (409, Some("object-busy")), "{}", g.body);
        assert_eq!(g.body["job"], json!(id));
        assert!(!detail(&g).contains("power off"), "{}", g.body);
    }
    let g = se.request("DELETE", &format!("/api/v1/jobs/{id}"), &[], b"");
    assert_eq!(refused(&g), (409, Some("wrong-state")));
    // A configuration file is written meanwhile.
    let g = se.patch(CPC, &json!({"description": "x"}));
    assert_eq!(g.status(), 200, "{}", g.body);
    let entry = json!({"backend": "card-reader", "path": "deck.txt"});
    let tag = se.get(&format!("{CPC}/device-map"));
    let g = se.request(
        "PUT",
        &format!("{CPC}/device-map/00D"),
        &[("If-Match", tag.header("etag").unwrap())],
        &serde_json::to_vec(&entry).unwrap(),
    );
    assert!(matches!(g.status(), 200 | 201), "{}", g.body);

    std::fs::write(&base, "x").unwrap();
    let job = se.ended(id);
    assert_eq!(job["state"], "succeeded", "{job}");
    // The entry written meanwhile is there, with the image's.
    let emio = text(&se, "emio.toml");
    assert!(emio.contains("00D") && emio.contains("MINE"), "{emio}");
    let on = se.post(&format!("{CPC}/power-on"), &Value::Null);
    assert_eq!(on.status(), 202, "{}", on.body);
}

#[test]
#[cfg(unix)]
fn an_image_whose_storage_is_not_there_stays() {
    let (se, home) = se_of_mine("put-on-away", true);
    let gone = home.around().join("away/MINE");
    std::os::unix::fs::symlink(&gone, se._dir.0.join("images/MINE")).unwrap();
    let g = add(&se, &json!({"system": "mine"}));
    assert_eq!(refused(&g), (409, Some("exists")));
    let g = remove(&se, "MINE?discard_changes=true");
    assert_eq!(refused(&g), (409, Some("wrong-state")));
    assert!(
        detail(&g).contains("Bring its storage back"),
        "{}",
        detail(&g)
    );
    assert!(se._dir.0.join("images/MINE").symlink_metadata().is_ok());
}
