//! The Support Element's process (D229 step 3): it serves the SE API
//! (docs/se-api/openapi.yaml) over Ferrite's own HTTP (crates/http, D227
//! (2)) and controls its CPC over the control connection (crates/control,
//! D229).
//!
//! Step 3a serves the CPC's state, its jobs, power on, the power-on reset
//! and power off, and the event stream (`status`, `jobs`, `messages`);
//! step 3b the orders to the image's CPUs and the rate control, the
//! displays and the alter of storage, the address compares and their
//! trace, and the integrated console; step 3c the power-on reset with
//! another IOCDS slot, deactivate, the dumps, and the load with its
//! script, activation and scripts (`runScript`), by the operator's
//! commands (crates/command), whose scripts run in the SE; step 3d the
//! CPC's settings, kept in `run/settings.toml` (D241 Q1); step 3e serves
//! all but the load, activation and scripts within `ferrite run --api`
//! over the run's own CPC ([`Starter::within`]). D242's step 1 serves the
//! configuration files: cpc.toml, the profiles, the device map and the
//! IOCP sources (`cpc::files`); step 2 the IOCDS slots, their builds and
//! the SE's rule for the slot at a power-on reset (`cpc::slots`). D244's
//! step 1 keeps the SE's log and its hardware messages (`log`). D249
//! samples the CPC's counters each second and the host the SE runs on
//! (`host`, `getHost`). D247's step 5b lists the systems an image is put
//! on with and checks one against the CPC's hardware (`cpc::systems`).
//! Every other operation answers 501 `later` until its step builds it.
//!
//! The SE owns one CPC. [`Server::bind`] listens on `[se] listen` and
//! takes over a CPC process that runs already (D227 (4)), found by its
//! files, never by a process id; [`Server::serve`] serves until the
//! process ends. While it runs it holds the lock of its CPC directory and
//! is recorded for the user's programs ([`Running`], D251 M2). The SE's
//! state of its CPC is the SE's own: a CPC whose connection is lost is
//! `status-check`, and runs on.

// A refused request's Problem is its reply, made once per request and
// written at once: boxing it would buy nothing.
#![allow(clippy::result_large_err)]

use std::io;
use std::net::{SocketAddr, TcpListener, ToSocketAddrs};
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicU64;
use std::sync::{Arc, Mutex, PoisonError, TryLockError, mpsc};
use std::time::{Duration, Instant};

use ferrite_control::{Message, Severity};
use ferrite_se::config::CpcDirectory;
use ferrite_se_api::{ApiToken, Problem, ProblemType};
use ferrite_system::space;

use cpc::paths::Paths;

mod cpc;
mod events;
mod host;
mod http;
mod jobs;
mod library;
mod listen;
mod log;
pub mod number;
mod running;
mod socket;
mod token;

pub use cpc::{
    Link, POWER_OFF_BOUND, Process, Processes, START_BOUND, StartError, Started, Starter, Steps,
    WITHIN, WITHIN_LOAD, cpu_state, image_state,
};
pub use events::{Events, KEPT as EVENTS_KEPT, Out};
pub use jobs::{KEPT as JOBS_KEPT, Origin};
pub use running::Running;

/// The time now, as the API writes it (RFC 3339, UTC).
pub(crate) fn now() -> String {
    ferrite_se::iocds::now().to_string()
}

/// A problem of a type, with its status and this occurrence's detail.
pub(crate) fn problem(kind: ProblemType, status: u16, detail: impl Into<String>) -> Problem {
    Problem {
        detail: Some(detail.into()),
        ..Problem::new(kind, status)
    }
}

/// A failure of the SE itself: 500, no type of the API's.
pub(crate) fn failed(detail: impl Into<String>) -> Problem {
    Problem {
        title: Some("The SE failed".into()),
        status: Some(500),
        detail: Some(detail.into()),
        ..Problem::default()
    }
}

/// 507 `no-space`: the file system has no room for what the SE writes.
pub(crate) fn no_space(detail: impl Into<String>) -> Problem {
    problem(ProblemType::NoSpace, 507, detail)
}

/// What is free on the file system of `dir`, as a clause of a detail.
fn free_there(dir: &Path) -> String {
    space::free(dir).map_or_else(String::new, |free| {
        format!("; {} MiB are free there", free >> 20)
    })
}

