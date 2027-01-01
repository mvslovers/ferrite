//! `emio.toml` against the IOCDSs at the power-on reset: an entry for a
//! device that no IOCDS of the CPC has (FE0121W), and a punch or a printer
//! without its file (FE0104W).

#[path = "common/scratch.rs"]
mod scratch;

use scratch::Scratch;
use std::path::Path;
use std::sync::mpsc::channel;

use ferrite::socket_punch::Endpoint;
use ferrite::{SlotChoice, power_on_reset_with};
use ferrite_se::config::CpcDirectory;

/// An IOCP source with a reader at 00C and the 1403s `printers`.
fn source(printers: &[&str]) -> String {
    let mut s = String::from(concat!(
        "         ID    MSG1='ENTRIES'\n",
        "         CHPID PATH=((00,0,0)),TYPE=BY\n",
        "         CNTLUNIT CUNUMBR=000,PATH=00,SHARED=N,UNIT=2821,              X\n",
        "               UNITADD=((00,64))\n",
        "         IODEVICE ADDRESS=00C,UNIT=3505,CUNUMBR=000\n",
    ));
    for p in printers {
        s += &format!("         IODEVICE ADDRESS={p},UNIT=1403,CUNUMBR=000\n");
    }
    s
}

/// A CPC whose slot A0 has the printer 00E, and `emio` as its `emio.toml`.
fn cpc(dir: &Path, emio: &str) {
    std::fs::create_dir_all(dir.join("iocds")).unwrap();
    std::fs::write(dir.join("cpc.toml"), "name = \"ENTRIES\"\nstorage = 1\n").unwrap();
    slot(dir, "A0", &source(&["00E"]));
    std::fs::write(dir.join("emio.toml"), emio).unwrap();
}

fn slot(dir: &Path, slot: &str, source: &str) {
    std::fs::write(dir.join(format!("iocds/{slot}.iocp")), source).unwrap();
}

/// An entry that gives the printer `device` a file.
fn print_file(device: &str) -> String {
    format!("[device.\"{device}\"]\nbackend = \"print-file\"\npath = \"prt{device}.txt\"\n")
}

/// The warnings FE0104W and FE0121W of a power-on reset.
fn warnings(dir: &Path, as_built: bool) -> Vec<String> {
    let dir = CpcDirectory::open(dir).unwrap();
    let (reports, _received) = channel();
    let choice = SlotChoice {
        slot: None,
        as_built,
    };
    let on = power_on_reset_with(&dir, "default", &choice, reports).unwrap();
    on.notes
        .iter()
        .map(ToString::to_string)
        .filter(|n| n.starts_with("FE0104W") || n.starts_with("FE0121W"))
        .collect()
}

#[test]
fn a_mistyped_number_is_told_with_the_printer_it_leaves_without_a_file() {
    let dir = Scratch::new("entries-mistyped");
    cpc(&dir, &print_file("01E"));
    assert_eq!(
        warnings(&dir, false),
        [
            "FE0104W device 00E: no print-file in emio.toml: attached, what it prints is lost",
            "FE0121W emio.toml: device 01E: in no IOCDS of the CPC: passed over; compare with \
             the IOCP source",
        ]
    );
    assert!(!dir.join("prt01E.txt").exists());
}

#[test]
fn entries_that_fit_are_not_told() {
    let dir = Scratch::new("entries-fit");
    // The reader needs none, and the punch's cards go out over TCP.
    let punch = "[device.\"00D\"]\nbackend = \"socket-punch\"\nport = 47008\n";
    cpc(&dir, &[&print_file("00E"), punch].concat());
    let mut iocp = source(&["00E"]);
    iocp += "         IODEVICE ADDRESS=00D,UNIT=2540P,CUNUMBR=000\n";
    slot(&dir, "A0", &iocp);
    assert_eq!(warnings(&dir, false), [""; 0]);
}

#[test]
fn an_entry_for_another_iocds_of_the_cpc_is_not_told() {
    let dir = Scratch::new("entries-other");
    let emio: String = ["00E", "01A", "01B", "01C"].map(print_file).concat();
    cpc(&dir, &emio);
    slot(&dir, "A1", &source(&["01B"]));
    // No slot: its name has a blank.
    slot(&dir, "A0 old", &source(&["01A", "01C"]));
    let told = "FE0121W emio.toml: devices 01A, 01C: in no IOCDS of the CPC: passed over; compare \
                with the IOCP source";
    assert_eq!(warnings(&dir, false), [told]);
    // An IOCDS built from a source that is gone counts too.
    let on = CpcDirectory::open(&dir).unwrap();
    slot(&dir, "B0", &source(&["01A", "01C"]));
    ferrite::slot_for_power_on(&on, "B0").unwrap();
    std::fs::remove_file(dir.join("iocds/B0.iocp")).unwrap();
    assert_eq!(warnings(&dir, false), [""; 0]);
}

