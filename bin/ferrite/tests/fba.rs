//! The 3370 on the 3880 in `ferrite run` (D140): a load from a
//! plain FBA image, whose IPL record reads its block 1 by Locate and Read;
//! from a CFBA image, with a shadow file; two 3370s on one plain image;
//! the 3370 on another control unit, and an image larger than the
//! model, refused; the 0671 (D142) likewise.

mod common;

use std::io::Write;
use std::path::Path;
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use common::{directory, ended, start_with};
use ferrite_media::fba::{Compression, FbaImage, Header};

/// The IPL record in block 0: the IPL PSW, Read IPL of block 0 to X'200'
/// and a TIC to its offset X'80', where a Locate of block 2 and a Write
/// of the record to it follow, then a Locate of block 1 and a Read of it
/// to location 0; block 1 begins with a disabled wait PSW, code X'3370',
/// which the load then takes. Blocks 0 and 1.
fn ipl_blocks() -> Vec<u8> {
    let mut b0 = [0u8; 512];
    let put = |b: &mut [u8; 512], at: usize, v: &[u8]| b[at..at + v.len()].copy_from_slice(v);
    put(&mut b0, 0, &[0, 0, 0, 0, 0, 0, 0, 0]);
    put(
        &mut b0,
        8,
        &[0x02, 0x00, 0x02, 0x00, 0x60, 0x00, 0x02, 0x00],
    ); // Read IPL, X'200'
    put(
        &mut b0,
        16,
        &[0x08, 0x00, 0x02, 0x80, 0x00, 0x00, 0x00, 0x00],
    ); // TIC X'280'
    put(
        &mut b0,
        0x80,
        &[0x43, 0x00, 0x02, 0xA0, 0x40, 0x00, 0x00, 0x08],
    ); // Locate
    put(
        &mut b0,
        0x88,
        &[0x41, 0x00, 0x02, 0x00, 0x40, 0x00, 0x02, 0x00],
    ); // Write of X'200'
    put(
        &mut b0,
        0x90,
        &[0x43, 0x00, 0x02, 0xA8, 0x40, 0x00, 0x00, 0x08],
    ); // Locate
    put(
        &mut b0,
        0x98,
        &[0x42, 0x00, 0x00, 0x00, 0x20, 0x00, 0x02, 0x00],
    ); // Read to 0
    put(
        &mut b0,
        0xA0,
        &[0x01, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x02],
    ); // write block 2
    put(
        &mut b0,
        0xA8,
        &[0x06, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01],
    ); // read block 1
    let mut b1 = [0u8; 512];
    put(
        &mut b1,
        0,
        &[0x00, 0x0A, 0x00, 0x00, 0x00, 0x00, 0x33, 0x70],
    );
    [b0, b1].concat()
}

/// A plain image of `blocks` blocks with the IPL record.
fn image(path: &Path, blocks: u64) {
    let mut f = std::fs::File::create(path).unwrap();
    f.write_all(&ipl_blocks()).unwrap();
    f.set_len(blocks * 512).unwrap();
}

/// A CFBA image of 1,000 blocks with the IPL record.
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
    i.write(0, &ipl_blocks()).unwrap();
    i.close().unwrap();
}

/// Blocks 0 to 2 of a file's image, with its shadow files if `shadow`.
fn blocks(dir: &Path, file: &str, shadow: Option<&str>) -> Vec<u8> {
    let open = |name: &str| std::fs::File::open(dir.join(name)).unwrap();
    let mut image = match shadow {
        None => FbaImage::open(open(file), 0, None),
        Some(s) => FbaImage::open_with_shadows(open(file), vec![open(s)], None),
    }
    .unwrap();
    let mut b = vec![0u8; 3 * 512];
    image.read(0, &mut b).unwrap();
    b
}

