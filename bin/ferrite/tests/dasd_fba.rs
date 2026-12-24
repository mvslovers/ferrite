//! `ferrite dasd` for FBA volumes (D140 2c): new 3370 volumes, plain and
//! CFBA, with the volume label in block 1 (N56); copies between the
//! formats and of a chain of shadow files; the checks. With
//! `FERRITE_HERCULES_BIN` set, Hercules' `dasdinit`, `cckdcdsk` and
//! `cfba2fba` beside them.

#[path = "common/scratch.rs"]
mod scratch;

use scratch::Scratch;
use std::fs::{File, OpenOptions};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Mutex, MutexGuard};

use ferrite::dasd::{check_fba, command, fba_label};
use ferrite_devices::fba::{
    A1_BLOCKS, A2_BLOCKS, BLOCKS_0671, BLOCKS_0671_04, BLOCKS_0671_08, BLOCKS_3310,
    BLOCKS_9332_400, BLOCKS_9332_600, BLOCKS_9335, BLOCKS_9336_10, BLOCKS_9336_20,
};
use ferrite_media::ebcdic;
use ferrite_media::fba::{BLOCK, FbaImage};

/// One test at a time, as in `tests/dasd.rs`: an image this process
/// locks could be kept locked by a child another test is spawning.
fn serial() -> MutexGuard<'static, ()> {
    static SERIAL: Mutex<()> = Mutex::new(());
    SERIAL.lock().unwrap_or_else(|e| e.into_inner())
}

fn directory(name: &str) -> Scratch {
    Scratch::new(name)
}

fn args(args: &[&str]) -> Vec<String> {
    args.iter().map(|a| a.to_string()).collect()
}