/// The write of `what`, of `needs` bytes where they are known, to a file
/// in `dir` failed: 507 `no-space` where the file system is full, else a
/// failure of the SE.
pub(crate) fn not_written(what: &str, needs: Option<usize>, dir: &Path, e: &io::Error) -> Problem {
    let why = format!("{what} cannot be written: {e}");
    if !space::is_full(e) {
        return failed(why);
    }
    let needs = needs.map_or_else(String::new, |n| format!("; it needs {n} bytes"));
    no_space(format!("{why}{needs}{}", free_there(dir)))
}

/// The problem `p` of a job that writes to `dir`: `no-space` where its
/// detail tells of a full file system, with what is free there now, after
/// the job removed what it had written.
pub(crate) fn job_failed(p: Problem, dir: &Path) -> Problem {
    let Some(why) = p.detail.as_deref().filter(|d| space::tells_of_full(d)) else {
        return p;
    };
    let detail = if space::host_tells_of_full(why) {
        format!("{why}{}", free_there(dir))
    } else {
        why.to_string()
    };
    Problem {
        detail: Some(detail),
        title: p.title,
        message_id: p.message_id,
        ..Problem::new(ProblemType::NoSpace, 507)
    }
}

/// What an SE serves, and where.
#[derive(Clone, Debug)]
pub struct Config {
    /// The CPC's name.
    pub name: String,
    /// Its model, `3033`.
    pub model: String,
    /// Its serial number, `000001` (D249 Q1).
    pub serial: Option<String>,
    /// Its directory.
    pub dir: PathBuf,
    /// Ferrite's own settings, `ferrite.toml`
    /// ([`ferrite_system::storage::settings`]), read for the storage roots;
    /// none for none.
    pub settings: Option<PathBuf>,
    /// `[se] listen`.
    pub listen: String,
    /// `[se] allow_origins`.
    pub allow_origins: Vec<String>,
    /// `[se] host_names`: more names `Host` may give.
    pub host_names: Vec<String>,
    /// `[se] power_off_limit`: how long the CPC's power-off may take in
    /// all before the SE kills its process; none for no limit (D240 B3).
    pub power_off_limit: Option<Duration>,
    /// Ferrite's version, for `getVersion`.
    pub version: String,
    /// The build's commit, for `getVersion`.
    pub commit: Option<String>,
    /// A new token at this start (`--new-token`, D248 Q1), where the
    /// token's file has one.
    pub new_token: bool,
    /// The token itself in FE0840I, for a start whose standard error, or
    /// the run's console, is a terminal (D248 Q4); never in the log.
    pub show_token: bool,
    /// The user's directory of the SEs that run
    /// ([`ferrite_se_api::places::run`], D251 M2), where the SE records
    /// itself; none for no record.
    pub records: Option<PathBuf>,
}

impl Config {
    /// The configuration of a CPC directory, with the build's version and
    /// commit; without Ferrite's own settings, which the caller names.
    pub fn of(directory: &CpcDirectory, version: &str, commit: Option<&str>) -> Self {
        Self {
            name: directory.cpc.name.clone(),
            model: directory.cpc.model.clone(),
            serial: directory.cpc.serial(),
            // In full, as `ferrite run --api` may have it by its name alone,
            // which does not tell the home it is in.
            dir: std::path::absolute(&directory.path).unwrap_or_else(|_| directory.path.clone()),
            settings: None,
            listen: directory.cpc.se.listen.clone(),
            allow_origins: directory.cpc.se.allow_origins.clone(),
            host_names: directory.cpc.se.host_names.clone(),
            power_off_limit: match directory.cpc.se.power_off_limit {
                0 => None,
                seconds => Some(Duration::from_secs(seconds)),
            },
            version: version.to_string(),
            commit: commit.map(str::to_string),
            new_token: false,
            show_token: false,
            records: None,
        }
    }
}