/// A CPC directory with a 3370 at X'100' on a control unit of `cu`, a
/// card reader without a backend (the IOCP wants one),
/// `MODEL=` from `model`, its image of `blocks` blocks, and `extra` keys
/// for it in `emio.toml`.
fn bed(name: &str, cu: &str, model: &str, blocks: u64, extra: &str) -> common::Scratch {
    let dir = directory(name);
    let write = |name: &str, text: &str| std::fs::write(dir.join(name), text).unwrap();
    write(
        "cpc.toml",
        "name = \"FBA\"\nmodel = \"3033\"\nstorage = 1\n\n[tn3270]\nport = 0\n",
    );
    write(
        "emio.toml",
        &format!("[device.\"100\"]\nbackend = \"fba\"\npath = \"vol.fba\"\n{extra}"),
    );
    write(
        "iocds/A0.iocp",
        &format!(
            "         ID    MSG1='FBA TEST'\n\
             \x20        CHPID PATH=((00,0,0)),TYPE=BY\n\
             \x20        CHPID PATH=((01,1,0)),TYPE=BL\n\
             \x20        CNTLUNIT CUNUMBR=000,PATH=00,SHARED=N,UNIT=2821,              X\n\
             \x20              UNITADD=((0C,1))\n\
             \x20        IODEVICE ADDRESS=00C,UNIT=2540R,CUNUMBR=000\n\
             \x20        CNTLUNIT CUNUMBR=020,PATH=01,SHARED=N,UNIT={cu},              X\n\
             \x20              UNITADD=((00,8))\n\
             \x20        IODEVICE ADDRESS=(100,1),UNIT=3370,CUNUMBR=020{model}\n"
        ),
    );
    write("profiles/load/default.toml", "address = \"100\"\n");
    image(&dir.join("vol.fba"), blocks);
    dir
}

/// As [`bed`] on a 3880, with a CFBA image of 1,000 blocks.
fn cfba_bed(name: &str, extra: &str) -> common::Scratch {
    let dir = bed(name, "3880", "", 1, extra);
    std::fs::remove_file(dir.join("vol.fba")).unwrap();
    cfba(&dir.join("vol.fba"));
    dir
}

/// `ferrite run` on a directory it refuses: its standard error.
fn refused(dir: &Path) -> String {
    let out = Command::new(env!("CARGO_BIN_EXE_ferrite"))
        .args(["run", dir.to_str().unwrap(), "--plain"])
        .stdin(Stdio::null())
        .output()
        .unwrap();
    assert!(!out.status.success(), "{out:?}");
    String::from_utf8_lossy(&out.stderr).into_owned()
}

/// Loads from the 3370 and waits for the disabled wait of block 1's PSW;
/// the run's lines.
fn loads(dir: &Path) -> Vec<String> {
    let (mut child, received) = start_with(dir, &[]);
    let mut seen = Vec::new();
    let end = Instant::now() + Duration::from_secs(30);
    while !seen.iter().any(|l: &String| l.contains("FE0210W")) {
        seen.extend(received.try_iter());
        assert!(Instant::now() < end, "no disabled wait: {seen:?}");
        thread::sleep(Duration::from_millis(5));
    }
    let wait = seen.iter().find(|l| l.contains("FE0210W")).unwrap();
    assert!(wait.contains("000A000000003370"), "{seen:?}");
    writeln!(child.stdin.as_mut().unwrap(), "quit").unwrap();
    let status = ended(&mut child, &seen);
    assert!(status.success(), "{status:?}: {seen:?}");
    seen
}

#[test]
fn a_load_from_a_3370() {
    let dir = bed("fba-load", "3880", "", 1000, "");
    loads(&dir);
    written(&blocks(&dir, "vol.fba", None));
    // A part of a larger file, as Hercules' origin and numblks.
    let dir = bed("fba-part", "3880", ",MODEL=A1", 2000, "blocks = 1000\n");
    loads(&dir);
}

/// The load writes the IPL record to block 2.
fn written(b: &[u8]) {
    assert_eq!(b[1024..], b[..512], "the IPL record written to block 2");
}

#[test]
fn a_load_from_a_cfba_image() {
    let dir = cfba_bed("fba-cfba", "");
    loads(&dir);
    written(&blocks(&dir, "vol.fba", None));
    let f = std::fs::read(dir.join("vol.fba")).unwrap();
    assert_eq!(&f[..8], b"FBA_C370");
    assert_eq!(f[515], 0x40, "closed at the end of the run");
}

