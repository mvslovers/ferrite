//! The entries of `emio.toml` against the CPC's IOCDSs, at the power-on
//! reset: an entry whose device no IOCDS has (FE0121W), a punch or a
//! printer of the IOCDS that no entry gives a file (FE0104W), and an entry
//! of a reader's or a punch's TCP port for a device that is none (FE0104W).
//! And the drives that `[device-server]` of `cpc.toml` lists and that are
//! not served (FE0122W).
//!
//! One `emio.toml` serves all the IOCDSs of a CPC. So an entry whose
//! device is not in the IOCDS of this power-on reset, but in another
//! slot's, is as it should be, and nothing is said of it. The other slots
//! are read only when an entry is left over.

use std::collections::{BTreeMap, BTreeSet};

use ferrite_command::message::{Message, number};
use ferrite_se::config::{self, Backend, CpcDirectory};
use ferrite_se::iocds as slot_iocds;
use ferrite_se::iocp::{self, Iocds};
use ferrite_system::check::Ranges;

/// FE0121W for the entries of `backends` whose device is not in `iocds`,
/// the IOCDS that the power-on reset takes from `slot`, nor in another
/// slot of `dir`; in one message, as one mistake can leave over many.
/// Another where the device is in `slot`'s source, which was changed after
/// the IOCDS was built: the SE's CPC process takes that one as built.
pub fn left_over(
    dir: &CpcDirectory,
    slot: &str,
    iocds: &Iocds,
    backends: &BTreeMap<u16, Backend>,
) -> Vec<Message> {
    let here = numbers(iocds);
    let mut left: BTreeSet<u16> = backends.keys().copied().collect();
    left.retain(|n| !here.contains(n));
    let mut messages = Vec::new();
    if left.is_empty() {
        return messages;
    }
    let mut unread = Vec::new();
    // `ferrite run` refuses a source with errors; the SE's CPC process does
    // not read it, and the device may be in it.
    let source = of_source(dir, slot).unwrap_or_else(|_| {
        unread.push(format!("{slot}.iocp"));
        None
    });
    if let Some(source) = source {
        let unbuilt: Vec<u16> = left.intersection(&source).copied().collect();
        if !unbuilt.is_empty() {
            left.retain(|n| !source.contains(n));
            messages.push(Message::warning(
                number::ENTRY_LEFT_OVER,
                format!(
                    "emio.toml: {}: in {slot}.iocp, but not in the IOCDS {slot}, which was built \
                     before: not attached; build the IOCDS again",
                    devices(&unbuilt)
                ),
            ));
        }
    }
    if left.is_empty() {
        return messages;
    }
    let others = match other_slots(dir, slot) {
        Ok(others) => others,
        Err(_) => {
            unread.push("the other IOCDSs".to_string());
            BTreeSet::new()
        }
    };
    for other in &others {
        // Its source as well as its IOCDS as built: a power-on reset from
        // it may build it first.
        let source = of_source(dir, other);
        let built = of_built(dir, other);
        if source.is_err() {
            unread.push(format!("{other}.iocp"));
        }
        // One that a good source would build anew is not missed.
        if built.is_err() && !matches!(source, Ok(Some(_))) {
            unread.push(format!("{other}.iocds"));
        }
        for n in [source, built].into_iter().flatten().flatten().flatten() {
            left.remove(&n);
        }
    }
    if !left.is_empty() {
        let left: Vec<u16> = left.into_iter().collect();
        let unread = if unread.is_empty() {
            String::new()
        } else {
            format!(" (not looked at because of errors: {})", unread.join(", "))
        };
        messages.push(Message::warning(
            number::ENTRY_LEFT_OVER,
            format!(
                "emio.toml: {}: in no IOCDS of the CPC{unread}: passed over; compare with \
                 the IOCP source",
                devices(&left)
            ),
        ));
    }
    messages
}

/// FE0104W for each punch and printer of `iocds` that `backends` gives no
/// file (or a punch no other end over TCP): it is attached and works, and its
/// cards or lines are dropped. Of a device of `not_modelled` FE0103W has said
/// that it is not attached.
pub fn without_file(
    iocds: &Iocds,
    backends: &BTreeMap<u16, Backend>,
    not_modelled: &BTreeSet<u16>,
) -> Vec<Message> {
    let mut messages = Vec::new();
    // One without an address is not attached at all (FE0102W).
    for d in iocds
        .devices
        .iter()
        .filter(|d| d.address.is_some() && !not_modelled.contains(&d.number))
    {
        let backend = backends.get(&d.number);
        let (kind, what) = match d.unit.as_str() {
            "2540P" | "3525"
                if !matches!(
                    backend,
                    Some(Backend::PunchFile { .. } | Backend::SocketPunch { .. })
                ) =>
            {
                ("punch-file or socket-punch", "punches")
            }
            "1403" | "3203" | "3211" | "3287"
                if !matches!(backend, Some(Backend::PrintFile { .. })) =>
            {
                ("print-file", "prints")
            }
            _ => continue,
        };
        let why = match backend {
            None => format!("no {kind} in emio.toml"),
            Some(b) => format!("its backend in emio.toml is {}, not {kind}", b.name()),
        };
        messages.push(Message::warning(
            number::NO_BACKEND,
            format!(
                "device {:03X}: {why}: attached, what it {what} is lost",
                d.number
            ),
        ));
    }
    messages
}

