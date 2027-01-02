//! Shared DASD between two CPCs (D135): CPC A serves its drive
//! with `[device-server]`, CPC B reaches it with the backend `ckd-remote`
//! (a 3370 with `fba-remote`, D213),
//! both in this process.

#[path = "../../../crates/host/src/free_port.rs"]
mod free_port;
#[path = "common/scratch.rs"]
mod scratch;

use free_port::free_port;
use scratch::Scratch;
use std::io::{Read, Write};
use std::net::{Shutdown, TcpListener, TcpStream};
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use ferrite::{load, power_on_reset};
use ferrite_ccw::{Device, Start, resume, start, unit};
use ferrite_media::ckd::{CkdImage, Compression, Format, Header, Record, Track};
use ferrite_mem::MainStorage;
use ferrite_se::config::{CpcDirectory, LoadProfile};

/// A card of the IOCP, the continuation in column 72.
fn card(text: &str, more: bool) -> String {
    if more {
        format!("         {text:<62}X\n")
    } else {
        format!("         {text}\n")
    }
}

/// A CPC directory at `d`: `cpc.toml` with `extra`, an IOCP of a reader
/// and the 3880s 040 and 050, with `unit` at 140 and a 3350 at 150, and
/// `emio.toml`.
fn cpc(d: &Path, name: &str, extra: &str, unit: &str, emio: &str) {
    std::fs::create_dir_all(d.join("iocds")).unwrap();
    std::fs::create_dir_all(d.join("profiles/load")).unwrap();
    std::fs::write(
        d.join("cpc.toml"),
        format!("name = \"{name}\"\nmodel = \"3033\"\nstorage = 1\n\n[tn3270]\nport = 0\n{extra}"),
    )
    .unwrap();
    std::fs::write(
        d.join("profiles/load/default.toml"),
        "ldipl = \"prog.txt\"\n",
    )
    .unwrap();
    let iocp = card("ID    MSG1='SHARED'", false)
        + &card("CHPID PATH=((00,0,0)),TYPE=BY", false)
        + &card("CHPID PATH=((01,1,0)),TYPE=BL", false)
        + &card("CNTLUNIT CUNUMBR=000,PATH=00,SHARED=N,UNIT=2821,", true)
        + "               UNITADD=((0C,1))\n"
        + &card("IODEVICE ADDRESS=00C,UNIT=2540R,CUNUMBR=000", false)
        + &card("CNTLUNIT CUNUMBR=040,PATH=01,SHARED=N,UNIT=3880,", true)
        + "               UNITADD=((40,8))\n"
        + &card(
            &format!("IODEVICE ADDRESS=(140,1),UNIT={unit},CUNUMBR=040"),
            false,
        )
        + &card("CNTLUNIT CUNUMBR=050,PATH=01,SHARED=N,UNIT=3880,", true)
        + "               UNITADD=((50,8))\n"
        + &card("IODEVICE ADDRESS=(150,1),UNIT=3350,CUNUMBR=050", false);
    std::fs::write(d.join("iocds/A0.iocp"), iocp).unwrap();
    std::fs::write(d.join("emio.toml"), emio).unwrap();
}

/// A 3350 volume of three cylinders.
fn volume(path: &Path) {
    volume_of(path, 0x50, 30, 19456);
}

/// A volume of three cylinders of the device type's last two digits, its
/// heads and the track size of its image.
fn volume_of(path: &Path, device_type: u8, heads: u32, track_size: u32) {
    let header = Header {
        heads,
        track_size,
        device_type,
        serial: *b"000000000001",
    };
    let file = std::fs::File::options()
        .read(true)
        .write(true)
        .create_new(true)
        .open(path)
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

/// Runs the CCWs at X'100' on `device` to the program's end, as a channel
/// does; the outcome and the storage.
fn program(
    device: &mut dyn Device,
    ccws: &[[u8; 8]],
    data: &[(u64, &[u8])],
) -> (Start, MainStorage) {
    let mem = MainStorage::new(64 * 1024);
    mem.write(0x100, &ccws.concat()).unwrap();
    for (a, b) in data {
        mem.write(*a, b).unwrap();
    }
    let mut s = start(&mem, 0x100, device);
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        assert!(Instant::now() < deadline, "the program does not end");
        match s {
            Start::Waiting(w) if !device.waiting() => s = resume(&mem, w, device),
            Start::Owed(mut c) => match device.committed() {
                Some(failed) => {
                    c.unit |= failed.unwrap_or(0);
                    return (Start::Completed(c), mem);
                }
                None => std::thread::sleep(Duration::from_millis(1)),
            },
            Start::Waiting(_) => std::thread::sleep(Duration::from_millis(1)),
            other => return (other, mem),
        }
    }
}

const END: u8 = unit::CHANNEL_END | unit::DEVICE_END;

fn ended(s: Start) -> u8 {
    match s {
        Start::Completed(c) => c.unit,
        Start::Immediate { unit, .. } => unit,
        other => panic!("{other:?}"),
    }
}

fn busy(s: &Start) -> bool {
    matches!(
        s,
        Start::Rejected {
            unit: unit::BUSY,
            ..
        }
    )
}

