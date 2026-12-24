//! The address compares and their trace (D229 step 3b, D218), as
//! `ferrite run`'s `compare` and `display trace` give them, carried out
//! by the CPC process, which numbers the compares and counts their hits.
//!
//! The compares are console settings (openapi.yaml's conventions): the
//! SE keeps those set through it across a power-on reset and gives them
//! to the new CPC process in their numbers. The trace ends with its
//! process.

use std::collections::BTreeMap;

use ferrite_control::{
    self as control, CompareAction, CompareSpace, Order, OrderKind, Reference, Refused, ReplyKind,
};
use ferrite_se_api::{
    self as api, CpuAddress, DeviceNumber, Extra, FieldError, Hex, Pointer, Problem, ProblemType,
};

use super::image::refusal;
use super::{Link, message, psw};
use crate::{Se, problem};

/// The entries of the trace shown without `last`: the API's default.
const TRACE_SHOWN: u32 = 50;

/// The compares the SE keeps across a power-on reset, by their numbers:
/// those set through it and not cleared.
#[derive(Clone, Debug, Default)]
pub(crate) struct Kept(BTreeMap<u8, control::Compare>);

impl Kept {
    /// The compare `compare`, set in the number `number`.
    pub(crate) fn set(&mut self, number: u8, compare: control::Compare) {
        self.0.insert(number, compare);
    }

    /// The compare of the number, or every compare, cleared.
    pub(crate) fn clear(&mut self, number: Option<u8>) {
        match number {
            Some(n) => {
                self.0.remove(&n);
            }
            None => self.0.clear(),
        }
    }
}

/// What holds a number free below a compare kept while a new CPC process
/// takes them, as the CPC sets a compare in the first number free: it
/// matches nothing but an instruction at absolute 0 and only traces, and
/// is cleared before a CPU can run.
const STAND_IN: control::Compare = control::Compare {
    kind: Reference::Instruction,
    address: 0,
    space: CompareSpace::Absolute,
    action: CompareAction::Trace,
    cpu: None,
};

/// A member of the compare refused.
fn member(name: &str, detail: impl Into<String>) -> FieldError {
    FieldError::member(&Pointer::root().child(name), detail.into())
}

/// A reply that does not answer the order.
fn unexpected(reply: &ReplyKind) -> Problem {
    crate::failed(format!(
        "the CPC replied to a compare's order with {reply:?}"
    ))
}

/// The compare as the API shows it.
fn shown(c: &control::Compared) -> api::Compare {
    let k = &c.compare;
    api::Compare {
        number: Some(c.number),
        kind: match k.kind {
            Reference::Instruction => api::CompareKind::Instruction,
            Reference::Store => api::CompareKind::Store,
            Reference::Fetch => api::CompareKind::Fetch,
            Reference::Any => api::CompareKind::Any,
            Reference::Io => api::CompareKind::Io,
        },
        address: Hex::from_u64(u64::from(k.address)),
        space: Some(space_shown(k.space)),
        action: Some(match k.action {
            CompareAction::Stop => api::CompareAction::Stop,
            CompareAction::StopAll => api::CompareAction::StopAll,
            CompareAction::Trace => api::CompareAction::Trace,
        }),
        cpu: k.cpu.and_then(|c| u8::try_from(c).ok()).map(CpuAddress),
        hits: Some(c.hits),
        extra: Extra::default(),
    }
}

fn space_shown(s: CompareSpace) -> api::CompareSpace {
    match s {
        CompareSpace::Logical => api::CompareSpace::Logical,
        CompareSpace::Real => api::CompareSpace::Real,
        CompareSpace::Absolute => api::CompareSpace::Absolute,
    }
}

