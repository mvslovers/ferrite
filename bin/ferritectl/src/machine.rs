//! The commands of `do` that show or alter the machine's contents, the
//! address compares, the rate control, the trace and a dump (D246 step
//! 1b): each sent as the operation whose `x-ferrite-command` names it,
//! and its answer shown in the lines of `ferrite run`'s console, which
//! `crates/command` makes for both. What the SE's answer does not have,
//! the lines leave out: `display cpu`'s TOD clock and CPU id, and the
//! real and absolute addresses of `display storage` and `alter storage`.

use std::fs::{self, OpenOptions};
use std::io;
use std::path::{Path, PathBuf};

use ferrite_command::{compare, inspect};
use ferrite_control::{self as control, KeyLine, RegisterSet as Set};
use ferrite_se_api::{
    self as api, CpuAddress, CpuDisplay, Extra, Hex, Image, KeysQuery, ProblemType, RegisterSet,
    RegisterSetName, SetRateRequest, StorageBlock, StorageKeys, StorageQuery, TraceEntry,
    TraceQuery,
};
use ferrite_se_client::{Client, Request};
use serde_json::Value;

use crate::args::Args;
use crate::commands::{answer, get, job_waited, op, or_dash, record, said};
use crate::outcome::{End, Fail, Outcome};

/// The size of the block a storage key protects.
const KEY_BLOCK: u32 = 2048;

/// The parts of a dump, as `getDumpPart` names them, each with the
/// ending its file takes after FILE, as `ferrite run`'s `dump FILE`
/// writes them: storage, keys, the CPUs, and the trace when compares
/// were set.
const PARTS: [(&str, &str); 4] = [
    ("storage", ""),
    ("keys", ".keys"),
    ("cpus", ".txt"),
    ("trace", ".trace"),
];

/// An answer not of the API.
fn invalid(what: impl Into<String>) -> Fail {
    Box::new(End::fail(
        Outcome::Invalid,
        format!("an answer not of the API: {}", what.into()),
    ))
}

/// A command refused before anything is sent.
fn usage(what: impl Into<String>) -> Fail {
    Box::new(End::fail(Outcome::Usage, what))
}

/// The word of a set, as the commands and the API name it.
fn word(set: Set) -> &'static str {
    match set {
        Set::Psw => "psw",
        Set::Gpr => "gpr",
        Set::Cr => "cr",
        Set::Fpr => "fpr",
        Set::Prefix => "prefix",
        Set::Timer => "timer",
        Set::Ckc => "ckc",
    }
}

/// The set as the API names it.
fn wire(set: Set) -> RegisterSetName {
    RegisterSetName::from_name(word(set))
}

/// A CPU address of the API, of a CPU the command has checked (0 to F).
fn address(cpu: u16) -> CpuAddress {
    CpuAddress(u8::try_from(cpu).unwrap_or(u8::MAX))
}

/// A CPU's state of nothing, which the SE's registers fill.
fn blank(cpu: u16) -> control::CpuState {
    control::CpuState {
        address: cpu,
        state: control::State::Stopped,
        psw: [0; 8],
        prefix: 0,
        gpr: [0; 16],
        cr: [0; 16],
        fpr: [0; 4],
        afp: None,
        fpc: None,
        cpu_timer: 0,
        clock_comparator: 0,
        tod: 0,
        cpu_id: 0,
    }
}

/// The numbers of a set's registers, as the console numbers them, for a
/// set the SE gives with `count` values: the general and control
/// registers 0 to 15, the floating-point registers 0, 2, 4 and 6 or 0
/// to 15 (with the basic floating-point extensions), and 0 for a set of
/// one.
fn numbers(set: Set, count: usize) -> Vec<usize> {
    match (set, count) {
        (Set::Fpr, 4) => vec![0, 2, 4, 6],
        (Set::Gpr | Set::Cr | Set::Fpr, n) => (0..n).collect(),
        _ => vec![0],
    }
}

