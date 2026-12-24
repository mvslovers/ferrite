//! The handles of the media's files that are locked and synchronized, on
//! every host: on Windows a lock (LockFileEx) needs a handle
//! with read or write access to the file, a synchronization
//! (FlushFileBuffers) one with write access, and a lock that the image
//! holds is enforced against any other handle.
//!
//! - A print or punch file: read by others while it is appended to, on
//!   Windows too, where it is shared for reading in place of a lock; a
//!   second holder refused, the lines of two runs one after the other.
//! - A CCKD and a CFBA image written and closed with what synchronizes
//!   them: the close succeeds and the option "opened" goes off; for the
//!   CCKD also with `fsync = always`, and in a new shadow file.
//! - One base read by two drives in one process (D228 Q6 (ii), N6), a
//!   CCKD and a CFBA image, each drive with shadow files of its own, and
//!   a CCKD read only by two drives (D141): each drive has a handle of
//!   its own, locked shared, as Windows locks per handle, and reads
//!   through it while the other holds its lock; a writer is refused.

#[path = "common/scratch.rs"]
mod scratch;

use std::fs::OpenOptions;
use std::io::Write;
use std::path::Path;
use std::process::Command;

use ferrite::{ChainFiles, chain_files, open_chain_synced, syncer};
use ferrite_media::ckd::Fsync;
use ferrite_media::fba::{Compression, FbaImage, Header};
use scratch::Scratch;

/// Whether the compressed image at `path` has its option "opened" on
/// (byte 3 of the compressed device header, X'80'). Not while it is open
/// for writing on Windows, whose locks keep every other handle from
/// reading it.
fn opened(path: &Path) -> bool {
    std::fs::read(path).unwrap()[512 + 3] & 0x80 != 0
}

/// A new CCKD volume, a 3330, by `ferrite dasd init`.
fn cckd(path: &Path) {
    let out = Command::new(env!("CARGO_BIN_EXE_ferrite"))
        .args(["dasd", "init", path.to_str().unwrap(), "3330"])
        .args(["--volser", "HANDLE"])
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
}

/// A new CFBA image of 1000 blocks, compressed by zlib.
fn cfba(path: &Path) {
    let file = OpenOptions::new()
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
    let mut new = FbaImage::create_compressed(file, header, Compression::Zlib).unwrap();
    new.close().unwrap();
}

/// The refusal of a writer of `base` while drives read it.
fn writer_refused(base: &Path) {
    let e = chain_files(base, None, false).map(|_| ()).unwrap_err();
    assert!(
        e.contains("in use by another process (an exclusive lock wanted)"),
        "{e}"
    );
}

/// A CFBA image with the files of `chain_files(base, Some(template),
/// true)`: the base read, a new shadow file of `template` written.
fn cfba_shadowed(base: &Path, template: &Path) -> FbaImage<std::fs::File> {
    let (files, written) = chain_files(base, Some(template), true).unwrap();
    assert_eq!(written, Some(ferrite::shadow_name(template, 1)));
    let ChainFiles::Shadows { base, shadows, new } = files else {
        panic!("a base and a new shadow file");
    };
    FbaImage::open_with_shadows(base, shadows, new).unwrap()
}

#[test]
fn a_print_file_is_read_while_one_holder_appends() {
    let dir = Scratch::new("handles-print");
    let path = dir.join("prt.txt");
    let mut first = ferrite_media::lock::append(&path).unwrap();
    writeln!(first, "first run").unwrap();
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "first run\n");
    let e = ferrite_media::lock::append(&path).unwrap_err();
    assert!(
        e.contains("in use by another process (an exclusive lock wanted)"),
        "{e}"
    );
    drop(first);
    let mut second = ferrite_media::lock::append(&path).unwrap();
    writeln!(second, "second run").unwrap();
    drop(second);
    let text = std::fs::read_to_string(&path)
        .unwrap()
        .replace("\r\n", "\n");
    assert_eq!(text, "first run\nsecond run\n");
}

#[test]
fn a_written_cckd_is_closed_with_its_syncer() {
    let dir = Scratch::new("handles-cckd");
    for fsync in [Fsync::Never, Fsync::Always] {
        let path = dir.join(format!("vol-{fsync:?}.cckd"));
        cckd(&path);
        let (mut image, written) = open_chain_synced(&path, None, false).unwrap();
        let (written, sync) = written.expect("the volume written");
        assert_eq!(written, path);
        image.set_fsync(fsync, sync);
        let track = image.read_track(0, 1).unwrap();
        image.write_track(0, 1, &track).unwrap();
        image.flush().unwrap();
        if !cfg!(windows) {
            assert!(!opened(&path), "{fsync:?}: closed");
        }
        drop(image);
        assert!(!opened(&path), "{fsync:?}");
    }
}

#[test]
fn a_new_shadow_file_is_closed_with_its_syncer() {
    let dir = Scratch::new("handles-shadow");
    let base = dir.join("vol.cckd");
    let template = dir.join("vol_*.cckd");
    cckd(&base);
    // With readonly: a first shadow file, created, is written.
    let (mut image, written) = open_chain_synced(&base, Some(&template), true).unwrap();
    let (written, sync) = written.expect("a new shadow file");
    assert_eq!(written, ferrite::shadow_name(&template, 1));
    image.set_fsync(Fsync::Always, sync);
    let track = image.read_track(0, 1).unwrap();
    image.write_track(0, 1, &track).unwrap();
    image.flush().unwrap();
    drop(image);
    assert!(!opened(&written));
    assert!(!opened(&base));
}

