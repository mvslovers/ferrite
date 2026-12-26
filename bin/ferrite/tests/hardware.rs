//! The hardware of control units in cpc.toml: the 3274 model of the
//! displays; the 2314's model and the channel-switch features of the
//! storage controls of disks (D64); the settings of devices:
//! the 3287 (D66), the 2703 lines and their telnet terminals (D69).

#[path = "common/scratch.rs"]
mod scratch;

use scratch::Scratch;
use std::path::Path;
use std::sync::{Mutex, MutexGuard};

use ferrite::{
    Features2703, PoweredOn, control_key, dasd_hardware, director_ids, display_unit_of,
    fba_hardware, features_2703, line_hardware, line_sets, power_on_reset, printer_settings,
    terminal_2741, ucs_feature,
};
use ferrite_ccw::{Start, start};
use ferrite_cpc::Input;
use ferrite_devices::MILLISECOND;
use ferrite_devices::dasd::{IBM_2314, IBM_3330, IBM_3350, IBM_3375, IBM_3380, IBM_3390};
use ferrite_devices::display::ControlUnit as DisplayUnit;
use ferrite_devices::printer::ibm3287::Settings;
use ferrite_host::teletype::Station;
use ferrite_media::ckd::{CkdImage, Compression, Format, Header};
use ferrite_mem::MainStorage;
use ferrite_se::config::{ControlUnitHardware, CpcDirectory, DeviceHardware, TerminalControl};

/// A power-on reset of the echo example locks its print files while
/// the machine exists ("in use by another process"): the tests of this
/// binary that power it on, which run at the same time, take turns
/// with this lock, held for the whole test. A test that failed leaves
/// it poisoned; the next one takes it all the same.
static ECHO: Mutex<()> = Mutex::new(());

fn echo() -> MutexGuard<'static, ()> {
    ECHO.lock().unwrap_or_else(|e| e.into_inner())
}

/// The example CPC echo with cpc.toml extended by `extra`.
fn cpc(name: &str, extra: &str) -> CpcDirectory {
    let example = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/cpc/echo");
    let mut dir = CpcDirectory::open(&example).unwrap();
    let text = std::fs::read_to_string(example.join("cpc.toml")).unwrap() + extra;
    dir.cpc = toml::from_str(&text).unwrap_or_else(|e| panic!("{name}: {e}"));
    dir
}

#[test]
fn display_units() {
    let _echo = echo();
    // The echo example's displays are on control unit 020.
    for model in ["1B", "21B", "41D", "1d"] {
        let dir = cpc(
            model,
            &format!("[control-unit.\"020\"]\nmodel = \"{model}\"\n"),
        );
        assert!(
            power_on_reset(&dir, "default", std::sync::mpsc::channel().0).is_ok(),
            "{model}"
        );
    }
    // Nothing given: a D unit (D42, amended); a B unit only by
    // its model.
    assert_eq!(display_unit_of(None), Ok(DisplayUnit::D));
    for (model, unit) in [
        ("1B", DisplayUnit::B),
        ("21b", DisplayUnit::B),
        ("1D", DisplayUnit::D),
        ("21D", DisplayUnit::D),
        ("31D", DisplayUnit::D),
        ("41D", DisplayUnit::D),
    ] {
        assert_eq!(display_unit_of(Some(model)), Ok(unit), "{model}");
    }
    let dir = cpc("2X", "[control-unit.\"020\"]\nmodel = \"2X\"\n");
    let e = power_on_reset(&dir, "default", std::sync::mpsc::channel().0)
        .err()
        .unwrap();
    assert!(e.contains("not a model of the 3274"), "{e}");
    // In the same test: the example's print file is locked while a power-on
    // reset holds it.
    let dir = cpc("features", "[control-unit.\"020\"]\nfeatures = [\"x\"]\n");
    let e = power_on_reset(&dir, "default", std::sync::mpsc::channel().0)
        .err()
        .unwrap();
    assert!(
        e.contains("control unit 020: x: no feature of the 3274"),
        "{e}"
    );
    // `[device."nnn"]` only for a device that takes settings (D66).
    for (extra, expected) in [
        (
            "[device.\"240\"]\nbuffer = 1920\n",
            "device 240: UNIT=3278 takes no settings",
        ),
        (
            "[device.\"999\"]\nbuffer = 1920\n",
            "device 999 is not in the IOCDS",
        ),
        ("[device.\"x\"]\n", "device \"x\" is not 000 to FFF"),
    ] {
        let dir = cpc("device", extra);
        let e = power_on_reset(&dir, "default", std::sync::mpsc::channel().0)
            .err()
            .unwrap();
        assert!(e.contains(expected), "{e}");
    }
}

/// The 1403's UCS feature (D193): `ucs = true` in `[device."nnn"]` of a
/// 1403; off without it; the other devices' settings refused on a 1403,
/// and `ucs` on the other devices.
#[test]
fn the_1403_ucs_feature() {
    let _echo = echo();
    let ucs = |v| DeviceHardware {
        ucs: Some(v),
        ..DeviceHardware::default()
    };
    assert_eq!(ucs_feature(0x00E, None), Ok(false));
    assert_eq!(ucs_feature(0x00E, Some(&ucs(true))), Ok(true));
    assert_eq!(ucs_feature(0x00E, Some(&ucs(false))), Ok(false));
    // The echo example's 1403 is 00E: the gate X'EB' alone, accepted with
    // the feature, command reject without it.
    let gate = |extra: &str| {
        let on =
            power_on_reset(&cpc("ucs", extra), "default", std::sync::mpsc::channel().0).unwrap();
        on.machine
            .io()
            .with_device(0x00E, |device| {
                let mem = MainStorage::new(64 * 1024);
                mem.write(0x100, &[0xEB, 0, 0x10, 0, 0x20, 0, 0, 1])
                    .unwrap();
                start(&mem, 0x100, device)
            })
            .unwrap()
    };
    assert!(matches!(
        gate("[device.\"00E\"]\nucs = true\n"),
        Start::Immediate { unit: 0x0C, .. }
    ));
    assert!(matches!(
        gate("[device.\"00E\"]\nucs = false\n"),
        Start::Rejected { unit: 0x02, .. }
    ));
    assert!(matches!(gate(""), Start::Rejected { unit: 0x02, .. }));
    for (extra, expected) in [
        (
            "[device.\"00E\"]\nbuffer = 1920\n",
            "device 00E: buffer, print_line and form_lines are settings of a 3287, not of a 1403",
        ),
        (
            "[device.\"00E\"]\nswitched = false\n",
            "device 00E: terminal_control and switched are settings of a 2703 line, not of a 1403",
        ),
        (
            "[device.\"240\"]\nucs = true\n",
            "device 240: UNIT=3278 takes no settings",
        ),
        (
            "[device.\"00E\"]\nmodel = \"70\"\n",
            "device 00E: model is a setting of a 3340 or a 3344, not of a 1403",
        ),
    ] {
        let dir = cpc("ucs", extra);
        let e = power_on_reset(&dir, "default", std::sync::mpsc::channel().0)
            .err()
            .unwrap();
        assert!(e.contains(expected), "{e}");
    }
    let e = printer_settings(0xC7, DisplayUnit::B, Some(&ucs(true))).unwrap_err();
    assert!(
        e.contains("device 0C7: ucs is a setting of a 1403, not of a 3287"),
        "{e}"
    );
    let twx = DeviceHardware {
        terminal_control: Some(TerminalControl::Twx),
        ..ucs(false)
    };
    let e = line_hardware(0x680, Some(&twx)).unwrap_err();
    assert!(
        e.contains("device 680: ucs is a setting of a 1403, not of a 2703 line"),
        "{e}"
    );
}

#[test]
fn dasd_control_units() {
    let hw = |model: Option<&str>, features: &[&str]| ControlUnitHardware {
        model: model.map(str::to_string),
        features: features.iter().map(|f| f.to_string()).collect(),
    };
    // Nothing given: the A series, no switch.
    let (g, switch) = dasd_hardware(IBM_2314, 0x40, None).unwrap();
    assert_eq!((g.seek_ms, g.seek_curve, switch), ((25, 130), None, false));
    let (g, switch) = dasd_hardware(IBM_2314, 0x40, Some(&hw(None, &[]))).unwrap();
    assert_eq!((g.seek_ms, switch), ((25, 130), false));
    // The model 1.
    let (g, switch) = dasd_hardware(IBM_2314, 0x40, Some(&hw(Some("1"), &[]))).unwrap();
    assert_eq!(
        (g.seek_ms, g.seek_curve.is_some(), switch),
        ((25, 135), true, false)
    );
    let e = dasd_hardware(IBM_2314, 0x40, Some(&hw(Some("A1"), &[]))).unwrap_err();
    assert!(
        e.contains("control unit 040: A1 is not a model of the 2314"),
        "{e}"
    );
    // The 3830's models (D233): the model 1 changes nothing, the model 2
    // gives its 3330 the Read Sector of [1617] p. 40; other values are
    // refused.
    let (g, _) = dasd_hardware(IBM_3330, 0x40, Some(&hw(Some("1"), &[]))).unwrap();
    assert_eq!(g, IBM_3330);
    let (g, _) = dasd_hardware(IBM_3330, 0x40, Some(&hw(Some("2"), &[]))).unwrap();
    assert_eq!(
        (g.sector_after_set, g.sector_cleared_by_seek, g.name),
        (None, true, "3330")
    );
    let e = dasd_hardware(IBM_3330, 0x40, Some(&hw(Some("3"), &[]))).unwrap_err();
    assert_eq!(
        e,
        "cpc.toml: control unit 040: 3 is not a model of the 3830 (1, 2)"
    );
    let e = dasd_hardware(IBM_3390, 0x40, Some(&hw(Some("3"), &[]))).unwrap_err();
    assert_eq!(
        e,
        "cpc.toml: control unit 040: model 3: only the 2314 (1), the 3830 (1, 2) and the \
         3880 (1 to 4) have models that are modelled"
    );
    // The 3880's models 1 to 4 change no geometry; the power-on reset
    // checks them against the director (D209).
    for m in ["1", "2", "3", "4"] {
        let (g, switch) = dasd_hardware(IBM_3350, 0x40, Some(&hw(Some(m), &[]))).unwrap();
        assert_eq!(
            (g.name, g.seek_ms, switch),
            (IBM_3350.name, IBM_3350.seek_ms, false)
        );
    }
    let e = dasd_hardware(IBM_3380, 0x40, Some(&hw(Some("21"), &[]))).unwrap_err();
    assert_eq!(
        e,
        "cpc.toml: control unit 040: the 3880 model 21 is not modelled"
    );
    // The features of each storage control.
    for (g, f) in [
        (IBM_2314, "two-channel-switch"),
        (IBM_3330, "two-channel-switch"),
        (IBM_3330, "two-channel-switch-additional"),
        (IBM_3350, "two-channel-switch-pair"),
        (IBM_3380, "two-channel-switch-pair-additional"),
        (IBM_3380, "eight-channel-switch"),
        (IBM_3375, "two-channel-switch"),
        (IBM_3375, "two-channel-switch-pair"),
        (IBM_3375, "two-channel-switch-pair-additional"),
    ] {
        let (_, switch) = dasd_hardware(g, 0x40, Some(&hw(None, &[f]))).unwrap();
        assert!(switch, "{} {f}", g.name);
    }
    let (g, switch) = dasd_hardware(
        IBM_2314,
        0x40,
        Some(&hw(Some("1"), &["two-channel-switch"])),
    )
    .unwrap();
    assert_eq!((g.seek_ms, switch), ((25, 135), true));
    // The 3380's attachments on the 3880 are no channel switch (D203).
    for f in ["3380-extended-attachment", "3380-aj4-ak4-attachment"] {
        let (_, switch) = dasd_hardware(IBM_3380, 0x40, Some(&hw(None, &[f]))).unwrap();
        assert!(!switch, "{f}");
    }
    for (g, f, valid) in [
        (IBM_2314, "two-channel-switch-pair", "(two-channel-switch)"),
        (
            IBM_3330,
            "eight-channel-switch",
            "(two-channel-switch, two-channel-switch-additional)",
        ),
        (
            IBM_3380,
            "two-channel-switch",
            "(two-channel-switch-pair, two-channel-switch-pair-additional, eight-channel-switch, \
             3380-extended-attachment, 3380-aj4-ak4-attachment, speed-matching-buffer)",
        ),
        (
            IBM_3350,
            "3380-extended-attachment",
            "(two-channel-switch-pair, two-channel-switch-pair-additional, eight-channel-switch)",
        ),
        (IBM_3390, "two-channel-switch", "(none modelled)"),
        (
            IBM_3375,
            "eight-channel-switch",
            "(two-channel-switch, two-channel-switch-pair, two-channel-switch-pair-additional, \
             speed-matching-buffer)",
        ),
        // The speed matching buffer is the 3375's and the 3380's (D210).
        (
            IBM_3350,
            "speed-matching-buffer",
            "(two-channel-switch-pair, two-channel-switch-pair-additional, eight-channel-switch)",
        ),
    ] {
        let e = dasd_hardware(g, 0x40, Some(&hw(None, &[f]))).unwrap_err();
        let expected = format!(
            "control unit 040: {f} is not a feature of the storage control of the {} {valid}",
            g.name
        );
        assert!(e.contains(&expected), "{e}");
    }
    // The 3880 Model 4's two-channel switch with a pair: no 3880 has both
    // (D134).
    let e = dasd_hardware(
        IBM_3375,
        0x40,
        Some(&hw(
            None,
            &["two-channel-switch", "two-channel-switch-pair"],
        )),
    )
    .unwrap_err();
    assert!(
        e.contains(
            "two-channel-switch is the 3880 Model 4's, which has no two-channel-switch-pair"
        ),
        "{e}"
    );
    // The speed matching buffer (D210): no channel switch; Sense ID byte 3
    // X'C3' with Read Device Characteristics for the 3380 A, X'C1' for the
    // 3375 ([3880] Fig. 4-3, notes 2 and 3; Fig. 4-4).
    let smb = hw(None, &["speed-matching-buffer"]);
    let (g, switch) = dasd_hardware(IBM_3380, 0x40, Some(&smb)).unwrap();
    assert_eq!(
        (
            g.sense_id.map(|id| id[3]),
            g.characteristics.map(|c| c[2]),
            switch
        ),
        (Some(0xC3), Some(0xC3), false)
    );
    let (g, switch) = dasd_hardware(IBM_3375, 0x40, Some(&smb)).unwrap();
    assert_eq!(
        (g.sense_id.map(|id| id[3]), g.characteristics, switch),
        (Some(0xC1), None, false)
    );
    let (g, switch) = dasd_hardware(
        IBM_3380,
        0x40,
        Some(&hw(
            Some("2"),
            &["speed-matching-buffer", "eight-channel-switch"],
        )),
    )
    .unwrap();
    assert_eq!((g.sense_id.map(|id| id[3]), switch), (Some(0xC3), true));
    // Not with the 3380's attachments ([3880] p. 1-5).
    for f in ["3380-extended-attachment", "3380-aj4-ak4-attachment"] {
        let e = dasd_hardware(
            IBM_3380,
            0x40,
            Some(&hw(None, &["speed-matching-buffer", f])),
        )
        .unwrap_err();
        assert_eq!(
            e,
            format!(
                "cpc.toml: control unit 040: speed-matching-buffer cannot be used with {f} \
                 (GA26-1661-9 p. 1-5)"
            )
        );
    }
}

/// The 3880 of a 3370 takes the 3375's switch features (D140); the 0671
/// has one path and none (D142 Q3).
#[test]
fn fba_control_units() {
    let hw = |features: &[&str]| ControlUnitHardware {
        model: None,
        features: features.iter().map(|f| f.to_string()).collect(),
    };
    assert_eq!(fba_hardware(0x40, None, "3370"), Ok(false));
    assert_eq!(fba_hardware(0x40, None, "0671"), Ok(false));
    assert_eq!(fba_hardware(0x40, Some(&hw(&[])), "0671"), Ok(false));
    assert_eq!(
        fba_hardware(0x40, Some(&hw(&["two-channel-switch"])), "3370"),
        Ok(true)
    );
    let e = fba_hardware(0x40, Some(&hw(&["two-channel-switch"])), "0671").unwrap_err();
    assert!(
        e.contains(
            "control unit 040: two-channel-switch is not a feature of the storage control \
             of the 0671 (none modelled)"
        ),
        "{e}"
    );
    // The speed matching buffer is the 3375's and the 3380's (D210).
    let e = fba_hardware(0x40, Some(&hw(&["speed-matching-buffer"])), "3370").unwrap_err();
    assert_eq!(
        e,
        "cpc.toml: control unit 040: speed-matching-buffer is not a feature of the storage \
         control of the 3370 (two-channel-switch, two-channel-switch-pair, \
         two-channel-switch-pair-additional)"
    );
    // The 3880's models (D209); the 6310 has none.
    let model = |m: &str, features: &[&str]| ControlUnitHardware {
        model: Some(m.to_string()),
        ..hw(features)
    };
    assert_eq!(
        fba_hardware(0x40, Some(&model("4", &["two-channel-switch"])), "3370"),
        Ok(true)
    );
    assert_eq!(
        fba_hardware(0x40, Some(&model("1", &[])), "0671"),
        Ok(false)
    );
    assert_eq!(
        fba_hardware(0x40, Some(&model("2", &[])), "3310"),
        Ok(false)
    );
    assert_eq!(
        fba_hardware(0x40, Some(&model("0", &[])), "3370"),
        Err("cpc.toml: control unit 040: 0 is not a model of the 3880 (1, 2, 3, 4)".into())
    );
    assert_eq!(
        fba_hardware(0x40, Some(&model("1", &[])), "9332"),
        Err(
            "cpc.toml: control unit 040: model 1: only the 2314 (1), the 3830 (1, 2) and the \
             3880 (1 to 4) have models that are modelled"
                .into()
        )
    );
    // The 9332, 9335 and 9336 on their 6310, the 3310 on its 3880: no
    // feature (D146 Q3).
    for unit in ["9332", "9335", "9336", "3310"] {
        assert_eq!(fba_hardware(0x40, None, unit), Ok(false), "{unit}");
        assert_eq!(
            fba_hardware(0x40, Some(&hw(&[])), unit),
            Ok(false),
            "{unit}"
        );
        let e = fba_hardware(
            0x40,
            Some(&hw(&["two-channel-switch", "two-channel-switch-pair"])),
            unit,
        )
        .unwrap_err();
        assert!(
            e.contains(&format!(
                "control unit 040: two-channel-switch is not a feature of the storage control \
                 of the {unit} (none modelled)"
            )),
            "{e}"
        );
    }
}

