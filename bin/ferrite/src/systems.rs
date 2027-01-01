//! The command line of hardware templates and systems (D234, D247):
//! `ferrite cpc new`, `ferrite templates` and `ferrite systems`, on the
//! library `ferrite_system`, which the Support Element shares (H1).
//!
//! `ferrite cpc new <name> --template <template>` writes a CPC without a
//! system: a template's hardware, its DASD devices in the IOCDS without a
//! volume, and `images/` empty. `ferrite cpc new <name> --from <system>
//! [<release-directory>]` puts a system on its template (or the one
//! `--template` names) as the CPC's image, of the system's `image` name
//! or `--image`'s (Q5): the system is checked against the hardware first
//! (Q3), then each release file by its size and SHA-256, all of them
//! before anything is written; they are placed as read-only bases in the
//! shared media library, `$FERRITE_HOME/media/<system>-<version>/`, and
//! the CPC directory's drives read the bases and write shadow files of
//! the image's own (D133), in `images/<IMAGE>/dasd/` (Q6). It is
//! `--template` and `ferrite image new` in one ([`crate::images`]).
//! A system is found built in, in `$FERRITE_HOME/systems/`, by a path, or
//! in a release directory that carries its own `ferrite-system.toml`
//! (Q7); a template the same way, without the last.
//!
//! `ferrite cpc new <name>` with devices as options writes a CPC of that
//! hardware, for a system that is to be installed ([`crate::hardware`]).
//!
//! `--port-offset <n>` moves each port of the template by `n`, and
//! `--free-ports` by the smallest offset at which none is another CPC's
//! under `$FERRITE_HOME/cpcs/` or in use now; without either, the ports
//! another CPC has as well are named (D247 N2, [`ferrite_system::ports`]).
//!
//! `ferrite systems fetch <system>` downloads a system's release from its
//! publisher (Q8, [`ferrite_system::fetch`]), and so does `--fetch` where a
//! release is needed and not there; on a terminal the command asks.
//!
//! `ferrite cpc check <name|cpc-directory>` hashes the bases of a CPC's
//! drives in full against the records of `ferrite cpc new` (D246 Part 2),
//! where a power-on reset compares their stamps only. A CPC is named by
//! its directory or by its name in `$FERRITE_HOME/cpcs/` ([`cpc_dir`]), by
//! `ferrite run` and `ferrite se` too. `ferrite cpc list` lists those
//! there and the CPC directories in the current one.

