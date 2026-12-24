//! Load during activation (D62): after the power-on reset
//! `ferrite run` loads as the reset profile's `load` says; `--no-load` and
//! `--load` come before it. Not loaded, the CPUs stay stopped (FE0204I)
//! and the program does not run until the operator's `load`; then it
//! prints its line ("READY" on the 1403). A load profile with `stop`
//! loads and leaves CPU 0 stopped until the operator's `start` (D179).

mod common;

use std::io::Write;
use std::path::Path;
use std::process::{Child, Command};
use std::sync::mpsc::Receiver;
use std::thread;
use std::time::{Duration, Instant};

use common::{Run, cpc, directory, ended, printed, slashes, start_with};

/// A CPC directory with this reset profile (none for `None`).
fn bed(name: &str, reset: Option<&str>) -> common::Scratch {
    let dir = directory(name);
    cpc(&dir);
    if let Some(text) = reset {
        std::fs::create_dir_all(dir.join("profiles/reset")).unwrap();
        std::fs::write(dir.join("profiles/reset/default.toml"), text).unwrap();
    }
    dir
}

/// Waits for a line of standard error that contains `text`.
fn line(received: &Receiver<String>, seen: &mut Vec<String>, text: &str) -> String {
    let end = Instant::now() + Duration::from_secs(30);
    loop {
        if let Some(l) = seen.iter().find(|l| l.contains(text)) {
            return l.clone();
        }
        seen.extend(received.try_iter());
        assert!(Instant::now() < end, "no line with {text:?}: {seen:?}");
        thread::sleep(Duration::from_millis(5));
    }
}

/// How many lines of the print file are the program's.
fn readies(dir: &Path) -> usize {
    std::fs::read_to_string(dir.join("prt.txt"))
        .unwrap_or_default()
        .matches("READY")
        .count()
}

/// Nothing has run a second after FE0204I: the program has not printed.
fn not_loaded(dir: &Path, received: &Receiver<String>, seen: &mut Vec<String>) -> String {
    let m = line(received, seen, "FE0204I");
    thread::sleep(Duration::from_secs(1));
    assert_eq!(readies(dir), 0, "{seen:?}");
    m
}

fn command(child: &mut Child, text: &str) {
    writeln!(child.stdin.as_mut().unwrap(), "{text}").unwrap();
}

fn quit(mut child: Run, received: &Receiver<String>, mut seen: Vec<String>) {
    command(&mut child, "quit");
    let status = ended(&mut child, &seen);
    seen.extend(received.try_iter());
    assert!(status.success(), "{status:?}: {seen:?}");
}

#[test]
fn the_reset_profile_says_no_load() {
    let dir = bed("noload-profile", Some("load = false\n"));
    let (mut child, received) = start_with(&dir, &[]);
    let mut seen = Vec::new();
    let m = not_loaded(&dir, &received, &mut seen);
    assert!(
        m.contains("not loaded (reset profile default: load = false)"),
        "{m}"
    );
    assert!(
        m.contains("by default with the load profile default"),
        "{m}"
    );
    command(&mut child, "load");
    printed(&dir, &received, &mut seen);
    line(&received, &mut seen, "FE0302I load by profile default");
    quit(child, &received, seen);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn no_load_on_the_command_line() {
    let dir = bed("noload-option", None);
    let (mut child, received) = start_with(&dir, &["--no-load"]);
    let mut seen = Vec::new();
    let m = not_loaded(&dir, &received, &mut seen);
    assert!(m.contains("not loaded (--no-load)"), "{m}");
    command(&mut child, "load");
    printed(&dir, &received, &mut seen);
    quit(child, &received, seen);
    let _ = std::fs::remove_dir_all(&dir);
}

/// A CPC of a template has no load profile until a system is put on it:
/// the run ends at once, with nothing opened, and says what to do; a
/// profile that `--load` names is only said not to be there.
#[test]
fn no_load_profile_ends_the_run_at_once() {
    let dir = bed("noload-none", None);
    let default = dir.join("profiles/load/default.toml");
    std::fs::remove_file(&default).unwrap();
    let run = |args: &[&str]| {
        let out = Command::new(env!("CARGO_BIN_EXE_ferrite"))
            .arg("run")
            .arg(&*dir)
            .args(args)
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(1), "{out:?}");
        String::from_utf8_lossy(&out.stderr).into_owned()
    };
    let said = run(&[]);
    assert!(
        said.starts_with("FE0001E the CPC has no load profile default: "),
        "{said}"
    );
    for words in ["--no-load", "ferrite image new", default.to_str().unwrap()] {
        assert!(slashes(&said).contains(&slashes(words)), "{words}: {said}");
    }
    assert_eq!(said.lines().count(), 1, "{said}");
    let said = run(&["--load", "nosuch"]);
    assert!(
        said.starts_with("FE0001E the CPC has no load profile nosuch: ")
            && said.contains("nosuch.toml is not there"),
        "{said}"
    );
    assert!(!said.contains("image new"), "{said}");
    // The operator's `load` in a run without one.
    let (mut child, received) = start_with(&dir, &["--no-load"]);
    let mut seen = Vec::new();
    line(&received, &mut seen, "FE0204I");
    command(&mut child, "load");
    line(&received, &mut seen, "the CPC has no load profile default");
    quit(child, &received, seen);
}

