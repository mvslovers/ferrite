//! The command line, read by hand as `ferrite`'s is: options before or
//! after the command, `--name value` or `--name=value`, each at most once.

use std::path::PathBuf;
use std::time::Duration;

use ferrite_command::console::{Planned, plan};
use ferrite_command::{help, short};
use ferrite_hmc::inventory::se_address;
use ferrite_se_api::{
    ActivateRequest, AddImage, Compression, DasdCheck, DasdCopy, DasdFormat, DasdInit, DasdType,
    DeactivateRequest, DeviceNumber, DumpPart, Extra, LoadChoice, LoadRequest, LoadType, LogQuery,
    MediaFileQuery, MediaLibrary, MediaRef, Method, OPERATIONS, PowerOnResetRequest, ProfileKind,
    Severity, Topic,
};

use crate::config::{Order, Source, Write};
use crate::media::Order as MediaOrder;
use crate::orders;
use crate::reach::SeFrom;

/// How the result is written on standard output.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Format {
    /// For a person: aligned columns with a header.
    Table,
    /// For a script: fields separated by tabs, a record a line, no
    /// header; an absent field is `-`.
    Plain,
    /// For a script: one JSON object with the outcome and the SE's answer.
    Json,
}

/// A command and what it acts on.
#[derive(Clone, Debug, PartialEq)]
pub enum Command {
    /// `--help`.
    Help,
    /// `--version`: ferritectl's own (D251 Q7).
    Build,
    /// `login <host[:port]> [<cpc>]` (D251 M1).
    Login {
        /// The SE's host and port.
        address: String,
        /// The CPC the user says is there.
        cpc: Option<String>,
        /// `--as`: the name to know it by, where that is not its own.
        alias: Option<String>,
    },
    /// `logout <cpc>`.
    Logout {
        /// The CPC, by its name in `cpcs.toml`.
        cpc: String,
    },
    /// `list`.
    List,
    /// `status [<cpc>]`.
    Status,
    /// `activate [<cpc>]`.
    Activate {
        /// The request's body.
        request: ActivateRequest,
    },
    /// `load [<cpc> [<image>]]`.
    Load {
        /// The image; `None`: the CPC's one image.
        image: Option<String>,
        /// The request's body.
        request: LoadRequest,
    },
    /// `do [<cpc>] <command>...` (D246 Q4).
    Do {
        /// The command's words, joined by single blanks.
        line: String,
        /// The line by the grammar of `ferrite run`'s commands.
        planned: Planned,
        /// The CPC's name and the line together, where they are a command
        /// too (`store status`): it, where the SE is named and has no CPC
        /// of that name.
        whole: Option<Planned>,
        /// `--show`, for `/text`: the lines the console writes after it,
        /// for this long at most (D251 Q6).
        show: Option<Duration>,
    },
    /// `do [<cpc>] help [<command>]`: the text, which needs no CPC.
    DoHelp(String),
    /// `console [<cpc> [<device>]]`.
    Console {
        /// The console; `None`: the CPC's only one, or of several the
        /// integrated one.
        device: Option<String>,
        /// Only the lines after this event.
        since: Option<u64>,
        /// The SE instance whose event `since` is; `None`: the SE's
        /// instance as it is now. Only with `follow`.
        instance: Option<String>,
        /// The last lines shown; 0: all the SE sent; `None`: those that
        /// fit the terminal (D251 Q7).
        lines: Option<usize>,
        /// Then the new lines as the events bring them, until interrupted
        /// (D246 Q2).
        follow: bool,
    },
    /// `power-on [<cpc>]` (D246 step 2).
    PowerOn,
    /// `por [<cpc>]`: a power-on reset.
    Por {
        /// The request's body.
        request: PowerOnResetRequest,
    },
    /// `deactivate [<cpc>]`.
    Deactivate {
        /// The request's body.
        request: DeactivateRequest,
    },
    /// `lockout <cpc> on|off`: the SE's lockout of the CPC's disruptive
    /// tasks.
    Lockout {
        /// On or off.
        on: bool,
    },
    /// `devices [<cpc> [<device>]]`.
    Devices {
        /// One device; `None`: all.
        device: Option<String>,
    },
    /// `consoles [<cpc>]`.
    Consoles,
    /// `cpus [<cpc> [<image>]]`.
    Cpus {
        /// The image; `None`: the CPC's one image.
        image: Option<String>,
    },
    /// `images [<cpc> [check|new|remove ...]]` (D247 steps 5b and 5c).
    Images {
        /// What it does.
        order: ImageOrder,
    },
    /// `systems [<cpc> [fetch <system>]]`: the systems an image is put on
    /// with.
    Systems {
        /// The system whose release the SE fetches; `None`: list them.
        fetch: Option<String>,
    },
    /// `messages [<cpc> [delete <number>]]`: the hardware messages.
    Messages {
        /// The message to delete; `None`: list them.
        delete: Option<u64>,
    },
    /// `log [<cpc>]`.
    Log {
        /// The entries asked for.
        query: LogQuery,
    },
    /// `cancel [<cpc>] <job>`.
    Cancel {
        /// The job.
        job: String,
    },
    /// `version [<cpc>]`: the SE's.
    Version,
    /// `host [<cpc>]`: the host the SE runs on (D249 Q5).
    Host,
    /// `events [<cpc>]`: a line per event until interrupted (D246 Q2).
    Events {
        /// The topics.
        topics: Vec<Topic>,
        /// From after this event of `instance`.
        since: Option<u64>,
        /// The SE instance whose event `since` is; `None`: the SE's
        /// instance as it is now.
        instance: Option<String>,
    },
    /// `config`, `profile`, `iocds`, `devmap <cpc> ...`: the CPC's
    /// configuration resources (D246 step 3).
    Config {
        /// What to read or write.
        order: Order,
    },
    /// `media`, `dasd`, `dumps <cpc> ...`: the media libraries, the DASD
    /// jobs and the dumps (D246 step 4).
    Media {
        /// What to do.
        order: MediaOrder,
    },
    /// `job [<cpc>] <id>`.
    Job {
        /// The job.
        id: String,
    },
    /// `jobs [<cpc>]`.
    Jobs {
        /// Only the job of this request.
        request_id: Option<String>,
    },
}

/// What `images` does.
#[derive(Clone, Debug, PartialEq)]
pub enum ImageOrder {
    /// The images listed.
    List,
    /// `check <system>`: the system against the CPC's hardware.
    Check(String),
    /// `new <system> [--image <IMAGE>]`: the system put on the CPC.
    New(AddImage),
    /// `remove <IMAGE> [--discard-changes]`: the image taken off.
    Remove {
        /// The image.
        image: String,
        /// Whether its shadow files go with it.
        discard: bool,
    },
}

impl Command {
    /// Whether the command is the SE's own, not a CPC's: a CPC named with
    /// it names its SE (D251 M5), and `events` only that CPC's.
    pub fn of_the_se(&self) -> bool {
        matches!(
            self,
            Self::List
                | Self::Job { .. }
                | Self::Jobs { .. }
                | Self::Cancel { .. }
                | Self::Version
                | Self::Host
                | Self::Systems { .. }
                | Self::Events { .. }
        )
    }

    /// Whether the command changes something: it does not take the only
    /// CPC known for the one it does not name (D251 Q2).
    pub fn changes(&self) -> bool {
        match self {
            Self::Activate { .. }
            | Self::Load { .. }
            | Self::PowerOn
            | Self::Por { .. }
            | Self::Deactivate { .. }
            | Self::Lockout { .. }
            | Self::Cancel { .. }
            | Self::Login { .. }
            | Self::Logout { .. }
            | Self::Systems { fetch: Some(_) } => true,
            Self::Do { planned, .. } => orders::operation(planned)
                .is_ok_and(|id| crate::commands::op(id).method != Method::Get),
            Self::Messages { delete } => delete.is_some(),
            Self::Images { order } => {
                matches!(order, ImageOrder::New(_) | ImageOrder::Remove { .. })
            }
            // With words after the noun the CPC is named.
            Self::Config { .. } | Self::Media { .. } => false,
            Self::Help
            | Self::Build
            | Self::DoHelp(_)
            | Self::List
            | Self::Status
            | Self::Console { .. }
            | Self::Devices { .. }
            | Self::Consoles
            | Self::Cpus { .. }
            | Self::Log { .. }
            | Self::Version
            | Self::Host
            | Self::Systems { fetch: None }
            | Self::Events { .. }
            | Self::Job { .. }
            | Self::Jobs { .. } => false,
        }
    }
}

/// The command line, read.
#[derive(Clone, Debug, PartialEq)]
pub struct Args {
    /// The SE's host and port that `--se` or `FERRITE_SE` names, and which
    /// of the two.
    pub se: Option<(String, SeFrom)>,
    /// `Ferrite-Acting-User`.
    pub user: Option<String>,
    /// `--token-file`: the file of the SE API's token (D248 Q5).
    pub token_file: Option<PathBuf>,
    /// The output's form.
    pub format: Format,
    /// Whether `activate` and `load` wait for their job's end.
    pub wait: bool,
    /// How long they wait at most; `None`: until it ends.
    pub timeout: Option<Duration>,
    /// The CPC the command names, but `login`'s and `logout`'s, which are
    /// not sent to a CPC's SE. Left out, it is the only one of the SE that
    /// is named, or, for a command that reads, the only one known (D251
    /// Q2, M5).
    pub cpc: Option<String>,
    /// What to do.
    pub command: Command,
}