use std::cell::Cell;
use std::io::{BufRead, IsTerminal, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::{Duration, Instant};

use ferrite_command::message::{Message, number};
use ferrite_se::config::CpcDirectory;
use ferrite_system::catalogue::{self, Source};
use ferrite_system::fetch;
use ferrite_system::place::{self, NewRequest, new_cpc};
use ferrite_system::ports::Choice;
use ferrite_system::stamp::{self, Verified};
use ferrite_system::storage::{self, Roots};
use ferrite_system::{System, Template, places};

/// The usage of `ferrite cpc new`, `ferrite cpc list`, `ferrite cpc check`
/// and `ferrite cpc recipes`.
pub const USAGE: &str = "\
usage: ferrite cpc new <name> --template <template> [--dir <directory>] [<ports>]
       ferrite cpc new <name> --from <system> [<release-directory> | --fetch]
                       [--template <template>] [--image <IMAGE>] [--dir <directory>] [<ports>]
                       [--standalone]
       ferrite cpc new <name> <release-directory> [--image <IMAGE>] [<ports>] [--standalone]
                       (a release directory with ferrite-system.toml)
       ferrite cpc new <name> <hardware> [--load <device> [--load-at-power-on]]
                       [--dir <directory>] [<ports>]
                       (empty disks, to install a system on)
       <ports>: --port-offset <n> | --free-ports
       ferrite cpc list
       ferrite cpc check <name|cpc-directory>
       ferrite cpc recipes   (ferrite systems)
       ferrite cpc <name|cpc-directory> [--reset <profile>] [--iocds <slot>] [--as-built]
                       (the CPC's process, which ferrite se starts)

<hardware>: the machine, and each option for a device as often as needed:
  --model <model>                        such as 3033 (default: none)
  --storage <MiB>                        main storage, 1 to 64 (16)
  --cpus <n>                             the CPUs (1)
  --console <device>                     the integrated console (3215)
  --display <device>[,<count>][=<type>]  3270 displays (3278-2)
  --disk <device>[,<count>]=<type>[:<serial>]
                                         new disks of a type of ferrite dasd init
  --tape <device>[,<count>][=<type>][:<file>]
                                         tape units (3420), with a tape to read
  --reader, --punch, --printer <device>[,<count>][=<type>]
                                         (3505, 3525, 1403)
  --load <device>                        the tape unit, disk or reader to load from
  --load-at-power-on                     load without the operator's load; with a
                                         display and no console once a client is at
                                         the first --display of the command line
<device> has three hexadecimal digits, <count> is decimal: 0C0,8 is 0C0 to 0C7.

example:
  ferrite cpc new SYSGEN --model 3033 --console 009 --display 0C0,8 \\
    --disk 150=3350:WORK01 --tape 180:starter.aws --reader 00C --printer 00E \\
    --load 180";

/// The usage of `ferrite templates` and `ferrite systems`.
pub const LIST_USAGE: &str = "\
usage: ferrite templates
       ferrite systems
       ferrite systems fetch <system>";

/// `$FERRITE_HOME`, or its default; `None` when neither is there.
pub(crate) fn home() -> Option<PathBuf> {
    places::home(places::env)
}

/// `$FERRITE_HOME`, or its default; refused when neither is there.
pub(crate) fn needed_home() -> Result<PathBuf, String> {
    home().ok_or_else(|| {
        "no FERRITE_HOME, and no HOME (LOCALAPPDATA on Windows) to take its default from".into()
    })
}

/// The CPC directory `arg` names (D251 Q5): a directory that is there, or
/// else, for a word that is no path, the CPC of that name in
/// `$FERRITE_HOME/cpcs/`, in any case. `$FERRITE_HOME` is not looked at
/// for a directory that is there and has a `cpc.toml` (D251 M4).
pub fn cpc_dir(arg: &str) -> Result<PathBuf, String> {
    let path = PathBuf::from(arg);
    let here = path.is_dir();
    // A path that is not there is told by whoever opens it.
    let word = !arg.is_empty() && !arg.contains(std::path::is_separator);
    if !word || here && path.join("cpc.toml").exists() {
        return Ok(path);
    }
    match (here, home()) {
        (true, None) => Ok(path),
        (true, Some(home)) => match named(&home, arg) {
            Ok(Some(other)) if other.join("cpc.toml").exists() => Err(format!(
                "{arg}: the directory {arg} here has no cpc.toml; the CPC of that name in \
                 $FERRITE_HOME/cpcs/ is {}: give that path",
                other.display()
            )),
            _ => Ok(path),
        },
        (false, _) => {
            ferrite_system::name::cpc(arg)
                .map_err(|e| format!("{arg}: no such directory here; {e}"))?;
            let home = needed_home()?;
            named(&home, arg)?.ok_or_else(|| {
                format!(
                    "{arg}: no such directory here, and no CPC of that name in {}",
                    home.join("cpcs").display()
                )
            })
        }
    }
}

/// The directory of the CPC `name` in `home/cpcs/`: the one of that very
/// name, else the only one of it in another case.
fn named(home: &Path, name: &str) -> Result<Option<PathBuf>, String> {
    let entries = std::fs::read_dir(home.join("cpcs"))
        .into_iter()
        .flatten()
        .flatten();
    let mut found: Vec<PathBuf> = entries
        .filter(|e| {
            let its = e.file_name();
            its.to_str()
                .is_some_and(|its| its.eq_ignore_ascii_case(name))
        })
        .map(|e| e.path())
        .filter(|p| p.is_dir())
        .collect();
    found.sort();
    if let Some(i) = found.iter().position(|p| p.ends_with(name)) {
        return Ok(Some(found.swap_remove(i)));
    }
    match &found[..] {
        [] => Ok(None),
        [one] => Ok(Some(one.clone())),
        [a, b, ..] => Err(format!(
            "{name}: two CPCs of that name, {} and {}: give the one's path",
            a.display(),
            b.display()
        )),
    }
}

/// That the CPC directory `dir` was taken for the name `arg`, for the
/// start of what runs it; none where `arg` is the directory itself.
pub fn taken(arg: &str, dir: &Path) -> Option<Message> {
    (dir != Path::new(arg)).then(|| {
        let text = format!(
            "CPC {arg}: {}, by its name in $FERRITE_HOME/cpcs/",
            dir.display()
        );
        Message::info(number::DIRECTORY_TAKEN, text)
    })
}

/// The next of a command line's `args` where it names how the ports are
/// taken, `--port-offset <n>` or `--free-ports`, once: whether `a` was
/// such an option.
pub(crate) fn ports_option<'a>(
    a: &str,
    args: &mut impl Iterator<Item = &'a String>,
    ports: &mut Option<Choice>,
    usage: &str,
) -> Result<bool, String> {
    let choice =
        match a {
            "--free-ports" => Choice::Free,
            "--port-offset" => {
                let n = args
                    .next()
                    .ok_or_else(|| format!("--port-offset: its value is missing\n{usage}"))?;
                Choice::Offset(n.parse().map_err(|_| {
                    format!("--port-offset {n}: an offset from 0 to 65535\n{usage}")
                })?)
            }
            _ => return Ok(false),
        };
    if ports.replace(choice).is_some() {
        return Err(format!(
            "--port-offset and --free-ports: one of them, once\n{usage}"
        ));
    }
    Ok(true)
}

/// Where a template or system came from, for a listing.
fn from(source: &Source) -> String {
    match source {
        Source::BuiltIn => "built in".into(),
        Source::Home(d) | Source::Path(d) | Source::Release(d) => d.display().to_string(),
    }
}

/// Lists `all`, each by `line`, and an entry that does not read by its
/// error, on standard error; fails when one did not read.
fn list<T>(all: Vec<Result<T, String>>, line: impl Fn(&T) -> String) -> ExitCode {
    let mut failed = false;
    for entry in all {
        match entry {
            Ok(t) => println!("{}", line(&t)),
            Err(e) => {
                eprintln!("{e}");
                failed = true;
            }
        }
    }
    if failed {
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    }
}

/// `ferrite templates`: the hardware templates, one line each, and where
/// each came from (Q7).
pub fn templates(args: &[String]) -> Result<ExitCode, String> {
    if !args.is_empty() {
        return Err(LIST_USAGE.into());
    }
    let all = catalogue::templates(home().as_deref())?;
    Ok(list(all, |t: &Template| {
        let m = &t.manifest;
        format!(
            "{:<14} {}: {} ({})",
            m.name,
            m.title,
            m.description,
            from(&t.source)
        )
    }))
}

/// `ferrite systems` and `ferrite cpc recipes`: the systems, one line
/// each, the release each needs, and where each came from (Q7); `ferrite
/// systems fetch <system>`: its release fetched (Q8).
pub fn systems(args: &[String]) -> Result<ExitCode, String> {
    match args {
        [] => {}
        [fetch, system] if fetch == "fetch" && !system.starts_with("--") => {
            let home = needed_home()?;
            let system = catalogue::system(system, Some(&home))?;
            let downloads = Roots::read(storage::settings().as_deref(), &home)?.downloads(&home);
            fetch_release(&system, &downloads)?;
            return Ok(ExitCode::SUCCESS);
        }
        _ => return Err(LIST_USAGE.into()),
    }
    let all = catalogue::systems(home().as_deref())?;
    Ok(list(all, |s: &System| {
        let m = &s.manifest;
        format!(
            "{:<8} {} {} on {}, image {}: {} ({}, SHA-256 {}), unpacked to {}/; {} files; \
             published by {}{} ({})",
            m.system,
            m.title,
            m.version,
            m.template,
            m.image,
            m.page,
            m.archive,
            m.archive_sha256,
            m.unpacks_to,
            m.files.len(),
            m.publisher,
            match (fetch::host(s), m.archive_size) {
                (Some(host), Some(size)) =>
                    format!("; to fetch: {} MiB from {host}", size.div_ceil(1 << 20)),
                _ => String::new(),
            },
            from(&s.source)
        )
    }))
}

/// Fetches the release of `system` into the directory of the downloads,
/// its progress on standard error, on a terminal at least every
/// [`SHOWN`] while anything comes.
fn fetch_release(system: &System, downloads: &Path) -> Result<PathBuf, String> {
    let last = Cell::new(Instant::now());
    let terminal = std::io::stderr().is_terminal();
    let out = |m| {
        eprintln!("{m}");
        last.set(Instant::now());
    };
    fetch::fetch(
        system,
        downloads,
        &mut fetch::Caller {
            version: crate::VERSION,
            cancelled: &|| false,
            progress: &mut |done, size| {
                if terminal && done < size && last.get().elapsed() >= SHOWN {
                    out(fetch::progress(system, done, size));
                }
            },
            out: &mut |m| out(m),
        },
    )
    .map_err(|e| e.to_string())
}

/// The longest without a message of a download's progress on a terminal.
const SHOWN: Duration = Duration::from_secs(10);

/// What `ferrite cpc new` and `ferrite image new` do for a release that is
/// needed and not there: fetch it with `--fetch` (`always`), ask on a
/// terminal, where a no ends the command, and elsewhere leave it, which
/// refuses the system with where to get it: nothing is fetched without the
/// user's word, nor where the disk has no room for it and the bases in
/// `bases`.
pub(crate) fn fetch_needed(
    system: &System,
    downloads: &Path,
    bases: &Path,
    always: bool,
) -> Result<Option<PathBuf>, String> {
    let m = &system.manifest;
    if !always {
        let (Some(host), Some(size)) = (fetch::host(system), m.archive_size) else {
            return Ok(None);
        };
        if !std::io::stdin().is_terminal() || !std::io::stderr().is_terminal() {
            return Ok(None);
        }
        place::room_to_fetch(system, downloads, bases)?;
        let ask = format!(
            "The release of {} {} is not here. Fetch {}, {} MiB, from {host}, and unpack {} MiB \
             of it into {}? It is {}'s, under its publisher's terms: {}",
            m.title,
            m.version,
            m.archive,
            size.div_ceil(1 << 20),
            fetch::unpacked(system).div_ceil(1 << 20),
            downloads.display(),
            m.publisher,
            m.page
        );
        if !yes(&ask) {
            return Err("nothing fetched".into());
        }
    } else if fetch::fetchable(system) {
        place::room_to_fetch(system, downloads, bases)?;
    }
    fetch_release(system, downloads).map(Some)
}

/// Asks `question` on the terminal; only a yes is one.
pub(crate) fn yes(question: &str) -> bool {
    let mut err = std::io::stderr().lock();
    let _ = write!(err, "{question} [y/N] ");
    let _ = err.flush();
    let mut line = String::new();
    let _ = std::io::stdin().lock().read_line(&mut line);
    matches!(line.trim(), "y" | "Y" | "yes" | "YES")
}

/// `ferrite cpc new ...`.
fn new(args: &[String]) -> Result<ExitCode, String> {
    let mut name = None;
    let mut system = None;
    let mut template = None;
    let mut release = None;
    let mut dir = None;
    let mut image = None;
    let mut ports = None;
    let mut fetch_it = false;
    let mut standalone = false;
    let mut hardware = crate::hardware::Options::default();
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--from" => system = Some(it.next().ok_or(USAGE)?.clone()),
            "--template" => template = Some(it.next().ok_or(USAGE)?.clone()),
            "--image" => image = Some(it.next().ok_or(USAGE)?.clone()),
            "--dir" => dir = Some(PathBuf::from(it.next().ok_or(USAGE)?)),
            "--fetch" => fetch_it = true,
            "--standalone" => standalone = true,
            s if ports_option(s, &mut it, &mut ports, USAGE)? => {}
            s if hardware.take(s, &mut it)? => {}
            s if s.starts_with("--") => return Err(USAGE.into()),
            _ if name.is_none() => name = Some(a.clone()),
            _ if release.is_none() => release = Some(PathBuf::from(a)),
            _ => return Err(USAGE.into()),
        }
    }
    let Some(name) = name else {
        return Err(USAGE.into());
    };
    if let Some(option) = hardware.given() {
        let other = [
            ("--template", template.is_some()),
            ("--from", system.is_some()),
            ("a release directory", release.is_some()),
        ];
        if let Some((other, _)) = other.iter().find(|(_, given)| *given) {
            return Err(format!(
                "{option} with {other}: the hardware comes from a template, from a system's \
                 template or from the options; a CPC that is there is changed in its files\n{USAGE}"
            ));
        }
    } else if system.is_none() && template.is_none() && release.is_none() {
        return Err(format!(
            "{name}: made of what? --from a system, --template for its hardware alone, or the \
             hardware as options\n{USAGE}"
        ));
    }
    if image.is_some() && system.is_none() && release.is_none() {
        return Err(format!(
            "--image names the image of a system: give the system with --from\n{USAGE}"
        ));
    }
    if standalone && system.is_none() && release.is_none() {
        return Err(format!(
            "--standalone keeps the bases of a system in the CPC directory: give the system with \
             --from\n{USAGE}"
        ));
    }
    if fetch_it && (system.is_none() || release.is_some()) {
        return Err(format!(
            "--fetch gets the release of a system: give the system with --from, and no release \
             directory\n{USAGE}"
        ));
    }
    let home = needed_home()?;
    if hardware.given().is_some() {
        let req = NewRequest {
            name,
            release,
            dir,
            home,
            settings: storage::settings(),
            version: crate::VERSION.into(),
            image,
            ports: ports.unwrap_or_default(),
            standalone,
        };
        let line = format!("ferrite cpc new {}", args.join(" "));
        return crate::hardware::new(&hardware, &req, &line);
    }
    // The system: by --from, or the one a release directory carries.
    let system = match (&system, &release) {
        (Some(arg), _) => Some(catalogue::system(arg, Some(&home))?),
        (None, Some(r)) => Some(catalogue::release_system(r)?.ok_or_else(|| {
            format!(
                "{}: no {}; name the system with --from, or a template alone with --template",
                r.display(),
                ferrite_system::system::RELEASE_MANIFEST
            )
        })?),
        (None, None) => None,
    };
    // A release directory that carries its system is the release.
    if let (None, Some(Source::Release(d))) = (&release, system.as_ref().map(|s| &s.source)) {
        release = Some(d.clone());
    }
    let template = match (&template, &system) {
        (Some(arg), _) => catalogue::template(arg, Some(&home))?,
        (None, Some(s)) => catalogue::template(&s.manifest.template, Some(&home))?,
        (None, None) => return Err(USAGE.into()),
    };
    let req = NewRequest {
        name,
        release,
        dir,
        home,
        settings: storage::settings(),
        version: crate::VERSION.into(),
        image,
        ports: ports.unwrap_or_default(),
        standalone,
    };
    new_cpc(
        &template,
        system.as_ref(),
        &req,
        &mut |system, downloads, bases| fetch_needed(system, downloads, bases, fetch_it),
        &mut |m| eprintln!("{m}"),
    )?;
    Ok(ExitCode::SUCCESS)
}

