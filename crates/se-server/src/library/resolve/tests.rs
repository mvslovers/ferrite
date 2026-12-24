use super::*;

/// A new, empty directory for one test.
fn root(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("ferrite-library-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn kind(p: &Problem) -> (Option<ProblemType>, Option<u16>) {
    (p.problem_type(), p.status)
}

#[test]
fn a_path_on_the_disk() {
    let r = root("disk");
    std::fs::create_dir_all(r.join("mvs")).unwrap();
    std::fs::write(r.join("mvs/MVSRES.cckd"), b"x").unwrap();
    std::fs::write(r.join("file"), b"x").unwrap();
    let found = resolve(&r, Library::Cpc, "mvs/MVSRES.cckd", false).unwrap();
    assert_eq!(found.path, r.join("mvs/MVSRES.cckd"));
    assert_eq!(found.components, ["mvs", "MVSRES.cckd"]);
    assert!(found.metadata.is_some_and(|m| m.is_file()));
    let dir = resolve(&r, Library::Cpc, "mvs", false).unwrap();
    assert!(dir.metadata.is_some_and(|m| m.is_dir()));
    // The last component may be missing, a directory before it only in
    // a new path, which its write makes; a file is no directory.
    let missing = resolve(&r, Library::Cpc, "mvs/NEW.cckd", true).unwrap();
    assert!(missing.metadata.is_none());
    let deeper = resolve(&r, Library::Cpc, "vm/sp/NEW.cckd", true).unwrap();
    assert_eq!(deeper.path, r.join("vm/sp/NEW.cckd"));
    assert!(deeper.metadata.is_none());
    let e = resolve(&r, Library::Cpc, "vm/NEW.cckd", false).unwrap_err();
    assert_eq!(kind(&e), (Some(ProblemType::NotFound), Some(404)));
    let e = resolve(&r, Library::Cpc, "file/NEW.cckd", true).unwrap_err();
    assert_eq!(kind(&e), (Some(ProblemType::NotFound), Some(404)));
    let _ = std::fs::remove_dir_all(&r);
}

#[test]
fn names_the_library_refuses() {
    let r = root("names");
    for (path, library, wanted) in [
        (
            "/etc/passwd",
            Library::Shared,
            ProblemType::OutsideMediaLibrary,
        ),
        ("../x", Library::Shared, ProblemType::OutsideMediaLibrary),
        (
            "mvs/.spmode-built",
            Library::Shared,
            ProblemType::OutsideMediaLibrary,
        ),
        (
            "run/cpc.token",
            Library::Cpc,
            ProblemType::OutsideMediaLibrary,
        ),
        ("CPC.TOML", Library::Cpc, ProblemType::OutsideMediaLibrary),
        ("a//b", Library::Shared, ProblemType::Invalid),
        ("a\u{1}b", Library::Shared, ProblemType::Invalid),
    ] {
        let e = resolve(&r, library, path, false).unwrap_err();
        assert_eq!(e.problem_type(), Some(wanted), "{path:?}");
    }
    // The control entries are the CPC's library's: the shared library has
    // none, and a new path there may make a directory `run`.
    let run = resolve(&r, Library::Shared, "run/x", true).unwrap();
    assert!(run.metadata.is_none());
    // A new name keeps Windows' rules on every host (D231 Q4).
    for path in ["a:b", "CON.txt", "x.", "PROGRA~1", "é"] {
        let e = resolve(&r, Library::Shared, path, true).unwrap_err();
        assert_eq!(e.problem_type(), Some(ProblemType::Invalid), "{path:?}");
        let field = &e.errors.as_ref().unwrap()[0];
        assert!(format!("{field:?}").contains("path"), "{field:?}");
    }
    let _ = std::fs::remove_dir_all(&r);
}

/// A name another host's rules refuse, there already, is served by this
/// host's (D231 Q4).
#[cfg(unix)]
#[test]
fn a_name_that_is_there_by_the_rules_of_its_host() {
    let r = root("host");
    std::fs::write(r.join("a:b"), b"x").unwrap();
    assert!(resolve(&r, Library::Shared, "a:b", false).is_ok());
    let _ = std::fs::remove_dir_all(&r);
}

#[cfg(unix)]
#[test]
fn no_link_is_followed() {
    use std::os::unix::fs::symlink;
    let r = root("links");
    let outside = root("links-outside");
    std::fs::write(outside.join("secret"), b"x").unwrap();
    symlink(&outside, r.join("away")).unwrap();
    symlink(outside.join("secret"), r.join("secret")).unwrap();
    std::fs::create_dir_all(r.join("in")).unwrap();
    symlink("../in", r.join("in/again")).unwrap();
    // A link to nowhere: a new name there would be written through it.
    symlink(outside.join("none"), r.join("dangling")).unwrap();
    for (path, new) in [
        ("away/secret", false),
        ("away/new", true),
        ("secret", false),
        ("in/again", false),
        ("dangling", true),
    ] {
        let e = resolve(&r, Library::Shared, path, new).unwrap_err();
        assert_eq!(
            kind(&e),
            (Some(ProblemType::OutsideMediaLibrary), Some(OUTSIDE)),
            "{path}"
        );
    }
    let _ = std::fs::remove_dir_all(&r);
    let _ = std::fs::remove_dir_all(&outside);
}
