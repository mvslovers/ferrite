//! `ferrite import hercules`: a CPC directory from a Hercules
//! configuration, which the power-on reset of `ferrite run` takes as it
//! is.
//!
//! - The configuration of `tests/hercules/`, with a device of each kind,
//!   its volumes made here: imported, then powered on.
//! - MVS/CE's of the media directory, if `FERRITE_MEDIA` names one:
//!   imported, and powered on with empty volumes of the same types in
//!   place of its own, so that its volumes are only read, never opened.
//! - The configurations of `FERRITE_IMPORT_CONFIGS` the same way, a list
//!   of `CONFIGURATION[=IPL-DEVICE]` separated by `;`, for the systems
//!   outside it: what the import and the power-on reset said is printed.

#[path = "common/scratch.rs"]
mod scratch;

use scratch::Scratch;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::mpsc::channel;

use ferrite::{PoweredOn, power_on_reset};
use ferrite_se::config::CpcDirectory;

/// `text` with `/` for each separator of Windows' paths, also those of a
/// TOML string, which has two: a path joined there has the one it was
/// written with, `\` or `/`, in each of its parts. Elsewhere as it is.
fn slashes(text: &str) -> String {
    if cfg!(windows) {
        text.replace("\\\\", "/").replace('\\', "/")
    } else {
        text.to_owned()
    }
}

/// Whether `text` has a path in Windows' canonical form, `\\?\C:\...`,
/// which no person writes; in a TOML string its separators are doubled.
fn canonical(text: &str) -> bool {
    text.contains(r"?\")
}

/// A new scratch directory.
fn scratch(name: &str) -> Scratch {
    Scratch::new(&format!("import-{name}"))
}

/// `dir` as a program is told it that runs there: without the symbolic links
/// in it, as in macOS' directory for temporary files, `/var/folders/...` in
/// `/private/var`. On Windows as it is, where the canonical form is another.
fn resolved(dir: &Path) -> PathBuf {
    if cfg!(windows) {
        dir.to_path_buf()
    } else {
        std::fs::canonicalize(dir).unwrap()
    }
}

/// `ferrite` with arguments.
fn ferrite(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_ferrite"))
        .args(args)
        .output()
        .unwrap()
}

/// A volume of `cylinders` of a type, without labels.
fn volume(path: &Path, ty: &str, cylinders: &str) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let out = ferrite(&[
        "dasd",
        "init",
        path.to_str().unwrap(),
        ty,
        cylinders,
        "--raw",
    ]);
    assert!(out.status.success(), "{out:?}");
}

/// A 3370 volume of `blocks`, without a label, in `format` (fba, cfba).
fn fba_volume(path: &Path, blocks: &str, format: &str) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let ty = if blocks.parse::<u32>().unwrap() > ferrite_devices::fba::A1_BLOCKS {
        "3370-A2"
    } else {
        "3370"
    };
    let out = ferrite(&[
        "dasd",
        "init",
        path.to_str().unwrap(),
        ty,
        blocks,
        "--raw",
        "--format",
        format,
    ]);
    assert!(out.status.success(), "{out:?}");
}

/// The power-on reset of a CPC directory.
fn power_on(dir: &Path) -> PoweredOn {
    let d = CpcDirectory::open(dir).unwrap();
    let (events, _received) = channel();
    power_on_reset(&d, "default", events).unwrap_or_else(|e| panic!("{}: {e}", dir.display()))
}

/// The ids and texts of the notes of a power-on reset.
fn notes(on: &PoweredOn) -> String {
    on.notes
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join("\n")
}

