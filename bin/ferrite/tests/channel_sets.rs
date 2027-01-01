//! Devices in channel set 1 (D55): attached in the set of their paths, the
//! warnings of the power-on reset, and the load from set 0 only.

#[path = "common/scratch.rs"]
mod scratch;

use scratch::Scratch;
use std::path::Path;

use ferrite::inprocess::InProcess;
use ferrite::{load, power_on_reset};
use ferrite_control::{Cpc, Order, OrderKind, ReplyKind};
use ferrite_se::config::CpcDirectory;

/// The IOCP of the test: channel 1 in both sets (CHPID 01 in set 0,
/// CHPID 11 in set 1), the displays 148-14B on a 3274 in set 1, and
/// 150-151 on a 3274 with a path in each set. A control unit statement
/// continues in column 16 after the mark in column 72.
fn iocp() -> String {
    let cu = |head: &str, tail: &str| format!("{head:<71}X\n{:15}{tail}\n", "");
    [
        "         ID    MSG1='SETS'\n".to_string(),
        "         CHPID PATH=((00,0,0)),TYPE=BY\n".to_string(),
        "         CHPID PATH=((01,1,0)),TYPE=BL\n".to_string(),
        "         CHPID PATH=((11,1,1)),TYPE=BL\n".to_string(),
        cu(
            "         CNTLUNIT CUNUMBR=000,PATH=00,SHARED=N,UNIT=2821,",
            "UNITADD=((0C,4))",
        ),
        cu(
            "         CNTLUNIT CUNUMBR=010,PATH=01,SHARED=N,UNIT=3274,",
            "UNITADD=((40,8))",
        ),
        cu(
            "         CNTLUNIT CUNUMBR=011,PATH=11,SHARED=N,UNIT=3274,",
            "UNITADD=((48,4))",
        ),
        cu(
            "         CNTLUNIT CUNUMBR=012,PATH=(01,11),SHARED=N,UNIT=3274,",
            "UNITADD=((50,2))",
        ),
        "         IODEVICE ADDRESS=00C,UNIT=2540R,CUNUMBR=000\n".to_string(),
        "         IODEVICE ADDRESS=(140,8),UNIT=3278,MODEL=2,CUNUMBR=010\n".to_string(),
        "         IODEVICE ADDRESS=(148,4),UNIT=3278,MODEL=2,CUNUMBR=011\n".to_string(),
        "         IODEVICE ADDRESS=(150,2),UNIT=3278,MODEL=2,CUNUMBR=012\n".to_string(),
    ]
    .concat()
}

/// A CPC directory with that IOCP and `cpus` CPUs, and the load profiles
/// `reader` (from 00C, in set 0) and `display` (from 148, in set 1).
fn cpc(name: &str, cpus: u16) -> (Scratch, CpcDirectory) {
    let d = Scratch::new(&format!("sets-{name}"));
    std::fs::create_dir_all(d.join("iocds")).unwrap();
    std::fs::create_dir_all(d.join("profiles/load")).unwrap();
    std::fs::write(
        d.join("cpc.toml"),
        format!(
            "name = \"SETS\"\nmodel = \"3033\"\nstorage = 1\ncpus = {cpus}\n\n\
             [tn3270]\nport = 0\nbind = \"127.0.0.1\"\n"
        ),
    )
    .unwrap();
    std::fs::write(d.join("emio.toml"), "").unwrap();
    std::fs::write(d.join("iocds/A0.iocp"), iocp()).unwrap();
    std::fs::write(d.join("profiles/load/reader.toml"), "address = \"00C\"\n").unwrap();
    std::fs::write(d.join("profiles/load/display.toml"), "address = \"148\"\n").unwrap();
    let dir = CpcDirectory::open(Path::new(&d)).unwrap();
    (d, dir)
}

fn notes(on: &ferrite::PoweredOn) -> Vec<String> {
    on.notes.iter().map(|m| m.to_string()).collect()
}

#[test]
fn devices_are_attached_in_the_set_of_their_paths() {
    let (d, dir) = cpc("attached", 2);
    let on = power_on_reset(&dir, "default", std::sync::mpsc::channel().0).unwrap();
    let io = on.machine.io();
    let at = |set: u16, address: u16| io.with_device_in(set, address, |_| ()).is_some();
    assert!(at(0, 0x140) && !at(1, 0x140));
    assert!(at(1, 0x148) && !at(0, 0x148));
    // Paths in both sets: in set 0 only, with a warning (D55).
    assert!(at(0, 0x150) && !at(1, 0x150));
    let notes = notes(&on);
    assert!(
        notes
            .iter()
            .any(|n| n.starts_with("FE0105W device 150: paths in channel sets 0 and 1")),
        "{notes:?}"
    );
    assert!(!notes.iter().any(|n| n.starts_with("FE0106W")), "{notes:?}");
    drop(on);
    let _ = std::fs::remove_dir_all(d);
}

#[test]
fn a_set_without_a_cpu_is_reported() {
    let (d, dir) = cpc("no-cpu", 1);
    let on = power_on_reset(&dir, "default", std::sync::mpsc::channel().0).unwrap();
    // Attached all the same: a CPU may connect the set.
    assert!(on.machine.io().with_device_in(1, 0x148, |_| ()).is_some());
    let notes = notes(&on);
    assert!(
        notes
            .iter()
            .any(|n| n
                .starts_with("FE0106W channel set 1: 4 devices (from 148) and no CPU (cpus = 1)")),
        "{notes:?}"
    );
    drop(on);
    let _ = std::fs::remove_dir_all(d);
}

#[test]
fn the_ipl_device_must_be_in_set_0() {
    let (d, dir) = cpc("ipl", 2);
    let mut on = power_on_reset(&dir, "default", std::sync::mpsc::channel().0).unwrap();
    let e = load(&mut on, &dir, &dir.load_profile("display").unwrap())
        .err()
        .unwrap();
    assert!(
        e.contains("device 148 is in channel set 1; the IPL device must be in channel set 0"),
        "{e}"
    );
    drop(on);
    let _ = std::fs::remove_dir_all(d);
}

/// The CPC tells its service element the channel set of a device, set 0 by
/// leaving it out, as also for a device that is not attached.
#[test]
fn the_service_element_is_told_the_set() {
    let (_d, dir) = cpc("told", 2);
    let (cpc, _events) = InProcess::power_on(dir, "default").unwrap();
    let order = Order::new(1, OrderKind::Devices { device: None });
    let ReplyKind::Devices(all) = cpc.order(order).unwrap().kind else {
        panic!("not the devices");
    };
    let sets: Vec<_> = all.iter().map(|d| (d.number, d.channel_set)).collect();
    for told in [
        (0x00C, None),
        (0x140, None),
        (0x148, Some(1)),
        (0x150, None),
    ] {
        assert!(sets.contains(&told), "{told:X?}: {sets:X?}");
    }
}
