//! The IOCDS as the power-on reset's input (D223): each state of a slot
//! as `ferrite run` takes it (Q6), as the SE's CPC process takes it
//! (`--as-built`, D242 Q4), and the commands `ferrite iocp build`,
//! `report` and `--report` (Q8).

mod common;

use std::path::Path;
use std::process::{Command, Output};

use common::directory;
use ferrite::{slot_as_built, slot_for_power_on};
use ferrite_se::config::CpcDirectory;

// The cards keep their columns: no line ends in a backslash, which would
// take the next card's leading blanks.
const SOURCE: &str = "         ID    MSG1='SLOT TEST',MSG2='D223'
         CHPID PATH=((00,0,0)),TYPE=BY
         CNTLUNIT CUNUMBR=000,PATH=00,SHARED=N,UNIT=2821,              X
               UNITADD=((0C,4))
         IODEVICE ADDRESS=00C,UNIT=2540R,CUNUMBR=000
         IODEVICE ADDRESS=00E,UNIT=1403,CUNUMBR=000
";

/// A CPC directory with `cpc.toml` and the source of slot A0.
fn cpc(name: &str) -> common::Scratch {
    let d = directory(name);
    std::fs::write(
        d.join("cpc.toml"),
        "name = \"IOCDS\"\nmodel = \"3033\"\nstorage = 1\n\n[tn3270]\nport = 0\n",
    )
    .unwrap();
    std::fs::write(d.join("iocds/A0.iocp"), SOURCE).unwrap();
    d
}

fn file(dir: &Path, name: &str) -> String {
    std::fs::read_to_string(dir.join("iocds").join(name)).unwrap()
}

/// The power-on reset's IOCDS and its messages, as text.
fn power_on(dir: &Path) -> Result<Vec<String>, String> {
    let d = CpcDirectory::open(dir).unwrap();
    slot_for_power_on(&d, "A0").map(|(io, notes)| {
        assert_eq!(io.name, "SLOT TES");
        notes.iter().map(ToString::to_string).collect()
    })
}

/// No file is left of a write but the slot's own.
fn no_new_files(dir: &Path) {
    for e in std::fs::read_dir(dir.join("iocds")).unwrap().flatten() {
        let name = e.file_name().to_string_lossy().to_string();
        assert!(!name.starts_with('.'), "{name} left");
    }
}

/// Q6's rows through `ferrite run`'s path.
#[test]
fn each_state_of_the_slot() {
    let dir = cpc("iocds-states");
    // None: built, with its report.
    let notes = power_on(&dir).unwrap();
    assert_eq!(
        notes,
        ["FE0116I IOCDS A0 built from A0.iocp: there was none"]
    );
    let built = file(&dir, "A0.iocds");
    assert!(built.starts_with("# IOCDS A0, built by ferrite iocp from A0.iocp."));
    assert!(file(&dir, "A0.report").contains("I/O DEVICE REPORT"));
    no_new_files(&dir);
    // Current: used as it is, nothing written.
    assert_eq!(power_on(&dir).unwrap(), Vec::<String>::new());
    assert_eq!(file(&dir, "A0.iocds"), built);
    // The source changed: built again, naming the last build.
    let at = built
        .lines()
        .nth(1)
        .and_then(|l| l.split(", at = ").nth(1))
        .and_then(|l| l.split(',').next())
        .unwrap()
        .to_string();
    std::fs::write(dir.join("iocds/A0.iocp"), format!("{SOURCE}* changed\n")).unwrap();
    let notes = power_on(&dir).unwrap();
    assert_eq!(notes.len(), 1, "{notes:?}");
    assert!(
        notes[0].starts_with(&format!(
            "FE0116I IOCDS A0 built from A0.iocp: A0.iocp has changed since the build at {at} \
             (its checksum was crc32:"
        )),
        "{notes:?}"
    );
    assert_eq!(power_on(&dir).unwrap(), Vec::<String>::new());
    // No source: used, with a note.
    let source = file(&dir, "A0.iocp");
    std::fs::remove_file(dir.join("iocds/A0.iocp")).unwrap();
    let notes = power_on(&dir).unwrap();
    assert_eq!(notes.len(), 1);
    assert!(
        notes[0].starts_with("FE0120I IOCDS A0: there is no source A0.iocp; the IOCDS built at "),
        "{notes:?}"
    );
    std::fs::write(dir.join("iocds/A0.iocp"), &source).unwrap();
    // Edited by hand: refused, also when the source changed as well (the
    // IOCDS's own checksum is looked at first).
    let good = file(&dir, "A0.iocds");
    std::fs::write(
        dir.join("iocds/A0.iocds"),
        good.replace("SLOT TES", "SLOT TEX"),
    )
    .unwrap();
    for src in [source.clone(), format!("{source}* again\n")] {
        std::fs::write(dir.join("iocds/A0.iocp"), &src).unwrap();
        let e = power_on(&dir).unwrap_err();
        assert!(
            e.starts_with("FE0118E IOCDS A0 not used: it was edited by hand"),
            "{e}"
        );
    }
    std::fs::write(dir.join("iocds/A0.iocp"), &source).unwrap();
    // Of a newer format, or not TOML: refused.
    std::fs::write(
        dir.join("iocds/A0.iocds"),
        good.replace("format = 1,", "format = 2,"),
    )
    .unwrap();
    let e = power_on(&dir).unwrap_err();
    assert!(
        e.starts_with("FE0119E IOCDS A0 not used: it is of format 2"),
        "{e}"
    );
    std::fs::write(
        dir.join("iocds/A0.iocds"),
        good.replace("generated = {", "generated = ["),
    )
    .unwrap();
    let e = power_on(&dir).unwrap_err();
    assert!(
        e.starts_with("FE0119E IOCDS A0 not used: it cannot be read"),
        "{e}"
    );
    // Without a header, as before D223: built again.
    let body: String = good.lines().skip(2).map(|l| format!("{l}\n")).collect();
    std::fs::write(dir.join("iocds/A0.iocds"), body).unwrap();
    assert_eq!(
        power_on(&dir).unwrap(),
        [
            "FE0116I IOCDS A0 built from A0.iocp: the one there has no header (written by beta.3 or before)"
        ]
    );
    assert_eq!(power_on(&dir).unwrap(), Vec::<String>::new());
}

