//! The stamps of the bases at a power-on reset (D246 Part 2): a base
//! that the record of `ferrite cpc new` names is hashed in full where its
//! stamp does not vouch for it, before the power-on reset, which compares
//! the stamp alone, with the handle it opened, before a shadow file is
//! opened or made: a base found changed leaves its drive not attached
//! (FE0819E), the others are. `ferrite cpc check` hashes every base in
//! full. CKD drives with shadow files and read only, FBA drives on a
//! plain image read only and on a CFBA image with shadow files.

mod common;

use std::path::Path;
use std::process::Command;
use std::sync::mpsc::channel;

use common::{cpc_with, directory};
use ferrite::inprocess::InProcess;
use ferrite::power_on_reset;
use ferrite_control::Event;
use ferrite_media::fba::{Compression, FbaImage, Header};
use ferrite_media::sha256 as sha;
use ferrite_se::config::CpcDirectory;

/// Makes `dir` the base directory of `files`: its record names each by
/// its SHA-256 as it is now.
fn record(dir: &Path, files: &[&str]) {
    let mut text = String::new();
    for f in files {
        let hex = sha::hex(&sha::file(&dir.join(f), &mut |_| {}).unwrap().0);
        let form = if f.ends_with(".fba") { "cfba" } else { "cckd" };
        text.push_str(&format!(
            "[[base]]\npath = \"{f}\"\nrelease_sha256 = \"{hex}\"\nform = \"{form}\"\n\
             sha256 = \"{hex}\"\n"
        ));
    }
    std::fs::write(dir.join(".ferrite-base.toml"), text).unwrap();
}

/// The power-on reset of `dir` alone, which compares the stamps: the
/// drives not attached, and its notes.
fn power_on(dir: &Path) -> (Vec<u16>, Vec<String>) {
    let d = CpcDirectory::open(dir).unwrap();
    let on = power_on_reset(&d, "default", channel().0).unwrap();
    (
        on.unattached.keys().copied().collect(),
        on.notes.iter().map(ToString::to_string).collect(),
    )
}