/// The options, each with whether it takes a value.
const OPTIONS: &[(&str, bool)] = &[
    ("--se", true),
    ("--token-file", true),
    ("--user", true),
    ("--plain", false),
    ("--json", false),
    ("--no-wait", false),
    ("--timeout", true),
    ("--help", false),
    ("--version", false),
    ("--reset", true),
    ("--load", true),
    ("--no-load", false),
    ("--profile", true),
    ("--clear", false),
    ("--normal", false),
    ("--stop", false),
    ("--no-script", false),
    ("--store-status", false),
    ("--since", true),
    ("--instance", true),
    ("--lines", true),
    ("--request-id", true),
    ("--address", true),
    ("--iocds", true),
    ("--force", false),
    ("--follow", false),
    ("--severity", true),
    ("--last", true),
    ("--topic", true),
    ("--if-match", true),
    ("--create", false),
    ("--check", false),
    ("--image", true),
    ("--fetch", false),
    ("--standalone", false),
    ("--discard-changes", false),
    ("--out", true),
    ("--part", true),
    ("--volser", true),
    ("--vtoc", true),
    ("--raw", false),
    ("--format", true),
    ("--compress", true),
    ("--shadow", true),
    ("--repair", false),
    ("--as", true),
    // Its value only after `=`: a word after it is the command's.
    ("--show", false),
];

/// How long `do /text --show` shows a console's lines at most.
const SHOW: Duration = Duration::from_secs(10);

/// The seconds `v` of the option `name`.
fn seconds(name: &str, v: &str) -> Result<Duration, String> {
    match v.parse::<f64>() {
        Ok(s) if s > 0.0 && s.is_finite() && s < 1e9 => Ok(Duration::from_secs_f64(s)),
        _ => Err(format!("{name} takes seconds, not {v:?}")),
    }
}

/// The topics `events` subscribes to without `--topic`: all but `rate`,
/// which comes each second.
pub const DEFAULT_TOPICS: &[Topic] = &[
    Topic::Status,
    Topic::Messages,
    Topic::HardwareMessages,
    Topic::Jobs,
    Topic::Console,
    Topic::Devices,
    Topic::Compare,
];

/// Every topic, by its name.
const TOPICS: &[&str] = &[
    "status",
    "rate",
    "messages",
    "hardware-messages",
    "jobs",
    "console",
    "devices",
    "compare",
];

/// The options every command takes.
const GLOBAL: &[&str] = &[
    "--se",
    "--token-file",
    "--user",
    "--plain",
    "--json",
    "--help",
];

/// Whether the arguments ask for JSON, read before the rest, so that a
/// usage error is written as JSON too.
pub fn wants_json(args: &[String]) -> bool {
    args.iter()
        .take_while(|a| *a != "--")
        .any(|a| a == "--json")
}