/// CPC A serves its drive 140, whose 3880 has a channel-switch feature,
/// and not 150, whose 3880 has none (FE0111I); CPC B reaches 140 through
/// the server: Sense ID through the server; B's reservation makes the
/// drive busy to A, whose device end follows B's release; A's makes it
/// busy to B, and B's device end follows. B's system reset (by its load,
/// or `reset normal|clear`) releases B's reservation. A device not served, and a device of another type than
/// the IOCP's, are refused at B's power-on reset.
#[test]
fn shared_dasd_between_two_cpcs() {
    let base = Scratch::new("shared");
    let (a, b) = (base.join("a"), base.join("b"));
    let port = free_port();
    cpc(
        &a,
        "TA",
        &format!(
            "\n[device-server]\nport = {port}\n\n[control-unit.\"040\"]\nfeatures = [\"two-channel-switch-pair\"]\n"
        ),
        "3350",
        "[device.\"140\"]\nbackend = \"ckd\"\npath = \"v140.cckd\"\n\n\
         [device.\"150\"]\nbackend = \"ckd\"\npath = \"v150.cckd\"\n",
    );
    volume(&a.join("v140.cckd"));
    volume(&a.join("v150.cckd"));
    let on_a = power_on_reset(
        &CpcDirectory::open(&a).unwrap(),
        "default",
        std::sync::mpsc::channel().0,
    )
    .unwrap();
    let served: Vec<String> = on_a.notes.iter().map(ToString::to_string).collect();
    assert!(
        served
            .iter()
            .any(|n| n.starts_with("FE0111I")
                && n.ends_with(&format!("127.0.0.1:{port}: drives 140"))),
        "{served:?}"
    );
    let remote = |device: &str| {
        format!(
            "[device.\"140\"]\nbackend = \"ckd-remote\"\nserver = \"127.0.0.1:{port}\"\ndevice = \"{device}\"\n"
        )
    };
    cpc(&b, "TB", "", "3350", &remote("140"));
    let on_b = power_on_reset(
        &CpcDirectory::open(&b).unwrap(),
        "default",
        std::sync::mpsc::channel().0,
    )
    .unwrap();
    let on_a_io = on_a.machine.io();
    let on_b_io = on_b.machine.io();
    // Sense ID through the server: the 3350 on the 3880.
    let id = on_b_io
        .with_device(0x140, |d| {
            let (s, mem) = program(d, &[ccw(0xE4, 0x2000, 0, 7)], &[]);
            assert_eq!(ended(s), END);
            let mut id = [0u8; 7];
            mem.read(0x2000, &mut id).unwrap();
            id
        })
        .unwrap();
    assert_eq!(id, [0xFF, 0x38, 0x80, 0x01, 0x33, 0x50, 0x00]);
    let seek: [u8; 6] = [0, 0, 0, 0, 0, 1];
    let reserve = [ccw(0xB4, 0x2000, 0, 24)];
    let release = [ccw(0x94, 0x2000, 0, 24)];
    let seek_ccw = [ccw(0x07, 0x1000, 0, 6)];
    // B reserves: busy to A until B releases; A's device end then.
    on_b_io
        .with_device(0x140, |d| {
            assert_eq!(ended(program(d, &reserve, &[]).0), END)
        })
        .unwrap();
    on_a_io
        .with_device(0x140, |d| {
            assert!(busy(&program(d, &seek_ccw, &[(0x1000, &seek)]).0));
            assert_eq!(d.status(), None);
        })
        .unwrap();
    on_b_io
        .with_device(0x140, |d| {
            assert_eq!(ended(program(d, &release, &[]).0), END)
        })
        .unwrap();
    on_a_io
        .with_device(0x140, |d| assert_eq!(d.status(), Some(unit::DEVICE_END)))
        .unwrap();
    // A reserves: busy to B, TEST I/O's question too; B's device end
    // follows A's release.
    on_a_io
        .with_device(0x140, |d| {
            assert_eq!(ended(program(d, &reserve, &[]).0), END)
        })
        .unwrap();
    on_b_io
        .with_device(0x140, |d| {
            assert!(busy(&program(d, &seek_ccw, &[(0x1000, &seek)]).0));
            assert_eq!(d.busy_elsewhere(), unit::BUSY);
        })
        .unwrap();
    on_a_io
        .with_device(0x140, |d| {
            assert_eq!(ended(program(d, &release, &[]).0), END)
        })
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(10);
    while on_b_io.with_device(0x140, |d| d.status()).unwrap() != Some(unit::DEVICE_END) {
        assert!(Instant::now() < deadline, "B's device end");
        std::thread::sleep(Duration::from_millis(1));
    }
    // B's system reset, as by its load or `reset normal|clear`, releases
    // B's reservation.
    on_b_io
        .with_device(0x140, |d| {
            assert_eq!(ended(program(d, &reserve, &[]).0), END)
        })
        .unwrap();
    on_a_io
        .with_device(0x140, |d| {
            assert!(busy(&program(d, &seek_ccw, &[(0x1000, &seek)]).0))
        })
        .unwrap();
    on_b_io.reset();
    let deadline = Instant::now() + Duration::from_secs(10);
    while on_a_io
        .with_device(0x140, |d| {
            busy(&program(d, &seek_ccw, &[(0x1000, &seek)]).0)
        })
        .unwrap()
    {
        assert!(Instant::now() < deadline, "the release of B's reset");
        std::thread::sleep(Duration::from_millis(1));
    }
    // Refused: a device not served; a device of another type.
    let c = base.join("c");
    cpc(&c, "TC", "", "3350", &remote("150"));
    let e = power_on_reset(
        &CpcDirectory::open(&c).unwrap(),
        "default",
        std::sync::mpsc::channel().0,
    )
    .err()
    .unwrap();
    assert!(e.contains("device 150 is not served"), "{e}");
    let d3 = base.join("d");
    cpc(&d3, "TD", "", "3330", &remote("140"));
    let e = power_on_reset(
        &CpcDirectory::open(&d3).unwrap(),
        "default",
        std::sync::mpsc::channel().0,
    )
    .err()
    .unwrap();
    assert!(e.contains("is no 3330"), "{e}");
    drop((on_a, on_b));
    let _ = std::fs::remove_dir_all(&base);
}