/// The power-on reset refuses a disk whose control unit has a model or a
/// feature it does not know; a 2314 at X'130' with the model 1 and the
/// switch comes up with both: a full stroke takes 135 ms, Device Reserve
/// is accepted. Without them, 130 ms and command reject.
#[test]
fn dasd_control_unit_at_power_on() {
    let d = Scratch::new("hardware");
    std::fs::create_dir_all(d.join("iocds")).unwrap();
    std::fs::create_dir_all(d.join("profiles/load")).unwrap();
    // A 2314 volume, created here: this binary starts no child process
    // that could hold a copy of a locked file (locks.rs).
    let header = Header {
        heads: 20,
        track_size: 7680,
        device_type: 0x14,
        serial: *b"000000000001",
    };
    let file = std::fs::File::options()
        .read(true)
        .write(true)
        .create_new(true)
        .open(d.join("vol.cckd"))
        .unwrap();
    drop(
        CkdImage::create_compressed(file, header, 203, Format::Compressed, Compression::None)
            .unwrap(),
    );
    std::fs::write(
        d.join("emio.toml"),
        "[device.\"130\"]\nbackend = \"ckd\"\npath = \"vol.cckd\"\n",
    )
    .unwrap();
    std::fs::write(
        d.join("iocds/A0.iocp"),
        "         ID    MSG1='2314 TEST'\n\
         \x20        CHPID PATH=((00,0,0)),TYPE=BY\n\
         \x20        CHPID PATH=((01,1,0)),TYPE=BL\n\
         \x20        CNTLUNIT CUNUMBR=000,PATH=00,SHARED=N,UNIT=2821,              X\n\
         \x20              UNITADD=((0C,1))\n\
         \x20        IODEVICE ADDRESS=00C,UNIT=2540R,CUNUMBR=000\n\
         \x20        CNTLUNIT CUNUMBR=040,PATH=01,SHARED=N,UNIT=2314,              X\n\
         \x20              UNITADD=((30,8))\n\
         \x20        IODEVICE ADDRESS=(130,1),UNIT=2314,CUNUMBR=040\n",
    )
    .unwrap();
    std::fs::write(
        d.join("profiles/load/default.toml"),
        "ldipl = \"prog.txt\"\n",
    )
    .unwrap();
    let with = |hardware: &str| {
        std::fs::write(
            d.join("cpc.toml"),
            format!(
                "name = \"T2314\"\nmodel = \"3033\"\nstorage = 1\n\n[tn3270]\nport = 0\n\n\
                 [control-unit.\"040\"]\n{hardware}"
            ),
        )
        .unwrap();
        let dir = CpcDirectory::open(&d).unwrap();
        power_on_reset(&dir, "default", std::sync::mpsc::channel().0)
    };
    // The channel program `ccw` (with a seek argument for cylinder 202 at
    // X'1000') on the 2314: its end.
    let run = |on: &PoweredOn, ccw: [u8; 8]| {
        on.machine
            .io()
            .with_device(0x130, |device| {
                let mem = MainStorage::new(64 * 1024);
                mem.write(0x100, &ccw).unwrap();
                mem.write(0x1000, &[0, 0, 0, 202, 0, 0]).unwrap();
                start(&mem, 0x100, device)
            })
            .unwrap()
    };
    let seek = [0x07, 0, 0x10, 0, 0, 0, 0, 6];
    let reserve = [0xB4, 0, 0x20, 0, 0, 0, 0, 6];
    let e = with("model = \"A1\"\n").err().unwrap();
    assert!(e.contains("A1 is not a model of the 2314"), "{e}");
    let e = with("features = [\"eight-channel-switch\"]\n")
        .err()
        .unwrap();
    assert!(e.contains("eight-channel-switch is not a feature"), "{e}");
    for (hardware, ms, reserved) in [
        (
            "model = \"1\"\nfeatures = [\"two-channel-switch\"]\n",
            135,
            true,
        ),
        ("", 130, false),
    ] {
        let on = with(hardware).unwrap();
        // No usage counts to offload (D197 Q3, FE0230W).
        let m = ferrite::offload(&on, 0x130);
        assert_eq!(
            (m.number, m.text.as_str()),
            (
                230,
                "offload 130: device 130: the 2314's storage control keeps no usage counts"
            )
        );
        // Errors of the medium (D199 Q4): set, replaced, listed, refused
        // where the 2314 has no correction data, cleared.
        let fault = |order: &str| {
            let words: Vec<&str> = order.split_whitespace().collect();
            let m = ferrite::fault(&on, 0x130, &words);
            (m.number, m.text)
        };
        let said = |n: u16, text: &str| (n, text.to_string());
        assert_eq!(
            fault("0 1 1 data permanent"),
            said(232, "device 130: fault 0 1 1 data permanent")
        );
        assert_eq!(
            fault("0 1 1 data permanent times 2"),
            said(
                232,
                "device 130: fault 0 1 1 data permanent times 2, in place of the one there"
            )
        );
        assert_eq!(
            fault(""),
            said(233, "device 130: faults: 0 1 1 data permanent times 2")
        );
        assert_eq!(
            fault("0 1 1 data correctable"),
            said(
                235,
                "fault 130: the drive has no correction data: no correctable fault"
            )
        );
        assert_eq!(
            fault("0 1 1 data"),
            said(
                235,
                "fault 130: the kind is missing: correctable, temporary or permanent"
            )
        );
        assert_eq!(fault("clear"), said(234, "device 130: 1 fault(s) cleared"));
        assert_eq!(fault(""), said(233, "device 130: faults: none"));
        match run(&on, seek) {
            Start::Completed(c) => {
                assert_eq!(c.deferred.unwrap().0, ms * MILLISECOND, "{hardware}")
            }
            other => panic!("{other:?}"),
        }
        assert_eq!(
            matches!(run(&on, reserve), Start::Completed(_)),
            reserved,
            "{hardware}"
        );
    }
    let _ = std::fs::remove_dir_all(&d);
}

/// The 3880's storage directors at the power-on reset (D209): one disk
/// storage option on a control unit of UNIT=3880, with a model in
/// `cpc.toml` or without; the options and the features of the model. The
/// devices have no image: the check comes before they are attached.
#[test]
fn storage_directors_of_the_3880() {
    let d = Scratch::new("directors");
    std::fs::create_dir_all(d.join("iocds")).unwrap();
    std::fs::create_dir_all(d.join("profiles/load")).unwrap();
    std::fs::write(
        d.join("profiles/load/default.toml"),
        "ldipl = \"prog.txt\"\n",
    )
    .unwrap();
    std::fs::write(d.join("emio.toml"), "").unwrap();
    // A card of the IOCP, the continuation in column 72.
    let card = |text: &str, more: bool| {
        if more {
            format!("         {text:<62}X\n")
        } else {
            format!("         {text}\n")
        }
    };
    // The power-on reset with the 3880 040 of `hardware` (its section of
    // cpc.toml) and of `devices`, each a unit at a unit address.
    let with = |hardware: &str, devices: &[(&str, u8)]| {
        std::fs::write(
            d.join("cpc.toml"),
            format!(
                "name = \"T3880\"\nmodel = \"3033\"\nstorage = 1\n\n[tn3270]\nport = 0\n\n\
                 [control-unit.\"040\"]\n{hardware}"
            ),
        )
        .unwrap();
        let mut iocp = card("ID    MSG1='DIRECTORS'", false)
            + &card("CHPID PATH=((00,0,0)),TYPE=BY", false)
            + &card("CHPID PATH=((01,1,0)),TYPE=BL", false)
            + &card("CNTLUNIT CUNUMBR=000,PATH=00,SHARED=N,UNIT=2821,", true)
            + "               UNITADD=((0C,1))\n"
            + &card("IODEVICE ADDRESS=00C,UNIT=2540R,CUNUMBR=000", false)
            + &card("CNTLUNIT CUNUMBR=040,PATH=01,SHARED=N,UNIT=3880,", true)
            + "               UNITADD=((40,32))\n";
        for (unit, at) in devices {
            iocp += &card(
                &format!("IODEVICE ADDRESS=(1{at:02X},1),UNIT={unit},CUNUMBR=040"),
                false,
            );
        }
        std::fs::write(d.join("iocds/A0.iocp"), iocp).unwrap();
        let dir = CpcDirectory::open(&d).unwrap();
        power_on_reset(&dir, "default", std::sync::mpsc::channel().0).map(|_| ())
    };
    for (hardware, devices) in [
        // One option, without a model: as before D209.
        ("", &[("3330", 0x40), ("3350", 0x48)][..]),
        ("", &[("3340", 0x48), ("3344", 0x42)]),
        ("", &[("3370", 0x40), ("0671", 0x41), ("3310", 0x42)]),
        // Each model with an option it attaches, and its features.
        ("model = \"1\"\n", &[("3350", 0x40)]),
        (
            "model = \"1\"\nfeatures = [\"two-channel-switch-pair\"]\n",
            &[("3375", 0x40)],
        ),
        ("model = \"2\"\n", &[("3340", 0x40)]),
        (
            "model = \"2\"\nfeatures = [\"eight-channel-switch\"]\n",
            &[("3380", 0x40)],
        ),
        (
            "model = \"3\"\nfeatures = [\"3380-extended-attachment\"]\n",
            &[("3380", 0x40)],
        ),
        (
            "model = \"4\"\nfeatures = [\"two-channel-switch\"]\n",
            &[("3375", 0x40)],
        ),
        ("model = \"4\"\n", &[("3370", 0x40), ("0671", 0x41)]),
        ("model = \"4\"\n", &[]),
        // The speed matching buffer (D210) on a model 2 or 3, and on the
        // 3375's model 1.
        (
            "model = \"2\"\nfeatures = [\"speed-matching-buffer\"]\n",
            &[("3380", 0x40)],
        ),
        (
            "model = \"3\"\nfeatures = [\"speed-matching-buffer\"]\n",
            &[("3380", 0x40)],
        ),
        (
            "model = \"1\"\nfeatures = [\"speed-matching-buffer\"]\n",
            &[("3375", 0x40)],
        ),
    ] {
        with(hardware, devices).unwrap_or_else(|e| panic!("{hardware}{devices:?}: {e}"));
    }
    for (hardware, devices, error) in [
        // Two options on one director, with a model or without; the devices
        // in the order of their numbers.
        (
            "",
            &[("3350", 0x40), ("3380", 0x48)][..],
            "control unit 040: device 140, a 3350, and device 148, a 3380, are of two disk \
             storage options (the 3330, the 3333 and the 3350; the 3380), which are mutually \
             exclusive on a 3880 storage director (GA26-1661-9 p. 1-2)",
        ),
        (
            "",
            &[("3340", 0x48), ("3330", 0x40)],
            "control unit 040: device 140, a 3330, and device 148, a 3340, are of two disk \
             storage options (the 3330, the 3333 and the 3350; the 3340 and the 3344), which \
             are mutually exclusive on a 3880 storage director (GA26-1661-9 p. 1-2)",
        ),
        (
            "model = \"4\"\n",
            &[("3370", 0x40), ("3375", 0x48)],
            "control unit 040: device 140, a 3370, and device 148, a 3375, are of two disk \
             storage options (the 3370, the 0671 and the 3310; the 3375), which are mutually \
             exclusive on a 3880 storage director (GA26-1661-9 p. 1-2)",
        ),
        // Models not modelled or not the 3880's.
        (
            "model = \"11\"\n",
            &[("3380", 0x40)],
            "cpc.toml: control unit 040: the 3880 model 11 is not modelled",
        ),
        (
            "model = \"5\"\n",
            &[("3350", 0x40)],
            "cpc.toml: control unit 040: 5 is not a model of the 3880 (1, 2, 3, 4)",
        ),
        // An option the model does not attach.
        (
            "model = \"1\"\n",
            &[("3380", 0x40)],
            "cpc.toml: control unit 040: a 3880 model 1 attaches all but the 3380, not device \
             140, a 3380 (GA26-1661-9 pp. 1-2, 1-3)",
        ),
        (
            "model = \"3\"\n",
            &[("3350", 0x40)],
            "cpc.toml: control unit 040: a 3880 model 3 attaches the 3380 only, not device 140, \
             a 3350 (GA26-1661-9 pp. 1-2, 1-3)",
        ),
        (
            "model = \"4\"\n",
            &[("3380", 0x40)],
            "cpc.toml: control unit 040: a 3880 model 4 attaches the 3370 and the 3375 only, \
             not device 140, a 3380 (GA26-1661-9 pp. 1-2, 1-3)",
        ),
        (
            "model = \"4\"\n",
            &[("3344", 0x42)],
            "cpc.toml: control unit 040: a 3880 model 4 attaches the 3370 and the 3375 only, \
             not device 142, a 3344 (GA26-1661-9 pp. 1-2, 1-3)",
        ),
        // A feature the model has not.
        (
            "model = \"2\"\nfeatures = [\"two-channel-switch\"]\n",
            &[("3375", 0x40)],
            "cpc.toml: control unit 040: model 2: two-channel-switch is the 3880 Model 4's \
             (GA26-1661-9 p. 1-4)",
        ),
        (
            "model = \"4\"\nfeatures = [\"two-channel-switch-pair\"]\n",
            &[("3375", 0x40)],
            "cpc.toml: control unit 040: model 4: two-channel-switch-pair is not available for \
             a 3880 Model 4 (GA26-1661-9 p. 1-4)",
        ),
        (
            "model = \"4\"\nfeatures = [\"eight-channel-switch\"]\n",
            &[("3370", 0x40)],
            "cpc.toml: control unit 040: model 4: eight-channel-switch is not available for a \
             3880 Model 4 (GA26-1661-9 p. 1-4)",
        ),
        (
            "model = \"2\"\nfeatures = [\"3380-aj4-ak4-attachment\"]\n",
            &[("3380", 0x40)],
            "cpc.toml: control unit 040: model 2: 3380-aj4-ak4-attachment is the 3880 Model 3's \
             (GA26-1661-9 p. 1-9)",
        ),
        (
            "model = \"4\"\nfeatures = [\"speed-matching-buffer\"]\n",
            &[("3375", 0x40)],
            "cpc.toml: control unit 040: model 4: speed-matching-buffer is not available for a \
             3880 Model 4 (GA26-1661-9 p. 1-4)",
        ),
        (
            "model = \"3\"\nfeatures = [\"speed-matching-buffer\", \"3380-extended-attachment\"]\n",
            &[("3380", 0x40)],
            "cpc.toml: control unit 040: speed-matching-buffer cannot be used with \
             3380-extended-attachment (GA26-1661-9 p. 1-5)",
        ),
        (
            "features = [\"speed-matching-buffer\"]\n",
            &[("3350", 0x40)],
            "cpc.toml: control unit 040: speed-matching-buffer is not a feature of the storage \
             control of the 3350 (two-channel-switch-pair, two-channel-switch-pair-additional, \
             eight-channel-switch)",
        ),
    ] {
        let e = with(hardware, devices).unwrap_err();
        assert_eq!(e, error, "{hardware}{devices:?}");
    }
    let _ = std::fs::remove_dir_all(&d);
}

/// The 3830's model at the power-on reset (D233 Q1): a model 1 attaches
/// the 3330 models 1 and 2 alone ([1592] pp. 1-3), not the 3333, the
/// 3330 model 11 ([1615] pp. 1, 2), the 3340 or the 3344; a model 2
/// attaches each; without a model everything is as before D233.
#[test]
fn models_of_the_3830() {
    let d = Scratch::new("models3830");
    std::fs::create_dir_all(d.join("iocds")).unwrap();
    std::fs::create_dir_all(d.join("profiles/load")).unwrap();
    std::fs::write(
        d.join("profiles/load/default.toml"),
        "ldipl = \"prog.txt\"\n",
    )
    .unwrap();
    std::fs::write(d.join("emio.toml"), "").unwrap();
    let card = |text: &str, more: bool| {
        if more {
            format!("         {text:<62}X\n")
        } else {
            format!("         {text}\n")
        }
    };
    // The power-on reset with the 3830 040 of `hardware` and `devices`,
    // each a unit, its MODEL= if any, at a unit address.
    let with = |hardware: &str, devices: &[(&str, &str, u8)]| {
        std::fs::write(
            d.join("cpc.toml"),
            format!(
                "name = \"T3830\"\nmodel = \"3033\"\nstorage = 1\n\n[tn3270]\nport = 0\n\n\
                 [control-unit.\"040\"]\n{hardware}"
            ),
        )
        .unwrap();
        let mut iocp = card("ID    MSG1='MODELS'", false)
            + &card("CHPID PATH=((00,0,0)),TYPE=BY", false)
            + &card("CHPID PATH=((01,1,0)),TYPE=BL", false)
            + &card("CNTLUNIT CUNUMBR=000,PATH=00,SHARED=N,UNIT=2821,", true)
            + "               UNITADD=((0C,1))\n"
            + &card("IODEVICE ADDRESS=00C,UNIT=2540R,CUNUMBR=000", false)
            + &card("CNTLUNIT CUNUMBR=040,PATH=01,SHARED=N,UNIT=3830,", true)
            + "               UNITADD=((40,32))\n";
        for (unit, model, at) in devices {
            let model = if model.is_empty() {
                String::new()
            } else {
                format!(",MODEL={model}")
            };
            iocp += &card(
                &format!("IODEVICE ADDRESS=(1{at:02X},1),UNIT={unit}{model},CUNUMBR=040"),
                false,
            );
        }
        std::fs::write(d.join("iocds/A0.iocp"), iocp).unwrap();
        let dir = CpcDirectory::open(&d).unwrap();
        power_on_reset(&dir, "default", std::sync::mpsc::channel().0).map(|_| ())
    };
    let all = [
        ("3330", "", 0x40),
        ("3333", "", 0x41),
        ("3330", "11", 0x48),
        ("3340", "", 0x50),
        ("3344", "", 0x56),
    ];
    for hardware in ["", "model = \"2\"\n"] {
        with(hardware, &all).unwrap_or_else(|e| panic!("{hardware}: {e}"));
    }
    with(
        "model = \"1\"\n",
        &[("3330", "", 0x40), ("3330", "2", 0x41)],
    )
    .unwrap_or_else(|e| panic!("model 1: {e}"));
    for (device, error) in [
        (("3333", "", 0x41), "device 141, a 3333"),
        (("3330", "11", 0x48), "device 148, a 3330 model 11"),
        (("3340", "", 0x50), "device 150, a 3340"),
        (("3344", "", 0x56), "device 156, a 3344"),
    ] {
        let e = with("model = \"1\"\n", &[("3330", "", 0x40), device]).unwrap_err();
        assert_eq!(
            e,
            format!(
                "cpc.toml: control unit 040: a 3830 model 1 attaches the 3330 models 1 and 2 \
                 only, not {error} (GA26-1592-5 pp. 1-3; GA26-1615-3 pp. 1, 2)"
            )
        );
    }
    let e = with("model = \"3\"\n", &[("3330", "", 0x40)]).unwrap_err();
    assert_eq!(
        e,
        "cpc.toml: control unit 040: 3 is not a model of the 3830 (1, 2)"
    );
    let _ = std::fs::remove_dir_all(&d);
}

