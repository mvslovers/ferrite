//! The SE's log and its hardware messages (D244 Q1, Q2).
//!
//! The log is `logs/se.log` of the CPC directory, JSON lines, one
//! [`api::Message`] each: every message the SE says of severity I, W, E
//! or F, the messages and the problem of its jobs, and one entry per
//! operation, FE0816I, with its acting user and request id
//! ([`Se::operation`]). A thread of its own writes it, so that a slow
//! disk never holds the CPC's events. At [`ROTATE`] bytes the thread
//! closes the file, renames it to `se.log.1` over the one before and
//! opens a new one, as Windows renames no open file.
//! getLog's read goes through the same thread, so that it sees every
//! entry logged before it.
//!
//! The hardware messages are the W, E and F messages that tell of the
//! CPC or of the SE itself, not of an operation ([`Se::say_hardware`]).
//! They are kept in memory, oldest first, at most [`KEPT`], and written
//! whole at each change to `logs/hardware-messages.json` with the number
//! the next one gets, so that a number is never given twice. That write
//! goes through the log's thread too: the SE writes to `logs/` there
//! alone.
//!
//! Where `logs/` cannot be written, the SE says FE0817W once and keeps,
//! for its life, the log's last [`IN_MEMORY`] entries and its hardware
//! messages in memory. A `hardware-messages.json` that cannot be read at
//! the SE's start is FE0818W: the SE starts with none kept.

use std::collections::VecDeque;
use std::fs::{self, File, OpenOptions};
use std::io::{self, BufRead, BufReader, Write};
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};
use std::time::Duration;

use ferrite_se_api::{
    self as api, EventType, FieldError, HardwareMessageChange, Problem, ProblemType, Severity,
};
use serde::{Deserialize, Serialize};
use toml::value::{Datetime, Offset};

use crate::cpc::files::write_whole;
use crate::jobs::Origin;
use crate::{Se, number, problem};

/// The directory of the log and the hardware messages, in the CPC
/// directory.
pub const DIRECTORY: &str = "logs";
/// The log's file.
pub const FILE: &str = "se.log";
/// The log's file before, which [`ROTATE`] makes of it.
pub const ROTATED: &str = "se.log.1";
/// The hardware messages' file.
pub const HARDWARE: &str = "hardware-messages.json";
/// The log's size at which it becomes [`ROTATED`]: so the log holds 8 to
/// 16 MiB.
pub const ROTATE: u64 = 8 << 20;
/// The log's entries kept in memory where `logs/` cannot be written.
pub const IN_MEMORY: usize = 10_000;
/// The hardware messages kept at most: the oldest is deleted for a new
/// one beyond.
pub const KEPT: usize = 1_000;
/// How long getLog waits for the log's thread.
const READ_WITHIN: Duration = Duration::from_secs(30);

/// What the log's thread is given to do, in its order.
enum Command {
    /// An entry to log.
    Entry(api::Message),
    /// The hardware messages' file, whole.
    Hardware(String),
    /// The entries chosen, answered on the sender.
    Read(Filter, Sender<Vec<api::Message>>),
}

/// The hardware messages kept, as their file holds them.
#[derive(Debug, Serialize, Deserialize)]
struct Kept {
    /// The number the next one gets.
    next: u64,
    /// Oldest first.
    messages: VecDeque<api::HardwareMessage>,
}

impl Kept {
    fn new() -> Self {
        Self {
            next: 1,
            messages: VecDeque::new(),
        }
    }

    /// A file's numbers made good: the next above every one kept.
    fn repaired(mut self) -> Self {
        let highest = self.messages.iter().map(|m| m.number).max();
        self.next = self.next.max(highest.map_or(1, |n| n + 1));
        self
    }

    /// Adds `message` under the next number, the oldest dropped to keep
    /// at most `most`: the one added, and the numbers dropped.
    fn add(&mut self, message: api::Message, most: usize) -> (api::HardwareMessage, Vec<u64>) {
        let number = self.next;
        self.next += 1;
        let mut dropped = Vec::new();
        while self.messages.len() >= most.max(1) {
            if let Some(oldest) = self.messages.pop_front() {
                dropped.push(oldest.number);
            }
        }
        let added = api::HardwareMessage { message, number };
        self.messages.push_back(added.clone());
        (added, dropped)
    }
}

