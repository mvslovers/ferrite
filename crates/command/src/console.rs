//! The operator's commands of `ferrite run` (D45), one per line until
//! the HMC and SE exist, with the names of the HMC tasks. Paths are
//! relative to the CPC directory. A line that begins with `/` goes to the
//! integrated console. The short forms ([`crate::short`]) are replaced
//! before anything looks at a command by its name.
//!
//! A program gives them by DIAGNOSE X'008' (D71; [`Origin::Program`]):
//! the commands that control the machine ([`MACHINE_CONTROL`]) are
//! refused, as Hercules refuses its own through DIAGNOSE 8 (its NODIAG8
//! group), and a path must be relative and stay inside the CPC directory
//! (FE0310E); a script the program starts may give them.

use std::path::{Component, Path};

use ferrite_control::{LoadFrom, OrderKind, ReplyKind, State};
use ferrite_se::config::{CpcDirectory, LoadProfile};

use crate::message::{Message, number};
use crate::script::Script;
use crate::short;

/// The commands, for `help`.
pub const HELP: &str = "\
/<text>                    type a line at the integrated console (a 3215)
                           and press END; / alone: END without text
cancel                     press CANCEL at the integrated console: the
                           read that waits ends with unit exception
start [cpu]                start the CPU; without an address, the CPUs
                           the operator stopped (else CPU 0)
stop [cpu]                 stop the CPU; without an address, all CPUs
restart [cpu]              PSW restart (CPU 0 without an address)
interrupt [cpu]            the interrupt key: an external interruption
                           (CPU 0 without an address)
checkstop [cpu]            the CPU enters the check-stop state, as by a
                           machine malfunction (CPU 0 without an address);
                           a CPU reset (reset normal) leaves it
load [profile] [clear|normal] [stop] [noscript]
                           load (IPL) by a load profile; clear or normal
                           for this load instead of the profile's type;
                           stop: CPU 0 stops after the PSW is loaded;
                           noscript: without the profile's script
reset normal|clear         system reset, normal or clear
mount <device> <file> [binary] [noeof] | [ro]
                           place a deck in a reader (text, or binary) and
                           press End of File (noeof: more decks follow),
                           or mount a tape (ro: without write ring)
unmount <device>           unload a tape
offload <device>           the disk's usage counts owe an offload on that
                           path, as if a count had reached its width: a
                           simulation, not an operator action of the
                           3830 or 3880; the next Start I/O there meets
                           unit check
fault <device> [clear [PLACE]]
                           list the disk's errors of the medium, or clear
                           them: all, or at a PLACE as below
fault <device> <cyl> <head> ha|<record> count|key|data KIND [times N]
      [at D] [pattern HEX]
fault <device> block <n> id|data KIND [times N] [at D] [pattern HEX]
                           an error of the medium there (record 0 is R0,
                           1 the first after it): KIND correctable,
                           temporary or permanent; times N: it acts N
                           times, else until cleared; at, pattern: a
                           correctable one's first byte and bits in error
status [cpu]               each CPU's state, PSW and rate control, the test
                           indicator, and the steps
compare instruction|store|fetch|any|io ADDR [logical|real|absolute]
      [stop [all]|trace] [cpu N]
                           an address compare: stop the CPU (all: every
                           CPU) when a reference of that type is made at
                           ADDR, or trace it and go on; cpu N: only that
                           CPU's references (io: the CPU it stops)
compare off [N|all]        end the compare N, or all of them
compare                    list the compares, numbered, with their matches
rate step|process [cpu N]  the rate control: step, each start executes one
                           instruction; process, it runs
display storage absolute|real|virtual ADDR[.LEN] [cpu N]
                           storage in hex and EBCDIC (real: the CPU's
                           prefix; virtual: its CR0 and CR1); LEN in
                           hex, 40 without one; also ADDR LEN
da|dr|dv ADDR[.LEN] [cpu N]
                           display storage absolute, real, virtual
display key ADDR[.LEN]     the storage keys of the 2K blocks
display psw|gpr|cr|fpr|prefix|timer|ckc [cpu N]
                           a CPU's register (CPU 0 without an address)
display cpu [N]            all of a CPU, or of each CPU
display trace [N]          the last N entries of the compares' trace (20)
alter storage absolute|real|virtual ADDR HEX [cpu N]
                           store the bytes HEX from ADDR, every CPU
                           stopped (real: the CPU's prefix; virtual:
                           its CR0 and CR1)
aa|ar|av ADDR HEX [cpu N]  alter storage absolute, real, virtual
alter psw|gpr|cr|fpr|prefix|timer|ckc [R] HEX ... [cpu N]
                           a stopped CPU's registers, from register R
                           (0 without): 8 hex digits for each GPR, CR
                           and the prefix, 16 for the PSW, each FPR,
                           the CPU timer and the clock comparator
