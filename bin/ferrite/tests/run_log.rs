//! The log of `ferrite run`, `logs/run.log`: what a run shows and what is
//! typed is in it, up to its last line after each kind of end; its message
//! at the start; `[diagnostics] run_log = false`; a directory that cannot
//! be written; and never the SE API's token.

mod common;

use std::io::Write;
use std::path::Path;
use std::sync::mpsc::Receiver;
use std::time::{Duration, Instant};

use common::{Scratch, directory, ended, slashes, start, start_env, start_with};

/// The CPC of [`common::cpc`] with an integrated console at 009, whose
/// program writes HELLO to it, without a carrier return, before the rest.
fn cpc(name: &str) -> Scratch {
    let d = directory(name);
    common::cpc(&d);
    add(
        &d,
        "emio.toml",
        "[device.\"009\"]\nbackend = \"integrated\"\n",
    );
    add(
        &d,
        "iocds/A0.iocp",
        "         CNTLUNIT CUNUMBR=001,PATH=00,SHARED=N,UNIT=3215,              X\n\
         \x20              UNITADD=((09,1))\n\
         \x20        IODEVICE ADDRESS=009,UNIT=3215,CUNUMBR=001\n",
    );
    let mut m = common::program();
    let mut put = |at: usize, b: &[u8]| m[at..at + b.len()].copy_from_slice(b);
    put(6, &[0x0C, 0x00]);
    put(0xC00, &[0xD2, 0x03, 0x00, 0x48, 0x0C, 0x20]); //  MVC   72(4),X'C20'
    put(0xC06, &[0x9C, 0x00, 0x00, 0x09]); //              SIO   X'009'
    put(0xC0A, &[0x9D, 0x00, 0x00, 0x09]); //              TIO   X'009'
    put(0xC0E, &[0x47, 0x20, 0x0C, 0x0A]); //              BC    2,X'C0A'
    put(0xC12, &[0xD2, 0x03, 0x00, 0x48, 0x0C, 0x24]); //  MVC   72(4),X'C24'
    put(0xC18, &[0x47, 0xF0, 0x08, 0x00]); //              B     X'800'
    put(0xC20, &[0x00, 0x00, 0x0C, 0x30]);
    put(0xC24, &[0x00, 0x00, 0x20, 0x00]);
    put(0xC30, &[0x01, 0x00, 0x0C, 0x40, 0x20, 0x00, 0x00, 0x05]);
    put(0xC40, &[0xC8, 0xC5, 0xD3, 0xD3, 0xD6]);
    std::fs::write(d.join("prog.bin"), m).unwrap();
    d
}

fn add(dir: &Path, name: &str, text: &str) {
    let mut was = std::fs::read_to_string(dir.join(name)).unwrap();
    was.push_str(text);
    std::fs::write(dir.join(name), was).unwrap();
}

fn log(dir: &Path) -> String {
    std::fs::read_to_string(dir.join("logs/run.log")).unwrap_or_default()
}

/// The log's lines without their times.
fn texts(log: &str) -> Vec<&str> {
    log.lines()
        .filter(|l| !l.starts_with("*** "))
        .map(|l| {
            let (time, text) = l.split_at(10);
            assert!(
                time.bytes().enumerate().all(|(i, b)| match i {
                    2 | 5 => b == b':',
                    8 | 9 => b == b' ',
                    _ => b.is_ascii_digit(),
                }),
                "{l:?}"
            );
            text
        })
        .collect()
}