/// The values of the set `set`, as the SE gives them, into `s`: one for
/// the PSW, the prefix, the CPU timer and the clock comparator, sixteen
/// general or control registers, and four floating-point registers or
/// sixteen.
fn put(s: &mut control::CpuState, set: Set, values: &[Hex]) -> Result<(), Fail> {
    let n = values
        .iter()
        .map(|h| {
            h.to_u64()
                .ok_or_else(|| invalid(format!("{h} is no register's value")))
        })
        .collect::<Result<Vec<u64>, Fail>>()?;
    let word32 =
        |v: u64| u32::try_from(v).map_err(|_| invalid(format!("{v:X} is wider than its 32 bits")));
    match (set, n.as_slice()) {
        (Set::Psw, [v]) => s.psw = v.to_be_bytes(),
        (Set::Prefix, [v]) => s.prefix = word32(*v)?,
        (Set::Timer, [v]) => s.cpu_timer = *v,
        (Set::Ckc, [v]) => s.clock_comparator = *v,
        (Set::Gpr | Set::Cr, n) if n.len() == 16 => {
            let r = if set == Set::Gpr {
                &mut s.gpr
            } else {
                &mut s.cr
            };
            for (r, v) in r.iter_mut().zip(n) {
                *r = word32(*v)?;
            }
        }
        (Set::Fpr, [a, b, c, d]) => {
            s.fpr = [*a, *b, *c, *d];
            s.afp = None;
        }
        (Set::Fpr, n) if n.len() == 16 => {
            let mut afp = [0; 12];
            for (k, v) in n.iter().enumerate() {
                match k {
                    0 | 2 | 4 | 6 => s.fpr[k / 2] = *v,
                    1 | 3 | 5 | 7 => afp[k / 2] = *v,
                    _ => afp[k - 4] = *v,
                }
            }
            s.afp = Some(afp);
        }
        _ => {
            return Err(invalid(format!(
                "{} values of the set {}",
                n.len(),
                word(set)
            )));
        }
    }
    Ok(())
}

/// The records of `--plain` for registers: the CPU, the set, the
/// register's number as the console writes it (hex for the general and
/// control registers, decimal for the floating-point registers, `-` for
/// a set of one) and the value, one register a record.
fn register_records(cpu: u16, set: Set, values: &[Hex], skip: usize, take: usize) -> String {
    numbers(set, values.len())
        .iter()
        .zip(values)
        .skip(skip)
        .take(take)
        .map(|(n, v)| {
            let number = match set {
                Set::Gpr | Set::Cr => format!("{n:X}"),
                Set::Fpr => n.to_string(),
                _ => "-".into(),
            };
            record(&[format!("{cpu:X}"), word(set).into(), number, v.0.clone()])
        })
        .collect()
}

/// A CPU's state as `status` words it: with its wait.
fn state_text(s: &api::CpuState) -> String {
    let mut state = s.state.to_string();
    if s.disabled_wait == Some(true) {
        state.push_str(" (disabled wait)");
    } else if s.wait == Some(true) {
        state.push_str(" (wait)");
    }
    state
}

/// The sets of `display cpu`, in its order, with what the SE gives of
/// each.
fn sets(d: &CpuDisplay) -> Vec<(Set, Vec<Hex>)> {
    [
        (Set::Psw, d.cpu.psw.iter().cloned().collect()),
        (Set::Gpr, d.gpr.clone()),
        (Set::Cr, d.cr.clone()),
        (Set::Fpr, d.fpr.clone()),
        (Set::Prefix, vec![d.prefix.clone()]),
        (Set::Timer, vec![d.timer.clone()]),
        (Set::Ckc, vec![d.ckc.clone()]),
    ]
    .into_iter()
    .filter(|(_, v)| !v.is_empty())
    .collect()
}

/// `display cpu`'s lines of a CPU, as the console's but for the TOD clock
/// and the CPU id, which the SE does not give, and the records of its
/// registers.
fn cpu_shown(d: &CpuDisplay, table: &mut String, plain: &mut String) -> Result<(), Fail> {
    let cpu = u16::from(d.cpu.address.0);
    let mut s = blank(cpu);
    for (set, values) in sets(d) {
        put(&mut s, set, &values)?;
        plain.push_str(&register_records(cpu, set, &values, 0, values.len()));
    }
    let mut lines = vec![format!(
        "CPU {cpu:X} {}, PSW {}, prefix {:08X}",
        state_text(&d.cpu),
        compare::psw_text(&s.psw),
        s.prefix
    )];
    lines.extend(inspect::sixteen("GPR", &s.gpr));
    lines.extend(inspect::sixteen("CR ", &s.cr));
    lines.extend(inspect::fprs(&s));
    lines.push(format!(
        "CPU timer {:016X}, clock comparator {:016X}",
        s.cpu_timer, s.clock_comparator
    ));
    for line in lines {
        table.push_str(&line);
        table.push('\n');
    }
    Ok(())
}

/// `display cpu [N]` (`getCpu`): the CPU N, or each CPU of the image.
pub fn display_cpu(c: &Client, cpc: &str, image: &str, cpu: Option<u16>) -> Result<End, Fail> {
    let cpus = match cpu {
        Some(cpu) => vec![address(cpu)],
        None => {
            let (state, _): (Image, Value) = get(c, "getImage", &[cpc, image], None)?;
            state.cpus.iter().map(|s| s.address).collect()
        }
    };
    let mut table = String::new();
    let mut plain = String::new();
    let mut values = Vec::new();
    for (i, a) in cpus.iter().enumerate() {
        let n = a.0.to_string();
        let (d, value): (CpuDisplay, Value) = get(c, "getCpu", &[cpc, image, &n], None)?;
        if i > 0 {
            table.push('\n');
        }
        cpu_shown(&d, &mut table, &mut plain)?;
        values.push(value);
    }
    let value = match (cpu, values.len()) {
        (Some(_), 1) => values.remove(0),
        _ => Value::Array(values),
    };
    Ok(End::ok(value, table, plain))
}

