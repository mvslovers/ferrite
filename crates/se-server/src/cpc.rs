//! The SE's CPC (D229 step 3): its state as the SE shows it, the CPC
//! that serves it, and the power operations.
//!
//! Power on is the SE's own state: `no-power` becomes `powered`, and no
//! process starts (D229 step 3, draft.8).
//! The power-on reset ends the CPC that runs, if any, and starts a fresh
//! one ([`Starter`]), which builds storage, the CPUs and the I/O
//! configuration. Power off ends it; from `powered` it only sets
//! `no-power`.
//!
//! The SE waits for the power-off of its CPC process as long as the
//! process says that it goes on (D228 Q2, amended by D240 B3): closing a
//! large compressed volume packs its tracks, and a kill would leave the
//! image "opened". The process says so every 10 seconds (FE0717I); the SE
//! kills it only when it has said nothing for [`POWER_OFF_BOUND`], or when
//! `[se] power_off_limit` is over, which 0 turns off (FE0807W).
//!
//! The process of a CPC that the SE took over is not its child: its end
//! shows by the lock on `run/cpc.lock`. A power-off is done once the
//! process has ended and the media of its drives are free, whoever
//! started it.
//!
//! The SE keeps the CPUs' states as the CPC's events report them, and
//! reads them afresh with `Status` for a read of the CPC. When the
//! connection to the CPC ends without a power-off the CPC is
//! `status-check` (D229 Q6): the SE shows what it last knew.

use std::fs::{self, File, OpenOptions, TryLockError};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::AtomicU64;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use ferrite_command::ended::{reason, step_lines};
use ferrite_control::{
    self as control, Ended, Ending, Event as CpcEvent, Files, Order, OrderKind, Refused, Remote,
    Reply, ReplyKind, Report,
};
use ferrite_media::lock::{self, Lock, LockError};
use ferrite_se::config::{profile_name, slot_name};
use ferrite_se_api::{
    self as api, CpcStateName, CpuAddress, CpuStateName, EventType, Hex, Image, ImageMode,
    ImageStateName, LastReset, Problem, ProblemType,
};

use crate::jobs::{Origin, Outcome, Running};
use crate::log::rank;
use crate::{Se, number, problem};

mod compare;
mod console;
mod devices;
mod display;
mod dump;
pub(crate) mod fetch;
pub(crate) mod files;
mod image;
pub(crate) mod images;
pub(crate) mod paths;
mod program;
mod put_on;
mod script;
mod settings;
mod slots;
mod systems;

pub use image::CpuOrder;
pub use script::{Steps, WITHIN_LOAD};
pub(crate) use slots::Builds;

/// How long the CPC process may say nothing during its power-off, and has
/// to end after its reply, before the SE kills it (D228 Q2, amended by
/// D240 B3): it says every 10 seconds that its power-off goes on.
pub const POWER_OFF_BOUND: Duration = Duration::from_secs(60);

/// How long a CPC process has to serve after its start: its power-on
/// reset builds storage, the CPUs and the I/O configuration (the SE
/// builds the IOCDS first where it has to, D242 Q4).
pub const START_BOUND: Duration = Duration::from_secs(120);

/// The versions of the control connection the SE speaks: its own, then
/// the one before, so that it serves a CPC process of either (D241 Q3).
pub const SPOKEN: [u32; 2] = [control::VERSION, control::VERSION - 1];

/// A CPC under the SE's control: its orders, and how its connection
/// ended.
pub trait Link: control::Cpc {
    /// Whether the connection ended without a power-off (D229 Q6): the
    /// CPC may run on.
    fn lost(&self) -> bool;
}

impl Link for Remote {
    fn lost(&self) -> bool {
        matches!(self.ending(), Some(Ending::Lost(_)))
    }
}

/// The process of a CPC: one the SE started, or one it took over.
pub trait Process: Send {
    /// Whether it ends within `bound`.
    fn ended_within(&mut self, bound: Duration) -> bool;

    /// Kills it and waits for its end, as Windows releases a dead
    /// process's locks only when its handles close (D228 Q2); false where
    /// the SE did not start it, and so has no hold on it.
    fn kill(&mut self) -> bool;
}

impl Process for Child {
    fn ended_within(&mut self, bound: Duration) -> bool {
        let end = Instant::now() + bound;
        loop {
            match self.try_wait() {
                Ok(Some(_)) | Err(_) => return true,
                Ok(None) if Instant::now() >= end => return false,
                Ok(None) => thread::sleep(Duration::from_millis(20)),
            }
        }
    }

    fn kill(&mut self) -> bool {
        let _ = Child::kill(self);
        let _ = self.wait();
        true
    }
}

/// The process of a CPC that the SE took over: it is not the SE's child,
/// and is known by its files alone, never by a process id (D227 (4)). It
/// holds `run/cpc.lock` until its end ([`Files`]).
struct TakenOver {
    /// The lock's file, opened when the CPC was found; none for a process
    /// of an older Ferrite, which has no such file. One that a newer
    /// process left before is not locked: such a process counts as ended.
    lock: Option<File>,
}

impl Process for TakenOver {
    fn ended_within(&mut self, bound: Duration) -> bool {
        let Some(file) = &self.lock else {
            return true;
        };
        let end = Instant::now() + bound;
        loop {
            // Shared, and let go at once: a look, not a use.
            match file.try_lock_shared() {
                Err(TryLockError::WouldBlock) if Instant::now() >= end => return false,
                Err(TryLockError::WouldBlock) => thread::sleep(Duration::from_millis(5)),
                Ok(()) => {
                    let _ = file.unlock();
                    return true;
                }
                // No locks here: nothing to see.
                Err(TryLockError::Error(_)) => return true,
            }
        }
    }

    fn kill(&mut self) -> bool {
        false
    }
}

/// A CPC the SE has: its orders, its events, and its process.
pub struct Started {
    /// The CPC.
    pub cpc: Arc<dyn Link>,
    /// Its events, which end after its power-off or with its connection.
    pub events: Receiver<CpcEvent>,
    /// Its process; none for a CPC within the SE's own.
    pub process: Option<Box<dyn Process>>,
}

/// Why a CPC did not start.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StartError {
    /// The job was cancelled (power off, D240 Q3).
    Cancelled,
    /// It failed, for this reason.
    Failed(String),
}

/// How the SE comes to its CPC: by the CPC process of its CPC directory
/// ([`Processes`], `ferrite se`), or within its own process (`ferrite run
/// --api`, D229 step 3e).
pub trait Starter: Send + Sync {
    /// The CPC that runs already, if one answers (at the SE's start: it
    /// is found by its files and token, never by a process id, D227 (4)).
    fn find(&self) -> Option<Started>;

    /// A fresh CPC, powered on by the reset profile `reset`, with the
    /// IOCDS slot `iocds` instead of the profile's where one is named
    /// (D229 step 3c), taking the slot's IOCDS as built (D242 Q4);
    /// `cancelled` is asked while it waits.
    fn start(
        &self,
        reset: &str,
        iocds: Option<&str>,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<Started, StartError>;

    /// Whether the CPC runs within the SE's own process (`ferrite run
    /// --api`, D229 step 3e): it has the power-on reset of its start, so
    /// the SE gives it none, and the SE does not take it over (FE0804I).
    fn within(&self) -> bool {
        false
    }

    /// The numbers of the orders to the CPC, the next one's, shared with
    /// whoever else gives it orders: `ferrite run --api`'s operator (D229
    /// step 3e). A counter of the SE's own otherwise.
    fn orders(&self) -> Arc<AtomicU64> {
        Arc::new(AtomicU64::new(1))
    }

    /// The release of a system fetched from its publisher into the
    /// directory of the downloads (D247 step 5e); a test's starter reaches
    /// no server.
    fn fetch(
        &self,
        system: &ferrite_system::System,
        downloads: &std::path::Path,
        caller: &mut ferrite_system::fetch::Caller,
    ) -> Result<PathBuf, ferrite_system::fetch::Error> {
        ferrite_system::fetch::fetch(system, downloads, caller)
    }

    /// Whether the file system of the downloads has room for that release,
    /// and for the system's bases in the directory `bases` where it is
    /// given: else why not. A test's starter has a disk of its own.
    fn fetch_room(
        &self,
        system: &ferrite_system::System,
        downloads: &std::path::Path,
        bases: Option<&std::path::Path>,
    ) -> Result<(), String> {
        match bases {
            Some(bases) => ferrite_system::place::room_to_fetch(system, downloads, bases),
            None => ferrite_system::fetch::room(system, downloads),
        }
    }

    /// What is free on the file system of the directory `dir`, there or
    /// yet to be made, for an upload; a test's starter tells its own.
    fn free(&self, dir: &std::path::Path) -> Option<u64> {
        ferrite_system::space::free(dir)
    }
}

/// The power-on reset that the SE does not give a CPC within its own
/// process (D229 step 3e): 409 `wrong-state`'s detail.
pub const WITHIN: &str = "the CPC of `ferrite run --api` has the power-on reset of its start; a \
                          power-on reset through the SE needs `ferrite se`";

/// The CPC processes of a CPC directory: `ferrite cpc <dir> --reset
/// <profile> --as-built` (D229 step 2, D242 Q4), with `--iocds <slot>` for
/// another IOCDS slot (step 3c), started by the SE.
#[derive(Debug)]
pub struct Processes {
    /// The `ferrite` executable.
    exe: PathBuf,
    /// The CPC directory.
    dir: PathBuf,
    /// Its port and token.
    files: Files,
}

impl Processes {
    /// The CPC processes of the directory `dir`, started from `exe`.
    pub fn new(exe: PathBuf, dir: PathBuf) -> std::io::Result<Self> {
        let files = Files::of(&dir)?;
        Ok(Self { exe, dir, files })
    }
}

/// Starts the CPC process so that it outlives its SE and no console
/// event reaches it: a process group of its own on Unix, detached on
/// Windows (D228 Q2). It does not detach itself (D229 Q12). The SE's
/// tests that start a CPC process (`bin/ferrite/tests/se.rs`) run on
/// every host, Windows' path in CI's job on windows-latest (D228 Q9);
/// that the process outlives a closed console there is D228 Q11's.
fn detach(command: &mut Command) {
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        command.process_group(0);
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const DETACHED_PROCESS: u32 = 0x0000_0008;
        const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
        command.creation_flags(DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP);
    }
    #[cfg(not(any(unix, windows)))]
    let _ = command;
}