#[test]
fn a_configuration_of_each_kind_of_device() {
    let d = scratch("kinds");
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/hercules");
    let herc = d.join("hercules");
    for f in [
        "conf/system.cnf",
        "conf/intcons.cnf",
        "conf/local/custom.cnf",
        "jcl/dummy",
    ] {
        let to = herc.join(f);
        std::fs::create_dir_all(to.parent().unwrap()).unwrap();
        std::fs::copy(fixture.join(f), to).unwrap();
    }
    for (f, ty) in [
        ("DASD/mvsres.3350", "3350"),
        ("DASD/page.3350", "3350"),
        ("DASD/pub000.3380", "3380"),
        ("DASD/pub001.3390", "3390"),
        ("DASD/sortw.220", "2314"),
        ("DASD/sortw.221", "2314"),
        ("DASD/page00.160", "3340-70"),
    ] {
        volume(&herc.join(f), ty, "2");
    }
    // The shadow files' directory, with no shadow file yet: the run
    // makes the first (D133).
    std::fs::create_dir_all(herc.join("shadow")).unwrap();

    let cpc = d.join("cpc");
    let out = ferrite(&[
        "import",
        "hercules",
        herc.join("conf/system.cnf").to_str().unwrap(),
        cpc.to_str().unwrap(),
        "--load",
        "150",
    ]);
    let report = String::from_utf8_lossy(&out.stdout).to_string();
    assert!(!canonical(&report), "{report}");
    let report = slashes(&report);
    assert_eq!(out.status.code(), Some(4), "{report}\n{out:?}");
    // The base is the directory above conf/, where the volumes are.
    let base = ferrite_se::config::plain(&std::fs::canonicalize(&herc).unwrap());
    let from = slashes(&format!("relative paths from {}", base.display()));
    assert!(report.contains(&from), "{report}");
    for expected in [
        "FE0603I conf/system.cnf:14: TZOFFSET  +0000",
        "FE0603I conf/system.cnf:12: OSTAILOR  QUIET",
        "FE0609I conf/system.cnf:35: 0151    3350",
        ": no shadow file yet; the base is not written",
        "FE0609I conf/system.cnf:39: 0191    3390    localhost:3990:0191",
        "a drive of another Ferrite CPC's device server (ckd-remote)",
        // A 3370 of the device server (D213).
        "FE0609I conf/system.cnf:40: 0192    3370    localhost:3990",
        "a drive of another Ferrite CPC's device server (fba-remote)",
        "FE0606W conf/system.cnf:38: 0190    3390",
        // Without cu=, Hercules' 3350 is on a 3830 and its 3390 on a 2107
        // (H222).
        "FE0609I conf/system.cnf:34: 0150    3350",
        "no cu=: Ferrite's 3350 is on a 3880; Hercules' default would be a 3830",
        "no cu=: Ferrite's 3390 is on a 3990; Hercules' default would be a 2107",
        "FE0604W conf/system.cnf:55: 0660    3705",
        // No CPUVERID: version code 00, not Hercules' FD (D208).
        "no CPUVERID -> 00 (Hercules' default would be FD): FD is Hercules' own; Ferrite is \
         not Hercules",
        "FE0601I the import succeeded, with ",
        "FE0603I conf/system.cnf:12: OSTAILOR  QUIET\n        a setting of Hercules itself, such as \
         its panel, logging or tuning: nothing to take over",
    ] {
        assert!(report.contains(expected), "{expected}:\n{report}");
    }

    // The files.
    let read = |f: &str| std::fs::read_to_string(cpc.join(f)).unwrap();
    assert_eq!(read("profiles/load/default.toml"), "address = \"150\"\n");
    let iocp = read("iocds/A0.iocp");
    for line in iocp.lines() {
        assert!(line.len() <= 72, "{line}");
        assert!(line.len() < 72 || line.ends_with('X'), "{line}");
    }
    assert!(
        iocp.contains("IODEVICE ADDRESS=(220,2),UNIT=2314,CUNUMBR="),
        "{iocp}"
    );
    assert!(
        iocp.contains("IODEVICE ADDRESS=(400,8),UNIT=3278,MODEL=2"),
        "{iocp}"
    );
    let cpc_toml = read("cpc.toml");
    assert!(
        cpc_toml.contains("cpu_id = \"0013400101480000\""),
        "{cpc_toml}"
    );
    assert!(cpc_toml.contains("cpus = 2"), "{cpc_toml}");
    assert!(
        cpc_toml.contains("facilities = [\"mvs-assists\", \"mvs-assists-3033x\", \"hercules-ipm-dxr\", \"tcpip\", \"diag8\"]"),
        "{cpc_toml}"
    );
    let emio = read("emio.toml");
    assert!(!canonical(&emio), "{emio}");
    // sf= and ro as D133's shadow and readonly.
    let shown = slashes(&emio);
    assert!(
        shown.contains("\n[device.\"151\"]")
            && shown.contains("/shadow/page_*.3350\"")
            && shown.contains("readonly = true"),
        "{emio}"
    );
    assert!(shown.contains("/DASD/sortw.221\""), "{emio}");
    // A drive of another CPC's device server (D135). Its power-on reset
    // asks the server, which this test has not: without the entry the
    // drive is one with no volume.
    let remote = "[device.\"191\"]\nbackend = \"ckd-remote\"\nserver = \"localhost:3990\"\n";
    assert!(emio.contains(remote), "{emio}");
    // The 3370 of the device server (D213), on its own 3880.
    let fba = "[device.\"192\"]\nbackend = \"fba-remote\"\nserver = \"localhost:3990\"\n";
    assert!(emio.contains(fba), "{emio}");
    assert!(
        iocp.contains("IODEVICE ADDRESS=192,UNIT=3370,CUNUMBR=015")
            && iocp.contains("CNTLUNIT CUNUMBR=015,PATH=01,SHARED=N,UNIT=3880"),
        "{iocp}"
    );
    std::fs::write(
        cpc.join("emio.toml"),
        emio.replace(remote, "").replace(fba, ""),
    )
    .unwrap();

    // The power-on reset takes it.
    let on = power_on(&cpc);
    let n = notes(&on);
    for expected in [
        "FE0103W device 660: UNIT=3705 is not modelled yet",
        "FE0104W device 191: no volume in emio.toml",
        "FE0104W device 192: no volume in emio.toml",
    ] {
        assert!(n.contains(expected), "{expected}:\n{n}");
    }
    assert!(!n.contains("FE0101"), "{n}");
    // The 3480 is attached, with no cartridge (D136).
    assert!(!n.contains("device 470"), "{n}");
    assert_eq!(on.console.as_ref().map(|c| c.device), Some(0x009));
    let names: Vec<String> = on
        .registry
        .entries()
        .iter()
        .map(|e| e.name.clone())
        .collect();
    assert!(names.contains(&"CONSOLE".to_string()), "{names:?}");
    assert_eq!(on.socket_readers.len(), 1);
    assert_eq!(on.telnet_lines.len(), 2);
    assert_eq!(on.bsc_lines.len(), 1);
    drop(on);

    // The directory is not written over.
    let again = ferrite(&[
        "import",
        "hercules",
        herc.join("conf/system.cnf").to_str().unwrap(),
        cpc.to_str().unwrap(),
    ]);
    assert_eq!(again.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&again.stderr).contains("FE0001E"));
    let _ = std::fs::remove_dir_all(&d);
}

/// The numbers of a report's messages, in order, with their letters.
fn numbers(report: &str) -> Vec<&str> {
    report
        .lines()
        .filter(|l| l.starts_with("FE"))
        .map(|l| l.split(' ').next().unwrap())
        .collect()
}

