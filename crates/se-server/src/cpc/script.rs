//! The load, activation and scripts through the SE (D229 step 3c), by the
//! operator's commands (crates/command), which the SE gives the CPC
//! process as its orders.
//!
//! A load is `ferrite run`'s `load` (D160, D179, D185): by a load profile,
//! without a name the one the last power-on reset's reset profile names,
//! else `default`; the job ends when the load has ended and, with the
//! profile's script, when the script has ended. An activation is `ferrite
//! run`'s start: power on, a power-on reset where needed, and the load
//! during activation (D62) with its script. `runScript` runs a script as
//! a job of its own.
//!
//! A script runs in the SE, never in the CPC (D229 Q1 (a)), as `ferrite
//! run`'s scripts and load scripts do (D108, D185), with these
//! differences:
//!
//! - each step is the job's progress; the script's start and end are
//!   FE0311I;
//! - a command that fails is FE0300E, naming the script and the line; the
//!   script goes on, and its job fails at its end, with the first step
//!   that failed; a wait that times out ends it, and the job fails
//!   (FE0312E);
//! - a wait looks at the SE's events after the last command: the lines
//!   the integrated console printed (`console`, not those typed; the line
//!   begun once a read waits) and the messages, with their identifiers,
//!   but not the scripts' own (FE0311I, FE0312E, FE0316W) nor those of a
//!   program's commands (FE0810E);
//! - `script` and `sh` fail: the SE runs one script at a time, as a job,
//!   and runs no host command;
//! - `quit` ends the script, a load script too, and its job succeeds
//!   unless a step before it failed; the CPC keeps its power, which
//!   deactivate or power off ends (FE0311I says so);
//! - its job's cancel and a power off end it (FE0316W), and so does the
//!   SE's end: a script ends with its SE, while the CPC runs on. A load
//!   script that gives a system reset ends there (FE0316W), as in `ferrite
//!   run`.
//!
//! A program on the CPC starts a script of the CPC directory by DIAGNOSE
//! X'008' (`super::program`), which is the same job.
//!
//! A load, an activation and a script are disruptive jobs (D240 Q3):
//! while one runs, the other disruptive operations are 409
//! `object-busy`, whose detail says that its cancel ends its script.

use std::cell::Cell;
use std::path::{Component, Path};
use std::sync::Arc;
use std::thread;
use std::time::Instant;

use ferrite_command::console::{self as commands, Action, LoadOrder, Orders};
use ferrite_command::message::number as said;
use ferrite_command::script::{self, Replies, Script, Step};
use ferrite_command::wait;
use ferrite_control::{self as control, OrderKind, ReplyKind, Severity};
use ferrite_media::ldipl;
use ferrite_se::config::{CpcDirectory, DEFAULT_LOAD};
use ferrite_se_api::{
    self as api, CpcStateName, Event, EventType, FieldError, JobState, LastReset, LineSource,
    LoadChoice, LoadType, Pointer, Problem, ProblemType,
};

use super::{StartError, message, profile_name, reset_failed};
use crate::events::Waited;
use crate::jobs::{Origin, Outcome, Running};
use crate::{Se, problem};

/// The load, activation and script that the SE does not give a CPC within
/// its own process (D229 step 3c): 409 `wrong-state`'s detail.
pub const WITHIN_LOAD: &str = "the CPC of `ferrite run --api` is loaded by the run, whose load \
                               scripts and scripts drive its console; a load, an \
                               activation or a script through the SE needs `ferrite se`";

/// The messages of the scripts themselves, which name what a wait waits
/// for, and those of a program's commands (FE0309I, FE0810E), which name
/// the command: a wait does not look at them, as in `ferrite run`. What a
/// command of a program's says that fails is FE0810E's too.
const OWN: [u16; 5] = [
    said::DIAGNOSE,
    said::SCRIPT,
    said::SCRIPT_FAILED,
    said::LOAD_SCRIPT_ENDED,
    crate::number::PROGRAM_COMMANDS,
];

/// What a script without a step has.
pub(super) const NO_STEPS: &str = "no steps: only empty lines and comments";

/// The steps of `runScript`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Steps {
    /// The body's (`text/plain`).
    Text(String),
    /// Those of a file of the CPC directory, by its path in it.
    File(String),
}

/// A member of the request refused.
pub(super) fn member(name: &str, detail: impl Into<String>) -> Problem {
    Problem::invalid(vec![FieldError::member(
        &Pointer::root().child(name),
        detail.into(),
    )])
}

/// The text of an event that a script's wait looks at: a line the
/// integrated console printed, not one the operator typed, or a message
/// with its identifier, but not one of the scripts' own.
fn shown(e: &Event) -> Option<String> {
    match e.kind {
        EventType::Console => e
            .console
            .as_ref()
            .filter(|l| l.source != LineSource::Operator)
            .map(|l| l.text.clone()),
        EventType::Message => e
            .message
            .as_ref()
            .filter(|m| {
                !OWN.iter()
                    .any(|n| m.id.get(2..6) == Some(&format!("{n:04}")))
            })
            .map(|m| format!("{} {}", m.id, m.text)),
        _ => None,
    }
}

/// Whether `path` names a file inside the CPC directory: relative, and
/// not leaving it.
fn inside(path: &str) -> bool {
    !path.is_empty()
        && Path::new(path)
            .components()
            .all(|c| matches!(c, Component::Normal(_) | Component::CurDir))
}

/// The CPC as a script's commands reach it: the SE's orders to the CPC
/// process that serves; the last order refused, as the SE answers it.
pub(super) struct Ordered<'a> {
    se: &'a Se,
    refused: Option<Problem>,
}