/// `devices` of `[device-server]` (D274): the drives it lists are served
/// and no other, neither one behind a channel switch nor one on a 3990. A
/// CPC that asks for a drive left out is refused in the words for a number
/// that is not there. A listed drive that cannot be served is told with
/// its reason (FE0122W), and a list that leaves no drive serves none.
#[test]
fn only_the_listed_drives_are_served() {
    let base = Scratch::new("shared-listed");
    let b = base.join("b");
    // Each power-on reset has a directory of its own, as the thread of the
    // server holds the volumes of the last one in this process. In each:
    // the 3350s 140 and 141 on the 3880 040, 141 without a volume; the
    // 3380 150 on the 3990 050.
    let resets = std::cell::Cell::new(0);
    let reset = |devices: &str, switched: bool| {
        resets.set(resets.get() + 1);
        let a = base.join(format!("a{}", resets.get()));
        let feature = if switched {
            "[control-unit.\"040\"]\nfeatures = [\"two-channel-switch-pair\"]\n"
        } else {
            ""
        };
        cpc(
            &a,
            "TA",
            &format!("\n[device-server]\nport = 0\n{devices}\n{feature}"),
            "3350",
            "[device.\"140\"]\nbackend = \"ckd\"\npath = \"v140.cckd\"\n\n\
             [device.\"150\"]\nbackend = \"ckd\"\npath = \"v150.cckd\"\n",
        );
        volume(&a.join("v140.cckd"));
        volume_of(&a.join("v150.cckd"), 0x80, 15, 47616);
        let path = a.join("iocds/A0.iocp");
        let mut iocp = std::fs::read_to_string(&path).unwrap();
        for (from, to) in [
            ("ADDRESS=(140,1)", "ADDRESS=(140,2)"),
            (
                "CUNUMBR=050,PATH=01,SHARED=N,UNIT=3880",
                "CUNUMBR=050,PATH=01,SHARED=N,UNIT=3990",
            ),
            ("ADDRESS=(150,1),UNIT=3350", "ADDRESS=(150,1),UNIT=3380"),
        ] {
            assert!(iocp.contains(from), "{iocp}");
            iocp = iocp.replace(from, to);
        }
        std::fs::write(path, iocp).unwrap();
        power_on_reset(
            &CpcDirectory::open(&a).unwrap(),
            "default",
            std::sync::mpsc::channel().0,
        )
    };
    // What a power-on reset says of the server, and its port.
    let said = |devices: &str, switched: bool| {
        let on = reset(devices, switched).unwrap();
        let notes: Vec<String> = on.notes.iter().map(ToString::to_string).collect();
        let server = notes.iter().find(|n| n.starts_with("FE0111I")).unwrap();
        let (port, text) = server
            .strip_prefix("FE0111I device server on 127.0.0.1:")
            .and_then(|s| s.split_once(": "))
            .unwrap();
        let left: Vec<String> = notes
            .iter()
            .filter(|n| n.starts_with("FE0122W"))
            .cloned()
            .collect();
        (on, port.to_string(), text.to_string(), left)
    };
    let warning = |n: &str, why: &str| {
        format!("FE0122W device {n}: in `devices` of [device-server], but not served: {why}")
    };

    // Without the key both are served, as before there was one.
    let (on, _, text, left) = said("", true);
    assert_eq!((text.as_str(), left.len()), ("drives 140, 150", 0));
    drop(on);

    // Each alone; the other, and a number that is nowhere, are refused in
    // the same words.
    for (listed, other, unit) in [("150", "140", "3350"), ("140", "150", "3380")] {
        let (on, port, text, left) = said(&format!("devices = [\"{listed}\"]"), true);
        assert_eq!((text, left.len()), (format!("drives {listed}"), 0));
        for asked in [other, "17F"] {
            cpc(
                &b,
                "TB",
                "",
                unit,
                &format!(
                    "[device.\"140\"]\nbackend = \"ckd-remote\"\n\
                     server = \"127.0.0.1:{port}\"\ndevice = \"{asked}\"\n"
                ),
            );
            let e = power_on_reset(
                &CpcDirectory::open(&b).unwrap(),
                "default",
                std::sync::mpsc::channel().0,
            )
            .err()
            .unwrap();
            assert!(e.ends_with(&format!("device {asked} is not served")), "{e}");
        }
        drop(on);
    }

    // Nothing that is listed can be served, for four reasons: then 150 on
    // its 3990 is not served either.
    let (on, _, text, left) = said("devices = [\"140\", \"141\", \"00c\", \"154\"]", false);
    assert_eq!(
        text,
        "no drive to serve (none that `devices` of [device-server] in cpc.toml lists can be \
         served)"
    );
    assert_eq!(
        left,
        [
            warning("00C", "a 2540R is no disk"),
            warning(
                "140",
                "its storage control has no channel-switch feature (`features` of \
                 [control-unit.\"040\"] in cpc.toml)"
            ),
            warning("141", "not attached: no volume in emio.toml"),
            warning("154", "not in the IOCDS A0"),
        ]
    );
    drop(on);

    // An empty list serves none.
    let (on, _, text, left) = said("devices = []", true);
    assert_eq!(
        text,
        "no drive to serve (`devices` of [device-server] in cpc.toml is empty)"
    );
    assert!(left.is_empty(), "{left:?}");
    drop(on);

    // An entry that is no device number is refused.
    let e = reset("devices = [\"USER00\"]", true).err().unwrap();
    assert!(
        e.contains("cpc.toml: [device-server] devices: \"USER00\" is not 000 to FFF"),
        "{e}"
    );
    let _ = std::fs::remove_dir_all(&base);
}