/// `display psw|gpr|cr|fpr|prefix|timer|ckc [cpu N]`
/// (`displayRegisters`).
pub fn display_set(c: &Client, cpc: &str, image: &str, cpu: u16, set: Set) -> Result<End, Fail> {
    let n = cpu.to_string();
    let (shown, value): (RegisterSet, Value) =
        get(c, "displayRegisters", &[cpc, image, &n, word(set)], None)?;
    let mut s = blank(cpu);
    put(&mut s, set, &shown.values)?;
    let mut table = inspect::set_text(cpu, set, &s).join("\n");
    table.push('\n');
    let plain = register_records(cpu, set, &shown.values, 0, shown.values.len());
    Ok(End::ok(value, table, plain))
}

/// `alter psw|gpr|cr|fpr|prefix|timer|ckc [R] HEX … [cpu N]`
/// (`alterRegisters`, D244): the API alters a whole set, so the set is
/// read (`displayRegisters`), its registers from R replaced by the
/// values, and put back; nothing but another client changes it in
/// between: the SE checks the stopped state at the PUT, and a running
/// CPU is refused with nothing altered. FE0322I's text: the registers
/// altered with what they hold.
pub fn alter_set(
    c: &Client,
    cpc: &str,
    image: &str,
    cpu: u16,
    set: Set,
    first: u8,
    values: &[u64],
) -> Result<End, Fail> {
    let n = cpu.to_string();
    let path = [cpc, image, n.as_str(), word(set)];
    let (mut shown, _): (RegisterSet, Value) = get(c, "displayRegisters", &path, None)?;
    let numbers = numbers(set, shown.values.len());
    let refused = |why: String| {
        Box::new(End::fail(
            Outcome::Refused,
            format!("alter {}: {why}, nothing altered", word(set)),
        ))
    };
    let Some(at) = numbers.iter().position(|&n| n == usize::from(first)) else {
        let have: Vec<String> = numbers.iter().map(ToString::to_string).collect();
        return Err(refused(format!(
            "CPU {cpu:X} has no register {first} of the set (it has {})",
            have.join(", ")
        )));
    };
    if at + values.len() > numbers.len() {
        return Err(refused(format!(
            "{} values from register {first}: the set has {} registers",
            values.len(),
            numbers.len()
        )));
    }
    let digits = match set {
        Set::Gpr | Set::Cr | Set::Prefix => 8,
        _ => 16,
    };
    for (slot, v) in shown.values[at..].iter_mut().zip(values) {
        *slot = Hex::new(format!("{v:0digits$X}"));
    }
    let body = RegisterSet {
        set: wire(set),
        values: shown.values,
        extra: Extra::default(),
    };
    let r = Request::operation(op("alterRegisters"), &path).json(&body);
    let (altered, value): (RegisterSet, Value) = answer(c, r, "alterRegisters")?;
    let mut s = blank(cpu);
    put(&mut s, set, &altered.values)?;
    let mut table = inspect::registers_altered_text(&s, set, usize::from(first), values.len());
    table.push('\n');
    let plain = register_records(cpu, set, &altered.values, at, values.len());
    Ok(End::ok(value, table, plain))
}

/// The space as the API names it.
fn space(s: control::Space) -> api::Space {
    match s {
        control::Space::Absolute => api::Space::Absolute,
        control::Space::Real => api::Space::Real,
        control::Space::Virtual => api::Space::Virtual,
    }
}

/// The CPU a storage request names: the one whose prefix or translation
/// applies, for an absolute address only where the command named one,
/// so that the SE checks it.
fn storage_cpu(s: control::Space, cpu: u16) -> Option<CpuAddress> {
    (s != control::Space::Absolute || cpu != 0).then(|| address(cpu))
}