impl<'a> Ordered<'a> {
    pub(super) fn new(se: &'a Se) -> Self {
        Self { se, refused: None }
    }
}

impl Orders for Ordered<'_> {
    fn cpus(&self) -> u16 {
        // At least one, so that a CPU address is checked where no CPC
        // serves too: its order is refused then.
        u16::try_from(self.se.state().cpus.len())
            .unwrap_or(u16::MAX)
            .max(1)
    }

    fn order(&mut self, kind: OrderKind) -> Result<ReplyKind, String> {
        self.se.ordered(kind).map_err(|p| {
            let why = p.detail.clone().unwrap_or_default();
            self.refused = Some(p);
            why
        })
    }
}

/// Why a step failed: its words, and the SE's answer to the order the CPC
/// refused, if one was.
struct Failure {
    why: String,
    refused: Option<Problem>,
}

impl Failure {
    fn of(why: impl Into<String>) -> Self {
        Self {
            why: why.into(),
            refused: None,
        }
    }

    /// The failure as a job's error: `title`, and `detail` in place of
    /// the refusal's; the refusal's type, as an outcome not known
    /// (FE0711E), where the CPC refused the order.
    fn problem(self, title: &str, detail: String) -> Problem {
        match self.refused {
            Some(p) => Problem {
                title: Some(title.into()),
                detail: Some(detail),
                ..p
            },
            None => Problem {
                title: Some(title.into()),
                detail: Some(detail),
                message_id: Some(format!("FE{:04}E", said::COMMAND)),
                ..Problem::default()
            },
        }
    }
}

/// How a script ended.
enum Ended {
    /// At its end; or a load script, by a system reset it gave.
    Done,
    /// A step failed: the first one's problem.
    Failed(Problem),
    /// Its job's cancel or a power off ended it.
    Cancelled,
}

/// What a command of a script did, for the script.
#[derive(PartialEq, Eq)]
enum Went {
    /// The script goes on.
    On,
    /// A system reset, which ends a load script.
    Reset,
    /// `quit`, which ends the script.
    Quit,
}

/// The run of a script's steps.
struct Course<'a> {
    /// The script's name.
    name: &'a str,
    directory: &'a CpcDirectory,
    /// The load profile that a `load` without one loads by.
    default_load: String,
    /// The steps `reply` carried out.
    replies: Replies,
    /// The first step that failed.
    failed: Option<Problem>,
}

/// A job that loads or runs a script: what it says is its messages too.
struct Task<'a> {
    se: &'a Se,
    running: &'a Running,
    said: Vec<api::Message>,
}

impl<'a> Task<'a> {
    fn new(se: &'a Se, running: &'a Running) -> Self {
        Self {
            se,
            running,
            said: Vec::new(),
        }
    }

    /// Says a message of the CPC's or of a command, and keeps it.
    fn tell(&mut self, m: &control::Message) {
        let m = message(m);
        self.said.push(m.clone());
        self.se.say(m);
    }

    fn progress(&self, what: &str) {
        self.se
            .jobs
            .progress(&self.se.events, &self.running.id, what);
    }

    /// Reads the load profile's script for the load `order` (D185),
    /// unless the load leaves it out: one that cannot start is said
    /// (FE0312E), and the load goes on without it.
    fn load_script(&mut self, directory: &CpcDirectory, order: &LoadOrder) -> Option<Script> {
        let file = order.profile.script.as_ref().filter(|_| !order.noscript)?;
        match script::for_load(&directory.resolve(file), file) {
            Ok(script) => Some(script),
            Err(e) => {
                self.tell(&control::Message::error(
                    said::SCRIPT_FAILED,
                    format!(
                        "load profile {}: the script does not start: {e}; the load goes on \
                         without it",
                        order.name
                    ),
                ));
                None
            }
        }
    }

    /// Stores CPU 0's status before a normal load, as the SE's Load task
    /// offers: CPU 0 stopped, then its status stored.
    fn store_status(&mut self) -> Result<(), Problem> {
        let mut cpc = Ordered::new(self.se);
        for kind in [
            OrderKind::Stop { cpu: Some(0) },
            OrderKind::StoreStatus { cpu: 0 },
        ] {
            match cpc.order(kind) {
                Ok(ReplyKind::Done { messages, .. }) => {
                    for m in &messages {
                        self.tell(m);
                    }
                }
                Ok(other) => {
                    return Err(crate::failed(format!(
                        "the CPC replied to the store status before the load with {other:?}"
                    )));
                }
                Err(why) => {
                    let failure = Failure {
                        why,
                        refused: cpc.refused.take(),
                    };
                    let detail = format!("store status before the load: {}", failure.why);
                    return Err(failure.problem("The load failed", detail));
                }
            }
        }
        Ok(())
    }