/// CPC B loads from A's drive 140 through the server (N50):
/// the load's Read IPL is answered at once, the Read Data it chains to and
/// the program's ending come through the channel's path of a device that
/// waits. The PSW comes from location 0 with the I/O address in its bytes
/// 2-3 (BC mode), also stored at 2-3, and R2 is in storage. Before N50
/// the load failed as from a device that waits (FE0300E "Waits").
#[test]
fn a_load_from_a_served_drive() {
    let base = Scratch::new("shared-load");
    let (a, b) = (base.join("a"), base.join("b"));
    let port = free_port();
    cpc(
        &a,
        "LA",
        &format!(
            "\n[device-server]\nport = {port}\n\n[control-unit.\"040\"]\nfeatures = [\"two-channel-switch-pair\"]\n"
        ),
        "3350",
        "[device.\"140\"]\nbackend = \"ckd\"\npath = \"v140.cckd\"\n\n\
         [device.\"150\"]\nbackend = \"ckd\"\npath = \"v150.cckd\"\n",
    );
    volume(&a.join("v140.cckd"));
    volume(&a.join("v150.cckd"));
    // Track 0 of 140: R1, the IPL record (a BC-mode PSW of a disabled
    // wait, and a Read Data of R2 into X'400'), and R2.
    let text: Vec<u8> = (0..80u8).collect();
    {
        let file = std::fs::File::options()
            .read(true)
            .write(true)
            .open(a.join("v140.cckd"))
            .unwrap();
        let mut image = CkdImage::open(file).unwrap();
        let size = image.header().track_size as usize;
        let mut ipl1 = vec![0x00, 0x02, 0x00, 0x00, 0x00, 0x00, 0x12, 0x34];
        ipl1.extend(ccw(0x06, 0x400, 0x20, 80));
        ipl1.extend([0; 8]);
        let record = |record, data| Record {
            overflow: false,
            cylinder: 0,
            head: 0,
            record,
            key: Vec::new(),
            data,
        };
        let mut track = Track::empty(0, 0);
        track.records.push(record(1, ipl1));
        track.records.push(record(2, text.clone()));
        image
            .write_track(0, 0, &track.to_bytes(size).unwrap())
            .unwrap();
        image.flush().unwrap();
    }
    let on_a = power_on_reset(
        &CpcDirectory::open(&a).unwrap(),
        "default",
        std::sync::mpsc::channel().0,
    )
    .unwrap();
    cpc(
        &b,
        "LB",
        "",
        "3350",
        &format!("[device.\"140\"]\nbackend = \"ckd-remote\"\nserver = \"127.0.0.1:{port}\"\n"),
    );
    let dir_b = CpcDirectory::open(&b).unwrap();
    let mut on_b = power_on_reset(&dir_b, "default", std::sync::mpsc::channel().0).unwrap();
    let profile = LoadProfile {
        description: None,
        address: Some("140".into()),
        ldipl: None,
        clear: false,
        stop: false,
        script: None,
    };
    load(&mut on_b, &dir_b, &profile).unwrap();
    let psw = on_b.machine.with_cpu(0, |c, _| c.psw.to_bytes());
    assert_eq!(psw, [0x00, 0x02, 0x01, 0x40, 0x00, 0x00, 0x12, 0x34]);
    let mut stored = [0u8; 80];
    on_b.machine.mem.read(0x400, &mut stored).unwrap();
    assert_eq!(stored.to_vec(), text);
    let mut at2 = [0u8; 2];
    on_b.machine.mem.read(2, &mut at2).unwrap();
    assert_eq!(at2, [0x01, 0x40]);
    drop((on_a, on_b));
    let _ = std::fs::remove_dir_all(&base);
}

