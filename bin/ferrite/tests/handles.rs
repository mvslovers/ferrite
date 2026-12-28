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
//! - What the operator is told of an image that cannot be synchronized:
//!   before its first write, and of an FBA disk at the end of the run.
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

/// The image of a drive that cannot be synchronized before its first write
/// is written, and the operator is told at once, naming the drive: of a CKD
/// image, and of a CFBA one.
#[test]
fn an_image_that_cannot_be_synchronized_is_told() {
    use ferrite_media::ckd::{CkdImage, Format, Header, SyncFile, Track};
    use ferrite_media::fba;
    use std::io::Cursor;
    let (reports, told) = std::sync::mpsc::channel();
    let sync: SyncFile = std::sync::Arc::new(|| Err(std::io::Error::other("no sync")));
    let told = || {
        let Ok(ferrite_cpc::Input::Unsynced { device, failure }) = told.try_recv() else {
            panic!("not told");
        };
        assert!(told.try_recv().is_err(), "once");
        ferrite::unsynced(device, &failure).to_string()
    };

    let header = Header {
        heads: 30,
        track_size: 19456,
        device_type: 0x50,
        serial: *b"000000000001",
    };
    let (new, zlib) = (Cursor::new(Vec::new()), Compression::Zlib);
    let mut ckd = CkdImage::create_compressed(new, header, 1, Format::Compressed, zlib).unwrap();
    // Closed, as a run finds it: a new one is "opened" from the first.
    ckd.flush().unwrap();
    ferrite::synchronize_ckd(&mut ckd, Fsync::Never, sync.clone(), 0x190, &reports);
    let track = Track::empty(0, 1).to_bytes(19456).unwrap();
    ckd.write_track(0, 1, &track).unwrap();
    let mut other = Track::parse(&track).unwrap();
    other.records[0].data[0] ^= 1;
    ckd.write_track(0, 1, &other.to_bytes(19456).unwrap())
        .unwrap();
    ckd.write_through().unwrap();
    let m = told();
    assert!(
        m.starts_with("FE0508E 190: ") && m.contains("no sync"),
        "{m}"
    );

    let header = fba::Header {
        blocks: 1000,
        device_type: 0x70,
        serial: *b"000000000001",
    };
    let new = Cursor::new(Vec::new());
    let mut cfba = FbaImage::create_compressed(new, header, zlib).unwrap();
    cfba.close().unwrap();
    ferrite::synchronize_fba(&mut cfba, sync, 0x2A0, &reports);
    cfba.write(7, &[0xF1; 512]).unwrap();
    let m = told();
    assert!(
        m.starts_with("FE0508E 2A0: ") && m.contains("no sync"),
        "{m}"
    );
}

/// The file of an FBA disk that cannot be synchronized with the host's disk:
/// nothing is told while the run writes to it and its CPU waits, as it is
/// not tried then, and its commands go on. At the end of the run the
/// operator is told that the synchronization failed, not that changes are
/// lost, and the run fails. Of a plain image, and of a CFBA one, which has
/// FE0508E at its first write.
#[test]
fn an_fba_disk_that_cannot_be_synchronized_at_the_end_is_told() {
    use ferrite_arch_s370::{ChannelType, S370_STANDARD_FACILITIES};
    use ferrite_ccw::{Start, start};
    use ferrite_cpc::{Input, Machine, host_tod};
    use ferrite_devices::fba::{FbaDrive, Model};
    use ferrite_mem::MainStorage;
    use std::io::Cursor;
    let header = Header {
        blocks: 1000,
        device_type: 0x70,
        serial: *b"000000000001",
    };
    let empty = || Cursor::new(Vec::new());
    let plain = Cursor::new(vec![0; 1000 * 512]);
    let plain = FbaImage::open(plain, 0, None).unwrap();
    let mut cfba = FbaImage::create_compressed(empty(), header, Compression::Zlib).unwrap();
    // Closed, as a run finds it.
    cfba.close().unwrap();
    for (mut image, at_first_write) in [(plain, 0), (cfba, 1)] {
        let (reports, received) = std::sync::mpsc::channel();
        let sync = std::sync::Arc::new(|| Err(std::io::Error::other("no sync")));
        ferrite::synchronize_fba(&mut image, sync, 0x2A0, &reports);
        let mem = MainStorage::new(64 * 1024);
        let facilities = S370_STANDARD_FACILITIES;
        let mut m = Machine::new(1, 0, facilities, host_tod(), mem, reports);
        let drive = Box::new(FbaDrive::new(image, Model::A1));
        m.io().attach(0x2A0, ChannelType::BlockMultiplexer, drive);
        // Define Extent of all blocks with writes permitted, Locate to
        // write block 7, Write.
        let program = MainStorage::new(64 * 1024);
        for (at, bytes) in [
            (0x100, &[0x63, 0, 0x02, 0, 0x40, 0, 0, 16][..]),
            (0x108, &[0x43, 0, 0x02, 0x10, 0x40, 0, 0, 8]),
            (0x110, &[0x41, 0, 0x03, 0, 0, 0, 0x02, 0]),
            (0x200, &[0xC0, 0, 0x02, 0, 0, 0, 0, 0]),
            (0x208, &[0, 0, 0, 0, 0, 0, 0x03, 0xE7]),
            (0x210, &[0x01, 0, 0, 1, 0, 0, 0, 7]),
            (0x300, &[0xF1; 512]),
        ] {
            program.write(at, bytes).unwrap();
        }
        for _ in 0..2 {
            let done = m.io().with_device(0x2A0, |d| start(&program, 0x100, d));
            let Some(Start::Completed(c)) = done else {
                panic!("{done:?}");
            };
            assert_eq!(c.unit | c.deferred.map_or(0, |(_, s)| s), 0x0C);
            assert!(m.io().flush_all().is_empty());
        }
        let mut last = Vec::new();
        assert!(ferrite::power_off(
            &mut m,
            &[],
            &[],
            false,
            |message| last.push(message.to_string()),
            |_| ()
        ));
        assert_eq!(last.len(), 1, "{last:?}");
        assert!(
            last[0].starts_with("FE0505E 2A0: ")
                && last[0].contains("could not be synchronized")
                && last[0].contains("no sync")
                && !last[0].contains("lost"),
            "{last:?}"
        );
        let told: Vec<_> = received
            .try_iter()
            .map(|input| match input {
                Input::Unsynced { device, .. } => device,
                _ => panic!("another report"),
            })
            .collect();
        assert_eq!(told, vec![0x2A0; at_first_write]);
    }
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