/// The storage director IDs of the 3880's control units (D221 Q1, N124):
/// X'02', X'04', X'06' in ascending control unit number, whatever the
/// IOCP's order, and none for another storage control; the 127th gets
/// X'FE', and a 128th 3880 control unit is refused ([3880] p. A-7).
#[test]
fn storage_director_ids() {
    use ferrite_se::iocp::{ControlUnit, Iocds, Protocol, Shared};
    let unit = |number: u16, unit: &str| ControlUnit {
        number,
        paths: vec![1],
        shared: Shared::N,
        protocol: Protocol::D,
        unit: unit.into(),
        unit_addresses: vec![(0, 1)],
    };
    let mut iocds = Iocds {
        control_units: vec![
            unit(0x041, "3880"),
            unit(0x000, "2821"),
            unit(0x011, "3880"),
            unit(0x030, "3830"),
            unit(0x021, "3880"),
            unit(0x050, "3990"),
        ],
        ..Iocds::default()
    };
    let ids = director_ids(&iocds).unwrap();
    assert_eq!(
        ids.into_iter().collect::<Vec<_>>(),
        [(0x011, 0x02), (0x021, 0x04), (0x041, 0x06)]
    );
    iocds.control_units = (0..127).rev().map(|n| unit(n, "3880")).collect();
    let ids = director_ids(&iocds).unwrap();
    assert_eq!((ids.len(), ids[&0], ids[&126]), (127, 0x02, 0xFE));
    iocds.control_units.push(unit(0x200, "3880"));
    let refused = director_ids(&iocds).unwrap_err();
    assert_eq!(
        refused,
        "128 control units of UNIT=3880: a storage director's ID is one of the 127 even \
         numbers X'02' to X'FE', so a CPC has at most 127 (GA26-1661-9 p. A-7)"
    );
}

/// The 3380's and the 3390's model at the power-on reset (D131): by the
/// image's size or by IODEVICE's MODEL=, its Sense ID; the 3380 E on a
/// 3880 refused, as an image larger than any model, where Ferrite once
/// cut both to the 3380 A's or the 3390 model 1's cylinders. The 3380 D,
/// E, J and K on a 3880 with the attachment features (D203).
#[test]
fn dasd_models_at_power_on() {
    let d = Scratch::new("models");
    std::fs::create_dir_all(d.join("iocds")).unwrap();
    std::fs::create_dir_all(d.join("profiles/load")).unwrap();
    let cpc_toml = "name = \"TMODELS\"\nmodel = \"3033\"\nstorage = 1\n\n[tn3270]\nport = 0\n";
    std::fs::write(d.join("cpc.toml"), cpc_toml).unwrap();
    std::fs::write(
        d.join("profiles/load/default.toml"),
        "ldipl = \"prog.txt\"\n",
    )
    .unwrap();
    // Images, created here: this binary starts no child process that could
    // hold a copy of a locked file (locks.rs).
    let image = |name: &str, device_type: u8, cylinders: u32| {
        let (heads, track_size) = match device_type {
            0x90 => (15, 56832),
            0x40 => (12, 8704),
            0x75 => (12, 35840),
            0x30 => (19, 13312),
            _ => (15, 47616),
        };
        let header = Header {
            heads,
            track_size,
            device_type,
            serial: *b"000000000001",
        };
        let path = d.join(name);
        let _ = std::fs::remove_file(&path);
        let file = std::fs::File::options()
            .read(true)
            .write(true)
            .create_new(true)
            .open(path)
            .unwrap();
        drop(
            CkdImage::create_compressed(
                file,
                header,
                cylinders,
                Format::Compressed,
                Compression::None,
            )
            .unwrap(),
        );
    };
    // A card of the IOCP, the continuation in column 72.
    let card = |text: &str, more: bool| {
        if more {
            format!("         {text:<62}X\n")
        } else {
            format!("         {text}\n")
        }
    };
    // The device at `at` on a `cu` with `features` (or, beginning with
    // `[`, a section of cpc.toml), of `unit` with `model`, and its image of
    // `cylinders`: the power-on reset, and the first seven bytes of
    // `command`, Sense ID or Sense.
    let attach_at = |at: u16,
                     command: u8,
                     features: &str,
                     cu: &str,
                     unit: &str,
                     model: &str,
                     device_type: u8,
                     cylinders: u32| {
        image("vol.cckd", device_type, cylinders);
        let hardware = if features.is_empty() {
            String::new()
        } else if features.starts_with('[') {
            format!("\n{features}\n")
        } else {
            format!("\n[control-unit.\"040\"]\nfeatures = [{features}]\n")
        };
        std::fs::write(d.join("cpc.toml"), format!("{cpc_toml}{hardware}")).unwrap();
        std::fs::write(
            d.join("emio.toml"),
            format!("[device.\"{at:03X}\"]\nbackend = \"ckd\"\npath = \"vol.cckd\"\n"),
        )
        .unwrap();
        let model = if model.is_empty() {
            String::new()
        } else {
            format!(",MODEL={model}")
        };
        let iocp = card("ID    MSG1='MODELS'", false)
            + &card("CHPID PATH=((00,0,0)),TYPE=BY", false)
            + &card("CHPID PATH=((01,1,0)),TYPE=BL", false)
            + &card("CNTLUNIT CUNUMBR=000,PATH=00,SHARED=N,UNIT=2821,", true)
            + "               UNITADD=((0C,1))\n"
            + &card("IODEVICE ADDRESS=00C,UNIT=2540R,CUNUMBR=000", false)
            + &card(
                &format!("CNTLUNIT CUNUMBR=040,PATH=01,SHARED=N,UNIT={cu},"),
                true,
            )
            + &format!("               UNITADD=(({:02X},8))\n", at & 0xF8)
            + &card(
                &format!("IODEVICE ADDRESS=({at:03X},1),UNIT={unit},CUNUMBR=040{model}"),
                false,
            );
        std::fs::write(d.join("iocds/A0.iocp"), iocp).unwrap();
        let dir = CpcDirectory::open(&d).unwrap();
        power_on_reset(&dir, "default", std::sync::mpsc::channel().0).map(|on| {
            // The 3990 keeps no usage counts to offload (D197 Q3).
            if cu == "3990" {
                let m = ferrite::offload(&on, at);
                assert!(
                    m.text.ends_with(": the 3990 keeps no usage counts"),
                    "{m:?}"
                );
            }
            // Errors of the medium (D199 Q4): not the 3390's; a 3380's
            // within its cylinders.
            let set = |cylinder: &str| {
                ferrite::fault(&on, at, &[cylinder, "0", "1", "data", "permanent"])
            };
            if unit == "3390" {
                let m = set("0");
                assert_eq!(m.number, 235, "{m:?}");
                assert!(
                    m.text
                        .ends_with(": the 3390's data checks are not modelled"),
                    "{m:?}"
                );
            } else if cu == "3990" {
                assert_eq!(set("0").number, 232);
                let m = set("65535");
                assert_eq!(m.number, 235, "{m:?}");
                assert!(m.text.contains("is outside the drive"), "{m:?}");
            }
            on.machine
                .io()
                .with_device(at, |device| {
                    let mem = MainStorage::new(64 * 1024);
                    mem.write(0x100, &[command, 0, 0x20, 0, 0x20, 0, 0, 7])
                        .unwrap();
                    // Sense ID, or zeros where it is rejected (the 3830).
                    let mut id = [0u8; 7];
                    if matches!(start(&mem, 0x100, device), Start::Completed(_)) {
                        mem.read(0x2000, &mut id).unwrap();
                    }
                    id
                })
                .unwrap()
        })
    };
    let attach = |cu: &str, unit: &str, model: &str, device_type: u8, cylinders: u32| {
        attach_at(0x140, 0xE4, "", cu, unit, model, device_type, cylinders)
    };
    let id = |control: [u8; 3], device: [u8; 3]| {
        [
            0xFF, control[0], control[1], control[2], device[0], device[1], device[2],
        ]
    };
    let c3990 = [0x39, 0x90, 0xC2];
    for (cu, unit, model, device_type, cylinders, expected) in [
        // By size: Hercules' 3380 E and K, TK4-'s 3390 model 2 of 2047
        // cylinders, a full 3390 model 3.
        (
            "3990",
            "3380",
            "",
            0x80,
            1772,
            id(c3990, [0x33, 0x80, 0x0A]),
        ),
        (
            "3990",
            "3380",
            "",
            0x80,
            2658,
            id(c3990, [0x33, 0x80, 0x1E]),
        ),
        (
            "3990",
            "3390",
            "",
            0x90,
            2047,
            id(c3990, [0x33, 0x90, 0x06]),
        ),
        (
            "3990",
            "3390",
            "",
            0x90,
            3340,
            id(c3990, [0x33, 0x90, 0x0A]),
        ),
        // By MODEL=: the J, which has the A's size; a smaller volume of a
        // model 9.
        (
            "3990",
            "3380",
            "J",
            0x80,
            886,
            id(c3990, [0x33, 0x80, 0x16]),
        ),
        (
            "3990",
            "3390",
            "9",
            0x90,
            1114,
            id(c3990, [0x33, 0x90, 0x0C]),
        ),
        // The A on the 3880 as before.
        (
            "3880",
            "3380",
            "",
            0x80,
            886,
            id([0x38, 0x80, 0x03], [0x33, 0x80, 0x02]),
        ),
        // The 3340 (D132): its data module by size or MODEL= on the 3880;
        // on the 3830 model 2, Sense ID rejected.
        (
            "3880",
            "3340",
            "",
            0x40,
            698,
            id([0x38, 0x80, 0x01], [0x33, 0x40, 0x02]),
        ),
        (
            "3880",
            "3340",
            "",
            0x40,
            349,
            id([0x38, 0x80, 0x01], [0x33, 0x40, 0x01]),
        ),
        (
            "3880",
            "3340",
            "70",
            0x40,
            349,
            id([0x38, 0x80, 0x01], [0x33, 0x40, 0x02]),
        ),
        ("3830", "3340", "", 0x40, 698, [0; 7]),
        // The 3330 and the 3333 (D206): on the 3880 Sense ID by the
        // model; on the 3830 rejected.
        (
            "3880",
            "3330",
            "",
            0x30,
            411,
            id([0x38, 0x80, 0x01], [0x33, 0x30, 0x01]),
        ),
        (
            "3880",
            "3333",
            "11",
            0x30,
            815,
            id([0x38, 0x80, 0x01], [0x33, 0x30, 0x11]),
        ),
        ("3830", "3330", "", 0x30, 411, [0; 7]),
        ("3830", "3333", "11", 0x30, 815, [0; 7]),
        // The 3375 (D134): on the 3880, up to its SA cylinder; MODEL= is
        // not looked at.
        (
            "3880",
            "3375",
            "",
            0x75,
            962,
            id([0x38, 0x80, 0x01], [0x33, 0x75, 0x00]),
        ),
        (
            "3880",
            "3375",
            "2",
            0x75,
            959,
            id([0x38, 0x80, 0x01], [0x33, 0x75, 0x00]),
        ),
    ] {
        let got = attach(cu, unit, model, device_type, cylinders)
            .unwrap_or_else(|e| panic!("{unit} {model} {cylinders} on a {cu}: {e}"));
        assert_eq!(got, expected, "{unit} {model} {cylinders} on a {cu}");
    }
    // A 3880 model in cpc.toml changes no Sense ID (D209 Q3): byte 3
    // X'03' for the 3380, X'01' for the others ([3880] Fig. 4-3, note 1).
    for (cu_model, unit, device_type, cylinders, byte3, device) in [
        ("2", "3380", 0x80, 886, 0x03, [0x33, 0x80, 0x02]),
        ("3", "3380", 0x80, 886, 0x03, [0x33, 0x80, 0x02]),
        ("1", "3340", 0x40, 698, 0x01, [0x33, 0x40, 0x02]),
        ("2", "3330", 0x30, 411, 0x01, [0x33, 0x30, 0x01]),
        ("4", "3375", 0x75, 962, 0x01, [0x33, 0x75, 0x00]),
    ] {
        let hardware = format!("[control-unit.\"040\"]\nmodel = \"{cu_model}\"");
        let got = attach_at(
            0x140,
            0xE4,
            &hardware,
            "3880",
            unit,
            "",
            device_type,
            cylinders,
        )
        .unwrap_or_else(|e| panic!("{unit} on a 3880 model {cu_model}: {e}"));
        assert_eq!(
            got,
            id([0x38, 0x80, byte3], device),
            "{unit} on a model {cu_model}"
        );
    }
    // The speed matching buffer (D210): byte 3 X'C3' for the 3380, X'C1'
    // for the 3375 ([3880] Fig. 4-3, notes 2 and 3).
    for (unit, device_type, cylinders, byte3, device) in [
        ("3380", 0x80, 886, 0xC3, [0x33, 0x80, 0x02]),
        ("3375", 0x75, 962, 0xC1, [0x33, 0x75, 0x00]),
    ] {
        let got = attach_at(
            0x140,
            0xE4,
            "[control-unit.\"040\"]\nfeatures = [\"speed-matching-buffer\"]",
            "3880",
            unit,
            "",
            device_type,
            cylinders,
        )
        .unwrap_or_else(|e| panic!("{unit} with the buffer: {e}"));
        assert_eq!(
            got,
            id([0x38, 0x80, byte3], device),
            "{unit} with the buffer"
        );
    }
    for (cu, unit, model, device_type, cylinders, error) in [
        (
            "3880",
            "3380",
            "",
            0x80,
            1772,
            "vol.cckd: the 3380-E attaches to a 3990, or to a 3880 with \
             3380-extended-attachment or 3380-aj4-ak4-attachment",
        ),
        (
            "3990",
            "3390",
            "",
            0x90,
            10066,
            "a 3390 image of 10066 cylinders is larger than any 3390 model (10065)",
        ),
        (
            "3990",
            "3380",
            "D",
            0x80,
            1772,
            "a 3380 image of 1772 cylinders is larger than a 3380-D (887)",
        ),
        (
            "3990",
            "3390",
            "4",
            0x90,
            1114,
            "3390 model \"4\": 1, 2, 3, 9",
        ),
        (
            "3990",
            "3340",
            "",
            0x40,
            698,
            "the 3340 attaches to a 3830 or a 3880, not to a 3990",
        ),
        (
            "3880",
            "3340",
            "",
            0x40,
            702,
            "a 3340 image of 702 cylinders is larger than any 3340 model (701)",
        ),
        (
            "3990",
            "3330",
            "",
            0x30,
            411,
            "the 3330 attaches to a 3830 or a 3880, not to a 3990",
        ),
        (
            "2314",
            "3333",
            "",
            0x30,
            411,
            "the 3333 attaches to a 3830 or a 3880, not to a 2314",
        ),
        (
            "3830",
            "3375",
            "",
            0x75,
            960,
            "the 3375 attaches to a 3880, not to a 3830",
        ),
        (
            "3990",
            "3375",
            "",
            0x75,
            960,
            "the 3375 attaches to a 3880, not to a 3990",
        ),
        (
            "3880",
            "3375",
            "",
            0x75,
            963,
            "a 3375 image of 963 cylinders is larger than any 3375 model (962)",
        ),
    ] {
        let e = attach(cu, unit, model, device_type, cylinders).unwrap_err();
        assert!(e.starts_with("device 140: ") && e.contains(error), "{e}");
    }
    // The 3375's controller and actuator from its address (D134): X'5D'
    // is storage director 2, controller 3, actuator 5 ([1666] folio 26),
    // sense byte 4 X'1D'.
    let sense = attach_at(0x15D, 0x04, "", "3880", "3375", "", 0x75, 960).unwrap();
    assert_eq!(sense[4], 0x1D, "{sense:02X?}");
    // The 70F and the B2F by `model` of `[device."nnn"]` in cpc.toml, as
    // IOCP's MODEL= has two characters (D207 Q10); MODEL= with it, if
    // given, the same or its first two.
    let model_of_device = |at: u16, model: &str| {
        if model.is_empty() {
            String::new()
        } else {
            format!("[device.\"{at:03X}\"]\nmodel = \"{model}\"")
        }
    };
    // The 70F (D207 Q1): Sense ID a 70's; sense byte 2 RPS and the
    // module 110, fixed heads.
    for mod_model in ["", "70"] {
        let hardware = model_of_device(0x140, "70F");
        let got = attach_at(0x140, 0xE4, &hardware, "3880", "3340", mod_model, 0x40, 698).unwrap();
        assert_eq!(got, id([0x38, 0x80, 0x01], [0x33, 0x40, 0x02]));
        let sense =
            attach_at(0x140, 0x04, &hardware, "3880", "3340", mod_model, 0x40, 698).unwrap();
        assert_eq!(sense[2], 0x86, "{sense:02X?}");
    }
    // The 3344 (D207) at a primary address, X'42' (string 0, drive 2;
    // [3880] Fig. A-3), and at a secondary, X'62' (string 0, drive 2;
    // the B2F's fixed heads are its primary's), and X'50' (string 2, drive
    // 0): Sense ID 3344 model 00 on the 3880, rejected on the 3830; sense
    // byte 2 RPS, drive type and the module (110 for fixed heads), byte 4
    // the string and the drive on the 3880, drive C's bit on the 3830.
    for (at, cu, mod_model, model, cylinders, byte2, byte4) in [
        (0x142, "3880", "", "", 704, 0x8A, 0x02),
        (0x142, "3880", "B2", "", 704, 0x8A, 0x02),
        (0x142, "3880", "", "B2F", 704, 0x8E, 0x02),
        (0x142, "3880", "B2", "b2f", 704, 0x8E, 0x02),
        (0x162, "3880", "", "B2F", 704, 0x8A, 0x02),
        (0x142, "3830", "", "B2F", 698, 0x8E, 0x20),
        (0x150, "3880", "", "", 698, 0x8A, 0x80),
    ] {
        let what = format!("3344 {mod_model}/{model} at {at:03X} on a {cu}");
        let hardware = model_of_device(at, model);
        let got = attach_at(at, 0xE4, &hardware, cu, "3344", mod_model, 0x40, cylinders)
            .unwrap_or_else(|e| panic!("{what}: {e}"));
        let expected = if cu == "3880" {
            id([0x38, 0x80, 0x01], [0x33, 0x44, 0x00])
        } else {
            [0; 7]
        };
        assert_eq!(got, expected, "{what}");
        let sense = attach_at(at, 0x04, &hardware, cu, "3344", mod_model, 0x40, cylinders).unwrap();
        assert_eq!((sense[2], sense[4]), (byte2, byte4), "{what}: {sense:02X?}");
    }
    // `model` refused (D207 Q10): not the unit's, MODEL= of another,
    // with a 3287's key, on another DASD.
    for (hardware, unit, mod_model, device_type, cylinders, error) in [
        (
            model_of_device(0x140, "B1"),
            "3344",
            "",
            0x40,
            704,
            "cpc.toml: device 140: model \"B1\" is not a 3344's: B2, B2F",
        ),
        (
            model_of_device(0x140, "70F"),
            "3340",
            "35",
            0x40,
            698,
            "cpc.toml: device 140: model 70F and IODEVICE's MODEL=35 disagree (MODEL=70F or 70)",
        ),
        (
            model_of_device(0x140, "35"),
            "3340",
            "70",
            0x40,
            349,
            "cpc.toml: device 140: model 35 and IODEVICE's MODEL=70 disagree (MODEL=35)",
        ),
        (
            "[device.\"140\"]\nbuffer = 1920".to_string(),
            "3340",
            "",
            0x40,
            698,
            "cpc.toml: device 140: a 3340 takes only model, not the settings of a 3287, a 2703 \
             line or a 1403",
        ),
        (
            model_of_device(0x140, "70"),
            "3380",
            "",
            0x80,
            886,
            "cpc.toml: device 140: UNIT=3380 takes no settings",
        ),
    ] {
        let at = if unit == "3344" { 0x142 } else { 0x140 };
        let hardware = hardware.replace("\"140\"", &format!("\"{at:03X}\""));
        let error = error.replace("device 140", &format!("device {at:03X}"));
        let e = attach_at(
            at,
            0xE4,
            &hardware,
            "3880",
            unit,
            mod_model,
            device_type,
            cylinders,
        )
        .unwrap_err();
        assert_eq!(e, error);
    }
    // A 3344 where the 3880 has a 3340 (D207): unit addresses X'40' (string
    // 0, drive 0), X'58' (string 3) and X'50' (string 2, drive 0; its 3344s
    // are at 10, 11 and 14-17), each naming where the string's 3344s are.
    for (at, error) in [
        (
            0x140,
            "device 140: unit address 40 is a 3340's on string 0, not a 3344's: \
             its 3344s have the primary addresses 42-47 (GA26-1661-9 Fig. A-3)",
        ),
        (
            0x158,
            "device 158: unit address 58 is a 3340's on string 3, not a 3344's: \
             it has no 3344s, only strings 0 and 2 do (GA26-1661-9 Fig. A-3)",
        ),
        (
            0x152,
            "device 152: unit address 52 is a 3340's on string 2, not a 3344's: \
             its 3344s have the primary addresses 50, 51 and 54-57 (GA26-1661-9 Fig. A-3)",
        ),
    ] {
        let e = attach_at(at, 0xE4, "", "3880", "3344", "", 0x40, 704).unwrap_err();
        assert_eq!(e, error);
    }
    for (cu, model, cylinders, error) in [
        (
            "3990",
            "",
            704,
            "device 142: the 3344 attaches to a 3830 or a 3880, not to a 3990",
        ),
        (
            "3880",
            "",
            705,
            "a 3344 image of 705 cylinders is larger than any 3344 model (704)",
        ),
        ("3880", "B1", 698, "3344 model \"B1\": B2, B2F"),
        (
            "3880",
            "B2",
            705,
            "a 3344 image of 705 cylinders is larger than a 3344 (704)",
        ),
    ] {
        let e = attach_at(0x142, 0xE4, "", cu, "3344", model, 0x40, cylinders).unwrap_err();
        assert!(e.contains(error), "{e}");
    }
    // The 3330 on the 3880 (D206): drive B's code in sense byte 4
    // ([3880] p. 8-6); the 3880's channel switches for the 3330, not the
    // model 4's two-channel switch ([3880] pp. 1-4, 1-5).
    let sense = attach_at(0x141, 0x04, "", "3880", "3330", "", 0x30, 411).unwrap();
    assert_eq!(sense[4], 0x31, "{sense:02X?}");
    let eight = "\"eight-channel-switch\"";
    let got = attach_at(0x140, 0xE4, eight, "3880", "3330", "", 0x30, 411).unwrap();
    assert_eq!(got, id([0x38, 0x80, 0x01], [0x33, 0x30, 0x01]));
    let two = "\"two-channel-switch\"";
    let e = attach_at(0x140, 0xE4, two, "3880", "3330", "", 0x30, 411).unwrap_err();
    assert!(e.contains("two-channel-switch"), "{e}");
    // The 3380 on a 3880 with its attachments (D203): Sense ID byte 3
    // X'05' with feature 3005, which rules when both are given; byte 6 by
    // the model, the J and K X'16' and X'1E' as Fig. 4-4 and the 3990's
    // Table 34 have them (model choice: Fig. 4-3's note 5 prints X'12' and
    // X'1A').
    let extended = "\"3380-extended-attachment\"";
    let f3005 = "\"3380-aj4-ak4-attachment\"";
    let both = format!("{extended}, {f3005}");
    let c3880 = [0x38, 0x80, 0x03];
    let c3005 = [0x38, 0x80, 0x05];
    for (features, model, cylinders, expected) in [
        (extended, "", 886, id(c3880, [0x33, 0x80, 0x02])),
        (extended, "D", 886, id(c3880, [0x33, 0x80, 0x06])),
        (extended, "", 1772, id(c3880, [0x33, 0x80, 0x0A])),
        (f3005, "D", 886, id(c3005, [0x33, 0x80, 0x06])),
        (f3005, "J", 886, id(c3005, [0x33, 0x80, 0x16])),
        (f3005, "", 1772, id(c3005, [0x33, 0x80, 0x0A])),
        (f3005, "", 2658, id(c3005, [0x33, 0x80, 0x1E])),
        (&both, "", 1772, id(c3005, [0x33, 0x80, 0x0A])),
    ] {
        let got = attach_at(
            0x140, 0xE4, features, "3880", "3380", model, 0x80, cylinders,
        )
        .unwrap_or_else(|e| panic!("{features} {model} {cylinders}: {e}"));
        assert_eq!(got, expected, "{features} {model} {cylinders}");
    }
    // Refused: a model the attachment does not carry; the A with feature
    // 3005 (model choice, D203); a feature where no 3880 of a 3380 is.
    for (features, cu, unit, model, device_type, cylinders, error) in [
        (
            "",
            "3880",
            "3380",
            "",
            0x80,
            1772,
            "vol.cckd: the 3380-E attaches to a 3990, or to a 3880 with \
             3380-extended-attachment or 3380-aj4-ak4-attachment",
        ),
        (
            extended,
            "3880",
            "3380",
            "J",
            0x80,
            886,
            "vol.cckd: the 3380-J attaches to a 3990, or to a 3880 with \
             3380-aj4-ak4-attachment",
        ),
        (
            extended,
            "3880",
            "3380",
            "",
            0x80,
            2658,
            "vol.cckd: the 3380-K attaches to a 3990, or to a 3880 with \
             3380-aj4-ak4-attachment",
        ),
        (
            f3005,
            "3880",
            "3380",
            "",
            0x80,
            886,
            "vol.cckd: the 3380 A (A04, AA4, B04) does not attach to a 3880 with \
             3380-aj4-ak4-attachment (feature 3005)",
        ),
        (
            f3005,
            "3990",
            "3380",
            "",
            0x80,
            1772,
            "3380-aj4-ak4-attachment is not a feature of the storage control of the \
             3380-E (none modelled)",
        ),
        (
            extended,
            "3880",
            "3375",
            "",
            0x75,
            960,
            "3380-extended-attachment is not a feature of the storage control of the 3375",
        ),
    ] {
        let e = attach_at(
            0x140,
            0xE4,
            features,
            cu,
            unit,
            model,
            device_type,
            cylinders,
        )
        .unwrap_err();
        assert!(
            e.contains(error),
            "{features} {unit} {model} on a {cu}: {e}"
        );
    }
    let _ = std::fs::remove_dir_all(&d);
}