    /// Loads by `order` (D160, D179), after a store status if asked, and
    /// runs the profile's script (D185): its waits look from before the
    /// load. The load's message (FE0302I) says what became of the script,
    /// and names the device of a load from an address of its own (`from`,
    /// draft.9), which the order already has in place of the profile's.
    fn load(
        &mut self,
        directory: &CpcDirectory,
        order: &LoadOrder,
        from: Option<u16>,
        store_status: bool,
    ) -> Result<Ended, Problem> {
        let script = self.load_script(directory, order);
        if store_status {
            self.store_status()?;
        }
        let by = match from {
            Some(n) => format!("from device {n:03X} by profile {}", order.name),
            None => format!("by profile {}", order.name),
        };
        self.progress(&format!("loading {by}"));
        // The load is the script's first command (D108).
        let mark = self.se.events.last();
        let mut cpc = Ordered::new(self.se);
        let (mut m, standing) = commands::load_by(&mut cpc, order).map_err(|why| {
            let failure = Failure {
                why,
                refused: cpc.refused.take(),
            };
            let detail = format!("load {by}: {}", failure.why);
            failure.problem("The load failed", detail)
        })?;
        if let Some(how) = m
            .text
            .strip_prefix(&format!("load by profile {}", order.name))
        {
            m.text = format!("load {by}{how}");
        }
        match (&order.profile.script, &script) {
            (Some(file), Some(_)) => m.text.push_str(&format!(", script {file}")),
            (Some(_), None) => m.text.push_str(", without its script"),
            (None, _) => {}
        }
        self.tell(&m);
        for w in &standing {
            self.tell(w);
        }
        self.se.state().loaded = Some(order.name.clone());
        self.se.show_cpus();
        let Some(script) = script else {
            return Ok(Ended::Done);
        };
        self.tell(&control::Message::info(
            said::SCRIPT,
            format!(
                "load profile {}: script {} started, {} steps",
                order.name,
                script.name,
                script.steps.len()
            ),
        ));
        // From now on its cancel ends the script.
        self.se.jobs.allow_cancel(&self.running.id);
        Ok(self.run(&script, mark, Some(&order.name), directory))
    }

    /// The load by `order` waits until a client is connected to `device`
    /// (`load_waits_for` of the reset profile), for as long as it takes:
    /// none, and the load follows; or how the activation ends. Its job can
    /// be cancelled meanwhile, and a `load` takes its place
    /// ([`Se::start_disruptive`]): whoever takes `waiting` under the
    /// state's lock has ended the wait, so that there is one load at most.
    fn wait_for_client(
        &mut self,
        device: u16,
        order: &LoadOrder,
    ) -> Result<Option<Ended>, Problem> {
        let cannot = |why: &str| {
            let m = wait::cannot(why);
            Problem {
                title: Some("The load cannot wait for a client".into()),
                detail: Some(m.text),
                message_id: Some(format!("FE{:04}E", m.number)),
                ..Problem::default()
            }
        };
        let look = || -> Result<(control::DeviceState, bool), Problem> {
            let asked = OrderKind::Devices {
                device: Some(device),
            };
            // What the CPC refuses, as a device that it does not have.
            let reply = self.se.ordered(asked).map_err(|p| match &p.detail {
                Some(why) if p.problem_type() == Some(ProblemType::WrongState) => cannot(why),
                _ => p,
            })?;
            let ReplyKind::Devices(mut one) = reply else {
                return Err(cannot(&format!(
                    "the CPC's reply does not say how device {device:03X} is"
                )));
            };
            let state = one
                .pop()
                .ok_or_else(|| cannot(&format!("no device {device:03X}")))?;
            let there = wait::arrived(&state).map_err(|why| cannot(&why))?;
            Ok((state, there))
        };
        let (state, there) = look()?;
        if there {
            return Ok(None);
        }
        let id = &self.running.id;
        let m = {
            let mut s = self.se.state();
            s.waiting = Some(id.clone());
            s.wait_overtaken = false;
            self.se.jobs.allow_cancel(id);
            let at = s.held.as_ref().and_then(|h| h.tn3270.clone());
            message(&wait::waits(
                &state,
                &order.name,
                at.as_deref(),
                "a load loads at once, and the cancel of this job ends the wait",
            ))
        };
        self.se.say(m.clone());
        // Its job has it now, for who waits for the job.
        self.se.jobs.told(&self.se.events, id, vec![m]);
        self.progress(&format!("waiting for a client on {device:03X}"));
        let mut took = false;
        let (arrived, started) = loop {
            let next = Instant::now().checked_add(wait::LOOK);
            let waited = self
                .se
                .events
                .wait_for(u64::MAX, &|_| false, next, &|| self.running.cancelled());
            if matches!(waited, Waited::Ended) {
                break (Ok(false), false);
            }
            match look() {
                Ok((_, there)) => {
                    // A start is no disruptive operation: the SE takes it
                    // while the load waits. Until the CPC has replied to
                    // one, it is open who has the system.
                    let mut s = self.se.state();
                    let started = s.wait_overtaken || s.system_operating();
                    if s.starts_out == 0 && (there || started) {
                        took = s.waiting.as_ref() == Some(id);
                        if took {
                            s.waiting = None;
                        }
                        break (Ok(there), started);
                    }
                }
                // Whatever a start did that is still out.
                Err(p) => break (Err(p), false),
            }
        };
        let mut s = self.se.state();
        if s.waiting.as_ref() == Some(id) {
            s.waiting = None;
            took = true;
        }
        // From here on it is a load, which cannot be cancelled.
        let cancelled = self.se.jobs.end_cancel(id);
        drop(s);
        if !took {
            // The load that took its place has said so.
            return Ok(Some(Ended::Cancelled));
        }
        let (why, ended) = if cancelled {
            let why = match self.why_ended() {
                "a power off" => "the CPC is powered off",
                why => why,
            };
            (why, Some(Ended::Cancelled))
        } else if started {
            ("a CPU was started", Some(Ended::Cancelled))
        } else {
            arrived?;
            ("one is connected, the load begins", None)
        };
        self.tell(&wait::ended(device, why));
        Ok(ended)
    }

