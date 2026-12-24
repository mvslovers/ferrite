//! The configuration files' parts that need no SE: the ETag, the comments,
//! the pointer of a TOML error, the preconditions.

use super::*;

#[test]
fn the_etag_is_the_fnv_hash_of_the_bytes() {
    // FNV-1a's offset basis for no bytes, and a known value for "a".
    assert_eq!(etag(b""), "\"cbf29ce484222325\"");
    assert_eq!(etag(b"a"), "\"af63dc4c8601ec8c\"");
    assert_ne!(etag(b"name = \"A\"\n"), etag(b"name = \"B\"\n"));
}

#[test]
fn a_comment_is_a_hash_outside_a_string() {
    assert!(has_comments("# a file\nname = \"A\"\n"));
    assert!(has_comments("storage = 16 # MiB\n"));
    assert!(!has_comments("name = \"A#1\"\n"));
    assert!(!has_comments("name = 'A#1'\n"));
    assert!(!has_comments("text = \"\"\"\nno # comment\n\"\"\"\n"));
    assert!(!has_comments("text = \"a \\\" # b\"\n"));
    assert!(has_comments("text = \"a \\\" b\" # c\n"));
    assert!(!has_comments(""));
}

#[test]
fn a_toml_error_points_at_its_key() {
    let text = "name = \"A\"\nstorage = 1\n\n[tn3270]\nport = \"x\"\n";
    let p = parse::<Cpc>(text, true).unwrap_err();
    let e = &p.errors.unwrap()[0];
    assert_eq!(e.pointer.as_deref(), Some("/tn3270/port"));
    assert!(e.detail.starts_with("line 5, column 8: "), "{}", e.detail);
    // An unknown key, under a quoted one.
    let text = "[device.\"0C0\"]\nbackend = \"print-file\"\npath = \"p\"\ncolour = 1\n";
    let p = parse::<Emio>(text, false).unwrap_err();
    let e = &p.errors.unwrap()[0];
    assert_eq!(e.pointer.as_deref(), Some("/device/0C0"), "{}", e.detail);
    // A missing key is the table's.
    let p = parse::<Cpc>("model = \"3033\"\nstorage = 1\n", false).unwrap_err();
    let e = &p.errors.unwrap()[0];
    assert_eq!(e.pointer.as_deref(), Some(""), "{}", e.detail);
    assert!(!e.detail.contains("line"), "{}", e.detail);
}

#[test]
fn the_preconditions() {
    let pre = |m: Option<&str>, n: Option<&str>| Preconditions {
        if_match: m.map(str::to_string),
        if_none_match: n.map(str::to_string),
    };
    let status = |r: Result<(), Problem>| r.err().and_then(|p| p.status);
    assert_eq!(status(pre(None, None).required()), Some(428));
    assert_eq!(status(pre(None, Some("\"x\"")).required()), Some(422));
    assert_eq!(status(pre(Some("\"x\""), None).required()), None);
    assert_eq!(status(pre(None, Some("*")).required()), None);
    let tag = Some("\"a\"");
    assert_eq!(status(pre(Some("\"a\""), None).met(tag, true, "f")), None);
    assert_eq!(
        status(pre(Some("\"b\", \"a\""), None).met(tag, true, "f")),
        None
    );
    assert_eq!(status(pre(Some("*"), None).met(tag, true, "f")), None);
    assert_eq!(
        status(pre(Some("\"b\""), None).met(tag, true, "f")),
        Some(412)
    );
    assert_eq!(
        status(pre(Some("*"), None).met(None, false, "f")),
        Some(412)
    );
    assert_eq!(
        status(pre(Some("W/\"a\""), None).met(tag, true, "f")),
        Some(412)
    );
    assert_eq!(status(pre(None, Some("*")).met(None, false, "f")), None);
    assert_eq!(status(pre(None, Some("*")).met(tag, true, "f")), Some(412));
}

#[test]
fn the_dotted_keys_and_headers() {
    assert_eq!(dotted("a.\"0C0\".b"), ["a", "0C0", "b"]);
    assert_eq!(dotted(" a . 'x.y' "), ["a", "x.y"]);
    assert_eq!(
        header("[[a.b]]"),
        Some(vec!["a".to_string(), "b".to_string()])
    );
    assert_eq!(
        header("[device.\"0C0\"]"),
        Some(vec!["device".to_string(), "0C0".to_string()])
    );
    assert_eq!(header("name = 1"), None);
    assert_eq!(key_of("\"a=b\" = 1"), Some("\"a=b\" "));
    assert_eq!(key_of("# a = 1"), None);
}

#[test]
fn a_write_is_whole_and_leaves_no_temporary_file() {
    let dir = std::env::temp_dir().join(format!("ferrite-se-files-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    let path = dir.join("cpc.toml");
    write_whole(&path, "one").unwrap();
    write_whole(&path, "two").unwrap();
    assert_eq!(fs::read_to_string(&path).unwrap(), "two");
    let names: Vec<_> = fs::read_dir(&dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .collect();
    assert_eq!(names, ["cpc.toml"]);
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn a_profile_listing_takes_toml_files_only() {
    let dir = std::env::temp_dir().join(format!("ferrite-se-profiles-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    for name in [
        "mvs.toml",
        "mvs.toml.1",
        ".ferrite-write-vm.toml",
        "notes.txt",
        "a.b.toml",
        "VM.toml",
    ] {
        fs::write(dir.join(name), "").unwrap();
    }
    let mut names = profile_names(&dir);
    names.sort();
    assert_eq!(names, ["VM", "a.b", "mvs"]);
    assert_eq!(name_twin(&dir, "vm", true).as_deref(), Some("VM"));
    assert_eq!(name_twin(&dir, "VM", true), None);
    assert_eq!(name_twin(&dir, "MVS", true).as_deref(), Some("mvs"));
    // Found by its name as written, also where the host finds another.
    assert!(spelled(&dir.join("mvs.toml")));
    assert!(!spelled(&dir.join("MVS.toml")));
    assert!(spelled(&dir.join("none").join("x.toml")));
    let _ = fs::remove_dir_all(&dir);
}
