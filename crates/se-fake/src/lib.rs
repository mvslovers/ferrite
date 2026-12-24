//! A fake SE for tests (D128): the real API on a real TCP port of the
//! loopback, read and written by Ferrite's own codec (`crates/http`),
//! with the state, the errors, the slowness and the drops a test
//! scripts, which the real SE does not easily give. `ferritectl`'s tests
//! use it. Each request but the version's presents the SE's token
//! ([`World::token`]), or is 401 as at the real SE (D248).
//!
//! It serves what its clients use so far: the version, the CPCs, activate,
//! load, power-on, a power-on reset, deactivate, power-off and a script
//! as jobs, a script's job cancelled, the SE's settings for a CPC, the
//! images, an image and its CPUs, a CPC's log ([`World::log`]), the CPU
//! orders (start, stop, restart, interrupt, check-stop, store status) and
//! the system reset, a CPC's machine ([`FakeMachine`]: a CPU's registers,
//! storage and the storage keys displayed and altered, the address
//! compares, the rate control, the trace, and a dump as a job with its
//! parts), the consoles and their output, a
//! line typed and CANCEL at the integrated console (a read that waits
//! started by the test, [`World::read`]), a medium mounted and unmounted
//! and an offload owed on a device of [`World::devices`], the
//! jobs, the hardware messages, the event stream (`/events`), a TN3270
//! session's tunnel (`/cpcs/{cpc}/tn3270`) relayed to the server at the
//! address the test gives the CPC's `tn3270`, a CPC's devices and one of
//! them as the test gives them ([`World::devices`]), the configuration files
//! the editors write with their ETags (cpc.toml, the
//! profiles, the IOCP source, the device map and its entries), the
//! list of a kind's profiles, with their descriptions, the IOCDS
//! slots (listed and read with their ETags, write-protected, erased,
//! built or checked as a job, their reports and IOCDS), the media
//! libraries ([`World::media`]: the files listed, downloaded, uploaded
//! after `100 Continue` and deleted, with their ETags) with the DASD jobs
//! on their files, and a CPC's dumps listed. That is every operation of
//! the document; one a later document adds is answered with 501. A job
//! runs for
//! [`World::job_time`], says what it does when a test asks
//! ([`World::progress`]), and then does what it was for, ending with
//! [`World::job_messages`]; a clock settles the jobs due. Each change is an event (a job's start and end, the CPC's
//! status with them and with each order that changes a CPU, a console
//! line, a hardware message added or deleted, a device's medium),
//! kept in a buffer of [`World::events_kept`] as the real SE keeps
//! 10,000, so that `Ferrite-Event-Sequence` grows as the real SE's does
//! and a stream resumed with `since` gets what it missed, or a `gap`.