    /// Why the script was ended: its job's cancel or a power off.
    fn why_ended(&self) -> &'static str {
        match self.se.jobs.get(&self.running.id) {
            Some(job) if job.state == JobState::Cancelling => "its job was cancelled",
            _ => "a power off",
        }
    }

    /// The script `name` ended by its job's cancel or a power off
    /// (FE0316W); `load`, the load profile of a load script.
    fn ended(&mut self, name: &str, load: Option<&str>, why: &str) -> Ended {
        let whose = load.map_or_else(String::new, |p| format!(" of the load by profile {p}"));
        self.tell(&control::Message::warning(
            said::LOAD_SCRIPT_ENDED,
            format!("script {name}{whose} ended: {why}"),
        ));
        Ended::Cancelled
    }

    /// Runs the steps of `script`: a wait before the first command looks
    /// from the event `started`; `load`, the load profile of a load
    /// script.
    fn run(
        &mut self,
        script: &Script,
        started: u64,
        load: Option<&str>,
        directory: &CpcDirectory,
    ) -> Ended {
        let name = &script.name;
        let mut course = Course {
            name,
            directory,
            default_load: self.se.default_load(directory),
            replies: Replies::default(),
            failed: None,
        };
        // Where the last command began, which a wait looks from (D108):
        // a pause or a wait does not move it.
        let mut since = started;
        for (n, step) in &script.steps {
            if self.running.cancelled() {
                let why = self.why_ended();
                return self.ended(name, load, why);
            }
            match step {
                Step::Command(line) => {
                    self.progress(&format!("script {name}, line {n}: {line}"));
                    since = self.se.events.last();
                    match self.command(line, directory, &course.default_load) {
                        Ok(Went::Reset) if load.is_some() => {
                            self.ended(name, load, "a system reset");
                            return course.failed.map_or(Ended::Done, Ended::Failed);
                        }
                        Ok(Went::Quit) => {
                            self.tell(&control::Message::info(
                                said::SCRIPT,
                                format!(
                                    "script {name} ended by its quit, line {n}; the CPC keeps \
                                     its power, which deactivate or power off ends"
                                ),
                            ));
                            return course.failed.map_or(Ended::Done, Ended::Failed);
                        }
                        Ok(_) => {}
                        Err(f) => self.step_failed(&mut course, *n, f),
                    }
                }
                Step::Pause(d) => {
                    self.progress(&format!(
                        "script {name}, line {n}: pause {}",
                        d.as_secs_f64()
                    ));
                    let deadline = Instant::now().checked_add(*d);
                    let waited = self.wait(&mut course, u64::MAX, &|_| false, deadline);
                    if matches!(waited, Waited::Ended) {
                        let why = self.why_ended();
                        return self.ended(name, load, why);
                    }
                }
                Step::Wait { text, timeout } => {
                    let within =
                        timeout.map_or(String::new(), |t| format!(", {} s", t.as_secs_f64()));
                    self.progress(&format!(
                        "script {name}, line {n}: wait for {text:?}{within}"
                    ));
                    let wanted = text.to_ascii_uppercase();
                    let seen = |line: &str| line.to_ascii_uppercase().contains(&wanted);
                    let deadline = timeout.and_then(|t| Instant::now().checked_add(t));
                    match self.wait(&mut course, since, &seen, deadline) {
                        Waited::Seen => {}
                        Waited::Ended => {
                            let why = self.why_ended();
                            return self.ended(name, load, why);
                        }
                        Waited::TimedOut => {
                            let detail = format!(
                                "script {name}, line {n}: {text:?} not seen in {} s; the script \
                                 ends",
                                timeout.unwrap_or_default().as_secs_f64()
                            );
                            self.tell(&control::Message::error(
                                said::SCRIPT_FAILED,
                                detail.clone(),
                            ));
                            // The job's error is the first step that
                            // failed.
                            return Ended::Failed(course.failed.unwrap_or_else(|| Problem {
                                title: Some("The script failed".into()),
                                detail: Some(detail),
                                message_id: Some(format!("FE{:04}E", said::SCRIPT_FAILED)),
                                ..Problem::default()
                            }));
                        }
                    }
                }
                Step::Reply { text, answer } => {
                    self.progress(&format!(
                        "script {name}, line {n}: reply {answer} to {text:?}"
                    ));
                    let from = self.se.events.last() + 1;
                    course.replies.add(from, *n, text, answer);
                }
            }
        }
        self.tell(&control::Message::info(
            said::SCRIPT,
            format!("script {name} ended"),
        ));
        course.failed.map_or(Ended::Done, Ended::Failed)
    }

    /// Waits until `seen` takes a line shown after the event `since`, or
    /// until `deadline`; what the script's steps `reply` answer it answers
    /// meanwhile.
    fn wait(
        &mut self,
        course: &mut Course<'_>,
        since: u64,
        seen: &dyn Fn(&str) -> bool,
        deadline: Option<Instant>,
    ) -> Waited {
        let running = self.running;
        loop {
            let replies = &course.replies;
            let question = Cell::new(None);
            let looked = |e: &Event| {
                let Some(line) = shown(e) else {
                    return false;
                };
                let Some((step, answer)) = replies.to(e.sequence, &line) else {
                    return e.sequence > since && seen(&line);
                };
                question.set(Some((e.sequence, step, answer)));
                true
            };
            let from = replies.from().map_or(since, |from| since.min(from - 1));
            let events = &self.se.events;
            let waited = events.wait_for(from, &looked, deadline, &|| running.cancelled());
            let Some((asked, step, answer)) = question.take() else {
                return waited;
            };
            course.replies.answered(asked);
            self.progress(&format!("script {}, line {step}: {answer}", course.name));
            if let Err(f) = self.command(&answer, course.directory, &course.default_load) {
                self.step_failed(course, step, f);
            }
        }
    }

    /// The command of the step in line `n` failed: told, and the script's
    /// job fails with the first that did.
    fn step_failed(&mut self, course: &mut Course<'_>, n: usize, f: Failure) {
        let detail = format!("script {}, line {n}: {}", course.name, f.why);
        self.tell(&control::Message::error(said::COMMAND, detail.clone()));
        if course.failed.is_none() {
            course.failed = Some(f.problem("A step of the script failed", detail));
        }
    }

    /// Carries out a command line of a script as the operator's, its
    /// messages said: what it did, for the script.
    fn command(
        &mut self,
        line: &str,
        directory: &CpcDirectory,
        default_load: &str,
    ) -> Result<Went, Failure> {
        let mut cpc = Ordered::new(self.se);
        let result = commands::execute(&mut cpc, directory, default_load, line);
        let refused = |cpc: &mut Ordered<'_>, why: String| Failure {
            why,
            refused: cpc.refused.take(),
        };
        let action = result.map_err(|why| refused(&mut cpc, why))?;
        let went = match action {
            Action::Continue(None) => Went::On,
            Action::Continue(Some(m)) => {
                self.tell(&m);
                if m.severity >= Severity::Error {
                    return Err(Failure::of(m.text));
                }
                Went::On
            }
            Action::Reset { message, standing } => {
                self.tell(&message);
                for w in &standing {
                    self.tell(w);
                }
                Went::Reset
            }
            // A load a script gives runs no script: that script drives
            // the console itself (D185).
            Action::Load(order) => {
                let (m, standing) =
                    commands::load_by(&mut cpc, &order).map_err(|why| refused(&mut cpc, why))?;
                self.tell(&m);
                for w in &standing {
                    self.tell(w);
                }
                self.se.state().loaded = Some(order.name.clone());
                Went::On
            }
            Action::Script(_) => {
                return Err(Failure::of(
                    "script: the SE runs one script at a time, as a job of its own \
                     (runScript); a script does not start one",
                ));
            }
            Action::Shell(_) => {
                return Err(Failure::of("sh: the SE does not run host commands"));
            }
            // The end of the script, not of the CPC: a program that
            // starts a script must not take the CPC's power.
            Action::Quit { .. } => return Ok(Went::Quit),
        };
        self.se.show_cpus();
        Ok(went)
    }
}

