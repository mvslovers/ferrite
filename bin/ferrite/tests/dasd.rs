//! `ferrite dasd`: new volumes of each device type with their label and
//! VTOC, copies between the image formats, and the checks; with
//! `FERRITE_HERCULES_BIN` set, Hercules' `cckdcdsk` and `dasdls` read the
//! volumes too.

#[path = "common/scratch.rs"]
mod scratch;

use scratch::Scratch;
use std::fs::File;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Mutex, MutexGuard};

use ferrite::dasd::{check_image, command, device_type};
use ferrite_media::ckd::{CkdImage, Format, Track};
use ferrite_media::ebcdic;

/// One test at a time: a test that runs `ferrite dasd` in this process
/// holds the lock of an image (D60), and a child another test starts in
/// that moment keeps a copy of the open file, with its lock, until its
/// exec; a check or copy of that image then finds it in use.
fn serial() -> MutexGuard<'static, ()> {
    static SERIAL: Mutex<()> = Mutex::new(());
    SERIAL.lock().unwrap_or_else(|e| e.into_inner())
}

fn directory(name: &str) -> Scratch {
    Scratch::new(name)
}

fn run(args: &[&str]) {
    let args: Vec<String> = args.iter().map(|a| a.to_string()).collect();
    let code = command(&args).unwrap_or_else(|e| panic!("{args:?}: {e}"));
    assert_eq!(
        format!("{code:?}"),
        format!("{:?}", std::process::ExitCode::SUCCESS)
    );
}

fn open(path: &Path) -> CkdImage<File> {
    CkdImage::open(File::open(path).unwrap()).unwrap()
}

fn track(image: &mut CkdImage<File>, c: u16, h: u16) -> Track {
    Track::parse(&image.read_track(c, h).unwrap()).unwrap()
}