use std::collections::{BTreeMap, VecDeque};
use std::io::{self, BufReader, Read, Write};
use std::net::{Shutdown, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use ferrite_http::body::BodyReader;
use ferrite_http::head::{
    Framing, Limits, RequestHead, ResponseHead, read_request_head, write_continue,
    write_response_head,
};
use ferrite_http::host::Authority;
use ferrite_http::ws::{self, FrameWriter, Message, MessageReader, Opcode, Role};
use ferrite_se_api::{
    ACTING_USER, ActivateRequest, ApiToken, Check, ClientFrame, Console, ConsoleBackend,
    ConsoleInputRequest, ConsoleLine, ConsoleRead, Cpc, CpcStateName, CpcSummary, CpuState,
    CpuStateName, Device, DeviceFile, DeviceMedium, DeviceNumber, EVENT_SEQUENCE, ErrorFrame,
    ErrorTag, Event, EventSubscribe, EventType, FieldError, Gap, GapReason, HardwareMessage,
    HardwareMessageChange, Host, ImageStateName, JSON, Job, JobState, LastReset, Library,
    LineSource, ListJobsQuery, LoadChoice, LoadRequest, MediaLibrary, Medium, Operation,
    OptionalCpu, PROBLEM_JSON, PathParams, Pointer, Problem, ProblemType, ProfileKind,
    ProfileSummary, Query, REQUEST_ID, ResetRequest, Route, RunScriptRequest, ServerFrame,
    Severity, SinceQuery, StoreResult, Subscribed, SubscribedTag, System, SystemCheck, TEXT, TOML,
    TomlDocument, Topic, Version, route,
};
use serde::Serialize;
use serde::de::DeserializeOwned;

mod iocds;
mod machine;
mod media;
mod tasks;

pub use machine::{FakeDump, FakeMachine, FakeRegisters, STORAGE};
pub use media::{FakeMedium, UPLOAD_LIMIT};

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// A console of a CPC, with the lines it has written.
#[derive(Clone, Debug)]
pub struct FakeConsole {
    /// The CPC.
    pub cpc: String,
    /// The console: its `read_waiting` and `typed_ahead` as the fake SE
    /// keeps them.
    pub console: Console,
    /// Its lines, oldest first.
    pub lines: Vec<ConsoleLine>,
    /// What was typed ahead for the next reads, oldest first: a line, or
    /// `None` for a CANCEL.
    pub typed: VecDeque<Option<String>>,
}

/// The lines typed ahead at most, as the real console holds them.
pub const TYPED_AHEAD: usize = 16;

/// What a job does when it ends well.
#[derive(Clone, Debug)]
enum Effect {
    Activate {
        cpc: String,
        load: Option<String>,
    },
    Load {
        cpc: String,
        image: String,
        profile: String,
    },
    /// The CPC process ends: no power, its images not activated.
    PowerOff {
        cpc: String,
    },
    /// The CPC process starts: powered, not reset.
    PowerOn {
        cpc: String,
    },
    /// A power-on reset with the reset profile and the IOCDS slot: no
    /// CPU operating, the images activated and not loaded, the reset as
    /// `last_reset`.
    PowerOnReset {
        cpc: String,
        profile: String,
        iocds: Option<String>,
    },
    /// A script's steps: the test says what they did, through the
    /// world.
    Script {
        cpc: String,
    },
    /// A dump of the CPC's machine as it is at the job's end, with the
    /// id taken at the order; the job's result names it.
    Dump {
        cpc: String,
        id: String,
    },
    /// A build of an IOCDS slot from its source: the IOCDS and the
    /// report written, or with `check` the report in the job's result
    /// alone.
    Build {
        cpc: String,
        slot: String,
        check: bool,
    },
    /// A DASD job's (`newDasd`, `checkDasd`, `copyDasd`): its files held
    /// while it runs, and at its end the volume made or copied, or a
    /// check's result.
    Dasd {
        cpc: String,
        work: media::DasdWork,
    },
    /// A system put on the CPC as the image (`addImage`): its image takes
    /// the place of the CPC's own.
    AddImage {
        cpc: String,
        image: String,
        system: String,
        version: Option<String>,
        /// Whether the job fetches the release first.
        fetched: bool,
    },
    /// A system's release fetched (`fetchRelease`), which is no CPC's:
    /// `cpc` is the SE's, which its events name.
    Fetch {
        cpc: String,
        system: String,
    },
    /// The image taken off (`removeImage`): the CPC's own is back.
    RemoveImage {
        cpc: String,
        image: String,
    },
}

impl Effect {
    /// The CPC the job is for.
    fn cpc(&self) -> &str {
        match self {
            Self::Activate { cpc, .. }
            | Self::Load { cpc, .. }
            | Self::PowerOff { cpc }
            | Self::PowerOn { cpc }
            | Self::PowerOnReset { cpc, .. }
            | Self::Script { cpc }
            | Self::Dump { cpc, .. }
            | Self::Build { cpc, .. }
            | Self::Dasd { cpc, .. }
            | Self::AddImage { cpc, .. }
            | Self::Fetch { cpc, .. }
            | Self::RemoveImage { cpc, .. } => cpc,
        }
    }

    /// Whether the job can be cancelled, as the real SE's: a script's, and
    /// the fetch of a release, also `addImage`'s, whose job is all fetch
    /// here.
    /// Power-on, the power-on reset, power-off and deactivate, a dump
    /// and a build cannot; activate and load can once their script runs
    /// at the real SE, which the fake SE does not run.
    fn cancellable(&self) -> bool {
        matches!(
            self,
            Self::Script { .. } | Self::Fetch { .. } | Self::AddImage { fetched: true, .. }
        )
    }

    /// Whether the job makes the CPC busy: not a dump (D246 step 1b-1),
    /// a build of an IOCDS slot, a DASD job or the fetch of a release,
    /// as the real SE's.
    fn disruptive(&self) -> bool {
        !matches!(
            self,
            Self::Dump { .. } | Self::Build { .. } | Self::Dasd { .. } | Self::Fetch { .. }
        )
    }
}

/// A job not ended yet.
#[derive(Clone, Debug)]
struct Pending {
    id: String,
    ends: Instant,
    effect: Effect,
    fails: Option<Problem>,
}

/// What the fake SE holds. A test changes it between requests through
/// [`FakeSe::world`].
#[derive(Clone, Debug)]
pub struct World {
    /// The SE's instance (`Version`, `subscribed`).
    pub instance: String,
    /// The SE's token (D248): every request but `GET /api/version`
    /// presents it, or is 401 as at the real SE, an upgrade closed with
    /// it. A new one for each world, as the real SE draws one at its first
    /// start; a test sets another as a start with `--new-token` does.
    pub token: ApiToken,
    /// The API's major versions it serves (`/api/version`): `v1`.
    pub versions: Vec<String>,
    /// The last event's sequence number.
    pub sequence: u64,
    /// The events kept for a stream that resumes, the newest last.
    pub events: VecDeque<Event>,
    /// How many events are kept: 10,000, as the real SE.
    pub events_kept: usize,
    /// The CPCs.
    pub cpcs: Vec<Cpc>,
    /// The consoles.
    pub consoles: Vec<FakeConsole>,
    /// The jobs, running and ended.
    pub jobs: Vec<Job>,
    /// How long a job runs: 50 ms.
    pub job_time: Duration,
    /// The FE messages each job ends with, as the real SE's job carries
    /// them in its end's event: none by default.
    pub job_messages: Vec<ferrite_se_api::Message>,
    /// The configuration files as stored, TOML or IOCP source, by their
    /// path below the CPC: `MVS1/configuration`,
    /// `MVS1/profiles/load/default`, `MVS1/iocds/A0/source`,
    /// `MVS1/device-map` (`[device."0C0"]` its entries).
    pub files: BTreeMap<String, String>,
    /// The hardware messages, oldest first, each with its CPC: kept
    /// until deleted, across [`World::restart`], as the real SE keeps
    /// them (D244 Q2).
    pub hardware_messages: Vec<(String, HardwareMessage)>,
    /// How many hardware messages are kept: 1,000, as the real SE; the
    /// oldest is deleted for a new one beyond.
    pub hardware_kept: usize,
    /// The devices of the IOCDS in use, each with its CPC, as
    /// `listDevices` gives them, by device number: none by default, as
    /// before the power-on reset.
    pub devices: Vec<(String, Device)>,
    /// The CPCs' machines, one a CPC of [`World::with_cpc`].
    pub machines: Vec<FakeMachine>,
    /// The CPCs' logs (`getLog`, D244 Q1): the CPC and an entry, oldest
    /// first, as a test writes them.
    pub log: Vec<(String, ferrite_se_api::Message)>,
    /// The CPC processes tell the count typed ahead at the integrated
    /// console (draft.9): `console-read` has it, and comes when the count
    /// changes alone too. False for CPC processes of the private
    /// protocol's version 4, whose `console-read` comes for the PROCEED
    /// light alone, without the count; the list of the consoles has it
    /// either way. True by default.
    pub tells_typed_ahead: bool,
    /// The IOCDS slots write-protected, each with its CPC, as the SE's
    /// settings keep them (`changeIocdsSlot`): none by default.
    pub write_protected: Vec<(String, String)>,
    /// The files of the media libraries, the CPCs' and the shared one:
    /// none by default.
    pub media: Vec<FakeMedium>,
    /// The most an upload takes: [`UPLOAD_LIMIT`], as the real SE; a
    /// test makes it small for a 413.
    pub upload_limit: u64,
    /// The bytes free for an upload: none, a host that does not tell, by
    /// default; a test makes it small for a 507 `no-space`.
    pub free: Option<u64>,
    /// The host the SE runs on (`getHost`, D249 Q5): its name alone by
    /// default; a test sets what it shows.
    pub host: Host,
    /// The systems of `listSystems` (D247 step 5b), as a test sets them:
    /// none by default.
    pub systems: Vec<System>,
    /// The answers of `checkSystem`, by their system: one of `systems`
    /// without an answer fits, without a line.
    pub system_checks: Vec<SystemCheck>,
    /// The systems whose releases are on the SE's host, `fetchRelease`'s
    /// among them: none by default.
    pub releases: Vec<String>,
    /// The shadow files of the images `addImage` put on, for which
    /// `removeImage` needs `discard_changes`: gone once an image is taken
    /// off.
    pub image_shadows: Vec<String>,
    /// The other files in the directories of those images, asked about
    /// and gone with the shadow files.
    pub image_files: Vec<String>,
    pending: Vec<Pending>,
    next_job: u64,
    next_hardware: u64,
    /// The last version a write gave a medium ([`FakeMedium::version`]).
    next_medium: u64,
}

impl Default for World {
    fn default() -> Self {
        Self {
            instance: "fake-1".into(),
            token: ApiToken::parse(
                ferrite_control::Token::new()
                    .expect("the system's random source")
                    .as_str(),
            )
            .expect("a control token is an API token"),
            versions: vec!["v1".into()],
            sequence: 0,
            events: VecDeque::new(),
            events_kept: 10_000,
            cpcs: Vec::new(),
            consoles: Vec::new(),
            jobs: Vec::new(),
            job_time: Duration::from_millis(50),
            job_messages: Vec::new(),
            files: BTreeMap::new(),
            hardware_messages: Vec::new(),
            hardware_kept: 1_000,
            devices: Vec::new(),
            machines: Vec::new(),
            log: Vec::new(),
            tells_typed_ahead: true,
            write_protected: Vec::new(),
            media: Vec::new(),
            upload_limit: UPLOAD_LIMIT,
            free: None,
            host: Host {
                name: Some("fake".into()),
                ..Host::default()
            },
            systems: Vec::new(),
            system_checks: Vec::new(),
            releases: Vec::new(),
            image_shadows: Vec::new(),
            image_files: Vec::new(),
            pending: Vec::new(),
            next_job: 0,
            next_hardware: 0,
            next_medium: 0,
        }
    }
}

/// The time as the SE writes it; the fake SE's clock does not matter.
const TIME: &str = "2026-12-14T12:00:00Z";

impl World {
    /// A CPC, powered and reset, not loaded: one image of its own name
    /// with `cpus` CPUs, stopped, and the integrated console 009; the
    /// serial of the default CPU identification, as the SE gives it
    /// (D249 Q1). A test sets the CPUs' utilization, the image's I/O
    /// starts and rate and a device's starts in it, which the fake serves
    /// as they are.
    pub fn with_cpc(mut self, name: &str, cpus: u8) -> Self {
        let cpc: Cpc = serde_json::from_value(serde_json::json!({
            "name": name,
            "model": "3033",
            "serial": "000001",
            "state": "not-operating",
            "activation_profile": "default",
            "images": [{
                "name": name,
                "mode": "s370",
                "state": "not-operating",
                "cpus": (0..cpus).map(|a| serde_json::json!({
                    "address": a,
                    "state": "stopped",
                })).collect::<Vec<_>>(),
            }],
        }))
        .expect("a CPC of the document");
        self.cpcs.push(cpc);
        self.machines.push(FakeMachine::new(name, cpus));
        self.consoles.push(FakeConsole {
            cpc: name.into(),
            console: Console {
                device: DeviceNumber("009".into()),
                kind: Some("3215".into()),
                backend: ConsoleBackend::Integrated,
                read_waiting: false,
                typed_ahead: Some(0),
                connected: None,
            },
            lines: Vec::new(),
            typed: VecDeque::new(),
        });
        self
    }

    /// A device of the CPC `cpc` (as [`World::devices`]).
    pub fn with_device(mut self, cpc: &str, device: Device) -> Self {
        self.devices.push((cpc.into(), device));
        self
    }

    /// A configuration file, by its path (as [`World::files`]).
    pub fn with_file(mut self, path: &str, text: &str) -> Self {
        self.files.insert(path.into(), text.into());
        self
    }

    /// The `ETag` of the file at `path`, as the fake SE sends it.
    pub fn etag(&self, path: &str) -> Option<String> {
        self.files.get(path).map(|text| etag(text))
    }

    /// The CPC `name`.
    pub fn cpc(&mut self, name: &str) -> Option<&mut Cpc> {
        self.cpcs.iter_mut().find(|c| c.name == name)
    }

    /// Writes a line on a console, as an event.
    pub fn line(&mut self, cpc: &str, device: &str, text: &str) {
        self.write(cpc, device, text, None);
    }

    /// Writes a line that waits for the operator (`attention`), as an
    /// event.
    pub fn attention(&mut self, cpc: &str, device: &str, text: &str) {
        self.write(cpc, device, text, Some(true));
    }

    fn write(&mut self, cpc: &str, device: &str, text: &str, attention: Option<bool>) {
        let line = ConsoleLine {
            sequence: self.sequence + 1,
            time: TIME.into(),
            device: DeviceNumber(device.into()),
            source: LineSource::System,
            attention,
            text: text.into(),
        };
        self.print(cpc, line);
    }

    fn print(&mut self, cpc: &str, line: ConsoleLine) {
        let device = line.device.0.clone();
        if let Some(c) = self.console(cpc, &device) {
            c.lines.push(line.clone());
        }
        self.emit(Event {
            console: Some(line),
            ..blank(EventType::Console, cpc)
        });
    }

    /// The console `device` of the CPC `cpc`.
    pub fn console(&mut self, cpc: &str, device: &str) -> Option<&mut FakeConsole> {
        self.consoles
            .iter_mut()
            .find(|c| c.cpc == cpc && c.console.device.0 == device)
    }

    /// The system starts a read at the console `device`: the first thing
    /// typed ahead ends it at once (a line, written as the operator's;
    /// a CANCEL, with nothing written), one fewer typed ahead
    /// (`console-read`, [`World::tells_typed_ahead`]); with nothing typed
    /// ahead it waits, its PROCEED light lit (`console-read`).
    pub fn read(&mut self, cpc: &str, device: &str) {
        let Some(c) = self.console(cpc, device) else {
            return;
        };
        match c.typed.pop_front() {
            Some(typed) => {
                c.console.typed_ahead = Some(c.typed.len() as u32);
                self.counted(cpc, device);
                if let Some(text) = typed {
                    self.typed_line(cpc, device, &text);
                }
            }
            None => self.waiting(cpc, device, true),
        }
    }

    /// The PROCEED light of the console `device`, as an event, with the
    /// count typed ahead as it is then (draft.9) where the CPC process
    /// tells it.
    fn waiting(&mut self, cpc: &str, device: &str, waiting: bool) {
        let mut typed_ahead = None;
        if let Some(c) = self.console(cpc, device) {
            c.console.read_waiting = waiting;
            typed_ahead = c.console.typed_ahead;
        }
        if !self.tells_typed_ahead {
            typed_ahead = None;
        }
        self.emit(Event {
            console_read: Some(ConsoleRead {
                device: Some(DeviceNumber(device.into())),
                waiting: Some(waiting),
                typed_ahead,
            }),
            ..blank(EventType::ConsoleRead, cpc)
        });
    }

    /// The count typed ahead at the console `device` changed, the PROCEED
    /// light not: a `console-read` event with both as they are now, where
    /// the CPC process tells the count (draft.9).
    fn counted(&mut self, cpc: &str, device: &str) {
        if self.tells_typed_ahead
            && let Some(c) = self.console(cpc, device)
        {
            let waiting = c.console.read_waiting;
            self.waiting(cpc, device, waiting);
        }
    }

    /// A line the operator typed, read: written in the operator's name.
    fn typed_line(&mut self, cpc: &str, device: &str, text: &str) {
        let line = ConsoleLine {
            sequence: self.sequence + 1,
            time: TIME.into(),
            device: DeviceNumber(device.into()),
            source: LineSource::Operator,
            attention: None,
            text: text.into(),
        };
        self.print(cpc, line);
    }

    /// A line (`Some`) or CANCEL (`None`) typed at the integrated
    /// console `device`, as the real SE takes them (D49, D117): the read
    /// that waits takes it; else it is typed ahead for the next read, up
    /// to [`TYPED_AHEAD`] (`console-read` with the count,
    /// [`World::tells_typed_ahead`]), a CANCEL taking the place of the
    /// line held first, the count the same. A device that is not the integrated console is 404, and a
    /// full console 409.
    fn type_at(&mut self, cpc: &str, device: &str, typed: Option<String>) -> Result<(), Reply> {
        if self.cpc(cpc).is_none() {
            return Err(not_found(format!("no CPC {cpc}")));
        }
        let Some(c) = self
            .console(cpc, device)
            .filter(|c| c.console.backend == ConsoleBackend::Integrated)
        else {
            return Err(not_found(format!(
                "{device} is not the integrated console, {cpc}"
            )));
        };
        if c.console.read_waiting {
            self.waiting(cpc, device, false);
            if let Some(text) = typed {
                self.typed_line(cpc, device, &text);
            }
            return Ok(());
        }
        if typed.is_none() && !c.typed.is_empty() {
            c.typed[0] = None;
            return Ok(());
        }
        if c.typed.len() >= TYPED_AHEAD {
            return Err(refuse(
                ProblemType::WrongState,
                409,
                format!("{device}: 16 lines typed before have not been read yet"),
            ));
        }
        c.typed.push_back(typed);
        c.console.typed_ahead = Some(c.typed.len() as u32);
        self.counted(cpc, device);
        Ok(())
    }

    /// The CPC's status as it is now, as an event: after a test changed
    /// it through [`World::cpc`].
    pub fn status(&mut self, cpc: &str) {
        let Some(state) = self.cpcs.iter().find(|c| c.name == cpc).cloned() else {
            return;
        };
        self.emit(Event {
            status: Some(state),
            ..blank(EventType::Status, cpc)
        });
    }

    /// A hardware message of the CPC `cpc`, as the real SE says one: a
    /// `message` event, then a `hardware-message` event that adds it with
    /// the next number, which it returns; beyond [`World::hardware_kept`]
    /// the oldest is deleted, with its event.
    pub fn hardware_message(&mut self, cpc: &str, id: &str, severity: Severity, text: &str) -> u64 {
        let message = ferrite_se_api::Message {
            id: id.into(),
            severity,
            text: text.into(),
            time: Some(TIME.into()),
            cpu: None,
            device: None,
            acting_user: None,
            request_id: None,
            line: None,
        };
        self.emit(Event {
            message: Some(message.clone()),
            ..blank(EventType::Message, cpc)
        });
        self.next_hardware += 1;
        let number = self.next_hardware;
        let added = HardwareMessage { message, number };
        self.hardware_messages.push((cpc.into(), added.clone()));
        self.emit(Event {
            hardware_message: Some(HardwareMessageChange {
                added: Some(added),
                deleted: None,
            }),
            ..blank(EventType::HardwareMessage, cpc)
        });
        while self.hardware_messages.len() > self.hardware_kept {
            let (cpc, oldest) = self.hardware_messages.remove(0);
            self.hardware_deleted(&cpc, oldest.number);
        }
        number
    }

    /// The `hardware-message` event of a message deleted.
    fn hardware_deleted(&mut self, cpc: &str, number: u64) {
        self.emit(Event {
            hardware_message: Some(HardwareMessageChange {
                added: None,
                deleted: Some(number),
            }),
            ..blank(EventType::HardwareMessage, cpc)
        });
    }

    /// What the running job `id` does now, as the real SE says it: its
    /// `progress`, in an event of the job. Nothing for a job not running.
    pub fn progress(&mut self, id: &str, text: &str) {
        let Some(cpc) = self
            .pending
            .iter()
            .find(|p| p.id == id)
            .map(|p| p.effect.cpc().to_owned())
        else {
            return;
        };
        let Some(job) = self.jobs.iter_mut().find(|j| j.id == id) else {
            return;
        };
        job.progress = Some(text.into());
        let job = job.clone();
        self.emit(Event {
            job: Some(job),
            ..blank(EventType::Job, &cpc)
        });
    }

    /// The running job `id` ends now, as if its time had come: the clock
    /// settles it at its next turn. Nothing for a job not running.
    pub fn end_job(&mut self, id: &str) {
        let now = Instant::now();
        for p in self.pending.iter_mut().filter(|p| p.id == id) {
            p.ends = now;
        }
    }

    /// The running build of the IOCDS slot `slot` of `cpc`, if one runs.
    fn building(&self, cpc: &str, slot: &str) -> Option<String> {
        self.pending
            .iter()
            .find(|p| matches!(&p.effect, Effect::Build { cpc: c, slot: s, .. } if c == cpc && s == slot))
            .map(|p| p.id.clone())
    }

    /// Ends the running job `id` at once, cancelled, its effect not
    /// done, the CPC no longer busy with it: its event, and the CPC's
    /// status. Nothing for a job not running.
    fn cancelled(&mut self, id: &str) {
        let Some(at) = self.pending.iter().position(|p| p.id == id) else {
            return;
        };
        let cpc = self.pending.remove(at).effect.cpc().to_owned();
        if let Some(c) = self.cpc(&cpc)
            && c.busy_job.as_deref() == Some(id)
        {
            c.busy_job = None;
        }
        let Some(job) = self.jobs.iter_mut().find(|j| j.id == id) else {
            return;
        };
        job.state = JobState::Cancelled;
        job.ended = Some(TIME.into());
        job.progress = None;
        let job = job.clone();
        self.status(&cpc);
        self.emit(Event {
            job: Some(job),
            ..blank(EventType::Job, &cpc)
        });
    }

    /// The SE restarts as `instance`: its events begin again from 1, and
    /// neither they nor the consoles' lines are kept. With
    /// [`FakeSe::drop_connections`], a stream that resumes gets a `gap`
    /// (`instance`).
    pub fn restart(&mut self, instance: &str) {
        self.instance = instance.into();
        self.sequence = 0;
        self.events.clear();
        for console in &mut self.consoles {
            console.lines.clear();
        }
    }

    /// Numbers an event and keeps it.
    fn emit(&mut self, mut event: Event) {
        self.sequence += 1;
        event.sequence = self.sequence;
        self.events.push_back(event);
        while self.events.len() > self.events_kept {
            self.events.pop_front();
        }
    }

    /// Ends the jobs whose time has come.
    fn settle(&mut self) {
        let now = Instant::now();
        let (due, waiting): (Vec<_>, Vec<_>) = self.pending.drain(..).partition(|p| p.ends <= now);
        self.pending = waiting;
        let messages = (!self.job_messages.is_empty()).then(|| self.job_messages.clone());
        for p in due {
            // A build's result: its return code, and a check's report.
            let report = match &p.effect {
                // A source with errors: the failed build's return code
                // too, as the real SE's.
                Effect::Build { cpc, slot, check } => iocds::built(self, cpc, slot)
                    .filter(|b| p.fails.is_none() || b.return_code >= 8)
                    .map(|b| {
                        if *check {
                            serde_json::json!({ "return_code": b.return_code, "report": b.report })
                        } else {
                            serde_json::json!({ "return_code": b.return_code })
                        }
                    }),
                // A DASD job's work is done here, a check's result its
                // job's.
                Effect::Dasd { work, .. } if p.fails.is_none() => self
                    .dasd_done(work)
                    .and_then(|r| serde_json::to_value(r).ok()),
                _ => None,
            };
            if p.fails.is_none() {
                self.apply(&p.effect);
            }
            let cpc = p.effect.cpc().to_owned();
            if let Some(c) = self.cpc(&cpc)
                && c.busy_job.as_deref() == Some(p.id.as_str())
            {
                c.busy_job = None;
            }
            if let Some(job) = self.jobs.iter_mut().find(|j| j.id == p.id) {
                job.state = if p.fails.is_some() {
                    JobState::Failed
                } else {
                    JobState::Succeeded
                };
                job.ended = Some(TIME.into());
                job.progress = None;
                job.error = p.fails.clone();
                job.messages = messages.clone();
                if p.fails.is_none()
                    && let Effect::Dump { id: dump, .. } = &p.effect
                {
                    job.result = serde_json::from_value(serde_json::json!({ "dump": dump })).ok();
                }
                if p.fails.is_none()
                    && let Effect::AddImage { image, .. } = &p.effect
                {
                    job.result = serde_json::from_value(serde_json::json!({ "image": image })).ok();
                }
                if let Some(report) = &report {
                    job.result = serde_json::from_value(report.clone()).ok();
                }
                let job = job.clone();
                self.status(&cpc);
                self.emit(Event {
                    job: Some(job),
                    ..blank(EventType::Job, &cpc)
                });
            }
        }
    }

    fn apply(&mut self, effect: &Effect) {
        match effect {
            Effect::Activate { cpc, load } => {
                let Some(c) = self.cpc(cpc) else { return };
                let loaded = load.is_some();
                c.state = if loaded {
                    CpcStateName::Operating
                } else {
                    CpcStateName::NotOperating
                };
                for image in c.images.iter_mut().flatten() {
                    image.state = if loaded {
                        ImageStateName::Operating
                    } else {
                        ImageStateName::NotOperating
                    };
                    image.loaded_from.clone_from(load);
                    for (i, cpu) in image.cpus.iter_mut().enumerate() {
                        cpu.state = if loaded && i == 0 {
                            CpuStateName::Operating
                        } else {
                            CpuStateName::Stopped
                        };
                    }
                }
            }
            Effect::Load {
                cpc,
                image,
                profile,
            } => {
                let Some(c) = self.cpc(cpc) else { return };
                c.state = CpcStateName::Operating;
                for i in c.images.iter_mut().flatten().filter(|i| i.name == *image) {
                    i.state = ImageStateName::Operating;
                    i.loaded_from = Some(profile.clone());
                    for (n, cpu) in i.cpus.iter_mut().enumerate() {
                        cpu.state = if n == 0 {
                            CpuStateName::Operating
                        } else {
                            CpuStateName::Stopped
                        };
                    }
                }
            }
            Effect::PowerOff { cpc } => {
                let Some(c) = self.cpc(cpc) else { return };
                c.state = CpcStateName::NoPower;
                c.last_reset = None;
                for image in c.images.iter_mut().flatten() {
                    image.state = ImageStateName::NotActivated;
                    image.loaded_from = None;
                    for cpu in &mut image.cpus {
                        cpu.state = CpuStateName::Stopped;
                    }
                }
            }
            Effect::PowerOn { cpc } => {
                let Some(c) = self.cpc(cpc) else { return };
                c.state = CpcStateName::Powered;
            }
            Effect::AddImage {
                cpc,
                image,
                system,
                version,
                fetched,
            } => {
                if *fetched {
                    self.releases.push(system.clone());
                }
                let Some(c) = self.cpc(cpc) else { return };
                for i in c.images.iter_mut().flatten() {
                    i.name.clone_from(image);
                    i.system = Some(system.clone());
                    i.version.clone_from(version);
                }
            }
            Effect::Fetch { system, .. } => self.releases.push(system.clone()),
            Effect::RemoveImage { cpc, .. } => {
                self.image_shadows.clear();
                self.image_files.clear();
                self.media.retain(|m| {
                    m.library != MediaLibrary::Image || m.cpc.as_deref() != Some(cpc.as_str())
                });
                let Some(c) = self.cpc(cpc) else { return };
                let own = c.name.clone();
                for i in c.images.iter_mut().flatten() {
                    i.name.clone_from(&own);
                    i.system = None;
                    i.version = None;
                }
            }
            Effect::PowerOnReset {
                cpc,
                profile,
                iocds,
            } => {
                let Some(c) = self.cpc(cpc) else { return };
                c.state = CpcStateName::NotOperating;
                c.last_reset = Some(LastReset {
                    reset_profile: Some(profile.clone()),
                    iocds: iocds.clone(),
                    time: Some(TIME.into()),
                });
                for image in c.images.iter_mut().flatten() {
                    image.state = ImageStateName::NotOperating;
                    image.loaded_from = None;
                    for cpu in &mut image.cpus {
                        cpu.state = CpuStateName::Stopped;
                        cpu.wait = None;
                        cpu.disabled_wait = None;
                    }
                }
            }
            Effect::Script { .. } => {}
            Effect::Dump { cpc, id } => {
                let Some(m) = self.machine(cpc) else { return };
                let dump = m.dumped(id);
                m.dumps.push(dump);
            }
            Effect::Build { cpc, slot, check } => {
                if !check {
                    iocds::write(self, cpc, slot);
                }
            }
            // Done with its result in `settle` ([`World::dasd_done`]).
            Effect::Dasd { .. } => {}
        }
    }

    /// The device `number` of the CPC `cpc`.
    fn device(&mut self, cpc: &str, number: &str) -> Option<&mut Device> {
        // By its number, as the real SE reads it: `00c` is `00C`.
        let wanted = DeviceNumber(number.into()).parse();
        self.devices
            .iter_mut()
            .find(|(c, d)| {
                c == cpc && (d.number.0 == number || wanted.is_some() && d.number.parse() == wanted)
            })
            .map(|(_, d)| d)
    }

    /// A device's state as an event, as the real SE says a change of it.
    fn device_changed(&mut self, cpc: &str, device: Device) {
        self.emit(Event {
            device: Some(device),
            ..blank(EventType::Device, cpc)
        });
    }
}

/// What the fake SE does with the next request of an operation, instead
/// of answering it at once.
#[derive(Clone, Debug)]
pub enum Fault {
    /// Not done: answered with this problem.
    Refuse(Problem),
    /// Done, answered after this wait.
    Slow(Duration),
    /// Read, not done, the connection closed without an answer.
    Drop,
    /// Done, the connection closed without an answer: the outcome is
    /// lost for the client.
    DropAfter,
    /// Done as a job, which fails with this problem.
    FailJob(Problem),
    /// Done, answered without its `ETag`: an answer not of the API, for
    /// a client's check of it.
    WithoutEtag,
}

/// A request as the fake SE read it.
#[derive(Clone, Debug)]
pub struct Seen {
    /// Its operation, where the path has one.
    pub operation: Option<&'static str>,
    /// Its head.
    pub head: RequestHead,
    /// Its body.
    pub body: Vec<u8>,
}

struct Shared {
    world: Mutex<World>,
    /// Notified when the world may have new events.
    changed: Condvar,
    faults: Mutex<VecDeque<(String, Fault)>>,
    seen: Mutex<Vec<Seen>>,
    /// The connections open, by a number of their own.
    connections: Mutex<Vec<(u64, TcpStream)>>,
    stopping: AtomicBool,
}

/// A fake SE on a port of the loopback, served until it is dropped.
pub struct FakeSe {
    address: String,
    shared: Arc<Shared>,
    accept: Option<JoinHandle<()>>,
    clock: Option<JoinHandle<()>>,
}

/// How often the clock settles the jobs due, and how long a stream waits
/// for new events before it looks again (a test's own change of the
/// world is seen within it).
const CLOCK: Duration = Duration::from_millis(5);

impl FakeSe {
    /// Serves `world` on a free port of 127.0.0.1.
    pub fn start(world: World) -> io::Result<Self> {
        let listener = TcpListener::bind("127.0.0.1:0")?;
        let address = listener.local_addr()?.to_string();
        let shared = Arc::new(Shared {
            world: Mutex::new(world),
            changed: Condvar::new(),
            faults: Mutex::new(VecDeque::new()),
            seen: Mutex::new(Vec::new()),
            connections: Mutex::new(Vec::new()),
            stopping: AtomicBool::new(false),
        });
        let s = shared.clone();
        let accept = thread::Builder::new()
            .name("fake-se".into())
            .spawn(move || {
                for (n, stream) in (0u64..).zip(listener.incoming()) {
                    if s.stopping.load(Ordering::SeqCst) {
                        break;
                    }
                    let Ok(stream) = stream else { continue };
                    let Ok(clone) = stream.try_clone() else {
                        continue;
                    };
                    lock(&s.connections).push((n, clone));
                    let s = s.clone();
                    thread::spawn(move || {
                        serve(&stream, &s);
                        // The clone kept for `drop_connections` would keep
                        // the connection open: it ends here, for both.
                        let _ = stream.shutdown(Shutdown::Both);
                        lock(&s.connections).retain(|(m, _)| *m != n);
                    });
                }
            })?;
        let s = shared.clone();
        let clock = thread::Builder::new()
            .name("fake-se-clock".into())
            .spawn(move || {
                while !s.stopping.load(Ordering::SeqCst) {
                    thread::sleep(CLOCK);
                    let mut world = lock(&s.world);
                    let before = world.sequence;
                    world.settle();
                    if world.sequence != before {
                        s.changed.notify_all();
                    }
                }
            })?;
        Ok(Self {
            address,
            shared,
            accept: Some(accept),
            clock: Some(clock),
        })
    }

    /// Its host and port.
    pub fn address(&self) -> &str {
        &self.address
    }

    /// Its token, which a client presents ([`World::token`]).
    pub fn token(&self) -> ApiToken {
        lock(&self.shared.world).token.clone()
    }

    /// Its state, to read or change between requests. The streams send
    /// what a change emitted within a few milliseconds.
    pub fn world(&self) -> MutexGuard<'_, World> {
        lock(&self.shared.world)
    }

    /// What the next request of `operation` (its `operationId`) meets;
    /// faults for one operation come in the order given.
    pub fn fault(&self, operation: &str, fault: Fault) {
        lock(&self.shared.faults).push_back((operation.into(), fault));
    }

    /// The requests read so far, in order.
    pub fn seen(&self) -> Vec<Seen> {
        lock(&self.shared.seen).clone()
    }

    /// Ends every connection open now, as an SE that restarts: a client's
    /// kept connection is gone under it.
    pub fn drop_connections(&self) {
        for (_, c) in lock(&self.shared.connections).drain(..) {
            let _ = c.shutdown(Shutdown::Both);
        }
    }
}