impl Se {
    /// Gives the CPC that serves the order `kind` of a script's command,
    /// and keeps its outcome as the SE's operations do: the parts pending,
    /// the rate control's positions, the compares set and cleared, which
    /// are console settings kept across a power-on reset.
    fn ordered(&self, kind: OrderKind) -> Result<ReplyKind, Problem> {
        let cpc = {
            let s = self.state();
            self.serving(&s)?
        };
        let id = self.next_order();
        let reply = self.give(&*cpc, id, kind.clone())?;
        let mut s = self.state();
        match (&kind, &reply) {
            (OrderKind::Rate { cpu, rate }, ReplyKind::Done { .. }) => s.rates.set(*cpu, *rate),
            (OrderKind::SetCompare(_), ReplyKind::Compares(set)) if set.len() == 1 => {
                s.compares.set(set[0].number, set[0].compare);
            }
            (OrderKind::ClearCompare { number }, ReplyKind::Done { .. }) => {
                s.compares.clear(*number);
            }
            _ => {}
        }
        if let ReplyKind::Done { pending, .. } = &reply {
            s.pending.given(id, pending);
            s.mark_pending();
        }
        Ok(reply)
    }

    /// Reads the CPUs afresh after a command, and publishes them.
    fn show_cpus(&self) {
        self.refresh();
        let s = self.state();
        self.publish_status(&s);
    }

    /// The load profile of a load without a name, as `ferrite run`'s
    /// `load`: the one that the reset profile of the last power-on
    /// reset names, else `default`.
    fn default_load(&self, directory: &CpcDirectory) -> String {
        let reset = self
            .state()
            .last_reset
            .as_ref()
            .and_then(|r| r.reset_profile.clone())
            .unwrap_or_else(|| "default".into());
        directory
            .reset_profile(&reset)
            .map_or_else(|_| DEFAULT_LOAD.to_string(), |p| p.operator_load(None))
    }

    /// The load profile `name` for the load `order`, with what the
    /// request says for this one load: 422 for a name that is no
    /// profile's, 404 for a profile not found.
    fn load_order(
        directory: &CpcDirectory,
        name: &str,
        at: &str,
        noscript: bool,
    ) -> Result<LoadOrder, Problem> {
        if !profile_name(name) {
            return Err(member(at, "not a profile's name"));
        }
        let file = format!("profiles/load/{name}.toml");
        if !directory.path.join(&file).exists() {
            // What a CPC of a template meets first: its system brings the
            // profile.
            let without = if at == "load" {
                "activate without a load (`load` false), put a system on the CPC, which brings \
                 its own,"
            } else {
                "put a system on the CPC, which brings its own,"
            };
            return Err(problem(
                ProblemType::NotFound,
                404,
                format!(
                    "the CPC has no load profile {name}: {without} or store {file} (putProfile)"
                ),
            ));
        }
        let profile = directory
            .load_profile(name)
            .map_err(|e| problem(ProblemType::NotFound, 404, e))?;
        Ok(LoadOrder {
            name: name.to_string(),
            profile,
            noscript,
        })
    }

