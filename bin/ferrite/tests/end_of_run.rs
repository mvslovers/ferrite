//! The end of a run closes the media (`ferrite run`'s end: flush_all,
//! drain_all, close_all): a compressed image a program wrote to has its
//! free space and header written and its option "opened" off, though the
//! run's threads still hold the device and the process ends without
//! dropping it.

#[path = "common/scratch.rs"]
mod scratch;

use scratch::Scratch;
use std::path::Path;
use std::time::{Duration, Instant};

use ferrite::power_on_reset;
use ferrite_ccw::{Device, Start, resume, start, unit};
use ferrite_media::ckd::{CkdImage, Compression, Format, Header};
use ferrite_mem::MainStorage;
use ferrite_se::config::CpcDirectory;

/// A card of the IOCP, the continuation in column 72.
fn card(text: &str, more: bool) -> String {
    if more {
        format!("         {text:<62}X\n")
    } else {
        format!("         {text}\n")
    }
}

/// A CPC directory at `d` with a reader and a 3350 at 140 on a 3880,
/// its image `v140.cckd`.
fn cpc(d: &Path) {
    std::fs::create_dir_all(d.join("iocds")).unwrap();
    std::fs::write(
        d.join("cpc.toml"),
        "name = \"END\"\nmodel = \"3033\"\nstorage = 1\n\n[tn3270]\nport = 0\n",
    )
    .unwrap();
    let iocp = card("ID    MSG1='END'", false)
        + &card("CHPID PATH=((00,0,0)),TYPE=BY", false)
        + &card("CHPID PATH=((01,1,0)),TYPE=BL", false)
        + &card("CNTLUNIT CUNUMBR=000,PATH=00,SHARED=N,UNIT=2821,", true)
        + "               UNITADD=((0C,1))\n"
        + &card("IODEVICE ADDRESS=00C,UNIT=2540R,CUNUMBR=000", false)
        + &card("CNTLUNIT CUNUMBR=040,PATH=01,SHARED=N,UNIT=3880,", true)
        + "               UNITADD=((40,8))\n"
        + &card("IODEVICE ADDRESS=(140,1),UNIT=3350,CUNUMBR=040", false);
    std::fs::write(d.join("iocds/A0.iocp"), iocp).unwrap();
    std::fs::write(
        d.join("emio.toml"),
        "[device.\"140\"]\nbackend = \"ckd\"\npath = \"v140.cckd\"\n",
    )
    .unwrap();
    let header = Header {
        heads: 30,
        track_size: 19456,
        device_type: 0x50,
        serial: *b"000000000140",
    };
    let file = std::fs::File::options()
        .read(true)
        .write(true)
        .create_new(true)
        .open(d.join("v140.cckd"))
        .unwrap();
    drop(
        CkdImage::create_compressed(file, header, 3, Format::Compressed, Compression::None)
            .unwrap(),
    );
}

fn ccw(command: u8, address: u32, flags: u8, count: u16) -> [u8; 8] {
    let [_, a1, a2, a3] = address.to_be_bytes();
    let [c0, c1] = count.to_be_bytes();
    [command, a1, a2, a3, flags, 0, c0, c1]
}

/// Writes R1 of 80 bytes after R0 on cylinder 0, head `head`, as a
/// channel does: Seek, Search ID Equal R0, TIC, Write Count, Key and Data.
fn write_r1(device: &mut dyn Device, head: u8) -> u8 {
    const CC: u8 = 0x40;
    let mem = MainStorage::new(64 * 1024);
    let ccws = [
        ccw(0x07, 0x1000, CC, 6),
        ccw(0x31, 0x1010, CC, 5),
        ccw(0x08, 0x108, 0, 0),
        ccw(0x1D, 0x1020, 0, 88),
    ];
    mem.write(0x100, &ccws.concat()).unwrap();
    mem.write(0x1000, &[0, 0, 0, 0, 0, head]).unwrap();
    mem.write(0x1010, &[0, 0, 0, head, 0]).unwrap();
    let mut record = vec![0, 0, 0, head, 1, 0, 0, 80];
    record.extend([0x5A; 80]);
    mem.write(0x1020, &record).unwrap();
    let mut s = start(&mem, 0x100, device);
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        assert!(Instant::now() < deadline, "the program does not end");
        match s {
            Start::Waiting(w) if !device.waiting() => s = resume(&mem, w, device),
            Start::Owed(mut c) => match device.committed() {
                Some(failed) => {
                    c.unit |= failed.unwrap_or(0);
                    return c.unit;
                }
                None => std::thread::sleep(Duration::from_millis(1)),
            },
            Start::Waiting(_) => std::thread::sleep(Duration::from_millis(1)),
            Start::Completed(c) => return c.unit,
            other => panic!("{other:?}"),
        }
    }
}

/// Whether the image's file has its option "opened" on (not closed). Not
/// while the machine has it on Windows, whose locks keep every other handle
/// from reading it.
fn opened(path: &Path) -> bool {
    let file = std::fs::File::open(path).unwrap();
    CkdImage::open(file).unwrap().not_closed()
}

/// A program writes a record: after the end's flush the image is still
/// open, after the close it is closed; written again, it is open again,
/// and the next close closes it again.
#[test]
fn the_end_of_a_run_closes_the_images() {
    let base = Scratch::new("end");
    cpc(&base);
    let image = base.join("v140.cckd");
    let on = power_on_reset(
        &CpcDirectory::open(&base).unwrap(),
        "default",
        std::sync::mpsc::channel().0,
    )
    .unwrap();
    let io = on.machine.io();
    let end = unit::CHANNEL_END | unit::DEVICE_END;
    assert_eq!(io.with_device(0x140, |d| write_r1(d, 1)).unwrap(), end);
    assert!(io.flush_all().is_empty());
    if !cfg!(windows) {
        assert!(opened(&image), "written and flushed, not yet closed");
    }
    assert!(io.close_all().is_empty());
    if !cfg!(windows) {
        assert!(!opened(&image), "closed at the end of the run");
    }
    // Used again after the close: open again, and closed again.
    assert_eq!(io.with_device(0x140, |d| write_r1(d, 2)).unwrap(), end);
    assert!(io.flush_all().is_empty());
    if !cfg!(windows) {
        assert!(opened(&image));
    }
    assert!(io.close_all().is_empty());
    drop(on);
    assert!(!opened(&image));
    let _ = std::fs::remove_dir_all(&base);
}
