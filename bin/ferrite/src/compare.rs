//! The address-compare controls and the rate control of `ferrite run`
//! (D218; GA22-7000-10 pp. 12-1 to 12-6): `compare`, `rate`,
//! `display trace`, the trace that `dump` writes, the test indicator of
//! `status` and the state line, and the messages of the matches that stop
//! CPUs (FE0236I, FE0237I).
//!
//! The compares and the rate controls are the configuration's
//! ([`Configuration::set_compare`], [`Configuration::set_rate`]): they are
//! kept over every reset, the load's included, and end with the run; they
//! are nothing in `cpc.toml` (D218 Q7).

use std::fmt::Write as _;
use std::path::Path;

use ferrite_arch_s370::compare::{
    Action, Compare, Reference, Referenced, Source, Space, Stop, TraceEntry,
};
use ferrite_arch_s370::{Configuration, Psw, RateControl};
use ferrite_command::compare::{
    psw_text, rate_word, referenced_word, source_name, space_word, trace_line,
};
use ferrite_control as control;
use ferrite_control::{CompareAction, CompareSpace, Compared, Rate};

use crate::PoweredOn;
use crate::message::{Message, number};
use crate::orders::{Wait, late_text};

// The commands check a compare's number before the CPC is asked, by their
// own count of the compares, which is the configuration's.
const _: () = assert!(ferrite_command::compare::COMPARES == ferrite_arch_s370::compare::COMPARES);

// ----------------------------------------------------------------------
// The machine's compares as the control interface has them (D224)
// ----------------------------------------------------------------------

/// A compare of the control interface as the configuration takes it.
pub fn of_control(c: control::Compare) -> Compare {
    Compare {
        reference: match c.kind {
            control::Reference::Instruction => Reference::Instruction,
            control::Reference::Store => Reference::Store,
            control::Reference::Fetch => Reference::Fetch,
            control::Reference::Any => Reference::Any,
            control::Reference::Io => Reference::Io,
        },
        address: c.address,
        space: match c.space {
            CompareSpace::Logical => Space::Logical,
            CompareSpace::Real => Space::Real,
            CompareSpace::Absolute => Space::Absolute,
        },
        action: match c.action {
            CompareAction::Stop => Action::Stop,
            CompareAction::StopAll => Action::StopAll,
            CompareAction::Trace => Action::Trace,
        },
        cpu: c.cpu,
    }
}

/// A compare's space as the control interface has it.
fn space_of(s: Space) -> CompareSpace {
    match s {
        Space::Logical => CompareSpace::Logical,
        Space::Real => CompareSpace::Real,
        Space::Absolute => CompareSpace::Absolute,
    }
}

/// A compare of the configuration as the control interface has it.
pub fn to_control(c: &Compare) -> control::Compare {
    control::Compare {
        kind: match c.reference {
            Reference::Instruction => control::Reference::Instruction,
            Reference::Store => control::Reference::Store,
            Reference::Fetch => control::Reference::Fetch,
            Reference::Any => control::Reference::Any,
            Reference::Io => control::Reference::Io,
        },
        address: c.address,
        space: space_of(c.space),
        action: match c.action {
            Action::Stop => CompareAction::Stop,
            Action::StopAll => CompareAction::StopAll,
            Action::Trace => CompareAction::Trace,
        },
        cpu: c.cpu,
    }
}

/// A reference's kind as the control interface has it.
pub fn kind_of(r: Referenced) -> control::ReferenceKind {
    use control::ReferenceKind as K;
    match r {
        Referenced::Instruction => K::Instruction,
        Referenced::Fetch => K::Fetch,
        Referenced::Store => K::Store,
        Referenced::ImplicitFetch => K::ImplicitFetch,
        Referenced::ImplicitStore => K::ImplicitStore,
        Referenced::IoRead => K::IoRead,
        Referenced::IoWrite => K::IoWrite,
        Referenced::Ccw => K::Ccw,
        Referenced::Idaw => K::Idaw,
    }
}

fn source_of(s: Source) -> control::Source {
    match s {
        Source::Cpu(cpu) => control::Source::Cpu(cpu),
        Source::Device { set, address } => control::Source::Device { set, address },
    }
}

