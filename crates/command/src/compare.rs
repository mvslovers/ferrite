//! The address-compare controls and the rate control as commands (D218;
//! GA22-7000-10 pp. 12-1 to 12-6): `compare`, `rate`, `display
//! trace`, and the test indicator of `status`, each an order of the
//! CPC's, whose replies they show. The compares themselves are the
//! configuration's, on the CPC's side, which is `ferrite`'s.

use std::fmt::Write as _;

use ferrite_control as control;
use ferrite_control::{CompareAction, CompareSpace, Compared, OrderKind, Rate, ReplyKind};

use crate::console::Orders;

/// The compares a configuration can have at once (D218 Q1), as the
/// CPC's configuration has them: `compare off N` checks N before the CPC
/// is asked.
pub const COMPARES: usize = 8;

/// The entries `display trace` shows without a number.
pub const TRACE_SHOWN: usize = 20;

/// The words of a reference type, as `compare` takes them.
const REFERENCES: [(&str, control::Reference); 5] = [
    ("instruction", control::Reference::Instruction),
    ("store", control::Reference::Store),
    ("fetch", control::Reference::Fetch),
    ("any", control::Reference::Any),
    ("io", control::Reference::Io),
];

/// The words of a kind of address (D218 Q3; D63's words, `logical` for
/// its `virtual`).
const SPACES: [(&str, CompareSpace); 3] = [
    ("logical", CompareSpace::Logical),
    ("real", CompareSpace::Real),
    ("absolute", CompareSpace::Absolute),
];

const GRAMMAR: &str = "compare instruction|store|fetch|any|io ADDR [logical|real|absolute] [stop [all]|trace] [cpu N], compare off [N|all], or compare";

fn reference_word(r: control::Reference) -> &'static str {
    REFERENCES
        .iter()
        .find(|(_, x)| *x == r)
        .map_or("?", |(w, _)| w)
}

/// The word of a kind of address, as `compare` takes it.
pub fn space_word(s: CompareSpace) -> &'static str {
    SPACES.iter().find(|(_, x)| *x == s).map_or("?", |(w, _)| w)
}

/// The word of a reference in the trace and the messages.
pub fn referenced_word(r: control::ReferenceKind) -> &'static str {
    use control::ReferenceKind as K;
    match r {
        K::Instruction => "instruction",
        K::Fetch => "fetch",
        K::Store => "store",
        K::ImplicitFetch => "implicit-fetch",
        K::ImplicitStore => "implicit-store",
        K::IoRead => "io-read",
        K::IoWrite => "io-write",
        K::Ccw => "ccw",
        K::Idaw => "idaw",
    }
}

/// A device as the console names it: its device number, after its
/// channel set where that is not 0 (D213; `1:0C0`).
pub fn device_name(set: u16, address: u16) -> String {
    if set == 0 {
        format!("{address:03X}")
    } else {
        format!("{set:X}:{address:03X}")
    }
}

/// Who made a reference: `CPU n`, or `device [set:]number`.
pub fn source_name(s: control::Source) -> String {
    match s {
        control::Source::Cpu(cpu) => format!("CPU {cpu:X}"),
        control::Source::Device { set, address } => {
            format!("device {}", device_name(set, address))
        }
    }
}

/// A PSW in two words of hex.
pub fn psw_text(psw: &[u8; 8]) -> String {
    let hex: String = psw.iter().map(|b| format!("{b:02X}")).collect();
    format!("{} {}", &hex[..8], &hex[8..])
}

/// A compare as `compare` lists it: `instruction 001002 logical, stop`,
/// with the CPU it names.
pub fn describe(c: &control::Compare) -> String {
    let action = match c.action {
        CompareAction::Stop => "stop",
        CompareAction::StopAll => "stop all",
        CompareAction::Trace => "trace",
    };
    let mut text = format!(
        "{} {:06X} {}, {action}",
        reference_word(c.kind),
        c.address,
        space_word(c.space)
    );
    if let Some(cpu) = c.cpu {
        let _ = write!(text, ", CPU {cpu:X}");
    }
    text
}

