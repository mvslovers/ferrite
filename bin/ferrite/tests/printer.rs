//! A CPC with a 3211 printer on a 3811: a small program loads a form of
//! five lines into the FCB, with an index byte, and prints three lines,
//! command chained, spacing and skipping by the form's channels; the lines
//! arrive in the print file. The same on a 3203, which takes no notice of
//! the index. A 3211 on another control unit is refused; a 3203 on one, or of
//! another model, is not attached.

#[path = "common/scratch.rs"]
mod scratch;

use scratch::Scratch;
use std::path::Path;
use std::sync::mpsc::channel;

use ferrite::{load, power_on_reset};
use ferrite_cpc::Ended;
use ferrite_se::config::CpcDirectory;

/// The program at X'200': START I/O to 00F, TEST I/O until the device is
/// free, then a disabled wait with code X'AAAAAA'.
fn program() -> Vec<u8> {
    let mut m = vec![0u8; 0x500];
    m[0..8].copy_from_slice(&[0, 0, 0, 0, 0, 0, 0x02, 0x00]);
    m[0x48..0x4C].copy_from_slice(&[0, 0, 0x03, 0x00]);
    m[0x200..0x210].copy_from_slice(&[
        0x9C, 0x00, 0x00, 0x0F, // SIO
        0x9D, 0x00, 0x00, 0x0F, // TIO
        0x47, 0x60, 0x02, 0x04, // BC 6, back to the TIO
        0x82, 0x00, 0x02, 0x10, // LPSW of the wait PSW
    ]);
    m[0x210..0x218].copy_from_slice(&[0, 0x02, 0, 0, 0, 0xAA, 0xAA, 0xAA]);
    // Load FCB (CC, SLI); write and space 1; write and skip to channel 2;
    // write and skip to channel 1.
    m[0x300..0x320].copy_from_slice(&[
        0x63, 0x00, 0x04, 0x00, 0x60, 0x00, 0x00, 16, //
        0x09, 0x00, 0x04, 0x10, 0x40, 0x00, 0x00, 8, //
        0x91, 0x00, 0x04, 0x20, 0x40, 0x00, 0x00, 8, //
        0x89, 0x00, 0x04, 0x30, 0x00, 0x00, 0x00, 10,
    ]);
    // Index 1; channel 1 on line 1, channel 2 on line 3, five lines.
    m[0x400..0x406].copy_from_slice(&[0x81, 0x01, 0x00, 0x02, 0x00, 0x10]);
    for (at, text) in [
        (0x410, "LINE ONE"),
        (0x420, "LINE TWO"),
        (0x430, "LINE THREE"),
    ] {
        let bytes = ferrite_media::ebcdic::encode(text);
        m[at..at + bytes.len()].copy_from_slice(&bytes);
    }
    m
}

fn cpc(dir: &Path, control_unit: &str, unit: &str, index: u8) {
    std::fs::create_dir_all(dir.join("iocds")).unwrap();
    std::fs::create_dir_all(dir.join("profiles/load")).unwrap();
    std::fs::write(dir.join("cpc.toml"), "name = \"PRINT\"\nstorage = 1\n").unwrap();
    std::fs::write(
        dir.join("iocds/A0.iocp"),
        format!(
            concat!(
                "         ID    MSG1='PRINT'\n",
                "         CHPID PATH=((00,0,0)),TYPE=BY\n",
                "         CNTLUNIT CUNUMBR=000,PATH=00,SHARED=N,UNIT={},              X\n",
                "               UNITADD=((0F,1))\n",
                "         CNTLUNIT CUNUMBR=001,PATH=00,SHARED=N,UNIT=2821,              X\n",
                "               UNITADD=((0C,1))\n",
                "         IODEVICE ADDRESS=00C,UNIT=2540R,CUNUMBR=001\n",
                "         IODEVICE ADDRESS=00F,UNIT={},CUNUMBR=000\n",
            ),
            control_unit, unit
        ),
    )
    .unwrap();
    std::fs::write(
        dir.join("emio.toml"),
        "[device.\"00F\"]\nbackend = \"print-file\"\npath = \"prt00f.txt\"\n",
    )
    .unwrap();
    let mut program = program();
    program[0x400] = 0x80 | index;
    std::fs::write(dir.join("program.bin"), program).unwrap();
    std::fs::write(dir.join("program.txt"), "program.bin 0x0\n").unwrap();
    std::fs::write(
        dir.join("profiles/load/default.toml"),
        "ldipl = \"program.txt\"\n",
    )
    .unwrap();
}

