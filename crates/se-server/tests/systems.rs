//! The systems an image is put on with, and the check of one (D247 step
//! 5b): the catalogue of the SE's host, by name, without a path of the
//! host; and a system against the CPC's hardware, with the slot of the
//! activation profile, which changes nothing.

mod common;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use common::*;
use serde_json::{Value, json};

const CPC: &str = "/api/v1/cpcs/TEST";
const SYSTEMS: &str = "/api/v1/systems";
const CHECK: &str = "/api/v1/cpcs/TEST/system-check";

/// The systems built into ferrite, by name.
const BUILT_IN: [&str; 4] = ["mvsce", "tk4", "tk5", "vm370ce"];

/// A system's manifest: a terminal at 240, which the example's CPC has,
/// one volume, a 3278 at 241 to have a release file of, and `requires`.
fn manifest(name: &str, version: &str, requires: &str) -> String {
    let zeros = "0".repeat(64);
    format!(
        "system = \"{name}\"\ntitle = \"The system {name}\"\nversion = \"{version}\"\n\
         publisher = \"P\"\npage = \"https://example.invalid/\"\narchive = \"x.tar\"\n\
         archive_sha256 = \"{zeros}\"\nunpacks_to = \"X\"\ntemplate = \"3033-tk5\"\n\
         image = \"MINE\"\n\
         volume = [{{ device = \"241\", type = \"3278-2\", file = \"a.3350\" }}]\n\
         device = [{{ device = \"240\", type = \"3278-2\" }}]\n\
         [requires]\narchitecture = \"S/370\"\n{requires}\n\
         [[file]]\npath = \"a.3350\"\nsize = 1\nsha256 = \"{zeros}\"\nform = \"cckd\"\n"
    )
}

/// What the example's CPC has.
const SMALL: &str = "cpus = { min = 1 }\nstorage = { min = 1 }";

fn write(path: PathBuf, text: &str) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

/// Puts the release directory `dir` with `manifest` into `downloads`.
fn release(downloads: &Path, dir: &str, manifest: &str) {
    write(downloads.join(dir).join("ferrite-system.toml"), manifest);
}

fn names(all: &Value) -> Vec<&str> {
    all.as_array()
        .unwrap()
        .iter()
        .map(|s| s["name"].as_str().unwrap())
        .collect()
}

fn system<'a>(all: &'a Value, name: &str) -> &'a Value {
    all.as_array()
        .unwrap()
        .iter()
        .find(|s| s["name"] == name)
        .unwrap_or_else(|| panic!("no {name} in {all}"))
}

fn detail(g: &Got) -> &str {
    g.body["detail"].as_str().unwrap_or_default()
}

/// No path of the SE's host in the reply.
fn no_path(g: &Got, home: &Home) {
    let text = g.body.to_string();
    let name = home.around().file_name().unwrap().to_str().unwrap();
    assert!(!text.contains(name), "{text}");
}

/// Every file of `dir` with its text, to see that nothing is written.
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
fn the_systems_of_the_ses_host() {
    let (se, home) = se_at_home("systems-list", |_| {});
    let g = se.get(SYSTEMS);
    assert_eq!(g.status(), 200, "{}", g.body);
    assert_eq!(names(&g.body), BUILT_IN);
    let tk5 = system(&g.body, "tk5");
    assert_eq!(tk5["source"], "built-in");
    assert_eq!(tk5["template"], "3033-tk5");
    assert_eq!(tk5["requires"]["architecture"], "S/370");
    assert!(tk5["requires"]["storage_mib"].as_u64().unwrap() > 0);
    assert_eq!(tk5["fetchable"], true);
    for absent in ["placed", "unusable"] {
        assert!(tk5.get(absent).is_none(), "{tk5}");
    }

    // The home's before the built-in, a release's before both; read anew
    // for each request.
    let systems = home.0.join("systems");
    write(
        systems.join("tk5/system.toml"),
        &manifest("tk5", "home", SMALL),
    );
    write(
        systems.join("mine/system.toml"),
        &manifest("mine", "1", SMALL),
    );
    write(systems.join("broken/system.toml"), "system = 1\n");
    write(systems.join("Not A Name/system.toml"), "");
    let downloads = home.0.join("downloads");
    release(&downloads, "Mine2", &manifest("mine", "2", SMALL));
    release(&downloads, "BAD", "system = 1\n");
    release(&downloads, "tk4", "system = 1\n");
    release(&downloads, "a", &manifest("twice", "1", SMALL));
    release(&downloads, "b", &manifest("twice", "2", SMALL));
    write(downloads.join("archive.zip"), "");
    write(downloads.join("TK5/dasd/a"), "");
    let g = se.get(SYSTEMS);
    let all = &g.body;
    assert_eq!(
        names(all),
        [
            "bad", "broken", "mine", "mvsce", "tk4", "tk5", "twice", "vm370ce"
        ]
    );
    let of = |name| {
        let s = system(all, name);
        (s["source"].as_str().unwrap(), s["version"].as_str())
    };
    assert_eq!(of("tk5"), ("home", Some("home")));
    assert_eq!(of("mine"), ("release", Some("2")));
    // A release that does not read replaces nothing.
    assert_eq!(of("tk4").0, "built-in");
    assert!(system(all, "tk4").get("unusable").is_none());
    for (name, source, said) in [
        ("bad", "release", "downloads"),
        ("broken", "home", "$FERRITE_HOME"),
        ("twice", "release", "both carry"),
    ] {
        assert_eq!(of(name), (source, None));
        let s = system(all, name);
        assert_eq!(s.as_object().unwrap().len(), 3, "{s}");
        let why = s["unusable"].as_str().unwrap();
        assert!(why.contains(said), "{name}: {why}");
    }
    no_path(&g, &home);

    // Its base placed, by the record beside it.
    let bases = home.0.join("media/mine-2");
    write(bases.join("a.3350"), "x");
    let placed = |all: &Value| system(all, "mine").get("placed").cloned();
    assert_eq!(placed(&se.get(SYSTEMS).body), Some(json!(true)));
    std::fs::remove_file(bases.join("a.3350")).unwrap();
    assert_eq!(placed(&se.get(SYSTEMS).body), None);
}

