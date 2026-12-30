//! `ferrite --version` and `-V` print the build's line, and `ferrite run`
//! says the same line first (FE0004I), so that every log names the binary
//! that wrote it: the package's version, the commit, the target and the
//! compiler (`ferrite::version`). `--help` prints the commands.

mod common;

use std::io::Write;
use std::path::Path;
use std::process::{Command, Output};
use std::time::{Duration, Instant};

use common::{cpc, directory, ended, start_with};

fn ferrite(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_ferrite"))
        .args(args)
        .output()
        .unwrap()
}

/// Whether standard error has the whole usage as an error, the build's line
/// first: `ferrite` alone says which version it is.
fn is_the_usage(out: &Output) -> bool {
    let mut lines = std::str::from_utf8(&out.stderr).unwrap().lines();
    lines.next() == Some(&format!("FE0001E {}", ferrite::version::line()))
        && lines
            .next()
            .is_some_and(|l| l.trim_start().starts_with("usage: ferrite run "))
}

/// What `git <args>` writes in the workspace, if it ran and succeeded.
fn git(args: &[&str]) -> Option<String> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let out = Command::new("git")
        .arg("-C")
        .arg(&root)
        .args(args)
        .output()
        .ok()?;
    out.status
        .success()
        .then(|| String::from_utf8_lossy(&out.stdout).trim().to_string())
}

#[test]
fn version_and_v_print_the_build() {
    let long = ferrite(&["--version"]);
    let short = ferrite(&["-V"]);
    assert!(long.status.success(), "{long:?}");
    assert!(long.stderr.is_empty(), "{long:?}");
    assert_eq!(long, short);
    let text = String::from_utf8(long.stdout).unwrap();
    let first = text.lines().next().unwrap();
    assert_eq!(first, ferrite::version::line());
    assert_eq!(text, format!("{first}\n"));
    assert!(
        first.starts_with(&format!("ferrite {} (", env!("CARGO_PKG_VERSION"))),
        "{first}"
    );
    // In the checkout it was built from, the commit is git's HEAD. Built on
    // another host, as the tests for Windows may be, there is no checkout
    // or no git here, and nothing to compare it with.
    let commit = ferrite::version::COMMIT;
    let head = git(&["rev-parse", "--short=7", "HEAD"]);
    if cfg!(unix) && commit != "unknown" {
        assert!(head.is_some(), "git, as at the build");
    }
    if let Some(head) = head.filter(|_| commit != "unknown") {
        assert_eq!(commit.trim_end_matches("-dirty"), head, "{first}");
    }
}

#[test]
fn version_takes_nothing_more() {
    let out = ferrite(&["--version", "run"]);
    assert!(!out.status.success(), "{out:?}");
    assert!(out.stdout.is_empty(), "{out:?}");
    assert!(is_the_usage(&out), "{out:?}");
}

/// `--help`, or `-h`, anywhere: the commands, or the command's own usage,
/// on standard output, and nothing done.
#[test]
fn help_prints_the_commands() {
    let whole = "ferrite run <name|cpc-directory>";
    for (args, says) in [
        (&["--help"][..], whole),
        (&["-h"], whole),
        (&["run", "--help"], whole),
        (&["se", "nosuch", "-h"], "ferrite se <name|cpc-directory>"),
        (&["iocp", "--help"], "ferrite iocp <file>"),
        (&["facilities", "--help"], "ferrite facilities"),
        (&["cpc", "--help"], "[--standalone]"),
        (&["cpc", "new", "x", "--from", "--help"], "| --free-ports"),
        (&["image", "new", "--help"], "ferrite image new [<IMAGE>]"),
        (&["templates", "--help"], "ferrite systems fetch"),
        (&["systems", "-h"], "ferrite systems fetch"),
        (&["dasd", "init", "--help"], "types: 2314"),
        (&["import", "--help"], "ferrite import hercules"),
    ] {
        let out = ferrite(args);
        let said = String::from_utf8_lossy(&out.stdout);
        assert!(out.status.success(), "{args:?}: {out:?}");
        assert!(out.stderr.is_empty(), "{args:?}: {out:?}");
        // The whole begins with the build's line, a command's own does not.
        let usage = said
            .strip_prefix(&format!("{}\n", ferrite::version::line()))
            .unwrap_or(&said);
        assert_eq!(usage != said, usage.contains(whole), "{args:?}: {said}");
        assert!(usage.starts_with("usage: ferrite "), "{args:?}: {said}");
        assert!(said.contains(says), "{args:?}: {said}");
    }
    // A line that is wrong is still an error.
    for args in [&[][..], &["nosuch"], &["run"]] {
        let out = ferrite(args);
        assert_eq!(out.status.code(), Some(1), "{args:?}: {out:?}");
        assert!(out.stdout.is_empty(), "{args:?}: {out:?}");
        assert!(is_the_usage(&out), "{args:?}: {out:?}");
    }
}

#[test]
fn a_run_names_its_build_first() {
    let dir = directory("version-run");
    cpc(&dir);
    let (mut child, received) = start_with(&dir, &["--no-load"]);
    let mut seen = Vec::new();
    let end = Instant::now() + Duration::from_secs(30);
    while !seen.iter().any(|l: &String| l.starts_with("FE0204I")) {
        seen.extend(received.try_iter());
        assert!(Instant::now() < end, "not powered on: {seen:?}");
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(
        seen[0],
        format!("FE0004I {}", ferrite::version::line()),
        "{seen:?}"
    );
    writeln!(child.stdin.as_mut().unwrap(), "quit").unwrap();
    let status = ended(&mut child, &seen);
    assert!(status.success(), "{status:?}: {seen:?}");
}