#[test]
fn new_volumes() {
    let _serial = serial();
    let dir = directory("dasd-init");
    for (name, dscbs, blocks) in [
        // The 2314: as in the format-4 DSCB of MVS/CE's SORTW1.
        ("2314", 25, 17),
        ("3330", 39, 28),
        ("3330-11", 39, 28),
        // The 3340: as MVS 3.8 wrote them on TK4-'s page volumes (D132).
        ("3340-35", 22, 16),
        ("3340-70", 22, 16),
        ("3350", 47, 36),
        // The 3375: as on TK4-'s volumes (D134).
        ("3375", 51, 43),
        ("3380", 53, 46),
        ("3390", 50, 45),
    ] {
        let t = device_type(name).unwrap();
        let path = dir.join(format!("{name}.cckd"));
        let file = path.to_str().unwrap();
        run(&["init", file, name, "--volser", "vol1"]);
        let mut image = open(&path);
        assert_eq!(image.format(), Format::Compressed);
        assert_eq!(image.cylinders(), u32::from(t.geometry.cylinders));
        let f = check_image(&mut image);
        assert!(f.errors.is_empty(), "{name}: {:?}", f.errors);
        // Cylinder 0, head 0: R0, IPL1, IPL2, VOL1.
        let labels = track(&mut image, 0, 0);
        let keys: Vec<String> = labels.records[1..]
            .iter()
            .map(|r| ebcdic::decode(&r.key))
            .collect();
        assert_eq!(keys, ["IPL1", "IPL2", "VOL1"], "{name}");
        let vol1 = &labels.records[3].data;
        assert_eq!(ebcdic::decode(&vol1[..11]), "VOL1VOL1  0", "{name}");
        assert_eq!(vol1[11..16], [0, 0, 0, 1, 1]);
        assert!(vol1[16..].iter().all(|&b| b == 0x40));
        // The IPL record: a disabled wait, and a no-operation that ends
        // the IPL.
        assert_eq!(
            labels.records[1].data[..16],
            [0, 2, 0, 0, 0, 0, 0, 0, 3, 0, 0, 0, 0, 0, 0, 1]
        );
        // The VTOC: F4, F5 and F0 on cylinder 0, head 1.
        let vtoc = track(&mut image, 0, 1);
        assert_eq!(vtoc.records.len(), 1 + dscbs, "{name}");
        let f4 = &vtoc.records[1];
        assert_eq!(f4.key, [0x04; 44]);
        let d = &f4.data;
        assert_eq!(d[0], 0xF4);
        assert_eq!(u16::from_be_bytes([d[6], d[7]]) as usize, dscbs - 2);
        let heads = t.geometry.heads;
        let primary = t.geometry.cylinders - t.alternates;
        assert_eq!(
            d[8..12],
            [(primary >> 8) as u8, primary as u8, 0, 0],
            "{name}"
        );
        assert_eq!(u16::from_be_bytes([d[12], d[13]]), t.alternates * heads);
        assert_eq!(d[18..30], t.devtype, "{name}");
        assert_eq!((d[30], d[31]), (dscbs as u8, blocks), "{name}");
        // A 3340-70's device fields as MVS 3.8 wrote them on TK4-'s page
        // volumes, PAGE00 to PAGE22 (D132): DS4DEVSZ to DS4DEVDB, the
        // first alternate track and the alternate tracks.
        if name == "3340-70" {
            assert_eq!(
                d[18..32],
                [
                    0x02, 0xBA, 0x00, 0x0C, 0x21, 0x57, 0xF2, 0xF2, 0x4B, 0x01, 0x02, 0x00, 0x16,
                    0x10
                ]
            );
            assert_eq!(d[8..14], [0x02, 0xB8, 0, 0, 0, 24]);
        }
        // A 3340-35's: DEVTYPE as GC28-3830-4 p. 109 prints it, its
        // DS4DEVFG (X'00') unconfirmed by a volume of MVS's (D132).
        if name == "3340-35" {
            assert_eq!(
                d[18..32],
                [
                    0x01, 0x5D, 0x00, 0x0C, 0x21, 0x57, 0xF2, 0xF2, 0x4B, 0x00, 0x02, 0x00, 0x16,
                    0x10
                ]
            );
            assert_eq!(d[8..14], [0x01, 0x5C, 0, 0, 0, 12]);
        }
        // A 3375's: DEVTYPE as GC28-3830-4 p. 109 prints it with the full
        // size of 960 cylinders, the alternate cylinder 959 (D134).
        if name == "3375" {
            assert_eq!(
                d[18..32],
                [
                    0x03, 0xC0, 0x00, 0x0C, 0x8C, 0xA0, 0x00, 0xE0, 0x20, 0x10, 0x00, 0xBF, 0x33,
                    0x2B
                ]
            );
            assert_eq!(d[8..14], [0x03, 0xBF, 0, 0, 0, 12]);
        }
        assert_eq!(d[61..71], [1, 0, 0, 0, 0, 1, 0, 0, 0, 1]);
        // The free space: from track 2 to the end of the primary
        // cylinders.
        let f5 = &vtoc.records[2];
        assert_eq!(f5.key[..4], [5; 4]);
        assert_eq!(f5.data[0], 0xF5);
        let free = u32::from(primary) * u32::from(heads) - 2;
        let full = (free / u32::from(heads)) as u16;
        assert_eq!(
            f5.key[4..9],
            [
                0,
                2,
                (full >> 8) as u8,
                full as u8,
                (free % u32::from(heads)) as u8
            ],
            "{name}"
        );
        assert!(
            vtoc.records[3..]
                .iter()
                .all(|r| r.key == [0; 44] && r.data == [0; 96])
        );
        // The other tracks are empty.
        assert_eq!(track(&mut image, 0, 2), Track::empty(0, 2));
        assert_eq!(track(&mut image, 1, 0), Track::empty(1, 0));
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn small_volumes_and_options() {
    let _serial = serial();
    let dir = directory("dasd-small");
    let plain = dir.join("small.ckd");
    let p = plain.to_str().unwrap();
    run(&[
        "init", p, "3380", "20", "--volser", "SMALL", "--vtoc", "5", "--format", "ckd",
    ]);
    let mut image = open(&plain);
    assert_eq!((image.format(), image.cylinders()), (Format::Plain, 20));
    assert!(check_image(&mut image).errors.is_empty());
    let f4 = track(&mut image, 0, 1).records[1].data.clone();
    // No alternates on a volume of another size; its cylinders in
    // DS4DEVSZ; the VTOC over five tracks.
    assert_eq!(f4[8..14], [0; 6]);
    assert_eq!(f4[18..20], [0, 20]);
    assert_eq!(u16::from_be_bytes([f4[6], f4[7]]), 5 * 53 - 2);
    assert_eq!(f4[61..71], [1, 0, 0, 0, 0, 1, 0, 0, 0, 5]);
    // Errors: a bad volume serial, a VTOC too large, an existing file.
    for args in [
        vec!["init", "x.ckd", "3380", "--volser", "TOOLONG"],
        vec!["init", "x.ckd", "3380", "1", "--vtoc", "15"],
        vec!["init", p, "3380"],
        vec!["init", "x.ckd", "3311"],
    ] {
        let args: Vec<String> = args.iter().map(|a| a.to_string()).collect();
        assert!(command(&args).is_err(), "{args:?}");
    }
    // A 3344's volume with its CE and SA cylinders, 704 (D207): a
    // 3340-70's tracks.
    let ce = dir.join("ce.cckd");
    run(&["init", ce.to_str().unwrap(), "3340-70", "704", "--raw"]);
    let notes = check_image(&mut open(&ce)).notes;
    assert!(
        notes[0].contains("image of a 3340-70, 704 cylinders"),
        "{notes:?}"
    );
    // A volume without a label.
    let raw = dir.join("raw.cckd");
    run(&["init", raw.to_str().unwrap(), "3330", "--raw"]);
    let mut image = open(&raw);
    assert_eq!(track(&mut image, 0, 0), Track::empty(0, 0));
    assert!(
        check_image(&mut image)
            .notes
            .iter()
            .any(|n| n == "no volume label")
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn copies_between_formats() {
    let _serial = serial();
    let dir = directory("dasd-copy");
    let first = dir.join("a.cckd");
    run(&["init", first.to_str().unwrap(), "3350", "--volser", "COPY"]);
    let mut previous = first.clone();
    for (name, format, compress) in [
        ("b.ckd", "ckd", "none"),
        ("c.cckd64", "cckd64", "bzip2"),
        ("d.cckd", "cckd", "none"),
    ] {
        let next = dir.join(name);
        run(&[
            "copy",
            previous.to_str().unwrap(),
            next.to_str().unwrap(),
            "--format",
            format,
            "--compress",
            compress,
        ]);
        previous = next;
    }
    let (mut a, mut d) = (open(&first), open(&previous));
    for c in [0, 1, 559] {
        for h in [0, 1, 2, 29] {
            assert_eq!(track(&mut a, c, h), track(&mut d, c, h), "{c}/{h}");
        }
    }
    assert!(check_image(&mut d).errors.is_empty());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn hercules_reads_the_volumes() {
    let _serial = serial();
    let Some(bin) = std::env::var_os("FERRITE_HERCULES_BIN").map(PathBuf::from) else {
        eprintln!("FERRITE_HERCULES_BIN not set: skipped");
        return;
    };
    let dir = directory("dasd-hercules");
    for name in ["2314", "3330", "3350", "3375", "3380", "3390"] {
        let file = format!("{name}.cckd");
        run(&[
            "init",
            dir.join(&file).to_str().unwrap(),
            name,
            "--volser",
            "HERC",
        ]);
        let check = Command::new(bin.join("cckdcdsk"))
            .args(["-ro", "-3", &file])
            .current_dir(&dir)
            .output()
            .unwrap();
        let text = String::from_utf8_lossy(&check.stdout).to_string()
            + &String::from_utf8_lossy(&check.stderr);
        assert!(
            check.status.success() && text.contains("rc=0"),
            "{name}: {text}"
        );
        let list = Command::new(bin.join("dasdls"))
            .arg(&file)
            .current_dir(&dir)
            .output()
            .unwrap();
        let text = String::from_utf8_lossy(&list.stdout).to_string();
        assert!(
            list.status.success() && text.contains("VOLSER:  HERC"),
            "{name}: {text}"
        );
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// `ferrite` itself with `args`: its exit code and standard output.
fn ferrite(args: &[&str]) -> (i32, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_ferrite"))
        .args(args)
        .output()
        .unwrap();
    (
        out.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&out.stdout).to_string(),
    )
}

/// Sets or clears the option "opened" of a CCKD image (byte 3 of the
/// compressed device header, X'80').
fn opened(path: &Path, on: bool) {
    let mut b = std::fs::read(path).unwrap();
    b[512 + 3] = if on {
        b[512 + 3] | 0x80
    } else {
        b[512 + 3] & !0x80
    };
    std::fs::write(path, b).unwrap();
}

fn is_opened(path: &Path) -> bool {
    std::fs::read(path).unwrap()[512 + 3] & 0x80 != 0
}

#[test]
fn an_image_not_closed_is_a_warning_and_repaired() {
    let _serial = serial();
    let dir = directory("dasd-opened");
    let file = dir.join("vol.cckd");
    let path = file.to_str().unwrap();
    // By the binary: a file this process locked could stay locked for a
    // moment in a child another test is spawning (fork before exec).
    assert_eq!(
        ferrite(&["dasd", "init", path, "3330", "--volser", "OPENED"]).0,
        0
    );
    assert_eq!(ferrite(&["dasd", "check", path]).0, 0);
    // The option "opened" on: a warning, exit code 4.
    opened(&file, true);
    let (rc, out) = ferrite(&["dasd", "check", path]);
    assert_eq!(rc, 4, "{out}");
    assert!(out.contains("warning: not closed cleanly"), "{out}");
    assert!(is_opened(&file));
    // --repair: written, the option off, clean again.
    let (rc, out) = ferrite(&["dasd", "check", path, "--repair"]);
    assert_eq!(rc, 0, "{out}");
    assert!(
        out.contains("repaired: the free space and the header are written"),
        "{out}"
    );
    assert!(!is_opened(&file));
    assert_eq!(ferrite(&["dasd", "check", path]).0, 0);
    let (rc, out) = ferrite(&["dasd", "check", path, "--repair"]);
    assert_eq!(rc, 0, "{out}");
    assert!(out.contains("nothing to repair"), "{out}");
    // -f is not an option any more.
    assert_ne!(ferrite(&["dasd", "check", path, "--repair", "-f"]).0, 0);
    if let Some(bin) = std::env::var_os("FERRITE_HERCULES_BIN").map(PathBuf::from) {
        let check = Command::new(bin.join("cckdcdsk"))
            .args(["-ro", "-3", "vol.cckd"])
            .current_dir(&dir)
            .output()
            .unwrap();
        let text = String::from_utf8_lossy(&check.stdout).to_string()
            + &String::from_utf8_lossy(&check.stderr);
        assert!(check.status.success() && text.contains("rc=0"), "{text}");
    }
    // Errors as well: exit code 8, and --repair leaves the image alone.
    {
        let f = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(&file)
            .unwrap();
        let mut image = CkdImage::open(f).unwrap();
        // Track 0/2's image written at 0/1: a track of another address.
        let other = image.read_track(0, 2).unwrap();
        image.write_track(0, 1, &other).unwrap();
        image.flush().unwrap();
    }
    opened(&file, true);
    let (rc, out) = ferrite(&["dasd", "check", path, "--repair"]);
    assert_eq!(rc, 8, "{out}");
    assert!(
        out.contains("not repaired: the check found errors"),
        "{out}"
    );
    assert!(is_opened(&file));
    let _ = std::fs::remove_dir_all(&dir);
}

/// A volume with a label and no VTOC, as Hercules' `dasdinit` leaves it:
/// a warning, and `--repair` closes the image. The same where a track
/// holds data, or where the VTOC's track holds something else, is an
/// error: a VTOC was there.
#[test]
fn a_volume_without_a_vtoc_yet_is_a_warning() {
    let _serial = serial();
    let dir = directory("dasd-no-vtoc");
    let file = dir.join("vol.cckd");
    let path = file.to_str().unwrap();
    // The records of a track, less those of `init`: (record, key, data).
    let write = |c: u16, h: u16, records: &[(u8, usize, usize)]| {
        let f = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(&file)
            .unwrap();
        let mut image = CkdImage::open(f).unwrap();
        let mut track = Track::empty(c, h);
        for &(record, key, data) in records {
            track.records.push(ferrite_media::ckd::Record {
                overflow: false,
                cylinder: c,
                head: h,
                record,
                key: vec![0x04; key],
                data: vec![0xC1; data],
            });
        }
        let size = image.header().track_size as usize;
        image
            .write_track(c, h, &track.to_bytes(size).unwrap())
            .unwrap();
        image.flush().unwrap();
    };
    assert_eq!(
        ferrite(&["dasd", "init", path, "3350", "--volser", "FRESH1"]).0,
        0
    );
    let missing = "VTOC: no record 1 on track 0/1";
    write(0, 1, &[]);
    // A null track of dasdinit: an end of file, no data.
    write(5, 3, &[(1, 0, 0)]);
    opened(&file, true);
    let (rc, out) = ferrite(&["dasd", "check", path]);
    assert_eq!(rc, 4, "{out}");
    assert!(
        out.contains(&format!("warning: {missing}: the volume is empty")),
        "{out}"
    );
    let (rc, out) = ferrite(&["dasd", "check", path, "--repair"]);
    assert!(out.contains("repaired:"), "{rc}: {out}");
    assert!(!is_opened(&file));
    // A track with data: the VTOC is lost.
    write(5, 3, &[(1, 0, 80)]);
    let (rc, out) = ferrite(&["dasd", "check", path]);
    assert_eq!(rc, 8, "{out}");
    assert!(
        out.contains(&format!(
            "error: {missing}, which is empty, though track 5/3 holds data"
        )),
        "{out}"
    );
    // Something else on the VTOC's track.
    write(5, 3, &[]);
    write(0, 1, &[(2, 44, 96)]);
    let (rc, out) = ferrite(&["dasd", "check", path]);
    assert_eq!(rc, 8, "{out}");
    assert!(out.contains(&format!("error: {missing}\n")), "{out}");
    // dasdinit's own.
    if let Some(bin) = std::env::var_os("FERRITE_HERCULES_BIN").map(PathBuf::from) {
        for name in [
            "2311", "2314", "3330", "3340", "3350", "3375", "3380", "3390",
        ] {
            for z in [true, false] {
                let file = format!("h{name}{z}");
                let mut c = Command::new(bin.join("dasdinit"));
                if z {
                    c.arg("-z");
                }
                // Five cylinders.
                c.args([&file, name, "HERC01", "5"]);
                assert!(c.current_dir(&dir).output().unwrap().status.success());
                let file = dir.join(file);
                let (rc, out) = ferrite(&["dasd", "check", file.to_str().unwrap()]);
                assert_eq!(rc, 4, "{name}: {out}");
                assert!(!out.contains("error"), "{name}: {out}");
            }
        }
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// An image that was not closed and has a track whose image is not all
/// in the file, as a failure of the host can leave it (D82): the check
/// names the track as an error, and the other tracks are checked.
#[test]
fn check_names_a_track_whose_data_are_lost() {
    let _serial = serial();
    let dir = directory("dasd-lost");
    let file = dir.join("vol.cckd");
    let path = file.to_str().unwrap();
    assert_eq!(
        ferrite(&["dasd", "init", path, "3330", "--volser", "LOST01"]).0,
        0
    );
    let left = dir.join("left.cckd");
    {
        let f = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(&file)
            .unwrap();
        let mut image = CkdImage::open(f).unwrap();
        let mut track = Track::parse(&image.read_track(2, 3).unwrap()).unwrap();
        track.records.push(ferrite_media::ckd::Record {
            overflow: false,
            cylinder: 2,
            head: 3,
            record: 1,
            key: Vec::new(),
            data: (0..2000u32).map(|n| (n * 7) as u8).collect(),
        });
        let size = image.header().track_size as usize;
        image
            .write_track(2, 3, &track.to_bytes(size).unwrap())
            .unwrap();
        image.write_through().unwrap();
        // The file as it is now, not closed, less the end of the track's
        // image, which is the last thing in it.
        let bytes = std::fs::read(&file).unwrap();
        std::fs::write(&left, &bytes[..bytes.len() - 100]).unwrap();
    }
    let (rc, out) = ferrite(&["dasd", "check", left.to_str().unwrap()]);
    assert_eq!(rc, 8, "{out}");
    assert!(
        out.contains("track 2/3:") && out.contains("is damaged"),
        "{out}"
    );
    assert!(out.contains("warning: not closed cleanly"), "{out}");
    assert_eq!(out.matches("error:").count(), 1, "{out}");
    let _ = std::fs::remove_dir_all(&dir);
}

/// The names of shadow files by Hercules' template (D133): the
/// character before the last `.` of the file name, or its last one.
#[test]
fn shadow_file_names() {
    // As paths, not as text: Windows joins the name to its directory by `\`.
    let named = |t: &str, n, name: &str| {
        assert_eq!(ferrite::shadow_name(Path::new(t), n), Path::new(name));
    };
    named(
        "disks/shadows/vm50-1_*.shadow",
        1,
        "disks/shadows/vm50-1_1.shadow",
    );
    named("shadow/hasp00_1.152", 1, "shadow/hasp00_1.152");
    named("shadow/hasp00_1.152", 2, "shadow/hasp00_2.152");
    named(
        "AAAAAA_Shadow_0.model-x.ext",
        1,
        "AAAAAA_Shadow_0.model-1.ext",
    );
    named(
        "BBBBBB.model-x_Shadow_0.ext",
        1,
        "BBBBBB.model-x_Shadow_1.ext",
    );
    named("dir.d/nodot_*", 8, "dir.d/nodot_8");
}

/// Which file of a chain is written (D133): the base while it has no
/// shadow and may be written; a new shadow if the highest file is
/// read-only (its permissions, or the base with `readonly`); never a
/// ninth; `readonly` without a template the base alone, read only
/// (D141).
#[test]
fn which_file_of_a_chain_is_written() {
    let _serial = serial();
    let dir = directory("dasd-shadow");
    let base = dir.join("vol.cckd");
    let template = dir.join("vol_*.cckd");
    let file = base.to_str().unwrap();
    run(&["init", file, "3350", "--volser", "SHADOW"]);
    let shadow = |n| ferrite::shadow_name(&template, n);
    let written = |readonly| {
        let (image, written) = ferrite::open_chain(&base, Some(&template), readonly).unwrap();
        drop(image);
        written.expect("a file written with shadow files")
    };
    let read_only = |p: &Path| {
        let mut perm = std::fs::metadata(p).unwrap().permissions();
        perm.set_readonly(true);
        std::fs::set_permissions(p, perm).unwrap();
    };
    // The base, writable, no shadow yet: Hercules writes the base.
    assert_eq!(written(false), base);
    // With readonly: a first shadow.
    assert_eq!(written(true), shadow(1));
    // A writable shadow is written, with readonly or not.
    assert_eq!(written(true), shadow(1));
    assert_eq!(written(false), shadow(1));
    // A read-only one: a second.
    read_only(&shadow(1));
    assert_eq!(written(false), shadow(2));
    for n in 2..=8 {
        if n > 2 {
            assert_eq!(written(false), shadow(n));
        }
        read_only(&shadow(n));
    }
    let e = ferrite::open_chain(&base, Some(&template), false).unwrap_err();
    assert!(e.contains("there may be no ninth"), "{e}");
    // `readonly` without shadow files: the base read only, nothing
    // written (D141).
    let (image, written) = ferrite::open_chain(&base, None, true).unwrap();
    assert!(written.is_none());
    drop(image);
    // The chain checks, and merges into one image.
    // The shadow file written was not closed: `--repair`, which takes
    // neither the chain nor the shadow file, is not advised, and fails.
    let in_chain = [
        "dasd",
        "check",
        file,
        "--shadow",
        template.to_str().unwrap(),
    ];
    let alone = shadow(8);
    let alone = alone.to_str().unwrap();
    let mut perm = std::fs::metadata(alone).unwrap().permissions();
    #[allow(clippy::permissions_set_readonly_false)]
    perm.set_readonly(false);
    std::fs::set_permissions(alone, perm).unwrap();
    opened(Path::new(alone), true);
    let (rc, text) = ferrite(&in_chain);
    assert_eq!(rc, 4, "{text}");
    assert!(
        text.contains("warning: not closed cleanly")
            && text.contains("the next run of the CPC writes")
            && !text.contains("--repair"),
        "{text}"
    );
    assert_eq!(ferrite(&[&in_chain[..], &["--repair"]].concat()).0, 1);
    let (rc, text) = ferrite(&["dasd", "check", alone, "--repair"]);
    assert_eq!((rc, text.as_str()), (1, ""));
    assert!(is_opened(Path::new(alone)));
    assert_eq!(ferrite(&["dasd", "check", alone]).0, 0);
    opened(Path::new(alone), false);
    read_only(Path::new(alone));
    let out = Command::new(env!("CARGO_BIN_EXE_ferrite"))
        .args([
            "dasd",
            "check",
            file,
            "--shadow",
            template.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(out.status.success(), "{text}");
    assert!(text.contains("with 8 shadow files"), "{text}");
    let merged = dir.join("merged.cckd");
    run(&[
        "copy",
        file,
        merged.to_str().unwrap(),
        "--shadow",
        template.to_str().unwrap(),
    ]);
    let mut image = open(&merged);
    let f = check_image(&mut image);
    assert!(f.errors.is_empty(), "{:?}", f.errors);
    for n in 1..=8 {
        let mut perm = std::fs::metadata(shadow(n)).unwrap().permissions();
        #[allow(clippy::permissions_set_readonly_false)]
        perm.set_readonly(false);
        std::fs::set_permissions(shadow(n), perm).unwrap();
    }
}

/// The sidecar of the home address flags through a chain of shadow files
/// (D199 Q1, A1, N1, N2): read from the highest layer that has one, else
/// the base's; written beside the file written, empty while a lower layer
/// has one; a sidecar of a shadow file that is not there is refused; `dasd
/// copy` takes the flags along, `dasd check` checks them, and `init` and
/// `copy` refuse a target with a sidecar.
#[test]
fn the_sidecar_through_a_chain() {
    use ferrite_devices::dasd::medium::{self, Flags, Kind};
    let _serial = serial();
    let dir = directory("dasd-sidecar");
    let base = dir.join("vol.cckd");
    let template = dir.join("vol_*.cckd");
    let file = base.to_str().unwrap();
    let shadow = |n| ferrite::shadow_name(&template, n);
    run(&["init", file, "3350", "--volser", "FLAGS"]);
    let text = "version = 1\ntracks = [ { cylinder = 1, head = 2, flag = \"10\" } ]\n";
    std::fs::write(medium::sidecar_of(&base), text).unwrap();
    let medium = |readonly| {
        let plan = ferrite::chain_plan(&base, Some(&template), readonly).unwrap();
        ferrite::disk_medium(Some(&template), &plan, false, Kind::Ckd)
    };
    // The base written: its sidecar read and written, no lower one.
    let (m, read) = medium(false).unwrap();
    assert_eq!(read, Some(medium::sidecar_of(&base)));
    assert_eq!(m.flags().track(1, 2), 2);
    let store = m.store().unwrap();
    assert_eq!(store.path, medium::sidecar_of(&base));
    assert!(!store.lower);
    // With readonly a first shadow file: the base's flags read, the
    // shadow file's sidecar written above a lower one.
    let (m, _) = medium(true).unwrap();
    assert_eq!(m.flags().track(1, 2), 2);
    let store = m.store().unwrap();
    assert_eq!(store.path, medium::sidecar_of(&shadow(1)));
    assert!(store.lower);
    let (image, written) = ferrite::open_chain(&base, Some(&template), true).unwrap();
    drop(image);
    assert_eq!(written, Some(shadow(1)));
    let (m, read) = medium(false).unwrap();
    assert_eq!(read, Some(medium::sidecar_of(&base)));
    // The track written '00' in the shadow file: an empty sidecar there,
    // which hides the base's (A1).
    let mut flags = m.flags().clone();
    flags.set_track(1, 2, 0);
    let plan = ferrite::chain_plan(&base, Some(&template), false).unwrap();
    assert_eq!(plan.written, Some(shadow(1)));
    medium::Store {
        path: medium::sidecar_of(&shadow(1)),
        lower: true,
        fsync: false,
    }
    .save(&flags, Kind::Ckd)
    .unwrap();
    let (m, read) = medium(false).unwrap();
    assert_eq!(read, Some(medium::sidecar_of(&shadow(1))));
    assert!(m.flags().is_empty());
    assert!(
        std::fs::read_to_string(medium::sidecar_of(&shadow(1)))
            .unwrap()
            .contains("tracks = []")
    );
    // A sidecar of the next shadow file, which is not there (N1).
    let stale = medium::sidecar_of(&shadow(2));
    std::fs::write(&stale, text).unwrap();
    let e = medium(false).unwrap_err();
    assert!(e.contains("which is not there"), "{e}");
    let t = template.to_str().unwrap();
    let (code, out) = ferrite(&["dasd", "check", file, "--shadow", t]);
    assert_eq!(code, 8, "{out}");
    assert!(out.contains("which is not there"), "{out}");
    std::fs::remove_file(&stale).unwrap();
    let (code, out) = ferrite(&["dasd", "check", file, "--shadow", t]);
    assert_eq!(code, 0, "{out}");
    assert!(out.contains("0 tracks flagged"), "{out}");
    // The base alone: its flags, checked and copied.
    let (code, out) = ferrite(&["dasd", "check", file]);
    assert_eq!(code, 0, "{out}");
    assert!(out.contains("1 tracks flagged"), "{out}");
    let copy = dir.join("copy.cckd");
    run(&["copy", file, copy.to_str().unwrap()]);
    let copied = std::fs::read_to_string(medium::sidecar_of(&copy)).unwrap();
    assert_eq!(
        Flags::parse(&copied, Kind::Ckd).unwrap().track(1, 2),
        2,
        "{copied}"
    );
    // The chain merged: the shadow file's empty set, no sidecar.
    let merged = dir.join("merged.cckd");
    let (code, out) = ferrite(&[
        "dasd",
        "copy",
        file,
        merged.to_str().unwrap(),
        "--shadow",
        t,
    ]);
    assert_eq!(code, 0, "{out}");
    assert!(!out.contains(".ferrite.toml copied to"), "{out}");
    assert!(!medium::sidecar_of(&merged).exists());
    // A target with a sidecar is refused, for `copy` and `init`.
    std::fs::remove_file(&copy).unwrap();
    let args = |a: &[&str]| a.iter().map(|s| s.to_string()).collect::<Vec<_>>();
    let e = command(&args(&["copy", file, copy.to_str().unwrap()])).unwrap_err();
    assert!(e.contains("the sidecar of an earlier image"), "{e}");
    let e = command(&args(&["init", copy.to_str().unwrap(), "3350"])).unwrap_err();
    assert!(e.contains("the sidecar of an earlier image"), "{e}");
    // A sidecar Ferrite cannot read, or a track outside the image.
    for (bad, says) in [
        (
            "version = 1\ntracks = [ { cylinder = 1, head = 30, flag = \"10\" } ]\n",
            "not a track",
        ),
        (
            "version = 1\ntracks = [ { cylinder = 560, head = 0, flag = \"10\" } ]\n",
            "not a track",
        ),
        (
            "version = 1\ntracks = [ { cylinder = 1, head = 2, flag = \"2\" } ]\n",
            "flag \"2\"",
        ),
        ("version = 3\n", "version 3"),
    ] {
        std::fs::write(medium::sidecar_of(&base), bad).unwrap();
        let (code, out) = ferrite(&["dasd", "check", file]);
        assert_eq!(code, 8, "{bad}: {out}");
        assert!(out.contains(says), "{bad}: {out}");
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// The tracks file of the CE and SA tracks beyond an image through a
/// chain of shadow files (D219, N125): each layer's file read, a higher
/// layer's track over a lower one's, the file written beside the file
/// written; a tracks file of a shadow file that is not there, or one
/// Ferrite cannot read, is refused; `dasd check` checks the files and
/// names a stray track by its cylinder and head; a flag of the sidecar
/// may name a CE or SA track beyond the image, and `dasd copy` leaves it
/// out with the tracks file; `init` and `copy` refuse a target with a
/// tracks file.
#[test]
fn the_tracks_file_through_a_chain() {
    use ferrite_devices::dasd::chart;
    use ferrite_devices::dasd::medium;
    let _serial = serial();
    let dir = directory("dasd-tracks");
    let base = dir.join("vol.cckd");
    let template = dir.join("vol_*.cckd");
    let file = base.to_str().unwrap();
    let t = template.to_str().unwrap();
    let shadow = |n| ferrite::shadow_name(&template, n);
    run(&["init", file, "3350", "--volser", "CHART"]);
    // A track with records up to R0 or R1, to tell the layers apart.
    let images = |tracks: &[(u16, u16, u8)]| -> Vec<u8> {
        let mut images = chart::Images::new();
        for &(c, h, last) in tracks {
            let mut track = Track::empty(c, h);
            if last > 0 {
                track.records.push(ferrite_media::ckd::Record {
                    overflow: false,
                    cylinder: c,
                    head: h,
                    record: 1,
                    key: Vec::new(),
                    data: b"SHADOW".to_vec(),
                });
            }
            let image = track.to_bytes(19_456).unwrap();
            images.insert((c, h), chart::trimmed(&image).to_vec());
        }
        chart::to_bytes(&images)
    };
    std::fs::write(
        chart::tracks_of(&base),
        images(&[(1024, 0, 0), (1025, 3, 0)]),
    )
    .unwrap();
    let tracks = |readonly| {
        let plan = ferrite::chain_plan(&base, Some(&template), readonly).unwrap();
        ferrite::disk_chart(Some(&template), &plan, false)
    };
    // The base written: its file read, and written.
    let c = tracks(false).unwrap();
    assert!(c.get(1024, 0).is_some() && c.get(1025, 3).is_some());
    assert_eq!(c.store().unwrap().path, chart::tracks_of(&base));
    // With readonly a first shadow file: the base's tracks read, the
    // shadow file's tracks file written.
    let c = tracks(true).unwrap();
    assert!(c.get(1024, 0).is_some());
    assert_eq!(c.store().unwrap().path, chart::tracks_of(&shadow(1)));
    let (image, written) = ferrite::open_chain(&base, Some(&template), true).unwrap();
    drop(image);
    assert_eq!(written, Some(shadow(1)));
    // The shadow file's track over the base's.
    std::fs::write(chart::tracks_of(&shadow(1)), images(&[(1024, 0, 1)])).unwrap();
    let c = tracks(false).unwrap();
    let records = |image: &[u8]| Track::parse(image).unwrap().records.len();
    assert_eq!(records(c.get(1024, 0).unwrap()), 2);
    assert_eq!(records(c.get(1025, 3).unwrap()), 1);
    assert_eq!(c.store().unwrap().path, chart::tracks_of(&shadow(1)));
    let (code, out) = ferrite(&["dasd", "check", file, "--shadow", t]);
    assert_eq!(code, 0, "{out}");
    assert!(out.contains("2 CE and SA tracks beyond the image"), "{out}");
    assert!(out.contains("1 CE and SA tracks beyond the image"), "{out}");
    // A tracks file of the next shadow file, which is not there (N1).
    let stale = chart::tracks_of(&shadow(2));
    std::fs::write(&stale, images(&[])).unwrap();
    let e = tracks(false).unwrap_err();
    assert!(e.contains("which is not there"), "{e}");
    let (code, out) = ferrite(&["dasd", "check", file, "--shadow", t]);
    assert_eq!(code, 8, "{out}");
    assert!(out.contains("which is not there"), "{out}");
    std::fs::remove_file(&stale).unwrap();
    // A file Ferrite cannot read, at the power-on reset and in the check.
    std::fs::write(chart::tracks_of(&shadow(1)), b"not a tracks file").unwrap();
    let e = tracks(false).unwrap_err();
    assert!(e.contains("vol_1.cckd.ferrite.tracks: "), "{e}");
    let (code, out) = ferrite(&["dasd", "check", file, "--shadow", t]);
    assert_eq!(code, 8, "{out}");
    assert!(out.contains("not a tracks file of Ferrite"), "{out}");
    std::fs::remove_file(chart::tracks_of(&shadow(1))).unwrap();
    // A track the image has, or one of no CE or SA cylinder.
    for (stray, says) in [
        ((5, 0), "cylinder 5 head 0"),
        ((1026, 0), "cylinder 1026 head 0"),
    ] {
        std::fs::write(chart::tracks_of(&base), images(&[(stray.0, stray.1, 0)])).unwrap();
        let (code, out) = ferrite(&["dasd", "check", file]);
        assert_eq!(code, 8, "{out}");
        assert!(out.contains(says), "{out}");
        assert!(
            out.contains("is not a CE or SA track beyond the image"),
            "{out}"
        );
    }
    std::fs::write(chart::tracks_of(&base), images(&[(1024, 0, 0)])).unwrap();
    // A flag of a CE or SA track beyond the image is valid (Q1); `copy`
    // leaves it out, and the tracks file with it.
    let text = "version = 1\ntracks = [ { cylinder = 1024, head = 0, flag = \"01\" } ]\n";
    std::fs::write(medium::sidecar_of(&base), text).unwrap();
    let (code, out) = ferrite(&["dasd", "check", file]);
    assert_eq!(code, 0, "{out}");
    assert!(out.contains("1 tracks flagged"), "{out}");
    let copy = dir.join("copy.cckd");
    let (code, out) = ferrite(&["dasd", "copy", file, copy.to_str().unwrap()]);
    assert_eq!(code, 0, "{out}");
    assert!(
        out.contains("the flags of 1 CE and SA tracks beyond the image are left out"),
        "{out}"
    );
    assert!(!medium::sidecar_of(&copy).exists());
    assert!(!chart::tracks_of(&copy).exists());
    // A target with a tracks file is refused, for `copy` and `init`.
    std::fs::remove_file(&copy).unwrap();
    std::fs::write(chart::tracks_of(&copy), images(&[])).unwrap();
    let args = |a: &[&str]| a.iter().map(|s| s.to_string()).collect::<Vec<_>>();
    let e = command(&args(&["copy", file, copy.to_str().unwrap()])).unwrap_err();
    assert!(e.contains("the tracks file of an earlier image"), "{e}");
    let e = command(&args(&["init", copy.to_str().unwrap(), "3350"])).unwrap_err();
    assert!(e.contains("the tracks file of an earlier image"), "{e}");
    for n in 1..=1 {
        let mut perm = std::fs::metadata(shadow(n)).unwrap().permissions();
        #[allow(clippy::permissions_set_readonly_false)]
        perm.set_readonly(false);
        std::fs::set_permissions(shadow(n), perm).unwrap();
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// The tools as the Support Element's jobs call them (D231): typed
/// requests, their lines in a report, the check's code, and the values
/// that only a request, not the command line, can carry.
#[test]
fn typed_requests() {
    use ferrite::dasd::{
        CheckRequest, Checked, CopyRequest, ImageFormat, InitRequest, check, copy, init,
    };
    use ferrite_media::ckd::Compression;
    let _serial = serial();
    let dir = directory("dasd-typed");
    let base = dir.join("typed.cckd");
    let new = InitRequest {
        path: base.clone(),
        device: "3350".into(),
        size: Some(10),
        volser: Some("typed".into()),
        vtoc: None,
        raw: false,
        format: None,
        compress: Some(Compression::Bzip2),
    };
    let mut lines = Vec::new();
    init(&new, &mut |l| lines.push(l)).unwrap();
    assert_eq!(
        lines,
        [format!(
            "{}: 3350 volume TYPED, 10 cylinders, a VTOC of 1 track",
            base.display()
        )]
    );
    // Refused: what the command line cannot ask, a CKD format for an FBA
    // volume and the other way round, and a file that is there.
    let other = dir.join("other.img");
    for (req, wanted) in [
        (
            InitRequest {
                size: Some(0),
                ..new.clone()
            },
            "0 cylinders: 1 to 65535",
        ),
        (
            InitRequest {
                size: Some(70_000),
                ..new.clone()
            },
            "70000 cylinders: 1 to 65535",
        ),
        (
            InitRequest {
                format: Some(ImageFormat::Cfba),
                ..new.clone()
            },
            "ckd, cckd or cckd64",
        ),
        (
            InitRequest {
                device: "3370".into(),
                size: Some(0),
                ..new.clone()
            },
            "0 blocks: a volume has 1 at least",
        ),
        (
            InitRequest {
                device: "3370".into(),
                size: None,
                format: Some(ImageFormat::Cckd),
                ..new.clone()
            },
            "fba or cfba",
        ),
        (new.clone(), "exists"),
    ] {
        let req = InitRequest {
            path: if wanted == "exists" {
                base.clone()
            } else {
                other.clone()
            },
            ..req
        };
        let e = init(&req, &mut |_| {}).unwrap_err();
        assert!(e.contains(wanted), "{req:?}: {e}");
        assert!(!other.exists(), "{req:?}");
    }
    let checked = |req: &CheckRequest| {
        let mut lines = Vec::new();
        let c = check(req, &mut |l| lines.push(l)).unwrap();
        (c, lines)
    };
    let of = |path: &Path| CheckRequest {
        path: path.to_path_buf(),
        shadow: None,
        repair: false,
    };
    let (c, lines) = checked(&of(&base));
    assert_eq!(
        c,
        Checked {
            code: 0,
            repaired: false
        },
        "{lines:?}"
    );
    assert!(!lines.is_empty());
    let plain = dir.join("typed.ckd");
    let mut lines = Vec::new();
    let req = CopyRequest {
        from: base.clone(),
        to: plain.clone(),
        shadow: None,
        format: Some(ImageFormat::Ckd),
        compress: None,
    };
    copy(&req, &mut |l| lines.push(l)).unwrap();
    assert_eq!(
        lines,
        [format!("{} copied to {}", base.display(), plain.display())]
    );
    assert_eq!(checked(&of(&plain)).0.code, 0);
    // An image another holder has locked: code 12, as the command's.
    let held = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(&plain)
        .unwrap();
    held.try_lock().unwrap();
    let (c, lines) = checked(&of(&plain));
    assert_eq!(c.code, 12, "{lines:?}");
    assert!(lines[0].contains("not checked"), "{lines:?}");
    drop(held);
    // The command line refuses a format it does not know by every name.
    let e = command(&[
        "init".to_string(),
        other.display().to_string(),
        "3350".to_string(),
        "--format".to_string(),
        "zz".to_string(),
    ])
    .unwrap_err();
    assert!(e.contains("ckd, cckd, cckd64, fba or cfba"), "{e}");
    let _ = std::fs::remove_dir_all(&dir);
}