/// The SE: its CPC, its jobs and its events.
pub struct Se {
    /// The CPC's name.
    name: String,
    /// Its model.
    model: String,
    /// Its serial number (D249 Q1).
    serial: Option<String>,
    /// Its directory.
    dir: PathBuf,
    /// Ferrite's own settings, `ferrite.toml`.
    settings: Option<PathBuf>,
    /// Ferrite's version and the build's commit.
    version: String,
    commit: Option<String>,
    events: Events,
    /// The host's directories, which no answer names.
    paths: Arc<Paths>,
    jobs: jobs::Jobs,
    starter: Box<dyn Starter>,
    /// `[se] power_off_limit`.
    power_off_limit: Option<Duration>,
    state: Mutex<cpc::State>,
    /// Held by a power-on reset and a power off while they run, so that
    /// one ends before the next begins.
    power: Mutex<()>,
    /// The next order's id, shared with whoever else gives the CPC
    /// orders ([`Starter::orders`]).
    orders: Arc<AtomicU64>,
    /// The media files the DASD jobs hold (D231 step 4).
    held: library::dasd::Held,
    /// Held while the settings are changed, so that their file holds the
    /// last change (D241 Q1).
    settings_written: Mutex<()>,
    /// Held while a configuration file is written, from the compare of
    /// its ETag to its rename (D242 Q1), and while an IOCDS slot is built,
    /// erased or looked at for a power-on reset (Q3, Q4).
    files_written: Mutex<()>,
    /// The builds of IOCDS slots that run (D242 Q4).
    builds: cpc::Builds,
    /// The fetches of releases that run (D247 step 5e).
    fetches: cpc::fetch::Fetches,
    /// The SE's log and its hardware messages (D244 Q1, Q2).
    logs: log::Logs,
    /// The host's processors and memory as the sampler refreshes them
    /// (D249 Q5).
    host: Mutex<host::Sampler>,
    /// The CPC's images as the SE saw them last (D247 step 5a).
    images: Mutex<cpc::images::Looks>,
}

impl Se {
    fn new(config: &Config, starter: Box<dyn Starter>) -> Self {
        let instance = ferrite_http::ws::random::<8>()
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect::<String>();
        let orders = starter.orders();
        let logs = log::Logs::new(&config.dir);
        let paths = Arc::new(Paths::new(&config.dir, config.settings.as_deref()));
        Self {
            name: config.name.clone(),
            model: config.model.clone(),
            serial: config.serial.clone(),
            dir: config.dir.clone(),
            settings: config.settings.clone(),
            version: config.version.clone(),
            commit: config.commit.clone(),
            events: Events::new(&config.name, &instance).hiding(Arc::clone(&paths)),
            paths,
            jobs: jobs::Jobs::logged(logs.writer()),
            starter,
            power_off_limit: config.power_off_limit,
            state: Mutex::new(cpc::State::new()),
            power: Mutex::new(()),
            orders,
            held: library::dasd::Held::default(),
            settings_written: Mutex::new(()),
            files_written: Mutex::new(()),
            builds: cpc::Builds::default(),
            fetches: cpc::fetch::Fetches::default(),
            logs,
            host: Mutex::new(host::Sampler::new()),
            images: Mutex::new(cpc::images::Looks::new(&config.name)),
        }
    }

    /// `getHost`: the host the SE runs on (D249 Q5). The sampler's lock
    /// is held only to take what it sampled, not through the file system,
    /// which may be slow, so that the sample second is not held up.
    fn host(&self) -> ferrite_se_api::Host {
        let sampled = self
            .host
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .sampled();
        host::host(sampled, &self.dir)
    }

    /// Refreshes the host's processors and memory: each sample second
    /// ([`events::sample`]).
    fn sample_host(&self) {
        self.host
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .tick();
    }

    /// The CPC directory as it is now: the profiles are read at their use.
    fn directory(&self) -> Result<CpcDirectory, String> {
        CpcDirectory::open(&self.dir)
    }

    /// The SE's events.
    pub fn events(&self) -> &Events {
        &self.events
    }

    /// Waits up to `bound` for the power-on reset or the power off that
    /// runs to end, its job's end published: whether none runs then.
    /// `ferrite run --api` ends so after the SE's power off (D229 step
    /// 3e).
    pub fn settled(&self, bound: Duration) -> bool {
        let end = Instant::now() + bound;
        loop {
            match self.power.try_lock() {
                Ok(_) | Err(TryLockError::Poisoned(_)) => return true,
                Err(TryLockError::WouldBlock) if Instant::now() >= end => return false,
                Err(TryLockError::WouldBlock) => std::thread::sleep(Duration::from_millis(5)),
            }
        }
    }
}

/// Whether a listen address is a loopback one (FE0801I) or not (FE0802W).
fn loopback(address: &SocketAddr) -> bool {
    address.ip().is_loopback()
}