#[test]
fn a_source_with_errors_or_an_iocds_that_cannot_be_read_is_named() {
    let dir = Scratch::new("entries-unread");
    cpc(&dir, &[print_file("00E"), print_file("01A")].concat());
    let told = |files: &str| {
        format!(
            "FE0121W emio.toml: device 01A: in no IOCDS of the CPC (not looked at because of \
             errors: {files}): passed over; compare with the IOCP source"
        )
    };
    let wrong = "         IODEVICE ADDRESS=XYZ\n";
    slot(&dir, "A1", wrong);
    std::fs::write(dir.join("iocds/A2.iocds"), "no IOCDS\n").unwrap();
    assert_eq!(warnings(&dir, false), [told("A1.iocp, A2.iocds")]);
    // The source of the slot in use, under the SE: the IOCDS built before
    // is used, and the device added since is in the source with the error.
    std::fs::remove_file(dir.join("iocds/A1.iocp")).unwrap();
    std::fs::remove_file(dir.join("iocds/A2.iocds")).unwrap();
    slot(&dir, "A0", &(source(&["00E", "01A"]) + wrong));
    assert_eq!(warnings(&dir, true), [told("A0.iocp")]);
}

#[test]
fn a_device_of_the_source_alone_asks_for_a_build() {
    let dir = Scratch::new("entries-unbuilt");
    cpc(&dir, &[print_file("00E"), print_file("01A")].concat());
    ferrite::slot_for_power_on(&CpcDirectory::open(&dir).unwrap(), "A0").unwrap();
    slot(&dir, "A0", &source(&["00E", "01A"]));
    // As the SE's CPC process takes the slot.
    assert_eq!(
        warnings(&dir, true),
        [
            "FE0121W emio.toml: device 01A: in A0.iocp, but not in the IOCDS A0, which was built \
             before: not attached; build the IOCDS again"
        ]
    );
    // `ferrite run` builds it first.
    assert_eq!(warnings(&dir, false), [""; 0]);
}

#[test]
fn a_punch_or_printer_with_another_backend_loses_its_output_too() {
    let dir = Scratch::new("entries-backend");
    cpc(
        &dir,
        concat!(
            "[device.\"00D\"]\nbackend = \"print-file\"\npath = \"pch.txt\"\n",
            "[device.\"00E\"]\nbackend = \"punch-file\"\npath = \"prt.txt\"\n",
        ),
    );
    let mut iocp = source(&["00E"]);
    iocp += "         IODEVICE ADDRESS=00D,UNIT=2540P,CUNUMBR=000\n";
    iocp += "         CNTLUNIT CUNUMBR=001,PATH=00,SHARED=N,UNIT=3203,              X\n";
    iocp += "               UNITADD=((40,1))\n";
    iocp += "         IODEVICE ADDRESS=040,UNIT=3203,CUNUMBR=001\n";
    slot(&dir, "A0", &iocp);
    assert_eq!(
        warnings(&dir, false),
        [
            "FE0104W device 00D: its backend in emio.toml is print-file, not punch-file or \
             socket-punch: attached, what it punches is lost",
            "FE0104W device 00E: its backend in emio.toml is punch-file, not print-file: attached, \
             what it prints is lost",
            "FE0104W device 040: no print-file in emio.toml: attached, what it prints is lost",
        ]
    );
}

/// The port of a deck for a device that is no card reader or punch is not
/// opened, which the sender alone would notice.
#[test]
fn a_port_for_decks_at_another_device_is_told() {
    let dir = Scratch::new("entries-no-deck");
    let entry = |device: &str, backend: &str, port: u16| {
        format!("[device.\"{device}\"]\nbackend = \"{backend}\"\nport = {port}\n")
    };
    cpc(
        &dir,
        &[
            entry("00C", "socket-punch", 47010),
            entry("00D", "socket-punch", 47011),
            entry("00E", "socket-reader", 47012),
            entry("0C0", "socket-reader", 47013),
        ]
        .concat(),
    );
    let mut iocp = source(&["00E"]);
    iocp += "         IODEVICE ADDRESS=00D,UNIT=2540P,CUNUMBR=000\n";
    iocp += "         CNTLUNIT CUNUMBR=001,PATH=00,SHARED=N,UNIT=3272,              X\n";
    iocp += "               UNITADD=((C0,8))\n";
    iocp += "         IODEVICE ADDRESS=0C0,UNIT=3277,CUNUMBR=001\n";
    slot(&dir, "A0", &iocp);
    assert_eq!(
        warnings(&dir, false),
        [
            "FE0104W device 00E: its backend in emio.toml is socket-reader, not print-file: \
             attached, what it prints is lost",
            "FE0104W device 00C: its backend in emio.toml is socket-punch, for a card punch, not \
             for a 3505: passed over, no deck comes or goes",
            "FE0104W device 0C0: its backend in emio.toml is socket-reader, for a card reader, \
             not for a 3277: passed over, no deck comes or goes",
        ]
    );
}

