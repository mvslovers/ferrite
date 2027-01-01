//! `ferritectl do [<cpc>] <command>...` (D246 Q4): a command of `ferrite
//! run`, read by `crates/command`'s grammar ([`plan`]) and sent as the
//! operation of the SE API whose `x-ferrite-command` names it. One
//! vocabulary for the console, a script and the shell: `do MVS1 stop`,
//! `do MVS1 /D A,L`, `do MVS1 mount 00C hello.jcl`, `do MVS1 quit force`.
//!
//! `do` reaches what the SE serves and nothing else: `sh` is no
//! operation (D220 Q10), nor is `help`, whose text needs no SE, and a job whose messages carry an error
//! (`FE…E`) ends not done. The commands that show or alter the machine's
//! contents, the compares, the rate, the trace and a dump are
//! [`machine`]'s (D246 step 1b), the faults of a disk's medium
//! [`faults`]' (step 1b-2).
//!
//! The image a command goes to is the CPC's one image (D247 C1): the
//! CPC's own name in basic mode, where the SE names the image as the
//! CPC, and the one image `getCpc` lists where its name differs.
//!
//! [`plan`]: ferrite_command::console::plan
//! [`machine`]: crate::machine
//! [`faults`]: crate::faults

use ferrite_command::console::Planned;
use ferrite_command::inspect::register_set;
use ferrite_command::rates::{self, Reached};
use ferrite_control::{OrderKind, Shown};
use ferrite_se_api::{
    Console, ConsoleBackend, ConsoleInputRequest, Cpc, CpuAddress, Device, DeviceNumber, Image,
    LoadRequest, LoadType, MediaRef, Medium, OptionalCpu, PowerOffRequest, ResetRequest, ResetType,
    RunScriptRequest,
};
use ferrite_se_client::{Client, Request};
use serde_json::Value;

use crate::args::{Args, Command};
use crate::commands::{
    answer, columns, get, guard, image_rendered, job_request, op, or_dash, record, unsent, yes_no,
};
use crate::outcome::{End, Fail, Outcome};
use crate::{faults, machine, stream};

/// The CPUs a command may name before the SE answers: the API's CPU
/// addresses, 0 to F. The SE refuses one its image does not have.
pub const CPUS: u16 = CpuAddress::MAX as u16 + 1;

/// The operation a command is sent as, by its `operationId`; an order
/// the console's grammar does not give (the CPC's own, such as `Hello`)
/// is refused with why.
pub fn operation(planned: &Planned) -> Result<&'static str, String> {
    Ok(match planned {
        Planned::Load { .. } => "load",
        Planned::Script(_) => "runScript",
        Planned::Quit { .. } => "powerOff",
        Planned::Order { kind, words } => match kind {
            OrderKind::Start { .. } => "start",
            OrderKind::Stop { .. } => "stop",
            OrderKind::Restart { .. } => "restart",
            OrderKind::Interrupt { .. } => "interrupt",
            OrderKind::CheckStop { .. } => "checkstop",
            OrderKind::Reset { .. } => "reset",
            OrderKind::StoreStatus { .. } => "storeStatus",
            OrderKind::Status => "getImage",
            OrderKind::Console { .. } => "consoleInput",
            OrderKind::Cancel => "consoleCancel",
            OrderKind::Mount { .. } => "mount",
            OrderKind::Unmount { .. } => "unmount",
            OrderKind::Offload { .. } => "offload",
            OrderKind::Display(Shown::Cpus { .. }) if shows_cpu(words) => "getCpu",
            OrderKind::Display(Shown::Cpus { .. }) => "displayRegisters",
            OrderKind::AlterRegisters { .. } => "alterRegisters",
            OrderKind::Display(Shown::Storage { .. }) => "displayStorage",
            OrderKind::Alter { .. } => "alterStorage",
            OrderKind::Display(Shown::Keys { .. }) => "displayKeys",
            OrderKind::AlterKeys { .. } => "alterKeys",
            OrderKind::Dump { .. } => "dump",
            OrderKind::Compares => "listCompares",
            OrderKind::SetCompare(_) => "setCompare",
            OrderKind::ClearCompare { number: None } => "clearCompares",
            OrderKind::ClearCompare { number: Some(_) } => "clearCompare",
            OrderKind::Rate { .. } => "setRate",
            OrderKind::Trace { .. } => "displayTrace",
            // `fault <device>`, `fault <device> clear [PLACE]`, and a
            // fault to set: the drive's own reading of the words is
            // `faults`'.
            OrderKind::Fault { operands, .. } => match operands.first().map(String::as_str) {
                None => "listFaults",
                Some("clear") => "clearFaults",
                Some(_) => "setFault",
            },
            other => return Err(format!("{other:?} is no command of the SE API")),
        },
    })
}