    /// Whether the CPC can do the load `order`, as far as that shows
    /// without doing it: the device it loads from is attached, in channel
    /// set 0, or the control file and its files are there and within
    /// storage. What the CPC refuses before it resets the system
    /// (`ferrite::load`).
    fn loadable(&self, directory: &CpcDirectory, order: &LoadOrder) -> Result<(), String> {
        let n = match (&order.profile.address, &order.profile.ldipl) {
            (Some(number), None) => u16::from_str_radix(number, 16)
                .map_err(|_| format!("address {number:?} is not hexadecimal"))?,
            (None, Some(control)) => {
                let regions = ldipl::load(&directory.resolve(control))
                    .map_err(|e| format!("{control}: {e}"))?;
                let size = u64::from(directory.cpc.storage) << 20;
                return if ldipl::fits(&regions, size) {
                    Ok(())
                } else {
                    Err(format!("{control}: beyond storage"))
                };
            }
            _ => return Err("the load profile gives either address or ldipl".into()),
        };
        match self.ordered(OrderKind::Devices { device: Some(n) }) {
            Ok(ReplyKind::Devices(all)) if all.iter().any(|d| d.attached) => {
                match all.iter().find_map(|d| d.channel_set) {
                    None => Ok(()),
                    Some(set) => Err(format!(
                        "device {n:03X} is in channel set {set}; the IPL device must be in \
                         channel set 0"
                    )),
                }
            }
            Ok(_) => Err(format!("the power-on reset did not attach device {n:03X}")),
            Err(p) => Err(p.detail.unwrap_or_default()),
        }
    }

    /// The path of the CPC's image, the target of its jobs: a load, a
    /// script, a dump. Such a job names an image the CPC has.
    pub(super) fn image_target(&self) -> String {
        let image = self.image_name().unwrap_or_else(|| self.name.clone());
        format!("{}/cpcs/{}/images/{image}", api::V1, self.name)
    }

    /// Starts the job `operation` on `target` if the CPC can take a
    /// disruptive job: 409 `object-busy` while one runs, `wrong-state`
    /// where no CPC process serves; the CPC is busy with it. A load takes
    /// the place of an activation whose load waits for a client, where
    /// `replaces` says that it can be done: that job ends, cancelled, and
    /// says so (FE0242I).
    fn start_disruptive(
        &self,
        operation: &str,
        target: &str,
        origin: &Origin,
        cancellable: bool,
        replaces: bool,
    ) -> Result<(Running, api::Job), Problem> {
        self.refresh();
        let mut s = self.state();
        let waits = s
            .waiting
            .clone()
            .filter(|w| replaces && s.busy_job.as_ref() == Some(w) && !self.jobs.cancelling(w));
        if let Some(busy) = &s.busy_job
            && waits.is_none()
        {
            return Err(self.busy(busy));
        }
        self.serving(&s)?;
        let (running, job) = self
            .jobs
            .start(&self.events, operation, target, origin, cancellable);
        if let Some(waits) = waits {
            s.waiting = None;
            let m = message(&control::Message::info(
                said::LOAD_WAIT_ENDED,
                format!(
                    "the load of job {waits} no longer waits for a client: the load of job {} \
                     takes its place",
                    running.id
                ),
            ));
            self.say(m.clone());
            self.jobs.told(&self.events, &waits, vec![m]);
            self.jobs.interrupt(&waits);
            self.events.wake();
        }
        s.busy_job = Some(running.id.clone());
        self.publish_status(&s);
        Ok((running, job))
    }

    /// Ends the job of `task` by its outcome; the CPC is no longer busy
    /// with it.
    fn end_task(&self, task: Task<'_>, outcome: Result<Ended, Problem>) {
        let Task { running, said, .. } = task;
        let outcome = match outcome {
            Ok(Ended::Done) => Outcome::Succeeded(said),
            Ok(Ended::Failed(p)) | Err(p) => Outcome::Failed(p, said),
            Ok(Ended::Cancelled) => Outcome::Cancelled(said),
        };
        let mut s = self.state();
        s.done(&running.id);
        self.publish_status(&s);
        drop(s);
        self.jobs.end(&self.events, &running.id, outcome);
    }

