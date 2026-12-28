//! The CPC's side of the operator's orders (D224): each order
//! as the CPC carries it out, from the operands the service element has
//! resolved, with the control interface's plain data as its result.
//! `ferrite run`'s commands ([`crate::console`], [`crate::inspect`]) and
//! the in-process control interface ([`crate::inprocess`]) call the same
//! functions; they differ only in how long an order waits for a CPU
//! ([`Wait`]). The texts for the operator are the commands' own.

use std::sync::mpsc::Sender;
use std::time::Instant;

use ferrite_arch_s370::{Answer, Cpu, Psw, RateControl, Reset, RunState, Stepped, stepped};
use ferrite_control::{
    BOUND, CpuStatus, Event, InterruptionClass, NoInstruction, Rate, RegisterKind, State,
    StepInstruction, StepInterruption, StepRecord, StepRegister, StoppedBy,
};
use ferrite_cpc::{Input, Machine, Queued, disabled_wait};
use ferrite_mem::MainStorage;
use ferrite_se::config::{CpcDirectory, DeckFormat, LoadProfile};

use crate::message::{Message, number};
use crate::{HetOptions, Medium, PoweredOn, clear_reset, deck, place_deck, tape_image};

/// How long an order waits for the CPUs.
pub enum Wait {
    /// Until they are done: `ferrite run`'s commands (D224 step 1).
    Unbounded,
    /// Until `until`, [`BOUND`] after the order came (D220 A2, D224 Q8):
    /// a CPU order replies with the CPUs not done as pending, and each of
    /// them reports its part as [`Event::Late`] on `reports` once it is
    /// done; an order that reads the CPUs is refused,
    /// and every CPU goes on (note 7).
    Within {
        /// The order's id.
        order: u64,
        /// The end of the bound.
        until: Instant,
        /// The machine's inputs, which carry the events.
        reports: Sender<Input>,
    },
}

/// A CPU's part of an order: done, or given to the CPU.
enum Part<R> {
    Done(R),
    Queued(Queued<R>, Instant),
}

impl<R> Part<R> {
    /// What the part gives; `None` if the CPU is late with it.
    fn result(self) -> Option<R> {
        match self {
            Self::Done(r) => Some(r),
            Self::Queued(q, until) => q.within(until),
        }
    }
}

impl Wait {
    /// The bound of the order numbered `order`, from now.
    pub fn within(order: u64, reports: Sender<Input>) -> Self {
        Self::Within {
            order,
            until: Instant::now() + BOUND,
            reports,
        }
    }