/// A 3370 served to another CPC (D213 Q6): CPC A serves its 3370 at 140,
/// whose 3880 has a channel-switch feature; CPC B reaches it with
/// `fba-remote` (FE0217I names the image's blocks). B writes a block that
/// A reads; B's reservation makes the drive busy to A, whose device end
/// follows B's release. A 3370 with `ckd-remote`, and another FBA drive
/// with `fba-remote`, are refused at B's power-on reset.
#[test]
fn a_3370_shared_between_two_cpcs() {
    let base = Scratch::new("shared-3370");
    let (a, b) = (base.join("a"), base.join("b"));
    let port = free_port();
    cpc(
        &a,
        "TA",
        &format!(
            "\n[device-server]\nport = {port}\n\n[control-unit.\"040\"]\nfeatures = [\"two-channel-switch-pair\"]\n"
        ),
        "3370",
        "[device.\"140\"]\nbackend = \"fba\"\npath = \"f140.fba\"\n\n\
         [device.\"150\"]\nbackend = \"ckd\"\npath = \"v150.cckd\"\n",
    );
    std::fs::write(a.join("f140.fba"), vec![0u8; 1000 * 512]).unwrap();
    volume(&a.join("v150.cckd"));
    let on_a = power_on_reset(
        &CpcDirectory::open(&a).unwrap(),
        "default",
        std::sync::mpsc::channel().0,
    )
    .unwrap();
    let served: Vec<String> = on_a.notes.iter().map(ToString::to_string).collect();
    assert!(
        served
            .iter()
            .any(|n| n.starts_with("FE0111I")
                && n.ends_with(&format!("127.0.0.1:{port}: drives 140"))),
        "{served:?}"
    );
    let remote = |backend: &str| {
        format!("[device.\"140\"]\nbackend = \"{backend}\"\nserver = \"127.0.0.1:{port}\"\n")
    };
    cpc(&b, "TB", "", "3370", &remote("fba-remote"));
    let (tx, rx) = std::sync::mpsc::channel();
    let on_b = power_on_reset(&CpcDirectory::open(&b).unwrap(), "default", tx).unwrap();
    let told: Vec<String> = rx
        .try_iter()
        .filter_map(|i| match i {
            ferrite_cpc::Input::Connection { text, .. } => Some(text),
            _ => None,
        })
        .collect();
    assert!(
        told.iter().any(|t| t.ends_with(&format!(
            "device 140 of the device server 127.0.0.1:{port}, its image of 1000 blocks"
        ))),
        "{told:?}"
    );
    let on_a_io = on_a.machine.io();
    let on_b_io = on_b.machine.io();
    // B's control unit of the drive is shared: TEST I/O and HALT I/O ask
    // the server whether another interface holds the drive, and a load
    // waits for the server's answers (D135).
    assert!(
        on_b_io
            .control_units()
            .iter()
            .any(|c| c.number() == Some(0x040) && c.shared())
    );
    // Sense ID through the server: the 3370 on the 3880.
    let id = on_b_io
        .with_device(0x140, |d| {
            let (s, mem) = program(d, &[ccw(0xE4, 0x2000, 0, 7)], &[]);
            assert_eq!(ended(s), END);
            let mut id = [0u8; 7];
            mem.read(0x2000, &mut id).unwrap();
            id
        })
        .unwrap();
    assert_eq!(id, [0xFF, 0x38, 0x80, 0x01, 0x33, 0x70, 0x00]);
    // B writes block 7, A reads it.
    let extent = |mask: u8| {
        let mut p = [0u8; 16];
        p[0] = mask;
        p[2..4].copy_from_slice(&512u16.to_be_bytes());
        p[12..16].copy_from_slice(&999u32.to_be_bytes());
        p
    };
    let block = |command: u8| {
        [
            ccw(0x63, 0x1000, 0x40, 16),
            ccw(0x43, 0x1010, 0x40, 8),
            ccw(command, 0x2000, 0, 512),
        ]
    };
    let (dx, loc) = (extent(0xC0), [0x01, 0, 0, 1, 0, 0, 0, 7]);
    on_b_io
        .with_device(0x140, |d| {
            let (s, _) = program(
                d,
                &block(0x41),
                &[(0x1000, &dx), (0x1010, &loc), (0x2000, &[0x5A; 512])],
            );
            assert_eq!(ended(s), END);
        })
        .unwrap();
    let (dx, loc) = (extent(0x40), [0x06, 0, 0, 1, 0, 0, 0, 7]);
    on_a_io
        .with_device(0x140, |d| {
            let (s, mem) = program(d, &block(0x42), &[(0x1000, &dx), (0x1010, &loc)]);
            assert_eq!(ended(s), END);
            let mut b = [0u8; 512];
            mem.read(0x2000, &mut b).unwrap();
            assert_eq!(b, [0x5A; 512]);
        })
        .unwrap();
    // B reserves: busy to A until B releases; A's device end then.
    let reserve = [ccw(0xB4, 0x2000, 0, 24)];
    let release = [ccw(0x94, 0x2000, 0, 24)];
    let noop = [ccw(0x03, 0, 0, 1)];
    on_b_io
        .with_device(0x140, |d| {
            assert_eq!(ended(program(d, &reserve, &[]).0), END)
        })
        .unwrap();
    on_a_io
        .with_device(0x140, |d| {
            assert!(busy(&program(d, &noop, &[]).0));
            assert_eq!(d.status(), None);
        })
        .unwrap();
    on_b_io
        .with_device(0x140, |d| {
            assert_eq!(ended(program(d, &release, &[]).0), END)
        })
        .unwrap();
    on_a_io
        .with_device(0x140, |d| assert_eq!(d.status(), Some(unit::DEVICE_END)))
        .unwrap();
    // `offload` refuses a drive of another CPC (D197).
    assert_eq!(ferrite::offload(&on_b, 0x140).number, 230);
    // Refused: a 3370 with ckd-remote; an 0671 with fba-remote.
    let c = base.join("c");
    cpc(&c, "TC", "", "3370", &remote("ckd-remote"));
    let e = power_on_reset(
        &CpcDirectory::open(&c).unwrap(),
        "default",
        std::sync::mpsc::channel().0,
    )
    .err()
    .unwrap();
    assert!(
        e.contains(
            "device 140: ckd-remote is for a CKD drive; a 3370 of another CPC is fba-remote"
        ),
        "{e}"
    );
    let d4 = base.join("d");
    cpc(&d4, "TD", "", "0671", &remote("fba-remote"));
    let e = power_on_reset(
        &CpcDirectory::open(&d4).unwrap(),
        "default",
        std::sync::mpsc::channel().0,
    )
    .err()
    .unwrap();
    assert!(
        e.contains("device 140: fba-remote is for a 3370; the 0671 has one path"),
        "{e}"
    );
    let e5 = base.join("e");
    cpc(&e5, "TE", "", "3350", &remote("fba-remote"));
    let e = power_on_reset(
        &CpcDirectory::open(&e5).unwrap(),
        "default",
        std::sync::mpsc::channel().0,
    )
    .err()
    .unwrap();
    assert!(
        e.contains("device 140: fba-remote is for a 3370; a 3350 of another CPC is ckd-remote"),
        "{e}"
    );
    drop((on_a, on_b));
    let _ = std::fs::remove_dir_all(&base);
}