store status [cpu N]       store a stopped CPU's status at X'D8'-X'1FF'
dump FILE                  all of storage to FILE, the keys to FILE.keys,
                           the CPUs' states to FILE.txt, the compares'
                           trace to FILE.trace
script FILE                run the steps of FILE in the background: commands,
                           /text, pause N, wait TEXT [SECONDS],
                           reply TEXT ANSWER, # comments
sh COMMAND                 a host shell command in the CPC directory, with
                           [diag8] shell = true in cpc.toml
quit [force]               end, closing all media; while a system is up
                           a quit typed asks once, quit force does not

  Short forms: d display, a alter, c compare, s start, h help;
  dk display key, dp psw, dg gpr, dc cr, df fpr. Operands in their
  place: s storage, then a absolute, r real, v virtual; for compare
  i instruction, s store, f fetch, and a absolute, r real, l logical.
  dr 412ac.20 is d s r 412ac.20; c i 201f08, compare instruction.";

/// Who gives a command.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Origin {
    /// The operator, at the console or by a script.
    Operator,
    /// The program, by DIAGNOSE X'008'.
    Program,
}

/// The commands that control the machine, which DIAGNOSE X'008' may not
/// give; `alter` with them, as it needs every CPU stopped; `checkstop`
/// (D118 Q4); `offload`, which makes a disk present a unit check the
/// program did not cause (D197); `fault`, which gives a disk errors of
/// the medium (D199 Q4); `compare` and `rate`, which stop CPUs (D218 Q7).
pub const MACHINE_CONTROL: [&str; 13] = [
    "quit",
    "load",
    "reset",
    "restart",
    "start",
    "stop",
    "interrupt",
    "alter",
    "checkstop",
    "offload",
    "fault",
    "compare",
    "rate",
];

/// The CPC as the commands reach it: by its orders (D224), which
/// `ferrite run` gives through the control interface, and the library's
/// tests on their own thread (`ferrite::inprocess::Direct`).
pub trait Orders {
    /// The number of CPUs.
    fn cpus(&self) -> u16;

    /// Carries out an order: what the CPC replied, or why it refused.
    fn order(&mut self, kind: OrderKind) -> Result<ReplyKind, String>;
}

/// The messages of a reply that carries out an order.
fn messages(what: &str, reply: ReplyKind) -> Result<Vec<Message>, String> {
    match reply {
        ReplyKind::Done { messages, .. } => Ok(messages),
        other => Err(format!("{what}: the CPC replied {other:?}")),
    }
}

/// An order, and the last message of its reply, as the command shows it.
fn ordered(cpc: &mut dyn Orders, what: &str, kind: OrderKind) -> Result<Action, String> {
    Ok(Action::Continue(messages(what, cpc.order(kind)?)?.pop()))
}

/// What to do after a command.
#[derive(Debug, PartialEq, Eq)]
pub enum Action {
    /// Go on; with a message for the operator, if any.
    Continue(Option<Message>),
    /// A system reset (D185 Q6): its message, then the usage counts it
    /// kept (D197, FE0231W). The service element ends the load script
    /// between them.
    Reset {
        /// The reset's message (FE0303I).
        message: Message,
        /// The usage counts kept.
        standing: Vec<Message>,
    },
    /// End `ferrite run`: `quit`, or `quit force`, which asks nothing
    /// while a system is up (D183).
    Quit {
        /// `quit force`.
        force: bool,
    },
    /// Run a script in the background (`script`).
    Script(Script),
    /// Load (D160, D179): the service element ends the load script that
    /// runs, loads ([`load_by`]) and starts the profile's script (D185).
    Load(LoadOrder),
    /// Run a host shell command in the CPC directory (`sh`).
    Shell(String),
}

/// A load the operator asked for (D160, D179, D185): the load profile by
/// name, with the words of `load` applied to it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LoadOrder {
    /// The load profile's name.
    pub name: String,
    /// The profile, with `clear` or `normal` and `stop` for this load.
    pub profile: LoadProfile,
    /// `noscript`: this load runs no script (D185 Q3).
    pub noscript: bool,
}

/// Carries out a load (D160, D179): the load by its profile, and the
/// CPUs the operator stopped, none but CPU 0 after a load and stop; the
/// load's message (FE0302I), and the usage counts its system reset kept
/// (D197, FE0231W).
pub fn load_by(cpc: &mut dyn Orders, order: &LoadOrder) -> Result<(Message, Vec<Message>), String> {
    let profile = &order.profile;
    let from = match (&profile.address, &profile.ldipl) {
        (Some(number), None) => LoadFrom::Device(
            u16::from_str_radix(number, 16)
                .map_err(|_| format!("load profile: address {number:?} is not hexadecimal"))?,
        ),
        (None, Some(control)) => LoadFrom::List(control.clone()),
        _ => return Err("load profile: give either address or ldipl".into()),
    };
    let standing = messages(
        "load",
        cpc.order(OrderKind::Load {
            from,
            clear: profile.clear,
            stop: profile.stop,
        })?,
    )?;
    Ok((
        Message::info(
            number::LOAD,
            format!("load by profile {}{}", order.name, load_how(profile)),
        ),
        standing,
    ))
}