    /// Gives the CPU at `cpu` the job `f`: unbounded, it is done when this
    /// returns. Late, the job reports itself if `report` (an order's part;
    /// a CPU late with what an order only reads reports nothing).
    fn send<R: Send + 'static>(
        &self,
        machine: &Machine,
        cpu: u16,
        f: impl FnOnce(&mut Cpu, &MainStorage) -> R + Send + 'static,
        report: bool,
    ) -> Part<R> {
        match self {
            Self::Unbounded => Part::Done(machine.with_cpu(cpu, f)),
            Self::Within {
                order,
                until,
                reports,
            } => {
                let (order, reports) = (*order, reports.clone());
                let late = move || {
                    if report {
                        let _ = reports.send(Input::Control(Event::Late { order, cpu }));
                    }
                };
                Part::Queued(machine.queue(cpu, f, late), *until)
            }
        }
    }

    /// The CPU at `cpu` carries out `f`: what it gives, `None` if late.
    pub(crate) fn one<R: Send + 'static>(
        &self,
        machine: &Machine,
        cpu: u16,
        f: impl FnOnce(&mut Cpu, &MainStorage) -> R + Send + 'static,
        report: bool,
    ) -> Option<R> {
        self.send(machine, cpu, f, report).result()
    }

    /// The CPU at `cpu` carries out `f` within the bound, or not at all:
    /// what it gives, `None` if late, and a CPU late with it drops it
    /// ([`Machine::queue_or_drop`]). For an order that
    /// changes the CPU, so that its refusal as late means nothing changed.
    pub(crate) fn one_or_nothing<R: Send + 'static>(
        &self,
        machine: &Machine,
        cpu: u16,
        f: impl FnOnce(&mut Cpu, &MainStorage) -> R + Send + 'static,
    ) -> Option<R> {
        match self {
            Self::Unbounded => Some(machine.with_cpu(cpu, f)),
            Self::Within { until, .. } => machine.queue_or_drop(cpu, f).within(*until),
        }
    }

    /// Each CPU of `cpus` carries out `f`, all at once within the bound:
    /// what each gives, `None` for one late.
    fn each<R: Send + 'static>(
        &self,
        machine: &Machine,
        cpus: &[u16],
        f: impl Fn(&mut Cpu, &MainStorage) -> R + Clone + Send + 'static,
        report: bool,
    ) -> Vec<Option<R>> {
        let parts: Vec<Part<R>> = cpus
            .iter()
            .map(|&cpu| self.send(machine, cpu, f.clone(), report))
            .collect();
        parts.into_iter().map(Part::result).collect()
    }

    /// What `f` reads of each CPU of `cpus`; refused if one is late.
    fn read<R: Send + 'static>(
        &self,
        machine: &Machine,
        cpus: &[u16],
        f: impl Fn(&mut Cpu, &MainStorage) -> R + Clone + Send + 'static,
    ) -> Result<Vec<R>, String> {
        let results = self.each(machine, cpus, f, false);
        let late: Vec<u16> = cpus
            .iter()
            .zip(&results)
            .filter(|(_, r)| r.is_none())
            .map(|(&c, _)| c)
            .collect();
        if late.is_empty() {
            Ok(results.into_iter().flatten().collect())
        } else {
            Err(late_text(&late))
        }
    }

    /// [`Machine::paused`], refused if a CPU does not pause within the
    /// bound.
    pub fn paused<R>(
        &self,
        machine: &Machine,
        f: impl FnOnce(&[ferrite_arch_s370::display::Snapshot], &MainStorage) -> R,
    ) -> Result<R, String> {
        match self {
            Self::Unbounded => Ok(machine.paused(f)),
            Self::Within { until, .. } => machine
                .paused_within(until.saturating_duration_since(Instant::now()), f)
                .map_err(|late| late_text(&late)),
        }
    }
}

/// Why an order that reads the CPUs is refused: the CPUs late.
pub(crate) fn late_text(cpus: &[u16]) -> String {
    let names: Vec<String> = cpus.iter().map(|c| format!("{c:X}")).collect();
    format!(
        "CPU {} did not answer within {} s; nothing was read",
        names.join(", "),
        BOUND.as_secs()
    )
}

/// What a CPU order did: the messages for the operator, and the CPUs
/// whose part was not done within the bound ([`Wait::Within`]).
#[derive(Debug, Default)]
pub struct Done {
    /// The messages.
    pub messages: Vec<Message>,
    /// The CPUs not done yet.
    pub pending: Vec<u16>,
}

impl Done {
    fn info(n: u16, text: impl Into<String>) -> Self {
        Self {
            messages: vec![Message::info(n, text)],
            pending: Vec::new(),
        }
    }

    /// The message, for a command of `ferrite run`.
    pub fn message(mut self) -> Option<Message> {
        self.messages.pop()
    }
}

/// The CPU's state, as the operator sees it: a wait is in the PSW.
pub fn state(state: RunState, psw: &Psw) -> State {
    match state {
        RunState::Stopped => State::Stopped,
        RunState::Load => State::Load,
        RunState::CheckStop => State::CheckStop,
        RunState::Operating if disabled_wait(psw) => State::DisabledWait,
        RunState::Operating if psw.wait => State::Wait,
        RunState::Operating => State::Operating,
    }
}

