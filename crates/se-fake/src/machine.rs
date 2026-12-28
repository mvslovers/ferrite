//! A CPC's machine as the fake SE holds it (D246 step 1b): its storage,
//! the storage keys, the CPUs' registers, the address compares, the
//! trace, the dumps taken and the faults set on its disks' media, which
//! the displays show and the alters, the compares, the rate control, a
//! dump and `fault` change, each as the real SE does it and refuses it
//! where a client's test needs that. The fake has no prefixing and no
//! translation: a real or virtual address is the absolute one. Each
//! change is an event: a message for an alter, a compare ended and a
//! fault set or cleared (FE0315I, FE0322I, FE0323I, FE0317I, FE0232I, FE0234I),
//! the CPC's status for the rate control, and the dump's job.

use std::collections::BTreeMap;

use ferrite_http::head::RequestHead;
use ferrite_se_api::{
    ClearFaultsQuery, Compare, CompareAction, CompareKind, CompareSpace, CpuAddress, CpuDisplay,
    CpuStateName, DeviceNumber, Dump, DumpReason, Event, EventType, Extra, Fault, FaultArea,
    FaultKind, FieldError, Hex, KeysQuery, OCTET_STREAM, Operation, PathParams, Pointer, Problem,
    ProblemType, Query, RegisterSet, RegisterSetName, SetRateRequest, Severity, Space,
    StorageBlock, StorageKeys, StorageQuery, TEXT, TraceEntry, TraceQuery, V1,
};

use ferrite_control::{
    FaultArea as PlacedArea, FaultOrder, FaultPlace, FaultRecord, FaultSelector,
};

use crate::{
    Effect, Reply, TIME, World, blank, job, json, no_content, not_found, param, problem, refuse,
    required,
};

/// The storage a CPC of [`World::with_cpc`] has: 64K.
pub const STORAGE: usize = 0x1_0000;
/// The size of the block a storage key protects.
const KEY_BLOCK: usize = 2048;
/// The bytes `displayStorage` and `displayKeys` show without a length.
const LENGTH: u32 = 256;
/// The most bytes one alter stores.
const ALTER_MOST: usize = 0x1000;
/// The most keys one alter sets.
const KEYS_MOST: usize = 32;
/// The compares a CPC holds at once.
const COMPARES: u8 = 8;
/// The trace entries `displayTrace` gives without `last`.
const TRACE_SHOWN: u32 = 50;
/// The disks whose faults the drive models (D199 Q4): a device of
/// [`World::devices`] of another type keeps none.
const FAULTED: [&str; 10] = [
    "2314", "2319", "3330", "3333", "3340", "3344", "3350", "3375", "3380", "3370",
];

/// A CPU's registers.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FakeRegisters {
    /// The PSW, as 64 bits.
    pub psw: u64,
    /// The general registers.
    pub gpr: [u32; 16],
    /// The control registers.
    pub cr: [u32; 16],
    /// The floating-point registers: S/370's 0, 2, 4 and 6, or all
    /// sixteen with the basic floating-point extensions, in order.
    pub fpr: Vec<u64>,
    /// The prefix.
    pub prefix: u32,
    /// The CPU timer.
    pub timer: u64,
    /// The clock comparator.
    pub ckc: u64,
}

impl Default for FakeRegisters {
    fn default() -> Self {
        Self {
            psw: 0,
            gpr: [0; 16],
            cr: [0; 16],
            fpr: vec![0; 4],
            prefix: 0,
            timer: 0,
            ckc: 0,
        }
    }
}

impl FakeRegisters {
    /// The values of the set, as `displayRegisters` gives them.
    fn values(&self, set: &RegisterSetName) -> Vec<Hex> {
        let word = |w: &u32| Hex::new(format!("{w:08X}"));
        let doubleword = |d: &u64| Hex::new(format!("{d:016X}"));
        match set {
            RegisterSetName::Psw => vec![doubleword(&self.psw)],
            RegisterSetName::Gpr => self.gpr.iter().map(word).collect(),
            RegisterSetName::Cr => self.cr.iter().map(word).collect(),
            RegisterSetName::Fpr => self.fpr.iter().map(doubleword).collect(),
            RegisterSetName::Prefix => vec![word(&self.prefix)],
            RegisterSetName::Timer => vec![doubleword(&self.timer)],
            RegisterSetName::Ckc => vec![doubleword(&self.ckc)],
            RegisterSetName::Unknown(_) => Vec::new(),
        }
    }

    /// The set from `values`, one a register, each of its register's
    /// width, as `alterRegisters` takes it; the prefix masked to bits
    /// 8-19 as SET PREFIX masks it.
    fn alter(&mut self, set: &RegisterSetName, values: &[u64]) {
        let word = |v: u64| v as u32;
        match set {
            RegisterSetName::Psw => self.psw = values[0],
            RegisterSetName::Gpr => {
                for (r, v) in self.gpr.iter_mut().zip(values) {
                    *r = word(*v);
                }
            }
            RegisterSetName::Cr => {
                for (r, v) in self.cr.iter_mut().zip(values) {
                    *r = word(*v);
                }
            }
            RegisterSetName::Fpr => self.fpr = values.to_vec(),
            RegisterSetName::Prefix => self.prefix = word(values[0]) & 0x000F_F000,
            RegisterSetName::Timer => self.timer = values[0],
            RegisterSetName::Ckc => self.ckc = values[0],
            RegisterSetName::Unknown(_) => {}
        }
    }