/// A client's unit check holds the server's storage director (D217 Q1):
/// CPC B's command rejected at 140, through the server, makes CPC A's 141
/// on the same 3880 busy with status modifier; B's Sense ends the
/// connection, and A's 141 has its control-unit end. The 3350 and the
/// 3370.
#[test]
fn a_clients_unit_check_holds_the_servers_director() {
    for (unit, backend, reject) in [("3350", "ckd", 0xFF), ("3370", "fba", 0x5A)] {
        let base = Scratch::new(&format!("cubusy-{unit}"));
        let (a, b) = (base.join("a"), base.join("b"));
        let port = free_port();
        cpc(
            &a,
            "TA",
            &format!(
                "\n[device-server]\nport = {port}\n\n[control-unit.\"040\"]\nfeatures = [\"two-channel-switch-pair\"]\n"
            ),
            unit,
            &format!(
                "[device.\"140\"]\nbackend = \"{backend}\"\npath = \"d140\"\n\n\
                 [device.\"141\"]\nbackend = \"{backend}\"\npath = \"d141\"\n\n\
                 [device.\"150\"]\nbackend = \"ckd\"\npath = \"v150.cckd\"\n"
            ),
        );
        // Two drives on the 3880 040.
        let iocp = std::fs::read_to_string(a.join("iocds/A0.iocp")).unwrap();
        std::fs::write(a.join("iocds/A0.iocp"), iocp.replace("(140,1)", "(140,2)")).unwrap();
        for n in ["d140", "d141"] {
            if backend == "ckd" {
                volume(&a.join(n));
            } else {
                std::fs::write(a.join(n), vec![0u8; 1000 * 512]).unwrap();
            }
        }
        volume(&a.join("v150.cckd"));
        let on_a = power_on_reset(
            &CpcDirectory::open(&a).unwrap(),
            "default",
            std::sync::mpsc::channel().0,
        )
        .unwrap();
        let remote = if backend == "ckd" {
            format!(
                "[device.\"140\"]\nbackend = \"ckd-remote\"\nserver = \"127.0.0.1:{port}\"\ndevice = \"140\"\n"
            )
        } else {
            format!("[device.\"140\"]\nbackend = \"fba-remote\"\nserver = \"127.0.0.1:{port}\"\n")
        };
        cpc(&b, "TB", "", unit, &remote);
        let on_b = power_on_reset(
            &CpcDirectory::open(&b).unwrap(),
            "default",
            std::sync::mpsc::channel().0,
        )
        .unwrap();
        let (on_a_io, on_b_io) = (on_a.machine.io(), on_b.machine.io());
        // The unit status of the program `ccws` at `address`.
        let unit_of = |io: &ferrite_arch_s370::Io, address: u16, ccws: &[[u8; 8]]| {
            io.with_device(address, |d| match program(d, ccws, &[]).0 {
                Start::Completed(c) => c.unit,
                Start::Rejected { unit, .. } | Start::Immediate { unit, .. } => unit,
                other => panic!("{other:?}"),
            })
            .unwrap()
        };
        let noop = [ccw(0x03, 0, 0, 1)];
        let s = unit_of(on_b_io, 0x140, &[ccw(reject, 0x2000, 0x20, 16)]);
        assert_eq!(s & unit::UNIT_CHECK, unit::UNIT_CHECK, "{unit}");
        let busy = unit::BUSY | unit::STATUS_MODIFIER;
        assert_eq!(unit_of(on_a_io, 0x141, &noop), busy, "{unit}");
        assert_eq!(on_a_io.with_device(0x141, |d| d.status()), Some(None));
        let sense = [ccw(0x04, 0x2000, 0, 24)];
        assert_eq!(unit_of(on_b_io, 0x140, &sense), END, "{unit}");
        assert_eq!(
            on_a_io.with_device(0x141, |d| d.status()),
            Some(Some(unit::CONTROL_UNIT_END)),
            "{unit}"
        );
        assert_eq!(unit_of(on_a_io, 0x141, &noop), END, "{unit}");
    }
}