/// The load type a word of `load` names: `clear` (the load-clear key)
/// or `normal` (the load-normal key), D160.
fn load_kind(word: &str) -> Option<bool> {
    if word.eq_ignore_ascii_case("clear") {
        Some(true)
    } else if word.eq_ignore_ascii_case("normal") {
        Some(false)
    } else {
        None
    }
}

/// The words of `load` after the command (D160, D179, D185 Q3): the
/// profile's name, then `clear` or `normal`, `stop` and `noscript` in
/// any order, each once. They are taken from the end, so that a single
/// word is the profile only if it is none of them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct LoadWords<'a> {
    /// The load profile named; `None`: the default.
    profile: Option<&'a str>,
    /// `clear` (true) or `normal` (false) for this load.
    clear: Option<bool>,
    /// `stop`: load and stop.
    stop: bool,
    /// `noscript`: without the profile's script.
    noscript: bool,
}

/// Reads [`LoadWords`] from `args`, the words after `load` of `line`.
fn load_words<'a>(args: &[&'a str], line: &str) -> Result<LoadWords<'a>, String> {
    let (mut clear, mut stop, mut noscript) = (None, false, false);
    let mut words = args;
    while let Some((w, rest)) = words.split_last() {
        let taken = if let Some(k) = load_kind(w) {
            clear.is_none() && clear.replace(k).is_none()
        } else if w.eq_ignore_ascii_case("stop") {
            !std::mem::replace(&mut stop, true)
        } else if w.eq_ignore_ascii_case("noscript") {
            !std::mem::replace(&mut noscript, true)
        } else {
            false
        };
        if !taken {
            break;
        }
        words = rest;
    }
    let profile = match words {
        [] => None,
        [p] => Some(*p),
        [_, w] => {
            return Err(format!(
                "{w:?}: the load type is clear or normal; load also takes stop and noscript"
            ));
        }
        _ => return Err(format!("unknown command {line:?}; help lists the commands")),
    };
    Ok(LoadWords {
        profile,
        clear,
        stop,
        noscript,
    })
}

/// What FE0302I adds to "load by profile X": the load-clear key (D160),
/// and load and stop (D179).
pub fn load_how(profile: &LoadProfile) -> String {
    let mut how = String::new();
    if profile.clear {
        how.push_str(", clear");
    }
    if profile.stop {
        how.push_str(", stopped after the load");
    }
    how
}

/// The state as `status` names it: the CPU's run state, the check-stop
/// indicator (GA22-7000-10 p. 4-2; D118 Q4).
fn status_word(state: State) -> &'static str {
    match state {
        State::Operating | State::Wait | State::DisabledWait => "Operating",
        State::Stopped => "Stopped",
        State::Load => "Load",
        State::CheckStop => "check stop",
    }
}

fn device(text: Option<&str>) -> Result<u16, String> {
    let t = text.ok_or("a device number is missing")?;
    u16::from_str_radix(t, 16)
        .ok()
        .filter(|n| *n <= 0xFFF)
        .ok_or_else(|| format!("{t:?} is not a device number"))
}

/// Carries out a command line of the operator; `default_load` is the
/// load profile given when `ferrite run` was started.
pub fn execute(
    cpc: &mut dyn Orders,
    dir: &CpcDirectory,
    default_load: &str,
    line: &str,
) -> Result<Action, String> {
    execute_as(cpc, dir, default_load, line, Origin::Operator)
}

/// Why the program may not give a command by DIAGNOSE X'008': a command
/// that controls the machine, or a path that is not relative or leaves
/// the CPC directory.
fn refused(command: &str, args: &[&str]) -> Option<String> {
    if MACHINE_CONTROL.contains(&command) {
        return Some(format!(
            "{command} controls the machine: not through DIAGNOSE X'008'; the operator or a script gives it"
        ));
    }
    let path = match (command, args) {
        ("mount", [_, file, ..]) | ("dump" | "script", [file, ..]) => file,
        _ => return None,
    };
    let inside = Path::new(path)
        .components()
        .all(|c| matches!(c, Component::Normal(_) | Component::CurDir));
    (!inside).then(|| {
        format!(
            "{command} {path}: through DIAGNOSE X'008' a path is relative and stays inside the CPC directory"
        )
    })
}

/// Carries out a command line given by `origin`, by the CPC's orders.
pub fn execute_as(
    cpc: &mut dyn Orders,
    dir: &CpcDirectory,
    default_load: &str,
    line: &str,
    origin: Origin,
) -> Result<Action, String> {
    run(cpc, Some(dir), default_load, line, origin)
}