/// A CFBA image read only, with a template of shadow files (D140 as
/// D133): a new shadow file is written, the base is not.
#[test]
fn a_cfba_image_with_a_shadow_file() {
    let dir = cfba_bed("fba-shadow", "shadow = \"vol_1.fba\"\nreadonly = true\n");
    let base = std::fs::read(dir.join("vol.fba")).unwrap();
    let seen = loads(&dir);
    assert!(
        seen.iter()
            .any(|l| l.contains("FE0110I") && l.contains("vol_1.fba is written")),
        "{seen:?}"
    );
    assert_eq!(std::fs::read(dir.join("vol.fba")).unwrap(), base);
    let shadow = std::fs::read(dir.join("vol_1.fba")).unwrap();
    assert_eq!(&shadow[..8], b"FBA_S370");
    assert_eq!(shadow[515], 0x40, "closed at the end of the run");
    written(&blocks(&dir, "vol.fba", Some("vol_1.fba")));
}

/// What a CFBA image refuses: a part of it, as of a plain one; shadow
/// files of a plain one.
#[test]
fn what_cfba_and_shadow_files_refuse() {
    let dir = cfba_bed("fba-origin", "origin = 10\n");
    let e = refused(&dir);
    assert!(
        e.contains("origin and blocks are for a plain FBA image"),
        "{e}"
    );
    let dir = bed(
        "fba-plain-shadow",
        "3880",
        "",
        1000,
        "shadow = \"vol_1.fba\"\nreadonly = true\n",
    );
    let e = refused(&dir);
    assert!(
        e.contains("shadow files need a compressed base (CFBA)"),
        "{e}"
    );
}

#[test]
fn a_3370_attaches_to_a_3880_only() {
    let dir = bed("fba-3830", "3830", "", 1000, "");
    let e = refused(&dir);
    assert!(
        e.contains("the 3370 attaches to a 3880, not to a 3830"),
        "{e}"
    );
}

#[test]
fn an_image_larger_than_its_model_is_refused() {
    // H139: Hercules takes any size.
    let dir = bed("fba-large", "3880", "", 712_753, "");
    let e = refused(&dir);
    assert!(
        e.contains("712753 blocks, more than the 3370 A2's 712752"),
        "{e}"
    );
    assert!(e.contains("`blocks`"), "{e}");
    let dir = bed("fba-a1", "3880", ",MODEL=A1", 600_000, "");
    let e = refused(&dir);
    assert!(
        e.contains("600000 blocks, more than the 3370 A1's 558000"),
        "{e}"
    );
    // Cut with `blocks`, the same file is an A1.
    let dir = bed("fba-cut", "3880", "", 712_753, "blocks = 558000\n");
    loads(&dir);
}

/// As [`bed`], the device an 0671 (D142).
fn bed_0671(name: &str, cu: &str, model: &str, blocks: u64, extra: &str) -> common::Scratch {
    let dir = bed(name, cu, model, blocks, extra);
    let iocp = dir.join("iocds/A0.iocp");
    let text = std::fs::read_to_string(&iocp).unwrap();
    std::fs::write(&iocp, text.replace("UNIT=3370,", "UNIT=0671,")).unwrap();
    dir
}

/// The 0671 (D142): a load as from the 3370, on a 3880 only, no larger
/// than its model (H139).
#[test]
fn the_0671() {
    let dir = bed_0671("fba-0671-load", "3880", "", 1000, "");
    loads(&dir);
    written(&blocks(&dir, "vol.fba", None));
    let dir = bed_0671("fba-0671-3830", "3830", "", 1000, "");
    let e = refused(&dir);
    assert!(
        e.contains("the 0671 attaches to a 3880, not to a 3830"),
        "{e}"
    );
    let dir = bed_0671("fba-0671-large", "3880", "", 624_457, "");
    let e = refused(&dir);
    assert!(
        e.contains("624457 blocks, more than the 0671-04's 624456"),
        "{e}"
    );
    let dir = bed_0671("fba-0671-08", "3880", ",MODEL=08", 513_073, "");
    let e = refused(&dir);
    assert!(
        e.contains("513073 blocks, more than the 0671-08's 513072"),
        "{e}"
    );
}