/// `cpu`, if the CPC has a CPU of that address.
pub fn cpu_address(on: &PoweredOn, cpu: u16) -> Result<u16, String> {
    let cpus = on.machine.cpus();
    if cpu < cpus {
        Ok(cpu)
    } else {
        Err(format!("no CPU {cpu:X}: the CPC has {cpus}"))
    }
}

/// How a message names the CPU at `cpu`: by its address when the CPC has
/// more than one.
fn named(what: &str, cpu: u16, cpus: u16) -> String {
    if cpus > 1 {
        format!("{what} CPU {cpu:X}")
    } else {
        what.to_string()
    }
}

/// The start and stop keys are not effective in the check-stop state
/// (GA22-7000-10 p. 11-11; D118 Q1).
fn not_effective(what: &str, cpu: u16, cpus: u16) -> String {
    format!(
        "{}: {} is in the check-stop state, where the {what} key is not effective; a CPU reset (reset normal) leaves it",
        named(what, cpu, cpus),
        if cpus > 1 {
            format!("CPU {cpu:X}")
        } else {
            "the CPU".to_string()
        }
    )
}

/// The start key of the CPU at `cpu`; without one, of the CPUs the
/// operator stopped, or of CPU 0 if he stopped none. Refused if one of
/// them is in the check-stop state; a CPU late to say is not in it, as a
/// CPU in it sleeps and answers at once.
pub fn start(on: &mut PoweredOn, wait: &Wait, cpu: Option<u16>) -> Result<Done, String> {
    let cpus = on.machine.cpus();
    let targets: Vec<u16> = match cpu {
        Some(cpu) => vec![cpu_address(on, cpu)?],
        None => {
            let stopped: Vec<u16> = (0..cpus)
                .filter(|&c| on.stopped_by[usize::from(c)].is_some_and(StoppedBy::held))
                .collect();
            if stopped.is_empty() { vec![0] } else { stopped }
        }
    };
    let checked = wait.each(
        &on.machine,
        &targets,
        |c, _| c.state == RunState::CheckStop,
        false,
    );
    if let Some((&cpu, _)) = targets
        .iter()
        .zip(&checked)
        .find(|(_, c)| **c == Some(true))
    {
        return Err(not_effective("start", cpu, cpus));
    }
    let started = wait.each(
        &on.machine,
        &targets,
        |c, _| {
            if c.state != RunState::CheckStop {
                c.start();
            }
        },
        true,
    );
    let mut pending = Vec::new();
    for (&cpu, s) in targets.iter().zip(started) {
        if s.is_none() {
            pending.push(cpu);
        }
        // At the instruction-step position the CPU stops again after one
        // instruction: the next start without an address takes it again
        // (D218 Q6).
        on.stopped_by[usize::from(cpu)] = (on.machine.configuration().rate(cpu)
            == RateControl::InstructionStep)
            .then_some(StoppedBy::Step);
    }
    let names: Vec<String> = targets.iter().map(|&c| named("start", c, cpus)).collect();
    let mut done = Done::info(number::CPU, names.join(", "));
    done.pending = pending;
    Ok(done)
}

/// The stop key of the CPU at `cpu`, refused in the check-stop state;
/// without one, of every CPU it is effective on. The operator has stopped
/// a CPU that was operating, one he names, and one late to stop.
pub fn stop(on: &mut PoweredOn, wait: &Wait, cpu: Option<u16>) -> Result<Done, String> {
    let cpus = on.machine.cpus();
    let targets: Vec<u16> = match cpu {
        Some(cpu) => vec![cpu_address(on, cpu)?],
        None => (0..cpus).collect(),
    };
    // Whether it was operating; none in the check-stop state.
    let stopped = wait.each(
        &on.machine,
        &targets,
        |c, _| {
            (c.state != RunState::CheckStop).then(|| {
                let operating = c.state == RunState::Operating;
                c.stop();
                operating
            })
        },
        true,
    );
    let mut pending = Vec::new();
    for (&c, s) in targets.iter().zip(stopped) {
        let by_operator = match s {
            Some(None) if cpu.is_some() => return Err(not_effective("stop", c, cpus)),
            Some(None) => false,
            Some(Some(operating)) => operating || cpu.is_some(),
            None => {
                pending.push(c);
                true
            }
        };
        if by_operator {
            on.stopped_by[usize::from(c)] = Some(StoppedBy::Operator);
        }
    }
    let text = match cpu {
        Some(c) => named("stop", c, cpus),
        None => "stop".to_string(),
    };
    let mut done = Done::info(number::CPU, text);
    done.pending = pending;
    Ok(done)
}

