//! The service element of `ferrite run` (D224 step 2): it gives the CPC
//! its orders through the control interface ([`InProcess`]) and shows
//! what the CPC reports, the events, in their order.
//!
//! The events come into the service element's own inputs, with the lines
//! of the operator and of the scripts, the interrupts and the ends of the
//! shell commands: the "cpc" thread sends each before the reply of the
//! order it came before, so that when an order returns,
//! what happened before it waits in these inputs. [`Se`] takes them then:
//! the CPUs' states, the pending parts and the CPC's messages at once, so
//! that what follows the order sees them; the rest (the lines, a DIAGNOSE
//! X'008', a CPU's late part of this order) waits for the loop, in its
//! order. What the events taken then show, the stop a `stop` caused, the
//! console's output, comes after the command's own message, as it comes
//! for what the CPC reports after the reply: a command's message, then
//! what its order did ([`Se::flush`]).
//!
//! A CPU order replies within [`ferrite_control::BOUND`]; a CPU that has
//! not done its part by then is pending until its [`Event::Late`]
//! (FE0319I, FE0320I). Meanwhile the lines of standard input and of the
//! scripts wait (D224 (i')): they are written for a machine that has done
//! what was said before them. A line typed in the window, Ctrl-C and the
//! signals go on. The CPU reports what its part did, a stop's end, before
//! the part's [`Event::Late`]: it is shown after FE0320I, as what an
//! order did after the command's message, and before the lines that
//! waited.
//!
//! Under `ferrite run --api` the SE of crates/se-server gives the CPC
//! orders too ([`crate::api`], D229 step 3e): the orders of both are
//! numbered by one counter, so that neither takes the other's late part
//! for its own; a power-off through the API ends the run.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, Sender};
use std::sync::{Arc, PoisonError};

use ferrite_command::ended::reason;
use ferrite_command::wait;
use ferrite_control::{
    ConsoleOutput, Cpc, DeviceState, Ended, Event, Order, OrderKind, ReplyKind, Report, State,
    StoppedBy,
};
use ferrite_cpc::{Hold, Input};

use crate::api::Off;
use crate::console::{LoadOrder, Orders};
use crate::ending;
use crate::inprocess::InProcess;
use crate::message::{Message, number};
use crate::screen::Screen;

/// The state of `device` as the CPC has it, by an order of the number
/// next in `orders`.
fn look(cpc: &InProcess, orders: &AtomicU64, device: u16) -> Result<DeviceState, String> {
    let id = orders.fetch_add(1, Ordering::SeqCst);
    let kind = OrderKind::Devices {
        device: Some(device),
    };
    match cpc.order(Order::new(id, kind)).map(|r| r.kind) {
        Ok(ReplyKind::Devices(mut one)) if one.len() == 1 => Ok(one.remove(0)),
        Ok(_) => Err(format!(
            "the load waits for device {device:03X}: the CPC's reply does not say how it is"
        )),
        Err(refused) => Err(format!("the load waits for a client: {}", refused.text)),
    }
}

/// The state for the window's status line: of the CPU, or of each CPU.
pub fn state_line(states: &[&str]) -> String {
    match states {
        [one] => (*one).to_string(),
        _ => states
            .iter()
            .enumerate()
            .map(|(cpu, state)| format!("CPU{cpu:X} {state}"))
            .collect::<Vec<_>>()
            .join(", "),
    }
}

/// CPU addresses for a message: `CPU 0`, `CPU 0, 1`.
fn named(cpus: &[u16]) -> String {
    let names: Vec<String> = cpus.iter().map(|c| format!("{c:X}")).collect();
    format!("CPU {}", names.join(", "))
}

/// What an event shows the operator.
enum Shown {
    /// A message.
    Message(Message),
    /// What a console printed, or its PROCEED light.
    Console(u16, ConsoleOutput),
}

/// The load at power-on while it waits for a client (`load_waits_for`).
/// The loop alone has it and takes it once: for the client, for a `load`,
/// or because something else was done with the CPUs.
struct Waiting {
    /// The device.
    device: u16,
    /// The load.
    order: LoadOrder,
    /// Tells the thread that looks at the device to end.
    _over: Over,
}

/// Set when the wait is no more, at the run's end too, so that the thread
/// that looks at the device does not hold the CPC.
struct Over(Arc<AtomicBool>);