#[test]
fn the_storage_root_downloads() {
    let (se, home) = se_at_home("systems-root", |_| {});
    let root = home.0.join("elsewhere");
    release(&root, "X", &manifest("mine", "1", SMALL));
    let settings = home.settings();
    let shown = root.to_str().unwrap().replace('\\', "/");
    std::fs::write(&settings, format!("[storage]\ndownloads = \"{shown}\"\n")).unwrap();
    let g = se.get(SYSTEMS);
    assert_eq!(system(&g.body, "mine")["source"], "release", "{}", g.body);
    // Settings that do not read are told without the host's path.
    std::fs::write(&settings, "[storage]\ncolor = 1\n").unwrap();
    let g = se.get(SYSTEMS);
    assert_eq!(g.status(), 500, "{}", g.body);
    let told = detail(&g);
    assert!(told.starts_with("ferrite.toml: "), "{}", g.body);
    no_path(&g, &home);
}

#[test]
fn a_system_against_the_cpcs_hardware() {
    let (se, home) = se_at_home("systems-check", |dir| {
        std::fs::create_dir_all(dir.join("images")).unwrap();
    });
    let systems = home.0.join("systems");
    let put = |name: &str, requires: &str| {
        write(
            systems.join(name).join("system.toml"),
            &manifest(name, "1", requires),
        );
    };
    put("fits", SMALL);
    put("large", "cpus = { min = 2 }\nstorage = { min = 16 }");
    write(systems.join("broken/system.toml"), "system = 1\n");
    let check = |name: &str| se.post(CHECK, &json!({ "system": name }));
    let before = files(&home.0);

    let g = check("fits");
    assert_eq!(g.status(), 200, "{}", g.body);
    assert_eq!(
        g.body,
        json!({"system": "fits", "version": "1", "slot": "A0", "errors": 0,
               "warnings": 0, "lines": []})
    );
    let g = check("large");
    assert_eq!(g.status(), 200, "{}", g.body);
    assert_eq!(
        (&g.body["errors"], &g.body["warnings"]),
        (&json!(2), &json!(0))
    );
    let line = &g.body["lines"][0];
    assert_eq!(
        (&line["severity"], &line["code"], &line["subject"]),
        (&json!("E"), &json!("cpus"), &json!("CPUs"))
    );
    assert_eq!(line["hint"], "cpc.toml: cpus = 2");
    // A built-in one, whose devices this CPC has not.
    let g = check("tk5");
    assert!(g.body["errors"].as_u64().unwrap() > 0, "{}", g.body);
    assert_eq!(files(&home.0), before);

    // Which systems it takes.
    for name in ["nosuch", "broken"] {
        let g = check(name);
        assert_eq!((g.status(), g.problem()), (404, Some("not-found")));
        assert!(detail(&g).contains(name), "{}", g.body);
        no_path(&g, &home);
    }
    for name in ["../fits", "Fits", ""] {
        let g = check(name);
        assert_eq!((g.status(), g.problem()), (422, Some("invalid")), "{name}");
        assert_eq!(g.body["errors"][0]["pointer"], "/system");
    }

    // The slot of the activation profile, as a power-on reset without one
    // takes it.
    se.write("profiles/reset/other.toml", "iocds = \"A1\"\n");
    let g = se.patch(CPC, &json!({ "activation_profile": "other" }));
    assert_eq!(g.status(), 200, "{}", g.body);
    let g = check("fits");
    assert_eq!((g.status(), g.problem()), (404, Some("not-found")));
    assert!(detail(&g).contains("iocds/A1.iocp"), "{}", g.body);
    se.write("iocds/A1.iocp", &SOURCE.replace("(240,8)", "(241,7)"));
    let g = check("fits");
    assert_eq!(g.status(), 200, "{}", g.body);
    assert_eq!(
        (&g.body["slot"], &g.body["errors"]),
        (&json!("A1"), &json!(1))
    );
    assert_eq!(g.body["lines"][0]["subject"], "device 240");

    // Hardware that does not read names its file alone.
    for (path, text) in [
        ("iocds/A1.iocp", "         IODEVICE NONSENSE=1\n"),
        ("emio.toml", "[device\n"),
        ("cpc.toml", "name = 1\n"),
    ] {
        se.write(path, text);
        let g = check("fits");
        assert_eq!((g.status(), g.problem()), (409, Some("wrong-state")));
        assert!(detail(&g).contains(path), "{path}: {}", g.body);
        no_path(&g, &home);
        std::fs::remove_file(se._dir.0.join(path)).ok();
        if path == "iocds/A1.iocp" {
            se.write(path, SOURCE);
        }
    }
}