/// `compare …` (D218 Q7): sets a compare, lists them, or ends them.
pub fn compare(cpc: &mut dyn Orders, args: &[&str]) -> Result<String, String> {
    let lower: Vec<String> = args.iter().map(|a| a.to_ascii_lowercase()).collect();
    let words: Vec<&str> = lower.iter().map(String::as_str).collect();
    let done = |reply: ReplyKind| match reply {
        ReplyKind::Done { messages, .. } => Ok(messages
            .into_iter()
            .map(|m| m.text)
            .collect::<Vec<_>>()
            .join("\n")),
        other => Err(format!("compare: the CPC replied {other:?}")),
    };
    match words.as_slice() {
        [] => match cpc.order(OrderKind::Compares)? {
            ReplyKind::Compares(set) => Ok(list(&set)),
            other => Err(format!("compare: the CPC replied {other:?}")),
        },
        ["off"] | ["off", "all"] => done(cpc.order(OrderKind::ClearCompare { number: None })?),
        ["off", n] => {
            let k: u8 = n
                .parse()
                .ok()
                .filter(|k| (1..=COMPARES).contains(&usize::from(*k)))
                .ok_or_else(|| format!("compare off {n}: a compare's number is 1 to {COMPARES}"))?;
            done(cpc.order(OrderKind::ClearCompare { number: Some(k) })?)
        }
        [kind, address, rest @ ..] => {
            let c = parse(cpc.cpus(), kind, address, rest)?;
            match cpc.order(OrderKind::SetCompare(c))? {
                ReplyKind::Compares(set) if set.len() == 1 => Ok(format!(
                    "compare {}: {}",
                    set[0].number,
                    describe(&set[0].compare)
                )),
                other => Err(format!("compare: the CPC replied {other:?}")),
            }
        }
        _ => Err(GRAMMAR.into()),
    }
}

/// The compare of `compare KIND ADDR [space] [stop [all]|trace] [cpu N]`,
/// the words after the address in this order, each optional.
fn parse(cpus: u16, kind: &str, address: &str, rest: &[&str]) -> Result<control::Compare, String> {
    let reference = REFERENCES
        .iter()
        .find(|(w, _)| *w == kind)
        .map(|(_, r)| *r)
        .ok_or_else(|| format!("compare {kind}: {GRAMMAR}"))?;
    let address = u32::from_str_radix(address, 16)
        .map_err(|_| format!("compare: the address {address:?} is not hexadecimal"))?;
    let mut rest = rest;
    let mut space = None;
    if let Some((w, tail)) = rest.split_first()
        && let Some((_, s)) = SPACES.iter().find(|(x, _)| x == w)
    {
        space = Some(*s);
        rest = tail;
    }
    let mut action = CompareAction::Stop;
    match rest {
        ["stop", "all", tail @ ..] => {
            action = CompareAction::StopAll;
            rest = tail;
        }
        ["stop", tail @ ..] => rest = tail,
        ["trace", tail @ ..] => {
            action = CompareAction::Trace;
            rest = tail;
        }
        _ => {}
    }
    let cpu = match rest {
        [] => None,
        ["cpu", n] => Some(
            u16::from_str_radix(n, 16)
                .ok()
                .filter(|c| *c < cpus)
                .ok_or_else(|| {
                    format!("compare: {n:?} is not a CPU address (0 to {:X})", cpus - 1)
                })?,
        ),
        _ => return Err(GRAMMAR.into()),
    };
    // A channel's addresses are absolute (D218 Q3).
    let space = space.unwrap_or(if reference == control::Reference::Io {
        CompareSpace::Absolute
    } else {
        CompareSpace::Logical
    });
    Ok(control::Compare {
        kind: reference,
        address,
        space,
        action,
        cpu,
    })
}