/// The compare a request sets, its defaults applied (logical, absolute
/// for io; stop), or the members refused where the SE can tell without
/// the CPC: an address beyond the most of its space, an odd
/// instruction's, an io compare's space other than absolute, a CPU the
/// image does not have (`cpus`). Whether a real or absolute address
/// beyond 24 bits fits needs the CPC: it has 26 with extended real
/// addressing (D137).
fn taken(c: &api::Compare, cpus: usize) -> Result<control::Compare, Problem> {
    let mut errors = Vec::new();
    let kind = match c.kind {
        api::CompareKind::Instruction => Reference::Instruction,
        api::CompareKind::Store => Reference::Store,
        api::CompareKind::Fetch => Reference::Fetch,
        api::CompareKind::Any => Reference::Any,
        api::CompareKind::Io => Reference::Io,
        api::CompareKind::Unknown(_) => unreachable!("checked as the request"),
    };
    let space = match &c.space {
        None if kind == Reference::Io => CompareSpace::Absolute,
        None | Some(api::CompareSpace::Logical) => CompareSpace::Logical,
        Some(api::CompareSpace::Real) => CompareSpace::Real,
        Some(api::CompareSpace::Absolute) => CompareSpace::Absolute,
        Some(api::CompareSpace::Unknown(_)) => unreachable!("checked as the request"),
    };
    let action = match &c.action {
        None | Some(api::CompareAction::Stop) => CompareAction::Stop,
        Some(api::CompareAction::StopAll) => CompareAction::StopAll,
        Some(api::CompareAction::Trace) => CompareAction::Trace,
        Some(api::CompareAction::Unknown(_)) => unreachable!("checked as the request"),
    };
    let most: u64 = match space {
        CompareSpace::Logical => 0x00FF_FFFF,
        CompareSpace::Real | CompareSpace::Absolute => 0x03FF_FFFF,
    };
    let address = c.address.to_u64().unwrap_or(u64::MAX);
    if address > most {
        errors.push(member(
            "address",
            format!(
                "a {} address is at most {most:X}",
                space_shown(space).name()
            ),
        ));
    } else if kind == Reference::Instruction && address & 1 != 0 {
        errors.push(member("address", "an instruction's address is even"));
    }
    if kind == Reference::Io && space != CompareSpace::Absolute {
        errors.push(member(
            "space",
            "a channel's references are compared by absolute address",
        ));
    }
    if let Some(cpu) = c.cpu
        && usize::from(cpu.0) >= cpus
    {
        errors.push(member(
            "cpu",
            format!(
                "the image has no CPU {:X} (0 to {:X})",
                cpu.0,
                cpus.saturating_sub(1)
            ),
        ));
    }
    if !errors.is_empty() {
        return Err(Problem::invalid(errors));
    }
    Ok(control::Compare {
        kind,
        address: address as u32,
        space,
        action,
        cpu: c.cpu.map(|c| u16::from(c.0)),
    })
}

/// A refusal of `SetCompare`: 409 `full` for eight set; 422 for the
/// compare's own faults, in the CPC's words (`ferrite run`'s
/// compare::set); else as [`refusal`].
fn set_refused(r: &Refused) -> Problem {
    let why = r.text.strip_prefix("compare: ").unwrap_or(&r.text);
    if why.ends_with("compares already") {
        problem(ProblemType::Full, 409, why)
    } else if why.contains("address is at most") || why.contains("address is even") {
        Problem::invalid(vec![member("address", why)])
    } else if why.contains("by absolute address") {
        Problem::invalid(vec![member("space", why)])
    } else if why.contains("has no CPU") {
        Problem::invalid(vec![member("cpu", why)])
    } else {
        refusal(r)
    }
}

/// Who made a reference as the API shows it: the CPU, or the device by
/// its channel set and I/O address.
fn source_shown(source: control::Source) -> (Option<CpuAddress>, Option<DeviceNumber>) {
    match source {
        control::Source::Cpu(c) => (u8::try_from(c).ok().map(CpuAddress), None),
        control::Source::Device { set, address } => (
            None,
            Some(DeviceNumber::new(
                u8::try_from(set).ok().filter(|&s| s != 0),
                address,
            )),
        ),
    }
}