/// Whether a display of CPUs is `display cpu [N]`, all of a CPU, and not
/// `display psw|gpr|…`, one set of its registers.
fn shows_cpu(words: &[String]) -> bool {
    words.get(1).is_some_and(|w| w.eq_ignore_ascii_case("cpu"))
}

/// The image of the CPC `cpc` that a command goes to (D247 C1): the one
/// image `getCpc` lists, else the CPC's own name, which the SE gives its
/// image in basic mode (and which then answers 404 where there is
/// none). Where the CPC cannot be read, the command is not sent.
pub(crate) fn image_of(c: &Client, cpc: &str) -> Result<String, Fail> {
    let (state, _): (Cpc, Value) = get(c, "getCpc", &[cpc], None)
        .map_err(|end| unsent(end, &format!("the read of {cpc}'s image failed")))?;
    Ok(match state.images.as_deref() {
        Some([one]) => one.name.clone(),
        _ => cpc.to_owned(),
    })
}

/// Whether the command names a CPU: its word after the command's own
/// (`stop 1`, `store status cpu 1`), which [`plan`] has checked.
///
/// [`plan`]: ferrite_command::console::plan
fn cpu_named(kind: &OrderKind, words: &[String]) -> Option<CpuAddress> {
    let at = match kind {
        OrderKind::StoreStatus { .. } => 3,
        _ => 1,
    };
    let word = words.get(at)?;
    u8::from_str_radix(word, 16).ok().map(CpuAddress)
}

/// Sends the planned command to the CPC `cpc`, to its image where the
/// operation is the image's ([`image_of`]), after the guard of a
/// disruptive task (D240 Q2).
pub fn run(c: &Client, args: &Args, cpc: &str, planned: &Planned) -> Result<End, Fail> {
    let id = operation(planned).map_err(|e| Box::new(End::fail(Outcome::Usage, e)))?;
    let task = op(id);
    let image = if task.path.contains("{image}") {
        image_of(c, cpc)?
    } else {
        cpc.to_owned()
    };
    let image = image.as_str();
    match planned {
        Planned::Load {
            profile,
            clear,
            stop,
            noscript,
        } => {
            guard(c, cpc, task, false)?;
            let request = LoadRequest {
                profile: profile.clone(),
                kind: clear.map(|c| if c { LoadType::Clear } else { LoadType::Normal }),
                stop: stop.then_some(true),
                script: noscript.then_some(false),
                ..LoadRequest::default()
            };
            let r = Request::operation(task, &[cpc, image]).json(&request);
            job_request(c, r, args)
        }
        Planned::Script(file) => {
            guard(c, cpc, task, false)?;
            let request = RunScriptRequest {
                file: file.clone(),
                extra: Default::default(),
            };
            let r = Request::operation(task, &[cpc, image]).json(&request);
            job_request(c, r, args)
        }
        Planned::Quit { force } => {
            guard(c, cpc, task, false)?;
            let request = PowerOffRequest {
                force: force.then_some(true),
                ..PowerOffRequest::default()
            };
            let r = Request::operation(task, &[cpc]).json(&request);
            job_request(c, r, args)
        }
        Planned::Order { kind, words } => order(c, args, cpc, image, id, kind, words),
    }
}