impl Drop for FakeSe {
    fn drop(&mut self) {
        self.shared.stopping.store(true, Ordering::SeqCst);
        // Wakes the listener's accept.
        let _ = TcpStream::connect(&self.address);
        if let Some(t) = self.accept.take() {
            let _ = t.join();
        }
        if let Some(t) = self.clock.take() {
            let _ = t.join();
        }
        self.drop_connections();
    }
}

/// An answer.
struct Reply {
    status: u16,
    content_type: &'static str,
    body: Vec<u8>,
    fields: Vec<(&'static str, String)>,
}

fn json<T: Serialize + ?Sized>(status: u16, value: &T) -> Reply {
    Reply {
        status,
        content_type: JSON,
        body: serde_json::to_vec(value).expect("the document's types are JSON"),
        fields: Vec::new(),
    }
}

fn problem(problem: Problem) -> Reply {
    Reply {
        status: problem.status.unwrap_or(500),
        content_type: PROBLEM_JSON,
        body: serde_json::to_vec(&problem).expect("a problem is JSON"),
        fields: Vec::new(),
    }
}

fn refuse(kind: ProblemType, status: u16, detail: String) -> Reply {
    problem(Problem {
        detail: Some(detail),
        ..Problem::new(kind, status)
    })
}

fn not_found(what: String) -> Reply {
    refuse(ProblemType::NotFound, 404, what)
}

/// One connection, its requests in turn, until the client closes it.
fn serve(stream: &TcpStream, shared: &Arc<Shared>) {
    let limits = Limits::DEFAULT;
    let authority = Authority::loopback();
    let _ = stream.set_nodelay(true);
    let _ = stream.set_read_timeout(Some(Duration::from_secs(120)));
    let mut writer = stream;
    let mut reader = BufReader::new(stream);
    loop {
        let head = match read_request_head(&mut reader, &limits) {
            Ok(head) => head,
            Err(e) => {
                if let Some(status) = e.status() {
                    let _ = send(&mut writer, &refuse_status(status), 0, false);
                }
                return;
            }
        };
        if !head
            .headers
            .get("host")
            .is_some_and(|h| authority.admits(h))
        {
            let reply = refuse(
                ProblemType::Misdirected,
                421,
                "a Host that is not this SE's".into(),
            );
            let _ = send(&mut writer, &reply, sequence(shared), false);
            return;
        }
        let (path, query) = head
            .target
            .split_once('?')
            .unwrap_or((head.target.as_str(), ""));
        let mut found = route(&head.method, path);
        if let Route::Found(_, params) = &mut found {
            own_name(params, &lock(&shared.world));
        }
        let operation = match &found {
            Route::Found(op, _) => Some(op.id),
            _ => None,
        };
        if let Some(reply) = unauthenticated(&head, operation, shared) {
            // Seen, its body read on; an upgrade refused closes, as at
            // the real SE.
            let keep = head.keep_alive() && head.headers.get("upgrade").is_none();
            let body = match head
                .framing()
                .and_then(|f| BodyReader::new(&mut reader, f, &limits).read_whole())
            {
                Ok(body) => body,
                Err(_) => return,
            };
            lock(&shared.seen).push(Seen {
                operation,
                head: head.clone(),
                body,
            });
            if send(&mut writer, &reply, sequence(shared), keep).is_err() || !keep {
                return;
            }
            continue;
        }
        if let Route::Found(op, params) = &found
            && op.id == "uploadMedium"
        {
            let fault = take_fault(shared, op.id);
            if upload(stream, &mut reader, &head, params, query, shared, fault) {
                continue;
            }
            return;
        }
        let body = match head
            .framing()
            .and_then(|f| BodyReader::new(&mut reader, f, &limits).read_whole())
        {
            Ok(body) => body,
            Err(e) => {
                let _ = send(
                    &mut writer,
                    &refuse_status(e.status().unwrap_or(400)),
                    sequence(shared),
                    false,
                );
                return;
            }
        };
        lock(&shared.seen).push(Seen {
            operation,
            head: head.clone(),
            body: body.clone(),
        });
        let fault = operation.and_then(|id| take_fault(shared, id));
        if let Route::Found(op, _) = &found
            && op.upgrade
            && op.id == "events"
            && fault.is_none()
        {
            events(stream, &mut reader, &head, shared);
            return;
        }
        if let Route::Found(op, params) = &found
            && op.upgrade
            && op.id == "tn3270Tunnel"
            && fault.is_none()
        {
            match tn3270_server(shared, param(params, "cpc")) {
                Ok(server) => tunnel(stream, &mut reader, &head, server),
                Err(reply) => {
                    let _ = send(&mut writer, &reply, sequence(shared), false);
                }
            }
            return;
        }
        let keep = head.keep_alive();
        let reply = match (found, fault) {
            (_, Some(Fault::Drop)) => return,
            (_, Some(Fault::Refuse(p))) => problem(p),
            (Route::NotFound, _) => not_found(format!("no operation has {path}")),
            (Route::MethodNotAllowed(methods), _) => {
                let mut r = refuse(
                    ProblemType::Invalid,
                    405,
                    format!("{} is not an operation of {path}", head.method),
                );
                let allow: Vec<&str> = methods.iter().map(|m| m.as_str()).collect();
                r.fields.push(("Allow", allow.join(", ")));
                r
            }
            (Route::Found(op, params), fault) => {
                if let Some(Fault::Slow(wait)) = &fault {
                    thread::sleep(*wait);
                }
                let fails = match &fault {
                    Some(Fault::FailJob(p)) => Some(p.clone()),
                    _ => None,
                };
                let mut world = lock(&shared.world);
                world.settle();
                let mut reply = handle(&mut world, op, &params, query, &head, &body, fails);
                drop(world);
                shared.changed.notify_all();
                match fault {
                    Some(Fault::DropAfter) => return,
                    Some(Fault::WithoutEtag) => reply.fields.retain(|(name, _)| *name != "ETag"),
                    _ => {}
                }
                reply
            }
        };
        if send(&mut writer, &reply, sequence(shared), keep).is_err() || !keep {
            return;
        }
    }
}

fn sequence(shared: &Shared) -> u64 {
    lock(&shared.world).sequence
}

/// The next fault set for the operation `id`, taken.
fn take_fault(shared: &Shared, id: &str) -> Option<Fault> {
    let mut faults = lock(&shared.faults);
    let at = faults.iter().position(|(op, _)| op == id)?;
    faults.remove(at).map(|(_, f)| f)
}

/// `uploadMedium`, as the real SE takes it: the checks that need no body
/// ([`media::before_body`]), then `100 Continue` where the client waits
/// for it, then the body, bounded by [`World::upload_limit`] (413 past
/// it), and the file stored ([`media::stored`]). A refusal before the
/// body, or a body that fails, closes the connection, the body unread.
/// A fault is met before the checks. Whether the connection stays open.
fn upload(
    stream: &TcpStream,
    reader: &mut BufReader<&TcpStream>,
    head: &RequestHead,
    params: &PathParams,
    query: &str,
    shared: &Arc<Shared>,
    fault: Option<Fault>,
) -> bool {
    let mut writer = stream;
    let seen = |body: &[u8]| {
        lock(&shared.seen).push(Seen {
            operation: Some("uploadMedium"),
            head: head.clone(),
            body: body.to_vec(),
        });
    };
    let refused = |writer: &mut &TcpStream, reply: Reply| {
        let _ = send(writer, &reply, sequence(shared), false);
        linger(stream);
        false
    };
    match &fault {
        Some(Fault::Drop) => {
            seen(&[]);
            return false;
        }
        Some(Fault::Refuse(p)) => {
            seen(&[]);
            return refused(&mut writer, problem(p.clone()));
        }
        Some(Fault::Slow(wait)) => thread::sleep(*wait),
        _ => {}
    }
    let framing = match head.framing() {
        Ok(f) => f,
        Err(e) => return refused(&mut writer, refuse_status(e.status().unwrap_or(400))),
    };
    let wanted = match head.expects_continue() {
        Ok(wanted) => wanted,
        Err(_) => return refused(&mut writer, refuse_status(417)),
    };
    let length = match framing {
        Framing::Empty => Some(0),
        Framing::Length(n) => Some(n),
        _ => None,
    };
    let (checked, limit) = {
        let mut world = lock(&shared.world);
        world.settle();
        (
            media::before_body(&world, params, query, head, length),
            world.upload_limit,
        )
    };
    let plan = match checked {
        Ok(plan) => plan,
        Err(reply) => {
            seen(&[]);
            return refused(&mut writer, reply);
        }
    };
    if wanted && framing != Framing::Empty && write_continue(&mut writer).is_err() {
        return false;
    }
    let limits = Limits {
        body: usize::try_from(limit).unwrap_or(usize::MAX),
        ..Limits::DEFAULT
    };
    let body = match BodyReader::new(&mut *reader, framing, &limits).read_whole() {
        Ok(body) => body,
        Err(e) => {
            seen(&[]);
            return match e.status() {
                Some(413) => refused(&mut writer, media::too_large(limit + 1, limit)),
                Some(status) => refused(&mut writer, refuse_status(status)),
                None => false,
            };
        }
    };
    seen(&body);
    let mut reply = {
        let mut world = lock(&shared.world);
        media::stored(&mut world, plan, body)
    };
    shared.changed.notify_all();
    match fault {
        Some(Fault::DropAfter) => return false,
        Some(Fault::WithoutEtag) => reply.fields.retain(|(name, _)| *name != "ETag"),
        _ => {}
    }
    let keep = head.keep_alive();
    send(&mut writer, &reply, sequence(shared), keep).is_ok() && keep
}

/// After a refusal: the writing ended, so that the client reads the
/// answer whole, and what it still sends read and dropped for a moment,
/// as the real SE lingers, so that no reset loses the answer.
fn linger(stream: &TcpStream) {
    let _ = stream.shutdown(Shutdown::Write);
    let _ = stream.set_read_timeout(Some(Duration::from_millis(200)));
    let mut buf = [0u8; 16 << 10];
    let mut r = stream;
    while matches!(r.read(&mut buf), Ok(n) if n > 0) {}
}

/// 401 for a request without the world's token, or with another (D248
/// Q3), as the real SE answers it; `GET /api/version` goes without it.
fn unauthenticated(head: &RequestHead, operation: Option<&str>, shared: &Shared) -> Option<Reply> {
    if operation == Some("getVersion") {
        return None;
    }
    let presented = head
        .headers
        .get("authorization")
        .and_then(ferrite_se_api::token::presented);
    if presented.is_some_and(|t| lock(&shared.world).token.matches(t)) {
        return None;
    }
    let (refused, challenge) = ferrite_se_api::token::refusal(presented.is_some());
    let mut reply = problem(refused);
    reply.fields.push(("WWW-Authenticate", challenge));
    Some(reply)
}

/// The answer to a request the codec refused, by its status.
fn refuse_status(status: u16) -> Reply {
    Reply {
        status,
        content_type: PROBLEM_JSON,
        body: Vec::new(),
        fields: Vec::new(),
    }
}

fn send(w: &mut impl Write, reply: &Reply, sequence: u64, keep: bool) -> io::Result<()> {
    let mut head = ResponseHead::new(reply.status);
    head.headers
        .add(EVENT_SEQUENCE, sequence.to_string())
        .add("Content-Type", reply.content_type)
        .add("Content-Length", reply.body.len().to_string());
    for (name, value) in &reply.fields {
        head.headers.add(*name, value.clone());
    }
    if !keep {
        head.headers.add("Connection", "close");
    }
    let mut out = Vec::new();
    write_response_head(&mut out, &head)?;
    out.extend_from_slice(&reply.body);
    w.write_all(&out)
}

/// A request's JSON body, checked as the SE checks it: an empty body is
/// the type's default.
fn body<T: DeserializeOwned + Default + Check>(body: &[u8]) -> Result<T, Reply> {
    if body.is_empty() {
        return Ok(T::default());
    }
    required(body)
}

/// A request's JSON body that the operation requires, checked as the SE
/// checks it.
fn required<T: DeserializeOwned + Check>(body: &[u8]) -> Result<T, Reply> {
    if body.is_empty() {
        return Err(refuse(
            ProblemType::Invalid,
            422,
            "the operation requires a body".into(),
        ));
    }
    let value: T = serde_json::from_slice(body).map_err(|e| {
        refuse(
            ProblemType::Invalid,
            422,
            format!("a body that is not the operation's: {e}"),
        )
    })?;
    value
        .check()
        .map_err(|errors| problem(Problem::invalid(errors)))?;
    Ok(value)
}

/// The CPC the path names in any case, by its own name, as the SE matches it;
/// of two that differ in case alone, the one as written.
fn own_name(params: &mut PathParams, world: &World) {
    let Some(name) = params.get("cpc") else {
        return;
    };
    let mut names = world.cpcs.iter().map(|c| &c.name);
    if !names.clone().any(|n| n == name)
        && let Some(own) = names.find(|n| n.eq_ignore_ascii_case(name))
    {
        params.set("cpc", own);
    }
}

fn param<'a>(params: &'a PathParams, name: &str) -> &'a str {
    params
        .0
        .iter()
        .find(|(n, _)| *n == name)
        .map_or("", |(_, v)| v.as_str())
}

