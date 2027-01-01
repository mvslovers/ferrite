//! The CPC's control interface in process (D224): a CPC
//! powered on, served on a thread of its own, the "cpc" thread, which
//! takes the service element's orders ([`Cpc::order`]) in its turn with
//! the machine's other inputs, and hands what the CPC reports by itself
//! out as [`Event`]s. `ferrite run` is its service element (step 2).
//!
//! The orders are the commands of `ferrite run` as the CPC carries them
//! out ([`carry_out`]: [`crate::orders`], [`crate::inspect`],
//! [`crate::compare`]). An order waits for a CPU within
//! [`ferrite_control::BOUND`] (D220 A2, D224 Q8); a load and a system reset
//! wait until they are done (D220 A2 bounds the CPU orders only). The
//! library's tests carry the same orders out on their own thread, without
//! the bound ([`Direct`]).
//!
//! The order of what the service element sees: after an
//! order, the inputs that wait are taken, and their events sent, before
//! its reply; the integrated console's output comes through the
//! machine's inputs (D224 Q4, note 4), so that a line the program printed
//! before an order is an event before the order's reply.
//!
//! The TN3270 sessions and the listeners of the lines and socket readers
//! put their inputs on the machine's queue (step 2): a session reads and
//! writes on threads of its own, and the cpc thread only updates its
//! display and hands the records out by channel, so that a client that
//! does not read holds no order. What a CPU reports is read here before a
//! later order: the stops by address compares (D218 Q5), each said before
//! the stop of the CPUs it stopped; the PSW at the instruction-step
//! position (Q6); the dump at a disabled wait (D63).

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicU64;
use std::sync::mpsc::{self, Receiver, Sender, SyncSender};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::Instant;

use ferrite_arch_s370::compare::Source;
use ferrite_arch_s370::{Answer, Psw, RateControl};
use ferrite_control::{
    BOUND, Backend as ConsoleBackend, ConsoleState, Cpc, DeviceState, Ended, Event, FaultArea,
    FaultKind, FaultPlace, FaultRecord, FaultState, LoadFrom, MediumState, Order, OrderKind,
    Refused, Reply, ReplyKind, Report, Shown, StoppedBy, VERSION,
};
use ferrite_cpc::{Hold, Input, Request};
use ferrite_devices::dasd::faults as medium_faults;
use ferrite_host::listen::{self, Listeners};
use ferrite_host::server::serve;
use ferrite_se::config::{Backend, CpcDirectory, LoadProfile};
use ferrite_system::stamp;

use crate::console::Orders;
use crate::message::{Message, number};
use crate::orders::{self, Wait};
use crate::socket_punch::Endpoint;
use crate::socket_reader::serve_reader;
use crate::{
    Faultable, Medium, PoweredOn, SlotChoice, cancel_at_console, compare, deck_goes_on,
    device_message, fault, fault_numbered, inspect, not_installed, offload, offload_numbered,
    place_deck, power_off, power_on_reset_with, type_at_console, usage_standing,
};

/// Where the events go, in their order.
pub type Sink = Box<dyn Fn(Event) + Send>;

/// Told the I/O address of each disk whose image the end of the run has
/// closed (D183).
pub type Closed = Box<dyn Fn(u16) + Send>;

/// What a service element in the same process has of the CPC besides its
/// control interface.
pub struct Up {
    /// The disk images the run writes, by I/O address, with their files
    /// (D183): what the end closes.
    pub written: BTreeMap<u16, PathBuf>,
    /// The steps run, as they grow (the window's rate).
    pub progress: Arc<AtomicU64>,
    /// The address the TN3270 server listens on, as bound.
    pub tn3270: Option<String>,
}

/// What the "cpc" thread is given to do.
enum Job {
    /// An order, and where its reply goes.
    Order(Order, SyncSender<Result<Reply, Refused>>),
    /// Hold a CPU, for the tests of the bound ([`InProcess::hold`]).
    Hold(u16, SyncSender<Hold>),
}

/// A CPC under the control of a service element in the same process.
pub struct InProcess {
    jobs: Sender<Job>,
    /// The machine's inputs: an order waits ([`Input::Order`]).
    wake: Sender<Input>,
    thread: Option<JoinHandle<()>>,
    /// Told what the power-off closes.
    closed: Arc<Mutex<Option<Closed>>>,
    /// The number of CPUs.
    cpus: u16,
    /// What was last done with the CPUs ([`InProcess::operated`]).
    operated: Operated,
}

/// What an order last did with the CPUs.
type Operated = Arc<Mutex<Option<&'static str>>>;

impl InProcess {
    /// Powers on the CPC of the CPC directory `dir` by the reset profile
    /// `reset` ([`InProcess::power_on_to`]); the events, handed out
    /// once, end after the power-off.
    pub fn power_on(dir: CpcDirectory, reset: &str) -> Result<(Self, Receiver<Event>), String> {
        let (events, received) = mpsc::channel();
        let (cpc, _) = Self::power_on_to(
            dir,
            reset,
            &SlotChoice::default(),
            Box::new(move |e| {
                let _ = events.send(e);
            }),
        )?;
        Ok((cpc, received))
    }