/// An entry of the trace as the control interface has it.
pub fn entry_of(e: &TraceEntry) -> control::TraceEntry {
    control::TraceEntry {
        sequence: e.sequence,
        compare: e.compare as u8,
        source: source_of(e.source),
        kind: kind_of(e.referenced),
        address: e.address,
        space: Some(space_of(e.space)),
        psw: e.psw.map(|p| p.to_bytes()),
        gpr: e.gprs,
    }
}

/// The compares set, numbered, with their matches.
pub fn compares(on: &PoweredOn) -> Vec<Compared> {
    let config = on.machine.configuration();
    config
        .compares()
        .iter()
        .map(|(n, c)| Compared {
            number: *n as u8,
            compare: to_control(c),
            hits: config.hits(*n),
        })
        .collect()
}

/// Sets the compare `c` (D218 Q1): its number. An address beyond 24
/// bits is refused, or for a real or absolute one beyond 26 with
/// extended real addressing (D137); refused too if CPU 0, which says
/// whether that is on, does not answer as `wait` says.
pub fn set(on: &PoweredOn, wait: &Wait, c: control::Compare) -> Result<Compared, String> {
    let extended = c.space != CompareSpace::Logical
        && wait
            .one(
                &on.machine,
                0,
                |c, _| c.snapshot().extended_real_addressing,
                false,
            )
            .ok_or_else(|| late_text(&[0]))?;
    let limit: u32 = if extended { 0x03FF_FFFF } else { 0x00FF_FFFF };
    if c.address > limit {
        return Err(format!(
            "compare: a {} address is at most {limit:X}",
            space_word(c.space)
        ));
    }
    let n = on
        .machine
        .configuration()
        .set_compare(of_control(c))
        .map_err(|e| format!("compare: {e}"))?;
    Ok(Compared {
        number: n as u8,
        compare: c,
        hits: 0,
    })
}

/// Ends the compare `number`, or every compare: what it did.
pub fn clear(on: &PoweredOn, number: Option<u8>) -> Result<String, String> {
    let config = on.machine.configuration();
    let Some(k) = number else {
        config.clear_compare(None);
        return Ok("every compare ended".into());
    };
    let k = usize::from(k);
    if !(1..=ferrite_arch_s370::compare::COMPARES).contains(&k) {
        return Err(format!(
            "compare off {k}: a compare's number is 1 to {}",
            ferrite_arch_s370::compare::COMPARES
        ));
    }
    if !config.compares().iter().any(|(m, _)| *m == k) {
        return Err(format!("compare off {k}: no compare {k} is set"));
    }
    config.clear_compare(Some(k));
    Ok(format!("compare {k} ended"))
}

/// The rate control of the CPU at `cpu`, or of each (D218 Q6): what it
/// did.
pub fn set_rate(on: &PoweredOn, cpu: Option<u16>, rate: Rate) -> Result<String, String> {
    let cpus = on.machine.cpus();
    let position = match rate {
        Rate::Process => RateControl::Process,
        Rate::Step => RateControl::InstructionStep,
    };
    on.machine
        .configuration()
        .set_rate(cpu, position)
        .map_err(|e| format!("rate: {e}"))?;
    let at = rate_word(rate);
    Ok(match (cpu, cpus) {
        (_, 1) => format!("rate control at {at}"),
        (Some(cpu), _) => format!("rate control of CPU {cpu:X} at {at}"),
        (None, _) => format!("rate control of every CPU at {at}"),
    })
}

/// The last `last` entries of the trace, oldest first.
pub fn trace(on: &PoweredOn, last: u32) -> Vec<control::TraceEntry> {
    on.machine
        .configuration()
        .trace(Some(last as usize))
        .iter()
        .map(entry_of)
        .collect()
}