/// The options given, by name, with their values.
struct Given(Vec<(&'static str, Option<String>)>);

impl Given {
    fn has(&self, name: &str) -> bool {
        self.0.iter().any(|(n, _)| *n == name)
    }

    fn value(&self, name: &str) -> Option<&str> {
        self.0
            .iter()
            .find(|(n, _)| *n == name)
            .and_then(|(_, v)| v.as_deref())
    }

    /// Refuses an option the command does not take.
    fn only(&self, command: &str, allowed: &[&str]) -> Result<(), String> {
        match self
            .0
            .iter()
            .find(|(n, _)| !GLOBAL.contains(n) && !allowed.contains(n))
        {
            Some((n, _)) => Err(format!("{n} is not an option of {command}")),
            None => Ok(()),
        }
    }

    fn number<T: std::str::FromStr>(&self, name: &str) -> Result<Option<T>, String> {
        self.value(name)
            .map(|v| {
                v.parse()
                    .map_err(|_| format!("{name} takes a number, not {v:?}"))
            })
            .transpose()
    }

    /// `--instance`: the SE instance whose event `--since` names, and
    /// only with it.
    fn instance(&self, since: Option<u64>) -> Result<Option<String>, String> {
        match (self.value("--instance"), since) {
            (Some(_), None) => {
                Err("--instance names the SE instance of --since: it goes with --since".into())
            }
            (instance, _) => Ok(instance.map(str::to_owned)),
        }
    }
}

/// Reads the command line (without the program's name); `env_se` is
/// `FERRITE_SE`.
pub fn parse(args: &[String], env_se: Option<&str>) -> Result<Args, String> {
    let mut words: Vec<String> = Vec::new();
    let mut given = Given(Vec::new());
    let mut i = 0;
    while i < args.len() {
        let arg = &args[i];
        i += 1;
        if arg == "--" {
            words.extend(args[i..].iter().cloned());
            break;
        }
        if arg == "-h" {
            given.0.push(("--help", None));
            continue;
        }
        if arg == "-V" {
            given.0.push(("--version", None));
            continue;
        }
        if !arg.starts_with("--") {
            words.push(arg.clone());
            continue;
        }
        let (name, inline) = match arg.split_once('=') {
            Some((n, v)) => (n, Some(v.to_owned())),
            None => (arg.as_str(), None),
        };
        let Some(&(known, takes)) = OPTIONS.iter().find(|(n, _)| *n == name) else {
            return Err(format!("unknown option {name}"));
        };
        let value = match (takes, inline) {
            (true, Some(v)) => Some(v),
            (true, None) => {
                let v = args.get(i).ok_or(format!("{name} needs a value"))?;
                i += 1;
                Some(v.clone())
            }
            (false, Some(v)) if known == "--show" => Some(v),
            (false, Some(_)) => return Err(format!("{name} takes no value")),
            // Else the number were a word of the console's.
            (false, None)
                if known == "--show" && args.get(i).is_some_and(|v| v.parse::<f64>().is_ok()) =>
            {
                let v = &args[i];
                return Err(format!(
                    "--show takes its seconds as --show={v}; `-- {v}` is a word of the command"
                ));
            }
            (false, None) => None,
        };
        if given.has(known) {
            return Err(format!("{name} is given twice"));
        }
        given.0.push((known, value));
    }
    if given.has("--help") || given.has("--version") {
        return Ok(Args {
            se: None,
            user: None,
            token_file: None,
            format: Format::Table,
            wait: true,
            timeout: None,
            cpc: None,
            command: if given.has("--help") {
                Command::Help
            } else {
                Command::Build
            },
        });
    }
    let format = match (given.has("--plain"), given.has("--json")) {
        (true, true) => return Err("--plain and --json exclude each other".into()),
        (true, false) => Format::Plain,
        (false, true) => Format::Json,
        (false, false) => Format::Table,
    };
    let se = match (given.value("--se"), env_se.filter(|s| !s.is_empty())) {
        (Some(se), _) => Some((se_address(se)?, SeFrom::Option)),
        (None, Some(se)) => Some((
            se_address(se).map_err(|e| format!("FERRITE_SE: {e}"))?,
            SeFrom::Environment,
        )),
        (None, None) => None,
    };
    let timeout = given.value("--timeout");
    let timeout = timeout.map(|v| seconds("--timeout", v)).transpose()?;
    let positional = |n: usize, at_most: usize, usage: &str| -> Result<Vec<String>, String> {
        let rest = &words[1..];
        if rest.len() < n || rest.len() > at_most {
            return Err(format!("usage: ferritectl {usage}"));
        }
        Ok(rest.to_vec())
    };
    // The CPC, which may be left out where no other word follows it, and
    // the words after it.
    let named = |at_most: usize, usage: &str| -> Result<(Option<String>, Vec<String>), String> {
        let mut p = positional(0, at_most, usage)?.into_iter();
        Ok((p.next(), p.collect()))
    };
    let mut cpc = None;
    let job_options = ["--no-wait", "--timeout"];
    let command = match words.first().map(String::as_str) {
        Some("login") => {
            given.only("login", &["--as"])?;
            if given.has("--se") {
                return Err("login names its SE itself, without --se".into());
            }
            let p = positional(1, 2, "login <host[:port]> [<cpc>] [--as <alias>]")?;
            let alias = given.value("--as");
            if let Some(alias) = alias {
                ferrite_media::name::cpc(alias).map_err(|e| format!("--as {e}"))?;
            }
            Command::Login {
                address: se_address(&p[0])?,
                cpc: p.get(1).cloned(),
                alias: alias.map(str::to_owned),
            }
        }
        Some("logout") => {
            given.only("logout", &[])?;
            if given.has("--se") || given.has("--token-file") {
                return Err("logout sends nothing: it takes no --se and no --token-file".into());
            }
            let p = positional(1, 1, "logout <cpc>")?;
            Command::Logout { cpc: p[0].clone() }
        }
        Some("list") => {
            given.only("list", &[])?;
            positional(0, 0, "list")?;
            Command::List
        }
        Some("status") => {
            given.only("status", &[])?;
            (cpc, _) = named(1, "status [<cpc>]")?;
            Command::Status
        }
        Some("activate") => {
            let mut allowed = vec!["--reset", "--load", "--no-load"];
            allowed.extend(job_options);
            given.only("activate", &allowed)?;
            (cpc, _) = named(1, "activate [<cpc>]")?;
            let load = match (given.value("--load"), given.has("--no-load")) {
                (Some(_), true) => return Err("--load and --no-load exclude each other".into()),
                (Some(p), false) => Some(LoadChoice::Profile(p.to_owned())),
                (None, true) => Some(LoadChoice::Flag(false)),
                (None, false) => None,
            };
            Command::Activate {
                request: ActivateRequest {
                    reset_profile: given.value("--reset").map(str::to_owned),
                    load,
                    ..ActivateRequest::default()
                },
            }
        }
        Some("load") => {
            let mut allowed = vec![
                "--profile",
                "--clear",
                "--normal",
                "--stop",
                "--no-script",
                "--store-status",
                "--address",
            ];
            allowed.extend(job_options);
            given.only("load", &allowed)?;
            let p;
            (cpc, p) = named(2, "load [<cpc> [<image>]]")?;
            let kind = match (given.has("--clear"), given.has("--normal")) {
                (true, true) => return Err("--clear and --normal exclude each other".into()),
                (true, false) => Some(LoadType::Clear),
                (false, true) => Some(LoadType::Normal),
                (false, false) => None,
            };
            let flag = |name: &str, value: bool| given.has(name).then_some(value);
            // The device to load from for this one load (draft.9).
            let address = given
                .value("--address")
                .map(|a| {
                    let d = DeviceNumber(a.to_owned());
                    d.is_valid().then_some(d).ok_or_else(|| {
                        format!(
                            "--address takes a device number (3 or 4 hexadecimal digits, \
                             1:0E0 with a channel set), not {a:?}"
                        )
                    })
                })
                .transpose()?;
            Command::Load {
                image: p.first().cloned(),
                request: LoadRequest {
                    profile: given.value("--profile").map(str::to_owned),
                    kind,
                    stop: flag("--stop", true),
                    script: flag("--no-script", false),
                    store_status: flag("--store-status", true),
                    address,
                    ..LoadRequest::default()
                },
            }
        }
        Some("do") => {
            given.only("do", &["--no-wait", "--timeout", "--show"])?;
            let mut command;
            (cpc, command) = do_words(&words[1..])?;
            if given.has("--show") {
                match &mut command {
                    Command::Do { planned, show, .. } if orders::typed(planned) => {
                        let limit = given.value("--show");
                        *show = Some(limit.map_or(Ok(SHOW), |v| seconds("--show", v))?);
                    }
                    _ => {
                        return Err("--show goes with /text: it shows what the console \
                                    writes after it"
                            .into());
                    }
                }
            }
            command
        }
        Some("console") => {
            given.only("console", &["--since", "--instance", "--lines", "--follow"])?;
            let p;
            (cpc, p) = named(2, "console [<cpc> [<device>]]")?;
            let since = given.number("--since")?;
            let follow = given.has("--follow");
            let instance = given.instance(since)?;
            if instance.is_some() && !follow {
                return Err("--instance goes with --follow".into());
            }
            Command::Console {
                device: p.first().cloned(),
                since,
                instance,
                lines: given.number("--lines")?,
                follow,
            }
        }
        Some("power-on") => {
            given.only("power-on", &job_options)?;
            (cpc, _) = named(1, "power-on [<cpc>]")?;
            Command::PowerOn
        }
        Some("por") => {
            let mut allowed = vec!["--reset", "--iocds", "--force"];
            allowed.extend(job_options);
            given.only("por", &allowed)?;
            (cpc, _) = named(1, "por [<cpc>]")?;
            Command::Por {
                request: PowerOnResetRequest {
                    reset_profile: given.value("--reset").map(str::to_owned),
                    iocds: given.value("--iocds").map(str::to_owned),
                    force: given.has("--force").then_some(true),
                    ..PowerOnResetRequest::default()
                },
            }
        }
        Some("deactivate") => {
            let mut allowed = vec!["--force"];
            allowed.extend(job_options);
            given.only("deactivate", &allowed)?;
            (cpc, _) = named(1, "deactivate [<cpc>]")?;
            Command::Deactivate {
                request: DeactivateRequest {
                    force: given.has("--force").then_some(true),
                    ..DeactivateRequest::default()
                },
            }
        }
        Some("lockout") => {
            given.only("lockout", &[])?;
            let usage = "lockout <cpc> on|off";
            let p = positional(2, 2, usage)?;
            let on = match p[1].as_str() {
                "on" => true,
                "off" => false,
                _ => return Err(format!("usage: ferritectl {usage}")),
            };
            cpc = Some(p[0].clone());
            Command::Lockout { on }
        }
        Some("devices") => {
            given.only("devices", &[])?;
            let p;
            (cpc, p) = named(2, "devices [<cpc> [<device>]]")?;
            let device = p.first().map(|d| device_number(d)).transpose()?;
            Command::Devices { device }
        }
        Some("consoles") => {
            given.only("consoles", &[])?;
            (cpc, _) = named(1, "consoles [<cpc>]")?;
            Command::Consoles
        }
        Some("cpus") => {
            given.only("cpus", &[])?;
            let p;
            (cpc, p) = named(2, "cpus [<cpc> [<image>]]")?;
            Command::Cpus {
                image: p.first().cloned(),
            }
        }
        Some("images") => {
            let usage = "images [<cpc> [check <system> | new <system> [--image <IMAGE>] [--fetch] \
                         [--standalone] | remove <IMAGE> [--discard-changes]]]";
            let p;
            (cpc, p) = named(3, usage)?;
            let verb = p.first().map_or("", String::as_str);
            let mut allowed = match verb {
                "new" => vec!["--image", "--fetch", "--standalone"],
                "remove" => vec!["--discard-changes"],
                _ => vec![],
            };
            if !allowed.is_empty() {
                allowed.extend(job_options);
            }
            given.only(format!("images {verb}").trim_end(), &allowed)?;
            let order = match &p[..] {
                [] => ImageOrder::List,
                [word, system] if word == "check" => ImageOrder::Check(system.clone()),
                [word, system] if word == "new" => ImageOrder::New(AddImage {
                    system: system.clone(),
                    image: given.value("--image").map(str::to_owned),
                    fetch: given.has("--fetch").then_some(true),
                    standalone: given.has("--standalone").then_some(true),
                    extra: Extra::default(),
                }),
                [word, image] if word == "remove" => ImageOrder::Remove {
                    image: image.clone(),
                    discard: given.has("--discard-changes"),
                },
                _ => return Err(format!("usage: ferritectl {usage}")),
            };
            Command::Images { order }
        }
        Some("systems") => {
            let usage = "systems [<cpc> [fetch <system>]]";
            let p;
            (cpc, p) = named(3, usage)?;
            let (options, fetch) = match &p[..] {
                [] => (&[][..], None),
                [word, system] if word == "fetch" => (&job_options[..], Some(system.clone())),
                _ => return Err(format!("usage: ferritectl {usage}")),
            };
            given.only("systems", options)?;
            Command::Systems { fetch }
        }
        Some("messages") => {
            given.only("messages", &[])?;
            let usage = "messages [<cpc> [delete <number>]]";
            let p;
            (cpc, p) = named(3, usage)?;
            let delete = match &p[..] {
                [] => None,
                [word, n] if word == "delete" => Some(
                    n.parse()
                        .map_err(|_| format!("delete takes a message's number, not {n:?}"))?,
                ),
                _ => return Err(format!("usage: ferritectl {usage}")),
            };
            Command::Messages { delete }
        }
        Some("log") => {
            given.only("log", &["--since", "--severity", "--last"])?;
            (cpc, _) = named(1, "log [<cpc>]")?;
            let severity = given
                .value("--severity")
                .map(|v| match Severity::from_name(&v.to_ascii_uppercase()) {
                    Severity::Unknown(_) => {
                        Err(format!("--severity takes I, W, E or F, not {v:?}"))
                    }
                    s => Ok(s),
                })
                .transpose()?;
            let last: Option<u32> = given.number("--last")?;
            if last.is_some_and(|n| !(1..=100_000).contains(&n)) {
                return Err("--last takes 1 to 100000 entries".into());
            }
            Command::Log {
                query: LogQuery {
                    since: given.value("--since").map(str::to_owned),
                    severity,
                    last,
                },
            }
        }
        Some("cancel") => {
            given.only("cancel", &[])?;
            let mut p = positional(1, 2, "cancel [<cpc>] <job>")?;
            let job = p.pop().expect("one word at least");
            cpc = p.pop();
            Command::Cancel { job }
        }
        Some("version") => {
            given.only("version", &[])?;
            (cpc, _) = named(1, "version [<cpc>]")?;
            Command::Version
        }
        Some("host") => {
            given.only("host", &[])?;
            (cpc, _) = named(1, "host [<cpc>]")?;
            Command::Host
        }
        Some("events") => {
            given.only("events", &["--topic", "--since", "--instance"])?;
            (cpc, _) = named(1, "events [<cpc>]")?;
            let topics = match given.value("--topic") {
                None => DEFAULT_TOPICS.to_vec(),
                Some(list) => list
                    .split(',')
                    .map(|t| match Topic::from_name(t.trim()) {
                        Topic::Unknown(_) => Err(format!(
                            "--topic takes topics separated by commas ({}), not {t:?}",
                            TOPICS.join(", ")
                        )),
                        topic => Ok(topic),
                    })
                    .collect::<Result<Vec<_>, _>>()?,
            };
            let since = given.number("--since")?;
            Command::Events {
                topics,
                since,
                instance: given.instance(since)?,
            }
        }
        Some(noun @ ("config" | "profile" | "iocds" | "devmap")) => {
            let mut allowed = vec!["--if-match", "--create", "--check"];
            allowed.extend(job_options);
            given.only(noun, &allowed)?;
            let rest;
            (cpc, rest) = noun_words(&words, config_usage(noun))?;
            Command::Config {
                order: config_order(noun, &rest, &given)?,
            }
        }
        Some("media") => {
            given.only("media", &["--out", "--if-match", "--create"])?;
            let rest;
            (cpc, rest) = noun_words(&words, MEDIA_USAGE)?;
            Command::Media {
                order: media_order(&rest, &given)?,
            }
        }
        Some("dasd") => {
            let mut allowed = vec![
                "--volser",
                "--vtoc",
                "--raw",
                "--format",
                "--compress",
                "--shadow",
                "--repair",
            ];
            allowed.extend(job_options);
            given.only("dasd", &allowed)?;
            let rest;
            (cpc, rest) = noun_words(&words, DASD_USAGE)?;
            Command::Media {
                order: dasd_order(&rest, &given)?,
            }
        }
        Some("dumps") => {
            given.only("dumps", &["--out", "--part"])?;
            let rest;
            (cpc, rest) = noun_words(&words, DUMPS_USAGE)?;
            Command::Media {
                order: dumps_order(&rest, &given)?,
            }
        }
        Some("job") => {
            given.only("job", &[])?;
            let mut p = positional(1, 2, "job [<cpc>] <id>")?;
            let id = p.pop().expect("one word at least");
            cpc = p.pop();
            Command::Job { id }
        }
        Some("jobs") => {
            given.only("jobs", &["--request-id"])?;
            (cpc, _) = named(1, "jobs [<cpc>]")?;
            Command::Jobs {
                request_id: given.value("--request-id").map(str::to_owned),
            }
        }
        Some(other) => return Err(format!("unknown command {other:?}")),
        None => return Err("no command; ferritectl --help lists them".into()),
    };
    Ok(Args {
        se,
        user: given.value("--user").map(str::to_owned),
        token_file: given.value("--token-file").map(PathBuf::from),
        format,
        wait: !given.has("--no-wait"),
        timeout,
        cpc,
        command,
    })
}

/// The forms of a configuration noun, for its usage error.
fn config_usage(noun: &str) -> &'static str {
    match noun {
        "config" => "config [<cpc> [get]] | config <cpc> put <file> --if-match <etag>",
        "profile" => {
            "profile [<cpc> [list [reset|load]]] | profile <cpc> get reset|load <name> | \
             put reset|load <name> <file> (--if-match <etag> | --create) | \
             delete reset|load <name> --if-match <etag>"
        }
        "iocds" => {
            "iocds [<cpc> [list]] | iocds <cpc> get <slot> | protect <slot> on|off --if-match <etag> | \
             erase <slot> --if-match <etag> | build <slot> [--check] | report <slot> | \
             data <slot> | source get <slot> | \
             source put <slot> <file> (--if-match <etag> | --create)"
        }
        _ => {
            "devmap [<cpc> [get]] | devmap <cpc> put <file> --if-match <etag> | entry get <device> | \
             entry put <device> <file> (--if-match <etag> | --create) | \
             entry delete <device> --if-match <etag>"
        }
    }
}

/// The options the nouns with verbs take (the configuration's, `media`,
/// `dasd` and `dumps`), of which a verb takes only its own.
const VERB_OPTIONS: [&str; 14] = [
    "--if-match",
    "--create",
    "--check",
    "--no-wait",
    "--timeout",
    "--out",
    "--part",
    "--volser",
    "--vtoc",
    "--raw",
    "--format",
    "--compress",
    "--shadow",
    "--repair",
];

/// Refuses a noun's option that its verb `what` does not take.
fn verb_options(given: &Given, what: &str, allowed: &[&str]) -> Result<(), String> {
    match VERB_OPTIONS
        .iter()
        .find(|o| given.has(o) && !allowed.contains(o))
    {
        Some(o) => Err(format!("{o} is not an option of {what}")),
        None => Ok(()),
    }
}

/// `--if-match`'s ETag as the header carries it: quoted, as a read
/// wrote it, or quoted here where the shell took the quotes. `*` is
/// refused: ferritectl writes over no change it did not see (D246 Q4).
/// So is a weak one (`W/"..."`): the SE compares an `If-Match` strongly
/// (RFC 9110 section 13.1.1), so it would be 412 whatever the file is
/// (D246 step 3).
fn etag_value(v: &str) -> Result<String, String> {
    if v.is_empty() || v == "*" || v.starts_with("W/") {
        return Err(format!(
            "--if-match takes the ETag a read wrote (etag \"...\"), not {v:?}"
        ));
    }
    if v.starts_with('"') {
        Ok(v.to_owned())
    } else {
        Ok(format!("\"{v}\""))
    }
}

/// A write that replaces or deletes: `--if-match` only.
fn if_match(given: &Given, what: &str) -> Result<String, String> {
    verb_options(given, what, &["--if-match"])?;
    match given.value("--if-match") {
        Some(v) => etag_value(v),
        None => Err(format!(
            "{what} needs --if-match <etag>, the ETag that a read wrote; nothing sent"
        )),
    }
}

/// A write that creates or replaces: `--if-match`, or `--create` where
/// nothing is there yet.
fn write_of(given: &Given, what: &str) -> Result<Write, String> {
    verb_options(given, what, &["--if-match", "--create"])?;
    match (given.value("--if-match"), given.has("--create")) {
        (Some(_), true) => Err("--if-match and --create exclude each other".into()),
        (Some(v), false) => Ok(Write::IfMatch(etag_value(v)?)),
        (None, true) => Ok(Write::Create),
        (None, false) => Err(format!(
            "{what} needs --if-match <etag> (the ETag that a read wrote) to replace, \
             or --create to create; nothing sent"
        )),
    }
}

/// A profile's kind: reset or load.
fn profile_kind(word: &str) -> Result<ProfileKind, String> {
    match word {
        "reset" => Ok(ProfileKind::Reset),
        "load" => Ok(ProfileKind::Load),
        _ => Err(format!("a profile's kind is reset or load, not {word:?}")),
    }
}

/// A configuration noun's verb and its words after the CPC.
fn config_order(noun: &str, rest: &[&str], given: &Given) -> Result<Order, String> {
    let usage = || format!("usage: ferritectl {}", config_usage(noun));
    let read = |what: &str| verb_options(given, what, &[]);
    let file = |f: &str| Source(PathBuf::from(f));
    let order = match (noun, rest) {
        ("config", [] | ["get"]) => {
            read("config get")?;
            Order::ConfigGet
        }
        ("config", ["put", f]) => Order::ConfigPut {
            file: file(f),
            write: Write::IfMatch(if_match(given, "config put")?),
        },
        ("profile", [] | ["list"]) => {
            read("profile list")?;
            Order::ProfileList { kind: None }
        }
        ("profile", ["list", kind]) => {
            read("profile list")?;
            Order::ProfileList {
                kind: Some(profile_kind(kind)?),
            }
        }
        ("profile", ["get", kind, name]) => {
            read("profile get")?;
            Order::ProfileGet {
                kind: profile_kind(kind)?,
                name: (*name).into(),
            }
        }
        ("profile", ["put", kind, name, f]) => Order::ProfilePut {
            kind: profile_kind(kind)?,
            name: (*name).into(),
            file: file(f),
            write: write_of(given, "profile put")?,
        },
        ("profile", ["delete", kind, name]) => Order::ProfileDelete {
            kind: profile_kind(kind)?,
            name: (*name).into(),
            etag: if_match(given, "profile delete")?,
        },
        ("iocds", [] | ["list"]) => {
            read("iocds list")?;
            Order::IocdsList
        }
        ("iocds", ["get", slot]) => {
            read("iocds get")?;
            Order::IocdsGet {
                slot: (*slot).into(),
            }
        }
        ("iocds", ["protect", slot, on @ ("on" | "off")]) => Order::IocdsProtect {
            slot: (*slot).into(),
            on: *on == "on",
            etag: if_match(given, "iocds protect")?,
        },
        ("iocds", ["erase", slot]) => Order::IocdsErase {
            slot: (*slot).into(),
            etag: if_match(given, "iocds erase")?,
        },
        ("iocds", ["build", slot]) => {
            verb_options(given, "iocds build", &["--check", "--no-wait", "--timeout"])?;
            Order::IocdsBuild {
                slot: (*slot).into(),
                check: given.has("--check"),
            }
        }
        ("iocds", ["report", slot]) => {
            read("iocds report")?;
            Order::IocdsReport {
                slot: (*slot).into(),
            }
        }
        ("iocds", ["data", slot]) => {
            read("iocds data")?;
            Order::IocdsData {
                slot: (*slot).into(),
            }
        }
        ("iocds", ["source", "get", slot]) => {
            read("iocds source get")?;
            Order::SourceGet {
                slot: (*slot).into(),
            }
        }
        ("iocds", ["source", "put", slot, f]) => Order::SourcePut {
            slot: (*slot).into(),
            file: file(f),
            write: write_of(given, "iocds source put")?,
        },
        ("devmap", [] | ["get"]) => {
            read("devmap get")?;
            Order::DevmapGet
        }
        ("devmap", ["put", f]) => Order::DevmapPut {
            file: file(f),
            write: Write::IfMatch(if_match(given, "devmap put")?),
        },
        ("devmap", ["entry", "get", device]) => {
            read("devmap entry get")?;
            Order::EntryGet {
                device: device_number(device)?,
            }
        }
        ("devmap", ["entry", "put", device, f]) => Order::EntryPut {
            device: device_number(device)?,
            file: file(f),
            write: write_of(given, "devmap entry put")?,
        },
        ("devmap", ["entry", "delete", device]) => Order::EntryDelete {
            device: device_number(device)?,
            etag: if_match(given, "devmap entry delete")?,
        },
        _ => return Err(usage()),
    };
    Ok(order)
}

/// A device number as the API writes it (3 or 4 hexadecimal digits, a
/// channel set before a colon); a usage error otherwise.
fn device_number(d: &str) -> Result<String, String> {
    if DeviceNumber(d.to_owned()).is_valid() {
        Ok(d.to_owned())
    } else {
        Err(format!(
            "not a device number: {d:?} (3 or 4 hexadecimal digits, 1:0E0 with a channel set)"
        ))
    }
}

/// The forms of `media`, for its usage error.
const MEDIA_USAGE: &str = "media [<cpc> [list [cpc|shared|image]]] | media <cpc> get LIB/PATH --out <file> | \
     put LIB/PATH <file> (--if-match <etag> | --create) | delete LIB/PATH --if-match <etag>";

/// The forms of `dasd`, for its usage error.
const DASD_USAGE: &str = "dasd <cpc> init LIB/PATH <type> [<cylinders>|<blocks>] | \
     check LIB/PATH [--shadow LIB/TEMPLATE] [--repair] | copy LIB/FROM LIB/TO";

/// The forms of `dumps`, for its usage error.
const DUMPS_USAGE: &str =
    "dumps [<cpc> [list]] | dumps <cpc> get <dump> --out <file> [--part storage|keys|cpus|trace]";

/// A noun's CPC, which may be left out where no other word follows it, and
/// its words after the CPC. A verb alone is no CPC (`iocds list`): the CPC
/// is named before it.
fn noun_words<'a>(
    words: &'a [String],
    usage: &str,
) -> Result<(Option<String>, Vec<&'a str>), String> {
    if let [_, verb] = words
        && ["list", "get"].contains(&verb.as_str())
    {
        return Err(format!("usage: ferritectl {usage}"));
    }
    let rest = words.get(2..).unwrap_or_default();
    Ok((
        words.get(1).cloned(),
        rest.iter().map(String::as_str).collect(),
    ))
}