    /// Powers on the CPC of the CPC directory `dir` by the reset profile
    /// `reset`, with the IOCDS that `iocds` chooses ([`power_on_reset_with`]),
    /// on the "cpc" thread, which
    /// serves it from then on; the events go to `sink` on that thread, the
    /// power-on reset's notes first, then where the TN3270 sessions, the
    /// socket readers and the lines are taken (`listen`). The integrated
    /// console's output becomes events.
    pub fn power_on_to(
        dir: CpcDirectory,
        reset: &str,
        iocds: &SlotChoice,
        sink: Sink,
    ) -> Result<(Self, Up), String> {
        // The bases of its drives, hashed in full where their stamps do
        // not vouch for them, on the caller's thread, never the CPC's nor
        // a CPU's (D246 L1): the power-on reset then compares their stamps
        // only. A base found changed, or not checked, is the power-on
        // reset's to refuse (FE0819E); a directory whose drives cannot be
        // read, its to say.
        if let Ok(checked) = stamp::check_cpc(&dir, false, &|| false, &mut |m| {
            sink(Event::Message(m));
        }) {
            for c in checked {
                if let Ok(stamp::Verified::Hashed) = c.result {
                    sink(Event::Message(c.message()));
                }
            }
        }
        let (jobs, taken) = mpsc::channel();
        let (ready, is_ready) = mpsc::sync_channel(1);
        let closed: Arc<Mutex<Option<Closed>>> = Arc::default();
        let told = Arc::clone(&closed);
        let operated = Operated::default();
        let noting = Arc::clone(&operated);
        let reset = reset.to_string();
        let iocds = iocds.clone();
        let thread = thread::Builder::new()
            .name("cpc".into())
            .spawn(move || {
                let (reports, inputs) = mpsc::channel();
                let mut on = match power_on_reset_with(&dir, &reset, &iocds, reports.clone()) {
                    Ok(on) => on,
                    Err(e) => {
                        let _ = ready.send(Err(e));
                        return;
                    }
                };
                if let Some(c) = &on.console {
                    let (device, to) = (c.device, reports.clone());
                    c.set_sink(Box::new(move |output| {
                        let _ = to.send(Input::Control(Event::Console { device, output }));
                    }));
                }
                for n in &on.notes {
                    sink(Event::Message(n.clone()));
                }
                match listen(&on, &dir, &reports, &|m| sink(Event::Message(m))) {
                    Ok(tn3270) => on.tn3270 = Some(tn3270),
                    Err(e) => {
                        let _ = ready.send(Err(e));
                        return;
                    }
                }
                let up = Up {
                    written: on.written.clone(),
                    progress: Arc::clone(&on.machine.progress),
                    tn3270: on.tn3270.clone(),
                };
                let cpus = on.machine.cpus();
                let _ = ready.send(Ok((reports.clone(), up, cpus)));
                let cpus = usize::from(cpus);
                Serving {
                    on,
                    dir,
                    reports,
                    sink,
                    noted: BTreeSet::new(),
                    pending: vec![0; cpus],
                    closed: told,
                    operated: noting,
                }
                .serve(&inputs, &taken);
            })
            .map_err(|e| format!("the cpc thread: {e}"))?;
        let (wake, up, cpus) = match is_ready.recv() {
            Ok(Ok(ready)) => ready,
            Ok(Err(e)) => {
                let _ = thread.join();
                return Err(e);
            }
            Err(_) => {
                let _ = thread.join();
                return Err("the cpc thread ended at the power-on reset".into());
            }
        };
        Ok((
            Self {
                jobs,
                wake,
                thread: Some(thread),
                closed,
                cpus,
                operated,
            },
            up,
        ))
    }

    /// The number of CPUs.
    pub fn cpus(&self) -> u16 {
        self.cpus
    }

    /// That a start or a restart started a CPU, or that a reset or a load
    /// that failed reset the system, whoever gave the order: the last one,
    /// until it is taken with `take`. It is there before the order's reply, and before what comes to the
    /// machine after the order.
    pub fn operated(&self, take: bool) -> Option<&'static str> {
        let mut operated = self.operated.lock().unwrap();
        if take { operated.take() } else { *operated }
    }

    /// Tells `closed` the I/O address of each disk whose image the
    /// power-off closes (D183).
    pub fn on_closed(&self, closed: Closed) {
        *self.closed.lock().unwrap() = Some(closed);
    }

    /// Holds the CPU at `cpu` on its thread until the [`Hold`] is dropped:
    /// it carries out neither instructions nor orders meanwhile. For the
    /// tests of the bound (D224 Q9, `FERRITE_TEST_HOLD`).
    pub fn hold(&self, cpu: u16) -> Hold {
        let (tx, rx) = mpsc::sync_channel(1);
        self.jobs
            .send(Job::Hold(cpu, tx))
            .expect("the cpc thread runs");
        let _ = self.wake.send(Input::Order);
        rx.recv().expect("the cpc thread runs")
    }
}

impl Cpc for InProcess {
    fn order(&self, order: Order) -> Result<Reply, Refused> {
        let id = order.id;
        let off = || Refused {
            id,
            text: "the CPC is powered off".into(),
        };
        let (tx, rx) = mpsc::sync_channel(1);
        self.jobs.send(Job::Order(order, tx)).map_err(|_| off())?;
        let _ = self.wake.send(Input::Order);
        rx.recv().map_err(|_| off())?
    }
}

