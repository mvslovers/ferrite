//! The entries of `emio.toml` against the CPC's IOCDSs, at the power-on
//! reset: an entry whose device no IOCDS has (FE0121W), a punch or a
//! printer of the IOCDS that no entry gives a file (FE0104W), and an entry
//! of a reader's or a punch's TCP port for a device that is none (FE0104W).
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
/// cards or lines are dropped.
pub fn without_file(iocds: &Iocds, backends: &BTreeMap<u16, Backend>) -> Vec<Message> {
    let mut messages = Vec::new();
    // One without an address is not attached at all (FE0102W).
    for d in iocds.devices.iter().filter(|d| d.address.is_some()) {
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