/// The settings of a 3287 (D66): the defaults, the buffer
/// sizes of the 3274's table, 3564 not on a B unit, the print line and
/// the form in their ranges.
#[test]
fn printer_3287_settings() {
    let hw = |buffer, print_line, form_lines| DeviceHardware {
        buffer,
        print_line,
        form_lines,
        ..DeviceHardware::default()
    };
    assert_eq!(
        printer_settings(0xC7, DisplayUnit::B, None).unwrap(),
        Settings {
            buffer: 1920,
            print_line: 132,
            form_lines: 66
        }
    );
    let s = printer_settings(
        0xC7,
        DisplayUnit::D,
        Some(&hw(Some(3564), Some(80), Some(99))),
    )
    .unwrap();
    assert_eq!((s.buffer, s.print_line, s.form_lines), (3564, 80, 99));
    for b in [960, 1920, 2560, 3440] {
        assert_eq!(
            printer_settings(0xC7, DisplayUnit::B, Some(&hw(Some(b), None, None)))
                .unwrap()
                .buffer,
            b
        );
    }
    for (h, unit, expected) in [
        (
            hw(Some(3564), None, None),
            DisplayUnit::B,
            "device 0C7: buffer 3564 needs a 3274 A, C or D unit",
        ),
        (
            hw(Some(1000), None, None),
            DisplayUnit::D,
            "device 0C7: buffer 1000 is not a buffer size of the 3287",
        ),
        (
            hw(None, Some(0), None),
            DisplayUnit::B,
            "print_line 0 is not 1 to 132",
        ),
        (
            hw(None, Some(133), None),
            DisplayUnit::B,
            "print_line 133 is not 1 to 132",
        ),
        (
            hw(None, None, Some(0)),
            DisplayUnit::B,
            "form_lines 0 is not 1 to 99",
        ),
        (
            hw(None, None, Some(100)),
            DisplayUnit::B,
            "form_lines 100 is not 1 to 99",
        ),
    ] {
        let e = printer_settings(0xC7, unit, Some(&h)).unwrap_err();
        assert!(e.contains(expected), "{e}");
    }
    // A 2703 line's settings are not a 3287's.
    for h in [
        DeviceHardware {
            terminal_control: Some(TerminalControl::Twx),
            ..DeviceHardware::default()
        },
        DeviceHardware {
            switched: Some(false),
            ..DeviceHardware::default()
        },
    ] {
        let e = printer_settings(0xC7, DisplayUnit::B, Some(&h)).unwrap_err();
        assert!(
            e.contains("device 0C7: terminal_control and switched are settings of a 2703 line"),
            "{e}"
        );
    }
}

/// The settings of a 2703 line (D69): the terminal control
/// required, switched by default, a 3287's settings refused; one terminal
/// control per line set; the break key.
#[test]
fn line_settings() {
    use TerminalControl::{Bsc, Ibm1, Twx};
    let twx = DeviceHardware {
        terminal_control: Some(Twx),
        ..DeviceHardware::default()
    };
    assert_eq!(line_hardware(0x680, Some(&twx)), Ok((Twx, true)));
    let leased = DeviceHardware {
        switched: Some(false),
        ..twx.clone()
    };
    assert_eq!(line_hardware(0x680, Some(&leased)), Ok((Twx, false)));
    for (h, expected) in [
        (None, "device 680: a 2703 line needs its terminal_control"),
        (
            Some(DeviceHardware {
                switched: Some(true),
                ..DeviceHardware::default()
            }),
            "device 680: a 2703 line needs its terminal_control",
        ),
        (
            Some(DeviceHardware {
                buffer: Some(1920),
                ..twx.clone()
            }),
            "device 680: buffer, print_line and form_lines are settings of a 3287",
        ),
        (
            Some(DeviceHardware {
                print_line: Some(80),
                ..twx.clone()
            }),
            "settings of a 3287",
        ),
        (
            Some(DeviceHardware {
                form_lines: Some(66),
                ..twx.clone()
            }),
            "settings of a 3287",
        ),
    ] {
        let e = line_hardware(0x680, h.as_ref()).unwrap_err();
        assert!(e.contains(expected), "{e}");
    }
    // TK5's lines: BSC 670-673, TWX 680-683, 2741 688-68F.
    let sets = |lines: &[(u16, TerminalControl)]| line_sets(&lines.iter().copied().collect());
    let tk5: Vec<_> = (0x670..0x674)
        .map(|n| (n, Bsc))
        .chain((0x680..0x684).map(|n| (n, Twx)))
        .chain((0x688..0x690).map(|n| (n, Ibm1)))
        .collect();
    assert_eq!(sets(&tk5), Ok(()));
    // Two BSC sets of four in a group of eight.
    assert_eq!(sets(&[(0x670, Bsc), (0x674, Bsc)]), Ok(()));
    for (lines, expected) in [
        (
            vec![(0x680, Twx), (0x687, Ibm1)],
            "devices 680 and 687: twx and ibm1",
        ),
        (
            vec![(0x680, Twx), (0x684, Ibm1)],
            "devices 680 and 684: twx and ibm1",
        ),
        (
            vec![(0x670, Bsc), (0x674, Twx)],
            "devices 670 and 674: bsc and twx",
        ),
        (
            vec![(0x674, Bsc), (0x670, Twx)],
            "devices 670 and 674: twx and bsc",
        ),
        (
            vec![(0x671, Bsc), (0x673, Ibm1)],
            "devices 671 and 673: bsc and ibm1",
        ),
    ] {
        let e = sets(&lines).unwrap_err();
        assert!(e.contains(expected), "{e}");
        assert!(e.contains("one terminal control"), "{e}");
    }
    // The break key.
    for (key, code) in [
        ("^C", Some(3)),
        ("^c", Some(3)),
        ("^@", Some(0)),
        ("^_", Some(0x1F)),
    ] {
        assert_eq!(control_key(key), code, "{key}");
    }
    for key in ["C", "^", "^C^", "^1", "^`", "^{", "", "^\u{80}"] {
        assert_eq!(control_key(key), None, "{key:?}");
    }
}