/// `--load other` loads although the profile says no, and is the load
/// profile of the operator's `load` without a name (the default one would
/// end in FE0300E: no device 999).
#[test]
fn load_on_the_command_line_before_the_profile() {
    let dir = bed("noload-load", Some("load = false\n"));
    std::fs::copy(
        dir.join("profiles/load/default.toml"),
        dir.join("profiles/load/other.toml"),
    )
    .unwrap();
    std::fs::write(
        dir.join("profiles/load/default.toml"),
        "address = \"999\"\n",
    )
    .unwrap();
    let (mut child, received) = start_with(&dir, &["--load", "other"]);
    let mut seen = Vec::new();
    printed(&dir, &received, &mut seen);
    seen.extend(received.try_iter());
    assert!(!seen.iter().any(|l| l.contains("FE0204I")), "{seen:?}");
    command(&mut child, "load");
    line(&received, &mut seen, "FE0302I load by profile other");
    quit(child, &received, seen);
    let _ = std::fs::remove_dir_all(&dir);
}

/// The profile names the load profile: the activation loads with it (the
/// default one would fail: no device 999), and so does the operator's
/// `load` without a name.
#[test]
fn the_reset_profile_names_the_load_profile() {
    let dir = bed("noload-named", Some("load = \"other\"\n"));
    std::fs::copy(
        dir.join("profiles/load/default.toml"),
        dir.join("profiles/load/other.toml"),
    )
    .unwrap();
    std::fs::write(
        dir.join("profiles/load/default.toml"),
        "address = \"999\"\n",
    )
    .unwrap();
    let (mut child, received) = start_with(&dir, &[]);
    let mut seen = Vec::new();
    printed(&dir, &received, &mut seen);
    // The load profile default would end in FE0300E (no device 999).
    command(&mut child, "load");
    line(&received, &mut seen, "FE0302I load by profile other");
    assert!(!seen.iter().any(|l| l.contains("FE0300E")), "{seen:?}");
    quit(child, &received, seen);
    let _ = std::fs::remove_dir_all(&dir);
}

/// A load profile with `stop = true` (D179): the activation loads with
/// it, and CPU 0 stays stopped until the operator's `start`; then the
/// program prints.
#[test]
fn a_load_and_stop_at_activation() {
    let dir = bed("noload-stop", None);
    let profile = dir.join("profiles/load/default.toml");
    let text = std::fs::read_to_string(&profile).unwrap();
    std::fs::write(&profile, format!("{text}stop = true\n")).unwrap();
    let (mut child, received) = start_with(&dir, &[]);
    let mut seen = Vec::new();
    line(&received, &mut seen, "FE0201I");
    thread::sleep(Duration::from_secs(1));
    assert_eq!(readies(&dir), 0, "{seen:?}");
    seen.extend(received.try_iter());
    assert!(!seen.iter().any(|l| l.contains("FE0204I")), "{seen:?}");
    command(&mut child, "start");
    line(&received, &mut seen, "FE0301I start");
    printed(&dir, &received, &mut seen);
    quit(child, &received, seen);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn no_load_and_load_together_are_refused() {
    let out = Command::new(env!("CARGO_BIN_EXE_ferrite"))
        .args(["run", "nowhere", "--no-load", "--load", "default"])
        .output()
        .unwrap();
    assert!(!out.status.success());
    let text = String::from_utf8_lossy(&out.stderr);
    assert!(text.contains("[--load <profile> | --no-load]"), "{text}");
}