/// A device that is not attached for its type gets that one message.
#[test]
fn a_port_for_decks_at_a_device_not_modelled_is_told_once() {
    let dir = Scratch::new("entries-not-modelled");
    let emio = "[device.\"0C0\"]\nbackend = \"socket-reader\"\nport = 47014\n";
    cpc(&dir, &[&print_file("00E"), emio].concat());
    let mut iocp = source(&["00E"]);
    iocp += "         CNTLUNIT CUNUMBR=001,PATH=00,SHARED=N,UNIT=3705,              X\n";
    iocp += "               UNITADD=((C0,1))\n";
    iocp += "         IODEVICE ADDRESS=0C0,UNIT=3705,CUNUMBR=001\n";
    slot(&dir, "A0", &iocp);
    let opened = CpcDirectory::open(&dir).unwrap();
    let (reports, _received) = channel();
    let on = ferrite::power_on_reset(&opened, "default", reports).unwrap();
    let told: Vec<String> = on.notes.iter().map(ToString::to_string).collect();
    let told: Vec<&String> = told.iter().filter(|n| n.contains("0C0")).collect();
    assert_eq!(
        told,
        ["FE0103W device 0C0: UNIT=3705 is not modelled yet, not attached"]
    );
}

#[test]
fn two_entries_for_one_device_refuse_the_start() {
    let dir = Scratch::new("entries-two");
    cpc(&dir, &[print_file("E"), print_file("00E")].concat());
    let (reports, _received) = channel();
    let opened = CpcDirectory::open(&dir).unwrap();
    let refused = ferrite::power_on_reset(&opened, "default", reports).err();
    assert_eq!(
        refused.as_deref(),
        Some(
            "emio.toml: two entries for device 00E, [device.\"00E\"] and [device.\"E\"]: remove \
             one of them"
        )
    );
    assert!(!dir.join("prtE.txt").exists() && !dir.join("prt00E.txt").exists());
}

/// An IPv6 address without brackets: the messages show which part is the
/// port.
#[test]
fn the_address_a_punch_connects_to_is_shown_with_its_port() {
    let dir = Scratch::new("entries-connect");
    cpc(
        &dir,
        "[device.\"00D\"]\nbackend = \"socket-punch\"\nconnect = \"fe80::1:2\"\n",
    );
    let mut iocp = source(&[]);
    iocp += "         IODEVICE ADDRESS=00D,UNIT=2540P,CUNUMBR=000\n";
    slot(&dir, "A0", &iocp);
    let (reports, _received) = channel();
    let opened = CpcDirectory::open(&dir).unwrap();
    let on = ferrite::power_on_reset(&opened, "default", reports).unwrap();
    assert_eq!(
        on.socket_punches[0].endpoint,
        Endpoint::Connect("[fe80::1]:2".into())
    );
}

#[test]
fn an_adapter_or_line_that_is_not_in_the_iocds_refuses_the_start() {
    for (name, keys) in [
        ("ctca", "connect = \"127.0.0.1:47001\""),
        (
            "ctce",
            "lport = 47002\nrhost = \"127.0.0.1\"\nrport = 47003",
        ),
        (
            "ctct",
            "lport = 47004\nrhost = \"127.0.0.1\"\nrport = 47005",
        ),
        // The keys of the next table are the network's.
        (
            "ctci",
            "network = \"N\"\n[network.N]\nguest = \"10.1.1.2\"\nhost = \"10.1.1.1\"",
        ),
        ("telnet-line", "port = 47006"),
        ("bsc-line", "port = 47007"),
        (
            "tcpnje",
            "lnode = \"A\"\nrnode = \"B\"\nlport = 47008\nrhost = \"127.0.0.1\"\nrport = 47009",
        ),
    ] {
        let dir = Scratch::new(&format!("entries-{name}"));
        let entry = |n: &str| format!("[device.\"{n}\"]\nbackend = \"{name}\"\n{keys}\n");
        // A CTCT pair has two addresses.
        let second = if name == "ctct" {
            entry("021")
                .replace("47004", "47010")
                .replace("47005", "47011")
        } else {
            String::new()
        };
        cpc(&dir, &(entry("020") + &second));
        let (reports, _received) = channel();
        let opened = CpcDirectory::open(&dir).unwrap();
        let refused = ferrite::power_on_reset(&opened, "default", reports)
            .err()
            .unwrap_or_else(|| panic!("{name}: not refused"));
        assert!(
            refused.contains(&format!("device 020: backend {name}, but no")),
            "{name}: {refused}"
        );
    }
}