/// The SE's log and its hardware messages.
pub(crate) struct Logs {
    /// `logs/` of the CPC directory.
    dir: PathBuf,
    /// The log's size at which it is rotated.
    limit: u64,
    to: Sender<Command>,
    /// The thread's end, until it starts.
    from: Mutex<Option<Receiver<Command>>>,
    kept: Mutex<Kept>,
    /// Why the hardware messages' file could not be read at the start.
    unread: Mutex<Option<String>>,
}

impl Logs {
    /// The log and hardware messages of the CPC directory `cpc`, the
    /// hardware messages read from their file; the log's thread is not
    /// started yet ([`Se::start_log`]).
    pub(crate) fn new(cpc: &Path) -> Self {
        Self::with_limit(cpc, ROTATE)
    }

    /// As [`Logs::new`], with the log rotated at `limit` bytes.
    pub(crate) fn with_limit(cpc: &Path, limit: u64) -> Self {
        let dir = cpc.join(DIRECTORY);
        let (kept, unread) = match fs::read_to_string(dir.join(HARDWARE)) {
            Ok(text) => match serde_json::from_str::<Kept>(&text) {
                Ok(kept) => (kept.repaired(), None),
                Err(e) => (Kept::new(), Some(e.to_string())),
            },
            // No file, or no `logs/` to hold one (FE0817W tells of that).
            Err(e)
                if matches!(
                    e.kind(),
                    io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
                ) =>
            {
                (Kept::new(), None)
            }
            Err(e) => (Kept::new(), Some(e.to_string())),
        };
        let (to, from) = mpsc::channel();
        Self {
            dir,
            limit,
            to,
            from: Mutex::new(Some(from)),
            kept: Mutex::new(kept),
            unread: Mutex::new(unread),
        }
    }

    /// A handle that logs, for the jobs.
    pub(crate) fn writer(&self) -> Writer {
        Writer(self.to.clone())
    }

    fn kept(&self) -> MutexGuard<'_, Kept> {
        self.kept.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Hands the hardware messages' file, whole, to the log's thread:
    /// under the lock of `kept`, so that the last change is written last.
    fn store(&self, kept: &Kept) {
        let text = serde_json::to_string_pretty(kept).expect("the hardware messages serialize");
        let _ = self.to.send(Command::Hardware(text + "\n"));
    }
}

/// A handle on the log.
#[derive(Clone, Debug)]
pub(crate) struct Writer(Sender<Command>);

impl std::fmt::Debug for Command {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Entry(_) => "Entry",
            Self::Hardware(_) => "Hardware",
            Self::Read(..) => "Read",
        })
    }
}

impl Writer {
    /// Logs `m`, if it is of severity I, W, E or F, the API's: a trace
    /// or a debug message (T, D), which no message is, would be an event
    /// alone.
    pub(crate) fn log(&self, m: api::Message) {
        if rank(&m.severity) >= rank(&Severity::Info) {
            let _ = self.0.send(Command::Entry(m));
        }
    }

    /// Logs the messages of a job that ended, and its problem where it
    /// names an FE message, each with the job's acting user and request
    /// id where it has none of its own.
    pub(crate) fn job(&self, job: &api::Job) {
        let of_job = |mut m: api::Message| {
            if m.acting_user.is_none() {
                m.acting_user.clone_from(&job.acting_user);
            }
            if m.request_id.is_none() {
                m.request_id.clone_from(&job.request_id);
            }
            m
        };
        for m in job.messages.iter().flatten() {
            self.log(of_job(m.clone()));
        }
        if let Some(p) = &job.error
            && let Some(id) = &p.message_id
        {
            self.log(of_job(api::Message {
                id: id.clone(),
                severity: severity_of(id),
                text: p
                    .detail
                    .clone()
                    .or_else(|| p.title.clone())
                    .unwrap_or_default(),
                time: job.ended.clone(),
                cpu: None,
                device: None,
                acting_user: None,
                request_id: None,
                line: None,
            }));
        }
    }
}

/// A message's severity, by the last letter of its identifier.
fn severity_of(id: &str) -> Severity {
    match id.chars().last() {
        Some('W') => Severity::Warning,
        Some('E') => Severity::Error,
        Some('F') => Severity::Fatal,
        _ => Severity::Info,
    }
}

/// A severity's rank: I < W < E < F; one this version does not
/// know, below them all.
pub(crate) fn rank(s: &Severity) -> u8 {
    match s {
        Severity::Info => 1,
        Severity::Warning => 2,
        Severity::Error => 3,
        Severity::Fatal => 4,
        _ => 0,
    }
}

