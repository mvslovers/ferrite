//! `ferrite import hercules <configuration> [<directory>]`: a
//! CPC directory from a Hercules configuration, so that a system made
//! for Hercules runs on Ferrite without a test bed made by hand.
//!
//! The configuration is read as Hercules' user documentation describes
//! it ([`hercules`]), its statements are mapped to what Ferrite has
//! ([`map`]), and the directory gets `cpc.toml`, `emio.toml`,
//! `iocds/A0.iocp` ([`iocp`]) and the profiles: `profiles/load/default.toml`
//! with a load device (`--load`, or an IPL of the run-command file of
//! `--rc`), and `profiles/reset/default.toml`, which loads at power-on only
//! with `--load-at-power-on` or that IPL: otherwise `ferrite run` waits for
//! the operator's `load`, as Hercules waits for `ipl` (D153).
//! What is not mapped is told, a message each with the file and line of
//! the statement (FE0602W to FE0609I, `docs/messages.md`): first what is
//! for information, then the warnings. The last message, FE0601I, says
//! that the import succeeded, how many warnings there are of each number,
//! and what to do next; a failure is FE0001E.
//!
//! The volumes, tapes and decks stay where they are: `emio.toml` names
//! them by their absolute paths, and `ferrite run` uses the volumes as
//! Hercules does. Print and punch files go to `printers/` and
//! `punchcards/` of the CPC directory. The directory is written whole or
//! not at all by the SE's writer of a new CPC directory
//! ([`ferrite_se::create`], D234 N1), which checks the files as `ferrite
//! run` reads them, without opening a volume, and builds the IOCDS: a
//! file it refuses, or a warning of the IOCP, is an error of the import.

pub mod hercules;
pub mod iocp;
pub mod map;

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use ferrite_system::ports::{self, Choice};

use crate::message::{Message, Severity, number};
use crate::systems::{cpc_dir, needed_home, ports_option};
use map::{Cpc, Kind, Table, Value};

/// The usage of `ferrite import`.
pub const USAGE: &str = "\
usage: ferrite import hercules <configuration> [<directory>] [--load <device>]
                               [--load-at-power-on] [--rc <file>]
                               [--name <name>] [--base <directory>]
                               [--port-offset <n> | --free-ports]";

/// The message of a note's kind.
fn message(kind: Kind) -> (u16, Severity) {
    match kind {
        Kind::NotMapped => (number::IMPORT_NOT_MAPPED, Severity::Warning),
        Kind::NoEffect => (number::IMPORT_NO_EFFECT, Severity::Info),
        Kind::NotModelled => (number::IMPORT_NOT_MODELLED, Severity::Warning),
        Kind::NoHostSide => (number::IMPORT_NO_HOST_SIDE, Severity::Warning),
        Kind::Changed => (number::IMPORT_CHANGED, Severity::Warning),
        Kind::PortTaken => (number::IMPORT_PORT_TAKEN, Severity::Warning),
        Kind::NoFile => (number::IMPORT_NO_FILE, Severity::Warning),
        Kind::Choice => (number::IMPORT_CHOICE, Severity::Info),
    }
}

/// What the warnings of a number tell of, for the last message.
fn warned_of(n: u16) -> &'static str {
    match n {
        number::IMPORT_NOT_MAPPED => "statements or options not taken over",
        number::IMPORT_NOT_MODELLED => "devices that Ferrite does not model",
        number::IMPORT_NO_HOST_SIDE => "devices left without their host side",
        number::IMPORT_CHANGED => "taken over with a change",
        number::IMPORT_PORT_TAKEN => "ports that are taken",
        number::IMPORT_NO_FILE => "files or directories missing or not usable",
        number::PORT_HELD => "ports that another CPC, program or partner has to do with",
        _ => "see there",
    }
}

/// How the CPC directory `dir`, which is there, is named to `ferrite run`:
/// the CPC's name alone where that finds it, else the path as given; in
/// quotation marks where a shell would take it apart.
fn run_as(dir: &Path) -> String {
    let same = |other: &Path| {
        std::fs::canonicalize(other).is_ok_and(|o| std::fs::canonicalize(dir).is_ok_and(|d| d == o))
    };
    let arg = dir
        .file_name()
        .and_then(|n| n.to_str())
        .filter(|n| cpc_dir(n).is_ok_and(|found| same(&found)))
        .map_or_else(|| dir.display().to_string(), String::from);
    shell_word(&arg, cfg!(windows))
}

