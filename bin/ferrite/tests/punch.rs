//! A CPC with card punches: a small program punches two cards, command
//! chained, on a 2540 punch and on a 3525, and the cards arrive in their
//! punch files, as text and in binary.

#[path = "common/scratch.rs"]
mod scratch;

use scratch::Scratch;
use std::path::Path;
use std::sync::mpsc::channel;

use ferrite::{load, power_on_reset};
use ferrite_cpc::Ended;
use ferrite_se::config::CpcDirectory;

/// The program at X'200': START I/O to the punch, TEST I/O until the
/// device is free, then a disabled wait with code X'AAAAAA'.
fn program(device: u16) -> Vec<u8> {
    let mut m = vec![0u8; 0x500];
    // The PSW of the IPL: BC mode, disabled, at X'200'.
    m[0..8].copy_from_slice(&[0, 0, 0, 0, 0, 0, 0x02, 0x00]);
    // The CAW: key 0, the channel program at X'300'.
    m[0x48..0x4C].copy_from_slice(&[0, 0, 0x03, 0x00]);
    let [d0, d1] = device.to_be_bytes();
    m[0x200..0x210].copy_from_slice(&[
        0x9C, 0x00, d0, d1, // SIO
        0x9D, 0x00, d0, d1, // TIO
        0x47, 0x60, 0x02, 0x04, // BC 6, back to the TIO
        0x82, 0x00, 0x02, 0x10, // LPSW of the wait PSW
    ]);
    m[0x210..0x218].copy_from_slice(&[0, 0x02, 0, 0, 0, 0xAA, 0xAA, 0xAA]);
    // A card of 80 bytes to stacker 1, command chained to one of five
    // bytes (SLI) to stacker 2.
    m[0x300..0x310].copy_from_slice(&[
        0x01, 0x00, 0x04, 0x00, 0x40, 0x00, 0x00, 80, //
        0x41, 0x00, 0x04, 0x50, 0x20, 0x00, 0x00, 5,
    ]);
    let mut card = ferrite_media::ebcdic::encode("//PUNCH   JOB");
    card.resize(80, 0x40);
    m[0x400..0x450].copy_from_slice(&card);
    m[0x450..0x455].copy_from_slice(&ferrite_media::ebcdic::encode("HELLO"));
    m
}

fn cpc(dir: &Path, device: u16) {
    std::fs::create_dir_all(dir.join("iocds")).unwrap();
    std::fs::create_dir_all(dir.join("profiles/load")).unwrap();
    std::fs::write(dir.join("cpc.toml"), "name = \"PUNCH\"\nstorage = 1\n").unwrap();
    std::fs::write(
        dir.join("iocds/A0.iocp"),
        concat!(
            "         ID    MSG1='PUNCH'\n",
            "         CHPID PATH=((00,0,0)),TYPE=BY\n",
            "         CNTLUNIT CUNUMBR=000,PATH=00,SHARED=N,UNIT=2821,              X\n",
            "               UNITADD=((0C,4))\n",
            "         CNTLUNIT CUNUMBR=001,PATH=00,SHARED=N,UNIT=3525,              X\n",
            "               UNITADD=((1D,1))\n",
            "         IODEVICE ADDRESS=00C,UNIT=2540R,CUNUMBR=000\n",
            "         IODEVICE ADDRESS=00D,UNIT=2540P,CUNUMBR=000\n",
            "         IODEVICE ADDRESS=01D,UNIT=3525,CUNUMBR=001\n",
        ),
    )
    .unwrap();
    std::fs::write(
        dir.join("emio.toml"),
        concat!(
            "[device.\"00D\"]\nbackend = \"punch-file\"\npath = \"pch00d.txt\"\n",
            "[device.\"01D\"]\nbackend = \"punch-file\"\npath = \"pch01d.bin\"\n",
            "format = \"binary\"\n",
        ),
    )
    .unwrap();
    std::fs::write(dir.join("program.bin"), program(device)).unwrap();
    std::fs::write(dir.join("program.txt"), "program.bin 0x0\n").unwrap();
    std::fs::write(
        dir.join("profiles/load/default.toml"),
        "ldipl = \"program.txt\"\n",
    )
    .unwrap();
}