/// `do`'s words: the CPC, and the console command and what it is (D251
/// Q2). A first word with `/` is the console's, never a CPC; else it is
/// the CPC where the rest is a command by itself, and where not, the whole
/// line is the command. A full command's name before a short form is the
/// command, never a CPC: `stop c` stops CPU C, and `status s` is refused
/// with nothing sent, as before there were short forms (D262).
/// Planned here, so that a line the grammar refuses, or one that is no
/// operation of the SE API, is a usage error with nothing sent. The CPU
/// addresses are the API's; the SE refuses one its image does not have.
fn do_words(words: &[String]) -> Result<(Option<String>, Command), String> {
    let read = |words: &[String]| -> Result<(String, Planned), String> {
        let line = words.join(" ");
        let planned = plan(&line, orders::CPUS).map_err(|e| format!("do: {e}"))?;
        orders::operation(&planned).map_err(|e| format!("do: {e}"))?;
        Ok((line, planned))
    };
    let Some((first, rest)) = words.split_first() else {
        return Err(DO_USAGE.into());
    };
    // `help` is never a CPC, so that `do help stop` stops nothing; `h` is
    // one where a command follows, as the other short forms are, or a line
    // that is refused (`do h start 99`): its error, and not the help.
    let help = |w: &str| w.eq_ignore_ascii_case("help");
    let h = |w: &str| w.eq_ignore_ascii_case("h");
    let text = |words: &[String]| {
        let line = words.join(" ");
        let words: Vec<&str> = line.split_whitespace().collect();
        let text = help::text(&words).map_err(|e| format!("do: {e}"))?;
        Ok::<_, String>(Command::DoHelp(text))
    };
    let name = |words: &[String]| {
        let words: Vec<&str> = words.iter().map(String::as_str).collect();
        help::is_name(&words)
    };
    if help(first) || h(first) && name(rest) && read(rest).is_err() {
        return Ok((None, text(rest)?));
    }
    if let [second, about @ ..] = rest
        && (help(second) || h(second))
        && !first.starts_with('/')
        && !full_command(first)
    {
        return Ok((Some(first.clone()), text(about)?));
    }
    let after = match rest {
        _ if first.starts_with('/') => None,
        [] => None,
        [second, ..] if full_command(first) && short::is_command(second) => None,
        rest => match read(rest) {
            Ok((line, planned)) => {
                let whole = read(words).ok().map(|(_, planned)| planned);
                let command = Command::Do {
                    line,
                    planned,
                    whole,
                    show: None,
                };
                return Ok((Some(first.clone()), command));
            }
            Err(e) => Some(e),
        },
    };
    match read(words) {
        Ok((line, planned)) => {
            let command = Command::Do {
                line,
                planned,
                whole: None,
                show: None,
            };
            Ok((None, command))
        }
        Err(e) if first.starts_with('/') || full_command(first) => Err(e),
        // A short form before a word that is no command (`a start 10` has
        // one): it is itself the command, or a CPC's name before a mistyped
        // one, and the error says both.
        Err(e)
            if short::is_command(first)
                && !rest
                    .first()
                    .is_some_and(|w| full_command(w) || short::is_command(w)) =>
        {
            Err(match after {
                Some(after) => {
                    let after = after.trim_start_matches("do: ");
                    format!("{e}; or, where {first} is a CPC: {after}")
                }
                None => e,
            })
        }
        Err(_) => Err(after.unwrap_or_else(|| DO_USAGE.into())),
    }
}