/// The last message (issue 132): that the import succeeded, with the
/// warnings counted by their numbers, and the next step; the warnings
/// right above it, after what is for information. A failure says that
/// nothing was imported.
#[test]
fn the_last_message() {
    let made = scratch("ending");
    let d = resolved(&made);
    let home = d.join("home");
    let import = |lines: &str, to: &Path, more: &[&str]| {
        let configuration = d.join("h.cnf");
        std::fs::write(
            &configuration,
            format!("ARCHMODE S/370\nMAINSIZE 4\nPANRATE FAST\n{lines}"),
        )
        .unwrap();
        let out = Command::new(env!("CARGO_BIN_EXE_ferrite"))
            .current_dir(&*d)
            .args(["import", "hercules", configuration.to_str().unwrap()])
            .arg(to)
            .args(more)
            .env("FERRITE_HOME", &home)
            .output()
            .unwrap();
        let [said, error] =
            [out.stdout, out.stderr].map(|t| String::from_utf8_lossy(&t).to_string());
        (out.status.code(), said, error)
    };
    let next = |said: &str| said.lines().last().unwrap().trim().to_string();
    let by_path = |name: &str| format!("`ferrite run {}`", d.join(name).display());
    volume(&d.join("res.3350"), "3350", "2");
    let disk = "0580 3420 *\n0150 3350 res.3350 cu=3880\n";

    // Nothing to look at; by the CPC's name, as it is in $FERRITE_HOME.
    let (code, said, _) = import(disk, &home.join("cpcs/GOOD"), &["--load", "150"]);
    assert_eq!(code, Some(0), "{said}");
    assert!(
        said.contains("FE0601I the import succeeded, without warnings: CPC GOOD is in "),
        "{said}"
    );
    assert!(!said.contains("right above"), "{said}");
    let information = numbers(&said).len() - 1;
    assert!(
        said.contains(&format!("for information only: {information} (")),
        "{said}"
    );
    assert_eq!(
        next(&said),
        "next: `ferrite run GOOD`, and `load` at its prompt"
    );

    // With warnings: a statement not taken over, two devices not
    // modelled, a disk that is not there.
    let lines = format!(
        "LOADPARM 0120\n{disk}0660 3705 lport=1 locncpnm=A rmtncpnm=B\n\
         0661 3705 lport=2 locncpnm=A rmtncpnm=B\n0151 3350 none.3350 cu=3880\n"
    );
    let (code, said, _) = import(
        &lines,
        &d.join("a place/WARNED"),
        &["--load", "150", "--load-at-power-on"],
    );
    assert_eq!(code, Some(4), "{said}");
    let all = numbers(&said);
    let (end, before) = all.split_last().unwrap();
    assert_eq!(*end, "FE0601I", "{said}");
    let warnings: Vec<&str> = before
        .iter()
        .copied()
        .skip_while(|n| n.ends_with('I'))
        .collect();
    assert_eq!(
        warnings,
        ["FE0602W", "FE0604W", "FE0604W", "FE0608W"],
        "{said}"
    );
    for expected in [
        "FE0601I the import succeeded, with 4 warnings to look at: CPC WARNED is in ",
        "  1 x FE0602W: statements or options not taken over",
        "  2 x FE0604W: devices that Ferrite does not model",
        "  1 x FE0608W: files or directories missing or not usable",
    ] {
        assert!(said.contains(expected), "{expected}:\n{said}");
    }
    // By its path, which a shell would take apart.
    let quote = if cfg!(windows) { '"' } else { '\'' };
    assert_eq!(
        slashes(&next(&said)),
        slashes(&format!(
            "next: see to what FE0608W tells; then `ferrite run {quote}{}{quote}`, which loads \
             the system",
            d.join("a place/WARNED").display()
        ))
    );

    // One warning; a load that would fail; a directory by its name here,
    // told by its full path, which `ferrite run` takes from anywhere.
    let (code, said, _) = import(disk, Path::new("here"), &["--load", "151"]);
    assert_eq!(code, Some(4), "{said}");
    assert!(said.contains("with 1 warning to look at: "), "{said}");
    assert_eq!(
        next(&said),
        format!(
            "next: put right the device to load from, 151 (FE0606W); then {}, and `load` at its \
             prompt",
            by_path("here")
        )
    );
    let is_in = format!("CPC HERE is in {}\n", d.join("here").display());
    assert!(said.contains(&is_in), "{said}");

    // No device to load from: the profile is to be made.
    let (code, said, _) = import(disk, Path::new("none"), &[]);
    assert!(!d.join("none/profiles/load").exists());
    assert_eq!(code, Some(0), "{said}");
    assert_eq!(
        next(&said),
        format!(
            "next: make the file profiles/load/default.toml in the CPC directory, with a line \
             such as `address = \"150\"` that names the device to load from; then {}, and `load` \
             at its prompt",
            by_path("none")
        )
    );

    // The example is a disk that can be loaded from: in channel set 0.
    volume(&d.join("other.3350"), "3350", "2");
    let (_, said, _) = import(
        "NUMCPU 2\n0580 3420 *\n1:0140 3350 other.3350 cu=3880\n0250 3350 res.3350 cu=3880\n",
        Path::new("sets"),
        &[],
    );
    assert!(said.contains("as `address = \"250\"` that names"), "{said}");
    // Without a disk that has its image, another one, else a tape drive.
    for (lines, to, address) in [
        ("0580 3420 *\n0251 3350 none.3350\n", "missing", "251"),
        ("0580 3420 *\n", "tape", "580"),
    ] {
        let (_, said, _) = import(lines, Path::new(to), &[]);
        let expected = format!("as `address = \"{address}\"` that names");
        assert!(said.contains(&expected), "{expected}:\n{said}");
    }

    // Failures: the directory is there, and no configuration.
    let (code, said, error) = import(disk, Path::new("none"), &[]);
    assert_eq!((code, said.as_str()), (Some(1), ""));
    assert!(
        error.starts_with("FE0001E the import failed, and no CPC was written: none: "),
        "{error}"
    );
    let out = ferrite(&["import", "hercules", d.join("no.cnf").to_str().unwrap()]);
    assert_eq!(out.status.code(), Some(1));
    let error = String::from_utf8_lossy(&out.stderr).to_string();
    assert!(
        error.starts_with("FE0001E the import failed, and no CPC was written: ")
            && error.contains("no.cnf: no such file"),
        "{error}"
    );
}

/// The last message names the CPC so that `ferrite run` finds it from any
/// directory: by its name alone only where that is a CPC of
/// `$FERRITE_HOME/cpcs/`, else by its full path.
#[test]
fn the_command_runs_the_cpc_from_anywhere() {
    let made = scratch("anywhere");
    let d = resolved(&made);
    let home = d.join("home");
    let cpcs = home.join("cpcs");
    std::fs::create_dir_all(&cpcs).unwrap();
    std::fs::create_dir_all(d.join("below")).unwrap();
    std::fs::write(d.join("h.cnf"), "000C 3505 *\n0580 3420 *\n").unwrap();
    // The last message of an import from the directory `from`: where the
    // CPC is, and the command.
    let import = |from: &Path, to: &str| {
        let out = Command::new(env!("CARGO_BIN_EXE_ferrite"))
            .current_dir(from)
            // The word in any case.
            .args(["import", "Hercules"])
            .arg(d.join("h.cnf"))
            .args([to, "--load", "580", "--free-ports"])
            .env("FERRITE_HOME", &home)
            .output()
            .unwrap();
        let said = String::from_utf8_lossy(&out.stdout).to_string();
        assert!(out.stderr.is_empty(), "{out:?}");
        let place = said
            .lines()
            .find_map(|l| l.split_once(" is in "))
            .unwrap_or_else(|| panic!("{said}"))
            .1
            .to_string();
        let command = said.rsplit('`').nth(3).unwrap().to_string();
        (place, command)
    };
    let path = |p: PathBuf| p.display().to_string();
    // In the home, given relative to it: by the name.
    let known = import(&cpcs, "KNOWN");
    assert_eq!(
        known,
        (path(cpcs.join("KNOWN")), "ferrite run KNOWN".into())
    );
    // Beside it: by the path.
    let mvs = path(d.join("mvs"));
    assert_eq!(
        import(&d, "mvs"),
        (mvs.clone(), format!("ferrite run {mvs}"))
    );
    // With `..`: without it.
    let (place, command) = import(&d.join("below"), "../up");
    assert_eq!(command, format!("ferrite run {place}"));
    assert!(!place.contains("..") && Path::new(&place).is_absolute());
    assert!(
        Path::new(&place).join("cpc.toml").exists() && place.ends_with("up"),
        "{place}"
    );
    // A name that another CPC has in the current directory.
    import(&d, "TWICE");
    let twice = path(cpcs.join("TWICE"));
    assert_eq!(
        import(&d, &twice),
        (twice.clone(), format!("ferrite run {twice}"))
    );
}