/// A command that is one request with its answer at once, or a few
/// (`display cpu`, `alter` of registers, `dump`).
fn order(
    c: &Client,
    args: &Args,
    cpc: &str,
    image: &str,
    id: &str,
    kind: &OrderKind,
    words: &[String],
) -> Result<End, Fail> {
    let task = op(id);
    let cpu = cpu_named(kind, words);
    let device = |d: u16| DeviceNumber::new(None, d).0;
    match kind {
        OrderKind::Status
            if words
                .first()
                .is_some_and(|w| w.eq_ignore_ascii_case("maxrates")) =>
        {
            max_rates(c, cpc, image)
        }
        OrderKind::Status => {
            let (state, value): (Image, _) = get(c, id, &[cpc, image], None)?;
            if let Some(a) = cpu
                && !state.cpus.iter().any(|s| s.address == a)
            {
                // As the orders refuse a CPU the image does not have
                // (D246 step 1a).
                let have: Vec<String> = state
                    .cpus
                    .iter()
                    .map(|s| format!("{:X}", s.address.0))
                    .collect();
                return Err(Box::new(End::fail(
                    Outcome::Refused,
                    format!(
                        "the image {} has no CPU {:X} (it has {})",
                        state.name,
                        a.0,
                        have.join(", ")
                    ),
                )));
            }
            Ok(image_end(cpc, &state, cpu, value))
        }
        OrderKind::Display(Shown::Cpus { cpu }) if shows_cpu(words) => {
            machine::display_cpu(c, cpc, image, *cpu)
        }
        OrderKind::Display(Shown::Cpus { cpu }) => {
            // The set is the command's second word, which `plan` checked.
            let set = words
                .get(1)
                .and_then(|w| register_set(w))
                .ok_or_else(|| Box::new(End::fail(Outcome::Usage, "display: no register set")))?;
            machine::display_set(c, cpc, image, cpu.unwrap_or(0), set)
        }
        OrderKind::AlterRegisters {
            cpu,
            set,
            first,
            values,
        } => machine::alter_set(c, cpc, image, *cpu, *set, *first, values),
        OrderKind::Display(Shown::Storage {
            space,
            address,
            length,
            cpu,
        }) => machine::display_storage(c, cpc, image, *space, *address, *length, *cpu),
        OrderKind::Alter {
            space,
            address,
            bytes,
            cpu,
        } => machine::alter_storage(c, cpc, image, *space, *address, bytes, *cpu),
        OrderKind::Display(Shown::Keys { address, length }) => {
            machine::display_keys(c, cpc, image, *address, *length)
        }
        OrderKind::AlterKeys { address, keys } => {
            machine::alter_keys(c, cpc, image, *address, keys)
        }
        OrderKind::Dump { file } => machine::dump(c, args, cpc, image, file),
        OrderKind::Compares => machine::compares(c, cpc, image),
        OrderKind::SetCompare(k) => machine::set_compare(c, cpc, image, k),
        OrderKind::ClearCompare { number } => machine::clear_compare(c, cpc, image, *number),
        OrderKind::Rate { cpu, rate } => machine::rate(c, cpc, image, *cpu, *rate),
        OrderKind::Trace { last } => machine::trace(c, cpc, image, *last),
        OrderKind::Fault {
            device, operands, ..
        } => faults::fault(c, cpc, *device, operands),
        OrderKind::Reset { clear } => {
            guard(c, cpc, task, false)?;
            let kind = if *clear {
                ResetType::Clear
            } else {
                ResetType::Normal
            };
            let request = ResetRequest {
                kind,
                extra: Default::default(),
            };
            let r = Request::operation(task, &[cpc, image]).json(&request);
            let (state, value): (Image, _) = answer(c, r, id)?;
            Ok(image_end(cpc, &state, None, value))
        }
        OrderKind::Start { .. }
        | OrderKind::Stop { .. }
        | OrderKind::Restart { .. }
        | OrderKind::Interrupt { .. }
        | OrderKind::CheckStop { .. }
        | OrderKind::StoreStatus { .. } => {
            // Without a CPU named, none is sent: the SE takes the
            // operation's default CPUs, as its console does.
            guard(c, cpc, task, cpu.is_some())?;
            let request = OptionalCpu {
                cpu,
                ..OptionalCpu::default()
            };
            let r = Request::operation(task, &[cpc, image]).json(&request);
            let (state, value): (Image, _) = answer(c, r, id)?;
            Ok(image_end(cpc, &state, None, value))
        }
        OrderKind::Console { text } => {
            let console = integrated(c, cpc)?;
            let request = ConsoleInputRequest {
                text: text.clone(),
                extra: Default::default(),
            };
            let r = Request::operation(task, &[cpc, &console]).json(&request);
            match args.command {
                Command::Do {
                    show: Some(limit), ..
                } => stream::show(c, args.format, cpc, &console, r?, limit),
                _ => sent(c, r),
            }
        }
        OrderKind::Cancel => {
            let console = integrated(c, cpc)?;
            sent(c, Ok(Request::operation(task, &[cpc, &console])))
        }
        OrderKind::Mount {
            device: d,
            file,
            options,
        } => {
            let medium = medium(file, options)?;
            let r = Request::operation(task, &[cpc, &device(*d)]).json(&medium);
            let (shown, value): (Device, _) = answer(c, r, id)?;
            Ok(device_end(&shown, value))
        }
        OrderKind::Unmount { device: d } | OrderKind::Offload { device: d, .. } => {
            sent(c, Ok(Request::operation(task, &[cpc, &device(*d)])))
        }
        _ => Err(Box::new(End::fail(
            Outcome::Usage,
            format!("{id} is no order of do"),
        ))),
    }
}