/// Why a lost device server gives no connection is told once, however often
/// the client tries, and a connection that is refused is none that was lost.
#[test]
fn why_a_server_gives_no_connection_is_told_once() {
    use ferrite_cpc::Input;
    use ferrite_devices::shared::{Reply, Request};
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let calls = std::sync::Arc::new(AtomicUsize::new(0));
    let counted = std::sync::Arc::clone(&calls);
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let mut s = stream.unwrap();
            Request::read(&mut s).unwrap();
            let reply = if counted.fetch_add(1, Ordering::SeqCst) == 0 {
                Reply::Welcome {
                    image_type: 0x50,
                    cylinders: 3,
                    heads: 30,
                }
            } else {
                Reply::Refused("no room".into())
            };
            s.write_all(&reply.encode()).unwrap();
        }
    });
    let b = Scratch::new("no-connection");
    let remote = format!(
        "[device.\"140\"]\nbackend = \"ckd-remote\"\nserver = \"127.0.0.1:{port}\"\n\
         device = \"140\"\n"
    );
    cpc(&b, "TB", "", "3350", &remote);
    let (reports, inputs) = std::sync::mpsc::channel();
    let on = power_on_reset(&CpcDirectory::open(&b).unwrap(), "default", reports).unwrap();
    let io = on.machine.io();
    let deadline = Instant::now() + Duration::from_secs(20);
    while calls.load(Ordering::SeqCst) < 4 {
        assert!(Instant::now() < deadline);
        io.with_device(0x140, |d| d.operational()).unwrap();
        std::thread::sleep(Duration::from_millis(50));
    }
    let mut warnings: Vec<String> = inputs
        .try_iter()
        .filter_map(|i| match i {
            Input::Connection {
                text,
                warning: true,
                ..
            } => Some(text),
            _ => None,
        })
        .collect();
    let server = format!("the device server 127.0.0.1:{port}");
    let lost =
        format!("the connection to {server} is lost; not operational until it connects again");
    let why = format!("{server} gives no connection: no room");
    // The loss is told by the thread that reads, beside the first try.
    warnings.sort();
    assert_eq!(warnings, [lost, why]);
}

/// Passes connections on to the device server at a port, and holds
/// everything while it is stalled, the connections' ends too: to its
/// clients the server then looks as one whose process is stopped or whose
/// network is down.
struct Relay {
    port: u16,
    stalled: Arc<AtomicBool>,
    /// The connections made whose end the server has not answered yet.
    open: Arc<AtomicUsize>,
}

impl Relay {
    fn to(server: u16) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let relay = Self {
            port: listener.local_addr().unwrap().port(),
            stalled: Arc::default(),
            open: Arc::default(),
        };
        let (stalled, open) = (Arc::clone(&relay.stalled), Arc::clone(&relay.open));
        std::thread::spawn(move || {
            for client in listener.incoming() {
                let client = client.unwrap();
                let server = TcpStream::connect(("127.0.0.1", server)).unwrap();
                open.fetch_add(1, Ordering::SeqCst);
                let forth = (client.try_clone().unwrap(), server.try_clone().unwrap());
                let held = Arc::clone(&stalled);
                std::thread::spawn(move || pass(forth.0, &forth.1, &held));
                let (held, open) = (Arc::clone(&stalled), Arc::clone(&open));
                std::thread::spawn(move || {
                    pass(server, &client, &held);
                    open.fetch_sub(1, Ordering::SeqCst);
                });
            }
        });
        relay
    }
}

/// Passes what `from` sends on to `to`, its end too, but for the time that
/// `stalled` is set.
fn pass(mut from: TcpStream, mut to: &TcpStream, stalled: &AtomicBool) {
    let _ = to.set_nodelay(true);
    let mut buf = [0; 4096];
    loop {
        let n = from.read(&mut buf).unwrap_or(0);
        while stalled.load(Ordering::SeqCst) {
            std::thread::sleep(Duration::from_millis(5));
        }
        // An end that is gone takes nothing more; what it sent is read on.
        let _ = to.write_all(&buf[..n]);
        if n == 0 {
            let _ = to.shutdown(Shutdown::Write);
            return;
        }
    }
}