impl Drop for Over {
    fn drop(&mut self) {
        self.0.store(true, Ordering::SeqCst);
    }
}

/// The service element of `ferrite run`.
pub struct Se {
    cpc: Arc<InProcess>,
    cpus: u16,
    /// Its inputs, the CPC's events among them.
    inputs: Receiver<Input>,
    screen: Screen,
    /// What was taken from `inputs` while an order waited for its reply,
    /// and the lines held that go on: the loop's next inputs, in order.
    deferred: VecDeque<Input>,
    /// The lines held while a CPU has a part of an order pending.
    held: VecDeque<Input>,
    /// The parts of orders not done yet: the order's id, the CPU.
    pending: Vec<(u64, u16)>,
    /// By CPU address, the ends a CPU with a part pending reported: what
    /// its part did, which the CPU reports before it says the part is
    /// done; shown after that part's FE0320I.
    parted: Vec<Vec<Message>>,
    /// Messages for after the command's own: FE0319I.
    after: Vec<Message>,
    /// What the events taken after an order's reply show, for after the
    /// command's own message and [`Se::after`].
    during: Vec<Shown>,
    /// The events taken now are an order's ([`Se::drain`]): what they
    /// show waits for [`Se::flush`].
    deferring: bool,
    /// The next order's id, shared with the SE of `ferrite run --api`.
    orders: Arc<AtomicU64>,
    /// Set once the SE of `ferrite run --api` has powered the CPC off.
    off: Off,
    /// Whether each CPU runs, by CPU address.
    running: Vec<bool>,
    /// The CPUs' states for the operator.
    states: Vec<&'static str>,
    /// The last message of each CPU's end, not shown again until a
    /// command lets it run again.
    last: Vec<Option<Message>>,
    /// The last CPU that ended met an instruction not implemented yet.
    failed: bool,
    /// Whether a system was loaded (D62).
    loaded: bool,
    /// The CPUs' test indicators (D218 Q8), for the status line.
    test: Vec<bool>,
    /// The status line is to be shown anew.
    dirty: bool,
    /// Commands may still come from standard input.
    console_open: bool,
    /// The load at power-on that waits for a client.
    waiting: Option<Waiting>,
}

impl Se {
    /// The service element of the CPC `cpc` of `cpus` CPUs, whose events
    /// come to `inputs`, showing on `screen`.
    pub fn new(cpc: Arc<InProcess>, cpus: u16, inputs: Receiver<Input>, screen: Screen) -> Self {
        let n = usize::from(cpus);
        Self {
            cpc,
            cpus,
            inputs,
            screen,
            deferred: VecDeque::new(),
            held: VecDeque::new(),
            pending: Vec::new(),
            parted: vec![Vec::new(); n],
            after: Vec::new(),
            during: Vec::new(),
            deferring: false,
            orders: Arc::new(AtomicU64::new(1)),
            off: Off::default(),
            running: vec![false; n],
            states: vec!["stopped"; n],
            last: vec![None; n],
            failed: false,
            loaded: false,
            test: vec![false; n],
            dirty: true,
            console_open: true,
            waiting: None,
        }
    }

    /// The load `order` at power-on waits for a client on `device`, where
    /// the TN3270 server listens on `at`: [`Input::Arrived`] comes to
    /// `inputs` once one is connected. Gives the order back where one is
    /// already; an error where none can come. An order of the SE API since
    /// the power-on ends the wait too ([`InProcess::operated`]).
    pub fn wait_for_client(
        &mut self,
        device: u16,
        order: LoadOrder,
        at: Option<&str>,
        inputs: Sender<Input>,
    ) -> Result<Option<LoadOrder>, String> {
        let state = look(&self.cpc, &self.orders, device)?;
        if wait::arrived(&state)? {
            return Ok(Some(order));
        }
        self.screen.message(wait::waits(
            &state,
            &order.name,
            at,
            "`load` loads at once, `quit` ends the run",
        ));
        let over = Arc::new(AtomicBool::new(false));
        let (cpc, orders, ended) = (
            Arc::clone(&self.cpc),
            Arc::clone(&self.orders),
            Arc::clone(&over),
        );
        std::thread::Builder::new()
            .name("load-waits".into())
            .spawn(move || {
                while !ended.load(Ordering::SeqCst) {
                    // The loop is told at once, not with its next input:
                    // of an order ([`Se::end_wait_if_overtaken`]), and of
                    // a client or no reply ([`Se::arrived`]).
                    let tell = cpc.operated(false).is_some()
                        || look(&cpc, &orders, device).and_then(|s| wait::arrived(&s)) != Ok(false);
                    // It goes on until the loop has ended the wait: the
                    // client may be gone before the loop looks.
                    if tell && inputs.send(Input::Arrived).is_err() {
                        return;
                    }
                    std::thread::sleep(wait::LOOK);
                }
            })
            .map_err(|e| format!("the thread that waits for a client: {e}"))?;
        self.waiting = Some(Waiting {
            device,
            order,
            _over: Over(over),
        });
        self.dirty = true;
        Ok(None)
    }

