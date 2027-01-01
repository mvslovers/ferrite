use super::*;
use ferrite_control::MediumState;
use ferrite_se_api::MediaLibrary;

/// A new CPC directory for one test, with its `emio.toml`.
fn cpc(name: &str, emio: &str) -> CpcDirectory {
    let dir = std::env::temp_dir()
        .join(format!("ferrite-list-{}-{name}", std::process::id()))
        .join("cpcs/TEST");
    let _ = std::fs::remove_dir_all(dir.parent().unwrap().parent().unwrap());
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("cpc.toml"),
        "name = \"TEST\"\nmodel = \"3033\"\nstorage = 1\n",
    )
    .unwrap();
    std::fs::write(dir.join("emio.toml"), emio).unwrap();
    CpcDirectory::open(&dir).unwrap()
}

/// The test's home, above `cpcs/`.
fn home(d: &CpcDirectory) -> PathBuf {
    d.path.parent().unwrap().parent().unwrap().to_path_buf()
}

fn write(root: &Path, path: &str, bytes: &[u8]) {
    let path = root.join(path);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, bytes).unwrap();
}

fn shown(files: &[MediaFile]) -> Vec<(&str, MediaKind)> {
    files
        .iter()
        .map(|f| (f.path.as_str(), f.kind.clone()))
        .collect()
}

#[test]
fn a_library_s_files_by_their_kind() {
    let d = cpc("kinds", "");
    let r = &d.path;
    write(r, "mvs/MVSRES.cckd", b"CKD_C370 and the rest");
    write(r, "mvs/MVSRES_1.cckd", b"CKD_S370");
    write(r, "vm/CMS.cfba", b"FBA_C370");
    write(r, "tapes/SYSGEN.het", b"\0\0\0\0\x40\0");
    write(r, "tapes/OTHER.AWS", b"");
    write(r, "jobs/IEFBR14.jcl", b"//IEFBR14 JOB\n");
    write(r, "notes.txt", b"x");
    // Left out: dot-files and what is below a dot-directory, and the CPC
    // directory's control entries, files and directories, in any case.
    write(r, ".ferrite-bed", b"x");
    write(r, ".git/config", b"x");
    write(r, "iocds/A0.toml", b"x");
    write(r, "Logs/old.log", b"x");
    let found = files(
        r,
        &[(Library::Cpc, r.to_path_buf())],
        Library::Cpc,
        &Devices::default(),
    )
    .unwrap();
    assert_eq!(
        shown(&found),
        [
            ("jobs/IEFBR14.jcl", MediaKind::Cards),
            ("mvs/MVSRES.cckd", MediaKind::Dasd),
            ("mvs/MVSRES_1.cckd", MediaKind::Shadow),
            ("notes.txt", MediaKind::Other),
            ("tapes/OTHER.AWS", MediaKind::Tape),
            ("tapes/SYSGEN.het", MediaKind::Tape),
            ("vm/CMS.cfba", MediaKind::Dasd),
        ]
    );
    let res = &found[1];
    assert_eq!(res.library, MediaLibrary::Cpc);
    assert_eq!(res.size, 21);
    assert_eq!(res.base, None);
    assert_eq!(res.in_use_by, None);
    let modified = res.modified.as_deref().unwrap();
    assert!(
        modified.len() == 20 && modified.ends_with('Z'),
        "{modified}"
    );
    // In the shared library, the control entries' names are media.
    let shared = files(
        r,
        &[(Library::Shared, r.to_path_buf())],
        Library::Shared,
        &Devices::default(),
    )
    .unwrap();
    for path in ["iocds/A0.toml", "cpc.toml", "Logs/old.log"] {
        assert!(shared.iter().any(|f| f.path == path), "{path}");
    }
    // No root, no files.
    assert_eq!(
        files(&r.join("none"), &[], Library::Shared, &Devices::default()).unwrap(),
        []
    );
    let _ = std::fs::remove_dir_all(home(&d));
}

/// Two entries for one device, which the power-on reset refuses: a CPC that
/// runs may hold the file of either, and of the other devices.
#[test]
fn a_file_of_two_entries_for_one_device_is_held() {
    let entry = |n: &str, path: &str| {
        format!("[device.\"{n}\"]\nbackend = \"print-file\"\npath = \"{path}\"\n")
    };
    let emio = [entry("E", "a"), entry("00E", "b"), entry("00F", "c")].concat();
    let d = cpc("two-entries", &emio);
    let on = Devices::of(&d, "TEST", true, None);
    for (path, device) in [("a", "00E"), ("b", "00E"), ("c", "00F")] {
        let by = on.holding(&d.path.join(path)).unwrap();
        assert_eq!(by[0].device, DeviceNumber(device.into()), "{path}");
    }
    let _ = std::fs::remove_dir_all(home(&d));
}