/// As [`bed`], the device a `unit` (D146).
fn bed_unit(name: &str, unit: &str, cu: &str, model: &str, blocks: u64) -> common::Scratch {
    let dir = bed(name, cu, model, blocks, "");
    let iocp = dir.join("iocds/A0.iocp");
    let text = std::fs::read_to_string(&iocp).unwrap();
    std::fs::write(&iocp, text.replace("UNIT=3370,", &format!("UNIT={unit},"))).unwrap();
    dir
}

/// The 9332, 9335 and 9336 (D146): a load as from the 3370, on a 6310
/// only, no larger than the model (H139).
#[test]
fn the_933x() {
    for unit in ["9332", "9335", "9336"] {
        let dir = bed_unit(&format!("fba-{unit}-load"), unit, "6310", "", 1000);
        loads(&dir);
        written(&blocks(&dir, "vol.fba", None));
        let dir = bed_unit(&format!("fba-{unit}-3880"), unit, "3880", "", 1000);
        let e = refused(&dir);
        assert!(
            e.contains(&format!("the {unit} attaches to a 6310, not to a 3880")),
            "{e}"
        );
    }
    let dir = bed_unit("fba-0671-6310", "0671", "6310", "", 1000);
    let e = refused(&dir);
    assert!(
        e.contains("the 0671 attaches to a 3880, not to a 6310"),
        "{e}"
    );
    for (unit, model, blocks, wanted) in [
        (
            "9332",
            "",
            554_801,
            "554801 blocks, more than the 9332-600's 554800",
        ),
        (
            "9332",
            ",MODEL=40",
            360_037,
            "360037 blocks, more than the 9332-400's 360036",
        ),
        (
            "9335",
            ",MODEL=B1",
            804_715,
            "804715 blocks, more than the 9335's 804714",
        ),
        (
            "9336",
            ",MODEL=10",
            920_116,
            "920116 blocks, more than the 9336-10's 920115",
        ),
        (
            "9336",
            "",
            1_672_882,
            "1672882 blocks, more than the 9336-20's 1672881",
        ),
        (
            "9336",
            ",MODEL=25",
            1000,
            "25 is not a model of the 9336 (10, 20)",
        ),
    ] {
        let dir = bed_unit(&format!("fba-{unit}-large"), unit, "6310", model, blocks);
        let e = refused(&dir);
        assert!(e.contains(wanted), "{unit}{model}: {e}");
    }
    // The 9332-600 of SA24-4355-03's sample, MODEL=60.
    let dir = bed_unit("fba-9332-60", "9332", "6310", ",MODEL=60", 554_800);
    loads(&dir);
}

/// The IPL record of [`ipl_blocks`] for a 3310, which takes Read IPL only
/// as the chain's first command ([3310] p. 4-7, D146 step 2): the Locate
/// parameters of block 0 in bytes 0-7, CCW1 a Locate, CCW2 a Read of
/// block 0 to location 0, and at 24 a TIC to X'80', whose Locates take
/// their parameters from X'A0' and X'A8' and whose Write of block 2 writes
/// the record from location 0.
fn ipl_3310(dir: &Path) {
    let path = dir.join("vol.fba");
    let mut f = std::fs::read(&path).unwrap();
    f[..32].copy_from_slice(&[
        0x06, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x00, // read block 0
        0x43, 0x00, 0x00, 0x00, 0x40, 0x00, 0x00, 0x08, // Locate
        0x42, 0x00, 0x00, 0x00, 0x40, 0x00, 0x02, 0x00, // Read to 0
        0x08, 0x00, 0x00, 0x80, 0x00, 0x00, 0x00, 0x00, // TIC X'80'
    ]);
    f[0x80..0x98].copy_from_slice(&[
        0x43, 0x00, 0x00, 0xA0, 0x40, 0x00, 0x00, 0x08, // Locate
        0x41, 0x00, 0x00, 0x00, 0x40, 0x00, 0x02, 0x00, // Write of 0
        0x43, 0x00, 0x00, 0xA8, 0x40, 0x00, 0x00, 0x08, // Locate
    ]);
    std::fs::write(&path, f).unwrap();
}