/// What `load`, `script` and `sh` say where no CPC directory is at hand:
/// [`plan`] takes those words itself, so this is never shown.
const NO_DIRECTORY: &str = "this command needs the CPC directory";

/// [`execute_as`], the CPC directory given or not ([`plan`]: not).
fn run(
    cpc: &mut dyn Orders,
    dir: Option<&CpcDirectory>,
    default_load: &str,
    line: &str,
    origin: Origin,
) -> Result<Action, String> {
    let line = line.trim_start();
    if let Some(text) = line.strip_prefix('/') {
        return ordered(
            cpc,
            "/",
            OrderKind::Console {
                text: text.to_string(),
            },
        );
    }
    // In full words from here on, before any check by a command's name.
    let words = short::words(line);
    let Some((command, args)) = words.split_first() else {
        return Ok(Action::Continue(None));
    };
    let lower = command.to_ascii_lowercase();
    if origin == Origin::Program
        && let Some(why) = refused(&lower, args)
    {
        return Ok(Action::Continue(Some(Message::error(number::REFUSED, why))));
    }
    let done = |n: u16, m: &str| Ok(Action::Continue(Some(Message::info(n, m))));
    let cpus = cpc.cpus();
    // A CPU address, in hexadecimal.
    let address = |text: Option<&&str>| -> Result<Option<u16>, String> {
        let Some(t) = text else { return Ok(None) };
        u16::from_str_radix(t, 16)
            .ok()
            .filter(|n| *n < cpus)
            .map(Some)
            .ok_or_else(|| format!("{t:?} is not a CPU address (0 to {:X})", cpus - 1))
    };
    // The CPU orders, as the CPC carries them out (D224).
    match (lower.as_str(), args) {
        ("start", [] | [_]) => {
            let cpu = address(args.first())?;
            ordered(cpc, "start", OrderKind::Start { cpu })
        }
        ("stop", [] | [_]) => {
            let cpu = address(args.first())?;
            ordered(cpc, "stop", OrderKind::Stop { cpu })
        }
        ("restart", [] | [_]) => {
            let cpu = address(args.first())?.unwrap_or(0);
            ordered(cpc, "restart", OrderKind::Restart { cpu })
        }
        // A machine malfunction (D118 Q4).
        ("checkstop", [] | [_]) => {
            let cpu = address(args.first())?.unwrap_or(0);
            ordered(cpc, "checkstop", OrderKind::CheckStop { cpu })
        }
        ("interrupt", [] | [_]) => {
            let cpu = address(args.first())?.unwrap_or(0);
            ordered(cpc, "interrupt", OrderKind::Interrupt { cpu })
        }
        // Load by a load profile; `clear` or `normal` presses the other load
        // key for this one load, whatever the profile says (D160); `stop`
        // makes it a load and stop (D179): the rate control at the
        // instruction-step position for this one load, read before it
        // begins; `noscript` leaves the profile's script out (D185). These
        // words come after the profile, in any order, each once (D185 Q3);
        // they are taken from the end, so that a single word is the
        // profile only if it is none of them, as before.
        ("load", [..]) if args.len() <= 4 => {
            let words = load_words(args, line)?;
            let name = words.profile.unwrap_or(default_load);
            let mut profile = dir.ok_or(NO_DIRECTORY)?.load_profile(name)?;
            if let Some(clear) = words.clear {
                profile.clear = clear;
            }
            profile.stop |= words.stop;
            Ok(Action::Load(LoadOrder {
                name: name.to_string(),
                profile,
                noscript: words.noscript,
            }))
        }
        // System reset, normal or clear (`ferrite::orders::reset`).
        ("reset", [kind @ ("normal" | "clear")]) => {
            let clear = *kind == "clear";
            let mut said = messages("reset", cpc.order(OrderKind::Reset { clear })?)?;
            if said.is_empty() {
                return Err("reset: the CPC replied without its message".into());
            }
            let message = said.remove(0);
            Ok(Action::Reset {
                message,
                standing: said,
            })
        }
        // A deck into a reader, or a tape onto a drive, by the medium the
        // device takes (`ferrite::orders::mount_medium`).
        ("mount", [number, file, rest @ ..]) => {
            let device = device(Some(number))?;
            ordered(
                cpc,
                "mount",
                OrderKind::Mount {
                    device,
                    file: (*file).to_string(),
                    options: rest.iter().map(|o| (*o).to_string()).collect(),
                },
            )
        }
        ("unmount", [number]) => {
            let device = device(Some(number))?;
            ordered(cpc, "unmount", OrderKind::Unmount { device })
        }
        // The usage counts of a disk owe an offload, as if a count had
        // reached its width (D197 Q3): a simulation, not an operator action
        // of the storage control.
        ("offload", [number]) => {
            let device = device(Some(number))?;
            ordered(
                cpc,
                "offload",
                OrderKind::Offload {
                    device,
                    by_number: false,
                },
            )
        }
        // Errors of the medium of a disk (D199 Q4): set, listed, cleared.
        ("fault", [number, rest @ ..]) => {
            let device = device(Some(number))?;
            ordered(
                cpc,
                "fault",
                OrderKind::Fault {
                    device,
                    operands: rest.iter().map(|o| (*o).to_string()).collect(),
                    by_number: false,
                },
            )
        }
        ("status", [] | [_]) => {
            let only = address(args.first())?;
            let (states, steps) = match cpc.order(OrderKind::Status)? {
                ReplyKind::Status { cpus, steps, .. } => (cpus, steps),
                other => return Err(format!("status: the CPC replied {other:?}")),
            };
            let mut lines = Vec::new();
            for s in states.iter().filter(|s| only.is_none_or(|c| c == s.cpu)) {
                let psw: String = s.psw.iter().map(|b| format!("{b:02X}")).collect();
                lines.push(format!(
                    "CPU {:X} {}, PSW {} {}{}",
                    s.cpu,
                    status_word(s.state),
                    &psw[..8],
                    &psw[8..],
                    crate::compare::status(s)
                ));
            }
            lines.push(format!("{steps} steps"));
            done(number::STATUS, &lines.join("; "))
        }
        // The compares' trace (D218 Q7).
        ("display", [trace, rest @ ..]) if trace.eq_ignore_ascii_case("trace") => {
            done(number::DISPLAY, &crate::compare::display_trace(cpc, rest)?)
        }
        // The operator's look into the machine (D63).
        ("display", _) => done(number::DISPLAY, &crate::inspect::display(cpc, args)?),
        // A stopped CPU's registers (D244 Q3).
        ("alter", [set, ..]) if crate::inspect::register_set(set).is_some() => done(
            number::ALTER_REGISTERS,
            &crate::inspect::alter_registers(cpc, args)?,
        ),
        ("alter", _) => done(number::ALTER, &crate::inspect::alter(cpc, args)?),
        ("store", [status, rest @ ..]) if status.eq_ignore_ascii_case("status") => done(
            number::STORE_STATUS,
            &crate::inspect::store_status(cpc, rest)?,
        ),
        ("dump", _) => done(number::DUMP, &crate::inspect::dump(cpc, args)?),
        // Address compare and the rate control (D218 Q6, Q7).
        ("compare", _) => done(number::COMPARE, &crate::compare::compare(cpc, args)?),
        ("rate", _) => done(number::RATE, &crate::compare::rate(cpc, args)?),
        // A script in the background.
        ("script", [file]) => {
            let path = dir.ok_or(NO_DIRECTORY)?.resolve(file);
            let source =
                std::fs::read_to_string(&path).map_err(|e| format!("script {file}: {e}"))?;
            Ok(Action::Script(crate::script::parse(file, &source)?))
        }
        // A host shell command, with [diag8] shell:
        // the rest of the line as it was typed (`sh` has no short form).
        ("sh", [_, ..]) if dir.is_some_and(|d| d.cpc.diag8.shell) => {
            Ok(Action::Shell(line[command.len()..].trim().to_string()))
        }
        ("sh", [_, ..]) => Ok(Action::Continue(Some(Message::error(
            number::SHELL_FAILED,
            "sh is off: [diag8] shell = true in cpc.toml turns it on",
        )))),
        // CANCEL at the integrated console (N73).
        ("cancel", []) => ordered(cpc, "cancel", OrderKind::Cancel),
        ("help", []) => done(number::HELP, HELP),
        ("quit", []) => Ok(Action::Quit { force: false }),
        ("quit", [f]) if f.eq_ignore_ascii_case("force") => Ok(Action::Quit { force: true }),
        _ => Err(format!("unknown command {line:?}; help lists the commands")),
    }
}