/// `display storage absolute|real|virtual ADDR[.LEN] [cpu N]`
/// (`displayStorage`): lines of sixteen bytes from the address, as the
/// console's; where the SE's bytes end before the length, a line says
/// why they may.
pub fn display_storage(
    c: &Client,
    cpc: &str,
    image: &str,
    s: control::Space,
    at: u32,
    length: u32,
    cpu: u16,
) -> Result<End, Fail> {
    let query = StorageQuery {
        space: space(s),
        address: Hex::from_u64(u64::from(at)),
        length: Some(length),
        cpu: storage_cpu(s, cpu),
    };
    let (block, value): (StorageBlock, Value) = get(
        c,
        "displayStorage",
        &[cpc, image],
        Some(&|r: Request| r.query(&query)),
    )?;
    let bytes = block
        .data
        .to_bytes()
        .ok_or_else(|| invalid(format!("data {} is no bytes", block.data)))?;
    let mut table = String::new();
    let mut plain = String::new();
    let mut next = u64::from(at);
    for line in bytes.chunks(16) {
        let shown = format!("{next:06X}");
        table.push_str(&inspect::bytes_line(&shown, line));
        table.push('\n');
        plain.push_str(&record(&[shown, Hex::from_bytes(line).0]));
        next += line.len() as u64;
    }
    if (bytes.len() as u64) < u64::from(length) {
        let why = match s {
            control::Space::Virtual => "beyond storage, or without a real address",
            _ => "beyond storage",
        };
        table.push_str(&format!("{next:06X}  {why}\n"));
    }
    Ok(End::ok(value, table, plain))
}

/// `alter storage absolute|real|virtual ADDR HEX [cpu N]`
/// (`alterStorage`): every CPU stopped, all of it stored or none.
pub fn alter_storage(
    c: &Client,
    cpc: &str,
    image: &str,
    s: control::Space,
    at: u32,
    bytes: &[u8],
    cpu: u16,
) -> Result<End, Fail> {
    let body = StorageBlock {
        space: space(s),
        address: Hex::from_u64(u64::from(at)),
        cpu: storage_cpu(s, cpu),
        data: Hex::from_bytes(bytes),
        extra: Extra::default(),
    };
    let r = Request::operation(op("alterStorage"), &[cpc, image]).json(&body);
    let response = c.send(r?)?;
    let table = format!("{at:06X}  {}\n", inspect::count_altered(bytes.len()));
    let plain = record(&[format!("{at:06X}"), format!("{:X}", bytes.len())]);
    Ok(End::ok(Value::Null, table, plain).with("status", response.status))
}

/// The keys of `keys`, the SE's for the address `at`: the address of the
/// first block, the console's lines and the records of `--plain`.
fn key_lines(keys: &StorageKeys, at: u32) -> Result<(u64, Vec<KeyLine>, String), Fail> {
    let block = u64::from(keys.block_size).max(1);
    let first = keys
        .address
        .to_u64()
        .unwrap_or(u64::from(at) / block * block);
    let mut lines = Vec::new();
    let mut plain = String::new();
    for (i, k) in keys.keys.iter().enumerate() {
        let key = k
            .to_bytes()
            .and_then(|b| b.first().copied())
            .ok_or_else(|| invalid(format!("key {k} is no byte")))?;
        let a = first + i as u64 * block;
        lines.push(KeyLine {
            address: a,
            key: Some(key),
        });
        plain.push_str(&record(&[format!("{a:06X}"), format!("{key:02X}")]));
    }
    Ok((first, lines, plain))
}

/// `alter key ADDR KEY ...` (`alterKeys`): every CPU stopped, all of the
/// keys set or none; the keys after it, as `display key` shows them.
pub fn alter_keys(c: &Client, cpc: &str, image: &str, at: u32, keys: &[u8]) -> Result<End, Fail> {
    let body = StorageKeys {
        address: Hex::from_u64(u64::from(at)),
        block_size: KEY_BLOCK,
        keys: keys.iter().map(|k| Hex::from_bytes(&[*k])).collect(),
        extra: Extra::default(),
    };
    let r = Request::operation(op("alterKeys"), &[cpc, image]).json(&body);
    let (altered, value): (StorageKeys, Value) = answer(c, r, "alterKeys")?;
    let (_, lines, plain) = key_lines(&altered, at)?;
    let mut table = inspect::keys_text(&lines);
    table.push('\n');
    Ok(End::ok(value, table, plain))
}

/// `display key ADDR[.LEN]` (`displayKeys`): the keys of the 2K blocks
/// from the one that holds the address, as the console's lines; where
/// the SE's keys end before the length, storage does.
pub fn display_keys(c: &Client, cpc: &str, image: &str, at: u32, length: u32) -> Result<End, Fail> {
    let query = KeysQuery {
        address: Hex::from_u64(u64::from(at)),
        length: Some(length),
    };
    let (keys, value): (StorageKeys, Value) = get(
        c,
        "displayKeys",
        &[cpc, image],
        Some(&|r: Request| r.query(&query)),
    )?;
    let block = u64::from(keys.block_size).max(1);
    let (first, mut lines, plain) = key_lines(&keys, at)?;
    let last = (u64::from(at) + u64::from(length).max(1) - 1) / block * block;
    let next = first + lines.len() as u64 * block;
    if next <= last {
        lines.push(KeyLine {
            address: next,
            key: None,
        });
    }
    let mut table = inspect::keys_text(&lines);
    table.push('\n');
    Ok(End::ok(value, table, plain))
}