/// A CPU order of one CPU, its message `what`.
fn on_cpu(
    on: &PoweredOn,
    wait: &Wait,
    cpu: u16,
    what: &str,
    f: impl FnOnce(&mut Cpu, &MainStorage) + Send + 'static,
) -> Result<Done, String> {
    let cpu = cpu_address(on, cpu)?;
    let mut done = Done::info(number::CPU, named(what, cpu, on.machine.cpus()));
    if wait.one(&on.machine, cpu, f, true).is_none() {
        done.pending.push(cpu);
    }
    Ok(done)
}

/// PSW restart.
pub fn restart(on: &PoweredOn, wait: &Wait, cpu: u16) -> Result<Done, String> {
    on_cpu(on, wait, cpu, "PSW restart", |c, _| c.restart())
}

/// A machine malfunction, which no hardware has on Ferrite: the CPU
/// enters the check-stop state (D118 Q4), and the thread's report tells
/// it (FE0226W).
pub fn check_stop(on: &mut PoweredOn, wait: &Wait, cpu: u16) -> Result<Done, String> {
    let done = on_cpu(on, wait, cpu, "check stop", |c, mem| c.check_stop(mem))?;
    on.stopped_by[usize::from(cpu)] = None;
    Ok(done)
}

/// The interrupt key.
pub fn interrupt(on: &PoweredOn, wait: &Wait, cpu: u16) -> Result<Done, String> {
    // `named` adds the CPU where the CPC has more than one.
    let what = if on.machine.cpus() > 1 {
        "interrupt key pressed on"
    } else {
        "interrupt key pressed"
    };
    on_cpu(on, wait, cpu, what, |c, _| c.press_interrupt_key())
}

/// The service element's answer to the DIAGNOSE X'008' numbered `id` of
/// the CPU at `cpu`: the CPUs not done, as for a CPU order.
pub fn answer(
    on: &PoweredOn,
    wait: &Wait,
    cpu: u16,
    id: u64,
    answer: Answer,
) -> Result<Vec<u16>, String> {
    let cpu = cpu_address(on, cpu)?;
    let done = wait.one(&on.machine, cpu, move |c, m| c.answer(m, id, &answer), true);
    Ok(if done.is_some() {
        Vec::new()
    } else {
        vec![cpu]
    })
}

/// A load by `profile` ([`crate::load`], D160, D179), and the CPUs the
/// operator stopped: none but CPU 0 after a load and stop, which the start
/// function starts, the rate control at the process position again. It
/// waits for the CPUs (D224 step 1).
pub fn load(on: &mut PoweredOn, dir: &CpcDirectory, profile: &LoadProfile) -> Result<(), String> {
    // It forgets who stopped the CPUs once it resets them.
    crate::load(on, dir, profile)?;
    on.stopped_by[0] = profile.stop.then_some(StoppedBy::Load);
    Ok(())
}

