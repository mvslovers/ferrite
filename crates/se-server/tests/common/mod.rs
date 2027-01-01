//! What the SE API's tests share: a scratch CPC directory, a fake CPC
//! that answers as the control connection does, the starter that starts
//! fakes, and an SE on a free port of the loopback with its requests and
//! its event stream.

#![allow(dead_code)]

#[path = "../../../se-api/tests/openapi/yaml.rs"]
mod yaml;

use std::collections::{BTreeMap, BTreeSet};
use std::io::{BufReader, Write};
use std::net::{SocketAddr, TcpStream};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicUsize, Ordering};
use std::sync::mpsc::{Sender, channel};
use std::sync::{Arc, LazyLock, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use ferrite_control::{
    self as control, Altered, Backend, CompareSpace, Compared, ConsoleOutput, ConsoleState,
    CpuStatus, DeviceState, Ended, Event, FaultArea, FaultKind, FaultPlace, FaultRecord,
    FaultState, KeyLine, LoadFrom, MediumState, Order, OrderKind, Rate, Refused, Reply, ReplyKind,
    Report, Shown, Source, State, StoppedBy, StorageLine, TraceEntry,
};
use ferrite_http::body::BodyReader;
use ferrite_http::head::{
    Limits, RequestHead, ResponseHead, read_response_head, write_request_head,
};
use ferrite_http::ws::{self, ClientHandshake, FrameWriter, MessageReader, Role};
use ferrite_se_api::{self as api, ServerFrame};
use ferrite_se_server::{Config, Link, Process, Running, Server, StartError, Started, Starter};
use ferrite_system::fetch;
use serde_json::Value;

/// The IOCP source of the example's slot A0 (`examples/cpc/echo`).
pub const SOURCE: &str = include_str!("../../../../examples/cpc/echo/iocds/A0.iocp");

/// What the names of the homes begin with that [`Scratch::new`] makes.
const HOMES: &str = "ferrite-se-api-";

/// A scratch CPC directory, removed at the end, with the slot A0 built
/// from [`SOURCE`], as a power-on reset through the SE needs it (D242
/// Q4). It is `cpcs/TEST` of a `$FERRITE_HOME` of its own, which goes with
/// it: the SE of a CPC directory elsewhere takes the user's, whose media
/// library may have anything in it.
pub struct Scratch(pub PathBuf);

impl Scratch {
    pub fn new(name: &str) -> Self {
        let home = std::env::temp_dir().join(format!("{HOMES}{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        let dir = home.join("cpcs").join("TEST");
        std::fs::create_dir_all(dir.join("iocds")).unwrap();
        std::fs::write(
            dir.join("cpc.toml"),
            "name = \"TEST\"\nmodel = \"3033\"\nstorage = 1\n",
        )
        .unwrap();
        std::fs::write(dir.join("iocds/A0.iocp"), SOURCE).unwrap();
        let directory = ferrite_se::config::CpcDirectory::open(&dir).unwrap();
        let built = ferrite_se::iocds::build(
            &directory,
            "A0",
            "0.0.0-test",
            ferrite_se::iocds::utc(1_765_531_800),
        )
        .unwrap();
        assert!(built.iocds.is_some() && built.unwritten.is_none());
        Self(dir)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        remove(&self.0);
    }
}

/// Removes the directory `dir` of a test, a CPC's or a home with the CPC
/// `cpcs/TEST`, and the token of its SE, which on Windows is not in it but
/// in the user's profile; the home of a [`Scratch`] goes with it.
pub fn remove(dir: &std::path::Path) {
    for cpc in [dir, &dir.join("cpcs/TEST")] {
        if let Ok(token) = api::token::file(cpc) {
            let _ = std::fs::remove_file(token);
        }
    }
    let own = |home: &&std::path::Path| {
        home.file_name()
            .is_some_and(|name| name.to_string_lossy().starts_with(HOMES))
    };
    let home = dir.ancestors().nth(2).filter(own);
    let _ = std::fs::remove_dir_all(home.unwrap_or(dir));
}

/// The first version of the control connection with which a [`Fake`] does
/// not refuse the hello of another one, but answers it with its own.
pub const ANSWERS_EACH: u32 = 1000;

/// As the version of a [`Fake`]: its connection ends at the hello.
pub const ENDS_AT_HELLO: u32 = u32::MAX;

/// The fake's storage: 4K, two blocks of keys E6 and 10.
pub const STORAGE: usize = 0x1000;

/// A CPC of one CPU that answers `Hello`, `Status`, `PowerOff`, the CPU
/// orders, the displays and the alter of its 4K of storage (no
/// translation: a virtual address has no real one), the compares (no
/// extended real addressing; compare N has 2N hits), a trace of two
/// entries, its integrated console at 009, which prints a line typed, and
/// the answer to a DIAGNOSE, a load, whose system asks for its
/// parameters at the console (none from device FFF, which it refuses),
/// and a dump into its CPC directory `dir`
/// (storage, keys and CPUs; the trace with compares set), keeping the
/// orders it was given; its power-off takes `slow.0`, telling its progress every
/// `slow.1`. With `later` a restart's part is done 100 ms after the reply
/// (`Late`); with `drop_next` the connection ends while the next CPU order
/// is out. Of version 3 it holds the [`devices`] and the faults of its
/// disk 190, and mounts, unmounts, offloads and faults as the CPC does.
/// With `counting` it keeps the counters of D249 Q2: each `Status` is a
/// second later on its clock, with its CPU busy half of it and a
/// thousand more device starts.
pub struct Fake {
    pub storage: Mutex<Vec<u8>>,
    /// The keys of its two 2K blocks.
    pub keys: Mutex<[u8; 2]>,
    pub compares: Mutex<[Option<control::Compare>; 8]>,
    pub cpu: Mutex<CpuStatus>,
    pub events: Mutex<Option<Sender<Event>>>,
    pub lost: AtomicBool,
    pub powered_off: AtomicBool,
    pub slow: Mutex<(Duration, Duration)>,
    pub orders: Mutex<Vec<OrderKind>>,
    pub later: AtomicBool,
    /// How long the reply to a start takes, and whether it is a refusal.
    pub start: Mutex<(Duration, bool)>,
    pub drop_next: AtomicBool,
    /// Its CPU was started since its last status, which says stopped: the
    /// alters of storage and keys are refused.
    pub started_since: AtomicBool,
    pub dir: Mutex<Option<PathBuf>>,
    /// The version of the control connection it speaks, its only one; from
    /// [`ANSWERS_EACH`] on it answers the hello of another version with it.
    pub protocol: AtomicU32,
    /// The address its TN3270 server bound, which its hello says.
    pub tn3270: Mutex<Option<String>>,
    /// Its consoles, for `Consoles`.
    pub consoles: Mutex<Vec<ConsoleState>>,
    /// Its devices, for `Devices` (version 3).
    pub devices: Mutex<Vec<DeviceState>>,
    /// The faults of its disk 190, for `Faults` and `Fault`.
    pub faults: Mutex<Vec<FaultState>>,
    /// Its CPU's registers, which `Display` shows and `AlterRegisters`
    /// (version 4) sets.
    pub registers: Mutex<control::CpuState>,
    /// Whether it keeps the counters of D249 Q2.
    pub counting: AtomicBool,
    /// The `Status` replies it counted.
    pub statuses: AtomicU64,
    /// The highest rates it keeps (D277); none as an earlier CPC.
    pub highest: Mutex<Option<control::Highest>>,
}

/// A device of a fake, attached, on control unit 0 of CHPID 0.
pub fn device(number: u16, device_type: &str, backend: &str, ready: bool) -> DeviceState {
    DeviceState {
        number,
        device_type: device_type.into(),
        model: None,
        control_units: vec![0x000],
        paths: vec![0x00],
        attached: true,
        not_attached: None,
        backend: Some(backend.into()),
        ready: Some(ready),
        lu: None,
        session: None,
        medium: None,
        starts: None,
        channel_set: None,
    }
}

/// The devices of a fake of version 3: its integrated console 009, a
/// reader 00C without cards, a tape drive 180 without a tape, a disk 190
/// of the image `dasd/v190.cckd`, which a library file names as the CPC
/// opened it, in its directory `dir`, and a CTCA 280 the power-on reset
/// did not attach.
pub fn devices(dir: Option<&std::path::Path>) -> Vec<DeviceState> {
    let mut disk = device(0x190, "3350", "ckd", true);
    disk.medium = Some(MediumState {
        file: dir
            .map(|d| d.join("dasd/v190.cckd"))
            .unwrap_or_else(|| PathBuf::from("dasd/v190.cckd"))
            .display()
            .to_string(),
        binary: None,
        eof: None,
        read_only: Some(false),
    });
    let mut ctca = device(0x280, "3088", "ctca", false);
    ctca.attached = false;
    ctca.not_attached = Some("no other side in emio.toml (backend ctca)".into());
    ctca.ready = None;
    vec![
        device(0x009, "3215", "integrated", true),
        device(0x00C, "2540R", "reader", false),
        device(0x180, "3420", "tape", false),
        disk,
        ctca,
    ]
}

/// The fault of a fake's `Fault` words, as `fault` reads them: the place,
/// the area, the kind, `times`, `at`, `pattern`.
fn fault_of(words: &[String]) -> Option<FaultState> {
    let mut w = words.iter().map(String::as_str).peekable();
    let place = if w.peek() == Some(&"block") {
        w.next();
        FaultPlace::Block(w.next()?.parse().ok()?)
    } else {
        let cylinder = w.next()?.parse().ok()?;
        let head = w.next()?.parse().ok()?;
        let record = match *w.peek()? {
            "id" => {
                w.next();
                Some(FaultRecord::Id(u8::from_str_radix(w.next()?, 16).ok()?))
            }
            r => match r.parse() {
                Ok(r) => {
                    w.next();
                    Some(FaultRecord::Place(r))
                }
                Err(_) => None,
            },
        };
        FaultPlace::Track {
            cylinder,
            head,
            record,
        }
    };
    let area = match w.next()? {
        "ha" => FaultArea::HomeAddress,
        "count" => FaultArea::Count,
        "key" => FaultArea::Key,
        "data" => FaultArea::Data,
        "id" => FaultArea::Id,
        _ => return None,
    };
    let kind = match w.next()? {
        "correctable" => FaultKind::Correctable,
        "temporary" => FaultKind::Temporary,
        "permanent" => FaultKind::Permanent,
        _ => return None,
    };
    let mut fault = FaultState {
        place,
        area,
        kind,
        times: None,
        at: 0,
        pattern: if kind == FaultKind::Correctable {
            vec![0x80]
        } else {
            Vec::new()
        },
    };
    while let Some(word) = w.next() {
        let value = w.next()?;
        match word {
            "times" => fault.times = Some(value.parse().ok()?),
            "at" => fault.at = value.parse().ok()?,
            "pattern" => {
                fault.pattern = (0..value.len())
                    .step_by(2)
                    .map(|i| u8::from_str_radix(value.get(i..i + 2)?, 16).ok())
                    .collect::<Option<_>>()?;
            }
            _ => return None,
        }
    }
    Some(fault)
}

/// The integrated console 009 of a fake, no read waiting.
pub fn integrated() -> ConsoleState {
    ConsoleState {
        device: 0x009,
        device_type: "3215".into(),
        backend: Backend::Integrated,
        read_waiting: false,
        typed_ahead: 0,
        connected: None,
    }
}

impl Fake {
    /// Whether an alter finds the CPU running.
    fn runs_for_an_alter(&self) -> bool {
        self.started_since.load(Ordering::SeqCst)
            || self.cpu.lock().unwrap().state != State::Stopped
    }

    pub fn new() -> (Arc<Self>, std::sync::mpsc::Receiver<Event>) {
        let (tx, rx) = channel();
        let fake = Arc::new(Self {
            storage: Mutex::new(vec![0; STORAGE]),
            keys: Mutex::new([0xE6, 0x10]),
            compares: Mutex::new([None; 8]),
            cpu: Mutex::new(CpuStatus {
                cpu: 0,
                state: State::Stopped,
                psw: [0; 8],
                stopped_by: Some(StoppedBy::Program),
                rate: Rate::Process,
                test: false,
                pending: false,
                instructions: Some(1234),
                busy_ns: None,
                step: None,
            }),
            events: Mutex::new(Some(tx)),
            lost: AtomicBool::new(false),
            powered_off: AtomicBool::new(false),
            slow: Mutex::new((Duration::ZERO, Duration::ZERO)),
            orders: Mutex::new(Vec::new()),
            later: AtomicBool::new(false),
            start: Mutex::default(),
            drop_next: AtomicBool::new(false),
            started_since: AtomicBool::new(false),
            dir: Mutex::new(None),
            protocol: AtomicU32::new(control::VERSION),
            tn3270: Mutex::new(None),
            consoles: Mutex::new(vec![integrated()]),
            devices: Mutex::new(devices(None)),
            faults: Mutex::new(Vec::new()),
            registers: Mutex::new(control::CpuState {
                address: 0,
                state: State::Stopped,
                psw: [0, 2, 0, 0, 0, 0, 0x12, 0x34],
                prefix: 0x2000,
                gpr: std::array::from_fn(|i| i as u32),
                cr: std::array::from_fn(|i| 0x100 + i as u32),
                fpr: [0x41100000_00000000, 2, 4, 6],
                afp: None,
                fpc: None,
                cpu_timer: 0xFFFF_FFFF_0000_0000,
                clock_comparator: 0x8000_0000_0000_0000,
                tod: 0,
                cpu_id: 0,
            }),
            counting: AtomicBool::new(false),
            statuses: AtomicU64::new(0),
            highest: Mutex::new(None),
        });
        (fake, rx)
    }

    /// Reports what became of the CPU.
    pub fn report(&self, report: Report) {
        self.emit(Event::Cpu { cpu: 0, report });
    }

    /// Sends an event.
    pub fn emit(&self, event: Event) {
        if let Some(tx) = &*self.events.lock().unwrap() {
            let _ = tx.send(event);
        }
    }

    /// The orders given, but `Hello` and `Status`.
    pub fn given(&self) -> Vec<OrderKind> {
        self.orders.lock().unwrap().clone()
    }

    /// The CPU starts to operate, and reports it.
    pub fn run(&self) {
        self.cpu.lock().unwrap().state = State::Operating;
        if let Some(tx) = &*self.events.lock().unwrap() {
            let _ = tx.send(Event::Cpu {
                cpu: 0,
                report: Report::Running,
            });
        }
    }

    /// The connection ends without a power-off.
    pub fn lose(&self) {
        self.lost.store(true, Ordering::SeqCst);
        self.events.lock().unwrap().take();
    }
}

impl control::Cpc for Fake {
    fn order(&self, order: Order) -> Result<Reply, Refused> {
        if self.lost.load(Ordering::SeqCst) {
            return Err(Refused {
                id: order.id,
                text: "the connection ended".into(),
            });
        }
        if !matches!(order.kind, OrderKind::Hello { .. } | OrderKind::Status) {
            self.orders.lock().unwrap().push(order.kind.clone());
        }
        let done = |messages: Vec<control::Message>| ReplyKind::Done {
            messages,
            pending: Vec::new(),
        };
        let kind = match order.kind {
            _ if !matches!(order.kind, OrderKind::Hello { .. } | OrderKind::Status)
                && self.drop_next.swap(false, Ordering::SeqCst) =>
            {
                self.lose();
                return Err(Refused {
                    id: order.id,
                    text: control::Message::error(
                        711,
                        "the connection to the CPC ended; whether the order was carried out \
                         is not known",
                    )
                    .to_string(),
                });
            }
            OrderKind::Start { .. } => {
                let (time, refused) = *self.start.lock().unwrap();
                thread::sleep(time);
                if refused {
                    return Err(Refused {
                        id: order.id,
                        text: "not now".into(),
                    });
                }
                self.cpu.lock().unwrap().state = State::Operating;
                self.report(Report::Running);
                done(Vec::new())
            }
            OrderKind::Stop { .. } => {
                {
                    let mut c = self.cpu.lock().unwrap();
                    c.state = State::Stopped;
                    c.stopped_by = Some(StoppedBy::Operator);
                }
                self.report(Report::Ended(Ended::Stopped {
                    by: StoppedBy::Operator,
                    psw: None,
                    step: None,
                }));
                done(Vec::new())
            }
            OrderKind::Restart { cpu } if self.later.load(Ordering::SeqCst) => {
                let events = self.events.lock().unwrap().clone();
                let id = order.id;
                thread::spawn(move || {
                    thread::sleep(Duration::from_millis(100));
                    if let Some(tx) = events {
                        let _ = tx.send(Event::Late { order: id, cpu });
                    }
                });
                ReplyKind::Done {
                    messages: Vec::new(),
                    pending: vec![cpu],
                }
            }
            OrderKind::Restart { .. } | OrderKind::Interrupt { .. } => done(Vec::new()),
            OrderKind::CheckStop { .. } => {
                self.cpu.lock().unwrap().state = State::CheckStop;
                self.report(Report::Ended(Ended::CheckStop));
                done(Vec::new())
            }
            OrderKind::StoreStatus { cpu } => done(vec![control::Message::info(
                218,
                format!("CPU {cpu:X}: status stored at absolute X'D8' to X'1FF'"),
            )]),
            OrderKind::Reset { clear } => done(vec![control::Message::info(
                206,
                if clear {
                    "system reset clear"
                } else {
                    "system reset normal"
                },
            )]),
            OrderKind::Load {
                from: LoadFrom::Device(0xFFF),
                ..
            } => {
                return Err(Refused {
                    id: order.id,
                    text: "load: device FFF is not in the configuration".into(),
                });
            }
            OrderKind::Load { stop, .. } => {
                {
                    let mut c = self.cpu.lock().unwrap();
                    c.state = if stop {
                        State::Stopped
                    } else {
                        State::Operating
                    };
                    c.stopped_by = stop.then_some(StoppedBy::Load);
                }
                self.report(if stop {
                    Report::Ended(Ended::Stopped {
                        by: StoppedBy::Load,
                        psw: None,
                        step: None,
                    })
                } else {
                    Report::Running
                });
                self.emit(Event::Console {
                    device: 0x009,
                    output: ConsoleOutput::Printed {
                        text: "IEA101A SPECIFY SYSTEM PARAMETERS\n".into(),
                        typed: false,
                    },
                });
                done(Vec::new())
            }
            OrderKind::Rate { rate, .. } => {
                self.cpu.lock().unwrap().rate = rate;
                done(Vec::new())
            }
            OrderKind::Display(Shown::Cpus { cpu }) => {
                let c = self.cpu.lock().unwrap().clone();
                ReplyKind::Cpus(vec![control::CpuState {
                    address: cpu.unwrap_or(0),
                    state: c.state,
                    ..self.registers.lock().unwrap().clone()
                }])
            }
            // As the CPU sets them (`Cpu::alter_registers`), from register
            // 0 on, as the SE gives the whole set.
            OrderKind::AlterRegisters { set, values, .. }
                if self.protocol.load(Ordering::SeqCst) >= 4 =>
            {
                let refused = |text: String| Err(Refused { id: order.id, text });
                let state = self.cpu.lock().unwrap().state;
                if state != State::Stopped {
                    return refused(
                        "CPU 0 is not stopped: registers are altered in the stopped state (stop 0)"
                            .into(),
                    );
                }
                let mut r = self.registers.lock().unwrap();
                match set {
                    control::RegisterSet::Psw => r.psw = values[0].to_be_bytes(),
                    control::RegisterSet::Gpr => {
                        for (g, v) in r.gpr.iter_mut().zip(&values) {
                            *g = *v as u32;
                        }
                    }
                    control::RegisterSet::Cr => {
                        for (c, v) in r.cr.iter_mut().zip(&values) {
                            *c = *v as u32;
                        }
                    }
                    control::RegisterSet::Fpr => {
                        for (f, v) in r.fpr.iter_mut().zip(&values) {
                            *f = *v;
                        }
                    }
                    control::RegisterSet::Prefix => {
                        let prefix = values[0] as u32 & 0x00FF_F000;
                        if prefix as usize >= STORAGE {
                            return refused(format!(
                                "CPU 0 prefix: the prefix area at {prefix:08X} lies beyond \
                                 storage; nothing altered"
                            ));
                        }
                        r.prefix = prefix;
                    }
                    control::RegisterSet::Timer => r.cpu_timer = values[0] & !0xFF,
                    control::RegisterSet::Ckc => r.clock_comparator = values[0] & !0xFF,
                }
                let c = self.cpu.lock().unwrap().clone();
                ReplyKind::Cpus(vec![control::CpuState {
                    state: c.state,
                    ..r.clone()
                }])
            }
            OrderKind::Display(Shown::Storage {
                space,
                address,
                length,
                ..
            }) => {
                let storage = self.storage.lock().unwrap();
                let mut lines = Vec::new();
                let mut at = address & !15;
                if space == control::Space::Virtual {
                    return Ok(Reply {
                        id: order.id,
                        kind: ReplyKind::Storage {
                            lines,
                            ended: Some(control::StorageEnd {
                                address: at,
                                reason: "segment-translation exception".into(),
                            }),
                        },
                    });
                }
                while at < address + length {
                    let i = at as usize;
                    lines.push(StorageLine {
                        address: at,
                        real: None,
                        absolute: u64::from(at),
                        bytes: (i < STORAGE).then(|| storage[i..i + 16].try_into().unwrap()),
                    });
                    at += 16;
                }
                ReplyKind::Storage { lines, ended: None }
            }
            OrderKind::Display(Shown::Keys { address, length }) => {
                let mut lines = Vec::new();
                let mut at = u64::from(address & !2047);
                while at < u64::from(address) + u64::from(length) {
                    let key = self.keys.lock().unwrap().get(at as usize / 2048).copied();
                    lines.push(KeyLine { address: at, key });
                    if key.is_none() {
                        break;
                    }
                    at += 2048;
                }
                ReplyKind::Keys(lines)
            }
            OrderKind::Alter { address, bytes, .. } => {
                if self.runs_for_an_alter() {
                    return Err(Refused {
                        id: order.id,
                        text: "CPU 0 is not stopped: alter needs every CPU stopped (stop 0)".into(),
                    });
                }
                let at = address as usize;
                if at + bytes.len() > STORAGE {
                    return Err(Refused {
                        id: order.id,
                        text: format!("{address:06X}: beyond storage; nothing altered"),
                    });
                }
                self.storage.lock().unwrap()[at..at + bytes.len()].copy_from_slice(&bytes);
                ReplyKind::Altered(vec![Altered {
                    address,
                    real: None,
                    absolute: u64::from(address),
                    count: bytes.len() as u32,
                }])
            }
            OrderKind::AlterKeys { address, keys } => {
                if self.runs_for_an_alter() {
                    return Err(Refused {
                        id: order.id,
                        text: "CPU 0 is not stopped: alter needs every CPU stopped (stop 0)".into(),
                    });
                }
                let first = address as usize / 2048;
                let mut held = self.keys.lock().unwrap();
                if first + keys.len() > held.len() {
                    return Err(Refused {
                        id: order.id,
                        text: "001000: beyond storage; nothing altered".into(),
                    });
                }
                // As with the storage-key 4K-byte block.
                if keys.len() == 2 && (keys[0] ^ keys[1]) & 0xF8 != 0 {
                    return Err(Refused {
                        id: order.id,
                        text: "for one 4K block, which has one key; nothing altered".into(),
                    });
                }
                held[first..first + keys.len()].copy_from_slice(&keys);
                ReplyKind::Keys(
                    keys.iter()
                        .enumerate()
                        .map(|(n, k)| KeyLine {
                            address: ((first + n) * 2048) as u64,
                            key: Some(*k),
                        })
                        .collect(),
                )
            }
            OrderKind::SetCompare(c) => {
                let refused = |text: String| Err(Refused { id: order.id, text });
                if c.space != CompareSpace::Logical && c.address > 0xFF_FFFF {
                    return refused("compare: a real address is at most FFFFFF".into());
                }
                let mut set = self.compares.lock().unwrap();
                let Some(n) = set.iter().position(Option::is_none) else {
                    return refused("compare: the configuration has 8 compares already".into());
                };
                set[n] = Some(c);
                ReplyKind::Compares(vec![Compared {
                    number: n as u8 + 1,
                    compare: c,
                    hits: 0,
                }])
            }
            OrderKind::ClearCompare { number } => {
                let mut set = self.compares.lock().unwrap();
                match number {
                    None => {
                        *set = [None; 8];
                        done(vec![control::Message::info(317, "every compare ended")])
                    }
                    Some(k) if set[usize::from(k) - 1].is_none() => {
                        return Err(Refused {
                            id: order.id,
                            text: format!("compare off {k}: no compare {k} is set"),
                        });
                    }
                    Some(k) => {
                        set[usize::from(k) - 1] = None;
                        done(vec![control::Message::info(
                            317,
                            format!("compare {k} ended"),
                        )])
                    }
                }
            }
            OrderKind::Compares => ReplyKind::Compares(
                self.compares
                    .lock()
                    .unwrap()
                    .iter()
                    .enumerate()
                    .filter_map(|(n, c)| {
                        let number = n as u8 + 1;
                        c.map(|compare| Compared {
                            number,
                            compare,
                            hits: 2 * u64::from(number),
                        })
                    })
                    .collect(),
            ),
            OrderKind::Trace { last } => {
                let entries = [
                    TraceEntry {
                        sequence: 1,
                        compare: 1,
                        source: Source::Cpu(0),
                        kind: control::ReferenceKind::Store,
                        address: 0x2004,
                        space: Some(control::CompareSpace::Real),
                        psw: Some([0x07, 0x0D, 0, 0, 0, 0, 0x10, 0x02]),
                        gpr: Some([0xC1; 16]),
                    },
                    TraceEntry {
                        sequence: 2,
                        compare: 2,
                        source: Source::Device {
                            set: 0,
                            address: 0x00C,
                        },
                        kind: control::ReferenceKind::IoWrite,
                        address: 0x3000,
                        space: Some(control::CompareSpace::Absolute),
                        psw: None,
                        gpr: None,
                    },
                ];
                let from = entries.len().saturating_sub(last as usize);
                ReplyKind::Trace(entries[from..].to_vec())
            }
            OrderKind::Console { text } => {
                self.emit(Event::Console {
                    device: 0x009,
                    output: ConsoleOutput::Printed {
                        text: format!("{text}\n"),
                        typed: true,
                    },
                });
                done(Vec::new())
            }
            OrderKind::Cancel => done(vec![control::Message::info(
                510,
                "CANCEL replaces the line held for the next read: CLPA",
            )]),
            OrderKind::Answer { .. } => done(Vec::new()),
            OrderKind::Dump { file } => {
                let path = self.dir.lock().unwrap().clone().unwrap().join(&file);
                let with = |suffix: &str| PathBuf::from(format!("{}{suffix}", path.display()));
                let written = std::fs::write(&path, &*self.storage.lock().unwrap())
                    .and_then(|()| std::fs::write(with(".keys"), [0xE6, 0x10]))
                    .and_then(|()| {
                        if self.compares.lock().unwrap().iter().any(Option::is_some) {
                            std::fs::write(with(".trace"), "a trace\n")
                        } else {
                            Ok(())
                        }
                    })
                    .and_then(|()| std::fs::write(with(".txt"), "STORAGE 00001000\n"));
                match written {
                    Ok(()) => done(vec![control::Message::info(
                        308,
                        format!("dump to {file}: 4096 bytes of storage"),
                    )]),
                    Err(e) => {
                        return Err(Refused {
                            id: order.id,
                            text: format!("dump to {file}: {e}"),
                        });
                    }
                }
            }
            OrderKind::Hello { version } => {
                let speaks = self.protocol.load(Ordering::SeqCst);
                if speaks == ENDS_AT_HELLO {
                    self.lose();
                    return Err(Refused {
                        id: order.id,
                        text: "the connection ended".into(),
                    });
                }
                if version != speaks && speaks < ANSWERS_EACH {
                    return Err(Refused {
                        id: order.id,
                        text: format!(
                            "the service element speaks version {version} of the control \
                             interface, the CPC version {speaks}"
                        ),
                    });
                }
                ReplyKind::Hello {
                    version: speaks,
                    cpus: 1,
                    console: Some(0x009),
                    // The version before has no address in its hello.
                    tn3270: self.tn3270.lock().unwrap().clone().filter(|_| speaks >= 2),
                }
            }
            OrderKind::Consoles if self.protocol.load(Ordering::SeqCst) >= 2 => {
                ReplyKind::Consoles(self.consoles.lock().unwrap().clone())
            }
            OrderKind::Devices { device } if self.protocol.load(Ordering::SeqCst) >= 3 => {
                let all = self.devices.lock().unwrap().clone();
                match device {
                    None => ReplyKind::Devices(all),
                    Some(n) => match all.into_iter().find(|d| d.number == n) {
                        Some(d) => ReplyKind::Devices(vec![d]),
                        None => {
                            return Err(Refused {
                                id: order.id,
                                text: format!("device {n:03X} is not in the IOCDS in use"),
                            });
                        }
                    },
                }
            }
            OrderKind::Deck {
                device,
                ref file,
                binary,
                eof,
            } => {
                let path = self.dir.lock().unwrap().clone().unwrap().join(file);
                let mut all = self.devices.lock().unwrap();
                let Some(d) = all
                    .iter_mut()
                    .find(|d| d.number == device && d.device_type == "2540R")
                else {
                    return Err(Refused {
                        id: order.id,
                        text: format!("device {device:03X} is not a card reader"),
                    });
                };
                d.ready = Some(true);
                d.medium = Some(MediumState {
                    file: path.display().to_string(),
                    binary: Some(binary),
                    eof: Some(eof),
                    read_only: None,
                });
                done(vec![control::Message::info(
                    401,
                    format!("deck {} placed in {device:03X}", path.display()),
                )])
            }
            OrderKind::Mount {
                device,
                ref file,
                ref options,
            } => {
                let path = self.dir.lock().unwrap().clone().unwrap().join(file);
                let refused = |text: String| Err(Refused { id: order.id, text });
                if file.contains("locked") {
                    return refused(format!(
                        "{}: in use by another process (exclusive lock wanted)",
                        path.display()
                    ));
                }
                let mut all = self.devices.lock().unwrap();
                let Some(d) = all
                    .iter_mut()
                    .find(|d| d.number == device && d.device_type == "3420")
                else {
                    return refused(format!("device {device:03X} is not a tape drive"));
                };
                if d.ready == Some(true) {
                    return refused(format!(
                        "a tape is mounted on {device:03X}: unmount it first"
                    ));
                }
                d.ready = Some(true);
                d.medium = Some(MediumState {
                    file: path.display().to_string(),
                    binary: None,
                    eof: None,
                    read_only: Some(options.iter().any(|o| o == "ro")),
                });
                done(vec![control::Message::info(
                    402,
                    format!("{} mounted on {device:03X}", path.display()),
                )])
            }
            OrderKind::Unmount { device } => {
                let mut all = self.devices.lock().unwrap();
                let Some(d) = all
                    .iter_mut()
                    .find(|d| d.number == device && d.device_type == "3420")
                else {
                    return Err(Refused {
                        id: order.id,
                        text: format!("device {device:03X} is not a tape drive"),
                    });
                };
                if d.ready != Some(true) {
                    return Err(Refused {
                        id: order.id,
                        text: format!("no tape on {device:03X}"),
                    });
                }
                d.ready = Some(false);
                d.medium = None;
                done(vec![control::Message::info(
                    402,
                    format!("tape on {device:03X} unloaded"),
                )])
            }
            OrderKind::Offload { device, .. } => done(vec![if device == 0x190 {
                control::Message::info(229, "device 190 owes an offload of its usage counts")
            } else {
                control::Message::warning(
                    230,
                    format!("offload {device:03X}: no disk with usage counts at {device:03X}"),
                )
            }]),
            OrderKind::Faults { device } if self.protocol.load(Ordering::SeqCst) >= 3 => {
                if device != 0x190 {
                    return Err(Refused {
                        id: order.id,
                        text: format!("fault {device:03X}: no disk at {device:03X}"),
                    });
                }
                ReplyKind::Faults(self.faults.lock().unwrap().clone())
            }
            OrderKind::Fault {
                device,
                ref operands,
                ..
            } => {
                let refused = |why: &str| {
                    done(vec![control::Message::warning(
                        235,
                        format!("fault {device:03X}: {why}"),
                    )])
                };
                let mut faults = self.faults.lock().unwrap();
                if device != 0x190 {
                    refused(&format!("no disk at {device:03X}"))
                } else if operands.first().is_some_and(|w| w == "clear") {
                    let place = &operands[1..];
                    if place
                        .iter()
                        .any(|w| w.parse::<u64>().is_err() && w != "block")
                    {
                        refused(&format!("{}: not a place", place.join(" ")))
                    } else {
                        faults.retain(|f| !f.place.words().starts_with(place));
                        done(vec![control::Message::info(
                            234,
                            "device 190: faults cleared",
                        )])
                    }
                } else {
                    match fault_of(operands) {
                        Some(FaultState {
                            place: FaultPlace::Track { cylinder, head, .. },
                            ..
                        }) if cylinder > 554 || head > 29 => refused(&format!(
                            "cylinder {cylinder} head {head} is outside the drive \
                             (555 cylinders of 30 heads)"
                        )),
                        Some(f) => {
                            faults.retain(|g| (g.place, g.area) != (f.place, f.area));
                            faults.push(f);
                            done(vec![control::Message::info(
                                232,
                                format!("device 190: fault set: {}", operands.join(" ")),
                            )])
                        }
                        None => refused("not a fault"),
                    }
                }
            }
            OrderKind::Status => {
                let mut cpu = self.cpu.lock().unwrap().clone();
                let (host_ns, io_starts) = if self.counting.load(Ordering::SeqCst) {
                    let n = self.statuses.fetch_add(1, Ordering::SeqCst) + 1;
                    cpu.busy_ns = Some(n * 500_000_000);
                    (Some(n * 1_000_000_000), Some(n * 1000))
                } else {
                    (None, None)
                };
                ReplyKind::Status {
                    cpus: vec![cpu],
                    steps: 0,
                    host_ns,
                    io_starts,
                    highest: *self.highest.lock().unwrap(),
                }
            }
            OrderKind::PowerOff => {
                let (takes, every) = *self.slow.lock().unwrap();
                let began = Instant::now();
                while began.elapsed() < takes {
                    // A process killed ends its connection.
                    if self.lost.load(Ordering::SeqCst) {
                        return Err(Refused {
                            id: order.id,
                            text: "the connection ended".into(),
                        });
                    }
                    if let Some(tx) = &*self.events.lock().unwrap() {
                        let _ = tx.send(Event::Message(control::Message::info(
                            717,
                            "the power-off goes on, writing and closing the media; disk images \
                             not closed yet: 140 v140.cckd",
                        )));
                    }
                    thread::sleep(every);
                }
                self.powered_off.store(true, Ordering::SeqCst);
                self.events.lock().unwrap().take();
                ReplyKind::PoweredOff {
                    messages: vec![control::Message::info(714, "powered off")],
                    failed: false,
                }
            }
            _ => {
                return Err(Refused {
                    id: order.id,
                    text: "not in this test".into(),
                });
            }
        };
        Ok(Reply { id: order.id, kind })
    }
}

impl Link for Fake {
    fn lost(&self) -> bool {
        self.lost.load(Ordering::SeqCst)
    }
}

/// Starts fakes; holds a start while `hold` is set; finds `running`.
/// The fake it finds has a process, and with `processes` one it starts,
/// which ends after its power-off's reply; the kill of one it started ends
/// its connection, and the one it found cannot be killed; the kills are
/// counted.
/// A fake it starts powers off as `slow` says.
#[derive(Default)]
pub struct Fakes {
    pub started: Mutex<Vec<Arc<Fake>>>,
    /// What each CPC started says at its power-on reset.
    pub says: Mutex<Vec<control::Message>>,
    pub running: Mutex<Option<Arc<Fake>>>,
    pub hold: AtomicBool,
    pub starts: AtomicUsize,
    pub processes: AtomicBool,
    pub kills: AtomicUsize,
    pub slow: Mutex<(Duration, Duration)>,
    /// The reset profile and the IOCDS slot named of each start.
    pub resets: Mutex<Vec<(String, Option<String>)>>,
    /// The CPC directory, which a fake it starts dumps into.
    pub dir: Mutex<Option<PathBuf>>,
    /// The version a fake it starts speaks; 0, the SE's.
    pub protocol: AtomicU32,
    /// The address of the TN3270 server of a fake it starts.
    pub tn3270: Mutex<Option<String>>,
    /// What a fetch of a release does in place of the publisher's server;
    /// without one it fails.
    pub release: Mutex<Option<Release>>,
    /// Why the host has no room for a release, as `fetch_room` says it.
    pub no_room: Mutex<Option<String>>,
    /// The bytes free for an upload; none, a host that does not tell.
    pub free: Mutex<Option<u64>>,
    /// The systems whose releases were fetched.
    pub fetched: Mutex<Vec<String>>,
}

/// A fetch of a release, given its directory to make.
pub type Release =
    Arc<dyn Fn(&std::path::Path, &mut fetch::Caller) -> Result<(), fetch::Error> + Send + Sync>;

/// The process of a fake.
pub struct FakeProcess {
    /// Whether the SE started it, and can kill it.
    pub own: bool,
    pub fake: Arc<Fake>,
    pub fakes: Arc<Fakes>,
}

impl Process for FakeProcess {
    fn ended_within(&mut self, _bound: Duration) -> bool {
        self.fake.powered_off.load(Ordering::SeqCst)
    }

    fn kill(&mut self) -> bool {
        self.fakes.kills.fetch_add(1, Ordering::SeqCst);
        if self.own {
            self.fake.lose();
        }
        self.own
    }
}

impl Fakes {
    /// The process of `fake`, which the SE started or, not its `own`,
    /// found.
    fn process(self: &Arc<Self>, fake: &Arc<Fake>, own: bool) -> Option<Box<dyn Process>> {
        (!own || self.processes.load(Ordering::SeqCst)).then(|| {
            Box::new(FakeProcess {
                own,
                fake: Arc::clone(fake),
                fakes: Arc::clone(self),
            }) as Box<dyn Process>
        })
    }

    pub fn last(&self) -> Arc<Fake> {
        Arc::clone(self.started.lock().unwrap().last().unwrap())
    }
}

/// The starter the server owns, sharing the fakes with the test.
pub struct Shared(pub Arc<Fakes>);

impl Starter for Shared {
    fn fetch(
        &self,
        system: &ferrite_system::System,
        downloads: &std::path::Path,
        caller: &mut fetch::Caller,
    ) -> Result<PathBuf, fetch::Error> {
        let name = system.manifest.system.clone();
        self.0.fetched.lock().unwrap().push(name);
        let dir = fetch::release_dir(system, downloads);
        let release = self.0.release.lock().unwrap().clone();
        let release = release.ok_or_else(|| {
            fetch::Error::Failed(format!("{}: no server in a test", dir.display()))
        })?;
        release(&dir, caller).map(|()| dir)
    }

    fn fetch_room(
        &self,
        _system: &ferrite_system::System,
        downloads: &std::path::Path,
        _bases: Option<&std::path::Path>,
    ) -> Result<(), String> {
        match &*self.0.no_room.lock().unwrap() {
            Some(why) => Err(format!("{}: {why}", downloads.display())),
            None => Ok(()),
        }
    }

    fn free(&self, _dir: &std::path::Path) -> Option<u64> {
        *self.0.free.lock().unwrap()
    }

    fn find(&self) -> Option<Started> {
        let fake = self.0.running.lock().unwrap().take()?;
        let (tx, rx) = channel();
        *fake.events.lock().unwrap() = Some(tx);
        self.0.started.lock().unwrap().push(Arc::clone(&fake));
        Some(Started {
            process: self.0.process(&fake, false),
            cpc: fake,
            events: rx,
        })
    }

    fn start(
        &self,
        reset: &str,
        iocds: Option<&str>,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<Started, StartError> {
        self.0.starts.fetch_add(1, Ordering::SeqCst);
        self.0
            .resets
            .lock()
            .unwrap()
            .push((reset.to_string(), iocds.map(str::to_string)));
        while self.0.hold.load(Ordering::SeqCst) {
            if cancelled() {
                return Err(StartError::Cancelled);
            }
            thread::sleep(Duration::from_millis(5));
        }
        let (fake, events) = Fake::new();
        for m in &*self.0.says.lock().unwrap() {
            fake.emit(Event::Message(m.clone()));
        }
        *fake.slow.lock().unwrap() = *self.0.slow.lock().unwrap();
        *fake.dir.lock().unwrap() = self.0.dir.lock().unwrap().clone();
        *fake.devices.lock().unwrap() = devices(self.0.dir.lock().unwrap().as_deref());
        match self.0.protocol.load(Ordering::SeqCst) {
            0 => {}
            v => fake.protocol.store(v, Ordering::SeqCst),
        }
        *fake.tn3270.lock().unwrap() = self.0.tn3270.lock().unwrap().clone();
        self.0.started.lock().unwrap().push(Arc::clone(&fake));
        Ok(Started {
            process: self.0.process(&fake, true),
            cpc: fake,
            events,
        })
    }
}

/// An SE on a free port of the loopback, serving on a thread.
pub struct Se {
    pub address: SocketAddr,
    pub fakes: Arc<Fakes>,
    pub said: Vec<String>,
    /// The SE's token (D248), which [`Se::request`] presents unless the
    /// test gives `Authorization` itself; an empty one presents none.
    pub token: String,
    pub running: Arc<Running>,
    pub _dir: Scratch,
}

pub fn se_with(name: &str, origins: &[&str], running: Option<Arc<Fake>>) -> Se {
    se_limited(name, origins, running, Some(Duration::from_secs(600)))
}

/// An SE whose power-off of the CPC has the limit `limit`.
pub fn se_limited(
    name: &str,
    origins: &[&str],
    running: Option<Arc<Fake>>,
    limit: Option<Duration>,
) -> Se {
    se_on(Scratch::new(name), origins, running, limit)
}

/// Ends `se` for its CPC directory, which another SE may then take.
pub fn ended(se: Se) -> Scratch {
    se.running.release();
    se._dir
}

/// An SE of the CPC directory `dir`, which an earlier SE that [`ended`]
/// may have used: as after the SE's restart.
pub fn se_on(
    dir: Scratch,
    origins: &[&str],
    running: Option<Arc<Fake>>,
    limit: Option<Duration>,
) -> Se {
    se_with_settings(dir, origins, running, limit, None)
}

/// [`se_on`] with Ferrite's own settings in the file `settings`.
pub fn se_with_settings(
    dir: Scratch,
    origins: &[&str],
    running: Option<Arc<Fake>>,
    limit: Option<Duration>,
    settings: Option<PathBuf>,
) -> Se {
    let fakes = Arc::new(Fakes::default());
    *fakes.running.lock().unwrap() = running;
    *fakes.dir.lock().unwrap() = Some(dir.0.clone());
    let starter = Box::new(Shared(Arc::clone(&fakes)));
    se_by(dir, origins, limit, settings, fakes, starter)
}

/// An SE that comes to its CPC by `starter`; the `fakes` are the test's.
pub fn se_by(
    dir: Scratch,
    origins: &[&str],
    limit: Option<Duration>,
    settings: Option<PathBuf>,
    fakes: Arc<Fakes>,
    starter: Box<dyn Starter>,
) -> Se {
    // A release and its bases have room, whatever this host's disk has.
    ferrite_system::space::plenty();
    let config = Config {
        name: "TEST".into(),
        model: "3033".into(),
        dir: dir.0.clone(),
        settings,
        listen: "127.0.0.1:0".into(),
        host_names: Vec::new(),
        allow_origins: origins.iter().map(|o| o.to_string()).collect(),
        serial: Some("000001".into()),
        power_off_limit: limit,
        version: "0.0.0-test".into(),
        commit: None,
        new_token: false,
        show_token: false,
        records: Some(dir.0.join("run/records")),
    };
    let (server, said) = Server::bind(&config, starter).unwrap();
    let address = server.address().unwrap();
    let port = std::fs::read_to_string(dir.0.join("run/se.port")).unwrap();
    assert_eq!(port.trim(), address.port().to_string());
    let token = server.token().as_str().to_string();
    let running = Arc::clone(server.running());
    thread::spawn(move || server.serve());
    Se {
        address,
        fakes,
        said: said.iter().map(ToString::to_string).collect(),
        token,
        running,
        _dir: dir,
    }
}

/// A `$FERRITE_HOME` of its own, in a directory of the test's that is
/// removed at the end.
pub struct Home(pub PathBuf);

impl Home {
    /// The test's directory, whose name is in every path of its host.
    pub fn around(&self) -> &std::path::Path {
        self.0.parent().unwrap()
    }

    /// Ferrite's own settings, beside the home, as the user's
    /// configuration directory is (D251 M3).
    pub fn settings(&self) -> PathBuf {
        self.around().join("config").join("ferrite.toml")
    }
}

impl Drop for Home {
    fn drop(&mut self) {
        // With the CPC directory still there: the SE's token is found by
        // its path, and a home may go before the SE's `Scratch`.
        remove(&self.0);
        let _ = std::fs::remove_dir_all(self.around());
    }
}

/// An SE of the CPC directory `cpcs/TEST` of a home of its own, made ready
/// by `prepare`, given the CPC directory; Ferrite's own settings are
/// [`Home::settings`].
pub fn se_at_home(name: &str, prepare: impl FnOnce(&std::path::Path)) -> (Se, Home) {
    let around =
        std::env::temp_dir().join(format!("ferrite-se-home-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&around);
    let home = Home(around.join("home"));
    let dir = home.0.join("cpcs").join("TEST");
    std::fs::create_dir_all(home.0.join("cpcs")).unwrap();
    std::fs::create_dir_all(around.join("config")).unwrap();
    let scratch = Scratch::new(name);
    std::fs::rename(&scratch.0, &dir).unwrap();
    prepare(&dir);
    let limit = Some(Duration::from_secs(600));
    let settings = Some(home.settings());
    let se = se_with_settings(Scratch(dir), &[], None, limit, settings);
    (se, home)
}

pub fn se(name: &str) -> Se {
    se_with(name, &[], None)
}

/// A reply: its head, and its body as JSON (`Null` when empty or not
/// JSON), and as sent.
pub struct Got {
    pub head: ResponseHead,
    pub body: Value,
    pub raw: Vec<u8>,
}

impl Got {
    pub fn status(&self) -> u16 {
        self.head.status
    }

    pub fn header(&self, name: &str) -> Option<&str> {
        self.head.headers.get(name)
    }

    pub fn sequence(&self) -> u64 {
        self.header(api::EVENT_SEQUENCE).unwrap().parse().unwrap()
    }

    pub fn problem(&self) -> Option<&str> {
        self.body["type"]
            .as_str()?
            .strip_prefix("urn:ferrite:problem:")
    }
}

/// The operations that answer with a file as a user wrote it.
const WRITTEN: [&str; 1] = ["getDeviceMap"];

/// What the SE said names none of `directories`.
#[track_caller]
fn no_directory(directories: &[String], what: &str, said: &[u8]) {
    let said = String::from_utf8_lossy(said);
    for dir in directories {
        assert!(!said.contains(dir), "{what} names {dir}: {said}");
    }
}

/// The statuses that docs/se-api/openapi.yaml declares, by operation.
static DECLARED: LazyLock<BTreeMap<String, BTreeSet<u16>>> = LazyLock::new(|| {
    let document = yaml::parse(include_str!("../../../../docs/se-api/openapi.yaml"));
    let paths = document.get("paths").unwrap().entries();
    let operations = paths.iter().flat_map(|(_, item)| item.entries());
    operations
        .filter_map(|(_, op)| {
            let id = op.get("operationId")?.text()?;
            let responses = op.get("responses")?.entries();
            let statuses = responses.iter().map(|(s, _)| s.parse().unwrap());
            Some((id.to_owned(), statuses.collect()))
        })
        .collect()
});

/// The status is one the document declares for the operation, or one that
/// its conventions give every request: what the HTTP layer refuses, and a
/// failure of the SE itself.
#[track_caller]
fn declared(op: &api::Operation, status: u16, body: &Value) {
    let kind = body["type"].as_str().unwrap_or("about:blank");
    let of_every_request = match status {
        400 | 413 | 414 | 417 | 421 | 431 | 500 | 505 => true,
        403 => kind.ends_with(":forbidden"),
        501 => !kind.ends_with(":later"),
        _ => false,
    };
    assert!(
        of_every_request || DECLARED[op.id].contains(&status),
        "openapi.yaml declares no {status} for {}: {body}",
        op.id
    );
}

impl Se {
    pub fn host(&self) -> String {
        format!("127.0.0.1:{}", self.address.port())
    }

    /// A request on a connection of its own.
    pub fn request(
        &self,
        method: &str,
        target: &str,
        headers: &[(&str, &str)],
        body: &[u8],
    ) -> Got {
        let mut s = TcpStream::connect(self.address).unwrap();
        s.set_read_timeout(Some(Duration::from_secs(30))).unwrap();
        let mut head = RequestHead::new(method, target);
        if !headers.iter().any(|(n, _)| n.eq_ignore_ascii_case("host")) {
            head.headers.add("Host", self.host());
        }
        if !headers
            .iter()
            .any(|(n, _)| n.eq_ignore_ascii_case("authorization"))
        {
            head.headers
                .add("Authorization", format!("Bearer {}", self.token));
        }
        for (n, v) in headers {
            if !(n.eq_ignore_ascii_case("authorization") && v.is_empty()) {
                head.headers.add(*n, *v);
            }
        }
        let typed = headers
            .iter()
            .any(|(n, _)| n.eq_ignore_ascii_case("content-type"));
        if !body.is_empty() && !typed {
            head.headers.add("Content-Type", "application/json");
        }
        if !body.is_empty() {
            head.headers.add("Content-Length", body.len().to_string());
        }
        write_request_head(&mut s, &head).unwrap();
        s.write_all(body).unwrap();
        let mut r = BufReader::new(s);
        let head = read_response_head(&mut r, &Limits::DEFAULT).unwrap();
        let framing = head.framing(method).unwrap();
        let raw = BodyReader::new(&mut r, framing, &Limits::DEFAULT)
            .read_whole()
            .unwrap();
        let json = head
            .headers
            .get("content-type")
            .is_some_and(|t| t.contains("json"));
        let body = if raw.is_empty() || !json {
            Value::Null
        } else {
            serde_json::from_slice(&raw).unwrap()
        };
        // What a user wrote is given as it is.
        let path = target.split('?').next().unwrap();
        let op = match api::route(method, path) {
            api::Route::Found(op, _) => Some(op),
            _ => None,
        };
        if let Some(op) = op {
            declared(op, head.status, &body);
        }
        if !op.is_some_and(|op| WRITTEN.contains(&op.id)) {
            no_directory(&self.directories(), &format!("{method} {target}"), &raw);
        }
        Got { head, body, raw }
    }

    /// The directories of the SE's host that no answer names: the CPC's,
    /// and the home it is in.
    fn directories(&self) -> Vec<String> {
        let dir = &self._dir.0;
        let above = dir.parent().unwrap();
        let home = above.ends_with("cpcs").then(|| above.parent().unwrap());
        let paths = [Some(dir.as_path()), home].into_iter().flatten();
        // As JSON has them, a Windows path's separators doubled.
        let json = |p: &std::path::Path| Value::from(p.to_str().unwrap()).to_string();
        paths
            .map(|p| json(p).trim_matches('"').to_owned())
            .collect()
    }

    pub fn get(&self, target: &str) -> Got {
        self.request("GET", target, &[], b"")
    }

    pub fn put(&self, target: &str, body: &Value) -> Got {
        self.request("PUT", target, &[], &serde_json::to_vec(body).unwrap())
    }

    pub fn patch(&self, target: &str, body: &Value) -> Got {
        self.request("PATCH", target, &[], &serde_json::to_vec(body).unwrap())
    }

    pub fn post(&self, target: &str, body: &Value) -> Got {
        let body = if body.is_null() {
            Vec::new()
        } else {
            serde_json::to_vec(body).unwrap()
        };
        self.request("POST", target, &[], &body)
    }

    /// Writes `text` into the file `path` of the CPC directory.
    pub fn write(&self, path: &str, text: &str) {
        let path = self._dir.0.join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    pub fn cpc(&self) -> Value {
        self.get("/api/v1/cpcs/TEST").body
    }

    pub fn state(&self) -> String {
        self.cpc()["state"].as_str().unwrap().to_string()
    }

    /// Waits for a job to end; its last form.
    pub fn ended(&self, id: &str) -> Value {
        let end = Instant::now() + Duration::from_secs(10);
        loop {
            let job = self.get(&format!("/api/v1/jobs/{id}")).body;
            if !matches!(job["state"].as_str(), Some("running" | "cancelling")) {
                return job;
            }
            assert!(Instant::now() < end, "job {id} did not end: {job}");
            thread::sleep(Duration::from_millis(5));
        }
    }

    /// Powers on and makes a power-on reset; the reset's job.
    pub fn reset(&self) -> Value {
        assert_eq!(
            self.post("/api/v1/cpcs/TEST/power-on", &Value::Null)
                .status(),
            202
        );
        let por = self.post("/api/v1/cpcs/TEST/power-on-reset", &Value::Null);
        assert_eq!(por.status(), 202, "{}", por.body);
        self.ended(por.body["id"].as_str().unwrap())
    }

    pub fn stream(&self) -> Stream {
        self.upgrade("/api/v1/events").unwrap()
    }

    /// A WebSocket at `target`; the status and the problem's type where
    /// the SE does not upgrade.
    pub fn upgrade(&self, target: &str) -> Result<Stream, (u16, Option<String>)> {
        self.upgrade_as(target, Some(&self.token))
    }

    /// As [`Se::upgrade`], presenting `token`, or none.
    pub fn upgrade_as(
        &self,
        target: &str,
        token: Option<&str>,
    ) -> Result<Stream, (u16, Option<String>)> {
        let s = TcpStream::connect(self.address).unwrap();
        s.set_read_timeout(Some(Duration::from_secs(30))).unwrap();
        // The client's end, which outlives no process.
        #[allow(clippy::disallowed_methods)]
        let mut w = s.try_clone().unwrap();
        let handshake = ClientHandshake::new();
        let mut head = handshake.request(target, &self.host());
        if let Some(t) = token {
            head.headers.add("Authorization", format!("Bearer {t}"));
        }
        write_request_head(&mut w, &head).unwrap();
        let mut r = BufReader::new(s);
        let head = read_response_head(&mut r, &Limits::DEFAULT).unwrap();
        assert!(head.headers.get(api::EVENT_SEQUENCE).is_some());
        if head.status != 101 {
            let framing = head.framing("GET").unwrap();
            let raw = BodyReader::new(&mut r, framing, &Limits::DEFAULT)
                .read_whole()
                .unwrap();
            let body: Value = serde_json::from_slice(&raw).unwrap_or(Value::Null);
            let kind = body["type"]
                .as_str()
                .and_then(|t| t.strip_prefix("urn:ferrite:problem:"))
                .map(str::to_string);
            return Err((head.status, kind));
        }
        handshake.check(&head).unwrap();
        Ok(Stream {
            r,
            w,
            reader: MessageReader::new(Role::Client, &Limits::DEFAULT),
            directories: self.directories(),
        })
    }
}

/// A client's event stream.
pub struct Stream {
    pub r: BufReader<TcpStream>,
    pub w: TcpStream,
    pub reader: MessageReader,
    directories: Vec<String>,
}

impl Stream {
    pub fn binary(&mut self, bytes: &[u8]) {
        FrameWriter::new(Role::Client)
            .binary(&mut self.w, bytes)
            .unwrap();
    }

    pub fn text(&mut self, text: &str) {
        FrameWriter::new(Role::Client)
            .text(&mut self.w, text)
            .unwrap();
    }

    pub fn close(&mut self) {
        FrameWriter::new(Role::Client)
            .close(&mut self.w, ws::close::NORMAL, "")
            .unwrap();
    }

    pub fn send(&mut self, frame: &Value) {
        FrameWriter::new(Role::Client)
            .text(&mut self.w, &frame.to_string())
            .unwrap();
    }

    pub fn next(&mut self) -> ws::Message {
        loop {
            match self.reader.read(&mut self.r).unwrap() {
                ws::Message::Ping(_) => {}
                ws::Message::Text(t) => {
                    no_directory(&self.directories, "a frame", t.as_bytes());
                    return ws::Message::Text(t);
                }
                m => return m,
            }
        }
    }

    pub fn frame(&mut self) -> ServerFrame {
        match self.next() {
            ws::Message::Text(t) => serde_json::from_str(&t).unwrap(),
            other => panic!("not a text: {other:?}"),
        }
    }

    /// The next event; its type and sequence.
    pub fn event(&mut self) -> api::Event {
        match self.frame() {
            ServerFrame::Event(e) => *e,
            other => panic!("not an event: {other:?}"),
        }
    }
}

/// The events of `s` until `found` takes one; what it took.
pub fn until<T>(s: &mut Stream, mut found: impl FnMut(&api::Event) -> Option<T>) -> T {
    loop {
        if let Some(t) = found(&s.event()) {
            return t;
        }
    }
}

/// The next of `s`'s events that is a message, with its id.
pub fn said(s: &mut Stream, id: &str) -> api::Message {
    until(s, |e| e.message.clone().filter(|m| m.id == id))
}

/// The next of `s`'s events that is a console line: its text, source and
/// sequence.
pub fn line(s: &mut Stream) -> (String, api::LineSource, u64) {
    until(s, |e| {
        let l = e.console.as_ref()?;
        assert_eq!(l.device.0, "009");
        Some((l.text.clone(), l.source.clone(), l.sequence))
    })
}
