//! The rules of names, both hosts' on every host.

use std::collections::BTreeSet;

use super::*;

/// The refusal of `path`, or `None` for a path taken.
fn why(path: &str, library: Library, host: Host) -> Option<Refusal> {
    check(path, library, host).err().map(|e| e.refusal)
}

/// The refusal of `path` as a new name, or `None`.
fn why_new(path: &str, library: Library) -> Option<Refusal> {
    check_new(path, library).err().map(|e| e.refusal)
}

#[test]
fn every_hosts_rules() {
    for host in [Host::Unix, Host::Windows] {
        for library in [Library::Cpc, Library::Shared, Library::Image] {
            for good in [
                "MVSRES.cckd",
                "mvs/MVSRES.cckd",
                "dasd/DOSR34.3350.CCKD",
                "shadows/DOSR34_1.cckd",
                "a b/c d.aws",
                "dasd/cpc.toml",
                "media/run",
            ] {
                assert_eq!(why(good, library, host), None, "{good} {host:?}");
            }
            for (bad, refusal) in [
                ("", Refusal::Empty),
                ("a//b", Refusal::Empty),
                ("a/", Refusal::Empty),
                ("/abs", Refusal::Absolute),
                ("..", Refusal::Hidden),
                ("a/../b", Refusal::Hidden),
                ("./a", Refusal::Hidden),
                ("dasd/.spmode-built", Refusal::Hidden),
                ("a\u{1}b", Refusal::Control('\u{1}')),
                ("a\nb", Refusal::Control('\n')),
                ("a\u{7f}", Refusal::Control('\u{7f}')),
            ] {
                assert_eq!(why(bad, library, host), Some(refusal), "{bad:?} {host:?}");
            }
        }
    }
}

/// The control entries of the CPC directory, in any case and with letters
/// that case-insensitive file systems fold onto them, at its top only and
/// in the CPC's library only.
#[test]
fn control_entries() {
    for host in [Host::Unix, Host::Windows] {
        for bad in [
            "cpc.toml",
            "CPC.TOML",
            "emio.toml",
            "Iocds/A0.iocds",
            "profiles/reset/r.toml",
            "logs/cpc.log",
            "run/cpc.token",
            "RUN/cpc.port",
            "dumps/dump-001",
            "snapshots",
            "\u{17f}napshots/x",
        ] {
            assert_eq!(
                why(bad, Library::Cpc, host),
                Some(Refusal::ControlEntry),
                "{bad} {host:?}"
            );
            assert_eq!(why(bad, Library::Shared, host), None, "{bad} {host:?}");
        }
    }
    assert!(!is_control("runs"));
    // The SE's backups of a JSON write are its, the next generation not
    // (D242).
    assert!(is_control("cpc.toml.1"));
    assert!(is_control("EMIO.TOML.1"));
    assert!(!is_control("cpc.toml.2"));
}

/// The record of an image's directory, in any case, at its top only and in
/// the image's library only, whose names are not the CPC directory's
/// control entries.
#[test]
fn an_images_record() {
    for host in [Host::Unix, Host::Windows] {
        for bad in ["image.toml", "IMAGE.TOML", "Image.toml/x"] {
            assert_eq!(why(bad, Library::Image, host), Some(Refusal::Record));
            assert_eq!(why(bad, Library::Cpc, host), None);
            assert_eq!(why(bad, Library::Shared, host), None);
        }
        for good in ["dasd/image.toml", "README.md", "logs", "dasd/res_1.cckd"] {
            assert_eq!(why(good, Library::Image, host), None, "{good}");
        }
    }
    let e = check_new("image.toml", Library::Image).unwrap_err();
    assert_eq!(
        e.to_string(),
        "\"image.toml\": the image's record, not a medium"
    );
}