/// What a command line orders, without carrying it out (D246): the
/// grammar of [`execute`] for a client of the SE API, `ferritectl do`,
/// which sends each as the operation that names its command
/// (`x-ferrite-command`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Planned {
    /// The one order the command gives the CPC, checked as [`execute`]
    /// checks it, and the command's words, which say what the order does
    /// not: the register set of `display psw`, for one.
    Order {
        /// The order.
        kind: OrderKind,
        /// The command's words, as typed but for the short forms, which
        /// are the full words here.
        words: Vec<String>,
    },
    /// `load [profile] [clear|normal] [stop] [noscript]`: the SE resolves
    /// the profile, so it is named, not read.
    Load {
        /// The load profile; `None`: the default.
        profile: Option<String>,
        /// `clear` (true) or `normal` (false) for this load.
        clear: Option<bool>,
        /// `stop`: load and stop (D179).
        stop: bool,
        /// `noscript`: without the profile's script (D185 Q3).
        noscript: bool,
    },
    /// `script FILE`: the file is the SE's, relative to the CPC directory.
    Script(String),
    /// `quit [force]`: the power-off (D183).
    Quit {
        /// `quit force`.
        force: bool,
    },
}

/// The [`Orders`] of [`plan`]: it keeps the first order and refuses it,
/// so that the command ends there, having sent nothing.
struct Recorder {
    cpus: u16,
    order: Option<OrderKind>,
}

