//! `ferrite cpc new` with the hardware as options (D278): the CPC it writes
//! is one that `ferrite run` powers on and loads, and one that it refuses
//! leaves nothing behind.

mod common;

use std::path::Path;
use std::process::{Command, Output, Stdio};
use std::sync::mpsc::channel;

use common::{Scratch, slashes};
use ferrite::power_on_reset;
use ferrite_se::config::{Backend, CpcDirectory};

/// `ferrite` with `args` in the directory `here`.
fn ferrite(here: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_ferrite"))
        .args(args)
        .current_dir(here)
        .env("FERRITE_HOME", here.join("home"))
        .env("XDG_CONFIG_HOME", here.join("config"))
        .env("XDG_STATE_HOME", here.join("state"))
        .stdin(Stdio::null())
        .output()
        .unwrap()
}

/// What a command that succeeds says.
fn said(out: &Output) -> String {
    let text = String::from_utf8_lossy(&out.stderr).to_string();
    assert!(out.status.success(), "{text}");
    text
}

/// A tape in the AWSTAPE format with one record of 24 bytes, which a load
/// reads to 0: the PSW of a disabled wait, and a channel program that ends
/// at once (GA22-7000-10, "Initial Program Loading").
fn tape() -> Vec<u8> {
    let record = [
        0x00, 0x02, 0x00, 0x00, 0x00, 0x00, 0x0C, 0xAF, // BC mode, wait
        0x03, 0x00, 0x00, 0x00, 0x20, 0x00, 0x00, 0x01, // No-operation
        0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
    ];
    let mut tape = vec![24, 0, 0, 0, 0xA0, 0];
    tape.extend(record);
    tape.extend([0, 0, 24, 0, 0x40, 0]);
    tape
}

#[test]
fn a_cpc_that_loads_from_tape() {
    let d = Scratch::new("cpc-new");
    std::fs::write(d.join("starter.aws"), tape()).unwrap();
    let out = ferrite(
        &d,
        &[
            "cpc",
            "new",
            "SYSGEN",
            "--model",
            "3033",
            "--storage",
            "32",
            "--cpus",
            "2",
            "--console",
            "009",
            "--display",
            "0C0,8",
            "--disk",
            "150=3350:work01",
            "--disk",
            "160,2=3370-A1",
            "--tape",
            "180=3420:starter.aws",
            "--tape",
            "181",
            "--reader",
            "00C",
            "--punch",
            "00D",
            "--printer",
            "00E",
            "--printer",
            "00F=3211",
            "--load",
            "180",
            "--load-at-power-on",
            "--port-offset",
            "20000",
        ],
    );
    let text = said(&out);
    for part in [
        "FE0839I the ports of SYSGEN moved by 20000",
        "FE0829I CPC SYSGEN in ",
        "18 devices in the IOCP",
        "new and empty disks: 150 WORK01 (3350), 160 VOL160 (3370-A1), 161 VOL161 (3370-A1)",
        "next: `ferrite run SYSGEN`, which loads from 180",
    ] {
        assert!(text.contains(part), "{part}: {text}");
    }
    let dir = d.join("home/cpcs/SYSGEN");
    let cpc = CpcDirectory::open(&dir).unwrap();
    assert_eq!(
        (cpc.cpc.model.as_str(), cpc.cpc.storage, cpc.cpc.cpus),
        ("3033", 32, 2)
    );
    // The tape by its full path, to read only.
    let emio = cpc.emio.devices().unwrap();
    match &emio[&0x180] {
        Backend::Tape { path, readonly, .. } => {
            assert!(*readonly && Path::new(path).is_absolute(), "{path}");
        }
        other => panic!("{other:?}"),
    }
    assert!(!emio.contains_key(&0x181) && !emio.contains_key(&0x00C));
    // The volume that `dasd init` makes, with its serial.
    let check = ferrite(&dir, &["dasd", "check", "dasd/150-work01.cckd"]);
    let text = String::from_utf8_lossy(&check.stdout);
    assert!(check.status.success() && text.contains("WORK01"), "{text}");

    // It runs, and what it loads is the tape.
    let out = ferrite(&d, &["run", "SYSGEN", "--plain"]);
    let text = String::from_utf8_lossy(&out.stderr);
    assert!(text.contains("000CAF"), "{text}");
    assert!(!text.contains("FE0104W"), "{text}");

    // The same name again is refused, and the CPC stays as it is.
    let out = ferrite(&d, &["cpc", "new", "SYSGEN", "--tape", "180"]);
    let text = String::from_utf8_lossy(&out.stderr);
    assert!(
        !out.status.success() && text.contains("there already"),
        "{text}"
    );
    assert!(dir.join("dasd/150-work01.cckd").is_file());
}