impl Starter for Processes {
    fn find(&self) -> Option<Started> {
        let (remote, events) = Remote::open(&self.files).ok()?;
        Some(Started {
            cpc: Arc::new(remote),
            events,
            process: Some(Box::new(TakenOver {
                lock: File::open(&self.files.lock).ok(),
            })),
        })
    }

    fn start(
        &self,
        reset: &str,
        iocds: Option<&str>,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<Started, StartError> {
        let failed =
            |what: &str, e: &dyn std::fmt::Display| StartError::Failed(format!("{what}: {e}"));
        // A CPC process that this SE does not have keeps its files, by
        // which the next SE finds it: one still in its power-on reset as
        // this SE started, or one started by hand. The look holds the lock
        // until the files are removed, so that they are never those of one
        // that starts meanwhile.
        let look = File::open(&self.files.lock).ok();
        if let Some(file) = &look
            && let Err(LockError::InUse) = lock::lock(file, Lock::Shared)
        {
            return Err(StartError::Failed(format!(
                "a CPC process that this SE does not have runs for the CPC directory (it holds \
                 {}): start the SE again, which takes it over, or end it",
                self.files.lock.display()
            )));
        }
        // Files a CPC left behind, which the new one replaces: removed
        // first, so that the port found below is the new process's.
        self.files
            .remove()
            .map_err(|e| failed("the CPC's files", &e))?;
        drop(look);
        let logs = self.dir.join("logs");
        fs::create_dir_all(&logs).map_err(|e| failed("logs", &e))?;
        // Its standard output and error, as it has no console (D228
        // Q2).
        let log = OpenOptions::new()
            .create(true)
            .append(true)
            .open(logs.join("cpc.log"))
            .map_err(|e| failed("logs/cpc.log", &e))?;
        let err = log.try_clone().map_err(|e| failed("logs/cpc.log", &e))?;
        let mut command = Command::new(&self.exe);
        command.arg("cpc").arg(&self.dir).arg("--reset").arg(reset);
        if let Some(slot) = iocds {
            command.arg("--iocds").arg(slot);
        }
        // The SE has built the slot where it has to: the process reads it
        // as it is, and never writes it (D242 Q4).
        command.arg("--as-built");
        command.stdin(Stdio::null()).stdout(log).stderr(err);
        detach(&mut command);
        let mut child = command
            .spawn()
            .map_err(|e| failed(&format!("{}", self.exe.display()), &e))?;
        let end = Instant::now() + START_BOUND;
        loop {
            if self.files.read().is_ok() {
                break;
            }
            if let Ok(Some(status)) = child.try_wait() {
                return Err(StartError::Failed(format!(
                    "the CPC process ended ({status}) before it served its CPC; its messages \
                     are in logs/cpc.log"
                )));
            }
            if cancelled() {
                Process::kill(&mut child);
                return Err(StartError::Cancelled);
            }
            if Instant::now() >= end {
                Process::kill(&mut child);
                return Err(StartError::Failed(format!(
                    "the CPC process did not serve its CPC within {} s; it was killed, its \
                     messages are in logs/cpc.log",
                    START_BOUND.as_secs()
                )));
            }
            thread::sleep(Duration::from_millis(20));
        }
        match Remote::open(&self.files) {
            Ok((remote, events)) => Ok(Started {
                cpc: Arc::new(remote),
                events,
                process: Some(Box::new(child)),
            }),
            Err(m) => {
                Process::kill(&mut child);
                Err(StartError::Failed(m.to_string()))
            }
        }
    }
}

/// What the SE last heard of a CPC: when, and the last progress of its
/// power-off that its process told (FE0717I, D240 B3).
#[derive(Debug)]
struct News(Mutex<(Instant, Option<String>)>);

impl News {
    fn new() -> Arc<Self> {
        Arc::new(Self(Mutex::new((Instant::now(), None))))
    }

    fn lock(&self) -> MutexGuard<'_, (Instant, Option<String>)> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The CPC sent `event`.
    fn heard(&self, event: &CpcEvent) {
        let mut news = self.lock();
        news.0 = Instant::now();
        if let CpcEvent::Message(m) = event
            && m.number == control::number::CPC_POWERING_OFF
        {
            news.1 = Some(m.text.clone());
        }
    }

    /// When the CPC last sent something.
    fn at(&self) -> Instant {
        self.lock().0
    }

    /// The last progress of its power-off it told.
    fn progress(&self) -> Option<String> {
        self.lock().1.clone()
    }
}

/// The message of `event` where it is one of severity W, E or F.
fn serious(event: &CpcEvent) -> Option<api::Message> {
    let CpcEvent::Message(m) = event else {
        return None;
    };
    let m = message(m);
    (rank(&m.severity) >= rank(&api::Severity::Warning)).then_some(m)
}

/// How a power-off of the CPC ended, as the SE waited for it ([`wait`]).
#[derive(Debug, PartialEq, Eq)]
enum Off {
    /// Its reply came, with these messages.
    Answered(Vec<control::Message>),
    /// The connection ended without the reply.
    Lost,
    /// The CPC said nothing for the bound of silence.
    Silent,
    /// The limit in all is over.
    Limit(Duration),
}

/// Waits for the reply to the power-off on `reply`, as long as the CPC
/// sends something ([`News`]) at least every `silence`, and up to `limit`
/// in all, none for no limit (D240 B3).
fn wait(
    reply: &Receiver<Result<Reply, Refused>>,
    news: &News,
    silence: Duration,
    limit: Option<Duration>,
) -> Off {
    let began = Instant::now();
    // A limit beyond what the clock counts is none.
    let limit = limit.and_then(|l| Some((began.checked_add(l)?, l)));
    loop {
        let quiet = news.at().max(began) + silence;
        let until = limit.map_or(quiet, |(end, _)| quiet.min(end));
        match reply.recv_timeout(until.saturating_duration_since(Instant::now())) {
            Ok(Ok(Reply {
                kind: ReplyKind::PoweredOff { messages, .. },
                ..
            })) => return Off::Answered(messages),
            Ok(Ok(_)) => return Off::Answered(Vec::new()),
            Ok(Err(_)) | Err(RecvTimeoutError::Disconnected) => return Off::Lost,
            Err(RecvTimeoutError::Timeout) => {
                let now = Instant::now();
                if let Some((end, l)) = limit
                    && now >= end
                {
                    return Off::Limit(l);
                }
                if now >= news.at().max(began) + silence {
                    return Off::Silent;
                }
            }
        }
    }
}

/// FE0807W: the CPC process was killed, for the reason `why`; `closed`
/// when its media were closed before; with the last progress of its
/// power-off that it told (FE0717I), which names the disk images not
/// closed yet.
fn killed(why: &str, closed: bool, progress: Option<&str>) -> api::Message {
    let media = if closed {
        "its media were closed before"
    } else {
        "its media may not have taken their last changes"
    };
    let last = progress.map_or(String::new(), |p| {
        format!("; the last progress it told (FE0717I): {p}")
    });
    api::Message {
        id: format!("FE{:04}W", number::KILLED),
        severity: api::Severity::Warning,
        text: format!("the CPC process was killed: {why}; {media}{last}"),
        time: Some(crate::now()),
        cpu: None,
        device: None,
        acting_user: None,
        request_id: None,
        line: None,
    }
}

/// FE0846E: a CPC process that the SE took over did not end, for the
/// reason `why`, with the last progress of its power-off that it told.
fn not_ended(why: &str, progress: Option<&str>) -> api::Message {
    let last = progress.map_or(String::new(), |p| {
        format!("; the last progress it told (FE0717I): {p}")
    });
    api::Message {
        id: format!("FE{:04}E", number::NOT_ENDED),
        severity: api::Severity::Error,
        text: format!(
            "the CPC process has not ended: {why}; this SE took it over and cannot kill it. Its \
             media stay in use until it ends: power the CPC off again, or end the process{last}"
        ),
        time: Some(crate::now()),
        cpu: None,
        device: None,
        acting_user: None,
        request_id: None,
        line: None,
    }
}

/// The CPC the SE has.
struct Held {
    cpc: Arc<dyn Link>,
    process: Option<Box<dyn Process>>,
    /// The protocol's version it speaks; none where it refused the SE's.
    protocol: Option<u32>,
    /// The address its TN3270 server bound, as its hello said (D241 Q4).
    tn3270: Option<String>,
    /// What the SE last heard of it.
    news: Arc<News>,
}

/// The SE's state of its CPC.
pub(crate) struct State {
    name: CpcStateName,
    held: Option<Held>,
    /// The CPUs as last reported; none before a power-on reset.
    cpus: Vec<api::CpuState>,
    /// A CPU has operated since the power-on reset: its image is
    /// `stopped`, not `not-operating`, when every CPU is stopped.
    operated: bool,
    last_reset: Option<LastReset>,
    /// The disruptive job in progress (D240 Q3).
    busy_job: Option<String>,
    /// The activation whose load waits for a client (`load_waits_for`), by
    /// its job. Who takes it under this lock has the wait alone: the
    /// activation, once the client is there or it is cancelled, or a
    /// `load`, whose job takes its place.
    waiting: Option<String>,
    /// A CPU was started while it waited, which ends the wait also where
    /// the CPU no longer runs.
    wait_overtaken: bool,
    /// The starts and restarts that are out at the CPC: until their
    /// replies the wait decides nothing, neither for a client nor that it
    /// has ended, as the CPC may refuse them.
    starts_out: u32,
    /// Counts the CPCs held, so that the events of one let go change
    /// nothing.
    generation: u64,
    /// The parts of orders the CPUs have not done yet.
    pending: image::Pending,
    /// The rate control's positions, kept across a power-on reset.
    rates: image::Rates,
    /// The compares set through the SE, kept across a power-on reset.
    compares: compare::Kept,
    /// The integrated console's device number, as the last CPC process
    /// said hello.
    console: Option<u16>,
    /// The integrated console's lines.
    lines: console::Lines,
    /// The load profile of the last load since the power-on reset
    /// (`loaded_from`): through the SE, or by the run of `ferrite run
    /// --api` itself ([`Se::loaded_by_run`]).
    loaded: Option<String>,
    /// The SE's settings for the CPC (D241 Q1).
    settings: settings::Settings,
    /// The measures of the sampler's last interval, with the generation
    /// of the CPC held they are of and when it kept them (D249 Q3).
    measured: Option<(u64, Instant, crate::events::Measured)>,
    /// The counters of the CPC's last `Status` that the image shows
    /// (D249 Q2, Q4), with the generation of the CPC held they are of.
    counters: Option<(u64, Counters)>,
}

/// The counters of a CPC's `Status` that the image shows (D249 Q4).
#[derive(Clone, Copy, Debug)]
struct Counters {
    /// The host time since the power-on reset, in nanoseconds.
    host_ns: Option<u64>,
    /// The devices' starts since the power-on reset.
    io_starts: Option<u64>,
    /// The highest rates since the power-on reset (D277).
    highest: Option<control::Highest>,
}

/// The highest rates as the API shows them (D277).
fn highest_rates(h: control::Highest) -> api::HighestRates {
    let at = |p: control::Peak| ferrite_se::iocds::utc(p.at).to_string();
    let places = |p: control::Peak, unit: f64, n: f64| (p.per_second() / unit * n).round() / n;
    api::HighestRates {
        mips: h.instructions.map(|p| places(p, 1e6, 1e3)),
        mips_at: h.instructions.map(at),
        io_rate: h.io_starts.map(|p| places(p, 1.0, 10.0)),
        io_rate_at: h.io_starts.map(at),
    }
}

impl State {
    /// Keeps the CPUs and the counters of a `Status` of the CPC held as
    /// `generation`; another reply changes nothing.
    fn read(&mut self, generation: u64, status: ReplyKind) {
        if let ReplyKind::Status {
            cpus,
            host_ns,
            io_starts,
            highest,
            ..
        } = status
        {
            self.cpus = cpus.iter().map(cpu_state).collect();
            self.counters = Some((
                generation,
                Counters {
                    host_ns,
                    io_starts,
                    highest,
                },
            ));
        }
    }