/// `ferrite cpc check <dir>`: whether it succeeded, and its standard
/// error.
fn check(dir: &Path) -> (bool, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_ferrite"))
        .args(["cpc", "check", dir.to_str().unwrap()])
        .output()
        .unwrap();
    (
        out.status.success(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

/// The lines of `said` that begin with `id`.
fn with<'a>(said: &'a [String], id: &str) -> Vec<&'a String> {
    said.iter().filter(|l| l.starts_with(id)).collect()
}

/// Makes `path` read-only, as `ferrite cpc new` leaves a base, or
/// writable again (so that the scratch directory can be removed on
/// Windows too).
fn read_only(path: &Path, on: bool) {
    let mut perm = std::fs::metadata(path).unwrap().permissions();
    #[allow(clippy::permissions_set_readonly_false)]
    perm.set_readonly(on);
    std::fs::set_permissions(path, perm).unwrap();
}

/// Flips a byte near the end of the read-only `path`, its size kept.
fn flip(path: &Path) {
    let mut bytes = std::fs::read(path).unwrap();
    let at = bytes.len() - 10;
    bytes[at] ^= 1;
    read_only(path, false);
    std::fs::write(path, bytes).unwrap();
    read_only(path, true);
}

#[test]
fn a_ckd_base_is_checked_at_the_power_on_reset() {
    let dir = directory("stamps-ckd");
    cpc_with(&dir, "shadow = \"vol_*.cckd\"\n", "cckd");
    // A second drive at X'191', read only, on a base of its own.
    std::fs::copy(dir.join("vol.cckd"), dir.join("two.cckd")).unwrap();
    let emio = std::fs::read_to_string(dir.join("emio.toml")).unwrap();
    std::fs::write(
        dir.join("emio.toml"),
        format!(
            "{emio}[device.\"191\"]\nbackend = \"ckd\"\npath = \"two.cckd\"\nreadonly = true\n"
        ),
    )
    .unwrap();
    let iocp = std::fs::read_to_string(dir.join("iocds/A0.iocp")).unwrap();
    std::fs::write(
        dir.join("iocds/A0.iocp"),
        iocp.replace("ADDRESS=(190,1)", "ADDRESS=(190,2)"),
    )
    .unwrap();
    // Without a record, nothing is checked.
    let (unattached, notes) = power_on(&dir);
    assert!(unattached.is_empty(), "{notes:?}");
    // The bases as `ferrite cpc new` leaves them: recorded and read-only
    // (a writable base with a template of shadow files is the file the
    // drive writes, D133).
    record(&dir, &["vol.cckd", "two.cckd"]);
    read_only(&dir.join("vol.cckd"), true);
    read_only(&dir.join("two.cckd"), true);
    // Recorded, without stamps: the power-on reset alone refuses both,
    // and makes no shadow file.
    std::fs::remove_dir_all(dir.join("dasd")).ok();
    for f in std::fs::read_dir(&*dir).unwrap().flatten() {
        if f.file_name().to_string_lossy().starts_with("vol_") {
            std::fs::remove_file(f.path()).unwrap();
        }
    }
    let (unattached, notes) = power_on(&dir);
    assert_eq!(unattached, [0x190, 0x191], "{notes:?}");
    let refused = with(&notes, "FE0819E");
    assert_eq!(refused.len(), 2, "{notes:?}");
    assert!(
        refused[0].starts_with("FE0819E device 190: "),
        "{refused:?}"
    );
    assert!(
        refused[0].contains("not as at the last check"),
        "{refused:?}"
    );
    assert!(refused[0].contains("`ferrite cpc check "), "{refused:?}");
    assert!(
        !std::fs::read_dir(&*dir)
            .unwrap()
            .flatten()
            .any(|f| f.file_name().to_string_lossy().starts_with("vol_")),
        "a shadow file made for a refused base"
    );
    // A power-on of the CPC hashes them first, on the caller's thread,
    // and says so; both drives are attached.
    let (cpc, events) = InProcess::power_on(CpcDirectory::open(&dir).unwrap(), "default").unwrap();
    drop(cpc);
    let said: Vec<String> = events
        .iter()
        .filter_map(|e| match e {
            Event::Message(m) => Some(m.to_string()),
            _ => None,
        })
        .collect();
    let hashed = with(&said, "FE0826I");
    assert_eq!(hashed.len(), 2, "{said:?}");
    assert!(hashed[0].starts_with("FE0826I device 190: "), "{hashed:?}");
    assert!(hashed[0].contains("hashed in full"), "{hashed:?}");
    assert!(with(&said, "FE0819E").is_empty(), "{said:?}");
    // The CPC directory keeps the stamps, nothing beside the bases (D251
    // M4).
    assert!(dir.join("run/base-stamps.toml").is_file());
    assert!(!dir.join(".ferrite-base-stamp.toml").exists());
    let (unattached, notes) = power_on(&dir);
    assert!(unattached.is_empty(), "{notes:?}");
    // The second base changed: its drive is not attached, the first is.
    flip(&dir.join("two.cckd"));
    let (unattached, notes) = power_on(&dir);
    assert_eq!(unattached, [0x191], "{notes:?}");
    assert_eq!(with(&notes, "FE0819E").len(), 1, "{notes:?}");
    // `ferrite cpc check` hashes both, finds the second changed, and
    // fails.
    let (ok, said) = check(&dir);
    let said: Vec<String> = said.lines().map(str::to_string).collect();
    assert!(!ok, "{said:?}");
    assert!(
        with(&said, "FE0826I device 190: ")[0].contains("hashed in full"),
        "{said:?}"
    );
    let wrong = with(&said, "FE0819E device 191: ");
    assert!(
        wrong[0].contains("not ") && wrong[0].contains(" as placed"),
        "{said:?}"
    );
    let summary = with(&said, "FE0837I");
    assert!(
        summary[0]
            .contains("CPC SIGTERM: 2 bases of its drives: 1 as placed, 1 not, 0 not checked"),
        "{said:?}"
    );
    // Its stamp says so from then on: the power-on reset refuses it by
    // the SHA-256 found.
    let (unattached, notes) = power_on(&dir);
    assert_eq!(unattached, [0x191], "{notes:?}");
    assert!(
        with(&notes, "FE0819E")[0].contains("the base has changed"),
        "{notes:?}"
    );
    // Written back as it was: right again.
    flip(&dir.join("two.cckd"));
    let (ok, said) = check(&dir);
    assert!(ok, "{said}");
    assert!(said.contains("2 as placed, 0 not"), "{said}");
    let (unattached, notes) = power_on(&dir);
    assert!(unattached.is_empty(), "{notes:?}");
    read_only(&dir.join("vol.cckd"), false);
    read_only(&dir.join("two.cckd"), false);
}

/// A CFBA image of 1,000 blocks at `path`.
fn cfba(path: &Path) {
    let file = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create_new(true)
        .open(path)
        .unwrap();
    let header = Header {
        blocks: 1000,
        device_type: 0x70,
        serial: *b"000000000001",
    };
    let mut i = FbaImage::create_compressed(file, header, Compression::Zlib).unwrap();
    i.write(0, &[0x40; 512]).unwrap();
    i.close().unwrap();
}

#[test]
fn an_fba_base_is_checked_at_the_power_on_reset() {
    // X'100' reads a plain image read only (the shared path of D213),
    // X'101' a CFBA base with shadow files.
    let dir = directory("stamps-fba");
    let write = |name: &str, text: &str| std::fs::write(dir.join(name), text).unwrap();
    write(
        "cpc.toml",
        "name = \"FBA\"\nmodel = \"3033\"\nstorage = 1\n\n[tn3270]\nport = 0\n",
    );
    write(
        "emio.toml",
        "[device.\"100\"]\nbackend = \"fba\"\npath = \"a.img\"\nreadonly = true\n\
         [device.\"101\"]\nbackend = \"fba\"\npath = \"b.fba\"\nshadow = \"b_*.fba\"\n",
    );
    write(
        "iocds/A0.iocp",
        "         ID    MSG1='FBA TEST'\n\
         \x20        CHPID PATH=((00,0,0)),TYPE=BY\n\
         \x20        CHPID PATH=((01,1,0)),TYPE=BL\n\
         \x20        CNTLUNIT CUNUMBR=000,PATH=00,SHARED=N,UNIT=2821,              X\n\
         \x20              UNITADD=((0C,1))\n\
         \x20        IODEVICE ADDRESS=00C,UNIT=2540R,CUNUMBR=000\n\
         \x20        CNTLUNIT CUNUMBR=020,PATH=01,SHARED=N,UNIT=3880,              X\n\
         \x20              UNITADD=((00,8))\n\
         \x20        IODEVICE ADDRESS=(100,2),UNIT=3370,CUNUMBR=020\n",
    );
    write("profiles/load/default.toml", "address = \"100\"\n");
    std::fs::write(dir.join("a.img"), vec![0x40; 100 * 512]).unwrap();
    cfba(&dir.join("b.fba"));
    record(&dir, &["a.img", "b.fba"]);
    read_only(&dir.join("a.img"), true);
    read_only(&dir.join("b.fba"), true);
    let (unattached, notes) = power_on(&dir);
    assert_eq!(unattached, [0x100, 0x101], "{notes:?}");
    assert!(
        !dir.join(ferrite::shadow_name(Path::new("b_*.fba"), 1))
            .exists(),
        "a shadow file made for a refused base"
    );
    let (ok, said) = check(&dir);
    assert!(ok, "{said}");
    assert!(said.contains("FE0826I device 100: "), "{said}");
    assert!(said.contains("FE0826I device 101: "), "{said}");
    let (unattached, notes) = power_on(&dir);
    assert!(unattached.is_empty(), "{notes:?}");
    flip(&dir.join("a.img"));
    let (unattached, notes) = power_on(&dir);
    assert_eq!(unattached, [0x100], "{notes:?}");
    // Written back as it was, its stamp still differs: it is hashed
    // again, and right.
    flip(&dir.join("a.img"));
    let (unattached, notes) = power_on(&dir);
    assert_eq!(unattached, [0x100], "{notes:?}");
    let (ok, said) = check(&dir);
    assert!(ok, "{said}");
    let (unattached, notes) = power_on(&dir);
    assert!(unattached.is_empty(), "{notes:?}");
    flip(&dir.join("b.fba"));
    let (unattached, notes) = power_on(&dir);
    assert_eq!(unattached, [0x101], "{notes:?}");
    read_only(&dir.join("a.img"), false);
    read_only(&dir.join("b.fba"), false);
}