/// The 2703 lines of a CPC (D69): the terminals of
/// `telnet-line` in groups by port, the other ends of BSC lines
/// (`bsc-line`), a line without one attached, the errors.
#[test]
fn telnet_line_backends() {
    let d = Scratch::new("hardware-2703");
    std::fs::create_dir_all(d.join("iocds")).unwrap();
    std::fs::create_dir_all(d.join("profiles/load")).unwrap();
    std::fs::write(
        d.join("iocds/A0.iocp"),
        "         ID    MSG1='2703 TEST'\n\
         \x20        CHPID PATH=((00,0,0)),TYPE=BY\n\
         \x20        CNTLUNIT CUNUMBR=000,PATH=00,SHARED=N,UNIT=2821,              X\n\
         \x20              UNITADD=((0C,1))\n\
         \x20        IODEVICE ADDRESS=00C,UNIT=2540R,CUNUMBR=000\n\
         \x20        CNTLUNIT CUNUMBR=068,PATH=00,SHARED=N,UNIT=2703,              X\n\
         \x20              UNITADD=((80,16))\n\
         \x20        IODEVICE ADDRESS=(080,8),UNIT=2703,CUNUMBR=068\n\
         \x20        IODEVICE ADDRESS=(088,1),UNIT=2703,CUNUMBR=068\n",
    )
    .unwrap();
    std::fs::write(
        d.join("profiles/load/default.toml"),
        "ldipl = \"prog.txt\"\n",
    )
    .unwrap();
    let with = |devices: &str, emio: &str| {
        std::fs::write(
            d.join("cpc.toml"),
            format!("name = \"L\"\nmodel = \"3033\"\nstorage = 1\n\n[tn3270]\nport = 0\n{devices}"),
        )
        .unwrap();
        std::fs::write(d.join("emio.toml"), emio).unwrap();
        let dir = CpcDirectory::open(&d).unwrap();
        power_on_reset(&dir, "default", std::sync::mpsc::channel().0)
    };
    let line =
        |n: &str, control: &str| format!("[device.\"{n}\"]\nterminal_control = \"{control}\"\n");
    let all_twx: String = ["080", "081", "082", "083", "084", "085"]
        .iter()
        .map(|n| line(n, "twx"))
        .collect::<String>()
        + &line("086", "twx").replace("twx\"\n", "twx\"\nswitched = false\n")
        + &line("087", "twx")
        + &line("088", "ibm1");
    let telnet = |n: &str, port: u16, rest: &str| {
        format!("[device.\"{n}\"]\nbackend = \"telnet-line\"\nport = {port}\n{rest}")
    };
    // Two groups: 080 and 082 on one port, 081 on another; 083 without
    // a terminal; 088 a 2741 line, not modelled yet.
    let on = with(
        &all_twx,
        &(telnet("080", 4001, "")
            + &telnet("081", 4002, "bind = \"127.0.0.2\"\neol = \"cr\"\n")
            + &telnet(
                "082",
                4001,
                "parity = \"even\"\nbreak_key = \"^B\"\nanswerback = \"FE\"\nskip = [\"DF\", \"88\"]\n",
            )
            + &telnet("084", 4001, "parity = \"odd\"\neol = \"cr-xoff\"\n")
            + &telnet("085", 4001, "parity = \"space\"\n")
            // With the lines of the default, which is localhost.
            + &telnet("086", 4001, "bind = \"127.0.0.1\"\n")
            + &telnet("087", 4001, "bind = \"::1\"\n")
            + &telnet(
                "088",
                4003,
                "code = \"ebcd\"\nprint_inhibit = false\nbreak_key = \"^B\"\n",
            )),
    )
    .unwrap();
    let groups: Vec<(String, u16, Vec<u16>)> = on
        .telnet_lines
        .iter()
        .map(|g| {
            (
                g.bind.clone(),
                g.port,
                g.lines.iter().map(|(n, _, _)| *n).collect(),
            )
        })
        .collect();
    assert_eq!(
        groups,
        [
            ("127.0.0.2".to_string(), 4002, vec![0x081]),
            (
                "localhost".to_string(),
                4001,
                vec![0x080, 0x082, 0x084, 0x085, 0x086, 0x087]
            ),
            ("localhost".to_string(), 4003, vec![0x088]),
        ]
    );
    let teletype = |s: &Station| match s {
        Station::Teletype(t) => t.clone(),
        other => panic!("{other:?}"),
    };
    let t = &teletype(&on.telnet_lines[1].lines[1].2);
    assert_eq!(
        (t.parity, t.break_key, t.answerback.as_deref()),
        (ferrite_host::teletype::Parity::Even, Some(2), Some("FE"))
    );
    assert_eq!(t.skip, [0xDF, 0x88]);
    assert!(teletype(&on.telnet_lines[1].lines[0].2).skip.is_empty());
    assert_eq!(
        teletype(&on.telnet_lines[0].lines[0].2).eol,
        ferrite_host::teletype::Eol::Cr
    );
    use ferrite_host::teletype::{Eol, Parity};
    let group = &on.telnet_lines[1].lines;
    let terminals: Vec<(Eol, Parity)> = group
        .iter()
        .map(|(_, _, t)| (teletype(t).eol, teletype(t).parity))
        .collect();
    assert_eq!(
        terminals,
        [
            (Eol::Xoff, Parity::Mark),
            (Eol::Xoff, Parity::Even),
            (Eol::CrXoff, Parity::Odd),
            (Eol::Xoff, Parity::Space),
            (Eol::Xoff, Parity::Mark),
            (Eol::Xoff, Parity::Mark),
        ]
    );
    // The lines send at the host's pace (the real-time mode); 080 is
    // switched and answers no call without its Enable, 086 is leased.
    assert!(format!("{:?}", group[0].1).contains("Host"));
    assert!(!group[0].1.answers());
    assert!(group[4].1.answers());
    let notes: Vec<String> = on.notes.iter().map(|m| m.to_string()).collect();
    assert!(
        notes
            .iter()
            .any(|m| m.contains("device 083: no terminal in emio.toml (telnet-line): attached")),
        "{notes:?}"
    );
    // 088 is a 2741 of EBCD code without Print Inhibit.
    match &on.telnet_lines[2].lines[0].2 {
        Station::Ibm2741(t) => {
            assert_eq!(t.code, ferrite_host::ibm2741::Code::Ebcd);
            assert!(!t.print_inhibit && t.receive_interrupt && t.transmit_interrupt);
            assert_eq!(t.break_key, Some(2));
        }
        other => panic!("{other:?}"),
    }
    assert!(
        !notes
            .iter()
            .any(|m| m.contains("device 080") || m.contains("device 082")),
        "{notes:?}"
    );
    // The lines are attached, the 2741 line too.
    let io = on.machine.io();
    assert_eq!(io.with_device(0x083, |_| ()), Some(()));
    assert_eq!(io.with_device(0x088, |_| ()), Some(()));
    drop(on);
    // A BSC line: attached; without its other end no call comes.
    let all_bsc = all_twx.replace("ibm1", "bsc");
    let on = with(&all_bsc, "").unwrap();
    let notes: Vec<String> = on.notes.iter().map(|m| m.to_string()).collect();
    assert!(
        notes.iter().any(|m| m.contains(
            "device 088: no other end in emio.toml (bsc-line or tcpnje): attached, no \
                       call comes"
        )),
        "{notes:?}"
    );
    assert_eq!(on.machine.io().with_device(0x088, |_| ()), Some(()));
    assert!(on.bsc_lines.is_empty());
    drop(on);
    let bsc = |rest: &str| format!("[device.\"088\"]\nbackend = \"bsc-line\"\n{rest}");
    let autocall = "[control-unit.\"068\"]\nfeatures = [\"autocall\"]\n";
    let leased = all_bsc.replace("bsc\"\n", "bsc\"\nswitched = false\n");
    for (devices, emio, listen, connect, dial) in [
        (
            all_bsc.clone(),
            bsc("port = 3780\n"),
            Some(("localhost", 3780)),
            None,
            false,
        ),
        (
            all_bsc.clone() + autocall,
            bsc("port = 3780\nbind = \"0.0.0.0\"\n"),
            Some(("0.0.0.0", 3780)),
            None,
            true,
        ),
        (all_bsc.clone() + autocall, bsc(""), None, None, true),
        (
            leased.clone(),
            bsc("connect = \"host:3780\"\n"),
            None,
            Some("host:3780"),
            false,
        ),
        // On a leased line Dial is no call: the feature makes none.
        (
            leased.clone() + autocall,
            bsc("port = 3780\nconnect = \"host:3780\"\n"),
            Some(("localhost", 3780)),
            Some("host:3780"),
            false,
        ),
    ] {
        let on = with(&devices, &emio).unwrap();
        let [b] = on.bsc_lines.as_slice() else {
            panic!("{emio}");
        };
        assert_eq!(b.device, 0x088);
        assert_eq!(
            b.listen.as_ref().map(|(a, p)| (a.as_str(), *p)),
            listen,
            "{emio}"
        );
        assert_eq!(b.connect.as_deref(), connect, "{emio}");
        assert_eq!(b.dial, dial, "{emio}");
        assert_eq!(b.line.answers(), connect.is_some(), "{emio}");
        let notes: Vec<String> = on.notes.iter().map(|m| m.to_string()).collect();
        assert!(!notes.iter().any(|m| m.contains("device 088")), "{notes:?}");
    }
    // The far station of NJE over TCP (D78): a leased BSC line.
    let tcpnje = |at: &str, rest: &str| {
        format!(
            "[device.\"{at}\"]\nbackend = \"tcpnje\"\nlnode = \"MVSA\"\nrnode = \"MVSB\"\n\
             rhost = \"127.0.0.1\"\nrport = 1175\n{rest}"
        )
    };
    let on = with(&leased, &tcpnje("088", "lport = 47591\n")).unwrap();
    assert!(on.bsc_lines.is_empty());
    let notes: Vec<String> = on.notes.iter().map(|m| m.to_string()).collect();
    assert!(!notes.iter().any(|m| m.contains("device 088")), "{notes:?}");
    drop(on);
    for (devices, emio, expected) in [
        (
            all_bsc.clone(),
            tcpnje("088", "lport = 1175\n"),
            "emio.toml: device 088: tcpnje is the far station of a leased line (switched = false)",
        ),
        (
            leased.clone(),
            tcpnje("088", "lport = 0\n"),
            "emio.toml: device 088: lport and rport are 1 to 65535",
        ),
        (
            leased.clone(),
            tcpnje("088", "lport = 1175\n").replace("MVSA", "MVS-A"),
            "emio.toml: device 088: lnode \"MVS-A\" is not a node name",
        ),
        (
            leased.clone(),
            tcpnje("088", "lport = 1175\n").replace("\"MVSB\"", "\"\""),
            "emio.toml: device 088: rnode \"\" is not a node name",
        ),
        (
            leased.clone(),
            tcpnje("088", "lport = 1175\nbind = \"here\"\n"),
            "emio.toml: device 088: bind \"here\" is not an IP address",
        ),
        (
            leased.clone(),
            tcpnje("080", "lport = 1175\n"),
            "emio.toml: device 080: backend tcpnje, but the line's terminal control is not bsc",
        ),
        (
            leased.clone(),
            tcpnje("00C", "lport = 1175\n"),
            "emio.toml: device 00C: backend tcpnje, but no 2703 line of the IOCDS",
        ),
        (
            all_bsc.clone(),
            bsc("connect = \"host:1\"\n"),
            "emio.toml: device 088: connect is for a leased line (switched = false)",
        ),
        (
            all_bsc.clone(),
            bsc(""),
            "emio.toml: device 088: a bsc-line takes calls on a port, calls its other end",
        ),
        (
            leased.clone() + autocall,
            bsc(""),
            "emio.toml: device 088: a bsc-line takes calls on a port",
        ),
        (
            all_bsc.clone(),
            "[device.\"080\"]\nbackend = \"bsc-line\"\nport = 1\n".to_string(),
            "emio.toml: device 080: backend bsc-line, but the line's terminal control is not bsc",
        ),
        (
            all_bsc.clone(),
            "[device.\"00C\"]\nbackend = \"bsc-line\"\nport = 1\n".to_string(),
            "emio.toml: device 00C: backend bsc-line, but no 2703 line of the IOCDS",
        ),
        (
            all_bsc.clone(),
            telnet("088", 4001, ""),
            "emio.toml: device 088: backend telnet-line, but the line is a BSC line",
        ),
    ] {
        let e = with(&devices, &emio).err().unwrap();
        assert!(e.contains(expected), "{e}");
    }
    for (devices, emio, expected) in [
        (
            all_twx.clone(),
            telnet("00C", 4001, ""),
            "emio.toml: device 00C: backend telnet-line, but no 2703 line of the IOCDS",
        ),
        (
            all_twx.clone(),
            telnet("080", 4001, "break_key = \"x\"\n"),
            "emio.toml: device 080: break_key \"x\" is not a control key",
        ),
        (
            all_twx.clone(),
            telnet("080", 4001, "code = \"ebcd\"\n"),
            "emio.toml: device 080: code, element, receive_interrupt, transmit_interrupt, print_inhibit and aliases are settings of a 2741",
        ),
        (
            all_twx.clone(),
            telnet("088", 4001, "eol = \"cr\"\n"),
            "emio.toml: device 088: eol, parity, answerback and skip are settings of a TWX line",
        ),
        (
            all_twx.clone(),
            telnet("088", 4001, "skip = [\"DF\"]\n"),
            "emio.toml: device 088: eol, parity, answerback and skip are settings of a TWX line",
        ),
        (
            all_twx.clone(),
            telnet("080", 4001, "skip = [\"D\"]\n"),
            "emio.toml: device 080: skip \"D\" is not a byte in hexadecimal",
        ),
        (
            all_twx.clone(),
            telnet("080", 4001, "skip = [\"XY\"]\n"),
            "emio.toml: device 080: skip \"XY\" is not a byte in hexadecimal",
        ),
        (
            all_twx.clone(),
            telnet("088", 4001, "element = \"manifold-72\"\ncode = \"bcd\"\n"),
            "emio.toml: device 088: element is the print element of a correspondence 2741",
        ),
        (
            line("080", "twx"),
            String::new(),
            "cpc.toml: device 081: a 2703 line needs its terminal_control",
        ),
        (
            all_twx.clone() + &line("090", "ibm1"),
            String::new(),
            "cpc.toml: device 090 is not in the IOCDS",
        ),
        (
            ["080", "081", "082", "084", "085", "086", "087"]
                .iter()
                .map(|n| line(n, "twx"))
                .collect::<String>()
                + &line("083", "ibm1")
                + &line("088", "ibm1"),
            String::new(),
            "devices 080 and 083: twx and ibm1",
        ),
    ] {
        let e = with(&devices, &emio).err().unwrap();
        assert!(e.contains(expected), "{e}");
    }
    let _ = std::fs::remove_dir_all(&d);
}

/// The sides of a channel-to-channel adapter in `emio.toml` (D67): a
/// peer names its peer back; one of peer, listen and connect; a
/// ctca only for a CTCA or 3088 of the IOCDS; an adapter without its
/// backend is not attached.
#[test]
fn ctca_backends() {
    let d = Scratch::new("hardware-ctca");
    std::fs::create_dir_all(d.join("iocds")).unwrap();
    std::fs::create_dir_all(d.join("profiles/load")).unwrap();
    std::fs::write(
        d.join("cpc.toml"),
        "name = \"CTCA\"\nmodel = \"3033\"\nstorage = 1\n\n[tn3270]\nport = 0\n",
    )
    .unwrap();
    std::fs::write(
        d.join("iocds/A0.iocp"),
        "         ID    MSG1='CTCA TEST'\n\
         \x20        CHPID PATH=((00,0,0)),TYPE=BY\n\
         \x20        CHPID PATH=((01,1,0)),TYPE=BL\n\
         \x20        CNTLUNIT CUNUMBR=000,PATH=00,SHARED=N,UNIT=2821,              X\n\
         \x20              UNITADD=((0C,1))\n\
         \x20        IODEVICE ADDRESS=00C,UNIT=2540R,CUNUMBR=000\n\
         \x20        CNTLUNIT CUNUMBR=010,PATH=01,SHARED=N,UNIT=3088,              X\n\
         \x20              UNITADD=((00,3))\n\
         \x20        IODEVICE ADDRESS=(100,3),UNIT=CTCA,CUNUMBR=010\n",
    )
    .unwrap();
    std::fs::write(
        d.join("profiles/load/default.toml"),
        "ldipl = \"prog.txt\"\n",
    )
    .unwrap();
    let with = |emio: &str| {
        std::fs::write(d.join("emio.toml"), emio).unwrap();
        let dir = CpcDirectory::open(&d).unwrap();
        power_on_reset(&dir, "default", std::sync::mpsc::channel().0).map(|on| on.notes)
    };
    let ctca = |n: &str, rest: &str| format!("[device.\"{n}\"]\nbackend = \"ctca\"\n{rest}");
    for (emio, expected) in [
        (
            ctca("100", "peer = \"101\"\n") + &ctca("101", "peer = \"102\"\n"),
            "device 100: peer 101 is not a ctca whose peer is 100",
        ),
        (
            ctca("100", "peer = \"100\"\n"),
            "device 100: peer \"100\" is not another device number",
        ),
        (
            ctca("100", "peer = \"101\"\nconnect = \"127.0.0.1:1\"\n"),
            "device 100: a ctca has exactly one of peer, listen and connect",
        ),
        (
            ctca("100", ""),
            "device 100: a ctca has exactly one of peer, listen and connect",
        ),
        (
            ctca("100", "peer = \"1100\"\n"),
            "device 100: peer \"1100\" is not another device number",
        ),
        (
            ctca("00C", "connect = \"127.0.0.1:1\"\n"),
            "device 00C: backend ctca, but no CTCA or 3088 of the IOCDS",
        ),
    ] {
        let e = with(&emio).err().unwrap();
        assert!(e.contains(expected), "{e}");
    }
    // A port that is taken.
    let taken = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = taken.local_addr().unwrap().port();
    let e = with(&ctca("100", &format!("listen = {port}\n")))
        .err()
        .unwrap();
    assert!(
        e.contains(&format!("device 100: listen on 127.0.0.1:{port}")),
        "{e}"
    );
    // A pair at 100 and 101; 102 without a backend is not attached.
    let notes =
        with(&(ctca("100", "peer = \"101\"\n") + &ctca("101", "peer = \"100\"\n"))).unwrap();
    let notes: Vec<String> = notes.iter().map(|m| m.to_string()).collect();
    assert!(
        notes
            .iter()
            .any(|m| m.contains("device 102: no other side in emio.toml")),
        "{notes:?}"
    );
    assert!(
        !notes
            .iter()
            .any(|m| m.contains("device 100") || m.contains("device 101")),
        "{notes:?}"
    );
    let _ = std::fs::remove_dir_all(&d);
}

/// The 2703's TC I feature and the 2741's settings.
#[test]
fn settings_of_2741_lines() {
    use ferrite_host::ibm2741::{Code, Element};
    use ferrite_se::config::{Code2741, Element2741};
    let hw = |features: &[&str]| ControlUnitHardware {
        model: None,
        features: features.iter().map(|f| f.to_string()).collect(),
    };
    let none = Features2703::default();
    assert_eq!(features_2703(0x68, None), Ok(none));
    assert_eq!(features_2703(0x68, Some(&hw(&[]))), Ok(none));
    assert_eq!(
        features_2703(0x68, Some(&hw(&["2741-break"]))),
        Ok(Features2703 {
            break_2741: true,
            autocall: false
        })
    );
    assert_eq!(
        features_2703(0x68, Some(&hw(&["autocall", "2741-break"]))),
        Ok(Features2703 {
            break_2741: true,
            autocall: true
        })
    );
    for (h, expected) in [
        (
            hw(&["terminal-interrupt"]),
            "control unit 068: terminal-interrupt, the 2703's Type I Terminal Interrupt feature, is not modelled: no test bed is configured with it",
        ),
        (
            hw(&["auto-call"]),
            "control unit 068: auto-call is not a feature of the 2703 (2741-break, autocall)",
        ),
        (
            ControlUnitHardware {
                model: Some("1".into()),
                features: Vec::new(),
            },
            "control unit 068: model 1: the 2703 has no model that is modelled",
        ),
    ] {
        let e = features_2703(0x68, Some(&h)).unwrap_err();
        assert!(e.contains(expected), "{e}");
    }
    // The terminal: the defaults, the code, the element, the features,
    // the aliases.
    let t = terminal_2741("at", None, None, [None; 3], None).unwrap();
    assert_eq!(
        t,
        ferrite_host::ibm2741::Terminal::new(Code::Correspondence)
    );
    let t = terminal_2741(
        "at",
        Some(Code2741::Correspondence),
        Some(Element2741::Manifold72),
        [Some(false), Some(false), Some(false)],
        None,
    )
    .unwrap();
    assert_eq!(t.element, Element::Manifold72);
    assert!(!t.receive_interrupt && !t.transmit_interrupt && !t.print_inhibit);
    let t = terminal_2741("at", None, Some(Element2741::Courier72), [None; 3], None).unwrap();
    assert_eq!(t.element, Element::Courier72);
    for (code, expected) in [
        (Code2741::Bcd, Code::Bcd),
        (Code2741::Ebcd, Code::Ebcd),
        (Code2741::Correspondence, Code::Correspondence),
    ] {
        let t = terminal_2741("at", Some(code), None, [None; 3], None).unwrap();
        assert_eq!(t.code, expected);
        assert_eq!(t.element, Element::Courier72);
    }
    // An alias of the configuration takes the place of the code's own for
    // the same typed character (D169); the others stay.
    let aliases: std::collections::BTreeMap<String, String> = [
        ("<".to_string(), "±".to_string()),
        ("|".to_string(), "°".to_string()),
    ]
    .into();
    let t = terminal_2741("at", None, None, [None; 3], Some(&aliases)).unwrap();
    assert_eq!(t.aliases, [('>', '°'), ('<', '±'), ('|', '°')]);
    let one = |k: &str, v: &str| -> std::collections::BTreeMap<String, String> {
        [(k.to_string(), v.to_string())].into()
    };
    for (code, element, aliases, expected) in [
        (
            Some(Code2741::Ebcd),
            Some(Element2741::Courier72),
            None,
            "at: element is the print element of a correspondence 2741",
        ),
        (
            None,
            None,
            Some(one("<<", "¢")),
            "at: aliases \"<<\" = \"¢\": one character for one character",
        ),
        (
            None,
            None,
            Some(one("<", "")),
            "one character for one character",
        ),
        (
            None,
            None,
            Some(one("~", "¬")),
            "at: aliases '~' = '¬': the print element has no '¬'",
        ),
    ] {
        let e = terminal_2741("at", code, element, [None; 3], aliases.as_ref()).unwrap_err();
        assert!(e.contains(expected), "{e}");
    }
}