/// Starts a job: 202 with its `Location`. A disruptive job makes the CPC
/// busy until it ends ([`Effect::disruptive`]).
fn job(
    world: &mut World,
    op: &Operation,
    cpc: &str,
    head: &RequestHead,
    effect: Effect,
    fails: Option<Problem>,
) -> Reply {
    world.next_job += 1;
    let id = world.next_job.to_string();
    let target = match &effect {
        Effect::Build { slot, .. } => format!("/api/v1/cpcs/{cpc}/iocds/{slot}"),
        Effect::Dasd { work, .. } => work.url(cpc),
        Effect::Fetch { system, .. } => format!("/api/v1/systems/{system}"),
        Effect::AddImage { .. } => format!("/api/v1/cpcs/{cpc}/images"),
        Effect::RemoveImage { image, .. } => format!("/api/v1/cpcs/{cpc}/images/{image}"),
        _ => format!("/api/v1/cpcs/{cpc}"),
    };
    let job = Job {
        id: id.clone(),
        operation: op.id.into(),
        target: Some(target),
        state: JobState::Running,
        acting_user: head.headers.get(ACTING_USER).map(str::to_owned),
        created: Some(TIME.into()),
        ended: None,
        progress: Some("started".into()),
        result: None,
        error: None,
        messages: None,
        request_id: head.headers.get(REQUEST_ID).map(str::to_owned),
    };
    world.jobs.push(job.clone());
    let busy = effect.disruptive();
    world.pending.push(Pending {
        id: id.clone(),
        ends: Instant::now() + world.job_time,
        effect,
        fails,
    });
    if busy && let Some(c) = world.cpc(cpc) {
        c.busy_job = Some(id.clone());
    }
    world.status(cpc);
    world.emit(Event {
        job: Some(job.clone()),
        ..blank(EventType::Job, cpc)
    });
    let mut reply = json(202, &job);
    reply
        .fields
        .push(("Location", format!("/api/v1/jobs/{id}")));
    reply
}

