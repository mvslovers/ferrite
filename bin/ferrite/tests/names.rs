//! A CPC by its name (D251 Q5): `ferrite run`, `ferrite se` and `ferrite
//! cpc check` with the name of a directory of `$FERRITE_HOME/cpcs/`, in
//! any case, from anywhere; a directory that is there wins. And `ferrite
//! cpc list`, which says which there are.

mod common;

use std::io::Write;
use std::path::Path;
use std::process::{Command, Stdio};

use common::{Scratch, ended, printed, slashes, start_env};

/// `ferrite` with `args` in the directory `here`, which fails: what it
/// says.
fn refused(here: &Path, home: &Path, args: &[&str]) -> String {
    let out = Command::new(env!("CARGO_BIN_EXE_ferrite"))
        .args(args)
        .current_dir(here)
        .env("FERRITE_HOME", home)
        .env("XDG_STATE_HOME", home.join("state"))
        .stdin(Stdio::null())
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&out.stderr).to_string();
    assert!(!out.status.success(), "{args:?}: {text}");
    text
}

#[test]
fn a_run_takes_a_cpc_by_its_name_in_any_case() {
    let home = Scratch::new("names-run");
    let dir = home.join("cpcs/Tk5");
    std::fs::create_dir_all(dir.join("iocds")).unwrap();
    std::fs::create_dir_all(dir.join("profiles/load")).unwrap();
    common::cpc(&dir);
    let at = [("FERRITE_HOME", home.to_str().unwrap())];
    let (mut child, received) = start_env(Path::new("tK5"), &[], &at);
    let mut seen = Vec::new();
    printed(&dir, &received, &mut seen);
    writeln!(child.stdin.as_mut().unwrap(), "quit").unwrap();
    let status = ended(&mut child, &seen);
    seen.extend(received.iter());
    assert!(status.success(), "{status:?}: {seen:?}");
    // The build's line, then the directory.
    assert!(seen[0].contains("FE0004I "), "{seen:?}");
    let taken = format!(
        "FE0845I CPC tK5: {}, by its name in $FERRITE_HOME/cpcs/",
        dir.display()
    );
    assert!(slashes(&seen[1]).ends_with(&slashes(&taken)), "{seen:?}");
}

#[test]
fn a_directory_here_wins_over_a_name() {
    let d = Scratch::new("names-here");
    let [home, here] = ["home", "here"].map(|name| d.join(name));
    let cpcs = home.join("cpcs");
    for dir in [cpcs.join("tk5"), cpcs.join("bare"), here.join("tk5")] {
        std::fs::create_dir_all(dir).unwrap();
    }
    // Neither is a CPC directory's whole, so that nothing starts: what
    // is wrong with it tells which one was taken.
    std::fs::write(cpcs.join("tk5/cpc.toml"), "there = 1\n").unwrap();
    let own = here.join("tk5/cpc.toml");
    std::fs::write(&own, "here = 1\n").unwrap();
    for command in [&["run"][..], &["se"], &["cpc"], &["cpc", "check"]] {
        let said = |name| refused(&here, &home, &[command, &[name]].concat());
        let text = said("tk5");
        assert!(text.contains("`here`"), "{command:?}: {text}");
        assert!(!text.contains("FE0845I"), "{command:?}: {text}");
        // No directory here, but one there.
        let text = said("bare");
        let bare = cpcs.join("bare").display().to_string();
        assert!(text.contains(&bare), "{command:?}: {text}");
        assert_eq!(
            text.contains("FE0845I CPC bare: "),
            command == ["se"] || command == ["cpc"],
            "{command:?}: {text}"
        );
        // Neither here nor there; and a path is never a name.
        let text = said("mvs");
        assert!(
            text.contains(&format!(
                "mvs: no such directory here, and no CPC of that name in {}",
                cpcs.display()
            )),
            "{command:?}: {text}"
        );
        let text = said("nosuch.d");
        assert!(
            text.contains("nosuch.d: no such directory here; \"nosuch.d\": a CPC's name is "),
            "{command:?}: {text}"
        );
        let text = said("./bare");
        assert!(!text.contains(&bare), "{command:?}: {text}");
    }

    // The one here is no CPC directory: the other is named, not taken.
    std::fs::remove_file(&own).unwrap();
    for command in [&["run"][..], &["se"], &["cpc"], &["cpc", "check"]] {
        let text = refused(&here, &home, &[command, &["tk5"]].concat());
        assert!(
            text.contains(&format!(
                "tk5: the directory tk5 here has no cpc.toml; the CPC of that name in \
                 $FERRITE_HOME/cpcs/ is {}: give that path",
                cpcs.join("tk5").display()
            )),
            "{command:?}: {text}"
        );
    }
}