    /// FE0322I's text after an alter of the set by the API, which alters
    /// a whole set: each register of it with what it holds, in the words
    /// of `ferrite run`'s console (D246 step 1b-1).
    fn altered_text(&self, cpu: usize, set: &RegisterSetName) -> String {
        let sixteen = |name: &str, r: &[u32; 16]| {
            let fields: Vec<String> = r
                .iter()
                .enumerate()
                .map(|(n, v)| format!("{n:X} {v:08X}"))
                .collect();
            format!("{name} {}", fields.join(" "))
        };
        let words = match set {
            RegisterSetName::Psw => {
                format!("PSW {:08X} {:08X}", self.psw >> 32, self.psw & 0xFFFF_FFFF)
            }
            RegisterSetName::Gpr => sixteen("GPR", &self.gpr),
            RegisterSetName::Cr => sixteen("CR", &self.cr),
            RegisterSetName::Fpr => {
                // S/370's four are 0, 2, 4 and 6; all sixteen in order.
                let step = if self.fpr.len() == 16 { 1 } else { 2 };
                let fields: Vec<String> = self
                    .fpr
                    .iter()
                    .enumerate()
                    .map(|(i, v)| format!("{} {v:016X}", i * step))
                    .collect();
                format!("FPR {}", fields.join(" "))
            }
            RegisterSetName::Prefix => format!("prefix {:08X}", self.prefix),
            RegisterSetName::Timer => format!("CPU timer {:016X}", self.timer),
            RegisterSetName::Ckc => format!("clock comparator {:016X}", self.ckc),
            RegisterSetName::Unknown(name) => name.clone(),
        };
        format!("CPU {cpu:X} altered: {words}")
    }
}

/// A dump the fake SE took, or a test put there: its parts as they
/// were at its time.
#[derive(Clone, Debug)]
pub struct FakeDump {
    /// Its id, `dump-NNN`, or `wait-NNN` for one at a disabled wait.
    pub id: String,
    /// Why it was taken: `operator` for the fake SE's own.
    pub reason: DumpReason,
    /// Storage (FILE).
    pub storage: Vec<u8>,
    /// The keys (FILE.keys).
    pub keys: Vec<u8>,
    /// The CPUs (FILE.txt).
    pub cpus: String,
    /// The trace (FILE.trace), when compares were set.
    pub trace: Option<String>,
}

/// A CPC's machine.
#[derive(Clone, Debug, Default)]
pub struct FakeMachine {
    /// The CPC.
    pub cpc: String,
    /// Storage, absolute: [`STORAGE`] bytes of zeros at first.
    pub storage: Vec<u8>,
    /// A storage key a 2K block, as ISK gives it.
    pub keys: Vec<u8>,
    /// The CPUs' registers, by address.
    pub registers: Vec<FakeRegisters>,
    /// The compares set, numbered, as `listCompares` gives them.
    pub compares: Vec<Compare>,
    /// The trace, oldest first: a test adds the entries.
    pub trace: Vec<TraceEntry>,
    /// The dumps taken, oldest first.
    pub dumps: Vec<FakeDump>,
    /// The faults set on the media of its disks, by device number, each
    /// as `listFaults` gives it.
    pub faults: BTreeMap<u16, Vec<Fault>>,
}

impl FakeMachine {
    /// The machine of a CPC of `cpus` CPUs, as [`World::with_cpc`] makes
    /// it.
    pub fn new(cpc: &str, cpus: u8) -> Self {
        Self {
            cpc: cpc.into(),
            storage: vec![0; STORAGE],
            keys: vec![0; STORAGE / KEY_BLOCK],
            registers: vec![FakeRegisters::default(); usize::from(cpus)],
            ..Self::default()
        }
    }

    /// A dump as it is now, with the id `id`.
    pub(crate) fn dumped(&self, id: &str) -> FakeDump {
        let cpus = self
            .registers
            .iter()
            .enumerate()
            .map(|(n, r)| format!("CPU {n:X} PSW {:016X} prefix {:08X}\n", r.psw, r.prefix))
            .collect();
        FakeDump {
            id: id.into(),
            reason: DumpReason::Operator,
            storage: self.storage.clone(),
            keys: self.keys.clone(),
            cpus,
            trace: (!self.compares.is_empty()).then(|| {
                self.trace
                    .iter()
                    .map(|e| format!("{}\n", serde_json::to_string(e).unwrap_or_default()))
                    .collect()
            }),
        }
    }
}

/// A member of the body refused (422).
fn member(at: Pointer, detail: impl Into<String>) -> Reply {
    problem(Problem::invalid(vec![FieldError::member(
        &at,
        detail.into(),
    )]))
}

/// A query's parameter refused (422).
fn parameter(name: &str, detail: impl Into<String>) -> Reply {
    problem(Problem::invalid(vec![FieldError::parameter(
        name,
        detail.into(),
    )]))
}

/// A request's query, as the SE parses it.
fn query<Q: Query>(text: &str) -> Result<Q, Reply> {
    Q::parse(text).map_err(|errors| problem(Problem::invalid(errors)))
}