fn handle(
    world: &mut World,
    op: &Operation,
    params: &PathParams,
    query: &str,
    head: &RequestHead,
    raw: &[u8],
    fails: Option<Problem>,
) -> Reply {
    // The path's parameters outside their schema, as the SE refuses them.
    if let Err(errors) = params.check(op) {
        return problem(Problem::invalid(errors));
    }
    let cpc = param(params, "cpc").to_owned();
    let busy = |world: &mut World| -> Option<Reply> {
        let job = world.cpc(&cpc)?.busy_job.clone()?;
        Some(problem(Problem {
            detail: Some(format!("{cpc} is busy with job {job}")),
            job: Some(job),
            ..Problem::new(ProblemType::ObjectBusy, 409)
        }))
    };
    if let Some(reply) = machine::handle(world, op, params, query, head, raw, fails.clone()) {
        return reply;
    }
    if let Some(reply) = tasks::handle(world, op, params, query, head, raw, fails.clone()) {
        return reply;
    }
    if let Some(reply) = iocds::handle(world, op, params, head, raw, fails.clone()) {
        return reply;
    }
    if let Some(reply) = media::handle(world, op, params, query, head, raw, fails.clone()) {
        return reply;
    }
    match op.id {
        "getVersion" => json(
            200,
            &Version {
                versions: world.versions.clone(),
                ferrite: env!("CARGO_PKG_VERSION").into(),
                commit: None,
                cpc_protocols: None,
                instance: world.instance.clone(),
            },
        ),
        "getHost" => json(200, &world.host),
        "listSystems" => json(200, &world.systems),
        "listCpcs" => json(
            200,
            &world
                .cpcs
                .iter()
                .map(|c| CpcSummary {
                    name: c.name.clone(),
                    state: c.state.clone(),
                    exceptions: None,
                    hardware_messages: Some(
                        world
                            .hardware_messages
                            .iter()
                            .filter(|(cpc, _)| *cpc == c.name)
                            .count() as u64,
                    ),
                })
                .collect::<Vec<_>>(),
        ),
        "getCpc" => match world.cpc(&cpc) {
            Some(c) => json(200, c),
            None => not_found(format!("no CPC {cpc}")),
        },
        "activate" => {
            let request: ActivateRequest = match body(raw) {
                Ok(r) => r,
                Err(reply) => return reply,
            };
            let Some(c) = world.cpc(&cpc) else {
                return not_found(format!("no CPC {cpc}"));
            };
            let default = c.activation_profile.clone();
            if let Some(reply) = busy(world) {
                return reply;
            }
            let load = match request.load {
                Some(LoadChoice::Flag(false)) => None,
                Some(LoadChoice::Profile(p)) => Some(p),
                Some(LoadChoice::Flag(_)) | None => default,
            };
            job(
                world,
                op,
                &cpc,
                head,
                Effect::Activate {
                    cpc: cpc.clone(),
                    load,
                },
                fails,
            )
        }
        "load" => {
            let request: LoadRequest = match body(raw) {
                Ok(r) => r,
                Err(reply) => return reply,
            };
            let image = param(params, "image").to_owned();
            let known = world
                .cpc(&cpc)
                .is_some_and(|c| c.images.iter().flatten().any(|i| i.name == image));
            if !known {
                return not_found(format!("no image {image} of {cpc}"));
            }
            // A load address of the load's own (draft.9), refused where the
            // SE refuses it: another channel set, and with the script.
            if let Some(address) = &request.address {
                let refused = if !matches!(address.parse(), Some((None | Some(0), _))) {
                    Some((
                        "address",
                        "the device to load from is one of channel set 0, as CPU 0 loads",
                    ))
                } else if request.script == Some(true) {
                    Some((
                        "script",
                        "a load from an address of its own runs no script: the profile's \
                         answers the system the profile loads",
                    ))
                } else {
                    None
                };
                if let Some((member, detail)) = refused {
                    return problem(Problem::invalid(vec![FieldError::member(
                        &Pointer::root().child(member),
                        detail,
                    )]));
                }
            }
            if let Some(reply) = busy(world) {
                return reply;
            }
            let effect = Effect::Load {
                cpc: cpc.clone(),
                image,
                profile: request.profile.unwrap_or_else(|| "default".into()),
            };
            job(world, op, &cpc, head, effect, fails)
        }
        "getImage" | "listCpus" => {
            let image = param(params, "image");
            match world
                .cpc(&cpc)
                .and_then(|c| c.images.iter().flatten().find(|i| i.name == image))
            {
                Some(i) if op.id == "getImage" => json(200, i),
                Some(i) => json(200, &i.cpus),
                None => not_found(format!("no image {image} of {cpc}")),
            }
        }
        "start" | "stop" | "restart" | "interrupt" | "checkstop" | "storeStatus" => {
            let request: OptionalCpu = match body(raw) {
                Ok(r) => r,
                Err(reply) => return reply,
            };
            let image = param(params, "image").to_owned();
            let Some(state) = world
                .cpc(&cpc)
                .and_then(|c| c.images.iter_mut().flatten().find(|i| i.name == image))
            else {
                return not_found(format!("no image {image} of {cpc}"));
            };
            if let Some(cpu) = request.cpu
                && !state.cpus.iter().any(|c| c.address == cpu)
            {
                return problem(Problem::invalid(vec![FieldError::member(
                    &Pointer::root().child("cpu"),
                    format!(
                        "the image has no CPU {:X} (0 to {:X})",
                        cpu.0,
                        state.cpus.len().saturating_sub(1)
                    ),
                )]));
            }
            // Start and stop: the CPU named, or all; those in the one
            // state take the other. The others: the CPU named, else CPU 0.
            let named = |c: &CpuState| match (op.id, request.cpu) {
                (_, Some(a)) => a == c.address,
                ("start" | "stop", None) => true,
                (_, None) => c.address.0 == 0,
            };
            let to = match op.id {
                "start" => Some((Some(CpuStateName::Stopped), CpuStateName::Operating)),
                "stop" => Some((Some(CpuStateName::Operating), CpuStateName::Stopped)),
                "restart" => Some((None, CpuStateName::Operating)),
                "checkstop" => Some((None, CpuStateName::CheckStop)),
                _ => None,
            };
            if op.id == "storeStatus"
                && let Some(c) = state
                    .cpus
                    .iter()
                    .find(|c| named(c) && c.state != CpuStateName::Stopped)
            {
                return refuse(
                    ProblemType::WrongState,
                    409,
                    format!("store status: CPU {:X} is not stopped", c.address.0),
                );
            }
            let mut changed = false;
            if let Some((from, to)) = to {
                for c in state
                    .cpus
                    .iter_mut()
                    .filter(|c| named(c) && from.as_ref().is_none_or(|f| *f == c.state))
                {
                    changed |= c.state != to;
                    c.state = to.clone();
                }
            }
            let state = state.clone();
            if changed {
                world.status(&cpc);
            }
            json(200, &state)
        }
        "reset" => {
            // Normal or clear: a clear reset clears storage as well,
            // which the fake SE does not hold.
            if let Err(reply) = required::<ResetRequest>(raw) {
                return reply;
            }
            let image = param(params, "image").to_owned();
            let Some(state) = world
                .cpc(&cpc)
                .and_then(|c| c.images.iter_mut().flatten().find(|i| i.name == image))
            else {
                return not_found(format!("no image {image} of {cpc}"));
            };
            // Every CPU stopped and reset.
            state.state = ImageStateName::NotOperating;
            for c in &mut state.cpus {
                c.state = CpuStateName::Stopped;
                c.psw = None;
                c.wait = None;
                c.disabled_wait = None;
            }
            let state = state.clone();
            world.status(&cpc);
            json(200, &state)
        }
        "listConsoles" => {
            if world.cpc(&cpc).is_none() {
                return not_found(format!("no CPC {cpc}"));
            }
            let consoles: Vec<&Console> = world
                .consoles
                .iter()
                .filter(|c| c.cpc == cpc)
                .map(|c| &c.console)
                .collect();
            json(200, &consoles)
        }
        "listDevices" => {
            let Some(c) = world.cpc(&cpc) else {
                return not_found(format!("no CPC {cpc}"));
            };
            if !machine::is_reset(c) {
                return json(200, &[(); 0]);
            }
            let mut devices: Vec<&Device> = world
                .devices
                .iter()
                .filter(|(c, _)| *c == cpc)
                .map(|(_, d)| d)
                .collect();
            devices.sort_by_key(|d| d.number.parse());
            json(200, &devices)
        }
        "consoleOutput" => {
            let SinceQuery { since, instance } = match SinceQuery::parse(query) {
                Ok(q) => q,
                Err(errors) => return problem(Problem::invalid(errors)),
            };
            let device = param(params, "device");
            // The SE keeps the integrated console's lines alone (D49).
            match world.consoles.iter().find(|c| {
                c.cpc == cpc
                    && c.console.device.0 == device
                    && c.console.backend == ConsoleBackend::Integrated
            }) {
                Some(_) if since.is_some() && instance.is_some_and(|i| i != world.instance) => {
                    refuse(
                        ProblemType::OtherInstance,
                        409,
                        format!(
                            "since is an event of another instance, and this SE is {}: read \
                             again without since",
                            world.instance
                        ),
                    )
                }
                Some(c) => json(
                    200,
                    &c.lines
                        .iter()
                        .filter(|l| l.sequence > since.unwrap_or(0))
                        .collect::<Vec<_>>(),
                ),
                None => not_found(format!("no console {device} of {cpc}")),
            }
        }
        "consoleInput" => {
            let request: ConsoleInputRequest = match required(raw) {
                Ok(r) => r,
                Err(reply) => return reply,
            };
            match world.type_at(&cpc, param(params, "device"), Some(request.text)) {
                Ok(()) => accepted(),
                Err(reply) => reply,
            }
        }
        "consoleCancel" => match world.type_at(&cpc, param(params, "device"), None) {
            Ok(()) => no_content(),
            Err(reply) => reply,
        },
        "mount" => {
            let medium: Medium = match required(raw) {
                Ok(m) => m,
                Err(reply) => return reply,
            };
            let number = param(params, "device");
            let Some(device) = world.device(&cpc, number) else {
                return not_found(format!("no device {number} of {cpc}"));
            };
            device.medium = Some(shown(medium));
            let device = device.clone();
            world.device_changed(&cpc, device.clone());
            json(200, &device)
        }
        "unmount" => {
            let number = param(params, "device");
            let Some(device) = world.device(&cpc, number) else {
                return not_found(format!("no device {number} of {cpc}"));
            };
            // Done as well when nothing is on it, with its event.
            device.medium = None;
            let device = device.clone();
            world.device_changed(&cpc, device);
            no_content()
        }
        "offload" => {
            let number = param(params, "device");
            if world.device(&cpc, number).is_none() {
                return not_found(format!("no device {number} of {cpc}"));
            }
            no_content()
        }
        "runScript" => {
            let text = head
                .headers
                .get("content-type")
                .is_some_and(|t| t.starts_with(TEXT));
            if text && raw.is_empty() {
                return refuse(
                    ProblemType::Invalid,
                    422,
                    "the operation requires a body: the steps".into(),
                );
            }
            if !text && let Err(reply) = required::<RunScriptRequest>(raw) {
                return reply;
            }
            let image = param(params, "image").to_owned();
            let known = world
                .cpc(&cpc)
                .is_some_and(|c| c.images.iter().flatten().any(|i| i.name == image));
            if !known {
                return not_found(format!("no image {image} of {cpc}"));
            }
            if let Some(reply) = busy(world) {
                return reply;
            }
            let effect = Effect::Script { cpc: cpc.clone() };
            job(world, op, &cpc, head, effect, fails)
        }
        "listHardwareMessages" => {
            if world.cpc(&cpc).is_none() {
                return not_found(format!("no CPC {cpc}"));
            }
            let list: Vec<&HardwareMessage> = world
                .hardware_messages
                .iter()
                .filter(|(c, _)| *c == cpc)
                .map(|(_, m)| m)
                .collect();
            json(200, &list)
        }
        "deleteHardwareMessage" => {
            if world.cpc(&cpc).is_none() {
                return not_found(format!("no CPC {cpc}"));
            }
            // A number: checked above.
            let number: u64 = param(params, "number").parse().unwrap_or_default();
            let Some(at) = world
                .hardware_messages
                .iter()
                .position(|(c, m)| *c == cpc && m.number == number)
            else {
                return not_found(format!("no hardware message {number} is kept"));
            };
            world.hardware_messages.remove(at);
            world.hardware_deleted(&cpc, number);
            no_content()
        }
        "getJob" => {
            let id = param(params, "job");
            match world.jobs.iter().find(|j| j.id == id) {
                Some(j) => json(200, j),
                None => not_found(format!("no job {id}")),
            }
        }
        "listJobs" => {
            let request_id = match ListJobsQuery::parse(query) {
                Ok(q) => q.request_id,
                Err(errors) => return problem(Problem::invalid(errors)),
            };
            json(
                200,
                &world
                    .jobs
                    .iter()
                    .filter(|j| request_id.is_none() || j.request_id == request_id)
                    .collect::<Vec<_>>(),
            )
        }
        "listProfiles" => {
            if world.cpc(&cpc).is_none() {
                return not_found(format!("no CPC {cpc}"));
            }
            let kind = ProfileKind::from_name(param(params, "kind"));
            let prefix = format!("{cpc}/profiles/{kind}/");
            let mut list: Vec<ProfileSummary> = world
                .files
                .iter()
                .filter_map(|(path, text)| {
                    let name = path.strip_prefix(&prefix)?;
                    let description = text
                        .parse::<toml::Table>()
                        .ok()
                        .and_then(|t| t.get("description")?.as_str().map(str::to_owned));
                    Some(ProfileSummary {
                        name: name.to_owned(),
                        kind: kind.clone(),
                        description,
                        in_use: false,
                    })
                })
                .collect();
            // The reset profile `default` is always there, as the SE's.
            if kind == ProfileKind::Reset && !list.iter().any(|p| p.name == "default") {
                list.insert(
                    0,
                    ProfileSummary {
                        name: "default".into(),
                        kind,
                        description: None,
                        in_use: false,
                    },
                );
            }
            json(200, &list)
        }
        "getConfiguration" | "getProfile" | "getIocpSource" | "getDeviceMap" => {
            let path = file_path(&cpc, op, params);
            match world.files.get(&path) {
                Some(text) => file_reply(200, op, head, text),
                None => not_found(format!("no file {path}")),
            }
        }
        "putConfiguration" | "putProfile" | "putIocpSource" | "putDeviceMap" => {
            let path = file_path(&cpc, op, params);
            let current = world.files.get(&path);
            let creates = op.id != "putConfiguration" && op.id != "putDeviceMap";
            if let Err(reply) = precondition(
                head,
                current.map(|t| etag(t)).as_deref(),
                current.is_some(),
                creates,
            ) {
                return reply;
            }
            let (text, from_json) = match stored_text(op, head, raw) {
                Ok(t) => t,
                Err(reply) => return reply,
            };
            let comments_dropped = from_json && current.is_some_and(|t| has_comments(t));
            let status = if current.is_some() { 200 } else { 201 };
            let tag = etag(&text);
            world.files.insert(path, text);
            let mut reply = json(
                status,
                &StoreResult {
                    comments_dropped: comments_dropped.then_some(true),
                    kept_as: None,
                },
            );
            reply.fields.push(("ETag", tag));
            reply
        }
        "deleteProfile" => {
            let path = file_path(&cpc, op, params);
            let Some(current) = world.files.get(&path) else {
                return not_found(format!("no file {path}"));
            };
            if let Err(reply) = precondition(head, Some(&etag(current)), true, false) {
                return reply;
            }
            if param(params, "name") == "default" {
                return refuse(
                    ProblemType::InUse,
                    409,
                    "the profile default is not deleted".into(),
                );
            }
            world.files.remove(&path);
            no_content()
        }
        "getDeviceMapEntry" | "putDeviceMapEntry" | "deleteDeviceMapEntry" => {
            device_map_entry(world, op, params, head, raw, &cpc)
        }
        other => refuse(
            ProblemType::Later,
            501,
            format!("the fake SE does not serve {other} ({:?})", op.method),
        ),
    }
}