/// A time of RFC 3339 with its offset as seconds since 1970 in UTC and
/// nanoseconds: none for a date, a time or a local date and time alone.
fn instant(text: &str) -> Option<(i64, u32)> {
    let dt: Datetime = text.parse().ok()?;
    let (date, time, offset) = (dt.date?, dt.time?, dt.offset?);
    // Days from 1970-01-01 to the date (the proleptic Gregorian
    // calendar's civil date to days).
    let (y, m, d) = (
        i64::from(date.year),
        i64::from(date.month),
        i64::from(date.day),
    );
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    let offset = match offset {
        Offset::Z => 0,
        Offset::Custom { minutes } => i64::from(minutes) * 60,
    };
    let seconds = days * 86_400
        + i64::from(time.hour) * 3_600
        + i64::from(time.minute) * 60
        + i64::from(time.second.unwrap_or(0))
        - offset;
    Some((seconds, time.nanosecond.unwrap_or(0)))
}

/// getLog's choice of entries (D244 Q1).
#[derive(Clone, Debug, Default)]
pub(crate) struct Filter {
    /// The entries at or after this.
    since: Option<(i64, u32)>,
    /// The entries of this rank or above.
    severity: Option<u8>,
    /// The last this many, after both.
    last: Option<usize>,
}

impl Filter {
    /// getLog's parameters: 422 for a `since` that is no date and time
    /// with its offset, and a severity this version does not know.
    pub(crate) fn of(q: &api::LogQuery) -> Result<Self, Problem> {
        let mut errors = Vec::new();
        let since = q.since.as_deref().and_then(|s| {
            let at = instant(s);
            if at.is_none() {
                errors.push(FieldError::parameter(
                    "since",
                    "not a date and time of RFC 3339 with its offset",
                ));
            }
            at
        });
        let severity = q.severity.as_ref().map(rank);
        if severity == Some(0) {
            errors.push(FieldError::parameter("severity", "not a severity"));
        }
        if !errors.is_empty() {
            return Err(Problem::invalid(errors));
        }
        Ok(Self {
            since,
            severity,
            last: q.last.map(|n| n as usize),
        })
    }

    fn admits(&self, m: &api::Message) -> bool {
        self.severity.is_none_or(|least| rank(&m.severity) >= least)
            && self.since.is_none_or(|since| {
                m.time
                    .as_deref()
                    .and_then(instant)
                    .is_some_and(|at| at >= since)
            })
    }

    /// The entries it admits, the last [`Filter::last`] of them.
    fn choose(&self, entries: impl Iterator<Item = api::Message>) -> Vec<api::Message> {
        let mut chosen: VecDeque<api::Message> = VecDeque::new();
        for m in entries.filter(|m| self.admits(m)) {
            chosen.push_back(m);
            if self.last.is_some_and(|n| chosen.len() > n) {
                chosen.pop_front();
            }
        }
        chosen.into()
    }
}

/// The log's thread: its file and, once `logs/` could not be written, its
/// memory.
struct Thread {
    dir: PathBuf,
    limit: u64,
    /// The log's file and its size.
    file: Option<(File, u64)>,
    /// The entries kept in memory, once `logs/` could not be written.
    memory: Option<VecDeque<api::Message>>,
    se: Weak<Se>,
}

impl Thread {
    fn run(mut self, from: &Receiver<Command>) {
        for command in from {
            match command {
                Command::Entry(m) => self.entry(m),
                Command::Hardware(text) => self.hardware(&text),
                Command::Read(filter, reply) => {
                    let _ = reply.send(self.read(&filter));
                }
            }
        }
    }

    fn entry(&mut self, m: api::Message) {
        if self.memory.is_none() {
            let mut line = serde_json::to_vec(&m).expect("a message serializes");
            line.push(b'\n');
            match self.append(&line) {
                Ok(()) => return,
                Err(e) => self.failed(&e),
            }
        }
        if let Some(memory) = &mut self.memory {
            memory.push_back(m);
            if memory.len() > IN_MEMORY {
                memory.pop_front();
            }
        }
    }

    /// Appends a line to the log's file: opened at the first, and rotated
    /// before a line that would take it beyond its limit.
    fn append(&mut self, line: &[u8]) -> io::Result<()> {
        if self.file.is_none() {
            self.file = Some(self.open()?);
        }
        if self
            .file
            .as_ref()
            .is_some_and(|(_, size)| *size > 0 && size + line.len() as u64 > self.limit)
        {
            self.rotate()?;
        }
        let (file, size) = self.file.as_mut().expect("opened above");
        file.write_all(line)?;
        *size += line.len() as u64;
        Ok(())
    }