    /// Ends the wait of the load at power-on, if it waits, and says `why`
    /// (FE0242I): its load, which is not done by the wait any more.
    pub fn end_wait(&mut self, why: &str) -> Option<LoadOrder> {
        let w = self.waiting.take()?;
        self.dirty = true;
        self.screen.message(wait::ended(w.device, why));
        Some(w.order)
    }

    /// The client has come ([`Input::Arrived`]): the load, if it still
    /// waits. None where the CPC no longer says how the device is, as one
    /// powered off does not: then no load comes any more.
    pub fn arrived(&mut self) -> Option<LoadOrder> {
        let device = self.waiting.as_ref()?.device;
        match look(&self.cpc, &self.orders, device).and_then(|s| wait::arrived(&s)) {
            // An order of the SE API since the loop took its input.
            Ok(true) if self.cpc.operated(false).is_some() => {
                self.end_wait_if_overtaken();
                None
            }
            Ok(true) => self.end_wait("one is connected, the load begins"),
            // It has gone again: the next one is waited for.
            Ok(false) => None,
            Err(why) => {
                self.end_wait(&why);
                None
            }
        }
    }

    /// Ends the wait of the load at power-on where the CPUs were started or
    /// reset since, at the prompt or through the SE of `ferrite run --api`:
    /// the load would take the system away that somebody works with.
    pub fn end_wait_if_overtaken(&mut self) {
        if let Some(why) = self.cpc.operated(true) {
            self.end_wait(&format!("{why}; `load` loads"));
        }
    }

    /// The counter of the orders, the next one's, for the SE of `ferrite
    /// run --api` (D229 step 3e).
    pub fn orders(&self) -> Arc<AtomicU64> {
        Arc::clone(&self.orders)
    }

    /// What the SE of `ferrite run --api` sets when it has powered the CPC
    /// off (D229 step 3e).
    pub fn off(&self) -> Off {
        Arc::clone(&self.off)
    }

    /// Whether the SE of `ferrite run --api` has powered the CPC off.
    fn powered_off(&self) -> bool {
        self.off
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .is_some()
    }

    /// What the SE of `ferrite run --api` reported of its power-off, if it
    /// powered the CPC off: its messages shown, whether a medium could not
    /// take its changes.
    fn powered_off_by_se(&mut self) -> Option<bool> {
        let off = self
            .off
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take()?;
        for m in off.messages {
            self.screen.message(m);
        }
        Some(off.failed)
    }

    /// The next order's id.
    fn next_id(&self) -> u64 {
        self.orders.fetch_add(1, Ordering::SeqCst)
    }

    /// Takes what the CPC has reported so far, as after an order: the
    /// power-on reset's notes and where the CPC listens, at the start.
    pub fn settle(&mut self) {
        self.drain(None, false);
    }

    /// Holds the CPU at `cpu` until the [`Hold`] is dropped (D224 Q9; for
    /// tests, `FERRITE_TEST_HOLD`).
    pub fn hold(&self, cpu: u16) -> Hold {
        self.cpc.hold(cpu)
    }

    /// The CPC is loaded: a system may be up (D183).
    pub fn loaded(&mut self) {
        if !self.loaded {
            self.loaded = true;
            self.dirty = true;
        }
    }

    /// Whether the last CPU that ended met an instruction not implemented
    /// yet: the run then ends with failure.
    pub fn failed(&self) -> bool {
        self.failed
    }

    /// A command may have changed a test indicator (D218 Q8).
    pub fn touch(&mut self) {
        self.dirty = true;
    }