/// `ferrite cpc check <name|cpc-directory>` (D246 Part 2): the bases of
/// the CPC's drives hashed in full against the records of `ferrite cpc
/// new`, whatever their stamps say, each stamp taken anew (FE0836W where
/// it cannot be written); a directory
/// that is there is taken as the CPC directory, a name otherwise, in
/// `$FERRITE_HOME/cpcs/`. FE0826I for each base as placed, or not checked
/// as no record names it, FE0819E for each found changed or that could
/// not be checked, then FE0837I; a failure when one is not right.
fn check(args: &[String]) -> Result<ExitCode, String> {
    let [arg] = args else {
        return Err(USAGE.into());
    };
    if arg.starts_with("--") {
        return Err(USAGE.into());
    }
    let dir = CpcDirectory::open(&cpc_dir(arg)?)?;
    let checked = stamp::check_cpc(&dir, true, &|| false, &mut |m| eprintln!("{m}"))?;
    let mut right = 0;
    let mut wrong = 0;
    let mut unrecorded = 0;
    for c in &checked {
        eprintln!("{}", c.message());
        match c.result {
            Ok(Verified::NotRecorded) => unrecorded += 1,
            _ if c.right() => right += 1,
            _ => wrong += 1,
        }
    }
    eprintln!(
        "{}",
        Message::info(
            number::BASES_CHECKED,
            format!(
                "CPC {}: {} base{} of its drives: {right} as placed, {wrong} not, {unrecorded} \
                 not checked as no record names {}",
                dir.cpc.name,
                checked.len(),
                if checked.len() == 1 { "" } else { "s" },
                if unrecorded == 1 { "it" } else { "them" }
            )
        )
    );
    Ok(if wrong == 0 {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    })
}