/// Two names that differ in case only, where the file system has both.
#[test]
#[cfg(target_os = "linux")]
fn two_names_that_differ_in_case_only() {
    let home = Scratch::new("names-two");
    for name in ["TK5", "tk5"] {
        let dir = home.join("cpcs").join(name);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("cpc.toml"), format!("{name} = 1\n")).unwrap();
    }
    for name in ["TK5", "tk5"] {
        let text = refused(&home, &home, &["se", name]);
        assert!(text.contains(&format!("unknown field `{name}`")), "{text}");
    }
    let text = refused(&home, &home, &["se", "Tk5"]);
    assert!(text.contains("Tk5: two CPCs of that name, "), "{text}");
}

/// `ferrite cpc list` in the directory `here`: whether it succeeds, its
/// standard output and its standard error.
fn listed(here: &Path, home: &Path) -> (bool, String, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_ferrite"))
        .args(["cpc", "list"])
        .current_dir(here)
        .env("FERRITE_HOME", home)
        .stdin(Stdio::null())
        .output()
        .unwrap();
    let text = |b: &[u8]| slashes(&String::from_utf8_lossy(b));
    (out.status.success(), text(&out.stdout), text(&out.stderr))
}

#[test]
fn the_list_of_the_cpcs() {
    let d = Scratch::new("names-list");
    // As the command sees its current directory.
    let root = ferrite_se::config::plain(&std::fs::canonicalize(&*d).unwrap());
    let [home, here] = ["home", "here"].map(|name| root.join(name));
    std::fs::create_dir_all(&here).unwrap();
    let cpcs = home.join("cpcs");
    let path = |p: std::path::PathBuf| slashes(&p.display().to_string());

    // None, and no library yet: told apart from a list.
    let (ok, out, err) = listed(&here, &home);
    assert!(ok && out.is_empty(), "{out}{err}");
    let none = format!("no CPC in {} or here; ", path(cpcs.clone()));
    assert!(err.starts_with(&none), "{err}");

    for (dir, text) in [
        (cpcs.join("TK5"), "name = \"tk5\"\nmodel = \"3033\"\n"),
        (cpcs.join("MVSCE2"), "name = \"MVSCE\"\n"),
        // One that is being written, and no CPC directory.
        (cpcs.join(".new"), "name = \"NEW\"\n"),
        (here.join("list"), "name = \"LIST\"\nmodel = \"4381\"\n"),
    ] {
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("cpc.toml"), format!("{text}storage = 16\n")).unwrap();
    }
    std::fs::create_dir_all(here.join("decks")).unwrap();
    let library = format!(
        "MVSCE2  -     {} (CPC MVSCE)\nTK5     3033  {}\n",
        path(cpcs.join("MVSCE2")),
        path(cpcs.join("TK5"))
    );
    let own = format!("list    4381  {}\n", path(here.join("list")));
    let (ok, out, err) = listed(&here, &home);
    assert!(ok && err.is_empty(), "{err}");
    assert_eq!(out, library.clone() + &own);
    // In the library each is listed once.
    assert_eq!(listed(&cpcs, &home).1, library);
    // A CPC directory of this name is given as a path.
    let text = refused(&here, &home, &["cpc", "./list"]);
    assert!(text.contains("list"), "{text}");
    assert!(!text.contains("usage"), "{text}");

    // One that does not read is told, and the others are listed.
    std::fs::write(cpcs.join("TK5/cpc.toml"), "there = 1\n").unwrap();
    let (ok, out, err) = listed(&here, &home);
    assert!(!ok);
    assert_eq!(out.lines().count(), 2, "{out}");
    assert!(
        err.contains(&path(cpcs.join("TK5/cpc.toml"))) && err.contains("`there`"),
        "{err}"
    );

    // So is a directory that cannot be read, here a link to itself, as the
    // rights of a directory do not stop root.
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink("LOOP", cpcs.join("LOOP")).unwrap();
        let (ok, out, err) = listed(&here, &home);
        assert!(!ok);
        assert_eq!(out.lines().count(), 2, "{out}");
        assert!(err.contains(&path(cpcs.join("LOOP"))), "{err}");
        // Outside the library it need not be a CPC's.
        std::fs::remove_file(cpcs.join("LOOP")).unwrap();
        std::fs::remove_dir_all(cpcs.join("TK5")).unwrap();
        std::os::unix::fs::symlink("LOOP", here.join("LOOP")).unwrap();
        let (ok, _, err) = listed(&here, &home);
        assert!(ok && err.is_empty(), "{err}");
    }
    // And a library that is there and cannot be read.
    let home = root.join("other");
    std::fs::create_dir_all(&home).unwrap();
    std::fs::write(home.join("cpcs"), "").unwrap();
    let (ok, out, err) = listed(&here, &home);
    assert!(!ok);
    assert_eq!(out, own.replace("list    ", "list  "));
    assert!(err.starts_with(&path(home.join("cpcs"))), "{err}");
}