/// A source with errors builds nothing: the slot keeps its IOCDS and its
/// report, and the power-on reset is refused with the messages.
#[test]
fn a_build_with_errors_leaves_the_slot() {
    let dir = cpc("iocds-errors");
    power_on(&dir).unwrap();
    let (iocds, report) = (file(&dir, "A0.iocds"), file(&dir, "A0.report"));
    std::fs::write(
        dir.join("iocds/A0.iocp"),
        SOURCE.replace("UNIT=1403", "UNIT=1403,BOGUS=1"),
    )
    .unwrap();
    let e = power_on(&dir).unwrap_err();
    assert!(e.starts_with("IOCDS A0 has errors:\n"), "{e}");
    assert_eq!(
        (file(&dir, "A0.iocds"), file(&dir, "A0.report")),
        (iocds, report)
    );
    no_new_files(&dir);
}

/// A slot that cannot be written: the power-on reset goes on with the
/// IOCDS as built and warns. Here the report's name is
/// taken by a directory.
#[test]
fn a_slot_that_cannot_be_written() {
    let dir = cpc("iocds-unwritable");
    std::fs::create_dir(dir.join("iocds/A0.report")).unwrap();
    let notes = power_on(&dir).unwrap();
    assert_eq!(notes.len(), 2, "{notes:?}");
    assert!(
        notes[1].starts_with("FE0117W IOCDS A0 or its report not written (")
            && notes[1].contains("A0.report")
            && notes[1].ends_with("): the power-on reset uses the IOCDS as built"),
        "{notes:?}"
    );
    no_new_files(&dir);
}

/// The slot as the SE's CPC process takes it (`ferrite cpc --as-built`,
/// D242 Q4): never built nor written; a changed source is used as built
/// (its SE says so, FE0813W), an empty slot and an IOCDS edited by hand
/// are refused.
#[test]
fn the_slot_as_built() {
    let dir = cpc("iocds-as-built");
    let as_built = |dir: &Path| {
        let d = CpcDirectory::open(dir).unwrap();
        slot_as_built(&d, "A0").map(|(io, notes)| {
            assert_eq!(io.name, "SLOT TES");
            notes.iter().map(ToString::to_string).collect::<Vec<_>>()
        })
    };
    // Empty: refused, nothing built.
    let e = as_built(&dir).unwrap_err();
    assert!(e.starts_with("IOCDS A0 is empty: as built"), "{e}");
    assert!(!dir.join("iocds/A0.iocds").exists());
    // Built, then the source changed: used as built, not built again.
    power_on(&dir).unwrap();
    let built = file(&dir, "A0.iocds");
    assert_eq!(as_built(&dir).unwrap(), Vec::<String>::new());
    std::fs::write(dir.join("iocds/A0.iocp"), format!("{SOURCE}* changed\n")).unwrap();
    assert_eq!(as_built(&dir).unwrap(), Vec::<String>::new());
    assert_eq!(file(&dir, "A0.iocds"), built);
    // No source: used, with FE0120I.
    std::fs::remove_file(dir.join("iocds/A0.iocp")).unwrap();
    let notes = as_built(&dir).unwrap();
    assert!(
        notes.len() == 1 && notes[0].starts_with("FE0120I IOCDS A0: there is no source A0.iocp"),
        "{notes:?}"
    );
    // Edited by hand: refused.
    std::fs::write(
        dir.join("iocds/A0.iocds"),
        built.replace("SLOT TES", "SLOT TEX"),
    )
    .unwrap();
    let e = as_built(&dir).unwrap_err();
    assert!(
        e.starts_with("FE0118E IOCDS A0 not used: it was edited by hand"),
        "{e}"
    );
    no_new_files(&dir);
}