/// The medium of `mount <device> <file> [binary] [noeof] | [ro]`, its
/// file in the CPC's library (the CPC directory), as the console's
/// command opens it; the SE refuses the options that do not fit the
/// device (a deck's for a tape drive, `ro` for a reader).
fn medium(file: &str, options: &[String]) -> Result<Medium, Fail> {
    let mut medium = Medium {
        file: MediaRef {
            library: None,
            path: file.to_owned(),
            extra: Default::default(),
        },
        binary: None,
        eof: None,
        read_only: None,
        extra: Default::default(),
    };
    for o in options {
        match o.as_str() {
            "binary" => medium.binary = Some(true),
            "noeof" => medium.eof = Some(false),
            "ro" => medium.read_only = Some(true),
            other => {
                return Err(Box::new(End::fail(
                    Outcome::Usage,
                    format!("mount: unknown option {other:?} (binary, noeof, ro)"),
                )));
            }
        }
    }
    Ok(medium)
}

/// Whether the command is text typed at the console, `/text`.
pub fn typed(planned: &Planned) -> bool {
    let console = |kind: &OrderKind| matches!(kind, OrderKind::Console { .. });
    matches!(planned, Planned::Order { kind, .. } if console(kind))
}

/// The device of the CPC's integrated console, which a `/` line and
/// `cancel` go to.
fn integrated(c: &Client, cpc: &str) -> Result<String, Fail> {
    let (consoles, _): (Vec<Console>, _) = get(c, "listConsoles", &[cpc], None)?;
    consoles
        .iter()
        .find(|k| k.backend == ConsoleBackend::Integrated)
        .map(|k| k.device.0.clone())
        .ok_or_else(|| {
            Box::new(End::fail(
                Outcome::Refused,
                format!("{cpc} has no integrated console"),
            ))
        })
}