/// `arg` as one word of a command for the shell of a Windows host, or of a
/// Unix one: in quotation marks where the shell would take it apart.
fn shell_word(arg: &str, windows: bool) -> String {
    let plain = |c: char| c.is_alphanumeric() || "/:._-+,@".contains(c) || windows && c == '\\';
    if arg.chars().all(plain) {
        arg.to_string()
    } else if windows {
        // Windows knows only U+0022, written so as the test `reference`
        // pairs the quotation marks of this file. A backslash before the
        // closing one would make it a part of the word; a directory's name
        // needs none at its end.
        format!("\u{22}{}\u{22}", arg.trim_end_matches('\\'))
    } else {
        // Between these a Unix shell takes every other character as it is.
        format!("'{}'", arg.replace('\'', r"'\''"))
    }
}

/// The last message of an import that wrote its CPC directory: that it
/// succeeded, what the messages before it were, and the next step, with
/// `run` the CPC as `ferrite run` takes it.
fn ending(cpc: &Cpc, directory: &Path, run: &str, messages: &[Message]) -> Message {
    let mut warnings: BTreeMap<u16, usize> = BTreeMap::new();
    for m in messages.iter().filter(|m| m.severity >= Severity::Warning) {
        *warnings.entry(m.number).or_default() += 1;
    }
    let count = warnings.values().sum::<usize>();
    let information = messages.len() - count;
    let with = match count {
        0 => "without warnings".to_string(),
        1 => "with 1 warning to look at".to_string(),
        n => format!("with {n} warnings to look at"),
    };
    let attached = cpc.devices.values().filter(|d| d.backend.is_some()).count();
    let mut text = format!(
        "the import succeeded, {with}: CPC {} is in {}\n\
         {} in the IOCP, {attached} of them with their host side in emio.toml; \
         relative paths from {}",
        cpc.name,
        directory.display(),
        match cpc.devices.len() {
            1 => "1 device".to_string(),
            n => format!("{n} devices"),
        },
        cpc.base.display()
    );
    if count > 0 {
        text.push_str("\nthe warnings, right above this message:");
        for (n, of) in &warnings {
            let _ = write!(text, "\n  {of} x FE{n:04}W: {}", warned_of(*n));
        }
    }
    if information > 0 {
        let _ = write!(
            text,
            "\nfor information only: {information} (their numbers end in I)"
        );
    }
    // What can keep the CPC from starting, or its system from coming up.
    let mut first: Vec<String> = [
        number::IMPORT_PORT_TAKEN,
        number::IMPORT_NO_FILE,
        number::PORT_HELD,
    ]
    .iter()
    .filter(|n| warnings.contains_key(n))
    .map(|n| format!("see to what FE{n:04}W tells"))
    .collect();
    let load = match cpc.load {
        Some(n) if cpc.load_fails => {
            first.push(format!(
                "put right the device to load from, {n:03X} (FE{:04}W)",
                number::IMPORT_CHANGED
            ));
            cpc.load_at_power_on
        }
        Some(_) => cpc.load_at_power_on,
        None => {
            // A device that the configuration has, as the example: a disk
            // with its image, else one whose image is to be put right, else
            // a tape drive or a card reader. The load is from channel set 0.
            let example = cpc
                .devices
                .values()
                .filter(|d| d.set == 0)
                .filter_map(|d| match d.class {
                    map::Class::Dasd if d.backend.is_some() => Some((0, d.number)),
                    map::Class::Dasd => Some((1, d.number)),
                    map::Class::Tape => Some((2, d.number)),
                    map::Class::Reader => Some((3, d.number)),
                    _ => None,
                })
                .min()
                .map_or(0x150, |(_, number)| number);
            first.push(format!(
                "make the file profiles/load/default.toml in the CPC directory, with a line such \
                 as `address = \"{example:03X}\"` that names the device to load from"
            ));
            false
        }
    };
    text.push_str("\nnext: ");
    for step in &first {
        let _ = write!(text, "{step}; ");
    }
    if !first.is_empty() {
        text.push_str("then ");
    }
    let _ = write!(text, "`ferrite run {run}`");
    text.push_str(if load {
        ", which loads the system"
    } else {
        ", and `load` at its prompt"
    });
    Message::info(number::IMPORTED, text)
}