/// The host of `[se] listen`, which `Host` may name besides the loopback
/// names: an IPv6 address keeps its brackets.
fn listen_host(listen: &str) -> &str {
    listen.rsplit_once(':').map_or(listen, |(host, _)| host)
}

/// The SE API's server.
pub struct Server {
    listener: TcpListener,
    /// Starts the serving of the loopback address's listener beside it
    /// ([`listen`]), on the thread that has it.
    loopback: Option<mpsc::Sender<(Arc<Se>, Arc<http::Http>)>>,
    se: Arc<Se>,
    http: http::Http,
    token: ApiToken,
    running: Arc<Running>,
}

impl Server {
    /// Takes the lock of the CPC directory (D251 Q4) and the SE API's
    /// token, kept or new (D248 Q1, Q2), listens on `[se] listen`, writes
    /// the port to `run/se.port` when it was 0, records the SE as running,
    /// and takes over the CPC process that runs, if one answers, or the CPC
    /// within this process (`ferrite run --api`). The messages of its
    /// start: where it listens, to whom (FE0801I, FE0802W), the token's
    /// file (FE0840I, with the token where `show_token` asks, which the log
    /// never has), FE0844I if it could not be recorded, and the CPC process
    /// found (FE0804I); FE0843E where another SE runs for the CPC
    /// directory, FE0841E for a token's file it does not take, and FE0803E
    /// if it cannot listen.
    pub fn bind(
        config: &Config,
        starter: Box<dyn Starter>,
    ) -> Result<(Self, Vec<Message>), Message> {
        // The lock before all else: a second SE changes nothing of the
        // first one's, its token least of all.
        let (running, unlocked) = Running::take(&config.dir)?;
        // The token before the SE listens: a client that reads its file
        // once the SE answers reads this one.
        let (token, file, _) = token::place(&config.dir, config.new_token)
            .map_err(|why| Message::new(number::TOKEN_FILE, Severity::Error, why))?;
        let not_listening = |e: &dyn std::fmt::Display| {
            Message::new(
                number::NOT_LISTENING,
                Severity::Error,
                format!("the SE cannot listen on {}: {e}", config.listen),
            )
        };
        if let Some(bad) = config
            .host_names
            .iter()
            .find(|n| !ferrite_http::host::is_host_name(n))
        {
            return Err(not_listening(&format!(
                "[se] host_names: {bad:?} is not a host's name (a name or an address, \
                 without a port)"
            )));
        }
        let addresses: Vec<SocketAddr> = config
            .listen
            .to_socket_addrs()
            .map_err(|e| not_listening(&e))?
            .collect();
        let (listener, beside) = listen::listen(&addresses).map_err(|e| not_listening(&e))?;
        let address = listener.local_addr().map_err(|e| not_listening(&e))?;
        let beside = beside
            .map(on_its_thread)
            .transpose()
            .map_err(|e| not_listening(&e))?;
        if addresses.iter().any(|a| a.port() == 0) {
            write_port(&config.dir, address.port()).map_err(|e| not_listening(&e))?;
        }
        // Where a client on this host connects: an address, not the name
        // `[se] listen` may have, which could come to lead elsewhere.
        let reached = listen::reached(address);
        let unrecorded = unlocked.or_else(|| {
            running.record(
                &config.dir,
                config.records.as_deref(),
                &config.name,
                reached,
                &config.version,
            )
        });
        // The names `Host` may give besides the loopback names and the
        // listen address's, where `[se] host_names` lists some.
        let named = match &config.host_names[..] {
            [] => String::new(),
            names => format!(" (also as {})", names.join(", ")),
        };
        let listens = if loopback(&address) {
            Message::info(
                number::LISTENS,
                format!("the SE listens on {address}{named}: a client presents its token"),
            )
        } else {
            Message::warning(
                number::LISTENS_OPEN,
                format!(
                    "the SE listens on {address}{named}: its token crosses the network in \
                     clear; reach it through ssh -L (there is no TLS yet)"
                ),
            )
        };
        let in_file = |shown: Option<&ApiToken>| {
            let token = shown.map_or(String::new(), |t| format!(" {}", t.as_str()));
            Message::info(
                number::TOKEN,
                format!("the SE API's token{token} is in {}", file.display()),
            )
        };
        let se = Arc::new(Se::new(config, starter));
        // The log has the token's file, never the token.
        let start: Vec<_> = [&listens, &in_file(None)]
            .into_iter()
            .chain(&unrecorded)
            .map(cpc::message)
            .collect();
        let mut said = vec![listens, in_file(config.show_token.then_some(&token))];
        said.extend(unrecorded);
        said.extend(se.start_log(&start));
        for m in se.see_images().1 {
            se.log(cpc::message(&m));
            said.push(m);
        }
        // A message of the SE itself: a hardware message (D244 Q2).
        if let Some(m) = se.read_settings() {
            se.say_hardware(cpc::message(&m));
            said.push(m);
        }
        // What uploads that never ended left, removed beside the serving.
        {
            let se = Arc::clone(&se);
            let _ = std::thread::Builder::new()
                .name("se-sweep".into())
                .spawn(move || se.sweep());
        }
        // The sampler of D249 Q3 and Q5, which refreshes the host's
        // processors and memory and sends the `rate` events while a
        // stream subscribes to them.
        {
            let se = Arc::downgrade(&se);
            let _ = std::thread::Builder::new()
                .name("se-sample".into())
                .spawn(move || events::sample(&se));
        }
        // A CPC within this process is the SE's from the start: not taken
        // over (D229 step 3e).
        if se.find() && !se.starter.within() {
            let found = Message::info(number::FOUND, "the CPC process runs: this SE takes it over");
            se.log(cpc::message(&found));
            said.push(found);
        }
        // The address recorded names the SE too, where `[se] listen` is a
        // name.
        let mut names = config.host_names.clone();
        names.push(listen_host(&reached.to_string()).to_owned());
        let http = http::Http::new(
            listen_host(&config.listen),
            &names,
            &config.allow_origins,
            token.clone(),
        );
        Ok((
            Self {
                listener,
                loopback: beside,
                se,
                http,
                token,
                running: Arc::new(running),
            },
            said,
        ))
    }