/// Further channel paths to a disk at the power-on reset (D211): a 3350
/// whose 3880 is on channels 1 and 2 answers at 150 and at 250 with a
/// channel-switch feature, and is refused without one, as is a third
/// channel beyond the feature's two; IOCP refuses an alternate address
/// that is another device's. A tape on a 2803 on two channels keeps its
/// primary address (FE0114W, D216 Q1); a disk on two control units answers
/// at the paths of both (D198). A device number on the second channel is
/// an alternate address (FE0115W).
#[test]
fn alternate_paths_at_power_on() {
    let d = Scratch::new("multipath");
    std::fs::create_dir_all(d.join("iocds")).unwrap();
    std::fs::create_dir_all(d.join("profiles/load")).unwrap();
    std::fs::write(
        d.join("profiles/load/default.toml"),
        "ldipl = \"prog.txt\"\n",
    )
    .unwrap();
    for name in [
        "v150.cckd",
        "v157.cckd",
        "v057.cckd",
        "v156.cckd",
        "v256.cckd",
    ] {
        let header = Header {
            heads: 30,
            track_size: 19456,
            device_type: 0x50,
            serial: *b"000000000150",
        };
        let file = std::fs::File::options()
            .read(true)
            .write(true)
            .create_new(true)
            .open(d.join(name))
            .unwrap();
        drop(
            CkdImage::create_compressed(file, header, 3, Format::Compressed, Compression::None)
                .unwrap(),
        );
    }
    std::fs::write(d.join("t170.aws"), b"").unwrap();
    std::fs::write(
        d.join("emio.toml"),
        "[device.\"150\"]\nbackend = \"ckd\"\npath = \"v150.cckd\"\n\n\
         [device.\"157\"]\nbackend = \"ckd\"\npath = \"v157.cckd\"\n\n\
         [device.\"257\"]\nbackend = \"ckd\"\npath = \"v157.cckd\"\n\n\
         [device.\"057\"]\nbackend = \"ckd\"\npath = \"v057.cckd\"\n\n\
         [device.\"156\"]\nbackend = \"ckd\"\npath = \"v156.cckd\"\n\n\
         [device.\"256\"]\nbackend = \"ckd\"\npath = \"v256.cckd\"\n\n\
         [device.\"170\"]\nbackend = \"tape\"\npath = \"t170.aws\"\n",
    )
    .unwrap();
    let card = |text: &str, more: bool| {
        if more {
            format!("         {text:<62}X\n")
        } else {
            format!("         {text}\n")
        }
    };
    // The power-on reset with the 3880 050 of `hardware` on the channel
    // paths `paths`, and `extra` cards.
    let with = |hardware: &str, paths: &str, extra: &str| {
        std::fs::write(
            d.join("cpc.toml"),
            format!(
                "name = \"TPATHS\"\nmodel = \"3033\"\nstorage = 1\n\n[tn3270]\nport = 0\n\n\
                 [control-unit.\"050\"]\n{hardware}"
            ),
        )
        .unwrap();
        let iocp = card("ID    MSG1='PATHS'", false)
            + &card("CHPID PATH=((00,0,0)),TYPE=BY", false)
            + &card("CHPID PATH=((01,1,0)),TYPE=BL", false)
            + &card("CHPID PATH=((05,2,0)),TYPE=BL", false)
            + &card("CHPID PATH=((06,3,0)),TYPE=BL", false)
            + &card("CNTLUNIT CUNUMBR=000,PATH=00,SHARED=N,UNIT=2821,", true)
            + "               UNITADD=((0C,1))\n"
            + &card("IODEVICE ADDRESS=00C,UNIT=2540R,CUNUMBR=000", false)
            + &card(
                &format!("CNTLUNIT CUNUMBR=050,PATH=({paths}),SHARED=N,UNIT=3880,"),
                true,
            )
            + "               UNITADD=((50,8))\n"
            + &card("IODEVICE ADDRESS=(150,1),UNIT=3350,CUNUMBR=050", false)
            + &card(
                "CNTLUNIT CUNUMBR=070,PATH=(01,05),SHARED=N,UNIT=2803,",
                true,
            )
            + "               UNITADD=((70,8))\n"
            + &card("IODEVICE ADDRESS=(170,1),UNIT=2401,CUNUMBR=070", false)
            + extra;
        std::fs::write(d.join("iocds/A0.iocp"), iocp).unwrap();
        let dir = CpcDirectory::open(&d).unwrap();
        power_on_reset(&dir, "default", std::sync::mpsc::channel().0)
    };
    let notes =
        |on: &PoweredOn| -> Vec<String> { on.notes.iter().map(ToString::to_string).collect() };
    let pair = "model = \"1\"\nfeatures = [\"two-channel-switch-pair\"]\n";
    // Without a feature: one channel.
    let e = with("", "01,05", "").err().unwrap();
    assert!(
        e.contains(
            "device 150 has paths on 2 channels (1, 2), and the storage control attaches \
             to 1 (no channel-switch feature)"
        ),
        "{e}"
    );
    // With the pair: 250 is the drive's, the tape keeps 170 alone.
    let on = with(pair, "01,05", "").unwrap();
    let said = notes(&on);
    assert!(
        said.iter().any(|n| n.starts_with("FE0113I")
            && n.contains("device 150: also at 250, further channel paths to the drive")),
        "{said:?}"
    );
    assert!(
        said.iter().any(|n| n.starts_with("FE0114W")
            && n.contains(
                "device 170: the 2803 has no two-channel switch, A22-6866-4: \
                 its alternate addresses 270"
            )),
        "{said:?}"
    );
    let sense_id = |address: u16| {
        on.machine.io().with_device(address, |device| {
            let mem = MainStorage::new(64 * 1024);
            mem.write(0x100, &[0xE4, 0, 0x20, 0, 0x20, 0, 0, 7])
                .unwrap();
            assert!(matches!(start(&mem, 0x100, device), Start::Completed(_)));
            let mut id = [0u8; 7];
            mem.read(0x2000, &mut id).unwrap();
            id
        })
    };
    assert_eq!(
        sense_id(0x250),
        Some([0xFF, 0x38, 0x80, 0x01, 0x33, 0x50, 0x00])
    );
    assert_eq!(sense_id(0x270), None);
    // `offload` by a path's address (D197 Q3): 250 names the further
    // path, whose set owes the offload, and FE0231W names it at 250; the
    // tape is no disk.
    let m = ferrite::offload(&on, 0x250);
    assert_eq!(m.number, 229);
    assert!(
        m.text
            .starts_with("device 150 owes an offload on its path at 250:"),
        "{m:?}"
    );
    let kept = |on: &PoweredOn| -> Vec<String> {
        ferrite::usage_standing(on)
            .into_iter()
            .map(|m| m.text)
            .collect()
    };
    assert_eq!(
        kept(&on),
        ["device 150: usage counts kept over the system reset: an offload owed at 250"]
    );
    assert_eq!(ferrite::offload(&on, 0x170).number, 230);
    // `fault` by a path's address names the device (D199 Q4); the tape is
    // no disk.
    let m = ferrite::fault(&on, 0x250, &["0", "0", "1", "data", "permanent"]);
    assert_eq!(
        (m.number, m.text.as_str()),
        (232, "device 150: fault 0 0 1 data permanent")
    );
    let m = ferrite::fault(&on, 0x150, &[]);
    assert_eq!(m.text, "device 150: faults: 0 0 1 data permanent");
    let m = ferrite::fault(&on, 0x170, &[]);
    assert_eq!(
        (m.number, m.text.as_str()),
        (235, "fault 170: no disk at 170")
    );
    drop(on);
    // A third channel: beyond the pair's two, within the additional
    // pair's four.
    let e = with(pair, "01,05,06", "").err().unwrap();
    assert!(
        e.contains(
            "on 3 channels (1, 2, 3), and the storage control attaches to 2 \
             (two-channel-switch-pair)"
        ),
        "{e}"
    );
    let on = with(
        "model = \"1\"\nfeatures = [\"two-channel-switch-pair-additional\"]\n",
        "01,05,06",
        "",
    )
    .unwrap();
    assert!(
        notes(&on)
            .iter()
            .any(|n| n.contains("device 150: also at 250, 350")),
        "{:?}",
        notes(&on)
    );
    drop(on);
    // 250 is another device's.
    let other = card("CNTLUNIT CUNUMBR=058,PATH=05,SHARED=N,UNIT=3880,", true)
        + "               UNITADD=((50,1))\n"
        + &card("IODEVICE ADDRESS=(250,1),UNIT=3350,CUNUMBR=058", false);
    let e = with(pair, "01,05", &other).err().unwrap();
    assert!(
        e.contains("ICP305I") && e.contains("devices 150 and 250 have unit address 50 on chpid 05"),
        "{e}"
    );
    // A disk on two control units: at the paths of both (D198), the
    // alternate address through the second named with it.
    let two = card("CNTLUNIT CUNUMBR=059,PATH=06,SHARED=N,UNIT=3880,", true)
        + "               UNITADD=((57,1))\n"
        + &card(
            "IODEVICE ADDRESS=(157,1),UNIT=3350,CUNUMBR=(050,059)",
            false,
        );
    let on = with(pair, "01,05", &two).unwrap();
    assert!(
        notes(&on).iter().any(|n| n.starts_with("FE0113I")
            && n.contains(
                "device 157: also at 257, 357 (control unit 059), further channel paths"
            )),
        "{:?}",
        notes(&on)
    );
    drop(on);
    // A device number on the second channel: an alternate address, the
    // primary on the first (ICP054I), and a load of 257 loads from 157.
    let second = card("IODEVICE ADDRESS=(257,1),UNIT=3350,CUNUMBR=050", false);
    let on = with(pair, "01,05", &second).unwrap();
    let said = notes(&on);
    assert!(
        said.iter()
            .any(|n| n.contains("ICP054I") && n.contains("S/370 address 157")),
        "{said:?}"
    );
    assert!(
        said.iter().any(|n| n.starts_with("FE0115W")
            && n.contains(
                "device 257: the device number is an alternate address, on channel 2; the \
                 primary address is 157, on the lowest channel, and a load of 257 loads from \
                 157"
            )),
        "{said:?}"
    );
    // `offload 257` names the path at 257, the primary is 157's (D197).
    ferrite::offload(&on, 0x257);
    assert_eq!(
        kept(&on),
        ["device 257: usage counts kept over the system reset: an offload owed at 257"]
    );
    ferrite::offload(&on, 0x157);
    assert_eq!(
        kept(&on),
        [
            "device 257: usage counts kept over the system reset: an offload owed at 157; an \
             offload owed at 257"
        ]
    );
    let device = on.iocds.devices.iter().find(|d| d.number == 0x257).unwrap();
    assert_eq!(
        (device.address, &device.alternates[..]),
        (Some(0x157), &[0x257][..])
    );
    assert!(
        !said
            .iter()
            .any(|n| n.starts_with("FE0115W") && n.contains("device 150")),
        "{said:?}"
    );
    drop(on);
    // A device number that is no address of its own (057 at 157), and a
    // drive whose number is that address (157 at 357): `offload` takes
    // an address before a device number, and FE0231W names the path by
    // its address (D197).
    let crossed = card("CNTLUNIT CUNUMBR=059,PATH=06,SHARED=N,UNIT=3880,", true)
        + "               UNITADD=((57,1))\n"
        + &card("IODEVICE ADDRESS=(157,1),UNIT=3350,CUNUMBR=059", false)
        + &card("IODEVICE ADDRESS=(057,1),UNIT=3350,CUNUMBR=050", false);
    let on = with(pair, "01,05", &crossed).unwrap();
    let address = |n: u16| {
        on.iocds
            .devices
            .iter()
            .find(|d| d.number == n)
            .unwrap()
            .address
    };
    assert_eq!((address(0x057), address(0x157)), (Some(0x157), Some(0x357)));
    let m = ferrite::offload(&on, 0x157);
    assert_eq!(
        (m.number, m.text.split(':').next().unwrap()),
        (229, "device 057 owes an offload on its path at 157")
    );
    assert_eq!(
        kept(&on),
        ["device 057: usage counts kept over the system reset: an offload owed at 157"]
    );
    ferrite::offload(&on, 0x357);
    assert_eq!(
        kept(&on)[1],
        "device 157: usage counts kept over the system reset: an offload owed at 357"
    );
    drop(on);
    // The same the other way round: the drive whose number is the other's
    // address (156) comes first, and the address (256 at 156) still wins.
    let crossed = card("CNTLUNIT CUNUMBR=059,PATH=06,SHARED=N,UNIT=3880,", true)
        + "               UNITADD=((56,1))\n"
        + &card("IODEVICE ADDRESS=(156,1),UNIT=3350,CUNUMBR=059", false)
        + &card("IODEVICE ADDRESS=(256,1),UNIT=3350,CUNUMBR=050", false);
    let on = with(pair, "01,05", &crossed).unwrap();
    let m = ferrite::offload(&on, 0x156);
    assert_eq!(
        (m.number, m.text.split(':').next().unwrap()),
        (229, "device 256 owes an offload on its path at 156")
    );
    assert_eq!(
        kept(&on),
        ["device 256: usage counts kept over the system reset: an offload owed at 156"]
    );
    drop(on);
    let _ = std::fs::remove_dir_all(&d);
}

/// Tapes on several channels at the power-on reset (D216 Q1, Q6): the
/// 3420 on a 3803 with `two-channel-switch` answers at 170 and at 270 and
/// is refused without the feature or on a third channel; the 3480 on its
/// control unit answers on up to four channels, each path's channel
/// adapter in sense byte 2 and those installed in byte 24; a feature the
/// tape control has not is refused; a tape on a 3411 or on another control
/// unit keeps its primary address (FE0114W). Through the drive's handle,
/// a unit check at one address makes the drive busy at the other, which
/// is owed device end, until the Sense or the reset of that path; the
/// 3480 assigned at one address is assigned elsewhere at the others.
#[test]
fn tape_paths_at_power_on() {
    let d = Scratch::new("tape-multipath");
    std::fs::create_dir_all(d.join("iocds")).unwrap();
    std::fs::create_dir_all(d.join("profiles/load")).unwrap();
    std::fs::write(
        d.join("profiles/load/default.toml"),
        "ldipl = \"prog.txt\"\n",
    )
    .unwrap();
    std::fs::write(d.join("t170.aws"), b"").unwrap();
    std::fs::write(d.join("t180.aws"), b"").unwrap();
    std::fs::write(
        d.join("emio.toml"),
        "[device.\"170\"]\nbackend = \"tape\"\npath = \"t170.aws\"\n\n\
         [device.\"180\"]\nbackend = \"tape\"\npath = \"t180.aws\"\n",
    )
    .unwrap();
    let card = |text: &str, more: bool| {
        if more {
            format!("         {text:<62}X\n")
        } else {
            format!("         {text}\n")
        }
    };
    // The power-on reset with the 3803 070 of `tapes` on the channel paths
    // `p70`, and the 3480 control unit 080 of `carts` on `p80`.
    let with = |tapes: &str, p70: &str, carts: &str, p80: &str| {
        std::fs::write(
            d.join("cpc.toml"),
            format!(
                "name = \"TTAPES\"\nmodel = \"3033\"\nstorage = 1\n\n[tn3270]\nport = 0\n\n\
                 [control-unit.\"070\"]\n{tapes}\n[control-unit.\"080\"]\n{carts}"
            ),
        )
        .unwrap();
        let iocp = card("ID    MSG1='TAPES'", false)
            + &card("CHPID PATH=((00,0,0)),TYPE=BY", false)
            + &card("CHPID PATH=((01,1,0)),TYPE=BL", false)
            + &card("CHPID PATH=((05,2,0)),TYPE=BL", false)
            + &card("CHPID PATH=((06,3,0)),TYPE=BL", false)
            + &card("CNTLUNIT CUNUMBR=000,PATH=00,SHARED=N,UNIT=2821,", true)
            + "               UNITADD=((0C,1))\n"
            + &card("IODEVICE ADDRESS=00C,UNIT=2540R,CUNUMBR=000", false)
            + &card(
                &format!("CNTLUNIT CUNUMBR=070,PATH=({p70}),SHARED=N,UNIT=3803,"),
                true,
            )
            + "               UNITADD=((70,8))\n"
            + &card("IODEVICE ADDRESS=(170,1),UNIT=3420,CUNUMBR=070", false)
            + &card(
                &format!("CNTLUNIT CUNUMBR=080,PATH=({p80}),SHARED=N,UNIT=3480,"),
                true,
            )
            + "               UNITADD=((80,8))\n"
            + &card("IODEVICE ADDRESS=(180,1),UNIT=3480,CUNUMBR=080", false)
            + &card(
                "CNTLUNIT CUNUMBR=060,PATH=(01,05),SHARED=N,UNIT=3411,",
                true,
            )
            + "               UNITADD=((60,8))\n"
            + &card("IODEVICE ADDRESS=(160,1),UNIT=3410,CUNUMBR=060", false)
            + &card(
                "CNTLUNIT CUNUMBR=090,PATH=(01,05),SHARED=N,UNIT=3480,",
                true,
            )
            + "               UNITADD=((90,8))\n"
            + &card("IODEVICE ADDRESS=(190,1),UNIT=3420,CUNUMBR=090", false);
        std::fs::write(d.join("iocds/A0.iocp"), iocp).unwrap();
        let dir = CpcDirectory::open(&d).unwrap();
        power_on_reset(&dir, "default", std::sync::mpsc::channel().0)
    };
    let switch = "features = [\"two-channel-switch\"]\n";
    // Without the feature: one channel; with it, two.
    let e = with("", "01,05", "", "01").err().unwrap();
    assert!(
        e.contains(
            "device 170 has paths on 2 channels (1, 2), and the tape control attaches to 1 \
             (no channel-switch feature)"
        ),
        "{e}"
    );
    let e = with(switch, "01,05,06", "", "01").err().unwrap();
    assert!(
        e.contains(
            "on 3 channels (1, 2, 3), and the tape control attaches to 2 (the 3803's \
             two-channel-switch, GA32-0021-1 pp. 15-16)"
        ),
        "{e}"
    );
    // Features the tape controls have not.
    let e = with("features = [\"eight-channel-switch\"]\n", "01", "", "01")
        .err()
        .unwrap();
    assert!(
        e.contains("control unit 070: eight-channel-switch is not a feature of the 3803"),
        "{e}"
    );
    let e = with("", "01", switch, "01").err().unwrap();
    assert!(
        e.contains("control unit 080: two-channel-switch is not a feature of the 3480"),
        "{e}"
    );
    // Both on several channels.
    let on = with(switch, "01,05", "", "01,05,06").unwrap();
    let said: Vec<String> = on.notes.iter().map(ToString::to_string).collect();
    for (device, why) in [
        ("160", "no source gives the 3411 a channel switch"),
        (
            "190",
            "a tape takes further paths on a 3803 or a 3480 control unit",
        ),
    ] {
        assert!(
            said.iter().any(|n| n.starts_with("FE0114W")
                && n.contains(&format!("device {device}: {why}"))),
            "{said:?}"
        );
    }
    for (device, also) in [("170", "270"), ("180", "280, 380")] {
        assert!(
            said.iter().any(|n| n.starts_with("FE0113I")
                && n.contains(&format!("device {device}: also at {also}, further channel"))),
            "{said:?}"
        );
    }
    let sense = |address: u16| {
        on.machine.io().with_device(address, |device| {
            let mem = MainStorage::new(64 * 1024);
            mem.write(0x100, &[0x04, 0, 0x20, 0, 0x20, 0, 0, 32])
                .unwrap();
            assert!(matches!(start(&mem, 0x100, device), Start::Completed(_)));
            let mut s = [0u8; 32];
            mem.read(0x2000, &mut s).unwrap();
            s
        })
    };
    assert_eq!(sense(0x270).unwrap()[17], 0x80);
    assert_eq!(sense(0x170).unwrap()[17], 0x80);
    let s = sense(0x380).unwrap();
    assert_eq!((s[2], s[24]), (0x60, 0xE6));
    assert_eq!(sense(0x280).unwrap()[2], 0x40);
    assert_eq!(sense(0x180).unwrap()[2], 0x20);
    // A command at `address`, alone in its program: its unit status.
    let unit = |address: u16, command: u8, count: u8| {
        let r = on.machine.io().with_device(address, |device| {
            let mem = MainStorage::new(64 * 1024);
            mem.write(0x100, &[command, 0, 0x20, 0, 0x20, 0, 0, count])
                .unwrap();
            start(&mem, 0x100, device)
        });
        match r.unwrap() {
            Start::Completed(c) => c.unit,
            Start::Rejected { unit, .. } | Start::Immediate { unit, .. } => unit,
            other => panic!("{other:?}"),
        }
    };
    // The 3420's paths through its handle: a unit check at 170 holds the
    // drive, 270 is busy and owed device end, which the Sense at 170
    // gives; a unit check at 270 makes 170 busy until the reset of 270's
    // channel path (D216 Q2, Q5).
    let (sense_reserve, no_op) = (0xF4, 0x03);
    assert_eq!(unit(0x170, sense_reserve, 32) & 0x02, 0x02);
    assert_eq!(unit(0x270, no_op, 1), 0x10);
    assert_eq!(sense(0x170).unwrap()[0], 0x80);
    let status = |address: u16| on.machine.io().with_device(address, |d| d.status());
    assert_eq!(status(0x270), Some(Some(0x04)));
    assert_eq!(unit(0x270, sense_reserve, 32) & 0x02, 0x02);
    let elsewhere = |address: u16| on.machine.io().with_device(address, |d| d.busy_elsewhere());
    assert_eq!(elsewhere(0x170), Some(0x10));
    on.machine.io().with_device(0x270, |d| d.reset());
    assert_eq!(elsewhere(0x170), Some(0));
    assert_eq!(sense(0x270).unwrap()[0], 0x00);
    // Assigned at 280, the drive is assigned elsewhere at 180 (D216 Q4):
    // the two addresses are two paths to one drive.
    let (assign, unassign, read_block_id) = (0xB7, 0xC7, 0x22);
    assert_eq!(unit(0x280, assign, 11), 0x0C);
    assert_eq!(unit(0x180, read_block_id, 8), 0x02);
    assert_eq!(sense(0x180).unwrap()[0], 0x01);
    assert_eq!(unit(0x380, read_block_id, 8), 0x02);
    assert_eq!(sense(0x380).unwrap()[0], 0x01);
    assert_eq!(unit(0x280, read_block_id, 8), 0x0C);
    assert_eq!(unit(0x280, unassign, 11), 0x0C);
    assert_eq!(unit(0x180, read_block_id, 8), 0x0C);
}

