//! The 3480 in a CPC (D136): `UNIT=3480` on its control unit,
//! the cartridge of `emio.toml`, the operator's `mount` and `unmount`,
//! Load Display's message to the operator (FE0404I), and the one of a
//! program's Rewind Unload (FE0405I), of a 3420 too.

#[path = "common/scratch.rs"]
mod scratch;

use scratch::Scratch;
use std::path::Path;
use std::sync::mpsc::channel;

use ferrite::console::{Action, execute};
use ferrite::inprocess::Direct;
use ferrite::{device_message, power_on_reset};
use ferrite_ccw::{Device, Start, start, unit};
use ferrite_cpc::{Input, Request};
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

/// A CPC directory at `d`: a reader and two drives `unit` 170 and 171 on a
/// control unit of type `control`; the cartridge `t170.aws` in 170.
fn cpc(d: &Path, unit: &str, control: &str) {
    std::fs::create_dir_all(d.join("iocds")).unwrap();
    std::fs::create_dir_all(d.join("profiles/load")).unwrap();
    std::fs::write(
        d.join("cpc.toml"),
        "name = \"T3480\"\nmodel = \"3033\"\nstorage = 1\n\n[tn3270]\nport = 0\n",
    )
    .unwrap();
    std::fs::write(
        d.join("profiles/load/default.toml"),
        "ldipl = \"prog.txt\"\n",
    )
    .unwrap();
    let iocp = card("ID    MSG1='T3480'", false)
        + &card("CHPID PATH=((00,0,0)),TYPE=BY", false)
        + &card("CHPID PATH=((01,1,0)),TYPE=BL", false)
        + &card("CNTLUNIT CUNUMBR=000,PATH=00,SHARED=N,UNIT=2821,", true)
        + "               UNITADD=((0C,1))\n"
        + &card("IODEVICE ADDRESS=00C,UNIT=2540R,CUNUMBR=000", false)
        + &card(
            &format!("CNTLUNIT CUNUMBR=170,PATH=01,SHARED=N,UNIT={control},"),
            true,
        )
        + "               UNITADD=((70,8))\n"
        + &card(
            &format!("IODEVICE ADDRESS=(170,2),UNIT={unit},CUNUMBR=170"),
            false,
        );
    std::fs::write(d.join("iocds/A0.iocp"), iocp).unwrap();
    std::fs::write(
        d.join("emio.toml"),
        "[device.\"170\"]\nbackend = \"tape\"\npath = \"t170.aws\"\n",
    )
    .unwrap();
    std::fs::write(d.join("t170.aws"), b"").unwrap();
    std::fs::write(d.join("t171.aws"), b"").unwrap();
}

fn ccw(command: u8, address: u32, flags: u8, count: u16) -> [u8; 8] {
    let [_, a1, a2, a3] = address.to_be_bytes();
    let [c0, c1] = count.to_be_bytes();
    [command, a1, a2, a3, flags, 0, c0, c1]
}

/// Runs one CCW on `device` with `argument` at X'2000'; its unit status,
/// device end included, and the storage.
fn one(device: &mut dyn Device, ccw: [u8; 8], argument: &[u8]) -> (u8, MainStorage) {
    let mem = MainStorage::new(64 * 1024);
    mem.write(0x100, &ccw).unwrap();
    mem.write(0x2000, argument).unwrap();
    let s = start(&mem, 0x100, device);
    device.chain_end();
    let status = match s {
        Start::Completed(c) => c.unit | c.deferred.map_or(0, |(_, u)| u),
        Start::Immediate { unit, deferred, .. } => unit | deferred.map_or(0, |(_, u)| u),
        Start::Rejected { unit, .. } => unit,
        other => panic!("{other:?}"),
    };
    (status, mem)
}