/// The 3310 (D146 step 2): a load from it, on a 3880 only, no larger than
/// its 126,016 blocks (H139).
#[test]
fn the_3310() {
    let dir = bed_unit("fba-3310-load", "3310", "3880", "", 1000);
    ipl_3310(&dir);
    loads(&dir);
    written(&blocks(&dir, "vol.fba", None));
    let dir = bed_unit("fba-3310-model", "3310", "3880", ",MODEL=1", 126_016);
    ipl_3310(&dir);
    loads(&dir);
    // The 3370's record, whose CCW1 is a second Read IPL: rejected, so the
    // load fails with a unit check and the run ends (FE0001E).
    let dir = bed_unit("fba-3310-ipl", "3310", "3880", "", 1000);
    let e = refused(&dir);
    assert!(e.contains("FE0001E IPL from 100 failed"), "{e}");
    assert!(!e.contains("000A000000003370"), "{e}");
    for (cu, model, blocks, wanted) in [
        (
            "6310",
            "",
            1000,
            "the 3310 attaches to a 3880, not to a 6310",
        ),
        (
            "3880",
            "",
            126_017,
            "126017 blocks, more than the 3310's 126016",
        ),
        (
            "3880",
            ",MODEL=A1",
            1000,
            "A1 is not a model of the 3310 (1)",
        ),
    ] {
        let dir = bed_unit("fba-3310-refused", "3310", cu, model, blocks);
        let e = refused(&dir);
        assert!(e.contains(wanted), "{cu}{model}: {e}");
    }
}

/// Two 3370s on one plain image, each with blocks of its own, as
/// Hercules' origin and numblks make minidisks of one file (N57): both
/// attached, the file locked against other processes by the first;
/// blocks in both refused.
#[test]
fn minidisks_of_one_file() {
    let second = "[device.\"101\"]\nbackend = \"fba\"\npath = \"vol.fba\"\norigin = 1000\n";
    let two = |name: &str, extra: &str| {
        let dir = bed(name, "3880", "", 2000, extra);
        let iocp = dir.join("iocds/A0.iocp");
        let text = std::fs::read_to_string(&iocp).unwrap();
        std::fs::write(&iocp, text.replace("(100,1)", "(100,2)")).unwrap();
        dir
    };
    let dir = two("fba-minidisks", &format!("blocks = 1000\n{second}"));
    let (mut child, received) = start_with(&dir, &[]);
    let mut seen = Vec::new();
    let end = Instant::now() + Duration::from_secs(30);
    while !seen.iter().any(|l: &String| l.contains("FE0210W")) {
        seen.extend(received.try_iter());
        assert!(Instant::now() < end, "no disabled wait: {seen:?}");
        thread::sleep(Duration::from_millis(5));
    }
    assert!(!seen.iter().any(|l| l.contains("device 101")), "{seen:?}");
    let check = Command::new(env!("CARGO_BIN_EXE_ferrite"))
        .args(["dasd", "check", dir.join("vol.fba").to_str().unwrap()])
        .output()
        .unwrap();
    assert_eq!(check.status.code(), Some(12), "{check:?}");
    writeln!(child.stdin.as_mut().unwrap(), "quit").unwrap();
    let status = ended(&mut child, &seen);
    assert!(status.success(), "{status:?}: {seen:?}");
    written(&blocks(&dir, "vol.fba", None));
    // Device 101's blocks overlap device 100's.
    let dir = two(
        "fba-overlap",
        &format!(
            "blocks = 1001\n{}",
            second.replace("1000", "1000\nblocks = 10")
        ),
    );
    let e = refused(&dir);
    assert!(
        e.contains("device 101: blocks 1000 to 1000 of ")
            && e.contains("vol.fba are device 100's too")
            && e.contains("blocks of their own"),
        "{e}"
    );
    // Two 3370s on one CFBA image, both writing it: the power-on names
    // the other device, where the lock of the second open would have said
    // "another process".
    let dir = two(
        "fba-cfba-twice",
        "[device.\"101\"]\nbackend = \"fba\"\npath = \"vol.fba\"\n",
    );
    std::fs::remove_file(dir.join("vol.fba")).unwrap();
    cfba(&dir.join("vol.fba"));
    let e = refused(&dir);
    assert!(
        e.contains("device 101: ")
            && e.contains("vol.fba is opened by device 100 too, and each of them writes it")
            && !e.contains("another process"),
        "{e}"
    );
}