    /// Shows what comes after the command's own message: FE0319I, then
    /// what the events taken with its orders show.
    pub fn flush(&mut self) {
        for m in std::mem::take(&mut self.after) {
            self.screen.message(m);
        }
        for shown in std::mem::take(&mut self.during) {
            self.display(shown);
        }
    }

    /// Shows `shown`, or keeps it for [`Se::flush`] while an order's
    /// events are taken.
    fn show(&mut self, shown: Shown) {
        if self.deferring {
            self.during.push(shown);
        } else {
            self.display(shown);
        }
    }

    fn display(&self, shown: Shown) {
        match shown {
            Shown::Message(m) => self.screen.message(m),
            Shown::Console(_, ConsoleOutput::Printed { text, typed }) => {
                self.screen.printed(text, typed);
            }
            Shown::Console(device, ConsoleOutput::Proceed(on)) => self.screen.proceed(device, on),
            Shown::Console(device, ConsoleOutput::Alarm) => self.screen.message(Message::info(
                number::ALARM,
                format!("{device:03X}: audible alarm"),
            )),
            // The operator at the prompt sees the lines typed ahead as
            // FE0502I and FE0510I say them.
            Shown::Console(_, ConsoleOutput::TypedAhead(_)) => {}
        }
    }

    /// The loop's next input; `None` once no command can come and no CPU
    /// runs: standard input has closed, no load waits for a client, and
    /// every CPU has reported that it no longer runs. `None` too once the
    /// SE of `ferrite run --api` has powered the CPC off (FE0811I, D229
    /// step 3e). The status line is shown anew first, if it changed. While
    /// a CPU has a part of an order pending, the lines of standard input
    /// and of the scripts are held (D224 (i')).
    pub fn take(&mut self) -> Option<Input> {
        loop {
            self.refresh();
            if !self.console_open && self.waiting.is_none() && self.running.iter().all(|r| !r) {
                return None;
            }
            if self.powered_off() {
                self.screen.message(Message::info(
                    ferrite_se_server::number::POWERED_OFF,
                    "the SE powered the CPC off (SE API): the run ends",
                ));
                return None;
            }
            let input = match self.deferred.pop_front() {
                Some(input) => input,
                None => self.inputs.recv().ok()?,
            };
            // The SE's power-off wakes the loop with an input of its own.
            if self.powered_off() {
                continue;
            }
            let holds = match &input {
                Input::Typed(_) => !self.screen.is_window(),
                Input::Operator(_) | Input::ConsoleClosed | Input::Script { .. } => true,
                _ => false,
            };
            if holds && !self.pending.is_empty() {
                self.held.push_back(input);
                continue;
            }
            if matches!(input, Input::ConsoleClosed) {
                self.console_open = false;
                continue;
            }
            return Some(input);
        }
    }

    /// Shows the status line anew if it changed, with the CPUs' test
    /// indicators as the CPC has them; those stay as they were while a
    /// CPU has a part pending, so that the line does not wait for it.
    fn refresh(&mut self) {
        if !self.dirty {
            return;
        }
        if self.screen.is_window()
            && self.pending.is_empty()
            && let Ok(ReplyKind::Status { cpus, .. }) = self.give(OrderKind::Status, false)
        {
            self.test = cpus.iter().map(|c| c.test).collect();
        }
        self.dirty = false;
        let marked: Vec<String> = self
            .states
            .iter()
            .zip(&self.test)
            .map(|(state, &test)| {
                if test {
                    format!("{state} (test)")
                } else {
                    (*state).to_string()
                }
            })
            .collect();
        let marked: Vec<&str> = marked.iter().map(String::as_str).collect();
        let line = if self.loaded {
            state_line(&marked)
        } else if let Some(w) = &self.waiting {
            format!(
                "load waits for a client on {:03X}; {}",
                w.device,
                state_line(&marked)
            )
        } else {
            format!("not loaded; {}", state_line(&marked))
        };
        self.screen.state(&line);
    }