/// A reference's kind as the API shows it.
fn kind_shown(kind: control::ReferenceKind) -> api::ReferenceKind {
    match kind {
        control::ReferenceKind::Instruction => api::ReferenceKind::Instruction,
        control::ReferenceKind::Fetch => api::ReferenceKind::Fetch,
        control::ReferenceKind::Store => api::ReferenceKind::Store,
        control::ReferenceKind::ImplicitFetch => api::ReferenceKind::ImplicitFetch,
        control::ReferenceKind::ImplicitStore => api::ReferenceKind::ImplicitStore,
        control::ReferenceKind::IoRead => api::ReferenceKind::IoRead,
        control::ReferenceKind::IoWrite => api::ReferenceKind::IoWrite,
        control::ReferenceKind::Ccw => api::ReferenceKind::Ccw,
        control::ReferenceKind::Idaw => api::ReferenceKind::Idaw,
    }
}

/// A stop by a compare as the `compare-hit` event shows it (D242 Q8).
pub(crate) fn hit(h: &control::CompareHit) -> api::CompareHit {
    let (cpu, device) = source_shown(h.source);
    api::CompareHit {
        compare: Some(h.compare),
        cpu,
        device,
        kind: Some(kind_shown(h.kind)),
        space: h.space.map(space_shown),
        address: Some(Hex::from_u64(u64::from(h.address))),
        psw: h.psw.as_ref().map(psw),
        psw_at_stop: h.at_stop.as_ref().map(psw),
        stopped: Some(
            h.stopped
                .iter()
                .filter_map(|&c| u8::try_from(c).ok().map(CpuAddress))
                .collect(),
        ),
    }
}

/// An entry of the trace as the API shows it: a channel's references are
/// by absolute address, the only space of an io compare (D218 Q7); the
/// CPC does not say the space of a CPU's.
fn entry(e: &control::TraceEntry) -> api::TraceEntry {
    let (cpu, device) = source_shown(e.source);
    api::TraceEntry {
        sequence: e.sequence,
        compare: e.compare,
        // A CPC process that does not report the space (before D218's
        // entry had it) has it known for a channel's references alone.
        space: e
            .space
            .map(space_shown)
            .or_else(|| device.is_some().then_some(api::CompareSpace::Absolute)),
        cpu,
        device,
        kind: kind_shown(e.kind),
        address: Hex::from_u64(u64::from(e.address)),
        psw: e.psw.as_ref().map(psw),
        gpr: e
            .gpr
            .map(|g| g.iter().map(|r| Hex::new(format!("{r:08X}"))).collect()),
    }
}

impl Se {
    /// The CPC that serves, after a refresh of the state.
    fn comparing(&self) -> Result<(std::sync::Arc<dyn Link>, usize), Problem> {
        self.refresh();
        let s = self.state();
        Ok((self.serving(&s)?, s.cpus.len()))
    }

    /// `listCompares`: the compares set, with their hits.
    pub fn compares(&self) -> Result<Vec<api::Compare>, Problem> {
        let (cpc, _) = self.comparing()?;
        match self.give(&*cpc, self.next_order(), OrderKind::Compares)? {
            ReplyKind::Compares(set) => Ok(set.iter().map(shown).collect()),
            other => Err(unexpected(&other)),
        }
    }

    /// `setCompare`: the compare as set, with its number; kept across a
    /// power-on reset.
    pub fn set_compare(&self, c: &api::Compare) -> Result<api::Compare, Problem> {
        let (cpc, cpus) = self.comparing()?;
        let compare = taken(c, cpus)?;
        let order = Order::new(self.next_order(), OrderKind::SetCompare(compare));
        let set = match cpc.order(order) {
            Ok(reply) => match reply.kind {
                ReplyKind::Compares(set) if set.len() == 1 => set[0],
                other => return Err(unexpected(&other)),
            },
            Err(r) => return Err(set_refused(&r)),
        };
        self.state().compares.set(set.number, set.compare);
        Ok(shown(&set))
    }