    /// Runs `work` on a thread of its own for the job `running`, then ends
    /// the job by its outcome.
    fn spawn_task(
        self: &Arc<Self>,
        name: &str,
        running: Running,
        work: impl FnOnce(&Arc<Self>, &mut Task<'_>) -> Result<Ended, Problem> + Send + 'static,
    ) -> Result<(), Problem> {
        let se = Arc::clone(self);
        let failed = |e: std::io::Error| crate::failed(format!("the job's thread: {e}"));
        let fallback = (Arc::clone(self), running.clone());
        thread::Builder::new()
            .name(name.into())
            .spawn(move || {
                let mut task = Task::new(&se, &running);
                let outcome = work(&se, &mut task);
                se.end_task(task, outcome);
            })
            .map(|_| ())
            .map_err(|e| {
                // The job was started: it ends with the thread's failure.
                let (se, running) = fallback;
                let p = failed(e);
                se.end_task(Task::new(&se, &running), Err(p.clone()));
                p
            })
    }

    /// `load` (D229 step 3c): checked here, carried out by a job.
    pub fn load(
        self: &Arc<Self>,
        request: &api::LoadRequest,
        origin: &Origin,
    ) -> Result<api::Job, Problem> {
        if self.starter.within() {
            return Err(problem(ProblemType::WrongState, 409, WITHIN_LOAD));
        }
        let directory = self
            .directory()
            .map_err(|e| problem(ProblemType::NotFound, 404, e))?;
        let name = match &request.profile {
            Some(p) => p.clone(),
            None => self.default_load(&directory),
        };
        let mut order =
            Self::load_order(&directory, &name, "profile", request.script == Some(false))?;
        if let Some(kind) = &request.kind {
            order.profile.clear = *kind == LoadType::Clear;
        }
        order.profile.stop |= request.stop == Some(true);
        // A load address of the request's own (draft.9): the profile's
        // type and stop, not its script (D185 Q4).
        let from = match &request.address {
            None => None,
            Some(address) => {
                let Some((None | Some(0), number)) = address.parse() else {
                    return Err(member(
                        "address",
                        "the device to load from is one of channel set 0, as CPU 0 loads",
                    ));
                };
                if request.script == Some(true) {
                    return Err(member(
                        "script",
                        "a load from an address of its own runs no script: the profile's \
                         answers the system the profile loads",
                    ));
                }
                order.profile.address = Some(format!("{number:03X}"));
                order.profile.ldipl = None;
                order.noscript = true;
                Some(number)
            }
        };
        let store_status = request.store_status == Some(true);
        if store_status && order.profile.clear {
            return Err(member(
                "store_status",
                "a clear load clears what store status stores: store status goes with a \
                 normal load",
            ));
        }
        // It takes the place of a load that waits for a client only if it
        // is one that can be done; else that one goes on waiting.
        let waits = self.state().waiting.is_some();
        if waits {
            let at = if from.is_some() { "address" } else { "profile" };
            self.loadable(&directory, &order)
                .map_err(|e| member(at, format!("{e}; the load at power-on still waits")))?;
        }
        // One that was not checked, as the wait began only now, is refused
        // as `object-busy`.
        let (running, job) =
            self.start_disruptive("load", &self.image_target(), origin, false, waits)?;
        self.spawn_task("load", running, move |_, task| {
            task.load(&directory, &order, from, store_status)
        })?;
        Ok(job)
    }

    /// `runScript` (D229 step 3c): the steps checked here (422 with the
    /// line, 404 for a file not found), run by a job, which is the script.
    pub fn run_script(
        self: &Arc<Self>,
        steps: Steps,
        origin: &Origin,
    ) -> Result<api::Job, Problem> {
        if self.starter.within() {
            return Err(problem(ProblemType::WrongState, 409, WITHIN_LOAD));
        }
        let directory = self
            .directory()
            .map_err(|e| problem(ProblemType::NotFound, 404, e))?;
        let script = match &steps {
            Steps::Text(text) => script::parse("the body", text)
                .map_err(|e| Problem::invalid(vec![FieldError::member(&Pointer::root(), e)]))?,
            Steps::File(file) => {
                if !inside(file) {
                    return Err(member(
                        "file",
                        "a file of the CPC directory: a relative path that stays inside it",
                    ));
                }
                let source = std::fs::read_to_string(directory.resolve(file)).map_err(|e| {
                    problem(ProblemType::NotFound, 404, format!("script {file}: {e}"))
                })?;
                script::parse(file, &source).map_err(|e| member("file", e))?
            }
        };
        if script.steps.is_empty() {
            let why = format!("the script has {NO_STEPS}");
            return Err(match &steps {
                Steps::Text(_) => Problem::invalid(vec![FieldError::member(&Pointer::root(), why)]),
                Steps::File(_) => member("file", why),
            });
        }
        let named = matches!(steps, Steps::File(_));
        self.start_script(script, named, None, directory, origin)
            .map(|(job, _)| job)
    }

    /// Starts the job that runs `script`, named by its file or by the job
    /// (`named`); `by`, who started it where no client did. The job, and
    /// the message of the script's start, which the job says. The first
    /// wait looks from before this call returns, so that it does not miss
    /// what a program does that the script's start answers.
    pub(super) fn start_script(
        self: &Arc<Self>,
        mut script: Script,
        named: bool,
        by: Option<&str>,
        directory: CpcDirectory,
        origin: &Origin,
    ) -> Result<(api::Job, control::Message), Problem> {
        let (running, job) =
            self.start_disruptive("runScript", &self.image_target(), origin, true, false)?;
        if !named {
            script.name = format!("of job {}", running.id);
        }
        let by = by.map_or_else(String::new, |by| format!(" by {by}"));
        let begun = control::Message::info(
            said::SCRIPT,
            format!(
                "script {} started{by}, {} steps",
                script.name,
                script.steps.len()
            ),
        );
        let started = self.events.last();
        let m = begun.clone();
        self.spawn_task("script", running, move |_, task| {
            task.tell(&m);
            Ok(task.run(&script, started, None, &directory))
        })?;
        Ok((job, begun))
    }

    /// `activate` (D229 step 3c): `ferrite run`'s start, checked here,
    /// carried out by a job.
    pub fn activate(
        self: &Arc<Self>,
        request: &api::ActivateRequest,
        origin: &Origin,
    ) -> Result<api::Job, Problem> {
        if self.starter.within() {
            return Err(problem(ProblemType::WrongState, 409, WITHIN_LOAD));
        }
        // Without one, the CPC's activation profile (D241 Q1).
        let profile = request
            .reset_profile
            .clone()
            .unwrap_or_else(|| self.state().settings.activation_profile().to_owned());
        if !profile_name(&profile) {
            return Err(member("reset_profile", "not a profile's name"));
        }
        let directory = self
            .directory()
            .map_err(|e| problem(ProblemType::NotFound, 404, e))?;
        let reset_profile = directory
            .reset_profile(&profile)
            .map_err(|e| problem(ProblemType::NotFound, 404, e))?;
        // The load during activation (D62): the one the request names,
        // else the reset profile's `load`; `false`, none.
        let load = match &request.load {
            Some(LoadChoice::Profile(name)) => Some(name.clone()),
            Some(LoadChoice::Flag(false)) => None,
            Some(LoadChoice::Flag(_)) | None => reset_profile.activation_load(None, false),
        };
        let order = load
            .map(|name| Self::load_order(&directory, &name, "load", false))
            .transpose()?;
        // A mistake in emio.toml, which the power-on reset would fail with.
        let backends = directory
            .emio
            .devices()
            .map_err(|e| problem(ProblemType::Invalid, 422, e))?;
        // The display whose client that load waits for.
        let awaited = match &order {
            Some(_) => reset_profile
                .awaited_in(&backends)
                .map_err(|e| member("reset_profile", e))?,
            None => None,
        };
        // The images, looked at before the state's lock is taken.
        let there = self.images_there();
        self.refresh();
        let mut s = self.state();
        if let Some(busy) = &s.busy_job {
            return Err(self.busy(busy));
        }
        if s.name == CpcStateName::Operating && s.system_operating() {
            return Err(problem(
                ProblemType::SystemOperating,
                409,
                "a system is up: a CPU operates and is not in a disabled wait; deactivate it \
                 first, or power it off with force",
            ));
        }
        // A power-on reset where no CPC process serves, or one serves that
        // was reset with another profile (or is not known to the SE).
        let serving = matches!(s.name, CpcStateName::NotOperating | CpcStateName::Operating)
            && s.held.as_ref().is_some_and(|h| !h.cpc.lost());
        let reset_with = s
            .last_reset
            .as_ref()
            .and_then(|r| r.reset_profile.as_deref());
        let reset = !serving || reset_with != Some(profile.as_str());
        if reset {
            there?;
        }
        let target = format!("{}/cpcs/{}", api::V1, self.name);
        let (running, job) = self
            .jobs
            .start(&self.events, "activate", &target, origin, false);
        s.busy_job = Some(running.id.clone());
        self.publish_status(&s);
        drop(s);
        let iocds = reset_profile.iocds;
        self.spawn_task("activate", running, move |se, task| {
            {
                let mut s = se.state();
                if s.name == CpcStateName::NoPower {
                    s.name = CpcStateName::Powered;
                    se.publish_status(&s);
                }
            }
            if reset {
                let last = LastReset {
                    reset_profile: Some(profile.clone()),
                    iocds: Some(iocds),
                    time: None,
                };
                let power = se.power.lock().unwrap_or_else(|e| e.into_inner());
                let result = se.reset_cpc(task.running, &profile, None, last, &mut task.said);
                drop(power);
                match result {
                    Ok(()) => {}
                    Err(StartError::Cancelled) => return Ok(Ended::Cancelled),
                    Err(StartError::Failed(why)) => return Err(reset_failed(why)),
                }
            }
            let Some(order) = order else {
                return Ok(Ended::Done);
            };
            if task.running.cancelled() {
                return Ok(Ended::Cancelled);
            }
            if let Some(device) = awaited
                && let Some(ended) = task.wait_for_client(device, &order)?
            {
                return Ok(ended);
            }
            task.load(&directory, &order, None, false)
        })?;
        Ok(job)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn event(kind: EventType) -> Event {
        Event {
            sequence: 1,
            time: String::new(),
            kind,
            cpc: "C".into(),
            image: None,
            status: None,
            rates: None,
            io_rate: None,
            message: None,
            hardware_message: None,
            job: None,
            console: None,
            console_read: None,
            device: None,
            compare_hit: None,
            gap: None,
        }
    }

    fn line(text: &str, source: LineSource) -> Event {
        let mut e = event(EventType::Console);
        e.console = Some(api::ConsoleLine {
            sequence: 0,
            time: String::new(),
            device: api::DeviceNumber::new(None, 9),
            source,
            attention: None,
            text: text.into(),
        });
        e
    }

    fn said(id: &str, text: &str) -> Event {
        let mut e = event(EventType::Message);
        e.message = Some(api::Message {
            id: id.into(),
            severity: api::Severity::Info,
            text: text.into(),
            time: None,
            cpu: None,
            device: None,
            acting_user: None,
            request_id: None,
            line: None,
        });
        e
    }

    /// A wait sees what the console printed and the messages, with their
    /// identifiers, but not a line typed nor the scripts' own messages.
    #[test]
    fn what_a_wait_looks_at() {
        assert_eq!(
            shown(&line(
                "IEA101A SPECIFY SYSTEM PARAMETERS",
                LineSource::System
            ))
            .as_deref(),
            Some("IEA101A SPECIFY SYSTEM PARAMETERS")
        );
        assert_eq!(shown(&line("r 00,clpa", LineSource::Operator)), None);
        assert_eq!(
            shown(&said("FE0302I", "load by profile default")).as_deref(),
            Some("FE0302I load by profile default")
        );
        for own in ["FE0309I", "FE0311I", "FE0312E", "FE0316W", "FE0810E"] {
            assert_eq!(shown(&said(own, "wait for \"HASP099\"")), None, "{own}");
        }
        assert_eq!(shown(&event(EventType::Job)), None);
    }

    #[test]
    fn a_script_file_stays_inside_the_cpc_directory() {
        assert!(inside("scripts/ipl"));
        assert!(inside("./ipl.script"));
        for outside in ["", "/etc/passwd", "../other/ipl", "scripts/../../x"] {
            assert!(!inside(outside), "{outside}");
        }
    }
}