/// A medium mounted, as the device then shows it.
fn shown(m: Medium) -> DeviceMedium {
    DeviceMedium {
        file: DeviceFile {
            library: Library::from_name(m.file.library.unwrap_or(MediaLibrary::Cpc).name()),
            path: m.file.path,
        },
        binary: m.binary,
        eof: m.eof,
        read_only: m.read_only,
    }
}

/// A configuration file's version: its text's hash (FNV-1a), quoted, a
/// strong validator.
fn etag(text: &str) -> String {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for b in text.bytes() {
        hash ^= u64::from(b);
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    format!("\"{hash:016x}\"")
}

fn has_comments(text: &str) -> bool {
    text.lines().any(|l| l.trim_start().starts_with('#'))
}

/// The key of an operation's file in [`World::files`].
fn file_path(cpc: &str, op: &Operation, params: &PathParams) -> String {
    match op.id {
        "getConfiguration" | "putConfiguration" => format!("{cpc}/configuration"),
        "getProfile" | "putProfile" | "deleteProfile" => format!(
            "{cpc}/profiles/{}/{}",
            param(params, "kind"),
            param(params, "name")
        ),
        "getIocpSource" | "putIocpSource" => {
            format!("{cpc}/iocds/{}/source", param(params, "slot"))
        }
        _ => format!("{cpc}/device-map"),
    }
}

/// A write's preconditions (D220 E1): `If-Match` the file's ETag
/// (`etag`), or `If-None-Match: *` where the write `creates` and what it
/// writes does not exist (`exists`); 412 `changed` if not met, 428
/// without either.
fn precondition(
    head: &RequestHead,
    etag: Option<&str>,
    exists: bool,
    creates: bool,
) -> Result<(), Reply> {
    if let Some(tag) = head.headers.get("if-match") {
        return match etag {
            Some(e) if tag == "*" || tag == e => Ok(()),
            _ => Err(refuse(
                ProblemType::Changed,
                412,
                "changed by another client meanwhile".into(),
            )),
        };
    }
    if creates && head.headers.get("if-none-match") == Some("*") {
        return if exists {
            Err(refuse(ProblemType::Changed, 412, "it exists".into()))
        } else {
            Ok(())
        };
    }
    Err(refuse(
        ProblemType::PreconditionRequired,
        428,
        "a write without If-Match or If-None-Match".into(),
    ))
}

fn invalid_body(detail: String) -> Reply {
    problem(Problem::invalid(vec![FieldError::member(
        &Pointer::root(),
        detail,
    )]))
}

/// A write's body as the text to store, and whether it came as JSON: the
/// TOML or the IOCP source as sent, or the JSON (`TomlDocument`)
/// rewritten as TOML, without the old file's comments.
fn stored_text(op: &Operation, head: &RequestHead, raw: &[u8]) -> Result<(String, bool), Reply> {
    let text = String::from_utf8(raw.to_vec()).map_err(|_| invalid_body("not UTF-8".into()))?;
    if op.id == "putIocpSource" {
        return Ok((text, false));
    }
    if head
        .headers
        .get("content-type")
        .is_some_and(|t| t.starts_with(TOML))
    {
        toml::from_str::<TomlDocument>(&text).map_err(|e| invalid_body(e.message().into()))?;
        return Ok((text, false));
    }
    let doc: TomlDocument = serde_json::from_str(&text).map_err(|e| invalid_body(e.to_string()))?;
    let text = toml::to_string(&doc).map_err(|e| invalid_body(e.to_string()))?;
    Ok((text, true))
}

/// A file as the request's `Accept` asks: the TOML as stored or its JSON
/// (`TomlDocument`), with its `ETag`; the IOCP source as text.
fn file_reply(status: u16, op: &Operation, head: &RequestHead, text: &str) -> Reply {
    let mut reply = if op.id == "getIocpSource" {
        Reply {
            status,
            content_type: TEXT,
            body: text.as_bytes().to_vec(),
            fields: Vec::new(),
        }
    } else {
        let mut reply = if head.headers.get("accept").is_some_and(|a| a.contains(TOML)) {
            Reply {
                status,
                content_type: TOML,
                body: text.as_bytes().to_vec(),
                fields: Vec::new(),
            }
        } else {
            match toml::from_str::<TomlDocument>(text) {
                Ok(doc) => json(status, &doc),
                Err(_) => return refuse_status(500),
            }
        };
        reply.fields.push(("Vary", "Accept".into()));
        reply
    };
    reply.fields.push(("ETag", etag(text)));
    reply
}

fn no_content() -> Reply {
    Reply {
        status: 204,
        content_type: JSON,
        body: Vec::new(),
        fields: Vec::new(),
    }
}

/// 202 without a job: a line typed.
fn accepted() -> Reply {
    Reply {
        status: 202,
        ..no_content()
    }
}

/// A device's entry of the map, `[device."0C0"]`: read, written and
/// deleted with the map's ETag, as emio.toml is one file.
fn device_map_entry(
    world: &mut World,
    op: &Operation,
    params: &PathParams,
    head: &RequestHead,
    raw: &[u8],
    cpc: &str,
) -> Reply {
    let path = format!("{cpc}/device-map");
    let device = param(params, "device").to_owned();
    let Some(text) = world.files.get(&path) else {
        return not_found(format!("no file {path}"));
    };
    let Ok(mut map) = toml::from_str::<TomlDocument>(text) else {
        return refuse_status(500);
    };
    let tag = etag(text);
    let entries = map
        .entry("device")
        .or_insert_with(|| toml::Value::Table(TomlDocument::new()));
    let Some(entries) = entries.as_table_mut() else {
        return refuse_status(500);
    };
    let exists = entries.contains_key(&device);
    let reply = match op.id {
        "getDeviceMapEntry" => {
            return match entries.get(&device) {
                Some(entry) => {
                    let mut reply = json(200, entry);
                    reply.fields.push(("ETag", tag));
                    reply
                }
                None => not_found(format!("no entry for {device}")),
            };
        }
        "putDeviceMapEntry" => {
            if let Err(reply) = precondition(head, Some(&tag), exists, true) {
                return reply;
            }
            let entry: TomlDocument = match serde_json::from_slice(raw) {
                Ok(e) => e,
                Err(e) => return invalid_body(e.to_string()),
            };
            entries.insert(device, toml::Value::Table(entry));
            json(
                if exists { 200 } else { 201 },
                &StoreResult {
                    comments_dropped: has_comments(text).then_some(true),
                    kept_as: None,
                },
            )
        }
        _ => {
            if !exists {
                return not_found(format!("no entry for {device}"));
            }
            if let Err(reply) = precondition(head, Some(&tag), true, false) {
                return reply;
            }
            entries.remove(&device);
            no_content()
        }
    };
    let Ok(text) = toml::to_string(&map) else {
        return refuse_status(500);
    };
    let mut reply = reply;
    if reply.status != 204 {
        reply.fields.push(("ETag", etag(&text)));
    }
    world.files.insert(path, text);
    reply
}

/// An event of `kind` for `cpc`, numbered by [`World::emit`].
fn blank(kind: EventType, cpc: &str) -> Event {
    Event {
        sequence: 0,
        time: TIME.into(),
        kind,
        cpc: cpc.into(),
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

/// The topic an event is sent for.
fn topic(kind: &EventType) -> Option<Topic> {
    Some(match kind {
        EventType::Status => Topic::Status,
        EventType::Rate => Topic::Rate,
        EventType::Message => Topic::Messages,
        EventType::HardwareMessage => Topic::HardwareMessages,
        EventType::Job => Topic::Jobs,
        EventType::Console | EventType::ConsoleRead => Topic::Console,
        EventType::Device => Topic::Devices,
        EventType::CompareHit => Topic::Compare,
        _ => return None,
    })
}

/// A stream's subscription and its writer, under one lock, so that a
/// `subscribed` and the events after it go out in their order.
struct Stream {
    writer: TcpStream,
    /// The topics in effect; `None` before the first `subscribe`.
    topics: Option<Vec<Topic>>,
    /// The last event sent, or skipped as of another topic.
    last: u64,
    /// The stream has ended.
    ended: bool,
}

impl Stream {
    fn frame(&mut self, opcode: Opcode, payload: &[u8]) -> io::Result<()> {
        let mut bytes = Vec::with_capacity(payload.len() + 10);
        FrameWriter::new(Role::Server).write_frame(&mut bytes, true, opcode, payload)?;
        self.writer.write_all(&bytes)
    }

    fn send(&mut self, frame: &ServerFrame) -> io::Result<()> {
        let text = serde_json::to_string(frame).expect("a server frame is JSON");
        self.frame(Opcode::Text, text.as_bytes())
    }

    /// The events after `last` of the topics in effect; first a `gap`
    /// (`expired`) where some of them are no longer kept, as the real
    /// SE's for a stream that fell behind.
    fn catch_up(&mut self, world: &World) -> io::Result<()> {
        let Some(topics) = self.topics.clone() else {
            return Ok(());
        };
        let first = world
            .events
            .front()
            .map_or(world.sequence + 1, |e| e.sequence);
        if self.last + 1 < first && self.last < world.sequence {
            self.send(&ServerFrame::Event(Box::new(Event {
                sequence: first - 1,
                gap: Some(Gap {
                    reason: GapReason::Expired,
                    from: Some(self.last + 1),
                    to: Some(first - 1),
                }),
                ..blank(EventType::Gap, "")
            })))?;
            self.last = first - 1;
        }
        let last = self.last;
        for event in world.events.iter().filter(|e| e.sequence > last) {
            if topic(&event.kind).is_some_and(|t| topics.contains(&t)) {
                self.send(&ServerFrame::Event(Box::new(event.clone())))?;
            }
            self.last = event.sequence;
        }
        Ok(())
    }

    /// A `subscribe`: `subscribed`, then a `gap` where the events since
    /// `since` cannot be had; the events missed follow from `catch_up`.
    fn subscribe(&mut self, request: EventSubscribe, world: &World) -> io::Result<()> {
        let now = world.sequence;
        self.send(&ServerFrame::Subscribed(Subscribed {
            kind: SubscribedTag,
            sequence: now,
            instance: world.instance.clone(),
            topics: request.topics.clone(),
        }))?;
        self.topics = Some(request.topics);
        let gap = match (request.since, request.instance) {
            (None, _) => None,
            (Some(_), Some(i)) if i != world.instance => Some(Gap {
                reason: GapReason::Instance,
                from: None,
                to: None,
            }),
            (Some(since), _) => {
                let first = world.events.front().map_or(now + 1, |e| e.sequence);
                (since < now && since + 1 < first).then(|| Gap {
                    reason: GapReason::Expired,
                    from: Some(since + 1),
                    to: Some(first - 1),
                })
            }
        };
        match (gap, request.since) {
            (Some(gap), _) => {
                self.last = now;
                self.send(&ServerFrame::Event(Box::new(Event {
                    sequence: now,
                    gap: Some(gap),
                    ..blank(EventType::Gap, "")
                })))
            }
            (None, Some(since)) => {
                self.last = since.min(now);
                Ok(())
            }
            (None, None) => {
                self.last = now;
                Ok(())
            }
        }
    }
}

/// The event stream: the handshake, then the client's frames on this
/// thread and the events on another, until either end closes.
fn events(
    stream: &TcpStream,
    reader: &mut BufReader<&TcpStream>,
    head: &RequestHead,
    shared: &Arc<Shared>,
) {
    let mut writer = stream;
    let response = match ws::accept(head) {
        Ok(response) => response,
        Err(refused) => {
            let mut out = Vec::new();
            let _ = write_response_head(&mut out, &refused.response_head());
            let _ = writer.write_all(&out);
            return;
        }
    };
    let mut out = Vec::new();
    if write_response_head(&mut out, &response).is_err() || writer.write_all(&out).is_err() {
        return;
    }
    let Ok(clone) = stream.try_clone() else {
        return;
    };
    let sub = Arc::new(Mutex::new(Stream {
        writer: clone,
        topics: None,
        last: 0,
        ended: false,
    }));
    let (s, out) = (shared.clone(), sub.clone());
    let sender = thread::spawn(move || {
        loop {
            {
                let mut sub = lock(&out);
                if sub.ended || s.stopping.load(Ordering::SeqCst) {
                    return;
                }
                let world = lock(&s.world);
                if sub.catch_up(&world).is_err() {
                    sub.ended = true;
                    return;
                }
            }
            let world = lock(&s.world);
            drop(s.changed.wait_timeout(world, CLOCK * 4));
        }
    });
    let mut messages = MessageReader::new(Role::Server, &Limits::DEFAULT);
    loop {
        let message = messages.read(reader);
        let mut sub = lock(&sub);
        let sent = match message {
            Ok(Message::Text(text)) => match serde_json::from_str::<ClientFrame>(&text) {
                Ok(ClientFrame::Subscribe(request)) => match request.check() {
                    Ok(()) => {
                        let world = lock(&shared.world);
                        sub.subscribe(request, &world)
                    }
                    Err(errors) => {
                        sub.send(&error_frame(Some("subscribe"), Problem::invalid(errors)))
                    }
                },
                Ok(ClientFrame::ConsoleInput(_)) => sub.send(&error_frame(
                    Some("console-input"),
                    Problem::new(ProblemType::Later, 501),
                )),
                Err(e) => sub.send(&error_frame(
                    None,
                    Problem {
                        detail: Some(e.to_string()),
                        ..Problem::new(ProblemType::Invalid, 422)
                    },
                )),
            },
            Ok(Message::Ping(payload)) => sub.frame(Opcode::Pong, &payload),
            Ok(Message::Pong(_)) => Ok(()),
            Ok(Message::Close(close)) => {
                let code = close.map_or_else(Vec::new, |(c, _)| c.to_be_bytes().to_vec());
                let _ = sub.frame(Opcode::Close, &code);
                Err(io::ErrorKind::ConnectionAborted.into())
            }
            Ok(Message::Binary(_)) | Err(_) => Err(io::ErrorKind::InvalidData.into()),
        };
        if sent.is_err() {
            sub.ended = true;
            break;
        }
    }
    shared.changed.notify_all();
    let _ = sender.join();
}

/// The TN3270 server of the CPC `cpc` that a tunnel reaches, connected,
/// at the address its `tn3270` names, as the SE reaches the CPC's own on
/// the loopback; else the SE's answer before the upgrade (D241 Q4): 404
/// for no such CPC, 409 for none or one that does not answer.
fn tn3270_server(shared: &Shared, cpc: &str) -> Result<TcpStream, Reply> {
    let address = {
        let mut world = lock(&shared.world);
        let Some(c) = world.cpc(cpc) else {
            return Err(not_found(format!("no CPC {cpc}")));
        };
        c.tn3270.as_ref().and_then(|t| t.address.clone())
    };
    let Some(address) = address else {
        return Err(refuse(
            ProblemType::WrongState,
            409,
            format!("{cpc} has no TN3270 server"),
        ));
    };
    TcpStream::connect(&address).map_err(|e| {
        refuse(
            ProblemType::WrongState,
            409,
            format!("the TN3270 server of {cpc} at {address} does not answer: {e}"),
        )
    })
}

/// The client's end of a tunnel: frames written whole, and the close
/// sent once.
struct Relay {
    client: TcpStream,
    closed: bool,
}

impl Relay {
    fn frame(&mut self, opcode: Opcode, payload: &[u8]) -> io::Result<()> {
        if self.closed {
            return Err(io::ErrorKind::BrokenPipe.into());
        }
        let mut bytes = Vec::with_capacity(payload.len() + 14);
        FrameWriter::new(Role::Server).write_frame(&mut bytes, true, opcode, payload)?;
        self.client.write_all(&bytes)
    }

    fn close(&mut self, code: u16) {
        if !self.closed {
            let _ = self.frame(Opcode::Close, &code.to_be_bytes());
            self.closed = true;
        }
    }
}

/// A TN3270 session through the SE (`tn3270Tunnel`): the handshake, then
/// the client's binary messages to the server on this thread and the
/// server's bytes to the client on another, both unchanged, until either
/// end closes. The server's end closes the tunnel with 1000, a text
/// message with 1003, and the client's close ends the session.
fn tunnel(
    stream: &TcpStream,
    reader: &mut BufReader<&TcpStream>,
    head: &RequestHead,
    server: TcpStream,
) {
    let mut writer = stream;
    let response = match ws::accept(head) {
        Ok(response) => response,
        Err(refused) => {
            let mut out = Vec::new();
            let _ = write_response_head(&mut out, &refused.response_head());
            let _ = writer.write_all(&out);
            return;
        }
    };
    let mut out = Vec::new();
    if write_response_head(&mut out, &response).is_err() || writer.write_all(&out).is_err() {
        return;
    }
    let (Ok(client), Ok(mut from)) = (stream.try_clone(), server.try_clone()) else {
        return;
    };
    let relay = Arc::new(Mutex::new(Relay {
        client,
        closed: false,
    }));
    let to_client = relay.clone();
    let sender = thread::spawn(move || {
        let mut buffer = [0u8; 4096];
        loop {
            match from.read(&mut buffer) {
                Ok(0) | Err(_) => break,
                Ok(n) => {
                    if lock(&to_client)
                        .frame(Opcode::Binary, &buffer[..n])
                        .is_err()
                    {
                        return;
                    }
                }
            }
        }
        lock(&to_client).close(ws::close::NORMAL);
    });
    let mut messages = MessageReader::new(Role::Server, &Limits::DEFAULT);
    let mut to_server = &server;
    loop {
        match messages.read(reader) {
            Ok(Message::Binary(bytes)) => {
                if to_server.write_all(&bytes).is_err() {
                    lock(&relay).close(ws::close::NORMAL);
                    break;
                }
            }
            Ok(Message::Ping(payload)) => {
                let _ = lock(&relay).frame(Opcode::Pong, &payload);
            }
            Ok(Message::Pong(_)) => {}
            Ok(Message::Text(_)) => {
                lock(&relay).close(ws::close::UNSUPPORTED);
                break;
            }
            Ok(Message::Close(_)) => {
                lock(&relay).close(ws::close::NORMAL);
                break;
            }
            Err(_) => break,
        }
    }
    let _ = server.shutdown(Shutdown::Both);
    let _ = sender.join();
}

fn error_frame(frame: Option<&str>, problem: Problem) -> ServerFrame {
    ServerFrame::Error(ErrorFrame {
        kind: ErrorTag,
        frame: frame.map(str::to_owned),
        problem,
    })
}
