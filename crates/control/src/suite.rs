//! The suite every implementation of [`Cpc`] runs (D224 Q9): the
//! in-process one now, the socket transport later, each from its own
//! tests with a [`Bed`] of its own (a generic function,
//! not a test of this crate, so that the implementation's trait is this
//! crate's).
//!
//! The cases are protocol cases: the orders and their refusals, the order
//! of events and replies (note 2), a DIAGNOSE X'008' whose command reads
//! its own CPU (note 5), and a system reset while one waits for its
//! answer, the bound with a CPU that does not answer (D220 A2, notes 7
//! and 9), the address compares and the rate control (D218), the devices
//! and a disk's faults (D242 Q5, Q7), the alter of registers (D244), the
//! counters of the CPUs' busy time and of the channel programs started
//! (D249), and the end of the events after the power-off (note 6). Each
//! panics with what it found.

use std::sync::mpsc::{Receiver, RecvTimeoutError};
use std::time::{Duration, Instant};

use crate::{
    BOUND, Backend, Compare, CompareAction, CompareSpace, ConsoleOutput, ConsoleState, Cpc,
    CpuState, DeviceState, Ended, Event, KeyLine, LoadFrom, Message, Order, OrderKind, Rate,
    Reference, ReferenceKind, Refused, RegisterSet, Reply, ReplyKind, Report, Shown, Source, Space,
    State, StoppedBy, VERSION,
};

/// The text the program [`Program::Hello`] prints.
pub const HELLO: &str = "HELLO";

/// The address at which [`Program::Hello`] loops.
pub const LOOP: u32 = 0x80C;

/// The address in the disabled-wait PSW of [`Program::Diagnose`].
pub const WAIT: u32 = 0xABC;

/// The absolute address at which the suite alters storage, below the
/// programs' own.
pub const ALTERED: u32 = 0x2000;

/// The programs a bed writes, by what they do.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Program {
    /// A CPC of two CPUs with an integrated console. CPU 0's program
    /// prints the line [`HELLO`] on the integrated console, waits until
    /// the write has ended, and then branches to itself at [`LOOP`],
    /// disabled for interruptions; CPU 1 stays stopped.
    Hello,
    /// A CPC of one CPU. Its program gives DIAGNOSE X'008' with the
    /// command `display psw` and a response buffer, and then enters a
    /// disabled wait, the PSW's instruction address [`WAIT`].
    Diagnose,
}

/// A CPC for a case.
pub struct Setup<C> {
    /// The CPC, powered on, not loaded.
    pub cpc: C,
    /// Its events.
    pub events: Receiver<Event>,
    /// Where its program is loaded from.
    pub load: LoadFrom,
}

/// What an implementation gives the suite.
pub trait Bed {
    /// The implementation.
    type Cpc: Cpc;
    /// A CPU held ([`Bed::hold`]); dropped, the CPU goes on.
    type Held;
    /// A CPC with the program `program`.
    fn cpc(&mut self, program: Program) -> Setup<Self::Cpc>;
    /// Holds the CPU at `cpu` of `cpc` on its thread, so that it carries
    /// out nothing, and does not answer within [`BOUND`], until the value
    /// is dropped.
    fn hold(&mut self, cpc: &Self::Cpc, cpu: u16) -> Self::Held;
}

/// How long the suite waits for what the program does.
const LONG: Duration = Duration::from_secs(20);

/// A CPC under test, and the events seen so far.
struct Run<C: Cpc> {
    cpc: C,
    events: Receiver<Event>,
    load: LoadFrom,
    next: u64,
    seen: Vec<Event>,
}

impl<C: Cpc> Run<C> {
    fn new(setup: Setup<C>) -> Self {
        Self {
            cpc: setup.cpc,
            events: setup.events,
            load: setup.load,
            next: 1,
            seen: Vec::new(),
        }
    }

    /// An order, numbered by the suite; the reply names it.
    fn order(&mut self, kind: OrderKind) -> (u64, Result<Reply, Refused>) {
        let id = self.next;
        self.next += 1;
        let what = format!("{kind:?}");
        let reply = self.cpc.order(Order::new(id, kind));
        let named = match &reply {
            Ok(r) => r.id,
            Err(r) => r.id,
        };
        assert_eq!(named, id, "the reply to {what} names another order");
        (id, reply)
    }

    /// What an order gives; it must not be refused.
    fn given(&mut self, kind: OrderKind) -> ReplyKind {
        let what = format!("{kind:?}");
        match self.order(kind).1 {
            Ok(r) => r.kind,
            Err(r) => panic!("{what} refused: {}", r.text),
        }
    }

    /// The messages of an order that is done, with no CPU pending.
    fn done(&mut self, kind: OrderKind) -> Vec<Message> {
        let what = format!("{kind:?}");
        match self.given(kind) {
            ReplyKind::Done { messages, pending } => {
                assert!(pending.is_empty(), "{what}: CPUs {pending:?} pending");
                messages
            }
            other => panic!("{what}: {other:?}"),
        }
    }