/// A request whose answer has no body (202, 204): done.
fn sent(c: &Client, request: Result<Request, ferrite_se_client::Error>) -> Result<End, Fail> {
    let response = c.send(request?)?;
    Ok(End::ok(Value::Null, String::new(), String::new()).with("status", response.status))
}

/// An image's state after an order, or as `status` reads it.
fn image_end(cpc: &str, image: &Image, only: Option<CpuAddress>, value: Value) -> End {
    let mut table = String::new();
    let mut plain = String::new();
    image_rendered(cpc, image, only, &mut table, &mut plain);
    End::ok(value, table, plain)
}

/// `maxrates` (D277): the image's highest rates since the power-on reset,
/// in the console's words; for a script a record each, `instructions` or
/// `io`, the rate and its time as the SE gives them.
fn max_rates(c: &Client, cpc: &str, image: &str) -> Result<End, Fail> {
    let (state, value): (Image, _) = get(c, "getImage", &[cpc, image], None)?;
    let Some(h) = state.highest_rates else {
        return Err(Box::new(End::fail(
            Outcome::Refused,
            format!(
                "the image {} has no highest rates: its CPC has no power-on reset, or its SE or its CPC process is of a version before 1.3.0, or the host gave the CPC no thread to measure them",
                state.name
            ),
        )));
    };
    let reached = |rate: Option<f64>, at: &Option<String>| {
        Some(Reached {
            rate: rate?,
            at: rates::seconds(at.as_deref()?)?,
        })
    };
    let text = rates::local_text(
        reached(h.mips, &h.mips_at),
        reached(h.io_rate, &h.io_rate_at),
    );
    let plain = [
        record(&[
            "instructions".into(),
            or_dash(h.mips.map(|r| format!("{r:.3}"))),
            or_dash(h.mips_at),
        ]),
        record(&[
            "io".into(),
            or_dash(h.io_rate.map(|r| format!("{r:.1}"))),
            or_dash(h.io_rate_at),
        ]),
    ]
    .concat();
    Ok(End::ok(value, format!("{text}\n"), plain))
}

/// A device after a mount.
fn device_end(device: &Device, value: Value) -> End {
    let file = device.medium.as_ref().map(|m| m.file.path.clone());
    let mut facts = vec![
        vec!["device".to_owned(), device.number.0.clone()],
        vec!["type".into(), device.kind.clone()],
    ];
    if let Some(f) = &file {
        facts.push(vec!["medium".into(), f.clone()]);
    }
    if let Some(r) = device.ready {
        facts.push(vec!["ready".into(), yes_no(Some(r))]);
    }
    let plain = record(&[
        device.number.0.clone(),
        device.kind.clone(),
        or_dash(file),
        yes_no(device.ready),
    ]);
    End::ok(value, columns(&facts), plain)
}

#[cfg(test)]
mod tests {
    use ferrite_command::console::plan;
    use ferrite_se_api::OPERATIONS;

    use super::*;