#[test]
fn the_3480_in_a_cpc() {
    let base = Scratch::new("3480");
    let d = base.join("a");
    cpc(&d, "3480", "3480");
    let dir = CpcDirectory::open(&d).unwrap();
    let (reports, received) = channel();
    let mut on = power_on_reset(&dir, "default", reports).unwrap();
    let io = on.machine.io().clone();
    // Sense ID: the A22 and the B22.
    let id = io
        .with_device(0x170, |dev| {
            let (status, mem) = one(dev, ccw(0xE4, 0x3000, 0, 7), &[]);
            assert_eq!(status, unit::CHANNEL_END | unit::DEVICE_END);
            let mut id = [0u8; 7];
            mem.read(0x3000, &mut id).unwrap();
            id
        })
        .unwrap();
    assert_eq!(id, [0xFF, 0x34, 0x80, 0x22, 0x34, 0x80, 0x22]);
    // Load Display: FE0404I's text to the operator.
    let mut arg = vec![0x00];
    arg.extend(b"MOUNT   ".map(ferrite_media::ebcdic::from_ascii));
    arg.extend([0x40; 8]);
    io.with_device(0x170, |dev| one(dev, ccw(0x9F, 0x2000, 0, 17), &arg))
        .unwrap();
    let shown = received
        .try_iter()
        .find_map(|i| match i {
            Input::Display { device, text } => Some((device, text)),
            _ => None,
        })
        .unwrap();
    assert_eq!(shown, (0x170, "MOUNT".to_string()));
    // 171 has no cartridge: not ready; `mount` makes it ready.
    let status = io
        .with_device(0x171, |dev| one(dev, ccw(0x07, 0, 0x20, 1), &[]).0)
        .unwrap();
    assert_eq!(status, unit::UNIT_CHECK);
    let m = execute(
        &mut Direct::new(&mut on, &dir),
        &dir,
        "default",
        "mount 171 t171.aws",
    )
    .unwrap();
    assert!(
        matches!(&m, Action::Continue(Some(t)) if t.id() == "FE0402I"),
        "{m:?}"
    );
    assert_eq!(
        io.with_device(0x171, |dev| dev.status()).unwrap(),
        Some(unit::ATTENTION | unit::DEVICE_END | unit::UNIT_EXCEPTION)
    );
    assert!(
        execute(
            &mut Direct::new(&mut on, &dir),
            &dir,
            "default",
            "mount 171 t171.aws"
        )
        .is_err()
    );
    let m = execute(
        &mut Direct::new(&mut on, &dir),
        &dir,
        "default",
        "unmount 170",
    )
    .unwrap();
    assert!(
        matches!(&m, Action::Continue(Some(t)) if t.id() == "FE0402I"),
        "{m:?}"
    );
    drop(on);
    // On another control unit: refused.
    let e = base.join("e");
    cpc(&e, "3480", "3803");
    let err = power_on_reset(&CpcDirectory::open(&e).unwrap(), "default", channel().0)
        .err()
        .unwrap();
    assert!(
        err.contains("the 3480 attaches to a 3480 control unit"),
        "{err}"
    );
    let _ = std::fs::remove_dir_all(&base);
}

/// A program's Rewind Unload is told to the operator with the drive and the
/// tape's file (FE0405I), and the file can be mounted again at once; the
/// operator's `unmount` is answered by FE0402I alone.
#[test]
fn an_unload_by_the_system_is_told() {
    let base = Scratch::new("unloaded");
    for (unit, control) in [("3420", "3803"), ("3480", "3480")] {
        let d = base.join(unit);
        cpc(&d, unit, control);
        let dir = CpcDirectory::open(&d).unwrap();
        let (reports, received) = channel();
        let mut on = power_on_reset(&dir, "default", reports).unwrap();
        let io = on.machine.io().clone();
        let mut order = |line: &str| {
            execute(&mut Direct::new(&mut on, &dir), &dir, "default", line)
                .unwrap_or_else(|e| panic!("{unit}: {line}: {e:?}"))
        };
        let told = || {
            received
                .try_iter()
                .filter_map(|i| match i {
                    Input::Unloaded { device, file } => {
                        device_message(Request::Unloaded { device, file }).ok()
                    }
                    _ => None,
                })
                .map(|m| m.to_string())
                .collect::<Vec<_>>()
        };
        // The tape of `emio.toml`, then one the operator mounts.
        for file in ["t170.aws", "t171.aws"] {
            if file == "t171.aws" {
                order("mount 170 t171.aws");
            }
            io.with_device(0x170, |dev| one(dev, ccw(0x0F, 0, 0x20, 1), &[]).0)
                .unwrap();
            assert_eq!(
                told(),
                [format!(
                    "FE0405I tape on 170 unloaded by the system: {}",
                    d.join(file).display()
                )],
                "{unit}"
            );
        }
        order("mount 170 t171.aws");
        order("unmount 170");
        assert!(told().is_empty(), "{unit}");
    }
}