fn ferrite(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_ferrite"))
        .args(args)
        .output()
        .unwrap()
}

fn text(b: &[u8]) -> String {
    String::from_utf8_lossy(b).to_string()
}

/// `ferrite iocp build`, `report` and `--report` (Q8).
#[test]
fn the_commands() {
    let dir = cpc("iocds-commands");
    let d = dir.to_str().unwrap();
    // A check of the source alone writes nothing.
    let source = dir.join("iocds/A0.iocp");
    let out = ferrite(&["iocp", source.to_str().unwrap(), "--report"]);
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    let stdout = text(&out.stdout);
    assert!(stdout.contains("FERRITE IOCP"), "{stdout}");
    assert!(stdout.contains("STATEMENT LISTING, IGNORE=YES"));
    assert!(stdout.contains("REPORT SOURCE IS CARD INPUT"));
    assert!(stdout.ends_with("IOCDS SLOT TES: 1 channel paths, 1 control units, 2 devices\n"));
    assert!(!dir.join("iocds/A0.iocds").exists());
    // The report of an empty slot is refused.
    let out = ferrite(&["iocp", "report", d]);
    assert_eq!(out.status.code(), Some(1));
    assert!(text(&out.stderr).contains("IOCDS A0 is empty"));
    // The build, to the default reset profile's slot.
    let out = ferrite(&["iocp", "build", d]);
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    assert!(text(&out.stdout).contains("IOCDS A0 written: "));
    let iocds = file(&dir, "A0.iocds");
    assert!(file(&dir, "A0.report").starts_with("TIME "));
    // The stored IOCDS's reports, with the time it was written.
    let out = ferrite(&["iocp", "report", d, "A0"]);
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    let stdout = text(&out.stdout);
    assert!(stdout.contains("REPORT SOURCE IS IOCDS A0"), "{stdout}");
    assert!(stdout.contains("WRITTEN ON: TIME "));
    assert!(!stdout.contains("STATEMENT LISTING"));
    // A source with errors: 8, and the slot as it was.
    std::fs::write(&source, SOURCE.replace("UNIT=1403", "UNIT=1403,BOGUS=1")).unwrap();
    let out = ferrite(&["iocp", "build", d]);
    assert_eq!(out.status.code(), Some(8), "{out:?}");
    assert!(text(&out.stdout).contains("not written: the source has errors"));
    assert_eq!(file(&dir, "A0.iocds"), iocds);
    // A slot name that is no name.
    let out = ferrite(&["iocp", "build", d, "../A0"]);
    assert_eq!(out.status.code(), Some(1));
    // A hand edit: `ferrite iocp report` and `ferrite run` refuse it with
    // FE0118E as it is, not as FE0001E's text; the run names its build
    // first (FE0004I), then its log (FE0238I). It has no load profile, which would end it before.
    std::fs::write(&source, SOURCE).unwrap();
    std::fs::write(
        dir.join("iocds/A0.iocds"),
        iocds.replace("SLOT TES", "SLOT TEX"),
    )
    .unwrap();
    for args in [
        vec!["iocp", "report", d],
        vec!["run", d, "--plain", "--no-load"],
    ] {
        let out = ferrite(&args);
        assert_eq!(out.status.code(), Some(1), "{out:?}");
        let stderr = text(&out.stderr);
        let stderr = match stderr.splitn(3, '\n').collect::<Vec<_>>()[..] {
            [build, log, rest] if args[0] == "run" => {
                assert!(build.starts_with("FE0004I ferrite "), "{stderr}");
                assert!(log.starts_with("FE0238I "), "{stderr}");
                rest.to_string()
            }
            _ => stderr,
        };
        assert!(
            stderr.starts_with("FE0118E IOCDS A0 not used: it was edited by hand"),
            "{stderr}"
        );
    }
}