/// The text of `FILE.trace` (format 1): a version line, how to read it,
/// then each entry, oldest first.
pub fn trace_text(entries: &[TraceEntry]) -> String {
    let mut text = String::from(
        "FERRITE TRACE 1\n# One line per match of a trace compare, oldest first: the sequence number, the compare, who referenced (CPU n, or device [set:]number for a channel program), the reference, the address in the compare's space, and a CPU's PSW and general registers before the reference.\n",
    );
    for e in entries {
        text.push_str(&trace_line(&entry_of(e)));
        text.push('\n');
    }
    text
}

/// Writes the whole trace to `path`; the number of entries.
pub fn write_trace(config: &Configuration, path: &Path) -> std::io::Result<usize> {
    let entries = config.trace(None);
    std::fs::write(path, trace_text(&entries))?;
    Ok(entries.len())
}

/// The CPU a message names: `the CPU`, or `CPU n` with more than one.
fn the_cpu(cpu: u16, cpus: u16) -> String {
    if cpus > 1 {
        format!("CPU {cpu:X}")
    } else {
        "the CPU".into()
    }
}

/// The compare `n` if it is still set.
fn compare_of(config: &Configuration, n: usize) -> Option<Compare> {
    config
        .compares()
        .into_iter()
        .find(|(m, _)| *m == n)
        .map(|(_, c)| c)
}

/// The CPUs a stop by a compare stops (D218 Q4, Q5): for a CPU's
/// reference that CPU, or with `stop all` every CPU; for a channel's,
/// the CPU the compare names, or every CPU. A compare ended since is
/// taken as stopping the CPU that made the reference, or every CPU for a
/// channel's.
pub fn stopped_by(config: &Configuration, stop: &Stop) -> Vec<u16> {
    let all = || (0..config.cpus()).collect();
    match (compare_of(config, stop.compare), stop.source) {
        (Some(c), _) if c.action == Action::StopAll => all(),
        (Some(c), Source::Device { .. }) => c.cpu.map_or_else(all, |cpu| vec![cpu]),
        (_, Source::Cpu(cpu)) => vec![cpu],
        (None, Source::Device { .. }) => all(),
    }
}

/// The hit of a stop by a compare as the control interface reports it
/// (D242 Q8): the compare's space, absolute for a channel's reference
/// (N9), the PSW at the reference and at the stop, `at_stop` (N7), and
/// the CPUs it stops (N6).
pub fn hit(config: &Configuration, stop: &Stop, at_stop: Option<&Psw>) -> control::CompareHit {
    let space = match stop.source {
        Source::Device { .. } => Some(CompareSpace::Absolute),
        Source::Cpu(_) => compare_of(config, stop.compare).map(|c| space_of(c.space)),
    };
    control::CompareHit {
        compare: stop.compare as u8,
        source: source_of(stop.source),
        kind: kind_of(stop.referenced),
        address: stop.address,
        space,
        psw: stop.psw.as_ref().map(Psw::to_bytes),
        at_stop: at_stop.map(Psw::to_bytes),
        stopped: stopped_by(config, stop),
    }
}

/// The message of the stops the configuration did not keep (more than
/// [`STOPS`](ferrite_arch_s370::compare::STOPS) between two looks of
/// the console): FE0236I with their number; their CPUs stopped all the
/// same.
pub fn dropped_message(dropped: u64) -> Message {
    let stops = if dropped == 1 { "stop" } else { "stops" };
    Message::info(
        number::COMPARE_STOP,
        format!("{dropped} more {stops} by compares, not kept"),
    )
}