    fn open(&self) -> io::Result<(File, u64)> {
        fs::create_dir_all(&self.dir)?;
        let file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(self.dir.join(FILE))?;
        let size = file.metadata()?.len();
        Ok((file, size))
    }

    /// The log's file closed, renamed to `se.log.1` over the one before,
    /// and a new one opened (B3).
    fn rotate(&mut self) -> io::Result<()> {
        self.file = None;
        fs::rename(self.dir.join(FILE), self.dir.join(ROTATED))?;
        self.file = Some(self.open()?);
        Ok(())
    }

    fn hardware(&mut self, text: &str) {
        if self.memory.is_some() {
            return;
        }
        let written = fs::create_dir_all(&self.dir)
            .and_then(|()| write_whole(&self.dir.join(HARDWARE), text));
        if let Err(e) = written {
            self.failed(&e);
        }
    }

    /// `logs/` cannot be written: from now on the log is kept in memory,
    /// and the SE says so once (FE0817W).
    fn failed(&mut self, e: &io::Error) {
        if self.memory.is_some() {
            return;
        }
        self.memory = Some(VecDeque::new());
        self.file = None;
        if let Some(se) = self.se.upgrade() {
            se.say_hardware(unwritable(e));
        }
    }

    /// The entries of `se.log.1`, then `se.log`, then those in memory,
    /// that `filter` chooses. A line that is no message (the last, cut
    /// short when the SE was killed) is passed over.
    fn read(&self, filter: &Filter) -> Vec<api::Message> {
        let lines = [ROTATED, FILE].into_iter().flat_map(|name| {
            File::open(self.dir.join(name))
                .map(|f| BufReader::new(f).lines().map_while(Result::ok))
                .into_iter()
                .flatten()
        });
        let from_files = lines.filter_map(|line| serde_json::from_str::<api::Message>(&line).ok());
        let from_memory = self.memory.iter().flatten().cloned();
        filter.choose(from_files.chain(from_memory))
    }
}

/// FE0817W: `logs/` cannot be written.
fn unwritable(e: &io::Error) -> api::Message {
    said(
        number::LOG_IN_MEMORY,
        Severity::Warning,
        format!(
            "{DIRECTORY}/ of the CPC directory cannot be written ({e}): the SE keeps its log, \
             the last {IN_MEMORY} entries, and its hardware messages in memory until it ends"
        ),
    )
}

/// An FE message of the SE's, said now.
fn said(n: u16, severity: Severity, text: String) -> api::Message {
    let letter = match severity {
        Severity::Warning => 'W',
        Severity::Error => 'E',
        _ => 'I',
    };
    api::Message {
        id: format!("FE{n:04}{letter}"),
        severity,
        text,
        time: Some(crate::now()),
        cpu: None,
        device: None,
        acting_user: None,
        request_id: None,
        line: None,
    }
}

impl Se {
    /// Starts the log's thread, and logs the messages of the SE's start,
    /// `start`, which its console has; says FE0818W, a hardware message,
    /// for a hardware messages' file that cannot be read, and gives it
    /// for the console.
    pub(crate) fn start_log(
        self: &Arc<Self>,
        start: &[api::Message],
    ) -> Option<ferrite_control::Message> {
        let from = self
            .logs
            .from
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        if let Some(from) = from {
            let thread = Thread {
                dir: self.logs.dir.clone(),
                limit: self.logs.limit,
                file: None,
                memory: None,
                se: Arc::downgrade(self),
            };
            let _ = std::thread::Builder::new()
                .name("se-log".into())
                .spawn(move || thread.run(&from));
        }
        for m in start {
            self.log(m.clone());
        }
        let unread = self
            .logs
            .unread
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        unread.map(|why| {
            let m = ferrite_control::Message::warning(
                number::HARDWARE_UNREAD,
                format!(
                    "{DIRECTORY}/{HARDWARE} cannot be read ({why}): the SE starts with no \
                     hardware messages kept, and writes the file anew at the next change"
                ),
            );
            self.say_hardware(crate::cpc::message(&m));
            m
        })
    }