/// System reset (GA22-7000-10, pp. 4-32 to 4-34), of all CPUs: normal is
/// a CPU reset and an I/O-system reset; clear is the clear reset that the
/// load-clear key performs too ([`clear_reset`], D160). No CPU runs from
/// the first CPU's reset to the last one's, so that none starts or signals
/// one that is reset already. It waits for the CPUs (D224 step 1).
pub fn reset(on: &mut PoweredOn, clear: bool) -> Message {
    let machine = &on.machine;
    if clear {
        clear_reset(machine);
    } else {
        machine.with_all_cpus(|c, _| c.reset(Reset::Cpu));
        machine.io().reset();
        // X'75''s sockets are closed.
        machine.configuration().reset_tcpip();
    }
    on.stopped_by.fill(None);
    let text = if clear {
        "system reset clear"
    } else {
        "system reset normal"
    };
    Message::info(number::RESET, text)
}

/// The rate control's position, as the control interface has it.
pub fn rate_of(rate: RateControl) -> Rate {
    match rate {
        RateControl::Process => Rate::Process,
        RateControl::InstructionStep => Rate::Step,
    }
}

/// What a CPU did in a step, as the control interface has it (D263).
pub fn step_record(s: &Stepped) -> StepRecord {
    let interruptions = |all: &[stepped::Interruption]| {
        all.iter()
            .map(|i| StepInterruption {
                class: match i.class {
                    stepped::InterruptionClass::Program => InterruptionClass::Program,
                    stepped::InterruptionClass::SupervisorCall => InterruptionClass::SupervisorCall,
                    stepped::InterruptionClass::External => InterruptionClass::External,
                    stepped::InterruptionClass::Io => InterruptionClass::Io,
                    stepped::InterruptionClass::Restart => InterruptionClass::Restart,
                },
                code: i.code,
                psw: i.psw.to_bytes(),
            })
            .collect()
    };
    StepRecord {
        before: interruptions(&s.before),
        executed: s
            .executed
            .iter()
            .map(|e| StepInstruction {
                address: e.address,
                bytes: e.bytes.clone(),
                relative: e.relative,
            })
            .collect(),
        none: s.none.map(|why| match why {
            stepped::NotExecuted::Wait => NoInstruction::Wait,
            stepped::NotExecuted::Fetch => NoInstruction::Fetch,
            stepped::NotExecuted::Reflected => NoInstruction::Reflected,
            stepped::NotExecuted::Stopped => NoInstruction::Stopped,
        }),
        registers: s
            .registers
            .iter()
            .map(|r| StepRegister {
                kind: match r.kind {
                    stepped::RegisterKind::General => RegisterKind::General,
                    stepped::RegisterKind::Control => RegisterKind::Control,
                    stepped::RegisterKind::FloatingPoint => RegisterKind::FloatingPoint,
                },
                number: r.number,
                before: r.before,
                after: r.after,
            })
            .collect(),
        after: interruptions(&s.after),
    }
}

/// Each CPU's state and PSW, by address, who stopped a stopped one, its
/// rate control and test indicator (D218), the instructions it executed
/// and the host's time it spent executing (D249), what a stopped one did
/// in its last step (D263), and the steps run;
/// refused if a CPU does not answer within the bound. None is pending
/// here: the caller knows the orders it gave.
pub fn status(on: &PoweredOn, wait: &Wait) -> Result<(Vec<CpuStatus>, u64), String> {
    let all: Vec<u16> = (0..on.machine.cpus()).collect();
    let read = wait.read(&on.machine, &all, |c, _| {
        (c.state, c.psw, c.stepped().cloned())
    })?;
    let config = on.machine.configuration();
    let cpus = all
        .iter()
        .zip(read)
        .map(|(&cpu, (run, psw, step))| {
            let state = state(run, &psw);
            CpuStatus {
                cpu,
                state,
                psw: psw.to_bytes(),
                stopped_by: (state == State::Stopped)
                    .then(|| on.stopped_by[usize::from(cpu)].unwrap_or(StoppedBy::Program)),
                rate: rate_of(config.rate(cpu)),
                test: config.test_indicator(cpu),
                pending: false,
                instructions: Some(on.machine.instructions(cpu)),
                busy_ns: Some(on.machine.busy_ns(cpu)),
                step: step
                    .filter(|_| state == State::Stopped)
                    .map(|s| Box::new(step_record(&s))),
            }
        })
        .collect();
    Ok((cpus, on.machine.steps()))
}