/// The words of a compare's kind, space and action as `compare` writes
/// them: the API's, `stop all` for `stop-all`.
fn compare_text(k: &api::Compare) -> String {
    let at = k
        .address
        .to_u64()
        .map_or_else(|| k.address.0.clone(), |a| format!("{a:06X}"));
    let space = match (&k.space, &k.kind) {
        (Some(s), _) => s.name().to_owned(),
        (None, api::CompareKind::Io) => "absolute".into(),
        (None, _) => "logical".into(),
    };
    let action = match &k.action {
        None | Some(api::CompareAction::Stop) => "stop".to_owned(),
        Some(api::CompareAction::StopAll) => "stop all".into(),
        Some(a) => a.name().to_owned(),
    };
    let mut text = format!("{} {at} {space}, {action}", k.kind.name());
    if let Some(cpu) = k.cpu {
        text.push_str(&format!(", CPU {:X}", cpu.0));
    }
    text
}

/// `compare` (`listCompares`): the compares set, with their matches.
pub fn compares(c: &Client, cpc: &str, image: &str) -> Result<End, Fail> {
    let (set, value): (Vec<api::Compare>, Value) = get(c, "listCompares", &[cpc, image], None)?;
    if set.is_empty() {
        return Ok(End::ok(value, "no compare is set\n".into(), String::new()));
    }
    let mut table = String::new();
    let mut plain = String::new();
    for k in &set {
        let hits = k.hits.unwrap_or(0);
        table.push_str(&format!(
            "compare {}: {}; {hits} match{}\n",
            or_dash(k.number),
            compare_text(k),
            if hits == 1 { "" } else { "es" }
        ));
        plain.push_str(&compare_record(k));
    }
    Ok(End::ok(value, table, plain))
}

/// A compare as a record of `--plain`: its number, kind, address, space,
/// action, CPU and hits.
fn compare_record(k: &api::Compare) -> String {
    record(&[
        or_dash(k.number),
        k.kind.to_string(),
        k.address.0.clone(),
        or_dash(k.space.as_ref()),
        or_dash(k.action.as_ref()),
        or_dash(k.cpu.map(|c| format!("{:X}", c.0))),
        or_dash(k.hits),
    ])
}

/// `compare instruction|store|fetch|any|io ADDR …` (`setCompare`): the
/// compare as the console parsed it, its defaults applied.
pub fn set_compare(c: &Client, cpc: &str, image: &str, k: &control::Compare) -> Result<End, Fail> {
    let body = api::Compare {
        number: None,
        kind: match k.kind {
            control::Reference::Instruction => api::CompareKind::Instruction,
            control::Reference::Store => api::CompareKind::Store,
            control::Reference::Fetch => api::CompareKind::Fetch,
            control::Reference::Any => api::CompareKind::Any,
            control::Reference::Io => api::CompareKind::Io,
        },
        address: Hex::from_u64(u64::from(k.address)),
        space: Some(match k.space {
            control::CompareSpace::Logical => api::CompareSpace::Logical,
            control::CompareSpace::Real => api::CompareSpace::Real,
            control::CompareSpace::Absolute => api::CompareSpace::Absolute,
        }),
        action: Some(match k.action {
            control::CompareAction::Stop => api::CompareAction::Stop,
            control::CompareAction::StopAll => api::CompareAction::StopAll,
            control::CompareAction::Trace => api::CompareAction::Trace,
        }),
        cpu: k.cpu.map(address),
        hits: None,
        extra: Extra::default(),
    };
    let r = Request::operation(op("setCompare"), &[cpc, image]).json(&body);
    let (set, value): (api::Compare, Value) = answer(c, r, "setCompare")?;
    let table = format!("compare {}: {}\n", or_dash(set.number), compare_text(&set));
    Ok(End::ok(value, table, compare_record(&set)))
}

/// `compare off all` (`clearCompares`) and `compare off N`
/// (`clearCompare`): FE0317I's text, as the CPC says it.
pub fn clear_compare(c: &Client, cpc: &str, image: &str, number: Option<u8>) -> Result<End, Fail> {
    let (request, said) = match number {
        None => (
            Request::operation(op("clearCompares"), &[cpc, image]),
            "every compare ended".to_owned(),
        ),
        Some(n) => (
            Request::operation(op("clearCompare"), &[cpc, image, &n.to_string()]),
            format!("compare {n} ended"),
        ),
    };
    let response = c.send(request)?;
    Ok(End::ok(Value::Null, format!("{said}\n"), String::new()).with("status", response.status))
}