    /// The SE API's token, which every client presents (D248).
    pub fn token(&self) -> &ApiToken {
        &self.token
    }

    /// The address it listens on.
    pub fn address(&self) -> io::Result<SocketAddr> {
        self.listener.local_addr()
    }

    /// The SE it serves.
    pub fn se(&self) -> &Arc<Se> {
        &self.se
    }

    /// Its lock and its record, which the process gives up at its end
    /// ([`Running::end`]).
    pub fn running(&self) -> &Arc<Running> {
        &self.running
    }

    /// Serves each connection on a thread of its own, until the process
    /// ends.
    pub fn serve(self) {
        let Self {
            listener,
            loopback,
            se,
            http,
            running: _running,
            ..
        } = self;
        let http = Arc::new(http);
        if let Some(loopback) = loopback {
            let _ = loopback.send((Arc::clone(&se), Arc::clone(&http)));
        }
        accept(&listener, &se, &http);
    }
}

/// A thread that has `loopback` and serves it once it is told to, so that
/// an SE without the thread does not start: a listener dropped would leave
/// the loopback address to another program ([`listen`]).
fn on_its_thread(loopback: TcpListener) -> io::Result<mpsc::Sender<(Arc<Se>, Arc<http::Http>)>> {
    let (start, started) = mpsc::channel::<(Arc<Se>, Arc<http::Http>)>();
    std::thread::Builder::new()
        .name("se-loopback".into())
        .spawn(move || {
            // An SE that ends without serving gives the listener up.
            if let Ok((se, http)) = started.recv() {
                accept(&loopback, &se, &http);
            }
        })?;
    Ok(start)
}

/// How long the SE waits when a listener gives no connection but an error.
const ACCEPT_PAUSE: std::time::Duration = std::time::Duration::from_millis(250);

/// How often it says so at most.
const TOLD_EVERY: std::time::Duration = std::time::Duration::from_secs(10);

/// FE0848W: `listener` gives no connection, for the host's error `e`.
fn not_accepted(listener: &TcpListener, e: &io::Error) -> Message {
    let on = listener
        .local_addr()
        .map_or_else(|_| String::new(), |at| format!(" on {at}"));
    Message::warning(
        number::NOT_ACCEPTED,
        format!("the SE{on}: connections cannot be accepted ({e}); tried again until they can"),
    )
}