/// IOCP statements, each split into cards at its commas, continued in
/// column 16 (GC28-1027-7 p. 2-2).
fn deck(statements: &[&str]) -> String {
    let mut out = String::new();
    for statement in statements {
        let mut rest = *statement;
        let mut width = 71;
        loop {
            if rest.len() <= width {
                out.push_str(&format!("{rest}\n"));
                break;
            }
            let cut = rest[..width].rfind(',').unwrap() + 1;
            out.push_str(&format!("{:<w$}X\n{:15}", &rest[..cut], "", w = width));
            rest = &rest[cut..];
            width = 71 - 15;
        }
    }
    out
}

/// A disk on more than one control unit at the power-on reset (D198):
/// GC28-1027-7 B-4's 3350s at 740 on the 3830s 070 and 090 answer at 940
/// too, named with its control unit (FE0113I); a 3380 on two 3880s is
/// lettered by director (Q7); a 3380 on a 3990's two storage directors
/// gives one subsystem identifier, of its logical control unit (Q6). Refused:
/// three control units for a 3380 (Q1), the speed matching buffer or
/// feature 3005 on one 3880 alone (Q6), more channels on one control unit
/// than its feature attaches to (Q3). FE0114W for a 2314, a 3330 on a
/// 3830 and a 3880, and a tape on two 3803s.
#[test]
fn a_disk_on_more_than_one_control_unit() {
    let d = Scratch::new("multicu");
    std::fs::create_dir_all(d.join("iocds")).unwrap();
    std::fs::create_dir_all(d.join("profiles/load")).unwrap();
    std::fs::write(
        d.join("profiles/load/default.toml"),
        "ldipl = \"prog.txt\"\n",
    )
    .unwrap();
    let mut emio = String::new();
    for (n, device_type, heads, track_size) in [
        ("740", 0x50, 30, 19_456),
        ("741", 0x50, 30, 19_456),
        ("580", 0x80, 15, 47_616),
        ("581", 0x80, 15, 47_616),
        ("A9F", 0x80, 15, 47_616),
        ("AA0", 0x80, 15, 47_616),
        ("AB0", 0x80, 15, 47_616),
        ("BA1", 0x80, 15, 47_616),
        ("1D0", 0x14, 20, 7_680),
        ("130", 0x30, 19, 13_312),
    ] {
        let header = Header {
            heads,
            track_size,
            device_type,
            serial: *b"000000000740",
        };
        let file = std::fs::File::options()
            .read(true)
            .write(true)
            .create_new(true)
            .open(d.join(format!("v{n}.cckd")))
            .unwrap();
        drop(
            CkdImage::create_compressed(file, header, 3, Format::Compressed, Compression::None)
                .unwrap(),
        );
        emio += &format!("[device.\"{n}\"]\nbackend = \"ckd\"\npath = \"v{n}.cckd\"\n\n");
    }
    std::fs::write(d.join("f5C0.fba"), vec![0u8; 1000 * 512]).unwrap();
    emio += "[device.\"5C0\"]\nbackend = \"fba\"\npath = \"f5C0.fba\"\n\n";
    std::fs::write(d.join("t170.aws"), b"").unwrap();
    emio += "[device.\"170\"]\nbackend = \"tape\"\npath = \"t170.aws\"\n";
    std::fs::write(d.join("emio.toml"), emio).unwrap();
    // The power-on reset with `hardware` in cpc.toml and the statements
    // `more`, on channels 0 to B, reporting to `reports`.
    let power = |hardware: &str, more: &[&str], reports: std::sync::mpsc::Sender<Input>| {
        std::fs::write(
            d.join("cpc.toml"),
            format!(
                "name = \"TMULTICU\"\nmodel = \"3033\"\nstorage = 1\n\n[tn3270]\nport = 0\n\n\
                 {hardware}"
            ),
        )
        .unwrap();
        let mut statements = vec![
            "         ID    MSG1='MULTICU'",
            "         CHPID PATH=((00,0,0)),TYPE=BY",
            "         CHPID PATH=((01,1,0),(02,2,0),(03,3,0),(04,4,0)),TYPE=BL",
            "         CHPID PATH=((05,5,0),(06,6,0),(07,7,0),(10,8,0)),TYPE=BL",
            "         CHPID PATH=((12,9,0),(14,A,0),(21,B,0)),TYPE=BL",
            "         CNTLUNIT CUNUMBR=000,PATH=00,SHARED=N,UNIT=2821,UNITADD=((0C,1))",
            "         IODEVICE ADDRESS=00C,UNIT=2540R,CUNUMBR=000",
        ];
        statements.extend_from_slice(more);
        std::fs::write(d.join("iocds/A0.iocp"), deck(&statements)).unwrap();
        let dir = CpcDirectory::open(&d).unwrap();
        power_on_reset(&dir, "default", reports)
    };
    let with = |hardware: &str, more: &[&str]| power(hardware, more, std::sync::mpsc::channel().0);
    // The channel program `ccws` at `address`, `data` stored first:
    // whether it ran to its end.
    let program = |on: &PoweredOn, address: u16, ccws: &[[u8; 8]], data: &[(u64, &[u8])]| {
        on.machine.io().with_device(address, |device| {
            let mem = MainStorage::new(64 * 1024);
            for (at, c) in (0x100..).step_by(8).zip(ccws) {
                mem.write(at, c).unwrap();
            }
            for (at, b) in data {
                mem.write(*at, b).unwrap();
            }
            let s = start(&mem, 0x100, device);
            let ended = matches!(s, Start::Completed(_));
            if ended {
                device.chain_end();
            }
            ended
        })
    };
    let notes =
        |on: &PoweredOn| -> Vec<String> { on.notes.iter().map(ToString::to_string).collect() };
    // A command alone at `address`, its `count` bytes at X'2000' (SLI).
    let one = |on: &PoweredOn, address: u16, command: u8, count: u8| {
        on.machine.io().with_device(address, |device| {
            let mem = MainStorage::new(64 * 1024);
            mem.write(0x100, &[command, 0, 0x20, 0, 0x20, 0, 0, count])
                .unwrap();
            let s = start(&mem, 0x100, device);
            assert!(matches!(s, Start::Completed(_)), "{s:?}");
            device.chain_end();
            let mut b = vec![0u8; usize::from(count)];
            mem.read(0x2000, &mut b).unwrap();
            b
        })
    };

    // B-4: 740 and 741 through 070 on channel 7 and 090 on channel 9.
    let b4 = [
        "DA3830#7 CNTLUNIT CUNUMBR=070,PATH=(07),PROTOCL=D,SHARED=N,UNIT=3830,UNITADD=((40,16))",
        "DA3830#8 CNTLUNIT CUNUMBR=090,PATH=(12),PROTOCL=D,SHARED=N,UNIT=3830,UNITADD=((40,16))",
        "STRINGSW IODEVICE ADDRESS=(740,2),CUNUMBR=(070,090),UNIT=3350,OPTCHAN=9,FEATURE=(ALTCTRL)",
    ];
    let on = with("", &b4).unwrap();
    let said = notes(&on);
    for n in [0x740, 0x741] {
        let text = format!(
            "device {n:03X}: also at {:03X} (control unit 090), further channel paths to the drive",
            n + 0x200
        );
        assert!(
            said.iter()
                .any(|s| s.starts_with("FE0113I") && s.contains(&text)),
            "{said:?}"
        );
    }
    assert_eq!(one(&on, 0x941, 0x04, 24).map(|s| s[0]), Some(0));
    // Device Reserve without a channel-switch feature (D198 Q4): busy at
    // 940 until Device Release.
    assert!(one(&on, 0x740, 0xB4, 24).is_some());
    let at_940 = || {
        on.machine.io().with_device(0x940, |device| {
            let mem = MainStorage::new(64 * 1024);
            mem.write(0x100, &[0x04, 0, 0x20, 0, 0x20, 0, 0, 24])
                .unwrap();
            let s = start(&mem, 0x100, device);
            if matches!(s, Start::Completed(_)) {
                device.chain_end();
            }
            s
        })
    };
    assert!(
        matches!(at_940(), Some(Start::Rejected { unit: 0x10, .. })),
        "{:?}",
        at_940()
    );
    assert!(one(&on, 0x740, 0x94, 24).is_some());
    drop(on);

    // A 3380 on two 3880s, 0A0 on channels 5 and 6 with the pair, 0B0 on
    // channel 8: its letters A and B through 0A0, A through 0B0; and in
    // bytes 6 and 21 the ID of the storage director it came through,
    // X'02' for 0A0 and X'04' for 0B0, the CPC's 3880s in ascending
    // number (D221 Q1, Q2).
    let director = |cu: &str, features: &str| {
        format!("[control-unit.\"{cu}\"]\nmodel = \"3\"\nfeatures = [{features}]\n\n")
    };
    let pair = "\"two-channel-switch-pair\"";
    let units = |a: &str, b: &str| {
        [
            format!("         CNTLUNIT CUNUMBR=0A0,PATH=({a}),SHARED=N,UNIT=3880,UNITADD=((80,1))"),
            format!("         CNTLUNIT CUNUMBR=0B0,PATH=({b}),SHARED=N,UNIT=3880,UNITADD=((80,1))"),
            "         IODEVICE ADDRESS=580,UNIT=3380,CUNUMBR=(0A0,0B0)".to_string(),
        ]
    };
    let both = units("05,06", "10");
    let both: Vec<&str> = both.iter().map(String::as_str).collect();
    let on = with(&(director("0A0", pair) + &director("0B0", "")), &both).unwrap();
    for (address, letter, id) in [
        (0x580, 0x68, 0x02),
        (0x680, 0x69, 0x02),
        (0x880, 0x68, 0x04),
    ] {
        let log = one(&on, address, 0xA4, 24).unwrap();
        assert_eq!(log[7], letter, "{address:03X}");
        assert_eq!((log[6], log[21]), (id, id), "{address:03X}");
    }
    drop(on);
    // Refused: more channels on 0A0 than it attaches to; the speed
    // matching buffer or feature 3005 on one 3880 alone.
    let e = with(&(director("0A0", "") + &director("0B0", "")), &both)
        .err()
        .unwrap();
    assert!(
        e.contains(
            "control unit 0A0: device 580 has paths on 2 channels (5, 6), and the storage \
             control attaches to 1 (no channel-switch feature)"
        ),
        "{e}"
    );
    for (feature, text) in [
        (
            "\"speed-matching-buffer\"",
            "device 580: control units 0A0 and 0B0 differ in speed-matching-buffer: both \
             storage directors must have the speed matching buffer feature or neither \
             (GA26-1661-9 p. 5-17)",
        ),
        (
            "\"3380-aj4-ak4-attachment\"",
            "device 580: control units 0A0 and 0B0 differ in 3380-aj4-ak4-attachment",
        ),
    ] {
        let e = with(
            &(director("0A0", &format!("{pair}, {feature}")) + &director("0B0", "")),
            &both,
        )
        .err()
        .unwrap();
        assert!(e.contains(text), "{e}");
    }
    // Three control units for a 3380.
    let three = [
        "         CNTLUNIT CUNUMBR=0A0,PATH=(05),SHARED=N,UNIT=3880,UNITADD=((80,1))",
        "         CNTLUNIT CUNUMBR=0B0,PATH=(06),SHARED=N,UNIT=3880,UNITADD=((80,1))",
        "         CNTLUNIT CUNUMBR=0C0,PATH=(10),SHARED=N,UNIT=3880,UNITADD=((80,1))",
        "         IODEVICE ADDRESS=580,UNIT=3380,CUNUMBR=(0A0,0B0,0C0)",
    ];
    let e = with("", &three).err().unwrap();
    assert!(
        e.contains(
            "device 580: on 3 control units (0A0, 0B0, 0C0); a 3380 is on at most 2 (the \
             3380's two controllers, GA26-1664-3 pp. 1, 3)"
        ),
        "{e}"
    );

    // On channel 5, 0A0 and 0A1 are two storage directors, each with the
    // path state of its own channels (D198 Q5): Inhibit Write X'80'
    // through 580 on 0A0 leaves 581 on 0A1 to inhibit its own. A 3370 at
    // 5C0 on 0C2 and 0C3, the channel-switch feature on 0C3 alone: Device
    // Reserve at 5C0 (Q4); the device server serves it and 580, as one of
    // their control units has a switch, and not 581 (Q6).
    let fba_switch = "[control-unit.\"0C3\"]\nfeatures = [\"two-channel-switch-pair\"]\n\n";
    let (tx, rx) = std::sync::mpsc::channel();
    let on = power(
        &format!(
            "[device-server]\nport = 0\n\n{}{}{}{fba_switch}",
            director("0A0", ""),
            director("0A1", ""),
            director("0B0", pair)
        ),
        &[
            "         CNTLUNIT CUNUMBR=0A0,PATH=(05),SHARED=N,UNIT=3880,UNITADD=((80,1))",
            "         CNTLUNIT CUNUMBR=0A1,PATH=(05),SHARED=N,UNIT=3880,UNITADD=((81,1))",
            "         CNTLUNIT CUNUMBR=0B0,PATH=(10),SHARED=N,UNIT=3880,UNITADD=((80,1))",
            "         IODEVICE ADDRESS=580,UNIT=3380,CUNUMBR=(0A0,0B0)",
            "         IODEVICE ADDRESS=581,UNIT=3380,CUNUMBR=0A1",
            "         CNTLUNIT CUNUMBR=0C2,PATH=(05),SHARED=N,UNIT=3880,UNITADD=((C0,1))",
            "         CNTLUNIT CUNUMBR=0C3,PATH=(10),SHARED=N,UNIT=3880,UNITADD=((C0,1))",
            "         IODEVICE ADDRESS=5C0,UNIT=3370,CUNUMBR=(0C2,0C3)",
        ],
        tx,
    )
    .unwrap();
    let said = notes(&on);
    assert!(
        said.iter()
            .any(|s| s.starts_with("FE0111I") && s.ends_with(": drives 580, 5C0")),
        "{said:?}"
    );
    // Device Reserve and Device Release at 5C0 end without unit check.
    for command in [0xB4, 0x94] {
        let unit = on.machine.io().with_device(0x5C0, |device| {
            let mem = MainStorage::new(64 * 1024);
            mem.write(0x100, &[command, 0, 0x20, 0, 0x20, 0, 0, 24])
                .unwrap();
            match start(&mem, 0x100, device) {
                Start::Completed(c) => {
                    device.chain_end();
                    c.unit
                }
                Start::Rejected { unit, .. } => unit,
                other => panic!("{other:?}"),
            }
        });
        assert_eq!(unit.map(|u| u & 0x02), Some(0), "{command:02X}");
    }
    // Set File Mask X'04' (the diagnostic permission), Diagnostic Control
    // X'02' X'80'.
    let inhibit = [
        [0x1F, 0, 0x10, 0x10, 0x40, 0, 0, 1],
        [0xF3, 0, 0x20, 0x00, 0x20, 0, 0, 4],
    ];
    let inhibited = |address: u16| {
        let ran = program(
            &on,
            address,
            &inhibit,
            &[(0x1010, &[0x04]), (0x2000, &[2, 0x80, 0, 0])],
        );
        assert_eq!(ran, Some(true), "{address:03X}");
        rx.try_iter()
            .filter_map(|i| match i {
                Input::Writes {
                    device, inhibited, ..
                } => Some((device, inhibited)),
                _ => None,
            })
            .collect::<Vec<_>>()
    };
    assert_eq!(inhibited(0x580), [(0x580, true)]);
    assert_eq!(inhibited(0x581), [(0x581, true)]);
    drop(on);

    // A 3990's two storage directors, 0E0 on channel A and 0F0 on channel
    // B: A9F on 0E0 alone, AA0 on both (named in the other order: its
    // primary address is still on channel A, through 0E0), BA1 on 0F0
    // alone; one subsystem identifier, A9F, the lowest device number of
    // the logical control unit.
    let on = with(
        "",
        &[
            "         CNTLUNIT CUNUMBR=0E0,PATH=(14),SHARED=N,UNIT=3990,UNITADD=((9F,3))",
            "         CNTLUNIT CUNUMBR=0F0,PATH=(21),SHARED=N,UNIT=3990,UNITADD=((9F,3))",
            "         IODEVICE ADDRESS=A9F,UNIT=3380,CUNUMBR=0E0",
            "         IODEVICE ADDRESS=AA0,UNIT=3380,CUNUMBR=(0F0,0E0)",
            "         IODEVICE ADDRESS=BA1,UNIT=3380,CUNUMBR=0F0",
            "         CNTLUNIT CUNUMBR=0C0,PATH=(14),SHARED=N,UNIT=3990,UNITADD=((B0,1))",
            "         IODEVICE ADDRESS=AB0,UNIT=3380,CUNUMBR=0C0",
        ],
    )
    .unwrap();
    // Set Path Group ID at AA0, through 0E0 on channel A; AB0, through
    // the other 3990 0C0 on channel A, has no ID there (D198 Q5).
    let id = b"CPC-1-00AA0";
    let mut set = vec![0x80];
    set.extend(id);
    let ran = program(
        &on,
        0xAA0,
        &[[0xAF, 0, 0x20, 0, 0x20, 0, 0, 12]],
        &[(0x2000, &set)],
    );
    assert_eq!(ran, Some(true));
    assert_eq!(one(&on, 0xAA0, 0x34, 12).unwrap()[1..], id[..]);
    assert_eq!(one(&on, 0xAB0, 0x34, 12), Some(vec![0; 12]));
    let said = notes(&on);
    assert!(
        said.iter().any(|s| s.starts_with("FE0113I")
            && s.contains("device AA0: also at BA0 (control unit 0F0), further channel paths")),
        "{said:?}"
    );
    for address in [0xA9F, 0xAA0, 0xBA0, 0xBA1] {
        let status = one(&on, address, 0x54, 40).unwrap();
        assert_eq!(status[38..40], [0x0A, 0x9F], "{address:03X}");
    }
    drop(on);

    // FE0114W: a 2314, a 3330 on a 3830 and a 3880, a tape on two 3803s.
    let on = with(
        "",
        &[
            "         CNTLUNIT CUNUMBR=0D0,PATH=(01),SHARED=N,UNIT=2314,UNITADD=((D0,1))",
            "         CNTLUNIT CUNUMBR=0D1,PATH=(02),SHARED=N,UNIT=2314,UNITADD=((D0,1))",
            "         IODEVICE ADDRESS=1D0,UNIT=2314,CUNUMBR=(0D0,0D1)",
            "         CNTLUNIT CUNUMBR=030,PATH=(01),SHARED=N,UNIT=3830,UNITADD=((30,1))",
            "         CNTLUNIT CUNUMBR=031,PATH=(03),SHARED=N,UNIT=3880,UNITADD=((30,1))",
            "         IODEVICE ADDRESS=130,UNIT=3330,CUNUMBR=(030,031)",
            "         CNTLUNIT CUNUMBR=170,PATH=(01),SHARED=N,UNIT=3803,UNITADD=((70,1))",
            "         CNTLUNIT CUNUMBR=171,PATH=(04),SHARED=N,UNIT=3803,UNITADD=((70,1))",
            "         IODEVICE ADDRESS=170,UNIT=3420,CUNUMBR=(170,171)",
        ],
    )
    .unwrap();
    let said = notes(&on);
    for text in [
        "device 1D0: on more than one control unit, no manual at hand describes the 2314's \
         second control unit: its alternate addresses 2D0 are not attached",
        "device 130: on more than one control unit, of two kinds of storage control (3830 and \
         3880), and one drive answering as two is not modelled (GC28-1027-7 D-3 note 6): its alternate addresses 330 are not attached",
        "device 170: on more than one control unit, a tape takes further paths on one control \
         unit alone: its alternate addresses 470 are not attached",
    ] {
        assert!(
            said.iter()
                .any(|s| s.starts_with("FE0114W") && s.contains(text)),
            "{text} {said:?}"
        );
    }
}