/// Read-only 3370s (D141): a CFBA image a killed run left open is read
/// as it is and not repaired at the end; a read-only 3370 shares a plain
/// image with one that writes another part of it, not the same blocks.
#[test]
fn read_only_3370s() {
    let power_on = |dir: &Path| {
        let d = ferrite_se::config::CpcDirectory::open(dir).unwrap();
        ferrite::power_on_reset(&d, "default", std::sync::mpsc::channel().0).map(drop)
    };
    // A read-only CFBA image that a killed run left open.
    let dir = cfba_bed("fba-read-only", "readonly = true\n");
    let mut bytes = std::fs::read(dir.join("vol.fba")).unwrap();
    bytes[515] |= 0x80;
    std::fs::write(dir.join("vol.fba"), &bytes).unwrap();
    // The load: block 0's IPL program writes block 2, which the 3370
    // refuses (channel end, device end, unit check).
    let e = refused(&dir);
    assert!(e.contains("IPL from 100 failed: Status { unit: 14"), "{e}");
    assert_eq!(std::fs::read(dir.join("vol.fba")).unwrap(), bytes);
    // Without a load, a run that ends with quit closes its images; this
    // one is not touched, the option "opened" stays.
    std::fs::create_dir_all(dir.join("profiles/reset")).unwrap();
    std::fs::write(dir.join("profiles/reset/default.toml"), "load = false\n").unwrap();
    let (mut child, received) = start_with(&dir, &[]);
    let mut seen = Vec::new();
    let end = Instant::now() + Duration::from_secs(30);
    while !seen.iter().any(|l: &String| l.contains("FE0201I")) {
        seen.extend(received.try_iter());
        assert!(Instant::now() < end, "not up: {seen:?}");
        thread::sleep(Duration::from_millis(5));
    }
    writeln!(child.stdin.as_mut().unwrap(), "quit").unwrap();
    let status = ended(&mut child, &seen);
    assert!(status.success(), "{status:?}: {seen:?}");
    assert_eq!(
        std::fs::read(dir.join("vol.fba")).unwrap(),
        bytes,
        "{seen:?}"
    );
    // Beside a 3370 that writes blocks 0 to 999 of a plain image: blocks
    // 1000 on, yes; block 999 on, no.
    let two = |name: &str, origin: u32| {
        let dir = bed(
            name,
            "3880",
            "",
            2000,
            &format!(
                "blocks = 1000\n[device.\"101\"]\nbackend = \"fba\"\npath = \"vol.fba\"\n\
                 origin = {origin}\nblocks = 10\nreadonly = true\n"
            ),
        );
        let iocp = dir.join("iocds/A0.iocp");
        let text = std::fs::read_to_string(&iocp).unwrap();
        std::fs::write(&iocp, text.replace("(100,1)", "(100,2)")).unwrap();
        dir
    };
    power_on(&two("fba-read-only-beside", 1000)).unwrap();
    let e = power_on(&two("fba-read-only-overlap", 999)).unwrap_err();
    assert!(
        e.contains("device 101: blocks 999 to 999 of ") && e.contains("are device 100's too"),
        "{e}"
    );
}