/// `rate step|process [cpu N]` (`setRate`): FE0318I's text, as the CPC
/// says it, and the rate control of each CPU of the image's answer as a
/// record; each CPU takes it at its next interruption point, a stopped
/// CPU at its next start.
pub fn rate(
    c: &Client,
    cpc: &str,
    image: &str,
    cpu: Option<u16>,
    rate: control::Rate,
) -> Result<End, Fail> {
    let body = SetRateRequest {
        rate: match rate {
            control::Rate::Process => api::Rate::Process,
            control::Rate::Step => api::Rate::Step,
        },
        cpu: cpu.map(address),
        extra: Extra::default(),
    };
    let r = Request::operation(op("setRate"), &[cpc, image]).json(&body);
    let (state, value): (Image, Value) = answer(c, r, "setRate")?;
    let at = compare::rate_word(rate);
    let said = match (cpu, state.cpus.len()) {
        (_, 1) => format!("rate control at {at}"),
        (Some(cpu), _) => format!("rate control of CPU {cpu:X} at {at}"),
        (None, _) => format!("rate control of every CPU at {at}"),
    };
    let plain = state
        .cpus
        .iter()
        .map(|s| {
            record(&[
                format!("{:X}", s.address.0),
                or_dash(s.rate.as_ref()),
                s.state.to_string(),
            ])
        })
        .collect();
    Ok(End::ok(value, format!("{said}\n"), plain))
}

/// Who made a traced reference, as the console names it: `CPU n`, or
/// `device [set:]number`.
fn source(e: &TraceEntry) -> String {
    match (&e.cpu, &e.device) {
        (Some(cpu), _) => format!("CPU {:X}", cpu.0),
        (None, Some(d)) => format!("device {d}"),
        (None, None) => "-".into(),
    }
}

/// A PSW of sixteen hex digits as the console writes it, in two words.
fn psw_words(psw: &Hex) -> String {
    match psw.to_u64() {
        Some(v) if psw.0.len() == 16 => compare::psw_text(&v.to_be_bytes()),
        _ => psw.0.clone(),
    }
}

/// An entry of the trace in the console's line (`compare::trace_line`).
fn trace_line(e: &TraceEntry) -> String {
    let at = match e.address.to_u64() {
        Some(v) => format!("{v:06X}"),
        None => e.address.0.clone(),
    };
    let mut line = format!(
        "{} compare {} {} {} {at}",
        e.sequence,
        e.compare,
        source(e),
        e.kind,
    );
    if let Some(psw) = &e.psw {
        line.push_str(&format!(" PSW {}", psw_words(psw)));
    }
    if let Some(gpr) = &e.gpr {
        line.push_str(" GPR");
        for g in gpr {
            line.push(' ');
            line.push_str(&g.0);
        }
    }
    line
}

/// `display trace [N]` (`displayTrace`): the last N entries, oldest
/// first.
pub fn trace(c: &Client, cpc: &str, image: &str, last: u32) -> Result<End, Fail> {
    let query = TraceQuery { last: Some(last) };
    let (entries, value): (Vec<TraceEntry>, Value) = get(
        c,
        "displayTrace",
        &[cpc, image],
        Some(&|r: Request| r.query(&query)),
    )?;
    if entries.is_empty() {
        return Ok(End::ok(value, "the trace is empty\n".into(), String::new()));
    }
    let mut table = String::new();
    let mut plain = String::new();
    for e in &entries {
        table.push_str(&trace_line(e));
        table.push('\n');
        let mut fields = vec![
            e.sequence.to_string(),
            e.compare.to_string(),
            source(e),
            e.kind.to_string(),
            e.address.to_string(),
            or_dash(e.psw.as_ref()),
        ];
        fields.extend(e.gpr.iter().flatten().map(|g| g.0.clone()));
        plain.push_str(&record(&fields));
    }
    Ok(End::ok(value, table, plain))
}

/// The files of `dump FILE`: FILE, and FILE with each part's ending.
pub(crate) fn dump_files(file: &str) -> Vec<(&'static str, PathBuf)> {
    PARTS
        .iter()
        .map(|(part, ending)| (*part, PathBuf::from(format!("{file}{ending}"))))
        .collect()
}