    /// No power, no CPC.
    pub(crate) fn new() -> Self {
        Self {
            name: CpcStateName::NoPower,
            held: None,
            cpus: Vec::new(),
            operated: false,
            last_reset: None,
            busy_job: None,
            waiting: None,
            wait_overtaken: false,
            starts_out: 0,
            generation: 0,
            pending: image::Pending::default(),
            rates: image::Rates::default(),
            compares: compare::Kept::default(),
            console: None,
            lines: console::Lines::default(),
            loaded: None,
            settings: settings::Settings::default(),
            measured: None,
            counters: None,
        }
    }

    /// The job `id` has ended: the CPC is no longer busy with it, and may
    /// be with the power off that ended it.
    fn done(&mut self, id: &str) {
        if self.busy_job.as_deref() == Some(id) {
            self.busy_job = None;
        }
    }

    /// A system is up: a CPU operating and not in a disabled wait (D183).
    fn system_operating(&self) -> bool {
        self.cpus
            .iter()
            .any(|c| c.state == CpuStateName::Operating && c.disabled_wait != Some(true))
    }

    /// `operating` or `not-operating` by the CPUs, where the CPC serves.
    fn settle(&mut self) {
        if matches!(
            self.name,
            CpcStateName::NotOperating | CpcStateName::Operating
        ) {
            let operating = self.cpus.iter().any(|c| c.state == CpuStateName::Operating);
            self.operated |= operating;
            self.name = if operating {
                CpcStateName::Operating
            } else {
                CpcStateName::NotOperating
            };
        }
    }
}

/// The image's state (basic mode: one image) by its
/// CPUs: `loading` while one loads; `operating` while one operates,
/// `disabled-wait` when each that operates is in a disabled wait;
/// `check-stopped` when each is in the check-stop state; when every CPU
/// is stopped, `stopped` once one has operated since the power-on reset,
/// `not-operating` before. Without a power-on reset, `not-activated`.
pub fn image_state(cpc: &CpcStateName, cpus: &[api::CpuState], operated: bool) -> ImageStateName {
    if matches!(
        cpc,
        CpcStateName::NoPower | CpcStateName::Powered | CpcStateName::Incompatible
    ) || cpus.is_empty()
    {
        return ImageStateName::NotActivated;
    }
    if cpus.iter().any(|c| c.state == CpuStateName::Load) {
        return ImageStateName::Loading;
    }
    let operating: Vec<_> = cpus
        .iter()
        .filter(|c| c.state == CpuStateName::Operating)
        .collect();
    if !operating.is_empty() {
        return if operating.iter().all(|c| c.disabled_wait == Some(true)) {
            ImageStateName::DisabledWait
        } else {
            ImageStateName::Operating
        };
    }
    if cpus.iter().all(|c| c.state == CpuStateName::CheckStop) {
        return ImageStateName::CheckStopped;
    }
    if operated {
        ImageStateName::Stopped
    } else {
        ImageStateName::NotOperating
    }
}

/// The PSW as the API writes it.
fn psw(bytes: &[u8; 8]) -> Hex {
    Hex::new(bytes.iter().map(|b| format!("{b:02X}")).collect::<String>())
}

fn address(cpu: u16) -> CpuAddress {
    CpuAddress(u8::try_from(cpu).unwrap_or(u8::MAX))
}

fn stopped_by(by: control::StoppedBy) -> api::StoppedBy {
    match by {
        control::StoppedBy::Operator => api::StoppedBy::Operator,
        control::StoppedBy::Program => api::StoppedBy::Program,
        control::StoppedBy::Compare => api::StoppedBy::Compare,
        control::StoppedBy::Step => api::StoppedBy::Step,
        control::StoppedBy::Load => api::StoppedBy::Load,
    }
}

/// A CPU's state as the API words it: the state, the wait and the
/// disabled wait.
fn state_words(state: control::State) -> (CpuStateName, bool, bool) {
    match state {
        control::State::Operating => (CpuStateName::Operating, false, false),
        control::State::Wait => (CpuStateName::Operating, true, false),
        control::State::DisabledWait => (CpuStateName::Operating, true, true),
        control::State::Stopped => (CpuStateName::Stopped, false, false),
        control::State::Load => (CpuStateName::Load, false, false),
        control::State::CheckStop => (CpuStateName::CheckStop, false, false),
    }
}

/// The sampler's measures `kept`, where they are of the CPC held as
/// `generation` and stand at `now`, kept less than
/// [`MEASURES_STAND`](crate::events::MEASURES_STAND) before.
fn standing(
    kept: Option<&(u64, Instant, crate::events::Measured)>,
    generation: u64,
    now: Instant,
) -> Option<&crate::events::Measured> {
    kept.filter(|(g, at, _)| {
        *g == generation && now.saturating_duration_since(*at) < crate::events::MEASURES_STAND
    })
    .map(|(_, _, m)| m)
}

/// A CPU of `Status` as the API shows it, with its instructions where its
/// CPC counts them.
pub fn cpu_state(s: &control::CpuStatus) -> api::CpuState {
    let (state, wait, disabled_wait) = state_words(s.state);
    api::CpuState {
        address: address(s.cpu),
        state,
        wait: Some(wait),
        disabled_wait: Some(disabled_wait),
        psw: Some(psw(&s.psw)),
        stopped_by: s.stopped_by.map(stopped_by),
        test: Some(s.test),
        pending: Some(s.pending),
        rate: Some(match s.rate {
            control::Rate::Process => api::Rate::Process,
            control::Rate::Step => api::Rate::Step,
        }),
        instructions: s.instructions,
        utilization: None,
        busy_ms: s.busy_ns.map(|n| n / 1_000_000),
        step: s.step.as_deref().map(step_lines),
    }
}

/// What a CPU's report changes in its state.
fn reported(cpu: &mut api::CpuState, report: &Report) {
    let (state, wait, disabled, psw_now, by) = match report {
        Report::Running => (CpuStateName::Operating, false, false, None, None),
        Report::Ended(Ended::DisabledWait { psw }) => {
            (CpuStateName::Operating, true, true, Some(*psw), None)
        }
        Report::Ended(Ended::Stopped { by, psw, .. }) => (
            CpuStateName::Stopped,
            false,
            false,
            *psw,
            Some(stopped_by(*by)),
        ),
        Report::Ended(Ended::CheckStop) => (CpuStateName::CheckStop, false, false, None, None),
        Report::Ended(Ended::Unimplemented(_)) => (CpuStateName::Stopped, false, false, None, None),
    };
    cpu.state = state;
    cpu.wait = Some(wait);
    cpu.disabled_wait = Some(disabled);
    cpu.psw = psw_now.as_ref().map(psw);
    cpu.stopped_by = by;
    cpu.step = match report {
        Report::Ended(Ended::Stopped { step, .. }) => step.as_deref().map(step_lines),
        _ => None,
    };
}

/// An FE message of the CPC as the API shows it.
pub fn message(m: &control::Message) -> api::Message {
    api::Message {
        id: m.id(),
        severity: api::Severity::from_name(&m.severity.letter().to_string()),
        text: m.text.clone(),
        time: Some(crate::now()),
        cpu: None,
        device: None,
        acting_user: None,
        request_id: None,
        line: None,
    }
}

/// A power-off whose CPC process did not end, as its job's error (FE0846E).
fn power_off_failed(why: String) -> Problem {
    Problem {
        title: Some("The power-off failed".into()),
        detail: Some(why),
        message_id: Some(format!("FE{:04}E", number::NOT_ENDED)),
        ..Problem::default()
    }
}

/// A power-on reset that failed, as its job's error (FE0806E).
fn reset_failed(why: String) -> Problem {
    Problem {
        title: Some("The power-on reset failed".into()),
        detail: Some(why),
        message_id: Some(format!("FE{:04}E", number::NOT_SERVING)),
        ..Problem::default()
    }
}

impl Se {
    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The CPC as the SE shows it, built under the state's lock.
    fn shown(&self, s: &State) -> api::Cpc {
        api::Cpc {
            name: self.name.clone(),
            description: s.settings.description.clone(),
            model: (!self.model.is_empty()).then(|| self.model.clone()),
            serial: self.serial.clone(),
            state: s.name.clone(),
            cpc_protocol: s.held.as_ref().and_then(|h| h.protocol),
            busy_job: s.busy_job.clone(),
            lockout_disruptive_tasks: Some(s.settings.lockout_disruptive_tasks),
            activation_profile: Some(s.settings.activation_profile().to_owned()),
            last_reset: s.last_reset.clone(),
            tn3270: s
                .held
                .as_ref()
                .filter(|h| !h.cpc.lost())
                .and_then(|h| h.tn3270.clone())
                .map(|address| api::Tn3270Server {
                    address: Some(address),
                }),
            images: Some(self.all_images(s)),
        }
    }