/// `do`'s usage error.
const DO_USAGE: &str = "usage: ferritectl do [<cpc>] <command>...";

/// Whether `word` begins a command of `ferrite run`'s console, one of an
/// operation (`x-ferrite-command`) or one that is none, by its full name.
/// `ferrite` is none: some operations name a command of the shell's, as
/// `ferrite systems`, and a CPC may be named FERRITE.
fn full_command(word: &str) -> bool {
    let commands = OPERATIONS
        .iter()
        .filter_map(|o| o.command?.split_whitespace().next())
        .filter(|c| *c != "ferrite");
    commands
        .chain(["help", "sh"])
        .any(|c| c.eq_ignore_ascii_case(word))
}

/// The media library `name`, one a client names (D247 Q6).
fn media_library(name: &str) -> Option<MediaLibrary> {
    match name {
        "cpc" => Some(MediaLibrary::Cpc),
        "shared" => Some(MediaLibrary::Shared),
        "image" => Some(MediaLibrary::Image),
        _ => None,
    }
}

/// A media file as the commands name it, `cpc/PATH`, `shared/PATH` or
/// `image/PATH`: its library and its path. The `host` library is the SE's
/// own, not a client's.
fn media_place(s: &str) -> Result<(MediaLibrary, String), String> {
    const FORMS: &str = "cpc/PATH, shared/PATH or image/PATH";
    let place = s
        .split_once('/')
        .filter(|(_, p)| !p.is_empty())
        .and_then(|(name, p)| Some((media_library(name)?, p.to_owned())));
    place.ok_or_else(|| {
        if s.starts_with("host/") {
            format!("the host library is the SE's own, not a client's: {s:?}; {FORMS}")
        } else {
            format!("a media file is {FORMS}, not {s:?}")
        }
    })
}

/// A media file as `downloadMedium`, `uploadMedium` and `deleteMedium`
/// name it.
fn media_query(s: &str) -> Result<MediaFileQuery, String> {
    let (library, path) = media_place(s)?;
    Ok(MediaFileQuery {
        library: Some(library),
        path,
    })
}

/// A media file as a DASD job names it.
fn media_ref(s: &str) -> Result<MediaRef, String> {
    let (library, path) = media_place(s)?;
    Ok(MediaRef::new(library, path))
}

/// `--format`'s image format.
fn dasd_format(v: &str) -> Result<DasdFormat, String> {
    match DasdFormat::from_name(v) {
        DasdFormat::Unknown(_) => Err(format!(
            "--format takes ckd, cckd, cckd64, fba or cfba, not {v:?}"
        )),
        format => Ok(format),
    }
}

/// `--compress`'s compression.
fn compression(v: &str) -> Result<Compression, String> {
    match Compression::from_name(v) {
        Compression::Unknown(_) => Err(format!("--compress takes zlib, bzip2 or none, not {v:?}")),
        compress => Ok(compress),
    }
}

/// `media`'s verb and its words after the CPC.
fn media_order(rest: &[&str], given: &Given) -> Result<MediaOrder, String> {
    let order = match rest {
        [] | ["list"] => {
            verb_options(given, "media list", &[])?;
            MediaOrder::List { library: None }
        }
        ["list", library] => {
            verb_options(given, "media list", &[])?;
            let library = media_library(library).ok_or_else(|| {
                format!("a media library is cpc, shared or image, not {library:?}")
            })?;
            MediaOrder::List {
                library: Some(library),
            }
        }
        ["get", file] => {
            verb_options(given, "media get", &["--out"])?;
            let file = media_query(file)?;
            let Some(out) = given.value("--out") else {
                return Err(
                    "media get needs --out <file>, the new file it writes; nothing sent".into(),
                );
            };
            MediaOrder::Get {
                file,
                out: PathBuf::from(out),
            }
        }
        ["put", file, from] => MediaOrder::Put {
            file: media_query(file)?,
            from: PathBuf::from(from),
            write: write_of(given, "media put")?,
        },
        ["delete", file] => MediaOrder::Delete {
            file: media_query(file)?,
            etag: if_match(given, "media delete")?,
        },
        _ => return Err(format!("usage: ferritectl {MEDIA_USAGE}")),
    };
    Ok(order)
}