/// A path for messages: relative to `base` when it is below it.
fn shown(path: &Path, base: &Path) -> String {
    path.strip_prefix(base)
        .map(|p| p.display().to_string())
        .unwrap_or_else(|_| path.display().to_string())
}

/// The messages of the notes.
pub fn messages(cpc: &Cpc) -> Vec<Message> {
    cpc.notes
        .iter()
        .map(|n| {
            let (number, severity) = message(n.kind);
            let text = match &n.origin {
                Some(o) if n.statement.is_empty() => {
                    format!("{}:{}: {}", shown(&o.file, &cpc.base), o.line, n.text)
                }
                Some(o) => format!(
                    "{}:{}: {}\n{}",
                    shown(&o.file, &cpc.base),
                    o.line,
                    n.statement,
                    n.text
                ),
                None => n.text.clone(),
            };
            Message::new(number, severity, text)
        })
        .collect()
}

/// A TOML basic string.
fn quoted(s: &str) -> String {
    let mut out = String::from("\"");
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\t' => out.push_str("\\t"),
            c if c.is_control() => {
                let _ = write!(out, "\\u{:04X}", c as u32);
            }
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// A value in TOML.
fn toml(v: &Value) -> String {
    match v {
        Value::Str(s) => quoted(s),
        Value::Int(n) => n.to_string(),
        Value::Bool(b) => b.to_string(),
        Value::Strs(l) => format!(
            "[{}]",
            l.iter().map(|s| quoted(s)).collect::<Vec<_>>().join(", ")
        ),
    }
}

/// A comment line of TOML: its text without control characters.
fn comment(text: &str) -> String {
    let clean: String = text
        .chars()
        .map(|c| if c.is_control() && c != '\t' { ' ' } else { c })
        .collect();
    format!("# {clean}").trim_end().to_string()
}

/// The keys of a table, each a line; commented out with `prefix`.
fn table(out: &mut String, header: &str, t: &Table, prefix: &str) {
    let _ = writeln!(out, "{prefix}{header}");
    for (k, v) in t {
        let _ = writeln!(out, "{prefix}{k} = {}", toml(v));
    }
}

/// The files of the CPC directory: name and text.
pub fn files(
    cpc: &Cpc,
    units: &[iocp::ControlUnit],
    configuration: &Path,
) -> Vec<(String, String)> {
    let from = configuration.display().to_string();
    let header = vec![
        format!("{}, imported by ferrite import hercules from", cpc.name),
        from.clone(),
    ];
    let mut out = vec![(
        "iocds/A0.iocp".to_string(),
        iocp::source(cpc, units, &header),
    )];

    // cpc.toml
    let mut c = String::new();
    let _ = writeln!(
        c,
        "# {}, imported by ferrite import hercules from",
        cpc.name
    );
    let _ = writeln!(c, "{}", comment(&from));
    let _ = writeln!(c, "name = {}", quoted(&cpc.name));
    if let Some(m) = &cpc.model {
        let _ = writeln!(c, "model = {}", quoted(m));
    }
    let _ = writeln!(c, "storage = {}", cpc.storage);
    let _ = writeln!(c, "cpus = {}", cpc.cpus);
    let _ = writeln!(c, "cpu_id = {}", quoted(&cpc.cpu_id));
    if !cpc.facilities.is_empty() {
        let _ = writeln!(
            c,
            "facilities = {}",
            toml(&Value::Strs(cpc.facilities.clone()))
        );
    }
    let _ = writeln!(c, "\n[tn3270]");
    let _ = writeln!(c, "port = {}", cpc.tn3270.0.unwrap_or(3270));
    let _ = writeln!(
        c,
        "bind = {}",
        quoted(cpc.tn3270.1.as_deref().unwrap_or("localhost"))
    );
    if cpc.shell {
        let _ = writeln!(c, "\n[diag8]\nshell = true");
    }
    // SHRDPORT: the device server (D135), on this host only, as every
    // listener of the import.
    if let Some(port) = cpc.device_server {
        let _ = writeln!(c, "\n[device-server]\nport = {port}\nbind = \"127.0.0.1\"");
    }
    for u in units {
        let mut t: Table = Vec::new();
        // Every 3274 a D unit, its model written so that the user sees
        // where to make it a B unit (D150 B).
        if u.unit == "3274" {
            t.push(("model", Value::Str("41D".into())));
        }
        if !u.features.is_empty() {
            t.push((
                "features",
                Value::Strs(u.features.iter().map(|f| f.to_string()).collect()),
            ));
        }
        if !t.is_empty() {
            c.push('\n');
            table(
                &mut c,
                &format!("[control-unit.\"{:03X}\"]", u.number),
                &t,
                "",
            );
        }
    }
    for d in cpc.devices.values().filter(|d| !d.hardware.is_empty()) {
        c.push('\n');
        table(
            &mut c,
            &format!("[device.\"{:03X}\"]", d.number),
            &d.hardware,
            "",
        );
    }
    out.push(("cpc.toml".to_string(), c));

    // emio.toml
    let mut e = String::new();
    let _ = writeln!(
        e,
        "# The host side of {}'s devices, imported from",
        cpc.name
    );
    let _ = writeln!(e, "{}", comment(&from));
    let _ = writeln!(
        e,
        "{}",
        comment(&format!(
            "Relative paths of the configuration are from {}.",
            cpc.base.display()
        ))
    );
    let mut last = None;
    for d in cpc.devices.values() {
        if d.backend.is_none() && d.withheld.is_none() {
            continue;
        }
        e.push('\n');
        if last.as_ref() != Some(&d.origin) {
            let _ = writeln!(
                e,
                "{}",
                comment(&format!(
                    "{}:{}: {}",
                    shown(&d.origin.file, &cpc.base),
                    d.origin.line,
                    d.statement
                ))
            );
            last = Some(d.origin.clone());
        }
        let header = format!("[device.\"{:03X}\"]", d.number);
        match (&d.backend, &d.withheld) {
            (Some(t), _) => table(&mut e, &header, t, ""),
            (None, Some(t)) => {
                let _ = writeln!(
                    e,
                    "{}",
                    comment("Not attached (see the import's messages); the entry it would have:")
                );
                table(&mut e, &header, t, "# ");
            }
            (None, None) => {}
        }
    }
    for n in &cpc.networks {
        let _ = write!(
            e,
            "\n[network.{}]\nguest = {}\nhost = {}\n",
            n.name,
            quoted(&n.guest),
            quoted(&n.host)
        );
    }
    out.push(("emio.toml".to_string(), e));

    let reset = match cpc.load {
        Some(n) => {
            let clear = if cpc.load_clear { "clear = true\n" } else { "" };
            out.push((
                "profiles/load/default.toml".to_string(),
                format!("address = \"{n:03X}\"\n{clear}"),
            ));
            if cpc.load_at_power_on {
                "# The load at power-on (ferrite import hercules --load-at-power-on,\n\
                 # or an IPL of the run-command file), by profiles/load/default.toml.\n\
                 load = true\n"
            } else {
                "# No load at power-on: ferrite run waits for the operator's `load`\n\
                 # (profiles/load/default.toml), as Hercules waits for `ipl`.\n\
                 load = false\n"
            }
        }
        None => {
            "# No IPL address was given (ferrite import hercules --load): the\n\
             # operator's `load` needs a load profile in profiles/load/.\n\
             load = false\n"
        }
    };
    out.push(("profiles/reset/default.toml".to_string(), reset.to_string()));
    out
}

/// The options of `ferrite import hercules`.
struct Arguments {
    configuration: PathBuf,
    directory: PathBuf,
    options: map::Options,
    /// How the ports are taken, where the user said (D251 Q8).
    ports: Option<Choice>,
}

fn arguments(args: &[String]) -> Result<Arguments, String> {
    let mut positional = Vec::new();
    let (mut load, mut name, mut base, mut rc) = (None, None, None, None);
    let mut load_at_power_on = false;
    let mut ports = None;
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--load" => load = Some(it.next().ok_or(USAGE)?.clone()),
            "--load-at-power-on" => load_at_power_on = true,
            "--rc" => rc = Some(PathBuf::from(it.next().ok_or(USAGE)?)),
            "--name" => name = Some(it.next().ok_or(USAGE)?.clone()),
            "--base" => base = Some(PathBuf::from(it.next().ok_or(USAGE)?)),
            o if ports_option(o, &mut it, &mut ports, USAGE)? => {}
            o if o.starts_with("--") => return Err(USAGE.into()),
            _ => positional.push(a.clone()),
        }
    }
    let (configuration, directory) = match positional.as_slice() {
        [c] => {
            let stem = Path::new(c)
                .file_stem()
                .map(|s| s.to_string_lossy().to_string())
                .unwrap_or_else(|| "hercules".into());
            (PathBuf::from(c), PathBuf::from(stem))
        }
        [c, d] => (PathBuf::from(c), PathBuf::from(d)),
        _ => return Err(USAGE.into()),
    };
    let name = name.unwrap_or_else(|| {
        let n: String = directory
            .file_name()
            .map(|s| s.to_string_lossy().to_ascii_uppercase())
            .unwrap_or_default()
            .chars()
            .filter(char::is_ascii_alphanumeric)
            .collect();
        if n.is_empty() { "HERCULES".into() } else { n }
    });
    Ok(Arguments {
        configuration,
        directory,
        options: map::Options {
            base,
            name,
            load,
            load_at_power_on,
            rc,
            // Ports that are to move are looked at where they move to.
            try_ports: ports.is_none(),
        },
        ports,
    })
}