/// The compares set, numbered, with their matches.
fn list(compares: &[Compared]) -> String {
    if compares.is_empty() {
        return "no compare is set".into();
    }
    compares
        .iter()
        .map(|c| {
            format!(
                "compare {}: {}; {} match{}",
                c.number,
                describe(&c.compare),
                c.hits,
                if c.hits == 1 { "" } else { "es" }
            )
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// `rate step|process [cpu N]` (D218 Q6): the rate control of a CPU, or
/// of each.
pub fn rate(cpc: &mut dyn Orders, args: &[&str]) -> Result<String, String> {
    let cpus = cpc.cpus();
    let grammar = "rate step|process [cpu N]";
    let (position, rest) = args.split_first().ok_or(grammar)?;
    let rate = if position.eq_ignore_ascii_case("step") {
        Rate::Step
    } else if position.eq_ignore_ascii_case("process") {
        Rate::Process
    } else {
        return Err(grammar.into());
    };
    let cpu = match rest {
        [] => None,
        [c, n] if c.eq_ignore_ascii_case("cpu") => Some(
            u16::from_str_radix(n, 16)
                .ok()
                .filter(|c| *c < cpus)
                .ok_or_else(|| format!("rate: {n:?} is not a CPU address (0 to {:X})", cpus - 1))?,
        ),
        _ => return Err(grammar.into()),
    };
    match cpc.order(OrderKind::Rate { cpu, rate })? {
        ReplyKind::Done { messages, .. } => Ok(messages
            .into_iter()
            .map(|m| m.text)
            .collect::<Vec<_>>()
            .join("\n")),
        other => Err(format!("rate: the CPC replied {other:?}")),
    }
}

/// The position of a rate control, for the operator.
pub fn rate_word(rate: Rate) -> &'static str {
    match rate {
        Rate::Process => "process",
        Rate::Step => "instruction step",
    }
}

/// What `status` adds for a CPU: its rate control, and the test
/// indicator when it is on (D218 Q7, Q8).
pub fn status(s: &control::CpuStatus) -> String {
    let mut text = format!(", rate {}", rate_word(s.rate));
    if s.test {
        text.push_str(", test");
    }
    text
}

/// An entry of the trace in one line: the sequence number, the compare,
/// who made the reference, the reference and the address in the
/// compare's space; for a CPU, the PSW and the general registers at the
/// reference.
pub fn trace_line(e: &control::TraceEntry) -> String {
    let mut line = format!(
        "{} compare {} {} {} {:06X}",
        e.sequence,
        e.compare,
        source_name(e.source),
        referenced_word(e.kind),
        e.address
    );
    if let Some(psw) = &e.psw {
        let _ = write!(line, " PSW {}", psw_text(psw));
    }
    if let Some(gprs) = &e.gpr {
        line.push_str(" GPR");
        for g in gprs {
            let _ = write!(line, " {g:08X}");
        }
    }
    line
}

/// `display trace [N]` (D218 Q7): the last N entries, [`TRACE_SHOWN`]
/// without N.
pub fn display_trace(cpc: &mut dyn Orders, args: &[&str]) -> Result<String, String> {
    let n: u32 = match args {
        [] => TRACE_SHOWN as u32,
        [n] => n
            .parse()
            .ok()
            .filter(|n| *n > 0)
            .ok_or_else(|| format!("display trace {n}: the number is decimal, at least 1"))?,
        _ => return Err("display trace [N]".into()),
    };
    let entries = match cpc.order(OrderKind::Trace { last: n })? {
        ReplyKind::Trace(entries) => entries,
        other => return Err(format!("display trace: the CPC replied {other:?}")),
    };
    if entries.is_empty() {
        return Ok("the trace is empty".into());
    }
    Ok(entries
        .iter()
        .map(trace_line)
        .collect::<Vec<_>>()
        .join("\n"))
}