/// The CPC of `options` in `dir` powered on: each of its devices is
/// attached, whatever its type.
fn all_attached(d: &Path, options: &[&str]) {
    let new = ["cpc", "new", "ALL", "--dir", "all", "--free-ports"];
    said(&ferrite(d, &[&new, options].concat()));
    let cpc = CpcDirectory::open(&d.join("all")).unwrap();
    let (events, _received) = channel();
    let on = power_on_reset(&cpc, "default", events).unwrap();
    let notes: Vec<String> = on.notes.iter().map(ToString::to_string).collect();
    assert!(
        !notes
            .iter()
            .any(|n| n.contains("FE0103W") || n.contains("FE0104W")),
        "{notes:#?}"
    );
}

/// Every type of CKD disk that `ferrite dasd init` makes, and every type of
/// the other devices.
#[test]
fn every_type_is_attached() {
    let d = Scratch::new("cpc-new-types");
    let usage = ferrite_dasd::USAGE;
    let types = &usage[usage.find("types: ").unwrap() + 7..];
    let types: Vec<&str> = types.lines().next().unwrap().split(", ").collect();
    assert!(types.len() >= 16, "{types:?}");
    let disks: Vec<String> = (types.iter().enumerate())
        .map(|(i, ty)| format!("{:03X}={ty}", 0x100 + i * 16))
        .collect();
    let mut options: Vec<&str> = disks.iter().flat_map(|o| ["--disk", o]).collect();
    let others = "--console 009=1052 --display 0C0=3278-2 --display 0C1=3278-5 --tape 280 \
                  --tape 290=3410 --tape 2A0=3480 --reader 00C --reader 00B=2501 --punch 00D \
                  --printer 00E=3203 --printer 00F=3211 --printer 010=1403";
    options.extend(others.split_whitespace());
    all_attached(&d, &options);
}

/// The FBA disks, one of each size of a type's, as their volumes take
/// seconds to make.
#[test]
fn every_fba_type_is_attached() {
    let d = Scratch::new("cpc-new-fba");
    let disks = "--disk 100=3310 --disk 110=3370 --disk 120=3370-B2 --disk 130=0671 \
                 --disk 140=9332 --disk 150=9335 --disk 160=9336";
    all_attached(&d, &disks.split_whitespace().collect::<Vec<_>>());
}

/// A CPC without a console gets an empty card reader where it has no reader
/// and no tape, and no 00C, which a system may start.
#[test]
fn a_cpc_without_a_reader() {
    let d = Scratch::new("cpc-new-reader");
    let text = said(&ferrite(
        &d,
        &["cpc", "new", "A", "--disk", "150=3350", "--load", "150"],
    ));
    for part in [
        "an empty 3505 added at 0FC",
        "no console and no display",
        "the disk 150 is still empty",
    ] {
        assert!(text.contains(part), "{part}: {text}");
    }
}

#[test]
fn a_refusal_writes_nothing() {
    let d = Scratch::new("cpc-new-refused");
    for (args, why) in [
        (&["--disk", "150=3351"][..], "3351 is no type of --disk"),
        (
            &["--tape", "180", "--template", "3033-tk5"],
            "--tape with --template",
        ),
        (&["--from", "tk5", "--load", "180"], "--load with --from"),
        (
            &["--storage", "8", "release"],
            "--storage with a release directory",
        ),
        (&["--tape"], "--tape: its value is missing"),
        (&[], "made of what? --from a system, --template"),
    ] {
        let out = ferrite(&d, &[&["cpc", "new", "A"], args].concat());
        let text = slashes(&String::from_utf8_lossy(&out.stderr));
        assert!(
            !out.status.success() && text.contains(why),
            "{args:?}: {text}"
        );
        assert!(!d.join("home").exists(), "{args:?}");
    }
}