impl Drop for InProcess {
    /// Powers the CPC off if the service element has not.
    fn drop(&mut self) {
        let _ = self.order(Order::new(0, OrderKind::PowerOff));
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

/// Starts the listeners on the machine's inputs `reports`: the TN3270
/// sessions, the socket readers, the 2703's telnet and BSC lines; says
/// where each is taken, and the networks of the CTCI devices. The address
/// the TN3270 server bound (D241 Q4). Fails when a port cannot be bound,
/// after what was said before.
fn listen(
    on: &PoweredOn,
    dir: &CpcDirectory,
    reports: &Sender<Input>,
    say: &dyn Fn(Message),
) -> Result<String, String> {
    let t = &dir.cpc.tn3270;
    let beside = |what: &str, l: &Listeners| {
        if let Some(why) = &l.refused {
            say(Message::warning(
                number::NOT_ON_IPV6,
                format!(
                    "{what}: not on {why}; it is on {} alone, and a client that connects to \
                     localhost may reach another program",
                    l.at
                ),
            ));
        }
    };
    let listeners = listen::listen(&t.bind, t.port).map_err(|e| format!("TN3270 port {e}"))?;
    // The port the system chose for port 0; for `localhost` 127.0.0.1's
    // address is the one told to the SE.
    let tn3270 = listeners.all[0]
        .local_addr()
        .map_or_else(|_| listeners.at.clone(), |a| a.to_string());
    let at = if listeners.all.len() > 1 {
        &listeners.at
    } else {
        &tn3270
    };
    let displays: Vec<String> = on
        .registry
        .entries()
        .iter()
        .map(|e| e.name.clone())
        .collect();
    let menu = on
        .registry
        .menu
        .as_ref()
        .map_or(String::new(), |m| format!(", session menu {m}"));
    // The 3215s and 1052s for line-mode telnet clients (D163).
    let consoles: Vec<String> = on
        .registry
        .consoles
        .iter()
        .map(|c| c.name.clone())
        .collect();
    let consoles = if consoles.is_empty() {
        String::new()
    } else {
        format!(", consoles for telnet {}", consoles.join(" "))
    };
    say(Message::info(
        number::UP,
        format!(
            "CPC {} up; TN3270 on {at}{menu}, devices {}",
            dir.cpc.name,
            if displays.is_empty() {
                "none".into()
            } else {
                displays.join(" ")
            }
        ) + &consoles,
    ));
    beside("the TN3270 server", &listeners);
    if let Some(c) = &on.console {
        say(Message::info(
            number::INTEGRATED,
            format!(
                "integrated console {:03X}: lines that begin with / go to it",
                c.device
            ),
        ));
    }
    for listener in listeners.all {
        serve(listener, Arc::clone(&on.sessions), reports.clone());
    }
    for r in &on.socket_readers {
        let Some(Medium::Reader(hopper)) = on.media.get(&r.device) else {
            continue;
        };
        let listeners = listen::listen(&r.bind, r.port)
            .map_err(|e| format!("device {:03X}: socket reader port {e}", r.device))?;
        say(Message::info(
            number::SOCKET_READER,
            format!(
                "card reader {:03X} takes decks on {}",
                r.device, listeners.at
            ),
        ));
        beside(&format!("card reader {:03X}", r.device), &listeners);
        serve_reader(listeners.all, r, Arc::clone(hopper), reports.clone());
    }
    for p in &on.socket_punches {
        let what = format!("card punch {:03X}", p.device);
        let listeners = match &p.endpoint {
            Endpoint::Connect(address) => {
                say(Message::info(
                    number::SOCKET_PUNCH,
                    format!("{what} sends its decks to {address}"),
                ));
                Vec::new()
            }
            Endpoint::Listen(bind, port) => {
                let listeners = listen::listen(bind, *port)
                    .map_err(|e| format!("device {:03X}: socket punch port {e}", p.device))?;
                say(Message::info(
                    number::SOCKET_PUNCH,
                    format!("{what} sends its decks to clients of {}", listeners.at),
                ));
                beside(&what, &listeners);
                listeners.all
            }
        };
        let stopped = on.machine.configuration().all_stopped();
        p.serve(listeners, stopped, reports.clone());
    }
    for group in &on.telnet_lines {
        let devices: Vec<String> = group
            .lines
            .iter()
            .map(|(n, _, _)| format!("{n:03X}"))
            .collect();
        let listeners = listen::listen(&group.bind, group.port).map_err(|e| {
            format!(
                "device{} {}: telnet-line port {e}",
                if devices.len() == 1 { "" } else { "s" },
                devices.join(", ")
            )
        })?;
        say(Message::info(
            number::LINES,
            format!(
                "2703 lines {} take calls by telnet on {}",
                devices.join(", "),
                listeners.at
            ),
        ));
        beside(&format!("2703 lines {}", devices.join(", ")), &listeners);
        let what = format!("2703 lines {} on {}", devices.join(", "), listeners.at);
        let tell = crate::port_teller(what, reports.clone());
        for listener in listeners.all {
            group.serve(listener, tell.clone());
        }
    }
    for b in &on.bsc_lines {
        let listeners = match &b.listen {
            Some((bind, port)) => Some(
                listen::listen(bind, *port)
                    .map_err(|e| format!("device {:03X}: bsc-line port {e}", b.device))?,
            ),
            None => None,
        };
        let mut what = Vec::new();
        if let Some(l) = &listeners {
            what.push(format!("takes calls on {}", l.at));
        }
        if let Some(address) = &b.connect {
            what.push(format!("calls {address} while it has no call"));
        }
        if b.dial {
            what.push("makes the calls of its Dials".to_string());
        }
        say(Message::info(
            number::BSC_LINE,
            format!("2703 BSC line {:03X} {}", b.device, what.join(", ")),
        ));
        if let Some(l) = &listeners {
            beside(&format!("2703 BSC line {:03X}", b.device), l);
        }
        let at = listeners.as_ref().map_or("", |l| &l.at);
        let what = format!("2703 BSC line {:03X} on {at}", b.device);
        let tell = crate::port_teller(what, reports.clone());
        b.serve(listeners.map_or_else(Vec::new, |l| l.all), tell);
    }
    for n in &on.networks {
        say(Message::info(number::NETWORK, crate::network(n)));
        for r in &n.refused {
            say(Message::warning(
                number::NOT_FORWARDED,
                format!("network {}: {r}", n.name),
            ));
        }
    }
    Ok(tn3270)
}

/// The "cpc" thread's own.
struct Serving {
    on: PoweredOn,
    dir: CpcDirectory,
    reports: Sender<Input>,
    sink: Sink,
    /// The facilities not installed that a CPU has met, reported once.
    noted: BTreeSet<&'static str>,
    /// The parts of orders each CPU has not done yet, by CPU address.
    pending: Vec<u32>,
    closed: Arc<Mutex<Option<Closed>>>,
    operated: Operated,
}

impl Serving {
    /// Serves the machine until the CPC is powered off: then the events
    /// end, after the last one.
    fn serve(mut self, inputs: &Receiver<Input>, jobs: &Receiver<Job>) {
        let cpus = self.on.machine.cpus();
        let mut running = vec![false; usize::from(cpus)];
        while let Some(request) = self.on.machine.next(inputs, &running) {
            if !matches!(request, Request::Order) {
                self.report(request, &mut running);
                continue;
            }
            while let Ok(job) = jobs.try_recv() {
                match job {
                    Job::Hold(cpu, tx) => {
                        let _ = tx.send(self.on.machine.hold(cpu));
                    }
                    Job::Order(order, tx) => {
                        let off = matches!(order.kind, OrderKind::PowerOff);
                        let reply = self.carry_out(order);
                        // What happened before the reply comes before it.
                        while let Some(r) = self.on.machine.ready(inputs) {
                            if !matches!(r, Request::Order) {
                                self.report(r, &mut running);
                            }
                        }
                        let _ = tx.send(reply);
                        if off {
                            return;
                        }
                    }
                }
            }
        }
    }

    fn send(&self, event: Event) {
        (self.sink)(event);
    }

    fn message(&self, m: Message) {
        self.send(Event::Message(m));
    }

    /// What the machine reports by itself, as an event.
    fn report(&mut self, request: Request, running: &mut [bool]) {
        let request = match device_message(request) {
            Ok(m) => return self.message(m),
            Err(r) => r,
        };
        let cpus = self.on.machine.cpus();
        let event = match request {
            Request::Cpu { cpu, report } => return self.cpu(cpu, report, running),
            Request::NotInstalled { cpu, note } => {
                if !self.noted.insert(note.facility.id) {
                    return;
                }
                Event::Message(not_installed(cpu, cpus, &note))
            }
            Request::Diagnose { cpu, request } => Event::Diagnose {
                cpu,
                id: request.id,
                text: request.text,
                buffer: request.buffer,
            },
            // A deck from a socket: in the hopper, End of File pressed;
            // it has no file to show (D242 Q5).
            Request::Deck {
                device,
                cards,
                place,
            } => {
                self.on.mounted.remove(&device);
                let placed = place_deck(&mut self.on, device, cards, true);
                // The next deck may come, now that these cards are counted.
                drop(place);
                Event::Message(match placed {
                    Ok(m) => Message::info(number::DECK, m),
                    Err(e) => Message::error(number::DECK_FAILED, e),
                })
            }
            Request::Control(event) => {
                // A CPU has done a part it was late with.
                if let Event::Late { cpu, .. } = &event
                    && let Some(n) = self.pending.get_mut(usize::from(*cpu))
                {
                    *n = n.saturating_sub(1);
                }
                event
            }
            // The service element's own, which do not come here: this
            // queue is the CPC's.
            Request::Command(_)
            | Request::Typed(_)
            | Request::Script { .. }
            | Request::Interrupt(_)
            | Request::Shell { .. }
            | Request::Order => return,
            // Taken above.
            Request::Punched { .. }
            | Request::ClientSize { .. }
            | Request::Unattributed { .. }
            | Request::Unread { .. }
            | Request::DeckRefused { .. }
            | Request::Port { .. }
            | Request::Medium { .. }
            | Request::Packing { .. }
            | Request::Unsynced { .. }
            | Request::Notice { .. }
            | Request::Writes { .. }
            | Request::Display { .. }
            | Request::Unloaded { .. }
            | Request::Connection { .. } => return,
        };
        self.send(event);
    }

    /// What became of a CPU: before a stop, the stops by compares since
    /// the last, each with its message; a stop with who stopped the CPU,
    /// and at the instruction-step position its PSW and what it did in the
    /// step (D263); after a disabled
    /// wait, the dump of `dump_on_disabled_wait`.
    fn cpu(&mut self, cpu: u16, report: ferrite_cpc::Report, running: &mut [bool]) {
        let k = usize::from(cpu);
        let ended = match report {
            ferrite_cpc::Report::Running => {
                running[k] = true;
                return self.send(Event::Cpu {
                    cpu,
                    report: Report::Running,
                });
            }
            ferrite_cpc::Report::Ended(e) => e,
        };
        running[k] = false;
        self.compare_stops();
        let by = self.on.stopped_by[k].unwrap_or(StoppedBy::Program);
        let dump = matches!(ended, ferrite_cpc::Ended::DisabledWait(_));
        let ended = match ended {
            ferrite_cpc::Ended::Stopped => Ended::Stopped {
                by,
                psw: (self.on.machine.configuration().rate(cpu) == RateControl::InstructionStep)
                    .then(|| self.psw(cpu))
                    .flatten()
                    .map(|p| p.to_bytes()),
                step: None,
            },
            ferrite_cpc::Ended::Stepped(step) => Ended::Stopped {
                by,
                psw: Some(step.psw.to_bytes()),
                step: Some(Box::new(orders::step_record(&step))),
            },
            ferrite_cpc::Ended::DisabledWait(psw) => Ended::DisabledWait {
                psw: psw.to_bytes(),
            },
            ferrite_cpc::Ended::CheckStop => Ended::CheckStop,
            ferrite_cpc::Ended::Unimplemented(what) => Ended::Unimplemented(what),
        };
        self.send(Event::Cpu {
            cpu,
            report: Report::Ended(ended),
        });
        if dump && let Some(d) = &self.dir.cpc.diagnostics.dump_on_disabled_wait {
            // In `dumps/`, in the dumps directory (D247 Q6).
            let m = dump_at_wait(&self.on, &self.dir.resolve_dump(d), cpu);
            self.message(m);
        }
    }

    /// The PSW of the CPU at `cpu`, read on its thread; none if it does not
    /// answer within the bound.
    fn psw(&self, cpu: u16) -> Option<Psw> {
        self.on
            .machine
            .queue(cpu, |c, _| c.psw, || {})
            .within(Instant::now() + BOUND)
    }

    /// The stops by address compares since the last look (D218 Q5): each
    /// kept one's hit and then its message (FE0236I, FE0237I), before the
    /// CPU's stop (D242 Q8), and one message for those
    /// the configuration did not keep, which have no hit (N9). The CPUs
    /// they stopped are held as the compare's, so that `start` without an
    /// address starts them.
    fn compare_stops(&mut self) {
        let stops = self.on.machine.configuration().stops();
        for stop in &stops.kept {
            let at_stop = match stop.source {
                Source::Cpu(cpu) => self.psw(cpu),
                Source::Device { .. } => None,
            };
            let config = self.on.machine.configuration();
            let hit = compare::hit(config, stop, at_stop.as_ref());
            let m = compare::stop_message(config, stop, at_stop.as_ref());
            for &cpu in &hit.stopped {
                self.on.stopped_by[usize::from(cpu)] = Some(StoppedBy::Compare);
            }
            self.send(Event::CompareHit(hit));
            self.message(m);
        }
        if stops.dropped > 0 {
            self.message(compare::dropped_message(stops.dropped));
        }
    }

    /// Carries out an order, and keeps which CPUs it left pending.
    fn carry_out(&mut self, order: Order) -> Result<Reply, Refused> {
        let id = order.id;
        let mut kind = match order.kind {
            OrderKind::PowerOff => {
                let closed = self.closed.lock().unwrap().take();
                let mut messages = Vec::new();
                let up = deck_goes_on(&self.on);
                let failed = power_off(
                    &mut self.on.machine,
                    &self.on.nje_links,
                    &self.on.socket_punches,
                    up,
                    |m| messages.push(m),
                    |address| {
                        if let Some(c) = &closed {
                            c(address);
                        }
                    },
                );
                Ok(ReplyKind::PoweredOff { messages, failed })
            }
            kind => {
                let wait = Wait::within(id, self.reports.clone());
                // A load that succeeds ends the run's wait there: it is the
                // run's alone, as the SE of `ferrite run --api` refuses one
                // (`WITHIN_LOAD`). One that fails has reset the system all
                // the same, unless it was refused before.
                self.on.load_failed = false;
                let operates = match kind {
                    OrderKind::Start { .. } | OrderKind::Restart { .. } => {
                        Some("a CPU was started")
                    }
                    OrderKind::Reset { .. } => Some("the system was reset"),
                    _ => None,
                };
                let reply = carry_out(&mut self.on, &self.dir, &wait, kind);
                if reply.is_ok() && operates.is_some() {
                    *self.operated.lock().unwrap() = operates;
                }
                if self.on.load_failed {
                    *self.operated.lock().unwrap() = Some("a `load` reset the system and failed");
                }
                reply
            }
        };
        match &mut kind {
            Ok(ReplyKind::Done { pending, .. }) => {
                for &cpu in pending.iter() {
                    if let Some(n) = self.pending.get_mut(usize::from(cpu)) {
                        *n += 1;
                    }
                }
            }
            Ok(ReplyKind::Status { cpus, .. }) => {
                for c in cpus {
                    c.pending = self.pending.get(usize::from(c.cpu)).is_some_and(|n| *n > 0);
                }
            }
            _ => {}
        }
        kind.map(|kind| Reply { id, kind })
            .map_err(|text| Refused { id, text })
    }
}

/// A dump at a disabled wait of `cpu` (D63) into `directory`: the next
/// free `wait-NNN` there, its keys and states beside it; refused if a CPU
/// does not pause within the bound.
fn dump_at_wait(on: &PoweredOn, directory: &Path, cpu: u16) -> Message {
    let written = std::fs::create_dir_all(directory)
        .map_err(|e| e.to_string())
        .and_then(|()| {
            let path = (1..)
                .map(|n| directory.join(format!("wait-{n:03}")))
                .find(|p| !p.exists())
                .expect("a free name");
            on.machine
                .paused_within(BOUND, |cpus, mem| inspect::write_dump(cpus, mem, &path))
                .map_err(|late| orders::late_text(&late))?
                .map_err(|e| e.to_string())
                .map(|_| path)
        });
    match written {
        Ok(path) => Message::info(
            number::DUMP_AT_WAIT,
            format!(
                "CPU {cpu:X} disabled wait: dump to {} (.keys, .txt)",
                path.display()
            ),
        ),
        Err(e) => Message::error(
            number::DUMP_AT_WAIT_FAILED,
            format!(
                "CPU {cpu:X} disabled wait: no dump in {}: {e}",
                directory.display()
            ),
        ),
    }
}

/// Carries out the order `kind` on the CPC `on` of the CPC directory
/// `dir`, waiting for the CPUs as `wait` says: what it gives, or why it is
/// refused, as `ferrite run` says it. A power-off here closes the media
/// unnamed.
pub fn carry_out(
    on: &mut PoweredOn,
    dir: &CpcDirectory,
    wait: &Wait,
    kind: OrderKind,
) -> Result<ReplyKind, String> {
    let done = |d: orders::Done| ReplyKind::Done {
        messages: d.messages,
        pending: d.pending,
    };
    let one = |m: Message| ReplyKind::Done {
        messages: vec![m],
        pending: Vec::new(),
    };
    let some = |m: Option<Message>| ReplyKind::Done {
        messages: m.into_iter().collect(),
        pending: Vec::new(),
    };
    match kind {
        OrderKind::Hello { version } => {
            if version == VERSION {
                Ok(ReplyKind::Hello {
                    version: VERSION,
                    cpus: on.machine.cpus(),
                    console: on.console.as_ref().map(|c| c.device),
                    tn3270: on.tn3270.clone(),
                })
            } else {
                Err(format!(
                    "the service element speaks version {version} of the control interface, the CPC version {VERSION}"
                ))
            }
        }
        OrderKind::Status => {
            // The host's time after the CPUs were asked: none of their
            // busy times is from after it (D249).
            orders::status(on, wait).map(|(cpus, steps)| ReplyKind::Status {
                cpus,
                steps,
                host_ns: Some(on.machine.host_ns()),
                io_starts: Some(on.machine.io().io_starts()),
                highest: on.machine.highest(),
            })
        }
        OrderKind::Start { cpu } => orders::start(on, wait, cpu).map(done),
        OrderKind::Stop { cpu } => orders::stop(on, wait, cpu).map(done),
        OrderKind::Restart { cpu } => orders::restart(on, wait, cpu).map(done),
        OrderKind::CheckStop { cpu } => orders::check_stop(on, wait, cpu).map(done),
        OrderKind::Interrupt { cpu } => orders::interrupt(on, wait, cpu).map(done),
        // The usage counts a system reset keeps (D197, FE0231W).
        OrderKind::Reset { clear } => {
            let mut messages = vec![orders::reset(on, clear)];
            messages.extend(usage_standing(on));
            Ok(ReplyKind::Done {
                messages,
                pending: Vec::new(),
            })
        }
        OrderKind::Load { from, clear, stop } => {
            let (address, ldipl) = match from {
                LoadFrom::Device(n) => (Some(format!("{n:X}")), None),
                LoadFrom::List(file) => (None, Some(file)),
            };
            let profile = LoadProfile {
                description: None,
                address,
                ldipl,
                clear,
                stop,
                script: None,
            };
            orders::load(on, dir, &profile).map(|()| ReplyKind::Done {
                messages: usage_standing(on),
                pending: Vec::new(),
            })
        }
        OrderKind::Display(Shown::Storage {
            space,
            address,
            length,
            cpu,
        }) => inspect::storage(on, wait, space, address, length, cpu)
            .map(|(lines, ended)| ReplyKind::Storage { lines, ended }),
        OrderKind::Display(Shown::Keys { address, length }) => {
            inspect::keys(on, wait, address, length).map(ReplyKind::Keys)
        }
        OrderKind::Display(Shown::Cpus { cpu }) => {
            inspect::cpus(on, wait, cpu).map(ReplyKind::Cpus)
        }
        OrderKind::Alter {
            space,
            address,
            bytes,
            cpu,
        } => inspect::alter_storage(on, wait, space, address, &bytes, cpu).map(ReplyKind::Altered),
        OrderKind::AlterKeys { address, keys } => {
            inspect::alter_keys(on, wait, address, &keys).map(ReplyKind::Keys)
        }
        OrderKind::AlterRegisters {
            cpu,
            set,
            first,
            values,
        } => inspect::alter_registers(on, wait, cpu, set, first, values)
            .map(|state| ReplyKind::Cpus(vec![state])),
        OrderKind::StoreStatus { cpu } => inspect::store_status_of(on, wait, cpu).map(done),
        OrderKind::Dump { file } => inspect::dump_to(on, wait, dir, &file)
            .map(|text| one(Message::info(number::DUMP, text))),
        OrderKind::Mount {
            device,
            file,
            options,
        } => orders::mount_medium(on, dir, device, &file, &options).map(one),
        OrderKind::Unmount { device } => orders::unmount(on, device).map(one),
        OrderKind::Deck {
            device,
            file,
            binary,
            eof,
        } => orders::deck_file(on, dir, device, &file, binary, eof).map(one),
        OrderKind::Console { text } => type_at_console(on, &text).map(some),
        OrderKind::Cancel => cancel_at_console(on).map(some),
        OrderKind::Answer {
            cpu,
            id,
            code,
            response,
        } => orders::answer(on, wait, cpu, id, Answer { code, response }).map(|pending| {
            ReplyKind::Done {
                messages: Vec::new(),
                pending,
            }
        }),
        OrderKind::Offload { device, by_number } => Ok(one(if by_number {
            offload_numbered(on, device)
        } else {
            offload(on, device)
        })),
        OrderKind::Fault {
            device,
            operands,
            by_number,
        } => {
            let words: Vec<&str> = operands.iter().map(String::as_str).collect();
            Ok(one(if by_number {
                fault_numbered(on, device, &words)
            } else {
                fault(on, device, &words)
            }))
        }
        OrderKind::SetCompare(c) => compare::set(on, wait, c).map(|c| ReplyKind::Compares(vec![c])),
        OrderKind::ClearCompare { number: n } => {
            compare::clear(on, n).map(|text| one(Message::info(number::COMPARE, text)))
        }
        OrderKind::Compares => Ok(ReplyKind::Compares(compare::compares(on))),
        OrderKind::Rate { cpu, rate } => {
            compare::set_rate(on, cpu, rate).map(|text| one(Message::info(number::RATE, text)))
        }
        OrderKind::Trace { last } => Ok(ReplyKind::Trace(compare::trace(on, last))),
        OrderKind::Consoles => Ok(ReplyKind::Consoles(consoles(on))),
        OrderKind::Devices { device } => devices(on, dir, device).map(ReplyKind::Devices),
        OrderKind::Faults { device } => faults(on, device).map(ReplyKind::Faults),
        OrderKind::PowerOff => {
            let mut messages = Vec::new();
            let up = deck_goes_on(on);
            let failed = power_off(
                &mut on.machine,
                &on.nje_links,
                &on.socket_punches,
                up,
                |m| messages.push(m),
                |_| {},
            );
            Ok(ReplyKind::PoweredOff { messages, failed })
        }
    }
}

/// The CPC's consoles by device number: the integrated console and the
/// 3215s and 1052s for telnet clients, each with its keyboard (D241 Q3).
fn consoles(on: &PoweredOn) -> Vec<ConsoleState> {
    let device_type = |n: u16| {
        on.iocds
            .devices
            .iter()
            .find(|d| d.number == n)
            .map_or_else(String::new, |d| d.unit.clone())
    };
    let mut all: Vec<ConsoleState> = on
        .console
        .iter()
        .map(|c| {
            let unit = c.unit.lock().unwrap();
            ConsoleState {
                device: c.device,
                device_type: device_type(c.device),
                backend: ConsoleBackend::Integrated,
                read_waiting: unit.proceed(),
                typed_ahead: u16::try_from(unit.typed_ahead()).unwrap_or(u16::MAX),
                connected: None,
            }
        })
        .collect();
    all.extend(on.registry.consoles.iter().map(|c| {
        let (read_waiting, typed_ahead) = c.keyboard();
        ConsoleState {
            device: c.device,
            device_type: device_type(c.device),
            backend: ConsoleBackend::Telnet,
            read_waiting,
            typed_ahead: u16::try_from(typed_ahead).unwrap_or(u16::MAX),
            connected: Some(c.in_use()),
        }
    }));
    all.sort_by_key(|c| c.device);
    all
}

/// The devices of the IOCDS in use, or the one numbered `device` (D242
/// Q5): what the IOCDS says of each, its backend of `emio.toml`, whether
/// the power-on reset attached it, and its state, with the channel
/// programs started on it at its I/O addresses (D249). Each device's
/// lock is taken alone, and none waits for a CPU.
fn devices(
    on: &PoweredOn,
    dir: &CpcDirectory,
    device: Option<u16>,
) -> Result<Vec<DeviceState>, String> {
    let chosen: Vec<_> = on
        .iocds
        .devices
        .iter()
        .filter(|d| device.is_none_or(|n| d.number == n))
        .collect();
    if let Some(n) = device
        && chosen.is_empty()
    {
        return Err(format!("device {n:03X} is not in the IOCDS"));
    }
    let backends = dir.emio.devices().unwrap_or_default();
    let displays = on.sessions.lock().unwrap().entries().to_vec();
    let mut all: Vec<DeviceState> = chosen
        .into_iter()
        .map(|d| {
            let n = d.number;
            let not_attached = on.unattached.get(&n).cloned();
            let attached = not_attached.is_none();
            let backend = backends.get(&n);
            let mut state = DeviceState {
                number: n,
                device_type: d.unit.clone(),
                model: d.model.clone(),
                control_units: d.control_units.clone(),
                paths: on.iocds.chpids_of(d),
                attached,
                not_attached,
                backend: backend.map(Backend::name),
                ready: None,
                lu: None,
                session: None,
                medium: None,
                starts: None,
                channel_set: (attached && d.set != 0).then_some(d.set),
            };
            if !attached {
                return state;
            }
            // At its address and its alternate ones (D211).
            let io = on.machine.io();
            let set = u16::from(d.set);
            state.starts = Some(
                d.address
                    .into_iter()
                    .chain(d.alternates.iter().copied())
                    .filter_map(|a| io.starts(set, a))
                    .sum(),
            );
            let shown = || on.mounted.get(&n).cloned();
            state.ready = Some(true);
            if let Some(medium) = on.media.get(&n) {
                let ready = match medium {
                    Medium::Tape(t) => t.lock().unwrap().mounted(),
                    Medium::Reader(r) => r.lock().unwrap().has_cards(),
                };
                state.ready = Some(ready);
                state.medium = ready.then(shown).flatten();
            } else if let Some(e) = displays.iter().find(|e| e.device == n) {
                // A session has the display from its negotiation on, and the
                // display is ready once its client has answered the query.
                let connected = on.machine.connected(n);
                state.ready = Some(connected.unwrap_or_else(|| e.in_use()));
                state.lu = Some(e.name.clone());
                state.session = e.client().map(str::to_owned);
            } else if let Some(c) = on.registry.consoles.iter().find(|c| c.device == n) {
                state.ready = Some(c.in_use());
                state.lu = Some(c.name.clone());
                state.session = c.peer();
            } else if let Some(
                Backend::Ckd { path, readonly, .. } | Backend::Fba { path, readonly, .. },
            ) = backend
            {
                state.medium = Some(MediumState {
                    file: dir.resolve(path).display().to_string(),
                    binary: None,
                    eof: None,
                    read_only: Some(*readonly),
                });
            }
            state
        })
        .collect();
    all.sort_by_key(|d| d.number);
    Ok(all)
}

/// The faults set on the medium of the disk at `device` (D242 Q7), as its
/// drive keeps them; refused as `fault` is (FE0235W's words) for a device
/// that is none.
fn faults(on: &PoweredOn, device: u16) -> Result<Vec<FaultState>, String> {
    let faults = match on.faults.numbered(device) {
        Some(Faultable::Faults { faults, .. }) => faults,
        Some(Faultable::Refused(why)) => return Err(format!("fault {device:03X}: {why}")),
        None => return Err(format!("fault {device:03X}: no disk at {device:03X}")),
    };
    Ok(faults.list().iter().map(fault_state).collect())
}

/// A drive's fault as the control interface gives it: without whether a
/// temporary one's last read failed (F7).
fn fault_state(f: &medium_faults::Fault) -> FaultState {
    use medium_faults::{Area, Kind, Place, RecordBy};
    FaultState {
        place: match f.place {
            Place::Track {
                cylinder,
                head,
                record,
            } => FaultPlace::Track {
                cylinder,
                head,
                record: record.map(|r| match r {
                    RecordBy::Place(p) => FaultRecord::Place(p),
                    RecordBy::Id(id) => FaultRecord::Id(id),
                }),
            },
            Place::Block(n) => FaultPlace::Block(n),
        },
        area: match f.area {
            Area::HomeAddress => FaultArea::HomeAddress,
            Area::Count => FaultArea::Count,
            Area::Key => FaultArea::Key,
            Area::Data => FaultArea::Data,
            Area::Id => FaultArea::Id,
        },
        kind: match f.kind {
            Kind::Correctable => FaultKind::Correctable,
            Kind::Temporary => FaultKind::Temporary,
            Kind::Permanent => FaultKind::Permanent,
        },
        times: f.times,
        at: f.at,
        pattern: f.pattern.clone(),
    }
}

/// The CPC's orders carried out on the caller's thread, each waiting for
/// the CPUs until they are done: the library's tests drive the commands
/// so (D224 step 1's `Wait::Unbounded`).
pub struct Direct<'a> {
    on: &'a mut PoweredOn,
    dir: &'a CpcDirectory,
}

impl<'a> Direct<'a> {
    /// The CPC `on` of the CPC directory `dir`.
    pub fn new(on: &'a mut PoweredOn, dir: &'a CpcDirectory) -> Self {
        Self { on, dir }
    }
}

impl Orders for Direct<'_> {
    fn cpus(&self) -> u16 {
        self.on.machine.cpus()
    }