/// A read-only 3370 that opens a plain image before one that writes another
/// part of it: the file is locked exclusively from the first on, what the
/// second writes goes to its part, and the first reads its own.
#[test]
fn a_read_only_3370_before_one_that_writes() {
    use ferrite_ccw::{Start, start};
    use ferrite_mem::MainStorage;
    let dir = bed(
        "fba-read-only-first",
        "3880",
        "",
        2000,
        "blocks = 1000\nreadonly = true\n[device.\"101\"]\nbackend = \"fba\"\npath = \"vol.fba\"\n\
         origin = 1000\n",
    );
    let iocp = dir.join("iocds/A0.iocp");
    let text = std::fs::read_to_string(&iocp).unwrap();
    std::fs::write(&iocp, text.replace("(100,1)", "(100,2)")).unwrap();
    std::fs::create_dir_all(dir.join("profiles/reset")).unwrap();
    std::fs::write(dir.join("profiles/reset/default.toml"), "load = false\n").unwrap();
    let image = dir.join("vol.fba");
    let mut bytes = std::fs::read(&image).unwrap();
    bytes[5 * 512..6 * 512].fill(0x11);
    std::fs::write(&image, &bytes).unwrap();
    let d = ferrite_se::config::CpcDirectory::open(&dir).unwrap();
    let on = ferrite::power_on_reset(&d, "default", std::sync::mpsc::channel().0).unwrap();
    // Not even a shared lock beside it.
    assert!(ferrite_media::lock::open_source(&image).is_err());
    // Define Extent of the device's 1,000 blocks, Locate of block 5, and a
    // Write of it from storage or a Read of it: the unit status and the
    // storage.
    let program = |device: u16, write: bool| {
        on.machine
            .io()
            .with_device(device, |d| {
                let mem = MainStorage::new(64 * 1024);
                let (operation, command) = if write { (0x01, 0x41) } else { (0x06, 0x42) };
                let ccws = [
                    [0x63, 0, 0x10, 0x00, 0x40, 0, 0, 16],
                    [0x43, 0, 0x10, 0x10, 0x40, 0, 0, 8],
                    [command, 0, 0x20, 0x00, 0, 0, 2, 0],
                ];
                mem.write(0x100, &ccws.concat()).unwrap();
                let mut dx = [0u8; 16];
                dx[0] = 0xC0;
                dx[2..4].copy_from_slice(&512u16.to_be_bytes());
                dx[12..16].copy_from_slice(&999u32.to_be_bytes());
                mem.write(0x1000, &dx).unwrap();
                mem.write(0x1010, &[operation, 0, 0, 1, 0, 0, 0, 5])
                    .unwrap();
                mem.write(0x2000, &[if write { 0x22 } else { 0 }; 512])
                    .unwrap();
                let unit = match start(&mem, 0x100, d) {
                    Start::Completed(c) => c.unit,
                    other => panic!("{other:?}"),
                };
                let mut block = [0; 512];
                mem.read(0x2000, &mut block).unwrap();
                (unit, block)
            })
            .unwrap()
    };
    assert_eq!(program(0x101, true).0, 0x0C);
    assert_eq!(program(0x100, false), (0x0C, [0x11; 512]));
    assert_eq!(program(0x101, false), (0x0C, [0x22; 512]));
    assert_eq!(program(0x100, true).0 & 0x02, 0x02, "read-only");
    drop(on);
    bytes[1005 * 512..1006 * 512].fill(0x22);
    assert!(std::fs::read(&image).unwrap() == bytes);
}

