//! The entries of `emio.toml` against the CPC's IOCDSs, at the power-on
//! reset: an entry whose device no IOCDS has (FE0121W), and a punch or a
//! printer of the IOCDS that no entry gives a file (FE0104W).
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
    if let Some(source) = of_source(dir, slot) {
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
    let mut unread = Vec::new();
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
        let found = [of_source(dir, other), of_built(dir, other)];
        if found.iter().all(Option::is_none) {
            unread.push(format!("IOCDS {other}"));
        }
        for n in found.into_iter().flatten().flatten() {
            left.remove(&n);
        }
    }
    if !left.is_empty() {
        let left: Vec<u16> = left.into_iter().collect();
        let unread = if unread.is_empty() {
            String::new()
        } else {
            format!(" ({} could not be read)", unread.join(", "))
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
                ("no punch-file or socket-punch", "punches")
            }
            "1403" | "3211" | "3287" if !matches!(backend, Some(Backend::PrintFile { .. })) => {
                ("no print-file", "prints")
            }
            _ => continue,
        };
        messages.push(Message::warning(
            number::NO_BACKEND,
            format!(
                "device {:03X}: {kind} in emio.toml: attached, what it {what} is lost",
                d.number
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

/// The devices of a slot's source; `None` without one, or with errors.
fn of_source(dir: &CpcDirectory, slot: &str) -> Option<BTreeSet<u16>> {
    let source = dir.iocp_source(slot).ok()?;
    iocp::compile(&source).0.as_ref().map(numbers)
}

/// The devices of a slot's IOCDS as built; `None` without a usable one.
fn of_built(dir: &CpcDirectory, slot: &str) -> Option<BTreeSet<u16>> {
    let text = dir.read_slot_file(slot, "iocds").ok()??;
    slot_iocds::read(&text).ok().map(|s| numbers(&s.iocds))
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
