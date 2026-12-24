//! Compressed CKD images between Ferrite and Hercules' DASD utilities, run
//! when `FERRITE_HERCULES_BIN` names the directory of `dasdinit`,
//! `dasdcopy`, `dasdcopy64`, `cckdcdsk`, `cckdcdsk64` and `cckdswap`:
//!
//! - images Ferrite writes pass `cckdcdsk` at its highest check level and
//!   convert with `dasdcopy` to uncompressed images of the same tracks;
//! - an image as a run that was killed leaves it, its tracks written
//!   through unpacked and the image not closed, is recovered by
//!   `cckdcdsk` and then reads the same;
//! - an image written while it is synchronized with the host's disk at
//!   every write (`fsync = "always"`, D82), its data placed before its
//!   table entries and its tables at multiples of their entry size, is an
//!   image like any other to them;
//! - images the utilities make, by `dasdcopy` with zlib or bzip2, as
//!   CCKD64, big endian by `cckdswap`, and by `dasdinit -z`, read as the
//!   uncompressed images `dasdcopy` makes of them.

use std::collections::BTreeMap;
use std::fs::{File, OpenOptions};
use std::path::{Path, PathBuf};
use std::process::Command;

use ferrite_media::ckd::{CkdImage, Compression, Format, Header, Record, Track};

const SIZE: usize = 13312;
const CYLINDERS: u16 = 16;

fn bin() -> Option<PathBuf> {
    std::env::var_os("FERRITE_HERCULES_BIN").map(PathBuf::from)
}