/// Waits up to 30 seconds until the log has `text`: it is written while
/// the run goes on.
fn until_logged(dir: &Path, text: &str) {
    let end = Instant::now() + Duration::from_secs(30);
    while !log(dir).contains(text) {
        assert!(Instant::now() < end, "no {text}: {}", log(dir));
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// The lines of the run up to its end, and each of them in the log.
fn all_logged(dir: &Path, said: &Receiver<String>, mut seen: Vec<String>) {
    seen.extend(said.iter());
    let log = log(dir);
    let logged = texts(&log);
    for line in &seen {
        assert!(logged.contains(&line.as_str()), "{line} not in {log}");
    }
    assert!(log.ends_with('\n'), "{log}");
}

#[test]
fn what_a_run_shows_and_what_is_typed_is_in_its_log() {
    let d = cpc("run-log");
    let (mut child, said) = start(&d);
    // The console's line has no end yet, and is in the log already.
    until_logged(&d, "  HELLO");
    let mut stdin = child.stdin.take().unwrap();
    writeln!(stdin, "display prefix\n\n/typed").unwrap();
    until_logged(&d, "==> /typed\n");
    writeln!(stdin, "quit force").unwrap();
    let mut seen = Vec::new();
    let status = ended(&mut child, &seen);
    assert!(status.success(), "{status:?}");
    seen.extend(said.iter());
    let named = seen.iter().find(|l| l.starts_with("FE0238I ")).unwrap();
    assert!(
        slashes(named).contains("/logs/run.log, passwords too"),
        "{named}"
    );
    let text = log(&d);
    let mut head = text.lines();
    let first = head.next().unwrap();
    assert!(
        first.starts_with("*** 20") && first.contains(", CPC SIGTERM, ferrite "),
        "{first}"
    );
    assert!(head.next().unwrap().contains("passwords"), "{text}");
    assert!(head.nth(1).unwrap().contains("  FE0004I "), "{text}");
    let logged = texts(&text);
    let at = |line: &str| {
        logged
            .iter()
            .position(|l| *l == line)
            .unwrap_or_else(|| panic!("no {line} in {text}"))
    };
    assert!(at("HELLO") < at("==> display prefix"));
    assert!(
        logged[at("==> display prefix") + 1].starts_with("FE0306I "),
        "{text}"
    );
    assert!(at("==> /typed") < at("==> quit force"));
    assert!(logged.last().unwrap().starts_with("FE0220I "), "{text}");
    all_logged(&d, &said, seen);

    // The next run goes on in the same file, and an error that ends a run
    // is in it.
    std::fs::remove_file(d.join("vol.cckd")).unwrap();
    let (mut child, said) = start(&d);
    let status = ended(&mut child, &[]);
    assert!(!status.success());
    let now = log(&d);
    assert!(now.starts_with(&text), "{now}");
    assert!(texts(&now).last().unwrap().starts_with("FE0001E "), "{now}");
    all_logged(&d, &said, Vec::new());
}

/// The times are the host's local ones, here of a zone that `TZ` gives.
#[test]
fn the_log_has_the_local_time() {
    let d = cpc("run-log-zone");
    let (mut child, _said) = start_env(&d, &["--no-load"], &[("TZ", "XYZ-05:30")]);
    writeln!(child.stdin.take().unwrap(), "quit").unwrap();
    assert!(ended(&mut child, &[]).success());
    let log = log(&d);
    assert!(
        log.lines().next().unwrap().contains(" +05:30, CPC "),
        "{log}"
    );
}

#[test]
fn switched_off_there_is_no_log() {
    let d = cpc("run-log-off");
    add(&d, "cpc.toml", "\n[diagnostics]\nrun_log = false\n");
    let (mut child, said) = start_with(&d, &["--no-load"]);
    writeln!(child.stdin.take().unwrap(), "quit").unwrap();
    assert!(ended(&mut child, &[]).success());
    let seen: Vec<String> = said.iter().collect();
    assert!(!seen.iter().any(|l| l.contains("log")), "{seen:?}");
    assert!(!d.join("logs").exists());
}

#[test]
fn a_run_goes_on_without_a_log_that_cannot_be_written() {
    let d = cpc("run-log-unwritable");
    std::fs::write(d.join("logs"), "a file\n").unwrap();
    let (mut child, said) = start_with(&d, &["--no-load"]);
    writeln!(child.stdin.take().unwrap(), "status\nquit").unwrap();
    assert!(ended(&mut child, &[]).success());
    let seen: Vec<String> = said.iter().collect();
    let about: Vec<_> = seen.iter().filter(|l| l.contains("log")).collect();
    assert_eq!(about.len(), 1, "{seen:?}");
    assert!(
        about[0].starts_with("FE0239W the run goes on without its log: "),
        "{seen:?}"
    );
    assert!(seen.iter().any(|l| l.starts_with("FE0304I ")), "{seen:?}");
}

/// The signals' ends.
#[cfg(unix)]
mod signals {
    use super::*;
    use common::{printed, signal};

    #[test]
    fn the_last_lines_are_in_the_log_after_each_end() {
        for name in ["TERM", "HUP"] {
            let d = cpc(&format!("run-log-{name}"));
            let (mut child, said) = start(&d);
            let mut seen = Vec::new();
            printed(&d, &said, &mut seen);
            signal(&child, name);
            assert!(ended(&mut child, &seen).success());
            assert!(log(&d).contains(&format!("  FE0223I SIG{name}")));
            assert!(texts(&log(&d)).last().unwrap().starts_with("FE0220I "));
            all_logged(&d, &said, seen);
        }
        // Ctrl-C, which ends a run that is not loaded.
        let d = cpc("run-log-INT");
        let (mut child, said) = start_with(&d, &["--no-load"]);
        until_logged(&d, "  FE0204I ");
        signal(&child, "INT");
        assert!(ended(&mut child, &[]).success());
        assert!(log(&d).contains("  FE0223I Ctrl-C"), "{}", log(&d));
        all_logged(&d, &said, Vec::new());
        // Killed: what was shown before, the console's open line too, and
        // the next run begins on a line of its own.
        let d = cpc("run-log-KILL");
        let (mut child, _said) = start(&d);
        until_logged(&d, "  HELLO");
        signal(&child, "KILL");
        assert!(!ended(&mut child, &[]).success());
        let (mut child, _said) = start_with(&d, &["--no-load"]);
        until_logged(&d, "  FE0204I ");
        signal(&child, "TERM");
        assert!(ended(&mut child, &[]).success());
        texts(&log(&d));
    }

    /// A run without `--api` shows the token that an SE made before by a
    /// shell command: the log does not have it.
    #[test]
    fn a_shell_command_brings_no_token_into_the_log() {
        let d = cpc("run-log-sh");
        // The key stands before the first table.
        let text = std::fs::read_to_string(d.join("cpc.toml")).unwrap();
        std::fs::write(
            d.join("cpc.toml"),
            format!("facilities = [\"diag8\"]\n{text}\n[diag8]\nshell = true\n"),
        )
        .unwrap();
        let token = "0123456789abcdef".repeat(4);
        std::fs::write(d.join("se.token"), format!("{token}\n")).unwrap();
        let (mut child, said) = start_with(&d, &["--no-load"]);
        let mut stdin = child.stdin.take().unwrap();
        writeln!(stdin, "sh cat se.token").unwrap();
        until_logged(&d, "  FE0313I ");
        writeln!(stdin, "quit").unwrap();
        assert!(ended(&mut child, &[]).success());
        assert!(said.iter().any(|l| l.contains(&token)));
        let log = log(&d);
        assert!(log.contains("(the SE API's token)\n"), "{log}");
        assert!(!log.contains(&token), "{log}");
    }

    /// `ferrite run --api` with a terminal as its standard error, where
    /// FE0840I shows the token itself: the log has the file alone.
    #[test]
    fn the_token_is_on_the_terminal_and_not_in_the_log() {
        use rustix::pty;
        use std::io::Read;
        use std::process::{Command, Stdio};

        let d = cpc("run-log-token");
        add(&d, "cpc.toml", "\n[se]\nlisten = \"127.0.0.1:0\"\n");
        let ours = pty::openpt(pty::OpenptFlags::RDWR | pty::OpenptFlags::NOCTTY).unwrap();
        pty::grantpt(&ours).unwrap();
        pty::unlockpt(&ours).unwrap();
        let name = pty::ptsname(&ours, Vec::new()).unwrap();
        let theirs = std::fs::File::options()
            .read(true)
            .write(true)
            .open(name.to_str().unwrap())
            .unwrap();
        let mut command = Command::new(env!("CARGO_BIN_EXE_ferrite"));
        common::at_home(&mut command, &d)
            .args(["run", d.to_str().unwrap(), "--plain", "--no-load", "--api"])
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(theirs);
        let mut child = common::Run::new(command.spawn().unwrap());
        // The test's own handle of the terminal goes with the command.
        drop(command);
        let (to, shown) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let mut terminal = std::fs::File::from(ours);
            let mut bytes = [0; 4096];
            while let Ok(n @ 1..) = terminal.read(&mut bytes) {
                let _ = to.send(String::from_utf8_lossy(&bytes[..n]).into_owned());
            }
        });
        until_logged(&d, "  FE0204I ");
        // The token by a command too, which its message shows.
        let mut stdin = child.stdin.take().unwrap();
        let token = std::fs::read_to_string(d.join("se.token")).unwrap();
        let token = token.trim();
        assert_eq!(token.len(), 64);
        writeln!(stdin, "display {token}\nquit").unwrap();
        assert!(ended(&mut child, &[]).success());
        let shown: String = shown.iter().collect();
        assert!(
            shown.contains(&format!("FE0840I the SE API's token {token} is in ")),
            "{shown}"
        );
        let log = log(&d);
        assert!(log.contains("  FE0840I the SE API's token is in "), "{log}");
        assert!(log.contains("==> display (the SE API's token)\n"), "{log}");
        assert!(!log.contains(token), "{log}");
    }
}