/// A file that is no Hercules configuration makes no CPC (issue 113), nor
/// does one whose devices are in a file that is not there, which is told.
#[test]
fn a_file_without_a_device_is_refused() {
    let d = scratch("no-device");
    let import = |text: &str| {
        std::fs::write(d.join("a.cnf"), text).unwrap();
        let out = ferrite(&[
            "import",
            "hercules",
            d.join("a.cnf").to_str().unwrap(),
            d.join("cpc").to_str().unwrap(),
        ]);
        let error = String::from_utf8_lossy(&out.stderr).to_string();
        assert_eq!(out.status.code(), Some(1), "{out:?}");
        assert!(out.stdout.is_empty(), "{out:?}");
        assert!(!d.join("cpc").exists());
        assert!(
            error.starts_with("FE0001E the import failed, and no CPC was written: ")
                && error.contains("a.cnf: no device statement in it"),
            "{error}"
        );
        error
    };
    import("# A title\n\nWhat it is, in a few words.\n\n```sh\ncargo build --release\n```\n");
    import("");
    // Words that are hexadecimal digits begin no device statement.
    let error = import("A file of text.\nAdd nothing to it.\n");
    assert!(error.contains("a.cnf:2: Add nothing to it."), "{error}");
    let error = import(&"A file of text.\n".repeat(12));
    assert_eq!(error.matches("A file of text.").count(), 10, "{error}");
    assert!(error.ends_with("and 2 more\n"), "{error}");
    // A configuration whose devices are all left out: which, and why.
    let error = import("ARCHMODE S/370\n0009 3215-X\n0700 HTTP\n");
    for left_out in [
        "a.cnf:2: 0009 3215-X\n        3215-X: no device type the import knows: left out",
        "a.cnf:3: 0700 HTTP\n",
    ] {
        assert!(error.contains(left_out), "{left_out}:\n{error}");
    }
    assert!(
        !error.contains("is it a Hercules configuration?"),
        "{error}"
    );
    let error = import("ARCHMODE S/370\nINCLUDE none/devices.cnf\n");
    assert!(
        error.contains("a.cnf:2: INCLUDE none/devices.cnf: no such file"),
        "{error}"
    );
}

/// A line that is wrong is told what is wrong with it, above the usage.
/// `--help` has a line for every option of the usage.
#[test]
fn a_wrong_line_and_the_help() {
    // Put together, so that the reference test does not take it for one.
    let unknown = ["-", "-lod"].concat();
    for (args, what) in [
        (&[][..], "what to import from is missing: hercules"),
        (&["mvs.cnf"], "mvs.cnf: Ferrite imports from hercules only"),
        (
            &["hercules"],
            "the Hercules configuration to import is missing",
        ),
        (&["hercules", "a", &unknown], "--lod: no such option"),
        (&["hercules", "a", "--load"], "--load: its value is missing"),
        (
            &["hercules", "a", "b", "150"],
            "150: one word too many after the configuration and the directory",
        ),
        (
            &["hercules", "a", "--port-offset"],
            "--port-offset: its value is missing",
        ),
        (
            &["hercules", "a", "--port-offset", "x"],
            "--port-offset x: an offset from 0 to 65535",
        ),
        (
            &["hercules", "a", "--port-offset", "1", "--free-ports"],
            "--port-offset and --free-ports: one of them, once",
        ),
    ] {
        let out = ferrite(&[&["import"], args].concat());
        let error = String::from_utf8_lossy(&out.stderr).to_string();
        assert_eq!(out.status.code(), Some(1), "{error}");
        let mut lines = error.lines();
        assert_eq!(lines.next(), Some(format!("FE0001E {what}").as_str()));
        assert!(error.contains("usage: ferrite import hercules"), "{error}");
        assert!(error.contains("ferrite import --help"), "{error}");
    }
    let out = ferrite(&["import", "--help"]);
    let help = String::from_utf8_lossy(&out.stdout).to_string();
    let mut options = 0;
    for word in ferrite::import::USAGE.split(['[', ']', '|', ' ', '\n']) {
        if word.starts_with("--") {
            options += 1;
            assert!(help.contains(&format!("\n  {word} ")), "{word}:\n{help}");
        }
    }
    assert_eq!(options, 7);
    for operand in ["<configuration>", "<directory>"] {
        assert!(help.contains(&format!("\n  {operand} ")), "{help}");
    }
    assert!(
        help.contains("\nexample:\n  ferrite import hercules "),
        "{help}"
    );
    assert!(help.lines().all(|l| l.len() <= 80), "{help}");
}