/// A CPC directory that `ferrite cpc list` found.
struct Found {
    /// The directory's name, by which a command takes the CPC.
    name: String,
    /// `cpc.toml`'s `name` and `model`.
    cpc: (String, String),
    dir: PathBuf,
}

/// The CPC directories in `dir`, by name: each directory with a `cpc.toml`
/// but those whose names begin with a dot, as one that is being written
/// has. An error is of a `cpc.toml` that cannot be read, and in the
/// `library` of a directory too: elsewhere nobody knows it to be a CPC's.
/// A `dir` that is not there has none.
fn cpcs_in(dir: &Path, library: bool) -> Vec<Result<Found, String>> {
    use std::io::ErrorKind::{NotADirectory, NotFound};
    let told = |p: &Path, e: std::io::Error| format!("{}: {e}", p.display());
    let entries = match std::fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(e) if e.kind() == NotFound => return Vec::new(),
        Err(e) => return vec![Err(told(dir, e))],
    };
    let mut dirs = Vec::new();
    let mut all = Vec::new();
    for entry in entries {
        let path = match entry {
            Ok(e) if e.file_name().to_string_lossy().starts_with('.') => continue,
            Ok(e) => e.path(),
            Err(e) => {
                all.push(Err(told(dir, e)));
                continue;
            }
        };
        match std::fs::metadata(path.join("cpc.toml")) {
            Ok(m) if m.is_file() => dirs.push(path),
            Ok(_) => {}
            // No CPC directory, or a file.
            Err(e) if matches!(e.kind(), NotFound | NotADirectory) => {}
            Err(e) if library => all.push(Err(told(&path, e))),
            Err(_) => {}
        }
    }
    dirs.sort();
    all.extend(dirs.into_iter().map(|dir| {
        let file = dir.join("cpc.toml");
        let cpc: ferrite_se::config::Cpc = std::fs::read_to_string(&file)
            .map_err(|e| e.to_string())
            .and_then(|text| ferrite_se::config::from_toml(&text))
            .map_err(|e| format!("{}: {e}", file.display()))?;
        Ok(Found {
            name: dir
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default(),
            cpc: (cpc.name, cpc.model),
            dir,
        })
    }));
    all
}