/// The 3370's defective blocks and faults in `ferrite run` (D199 Q3,
/// Q4, A2, N2): Format Defective Block writes the sidecar beside the
/// image, the file's block numbers of each 3370 with a part of it after
/// the others' (a 3370 at origin 1000 too); a fault on a flagged block
/// no longer acts, one on another block does; `fault` refuses a
/// correctable ID field; at the next power-on the sidecar is read, and a
/// block outside the file refused.
#[test]
fn the_3370s_defective_blocks() {
    use ferrite_ccw::{Start, start};
    use ferrite_mem::MainStorage;
    let dir = bed(
        "fba-defective",
        "3880",
        "",
        2000,
        "blocks = 1000\n[device.\"101\"]\nbackend = \"fba\"\npath = \"vol.fba\"\norigin = 1000\n",
    );
    let iocp = dir.join("iocds/A0.iocp");
    let text = std::fs::read_to_string(&iocp).unwrap();
    std::fs::write(&iocp, text.replace("(100,1)", "(100,2)")).unwrap();
    let power_on = || {
        let d = ferrite_se::config::CpcDirectory::open(&dir).unwrap();
        ferrite::power_on_reset(&d, "default", std::sync::mpsc::channel().0)
    };
    // Define Extent of the device's 1,000 blocks, Locate of `operation`
    // for block `block`, and a Read of it for read data: the unit status.
    let program = |on: &ferrite::PoweredOn, device: u16, operation: u8, block: u32| {
        on.machine
            .io()
            .with_device(device, |d| {
                let mem = MainStorage::new(64 * 1024);
                let read = operation == 0x06;
                let mut ccws = vec![
                    [0x63, 0, 0x10, 0x00, 0x40, 0, 0, 16],
                    [0x43, 0, 0x10, 0x10, if read { 0x40 } else { 0 }, 0, 0, 8],
                ];
                if read {
                    ccws.push([0x42, 0, 0x20, 0x00, 0, 0, 2, 0]);
                }
                mem.write(0x100, &ccws.concat()).unwrap();
                let mut dx = [0u8; 16];
                dx[0] = 0xC0;
                dx[2..4].copy_from_slice(&512u16.to_be_bytes());
                dx[12..16].copy_from_slice(&999u32.to_be_bytes());
                mem.write(0x1000, &dx).unwrap();
                let mut l = [operation, 0, 0, 1, 0, 0, 0, 0];
                l[4..8].copy_from_slice(&block.to_be_bytes());
                mem.write(0x1010, &l).unwrap();
                match start(&mem, 0x100, d) {
                    Start::Completed(c) => c.unit,
                    other => panic!("{other:?}"),
                }
            })
            .unwrap()
    };
    let sidecar = dir.join("vol.fba.ferrite.toml");
    let named = || {
        let text = std::fs::read_to_string(&sidecar).unwrap();
        ferrite_devices::dasd::medium::Flags::parse(&text, ferrite_devices::dasd::medium::Kind::Fba)
            .unwrap()
            .blocks
    };
    let fault = |on: &ferrite::PoweredOn, n: u16, order: &str| {
        let words: Vec<&str> = order.split_whitespace().collect();
        let m = ferrite::fault(on, n, &words);
        (m.number, m.text)
    };
    let on = power_on().unwrap();
    assert!(!sidecar.exists());
    assert_eq!(program(&on, 0x100, 0x04, 7), 0x0C);
    assert_eq!(program(&on, 0x101, 0x04, 5), 0x0C);
    assert_eq!(program(&on, 0x100, 0x04, 9), 0x0C);
    assert_eq!(named(), [7, 1005, 9]);
    assert_eq!(
        fault(&on, 0x101, "block 5 data permanent"),
        (232, "device 101: fault block 5 data permanent".to_string())
    );
    assert_eq!(fault(&on, 0x101, "block 6 data permanent").0, 232);
    assert_eq!(program(&on, 0x101, 0x06, 5), 0x0C);
    assert_eq!(program(&on, 0x101, 0x06, 6), 0x0E);
    assert_eq!(
        fault(&on, 0x101, ""),
        (
            233,
            "device 101: faults: block 5 data permanent; block 6 data permanent".to_string()
        )
    );
    let (n, text) = fault(&on, 0x100, "block 3 id correctable");
    assert_eq!(n, 235);
    assert!(text.contains("correction of the ID area"), "{text}");
    drop(on);
    // The next power-on reads it: the flagged block's fault does not act.
    let on = power_on().unwrap();
    fault(&on, 0x101, "block 5 data permanent");
    assert_eq!(program(&on, 0x101, 0x06, 5), 0x0C);
    drop(on);
    std::fs::write(&sidecar, "version = 1\nblocks = [ 7, 2000 ]\n").unwrap();
    let e = power_on().err().unwrap();
    assert!(
        e.contains("vol.fba.ferrite.toml: block 2000 is not a block of the image"),
        "{e}"
    );
}