/// `dasd`'s verb and its words after the CPC: the options of `ferrite
/// dasd`, each verb its own.
fn dasd_order(rest: &[&str], given: &Given) -> Result<MediaOrder, String> {
    let format = || given.value("--format").map(dasd_format).transpose();
    let compress = || given.value("--compress").map(compression).transpose();
    let shadow = || given.value("--shadow").map(media_ref).transpose();
    let order = match rest {
        ["init", file, kind, size @ ..] if size.len() <= 1 => {
            verb_options(
                given,
                "dasd init",
                &[
                    "--volser",
                    "--vtoc",
                    "--raw",
                    "--format",
                    "--compress",
                    "--no-wait",
                    "--timeout",
                ],
            )?;
            let kind = DasdType((*kind).to_owned());
            if !kind.is_known() {
                return Err(format!("not a DASD type ferritectl knows: {:?}", kind.0));
            }
            let (cylinders, blocks) = match size.first() {
                None => (None, None),
                Some(n) if kind.is_fba() => {
                    let blocks = n
                        .parse::<u64>()
                        .map_err(|_| format!("a {} takes a number of blocks, not {n:?}", kind.0))?;
                    (None, Some(blocks))
                }
                Some(n) => {
                    let cylinders = n.parse::<u32>().map_err(|_| {
                        format!("a {} takes a number of cylinders, not {n:?}", kind.0)
                    })?;
                    (Some(cylinders), None)
                }
            };
            MediaOrder::Init(DasdInit {
                file: media_ref(file)?,
                kind,
                cylinders,
                blocks,
                format: format()?,
                compress: compress()?,
                volser: given.value("--volser").map(str::to_owned),
                vtoc: given.number("--vtoc")?,
                raw: given.has("--raw").then_some(true),
                extra: Extra::default(),
            })
        }
        ["check", file] => {
            verb_options(
                given,
                "dasd check",
                &["--shadow", "--repair", "--no-wait", "--timeout"],
            )?;
            if given.has("--shadow") && given.has("--repair") {
                return Err(
                    "--shadow and --repair exclude each other: a repair is of the image alone"
                        .into(),
                );
            }
            MediaOrder::Check(DasdCheck {
                file: media_ref(file)?,
                shadow: shadow()?,
                repair: given.has("--repair").then_some(true),
                extra: Extra::default(),
            })
        }
        ["copy", from, to] => {
            verb_options(
                given,
                "dasd copy",
                &[
                    "--format",
                    "--compress",
                    "--shadow",
                    "--no-wait",
                    "--timeout",
                ],
            )?;
            MediaOrder::Copy(DasdCopy {
                from: media_ref(from)?,
                to: media_ref(to)?,
                shadow: shadow()?,
                format: format()?,
                compress: compress()?,
                extra: Extra::default(),
            })
        }
        _ => return Err(format!("usage: ferritectl {DASD_USAGE}")),
    };
    Ok(order)
}