/// The ports moved at the import (D251 Q8): each by the offset, the SE's
/// default one too, the partner of a moved `lport` named; `--free-ports`
/// away from the ports of a CPC of `$FERRITE_HOME/cpcs/`; one of the two,
/// once. The displays keep the group the configuration names.
#[test]
fn the_ports_are_moved() {
    let d = scratch("ports");
    let configuration = d.join("ports.cnf");
    std::fs::write(
        &configuration,
        "ARCHMODE S/370\nMAINSIZE 4\nCNSLPORT 3271\n000C 3505 3505 sockdev ascii eof\n\
         00C0.2 3270\n03C0.2 3270 TCAM\n0500 CTCE 30882 192.0.2.1 30880\n",
    )
    .unwrap();
    let home = d.join("home");
    let import = |to: &Path, more: &[&str]| {
        let out = Command::new(env!("CARGO_BIN_EXE_ferrite"))
            .args(["import", "hercules", configuration.to_str().unwrap()])
            .arg(to)
            .args(more)
            .env("FERRITE_HOME", &home)
            .output()
            .unwrap();
        let said = [out.stdout, out.stderr].map(|t| String::from_utf8_lossy(&t).to_string());
        (out.status.code(), said.concat())
    };
    let read = |dir: &Path, f: &str| {
        let text = std::fs::read_to_string(dir.join(f)).unwrap();
        text.parse::<toml::Table>().unwrap()
    };
    let ports = |dir: &Path| {
        let (cpc, emio) = (read(dir, "cpc.toml"), read(dir, "emio.toml"));
        let device = |n: &str, key: &str| emio["device"][n][key].as_integer().unwrap();
        (
            cpc["tn3270"]["port"].as_integer().unwrap(),
            cpc["se"]["listen"].as_str().unwrap().to_string(),
            [
                device("00C", "port"),
                device("500", "lport"),
                device("500", "rport"),
            ],
        )
    };

    let one = home.join("cpcs/ONE");
    let (code, said) = import(&one, &["--port-offset", "20000"]);
    // The partner's rport is to follow: a warning.
    assert_eq!(code, Some(4), "{said}");
    assert_eq!(
        ports(&one),
        (23271, "127.0.0.1:29950".into(), [23505, 50882, 30880])
    );
    for expected in [
        "FE0839I the ports of ONE moved by 20000: cpc.toml [tn3270] port 3271 to 23271; ",
        "FE0838W emio.toml [device.\"500\"] lport: port 30882 is 50882 now; its partner at \
         192.0.2.1:30880 reaches it as its `rport`: set that to 50882",
        ": CPC ONE is in ",
    ] {
        assert!(said.contains(expected), "{expected}:\n{said}");
    }
    // The group of the configuration; none where it names none.
    let emio = read(&one, "emio.toml");
    for n in ["3C0", "3C1"] {
        assert_eq!(emio["device"][n]["group"].as_str(), Some("TCAM"));
    }
    for n in ["0C0", "0C1"] {
        let entry = emio["device"].get(n);
        assert!(entry.is_none_or(|e| e.get("group").is_none()), "{emio:?}");
    }

    let two = d.join("two");
    let (_, said) = import(&two, &["--port-offset", "20000"]);
    assert!(
        said.contains("ports of TWO are the CPC ONE's as well"),
        "{said}"
    );
    let three = d.join("three");
    let (_, said) = import(&three, &["--free-ports"]);
    assert!(
        said.contains("FE0839I the ports of THREE moved by "),
        "{said}"
    );
    assert!(!said.contains("the CPC ONE's"), "{said}");

    // Refused, and nothing written.
    let four = d.join("four");
    for (more, why) in [
        (
            &["--port-offset", "1", "--free-ports"][..],
            "one of them, once",
        ),
        (&["--free-ports", "--free-ports"], "one of them, once"),
        (&["--port-offset", "70000"], "an offset from 0 to 65535"),
        (&["--port-offset", "60000"], "65535"),
    ] {
        let (code, said) = import(&four, more);
        assert_eq!(code, Some(1), "{more:?}: {said}");
        assert!(said.contains(why), "{more:?}: {said}");
        assert!(!four.exists(), "{more:?}");
    }
}