/// The message of a stop by a compare: FE0236I for a CPU's reference,
/// with the PSW at the reference and, where it differs, at the stop
/// (`at_stop`); FE0237I for a channel's, with the CPUs it stops.
pub fn stop_message(config: &Configuration, stop: &Stop, at_stop: Option<&Psw>) -> Message {
    let cpus = config.cpus();
    let compare = compare_of(config, stop.compare);
    let space = compare.map_or(String::new(), |c| {
        format!(" {}", space_word(to_control(&c).space))
    });
    let stops = stopped_by(config, stop);
    match stop.source {
        Source::Cpu(cpu) => {
            let mut text = format!(
                "{} stopped by compare {}: {} {:06X}{space}",
                the_cpu(cpu, cpus),
                stop.compare,
                referenced_word(kind_of(stop.referenced)),
                stop.address
            );
            if let Some(psw) = &stop.psw {
                let _ = write!(text, ", PSW {}", psw_text(&psw.to_bytes()));
                if let Some(now) = at_stop.filter(|now| *now != psw) {
                    let _ = write!(text, ", at the stop {}", psw_text(&now.to_bytes()));
                }
            }
            if stops.len() > 1 {
                text.push_str("; every CPU stops");
            }
            Message::info(number::COMPARE_STOP, text)
        }
        Source::Device { .. } => {
            let whom = match stops[..] {
                _ if cpus == 1 => "the CPU stops".to_string(),
                [cpu] => format!("CPU {cpu:X} stops"),
                _ => "every CPU stops".to_string(),
            };
            Message::info(
                number::IO_COMPARE_STOP,
                format!(
                    "compare {}: {} by {} at {:06X}{space}; {whom}",
                    stop.compare,
                    referenced_word(kind_of(stop.referenced)),
                    source_name(source_of(stop.source)),
                    stop.address
                ),
            )
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use ferrite_command::compare::{describe, device_name};

    #[test]
    fn a_trace_line_names_who_referenced() {
        let psw = Psw {
            address: 0x1002,
            ..Psw::default()
        };
        let mut gprs = [0u32; 16];
        gprs[15] = 0xF;
        let cpu = TraceEntry {
            sequence: 7,
            compare: 2,
            source: Source::Cpu(1),
            referenced: Referenced::Instruction,
            address: 0x1002,
            space: Space::Logical,
            psw: Some(psw),
            gprs: Some(gprs),
        };
        assert_eq!(entry_of(&cpu).space, Some(CompareSpace::Logical));
        let real = TraceEntry {
            space: Space::Real,
            ..cpu
        };
        assert_eq!(entry_of(&real).space, Some(CompareSpace::Real));
        let line = trace_line(&entry_of(&cpu));
        assert!(
            line.starts_with(
                "7 compare 2 CPU 1 instruction 001002 PSW 00000000 00001002 GPR 00000000"
            ),
            "{line}"
        );
        assert!(line.ends_with(" 0000000F"), "{line}");
        let device = TraceEntry {
            source: Source::Device {
                set: 1,
                address: 0x0C0,
            },
            referenced: Referenced::IoRead,
            address: 0x3000,
            space: Space::Absolute,
            psw: None,
            gprs: None,
            ..cpu
        };
        assert_eq!(entry_of(&device).space, Some(CompareSpace::Absolute));
        assert_eq!(
            trace_line(&entry_of(&device)),
            "7 compare 2 device 1:0C0 io-read 003000"
        );
        assert_eq!(device_name(0, 0x0E), "00E");
    }

    #[test]
    fn the_messages_of_the_stops() {
        let config = Configuration::new(2);
        let set = |reference, address, space, action, cpu| {
            config
                .set_compare(Compare {
                    reference,
                    address,
                    space,
                    action,
                    cpu,
                })
                .unwrap()
        };
        let one = set(Reference::Store, 0x800, Space::Real, Action::Stop, None);
        let all = set(
            Reference::Fetch,
            0x900,
            Space::Logical,
            Action::StopAll,
            None,
        );
        let io = set(
            Reference::Io,
            0x3000,
            Space::Absolute,
            Action::Stop,
            Some(1),
        );
        let io_all = set(Reference::Io, 0x4000, Space::Absolute, Action::Stop, None);
        let at = Psw {
            address: 0x1004,
            ..Psw::default()
        };
        let later = Psw {
            address: 0x1008,
            ..at
        };
        let stop = |compare, source, referenced, address| Stop {
            compare,
            source,
            referenced,
            address,
            psw: matches!(source, Source::Cpu(_)).then_some(at),
        };
        // The CPU that referenced; the PSW at the stop where it differs.
        let s = stop(one, Source::Cpu(1), Referenced::Store, 0x800);
        assert_eq!(stopped_by(&config, &s), [1]);
        // Its hit (D242 Q8): the compare's space, both PSWs, the CPUs
        // it stops.
        assert_eq!(
            hit(&config, &s, Some(&later)),
            control::CompareHit {
                compare: 1,
                source: control::Source::Cpu(1),
                kind: control::ReferenceKind::Store,
                address: 0x800,
                space: Some(CompareSpace::Real),
                psw: Some(at.to_bytes()),
                at_stop: Some(later.to_bytes()),
                stopped: vec![1],
            }
        );
        assert_eq!(
            stop_message(&config, &s, Some(&later)).to_string(),
            "FE0236I CPU 1 stopped by compare 1: store 000800 real, PSW 00000000 00001004, at the stop 00000000 00001008"
        );
        assert_eq!(
            stop_message(&config, &s, Some(&at)).to_string(),
            "FE0236I CPU 1 stopped by compare 1: store 000800 real, PSW 00000000 00001004"
        );
        // Stop all.
        let s = stop(all, Source::Cpu(0), Referenced::ImplicitFetch, 0x900);
        assert_eq!(stopped_by(&config, &s), [0, 1]);
        assert_eq!(hit(&config, &s, None).stopped, [0, 1]);
        assert!(
            stop_message(&config, &s, None)
                .to_string()
                .ends_with("implicit-fetch 000900 logical, PSW 00000000 00001004; every CPU stops")
        );
        // A channel's reference: the CPU the compare names, or all.
        let device = Source::Device {
            set: 0,
            address: 0x00E,
        };
        let s = stop(io, device, Referenced::IoRead, 0x3000);
        assert_eq!(stopped_by(&config, &s), [1]);
        assert_eq!(
            hit(&config, &s, None),
            control::CompareHit {
                compare: 3,
                source: control::Source::Device {
                    set: 0,
                    address: 0x00E
                },
                kind: control::ReferenceKind::IoRead,
                address: 0x3000,
                space: Some(CompareSpace::Absolute),
                psw: None,
                at_stop: None,
                stopped: vec![1],
            }
        );
        assert_eq!(
            stop_message(&config, &s, None).to_string(),
            "FE0237I compare 3: io-read by device 00E at 003000 absolute; CPU 1 stops"
        );
        let s = stop(io_all, device, Referenced::Ccw, 0x4000);
        assert_eq!(stopped_by(&config, &s), [0, 1]);
        assert!(
            stop_message(&config, &s, None)
                .to_string()
                .ends_with("; every CPU stops")
        );
        // A compare ended since: a channel's reference is in absolute
        // storage still, a CPU's in no space known.
        config.clear_compare(None);
        assert_eq!(stopped_by(&config, &s), [0, 1]);
        assert_eq!(hit(&config, &s, None).space, Some(CompareSpace::Absolute));
        let s = stop(one, Source::Cpu(1), Referenced::Store, 0x800);
        assert_eq!(stopped_by(&config, &s), [1]);
        assert_eq!(hit(&config, &s, None).space, None);
        assert_eq!(
            stop_message(&config, &s, None).to_string(),
            "FE0236I CPU 1 stopped by compare 1: store 000800, PSW 00000000 00001004"
        );
        assert_eq!(
            dropped_message(3).to_string(),
            "FE0236I 3 more stops by compares, not kept"
        );
        // One CPU: the CPU.
        let config = Configuration::new(1);
        let n = config
            .set_compare(Compare {
                reference: Reference::Io,
                address: 0x3000,
                space: Space::Absolute,
                action: Action::Stop,
                cpu: None,
            })
            .unwrap();
        let s = stop(n, device, Referenced::IoWrite, 0x3000);
        assert!(
            stop_message(&config, &s, None)
                .to_string()
                .ends_with("io-write by device 00E at 003000 absolute; the CPU stops")
        );
    }

    #[test]
    fn a_compare_is_described() {
        let c = Compare {
            reference: Reference::Io,
            address: 0x3001,
            space: Space::Absolute,
            action: Action::StopAll,
            cpu: Some(1),
        };
        assert_eq!(
            describe(&to_control(&c)),
            "io 003001 absolute, stop all, CPU 1"
        );
        assert_eq!(of_control(to_control(&c)), c);
    }
}