    /// Why an order is refused; it must be.
    fn refused(&mut self, kind: OrderKind) -> String {
        let what = format!("{kind:?}");
        match self.order(kind).1 {
            Ok(r) => panic!("{what} not refused: {:?}", r.kind),
            Err(r) => r.text,
        }
    }

    /// The events that have come, without waiting.
    fn taken(&mut self) -> Vec<Event> {
        let new: Vec<Event> = self.events.try_iter().collect();
        self.seen.extend(new.iter().cloned());
        new
    }

    /// Waits for an event that `wanted` takes, at most [`LONG`].
    fn wait_for(&mut self, what: &str, wanted: impl Fn(&Event) -> bool) -> Event {
        let until = Instant::now() + LONG;
        loop {
            let left = until.saturating_duration_since(Instant::now());
            match self.events.recv_timeout(left) {
                Ok(e) => {
                    self.seen.push(e.clone());
                    if wanted(&e) {
                        return e;
                    }
                }
                Err(_) => panic!("no event {what}; seen {:?}", self.seen),
            }
        }
    }

    /// What the display shows of the CPU at `cpu`.
    fn cpu(&mut self, cpu: u16) -> CpuState {
        match self.given(OrderKind::Display(Shown::Cpus { cpu: Some(cpu) })) {
            ReplyKind::Cpus(mut cpus) if cpus.len() == 1 => cpus.remove(0),
            other => panic!("display cpu {cpu}: {other:?}"),
        }
    }

    /// The CPU's state after an alter of its registers.
    fn altered(&mut self, kind: OrderKind) -> CpuState {
        let what = format!("{kind:?}");
        match self.given(kind) {
            ReplyKind::Cpus(mut cpus) if cpus.len() == 1 => cpus.remove(0),
            other => panic!("{what}: {other:?}"),
        }
    }

    /// Each CPU's status.
    fn status(&mut self) -> Vec<crate::CpuStatus> {
        match self.given(OrderKind::Status) {
            ReplyKind::Status { cpus, .. } => cpus,
            other => panic!("status: {other:?}"),
        }
    }

    /// Each CPU's busy time, the host's time and the channel programs
    /// started (D249), by the status; no CPU's busy time is above the
    /// host's.
    fn counters(&mut self) -> (Vec<u64>, u64, u64) {
        match self.given(OrderKind::Status) {
            ReplyKind::Status {
                cpus,
                host_ns: Some(host),
                io_starts: Some(starts),
                ..
            } => {
                let busy: Vec<u64> = cpus
                    .iter()
                    .map(|c| c.busy_ns.expect("each CPU's busy time"))
                    .collect();
                for (cpu, b) in busy.iter().enumerate() {
                    assert!(*b <= host, "CPU {cpu} busy {b} ns, the host's {host} ns");
                }
                (busy, host, starts)
            }
            other => panic!("status with the counters: {other:?}"),
        }
    }

    /// The channel programs started on the device `device` (D249).
    fn starts(&mut self, device: u16) -> Option<u64> {
        match self.given(OrderKind::Devices {
            device: Some(device),
        }) {
            ReplyKind::Devices(d) if d.len() == 1 => d[0].starts,
            other => panic!("device {device:03X}: {other:?}"),
        }
    }

    /// Loads the program.
    fn load(&mut self) {
        let from = self.load.clone();
        self.done(OrderKind::Load {
            from,
            clear: true,
            stop: false,
        });
    }