    /// Logs `m` (I, W, E or F) without saying it.
    pub(crate) fn log(&self, m: api::Message) {
        self.logs.writer().log(m);
    }

    /// Says `m` (a `message` event, and the log), and keeps it as a
    /// hardware message if it is of severity W, E or F: a message that
    /// tells of the CPC or of the SE itself, not of an operation (D244
    /// Q2). The `message` event comes first, then the `hardware-message`.
    pub(crate) fn say_hardware(&self, m: api::Message) {
        let kept = rank(&m.severity) >= rank(&Severity::Warning);
        self.say(m.clone());
        if kept {
            self.keep(m);
        }
    }

    /// Keeps `m` as a hardware message with the next number, the oldest
    /// deleted beyond [`KEPT`]: each change published and stored under
    /// the lock, so that the events and the file come in its order.
    fn keep(&self, message: api::Message) {
        let mut kept = self.logs.kept();
        let (added, dropped) = kept.add(message, KEPT);
        for number in dropped {
            self.publish_hardware(None, Some(number));
        }
        self.publish_hardware(Some(added), None);
        self.logs.store(&kept);
    }

    fn publish_hardware(&self, added: Option<api::HardwareMessage>, deleted: Option<u64>) {
        self.events.publish(EventType::HardwareMessage, |e| {
            e.hardware_message = Some(HardwareMessageChange { added, deleted });
        });
    }

    /// The hardware messages, oldest first (`listHardwareMessages`).
    pub fn hardware_messages(&self) -> Vec<api::HardwareMessage> {
        let mut kept: Vec<_> = self.logs.kept().messages.iter().cloned().collect();
        self.paths.messages(kept.iter_mut().map(|m| &mut m.message));
        kept
    }

    /// How many hardware messages are kept (`CpcSummary`).
    pub(crate) fn hardware_count(&self) -> u64 {
        self.logs.kept().messages.len() as u64
    }

    /// Deletes the hardware message `number` (`deleteHardwareMessage`):
    /// 404 for a number not kept.
    pub fn delete_hardware_message(&self, number: u64) -> Result<(), Problem> {
        let mut kept = self.logs.kept();
        let Some(at) = kept.messages.iter().position(|m| m.number == number) else {
            return Err(problem(
                ProblemType::NotFound,
                404,
                format!("no hardware message {number} is kept"),
            ));
        };
        kept.messages.remove(at);
        self.publish_hardware(None, Some(number));
        self.logs.store(&kept);
        Ok(())
    }

    /// The log's entries that `q` chooses, oldest first (`getLog`): 422
    /// for a parameter refused, 500 where the log's thread does not
    /// answer.
    pub fn read_log(&self, q: &api::LogQuery) -> Result<Vec<api::Message>, Problem> {
        let filter = Filter::of(q)?;
        let (tx, rx) = mpsc::channel();
        let asked = self.logs.to.send(Command::Read(filter, tx));
        match asked.ok().and_then(|()| rx.recv_timeout(READ_WITHIN).ok()) {
            Some(mut entries) => {
                self.paths.messages(&mut entries);
                Ok(entries)
            }
            None => Err(crate::failed("the SE's log does not answer")),
        }
    }

    /// Logs an operation (FE0816I, D244 Q1): every request that is not
    /// a GET (nor a CORS preflight), and every one that fails, 400 or
    /// above; never a body. `answered` is its status
    /// and the job it started, none where the connection ended first.
    pub(crate) fn operation(
        &self,
        method: &str,
        target: &str,
        from: Option<SocketAddr>,
        origin: &Origin,
        answered: Option<(u16, Option<String>)>,
    ) {
        let failed = answered.as_ref().is_some_and(|(status, _)| *status >= 400);
        if !failed && matches!(method, "GET" | "OPTIONS") {
            return;
        }
        let from = from.map_or(String::new(), |a| format!(" from {a}"));
        let how = match answered {
            Some((status, Some(job))) => format!("{status}, job {job}"),
            Some((status, None)) => status.to_string(),
            None => "no reply, the connection ended".into(),
        };
        self.entry(origin, format!("{method} {target}{from}: {how}"));
    }

    /// Logs a `console-input` frame of the event stream (FE0816I): typed,
    /// or refused with its problem's status; never its line.
    pub(crate) fn console_typed(
        &self,
        device: &str,
        from: Option<SocketAddr>,
        origin: &Origin,
        refused: Option<u16>,
    ) {
        let from = from.map_or(String::new(), |a| format!(" from {a}"));
        let how = refused.map_or("typed".into(), |status| format!("refused, {status}"));
        self.entry(
            origin,
            format!(
                "console-input for {device} on {}/events{from}: {how}",
                api::V1
            ),
        );
    }