/// The 3370 (D140): a plain image's part by origin and numblks, a CFBA
/// image with its shadow files; each 3370 on a 3880 apart from the
/// 3350's, as a storage director attaches one of them (GA26-1661-9 p.
/// 1-1); not attached what Hercules refuses too (origin for a CFBA
/// image, sf= for a plain one), an image larger than the A2 (H139), and
/// what `ferrite run` would refuse of drives on one file: overlapping
/// parts of a plain image, a file that one of them writes (N57, D133:
/// a CFBA base written while it has no shadow file, a new shadow file of
/// one template, a CKD image).
#[test]
fn the_3370() {
    let d = scratch("3370");
    let herc = d.join("hercules");
    std::fs::create_dir_all(herc.join("shadow")).unwrap();
    volume(&herc.join("res.3350"), "3350", "2");
    fba_volume(&herc.join("mini.fba"), "1000", "fba");
    fba_volume(&herc.join("part.fba"), "1000", "fba");
    fba_volume(&herc.join("vol.cfba"), "2000", "cfba");
    fba_volume(&herc.join("other.cfba"), "2000", "cfba");
    fba_volume(&herc.join("cu.cfba"), "2000", "cfba");
    fba_volume(&herc.join("pair.cfba"), "2000", "cfba");
    fba_volume(&herc.join("ro.cfba"), "2000", "cfba");
    std::fs::File::create(herc.join("big.fba"))
        .unwrap()
        .set_len(800_000 * 512)
        .unwrap();
    std::fs::copy(herc.join("big.fba"), herc.join("bigpart.fba")).unwrap();
    let configuration = herc.join("fba.cnf");
    std::fs::write(
        &configuration,
        "ARCHMODE S/370\nMAINSIZE 4\n0580 3420 *\n\
         0150 3350 res.3350\n\
         0151 3370 mini.fba 10 100\n\
         0152 3370 part.fba 990\n\
         0153 3370 vol.cfba sf=shadow/vol_*.cfba\n\
         0154 3370 other.cfba 10 100\n\
         0155 3370 mini.fba sf=shadow/mini_*.fba\n\
         0156 3370 big.fba\n\
         0157 3370 bigpart.fba 0 700000\n\
         0158 3370 cu.cfba cu=3990\n\
         0159 3370 mini.fba 50 100\n\
         015A 3370 mini.fba 110 100\n\
         015B 3370 vol.cfba\n\
         015C 3370 pair.cfba sf=shadow/pair_*.cfba\n\
         015D 3370 pair.cfba sf=shadow/pair_*.cfba\n\
         015E 3370 ro.cfba ro sf=shadow/r_*.cfba\n\
         015F 3370 ro.cfba ro sf=shadow/../shadow/r_*.cfba\n\
         0160 3370 ro.cfba ro sf=shadow/q_*.cfba\n\
         0161 3350 res.3350\n",
    )
    .unwrap();
    let cpc = d.join("cpc");
    let out = ferrite(&[
        "import",
        "hercules",
        configuration.to_str().unwrap(),
        cpc.to_str().unwrap(),
    ]);
    let report = String::from_utf8_lossy(&out.stdout).to_string();
    assert!(!canonical(&report), "{report}");
    let report = slashes(&report);
    assert_eq!(out.status.code(), Some(4), "{report}\n{out:?}");
    assert!(!report.contains("FE0604W"), "{report}");
    for expected in [
        "FE0609I fba.cnf:7: 0153 3370 vol.cfba sf=shadow/vol_*.cfba",
        ": no shadow file yet",
        "FE0608W fba.cnf:8: 0154 3370 other.cfba 10 100",
        "origin and blocks are for a plain FBA image",
        "FE0608W fba.cnf:9: 0155 3370 mini.fba sf=shadow/mini_*.fba",
        "sf= needs a CFBA image",
        "FE0608W fba.cnf:10: 0156 3370 big.fba",
        "800000 blocks, more than the 3370 A2's 712752; not attached",
        "FE0606W fba.cnf:12: 0158 3370 cu.cfba cu=3990",
        "cu=3990: Ferrite's 3370 is on a 3880",
        "FE0608W fba.cnf:13: 0159 3370 mini.fba 50 100",
        "mini.fba: blocks 50 to 109 of ",
        "/mini.fba are device 151's too: the FBA devices of one image have blocks of their own; not attached",
        "FE0608W fba.cnf:15: 015B 3370 vol.cfba",
        "/vol.cfba is opened by device 153 too, and each of them writes it: a file that a \
         drive writes is that drive's alone; not attached",
        // Both write the base, which has no shadow file yet.
        "FE0608W fba.cnf:17: 015D 3370 pair.cfba sf=shadow/pair_*.cfba",
        "/pair.cfba is opened by device 15C too, and each of them writes it",
        // Both would make the same new shadow file, its directory named
        // otherwise.
        "FE0608W fba.cnf:19: 015F 3370 ro.cfba ro sf=shadow/../shadow/r_*.cfba",
        "/shadow/r_1.cfba is opened by device 15E too, and each of them writes it",
        "FE0608W fba.cnf:21: 0161 3350 res.3350",
        "/res.3350 is opened by device 150 too, and each of them writes it",
    ] {
        assert!(report.contains(expected), "{expected}:\n{report}");
    }
    let read = |f: &str| std::fs::read_to_string(cpc.join(f)).unwrap();
    let emio = slashes(&read("emio.toml"));
    for expected in [
        "[device.\"151\"]\nbackend = \"fba\"\n",
        "/mini.fba\"\norigin = 10\nblocks = 100\n",
        "/part.fba\"\norigin = 990\n\n",
        "/vol.cfba\"\nshadow = \"",
        "/shadow/vol_*.cfba\"\n",
        "/bigpart.fba\"\nblocks = 700000\n",
        "[device.\"15A\"]\nbackend = \"fba\"\n",
        "/mini.fba\"\norigin = 110\nblocks = 100\n",
    ] {
        assert!(emio.contains(expected), "{expected}:\n{emio}");
    }
    for absent in [
        "[device.\"154\"]",
        "[device.\"155\"]",
        "[device.\"156\"]",
        "[device.\"159\"]",
        "[device.\"15B\"]",
        "[device.\"15D\"]",
        "[device.\"15F\"]",
        "[device.\"161\"]",
    ] {
        assert!(!emio.contains(absent), "{absent}:\n{emio}");
    }
    // The 3350's control unit is not the 3370s'.
    let iocp = read("iocds/A0.iocp");
    let control = |device: &str| {
        let line = iocp
            .lines()
            .find(|l| l.contains(&format!("IODEVICE ADDRESS={device}")))
            .unwrap_or_else(|| panic!("{device}:\n{iocp}"));
        line.split("CUNUMBR=").nth(1).unwrap().to_string()
    };
    assert!(iocp.contains("UNIT=3370"), "{iocp}");
    assert_ne!(control("150,"), control("(151,"), "{iocp}");
    // The power-on reset takes it, the images found.
    // 151 and 15A on one plain image, each with its part (N57); 15E and
    // 160 read one base, each with shadow files of its own.
    let mut attached = vec!["151", "152", "153", "157", "158", "15C", "15E", "160"];
    if cfg!(windows) {
        // Several FBA devices cannot share a plain image there that one of
        // them writes: the lock of the first holds against the others.
        let written = read("emio.toml");
        let alone: Vec<&str> = written
            .split_inclusive("\n\n")
            .filter(|entry| !entry.contains("[device.\"15A\"]"))
            .collect();
        let alone = alone.concat();
        assert_ne!(alone, written, "15A left out");
        std::fs::write(cpc.join("emio.toml"), alone).unwrap();
    } else {
        attached.push("15A");
    }
    let on = power_on(&cpc);
    let n = notes(&on);
    for device in attached {
        let told = format!("device {device}:");
        assert!(!n.lines().any(|l| l.contains(&told)), "{device}:\n{n}");
    }
    assert!(
        n.contains("FE0110I 2 disks write their shadow files, their images are only read: 15E 160"),
        "{n}"
    );
    assert!(
        n.contains("FE0104W device 154: no volume in emio.toml"),
        "{n}"
    );
    drop(on);
    let _ = std::fs::remove_dir_all(&d);
}

/// The 0671 (D142): a Hercules `0671` line is the 0671 on a 3880, its
/// model by the image (N95); an image larger than the 0671-04 is not
/// attached (H139), and `cu=` other than a 3880 is changed.
#[test]
fn the_0671() {
    let d = scratch("0671");
    let herc = d.join("hercules");
    std::fs::create_dir_all(&herc).unwrap();
    let init = |file: &str, ty: &str, format: &str| {
        let out = ferrite(&[
            "dasd",
            "init",
            herc.join(file).to_str().unwrap(),
            ty,
            "--raw",
            "--format",
            format,
        ]);
        assert!(out.status.success(), "{out:?}");
    };
    init("p370.fba", "0671-04", "fba");
    init("c08.cfba", "0671-08", "cfba");
    init("cu.cfba", "0671", "cfba");
    std::fs::File::create(herc.join("big.fba"))
        .unwrap()
        .set_len(700_000 * 512)
        .unwrap();
    let configuration = herc.join("p370.cnf");
    std::fs::write(
        &configuration,
        "ARCHMODE S/370\nMAINSIZE 4\n0580 3420 *\n\
         0140 0671 p370.fba\n\
         0141 0671 c08.cfba\n\
         0142 0671 big.fba\n\
         0143 0671 cu.cfba cu=3990\n",
    )
    .unwrap();
    let cpc = d.join("cpc");
    let out = ferrite(&[
        "import",
        "hercules",
        configuration.to_str().unwrap(),
        cpc.to_str().unwrap(),
    ]);
    let report = String::from_utf8_lossy(&out.stdout).to_string();
    assert!(!report.contains("FE0604W"), "{report}");
    for expected in [
        "FE0608W p370.cnf:6: 0142 0671 big.fba",
        "700000 blocks, more than the 0671-04's 624456; not attached",
        "FE0606W p370.cnf:7: 0143 0671 cu.cfba cu=3990",
        "cu=3990: Ferrite's 0671 is on a 3880",
    ] {
        assert!(report.contains(expected), "{expected}:\n{report}");
    }
    let emio = std::fs::read_to_string(cpc.join("emio.toml")).unwrap();
    for expected in [
        "[device.\"140\"]\nbackend = \"fba\"\n",
        "[device.\"141\"]\nbackend = \"fba\"\n",
        "[device.\"143\"]\nbackend = \"fba\"\n",
    ] {
        assert!(emio.contains(expected), "{expected}:\n{emio}");
    }
    assert!(!emio.contains("[device.\"142\"]"), "{emio}");
    let iocp = std::fs::read_to_string(cpc.join("iocds/A0.iocp")).unwrap();
    assert!(iocp.contains("UNIT=0671"), "{iocp}");
    assert!(iocp.contains("UNIT=3880"), "{iocp}");
    // The power-on reset takes them: the 0671-04 and the 0671-08 by
    // their images.
    let on = power_on(&cpc);
    let n = notes(&on);
    for device in ["140", "141", "143"] {
        assert!(!n.contains(&format!("device {device}:")), "{device}:\n{n}");
    }
    drop(on);
    let _ = std::fs::remove_dir_all(&d);
}