    /// The CPC's images.
    fn all_images(&self, s: &State) -> Vec<Image> {
        self.images_of(s)
            .into_iter()
            .map(|(seen, used)| self.shown_image(s, seen, used))
            .collect()
    }

    /// The image of the CPC's CPUs, which an order to them answers with.
    fn image_in_use(&self, s: &State) -> Image {
        let mut images = self.images_of(s);
        // One the CPC lost since, with its storage gone, is the first.
        let at = images.iter().position(|(_, used)| *used).unwrap_or(0);
        let (seen, used) = if at < images.len() {
            images.swap_remove(at)
        } else {
            (images::Seen::own(&self.name), true)
        };
        self.shown_image(s, seen, used)
    }

    /// The image `seen` as the API shows it, the only place that makes
    /// one, so that each has its name and its system: with the CPC's
    /// state, its CPUs and their measures where it is the one `used`, the
    /// CPUs'; any other `not-activated`, without CPUs.
    fn shown_image(&self, s: &State, seen: images::Seen, used: bool) -> Image {
        // The counters of the last `Status`, of the CPC held (D249 Q4).
        let counters = s
            .counters
            .filter(|(g, _)| used && *g == s.generation && s.held.is_some())
            .map(|(_, c)| c);
        Image {
            name: seen.name,
            mode: Some(ImageMode::S370),
            state: if used {
                image_state(&s.name, &s.cpus, s.operated)
            } else {
                ImageStateName::NotActivated
            },
            loaded_from: s.loaded.clone().filter(|_| used),
            elapsed_ms: counters.and_then(|c| c.host_ns).map(|n| n / 1_000_000),
            io_starts: counters.and_then(|c| c.io_starts),
            io_rate: Self::measured(s).filter(|_| used).and_then(|m| m.io_rate),
            highest_rates: counters.and_then(|c| c.highest).map(highest_rates),
            system: seen.system,
            version: seen.version,
            unavailable: seen.unavailable.map(|why| self.paths.told(why)),
            cpus: if used { Self::cpus_of(s) } else { Vec::new() },
        }
    }

    /// The sampler's measures, of the CPC held (D249 Q3, Q4).
    fn measured(s: &State) -> Option<&crate::events::Measured> {
        s.held.as_ref()?;
        standing(s.measured.as_ref(), s.generation, Instant::now())
    }

    /// The CPC's CPUs with their utilization.
    fn cpus_of(s: &State) -> Vec<api::CpuState> {
        let measured = Self::measured(s);
        let mut cpus = s.cpus.clone();
        for cpu in &mut cpus {
            cpu.utilization = measured.and_then(|m| {
                m.utilization
                    .iter()
                    .find(|(c, _)| *c == cpu.address)
                    .map(|&(_, u)| u)
            });
        }
        cpus
    }

    /// Keeps the sampler's measures of the CPC held as `generation`
    /// (D249 Q3), or none where its last interval had none; measures of a
    /// CPC no longer held are dropped.
    pub(crate) fn keep_measured(&self, generation: u64, measured: Option<crate::events::Measured>) {
        let mut s = self.state();
        if s.generation == generation {
            s.measured = measured.map(|m| (generation, Instant::now(), m));
        }
    }

    /// The CPC within this process (`ferrite run --api`) was loaded by
    /// the run itself, at its start or by its operator's `load`, with the
    /// load profile `profile`: the image shows it as `loaded_from`, as
    /// after a load through the SE, which that CPC does not take.
    pub fn loaded_by_run(&self, profile: &str) {
        let mut s = self.state();
        s.loaded = Some(profile.to_string());
        self.publish_status(&s);
    }

    /// Publishes the CPC's state (`status`); under the state's lock, so
    /// that the events come in the order of the changes.
    fn publish_status(&self, s: &State) {
        let shown = self.shown(s);
        self.events.publish(EventType::Status, |e| {
            e.status = Some(shown);
        });
    }

    /// The number of the SE's next order.
    fn next_order(&self) -> u64 {
        self.orders
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst)
    }

    fn order(&self, cpc: &dyn Link, kind: OrderKind) -> Result<ReplyKind, Refused> {
        cpc.order(Order::new(self.next_order(), kind))
            .map(|r| r.kind)
    }

    /// The CPC held, with its generation, where it serves: powered and
    /// reset, operating or not.
    fn serving_cpc(&self) -> Option<(Arc<dyn Link>, u64)> {
        let s = self.state();
        match (&s.held, &s.name) {
            (Some(h), CpcStateName::NotOperating | CpcStateName::Operating) => {
                Some((Arc::clone(&h.cpc), s.generation))
            }
            _ => None,
        }
    }

    /// The CPUs' instruction counts and busy times and the CPC's host time
    /// and device starts where the CPC serves and counts them (`Status`),
    /// for the `rate` events and the sampler's measures (D249 Q3); none
    /// where it does not serve, its connection is lost, or it does not
    /// answer.
    pub(crate) fn counted(&self) -> Option<crate::events::Counted> {
        let (cpc, generation) = self.serving_cpc()?;
        if cpc.lost() {
            return None;
        }
        let asked = Instant::now();
        let Ok(ReplyKind::Status {
            cpus,
            host_ns,
            io_starts,
            ..
        }) = self.order(&*cpc, OrderKind::Status)
        else {
            return None;
        };
        Some(crate::events::Counted {
            at: asked + asked.elapsed() / 2,
            generation,
            counts: cpus
                .iter()
                .filter_map(|c| Some((address(c.cpu), c.instructions?)))
                .collect(),
            host_ns,
            busy: cpus
                .iter()
                .filter_map(|c| Some((address(c.cpu), c.busy_ns?)))
                .collect(),
            io_starts,
        })
    }

    /// Reads the CPUs afresh where the CPC serves (`Status`); a CPC that
    /// does not answer leaves the SE's own state, `status-check` once its
    /// connection is lost.
    fn refresh(&self) {
        let Some((cpc, generation)) = self.serving_cpc() else {
            return;
        };
        let reply = self.order(&*cpc, OrderKind::Status);
        let mut s = self.state();
        if s.generation != generation {
            return;
        }
        match reply {
            Ok(status @ ReplyKind::Status { .. }) => {
                s.read(generation, status);
                s.mark_pending();
                s.settle();
            }
            _ if cpc.lost() => {
                s.name = CpcStateName::StatusCheck;
                self.publish_status(&s);
            }
            _ => {}
        }
    }

    /// The address of the TN3270 server of the CPC process that serves,
    /// for `tn3270Tunnel`: 409 `wrong-state` without one (D241 Q4).
    pub(crate) fn tn3270(&self) -> Result<String, Problem> {
        let s = self.state();
        self.serving(&s)?;
        s.held
            .as_ref()
            .and_then(|h| h.tn3270.clone())
            .ok_or_else(|| {
                problem(
                    ProblemType::WrongState,
                    409,
                    "the CPC process has no TN3270 server",
                )
            })
    }

    /// The CPC (`getCpc`).
    pub fn cpc(&self) -> api::Cpc {
        self.look_at_images();
        self.refresh();
        self.shown(&self.state())
    }

    /// The images (`listImages`).
    pub fn images(&self) -> Vec<Image> {
        self.look_at_images();
        self.refresh();
        self.all_images(&self.state())
    }

    /// The image `name` (`getImage`); none where the CPC has it no longer.
    pub fn image(&self, name: &str) -> Option<Image> {
        self.refresh();
        self.all_images(&self.state())
            .into_iter()
            .find(|i| i.name == name)
    }

    /// The CPC in a list (`listCpcs`).
    pub fn summary(&self) -> api::CpcSummary {
        api::CpcSummary {
            name: self.name.clone(),
            state: self.state().name.clone(),
            exceptions: None,
            hardware_messages: Some(self.hardware_count()),
        }
    }