    fn order(&mut self, kind: OrderKind) -> Result<ReplyKind, String> {
        carry_out(self.on, self.dir, &Wait::Unbounded, kind)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// D242 Q7: the words the service element writes
    /// from a fault are those the CPC parses into that fault, and the
    /// fault, written back, is the same words.
    #[test]
    fn the_service_elements_words_of_a_fault_are_the_commands() {
        let track = |record| FaultPlace::Track {
            cylinder: 5,
            head: 14,
            record,
        };
        let state = |place, area, kind, times, at, pattern: &[u8]| FaultState {
            place,
            area,
            kind,
            times,
            at,
            pattern: pattern.to_vec(),
        };
        let cases = [
            state(
                track(None),
                FaultArea::HomeAddress,
                FaultKind::Permanent,
                None,
                0,
                &[0x80],
            ),
            state(
                track(Some(FaultRecord::Place(0))),
                FaultArea::Count,
                FaultKind::Temporary,
                Some(3),
                0,
                &[0x80],
            ),
            state(
                track(Some(FaultRecord::Place(12))),
                FaultArea::Key,
                FaultKind::Correctable,
                None,
                7,
                &[0x01, 0x80],
            ),
            state(
                track(Some(FaultRecord::Id(0xAB))),
                FaultArea::Data,
                FaultKind::Correctable,
                Some(1),
                0,
                &[0x80],
            ),
            state(
                FaultPlace::Block(70_000),
                FaultArea::Id,
                FaultKind::Permanent,
                None,
                0,
                &[0x80],
            ),
            state(
                FaultPlace::Block(0),
                FaultArea::Data,
                FaultKind::Correctable,
                Some(2),
                511,
                &[0xFF],
            ),
        ];
        for case in cases {
            let words = case.words();
            let line = words.join(" ");
            let refs: Vec<&str> = words.iter().map(String::as_str).collect();
            let Ok(medium_faults::Order::Set(fault)) = medium_faults::parse(&refs) else {
                panic!("{line}: not a fault to set");
            };
            assert_eq!(fault_state(&fault), case, "{line}");
            assert_eq!(fault.to_string(), line);
        }
    }
}
