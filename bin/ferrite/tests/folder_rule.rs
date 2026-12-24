//! The folder rule (D251 M4): `ferrite run <directory>` without `--api`
//! needs nothing but the CPC directory and what its files name, and
//! writes nothing outside it, not beside a base elsewhere either.

mod common;

use std::io::Write;
use std::path::Path;

use common::{Scratch, cpc_with, ended, printed, start_env};
use ferrite_media::sha256;

/// The names in `dir`, in order.
fn names(dir: &Path) -> Vec<String> {
    let entries = std::fs::read_dir(dir).unwrap().flatten();
    let mut names: Vec<String> = entries
        .map(|e| e.file_name().into_string().unwrap())
        .collect();
    names.sort();
    names
}

#[test]
fn a_run_writes_in_its_directory_alone() {
    let outer = Scratch::new("folder-rule");
    let [dir, media, user] = ["cpc", "media", "user"].map(|name| outer.join(name));
    for d in [
        &media,
        &user,
        &dir.join("iocds"),
        &dir.join("profiles/load"),
    ] {
        std::fs::create_dir_all(d).unwrap();
    }
    cpc_with(&dir, "readonly = true\n", "cckd");
    // The volume is a base in a directory of its own, with the record of
    // the system's placing, and not yet with a stamp.
    let base = media.join("vol.cckd");
    std::fs::rename(dir.join("vol.cckd"), &base).unwrap();
    let emio = dir.join("emio.toml");
    let text = std::fs::read_to_string(&emio).unwrap();
    std::fs::write(&emio, text.replace("vol.cckd", "../media/vol.cckd")).unwrap();
    let hex = sha256::hex(&sha256::file(&base, &mut |_| {}).unwrap().0);
    std::fs::write(
        media.join(".ferrite-base.toml"),
        format!(
            "[[base]]\npath = \"vol.cckd\"\nrelease_sha256 = \"{hex}\"\nform = \"cckd\"\n\
             sha256 = \"{hex}\"\n"
        ),
    )
    .unwrap();

    // Every place of the user's leads to one directory, which stays empty.
    let user_dir = user.to_str().unwrap();
    let places = [
        "HOME",
        "USERPROFILE",
        "FERRITE_HOME",
        "XDG_CONFIG_HOME",
        "XDG_STATE_HOME",
        "XDG_DATA_HOME",
        "XDG_CACHE_HOME",
        "XDG_RUNTIME_DIR",
        "APPDATA",
        "LOCALAPPDATA",
        "TMPDIR",
    ];
    let (mut child, received) = start_env(&dir, &[], &places.map(|name| (name, user_dir)));
    let mut seen = Vec::new();
    printed(&dir, &received, &mut seen);
    writeln!(child.stdin.as_mut().unwrap(), "quit").unwrap();
    let status = ended(&mut child, &seen);
    seen.extend(received.try_iter());
    assert!(status.success(), "{status:?}: {seen:?}");

    assert_eq!(names(&outer), ["cpc", "media", "user"]);
    assert_eq!(names(&media), [".ferrite-base.toml", "vol.cckd"]);
    assert_eq!(names(&user), [""; 0]);
    // The stamp of the base is the CPC directory's.
    assert!(dir.join("run/base-stamps.toml").is_file(), "{seen:?}");
}