impl Orders for Recorder {
    fn cpus(&self) -> u16 {
        self.cpus
    }

    fn order(&mut self, kind: OrderKind) -> Result<ReplyKind, String> {
        self.order.get_or_insert(kind);
        Err("planned, not sent".into())
    }
}

/// The command line `line` of the operator as [`Planned`], for a CPC of
/// `cpus` CPUs, by the grammar of [`execute`]: the command is parsed and
/// its operands checked as there, up to the one order it gives, which is
/// kept, not sent. `help` and `sh` are not operations of the SE API
/// (D220 Q10: no host shell), and an empty line is no command.
pub fn plan(line: &str, cpus: u16) -> Result<Planned, String> {
    let line = line.trim_start();
    let words = short::words(line);
    let command = words.first().map(|w| w.to_ascii_lowercase());
    let args = words.get(1..).unwrap_or_default();
    match (command.as_deref(), args) {
        (None, _) => return Err("no command".into()),
        (Some("load"), _) if args.len() <= 4 => {
            let w = load_words(args, line)?;
            return Ok(Planned::Load {
                profile: w.profile.map(str::to_owned),
                clear: w.clear,
                stop: w.stop,
                noscript: w.noscript,
            });
        }
        (Some("script"), [file]) => return Ok(Planned::Script((*file).to_owned())),
        (Some("quit"), []) => return Ok(Planned::Quit { force: false }),
        (Some("quit"), [f]) if f.eq_ignore_ascii_case("force") => {
            return Ok(Planned::Quit { force: true });
        }
        (Some("help"), []) => {
            return Err(
                "help is not an operation of the SE API; ferritectl --help, \
                 and docs/reference/commands.md for the commands"
                    .into(),
            );
        }
        (Some("sh"), _) => {
            return Err("sh is not an operation of the SE API: it has no host shell".into());
        }
        _ => {}
    }
    let mut recorder = Recorder { cpus, order: None };
    let result = run(&mut recorder, None, "", line, Origin::Operator);
    match (recorder.order, result) {
        (Some(kind), _) => Ok(Planned::Order {
            kind,
            words: words.iter().map(|w| (*w).to_owned()).collect(),
        }),
        (None, Err(e)) => Err(e),
        (None, Ok(_)) => Err(format!("{line:?} gives no order")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// DIAGNOSE X'008' may not alter storage: alter needs every CPU
    /// stopped, and the program's CPU runs.
    #[test]
    fn the_program_may_not_alter() {
        let why = refused("alter", &["storage", "abs", "0", "00"]).unwrap();
        assert!(why.starts_with("alter controls the machine"), "{why}");
        assert_eq!(refused("display", &["storage", "abs", "0"]), None);
    }

    /// Nor put a CPU into the check-stop state (D118 Q4).
    #[test]
    fn the_program_may_not_check_stop() {
        let why = refused("checkstop", &["1"]).unwrap();
        assert!(why.starts_with("checkstop controls the machine"), "{why}");
    }

    /// Nor make a disk owe an offload, a unit check of the hardware's
    /// (D197).
    #[test]
    fn the_program_may_not_offload() {
        let why = refused("offload", &["190"]).unwrap();
        assert!(why.starts_with("offload controls the machine"), "{why}");
    }

    /// Nor give a disk errors of the medium, nor list or clear them
    /// (D199 Q4).
    #[test]
    fn the_program_may_not_fault() {
        for words in [&["190", "0", "1", "1", "data", "permanent"][..], &["190"]] {
            let why = refused("fault", words).unwrap();
            assert!(why.starts_with("fault controls the machine"), "{why}");
        }
    }

    /// What a line gives: the order, and what the command replies where the
    /// order is not carried out.
    fn given(line: &str, origin: Origin) -> (Option<OrderKind>, Result<Action, String>) {
        let mut cpc = Recorder {
            cpus: 2,
            order: None,
        };
        let reply = run(&mut cpc, None, "", line, origin);
        (cpc.order, reply)
    }

    /// Each short form gives the order and the reply of its long form, to
    /// the operator and to a program (D262).
    #[test]
    fn a_short_form_is_its_long_form() {
        for (command, long) in short::COMMANDS {
            for operands in [
                "",
                "1",
                "psw",
                "s r 412ac.20",
                "0.100",
                "a",
                "201f0.8 cpu 1",
                "54B200 4040c1d900",
                "gpr 1 00000001",
                "i 201f08",
            ] {
                let line = format!("{command} {operands}");
                let full = format!("{} {operands}", long.join(" "));
                // A line that is no command is quoted as typed.
                let as_full = |e: &str| e.replace(&format!("{line:?}"), &format!("{full:?}"));
                for origin in [Origin::Operator, Origin::Program] {
                    let (order, reply) = given(&line, origin);
                    let reply = reply.map_err(|e| as_full(&e));
                    assert_eq!((order, reply), given(&full, origin), "{line}");
                }
                let planned = plan(&line, 2).map_err(|e| as_full(&e));
                assert_eq!(planned, plan(&full, 2), "{line}");
            }
        }
        let storage = |space, address, length, cpu| {
            Some(OrderKind::Display(ferrite_control::Shown::Storage {
                space,
                address,
                length,
                cpu,
            }))
        };
        use ferrite_control::Space;
        for (line, order) in [
            ("da 0.100", storage(Space::Absolute, 0, 0x100, 0)),
            ("dr 412ac.20", storage(Space::Real, 0x412AC, 0x20, 0)),
            ("dv 201f0.8 cpu 1", storage(Space::Virtual, 0x201F0, 8, 1)),
            ("DA A", storage(Space::Absolute, 0xA, 0x40, 0)),
            (
                "display storage a a",
                storage(Space::Absolute, 0xA, 0x40, 0),
            ),
            (
                "ar 54B200 4040c1d900",
                Some(OrderKind::Alter {
                    space: Space::Real,
                    address: 0x54_B200,
                    bytes: vec![0x40, 0x40, 0xC1, 0xD9, 0x00],
                    cpu: 0,
                }),
            ),
            ("s", Some(OrderKind::Start { cpu: None })),
        ] {
            assert_eq!(given(line, Origin::Operator).0, order, "{line}");
        }
        assert_eq!(
            given("h", Origin::Operator).1,
            Ok(Action::Continue(Some(Message::info(number::HELP, HELP))))
        );
    }

    /// No short form is a command's own name, and `help` has each.
    #[test]
    fn a_short_form_is_no_command() {
        // The commands of the dispatch, `("name", ...) =>`.
        let source = include_str!("console.rs");
        let names: Vec<&str> = source
            .lines()
            .take_while(|l| *l != "mod tests {")
            .filter_map(|l| l.strip_prefix("        (\""))
            .filter_map(|l| l.split_once('"').map(|(name, _)| name))
            .collect();
        assert!(names.contains(&"start") && names.contains(&"quit"));
        for (command, _) in short::COMMANDS {
            assert!(!names.contains(&command), "{command}");
            let shown = HELP.split(|c: char| !c.is_ascii_alphanumeric());
            assert!(shown.clone().any(|w| w == command), "{command}");
        }
    }

    /// A program gets round no refusal by a short form: for each command of
    /// [`MACHINE_CONTROL`], each short form that stands for it is refused
    /// with the full command's message, and gives no order.
    #[test]
    fn a_short_form_is_refused_to_the_program() {
        let mut refused = Vec::new();
        for control in MACHINE_CONTROL {
            for (command, long) in short::COMMANDS {
                if long[0] != control {
                    continue;
                }
                refused.push(command);
                for line in [
                    command.to_string(),
                    format!(" {} 0 00", command.to_uppercase()),
                ] {
                    let (order, reply) = given(&line, Origin::Program);
                    assert_eq!(order, None, "{line}");
                    let Ok(Action::Continue(Some(m))) = reply else {
                        panic!("{line}: {reply:?}");
                    };
                    assert_eq!(m.number, number::REFUSED, "{line}");
                    assert!(m.text.starts_with(&format!("{control} controls")), "{m}");
                }
            }
        }
        refused.sort_unstable();
        assert_eq!(refused, ["a", "aa", "ar", "av", "c", "s"]);
        // The others look only, as `display`.
        assert!(given("da 0", Origin::Program).0.is_some());
        assert!(given("dp", Origin::Program).0.is_some());
    }

    /// A line meant for the system, its `/` forgotten, gives no order.
    #[test]
    fn a_forgotten_slash_gives_no_order() {
        for line in [
            "d a,l",
            "d t",
            "d u,dasd,online",
            "c jobname",
            "c u=ibmuser",
            "s jes2",
            "s tso",
            "a 00c,online",
            "h jobname",
        ] {
            let (order, reply) = given(line, Origin::Operator);
            assert_eq!(order, None, "{line}");
            assert!(reply.is_err(), "{line}: {reply:?}");
        }
    }

    /// `ADDR.LEN`, and `ADDR LEN` as before; an empty length and one given
    /// twice are refused with the usage.
    #[test]
    fn the_length_after_a_point() {
        for (point, blank) in [
            ("da 200.10", "da 200 10"),
            ("dv 200.10 cpu 1", "dv 200 10 cpu 1"),
            ("dk 0.800", "dk 0 800"),
        ] {
            let order = given(point, Origin::Operator).0;
            assert!(order.is_some(), "{point}");
            assert_eq!(order, given(blank, Origin::Operator).0, "{point}");
        }
        for operands in ["200.", ".10", ".", "200.10 20", "200. 10", "200 10 20", ""] {
            for (command, usage) in [
                (
                    "dr",
                    "display storage absolute|real|virtual ADDR[.LEN] [cpu N]",
                ),
                ("dk", "display key ADDR[.LEN]"),
            ] {
                let line = format!("{command} {operands}");
                let (order, reply) = given(&line, Origin::Operator);
                assert_eq!((order, reply), (None, Err(usage.into())), "{line}");
            }
        }
        for (line, why) in [
            ("dr 200.1001", "the length is 1 to 1000"),
            ("dr 200.0", "the length is 1 to 1000"),
            ("dr 200.10.8", "length \"10.8\" is not hexadecimal"),
            ("ar 200.2 0000", "address \"200.2\" is not hexadecimal"),
        ] {
            let (order, reply) = given(line, Origin::Operator);
            assert_eq!((order, reply), (None, Err(why.into())), "{line}");
        }
    }

    /// `plan` (D246): each command's one order, checked as `execute`
    /// checks it, and the words that the SE resolves itself.
    #[test]
    fn the_plan_of_each_command() {
        let order = |line: &str| match plan(line, 2) {
            Ok(Planned::Order { kind, .. }) => kind,
            other => panic!("{line}: {other:?}"),
        };
        for (line, kind) in [
            ("start", OrderKind::Start { cpu: None }),
            ("START 1", OrderKind::Start { cpu: Some(1) }),
            ("stop", OrderKind::Stop { cpu: None }),
            ("restart", OrderKind::Restart { cpu: 0 }),
            ("interrupt 1", OrderKind::Interrupt { cpu: 1 }),
            ("checkstop", OrderKind::CheckStop { cpu: 0 }),
            ("reset clear", OrderKind::Reset { clear: true }),
            ("store status cpu 1", OrderKind::StoreStatus { cpu: 1 }),
            ("status", OrderKind::Status),
            ("cancel", OrderKind::Cancel),
            (
                "/D A,L",
                OrderKind::Console {
                    text: "D A,L".into(),
                },
            ),
            ("/", OrderKind::Console { text: "".into() }),
            (
                "mount 00C jobs/hello.jcl noeof",
                OrderKind::Mount {
                    device: 0xC,
                    file: "jobs/hello.jcl".into(),
                    options: vec!["noeof".into()],
                },
            ),
            ("unmount 180", OrderKind::Unmount { device: 0x180 }),
            (
                "offload 190",
                OrderKind::Offload {
                    device: 0x190,
                    by_number: false,
                },
            ),
            (
                "display psw cpu 1",
                OrderKind::Display(ferrite_control::Shown::Cpus { cpu: Some(1) }),
            ),
            (
                "dump out/d1",
                OrderKind::Dump {
                    file: "out/d1".into(),
                },
            ),
            ("compare", OrderKind::Compares),
        ] {
            assert_eq!(order(line), kind, "{line}");
        }
        let Ok(Planned::Order { words, .. }) = plan("  display  gpr cpu 1", 2) else {
            panic!()
        };
        assert_eq!(words, ["display", "gpr", "cpu", "1"]);
        // A short form in full words, which say what the order does not.
        let Ok(Planned::Order { words, .. }) = plan("dg cpu 1", 2) else {
            panic!()
        };
        assert_eq!(words, ["display", "gpr", "cpu", "1"]);
        assert_eq!(
            plan("load mvs clear stop", 1),
            Ok(Planned::Load {
                profile: Some("mvs".into()),
                clear: Some(true),
                stop: true,
                noscript: false
            })
        );
        assert_eq!(
            plan("load noscript", 1),
            Ok(Planned::Load {
                profile: None,
                clear: None,
                stop: false,
                noscript: true
            })
        );
        assert_eq!(
            plan("script s/ipl.txt", 1),
            Ok(Planned::Script("s/ipl.txt".into()))
        );
        assert_eq!(plan("quit", 1), Ok(Planned::Quit { force: false }));
        assert_eq!(plan("quit FORCE", 1), Ok(Planned::Quit { force: true }));
    }

    /// What `plan` refuses, with `execute`'s words where it has them;
    /// nothing is sent for any.
    #[test]
    fn what_plan_refuses() {
        for (line, why) in [
            ("", "no command"),
            ("   ", "no command"),
            ("help", "not an operation of the SE API"),
            ("sh ls", "no host shell"),
            ("start 2", "not a CPU address"),
            ("load a b", "the load type is clear or normal"),
            ("load a b c d e", "unknown command"),
            ("mount 1000 x", "not a device number"),
            ("reset", "unknown command"),
            ("quit now", "unknown command"),
            ("script", "unknown command"),
            ("frobnicate", "unknown command"),
        ] {
            let e = plan(line, 2).unwrap_err();
            assert!(e.contains(why), "{line:?}: {e}");
        }
    }
}