#[test]
fn what_the_devices_say() {
    let d = cpc(
        "devices",
        r#"
[device.150]
backend = "ckd"
path = "mvs/MVSRES.cckd"
shadow = "./shadows/MVSRES_1.cckd"

[device.151]
backend = "fba"
path = "../../media/vm/CMS.fba"

[device.480]
backend = "tape"
path = "tapes/T1"

[device.00C]
backend = "card-reader"
path = "jobs/deck"

[device.01A]
backend = "socket-reader"
port = 3506

[device.00D]
backend = "punch-file"
path = "punchcards/pch00d.txt"

[device.00E]
backend = "print-file"
path = "printers/prt00e.txt"
"#,
    );
    let r = &d.path;
    write(r, "mvs/MVSRES.cckd", b"CKD_C370");
    write(r, "shadows/MVSRES_2.cckd", b"");
    write(r, "tapes/T1", b"");
    write(r, "jobs/deck", b"");
    write(r, "punchcards/pch00d.txt", b"");
    write(r, "printers/prt00e.txt", b"");
    let shared = home(&d).join("media");
    write(&shared, "vm/CMS.fba", b"");
    let off = Devices::of(&d, "TEST", false, None);
    let found = files(r, &[(Library::Cpc, r.to_path_buf())], Library::Cpc, &off).unwrap();
    assert_eq!(
        shown(&found),
        [
            ("jobs/deck", MediaKind::Cards),
            ("mvs/MVSRES.cckd", MediaKind::Dasd),
            ("printers/prt00e.txt", MediaKind::Print),
            ("punchcards/pch00d.txt", MediaKind::Cards),
            ("shadows/MVSRES_2.cckd", MediaKind::Shadow),
            ("tapes/T1", MediaKind::Tape),
        ]
    );
    // A shadow file's base is in the same library; no device holds a
    // file before the power-on reset.
    assert_eq!(found[4].base.as_deref(), Some("mvs/MVSRES.cckd"));
    assert!(found.iter().all(|f| f.in_use_by.is_none()));
    let on = Devices::of(&d, "TEST", true, None);
    let attached = |library, root: &Path, path: &str| {
        files(root, &[(library, root.to_path_buf())], library, &on)
            .unwrap()
            .into_iter()
            .find(|f| f.path == path)
            .unwrap()
            .in_use_by
    };
    let held = |n: &str| {
        Some(vec![InUse {
            cpc: "TEST".into(),
            device: DeviceNumber(n.into()),
        }])
    };
    assert_eq!(attached(Library::Cpc, r, "mvs/MVSRES.cckd"), held("150"));
    assert_eq!(
        attached(Library::Cpc, r, "shadows/MVSRES_2.cckd"),
        held("150")
    );
    assert_eq!(
        attached(Library::Cpc, r, "printers/prt00e.txt"),
        held("00E")
    );
    // A file of the shared library, named by `..`: a plain FBA image,
    // which has no header, is a DASD image by its device.
    let cms = files(
        &shared,
        &[(Library::Shared, shared.clone())],
        Library::Shared,
        &on,
    )
    .unwrap();
    assert_eq!(shown(&cms), [("vm/CMS.fba", MediaKind::Dasd)]);
    assert_eq!(cms[0].in_use_by, held("151"));

    // What a CPC process of version 3 says: the tape drive has another tape
    // mounted, without its write ring, and the reader's deck was read; the
    // punch was not attached, and the printer is not in the IOCDS in use.
    // Another drive has no entry in emio.toml, and another reader takes its
    // decks from a socket there: what a mount put on them is held too.
    let state = |number: u16, attached: bool, medium: Option<MediumState>| DeviceState {
        number,
        device_type: match number {
            0x480 => "3480",
            0x100 => "3420",
            0x00C | 0x01A => "3505",
            _ => "",
        }
        .into(),
        model: None,
        control_units: Vec::new(),
        paths: Vec::new(),
        attached,
        backend: None,
        ready: None,
        lu: None,
        session: None,
        medium,
        not_attached: None,
        starts: None,
        channel_set: None,
    };
    write(r, "tapes/T2", b"");
    write(r, "tapes/T3", b"");
    write(r, "jobs/deck2", b"");
    let mounted = |path: &str| MediumState {
        file: r.join(path).display().to_string(),
        binary: None,
        eof: None,
        read_only: None,
    };
    let t2 = r.join("tapes/T2").display().to_string();
    let states = [
        state(0x150, true, None),
        state(0x151, true, None),
        state(
            0x480,
            true,
            Some(MediumState {
                file: t2,
                binary: None,
                eof: None,
                read_only: Some(true),
            }),
        ),
        state(0x100, true, Some(mounted("tapes/T3"))),
        state(0x00C, true, None),
        state(0x01A, true, Some(mounted("jobs/deck2"))),
        state(0x00D, false, None),
    ];
    let said = Devices::of(&d, "TEST", true, Some(&states));
    let by = |path: &str| {
        files(r, &[(Library::Cpc, r.to_path_buf())], Library::Cpc, &said)
            .unwrap()
            .into_iter()
            .find(|f| f.path == path)
            .unwrap()
            .in_use_by
    };
    assert_eq!(by("mvs/MVSRES.cckd"), held("150"));
    assert_eq!(by("shadows/MVSRES_2.cckd"), held("150"));
    assert_eq!(by("tapes/T1"), None);
    assert_eq!(by("tapes/T2"), held("480"));
    assert_eq!(by("tapes/T3"), held("100"));
    assert_eq!(by("jobs/deck"), None);
    assert_eq!(by("jobs/deck2"), held("01A"));
    assert_eq!(by("punchcards/pch00d.txt"), None);
    assert_eq!(by("printers/prt00e.txt"), None);
    // The tape without its write ring is only read: a shared lock does
    // not wait for it.
    let t2 = r.join("tapes/T2");
    assert_eq!(said.writing(&t2), None);
    assert_eq!(said.holding(&t2), held("480"));
    let _ = std::fs::remove_dir_all(home(&d));
}