    /// `clearCompares` and `clearCompare`: every compare, or that of the
    /// number, ends, and is no longer kept; 404 for a number not set. The
    /// CPC's message (FE0317I) is said.
    pub fn clear_compare(&self, number: Option<u8>) -> Result<(), Problem> {
        let (cpc, _) = self.comparing()?;
        let order = Order::new(self.next_order(), OrderKind::ClearCompare { number });
        let messages = match cpc.order(order) {
            Ok(reply) => match reply.kind {
                ReplyKind::Done { messages, .. } => messages,
                other => return Err(unexpected(&other)),
            },
            Err(r) if r.text.ends_with(" is set") => {
                let why = r.text.split_once(": ").map_or(&*r.text, |(_, why)| why);
                return Err(problem(ProblemType::NotFound, 404, why));
            }
            Err(r) => return Err(refusal(&r)),
        };
        self.state().compares.clear(number);
        for m in &messages {
            self.say(message(m));
        }
        Ok(())
    }

    /// `displayTrace`: the last `last` entries of the trace, oldest
    /// first; the last 50 without it.
    pub fn trace(&self, last: Option<u32>) -> Result<Vec<api::TraceEntry>, Problem> {
        let (cpc, _) = self.comparing()?;
        let last = last.unwrap_or(TRACE_SHOWN);
        match self.give(&*cpc, self.next_order(), OrderKind::Trace { last })? {
            ReplyKind::Trace(entries) => Ok(entries.iter().map(entry).collect()),
            other => Err(unexpected(&other)),
        }
    }

