//! The writer of a new CPC directory: whole or not at all.

use std::fs;
use std::path::{Path, PathBuf};

use super::*;

const CPC: &str = include_str!("../../../../examples/cpc/echo/cpc.toml");
const EMIO: &str = include_str!("../../../../examples/cpc/echo/emio.toml");
const IOCP: &str = include_str!("../../../../examples/cpc/echo/iocds/A0.iocp");
const LOAD: &str = include_str!("../../../../examples/cpc/echo/profiles/load/default.toml");

/// A directory of the test's own, empty, with the path of the CPC
/// directory to create in it.
struct Scratch(PathBuf);

impl Scratch {
    fn new(test: &str) -> Self {
        let p = std::env::temp_dir().join(format!("ferrite-create-{}-{test}", std::process::id()));
        let _ = fs::remove_dir_all(&p);
        fs::create_dir_all(&p).unwrap();
        Self(p)
    }

    fn cpc(&self) -> PathBuf {
        self.0.join("cpcs/ECHO")
    }

    /// The names in the CPC directory's parent: the target and whatever
    /// a create left.
    fn beside(&self) -> Vec<String> {
        let mut names: Vec<String> = fs::read_dir(self.0.join("cpcs"))
            .map(|d| {
                d.flatten()
                    .map(|e| e.file_name().to_string_lossy().into_owned())
                    .collect()
            })
            .unwrap_or_default();
        names.sort();
        names
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// The example's files, with `path` replaced by `text` or added.
fn files(with: &[(&str, &str)]) -> Vec<(String, String)> {
    let mut f: Vec<(String, String)> = [
        ("cpc.toml", CPC),
        ("emio.toml", EMIO),
        ("iocds/A0.iocp", IOCP),
        ("profiles/load/default.toml", LOAD),
    ]
    .iter()
    .map(|(p, t)| (p.to_string(), t.to_string()))
    .collect();
    for (path, text) in with {
        match f.iter_mut().find(|(p, _)| p == path) {
            Some(e) => e.1 = text.to_string(),
            None => f.push((path.to_string(), text.to_string())),
        }
    }
    f
}

fn at() -> Datetime {
    "2026-12-16T08:00:00Z".parse().unwrap()
}

fn make(dir: &Path, files: &[(String, String)], warnings: Warnings) -> Result<Created, Refused> {
    create(
        dir,
        files,
        &["printers".to_string()],
        warnings,
        "0.0.0-test",
        at(),
    )
}

#[test]
fn created_whole() {
    let s = Scratch::new("whole");
    let created = make(&s.cpc(), &files(&[]), Warnings::Refuse).unwrap();
    assert_eq!(created.built, vec![("A0".to_string(), vec![])]);
    let dir = s.cpc();
    assert_eq!(fs::read_to_string(dir.join("cpc.toml")).unwrap(), CPC);
    assert_eq!(fs::read_to_string(dir.join("iocds/A0.iocp")).unwrap(), IOCP);
    assert!(dir.join("iocds/A0.iocds").is_file());
    assert!(dir.join("iocds/A0.report").is_file());
    assert!(dir.join("printers").is_dir());
    // The SE API's token never goes into a repository (D248), nor the logs.
    assert_eq!(
        fs::read_to_string(dir.join(".gitignore")).unwrap(),
        "se.token\nlogs/\n"
    );
    assert!(!dir.join("se.token").exists());
    // The directory reads as the power-on reset reads it.
    let d = CpcDirectory::open(&dir).unwrap();
    assert_eq!(d.cpc.name, "ECHO");
    assert_eq!(s.beside(), ["ECHO"]);
}

#[test]
fn a_gitignore_among_the_files_gets_the_token_and_the_logs_once() {
    for (given, wanted) in [
        ("*.bak", "*.bak\nse.token\nlogs/\n"),
        ("*.bak\n", "*.bak\nse.token\nlogs/\n"),
        ("/se.token\n", "/se.token\nlogs/\n"),
        ("/logs/\nse.token\n", "/logs/\nse.token\n"),
    ] {
        let s = Scratch::new("ignore");
        make(&s.cpc(), &files(&[(".gitignore", given)]), Warnings::Refuse).unwrap();
        assert_eq!(
            fs::read_to_string(s.cpc().join(".gitignore")).unwrap(),
            wanted
        );
    }
}

#[test]
fn the_parent_is_made() {
    let s = Scratch::new("parent");
    let dir = s.0.join("a/b/ECHO");
    make(&dir, &files(&[]), Warnings::Refuse).unwrap();
    assert!(dir.join("iocds/A0.iocds").is_file());
}

#[test]
fn an_empty_directory_is_replaced_a_full_one_refuses() {
    let s = Scratch::new("there");
    let dir = s.cpc();
    fs::create_dir_all(&dir).unwrap();
    make(&dir, &files(&[]), Warnings::Refuse).unwrap();
    assert!(dir.join("cpc.toml").is_file());
    assert_eq!(
        make(&dir, &files(&[]), Warnings::Refuse),
        Err(Refused::Exists)
    );
    assert_eq!(fs::read_to_string(dir.join("cpc.toml")).unwrap(), CPC);
    assert_eq!(s.beside(), ["ECHO"]);
    // A file there refuses as well.
    let file = s.0.join("cpcs/FILE");
    fs::write(&file, "x").unwrap();
    assert_eq!(
        make(&file, &files(&[]), Warnings::Refuse),
        Err(Refused::Exists)
    );
    assert_eq!(fs::read_to_string(&file).unwrap(), "x");
}

#[cfg(unix)]
#[test]
fn a_link_refuses_and_is_not_followed() {
    let s = Scratch::new("link");
    let target = s.0.join("empty");
    fs::create_dir_all(&target).unwrap();
    fs::create_dir_all(s.0.join("cpcs")).unwrap();
    std::os::unix::fs::symlink(&target, s.cpc()).unwrap();
    assert_eq!(
        make(&s.cpc(), &files(&[]), Warnings::Refuse),
        Err(Refused::Exists)
    );
    assert!(fs::symlink_metadata(s.cpc()).unwrap().is_symlink());
    assert_eq!(fs::read_dir(&target).unwrap().count(), 0);
}

#[test]
fn a_bad_file_refuses_before_a_byte_is_written() {
    let s = Scratch::new("invalid");
    let r = make(
        &s.cpc(),
        &files(&[("cpc.toml", "name = \"ECHO\"\nstorage = \"many\"\n")]),
        Warnings::Refuse,
    );
    assert!(
        matches!(&r, Err(Refused::Invalid { file, .. }) if file == "cpc.toml"),
        "{r:?}"
    );
    assert!(!s.cpc().exists());
    assert!(s.beside().is_empty());

    let no_cpc: Vec<_> = files(&[])
        .into_iter()
        .filter(|(p, _)| p != "cpc.toml")
        .collect();
    let r = make(&s.cpc(), &no_cpc, Warnings::Refuse);
    assert!(
        matches!(&r, Err(Refused::Invalid { file, .. }) if file == "cpc.toml"),
        "{r:?}"
    );
    let r = make(
        &s.cpc(),
        &files(&[("profiles/load/default.toml", "clear = 3\n")]),
        Warnings::Refuse,
    );
    assert!(
        matches!(&r, Err(Refused::Invalid { file, .. }) if file == "profiles/load/default.toml"),
        "{r:?}"
    );
    assert!(!s.cpc().exists());
}

#[test]
fn a_reset_profile_needs_its_slot_and_names() {
    let s = Scratch::new("reset");
    for (path, text) in [
        ("profiles/reset/default.toml", "iocds = \"B0\"\n"),
        ("profiles/reset/default.toml", "iocds = \"A-0\"\n"),
        ("profiles/reset/default.toml", "load = \"../x\"\n"),
        ("profiles/reset/.hidden.toml", ""),
        ("profiles/load/.hidden.toml", ""),
        ("iocds/A_0.iocp", IOCP),
    ] {
        let r = make(&s.cpc(), &files(&[(path, text)]), Warnings::Refuse);
        assert!(
            matches!(&r, Err(Refused::Invalid { file, .. }) if file == path),
            "{path}: {text}: {r:?}"
        );
        assert!(!s.cpc().exists());
    }
    // Without a file the default reset profile is slot A0's.
    let no_iocp: Vec<_> = files(&[])
        .into_iter()
        .filter(|(p, _)| p != "iocds/A0.iocp")
        .collect();
    let r = make(&s.cpc(), &no_iocp, Warnings::Refuse);
    assert!(
        matches!(&r, Err(Refused::Invalid { file, .. }) if file == "profiles/reset/default.toml"),
        "{r:?}"
    );
    // A second slot is built as well, in the order of the names.
    let created = make(
        &s.cpc(),
        &files(&[
            ("iocds/B1.iocp", IOCP),
            (
                "profiles/reset/other.toml",
                "iocds = \"B1\"\nload = \"default\"\n",
            ),
        ]),
        Warnings::Refuse,
    )
    .unwrap();
    let slots: Vec<_> = created.built.iter().map(|(s, _)| s.as_str()).collect();
    assert_eq!(slots, ["A0", "B1"]);
    assert!(s.cpc().join("iocds/B1.iocds").is_file());
}

#[test]
fn iocp_errors_refuse_and_leave_nothing() {
    let s = Scratch::new("errors");
    let bad = format!("{IOCP}         IODEVICE ADDRESS=00F\n");
    for warnings in [Warnings::Refuse, Warnings::Keep] {
        let r = make(&s.cpc(), &files(&[("iocds/A0.iocp", &bad)]), warnings);
        let Err(Refused::Iocp { slot, messages }) = &r else {
            panic!("{r:?}");
        };
        assert_eq!(slot, "A0");
        assert!(messages.iter().any(|m| m.severity == Severity::Error));
        assert!(r.unwrap_err().to_string().contains("has errors"));
        assert!(!s.cpc().exists());
        assert!(s.beside().is_empty(), "{:?}", s.beside());
    }
}

#[test]
fn iocp_warnings_refuse_or_are_kept() {
    let s = Scratch::new("warnings");
    let warned = format!("{IOCP}         ID    MSG1='LATE'\n");
    let with = files(&[("iocds/A0.iocp", &warned)]);
    let r = make(&s.cpc(), &with, Warnings::Refuse);
    let Err(Refused::Iocp { slot, messages }) = &r else {
        panic!("{r:?}");
    };
    assert_eq!(slot, "A0");
    assert!(!messages.is_empty());
    assert!(messages.iter().all(|m| m.severity == Severity::Warning));
    assert!(r.unwrap_err().to_string().contains("has warnings"));
    assert!(!s.cpc().exists());
    assert!(s.beside().is_empty(), "{:?}", s.beside());

    let created = make(&s.cpc(), &with, Warnings::Keep).unwrap();
    assert_eq!(created.built.len(), 1);
    assert!(!created.built[0].1.is_empty());
    assert!(s.cpc().join("iocds/A0.iocds").is_file());
}

#[test]
fn paths_inside_the_directory_only() {
    let s = Scratch::new("paths");
    for bad in ["../x", "/abs", "a/../b", "./cpc.toml", ""] {
        let r = make(&s.cpc(), &files(&[(bad, "x")]), Warnings::Refuse);
        assert!(
            matches!(&r, Err(Refused::Path { path, .. }) if path == bad),
            "{bad}: {r:?}"
        );
        let r = create(
            &s.cpc(),
            &files(&[]),
            &[bad.to_string()],
            Warnings::Refuse,
            "0.0.0-test",
            at(),
        );
        assert!(
            matches!(&r, Err(Refused::Path { path, .. }) if path == bad),
            "{bad}: {r:?}"
        );
    }
    let mut twice = files(&[]);
    twice.push(("cpc.toml".to_string(), CPC.to_string()));
    let r = make(&s.cpc(), &twice, Warnings::Refuse);
    assert!(
        matches!(&r, Err(Refused::Path { path, why }) if path == "cpc.toml" && why == "given twice"),
        "{r:?}"
    );
    assert!(s.beside().is_empty());
}

#[test]
fn two_creates_of_one_name_in_one_process() {
    let s = Scratch::new("twice");
    let parent = s.0.join("cpcs");
    fs::create_dir_all(&parent).unwrap();
    let a = temporary(&parent, "ECHO").unwrap();
    let b = temporary(&parent, "ECHO").unwrap();
    assert_ne!(a, b);
    let name = a.file_name().unwrap().to_string_lossy().into_owned();
    assert!(name.starts_with(&format!("{TEMPORARY}ECHO-{}-", std::process::id())));
    // A create meanwhile is not disturbed by either.
    make(&s.cpc(), &files(&[]), Warnings::Refuse).unwrap();
    assert!(a.is_dir() && b.is_dir());
}

/// A new CPC whose list of served drives the power-on reset would refuse
/// is not created.
#[test]
fn a_wrong_list_of_served_drives_is_refused() {
    let files = [(
        "cpc.toml".to_string(),
        format!("{CPC}\n[device-server]\ndevices = [\"USER00\"]\n"),
    )];
    // The file and the key once.
    assert_eq!(
        check(&files).err().unwrap().to_string(),
        "cpc.toml: [device-server] devices: \"USER00\" is not 000 to FFF"
    );
}