/// `ferrite import hercules`: exit code 0 without warnings, 4 with them.
/// An error after the arguments says that nothing was imported.
fn hercules(args: &[String]) -> Result<ExitCode, String> {
    let a = arguments(args)?;
    import(&a).map_err(|e| format!("the import failed, and no CPC was written: {e}"))
}

/// The import itself; an error has written no CPC directory.
fn import(a: &Arguments) -> Result<ExitCode, String> {
    if !a.configuration.is_file() {
        return Err(format!("{}: no such file", a.configuration.display()));
    }
    if let Some(rc) = a.options.rc.as_ref().filter(|rc| !rc.is_file()) {
        return Err(format!("--rc {}: no such file", rc.display()));
    }
    let not_empty = || {
        format!(
            "{}: the directory is not empty; the import writes a new CPC directory",
            a.directory.display()
        )
    };
    let nonempty = std::fs::read_dir(&a.directory).is_ok_and(|mut d| d.next().is_some());
    if nonempty {
        return Err(not_empty());
    }
    // What is written from it, into emio.toml too, as a person writes it.
    let configuration = std::fs::canonicalize(&a.configuration)
        .map(|p| ferrite_se::config::plain(&p))
        .map_err(|e| format!("{}: {e}", a.configuration.display()))?;
    let env = |name: &str| std::env::var(name).ok();
    let mut cpc = map::import(&configuration, &a.options, &env);
    iocp::add_reader(&mut cpc, &configuration)?;
    let units = iocp::control_units(&cpc)?;
    let mut files = files(&cpc, &units, &configuration);
    let mut messages = messages(&cpc);
    if let Some(choice) = a.ports {
        let home = needed_home()?;
        messages.extend(ports::apply(
            &mut files,
            choice,
            &cpc.name,
            &home,
            &a.directory,
        )?);
    }
    // The warnings last, next to the end; each part in its order.
    messages.sort_by_key(|m| m.severity >= Severity::Warning);
    for m in &messages {
        println!("{m}");
    }
    let directories: Vec<String> = cpc.output_directories().into_iter().collect();
    ferrite_se::create::create(
        &a.directory,
        &files,
        &directories,
        ferrite_se::create::Warnings::Refuse,
        crate::VERSION,
        ferrite_se::iocds::now(),
    )
    .map_err(|e| match e {
        ferrite_se::create::Refused::Exists => not_empty(),
        e => format!(
            "{}: the files are not accepted, an error of the import: {e}",
            a.directory.display()
        ),
    })?;
    println!(
        "{}",
        ending(&cpc, &a.directory, &run_as(&a.directory), &messages)
    );
    Ok(
        if messages.iter().any(|m| m.severity >= Severity::Warning) {
            ExitCode::from(4)
        } else {
            ExitCode::SUCCESS
        },
    )
}