/// An address of the API as a number.
fn address(hex: &Hex) -> Option<usize> {
    hex.to_u64().and_then(|a| usize::try_from(a).ok())
}

impl World {
    /// The machine of the CPC `cpc`.
    pub fn machine(&mut self, cpc: &str) -> Option<&mut FakeMachine> {
        self.machines.iter_mut().find(|m| m.cpc == cpc)
    }

    /// A message of the CPC, as the real SE says one, of a CPU where the
    /// real one names it: an event.
    fn say(&mut self, cpc: &str, id: &str, text: String, cpu: Option<CpuAddress>) {
        let message = ferrite_se_api::Message {
            id: id.into(),
            severity: Severity::Info,
            text,
            time: Some(TIME.into()),
            cpu,
            device: None,
            acting_user: None,
            request_id: None,
            line: None,
        };
        self.emit(Event {
            message: Some(message),
            ..blank(EventType::Message, cpc)
        });
    }

    /// The image `image` of the CPC `cpc` that serves: 404 for an image
    /// it does not have, 409 `wrong-state` for a CPC without power. The
    /// image's CPUs, by address, with their states.
    fn serving(&mut self, cpc: &str, image: &str) -> Result<Vec<CpuStateName>, Reply> {
        let Some(c) = self.cpc(cpc) else {
            return Err(not_found(format!("no CPC {cpc}")));
        };
        if c.state == ferrite_se_api::CpcStateName::NoPower {
            return Err(refuse(
                ProblemType::WrongState,
                409,
                format!("{cpc} has no power"),
            ));
        }
        let Some(i) = c.images.iter().flatten().find(|i| i.name == image) else {
            return Err(not_found(format!("no image {image} of {cpc}")));
        };
        let states = i.cpus.iter().map(|c| c.state.clone()).collect();
        if self.machine(cpc).is_none() {
            return Err(not_found(format!("{cpc} has no machine")));
        }
        Ok(states)
    }
}

/// The CPU of the path, which the image has (else 404).
fn path_cpu(params: &PathParams, cpus: usize) -> Result<usize, Reply> {
    let a = param(params, "address");
    match a.parse::<usize>() {
        Ok(n) if n < cpus => Ok(n),
        _ => Err(not_found(format!(
            "the image has no CPU {a} (0 to {:X})",
            cpus.saturating_sub(1)
        ))),
    }
}

/// The operations of the machine's contents, the compares, the rate
/// control, the trace and the dumps; `None` for any other.
pub(crate) fn handle(
    world: &mut World,
    op: &Operation,
    params: &PathParams,
    query_text: &str,
    head: &RequestHead,
    raw: &[u8],
    fails: Option<Problem>,
) -> Option<Reply> {
    let cpc = param(params, "cpc").to_owned();
    if matches!(op.id, "listFaults" | "setFault" | "clearFaults") {
        return Some(faults(world, op, params, query_text, raw, &cpc).unwrap_or_else(|r| r));
    }
    let image = param(params, "image").to_owned();
    if op.id == "listDumps" {
        return Some(dumps(world, &cpc, &image));
    }
    if !matches!(
        op.id,
        "getCpu"
            | "displayRegisters"
            | "alterRegisters"
            | "displayStorage"
            | "alterStorage"
            | "displayKeys"
            | "alterKeys"
            | "dump"
            | "getDumpPart"
            | "listCompares"
            | "setCompare"
            | "clearCompares"
            | "clearCompare"
            | "setRate"
            | "displayTrace"
    ) {
        return None;
    }
    let states = match world.serving(&cpc, &image) {
        Ok(s) => s,
        Err(reply) => return Some(reply),
    };
    Some(
        match op.id {
            "getCpu" | "displayRegisters" | "alterRegisters" => {
                registers(world, op, params, raw, &cpc, &image, &states)
            }
            "displayStorage" | "alterStorage" | "displayKeys" | "alterKeys" => {
                storage(world, op, query_text, raw, &cpc, &states)
            }
            "dump" | "getDumpPart" => dump(world, op, params, head, &cpc, fails),
            _ => compares(world, op, params, query_text, raw, &cpc, &image),
        }
        .unwrap_or_else(|reply| reply),
    )
}