#[test]
fn windows_rules() {
    for bad in [
        "a\\b", "c:x", "C:", "a<b", "a>b", "a\"b", "a?b", "a*b", "a|b",
    ] {
        let ch = bad.chars().find(|c| "\\:<>\"?*|".contains(*c)).unwrap();
        assert_eq!(
            why(bad, Library::Shared, Host::Windows),
            Some(Refusal::Character(ch)),
            "{bad}"
        );
        assert_eq!(why(bad, Library::Shared, Host::Unix), None, "{bad}");
    }
    for bad in ["vol.", "vol ", "dasd./x", "a. "] {
        assert_eq!(
            why(bad, Library::Shared, Host::Windows),
            Some(Refusal::TrailingDotOrSpace),
            "{bad}"
        );
        assert_eq!(why(bad, Library::Shared, Host::Unix), None, "{bad}");
    }
    for bad in [
        "CON",
        "con.txt",
        "CON .txt",
        "NUL..txt",
        "nul.tar.gz",
        "PRN.cckd",
        "Aux",
        "COM0",
        "Com1",
        "com9.log",
        "LPT0.log",
        "lpt3",
        "COM\u{b9}",
        "lpt\u{b3}.x",
        "CONIN$",
        "conout$.txt",
        "dasd/CON.cckd",
    ] {
        assert_eq!(
            why(bad, Library::Shared, Host::Windows),
            Some(Refusal::Device),
            "{bad}"
        );
        assert_eq!(why(bad, Library::Shared, Host::Unix), None, "{bad}");
    }
    for bad in ["SNAPSH~1", "VOL~1.CKD", "a~0b"] {
        assert_eq!(
            why(bad, Library::Cpc, Host::Windows),
            Some(Refusal::ShortName),
            "{bad}"
        );
        assert_eq!(why(bad, Library::Cpc, Host::Unix), None, "{bad}");
    }
    for good in [
        "CONSOLE",
        "COM10",
        "LPT",
        "LPT1X",
        "NULL.txt",
        "AUXILIARY.cckd",
        "acon",
        "MVS~A",
        "x~",
        "CON_1.cckd",
    ] {
        assert_eq!(why(good, Library::Shared, Host::Windows), None, "{good}");
    }
}

/// A new name: Windows' rules on every host, printable ASCII, at most 255
/// characters a component.
#[test]
fn new_names() {
    for good in ["MVSRES.cckd", "mvs/new vol.cckd", "tapes/T1.aws", "~"] {
        assert_eq!(why_new(good, Library::Cpc), None, "{good}");
    }
    for (bad, refusal) in [
        ("a:b", Refusal::Character(':')),
        ("CON.cckd", Refusal::Device),
        ("vol.", Refusal::TrailingDotOrSpace),
        ("VOL~1.CKD", Refusal::ShortName),
        ("caf\u{e9}.cckd", Refusal::NotAscii('\u{e9}')),
        ("cafe\u{301}.cckd", Refusal::NotAscii('\u{301}')),
        ("\u{212a}.cckd", Refusal::NotAscii('\u{212a}')),
        ("COM\u{b9}", Refusal::Device),
        ("run/x", Refusal::ControlEntry),
        (".hidden", Refusal::Hidden),
    ] {
        assert_eq!(why_new(bad, Library::Cpc), Some(refusal), "{bad:?}");
    }
    let longest = "x".repeat(MAX_COMPONENT);
    assert_eq!(why_new(&format!("d/{longest}"), Library::Shared), None);
    let long = format!("{longest}y");
    assert_eq!(
        why_new(&format!("d/{long}"), Library::Shared),
        Some(Refusal::TooLong(MAX_COMPONENT + 1))
    );
    // An existing file may have such a name: it is served.
    assert_eq!(why("caf\u{e9}.cckd", Library::Cpc, Host::Unix), None);
}

#[test]
fn names_that_differ_by_case() {
    let names = ["MVSRES.cckd", "other.aws", "\u{212a}elvin", "\u{17f}hadow"];
    assert_eq!(same_but_case(names, "mvsres.CCKD"), Some("MVSRES.cckd"));
    assert_eq!(same_but_case(names, "MVSRES.cckd"), None, "the same name");
    assert_eq!(same_but_case(names, "kelvin"), Some("\u{212a}elvin"));
    assert_eq!(same_but_case(names, "SHADOW"), Some("\u{17f}hadow"));
    assert_eq!(same_but_case(names, "new.cckd"), None);
}