    /// Takes the CPC `started` as the SE's: says hello, in the SE's
    /// version of the control connection and else in the one before,
    /// reads its CPUs, and follows its events.
    pub(crate) fn attach(
        self: &Arc<Self>,
        started: Started,
        last_reset: Option<LastReset>,
    ) -> Vec<api::Message> {
        let Started {
            cpc,
            events,
            process,
        } = started;
        let hello = |version| self.order(&*cpc, OrderKind::Hello { version });
        // A CPC process speaks its own version alone (D241 Q3).
        // The refusal of the SE's own version is the one told.
        let (hello, refusal) = match hello(control::VERSION) {
            Err(refused) => (hello(control::VERSION - 1), Some(refused.text)),
            said => (said, None),
        };
        let lost = hello.is_err() && cpc.lost();
        let status = match hello {
            Ok(ReplyKind::Hello { version, cpus, .. }) if SPOKEN.contains(&version) => {
                // A process the SE started takes the console settings the
                // SE keeps across the power-on reset.
                if last_reset.is_some() {
                    self.give_settings(&*cpc, cpus);
                }
                Some(self.order(&*cpc, OrderKind::Status))
            }
            _ => None,
        };
        let keyboard = match &hello {
            Ok(ReplyKind::Hello {
                version,
                console: Some(device),
                ..
            }) if status.is_some() => self.keyboard(&*cpc, *version, *device, last_reset.is_some()),
            _ => (false, None),
        };
        // What the CPC kept while no SE had it comes before the reply to
        // the first order (D229 Q5): of a process just started, all that
        // its power-on reset said.
        let first: Vec<CpcEvent> = events.try_iter().collect();
        let of_the_reset = match last_reset {
            Some(_) => first.iter().filter_map(serious).collect(),
            None => Vec::new(),
        };
        let mut s = self.state();
        s.generation += 1;
        s.pending = image::Pending::default();
        s.lines.follow(keyboard);
        let generation = s.generation;
        let (protocol, console, tn3270) = match hello {
            Ok(ReplyKind::Hello {
                version,
                console,
                tn3270,
                ..
            }) => (Some(version), console, tn3270),
            _ => (None, None, None),
        };
        s.console = console;
        let news = News::new();
        s.held = Some(Held {
            cpc,
            process,
            protocol,
            tn3270,
            news: Arc::clone(&news),
        });
        s.last_reset = last_reset;
        s.operated = false;
        s.loaded = None;
        match status {
            Some(Ok(status @ ReplyKind::Status { .. })) => {
                s.read(generation, status);
                s.name = CpcStateName::NotOperating;
                s.settle();
            }
            Some(_) => {
                s.cpus.clear();
                s.name = CpcStateName::StatusCheck;
            }
            None => {
                s.cpus.clear();
                s.name = CpcStateName::Incompatible;
                let [own, before] = SPOKEN;
                // A refusal gives the CPC's version in its words alone.
                let why = match protocol {
                    Some(version) => format!(
                        "the CPC process speaks version {version} of the control connection, \
                         this SE {before} and {own}"
                    ),
                    None if lost => "the connection to the CPC process ended before the process \
                                     told its version of the control connection"
                        .into(),
                    None => format!(
                        "the CPC process does not take version {before} or {own} of the control \
                         connection, those of this SE ({})",
                        refusal.as_deref().unwrap_or("another reply than a hello's")
                    ),
                };
                self.say_hardware(api::Message {
                    id: format!("FE{:04}E", number::INCOMPATIBLE),
                    severity: api::Severity::Error,
                    text: format!("{why}; only power off is offered"),
                    time: Some(crate::now()),
                    cpu: None,
                    device: None,
                    acting_user: None,
                    request_id: None,
                    line: None,
                });
            }
        }
        self.publish_status(&s);
        drop(s);
        self.follow_on(Some(generation), first, events, news);
        of_the_reset
    }

    /// Follows the events of a CPC on a thread of its own ([`Se::follow`]),
    /// after those taken already, `first`.
    fn follow_on(
        self: &Arc<Self>,
        generation: Option<u64>,
        first: Vec<CpcEvent>,
        events: Receiver<CpcEvent>,
        news: Arc<News>,
    ) {
        let se = Arc::clone(self);
        let _ = thread::Builder::new()
            .name("cpc-events".into())
            .spawn(move || se.follow(generation, first.into_iter().chain(events), &news));
    }

    /// Says an FE message: a `message` event, and the log (D244 Q1). A
    /// message that tells of the CPC or of the SE itself is said by
    /// [`Se::say_hardware`] instead.
    pub(crate) fn say(&self, m: api::Message) {
        self.log(m.clone());
        self.events
            .publish(EventType::Message, |e| e.message = Some(m));
    }

    /// Says what became of a CPU, in `ferrite run`'s words, when it entered
    /// a disabled wait (FE0210W), or the check-stop state (FE0226W) or met
    /// what Ferrite does not implement (FE0212E), which are the machine's
    /// own and so hardware messages (D244 Q2). Only what the CPC reports
    /// is said, not the state in which the SE finds a CPC that runs. The
    /// run of `ferrite run --api` says it itself.
    fn say_ended(&self, cpu: u16, cpus: usize, report: &Report) {
        let Report::Ended(ended) = report else {
            return;
        };
        if self.starter.within() || matches!(ended, Ended::Stopped { .. }) {
            return;
        }
        let (m, _) = reason(ended, cpu, u16::try_from(cpus).unwrap_or(u16::MAX));
        let m = api::Message {
            cpu: u8::try_from(cpu).ok().map(api::CpuAddress),
            ..message(&m)
        };
        match ended {
            Ended::DisabledWait { .. } => self.say(m),
            _ => self.say_hardware(m),
        }
    }

    /// The CPC's events until they end: while it is the SE's, of the
    /// held CPC `generation`, the CPUs' reports change their states; its
    /// messages are published, of a CPC let go as well, whose power-off
    /// tells its progress (D240 B3); a late part of an order is no longer
    /// pending. Each is news of it.
    fn follow(
        self: &Arc<Self>,
        generation: Option<u64>,
        events: impl Iterator<Item = CpcEvent>,
        news: &News,
    ) {
        for event in events {
            news.heard(&event);
            let mut s = self.state();
            if Some(s.generation) != generation {
                drop(s);
                if let CpcEvent::Message(m) = &event {
                    self.say_hardware(message(m));
                }
                continue;
            }
            match event {
                CpcEvent::Cpu { cpu, report } => {
                    if let Some(c) = s.cpus.iter_mut().find(|c| c.address == address(cpu)) {
                        reported(c, &report);
                        s.settle();
                        self.publish_status(&s);
                    }
                    let cpus = s.cpus.len();
                    drop(s);
                    self.say_ended(cpu, cpus, &report);
                }
                CpcEvent::Late { order, cpu } => {
                    s.pending.done(order, cpu);
                    s.mark_pending();
                    self.publish_status(&s);
                }
                // The CPC's own: a W, E or F one is a hardware message
                // (D244 Q2).
                CpcEvent::Message(m) => self.say_hardware(message(&m)),
                // Before the stop's message, and both before the CPUs'
                // stop (D242).
                CpcEvent::CompareHit(h) => {
                    self.events.publish(EventType::CompareHit, |e| {
                        e.compare_hit = Some(compare::hit(&h));
                    });
                }
                CpcEvent::Console { device, output } => self.console_output(&mut s, device, output),
                CpcEvent::Diagnose {
                    cpu,
                    id,
                    text,
                    buffer,
                } => {
                    let cpc = s.held.as_ref().map(|h| Arc::clone(&h.cpc));
                    drop(s);
                    if let Some(cpc) = cpc {
                        self.program(cpc, cpu, id, text, buffer.is_some());
                    }
                }
            }
        }
        let mut s = self.state();
        if Some(s.generation) == generation && s.held.as_ref().is_some_and(|h| h.cpc.lost()) {
            s.name = CpcStateName::StatusCheck;
            self.publish_status(&s);
        }
    }