/// `getCpu`, `displayRegisters` and `alterRegisters`.
fn registers(
    world: &mut World,
    op: &Operation,
    params: &PathParams,
    raw: &[u8],
    cpc: &str,
    image: &str,
    states: &[CpuStateName],
) -> Result<Reply, Reply> {
    let n = path_cpu(params, states.len())?;
    let set = RegisterSetName::from_name(param(params, "set"));
    let machine = world.machine(cpc).expect("checked as serving");
    let r = machine.registers.get(n).cloned().unwrap_or_default();
    match op.id {
        "getCpu" => {
            let mut cpu = world
                .cpc(cpc)
                .and_then(|c| c.images.iter().flatten().find(|i| i.name == image))
                .and_then(|i| i.cpus.get(n))
                .cloned()
                .expect("checked as serving");
            cpu.psw = Some(r.values(&RegisterSetName::Psw).remove(0));
            Ok(json(
                200,
                &CpuDisplay {
                    cpu,
                    gpr: r.values(&RegisterSetName::Gpr),
                    cr: r.values(&RegisterSetName::Cr),
                    fpr: r.values(&RegisterSetName::Fpr),
                    prefix: r.values(&RegisterSetName::Prefix).remove(0),
                    timer: r.values(&RegisterSetName::Timer).remove(0),
                    ckc: r.values(&RegisterSetName::Ckc).remove(0),
                    channel_set: None,
                },
            ))
        }
        "displayRegisters" => Ok(json(
            200,
            &RegisterSet {
                values: r.values(&set),
                set,
                extra: Extra::default(),
            },
        )),
        _ => {
            let body: RegisterSet = required(raw)?;
            let at = Pointer::root();
            if body.set != set {
                return Err(member(
                    at.child("set"),
                    format!("{}: the path's set is {}", body.set.name(), set.name()),
                ));
            }
            let count = r.values(&set).len();
            if body.values.len() != count {
                return Err(member(
                    at.child("values"),
                    format!(
                        "{} values: the set has {count} registers, each given",
                        body.values.len()
                    ),
                ));
            }
            let wide = matches!(
                set,
                RegisterSetName::Gpr | RegisterSetName::Cr | RegisterSetName::Prefix
            );
            let mut values = Vec::with_capacity(count);
            for (k, v) in body.values.iter().enumerate() {
                let at = at.child("values").child(&k.to_string());
                match v.to_u64() {
                    Some(v) if !wide || v <= u64::from(u32::MAX) => values.push(v),
                    _ => return Err(member(at, "not of its register's width")),
                }
            }
            if states[n] != CpuStateName::Stopped {
                return Err(refuse(
                    ProblemType::NotStopped,
                    409,
                    format!("alter: CPU {n:X} is not stopped: it is {}", states[n]),
                ));
            }
            let machine = world.machine(cpc).expect("checked as serving");
            machine.registers[n].alter(&set, &values);
            let shown = machine.registers[n].values(&set);
            let text = machine.registers[n].altered_text(n, &set);
            let cpu = CpuAddress(u8::try_from(n).unwrap_or(u8::MAX));
            world.say(cpc, "FE0322I", text, Some(cpu));
            Ok(json(
                200,
                &RegisterSet {
                    set,
                    values: shown,
                    extra: Extra::default(),
                },
            ))
        }
    }
}

/// 409 `not-stopped` unless every CPU is stopped, in the real SE's words.
fn all_stopped(states: &[CpuStateName]) -> Result<(), Reply> {
    match states.iter().position(|s| *s != CpuStateName::Stopped) {
        None => Ok(()),
        Some(n) => Err(refuse(
            ProblemType::NotStopped,
            409,
            format!("CPU {n:X} is not stopped: alter needs every CPU stopped"),
        )),
    }
}