/// FE0104W for each device of `iocds` that is no card reader and whose
/// entry in `backends` is a `socket-reader`, or no card punch with a
/// `socket-punch`: nothing listens on the port or connects, which only the
/// other end would notice. A punch or a printer is [`without_file`]'s, and
/// of a device of `not_modelled` FE0103W has said that it is not attached.
pub fn no_deck(
    iocds: &Iocds,
    backends: &BTreeMap<u16, Backend>,
    not_modelled: &BTreeSet<u16>,
) -> Vec<Message> {
    let mut messages = Vec::new();
    let attached = |n| !not_modelled.contains(n);
    for d in iocds
        .devices
        .iter()
        .filter(|d| d.address.is_some() && attached(&d.number))
    {
        let Some(backend) = backends.get(&d.number) else {
            continue;
        };
        let reader = matches!(d.unit.as_str(), "3505" | "2540R" | "2540" | "2501");
        let told = matches!(
            d.unit.as_str(),
            "2540P" | "3525" | "1403" | "3203" | "3211" | "3287"
        );
        let of = match backend {
            Backend::SocketReader { .. } if !reader && !told => "card reader",
            Backend::SocketPunch { .. } if !told => "card punch",
            _ => continue,
        };
        messages.push(Message::warning(
            number::NO_BACKEND,
            format!(
                "device {:03X}: its backend in emio.toml is {}, for a {of}, not for a {}: passed \
                 over, no deck comes or goes",
                d.number,
                backend.name(),
                d.unit
            ),
        ));
    }
    messages
}

/// FE0122W for device `n`, which `devices` of `[device-server]` lists and
/// the device server does not serve, with the reason (D274). The list takes
/// drives out and gives none a path to another CPC: that is the storage
/// control's, a channel-switch feature or a 3990.
pub fn not_served(
    n: u16,
    slot: &str,
    iocds: &Iocds,
    backends: &BTreeMap<u16, Backend>,
    unattached: &BTreeMap<u16, String>,
) -> Message {
    let why = match iocds.devices.iter().find(|d| d.number == n) {
        None => match iocds
            .devices
            .iter()
            .find(|d| d.address == Some(n) || d.alternates.contains(&n))
        {
            Some(d) => format!(
                "an address of device {:03X}, whose number belongs here",
                d.number
            ),
            None => format!("not in the IOCDS {slot}"),
        },
        Some(_) if unattached.contains_key(&n) => {
            format!("not attached: {}", unattached[&n])
        }
        Some(d) => match (d.unit.as_str(), backends.get(&n)) {
            (_, Some(Backend::CkdRemote { .. } | Backend::FbaRemote { .. })) => {
                "a drive of another CPC, which serves it itself".into()
            }
            ("0671" | "3310" | "9332" | "9335" | "9336", _) => crate::one_path(&d.unit).into(),
            (
                "2314" | "2319" | "3330" | "3333" | "3340" | "3344" | "3350" | "3370" | "3375"
                | "3380" | "3390",
                _,
            ) => {
                // Those it answers through: a second control unit of
                // another kind is no path to it.
                let units: BTreeSet<u16> = crate::device_paths(d, iocds)
                    .into_iter()
                    .map(|(cu, ..)| cu)
                    .collect();
                let units: Vec<String> = units
                    .iter()
                    .map(|cu| format!("[control-unit.\"{cu:03X}\"]"))
                    .collect();
                format!(
                    "its storage control has no channel-switch feature (`features` of {} in \
                     cpc.toml)",
                    units.join(" or ")
                )
            }
            (unit, _) => format!("a {unit} is no disk"),
        },
    };
    Message::warning(
        number::NOT_SERVED,
        format!("device {n:03X}: in `devices` of [device-server], but not served: {why}"),
    )
}

/// `device 155`, or `devices 155, 160-162`.
fn devices(numbers: &[u16]) -> String {
    let s = if numbers.len() == 1 { "" } else { "s" };
    format!("device{s} {}", Ranges(numbers))
}

fn numbers(iocds: &Iocds) -> BTreeSet<u16> {
    iocds.devices.iter().map(|d| d.number).collect()
}

/// A file of a slot that is there and has no devices to give: it has
/// errors, or cannot be read.
struct Unread;

/// The devices of a slot's source, `None` without one.
fn of_source(dir: &CpcDirectory, slot: &str) -> Result<Option<BTreeSet<u16>>, Unread> {
    let Some(source) = dir.read_slot_file(slot, "iocp").map_err(|_| Unread)? else {
        return Ok(None);
    };
    let iocds = iocp::compile(&source).0.ok_or(Unread)?;
    Ok(Some(numbers(&iocds)))
}