    /// Lets the CPC go and ends it by its power-off: the SE waits as long
    /// as the CPC says that its power-off goes on, up to `[se]
    /// power_off_limit` in all ([`wait`], D240 B3), then for its process's
    /// end within [`POWER_OFF_BOUND`], and until its media are free: what
    /// comes next, an image taken off or another CPC process, uses them. A
    /// process the SE started that does neither is killed (D228 Q2,
    /// FE0807W). One it took over cannot be: the CPC stays the SE's then,
    /// `status-check`, to be powered off again, and the error is why
    /// (FE0846E). A CPC whose connection is lost is looked for by its
    /// files, so that its power-off goes over a new one (D229 Q6). The
    /// messages of its end go to `said`.
    fn end_cpc(self: &Arc<Self>, said: &mut Vec<api::Message>) -> Result<(), String> {
        let held = {
            let mut s = self.state();
            s.generation += 1;
            s.held.take()
        };
        let Some(mut held) = held else {
            return Ok(());
        };
        if held.cpc.lost()
            && let Some(found) = self.starter.find()
        {
            held.cpc = found.cpc;
            held.news = News::new();
            // The process held has ended: the one found is another's.
            if held
                .process
                .as_mut()
                .is_none_or(|p| p.ended_within(Duration::ZERO))
            {
                held.process = found.process;
            }
            self.follow_on(None, Vec::new(), found.events, Arc::clone(&held.news));
        }
        let (tx, rx) = mpsc::channel();
        let cpc = Arc::clone(&held.cpc);
        let id = self.next_order();
        let _ = thread::Builder::new()
            .name("power-off".into())
            .spawn(move || {
                let _ = tx.send(cpc.order(Order::new(id, OrderKind::PowerOff)));
            });
        let off = wait(&rx, &held.news, POWER_OFF_BOUND, self.power_off_limit);
        let bound = POWER_OFF_BOUND.as_secs();
        let why = match off {
            Off::Answered(messages) => {
                said.extend(messages.iter().map(message));
                held.process
                    .as_mut()
                    .is_some_and(|p| !p.ended_within(POWER_OFF_BOUND))
                    .then(|| {
                        (
                            format!("it did not end within {bound} s of its power-off's reply"),
                            true,
                        )
                    })
            }
            Off::Lost => held
                .process
                .as_mut()
                .is_some_and(|p| !p.ended_within(POWER_OFF_BOUND))
                .then(|| {
                    (
                        format!(
                            "its connection ended during its power-off, and it did not end \
                             within {bound} s"
                        ),
                        false,
                    )
                }),
            Off::Silent => Some((
                format!("it said nothing for {bound} s during its power-off"),
                false,
            )),
            Off::Limit(limit) => Some((
                format!(
                    "its power-off took longer than [se] power_off_limit, {} s",
                    limit.as_secs()
                ),
                false,
            )),
        };
        if let (Some(p), Some((why, closed))) = (&mut held.process, why) {
            let progress = held.news.progress();
            if !p.kill() {
                let m = not_ended(&why, progress.as_deref());
                let text = m.text.clone();
                self.say_hardware(m);
                let mut s = self.state();
                s.held = Some(held);
                s.name = CpcStateName::StatusCheck;
                self.publish_status(&s);
                return Err(text);
            }
            // A hardware message as well as the job's (D244 Q2).
            let m = killed(&why, closed, progress.as_deref());
            self.say_hardware(m.clone());
            said.push(m);
        }
        // The system releases a process's locks at its end, but not all at
        // the same moment, and Windows when it comes to it: until each
        // medium is free, for a second. What holds one longer is not this
        // CPC. The look is over at once while the process still answers on
        // its port, as one of an older Ferrite does for a moment, which has
        // no `run/cpc.lock`: so it is made again. A CPC within this process
        // ends with it.
        if !self.starter.within()
            && let Ok(directory) = self.directory()
        {
            let end = Instant::now() + lock::WAIT;
            while ferrite_system::image::operating(&directory).is_err() && Instant::now() < end {
                thread::sleep(Duration::from_millis(5));
            }
        }
        Ok(())
    }

    /// Power on (`powerOn`, D229 step 3): the SE's state alone, from
    /// `no-power` to `powered`.
    pub fn power_on(&self, origin: &Origin) -> Result<api::Job, Problem> {
        let mut s = self.state();
        if s.name != CpcStateName::NoPower {
            return Err(problem(
                ProblemType::WrongState,
                409,
                format!("the CPC is powered on ({})", s.name.name()),
            ));
        }
        // An image is put on or taken off.
        if let Some(busy) = &s.busy_job {
            return Err(self.busy(busy));
        }
        let target = format!("{}/cpcs/{}", api::V1, self.name);
        let (running, _) = self
            .jobs
            .start(&self.events, "powerOn", &target, origin, false);
        s.name = CpcStateName::Powered;
        self.publish_status(&s);
        self.jobs
            .end(&self.events, &running.id, Outcome::Succeeded(Vec::new()));
        Ok(self.jobs.get(&running.id).expect("the job just ended"))
    }

    /// The power-on reset (`powerOnReset`): checked here, carried out by
    /// a job.
    pub fn power_on_reset(
        self: &Arc<Self>,
        request: &api::PowerOnResetRequest,
        origin: &Origin,
    ) -> Result<api::Job, Problem> {
        if self.starter.within() {
            return Err(problem(ProblemType::WrongState, 409, WITHIN));
        }
        // Without one, the CPC's activation profile (D241 Q1), as for
        // `activate`.
        let profile = request
            .reset_profile
            .clone()
            .unwrap_or_else(|| self.state().settings.activation_profile().to_owned());
        if !profile_name(&profile) {
            return Err(Problem::invalid(vec![api::FieldError::member(
                &api::Pointer::root().child("reset_profile"),
                "not a profile's name",
            )]));
        }
        if let Some(slot) = &request.iocds
            && !slot_name(slot)
        {
            return Err(Problem::invalid(vec![api::FieldError::member(
                &api::Pointer::root().child("iocds"),
                "not an IOCDS slot's name: 1 to 8 letters and digits, as A0",
            )]));
        }
        let directory = self
            .directory()
            .map_err(|e| problem(ProblemType::NotFound, 404, e))?;
        let reset_profile = directory
            .reset_profile(&profile)
            .map_err(|e| problem(ProblemType::NotFound, 404, e))?;
        // The slot named instead of the profile's must have an IOCDS or
        // its source, as the SE builds one from its source before the CPC
        // process starts (D242 Q4).
        let slot = match &request.iocds {
            Some(slot) => {
                let held = ["iocds", "iocp"]
                    .iter()
                    .any(|kind| directory.slot_file(slot, kind).is_file());
                if !held {
                    return Err(problem(
                        ProblemType::NotFound,
                        404,
                        format!(
                            "IOCDS slot {slot}: there is neither iocds/{slot}.iocds nor its source iocds/{slot}.iocp"
                        ),
                    ));
                }
                slot.clone()
            }
            None => reset_profile.iocds,
        };
        self.images_there()?;
        self.refresh();
        let mut s = self.state();
        match &s.name {
            CpcStateName::NoPower => {
                return Err(problem(
                    ProblemType::WrongState,
                    409,
                    "the CPC has no power: power it on first",
                ));
            }
            _ if s.busy_job.is_some() => {
                return Err(self.busy(s.busy_job.as_deref().unwrap_or_default()));
            }
            CpcStateName::Operating if s.system_operating() && request.force != Some(true) => {
                return Err(problem(
                    ProblemType::SystemOperating,
                    409,
                    "a system is up: a CPU operates and is not in a disabled wait",
                ));
            }
            _ => {}
        }
        let target = format!("{}/cpcs/{}", api::V1, self.name);
        let (running, job) = self
            .jobs
            .start(&self.events, "powerOnReset", &target, origin, false);
        s.busy_job = Some(running.id.clone());
        self.publish_status(&s);
        drop(s);
        let se = Arc::clone(self);
        let named = request.iocds.clone();
        let reset = LastReset {
            reset_profile: Some(profile.clone()),
            iocds: Some(slot),
            time: None,
        };
        let id = running.id.clone();
        thread::Builder::new()
            .name("power-on-reset".into())
            .spawn(move || se.run_power_on_reset(&running, &profile, named.as_deref(), reset))
            .map_err(|e| self.not_started(&id, &e))?;
        Ok(job)
    }

    /// Ends the job `id`, with which the CPC is busy, whose thread the host
    /// did not start: the CPC is not busy with it, and the job has failed.
    fn not_started(&self, id: &str, why: &std::io::Error) -> Problem {
        let p = crate::failed(format!("the job's thread: {why}"));
        let mut s = self.state();
        s.done(id);
        self.publish_status(&s);
        drop(s);
        self.jobs
            .end(&self.events, id, Outcome::Failed(p.clone(), Vec::new()));
        p
    }

    fn run_power_on_reset(
        self: &Arc<Self>,
        running: &Running,
        profile: &str,
        iocds: Option<&str>,
        reset: LastReset,
    ) {
        let _power = self.power.lock().unwrap_or_else(PoisonError::into_inner);
        let mut said = Vec::new();
        let outcome = match self.reset_cpc(running, profile, iocds, reset, &mut said) {
            Ok(()) => Outcome::Succeeded(said),
            Err(StartError::Cancelled) => Outcome::Cancelled(said),
            Err(StartError::Failed(why)) => Outcome::Failed(reset_failed(why), said),
        };
        let mut s = self.state();
        s.done(&running.id);
        self.publish_status(&s);
        drop(s);
        self.jobs.end(&self.events, &running.id, outcome);
    }

    /// The power-on reset of the job `running`, a power-on reset's or an
    /// activation's, with the power lock held: the IOCDS slot that `reset`
    /// names made ready (D242 Q4), before anything ends, so that a slot
    /// that cannot be used leaves the CPC as it is; then the CPC process
    /// that runs ends, and one started by the reset profile `profile`
    /// (with the IOCDS slot `iocds`, if named) is the SE's, reset as
    /// `reset` says; its messages are added to `said`. The CPC is
    /// `powered` where none serves then.
    fn reset_cpc(
        self: &Arc<Self>,
        running: &Running,
        profile: &str,
        iocds: Option<&str>,
        reset: LastReset,
        said: &mut Vec<api::Message>,
    ) -> Result<(), StartError> {
        let started = if running.cancelled() {
            Err(StartError::Cancelled)
        } else {
            if let Some(slot) = &reset.iocds {
                self.jobs.progress(
                    &self.events,
                    &running.id,
                    &format!("looking at IOCDS slot {slot}"),
                );
                self.ready_slot(slot, said).map_err(StartError::Failed)?;
            }
            self.jobs
                .progress(&self.events, &running.id, "checking the bases");
            self.check_bases(running, said)?;
            if self.state().held.is_some() {
                self.jobs
                    .progress(&self.events, &running.id, "powering the CPC off");
                self.end_cpc(said).map_err(StartError::Failed)?;
                let mut s = self.state();
                s.name = CpcStateName::Powered;
                s.cpus.clear();
                self.publish_status(&s);
            }
            self.jobs
                .progress(&self.events, &running.id, "starting the CPC process");
            self.starter.start(profile, iocds, &|| running.cancelled())
        };
        match started {
            Ok(started) => {
                let reset = LastReset {
                    time: Some(crate::now()),
                    ..reset
                };
                said.push(api::Message {
                    id: format!("FE{:04}I", number::STARTED),
                    severity: api::Severity::Info,
                    text: "the CPC process serves its CPC".into(),
                    time: Some(crate::now()),
                    cpu: None,
                    device: None,
                    acting_user: None,
                    request_id: None,
                    line: None,
                });
                // What the power-on reset says of the CPC, as a drive not
                // attached (FE0819E), is its job's too.
                let of_the_reset = self.attach(started, Some(reset));
                self.jobs.told(&self.events, &running.id, of_the_reset);
                Ok(())
            }
            Err(e) => {
                let mut s = self.state();
                if s.held.is_none() && s.name != CpcStateName::NoPower {
                    s.name = CpcStateName::Powered;
                    s.cpus.clear();
                }
                Err(e)
            }
        }
    }