/// `ferrite cpc list`: the CPCs of `$FERRITE_HOME/cpcs/`, then the CPC
/// directories in the current directory, one line each: the name by which
/// a command takes it, its model and its directory. `cpc.toml`'s `name` is
/// told where it is another one than in another case.
fn cpcs(args: &[String]) -> Result<ExitCode, String> {
    if !args.is_empty() {
        return Err(USAGE.into());
    }
    let here = std::env::current_dir().map_err(|e| format!("the current directory: {e}"))?;
    let library = home().map(|h| h.join("cpcs"));
    let mut all = (library.as_deref())
        .map(|l| cpcs_in(l, true))
        .unwrap_or_default();
    let real = |p: &Path| std::fs::canonicalize(p).ok();
    if library.as_deref().and_then(real) != real(&here) {
        all.extend(cpcs_in(&here, false));
    }
    if all.is_empty() {
        eprintln!(
            "no CPC {}here; `ferrite cpc new` and `ferrite import hercules` make one",
            library.map_or(String::new(), |l| format!("in {} or ", l.display()))
        );
    }
    let width = |of: fn(&Found) -> &str| {
        let found = all.iter().flatten();
        found.map(|f| of(f).chars().count()).max().unwrap_or(0)
    };
    let (names, models) = (width(|f| &f.name), width(|f| &f.cpc.1).max(1));
    Ok(list(all, |f| {
        let (name, model) = &f.cpc;
        let model = if model.is_empty() { "-" } else { model };
        let mut line = format!("{:<names$}  {model:<models$}  {}", f.name, f.dir.display());
        if !name.eq_ignore_ascii_case(&f.name) {
            line.push_str(&format!(" (CPC {name})"));
        }
        line
    }))
}