    /// Whether a system is up (D183), and its CPUs' state for the
    /// operator: loaded, and a CPU runs or one is held stopped (by the
    /// operator, a compare, the instruction step or a load and stop), as
    /// the CPC says ([`OrderKind::Status`]). If it does not say within
    /// the bound, the system counts as up.
    pub fn up(&mut self) -> Option<String> {
        if !self.loaded {
            return None;
        }
        let held: Vec<bool> = match self.give(OrderKind::Status, false) {
            Ok(ReplyKind::Status { cpus, .. }) => cpus
                .iter()
                .map(|c| c.state == State::Stopped && c.stopped_by.is_some_and(StoppedBy::held))
                .collect(),
            _ => vec![true],
        };
        ending::up(self.loaded, &self.running, &held).then(|| state_line(&self.states))
    }

    /// [`Se::up`] at the end of the run (D266): none if the SE of `ferrite
    /// run --api` has powered the CPC off, which somebody ordered. A CPC
    /// that it powers off meanwhile refuses to say its state and counts as
    /// up; so `settle`, which waits for the end of the SE's job, comes
    /// before the look at who powered it off.
    pub fn still_up(&mut self, settle: impl FnOnce()) -> Option<String> {
        let state = self.up()?;
        settle();
        (!self.powered_off()).then_some(state)
    }

    /// An event of the CPC, as the operator sees it. A DIAGNOSE X'008' is
    /// the loop's ([`crate::service::Service::diagnose`]).
    pub fn event(&mut self, event: Event) {
        match event {
            Event::Cpu { cpu, report } => self.cpu(cpu, report),
            Event::Late { order, cpu } => {
                let before = self.pending.len();
                self.pending.retain(|&p| p != (order, cpu));
                if self.pending.len() == before {
                    return;
                }
                let text = if self.pending.is_empty() {
                    format!(
                        "{} answered: its part of the order is done; the commands that waited go on",
                        named(&[cpu])
                    )
                } else {
                    format!("{} answered: its part of the order is done", named(&[cpu]))
                };
                self.show(Shown::Message(Message::info(number::ANSWERED, text)));
                // What the part did, as after a command's message what
                // its order did; before the lines held go on.
                for m in std::mem::take(&mut self.parted[usize::from(cpu)]) {
                    self.show(Shown::Message(m));
                }
                if self.pending.is_empty() {
                    // The lines held come before those still to come.
                    while let Some(input) = self.held.pop_back() {
                        self.deferred.push_front(input);
                    }
                }
            }
            Event::Console { device, output } => self.show(Shown::Console(device, output)),
            Event::Message(m) => self.show(Shown::Message(m)),
            // Its message, FE0236I or FE0237I, which follows, is what the
            // operator sees (D242 Q8).
            Event::CompareHit(_) => {}
            Event::Diagnose { .. } => self.deferred.push_back(Input::Control(event)),
        }
    }

    /// What became of a CPU: why it no longer runs, once until a command
    /// lets it run again; a stop by a compare has had its message, FE0236I
    /// or FE0237I, which says so (D218 Q5).
    fn cpu(&mut self, cpu: u16, report: Report) {
        let k = usize::from(cpu);
        self.dirty = true;
        let ended = match report {
            Report::Running => {
                self.running[k] = true;
                self.states[k] = "operating";
                self.last[k] = None;
                return;
            }
            Report::Ended(ended) => ended,
        };
        self.running[k] = false;
        let (m, state) = reason(&ended, cpu, self.cpus);
        self.states[k] = state;
        let compared = matches!(
            ended,
            Ended::Stopped {
                by: StoppedBy::Compare,
                ..
            }
        );
        // The end of a step is news also where it left all as it was, as a
        // step in a disabled wait does; without a command between them where
        // another CPU's SIGNAL PROCESSOR started this one.
        let stepped = matches!(ended, Ended::Stopped { step: Some(_), .. });
        if !compared && (stepped || self.last[k].as_ref() != Some(&m)) {
            if self.pending.iter().any(|&(_, c)| c == cpu) {
                self.parted[k].push(m.clone());
            } else {
                self.show(Shown::Message(m.clone()));
            }
        }
        self.last[k] = Some(m);
        self.failed = matches!(ended, Ended::Unimplemented(_));
    }

    /// Takes what waits in the inputs after the reply of the order `id`:
    /// the events at once, but a DIAGNOSE X'008' and the order's own late
    /// parts, which wait for the loop with the other inputs. What the
    /// events show waits for [`Se::flush`] if `deferring`: after a
    /// command's message.
    fn drain(&mut self, id: Option<u64>, deferring: bool) {
        self.deferring = deferring;
        while let Ok(input) = self.inputs.try_recv() {
            match input {
                Input::Control(Event::Late { order, .. }) if Some(order) == id => {
                    self.deferred.push_back(input);
                }
                Input::Control(event) => self.event(event),
                other => self.deferred.push_back(other),
            }
        }
        self.deferring = false;
    }