    /// The step "checking the bases" of a power-on reset (D246 Part 2):
    /// the bases of the CPC's drives checked against the records of
    /// `ferrite cpc new`, hashed in full where their stamps do not vouch
    /// for them, here, before the CPC process starts, so that its
    /// power-on reset compares stamps only and it serves its CPC within
    /// [`START_BOUND`]. A hash goes as a stream, its progress the job's
    /// (FE0828I), and ends when the job is cancelled.
    /// A base found changed, or not checked, is the power-on reset's to
    /// refuse (FE0819E, that drive not attached), and a directory that
    /// cannot be read, the CPC process's to say. Done while a CPC still
    /// runs, so that a cancel leaves it running. An error only when the
    /// job was cancelled.
    fn check_bases(
        &self,
        running: &Running,
        said: &mut Vec<api::Message>,
    ) -> Result<(), StartError> {
        let Ok(directory) = self.directory() else {
            return Ok(());
        };
        let mut out = |m: control::Message| {
            if m.number == ferrite_command::message::number::RECIPE_PROGRESS {
                self.jobs.progress(
                    &self.events,
                    &running.id,
                    &format!("checking the bases: {}", m.text),
                );
            } else {
                said.push(message(&m));
            }
        };
        let checked =
            ferrite_system::stamp::check_cpc(&directory, false, &|| running.cancelled(), &mut out);
        if running.cancelled() {
            return Err(StartError::Cancelled);
        }
        for c in checked.unwrap_or_default() {
            if let Ok(ferrite_system::stamp::Verified::Hashed) = c.result {
                said.push(message(&c.message()));
            }
        }
        Ok(())
    }

    /// Power off (`powerOff`): checked here, carried out by a job. It ends
    /// the disruptive job that runs (D240 Q3).
    pub fn power_off(
        self: &Arc<Self>,
        request: &api::PowerOffRequest,
        origin: &Origin,
    ) -> Result<api::Job, Problem> {
        self.power_off_as("powerOff", request, origin)
    }

    /// Deactivate (`deactivate`, D229 step 3c): as power off, a job of its
    /// own name that ends the disruptive job that runs too.
    pub fn deactivate(
        self: &Arc<Self>,
        request: &api::DeactivateRequest,
        origin: &Origin,
    ) -> Result<api::Job, Problem> {
        self.power_off_as("deactivate", request, origin)
    }

    /// 409 `object-busy` for the disruptive job `id` that runs on the CPC
    /// (D240 Q3), saying the way out: its end, its cancel where it can be
    /// cancelled, which ends its script (a load's or an activation's once
    /// its script runs, a script's; D229 step 3c), or a power off, which
    /// ends it; an image's (D247 step 5c) runs without power, and its end
    /// is the only one.
    pub(crate) fn busy(&self, id: &str) -> Problem {
        let operation = self
            .jobs
            .get(id)
            .map_or_else(|| "a disruptive job".to_string(), |j| j.operation);
        let way = if operation == "activate" && self.jobs.cancellable(id) {
            format!(
                "wait for its end, cancel it (DELETE {}/jobs/{id}), which ends its wait for a \
                 client or its script, or power off, which ends it",
                api::V1
            )
        } else if operation == "addImage" && self.jobs.cancellable(id) {
            format!(
                "wait for its end, or cancel it while it fetches the release (DELETE {}/jobs/{id})",
                api::V1
            )
        } else if self.jobs.cancellable(id) {
            format!(
                "wait for its end, cancel it (DELETE {}/jobs/{id}), which ends its script, or \
                 power off, which ends it",
                api::V1
            )
        } else if matches!(operation.as_str(), "addImage" | "removeImage") {
            "wait for its end".to_string()
        } else {
            "wait for its end, or power off, which ends it".to_string()
        };
        let mut p = problem(
            ProblemType::ObjectBusy,
            409,
            format!("the disruptive job {id} ({operation}) runs on the CPC: {way}"),
        );
        p.job = Some(id.to_string());
        p
    }

    fn power_off_as(
        self: &Arc<Self>,
        operation: &str,
        request: &api::PowerOffRequest,
        origin: &Origin,
    ) -> Result<api::Job, Problem> {
        self.refresh();
        let mut s = self.state();
        if s.name == CpcStateName::NoPower {
            return Err(problem(
                ProblemType::WrongState,
                409,
                "the CPC has no power",
            ));
        }
        if s.name == CpcStateName::Operating && s.system_operating() && request.force != Some(true)
        {
            return Err(problem(
                ProblemType::SystemOperating,
                409,
                "a system is up: a CPU operates and is not in a disabled wait; power off with \
                 force to end it",
            ));
        }
        if let Some(busy) = &s.busy_job {
            self.jobs.interrupt(busy);
            // A script's wait or pause that waits for ever ends now.
            self.events.wake();
        }
        let target = format!("{}/cpcs/{}", api::V1, self.name);
        let (running, job) = self
            .jobs
            .start(&self.events, operation, &target, origin, false);
        // The CPC is busy with it, so that no power-on reset starts a CPC
        // while it ends.
        s.busy_job = Some(running.id.clone());
        self.publish_status(&s);
        drop(s);
        let se = Arc::clone(self);
        let id = running.id.clone();
        thread::Builder::new()
            .name("power-off".into())
            .spawn(move || {
                let _power = se.power.lock().unwrap_or_else(PoisonError::into_inner);
                let mut said = Vec::new();
                let ended = se.end_cpc(&mut said);
                let mut s = se.state();
                if ended.is_ok() {
                    s.name = CpcStateName::NoPower;
                    s.cpus.clear();
                    s.last_reset = None;
                    s.loaded = None;
                }
                s.done(&running.id);
                se.publish_status(&s);
                drop(s);
                let outcome = match ended {
                    Ok(()) => Outcome::Succeeded(said),
                    Err(why) => Outcome::Failed(power_off_failed(why), said),
                };
                se.jobs.end(&se.events, &running.id, outcome);
            })
            .map_err(|e| self.not_started(&id, &e))?;
        Ok(job)
    }