    /// A line of `do` for each `x-ferrite-command` it sends.
    const SENT: &[(&str, &str)] = &[
        ("status", "status 1"),
        ("quit [force]", "quit force"),
        (
            "load [profile] [clear|normal] [stop] [noscript]",
            "load mvs clear stop noscript",
        ),
        ("start [cpu]", "start 1"),
        ("stop [cpu]", "stop"),
        ("restart [cpu]", "restart 1"),
        ("interrupt [cpu]", "interrupt"),
        ("reset normal|clear", "reset clear"),
        ("store status [cpu N]", "store status cpu 1"),
        ("checkstop [cpu]", "checkstop 1"),
        ("script FILE", "script ipl.script"),
        ("/text", "/D A,L"),
        ("cancel", "cancel"),
        (
            "mount <device> <file> [binary] [noeof] | [ro]",
            "mount 00C deck.jcl binary noeof",
        ),
        ("unmount <device>", "unmount 480"),
        ("offload <device>", "offload 190"),
        ("display cpu [N]", "display cpu 1"),
        (
            "display psw|gpr|cr|fpr|prefix|timer|ckc [cpu N]",
            "display psw cpu 1",
        ),
        (
            "alter psw|gpr|cr|fpr|prefix|timer|ckc [R] HEX ... [cpu N]",
            "alter gpr 1 00000001",
        ),
        (
            "display storage absolute|real|virtual ADDR[.LEN] [cpu N]",
            "display storage absolute 0 10",
        ),
        (
            "alter storage absolute|real|virtual ADDR HEX [cpu N]",
            "alter storage absolute 0 00",
        ),
        ("display key ADDR[.LEN]", "display key 0"),
        ("alter key ADDR KEY ...", "alter key 0 00"),
        ("dump FILE", "dump core"),
        ("compare", "compare"),
        (
            "compare instruction|store|fetch|any|io ADDR [logical|real|absolute] [stop [all]|trace] [cpu N]",
            "compare instruction 1000 stop",
        ),
        ("compare off all", "compare off all"),
        ("compare off N", "compare off 1"),
        ("rate step|process [cpu N]", "rate step"),
        ("display trace [N]", "display trace 4"),
        ("fault <device>", "fault 190"),
        (
            "fault <device> <cyl> <head> ha|<record> count|key|data KIND [times N] [at D] [pattern HEX]",
            "fault 190 0 0 1 data permanent",
        ),
        ("fault <device> clear [PLACE]", "fault 190 clear 0 0"),
    ];

    /// Every `x-ferrite-command` of the document is sent by `do` as an
    /// operation that names it; a new command of `ferrite run` with an
    /// operation fails here until `do` has it (D246 Q5). The commands of
    /// `ferrite` itself (`ferrite run [...]`, `ferrite dasd ...`) are
    /// ferritectl's other commands'.
    #[test]
    fn every_command_of_the_document_is_sent() {
        let mut commands: Vec<&str> = OPERATIONS
            .iter()
            .filter_map(|o| o.command)
            .filter(|c| !c.starts_with("ferrite "))
            .collect();
        commands.sort_unstable();
        commands.dedup();
        for c in &commands {
            let Some((_, line)) = SENT.iter().find(|(s, _)| s == c) else {
                panic!("{c:?} is not sent by do");
            };
            let planned = plan(line, CPUS).unwrap_or_else(|e| panic!("{line}: {e}"));
            let id = operation(&planned).unwrap_or_else(|e| panic!("{line}: {e}"));
            assert_eq!(op(id).command, Some(*c), "{line} is sent as {id}");
        }
        for (c, _) in SENT {
            assert!(commands.contains(c), "{c:?} is no x-ferrite-command");
        }
    }

    #[test]
    fn the_cpu_a_command_names() {
        for (line, cpu) in [
            ("stop", None),
            ("stop 1", Some(1)),
            ("restart", None),
            ("restart a", Some(10)),
            ("store status", None),
            ("store status cpu 2", Some(2)),
            ("status 3", Some(3)),
            ("maxrates", None),
        ] {
            let Ok(Planned::Order { kind, words }) = plan(line, CPUS) else {
                panic!("{line}")
            };
            assert_eq!(cpu_named(&kind, &words), cpu.map(CpuAddress), "{line}");
        }
    }

    #[test]
    fn a_mount_s_options() {
        let m = medium("decks/a.jcl", &["binary".into(), "noeof".into()]).unwrap();
        assert_eq!(
            (m.file.path.as_str(), m.binary, m.eof, m.read_only),
            ("decks/a.jcl", Some(true), Some(false), None)
        );
        let m = medium("t.aws", &["ro".into()]).unwrap();
        assert_eq!(m.read_only, Some(true));
        let e = medium("t.aws", &["RO".into()]).unwrap_err();
        assert_eq!(e.outcome, Outcome::Usage);
    }
}