/// `ferrite cpc new ...`, `ferrite cpc list`, `ferrite cpc check ...` and
/// `ferrite cpc recipes`; `None` for the CPC process's `ferrite cpc <name|cpc-directory>`.
pub fn command(args: &[String]) -> Option<Result<ExitCode, String>> {
    match args.first().map(String::as_str) {
        Some("new") => Some(new(&args[1..])),
        Some("list") => Some(cpcs(&args[1..])),
        Some("check") => Some(check(&args[1..])),
        Some("recipes") if args.len() == 1 => Some(systems(&[])),
        Some("recipes") => Some(Err(USAGE.into())),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_commands() {
        let s = |v: &[&str]| v.iter().map(|a| (*a).to_string()).collect::<Vec<_>>();
        assert!(command(&s(&["MVSCE"])).is_none());
        assert!(command(&s(&["./new"])).is_none());
        assert!(command(&s(&["./list"])).is_none());
        assert_eq!(command(&s(&["list", "x"])).unwrap().unwrap_err(), USAGE);
        assert_eq!(command(&s(&["recipes", "x"])).unwrap().unwrap_err(), USAGE);
        assert_eq!(command(&s(&["new"])).unwrap().unwrap_err(), USAGE);
        // The three ways to say what the CPC is made of.
        let e = command(&s(&["new", "A"])).unwrap().unwrap_err();
        assert!(e.starts_with("A: made of what? --from a system"), "{e}");
        assert_eq!(command(&s(&["check"])).unwrap().unwrap_err(), USAGE);
        assert_eq!(
            command(&s(&["check", "A", "B"])).unwrap().unwrap_err(),
            USAGE
        );
        let e = command(&s(&["check", "no such"])).unwrap().unwrap_err();
        assert!(e.contains("a CPC's name is"), "{e}");
        assert_eq!(
            // An option of no command (put together, so that the reference
            // test does not take it for one).
            command(&s(&["new", "A", &["-", "-x"].concat()]))
                .unwrap()
                .unwrap_err(),
            USAGE
        );
        assert_eq!(templates(&s(&["x"])).unwrap_err(), LIST_USAGE);
        assert_eq!(systems(&s(&["x"])).unwrap_err(), LIST_USAGE);
        let e = command(&s(&["new", "A", "--from", "nosuch"]))
            .unwrap()
            .unwrap_err();
        assert!(e.contains("--from nosuch: no such system"), "{e}");
        assert!(e.contains("mvsce"), "{e}");
        let e = command(&s(&["new", "A", "--template", "nosuch"]))
            .unwrap()
            .unwrap_err();
        assert!(e.contains("--template nosuch: no such template"), "{e}");
        assert!(e.contains("3033-tk5"), "{e}");
        // A release directory without its system.
        let d = std::env::temp_dir().join(format!("ferrite-systems-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let e = command(&s(&["new", "A", &d.to_string_lossy()]))
            .unwrap()
            .unwrap_err();
        assert!(e.contains("no ferrite-system.toml"), "{e}");
        let _ = std::fs::remove_dir_all(&d);
    }
}