/// `displayStorage`, `alterStorage`, `displayKeys` and `alterKeys`.
fn storage(
    world: &mut World,
    op: &Operation,
    query_text: &str,
    raw: &[u8],
    cpc: &str,
    states: &[CpuStateName],
) -> Result<Reply, Reply> {
    let check_cpu = |cpu: Option<ferrite_se_api::CpuAddress>, at: Option<Pointer>| match cpu {
        Some(c) if usize::from(c.0) >= states.len() => {
            let why = format!(
                "the image has no CPU {:X} (0 to {:X})",
                c.0,
                states.len().saturating_sub(1)
            );
            Err(match at {
                Some(at) => member(at, why),
                None => parameter("cpu", why),
            })
        }
        _ => Ok(()),
    };
    match op.id {
        "displayStorage" => {
            let q: StorageQuery = query(query_text)?;
            check_cpu(q.cpu, None)?;
            let machine = world.machine(cpc).expect("checked as serving");
            let at = address(&q.address).unwrap_or(usize::MAX);
            if at >= machine.storage.len() {
                return Err(parameter("address", format!("{at:X} is beyond storage")));
            }
            let length = q.length.unwrap_or(LENGTH) as usize;
            let end = at.saturating_add(length).min(machine.storage.len());
            Ok(json(
                200,
                &StorageBlock {
                    space: q.space.clone(),
                    address: Hex::from_u64(at as u64),
                    cpu: (q.space != Space::Absolute).then(|| q.cpu.unwrap_or_default()),
                    data: Hex::from_bytes(&machine.storage[at..end]),
                    extra: Extra::default(),
                },
            ))
        }
        "alterStorage" => {
            // The real SE's checks and words, in its order (D246 step
            // 1b-1): no byte is 422 at `/data`.
            let body: StorageBlock = required(raw)?;
            let data = Pointer::root().child("data");
            let Some(bytes) = body.data.to_bytes() else {
                return Err(member(
                    data,
                    "the bytes: an even number of hexadecimal digits",
                ));
            };
            if bytes.is_empty() || bytes.len() > ALTER_MOST {
                return Err(member(data, "1 to 4096 bytes"));
            }
            check_cpu(body.cpu, Some(Pointer::root().child("cpu")))?;
            all_stopped(states)?;
            let machine = world.machine(cpc).expect("checked as serving");
            let at = address(&body.address).unwrap_or(usize::MAX);
            if at.saturating_add(bytes.len()) > machine.storage.len() {
                return Err(member(
                    Pointer::root().child("address"),
                    format!("{at:X}: the bytes go beyond storage"),
                ));
            }
            machine.storage[at..at + bytes.len()].copy_from_slice(&bytes);
            // As the real SE names the piece: its real and absolute
            // addresses, which are its own here.
            let piece = match body.space {
                Space::Real => format!("{at:06X} (absolute {at:06X})"),
                Space::Virtual => format!("{at:06X} (real {at:06X}, absolute {at:06X})"),
                _ => format!("{at:06X}"),
            };
            world.say(
                cpc,
                "FE0315I",
                match bytes.len() {
                    1 => format!("{piece}  1 byte altered"),
                    n => format!("{piece}  {n} bytes altered"),
                },
                None,
            );
            Ok(no_content())
        }
        "alterKeys" => {
            let body: StorageKeys = required(raw)?;
            let root = Pointer::root();
            if body.block_size as usize != KEY_BLOCK {
                return Err(member(
                    root.child("block_size"),
                    "2048: a key for each 2K block",
                ));
            }
            if body.keys.is_empty() || body.keys.len() > KEYS_MOST {
                return Err(member(root.child("keys"), format!("1 to {KEYS_MOST} keys")));
            }
            let mut keys = Vec::with_capacity(body.keys.len());
            for (n, key) in body.keys.iter().enumerate() {
                match key.to_bytes().as_deref() {
                    Some(&[k]) if k & 1 == 0 => keys.push(k),
                    _ => {
                        return Err(member(
                            root.child("keys").child(&n.to_string()),
                            "a key: two hexadecimal digits, bit 7 off",
                        ));
                    }
                }
            }
            all_stopped(states)?;
            let machine = world.machine(cpc).expect("checked as serving");
            let first = address(&body.address).unwrap_or(usize::MAX) / KEY_BLOCK;
            let Some(held) = machine.keys.get_mut(first..first + keys.len()) else {
                return Err(member(
                    root.child("address"),
                    format!(
                        "{:06X}: beyond storage; nothing altered",
                        first.max(machine.storage.len() / KEY_BLOCK) * KEY_BLOCK
                    ),
                ));
            };
            held.copy_from_slice(&keys);
            for (n, key) in keys.iter().enumerate() {
                let text = format!(
                    "{:06X} key {:X}, fetch protection {}, reference {}, change {}",
                    (first + n) * KEY_BLOCK,
                    key >> 4,
                    key >> 3 & 1,
                    key >> 2 & 1,
                    key >> 1 & 1
                );
                world.say(cpc, "FE0323I", text, None);
            }
            Ok(json(
                200,
                &StorageKeys {
                    address: Hex::from_u64((first * KEY_BLOCK) as u64),
                    block_size: KEY_BLOCK as u32,
                    keys: keys.iter().map(|k| Hex::from_bytes(&[*k])).collect(),
                    extra: Extra::default(),
                },
            ))
        }
        _ => {
            let q: KeysQuery = query(query_text)?;
            let machine = world.machine(cpc).expect("checked as serving");
            let at = address(&q.address).unwrap_or(usize::MAX);
            if at >= machine.storage.len() {
                return Err(parameter("address", format!("{at:X} is beyond storage")));
            }
            let length = q.length.unwrap_or(LENGTH) as usize;
            let first = at / KEY_BLOCK;
            let last = (at.saturating_add(length.max(1)) - 1) / KEY_BLOCK;
            let keys = machine
                .keys
                .iter()
                .skip(first)
                .take(last - first + 1)
                .map(|k| Hex::from_bytes(&[*k]))
                .collect();
            Ok(json(
                200,
                &StorageKeys {
                    address: Hex::from_u64((first * KEY_BLOCK) as u64),
                    block_size: KEY_BLOCK as u32,
                    keys,
                    extra: Extra::default(),
                },
            ))
        }
    }
}

/// `listDumps`: the dumps kept, those the operator took first and then
/// those at a disabled wait, each by its id, as the real SE lists them;
/// a CPC without power has them too.
fn dumps(world: &mut World, cpc: &str, image: &str) -> Reply {
    let Some(c) = world.cpc(cpc) else {
        return not_found(format!("no CPC {cpc}"));
    };
    if !c.images.iter().flatten().any(|i| i.name == image) {
        return not_found(format!("no image {image} of {cpc}"));
    }
    let Some(m) = world.machine(cpc) else {
        return not_found(format!("{cpc} has no machine"));
    };
    let mut kept: Vec<&FakeDump> = m.dumps.iter().collect();
    kept.sort_by_key(|d| (d.reason != DumpReason::Operator, d.id.clone()));
    let list: Vec<Dump> = kept
        .iter()
        .map(|d| Dump {
            id: d.id.clone(),
            time: TIME.into(),
            reason: d.reason.clone(),
            size: d.storage.len() as u64,
        })
        .collect();
    json(200, &list)
}