#[cfg(unix)]
#[test]
fn no_link_is_listed() {
    let d = cpc("links", "");
    let r = &d.path;
    write(r, "mvs/MVSRES.cckd", b"CKD_C370");
    std::os::unix::fs::symlink(r.join("mvs"), r.join("linked")).unwrap();
    std::os::unix::fs::symlink(r.join("mvs/MVSRES.cckd"), r.join("mvs/ALIAS.cckd")).unwrap();
    let found = files(
        r,
        &[(Library::Cpc, r.to_path_buf())],
        Library::Cpc,
        &Devices::default(),
    )
    .unwrap();
    assert_eq!(shown(&found), [("mvs/MVSRES.cckd", MediaKind::Dasd)]);
    let _ = std::fs::remove_dir_all(home(&d));
}

#[test]
fn an_etag_changes_with_the_file() {
    let d = cpc("etag", "");
    let r = &d.path;
    write(r, "a", b"one");
    let tag = |p: &str| etag(&std::fs::symlink_metadata(r.join(p)).unwrap());
    let first = tag("a");
    assert!(first.starts_with('"') && first.ends_with('"'), "{first}");
    assert_eq!(tag("a"), first);
    // Of one size, written new and renamed over it, within one tick where
    // the host has an inode. Without one an ETag has only the file's times
    // and tells two writes apart only when a tick of the host's clock lies
    // between them: there the second is written until its time is another.
    write(r, "b", b"two");
    if cfg!(not(unix)) {
        let written = |p: &str| std::fs::metadata(r.join(p)).unwrap().modified().unwrap();
        for _ in 0..1000 {
            if written("b") != written("a") {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
            write(r, "b", b"two");
        }
    }
    std::fs::rename(r.join("b"), r.join("a")).unwrap();
    assert_ne!(tag("a"), first);
    let _ = std::fs::remove_dir_all(home(&d));
}

#[test]
fn paths_made_lexical() {
    for (path, wanted) in [
        ("/a/b/../c", "/a/c"),
        ("/a/./b/", "/a/b"),
        ("a/../../b", "../b"),
        ("/a/cpcs/X/../../media/v", "/a/media/v"),
    ] {
        assert_eq!(lexical(Path::new(path)), PathBuf::from(wanted), "{path}");
    }
}