/// A medium into the device `device`, by what it takes (D224 step 2): a
/// deck into a card reader, `binary` for EBCDIC cards,
/// `noeof` without the End of File key after it; a tape onto a drive,
/// `ro` without the write ring.
pub fn mount_medium(
    on: &mut PoweredOn,
    dir: &CpcDirectory,
    device: u16,
    file: &str,
    options: &[String],
) -> Result<Message, String> {
    let words: Vec<&str> = options.iter().map(String::as_str).collect();
    let medium = on
        .media
        .get(&device)
        .ok_or_else(|| format!("device {device:03X} takes no medium"))?;
    match (medium, words.as_slice()) {
        (Medium::Reader(_), words) if words.iter().all(|o| matches!(*o, "binary" | "noeof")) => {
            // The End of File key, unless more decks are to come.
            let binary = words.contains(&"binary");
            let eof = !words.contains(&"noeof");
            deck_file(on, dir, device, file, binary, eof)
        }
        (Medium::Tape(_), [] | ["ro"]) => mount(on, dir, device, file, !words.is_empty()),
        _ => Err(format!("mount {device:03X}: unknown option {words:?}")),
    }
}

/// A tape onto the drive `device`, the file relative to the CPC
/// directory; file protected (without the write ring) if `readonly`. The
/// drive's medium is kept for `Devices` (D242 Q5).
pub fn mount(
    on: &mut PoweredOn,
    dir: &CpcDirectory,
    device: u16,
    file: &str,
    readonly: bool,
) -> Result<Message, String> {
    let path = dir.resolve(file);
    let tape = match on.media.get(&device) {
        Some(Medium::Tape(t)) => t,
        Some(_) => return Err(format!("device {device:03X} is not a tape drive")),
        None => return Err(format!("device {device:03X} takes no medium")),
    };
    let mounted = || format!("a tape is mounted on {device:03X}: unmount it first");
    if tape.lock().unwrap().mounted() {
        return Err(mounted());
    }
    // The file is opened and locked before the drive is held: a lock that
    // another holds is tried for up to a second (D60), and a channel
    // program to the drive does not wait for that.
    let image = tape_image(&path, HetOptions::default(), readonly)?;
    let mut tape = tape.lock().unwrap();
    if tape.mounted() {
        return Err(mounted());
    }
    tape.mount(image, readonly);
    drop(tape);
    on.mounted
        .insert(device, crate::tape_medium(&path, readonly));
    on.machine.io().signal();
    Ok(Message::info(
        number::TAPE,
        format!("{} mounted on {device:03X}", path.display()),
    ))
}

/// The tape off the drive `device`.
pub fn unmount(on: &PoweredOn, device: u16) -> Result<Message, String> {
    match on.media.get(&device) {
        Some(Medium::Tape(t)) => match t.lock().unwrap().unload() {
            Some(_) => Ok(Message::info(
                number::TAPE,
                format!("tape on {device:03X} unloaded"),
            )),
            None => Err(format!("no tape on {device:03X}")),
        },
        _ => Err(format!("device {device:03X} is not a tape drive")),
    }
}

/// The deck in the file `file` (relative to the CPC directory; EBCDIC
/// cards if `binary`, else text) into the hopper of the reader `device`,
/// and with `eof` the End of File key.
pub fn deck_file(
    on: &mut PoweredOn,
    dir: &CpcDirectory,
    device: u16,
    file: &str,
    binary: bool,
    eof: bool,
) -> Result<Message, String> {
    let format = if binary {
        DeckFormat::Binary
    } else {
        DeckFormat::Text
    };
    let path = dir.resolve(file);
    let cards = deck(&path, format)?;
    let placed = place_deck(on, device, cards, eof)?;
    on.mounted
        .insert(device, crate::deck_medium(&path, binary, eof));
    Ok(Message::info(number::DECK, placed))
}