    /// Gives a new CPC process the compares kept, each in its number: a
    /// number free below one kept holds a [`STAND_IN`] until the rest are
    /// set. A compare the process does not take is no longer kept
    /// (FE0809W), and its number held as a free one.
    pub(crate) fn give_compares(&self, cpc: &dyn Link) {
        let kept = self.state().compares.0.clone();
        let Some(&top) = kept.keys().next_back() else {
            return;
        };
        let mut stand_ins = Vec::new();
        for n in 1..=top {
            if let Some(c) = kept.get(&n) {
                let given = self.give(cpc, self.next_order(), OrderKind::SetCompare(*c));
                let mut s = self.state();
                match given {
                    Ok(ReplyKind::Compares(set)) if set.len() == 1 => {
                        // In another number only where the process has
                        // one set already: the SE keeps it there.
                        if set[0].number != n {
                            s.compares.0.remove(&n);
                            s.compares.0.insert(set[0].number, set[0].compare);
                        }
                        continue;
                    }
                    Ok(other) => {
                        s.compares.0.remove(&n);
                        drop(s);
                        self.setting_lost(&format!("compare {n}: the CPC replied {other:?}"));
                    }
                    Err(p) => {
                        s.compares.0.remove(&n);
                        drop(s);
                        let why = p.detail.unwrap_or_default();
                        let why = why.strip_prefix("compare: ").unwrap_or(&why);
                        self.setting_lost(&format!("compare {n}: {why}"));
                    }
                }
            }
            if let Ok(ReplyKind::Compares(set)) =
                self.give(cpc, self.next_order(), OrderKind::SetCompare(STAND_IN))
            {
                stand_ins.extend(set.iter().map(|c| c.number));
            }
        }
        for n in stand_ins {
            let _ = self.give(
                cpc,
                self.next_order(),
                OrderKind::ClearCompare { number: Some(n) },
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn asked(kind: api::CompareKind, address: &str) -> api::Compare {
        api::Compare {
            number: None,
            kind,
            address: Hex::new(address),
            space: None,
            action: None,
            cpu: None,
            hits: None,
            extra: Extra::default(),
        }
    }

    fn pointers(p: &Problem) -> Vec<String> {
        p.errors
            .iter()
            .flatten()
            .filter_map(|e| e.pointer.clone())
            .collect()
    }

    #[test]
    fn a_compare_takes_its_defaults() {
        let c = taken(&asked(api::CompareKind::Io, "1000"), 1).unwrap();
        assert_eq!(c.space, CompareSpace::Absolute);
        assert_eq!(c.action, CompareAction::Stop);
        let c = taken(&asked(api::CompareKind::Store, "1001"), 1).unwrap();
        assert_eq!(c.space, CompareSpace::Logical);
        assert_eq!(c.address, 0x1001);
    }

    #[test]
    fn a_compare_is_refused_where_the_se_can_tell() {
        let odd = taken(&asked(api::CompareKind::Instruction, "1001"), 1).unwrap_err();
        assert_eq!(pointers(&odd), ["/address"]);
        let beyond = taken(&asked(api::CompareKind::Fetch, "1000000"), 1).unwrap_err();
        assert_eq!(pointers(&beyond), ["/address"]);
        // A real address beyond 24 bits fits with extended real
        // addressing: the CPC decides.
        let mut real = asked(api::CompareKind::Fetch, "1000000");
        real.space = Some(api::CompareSpace::Real);
        assert!(taken(&real, 1).is_ok());
        let mut io = asked(api::CompareKind::Io, "1000");
        io.space = Some(api::CompareSpace::Real);
        io.cpu = Some(CpuAddress(1));
        assert_eq!(pointers(&taken(&io, 1).unwrap_err()), ["/space", "/cpu"]);
    }

    #[test]
    fn the_cpcs_refusals_of_a_compare() {
        let refused = |text: &str| {
            set_refused(&Refused {
                id: 1,
                text: text.into(),
            })
        };
        let full = refused("compare: the configuration has 8 compares already");
        assert_eq!(full.status, Some(409));
        assert_eq!(full.problem_type(), Some(ProblemType::Full));
        let era = refused("compare: a real address is at most FFFFFF");
        assert_eq!(pointers(&era), ["/address"]);
        assert_eq!(refused("CPU 0 has not acted").status, Some(409));
    }

    /// An entry's space as the CPC process reports it; from one that does
    /// not, absolute for a channel's references and none for a CPU's.
    #[test]
    fn an_entry_is_in_its_compare_s_space() {
        let channel = control::TraceEntry {
            sequence: 7,
            compare: 2,
            source: control::Source::Device {
                set: 1,
                address: 0x0E0,
            },
            kind: control::ReferenceKind::Ccw,
            address: 0x2000,
            space: Some(CompareSpace::Absolute),
            psw: None,
            gpr: None,
        };
        let e = entry(&channel);
        assert_eq!(e.device, Some(DeviceNumber("1:0E0".into())));
        assert_eq!(e.space, Some(api::CompareSpace::Absolute));
        assert_eq!(e.cpu, None);
        let older = entry(&control::TraceEntry {
            space: None,
            ..channel
        });
        assert_eq!(older.space, Some(api::CompareSpace::Absolute));
        let cpu = control::TraceEntry {
            sequence: 8,
            compare: 1,
            source: control::Source::Cpu(0),
            kind: control::ReferenceKind::Store,
            address: 0x2004,
            space: Some(CompareSpace::Real),
            psw: Some([0, 2, 0, 0, 0, 0, 0x12, 0x34]),
            gpr: Some([1; 16]),
        };
        let e = entry(&cpu);
        assert_eq!(e.cpu, Some(CpuAddress(0)));
        assert_eq!(e.space, Some(api::CompareSpace::Real));
        assert_eq!(e.psw, Some(Hex::new("0002000000001234")));
        assert_eq!(e.gpr.unwrap()[15], Hex::new("00000001"));
        let e = entry(&control::TraceEntry {
            space: Some(CompareSpace::Logical),
            ..cpu
        });
        assert_eq!(e.space, Some(api::CompareSpace::Logical));
        let older = entry(&control::TraceEntry { space: None, ..cpu });
        assert_eq!(older.space, None);
    }
}