fn directory(name: &str) -> Scratch {
    Scratch::new(name)
}

/// Runs the program on a printer whose FCB has the print position index
/// `index`: the print file.
fn printed(name: &str, control_unit: &str, unit: &str, index: u8) -> String {
    let path = directory(name);
    cpc(&path, control_unit, unit, index);
    let dir = CpcDirectory::open(&path).unwrap();
    let (reports, received) = channel();
    let mut on = power_on_reset(&dir, "default", reports).unwrap();
    load(&mut on, &dir, &dir.load_profile("default").unwrap()).unwrap();
    match on.machine.until_ended(&received, 0) {
        Ended::DisabledWait(psw) => assert_eq!(psw.address, 0xAA_AAAA),
        other => panic!("{other:?}"),
    }
    let text = std::fs::read_to_string(path.join("prt00f.txt")).unwrap();
    let _ = std::fs::remove_dir_all(&path);
    text
}

/// Why the power-on reset refuses the printer.
fn refused(name: &str, control_unit: &str, unit: &str) -> String {
    let path = directory(name);
    cpc(&path, control_unit, unit, 1);
    let dir = CpcDirectory::open(&path).unwrap();
    let e = power_on_reset(&dir, "default", channel().0).err().unwrap();
    let _ = std::fs::remove_dir_all(&path);
    e
}

#[test]
fn prints_by_the_fcb() {
    assert_eq!(
        printed("print-3211", "3811", "3211", 1),
        "LINE ONE\nLINE TWO\nLINE THREE\x0C"
    );
    assert_eq!(
        printed("print-3211-index", "3811", "3211", 3),
        "  LINE ONE\n  LINE TWO\n  LINE THREE\x0C"
    );
}

#[test]
fn a_3203_prints_by_the_fcb_without_its_index() {
    for (name, unit) in [
        ("print-3203", "3203"),
        ("print-3203-4", "3203,MODEL=4"),
        ("print-3203-5", "3203,MODEL=5"),
    ] {
        assert_eq!(
            printed(name, "3203", unit, 3),
            "LINE ONE\nLINE TWO\nLINE THREE\x0C",
            "{unit}"
        );
    }
}

#[test]
fn the_3211_attaches_to_a_3811() {
    let e = refused("print-2821", "2821", "3211");
    assert!(e.contains("the 3211 attaches to a 3811"), "{e}");
}

/// A 3203 that Ferrite does not model is told and not attached, and the CPC
/// starts, as it did before the 3203 was modelled.
#[test]
fn another_3203_is_not_attached() {
    for (name, control_unit, unit, why) in [
        (
            "print-3203-2821",
            "2821",
            "3203",
            "the 3203 attaches to a control unit 3203, not to a 2821",
        ),
        (
            "print-3203-2",
            "3203",
            "3203,MODEL=2",
            "MODEL=2 of the 3203 is not modelled, only 4 and 5",
        ),
    ] {
        let path = directory(name);
        cpc(&path, control_unit, unit, 1);
        // Without a print file either, FE0103W alone names it.
        std::fs::write(path.join("emio.toml"), "").unwrap();
        let dir = CpcDirectory::open(&path).unwrap();
        let on = power_on_reset(&dir, "default", channel().0).unwrap();
        assert_eq!(on.unattached[&0x00F], why);
        let notes: Vec<String> = on.notes.iter().map(ToString::to_string).collect();
        let of: Vec<&String> = notes.iter().filter(|n| n.contains("00F")).collect();
        assert_eq!(
            of,
            [&format!("FE0103W device 00F: {why}, not attached")],
            "{notes:?}"
        );
        drop(on);
        let _ = std::fs::remove_dir_all(&path);
    }
}