    /// Takes over the CPC that runs already, at the SE's start (D227
    /// (4)): whether one answered.
    pub(crate) fn find(self: &Arc<Self>) -> bool {
        match self.starter.find() {
            Some(found) => {
                {
                    let mut s = self.state();
                    // A CPC that serves has had its power-on reset.
                    s.name = CpcStateName::NotOperating;
                }
                self.attach(found, None);
                true
            }
            None => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicBool, Ordering};

    use super::*;

    fn cpu(state: CpuStateName, disabled: bool) -> api::CpuState {
        api::CpuState {
            address: CpuAddress(0),
            state,
            wait: Some(disabled),
            disabled_wait: Some(disabled),
            psw: None,
            stopped_by: None,
            test: None,
            pending: None,
            rate: None,
            instructions: None,
            utilization: None,
            busy_ms: None,
            step: None,
        }
    }

    #[test]
    fn measures_stand_three_sample_seconds_of_their_cpc() {
        let measured = crate::events::Measured {
            utilization: vec![(CpuAddress(0), 100.0)],
            io_rate: Some(0.0),
        };
        let at = Instant::now();
        let kept = (7, at, measured.clone());
        assert_eq!(standing(Some(&kept), 7, at), Some(&measured));
        let late = at + crate::events::MEASURES_STAND;
        assert_eq!(
            standing(Some(&kept), 7, late - Duration::from_millis(1)),
            Some(&measured)
        );
        // A CPC whose `Status` no longer answers: none, not 100 % for ever.
        assert_eq!(standing(Some(&kept), 7, late), None);
        // Another CPC process's.
        assert_eq!(standing(Some(&kept), 8, at), None);
        assert_eq!(standing(None, 7, at), None);
    }

    #[test]
    fn the_image_state_by_its_cpus() {
        use CpuStateName::*;
        let on = CpcStateName::NotOperating;
        let st = |cpus: &[api::CpuState], operated| image_state(&on, cpus, operated);
        assert_eq!(st(&[], false), ImageStateName::NotActivated);
        assert_eq!(
            image_state(&CpcStateName::Powered, &[cpu(Stopped, false)], false),
            ImageStateName::NotActivated
        );
        assert_eq!(
            st(&[cpu(Stopped, false)], false),
            ImageStateName::NotOperating
        );
        assert_eq!(st(&[cpu(Stopped, false)], true), ImageStateName::Stopped);
        assert_eq!(
            st(&[cpu(Operating, true), cpu(Stopped, false)], true),
            ImageStateName::DisabledWait
        );
        assert_eq!(
            st(&[cpu(Operating, true), cpu(Operating, false)], true),
            ImageStateName::Operating
        );
        assert_eq!(st(&[cpu(Load, false)], false), ImageStateName::Loading);
        assert_eq!(
            st(&[cpu(CheckStop, false), cpu(CheckStop, false)], true),
            ImageStateName::CheckStopped
        );
        assert_eq!(
            st(&[cpu(CheckStop, false), cpu(Stopped, false)], true),
            ImageStateName::Stopped
        );
    }

    #[test]
    fn a_report_changes_the_cpus_state() {
        let mut c = cpu(CpuStateName::Stopped, false);
        reported(&mut c, &Report::Running);
        assert_eq!(
            (c.state.clone(), c.wait),
            (CpuStateName::Operating, Some(false))
        );
        reported(
            &mut c,
            &Report::Ended(Ended::DisabledWait {
                psw: [0, 2, 0, 0, 0, 0, 0, 0x11],
            }),
        );
        assert_eq!(c.disabled_wait, Some(true));
        assert_eq!(c.psw, Some(Hex::new("0002000000000011")));
        reported(
            &mut c,
            &Report::Ended(Ended::Stopped {
                by: control::StoppedBy::Operator,
                psw: None,
                step: None,
            }),
        );
        assert_eq!(
            (c.state.clone(), c.stopped_by.clone(), c.psw.clone()),
            (CpuStateName::Stopped, Some(api::StoppedBy::Operator), None)
        );
        assert_eq!(c.step, None);
        // The end of a step, with what the CPU did in it (D263), until it
        // runs again.
        let step = control::StepRecord {
            before: Vec::new(),
            executed: vec![control::StepInstruction {
                address: 0x1000,
                bytes: vec![0x18, 0x12],
                relative: false,
            }],
            none: None,
            registers: Vec::new(),
            after: Vec::new(),
        };
        reported(
            &mut c,
            &Report::Ended(Ended::Stopped {
                by: control::StoppedBy::Step,
                psw: Some([0; 8]),
                step: Some(Box::new(step)),
            }),
        );
        let lines = vec!["001000  1812          LR    1,2".to_owned()];
        assert_eq!(c.step, Some(lines));
        reported(&mut c, &Report::Running);
        assert_eq!(c.step, None);
    }

    /// A reply to the power-off with one message.
    fn powered_off() -> Result<Reply, Refused> {
        Ok(Reply {
            id: 1,
            kind: ReplyKind::PoweredOff {
                messages: vec![control::Message::info(715, "off")],
                failed: false,
            },
        })
    }

    /// News of the power-off's progress.
    fn told(news: &News, text: &str) {
        news.heard(&CpcEvent::Message(control::Message::info(
            control::number::CPC_POWERING_OFF,
            text,
        )));
    }

    #[test]
    fn the_se_waits_for_a_power_off_while_it_hears_of_it() {
        let ms = Duration::from_millis;
        // The reply in time.
        let (tx, rx) = mpsc::channel();
        let news = News::new();
        let sender = thread::spawn(move || {
            thread::sleep(ms(20));
            tx.send(powered_off()).unwrap();
        });
        assert_eq!(
            wait(&rx, &news, ms(5000), None),
            Off::Answered(vec![control::Message::info(715, "off")])
        );
        sender.join().unwrap();
        // Nothing heard: silent once the bound is over.
        let (tx, rx) = mpsc::channel::<Result<Reply, Refused>>();
        let began = Instant::now();
        assert_eq!(wait(&rx, &news, ms(50), None), Off::Silent);
        assert!(began.elapsed() >= ms(50));
        // News older than the power-off does not shorten it.
        thread::sleep(ms(60));
        let began = Instant::now();
        assert_eq!(wait(&rx, &news, ms(50), None), Off::Silent);
        assert!(began.elapsed() >= ms(50));
        // News every 10 ms keeps it waiting past the bound, to the reply.
        let news2 = News::new();
        let (feeding, fed) = (Arc::clone(&news2), Arc::new(AtomicBool::new(true)));
        let going = Arc::clone(&fed);
        let feeder = thread::spawn(move || {
            let began = Instant::now();
            while going.load(Ordering::SeqCst) {
                told(&feeding, &format!("{} ms", began.elapsed().as_millis()));
                thread::sleep(ms(10));
            }
        });
        let replier = {
            let tx = tx.clone();
            thread::spawn(move || {
                thread::sleep(ms(200));
                tx.send(powered_off()).unwrap();
            })
        };
        let began = Instant::now();
        assert!(matches!(wait(&rx, &news2, ms(50), None), Off::Answered(_)));
        assert!(began.elapsed() >= ms(200));
        replier.join().unwrap();
        // The same news, with a limit: the limit ends it.
        let began = Instant::now();
        assert_eq!(
            wait(&rx, &news2, ms(50), Some(ms(120))),
            Off::Limit(ms(120))
        );
        assert!(began.elapsed() >= ms(120));
        assert!(news2.progress().unwrap().ends_with(" ms"));
        // A limit beyond the clock is none.
        let replier = {
            let tx = tx.clone();
            thread::spawn(move || {
                thread::sleep(ms(80));
                tx.send(powered_off()).unwrap();
            })
        };
        assert!(matches!(
            wait(&rx, &news2, ms(50), Some(Duration::MAX)),
            Off::Answered(_)
        ));
        replier.join().unwrap();
        fed.store(false, Ordering::SeqCst);
        feeder.join().unwrap();
        // The connection ends without the reply: a refusal, or no sender.
        tx.send(Err(Refused {
            id: 1,
            text: "FE0711E".into(),
        }))
        .unwrap();
        assert_eq!(wait(&rx, &news, ms(5000), None), Off::Lost);
        drop(tx);
        assert_eq!(wait(&rx, &news, ms(5000), None), Off::Lost);
    }

    #[test]
    fn news_is_any_event_and_progress_its_fe0717i() {
        let news = News::new();
        assert_eq!(news.progress(), None);
        let before = news.at();
        thread::sleep(Duration::from_millis(5));
        news.heard(&CpcEvent::Cpu {
            cpu: 0,
            report: Report::Running,
        });
        assert!(news.at() > before);
        assert_eq!(news.progress(), None);
        news.heard(&CpcEvent::Message(control::Message::info(505, "x")));
        assert_eq!(news.progress(), None);
        told(&news, "the power-off goes on (10 s)");
        assert_eq!(
            news.progress().as_deref(),
            Some("the power-off goes on (10 s)")
        );
    }

    #[test]
    fn the_kill_names_why_and_the_last_progress() {
        let m = killed(
            "it said nothing for 60 s during its power-off",
            false,
            Some("p"),
        );
        assert_eq!(m.id, "FE0807W");
        assert_eq!(
            m.text,
            "the CPC process was killed: it said nothing for 60 s during its power-off; its \
             media may not have taken their last changes; the last progress it told \
             (FE0717I): p"
        );
        let m = killed("x", true, None);
        assert_eq!(
            m.text,
            "the CPC process was killed: x; its media were closed before"
        );
    }

    /// A starter that finds and starts no CPC, with the order counter
    /// `shared` if one is given.
    struct Counting(Option<Arc<AtomicU64>>);

    impl Starter for Counting {
        fn find(&self) -> Option<Started> {
            None
        }

        fn start(
            &self,
            _: &str,
            _: Option<&str>,
            _: &dyn Fn() -> bool,
        ) -> Result<Started, StartError> {
            Err(StartError::Cancelled)
        }

        fn orders(&self) -> Arc<AtomicU64> {
            match &self.0 {
                Some(shared) => Arc::clone(shared),
                None => Arc::new(AtomicU64::new(1)),
            }
        }
    }

    fn config() -> crate::Config {
        crate::Config {
            name: "TEST".into(),
            model: "3033".into(),
            serial: Some("000001".into()),
            dir: PathBuf::from("unused"),
            settings: None,
            listen: "127.0.0.1:0".into(),
            host_names: Vec::new(),
            allow_origins: Vec::new(),
            power_off_limit: None,
            version: "0.0.0-test".into(),
            commit: None,
            new_token: false,
            show_token: false,
            records: None,
        }
    }

    #[test]
    fn the_orders_are_numbered_by_the_starter_s_counter() {
        // Of its own, from 1 (`ferrite se`).
        let se = Se::new(&config(), Box::new(Counting(None)));
        assert_eq!((se.next_order(), se.next_order()), (1, 2));
        // Shared with `ferrite run --api`'s operator (D229 step 3e): an
        // order of the run takes a number the SE does not give.
        let shared = Arc::new(AtomicU64::new(41));
        let se = Se::new(&config(), Box::new(Counting(Some(Arc::clone(&shared)))));
        assert_eq!(se.next_order(), 41);
        assert_eq!(shared.fetch_add(1, std::sync::atomic::Ordering::SeqCst), 42);
        assert_eq!(se.next_order(), 43);
        assert!(!se.starter.within());
    }

    /// The 409 `object-busy` names the job and the way out (D240 Q3): its
    /// cancel only while it runs and can be cancelled.
    #[test]
    fn object_busy_says_the_way_out() {
        let se = Se::new(&config(), Box::new(Counting(None)));
        let origin = Origin::default();
        let (por, _) = se
            .jobs
            .start(&se.events, "powerOnReset", "/cpcs/TEST", &origin, false);
        let (script, _) = se
            .jobs
            .start(&se.events, "runScript", "/cpcs/TEST", &origin, true);
        let detail = |id: &str| {
            let p = se.busy(id);
            assert_eq!((p.status, p.job.as_deref()), (Some(409), Some(id)));
            p.detail.unwrap_or_default()
        };
        assert_eq!(
            detail(&por.id),
            "the disruptive job 1 (powerOnReset) runs on the CPC: wait for its end, or \
             power off, which ends it"
        );
        assert_eq!(
            detail(&script.id),
            "the disruptive job 2 (runScript) runs on the CPC: wait for its end, cancel it \
             (DELETE /api/v1/jobs/2), which ends its script, or power off, which ends it"
        );
        se.jobs
            .end(&se.events, &script.id, Outcome::Succeeded(Vec::new()));
        assert!(!detail(&script.id).contains("cancel it"));
    }
}