fn run(a: &[&str]) {
    let a = args(a);
    let code = command(&a).unwrap_or_else(|e| panic!("{a:?}: {e}"));
    assert_eq!(
        format!("{code:?}"),
        format!("{:?}", std::process::ExitCode::SUCCESS),
        "{a:?}"
    );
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

fn image(path: &Path) -> FbaImage<File> {
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .open(path)
        .unwrap();
    FbaImage::open(file, 0, None).unwrap()
}

/// Every block of an image.
fn all(path: &Path) -> Vec<u8> {
    let mut image = image(path);
    let mut b = vec![0u8; image.blocks() as usize * BLOCK];
    image.read(0, &mut b).unwrap();
    b
}

/// A block of `byte`s with `text` in EBCDIC at its start.
fn marked(text: &str, byte: u8) -> Vec<u8> {
    let mut b = vec![byte; BLOCK];
    let t = ebcdic::encode(text);
    b[..t.len()].copy_from_slice(&t);
    b
}

#[test]
fn new_fba_volumes() {
    let _serial = serial();
    let dir = directory("dasd-fba-init");
    // The models by their names, Hercules' among them, as CFBA images of
    // null groups but the label's.
    for (name, blocks) in [
        ("3370", A1_BLOCKS),
        ("3370-A1", A1_BLOCKS),
        ("3370-B1", A1_BLOCKS),
        ("3370-1", A1_BLOCKS),
        ("3370-A2", A2_BLOCKS),
        ("3370-B2", A2_BLOCKS),
        ("3370-2", A2_BLOCKS),
    ] {
        let path = dir.join(format!("{name}.cfba"));
        run(&["init", path.to_str().unwrap(), name, "--volser", "vol1"]);
        assert!(
            std::fs::metadata(&path).unwrap().len() < 64 * 1024,
            "{name}"
        );
        let mut image = image(&path);
        assert_eq!(image.blocks(), blocks, "{name}");
        let header = image.header().unwrap();
        assert_eq!(header.device_type, 0x70);
        assert!(header.serial.iter().all(u8::is_ascii_digit));
        let f = check_fba(&mut image);
        assert!(
            f.errors.is_empty() && f.warnings.is_empty(),
            "{name}: {f:?}"
        );
        assert_eq!(
            f.notes,
            [
                format!("CFBA image of a 3370, {blocks} blocks in groups of 120"),
                "1 block not all zeros".to_string(),
                "volume VOL1".to_string()
            ]
        );
    }
    // A plain image of 1,000 blocks: zeros but block 1, the label
    // identifier and the serial padded with blanks (N56).
    let plain = dir.join("small.fba");
    let p = plain.to_str().unwrap();
    run(&[
        "init", p, "3370", "1000", "--volser", "ab", "--format", "fba",
    ]);
    let bytes = std::fs::read(&plain).unwrap();
    assert_eq!(bytes.len(), 1000 * BLOCK);
    let mut label = ebcdic::encode("VOL1AB    ");
    label.resize(BLOCK, 0);
    assert_eq!(bytes[BLOCK..2 * BLOCK], label[..]);
    assert_eq!(fba_label("ab").unwrap()[..], label[..]);
    assert!(bytes[..BLOCK].iter().all(|&b| b == 0));
    assert!(bytes[2 * BLOCK..].iter().all(|&b| b == 0));
    let f = check_fba(&mut image(&plain));
    assert_eq!(f.notes[0], "FBA image of 1000 blocks");
    assert!(f.notes.contains(&"volume AB".to_string()), "{f:?}");
    // Without a label: zeros, also of one block.
    for (name, count) in [("raw.cfba", "10"), ("one.cfba", "1")] {
        let raw = dir.join(name);
        run(&[
            "init",
            raw.to_str().unwrap(),
            "3370",
            count,
            "--raw",
            "--compress",
            "bzip2",
        ]);
        let f = check_fba(&mut image(&raw));
        assert!(f.errors.is_empty(), "{f:?}");
        assert!(f.notes.contains(&"no volume label".to_string()), "{f:?}");
        assert!(f.notes.contains(&"0 blocks not all zeros".to_string()));
    }
    // Refused: more blocks than the model has (H139), a label without
    // block 1, a VTOC, a CKD format, a bad serial, an existing file.
    for (a, wanted) in [
        (
            vec!["init", "x.cfba", "3370-A1", "558001"],
            "558001 blocks, more than the 3370 A1's 558000",
        ),
        (vec!["init", "x.cfba", "3370", "1"], "block 1"),
        (vec!["init", "x.cfba", "3370", "--vtoc", "2"], "--vtoc"),
        (
            vec!["init", "x.cfba", "3370", "--format", "cckd"],
            "fba or cfba",
        ),
        (vec!["init", "x.cfba", "3370", "0"], "\"0\" blocks"),
        (
            vec!["init", "x.cfba", "3370", "--volser", "TOOLONG"],
            "volume serial",
        ),
        (vec!["init", p, "3370"], "exists"),
        (vec!["init", "x.cfba", "3370-A3"], "device type"),
    ] {
        let e = command(&args(&a)).unwrap_err();
        assert!(e.contains(wanted), "{a:?}: {e}");
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn new_0671_volumes() {
    // D142 Q8: the 0671's models by Hercules' dasdinit names, CFBA images
    // whose header has the device type X'71'.
    let _serial = serial();
    let dir = directory("dasd-fba-0671");
    for (name, blocks) in [
        ("0671", BLOCKS_0671),
        ("0671-1", BLOCKS_0671),
        ("0671-04", BLOCKS_0671_04),
        ("0671-08", BLOCKS_0671_08),
    ] {
        let path = dir.join(format!("{name}.cfba"));
        run(&["init", path.to_str().unwrap(), name, "--volser", "dosres"]);
        let mut image = image(&path);
        assert_eq!(image.blocks(), blocks, "{name}");
        assert_eq!(image.header().unwrap().device_type, 0x71, "{name}");
        let f = check_fba(&mut image);
        assert!(
            f.errors.is_empty() && f.warnings.is_empty(),
            "{name}: {f:?}"
        );
        assert_eq!(
            f.notes,
            [
                format!("CFBA image of an 0671, {blocks} blocks in groups of 120"),
                "1 block not all zeros".to_string(),
                "volume DOSRES".to_string()
            ]
        );
    }
    // A plain image of the 0671-04's blocks, as the P/370's volumes.
    let plain = dir.join("p370.fba");
    run(&[
        "init",
        plain.to_str().unwrap(),
        "0671-04",
        "--format",
        "fba",
    ]);
    assert_eq!(
        std::fs::metadata(&plain).unwrap().len(),
        u64::from(BLOCKS_0671_04) * BLOCK as u64
    );
    // Refused: more blocks than the model has (H139), a model it lacks.
    for (a, wanted) in [
        (
            vec!["init", "x.cfba", "0671-08", "513073"],
            "513073 blocks, more than the 0671-08's 513072",
        ),
        (vec!["init", "x.cfba", "0671-4"], "device type"),
    ] {
        let e = command(&args(&a)).unwrap_err();
        assert!(e.contains(wanted), "{a:?}: {e}");
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn new_933x_volumes() {
    // D146 Q8: the 9332's, 9335's, 9336's and 3310's models by Hercules'
    // dasdinit names, CFBA images whose header has the device type X'32',
    // X'35', X'36' or X'10'.
    let _serial = serial();
    let dir = directory("dasd-fba-933x");
    for (name, blocks, ty, device) in [
        ("9332", BLOCKS_9332_400, 0x32, "a 9332"),
        ("9332-400", BLOCKS_9332_400, 0x32, "a 9332"),
        ("9332-600", BLOCKS_9332_600, 0x32, "a 9332"),
        ("9335", BLOCKS_9335, 0x35, "a 9335"),
        ("9335-1", BLOCKS_9335, 0x35, "a 9335"),
        ("9336", BLOCKS_9336_10, 0x36, "a 9336"),
        ("9336-10", BLOCKS_9336_10, 0x36, "a 9336"),
        ("9336-20", BLOCKS_9336_20, 0x36, "a 9336"),
        ("9336-25", BLOCKS_9336_20, 0x36, "a 9336"),
        // 126,016 blocks, where Hercules' dasdinit makes 125,664 (H207).
        ("3310", BLOCKS_3310, 0x10, "a 3310"),
        ("3310-1", BLOCKS_3310, 0x10, "a 3310"),
    ] {
        let path = dir.join(format!("{name}.cfba"));
        run(&["init", path.to_str().unwrap(), name, "--volser", "VM933X"]);
        let mut image = image(&path);
        assert_eq!(image.blocks(), blocks, "{name}");
        assert_eq!(image.header().unwrap().device_type, ty, "{name}");
        let f = check_fba(&mut image);
        assert!(
            f.errors.is_empty() && f.warnings.is_empty(),
            "{name}: {f:?}"
        );
        assert_eq!(
            f.notes,
            [
                format!("CFBA image of {device}, {blocks} blocks in groups of 120"),
                "1 block not all zeros".to_string(),
                "volume VM933X".to_string()
            ]
        );
    }
    // Refused: more blocks than the model has (H139), a model it lacks.
    for (a, wanted) in [
        (
            vec!["init", "x.cfba", "9332-400", "360037"],
            "360037 blocks, more than the 9332-400's 360036",
        ),
        (
            vec!["init", "x.cfba", "9336-20", "1672882"],
            "1672882 blocks, more than the 9336-20's 1672881",
        ),
        (vec!["init", "x.cfba", "9335-2"], "device type"),
        (
            vec!["init", "x.cfba", "3310", "126017"],
            "126017 blocks, more than the 3310's 126016",
        ),
        (vec!["init", "x.cfba", "3310-2"], "device type"),
    ] {
        let e = command(&args(&a)).unwrap_err();
        assert!(e.contains(wanted), "{a:?}: {e}");
    }
    // A CFBA image of a 3370 larger than its A2: a warning (H139).
    let large = dir.join("large.cfba");
    let l = large.to_str().unwrap();
    run(&["init", l, "9335", "--raw"]);
    let mut bytes = std::fs::read(&large).unwrap();
    // The header's device type byte, at offset 16.
    assert_eq!(bytes[16], 0x35);
    bytes[16] = 0x70;
    std::fs::write(&large, bytes).unwrap();
    let f = check_fba(&mut image(&large));
    assert!(
        f.warnings
            .iter()
            .any(|w| w.contains("more blocks than a 3370 has (712752, the 3370 A2)")),
        "{f:?}"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn fba_copies_and_chains() {
    let _serial = serial();
    let dir = directory("dasd-fba-copy");
    let first = dir.join("a.fba");
    let file = first.to_str().unwrap();
    run(&[
        "init", file, "3370", "1000", "--volser", "COPY", "--format", "fba",
    ]);
    {
        // Blocks at both ends of groups, and the last one.
        let mut image = image(&first);
        for n in [0, 119, 120, 500, 999] {
            image
                .write(n, &marked(&format!("BLOCK {n}"), 0xA5))
                .unwrap();
        }
        image.close().unwrap();
    }
    let original = std::fs::read(&first).unwrap();
    let mut previous = first.clone();
    for (name, format, compress) in [
        ("b.cfba", "cfba", "zlib"),
        ("c.cfba", "cfba", "bzip2"),
        ("d.cfba", "cfba", "none"),
        ("e.fba", "fba", "zlib"),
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
        assert_eq!(all(&next), original, "{name}");
        let f = check_fba(&mut image(&next));
        assert!(f.errors.is_empty(), "{name}: {f:?}");
        assert!(f.notes.contains(&"6 blocks not all zeros".to_string()));
        previous = next;
    }
    assert_eq!(std::fs::read(&previous).unwrap(), original);
    // A CFBA copy keeps the header, the serial with it.
    let (b, c) = (image(&dir.join("b.cfba")), image(&dir.join("c.cfba")));
    assert_eq!(b.header(), c.header());
    // A shadow file on the zlib copy, block 5 written into it.
    let base = dir.join("b.cfba");
    let template = dir.join("b_*.cfba");
    let shadow = ferrite::shadow_name(&template, 1);
    {
        let base = File::open(&base).unwrap();
        let new = OpenOptions::new()
            .read(true)
            .write(true)
            .create_new(true)
            .open(&shadow)
            .unwrap();
        let mut chain = FbaImage::open_with_shadows(base, Vec::new(), Some(new)).unwrap();
        chain.write(5, &marked("SHADOW", 0x5A)).unwrap();
        chain.close().unwrap();
    }
    let (b, t) = (base.to_str().unwrap(), template.to_str().unwrap());
    let (rc, out) = ferrite(&["dasd", "check", b, "--shadow", t]);
    assert_eq!(rc, 0, "{out}");
    assert!(out.contains("with 1 shadow files"), "{out}");
    assert!(out.contains("7 blocks not all zeros"), "{out}");
    let (rc, out) = ferrite(&["dasd", "check", shadow.to_str().unwrap()]);
    assert_eq!(rc, 0, "{out}");
    assert!(out.contains("a CFBA shadow file of 1000 blocks"), "{out}");
    let (rc, out) = ferrite(&["dasd", "check", b, "--shadow", t, "--repair"]);
    assert_ne!(rc, 0, "{out}");
    // The chain merged into one image; the base unchanged.
    let merged = dir.join("merged.fba");
    run(&[
        "copy",
        b,
        merged.to_str().unwrap(),
        "--shadow",
        t,
        "--format",
        "fba",
    ]);
    let mut wanted = original.clone();
    wanted[5 * BLOCK..6 * BLOCK].copy_from_slice(&marked("SHADOW", 0x5A));
    assert_eq!(std::fs::read(&merged).unwrap(), wanted);
    assert_eq!(all(&base), original);
    // Refused: an existing target, a CKD format for an FBA volume.
    for a in [
        vec!["copy", file, merged.to_str().unwrap()],
        vec!["copy", file, "x.cckd", "--format", "cckd"],
    ] {
        assert!(command(&args(&a)).is_err(), "{a:?}");
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// Sets the option "opened" of a CFBA image (byte 3 of the compressed
/// device header, X'80').
fn opened(path: &Path) {
    let mut b = std::fs::read(path).unwrap();
    b[512 + 3] |= 0x80;
    std::fs::write(path, b).unwrap();
}

fn is_opened(path: &Path) -> bool {
    std::fs::read(path).unwrap()[512 + 3] & 0x80 != 0
}

#[test]
fn an_fba_image_not_closed_or_damaged() {
    let _serial = serial();
    let dir = directory("dasd-fba-opened");
    let file = dir.join("vol.cfba");
    let path = file.to_str().unwrap();
    // By the binary, as in `tests/dasd.rs`.
    let (rc, out) = ferrite(&[
        "dasd",
        "init",
        path,
        "3370",
        "1000",
        "--volser",
        "OPENED",
        "--compress",
        "none",
    ]);
    assert_eq!(rc, 0, "{out}");
    assert!(out.contains("3370 volume OPENED, 1000 blocks"), "{out}");
    assert_eq!(ferrite(&["dasd", "check", path]).0, 0);
    // The option "opened" on: a warning, exit code 4; --repair writes
    // the free space and the header, the file as it was.
    let closed = std::fs::read(&file).unwrap();
    opened(&file);
    let (rc, out) = ferrite(&["dasd", "check", path]);
    assert_eq!(rc, 4, "{out}");
    assert!(out.contains("warning: not closed cleanly"), "{out}");
    let (rc, out) = ferrite(&["dasd", "check", path, "--repair"]);
    assert_eq!(rc, 0, "{out}");
    assert!(
        out.contains("repaired: the free space and the header are written"),
        "{out}"
    );
    assert_eq!(std::fs::read(&file).unwrap(), closed);
    let (rc, out) = ferrite(&["dasd", "check", path, "--repair"]);
    assert_eq!(rc, 0, "{out}");
    assert!(out.contains("nothing to repair"), "{out}");
    // A group's image that says it is another group's: an error for its
    // blocks, exit code 8, and --repair leaves the image alone.
    {
        let mut image = image(&file);
        image.write(240, &marked("GROUP TWO", 0x22)).unwrap();
        image.close().unwrap();
    }
    let mut bytes = std::fs::read(&file).unwrap();
    let mut at = vec![0u8, 0, 0, 0, 2];
    at.extend(marked("GROUP TWO", 0x22));
    let i = bytes
        .windows(at.len())
        .position(|w| w == at)
        .expect("group 2 unpacked");
    bytes[i + 4] = 3;
    std::fs::write(&file, bytes).unwrap();
    opened(&file);
    let (rc, out) = ferrite(&["dasd", "check", path, "--repair"]);
    assert_eq!(rc, 8, "{out}");
    assert!(out.contains("error: blocks 240 to 359:"), "{out}");
    assert!(out.contains("volume OPENED"), "{out}");
    assert!(
        out.contains("not repaired: the check found errors"),
        "{out}"
    );
    assert!(is_opened(&file));
    // A plain image has nothing to repair; one larger than any FBA device
    // (the 9336-20, D146) a warning (H139).
    let large = dir.join("large.fba");
    let l = large.to_str().unwrap();
    std::fs::File::create(&large)
        .unwrap()
        .set_len(u64::from(BLOCKS_9336_20 + 1) * BLOCK as u64)
        .unwrap();
    let (rc, out) = ferrite(&["dasd", "check", l, "--repair"]);
    assert_eq!(rc, 4, "{out}");
    assert!(
        out.contains("more blocks than any FBA device has (1672881, the 9336-20)"),
        "{out}"
    );
    assert!(out.contains("nothing to repair"), "{out}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn hercules_and_the_fba_volumes() {
    let _serial = serial();
    let Some(bin) = std::env::var_os("FERRITE_HERCULES_BIN").map(PathBuf::from) else {
        eprintln!("FERRITE_HERCULES_BIN not set: skipped");
        return;
    };
    let dir = directory("dasd-fba-hercules");
    let tool = |name: &str, a: &[&str]| {
        let out = Command::new(bin.join(name))
            .args(a)
            .current_dir(&dir)
            .output()
            .unwrap();
        let text = String::from_utf8_lossy(&out.stdout).to_string()
            + &String::from_utf8_lossy(&out.stderr);
        assert!(out.status.success(), "{name} {a:?}: {text}");
        text
    };
    // A plain volume as `dasdinit` writes it (N56).
    tool("dasdinit", &["h.fba", "3370", "FERR01", "1000"]);
    run(&[
        "init",
        dir.join("f.fba").to_str().unwrap(),
        "3370",
        "1000",
        "--volser",
        "FERR01",
        "--format",
        "fba",
    ]);
    assert_eq!(
        std::fs::read(dir.join("f.fba")).unwrap(),
        std::fs::read(dir.join("h.fba")).unwrap()
    );
    // Ferrite's CFBA volumes: clean for `cckdcdsk`, and `cfba2fba` reads
    // the blocks Ferrite's copy has (whole groups, the rest zeros).
    for compress in ["zlib", "bzip2", "none"] {
        let name = format!("{compress}.cfba");
        let path = dir.join(&name);
        run(&[
            "init",
            path.to_str().unwrap(),
            "3370",
            "1000",
            "--volser",
            "HERC",
            "--compress",
            compress,
        ]);
        {
            let mut image = image(&path);
            image.write(999, &marked("LAST", 0x99)).unwrap();
            image.close().unwrap();
        }
        let text = tool("cckdcdsk", &["-ro", "-3", &name]);
        assert!(text.contains("rc=0"), "{name}: {text}");
        let plain = format!("{compress}-h.fba");
        tool("cfba2fba", &[&name, &plain]);
        let copy = dir.join(format!("{compress}-f.fba"));
        run(&[
            "copy",
            path.to_str().unwrap(),
            copy.to_str().unwrap(),
            "--format",
            "fba",
        ]);
        let theirs = std::fs::read(dir.join(&plain)).unwrap();
        let ours = std::fs::read(&copy).unwrap();
        assert_eq!(theirs[..ours.len()], ours[..], "{name}");
        assert!(theirs[ours.len()..].iter().all(|&b| b == 0));
    }
    // `dasdinit -z`'s volume: clean for Ferrite, its label found, and
    // copied as `cfba2fba` reads it.
    tool("dasdinit", &["-z", "z.cfba", "3370", "ZVOL", "1000"]);
    let (rc, out) = ferrite(&["dasd", "check", dir.join("z.cfba").to_str().unwrap()]);
    assert_eq!(rc, 0, "{out}");
    assert!(out.contains("volume ZVOL"), "{out}");
    tool("cfba2fba", &["z.cfba", "z-h.fba"]);
    run(&[
        "copy",
        dir.join("z.cfba").to_str().unwrap(),
        dir.join("z-f.fba").to_str().unwrap(),
        "--format",
        "fba",
    ]);
    let theirs = std::fs::read(dir.join("z-h.fba")).unwrap();
    let ours = std::fs::read(dir.join("z-f.fba")).unwrap();
    assert_eq!(theirs[..ours.len()], ours[..]);
    let _ = std::fs::remove_dir_all(&dir);
}