/// Further channel paths to a 3370 at the power-on reset (D213 Q5): with
/// its 3880's two-channel switch pair it answers at 150 and at 250, its
/// usage counts naming the path (`offload` at 250, FE0229I); without a
/// feature its second channel is refused, as is a third beyond the pair.
/// The FBA drives of one path keep their primary address, each with its
/// reason (FE0114W).
#[test]
fn fba_alternate_paths_at_power_on() {
    let d = Scratch::new("fba-multipath");
    std::fs::create_dir_all(d.join("iocds")).unwrap();
    std::fs::create_dir_all(d.join("profiles/load")).unwrap();
    std::fs::write(
        d.join("profiles/load/default.toml"),
        "ldipl = \"prog.txt\"\n",
    )
    .unwrap();
    let mut emio = String::new();
    for n in ["150", "160", "168", "178"] {
        std::fs::write(d.join(format!("f{n}.fba")), vec![0u8; 1000 * 512]).unwrap();
        emio += &format!("[device.\"{n}\"]\nbackend = \"fba\"\npath = \"f{n}.fba\"\n\n");
    }
    std::fs::write(d.join("emio.toml"), emio).unwrap();
    let card = |text: &str, more: bool| {
        if more {
            format!("         {text:<62}X\n")
        } else {
            format!("         {text}\n")
        }
    };
    // The power-on reset with the 3880 050 of `hardware` on the channel
    // paths `paths`, and the single-path FBA drives on 01 and 05.
    let with = |hardware: &str, paths: &str| {
        std::fs::write(
            d.join("cpc.toml"),
            format!(
                "name = \"TPATHS\"\nmodel = \"4381\"\nstorage = 1\n\n[tn3270]\nport = 0\n\n\
                 [control-unit.\"050\"]\n{hardware}"
            ),
        )
        .unwrap();
        let mut iocp = card("ID    MSG1='PATHS'", false)
            + &card("CHPID PATH=((00,0,0)),TYPE=BY", false)
            + &card("CHPID PATH=((01,1,0)),TYPE=BL", false)
            + &card("CHPID PATH=((05,2,0)),TYPE=BL", false)
            + &card("CHPID PATH=((06,3,0)),TYPE=BL", false)
            + &card("CNTLUNIT CUNUMBR=000,PATH=00,SHARED=N,UNIT=2821,", true)
            + "               UNITADD=((0C,1))\n"
            + &card("IODEVICE ADDRESS=00C,UNIT=2540R,CUNUMBR=000", false)
            + &card(
                &format!("CNTLUNIT CUNUMBR=050,PATH=({paths}),SHARED=N,UNIT=3880,"),
                true,
            )
            + "               UNITADD=((50,8))\n"
            + &card("IODEVICE ADDRESS=(150,1),UNIT=3370,CUNUMBR=050", false);
        for (cu, unit, control) in [
            ("060", "0671", "3880"),
            ("068", "3310", "3880"),
            ("078", "9332", "6310"),
        ] {
            let a = &cu[1..];
            iocp += &card(
                &format!("CNTLUNIT CUNUMBR={cu},PATH=(01,05),SHARED=N,UNIT={control},"),
                true,
            );
            iocp += &format!("               UNITADD=(({a},1))\n");
            iocp += &card(
                &format!("IODEVICE ADDRESS=(1{a},1),UNIT={unit},CUNUMBR={cu}"),
                false,
            );
        }
        std::fs::write(d.join("iocds/A0.iocp"), iocp).unwrap();
        let dir = CpcDirectory::open(&d).unwrap();
        power_on_reset(&dir, "default", std::sync::mpsc::channel().0)
    };
    let notes =
        |on: &PoweredOn| -> Vec<String> { on.notes.iter().map(ToString::to_string).collect() };
    let pair = "model = \"1\"\nfeatures = [\"two-channel-switch-pair\"]\n";
    // Without a feature: one channel.
    let e = with("", "01,05").err().unwrap();
    assert!(
        e.contains(
            "device 150 has paths on 2 channels (1, 2), and the storage control attaches \
             to 1 (no channel-switch feature)"
        ),
        "{e}"
    );
    // A third channel: beyond the pair's two.
    let e = with(pair, "01,05,06").err().unwrap();
    assert!(
        e.contains(
            "on 3 channels (1, 2, 3), and the storage control attaches to 2 \
             (two-channel-switch-pair)"
        ),
        "{e}"
    );
    // With the pair: 250 is the 3370's; the others keep their primary
    // address, each with its reason.
    let on = with(pair, "01,05").unwrap();
    let said = notes(&on);
    assert!(
        said.iter().any(|n| n.starts_with("FE0113I")
            && n.contains("device 150: also at 250, further channel paths to the drive")),
        "{said:?}"
    );
    for (n, why) in [
        (160, "the 0671 has one path"),
        (168, "the 3310 has one path, on the 4331's DASD adapter"),
        (
            178,
            "the 9332, 9335 and 9336 have no channel-switch feature",
        ),
    ] {
        let text = format!(
            "device {n}: {why}: its alternate addresses 2{} are not",
            n % 100
        );
        assert!(
            said.iter()
                .any(|s| s.starts_with("FE0114W") && s.contains(&text)),
            "{text} {said:?}"
        );
    }
    // Sense ID at the alternate address: the 3370's.
    let id = on.machine.io().with_device(0x250, |device| {
        let mem = MainStorage::new(64 * 1024);
        mem.write(0x100, &[0xE4, 0, 0x20, 0, 0x20, 0, 0, 7])
            .unwrap();
        assert!(matches!(start(&mem, 0x100, device), Start::Completed(_)));
        device.chain_end();
        let mut id = [0u8; 7];
        mem.read(0x2000, &mut id).unwrap();
        id
    });
    assert_eq!(id, Some([0xFF, 0x38, 0x80, 0x01, 0x33, 0x70, 0x00]));
    assert_eq!(on.machine.io().with_device(0x260, |_| ()), None);
    // Read and Reset Buffered Log on each path: its own set, byte 7 X'68'
    // plus the path's channel letter, A at 150 and B at 250 (D213 Q3,
    // N113).
    for (address, byte7) in [(0x150, 0x68), (0x250, 0x69)] {
        let log = on.machine.io().with_device(address, |device| {
            let mem = MainStorage::new(64 * 1024);
            mem.write(0x100, &[0xA4, 0, 0x20, 0, 0x20, 0, 0, 24])
                .unwrap();
            assert!(matches!(start(&mem, 0x100, device), Start::Completed(_)));
            device.chain_end();
            let mut log = [0u8; 24];
            mem.read(0x2000, &mut log).unwrap();
            log
        });
        assert_eq!(log.map(|l| l[7]), Some(byte7), "{address:03X}");
    }
    // `offload` by the path's address (D197 Q3, D213 Q3): the further
    // path's set owes it.
    let m = ferrite::offload(&on, 0x250);
    assert_eq!(m.number, 229);
    assert!(
        m.text
            .starts_with("device 150 owes an offload on its path at 250:"),
        "{m:?}"
    );
    let kept: Vec<String> = ferrite::usage_standing(&on)
        .into_iter()
        .map(|m| m.text)
        .collect();
    assert_eq!(
        kept,
        ["device 150: usage counts kept over the system reset: an offload owed at 250"]
    );
}

/// The contingent connection as the power-on reset wires it (D217 Q1):
/// two 3330s on the 3830 030 and two 3370s on the 3880 040 share their
/// control unit's storage director, which a unit check holds. The other
/// drive's START I/O and TEST I/O get busy and status modifier, and its
/// control unit is shared so that the I/O system's TEST I/O asks it; the
/// holder's Sense ends the connection, the I/O system is signalled for
/// the control-unit end due, which the other drive then has.
#[test]
fn control_unit_busy_at_power_on() {
    let d = Scratch::new("cubusy");
    std::fs::create_dir_all(d.join("iocds")).unwrap();
    std::fs::create_dir_all(d.join("profiles/load")).unwrap();
    std::fs::write(
        d.join("profiles/load/default.toml"),
        "ldipl = \"prog.txt\"\n",
    )
    .unwrap();
    let mut emio = String::new();
    for n in ["130", "131"] {
        let header = Header {
            heads: 19,
            track_size: 13_312,
            device_type: 0x30,
            serial: *b"000000000130",
        };
        let file = std::fs::File::options()
            .read(true)
            .write(true)
            .create_new(true)
            .open(d.join(format!("v{n}.cckd")))
            .unwrap();
        drop(
            CkdImage::create_compressed(file, header, 3, Format::Compressed, Compression::None)
                .unwrap(),
        );
        emio += &format!("[device.\"{n}\"]\nbackend = \"ckd\"\npath = \"v{n}.cckd\"\n\n");
    }
    for n in ["240", "241"] {
        std::fs::write(d.join(format!("f{n}.fba")), vec![0u8; 1000 * 512]).unwrap();
        emio += &format!("[device.\"{n}\"]\nbackend = \"fba\"\npath = \"f{n}.fba\"\n\n");
    }
    std::fs::write(d.join("emio.toml"), emio).unwrap();
    std::fs::write(
        d.join("cpc.toml"),
        "name = \"TCUBUSY\"\nmodel = \"3033\"\nstorage = 1\n\n[tn3270]\nport = 0\n\n\
         [control-unit.\"040\"]\nmodel = \"4\"\n",
    )
    .unwrap();
    let statements = [
        "         ID    MSG1='CUBUSY'",
        "         CHPID PATH=((00,0,0)),TYPE=BY",
        "         CHPID PATH=((01,1,0),(02,2,0)),TYPE=BL",
        "         CNTLUNIT CUNUMBR=000,PATH=00,SHARED=N,UNIT=2821,UNITADD=((0C,1))",
        "         IODEVICE ADDRESS=00C,UNIT=2540R,CUNUMBR=000",
        "         CNTLUNIT CUNUMBR=030,PATH=01,SHARED=N,UNIT=3830,UNITADD=((30,8))",
        "         IODEVICE ADDRESS=(130,2),UNIT=3330,CUNUMBR=030",
        "         CNTLUNIT CUNUMBR=040,PATH=02,SHARED=N,UNIT=3880,UNITADD=((40,8))",
        "         IODEVICE ADDRESS=(240,2),UNIT=3370,CUNUMBR=040",
    ];
    std::fs::write(d.join("iocds/A0.iocp"), deck(&statements)).unwrap();
    let dir = CpcDirectory::open(&d).unwrap();
    let on = power_on_reset(&dir, "default", std::sync::mpsc::channel().0).unwrap();
    let io = on.machine.io();
    // The command `command` alone at `address`, its count of 24 bytes at
    // X'2000' (SLI): how START I/O ends.
    let one = |address: u16, command: u8| {
        io.with_device(address, |device| {
            let mem = MainStorage::new(64 * 1024);
            mem.write(0x100, &[command, 0, 0x20, 0, 0x20, 0, 0, 24])
                .unwrap();
            let s = start(&mem, 0x100, device);
            if matches!(s, Start::Completed(_)) {
                device.chain_end();
            }
            s
        })
        .unwrap()
    };
    const CU_BUSY: u8 = 0x50;
    for (number, holder, other, reject) in
        [(0x030, 0x130, 0x131, 0xFF), (0x040, 0x240, 0x241, 0x5A)]
    {
        let unit = io
            .control_units()
            .into_iter()
            .find(|cu| cu.number() == Some(number))
            .unwrap();
        assert!(unit.shared(), "{number:03X}");
        // The 3330 rejects in the initial status, the 3370 in the ending.
        let s = one(holder, reject);
        let unit = match &s {
            Start::Rejected { unit, .. } | Start::Immediate { unit, .. } => *unit,
            Start::Completed(c) => c.unit,
            _ => 0,
        };
        assert_eq!(unit & 0x02, 0x02, "{holder:03X}: {s:?}");
        let s = one(other, 0x03);
        assert!(
            matches!(
                s,
                Start::Rejected {
                    unit: CU_BUSY,
                    channel: 0
                }
            ),
            "{other:03X}: {s:?}"
        );
        assert_eq!(io.with_device(other, |d| d.busy_elsewhere()), Some(CU_BUSY));
        assert_eq!(io.with_device(other, |d| d.status()), Some(None));
        // The CPU's thread learns of the signal.
        let (tx, rx) = std::sync::mpsc::channel();
        let waiter = std::thread::spawn(move || {
            std::thread::park();
            let _ = tx.send(());
        });
        io.set_thread(0, waiter.thread().clone());
        assert!(
            matches!(one(holder, 0x04), Start::Completed(_)),
            "{holder:03X}"
        );
        rx.recv_timeout(std::time::Duration::from_secs(10))
            .unwrap_or_else(|_| panic!("{holder:03X}: no signal"));
        waiter.join().unwrap();
        assert_eq!(io.with_device(other, |d| d.status()), Some(Some(0x20)));
        let s = one(other, 0x03);
        assert!(
            matches!(s, Start::Immediate { unit: 0x0C, .. }),
            "{other:03X}: {s:?}"
        );
    }
}