    /// Gives the CPC the order `kind` ([`Orders::order`]); what the events
    /// taken after its reply show waits for [`Se::flush`] if `deferring`,
    /// for an order of a command, and is shown at once otherwise.
    fn give(&mut self, kind: OrderKind, deferring: bool) -> Result<ReplyKind, String> {
        if matches!(
            kind,
            OrderKind::Start { .. }
                | OrderKind::Restart { .. }
                | OrderKind::Interrupt { .. }
                | OrderKind::Load { .. }
                | OrderKind::Reset { .. }
        ) {
            self.last.fill(None);
            self.failed = false;
        }
        // Loaded, CPU 0 runs, unless the load stops it (D179); it reports
        // when it no longer runs.
        let before = matches!(kind, OrderKind::Load { stop: false, .. })
            .then(|| (self.running[0], self.states[0]));
        if before.is_some() {
            self.running[0] = true;
            self.states[0] = "operating";
            self.dirty = true;
        }
        let id = self.next_id();
        let reply = self.cpc.order(Order::new(id, kind));
        self.drain(Some(id), deferring);
        match reply {
            Ok(reply) => {
                if let ReplyKind::Done { pending, .. } = &reply.kind
                    && !pending.is_empty()
                {
                    self.pending.extend(pending.iter().map(|&cpu| (id, cpu)));
                    self.after.push(Message::info(
                        number::PENDING,
                        format!(
                            "{} did not answer within {} s: it does its part of the order when it answers (FE0320I); the commands of standard input and of scripts wait until then",
                            named(pending),
                            ferrite_control::BOUND.as_secs()
                        ),
                    ));
                }
                Ok(reply.kind)
            }
            Err(refused) => {
                // Refused before it touched the CPUs: CPU 0 is as before. A
                // load that failed has reset it, and its end was reported.
                if let Some(before) = before
                    && self.last[0].is_none()
                {
                    (self.running[0], self.states[0]) = before;
                }
                Err(refused.text)
            }
        }
    }

    /// Powers the CPC off: the CPUs end, the devices write, drain and
    /// close their media, telling `closed` each disk image closed (D183);
    /// whether a medium could not take its changes.
    /// What the CPC reports after the end of the loop is not shown, the
    /// CPUs' ends by the power-off among it.
    ///
    /// The SE of `ferrite run --api` may have powered it off already: then
    /// what that power-off reported.
    pub fn power_off(&mut self, closed: crate::inprocess::Closed) -> bool {
        self.waiting = None;
        if let Some(failed) = self.powered_off_by_se() {
            return failed;
        }
        self.cpc.on_closed(closed);
        let id = self.next_id();
        let reply = self.cpc.order(Order::new(id, OrderKind::PowerOff));
        // The loop takes no input any more: what the devices told up to the
        // reply is shown here, as the deck that a card punch sent at the end.
        // The CPUs' ends are the end of the run itself.
        while let Ok(input) = self.inputs.try_recv() {
            if let Input::Control(Event::Message(m)) = input {
                self.screen.message(m);
            }
        }
        // The SE's power off came first.
        if reply.is_err()
            && let Some(failed) = self.powered_off_by_se()
        {
            return failed;
        }
        match reply {
            Ok(r) => match r.kind {
                ReplyKind::PoweredOff { messages, failed } => {
                    for m in messages {
                        self.screen.message(m);
                    }
                    failed
                }
                _ => false,
            },
            Err(e) => {
                self.screen.message(Message::error(number::COMMAND, e.text));
                true
            }
        }
    }
}

impl Orders for Se {
    fn cpus(&self) -> u16 {
        self.cpus
    }

    /// Gives the CPC the order: before one that lets a CPU run again, the
    /// end of its run is reported again even if it ends as before; after
    /// the reply, what the CPC reported before it (`Se::drain`), whose
    /// display waits for the command's message ([`Se::flush`]); the CPUs
    /// it left pending (FE0319I).
    fn order(&mut self, kind: OrderKind) -> Result<ReplyKind, String> {
        self.give(kind, true)
    }
}