/// A fresh directory for the files of a test.
fn directory(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("ferrite-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

/// Runs a utility; it must end with return code 0 and without warnings
/// or errors (but the warning HHC00467W that `dasdcopy` gives for every
/// new CKD volume).
fn run(bin: &Path, tool: &str, args: &[&str], dir: &Path) {
    let out = Command::new(bin.join(tool))
        .args(args)
        .current_dir(dir)
        .output()
        .unwrap_or_else(|e| panic!("{tool}: {e}"));
    let text =
        String::from_utf8_lossy(&out.stdout).to_string() + &String::from_utf8_lossy(&out.stderr);
    let complaint = text.split_whitespace().any(|w| {
        w.len() == 9
            && w.starts_with("HHC")
            && (w.ends_with('W') || w.ends_with('E'))
            && w != "HHC00467W"
    });
    assert!(
        out.status.success() && !complaint,
        "{tool} {args:?}:\n{text}"
    );
}

fn header() -> Header {
    Header {
        heads: 19,
        track_size: SIZE as u32,
        device_type: 0x30,
        serial: *b"000000000001",
    }
}

fn noise(n: usize, seed: u64) -> Vec<u8> {
    let mut x = seed | 1;
    (0..n)
        .map(|_| {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            x as u8
        })
        .collect()
}

fn track(c: u16, h: u16, records: &[(&[u8], Vec<u8>)]) -> Vec<u8> {
    let mut t = Track::empty(c, h);
    for (r, (key, data)) in records.iter().enumerate() {
        t.records.push(Record {
            overflow: false,
            cylinder: c,
            head: h,
            record: r as u8 + 1,
            key: key.to_vec(),
            data: data.clone(),
        });
    }
    t.to_bytes(SIZE).unwrap()
}

/// The tracks written, in order (some twice), and the volume they make.
fn writes() -> Vec<((u16, u16), Vec<u8>)> {
    let mut eof = Track::empty(1, 1);
    eof.records.push(Record {
        overflow: false,
        cylinder: 1,
        head: 1,
        record: 1,
        key: Vec::new(),
        data: Vec::new(),
    });
    vec![
        (
            (0, 0),
            track(0, 0, &[(b"", vec![0x40; 24]), (b"IPL2", noise(144, 1))]),
        ),
        ((0, 5), track(0, 5, &[(b"", vec![1; 100])])),
        (
            (0, 6),
            track(0, 6, &[(b"KEY", noise(3000, 2)), (b"", vec![0; 6000])]),
        ),
        // Track 5 grows: its old space is free, then partly taken.
        (
            (0, 5),
            track(0, 5, &[(b"", vec![2; 9000]), (b"", noise(1000, 3))]),
        ),
        ((0, 7), track(0, 7, &[(b"", vec![3; 50])])),
        ((1, 1), eof.to_bytes(SIZE).unwrap()),
        // A track beyond the first level 2 table, written and emptied.
        ((14, 0), track(14, 0, &[(b"", noise(500, 4))])),
        ((14, 1), track(14, 1, &[(b"", vec![5; 13000])])),
        ((14, 0), Track::empty(14, 0).to_bytes(SIZE).unwrap()),
        ((15, 18), track(15, 18, &[(b"LAST", noise(12000, 5))])),
    ]
}

fn expected() -> BTreeMap<(u16, u16), Track> {
    let mut v = BTreeMap::new();
    for c in 0..CYLINDERS {
        for h in 0..19 {
            v.insert((c, h), Track::empty(c, h));
        }
    }
    v.extend(
        writes()
            .into_iter()
            .map(|(k, t)| (k, Track::parse(&t).unwrap())),
    );
    v
}

/// Checks that two volumes have the same tracks, naming the first that
/// differs.
fn same(what: &str, a: &BTreeMap<(u16, u16), Track>, b: &BTreeMap<(u16, u16), Track>) {
    assert_eq!(a.len(), b.len(), "{what}: the number of tracks");
    for (k, t) in a {
        assert!(
            b[k] == *t,
            "{what}: track {k:?} differs: {} and {} records",
            t.records.len(),
            b[k].records.len()
        );
    }
}

fn open(path: &Path) -> CkdImage<File> {
    let f = OpenOptions::new()
        .read(true)
        .write(true)
        .open(path)
        .unwrap();
    CkdImage::open(f).unwrap()
}

/// All tracks of an image, to the end-of-track marker: `dasdcopy`
/// leaves bytes of earlier tracks after it in the uncompressed images it
/// writes.
fn tracks(path: &Path) -> BTreeMap<(u16, u16), Track> {
    let mut image = open(path);
    let mut v = BTreeMap::new();
    for c in 0..image.cylinders() as u16 {
        for h in 0..19 {
            v.insert(
                (c, h),
                Track::parse(&image.read_track(c, h).unwrap()).unwrap(),
            );
        }
    }
    v
}

#[test]
fn ferrite_writes_hercules_reads() {
    let Some(bin) = bin() else {
        eprintln!("FERRITE_HERCULES_BIN not set: skipped");
        return;
    };
    let dir = directory("cckd-writes");
    for (name, format, compression) in [
        ("zlib", Format::Compressed, Compression::Zlib),
        ("bzip2", Format::Compressed, Compression::Bzip2),
        ("none", Format::Compressed, Compression::None),
        ("zlib64", Format::Compressed64, Compression::Zlib),
    ] {
        let path = dir.join(format!("{name}.cckd"));
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .create_new(true)
            .open(&path)
            .unwrap();
        let mut image =
            CkdImage::create_compressed(file, header(), u32::from(CYLINDERS), format, compression)
                .unwrap();
        for ((c, h), t) in writes() {
            image.write_track(c, h, &t).unwrap();
        }
        drop(image);
        // Opened and written to again.
        let mut image = open(&path);
        image
            .write_track(0, 7, &track(0, 7, &[(b"", vec![6; 70])]))
            .unwrap();
        image.write_track(0, 7, &writes()[4].1).unwrap();
        drop(image);
        let (check, copy) = match format {
            Format::Compressed64 => ("cckdcdsk64", "dasdcopy64"),
            _ => ("cckdcdsk", "dasdcopy"),
        };
        let file = path.file_name().unwrap().to_str().unwrap();
        run(&bin, check, &["-ro", "-3", file], &dir);
        let plain = format!("{name}.ckd");
        run(&bin, copy, &["-q", "-o", "CKD", file, &plain], &dir);
        same(name, &tracks(&dir.join(&plain)), &expected());
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn hercules_writes_ferrite_reads() {
    let Some(bin) = bin() else {
        eprintln!("FERRITE_HERCULES_BIN not set: skipped");
        return;
    };
    let dir = directory("cckd-reads");
    let plain = dir.join("volume.ckd");
    let mut image = CkdImage::create(
        OpenOptions::new()
            .read(true)
            .write(true)
            .create_new(true)
            .open(&plain)
            .unwrap(),
        header(),
        CYLINDERS,
    )
    .unwrap();
    for ((c, h), t) in writes() {
        image.write_track(c, h, &t).unwrap();
    }
    drop(image);
    let want = expected();
    for (name, tool, args) in [
        ("zlib", "dasdcopy", &["-z", "-o", "CCKD"][..]),
        ("bzip2", "dasdcopy", &["-bz2", "-o", "CCKD"][..]),
        ("zlib64", "dasdcopy64", &["-z", "-o", "CCKD64"][..]),
    ] {
        let out = format!("{name}.cckd");
        let mut a = vec!["-q"];
        a.extend_from_slice(args);
        a.extend_from_slice(&["volume.ckd", &out]);
        run(&bin, tool, &a, &dir);
        let image = open(&dir.join(&out));
        assert_eq!(image.format() == Format::Compressed64, name == "zlib64");
        drop(image);
        same(name, &tracks(&dir.join(&out)), &want);
    }
    // Big endian.
    run(&bin, "cckdswap", &["zlib.cckd"], &dir);
    let swapped = std::fs::read(dir.join("zlib.cckd")).unwrap();
    assert_eq!(swapped[512 + 3] & 0x02, 0x02);
    same("big endian", &tracks(&dir.join("zlib.cckd")), &want);
    // dasdinit's images: null tracks of format 0 in the level 2 table,
    // the header's format 1 without one.
    run(
        &bin,
        "dasdinit",
        &["-z", "-r", "raw.cckd", "3330", "15"],
        &dir,
    );
    run(
        &bin,
        "dasdcopy",
        &["-q", "-o", "CKD", "raw.cckd", "raw.ckd"],
        &dir,
    );
    same(
        "raw",
        &tracks(&dir.join("raw.cckd")),
        &tracks(&dir.join("raw.ckd")),
    );
    run(
        &bin,
        "dasdinit",
        &["-z", "init.cckd", "3330", "VOL001", "15"],
        &dir,
    );
    run(
        &bin,
        "dasdcopy",
        &["-q", "-o", "CKD", "init.cckd", "init.ckd"],
        &dir,
    );
    same(
        "init",
        &tracks(&dir.join("init.cckd")),
        &tracks(&dir.join("init.ckd")),
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// An image as a run that was killed leaves it (D81): every track a
/// program wrote is in the file, unpacked, and the image is not closed
/// (its option "opened" on, its free space not written). Ferrite opens
/// it and reads what was written. Hercules' `cckdcdsk` recovers it as an
/// image that was not closed; then it passes the check, and `dasdcopy`
/// reads the same tracks.
#[test]
fn what_a_killed_run_left_is_read() {
    let Some(bin) = bin() else {
        eprintln!("FERRITE_HERCULES_BIN not set: skipped");
        return;
    };
    let dir = directory("cckd-killed");
    for (name, format) in [
        ("zlib", Format::Compressed),
        ("zlib64", Format::Compressed64),
    ] {
        let path = dir.join(format!("{name}.cckd"));
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .create_new(true)
            .open(&path)
            .unwrap();
        let mut image = CkdImage::create_compressed(
            file,
            header(),
            u32::from(CYLINDERS),
            format,
            Compression::Zlib,
        )
        .unwrap();
        image.flush().unwrap();
        for ((c, h), t) in writes() {
            image.write_track(c, h, &t).unwrap();
            image.write_through().unwrap();
        }
        // The file as it is now is what a kill would leave.
        let ours = dir.join(format!("{name}-ferrite.cckd"));
        let theirs = format!("{name}-hercules.cckd");
        std::fs::copy(&path, &ours).unwrap();
        std::fs::copy(&path, dir.join(&theirs)).unwrap();
        drop(image);
        assert!(open(&ours).not_closed(), "{name}: not closed");
        same(name, &tracks(&ours), &expected());
        let (check, copy) = match format {
            Format::Compressed64 => ("cckdcdsk64", "dasdcopy64"),
            _ => ("cckdcdsk", "dasdcopy"),
        };
        // The recovery of an image not closed is forced (`-f`); it reports
        // what it finds, the free space, which only a close writes.
        let recovered = Command::new(bin.join(check))
            .args(["-f", "-3", &theirs])
            .current_dir(&dir)
            .output()
            .unwrap();
        assert!(
            recovered.status.code().is_some(),
            "{check}: {}",
            String::from_utf8_lossy(&recovered.stdout)
        );
        run(&bin, check, &["-ro", "-3", &theirs], &dir);
        let plain = format!("{name}.ckd");
        run(&bin, copy, &["-q", "-o", "CKD", &theirs, &plain], &dir);
        same(name, &tracks(&dir.join(&plain)), &expected());
        // Ferrite's own repair of it packs those tracks and closes the
        // image: one like any other for the utilities.
        {
            let file = OpenOptions::new()
                .read(true)
                .write(true)
                .open(&ours)
                .unwrap();
            let mut image = CkdImage::open(file).unwrap();
            assert!(image.pack_unpacked().unwrap() > 0, "{name}");
            image.repair().unwrap();
        }
        let ours_name = format!("{name}-ferrite.cckd");
        run(&bin, check, &["-ro", "-3", &ours_name], &dir);
        let repaired = format!("{name}-repaired.ckd");
        run(
            &bin,
            copy,
            &["-q", "-o", "CKD", &ours_name, &repaired],
            &dir,
        );
        same(name, &tracks(&dir.join(&repaired)), &expected());
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// An image written while it is synchronized with the host's disk (D82):
/// each track's data go to new space before its entry is set (with every
/// write, or when packed), a new table before its level 1 entry, the
/// tables at multiples of their entry size, and the space given up is
/// free only after a synchronization. Closed, it is an image like any
/// other for Hercules' utilities, as is one written without the setting
/// in the same way: space given up and used again.
#[test]
fn a_synchronized_image_for_hercules() {
    use ferrite_media::ckd::Fsync;
    let Some(bin) = bin() else {
        eprintln!("FERRITE_HERCULES_BIN not set: skipped");
        return;
    };
    let dir = directory("cckd-fsync");
    let hour = std::time::Duration::from_secs(3600);
    for (name, format, fsync) in [
        ("always", Format::Compressed, Some(Fsync::Always)),
        ("always64", Format::Compressed64, Some(Fsync::Always)),
        ("within", Format::Compressed, Some(Fsync::Within(hour))),
        ("within64", Format::Compressed64, Some(Fsync::Within(hour))),
        ("never64", Format::Compressed64, None),
    ] {
        let file_name = format!("{name}.cckd");
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .create_new(true)
            .open(dir.join(&file_name))
            .unwrap();
        let handle = file.try_clone().unwrap();
        let mut image = CkdImage::create_compressed(
            file,
            header(),
            u32::from(CYLINDERS),
            format,
            Compression::Zlib,
        )
        .unwrap();
        image.flush().unwrap();
        if let Some(fsync) = fsync {
            image.set_fsync(fsync, std::sync::Arc::new(move || handle.sync_data()));
        }
        // Each track twice, so that space is given up and used again,
        // and packed in between.
        for round in 0..2 {
            for ((c, h), t) in writes() {
                image.write_track(c, h, &t).unwrap();
                image.write_through().unwrap();
            }
            if round == 0 {
                image.write_back(None).unwrap();
            }
        }
        image.flush().unwrap();
        drop(image);
        same(name, &tracks(&dir.join(&file_name)), &expected());
        let (check, copy) = match format {
            Format::Compressed64 => ("cckdcdsk64", "dasdcopy64"),
            _ => ("cckdcdsk", "dasdcopy"),
        };
        run(&bin, check, &["-ro", "-3", &file_name], &dir);
        let plain = format!("{name}.ckd");
        run(&bin, copy, &["-q", "-o", "CKD", &file_name, &plain], &dir);
        same(name, &tracks(&dir.join(&plain)), &expected());
    }
    let _ = std::fs::remove_dir_all(&dir);
}