    /// Waits until CPU 0 loops at [`LOOP`], by its status.
    fn looping(&mut self) {
        let until = Instant::now() + LONG;
        loop {
            let cpu0 = self.status().swap_remove(0);
            if cpu0.state == State::Operating && address(&cpu0.psw) == LOOP {
                return;
            }
            assert!(Instant::now() < until, "CPU 0 does not loop: {cpu0:?}");
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    /// Powers off: the reply, then the events end (note 6).
    fn power_off(mut self) -> Vec<Event> {
        match self.given(OrderKind::PowerOff) {
            ReplyKind::PoweredOff { failed, messages } => {
                assert!(!failed, "a medium failed: {messages:?}");
            }
            other => panic!("power off: {other:?}"),
        }
        let until = Instant::now() + LONG;
        loop {
            match self
                .events
                .recv_timeout(until.saturating_duration_since(Instant::now()))
            {
                Ok(e) => self.seen.push(e),
                Err(RecvTimeoutError::Disconnected) => break,
                Err(RecvTimeoutError::Timeout) => panic!("the events go on after the power-off"),
            }
        }
        // An order after it is refused.
        let text = self.refused(OrderKind::Status);
        assert!(!text.is_empty());
        self.seen
    }
}

/// The instruction address of a PSW in the BC mode.
fn address(psw: &[u8; 8]) -> u32 {
    u32::from_be_bytes([0, psw[5], psw[6], psw[7]])
}

/// Every case.
pub fn suite<B: Bed>(bed: &mut B) {
    hello(bed);
    devices(bed);
    orders(bed);
    console_before_reply(bed);
    diagnose(bed);
    reset_while_diagnose(bed);
    bound(bed);
    compares(bed);
    alter_registers(bed);
    counters(bed);
}

/// The version (D220 A1) with the TN3270 server's address (D241 Q4), the
/// consoles (D241 Q3) and their counts typed ahead as events (version 5),
/// and the status of a CPC not loaded.
pub fn hello<B: Bed>(bed: &mut B) {
    let mut run = Run::new(bed.cpc(Program::Hello));
    let ReplyKind::Hello {
        version,
        cpus,
        console,
        tn3270,
    } = run.given(OrderKind::Hello { version: VERSION })
    else {
        panic!("no hello");
    };
    assert_eq!((version, cpus, console), (VERSION, 2, Some(0x009)));
    // The address bound, the port taken for port 0.
    let tn3270 = tn3270.expect("the TN3270 server's address");
    let address: std::net::SocketAddr = tn3270.parse().expect("an address");
    assert_ne!(address.port(), 0, "{tn3270}");
    run.refused(OrderKind::Hello {
        version: VERSION + 1,
    });
    // The integrated console; a line typed while no read waits is held
    // for the next read (D117).
    let integrated = |typed_ahead| {
        ReplyKind::Consoles(vec![ConsoleState {
            device: 0x009,
            device_type: "3215".into(),
            backend: Backend::Integrated,
            read_waiting: false,
            typed_ahead,
            connected: None,
        }])
    };
    assert_eq!(run.given(OrderKind::Consoles), integrated(0));
    run.given(OrderKind::Console { text: "X".into() });
    assert_eq!(run.given(OrderKind::Consoles), integrated(1));
    // Each change of the count is an event (version 5): the line, and
    // the system reset that drops it.
    let typed_ahead = |n: u16| {
        move |e: &Event| {
            matches!(e, Event::Console { device: 0x009, output: ConsoleOutput::TypedAhead(m) }
                if *m == n)
        }
    };
    run.wait_for("one line typed ahead", typed_ahead(1));
    run.done(OrderKind::Reset { clear: false });
    run.wait_for("none typed ahead", typed_ahead(0));
    assert_eq!(run.given(OrderKind::Consoles), integrated(0));
    let cpus = run.status();
    assert_eq!(cpus.len(), 2);
    for (k, c) in cpus.iter().enumerate() {
        assert_eq!((usize::from(c.cpu), c.state), (k, State::Stopped));
    }
    run.power_off();
}

/// The devices of the IOCDS in use (D242 Q5, version 3): the integrated
/// console at X'009' and a reader at X'00C' with no backend, its hopper
/// empty; a deck makes the reader ready, with the deck as its medium. And
/// the faults (Q7): refused for a device that is no disk, and for a
/// device number the IOCDS does not have.
pub fn devices<B: Bed>(bed: &mut B) {
    let mut run = Run::new(bed.cpc(Program::Hello));
    let device = |number, device_type: &str, cu, backend: Option<&str>, ready| DeviceState {
        number,
        device_type: device_type.into(),
        model: None,
        control_units: vec![cu],
        paths: vec![0x00],
        attached: true,
        not_attached: None,
        backend: backend.map(Into::into),
        ready: Some(ready),
        lu: None,
        session: None,
        medium: None,
        starts: Some(0),
        channel_set: None,
    };
    let console = device(0x009, "3215", 0x001, Some("integrated"), true);
    let reader = device(0x00C, "2540R", 0x000, None, false);
    assert_eq!(
        run.given(OrderKind::Devices { device: None }),
        ReplyKind::Devices(vec![console.clone(), reader.clone()])
    );
    assert_eq!(
        run.given(OrderKind::Devices {
            device: Some(0x009)
        }),
        ReplyKind::Devices(vec![console])
    );
    run.done(OrderKind::Deck {
        device: 0x00C,
        file: "prog.txt".into(),
        binary: false,
        eof: true,
    });
    let ReplyKind::Devices(after) = run.given(OrderKind::Devices {
        device: Some(0x00C),
    }) else {
        panic!("no devices");
    };
    let [after] = after.as_slice() else {
        panic!("not one device: {after:?}");
    };
    assert_eq!(after.ready, Some(true));
    let medium = after.medium.as_ref().expect("the deck");
    assert!(medium.file.ends_with("prog.txt"), "{medium:?}");
    assert_eq!(
        (medium.binary, medium.eof, medium.read_only),
        (Some(false), Some(true), None)
    );
    run.refused(OrderKind::Devices {
        device: Some(0x123),
    });
    for device in [0x009, 0x123] {
        let text = run.refused(OrderKind::Faults { device });
        assert!(!text.is_empty());
    }
    run.power_off();
}

/// Each order, and its refusals.
pub fn orders<B: Bed>(bed: &mut B) {
    let mut run = Run::new(bed.cpc(Program::Hello));
    run.load();
    run.looping();
    // Refused: a CPU the CPC does not have; an alter while a CPU runs; a
    // length of nothing or above 64K; a drive that is none.
    for kind in [
        OrderKind::Start { cpu: Some(9) },
        OrderKind::Stop { cpu: Some(9) },
        OrderKind::Restart { cpu: 9 },
        OrderKind::Interrupt { cpu: 9 },
        OrderKind::CheckStop { cpu: 9 },
        OrderKind::StoreStatus { cpu: 9 },
        OrderKind::Display(Shown::Cpus { cpu: Some(9) }),
        OrderKind::Display(Shown::Storage {
            space: Space::Absolute,
            address: 0,
            length: 0,
            cpu: 0,
        }),
        OrderKind::Display(Shown::Storage {
            space: Space::Absolute,
            address: 0,
            length: 0x10001,
            cpu: 0,
        }),
        OrderKind::Display(Shown::Keys {
            address: 0,
            length: 0,
        }),
        OrderKind::Alter {
            space: Space::Absolute,
            address: ALTERED,
            bytes: vec![1],
            cpu: 0,
        },
        OrderKind::Alter {
            space: Space::Absolute,
            address: ALTERED,
            bytes: Vec::new(),
            cpu: 0,
        },
        OrderKind::AlterKeys {
            address: ALTERED,
            keys: vec![0x10],
        },
        OrderKind::Answer {
            cpu: 9,
            id: 1,
            code: 0,
            response: Vec::new(),
        },
        OrderKind::Unmount { device: 0xFFF },
        OrderKind::Mount {
            device: 0xFFF,
            file: "x".into(),
            options: vec!["ro".into()],
        },
        OrderKind::Deck {
            device: 0xFFF,
            file: "no-such-file".into(),
            binary: false,
            eof: true,
        },
    ] {
        run.refused(kind);
    }
    // Store status needs the stopped state.
    run.refused(OrderKind::StoreStatus { cpu: 0 });
    // What it shows.
    match run.given(OrderKind::Display(Shown::Storage {
        space: Space::Absolute,
        address: 0,
        length: 16,
        cpu: 0,
    })) {
        ReplyKind::Storage { lines, ended } => {
            assert_eq!(ended, None);
            assert_eq!(lines.len(), 1);
            assert_eq!((lines[0].address, lines[0].absolute), (0, 0));
            assert!(lines[0].bytes.is_some());
        }
        other => panic!("display storage: {other:?}"),
    }
    // One order shows as much as the SE API's displayStorage asks, in one
    // pause of the CPUs (D229 step 3b).
    match run.given(OrderKind::Display(Shown::Storage {
        space: Space::Absolute,
        address: 0,
        length: 0x10000,
        cpu: 0,
    })) {
        ReplyKind::Storage { lines, ended } => {
            assert_eq!(ended, None);
            assert_eq!(lines.len(), 0x1000);
        }
        other => panic!("display storage: {other:?}"),
    }
    match run.given(OrderKind::Display(Shown::Keys {
        address: 0,
        length: 0x1000,
    })) {
        ReplyKind::Keys(keys) => {
            assert_eq!(keys.len(), 2);
            assert!(keys.iter().all(|k| k.key.is_some()));
        }
        other => panic!("display key: {other:?}"),
    }
    match run.given(OrderKind::Display(Shown::Cpus { cpu: None })) {
        ReplyKind::Cpus(cpus) => {
            assert_eq!(cpus.len(), 2);
            assert_eq!(cpus[0].state, State::Operating);
            assert_eq!(address(&cpus[0].psw), LOOP);
            assert_eq!(cpus[1].state, State::Stopped);
        }
        other => panic!("display cpu: {other:?}"),
    }
    // The stop key of every CPU; then alter and store status.
    let m = run.done(OrderKind::Stop { cpu: None });
    assert_eq!(m.len(), 1);
    run.wait_for("CPU 0 stopped by the operator", |e| {
        matches!(
            e,
            Event::Cpu {
                cpu: 0,
                report: Report::Ended(Ended::Stopped {
                    by: StoppedBy::Operator,
                    psw: None,
                    step: None
                })
            }
        )
    });
    let cpus = run.status();
    assert_eq!(cpus[0].stopped_by, Some(StoppedBy::Operator), "{cpus:?}");
    assert_eq!(
        (cpus[0].rate, cpus[0].test, cpus[0].pending),
        (Rate::Process, false, false)
    );
    match run.given(OrderKind::Alter {
        space: Space::Absolute,
        address: ALTERED,
        bytes: vec![0xC1, 0xC2, 0xC3],
        cpu: 0,
    }) {
        ReplyKind::Altered(pieces) => {
            assert_eq!(pieces.len(), 1);
            assert_eq!((pieces[0].address, pieces[0].count), (ALTERED, 3));
        }
        other => panic!("alter: {other:?}"),
    }
    match run.given(OrderKind::Display(Shown::Storage {
        space: Space::Real,
        address: ALTERED,
        length: 3,
        cpu: 1,
    })) {
        ReplyKind::Storage { lines, .. } => {
            let bytes = lines[0].bytes.expect("in storage");
            assert_eq!(bytes[..3], [0xC1, 0xC2, 0xC3]);
        }
        other => panic!("display storage: {other:?}"),
    }
    // Two blocks' keys, from the block that holds the address.
    match run.given(OrderKind::AlterKeys {
        address: ALTERED + 1,
        keys: vec![0x36, 0x48],
    }) {
        ReplyKind::Keys(keys) => {
            let first = u64::from(ALTERED) & !2047;
            let line = |address, key| KeyLine {
                address,
                key: Some(key),
            };
            assert_eq!(keys, [line(first, 0x36), line(first + 2048, 0x48)]);
        }
        other => panic!("alter key: {other:?}"),
    }
    assert_eq!(run.done(OrderKind::StoreStatus { cpu: 0 }).len(), 1);
    // The keys, as a CPU order of one CPU each.
    run.done(OrderKind::Start { cpu: Some(0) });
    run.wait_for("CPU 0 running", |e| {
        matches!(
            e,
            Event::Cpu {
                cpu: 0,
                report: Report::Running
            }
        )
    });
    run.done(OrderKind::Interrupt { cpu: 0 });
    run.done(OrderKind::Restart { cpu: 1 });
    run.done(OrderKind::CheckStop { cpu: 1 });
    run.wait_for("CPU 1 in the check-stop state", |e| {
        matches!(
            e,
            Event::Cpu {
                cpu: 1,
                report: Report::Ended(Ended::CheckStop)
            }
        )
    });
    // The start key is not effective in the check-stop state (D118).
    run.refused(OrderKind::Start { cpu: Some(1) });
    // The integrated console, a dump, a system reset.
    run.done(OrderKind::Console {
        text: "SUITE".into(),
    });
    run.done(OrderKind::Cancel);
    let m = run.done(OrderKind::Dump {
        file: "suite.dump".into(),
    });
    assert!(m[0].text.starts_with("dump to suite.dump"), "{m:?}");
    let m = run.done(OrderKind::Reset { clear: false });
    assert!(!m.is_empty());
    let cpus = run.status();
    assert!(cpus.iter().all(|c| c.state == State::Stopped), "{cpus:?}");
    run.power_off();
}

/// A line the program printed before an order is an
/// event before the order's reply; the program has printed it once its
/// CPU loops.
pub fn console_before_reply<B: Bed>(bed: &mut B) {
    let mut run = Run::new(bed.cpc(Program::Hello));
    run.load();
    run.looping();
    let before = run.taken();
    let printed = |e: &Event| {
        matches!(e, Event::Console { output: ConsoleOutput::Printed { text, typed: false }, .. }
            if text.contains(HELLO))
    };
    assert!(
        run.seen.iter().any(printed),
        "the line is no event before the status' reply: {before:?}"
    );
    let m = run.done(OrderKind::Stop { cpu: Some(0) });
    assert_eq!(m.len(), 1);
    run.wait_for("CPU 0 stopped", |e| {
        matches!(
            e,
            Event::Cpu {
                cpu: 0,
                report: Report::Ended(Ended::Stopped { .. })
            }
        )
    });
    run.power_off();
}

/// Note 5: a DIAGNOSE X'008' whose command reads its own CPU; the CPU
/// answers while it waits for the answer, so the order is not refused.
pub fn diagnose<B: Bed>(bed: &mut B) {
    let mut run = Run::new(bed.cpc(Program::Diagnose));
    run.load();
    let Event::Diagnose {
        cpu,
        id,
        text,
        buffer,
    } = run.wait_for("DIAGNOSE X'008'", |e| matches!(e, Event::Diagnose { .. }))
    else {
        unreachable!()
    };
    assert_eq!(cpu, 0);
    assert!(!text.is_empty() && buffer.is_some());
    match run.given(OrderKind::Display(Shown::Cpus { cpu: Some(0) })) {
        ReplyKind::Cpus(cpus) => assert_eq!(cpus.len(), 1),
        other => panic!("display cpu: {other:?}"),
    }
    let messages = run.done(OrderKind::Answer {
        cpu,
        id,
        code: 0,
        response: Vec::new(),
    });
    assert!(messages.is_empty());
    let ended = run.wait_for("the disabled wait", |e| {
        matches!(
            e,
            Event::Cpu {
                cpu: 0,
                report: Report::Ended(_)
            }
        )
    });
    match ended {
        Event::Cpu {
            report: Report::Ended(Ended::DisabledWait { psw }),
            ..
        } => assert_eq!(address(&psw), WAIT),
        other => panic!("CPU 0: {other:?}"),
    }
    run.power_off();
}

/// D220 A2 with CPU 0 held: a CPU order replies after [`BOUND`] with CPU
/// 0 pending, and CPU 0 reports its part later as [`Event::Late`] (note
/// 9), after its stop's end; an order that reads the CPUs is refused, and
/// every CPU goes on (note 7). An alter of registers that a CPU held is
/// late with is refused, and the CPU drops it (D244).
pub fn bound<B: Bed>(bed: &mut B) {
    let mut run = Run::new(bed.cpc(Program::Hello));
    run.load();
    run.looping();
    let held = bed.hold(&run.cpc, 0);
    let since = Instant::now();
    let (stop, reply) = run.order(OrderKind::Stop { cpu: Some(0) });
    let took = since.elapsed();
    match reply.map(|r| r.kind) {
        Ok(ReplyKind::Done { pending, .. }) => assert_eq!(pending, [0]),
        other => panic!("stop with CPU 0 held: {other:?}"),
    }
    assert!(took >= BOUND && took < BOUND * 3, "the stop took {took:?}");
    let text = run.refused(OrderKind::Display(Shown::Cpus { cpu: None }));
    assert!(text.contains("CPU 0"), "{text}");
    run.refused(OrderKind::Status);
    // CPU 1 paused for the display, and went on after it was refused.
    run.done(OrderKind::Stop { cpu: Some(1) });
    assert!(
        !run.taken().iter().any(|e| matches!(e, Event::Late { .. })),
        "a Late event while CPU 0 is held"
    );
    drop(held);
    // What the part did comes before the part is done, so that whoever
    // waits for the part has its effect (D224 step 2).
    run.wait_for("CPU 0 stopped", |e| {
        matches!(
            e,
            Event::Cpu {
                cpu: 0,
                report: Report::Ended(Ended::Stopped { .. })
            }
        )
    });
    assert!(
        !run.seen.iter().any(|e| matches!(e, Event::Late { .. })),
        "the late stop done before CPU 0 stopped: {:?}",
        run.seen
    );
    run.wait_for("CPU 0's late stop", |e| {
        *e == Event::Late {
            order: stop,
            cpu: 0,
        }
    });
    let cpus = run.status();
    assert_eq!(cpus[0].state, State::Stopped);
    // Its part done, it is no longer pending.
    assert!(!cpus[0].pending, "{cpus:?}");
    assert_eq!(cpus[0].stopped_by, Some(StoppedBy::Operator));
    // An alter of registers that a CPU is late with is dropped, not done
    // late (D244): refused, it altered nothing.
    let gpr = run.cpu(1).gpr;
    let held = bed.hold(&run.cpc, 1);
    let text = run.refused(OrderKind::AlterRegisters {
        cpu: 1,
        set: RegisterSet::Gpr,
        first: 0,
        values: vec![u64::from(gpr[0] ^ 1)],
    });
    assert!(text.contains("CPU 1"), "{text}");
    drop(held);
    assert_eq!(run.cpu(1).gpr, gpr);
    run.power_off();
}

/// A system reset while a DIAGNOSE X'008' waits for its answer; the CPU
/// carries out its part while it waits, and the reset forgets the
/// request: an answer after it changes nothing.
pub fn reset_while_diagnose<B: Bed>(bed: &mut B) {
    let mut run = Run::new(bed.cpc(Program::Diagnose));
    run.load();
    let Event::Diagnose { cpu, id, .. } =
        run.wait_for("DIAGNOSE X'008'", |e| matches!(e, Event::Diagnose { .. }))
    else {
        unreachable!()
    };
    let m = run.done(OrderKind::Reset { clear: false });
    assert!(!m.is_empty());
    let cpus = run.status();
    assert_eq!(cpus[0].state, State::Stopped, "{cpus:?}");
    run.done(OrderKind::Answer {
        cpu,
        id,
        code: 0,
        response: Vec::new(),
    });
    let cpus = run.status();
    assert_eq!(cpus[0].state, State::Stopped, "{cpus:?}");
    run.power_off();
}

/// The address compares and the rate control (D218): a trace compare at
/// the loop gives entries and lights the test indicator; a stop compare
/// says so (a message) before CPU 0's stop, which is the compare's; at
/// the instruction step a start runs one instruction and
/// the stop has the PSW; the refusals.
pub fn compares<B: Bed>(bed: &mut B) {
    let mut run = Run::new(bed.cpc(Program::Hello));
    let at_loop = |action| Compare {
        kind: Reference::Instruction,
        address: LOOP,
        space: CompareSpace::Logical,
        action,
        cpu: None,
    };
    for kind in [
        OrderKind::SetCompare(Compare {
            cpu: Some(9),
            ..at_loop(CompareAction::Stop)
        }),
        OrderKind::SetCompare(Compare {
            kind: Reference::Io,
            ..at_loop(CompareAction::Stop)
        }),
        OrderKind::ClearCompare { number: Some(3) },
        OrderKind::Rate {
            cpu: Some(9),
            rate: Rate::Step,
        },
    ] {
        run.refused(kind);
    }
    assert_eq!(
        run.given(OrderKind::Compares),
        ReplyKind::Compares(Vec::new())
    );
    run.load();
    run.looping();
    match run.given(OrderKind::SetCompare(at_loop(CompareAction::Trace))) {
        ReplyKind::Compares(set) => {
            assert_eq!(set.len(), 1);
            assert_eq!(
                (set[0].number, set[0].compare),
                (1, at_loop(CompareAction::Trace))
            );
        }
        other => panic!("set compare: {other:?}"),
    }
    let until = Instant::now() + LONG;
    let entries = loop {
        match run.given(OrderKind::Trace { last: 3 }) {
            ReplyKind::Trace(e) if e.len() == 3 => break e,
            ReplyKind::Trace(_) => {}
            other => panic!("trace: {other:?}"),
        }
        assert!(Instant::now() < until, "no trace of the loop");
        std::thread::sleep(Duration::from_millis(20));
    };
    for e in &entries {
        assert_eq!(
            (e.compare, e.source, e.kind, e.address),
            (1, Source::Cpu(0), ReferenceKind::Instruction, LOOP),
            "{entries:?}"
        );
        assert!(e.psw.is_some() && e.gpr.is_some());
    }
    assert!(entries.windows(2).all(|w| w[0].sequence < w[1].sequence));
    assert!(run.status()[0].test);
    match run.given(OrderKind::Compares) {
        ReplyKind::Compares(set) => assert!(set[0].hits >= 3, "{set:?}"),
        other => panic!("compares: {other:?}"),
    }
    run.done(OrderKind::ClearCompare { number: None });
    // A stop compare: its hit, then its message (FE0236I), then CPU 0's
    // stop, the compare's, in that order (D242).
    run.given(OrderKind::SetCompare(at_loop(CompareAction::Stop)));
    run.wait_for("CPU 0 stopped by the compare", |e| {
        matches!(
            e,
            Event::Cpu {
                cpu: 0,
                report: Report::Ended(_)
            }
        )
    });
    let n = run.seen.len();
    assert!(
        matches!(
            &run.seen[n - 3..],
            [
                Event::CompareHit(_),
                Event::Message(Message { number: 236, .. }),
                Event::Cpu {
                    cpu: 0,
                    report: Report::Ended(Ended::Stopped {
                        by: StoppedBy::Compare,
                        ..
                    })
                }
            ]
        ),
        "{:?}",
        run.seen
    );
    match &run.seen[n - 3] {
        Event::CompareHit(hit) => {
            assert_eq!(
                (hit.compare, hit.source, hit.kind, hit.address, hit.space),
                (
                    1,
                    Source::Cpu(0),
                    ReferenceKind::Instruction,
                    LOOP,
                    Some(CompareSpace::Logical)
                ),
                "{hit:?}"
            );
            assert_eq!(hit.psw.map(|p| address(&p)), Some(LOOP), "{hit:?}");
            assert!(hit.at_stop.is_some(), "{hit:?}");
            // The compare stops the CPU of the reference alone.
            assert_eq!(hit.stopped, vec![0], "{hit:?}");
        }
        other => panic!("the hit: {other:?}"),
    }
    // The compare's stop ends no step.
    assert_eq!(run.status()[0].step, None);
    run.done(OrderKind::ClearCompare { number: None });
    // The instruction step: a start without an address starts CPU 0,
    // which the compare stopped, for one instruction.
    run.done(OrderKind::Rate {
        cpu: Some(0),
        rate: Rate::Step,
    });
    assert_eq!(run.status()[0].rate, Rate::Step);
    run.done(OrderKind::Start { cpu: None });
    let stepped = run.wait_for("CPU 0 stopped after a step", |e| {
        matches!(
            e,
            Event::Cpu {
                cpu: 0,
                report: Report::Ended(Ended::Stopped {
                    by: StoppedBy::Step,
                    ..
                })
            }
        )
    });
    match stepped {
        Event::Cpu {
            report:
                Report::Ended(Ended::Stopped {
                    psw: Some(psw),
                    step: Some(step),
                    ..
                }),
            ..
        } => {
            assert_eq!(address(&psw), LOOP);
            // With what it executed (D263), which the status has as well.
            let at: Vec<u32> = step.executed.iter().map(|i| i.address).collect();
            assert_eq!(at, [LOOP], "{step:?}");
            assert_eq!((step.none, step.before.len()), (None, 0), "{step:?}");
            assert_eq!(run.status()[0].step.as_ref(), Some(&step));
        }
        other => panic!("the step: {other:?}"),
    }
    run.done(OrderKind::Rate {
        cpu: None,
        rate: Rate::Process,
    });
    run.done(OrderKind::Start { cpu: None });
    run.looping();
    run.power_off();
}

/// The alter of registers (D244, version 4), on the stopped CPU 1 while
/// CPU 0 runs: refused for a CPU that is not stopped and for what the
/// values ask, with nothing altered; done, the reply is the CPU's state
/// after it, the prefix masked to bits 8-19 and a PSW that is not valid
/// stored as given.
pub fn alter_registers<B: Bed>(bed: &mut B) {
    let mut run = Run::new(bed.cpc(Program::Hello));
    run.load();
    run.looping();
    let alter = |cpu, set, first, values: &[u64]| OrderKind::AlterRegisters {
        cpu,
        set,
        first,
        values: values.to_vec(),
    };
    let before = run.cpu(1);
    // A CPU the CPC does not have; one that is not stopped.
    run.refused(alter(9, RegisterSet::Gpr, 0, &[1]));
    let text = run.refused(alter(0, RegisterSet::Gpr, 0, &[1]));
    assert!(text.contains("not stopped"), "{text}");
    // What the values ask: refused with nothing altered. The CPC has 1M
    // of storage, and the floating-point registers of S/370.
    for kind in [
        alter(1, RegisterSet::Gpr, 16, &[1]),
        alter(1, RegisterSet::Gpr, 15, &[1, 2]),
        alter(1, RegisterSet::Fpr, 1, &[1]),
        alter(1, RegisterSet::Psw, 0, &[]),
        alter(1, RegisterSet::Cr, 0, &[1 << 32]),
        alter(1, RegisterSet::Prefix, 0, &[0x0010_0000]),
    ] {
        let text = run.refused(kind);
        assert!(text.ends_with("nothing altered"), "{text}");
    }
    let registers = |c: &CpuState| (c.psw, c.gpr, c.cr, c.fpr, c.prefix, c.cpu_timer);
    assert_eq!(registers(&run.cpu(1)), registers(&before));
    // Done: the state after it.
    let after = run.altered(alter(1, RegisterSet::Gpr, 14, &[0xE, 0xF]));
    assert_eq!((after.address, after.gpr[14], after.gpr[15]), (1, 0xE, 0xF));
    assert_eq!(after.gpr[..14], before.gpr[..14]);
    let after = run.altered(alter(1, RegisterSet::Fpr, 4, &[0x4110_0000_0000_0000, 1]));
    assert_eq!(after.fpr[2..], [0x4110_0000_0000_0000, 1]);
    let after = run.altered(alter(1, RegisterSet::Prefix, 0, &[0xFF00_2FFF]));
    assert_eq!(after.prefix, 0x2000);
    run.altered(alter(1, RegisterSet::Prefix, 0, &[0]));
    let invalid = 0x0008_0000_8000_2000;
    let after = run.altered(alter(1, RegisterSet::Psw, 0, &[invalid]));
    assert_eq!(after.psw, u64::to_be_bytes(invalid));
    assert_eq!(after.state, State::Stopped);
    // CPU 0 still runs.
    assert_eq!(run.cpu(0).state, State::Operating);
    run.power_off();
}

/// The counters (D249). Before the load no CPU was busy and no channel
/// program was started. Then CPU 0, which loops, is busy for most of the
/// host's time, as long as the CPU runs, and CPU 1, stopped, for none of
/// it; the program's START I/O to the console is the one channel program
/// started, at X'009' (the bed loads from a list, which starts none).
pub fn counters<B: Bed>(bed: &mut B) {
    /// Between the two statuses.
    const APART: Duration = Duration::from_millis(200);
    /// What CPU 0 may be busy beyond the host's time between them: the
    /// slice that ran at the first, which counts at its end.
    const SLACK: Duration = Duration::from_millis(50);
    let mut run = Run::new(bed.cpc(Program::Hello));
    assert_eq!(run.counters().0, [0, 0]);
    assert_eq!(run.counters().2, 0);
    assert_eq!((run.starts(0x009), run.starts(0x00C)), (Some(0), Some(0)));
    run.load();
    run.looping();
    let (before, host_before, starts) = run.counters();
    std::thread::sleep(APART);
    let (after, host_after, starts_after) = run.counters();
    assert_eq!((starts, starts_after), (1, 1));
    assert_eq!((run.starts(0x009), run.starts(0x00C)), (Some(1), Some(0)));
    assert_eq!((before[1], after[1]), (0, 0), "CPU 1 is stopped");
    let host = host_after - host_before;
    let busy = after[0] - before[0];
    assert!(host >= APART.as_nanos() as u64, "the host's {host} ns");
    assert!(
        busy > host / 4 && busy <= host + SLACK.as_nanos() as u64,
        "CPU 0 busy {busy} ns of the host's {host} ns"
    );
    run.power_off();
}