/// `dump` (a job, whose result names the dump) and `getDumpPart`.
fn dump(
    world: &mut World,
    op: &Operation,
    params: &PathParams,
    head: &RequestHead,
    cpc: &str,
    fails: Option<Problem>,
) -> Result<Reply, Reply> {
    if op.id == "dump" {
        // The number is taken at the order, before the job starts.
        let pending = world
            .pending
            .iter()
            .filter(|p| matches!(&p.effect, Effect::Dump { cpc: c, .. } if c == cpc))
            .count();
        let taken = world.machine(cpc).map_or(0, |m| m.dumps.len());
        let id = format!("dump-{:03}", taken + pending + 1);
        let effect = Effect::Dump {
            cpc: cpc.into(),
            id,
        };
        return Ok(job(world, op, cpc, head, effect, fails));
    }
    let id = param(params, "dump");
    let part = param(params, "part");
    let machine = world.machine(cpc).expect("checked as serving");
    let Some(d) = machine.dumps.iter().find(|d| d.id == id) else {
        return Err(not_found(format!("no dump {id} of {cpc}")));
    };
    let (content_type, body) = match part {
        "storage" => (OCTET_STREAM, d.storage.clone()),
        "keys" => (OCTET_STREAM, d.keys.clone()),
        "cpus" => (TEXT, d.cpus.clone().into_bytes()),
        _ => match &d.trace {
            Some(t) => (TEXT, t.clone().into_bytes()),
            None => {
                return Err(not_found(format!(
                    "{id} has no trace: no compare was set at its time"
                )));
            }
        },
    };
    Ok(Reply {
        status: 200,
        content_type,
        body,
        fields: Vec::new(),
    })
}

/// `listCompares`, `setCompare`, `clearCompares`, `clearCompare`,
/// `setRate` and `displayTrace`.
fn compares(
    world: &mut World,
    op: &Operation,
    params: &PathParams,
    query_text: &str,
    raw: &[u8],
    cpc: &str,
    image: &str,
) -> Result<Reply, Reply> {
    match op.id {
        "listCompares" => {
            let machine = world.machine(cpc).expect("checked as serving");
            Ok(json(200, &machine.compares))
        }
        "setCompare" => {
            let mut c: Compare = required(raw)?;
            if c.kind == CompareKind::Instruction && c.address.to_u64().unwrap_or(0) & 1 != 0 {
                return Err(member(
                    Pointer::root().child("address"),
                    "an instruction's address is even",
                ));
            }
            let io = c.kind == CompareKind::Io;
            match &c.space {
                Some(s) if io && *s != CompareSpace::Absolute => {
                    return Err(member(
                        Pointer::root().child("space"),
                        "a channel's references are compared by absolute address",
                    ));
                }
                Some(_) => {}
                None if io => c.space = Some(CompareSpace::Absolute),
                None => c.space = Some(CompareSpace::Logical),
            }
            c.action.get_or_insert(CompareAction::Stop);
            let machine = world.machine(cpc).expect("checked as serving");
            let Some(number) =
                (1..=COMPARES).find(|n| !machine.compares.iter().any(|k| k.number == Some(*n)))
            else {
                return Err(refuse(
                    ProblemType::Full,
                    409,
                    format!("{COMPARES} compares already"),
                ));
            };
            c.number = Some(number);
            c.hits = Some(0);
            machine.compares.push(c.clone());
            machine.compares.sort_by_key(|k| k.number);
            // Where the compare is, as the real SE's answer gives it (D246
            // step 1b-1).
            let mut reply = json(201, &c);
            reply.fields.push((
                "Location",
                format!("{V1}/cpcs/{cpc}/images/{image}/compares/{number}"),
            ));
            Ok(reply)
        }
        "clearCompares" | "clearCompare" => {
            let number = (op.id == "clearCompare").then(|| param(params, "number"));
            let machine = world.machine(cpc).expect("checked as serving");
            let said = match number {
                None => {
                    machine.compares.clear();
                    "every compare ended".to_owned()
                }
                Some(n) => {
                    let n: u8 = n.parse().unwrap_or(0);
                    let before = machine.compares.len();
                    machine.compares.retain(|k| k.number != Some(n));
                    if machine.compares.len() == before {
                        return Err(not_found(format!("no compare {n} is set")));
                    }
                    format!("compare {n} ended")
                }
            };
            world.say(cpc, "FE0317I", said, None);
            Ok(no_content())
        }
        "setRate" => {
            let request: SetRateRequest = required(raw)?;
            let Some(state) = world
                .cpc(cpc)
                .and_then(|c| c.images.iter_mut().flatten().find(|i| i.name == image))
            else {
                return Err(not_found(format!("no image {image} of {cpc}")));
            };
            if let Some(a) = request.cpu
                && !state.cpus.iter().any(|c| c.address == a)
            {
                return Err(member(
                    Pointer::root().child("cpu"),
                    format!(
                        "the image has no CPU {:X} (0 to {:X})",
                        a.0,
                        state.cpus.len().saturating_sub(1)
                    ),
                ));
            }
            for c in state
                .cpus
                .iter_mut()
                .filter(|c| request.cpu.is_none_or(|a| a == c.address))
            {
                c.rate = Some(request.rate.clone());
            }
            let state = state.clone();
            world.status(cpc);
            Ok(json(200, &state))
        }
        _ => {
            let q: TraceQuery = query(query_text)?;
            let last = q.last.unwrap_or(TRACE_SHOWN) as usize;
            let machine = world.machine(cpc).expect("checked as serving");
            let from = machine.trace.len().saturating_sub(last);
            Ok(json(200, &machine.trace[from..]))
        }
    }
}