/// `dumps`'s verb and its words after the CPC.
fn dumps_order(rest: &[&str], given: &Given) -> Result<MediaOrder, String> {
    match rest {
        [] | ["list"] => {
            verb_options(given, "dumps list", &[])?;
            Ok(MediaOrder::Dumps)
        }
        ["get", dump] => {
            verb_options(given, "dumps get", &["--out", "--part"])?;
            let part = given
                .value("--part")
                .map(|p| match DumpPart::from_name(p) {
                    DumpPart::Unknown(_) => Err(format!(
                        "--part takes storage, keys, cpus or trace, not {p:?}"
                    )),
                    part => Ok(part),
                })
                .transpose()?;
            let Some(out) = given.value("--out") else {
                return Err(
                    "dumps get needs --out <file>, the new file it writes; nothing sent".into(),
                );
            };
            Ok(MediaOrder::DumpGet {
                dump: (*dump).into(),
                out: out.into(),
                part,
            })
        }
        _ => Err(format!("usage: ferritectl {DUMPS_USAGE}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(line: &str) -> Result<Args, String> {
        let words: Vec<String> = line.split_whitespace().map(str::to_owned).collect();
        parse(&words, None)
    }

    #[test]
    fn options_anywhere_and_their_defaults() {
        let a = args("--plain activate MVS1 --load=mvs --user oper --timeout 2.5").unwrap();
        assert_eq!(a.format, Format::Plain);
        assert_eq!(a.se, None);
        assert_eq!(a.user.as_deref(), Some("oper"));
        assert_eq!(a.timeout, Some(Duration::from_millis(2500)));
        assert!(a.wait);
        assert_eq!(
            a.command,
            Command::Activate {
                request: ActivateRequest {
                    load: Some(LoadChoice::Profile("mvs".into())),
                    ..ActivateRequest::default()
                }
            }
        );
        let a = args("load MVS1 --clear --stop --no-script --no-wait").unwrap();
        assert!(!a.wait);
        let Command::Load { image, request, .. } = a.command else {
            panic!()
        };
        assert_eq!(image, None);
        assert_eq!(request.kind, Some(LoadType::Clear));
        assert_eq!(
            (request.stop, request.script, request.store_status),
            (Some(true), Some(false), None)
        );
        let a = args("console MVS1 01F --lines 0").unwrap();
        assert_eq!(
            a.command,
            Command::Console {
                device: Some("01F".into()),
                since: None,
                instance: None,
                lines: Some(0),
                follow: false,
            }
        );
        let a = args("por MVS1 --reset night --iocds A1 --force --no-wait").unwrap();
        assert!(!a.wait);
        assert_eq!(
            a.command,
            Command::Por {
                request: PowerOnResetRequest {
                    reset_profile: Some("night".into()),
                    iocds: Some("A1".into()),
                    force: Some(true),
                    ..PowerOnResetRequest::default()
                }
            }
        );
        assert_eq!(
            args("messages MVS1 delete 7").unwrap().command,
            Command::Messages { delete: Some(7) }
        );
        let Command::Log { query, .. } = args("log MVS1 --severity w --last 5").unwrap().command
        else {
            panic!()
        };
        assert_eq!(
            (query.severity, query.last),
            (Some(Severity::Warning), Some(5))
        );
        let a = args("events --topic jobs,console --since 12").unwrap();
        assert_eq!(a.cpc, None);
        assert_eq!(
            a.command,
            Command::Events {
                topics: vec![Topic::Jobs, Topic::Console],
                since: Some(12),
                instance: None,
            }
        );
        let Command::Events { instance, .. } =
            args("events --since 12 --instance se-7").unwrap().command
        else {
            panic!()
        };
        assert_eq!(instance.as_deref(), Some("se-7"));
        let Command::Console { instance, .. } =
            args("console MVS1 --follow --since 3 --instance se-7")
                .unwrap()
                .command
        else {
            panic!()
        };
        assert_eq!(instance.as_deref(), Some("se-7"));
        assert_eq!(
            args("events --instance se-7").unwrap_err(),
            "--instance names the SE instance of --since: it goes with --since"
        );
        assert_eq!(
            args("console MVS1 --since 3 --instance se-7").unwrap_err(),
            "--instance goes with --follow"
        );
        let Command::Events { topics, .. } = args("events MVS1").unwrap().command else {
            panic!()
        };
        assert!(!topics.contains(&Topic::Rate));
        assert_eq!(args("cancel 7").unwrap().cpc, None);
        assert_eq!(args("-h").unwrap().command, Command::Help);
        assert_eq!(args("status MVS1 --help").unwrap().command, Command::Help);
    }

    #[test]
    fn the_se_from_the_option_or_the_environment() {
        let words = ["list".to_owned()];
        let se = |words: &[String], env| parse(words, env).unwrap().se;
        assert_eq!(
            se(&words, Some("se:1")),
            Some(("se:1".into(), SeFrom::Environment))
        );
        assert_eq!(se(&words, Some("")), None);
        let with = ["list".into(), "--se".into(), "a".into()];
        assert_eq!(
            se(&with, Some("se:1")),
            Some(("a:9950".into(), SeFrom::Option))
        );
        assert!(
            parse(&words, Some("se:x"))
                .unwrap_err()
                .starts_with("FERRITE_SE")
        );
    }

    #[test]
    fn the_configuration_s_verbs() {
        let config = |line: &str| {
            let a = args(line).unwrap();
            match a.command {
                Command::Config { order } => (a.cpc.unwrap(), order),
                other => panic!("{other:?}"),
            }
        };
        assert_eq!(config("config A"), ("A".into(), Order::ConfigGet));
        assert_eq!(config("config A get").1, Order::ConfigGet);
        // The ETag as a read wrote it, or without the quotes the shell
        // took.
        for tag in ["\"1f\"", "1f"] {
            assert_eq!(
                config(&format!("config A put - --if-match {tag}")).1,
                Order::ConfigPut {
                    file: Source("-".into()),
                    write: Write::IfMatch("\"1f\"".into())
                }
            );
        }
        assert_eq!(config("profile A").1, Order::ProfileList { kind: None });
        assert_eq!(
            config("profile A list load").1,
            Order::ProfileList {
                kind: Some(ProfileKind::Load)
            }
        );
        assert_eq!(
            config("profile A put reset night n.toml --create").1,
            Order::ProfilePut {
                kind: ProfileKind::Reset,
                name: "night".into(),
                file: Source("n.toml".into()),
                write: Write::Create
            }
        );
        assert_eq!(
            config("profile A delete load mvs --if-match 2").1,
            Order::ProfileDelete {
                kind: ProfileKind::Load,
                name: "mvs".into(),
                etag: "\"2\"".into()
            }
        );
        assert_eq!(config("iocds A").1, Order::IocdsList);
        assert_eq!(
            config("iocds A protect A1 off --if-match 3").1,
            Order::IocdsProtect {
                slot: "A1".into(),
                on: false,
                etag: "\"3\"".into()
            }
        );
        let a = args("iocds A build A1 --check --no-wait").unwrap();
        assert!(!a.wait);
        assert_eq!(
            a.command,
            Command::Config {
                order: Order::IocdsBuild {
                    slot: "A1".into(),
                    check: true
                }
            }
        );
        assert_eq!(
            config("iocds A source put A2 a2.iocp --if-match 4").1,
            Order::SourcePut {
                slot: "A2".into(),
                file: Source("a2.iocp".into()),
                write: Write::IfMatch("\"4\"".into())
            }
        );
        assert_eq!(config("devmap A get").1, Order::DevmapGet);
        assert_eq!(
            config("devmap A entry put 1:0C0 e.toml --create").1,
            Order::EntryPut {
                device: "1:0C0".into(),
                file: Source("e.toml".into()),
                write: Write::Create
            }
        );
    }

    #[test]
    fn the_media_dasd_and_dumps_verbs() {
        let media = |line: &str| {
            let a = args(line).unwrap();
            match a.command {
                Command::Media { order } => (a.cpc.unwrap(), order),
                other => panic!("{other:?}"),
            }
        };
        let file = |library, path: &str| MediaFileQuery {
            library: Some(library),
            path: path.into(),
        };
        assert_eq!(
            media("media A"),
            ("A".into(), MediaOrder::List { library: None })
        );
        assert_eq!(
            media("media A list shared").1,
            MediaOrder::List {
                library: Some(MediaLibrary::Shared)
            }
        );
        assert_eq!(
            media("media A get cpc/dasd/a.cckd --out a.cckd").1,
            MediaOrder::Get {
                file: file(MediaLibrary::Cpc, "dasd/a.cckd"),
                out: "a.cckd".into()
            }
        );
        assert_eq!(
            media("media A put shared/t.aws t.aws --create").1,
            MediaOrder::Put {
                file: file(MediaLibrary::Shared, "t.aws"),
                from: "t.aws".into(),
                write: Write::Create
            }
        );
        assert_eq!(
            media("media A delete cpc/x --if-match m1").1,
            MediaOrder::Delete {
                file: file(MediaLibrary::Cpc, "x"),
                etag: "\"m1\"".into()
            }
        );
        // The size: cylinders for a CKD type, blocks for an FBA one.
        let a =
            args("dasd A init cpc/a.cckd 3390-3 100 --volser WORK01 --vtoc 5 --no-wait").unwrap();
        assert!(!a.wait);
        let Command::Media {
            order: MediaOrder::Init(init),
        } = a.command
        else {
            panic!()
        };
        assert_eq!(
            (
                init.cylinders,
                init.blocks,
                init.volser.as_deref(),
                init.vtoc
            ),
            (Some(100), None, Some("WORK01"), Some(5))
        );
        assert_eq!(init.file, MediaRef::new(MediaLibrary::Cpc, "a.cckd"));
        let MediaOrder::Init(init) =
            media("dasd A init shared/f.cfba 3370 9000 --raw --format fba --compress none").1
        else {
            panic!()
        };
        assert_eq!(
            (init.cylinders, init.blocks, init.raw),
            (None, Some(9000), Some(true))
        );
        assert_eq!(
            (init.format, init.compress),
            (Some(DasdFormat::Fba), Some(Compression::Uncompressed))
        );
        assert_eq!(init.file, MediaRef::new(MediaLibrary::Shared, "f.cfba"));
        let MediaOrder::Check(check) = media("dasd A check cpc/a --shadow cpc/a_*").1 else {
            panic!()
        };
        assert_eq!(check.shadow, Some(MediaRef::new(MediaLibrary::Cpc, "a_*")));
        assert_eq!(check.repair, None);
        let MediaOrder::Copy(copy) = media("dasd A copy cpc/a shared/b --format cckd64").1 else {
            panic!()
        };
        assert_eq!(
            (copy.to, copy.format),
            (
                MediaRef::new(MediaLibrary::Shared, "b"),
                Some(DasdFormat::Cckd64)
            )
        );
        assert_eq!(media("dumps A").1, MediaOrder::Dumps);
        assert_eq!(
            media("dumps A get dump-002 --out d --part keys").1,
            MediaOrder::DumpGet {
                dump: "dump-002".into(),
                out: "d".into(),
                part: Some(DumpPart::Keys)
            }
        );
    }

    #[test]
    fn what_is_refused() {
        for (line, why) in [
            ("", "no command"),
            ("lis", "unknown command"),
            ("list --bogus", "unknown option --bogus"),
            ("list --plain --json", "exclude"),
            ("list --plain --plain", "twice"),
            ("list --load x", "--load is not an option of list"),
            ("lockout on", "usage: ferritectl lockout <cpc> on|off"),
            ("job", "usage: ferritectl job [<cpc>] <id>"),
            ("cancel A 1 2", "usage: ferritectl cancel"),
            ("status A B", "usage"),
            ("activate A --load x --no-load", "exclude"),
            ("load A --clear --normal", "exclude"),
            ("load A B C", "usage"),
            ("console A --lines x", "takes a number"),
            ("list --timeout 0", "takes seconds"),
            ("list --timeout", "needs a value"),
            ("list --json=1", "takes no value"),
            ("jobs --no-wait", "not an option of jobs"),
            ("lockout A maybe", "usage: ferritectl lockout"),
            ("messages A remove 3", "usage: ferritectl messages"),
            ("messages A delete x", "a message's number"),
            ("devices A 0G0", "not a device number"),
            ("log A --last 0", "1 to 100000"),
            ("log A --severity X", "--severity takes"),
            ("events --topic jobs,bogus", "--topic takes"),
            ("events A B", "usage: ferritectl events"),
            ("power-on A --force", "not an option of power-on"),
            ("status A --follow", "not an option of status"),
            ("version x y", "usage: ferritectl version"),
            ("host x y", "usage: ferritectl host"),
            ("config get", "usage: ferritectl config"),
            ("iocds list", "usage: ferritectl iocds"),
            ("config A put f", "needs --if-match"),
            (
                "config A put f --create",
                "--create is not an option of config put",
            ),
            ("config A put f --if-match *", "not \"*\""),
            // A weak ETag: the SE's strong compare would refuse it.
            ("config A put f --if-match W/\"1f\"", "not \"W/"),
            (
                "config A get --check",
                "--check is not an option of config get",
            ),
            ("profile A get image x", "reset or load"),
            ("profile A put reset x f", "or --create to create"),
            ("profile A put reset x f --create --if-match 1", "exclude"),
            (
                "profile A delete reset x --create",
                "not an option of profile delete",
            ),
            ("iocds A erase A0", "needs --if-match"),
            (
                "iocds A protect A0 maybe --if-match 1",
                "usage: ferritectl iocds",
            ),
            (
                "iocds A build A0 --if-match 1",
                "not an option of iocds build",
            ),
            (
                "iocds A report A0 --no-wait",
                "not an option of iocds report",
            ),
            ("devmap A entry get 0G0", "not a device number"),
            ("devmap A entry delete 00C", "needs --if-match"),
            ("devmap A put f --create", "not an option of devmap put"),
            ("list --check", "not an option of list"),
            ("media list", "usage: ferritectl media"),
            ("dasd", "usage: ferritectl dasd"),
            ("media A list host", "cpc, shared or image"),
            ("media A get cpc/a.ckd", "needs --out"),
            ("media A get host/a.ckd --out f", "the host library"),
            (
                "media A get a.ckd --out f",
                "cpc/PATH, shared/PATH or image/PATH",
            ),
            (
                "media A get cpc/ --out f",
                "cpc/PATH, shared/PATH or image/PATH",
            ),
            ("media A put cpc/a.ckd f", "or --create to create"),
            (
                "media A put cpc/a.ckd f --create --out g",
                "not an option of media put",
            ),
            ("media A delete shared/a.ckd", "needs --if-match"),
            ("media A list --if-match 1", "not an option of media list"),
            (
                "media A get cpc/a --out f --vtoc 1",
                "not an option of media",
            ),
            (
                "dasd A init cpc/a 3390 --volser X --out f",
                "not an option of dasd",
            ),
            ("dasd A init cpc/a 3391", "not a DASD type"),
            ("dasd A init cpc/a 3390 x", "a number of cylinders"),
            ("dasd A init cpc/a 3370 -1", "a number of blocks"),
            ("dasd A init cpc/a 3390 --format qcow", "--format takes"),
            ("dasd A init cpc/a 3390 --compress lzma", "--compress takes"),
            (
                "dasd A init cpc/a 3390 --repair",
                "not an option of dasd init",
            ),
            ("dasd A check cpc/a --shadow cpc/a_* --repair", "exclude"),
            ("dasd A check cpc/a --raw", "not an option of dasd check"),
            (
                "dasd A copy cpc/a cpc/b --vtoc 2",
                "not an option of dasd copy",
            ),
            ("dasd A copy cpc/a", "usage: ferritectl dasd"),
            ("dumps A get dump-001", "needs --out"),
            ("dumps A get dump-001 --out f --part all", "--part takes"),
            ("dumps A --out f", "not an option of dumps list"),
            ("dumps A get d --out f --no-wait", "not an option of dumps"),
        ] {
            let e = args(line).unwrap_err();
            assert!(e.contains(why), "{line}: {e}");
        }
        assert!(wants_json(&["x".into(), "--json".into()]));
        assert!(!wants_json(&["--".into(), "--json".into()]));
    }

    /// What `images` does, each verb with its options alone; a verb that
    /// changes the CPC says so.
    #[test]
    fn images_verbs() {
        let order = |line: &str| match args(line).unwrap().command {
            Command::Images { order } => order,
            other => panic!("{other:?}"),
        };
        assert_eq!(order("images A"), ImageOrder::List);
        assert_eq!(
            order("images A new mvsce --image MINE --no-wait"),
            ImageOrder::New(AddImage {
                system: "mvsce".into(),
                image: Some("MINE".into()),
                fetch: None,
                standalone: None,
                extra: Extra::default(),
            })
        );
        assert!(matches!(
            order("images A new mvsce --standalone --fetch"),
            ImageOrder::New(AddImage {
                standalone: Some(true),
                fetch: Some(true),
                ..
            })
        ));
        assert_eq!(
            order("images A remove MINE --discard-changes"),
            ImageOrder::Remove {
                image: "MINE".into(),
                discard: true,
            }
        );
        for (line, changes) in [
            ("images A", false),
            ("images A check mvsce", false),
            ("images A new mvsce", true),
            ("images A remove MINE", true),
        ] {
            assert_eq!(args(line).unwrap().command.changes(), changes, "{line}");
        }
        for line in ["images A --no-wait", "images A check mvsce --timeout 3"] {
            assert!(args(line).is_err(), "{line}");
        }
    }

    /// The CPC left out where no other word follows it (D251 Q2), and which
    /// commands take the only one known.
    #[test]
    fn a_cpc_left_out() {
        for (line, changes) in [
            ("status", false),
            ("activate", true),
            ("load", true),
            ("console --follow", false),
            ("power-on", true),
            ("por", true),
            ("deactivate", true),
            ("devices", false),
            ("consoles", false),
            ("cpus", false),
            ("images", false),
            ("messages", false),
            ("log", false),
            ("config", false),
            ("profile", false),
            ("iocds", false),
            ("devmap", false),
            ("media", false),
            ("dumps", false),
        ] {
            let a = args(line).unwrap();
            assert_eq!((a.cpc, a.command.changes()), (None, changes), "{line}");
            assert!(!a.command.of_the_se(), "{line}");
            let (noun, options) = line.split_once(' ').unwrap_or((line, ""));
            let with = args(&format!("{noun} A {options}")).unwrap();
            assert_eq!((with.cpc.as_deref(), with.command), (Some("A"), a.command));
        }
        for (line, changes) in [
            ("job 7", false),
            ("cancel 7", true),
            ("jobs", false),
            ("version", false),
            ("host", false),
            ("systems", false),
            ("events", false),
        ] {
            let a = args(line).unwrap();
            assert_eq!((a.cpc, a.command.changes()), (None, changes), "{line}");
            assert!(a.command.of_the_se(), "{line}");
            let with = args(&line.replacen(' ', " A ", 1).replace("jobs", "jobs A")).unwrap();
            let named = line.contains(' ') || line == "jobs";
            assert_eq!(with.cpc.is_some(), named, "{line}");
        }
        let fetch = args("systems A fetch tk5 --no-wait").unwrap();
        assert!(fetch.command.changes() && fetch.command.of_the_se());
        assert_eq!((fetch.cpc.as_deref(), fetch.wait), (Some("A"), false));
        for line in ["version A", "host A", "systems A", "events A"] {
            assert_eq!(args(line).unwrap().cpc.as_deref(), Some("A"), "{line}");
        }
    }

    /// `do`'s first word: a CPC where the rest is a command by itself, never
    /// one with `/` (D251 Q2).
    #[test]
    fn the_cpc_of_do() {
        for (words, cpc, line, changes) in [
            ("stop", None, "stop", true),
            ("stop 1", None, "stop 1", true),
            ("A stop 1", Some("A"), "stop 1", true),
            ("status", None, "status", false),
            ("/D A,L", None, "/D A,L", true),
            ("/ status", None, "/ status", true),
            ("A /D A,L", Some("A"), "/D A,L", true),
            ("mount 00C a.jcl", None, "mount 00C a.jcl", true),
            ("display psw", None, "display psw", false),
            ("A display trace", Some("A"), "display trace", false),
            ("compare", None, "compare", false),
            ("fault 190", None, "fault 190", false),
            ("fault 190 clear", None, "fault 190 clear", true),
            // Both can be read: the CPC, but for an SE that is named and
            // has none of that name.
            ("store status", Some("store"), "status", false),
            ("A store status", Some("A"), "store status", true),
            ("load stop", Some("load"), "stop", true),
            // Short forms, and a CPC of such a name (D262).
            ("s", None, "s", true),
            ("s 1", None, "s 1", true),
            ("d psw", None, "d psw", false),
            ("dr 412ac.20", None, "dr 412ac.20", false),
            ("ar 0 00", None, "ar 0 00", true),
            ("A dp", Some("A"), "dp", false),
            ("FERRITE dp", Some("FERRITE"), "dp", false),
            ("A s", Some("A"), "s", true),
            ("d stop", Some("d"), "stop", true),
            ("s status", Some("s"), "status", false),
            ("d d psw", Some("d"), "d psw", false),
            ("s s", Some("s"), "s", true),
            ("d s", Some("d"), "s", true),
            ("s c", Some("s"), "c", false),
            ("c s 1", Some("c"), "s 1", true),
            // The full name of a command before a short form is no CPC.
            ("stop c", None, "stop c", true),
            ("compare s 1", None, "compare s 1", true),
            ("script s", None, "script s", true),
            ("load c", None, "load c", true),
        ] {
            let a = args(&format!("do {words}")).unwrap();
            assert_eq!(a.cpc.as_deref(), cpc, "{words}");
            assert_eq!(a.command.changes(), changes, "{words}");
            let Command::Do {
                line: read, whole, ..
            } = a.command
            else {
                panic!()
            };
            assert_eq!(read, line);
            let both = ["store status", "load stop", "s c", "c s 1"].contains(&words);
            assert_eq!(whole.is_some(), both, "{words}");
        }
        // The error of the line that was meant.
        for (words, why) in [
            ("", "usage: ferritectl do [<cpc>] <command>"),
            ("MVS1", "usage: ferritectl do [<cpc>] <command>"),
            // `alter`, `display` and `start`, of which more is missing.
            ("A", "alter storage absolute|real|virtual"),
            ("d", "display storage|key|psw"),
            ("a strage 0 00", "alter storage absolute|real|virtual"),
            ("a strage 0 00", "; or, where a is a CPC: unknown command"),
            ("A stpo", "; or, where A is a CPC: unknown command \"stpo\""),
            ("s 10", "not a CPU address"),
            // The full name of a command before a short form is no CPC.
            ("status s", "not a CPU address"),
            ("store s", "unknown command \"store s\""),
            ("MVS1 s 10", "not a CPU address"),
            ("d s 10", "not a CPU address"),
            ("start 10", "not a CPU address"),
            ("A start 10", "not a CPU address"),
            ("start 1 2", "unknown command \"start 1 2\""),
            ("A start 1 2", "unknown command \"start 1 2\""),
            ("MVS1 stpo", "unknown command \"stpo\""),
            ("mount", "unknown command \"mount\""),
            ("help frobnicate", "do: \"frobnicate\" is no command"),
            ("MVS1 help d t", "do: \"display t\" is no command"),
            ("start help", "not a CPU address"),
            ("h start 99", "\"99\" is not a CPU address"),
            ("h dr 0 0 0", "display storage absolute|real|virtual"),
            ("sh ls", "sh is not an operation"),
        ] {
            let e = args(&format!("do {words}")).unwrap_err();
            assert!(e.contains(why), "{words}: {e}");
        }
    }

    /// `do help`: the console's text, with and without a CPC; no line with
    /// the word `help` is another command, and `h` before one is a CPC.
    #[test]
    fn the_help_of_do() {
        for (words, cpc, about) in [
            ("help", None, &[][..]),
            ("h", None, &[]),
            ("HELP dr", None, &["display", "storage"]),
            ("help stop", None, &["stop"]),
            ("h dr", None, &["display", "storage"]),
            ("h d s r", None, &["display", "storage"]),
            ("h display storage real", None, &["display", "storage"]),
            ("h help", None, &["help"]),
            ("help /", None, &["/"]),
            ("A help", Some("A"), &[]),
            ("MVS1 help stop", Some("MVS1"), &["stop"]),
            ("MVS1 h c", Some("MVS1"), &["compare"]),
            ("d help", Some("d"), &[]),
            ("FERRITE help", Some("FERRITE"), &[]),
        ] {
            let a = args(&format!("do {words}")).unwrap();
            assert_eq!(a.cpc.as_deref(), cpc, "{words}");
            assert!(!a.command.changes(), "{words}");
            let text = help::text(about).unwrap();
            assert_eq!(a.command, Command::DoHelp(text), "{words}");
        }
        // Quoted, a line is the same line.
        let quoted = ["do", "h", "start 99"].map(String::from);
        let e = parse(&quoted, None).unwrap_err();
        assert!(e.contains("\"99\" is not a CPU address"), "{e}");
        let a = args("do h stop").unwrap();
        assert_eq!(a.cpc.as_deref(), Some("h"));
        assert!(matches!(a.command, Command::Do { ref line, .. } if line == "stop"));
        // The console's text and a file's name.
        for line in ["do /help stop", "do A /D help", "do script help"] {
            let command = args(line).unwrap().command;
            assert!(matches!(command, Command::Do { .. }), "{line}");
        }
    }

    /// `help` has each command of the SE API, and its examples are commands
    /// of `do`, but for `sh`.
    #[test]
    fn help_and_the_operations() {
        for o in OPERATIONS {
            // The others are commands of `ferrite` itself.
            let Some(command) = o.command.filter(|c| !c.starts_with("ferrite ")) else {
                continue;
            };
            // Of `a|b`, the first.
            let one = command.split('|').next().unwrap_or_default();
            let words: Vec<&str> = one.split_whitespace().collect();
            assert!(help::text(&words).is_ok(), "{command}");
        }
        for (line, _) in help::TOPICS.iter().flat_map(|t| t.examples) {
            let read = args(&format!("do MVS1 {line}"));
            assert_eq!(read.is_ok(), !line.starts_with("sh "), "{line}: {read:?}");
        }
    }

    /// `do /text --show` (D251 Q6).
    #[test]
    fn the_lines_after_a_text() {
        let show = |line: &str| match args(line).unwrap().command {
            Command::Do { line, show, .. } => (line, show.map(|d| d.as_millis())),
            other => panic!("{other:?}"),
        };
        for (line, text, ms) in [
            ("do A /D T", "/D T", None),
            ("do A /D T --show", "/D T", Some(10_000)),
            ("do A --show=2.5 /D T", "/D T", Some(2_500)),
            ("do --show A /D T", "/D T", Some(10_000)),
            ("do A /$DA --show -- 5", "/$DA 5", Some(10_000)),
        ] {
            assert_eq!(show(line), (text.to_owned(), ms), "{line}");
        }
        for (line, why) in [
            ("do A /D T --show 5", "its seconds as --show=5"),
            ("do A /D T --show=0", "--show takes seconds"),
            ("do A /D T --show=x", "--show takes seconds"),
            ("do A stop --show", "--show goes with /text"),
            ("do A cancel --show", "--show goes with /text"),
            ("do help --show", "--show goes with /text"),
            ("console A --show", "--show is not an option of console"),
        ] {
            let e = args(line).unwrap_err();
            assert!(e.contains(why), "{line}: {e}");
        }
    }
}