#[test]
fn paths_beyond_max_path() {
    let short = "x".repeat(MAX_PATH - 1);
    assert!(!beyond_max_path(Path::new(&short)));
    let long = "x".repeat(MAX_PATH);
    assert!(beyond_max_path(Path::new(&long)));
    // UTF-16 units, not bytes: 130 characters of two bytes each in UTF-8.
    assert!(!beyond_max_path(Path::new(&"\u{e9}".repeat(130))));
}

#[test]
fn the_texts() {
    let e = check("run/cpc.token", Library::Cpc, Host::Unix).unwrap_err();
    assert_eq!(
        e.to_string(),
        "\"run\": an entry of the CPC directory, not a medium"
    );
    let e = check("CON .txt", Library::Shared, Host::Windows).unwrap_err();
    assert_eq!(
        e.to_string(),
        "\"CON .txt\": Windows takes this name for a device"
    );
    let e = check("a\u{1}", Library::Shared, Host::Unix).unwrap_err();
    assert_eq!(e.to_string(), "\"a\\u{1}\": the control character X'01'");
    let e = check_new("caf\u{e9}", Library::Shared).unwrap_err();
    assert_eq!(
        e.to_string(),
        "\"caf\u{e9}\": the character '\u{e9}'; a new name is printable ASCII"
    );
}

/// [`CONTROL`] is what the reference lists of the CPC directory, in its
/// table of the files and in its row on the library: a new entry there
/// fails this test until it is classified (D231 Q1).
#[test]
fn control_is_what_the_reference_lists() {
    // The names in backquotes in `text`, each up to its first slash.
    fn names(text: &str) -> Vec<&str> {
        text.split('`')
            .skip(1)
            .step_by(2)
            .map(|name| name.split('/').next().expect("a name"))
            .collect()
    }
    let doc = include_str!("../../../../docs/reference/configuration.md");
    let control = |but: &[&str]| -> BTreeSet<&str> {
        let listed = CONTROL.iter().filter(|name| !but.contains(name));
        listed.copied().collect()
    };
    let (_, table) = doc
        .split_once("| File | Contents | Required |\n|---|---|---|\n")
        .expect("the table of the files");
    let mut files: BTreeSet<&str> = table
        .lines()
        .take_while(|line| line.starts_with('|'))
        .flat_map(|line| names(line.split('|').nth(1).expect("the file")))
        .collect();
    // A text the user writes, which the library serves as any other file.
    assert!(files.remove("connect-screen.txt"));
    // Not in the table: the files the SE's last write replaced, and the
    // name kept for snapshots.
    assert_eq!(files, control(&["cpc.toml.1", "emio.toml.1", "snapshots"]));
    let (_, row) = doc
        .split_once("without its control entries, in any case (")
        .expect("the row on the library");
    let (entries, _) = row.split_once(')').expect("its list");
    // The library has no name that begins with a dot.
    let listed = names(entries).into_iter().collect::<BTreeSet<_>>();
    assert_eq!(
        listed,
        control(&["cpc.toml.1", "emio.toml.1", ".gitignore"])
    );
}

/// Hercules' template of shadow files (D133): the character before the
/// last dot, or the last character without one, replaced by the number.
#[test]
fn shadow_names() {
    let name = |t: &str, n| shadow_name(Path::new(t), n);
    assert_eq!(
        name("shadows/DOSR34_*.cckd", 1),
        Path::new("shadows/DOSR34_1.cckd")
    );
    assert_eq!(name("vol_*.x.cfba", 8), Path::new("vol_*.8.cfba"));
    assert_eq!(name("vol*", 2), Path::new("vol2"));
    assert_eq!(name(".s", 3), Path::new(".3"));
}