fn run(dir: &Path) {
    let dir = CpcDirectory::open(dir).unwrap();
    let (reports, received) = channel();
    let mut on = power_on_reset(&dir, "default", reports).unwrap();
    load(&mut on, &dir, &dir.load_profile("default").unwrap()).unwrap();
    match on.machine.until_ended(&received, 0) {
        Ended::DisabledWait(psw) => assert_eq!(psw.address, 0xAA_AAAA),
        other => panic!("{other:?}"),
    }
}

fn directory(name: &str) -> Scratch {
    Scratch::new(name)
}

#[test]
fn punches_to_files() {
    let dir = directory("punch-2540");
    cpc(&dir, 0x00D);
    run(&dir);
    assert_eq!(
        std::fs::read_to_string(dir.join("pch00d.txt")).unwrap(),
        "//PUNCH   JOB\nHELLO\n"
    );
    let _ = std::fs::remove_dir_all(&dir);

    let dir = directory("punch-3525");
    cpc(&dir, 0x01D);
    run(&dir);
    let cards = std::fs::read(dir.join("pch01d.bin")).unwrap();
    assert_eq!(cards.len(), 160);
    assert_eq!(&cards[80..85], &ferrite_media::ebcdic::encode("HELLO")[..]);
    assert!(cards[85..].iter().all(|&b| b == 0x40));
    let _ = std::fs::remove_dir_all(&dir);
}

/// The punch file cannot be written (`/dev/full`): the first card's
/// command ends as it does, the chained one gets unit check, the operator
/// is told once, and the end of the run says that the card is lost.
#[test]
#[cfg(target_os = "linux")]
fn a_card_that_cannot_be_written_is_told() {
    use ferrite_cpc::Input;
    let dir = directory("punch-full");
    cpc(&dir, 0x00D);
    std::os::unix::fs::symlink("/dev/full", dir.join("pch00d.txt")).unwrap();
    let d = CpcDirectory::open(&dir).unwrap();
    let (reports, received) = channel();
    let mut on = power_on_reset(&d, "default", reports).unwrap();
    load(&mut on, &d, &d.load_profile("default").unwrap()).unwrap();
    let end = std::time::Instant::now() + std::time::Duration::from_secs(30);
    let (mut ended, mut told) = (false, Vec::new());
    while !ended || told.is_empty() {
        let left = end.saturating_duration_since(std::time::Instant::now());
        match received.recv_timeout(left).expect("no message or no end") {
            Input::Medium { device, failure } => {
                told.push(ferrite::medium(device, failure.as_ref()).to_string());
            }
            Input::Cpu { report, .. } => {
                ended |= matches!(report, ferrite_cpc::Report::Ended(Ended::DisabledWait(_)));
            }
            _ => {}
        }
    }
    assert_eq!(told.len(), 1, "{told:?}");
    assert!(
        told[0].starts_with("FE0505E 00D: writing to its medium failed: ")
            && told[0].contains("pch00d.txt: ")
            && told[0].contains("not ready (intervention required)"),
        "{told:?}"
    );
    // The CSW: unit check at the second CCW.
    let mut csw = [0u8; 8];
    on.machine.paused(|_, m| m.read(0x40, &mut csw)).unwrap();
    assert_eq!(csw[1..5], [0x00, 0x03, 0x10, 0x02], "{csw:02X?}");
    let mut last = Vec::new();
    assert!(ferrite::power_off(
        &mut on.machine,
        &on.nje_links,
        &on.socket_punches,
        false,
        |m| last.push(m.to_string()),
        |_| ()
    ));
    assert_eq!(last.len(), 1, "{last:?}");
    assert!(last[0].contains("changes are lost"), "{last:?}");
    drop(on);
    let _ = std::fs::remove_dir_all(&dir);
}