/// A server that stands while its client has the drive reserved (N42). For
/// two seconds: the client's program waits, and the reservation stays. For
/// longer than the client waits: its program gets unit check with intervention
/// required, then the drive is not operational. The client connects again,
/// and every connection it gave up ends, with it the reservation: the
/// drive is free for both CPCs. The connections left open kept it reserved
/// until the client's process ended.
#[test]
fn a_server_that_stands_leaves_no_reservation_behind() {
    let base = Scratch::new("stands");
    let (a, b) = (base.join("a"), base.join("b"));
    let port = free_port();
    cpc(
        &a,
        "TA",
        &format!(
            "\n[device-server]\nport = {port}\n\n[control-unit.\"040\"]\n\
             features = [\"two-channel-switch-pair\"]\n"
        ),
        "3350",
        "[device.\"140\"]\nbackend = \"ckd\"\npath = \"v140.cckd\"\n",
    );
    volume(&a.join("v140.cckd"));
    let reports = || std::sync::mpsc::channel().0;
    let on_a = power_on_reset(&CpcDirectory::open(&a).unwrap(), "default", reports()).unwrap();
    let relay = Relay::to(port);
    let remote = format!(
        "[device.\"140\"]\nbackend = \"ckd-remote\"\nserver = \"127.0.0.1:{}\"\n\
         device = \"140\"\n",
        relay.port
    );
    cpc(&b, "TB", "", "3350", &remote);
    let on_b = power_on_reset(&CpcDirectory::open(&b).unwrap(), "default", reports()).unwrap();
    let (on_a_io, on_b_io) = (on_a.machine.io(), on_b.machine.io());
    let reserve = [ccw(0xB4, 0x2000, 0, 24)];
    let release = [ccw(0x94, 0x2000, 0, 24)];
    let noop = [ccw(0x03, 0, 0x20, 1)];
    let seek = || (0x1000, &[0u8; 6][..]);
    let seek_ccw = [ccw(0x07, 0x1000, 0, 6)];
    let run = |io: &ferrite_arch_s370::Io, ccws: &[[u8; 8]]| {
        io.with_device(0x140, |d| program(d, ccws, &[seek()]))
            .unwrap()
    };
    assert_eq!(ended(run(on_b_io, &reserve).0), END);
    assert!(busy(&run(on_a_io, &seek_ccw).0));

    // Two seconds cost B time alone: it has the reservation still.
    relay.stalled.store(true, Ordering::SeqCst);
    let stalled = Arc::clone(&relay.stalled);
    let goes_on = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_secs(2));
        stalled.store(false, Ordering::SeqCst);
    });
    assert_eq!(ended(run(on_b_io, &seek_ccw).0), END);
    goes_on.join().unwrap();
    assert!(busy(&run(on_a_io, &seek_ccw).0));
    assert_eq!(relay.open.load(Ordering::SeqCst), 1);

    relay.stalled.store(true, Ordering::SeqCst);
    let check = END | unit::UNIT_CHECK;
    assert_eq!(ended(run(on_b_io, &seek_ccw).0), check);
    let (sense, mem) = run(on_b_io, &[ccw(0x04, 0x2000, 0x20, 1)]);
    assert_eq!(ended(sense), END);
    let mut byte = [0];
    mem.read(0x2000, &mut byte).unwrap();
    assert_eq!(byte, [0x40], "intervention required");
    // B tries to connect again meanwhile, and gets no answer.
    let until = Instant::now() + Duration::from_millis(2500);
    while Instant::now() < until {
        assert_eq!(on_b_io.with_device(0x140, |d| d.operational()), Some(false));
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(relay.open.load(Ordering::SeqCst) > 1);
    relay.stalled.store(false, Ordering::SeqCst);

    let eventually = |what: &str, done: &dyn Fn() -> bool| {
        let deadline = Instant::now() + Duration::from_secs(10);
        while !done() {
            assert!(Instant::now() < deadline, "{what}");
            std::thread::sleep(Duration::from_millis(5));
        }
    };
    eventually("B connects again", &|| {
        on_b_io.with_device(0x140, |d| d.operational()) == Some(true)
    });
    eventually("the drive is free for A", &|| {
        !busy(&run(on_a_io, &seek_ccw).0)
    });
    eventually("the drive is free for B", &|| !busy(&run(on_b_io, &noop).0));
    eventually("B has one connection", &|| {
        relay.open.load(Ordering::SeqCst) == 1
    });
    // Either can reserve it again.
    for (one, other) in [(on_b_io, on_a_io), (on_a_io, on_b_io)] {
        assert_eq!(ended(run(one, &reserve).0), END);
        assert!(busy(&run(other, &seek_ccw).0));
        assert_eq!(ended(run(one, &release).0), END);
        eventually("the device end due", &|| {
            other.with_device(0x140, |d| d.status()) == Some(Some(unit::DEVICE_END))
        });
    }
}