/// The 9332, 9335, 9336 and 3310 (D146): a Hercules `9332`, `9335` or
/// `9336` line is the device on a 6310, a `3310` line on a 3880, its model
/// by the image (N100); an image larger than the largest model is not
/// attached (H139), and `cu=` other than the device's is changed.
#[test]
fn the_933x() {
    let d = scratch("933x");
    let herc = d.join("hercules");
    std::fs::create_dir_all(&herc).unwrap();
    let init = |file: &str, ty: &str| {
        let out = ferrite(&[
            "dasd",
            "init",
            herc.join(file).to_str().unwrap(),
            ty,
            "--raw",
        ]);
        assert!(out.status.success(), "{out:?}");
    };
    init("a.cfba", "9332-600");
    init("b.cfba", "9335");
    init("c.cfba", "9336-20");
    init("d.cfba", "9336");
    init("e.cfba", "3310");
    init("f.cfba", "3310");
    std::fs::File::create(herc.join("big.fba"))
        .unwrap()
        .set_len(600_000 * 512)
        .unwrap();
    let configuration = herc.join("vm.cnf");
    std::fs::write(
        &configuration,
        "ARCHMODE S/370\nMAINSIZE 4\n0580 3420 *\n\
         0200 9332 a.cfba\n\
         0201 9335 b.cfba\n\
         0202 9336 c.cfba\n\
         0203 9332 big.fba\n\
         0204 9336 d.cfba cu=3880\n\
         0205 3310 e.cfba\n\
         0206 3310 f.cfba cu=6310\n",
    )
    .unwrap();
    let cpc = d.join("cpc");
    let out = ferrite(&[
        "import",
        "hercules",
        configuration.to_str().unwrap(),
        cpc.to_str().unwrap(),
    ]);
    let report = String::from_utf8_lossy(&out.stdout).to_string();
    assert!(!report.contains("FE0604W"), "{report}");
    for expected in [
        "FE0608W vm.cnf:7: 0203 9332 big.fba",
        "600000 blocks, more than the 9332-600's 554800; not attached",
        "FE0606W vm.cnf:8: 0204 9336 d.cfba cu=3880",
        "cu=3880: Ferrite's 9336 is on a 6310",
        "FE0606W vm.cnf:10: 0206 3310 f.cfba cu=6310",
        "cu=6310: Ferrite's 3310 is on a 3880",
    ] {
        assert!(report.contains(expected), "{expected}:\n{report}");
    }
    let emio = std::fs::read_to_string(cpc.join("emio.toml")).unwrap();
    for device in ["200", "201", "202", "204", "205", "206"] {
        let expected = format!("[device.\"{device}\"]\nbackend = \"fba\"\n");
        assert!(emio.contains(&expected), "{expected}:\n{emio}");
    }
    assert!(!emio.contains("[device.\"203\"]"), "{emio}");
    let iocp = std::fs::read_to_string(cpc.join("iocds/A0.iocp")).unwrap();
    for unit in [
        "UNIT=9332",
        "UNIT=9335",
        "UNIT=9336",
        "UNIT=6310",
        "UNIT=3310",
        "UNIT=3880",
    ] {
        assert!(iocp.contains(unit), "{unit}:\n{iocp}");
    }
    // The power-on reset takes them, each model by its image.
    let on = power_on(&cpc);
    let n = notes(&on);
    for device in ["200", "201", "202", "204", "205", "206"] {
        assert!(!n.contains(&format!("device {device}:")), "{device}:\n{n}");
    }
    drop(on);
    let _ = std::fs::remove_dir_all(&d);
}

/// The device type of an image for `ferrite dasd init`, by its header.
fn image_type(path: &Path) -> Option<&'static str> {
    let mut f = std::fs::File::open(path).ok()?;
    let (header, _, _) = ferrite_media::ckd::inspect(&mut f).ok()?;
    Some(match header.device_type {
        0x14 => "2314",
        0x30 => "3330",
        0x50 => "3350",
        0x80 => "3380",
        0x90 => "3390",
        _ => return None,
    })
}