/// `ferrite import ...`.
pub fn command(args: &[String]) -> Result<ExitCode, String> {
    match args.first().map(String::as_str) {
        Some("hercules") => hercules(&args[1..]),
        _ => Err(USAGE.into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_path_is_one_word_of_the_shell() {
        for (arg, windows, word) in [
            (r"C:\cpcs\TK5\", true, r"C:\cpcs\TK5\"),
            (r"C:\my cpcs\TK5", true, r#""C:\my cpcs\TK5""#),
            (r"C:\my cpcs\TK5\", true, r#""C:\my cpcs\TK5""#),
            ("C:/my cpcs/TK5/", true, r#""C:/my cpcs/TK5/""#),
            ("/my cpcs/TK5/", false, "'/my cpcs/TK5/'"),
            (r"/cpcs/a\", false, r"'/cpcs/a\'"),
            ("/it's", false, r"'/it'\''s'"),
        ] {
            assert_eq!(shell_word(arg, windows), word, "{arg}");
        }
    }

    #[test]
    fn toml_strings_and_values() {
        assert_eq!(quoted("a\"b\\c\td"), "\"a\\\"b\\\\c\\td\"");
        assert_eq!(quoted("\u{1}"), "\"\\u0001\"");
        assert_eq!(
            toml(&Value::Strs(vec!["DF".into(), "88".into()])),
            "[\"DF\", \"88\"]"
        );
        assert_eq!(comment("a\u{7}b\tc "), "# a b\tc");
    }

    #[test]
    fn the_profiles() {
        // D153 Q1: a load device gives the load profile; the reset profile
        // loads at power-on only when asked.
        let profile = |cpc: &Cpc, name: &str| {
            files(cpc, &[], Path::new("h.cnf"))
                .into_iter()
                .find(|(n, _)| n == name)
                .map(|(_, t)| t)
        };
        let mut cpc = Cpc {
            name: "T".into(),
            ..Cpc::default()
        };
        assert!(profile(&cpc, "profiles/load/default.toml").is_none());
        let reset = profile(&cpc, "profiles/reset/default.toml").unwrap();
        assert!(reset.ends_with("load = false\n"), "{reset}");
        cpc.load = Some(0x390);
        assert_eq!(
            profile(&cpc, "profiles/load/default.toml").as_deref(),
            Some("address = \"390\"\n")
        );
        let reset = profile(&cpc, "profiles/reset/default.toml").unwrap();
        assert!(
            reset.ends_with("load = false\n") && reset.contains("waits for the operator's `load`"),
            "{reset}"
        );
        cpc.load_at_power_on = true;
        cpc.load_clear = true;
        assert_eq!(
            profile(&cpc, "profiles/load/default.toml").as_deref(),
            Some("address = \"390\"\nclear = true\n")
        );
        let reset = profile(&cpc, "profiles/reset/default.toml").unwrap();
        assert!(reset.ends_with("load = true\n"), "{reset}");
    }

    #[test]
    fn the_arguments() {
        let s = |v: &[&str]| v.iter().map(|x| x.to_string()).collect::<Vec<_>>();
        let a = arguments(&s(&["conf/tk5.cnf", "--load", "390"])).unwrap();
        assert_eq!(a.directory, PathBuf::from("tk5"));
        assert_eq!(a.options.name, "TK5");
        assert_eq!(a.options.load.as_deref(), Some("390"));
        assert!(!a.options.load_at_power_on && a.options.rc.is_none());
        let a = arguments(&s(&[
            "conf/local.cnf",
            "--rc",
            "conf/mvsce.rc",
            "--load-at-power-on",
        ]))
        .unwrap();
        assert!(a.options.load_at_power_on);
        assert_eq!(a.options.rc, Some(PathBuf::from("conf/mvsce.rc")));
        assert!(arguments(&s(&["x", "--rc"])).is_err());
        let a = arguments(&s(&[
            "x.conf",
            "out/vm-370",
            "--name",
            "VM",
            "--base",
            "/b",
        ]))
        .unwrap();
        assert_eq!(a.directory, PathBuf::from("out/vm-370"));
        assert_eq!(a.options.name, "VM");
        assert_eq!(a.options.base, Some(PathBuf::from("/b")));
        assert_eq!(
            arguments(&s(&["x", "out/shadow-jes3"]))
                .unwrap()
                .options
                .name,
            "SHADOWJES3"
        );
        assert!(arguments(&s(&[])).is_err());
        assert!(arguments(&s(&["a", "b", "c"])).is_err());
        // An option it does not know (spelled so that the reference test,
        // which looks for the options in this file, does not see it).
        let unknown = ["-", "-port"].concat();
        assert!(arguments(&s(&["a", &unknown, "1"])).is_err());
    }
}