    fn entry(&self, origin: &Origin, text: String) {
        let mut m = said(number::OPERATION, Severity::Info, text);
        m.acting_user.clone_from(&origin.acting_user);
        m.request_id.clone_from(&origin.request_id);
        self.log(m);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn message(id: &str, time: &str) -> api::Message {
        api::Message {
            id: id.into(),
            severity: severity_of(id),
            text: format!("{id} at {time}"),
            time: Some(time.into()),
            cpu: None,
            device: None,
            acting_user: None,
            request_id: None,
            line: None,
        }
    }

    #[test]
    fn a_time_with_its_offset_is_an_instant() {
        assert_eq!(instant("1970-01-01T00:00:00Z"), Some((0, 0)));
        assert_eq!(instant("2026-12-15T20:00:00Z"), Some((1_797_364_800, 0)));
        assert_eq!(
            instant("2026-12-15T21:00:00+01:00"),
            instant("2026-12-15T20:00:00Z")
        );
        assert_eq!(
            instant("2000-02-29T00:00:01.5Z"),
            Some((951_782_401, 500_000_000))
        );
        assert_eq!(instant("2026-12-15T20:00:00"), None);
        assert_eq!(instant("2026-12-15"), None);
        assert_eq!(instant("now"), None);
    }

    #[test]
    fn the_filter_takes_since_severity_and_the_last() {
        let entries = || {
            vec![
                message("FE0801I", "2026-12-15T10:00:00Z"),
                message("FE0807W", "2026-12-15T11:00:00Z"),
                message("FE0808E", "2026-12-15T12:00:00Z"),
                message("FE0816I", "2026-12-15T13:00:00Z"),
            ]
            .into_iter()
        };
        let ids = |q: &str| {
            let q = <api::LogQuery as api::Query>::parse(q).unwrap();
            Filter::of(&q)
                .unwrap()
                .choose(entries())
                .into_iter()
                .map(|m| m.id)
                .collect::<Vec<_>>()
        };
        assert_eq!(ids(""), ["FE0801I", "FE0807W", "FE0808E", "FE0816I"]);
        assert_eq!(ids("severity=W"), ["FE0807W", "FE0808E"]);
        assert_eq!(
            ids("severity=I"),
            ["FE0801I", "FE0807W", "FE0808E", "FE0816I"]
        );
        assert_eq!(
            ids("since=2026-12-15T12:00:00%2B01:00"),
            ["FE0807W", "FE0808E", "FE0816I"]
        );
        assert_eq!(ids("since=2026-12-15T12:00:00Z&last=1"), ["FE0816I"]);
        assert_eq!(ids("severity=W&last=1"), ["FE0808E"]);
        assert_eq!(ids("last=3"), ["FE0807W", "FE0808E", "FE0816I"]);
        let refused = |q: &str| {
            let q = <api::LogQuery as api::Query>::parse(q).unwrap();
            Filter::of(&q).unwrap_err().status
        };
        assert_eq!(refused("since=yesterday"), Some(422));
        assert_eq!(refused("since=2026-12-15T12:00:00"), Some(422));
    }

    #[test]
    fn a_file_s_next_number_is_above_every_one_kept() {
        let kept: Kept = serde_json::from_str(
            r#"{"next": 2, "messages": [{"id": "FE0807W", "severity": "W", "text": "x", "number": 7}]}"#,
        )
        .unwrap();
        assert_eq!(kept.repaired().next, 8);
        let kept: Kept = serde_json::from_str(r#"{"next": 12, "messages": []}"#).unwrap();
        assert_eq!(kept.repaired().next, 12);
    }

    #[test]
    fn the_oldest_is_dropped_past_the_most_kept_and_no_number_comes_again() {
        let mut kept = Kept::new();
        let numbers = |k: &Kept| k.messages.iter().map(|m| m.number).collect::<Vec<_>>();
        for _ in 0..3 {
            let (added, dropped) = kept.add(message("FE0807W", "2026-12-15T10:00:00Z"), 3);
            assert!(dropped.is_empty());
            assert_eq!(added.message.id, "FE0807W");
        }
        assert_eq!(numbers(&kept), [1, 2, 3]);
        let (added, dropped) = kept.add(message("FE0808E", "2026-12-15T11:00:00Z"), 3);
        assert_eq!((added.number, dropped), (4, vec![1]));
        assert_eq!(numbers(&kept), [2, 3, 4]);
        // Fewer kept than before (a lower limit): the oldest go together.
        let (added, dropped) = kept.add(message("FE0809W", "2026-12-15T12:00:00Z"), 2);
        assert_eq!((added.number, dropped), (5, vec![2, 3]));
        // Deleted, the numbers are not given again.
        kept.messages.clear();
        assert_eq!(kept.add(message("FE0807W", "x"), 3).0.number, 6);
    }

    #[test]
    fn the_log_is_rotated_closed_and_read_across_both_files() {
        let dir = std::env::temp_dir().join(format!("ferrite-se-log-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let line = serde_json::to_vec(&message("FE0801I", "2026-12-15T10:00:00Z"))
            .unwrap()
            .len() as u64
            + 1;
        let mut thread = Thread {
            dir: dir.join(DIRECTORY),
            limit: line * 3,
            file: None,
            memory: None,
            se: Weak::new(),
        };
        for n in 0..8 {
            thread.entry(message("FE0801I", &format!("2026-12-15T10:00:0{n}Z")));
        }
        // Three lines a file: the last two in se.log, the three before
        // them in se.log.1, the first three gone.
        let size = |name| fs::metadata(dir.join(DIRECTORY).join(name)).unwrap().len();
        assert_eq!(size(FILE), line * 2);
        assert_eq!(size(ROTATED), line * 3);
        let all = thread.read(&Filter::default());
        let times: Vec<_> = all.iter().map(|m| m.time.clone().unwrap()).collect();
        assert_eq!(times.len(), 5);
        assert!(times[0].ends_with(":03Z") && times[4].ends_with(":07Z"));
        // A line cut short is passed over.
        fs::OpenOptions::new()
            .append(true)
            .open(dir.join(DIRECTORY).join(FILE))
            .unwrap()
            .write_all(b"{\"id\": \"FE08")
            .unwrap();
        assert_eq!(thread.read(&Filter::default()).len(), 5);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_log_that_cannot_be_written_is_kept_in_memory() {
        // `logs` a file, so that the directory cannot be made.
        let dir = std::env::temp_dir().join(format!("ferrite-se-nolog-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join(DIRECTORY), "not a directory").unwrap();
        let mut thread = Thread {
            dir: dir.join(DIRECTORY),
            limit: ROTATE,
            file: None,
            memory: None,
            se: Weak::new(),
        };
        for n in 0..(IN_MEMORY + 2) {
            thread.entry(message("FE0816I", &format!("2026-12-15T10:00:00Z#{n}")));
        }
        thread.hardware("{}");
        let all = thread.read(&Filter::default());
        assert_eq!(all.len(), IN_MEMORY);
        assert!(all[0].text.ends_with("#2"));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_job_s_messages_and_problem_are_logged_as_the_job_s() {
        let (tx, rx) = mpsc::channel();
        let writer = Writer(tx);
        let job: api::Job = serde_json::from_value(serde_json::json!({
            "id": "4",
            "operation": "powerOnReset",
            "target": "/api/v1/cpcs/C",
            "state": "failed",
            "started": "2026-12-15T10:00:00Z",
            "ended": "2026-12-15T10:00:05Z",
            "acting_user": "oper",
            "request_id": "r-1",
            "messages": [
                {"id": "FE0813W", "severity": "W", "text": "changed"},
                {"id": "FE0815T", "severity": "T", "text": "traced"}
            ],
            "error": {"status": 500, "detail": "ended", "message_id": "FE0806E"}
        }))
        .unwrap();
        writer.job(&job);
        drop(writer);
        let logged: Vec<api::Message> = rx
            .iter()
            .filter_map(|c| match c {
                Command::Entry(m) => Some(m),
                _ => None,
            })
            .collect();
        assert_eq!(logged.len(), 2, "{logged:?}");
        assert_eq!(logged[0].id, "FE0813W");
        assert_eq!(logged[1].id, "FE0806E");
        assert_eq!(logged[1].severity, Severity::Error);
        assert_eq!(logged[1].text, "ended");
        assert!(
            logged
                .iter()
                .all(|m| m.acting_user.as_deref() == Some("oper")
                    && m.request_id.as_deref() == Some("r-1"))
        );
    }
}