/// A copy of the CPC directory `dir` whose volumes are new empty ones
/// of the same types, and whose tapes are new empty files, so that the
/// power-on reset opens none of the configuration's own.
fn with_empty_media(dir: &Path, to: &Path) {
    std::fs::create_dir_all(to.join("media")).unwrap();
    for entry in walk(dir) {
        let rel = entry.strip_prefix(dir).unwrap();
        let target = to.join(rel);
        std::fs::create_dir_all(target.parent().unwrap()).unwrap();
        std::fs::copy(&entry, &target).unwrap();
    }
    let text = std::fs::read_to_string(dir.join("emio.toml")).unwrap();
    let mut emio: toml::Table = toml::from_str(&text).unwrap();
    if let Some(toml::Value::Table(devices)) = emio.get_mut("device") {
        for (number, device) in devices.iter_mut() {
            let toml::Value::Table(t) = device else {
                continue;
            };
            let backend = t.get("backend").and_then(|b| b.as_str()).unwrap_or("");
            let path = t.get("path").and_then(|p| p.as_str()).map(PathBuf::from);
            match (backend, path) {
                ("ckd", Some(p)) => {
                    let ty = image_type(&p).expect("an image of a known type");
                    let new = to.join(format!("media/{number}.cckd"));
                    volume(&new, ty, "2");
                    t.insert("path".into(), new.to_string_lossy().to_string().into());
                }
                // An FBA volume: a new CFBA image of the device's blocks,
                // whole, without shadow files (D140).
                ("fba", Some(p)) => {
                    let origin = t.get("origin").and_then(|v| v.as_integer()).unwrap_or(0);
                    let blocks = t.get("blocks").and_then(|v| v.as_integer());
                    let image = ferrite_media::fba::FbaImage::open(
                        std::fs::File::open(&p).unwrap(),
                        origin as u32,
                        blocks.map(|b| b as u32),
                    )
                    .unwrap();
                    let new = to.join(format!("media/{number}.cfba"));
                    fba_volume(&new, &image.blocks().to_string(), "cfba");
                    for key in ["origin", "blocks", "shadow", "readonly"] {
                        t.remove(key);
                    }
                    t.insert("path".into(), new.to_string_lossy().to_string().into());
                }
                ("tape", Some(_)) => {
                    let new = to.join(format!("media/{number}.aws"));
                    std::fs::write(&new, "").unwrap();
                    t.insert("path".into(), new.to_string_lossy().to_string().into());
                }
                _ => {}
            }
        }
    }
    std::fs::write(to.join("emio.toml"), toml::to_string(&emio).unwrap()).unwrap();
}

/// The files below a directory.
fn walk(dir: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    for e in std::fs::read_dir(dir).unwrap().flatten() {
        let p = e.path();
        if p.is_dir() {
            std::fs::create_dir_all(&p).unwrap();
            out.extend(walk(&p));
        } else {
            out.push(p);
        }
    }
    out
}

/// Imports a configuration and powers it on with empty media: the
/// import's report and the power-on reset's notes.
fn import_and_power_on(configuration: &Path, load: Option<&str>, name: &str) -> (String, String) {
    let d = scratch(name);
    let cpc = d.join("cpc");
    let mut args = vec![
        "import",
        "hercules",
        configuration.to_str().unwrap(),
        cpc.to_str().unwrap(),
    ];
    if let Some(l) = load {
        args.extend(["--load", l]);
    }
    let out = ferrite(&args);
    let report = String::from_utf8_lossy(&out.stdout).to_string();
    assert!(
        matches!(out.status.code(), Some(0 | 4)),
        "{}: {report}\n{}",
        configuration.display(),
        String::from_utf8_lossy(&out.stderr)
    );
    // Empty directories of the print and punch files are copied too.
    let copy = d.join("copy");
    with_empty_media(&cpc, &copy);
    for sub in ["printers", "punchcards"] {
        if cpc.join(sub).exists() {
            std::fs::create_dir_all(copy.join(sub)).unwrap();
        }
    }
    let on = power_on(&copy);
    let n = notes(&on);
    drop(on);
    let _ = std::fs::remove_dir_all(&d);
    (report, n)
}

/// The media directory, if `FERRITE_MEDIA` names one.
fn media() -> Option<PathBuf> {
    let p = PathBuf::from(std::env::var_os("FERRITE_MEDIA")?);
    p.join("MVSCE/conf/local.cnf").exists().then_some(p)
}

/// A configuration without a card reader or a tape, which Hercules runs and
/// the IOCP refuses (ICP300I): it gets an empty reader, and powers on.
#[test]
fn a_configuration_without_a_reader() {
    let d = scratch("no-reader");
    let import = |name: &str, devices: &str| {
        let configuration = d.join(format!("{name}.cnf"));
        std::fs::write(&configuration, format!("ARCHMODE S/370\n{devices}")).unwrap();
        let cpc = d.join(name);
        let out = ferrite(&[
            "import",
            "hercules",
            configuration.to_str().unwrap(),
            cpc.to_str().unwrap(),
            // A system that runs beside the test may have the port 3270.
            "--free-ports",
        ]);
        let report = String::from_utf8_lossy(&out.stdout).to_string();
        assert_eq!(out.status.code(), Some(0), "{out:?}");
        let source = std::fs::read_to_string(cpc.join("iocds/A0.iocp")).unwrap();
        let notes = notes(&power_on(&cpc));
        assert!(!notes.contains("FE0103W") && !notes.contains("FE0104W"));
        (report, source)
    };
    let (report, source) = import("console", "0009 3215-C /\n");
    assert!(
        report.contains(
            "FE0609I no card reader or tape in the configuration, and an IOCDS needs one \
             (ICP300I): an empty 3505 added at 0FC"
        ),
        "{report}"
    );
    assert!(source.contains("ADDRESS=0FC,UNIT=3505"), "{source}");
    // Its address taken.
    let (report, source) = import("taken", "0009 3215-C /\n00FC 3270\n");
    assert!(report.contains("an empty 3505 added at 0EC"), "{report}");
    assert!(source.contains("ADDRESS=0EC,UNIT=3505"), "{source}");
    // One with a tape, or a reader, has what the IOCP wants.
    for (name, device) in [("tape", "0480 3420 *\n"), ("reader", "000C 3505 *\n")] {
        let (report, source) = import(name, &format!("0009 3215-C /\n{device}"));
        assert!(!report.contains("ICP300I"), "{report}");
        assert_eq!(
            source.matches("UNIT=3505").count(),
            usize::from(name == "reader")
        );
    }
}

#[test]
fn the_configuration_of_mvs_ce() {
    let Some(media) = media() else {
        eprintln!("FERRITE_MEDIA names no media directory: MVS/CE not imported");
        return;
    };
    let (report, n) =
        import_and_power_on(&media.join("MVSCE/conf/local.cnf"), Some("150"), "mvsce");
    assert!(report.contains(": CPC CPC is in "), "{report}");
    assert!(
        report.contains("cu=3880: Ferrite's 3390 is on a 3990"),
        "{report}"
    );
    // Every device of MVS/CE's configuration is attached.
    assert!(!n.contains("FE0103W") && !n.contains("FE0104W"), "{n}");
}

#[test]
fn the_configurations_named() {
    let Ok(list) = std::env::var("FERRITE_IMPORT_CONFIGS") else {
        return;
    };
    for (i, entry) in list.split(';').filter(|e| !e.is_empty()).enumerate() {
        let (path, load) = match entry.rsplit_once('=') {
            Some((p, l)) => (p, Some(l)),
            None => (entry, None),
        };
        let (report, n) = import_and_power_on(Path::new(path), load, &format!("named-{i}"));
        println!("== {path}\n{report}-- the power-on reset:\n{n}\n");
    }
}