/// A fault's words after the device, as `fault` takes them: its place and
/// its area.
fn fault_words(f: &Fault) -> Vec<String> {
    let mut words = Vec::new();
    match (&f.place.track, f.place.block) {
        (Some(t), _) => {
            words.extend([t.cylinder.to_string(), t.head.to_string()]);
            match t.record.as_ref().map(|r| (r.place, r.id)) {
                Some((Some(p), _)) => words.push(p.to_string()),
                Some((None, Some(id))) => words.extend(["id".into(), format!("{id:02X}")]),
                _ => {}
            }
        }
        (None, Some(n)) => words.extend(["block".into(), n.to_string()]),
        (None, None) => {}
    }
    words.push(f.area.name().to_owned());
    words
}

/// A kept fault's place and area as the drive reads its words.
fn placed(f: &Fault) -> Option<(FaultPlace, PlacedArea)> {
    let mut words = fault_words(f);
    words.push(f.kind.name().to_owned());
    let words: Vec<&str> = words.iter().map(String::as_str).collect();
    match FaultOrder::from_words(&words) {
        Ok(FaultOrder::Set(s)) => Some((s.place, s.area)),
        _ => None,
    }
}

/// The order the drive keeps its faults in: by place (a track's home
/// address before its records, a record by its place before one by its
/// ID, the tracks before the blocks), then by area.
fn placed_order(f: &Fault) -> (u8, u64, u64, u8, u16, u8) {
    let Some((place, area)) = placed(f) else {
        return (u8::MAX, 0, 0, 0, 0, 0);
    };
    let area = match area {
        PlacedArea::HomeAddress => 0,
        PlacedArea::Count => 1,
        PlacedArea::Key => 2,
        PlacedArea::Data => 3,
        PlacedArea::Id => 4,
    };
    match place {
        FaultPlace::Track {
            cylinder,
            head,
            record,
        } => {
            let (by, r) = match record {
                None => (0, 0),
                Some(FaultRecord::Place(r)) => (1, r),
                Some(FaultRecord::Id(r)) => (2, u16::from(r)),
            };
            (0, cylinder.into(), head.into(), by, r, area)
        }
        FaultPlace::Block(n) => (1, n, 0, 0, 0, area),
    }
}

/// Whether a clear's place and area select a fault, as the drive's: a
/// record named selects the faults set by it so (by its place or by its
/// ID), a track without one all of the track's.
fn selects(s: &FaultSelector, place: FaultPlace, area: PlacedArea) -> bool {
    if s.area.is_some_and(|a| a != area) {
        return false;
    }
    match (s.place, place) {
        (
            FaultPlace::Track {
                cylinder,
                head,
                record,
            },
            FaultPlace::Track {
                cylinder: c,
                head: h,
                record: r,
            },
        ) => (cylinder, head) == (c, h) && (record.is_none() || record == r),
        (FaultPlace::Block(n), FaultPlace::Block(m)) => n == m,
        _ => false,
    }
}

/// A fault as FE0232I and FE0233I show it: its place, area and kind,
/// `times`, and a correctable fault's byte and pattern.
fn fault_text(f: &Fault) -> String {
    let mut words = fault_words(f);
    words.push(f.kind.name().to_owned());
    if let Some(n) = f.times {
        words.extend(["times".into(), n.to_string()]);
    }
    if let (Some(at), Some(p)) = (f.at, &f.pattern) {
        words.extend(["at".into(), at.to_string(), "pattern".into(), p.0.clone()]);
    }
    words.join(" ")
}

/// A fault's shape, as the real SE checks it before the CPC sees it
/// (422 at the member); the fault as the drive then keeps it: a
/// correctable one's `at` and `pattern` given their defaults, none of
/// them for another.
fn fault_checked(mut f: Fault) -> Result<Fault, Reply> {
    let root = Pointer::root();
    let place = root.child("place");
    match (&f.place.track, f.place.block) {
        (Some(t), None) => {
            let track = place.child("track");
            match (&t.record, &f.area) {
                (Some(_), FaultArea::HomeAddress) => {
                    return Err(member(
                        track.child("record"),
                        "the home address is a track's, of no record",
                    ));
                }
                (None, FaultArea::Count | FaultArea::Key | FaultArea::Data) => {
                    return Err(member(
                        track,
                        "count, key and data are a record's: name the record",
                    ));
                }
                (_, FaultArea::Id) => {
                    return Err(member(
                        root.child("area"),
                        "id is a block's ID field: a track's areas are ha, count, key and data",
                    ));
                }
                _ => {}
            }
            if let Some(r) = &t.record
                && r.place.is_some() == r.id.is_some()
            {
                return Err(member(
                    track.child("record"),
                    "names a record by one of place and id",
                ));
            }
        }
        (None, Some(_)) => {
            if !matches!(f.area, FaultArea::Id | FaultArea::Data) {
                return Err(member(
                    root.child("area"),
                    "a block's areas are id and data",
                ));
            }
        }
        _ => return Err(member(place, "names one of track and block")),
    }
    if f.times == Some(0) {
        return Err(member(
            root.child("times"),
            "not 0: a fault acts once at least; absent, until it is cleared",
        ));
    }
    if f.kind == FaultKind::Correctable {
        let pattern = match &f.pattern {
            None => vec![0x80],
            Some(p) => p.to_bytes().filter(|b| !b.is_empty()).ok_or_else(|| {
                member(
                    root.child("pattern"),
                    "whole bytes: an even number of hexadecimal digits",
                )
            })?,
        };
        f.at = Some(f.at.unwrap_or(0));
        f.pattern = Some(Hex::from_bytes(&pattern));
    } else if f.pattern.is_some() {
        return Err(member(
            root.child("pattern"),
            "for a correctable fault only",
        ));
    } else if f.at.is_some() {
        return Err(member(root.child("at"), "for a correctable fault only"));
    }
    Ok(f)
}