/// Serves each connection to `listener` on a thread of its own.
fn accept(listener: &TcpListener, se: &Arc<Se>, http: &Arc<http::Http>) {
    let mut told: Option<std::time::Instant> = None;
    // It was told, and no connection was served since.
    let mut lasts = false;
    let mut tell = |lasts: &mut bool, e: &io::Error| {
        if !*lasts && told.is_none_or(|t| t.elapsed() >= TOLD_EVERY) {
            *lasts = true;
            told = Some(std::time::Instant::now());
            se.say_hardware(cpc::message(&not_accepted(listener, e)));
        }
    };
    loop {
        let stream = match listen::accept(listener) {
            Ok(stream) => stream,
            Err(e) => {
                // One client that went before it was accepted is no reason to
                // wait; another error can last, as without a free file
                // descriptor.
                if !listen::of_one(&e) {
                    tell(&mut lasts, &e);
                    std::thread::sleep(ACCEPT_PAUSE);
                }
                continue;
            }
        };
        let se = Arc::clone(se);
        let http = Arc::clone(http);
        let served = std::thread::Builder::new()
            .name("se-connection".into())
            .spawn(move || http.connection(&se, stream.into()));
        match served {
            Ok(_) => lasts = false,
            // The connection is closed.
            Err(e) => tell(&mut lasts, &e),
        }
    }
}

/// Writes the port taken to `run/se.port`, through a temporary file
/// renamed over the old one, so that a reader never sees half of it.
fn write_port(dir: &std::path::Path, port: u16) -> io::Result<()> {
    let run = dir.join("run");
    std::fs::create_dir_all(&run)?;
    let temporary = run.join("se.port.new");
    std::fs::write(&temporary, format!("{port}\n"))?;
    std::fs::rename(&temporary, run.join("se.port"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_host_of_the_listen_address() {
        assert_eq!(listen_host("127.0.0.1:9950"), "127.0.0.1");
        assert_eq!(listen_host("[::1]:9950"), "[::1]");
        assert_eq!(listen_host("se.lab:0"), "se.lab");
    }

    #[test]
    fn a_problem_has_its_type_status_and_detail() {
        let p = problem(ProblemType::WrongState, 409, "no power");
        assert_eq!(p.problem_type(), Some(ProblemType::WrongState));
        assert_eq!(
            (p.status, p.detail.as_deref()),
            (Some(409), Some("no power"))
        );
        let f = failed("x");
        assert_eq!((f.kind, f.status), (None, Some(500)));
    }

    /// A full disk is 507 `no-space` for a write of the SE's own and for a
    /// job's tool, whose title and message stay; another failure is none.
    #[test]
    fn a_full_disk_is_no_space() {
        let here = std::env::temp_dir();
        let full = io::Error::from_raw_os_error(if cfg!(windows) { 112 } else { 28 });
        let p = not_written("emio.toml", Some(12), &here, &full);
        assert_eq!(
            (p.status, p.problem_type()),
            (Some(507), Some(ProblemType::NoSpace))
        );
        let detail = p.detail.unwrap();
        let start = format!("emio.toml cannot be written: {full}; it needs 12 bytes; ");
        assert!(detail.starts_with(&start), "{detail}");
        assert!(detail.ends_with(" MiB are free there"), "{detail}");
        let other = io::Error::other("broken");
        let p = not_written("emio.toml", Some(12), &here, &other);
        assert_eq!((p.status, p.kind), (Some(500), None));

        let of_tool = |why: String| Problem {
            title: Some("The tool failed".into()),
            detail: Some(why),
            message_id: Some("FE0824E".into()),
            ..Problem::default()
        };
        let p = job_failed(of_tool(format!("v/A.cckd: {full}")), &here);
        assert_eq!(p.problem_type(), Some(ProblemType::NoSpace));
        assert_eq!(p.title.as_deref(), Some("The tool failed"));
        assert_eq!(p.message_id.as_deref(), Some("FE0824E"));
        assert!(p.detail.unwrap().ends_with(" MiB are free there"));
        // The refusal before a write names what is free itself.
        let why = space::enough(&here, u64::MAX, "it").unwrap_err();
        let p = job_failed(of_tool(why.clone()), &here);
        assert_eq!((p.status, p.detail), (Some(507), Some(why)));
        let broken = of_tool("v/A.cckd: broken".into());
        assert_eq!(job_failed(broken.clone(), &here), broken);
    }
}