/// The devices of a slot's IOCDS as built, `None` without one.
fn of_built(dir: &CpcDirectory, slot: &str) -> Result<Option<BTreeSet<u16>>, Unread> {
    let Some(text) = dir.read_slot_file(slot, "iocds").map_err(|_| Unread)? else {
        return Ok(None);
    };
    let stored = slot_iocds::read(&text).map_err(|_| Unread)?;
    Ok(Some(numbers(&stored.iocds)))
}

/// The slots of `dir` but `slot` that have a source or an IOCDS.
fn other_slots(dir: &CpcDirectory, slot: &str) -> std::io::Result<BTreeSet<String>> {
    let mut slots = BTreeSet::new();
    for entry in std::fs::read_dir(dir.path.join("iocds"))? {
        let name = entry?.file_name();
        let Some((stem, "iocp" | "iocds")) = name.to_str().and_then(|n| n.rsplit_once('.')) else {
            continue;
        };
        if stem != slot && config::slot_name(stem) {
            slots.insert(stem.to_string());
        }
    }
    Ok(slots)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The reasons of FE0122W that depend on the IOCDS and `emio.toml`
    /// alone: another address of a disk, a drive of another CPC, a disk
    /// with one path, and a disk without a channel switch, whose reason
    /// names the control units it answers through: both, or the first
    /// alone where the second is of another kind (FE0114W), a 3990, which
    /// takes no feature.
    #[test]
    fn why_a_listed_drive_is_not_served() {
        let source: String = [
            "ID    MSG1='LISTED'",
            "CHPID PATH=((00,0,0)),TYPE=BY",
            "CHPID PATH=((01,1,0)),TYPE=BL",
            "CHPID PATH=((02,2,0)),TYPE=BL",
            "CHPID PATH=((03,3,0)),TYPE=BL",
            &format!(
                "{:<62}X\n               UNIT=2821,UNITADD=((0C,1))",
                "CNTLUNIT CUNUMBR=000,PATH=00,SHARED=N,"
            ),
            "IODEVICE ADDRESS=00C,UNIT=2540R,CUNUMBR=000",
            &format!(
                "{:<62}X\n               UNIT=3880,UNITADD=((40,8))",
                "CNTLUNIT CUNUMBR=040,PATH=(01,02),SHARED=N,"
            ),
            "IODEVICE ADDRESS=(140,2),UNIT=3350,CUNUMBR=040",
            &format!(
                "{:<62}X\n               UNIT=6310,UNITADD=((50,8))",
                "CNTLUNIT CUNUMBR=050,PATH=01,SHARED=N,"
            ),
            "IODEVICE ADDRESS=150,UNIT=9336,CUNUMBR=050",
            &format!(
                "{:<62}X\n               UNIT=3880,UNITADD=((60,8))",
                "CNTLUNIT CUNUMBR=060,PATH=01,SHARED=N,"
            ),
            &format!(
                "{:<62}X\n               UNIT=3880,UNITADD=((60,8))",
                "CNTLUNIT CUNUMBR=061,PATH=02,SHARED=N,"
            ),
            &format!(
                "{:<62}X\n               UNIT=3990,UNITADD=((60,8))",
                "CNTLUNIT CUNUMBR=062,PATH=03,SHARED=N,"
            ),
            "IODEVICE ADDRESS=160,UNIT=3380,CUNUMBR=(060,061)",
            "IODEVICE ADDRESS=161,UNIT=3380,CUNUMBR=(060,062)",
        ]
        .map(|card| format!("         {card}\n"))
        .concat();
        let (iocds, messages) = iocp::compile(&source);
        let iocds = iocds.unwrap_or_else(|| panic!("{messages:?}"));
        let emio: config::Emio =
            toml::from_str("[device.\"141\"]\nbackend = \"ckd-remote\"\nserver = \"h:3990\"\n")
                .unwrap();
        let backends = emio.devices().unwrap();
        let why = |n| not_served(n, "A0", &iocds, &backends, &BTreeMap::new()).to_string();
        for (n, reason) in [
            (0x240, "an address of device 140, whose number belongs here"),
            (0x141, "a drive of another CPC, which serves it itself"),
            (
                0x150,
                "the 9332, 9335 and 9336 have no channel-switch feature",
            ),
            (
                0x160,
                "its storage control has no channel-switch feature (`features` of \
                 [control-unit.\"060\"] or [control-unit.\"061\"] in cpc.toml)",
            ),
            (
                0x161,
                "its storage control has no channel-switch feature (`features` of \
                 [control-unit.\"060\"] in cpc.toml)",
            ),
        ] {
            assert!(
                why(n).ends_with(&format!("but not served: {reason}")),
                "{}",
                why(n)
            );
        }
    }
}