/// Files to be written, checked before anything is sent: none of them
/// there yet, and the directory of the first there. `what` writes them.
pub(crate) fn new_files(files: &[&Path], what: &str) -> Result<(), Fail> {
    if let Some(f) = files.iter().find(|f| f.symlink_metadata().is_ok()) {
        return Err(usage(format!(
            "not sent: {} exists; {what} writes no file over another",
            f.display()
        )));
    }
    let Some(first) = files.first() else {
        return Ok(());
    };
    let dir = first
        .parent()
        .filter(|d| !d.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    if !dir.is_dir() {
        return Err(usage(format!(
            "not sent: no directory {} for {}",
            dir.display(),
            first.display()
        )));
    }
    Ok(())
}

/// `dump FILE` (`dump`, then `getDumpPart`): the SE takes the dump and
/// keeps it as `dump-NNN` in the CPC directory (a client names no host
/// path of the SE's); `do` waits for the job and writes its parts here,
/// FILE relative to the current directory, as `ferrite run`'s
/// `dump FILE` writes them: FILE (storage), FILE.keys, FILE.txt (the
/// CPUs) and FILE.trace (the trace, when compares were set). None of
/// them may exist yet, and the dump is not sent then, nor with
/// `--no-wait`.
pub fn dump(c: &Client, args: &Args, cpc: &str, image: &str, file: &str) -> Result<End, Fail> {
    if !args.wait {
        return Err(usage(
            "not sent: dump waits for its job to write FILE here; --no-wait is not for it",
        ));
    }
    let files = dump_files(file);
    let paths: Vec<&Path> = files.iter().map(|(_, f)| f.as_path()).collect();
    new_files(&paths, "dump")?;
    let r = Request::operation(op("dump"), &[cpc, image]);
    let mut end = job_waited(c, Ok(r), args)?;
    if end.outcome != Outcome::Ok {
        return Ok(end);
    }
    let Some(id) = end
        .result
        .as_ref()
        .and_then(|j| j.pointer("/result/dump"))
        .and_then(Value::as_str)
        .map(str::to_owned)
    else {
        return Err(invalid("the dump's job names no dump (result.dump)"));
    };
    match write_parts(c, cpc, image, &id, &files, &format!("{id} taken; ")) {
        Ok((table, plain)) => {
            end.table = format!("{id} written to\n{table}");
            end.plain = plain;
            // Written all the same, where the job tells of an error.
            Ok(said(end.with("dump", id)))
        }
        Err(mut failed) => {
            failed.result = end.result.take();
            Err(failed)
        }
    }
}

/// The parts `files` of the dump `id` read (`getDumpPart`), each
/// streamed into its new file, as they come: never whole in memory. A
/// dump without compares set has no trace, which is skipped. The lines
/// for a person and the records; a failure names the files written
/// before it, after `lead`, and the dump (`dump` in `--json`).
pub(crate) fn write_parts(
    c: &Client,
    cpc: &str,
    image: &str,
    id: &str,
    files: &[(&'static str, PathBuf)],
    lead: &str,
) -> Result<(String, String), Fail> {
    let mut table = String::new();
    let mut plain = String::new();
    // The files written so far, which a later part's failure names
    // (D246 step 1b-1).
    let mut written_so_far: Vec<String> = Vec::new();
    let not_all = |done: &[String], path: &Path| match done {
        [] => format!("{} not written", path.display()),
        [one] => format!("{one} written, {} not", path.display()),
        [first @ .., last] => format!(
            "{} and {last} written, {} not",
            first.join(", "),
            path.display()
        ),
    };
    for (part, path) in files {
        let request = Request::operation(op("getDumpPart"), &[cpc, image, id, part]);
        let written = match c.download(request) {
            Ok(mut body) => write_new(path, &mut body),
            // A dump without compares set has no trace.
            Err(e) if *part == "trace" && e.problem_type() == Some(ProblemType::NotFound) => {
                continue;
            }
            Err(e) => {
                let mut failed = End::from(e);
                failed.message = Some(format!(
                    "{lead}its part {part} not read, so {}: {}",
                    not_all(&written_so_far, path),
                    failed.message.unwrap_or_default()
                ));
                return Err(Box::new(failed.with("dump", id)));
            }
        };
        match written {
            Ok(bytes) => {
                written_so_far.push(path.display().to_string());
                table.push_str(&format!("{}  {bytes} bytes ({part})\n", path.display()));
                plain.push_str(&record(&[
                    (*part).to_owned(),
                    path.display().to_string(),
                    bytes.to_string(),
                ]));
            }
            Err(e) => {
                let failed = End::fail(
                    Outcome::Failed,
                    format!("{lead}{}: {e}", not_all(&written_so_far, path)),
                );
                return Err(Box::new(failed.with("dump", id)));
            }
        }
    }
    Ok((table, plain))
}

/// Writes `body` to a new file at `path`: none there before, and none
/// left of it where the body fails. The bytes written.
pub(crate) fn write_new(path: &Path, body: &mut dyn io::Read) -> io::Result<u64> {
    let mut out = OpenOptions::new().write(true).create_new(true).open(path)?;
    match io::copy(body, &mut out).and_then(|n| out.sync_all().map(|()| n)) {
        Ok(n) => Ok(n),
        Err(e) => {
            drop(out);
            let _ = fs::remove_file(path);
            Err(e)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hex(s: &str) -> Hex {
        Hex::new(s)
    }

    /// The registers of the API, put into a state, show as the console
    /// shows the same state.
    #[test]
    fn a_set_shows_as_the_console_shows_it() {
        let mut s = blank(1);
        let gprs: Vec<Hex> = (0..16).map(|n| hex(&format!("{:08X}", n * 0x11))).collect();
        put(&mut s, Set::Gpr, &gprs).unwrap();
        assert_eq!(s.gpr[15], 0xFF);
        assert_eq!(
            inspect::set_text(1, Set::Gpr, &s)[3],
            "GPR C-F 000000CC 000000DD 000000EE 000000FF"
        );
        put(&mut s, Set::Psw, &[hex("070C0000800A0B0C")]).unwrap();
        assert_eq!(
            inspect::set_text(1, Set::Psw, &s),
            ["CPU 1 PSW 070C0000 800A0B0C"]
        );
        let sixteen: Vec<Hex> = (0..16).map(|n| hex(&format!("{n:016X}"))).collect();
        put(&mut s, Set::Fpr, &sixteen).unwrap();
        for n in 0..16 {
            assert_eq!(inspect::fpr_value(&s, n), n as u64, "FPR {n}");
        }
        let four = [hex("1"), hex("2"), hex("3"), hex("4")];
        put(&mut s, Set::Fpr, &four).unwrap();
        assert_eq!(
            inspect::set_text(1, Set::Fpr, &s),
            ["FPR 0 0000000000000001 2 0000000000000002 4 0000000000000003 6 0000000000000004"]
        );
        assert!(put(&mut s, Set::Gpr, &four).is_err());
        assert!(put(&mut s, Set::Prefix, &[hex("100000000")]).is_err());
    }

    #[test]
    fn a_set_s_records_number_its_registers_as_the_console_does() {
        let four = [hex("1"), hex("2"), hex("3"), hex("4")];
        assert_eq!(
            register_records(0, Set::Fpr, &four, 1, 2),
            "0\tfpr\t2\t2\n0\tfpr\t4\t3\n"
        );
        let gprs: Vec<Hex> = (0..16).map(|_| hex("00000000")).collect();
        assert!(register_records(2, Set::Gpr, &gprs, 10, 1).starts_with("2\tgpr\tA\t"));
        assert_eq!(
            register_records(0, Set::Timer, &[hex("05")], 0, 1),
            "0\ttimer\t-\t05\n"
        );
    }

    /// A compare as the API gives it shows in the console's words.
    #[test]
    fn a_compare_shows_as_the_console_shows_it() {
        let console = control::Compare {
            kind: control::Reference::Store,
            address: 0x1002,
            space: control::CompareSpace::Real,
            action: control::CompareAction::StopAll,
            cpu: Some(1),
        };
        let api = api::Compare {
            number: Some(2),
            kind: api::CompareKind::Store,
            address: hex("1002"),
            space: Some(api::CompareSpace::Real),
            action: Some(api::CompareAction::StopAll),
            cpu: Some(CpuAddress(1)),
            hits: Some(1),
            extra: Extra::default(),
        };
        assert_eq!(compare_text(&api), compare::describe(&console));
        let io = api::Compare {
            kind: api::CompareKind::Io,
            space: None,
            action: None,
            cpu: None,
            ..api
        };
        assert_eq!(compare_text(&io), "io 001002 absolute, stop");
    }

    /// An entry of the trace as the API gives it shows in the console's
    /// line.
    #[test]
    fn an_entry_shows_as_the_console_shows_it() {
        let console = control::TraceEntry {
            sequence: 7,
            compare: 1,
            source: control::Source::Cpu(1),
            kind: control::ReferenceKind::ImplicitStore,
            address: 0x48,
            space: None,
            psw: Some([0x07, 0x0C, 0, 0, 0, 0, 0x10, 0x02]),
            gpr: Some([1; 16]),
        };
        let api = TraceEntry {
            sequence: 7,
            compare: 1,
            cpu: Some(CpuAddress(1)),
            device: None,
            kind: api::ReferenceKind::ImplicitStore,
            space: None,
            address: hex("48"),
            psw: Some(hex("070C000000001002")),
            gpr: Some((0..16).map(|_| hex("00000001")).collect()),
        };
        assert_eq!(trace_line(&api), compare::trace_line(&console));
        let console = control::TraceEntry {
            source: control::Source::Device {
                set: 1,
                address: 0xC0,
            },
            kind: control::ReferenceKind::Ccw,
            psw: None,
            gpr: None,
            ..console
        };
        let api = TraceEntry {
            cpu: None,
            device: Some(api::DeviceNumber::new(Some(1), 0xC0)),
            kind: api::ReferenceKind::Ccw,
            psw: None,
            gpr: None,
            ..api
        };
        assert_eq!(trace_line(&api), compare::trace_line(&console));
    }

    #[test]
    fn a_dump_s_files_are_the_console_s() {
        let files: Vec<String> = dump_files("d/core")
            .iter()
            .map(|(_, f)| f.display().to_string())
            .collect();
        assert_eq!(
            files,
            ["d/core", "d/core.keys", "d/core.txt", "d/core.trace"]
        );
    }
}