/// Whether the CPC has had its power-on reset, so that a CPC process has
/// its devices.
pub(crate) fn is_reset(c: &ferrite_se_api::Cpc) -> bool {
    use ferrite_se_api::CpcStateName::{NoPower, Powered};
    !matches!(c.state, NoPower | Powered)
}

/// 409 `wrong-state` of a CPC that is not reset ([`is_reset`]).
pub(crate) fn no_process() -> Reply {
    refuse(ProblemType::WrongState, 409, "no CPC process serves".into())
}

/// `listFaults`, `setFault` and `clearFaults` of a disk of the CPC, in
/// the real SE's order (D246 step 2): 404 for a number that is not one of
/// channel set 0, then the request's 422, then 409 `wrong-state` before the
/// power-on reset, then 404 in the CPC's words for a device not in the
/// IOCDS in use or that is no disk whose faults the drive models
/// ([`FAULTED`]). The faults are kept in the order of their places, and a
/// clear's place is read and selects as the drive's
/// (`ferrite_control::FaultOrder`), 422 at `place` where the
/// drive refuses it; the drive's refusals of a place beyond its tracks
/// are the real SE's.
fn faults(
    world: &mut World,
    op: &Operation,
    params: &PathParams,
    query_text: &str,
    raw: &[u8],
    cpc: &str,
) -> Result<Reply, Reply> {
    let Some(c) = world.cpc(cpc) else {
        return Err(not_found(format!("no CPC {cpc}")));
    };
    let reset = is_reset(c);
    // The number first, as the real SE reads it; the device in the IOCDS
    // is the CPC's to say, after the power.
    let device = param(params, "device");
    let Some((None | Some(0), n)) = DeviceNumber(device.into()).parse() else {
        return Err(not_found(format!(
            "device {device} is not in the IOCDS in use"
        )));
    };
    let set = match op.id {
        "setFault" => Some(fault_checked(required(raw)?)?),
        _ => None,
    };
    let place = match op.id {
        "clearFaults" => query::<ClearFaultsQuery>(query_text)?.place,
        _ => None,
    };
    if !reset {
        return Err(no_process());
    }
    let known = |d: &ferrite_se_api::Device| d.number.parse().map(|(_, m)| m) == Some(n);
    if !world.devices.iter().any(|(c, d)| c == cpc && known(d)) {
        return Err(not_found(format!("fault {n:03X}: no device {n:03X}")));
    }
    let disk = world
        .devices
        .iter()
        .any(|(c, d)| c == cpc && known(d) && FAULTED.contains(&d.kind.as_str()));
    if !disk {
        return Err(not_found(format!("fault {n:03X}: no disk at {n:03X}")));
    }
    let Some(machine) = world.machine(cpc) else {
        return Err(not_found(format!("{cpc} has no machine")));
    };
    let kept = machine.faults.entry(n).or_default();
    match op.id {
        "listFaults" => Ok(json(200, kept)),
        "setFault" => {
            let f = set.expect("read as setFault");
            let at = fault_words(&f);
            let replaced = kept.iter().position(|k| fault_words(k) == at);
            match replaced {
                Some(i) => kept[i] = f.clone(),
                None => {
                    // In the order of their places, as the drive keeps
                    // them.
                    kept.push(f.clone());
                    kept.sort_by_key(placed_order);
                }
            }
            let text = format!(
                "device {n:03X}: fault {}{}",
                fault_text(&f),
                if replaced.is_some() {
                    ", in place of the one there"
                } else {
                    ""
                }
            );
            world.say(cpc, "FE0232I", text, None);
            Ok(json(200, &f))
        }
        _ => {
            // The place read as the drive reads it, and the faults it
            // selects as the drive selects them.
            let mut words = vec!["clear"];
            words.extend(place.as_deref().unwrap_or_default().split_whitespace());
            let selector = match FaultOrder::from_words(&words) {
                Ok(FaultOrder::Clear(selector)) => selector,
                Ok(_) => None,
                Err(e) => return Err(parameter("place", e)),
            };
            let before = kept.len();
            kept.retain(|k| {
                selector.is_some_and(|s| placed(k).is_none_or(|(p, a)| !selects(&s, p, a)))
            });
            let cleared = before - kept.len();
            let at = place.map_or_else(String::new, |p| format!(" at {p}"));
            world.say(
                cpc,
                "FE0234I",
                format!("device {n:03X}: {cleared} fault(s) cleared{at}"),
                None,
            );
            Ok(no_content())
        }
    }
}
