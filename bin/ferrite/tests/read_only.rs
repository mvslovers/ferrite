//! Read-only DASD in `ferrite run` (D141): `readonly = true`
//! without shadow files. The image is opened to be read and never
//! written, not even to close a compressed image that a killed run left
//! open; several drives may read one image, and a drive that writes it is
//! refused beside them with their device number (D133, N57).

mod common;

use std::io::Write;
use std::path::Path;
use std::sync::mpsc::channel;

use common::{cpc_with, directory, ended, printed, start, state};
use ferrite::power_on_reset;
use ferrite_se::config::CpcDirectory;

/// The power-on reset of the directory: its error, if any.
fn power_on(dir: &Path) -> Result<(), String> {
    let d = CpcDirectory::open(dir).unwrap();
    power_on_reset(&d, "default", channel().0).map(drop)
}

/// The common CPC with a second 3350 at X'191' on the same volume, with
/// `extra` keys for it.
fn second_drive(dir: &Path, extra: &str) {
    let emio = std::fs::read_to_string(dir.join("emio.toml")).unwrap();
    std::fs::write(
        dir.join("emio.toml"),
        format!("{emio}[device.\"191\"]\nbackend = \"ckd\"\npath = \"vol.cckd\"\n{extra}"),
    )
    .unwrap();
    let iocp = std::fs::read_to_string(dir.join("iocds/A0.iocp")).unwrap();
    std::fs::write(
        dir.join("iocds/A0.iocp"),
        iocp.replace("ADDRESS=(190,1)", "ADDRESS=(190,2)"),
    )
    .unwrap();
}

#[test]
fn a_read_only_ckd_volume() {
    let dir = directory("read-only-ckd");
    cpc_with(&dir, "readonly = true\n", "cckd");
    let vol = dir.join("vol.cckd");
    // Left open by a killed run: the option "opened" on.
    let mut bytes = std::fs::read(&vol).unwrap();
    bytes[512 + 3] |= 0x80;
    std::fs::write(&vol, &bytes).unwrap();
    // Powered on and ended: the file as it was, not repaired.
    power_on(&dir).unwrap();
    assert_eq!(std::fs::read(&vol).unwrap(), bytes);
    // Two drives read it.
    second_drive(&dir, "readonly = true\n");
    power_on(&dir).unwrap();
    assert_eq!(std::fs::read(&vol).unwrap(), bytes);
}

/// A run with the volume read-only: the program's Write CKD of R1 is
/// rejected, its printer goes on; while it runs the image is locked
/// shared, so another process checks it (a writable volume is locked
/// exclusively, and `ferrite dasd check` gives 12, tests/locks.rs).
#[test]
fn a_run_reads_a_read_only_volume_only() {
    let dir = directory("read-only-run");
    cpc_with(&dir, "readonly = true\n", "cckd");
    let vol = dir.join("vol.cckd");
    let (mut child, received) = start(&dir);
    let mut seen = Vec::new();
    printed(&dir, &received, &mut seen);
    let check = std::process::Command::new(env!("CARGO_BIN_EXE_ferrite"))
        .args(["dasd", "check", vol.to_str().unwrap()])
        .output()
        .unwrap();
    assert_eq!(check.status.code(), Some(0), "{check:?}");
    // Ended by the operator: Windows has no SIGTERM.
    writeln!(child.stdin.as_mut().unwrap(), "quit").unwrap();
    let status = ended(&mut child, &seen);
    assert!(status.success(), "{status:?}: {seen:?}");
    // No R1 on 0/1, and the image not opened for writing.
    assert_eq!(state(&vol), (false, false), "{seen:?}");
}

#[test]
fn a_drive_that_writes_a_read_only_image_is_refused() {
    let dir = directory("read-only-writer");
    cpc_with(&dir, "readonly = true\n", "cckd");
    second_drive(&dir, "");
    let e = power_on(&dir).unwrap_err();
    assert!(
        e.contains("device 191: ")
            && e.contains("vol.cckd is opened by device 190 too, and this one writes it"),
        "{e}"
    );
}