#[test]
fn a_written_cfba_is_closed_with_its_syncer() {
    let dir = Scratch::new("handles-cfba");
    let path = dir.join("vol.cfba");
    cfba(&path);
    let (files, written) = chain_files(&path, None, false).unwrap();
    let written = written.expect("the image written");
    let sync = syncer(files.written().expect("its file"), &written).unwrap();
    let ChainFiles::One(file) = files else {
        panic!("one file");
    };
    let mut image = FbaImage::open(file, 0, None).unwrap();
    image.set_sync(sync);
    image.write(7, &[0x5A; 512]).unwrap();
    if !cfg!(windows) {
        assert!(opened(&path), "written, not yet closed");
    }
    image.close().unwrap();
    drop(image);
    assert!(!opened(&path), "closed");
}

/// One CCKD base read by two drives in one process, each with shadow
/// files of its own (D133, D228 N6): two handles of the base, each locked
/// shared, both read through while the other holds its lock; a writer of
/// the base refused; the base unchanged.
#[test]
fn one_cckd_base_is_read_by_two_drives() {
    let dir = Scratch::new("handles-base-cckd");
    let base = dir.join("vol.cckd");
    cckd(&base);
    let before = std::fs::read(&base).unwrap();
    let (ta, tb) = (dir.join("a_*.cckd"), dir.join("b_*.cckd"));
    let (mut a, written_a) = open_chain_synced(&base, Some(&ta), true).unwrap();
    let (mut b, written_b) = open_chain_synced(&base, Some(&tb), true).unwrap();
    assert_eq!(written_a.map(|w| w.0), Some(ferrite::shadow_name(&ta, 1)));
    assert_eq!(written_b.map(|w| w.0), Some(ferrite::shadow_name(&tb, 1)));
    writer_refused(&base);
    let track = a.read_track(0, 1).unwrap();
    assert_eq!(b.read_track(0, 1).unwrap(), track);
    // A's write goes to its shadow file (byte 13, R0's first byte of
    // data); B reads a track of the base through its handle after it.
    let mut changed = track.clone();
    changed[13] ^= 0xFF;
    a.write_track(0, 1, &changed).unwrap();
    a.flush().unwrap();
    assert_eq!(a.read_track(0, 1).unwrap(), changed);
    let other = b.read_track(0, 2).unwrap();
    assert_eq!(a.read_track(0, 2).unwrap(), other);
    assert_eq!(b.read_track(0, 1).unwrap(), track);
    drop((a, b));
    assert_eq!(std::fs::read(&base).unwrap(), before);
    assert!(chain_files(&base, None, false).is_ok(), "the locks gone");
}

/// One CCKD image read only by two drives (D141), each with its handle
/// locked shared: both read; a writer is refused.
#[test]
fn a_read_only_cckd_is_read_by_two_drives() {
    let dir = Scratch::new("handles-read-only");
    let base = dir.join("vol.cckd");
    cckd(&base);
    let before = std::fs::read(&base).unwrap();
    let (mut a, written_a) = open_chain_synced(&base, None, true).unwrap();
    let (mut b, written_b) = open_chain_synced(&base, None, true).unwrap();
    assert!(written_a.is_none() && written_b.is_none());
    writer_refused(&base);
    assert_eq!(a.read_track(0, 1).unwrap(), b.read_track(0, 1).unwrap());
    assert_eq!(b.read_track(0, 2).unwrap(), a.read_track(0, 2).unwrap());
    drop((a, b));
    assert_eq!(std::fs::read(&base).unwrap(), before);
}

/// One CFBA base read by two drives in one process, each with shadow
/// files of its own (D140 2b, D228 N6): as for the CCKD, a block of the
/// base read through B's handle after A wrote it to A's shadow file.
#[test]
fn one_cfba_base_is_read_by_two_drives() {
    let dir = Scratch::new("handles-base-cfba");
    let base = dir.join("vol.cfba");
    cfba(&base);
    let (files, _) = chain_files(&base, None, false).unwrap();
    let ChainFiles::One(file) = files else {
        panic!("one file");
    };
    let mut image = FbaImage::open(file, 0, None).unwrap();
    image.write(7, &[0x5A; 512]).unwrap();
    image.close().unwrap();
    drop(image);
    let before = std::fs::read(&base).unwrap();
    let (ta, tb) = (dir.join("a_*.cfba"), dir.join("b_*.cfba"));
    let mut a = cfba_shadowed(&base, &ta);
    let mut b = cfba_shadowed(&base, &tb);
    writer_refused(&base);
    let mut block = [0u8; 512];
    a.read(7, &mut block).unwrap();
    assert_eq!(block, [0x5A; 512]);
    a.write(7, &[0xA5; 512]).unwrap();
    a.read(7, &mut block).unwrap();
    assert_eq!(block, [0xA5; 512]);
    a.close().unwrap();
    b.read(7, &mut block).unwrap();
    assert_eq!(block, [0x5A; 512]);
    b.close().unwrap();
    drop((a, b));
    assert_eq!(std::fs::read(&base).unwrap(), before);
    assert!(chain_files(&base, None, false).is_ok(), "the locks gone");
}
