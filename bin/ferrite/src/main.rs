//! `ferrite`: the emulator.
//!
//! ```text
//! ferrite run <name|cpc-directory> [--reset <profile>] [--load <profile> | --no-load] [--no-script] [--plain] [--api [--new-token]]
//! ferrite cpc <name|cpc-directory> [--reset <profile>] [--iocds <slot>] [--as-built]
//! ferrite se <name|cpc-directory> [--new-token]
//! ferrite iocp <file>
//! ferrite dasd init|copy|check ...
//! ferrite import hercules <configuration> [<directory>] [--load <device>] ...
//! ferrite facilities [<cpc-directory>]
//! ferrite --version | -V
//! ferrite [<command>] --help | -h
//! ```
//!
//! `ferrite run` takes the operator's commands, and with `/` the lines for
//! the integrated console, at its prompt ([`ferrite::console`]): on a
//! terminal in its window ([`ferrite::screen`]), otherwise, or with
//! `--plain`, a line each from standard input. After the power-on reset it
//! loads as the reset profile's `load` says, or `--load` or `--no-load`
//! (D62); not loaded, the CPUs stay stopped until the operator's `load`.
//! A load runs its load profile's script, if it has one, unless
//! `--no-script` (D185).
//! Without them (end of input)
//! it ends when the CPU stops or enters a disabled wait. It ends with
//! `quit`, which asks once while a system is up if a person typed it, or
//! `quit force`; Ctrl-C ends it only while no system is up, SIGTERM,
//! SIGHUP and SIGQUIT as `quit force` does, each closing the media
//! ([`ferrite::ending`], D183), but with exit code 4 if a system is up
//! (D266). Its messages have identifiers `FEnnnnS`
//! ([`ferrite::message`]); the first names the build (FE0004I), as
//! `ferrite --version` does ([`ferrite::version`]). With `--api` it serves
//! the SE API for its CPC as well ([`ferrite::api`], D229 step 3e), with
//! a new token for it with `--new-token` (D248).
//!
//! `ferrite cpc` is the CPC process of the split mode ([`ferrite::cpc`],
//! D229 step 2): the CPC powered on and served to its Support Element over
//! the control connection, until the Support Element powers it off, or
//! SIGTERM, SIGHUP, SIGQUIT or Ctrl-C does, as each ends `ferrite run`
//! (D183).
//!
//! `ferrite se` is the Support Element's process ([`ferrite_se_server`],
//! D229 step 3): it serves the SE API on cpc.toml's `[se] listen`, takes
//! over the CPC process that runs, and starts one (`ferrite cpc`, detached)
//! at a power-on reset. It runs until it is ended; its CPC runs on. A
//! request presents the SE's token, which it keeps across its starts, or
//! makes anew with `--new-token` (D248).

use std::io::{BufRead, IsTerminal};
use std::path::Path;
use std::process::ExitCode;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, Sender, channel};

use ferrite::console::{self, Action, LoadOrder};
use ferrite::ending::{self, End, Question, Verdict};
use ferrite::facilities_report;
use ferrite::inprocess::{InProcess, Sink};
use ferrite::message::{Message, number};
use ferrite::screen::Screen;
use ferrite::se::Se;
use ferrite::service::Service;
use ferrite_arch_s370::Diagnose8;
use ferrite_control::Event;
use ferrite_cpc::{Input, Interrupt};
use ferrite_se::config::CpcDirectory;
use ferrite_se::iocp;

const USAGE: &str = "\
usage: ferrite run <name|cpc-directory> [--reset <profile>] [--load <profile> | --no-load]
                  [--no-script] [--plain] [--api [--new-token]]
       ferrite se <name|cpc-directory> [--new-token]
       ferrite cpc <name|cpc-directory> [--reset <profile>] [--iocds <slot>] [--as-built]
       ferrite cpc new <name> --from <system> [<release-directory> | --fetch] ...
       ferrite cpc new <name> --template <template> ...
       ferrite cpc new <name> --disk <device>=<type> --tape <device> ...
       ferrite cpc list
       ferrite cpc check <name|cpc-directory>
       ferrite image check|new|remove ...
       ferrite templates
       ferrite systems [fetch <system>]
       ferrite iocp <file> [--report]
       ferrite iocp build|report <cpc-directory> [<slot>]
       ferrite dasd init|copy|check ...
       ferrite import hercules <configuration> [<directory>] [--load <device>] ...
       ferrite facilities [<cpc-directory>]
       ferrite --version | -V
       ferrite [<command>] --help | -h
the whole of cpc, image, dasd, import and systems: ferrite <command> --help";

/// The whole usage, below the build's line, so that `ferrite` alone says
/// which version it is.
fn whole() -> String {
    format!("{}\n{USAGE}", ferrite::version::line())
}

/// What `ferrite --help` and `ferrite <command> --help` print: the
/// command's own usage where it has one, else the whole.
fn usage(command: Option<&str>) -> String {
    let own = match command {
        Some("cpc") => ferrite::systems::USAGE,
        Some("image") => ferrite::images::USAGE,
        Some("templates") => ferrite::systems::LIST_USAGE,
        Some("systems") => ferrite::systems::LIST_USAGE,
        Some("dasd") => ferrite::dasd::USAGE,
        Some("import") => ferrite::import::HELP,
        _ => return whole(),
    };
    own.to_string()
}

/// Whether the command line asks for help, at any place of it: nothing
/// else of it is then looked at.
fn asks_for_help(args: &[String]) -> bool {
    args.iter().any(|a| a == "--help" || a == "-h")
}

/// One text on standard output, and success.
fn tell(text: &str) -> Result<ExitCode, String> {
    use std::io::Write;
    // Not a panic when standard output is closed early.
    let _ = writeln!(std::io::stdout().lock(), "{text}");
    Ok(ExitCode::SUCCESS)
}

/// Reads the operator's commands from standard input: typed by a person
/// if it is a terminal (D183).
fn console(inputs: Sender<Input>) {
    let typed = std::io::stdin().is_terminal();
    std::thread::spawn(move || {
        for line in std::io::stdin().lock().lines() {
            let Ok(line) = line else { break };
            let input = if typed {
                Input::Typed(line)
            } else {
                Input::Operator(line)
            };
            if inputs.send(input).is_err() {
                return;
            }
        }
        let _ = inputs.send(Input::ConsoleClosed);
    });
}

/// Takes Ctrl-C and the signals, from the window and from [`signals`],
/// on a thread of its own, which acts also while the end of the run
/// writes and closes the media (D183). Before the end, a Ctrl-C goes to
/// the loop of the commands, which decides it after what came before it,
/// unless the loop has not taken one for [`ending::UNANSWERED`] (D192).
/// The thread that begins the end for a signal or for such a Ctrl-C says
/// so.
fn interrupts(
    interrupted: Receiver<Interrupt>,
    end: Arc<End>,
    screen: Screen,
    inputs: Sender<Input>,
) {
    std::thread::spawn(move || {
        for i in interrupted {
            match end.interrupt(i) {
                Verdict::Warn(m) | Verdict::GoOn(m) => screen.message(m),
                Verdict::Pass => {
                    let _ = inputs.send(Input::Interrupt(i));
                }
                Verdict::Begin => {
                    screen.message(ending::ending(i));
                    let _ = inputs.send(Input::Interrupt(i));
                }
                // The Ctrl-C the loop has not taken ends it when it does.
                Verdict::Unanswered(m) => screen.message(m),
                Verdict::Begun => {}
                Verdict::Exit(code, m) => {
                    screen.message(m);
                    screen.close_at_once();
                    std::process::exit(code);
                }
            }
        }
    });
}

/// SIGINT, SIGTERM, SIGHUP and SIGQUIT to `interrupts`; in the window,
/// SIGTSTP and SIGCONT suspend and resume it (D183). The signals are told
/// apart with signal-hook.
#[cfg(unix)]
fn signals(interrupts: Sender<Interrupt>, screen: Screen) -> Result<(), String> {
    use signal_hook::consts::{SIGCONT, SIGHUP, SIGINT, SIGQUIT, SIGTERM, SIGTSTP};
    let mut wanted = vec![SIGINT, SIGTERM, SIGHUP, SIGQUIT];
    if screen.is_window() {
        wanted.extend([SIGTSTP, SIGCONT]);
    }
    let mut signals =
        signal_hook::iterator::Signals::new(&wanted).map_err(|e| format!("signals: {e}"))?;
    std::thread::spawn(move || {
        for signal in signals.forever() {
            let i = match signal {
                SIGINT => Interrupt::CtrlC,
                SIGTERM => Interrupt::Terminate,
                SIGHUP => Interrupt::HangUp,
                SIGQUIT => Interrupt::Quit,
                SIGTSTP => {
                    screen.suspend();
                    continue;
                }
                SIGCONT => {
                    screen.resume();
                    continue;
                }
                _ => continue,
            };
            if interrupts.send(i).is_err() {
                return;
            }
        }
    });
    Ok(())
}

/// Ctrl-C and Ctrl-Break to `interrupts`: Windows has no other signals.
#[cfg(windows)]
fn signals(interrupts: Sender<Interrupt>, _screen: Screen) -> Result<(), String> {
    ctrlc::set_handler(move || {
        let _ = interrupts.send(Interrupt::CtrlC);
    })
    .map_err(|e| format!("Ctrl-C: {e}"))
}

/// Closes the window when `ferrite run` ends, also by an error.
struct Closing(Screen);

impl Drop for Closing {
    fn drop(&mut self) {
        self.0.close();
    }
}

/// For tests only (D224 step 2): `FERRITE_TEST_HOLD=CPU:MS` holds the CPU
/// at that address, in hexadecimal, for MS milliseconds from the start of
/// the loop of the commands, so that an order meets a CPU that does not
/// answer within the bound.
fn test_hold() -> Result<Option<(u16, u64)>, String> {
    let Ok(value) = std::env::var("FERRITE_TEST_HOLD") else {
        return Ok(None);
    };
    value
        .split_once(':')
        .and_then(|(cpu, ms)| Some((u16::from_str_radix(cpu, 16).ok()?, ms.parse().ok()?)))
        .map(Some)
        .ok_or_else(|| {
            format!(
                "FERRITE_TEST_HOLD {value:?}: CPU:MS, the CPU address in hexadecimal and the milliseconds"
            )
        })
}

/// `ferrite run`; an error that ends it is in its log too.
fn run(args: &[String]) -> Result<ExitCode, String> {
    let mut shown = None;
    let result = run_shown(args, &mut shown);
    if let (Err(e), Some(log)) = (&result, shown.as_ref().and_then(Screen::log)) {
        log.message(&failure(e));
        log.flush(ferrite::run_log::FLUSHING);
    }
    result
}

/// `ferrite run`, which gives its screen in `shown` once it has one.
fn run_shown(args: &[String], shown: &mut Option<Screen>) -> Result<ExitCode, String> {
    let mut dir = None;
    let mut reset = "default".to_string();
    let mut named_load = None;
    let mut no_load = false;
    let mut no_script = false;
    let mut plain = false;
    let mut api = false;
    let mut new_token = false;
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--reset" => reset = it.next().ok_or_else(whole)?.clone(),
            "--load" => named_load = Some(it.next().ok_or_else(whole)?.clone()),
            "--no-load" => no_load = true,
            "--no-script" => no_script = true,
            "--plain" => plain = true,
            "--api" => api = true,
            "--new-token" => new_token = true,
            _ if dir.is_none() => dir = Some(a.clone()),
            _ => return Err(whole()),
        }
    }
    if (no_load && named_load.is_some()) || (new_token && !api) {
        return Err(whole());
    }
    let named = dir.ok_or_else(whole)?;
    let path = ferrite::systems::cpc_dir(&named)?;
    let taken = ferrite::systems::taken(&named, &path);
    let dir = CpcDirectory::open(&path)?;
    // Load during activation (D62): the command line before the reset
    // profile's `load`.
    let profile = dir.reset_profile(&reset)?;
    let activation = profile.activation_load(named_load.as_deref(), no_load);
    let load_profile = profile.operator_load(named_load.as_deref());
    // Read before anything of the CPC is opened: a CPC of a template has
    // none until a system is put on it.
    let activation = activation
        .map(|name| match dir.load_profile(&name) {
            Ok(profile) => Ok((name, profile)),
            Err(_) if named_load.is_none() && !dir.load_profile_file(&name).exists() => {
                Err(format!(
                    "the CPC has no load profile {name}: start it without a load (--no-load), \
                     put a system on it, which brings its own (ferrite image new), or write {}",
                    dir.load_profile_file(&name).display()
                ))
            }
            Err(e) => Err(e),
        })
        .transpose()?;
    // The display whose client the load at power-on waits for, refused
    // here where it can have none. A mistake in emio.toml is the power-on
    // reset's to tell, as without `load_waits_for`.
    let awaited = match &activation {
        Some(_) => profile
            .awaited_in(&dir.emio.devices().unwrap_or_default())
            .map_err(|e| format!("reset profile {reset}: {e}"))?,
        None => None,
    };
    let hold = test_hold()?;
    let (events, inputs) = channel();
    let (interrupt, interrupted) = channel();
    // The CPC on its thread (D224): its events come to the service
    // element's inputs, each before the reply of the order it came
    // before; with --api to the SE's as well, but a DIAGNOSE X'008',
    // which the run carries out (D229 step 3e).
    let to = events.clone();
    let (to_api, api_events) = channel();
    let to_api = api.then_some(to_api);
    let sink: Sink = Box::new(move |e| {
        if let Some(se) = &to_api
            && !matches!(e, Event::Diagnose { .. })
        {
            let _ = se.send(e.clone());
        }
        let _ = to.send(Input::Control(e));
    });
    // The first lines of the run: the build, so that every log names the
    // binary that wrote it; then the directory, where a CPC's name was
    // given, and the run's own log, unless cpc.toml switches it off. The
    // log is opened once the CPC has its media, or could not get them: a
    // second run of the CPC, which is refused them, finds the log taken.
    let mut begin = |screen: Screen| {
        let (screen, log) = if dir.cpc.diagnostics.run_log {
            let title = format!("CPC {}, {}", dir.cpc.name, ferrite::version::line());
            let (screen, said) = screen.logged(&dir.path, &title);
            (screen, Some(said))
        } else {
            (screen, None)
        };
        *shown = Some(screen.clone());
        screen.message(Message::info(number::BUILD, ferrite::version::line()));
        for m in taken.iter().chain(&log) {
            screen.message(m.clone());
        }
        screen
    };
    let (cpc, up) =
        match InProcess::power_on_to(dir.clone(), &reset, &ferrite::SlotChoice::default(), sink) {
            Ok(up) => up,
            Err(e) => {
                // What the CPC said before it failed.
                let screen = begin(Screen::plain());
                while let Ok(Input::Control(Event::Message(m))) = inputs.try_recv() {
                    screen.message(m);
                }
                return Err(e);
            }
        };
    // The window on a terminal; the I/O trace writes to standard error,
    // which must then go elsewhere.
    let terminal = std::io::stdin().is_terminal()
        && std::io::stdout().is_terminal()
        && std::io::stderr().is_terminal()
        && std::env::var_os("FERRITE_TRACE_IO").is_none()
        && std::env::var("TERM").map_or(true, |t| t != "dumb");
    let screen = if terminal && !plain {
        Screen::window(
            &dir.cpc.name,
            events.clone(),
            interrupt.clone(),
            Arc::clone(&up.progress),
        )
        .unwrap_or_else(|_| Screen::plain())
    } else {
        Screen::plain()
    };
    let screen = begin(screen);
    let _closing = Closing(screen.clone());
    let cpus = cpc.cpus();
    let cpc = Arc::new(cpc);
    let shared = api.then(|| Arc::clone(&cpc));
    let mut se = Se::new(cpc, cpus, inputs, screen.clone());
    // The power-on reset's notes, and where the CPC listens.
    se.settle();
    // The SE API (D229 step 3e): where it listens, and to whom it is
    // open; a run whose SE cannot listen ends.
    let mut serving = None;
    if let Some(cpc) = shared {
        let run = ferrite::api::Run {
            cpc,
            events: api_events,
            orders: se.orders(),
            off: se.off(),
            wake: events.clone(),
        };
        // The token shown only where standard error is a terminal (D248
        // Q4), as under `ferrite se`.
        let token = ferrite::api::TokenStart {
            new: new_token,
            show: std::io::stderr().is_terminal(),
        };
        match ferrite::api::bind(&dir, run, token) {
            Ok((server, said)) => {
                // FE0840I may show the token, a new one with --new-token:
                // the log never has it.
                if let Some(log) = screen.log() {
                    log.keep_out(server.token().as_str());
                }
                for m in said {
                    screen.message(m);
                }
                serving = Some(ferrite::api::serve(server)?);
            }
            Err(m) => {
                screen.message(m);
                se.power_off(Box::new(|_| {}));
                return Ok(ExitCode::FAILURE);
            }
        }
    }
    // Ctrl-C ends the run only while no system is up; SIGTERM, SIGHUP
    // and SIGQUIT end it as quit force does, so that what the devices
    // keep of their media in storage is written and the media are closed
    // (D183). During the end, the first further one names the disk images
    // not closed yet, the next ends at once. In the window, the window
    // takes the key.
    let end = Arc::new(End::new(up.written.clone()));
    interrupts(
        interrupted,
        Arc::clone(&end),
        screen.clone(),
        events.clone(),
    );
    signals(interrupt, screen.clone())?;
    // DIAGNOSE X'008', scripts and shell commands.
    let mut service = Service::new(screen.clone(), events.clone());
    let arrivals = events.clone();
    if !screen.is_window() {
        console(events);
    }
    // Loaded, CPU 0 runs (stopped by a load and stop, D179); the others
    // are stopped until the program starts them. Each reports when it
    // runs again or no longer runs. Not loaded, all are stopped until the
    // operator loads (D62).
    //
    // With its profile's script, unless --no-script (D185).
    let activation = activation.map(|(name, profile)| LoadOrder {
        name,
        profile,
        noscript: no_script,
    });
    // `load_waits_for`: the load comes with the client ([`Input::Arrived`]).
    let now = match (activation, awaited) {
        (Some(order), Some(device)) => {
            match se.wait_for_client(device, order, up.tn3270.as_deref(), arrivals) {
                Ok(order) => order,
                Err(e) => {
                    screen.message(ferrite_command::wait::cannot(&e));
                    None
                }
            }
        }
        (order, _) => order,
    };
    match &now {
        Some(order) => {
            service.load(&mut se, &dir, order, false, false)?;
            se.loaded();
            if let Some(serving) = &serving {
                serving.loaded(&order.name);
            }
            se.flush();
        }
        None if awaited.is_some() => {}
        None => {
            let why = if no_load {
                "--no-load".to_string()
            } else {
                format!("reset profile {reset}: load = false")
            };
            screen.message(Message::info(
                number::NOT_LOADED,
                format!(
                    "CPC {} reset, not loaded ({why}): `load [profile]` loads, by default with the load profile {load_profile}",
                    dir.cpc.name
                ),
            ));
        }
    }
    // For tests only: a CPU held from here on (D224 step 2).
    if let Some((cpu, ms)) = hold {
        if cpu >= cpus {
            return Err(format!(
                "FERRITE_TEST_HOLD: no CPU {cpu:X}: the CPC has {cpus}"
            ));
        }
        screen.message(Message::info(
            number::TEST_HOLD,
            format!("for tests: CPU {cpu:X} held for {ms} ms (FERRITE_TEST_HOLD)"),
        ));
        let held = se.hold(cpu);
        std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(ms));
            drop(held);
        });
    }
    // For tests only: the loop of the commands begins this many
    // milliseconds later, as on a busy host, while the CPUs run (D192).
    if let Some(ms) = std::env::var("FERRITE_TEST_LOOP_PAUSE")
        .ok()
        .and_then(|v| v.parse().ok())
    {
        std::thread::sleep(std::time::Duration::from_millis(ms));
    }
    let started = std::time::Instant::now();
    let mut question = Question::default();
    while let Some(input) = se.take() {
        // What came before this input, as an order of the SE of --api.
        se.end_wait_if_overtaken();
        // The line, whether a person typed it (D183), and whether a script
        // gave it (D185: its loads run no script).
        let (line, typed, scripted) = match input {
            Input::Control(Event::Diagnose {
                cpu,
                id,
                text,
                buffer,
            }) => {
                let request = Diagnose8 { id, text, buffer };
                service.diagnose(&mut se, &dir, &load_profile, cpu, &request);
                se.flush();
                continue;
            }
            Input::Control(event) => {
                se.event(event);
                continue;
            }
            Input::Operator(line) => (line, false, false),
            Input::Typed(line) => (line, true, false),
            // A line of a load script that a new load or a reset ended,
            // still on its way then, is dropped (D185).
            Input::Script { load, line } => {
                if !service.current(load) {
                    continue;
                }
                (line, false, true)
            }
            // A Ctrl-C before the end, decided with what the CPUs reported
            // before it (D192): up, it warns; otherwise the end begins
            // (D183). A signal has begun the end on its thread, which said
            // so, as has a Ctrl-C after one this loop did not take in time.
            Input::Interrupt(i) => {
                if i == Interrupt::CtrlC {
                    let up = se.up();
                    match end.ctrl_c(up.as_deref()) {
                        Verdict::Warn(m) => {
                            screen.message(m);
                            continue;
                        }
                        Verdict::Begin => screen.message(ending::ending(i)),
                        _ => {}
                    }
                }
                break;
            }
            // The client is there that the load at power-on waits for, if
            // it still does: a `load` may have come before.
            Input::Arrived => {
                if let Some(order) = se.arrived() {
                    match service.load(&mut se, &dir, &order, false, true) {
                        Ok(standing) => {
                            se.loaded();
                            if let Some(serving) = &serving {
                                serving.loaded(&order.name);
                            }
                            for w in standing {
                                screen.message(w);
                            }
                        }
                        Err(e) => screen.message(Message::error(number::COMMAND, e)),
                    }
                    se.flush();
                }
                continue;
            }
            Input::Shell { id, output, status } => {
                service.shell_ended(&mut se, &dir, &load_profile, id, &output, status);
                se.flush();
                continue;
            }
            // The CPC's own inputs, which come to its queue (D224).
            _ => continue,
        };
        screen.entered(&line);
        let result = console::execute(&mut se, &dir, &load_profile, &line);
        if typed && !matches!(result, Ok(Action::Quit { .. })) {
            question.typed(&line);
        }
        match result {
            // A quit typed while a system is up asks once (D183 Q2).
            Ok(Action::Quit { force }) => {
                let up = if force || !typed { None } else { se.up() };
                if question.quit(force, typed, up.is_some()) {
                    break;
                }
                screen.message(Question::asking(&up.unwrap_or_default()));
            }
            // The usage counts the load's system reset kept (D197, FE0231W).
            Ok(Action::Load(order)) => match service.load(&mut se, &dir, &order, scripted, true) {
                Ok(standing) => {
                    se.end_wait("`load` has loaded");
                    se.loaded();
                    if let Some(serving) = &serving {
                        serving.loaded(&order.name);
                    }
                    for w in standing {
                        screen.message(w);
                    }
                }
                Err(e) => screen.message(Message::error(number::COMMAND, e)),
            },
            // A system reset ends the load script (D185 Q6); the usage
            // counts it kept (D197, FE0231W).
            Ok(Action::Reset { message, standing }) => {
                screen.message(message);
                service.end_load_script("a system reset");
                for w in standing {
                    screen.message(w);
                }
            }
            Ok(Action::Continue(Some(m))) => screen.message(m),
            Ok(Action::Continue(None)) => {}
            Ok(Action::Script(script)) => screen.message(service.script(script)),
            Ok(Action::Shell(command)) => service.shell(&dir, command),
            Err(e) => screen.message(Message::error(number::COMMAND, e)),
        }
        se.flush();
        se.end_wait_if_overtaken();
        // A command may change a test indicator (D218 Q8).
        se.touch();
    }
    // Ctrl-C and the signals during the end name what is not closed yet.
    // At once, so that a signal that comes while the SE's job ends does not
    // count as what ended a run that a quit has ended (D266).
    end.begin();
    // The SE's power off ends its job before the run ends (D229 step
    // 3e).
    if let Some(s) = &serving {
        s.settle();
    }
    // The load script ends with the run (D185 Q6).
    service.end_load_script("the run ends");
    // Begun by a signal while a system is up: it is warned of, and the
    // exit code says so (D266).
    let still_up = if end.interrupted() {
        se.still_up(|| {
            if let Some(s) = &serving {
                s.settle();
            }
        })
    } else {
        None
    };
    if let Some(state) = &still_up {
        screen.message(ending::still_up(state));
    }
    let seconds = started.elapsed().as_secs_f64();
    let steps = up.progress.load(std::sync::atomic::Ordering::Relaxed);
    screen.message(Message::info(
        number::STEPS,
        format!(
            "{steps} steps in {seconds:.3} s ({:.1} million per second)",
            steps as f64 / seconds.max(1e-9) / 1e6
        ),
    ));
    // The CPUs end, the devices write, drain and close their media; a
    // medium that cannot take its changes ends the run with failure.
    let failed = se.failed();
    let closing = Arc::clone(&end);
    let unwritten = se.power_off(Box::new(move |address| closing.closed(address)));
    drop(se);
    Ok(if failed || unwritten {
        ExitCode::FAILURE
    } else if still_up.is_some() {
        ExitCode::from(ending::STILL_UP)
    } else {
        ExitCode::SUCCESS
    })
}

/// `ferrite cpc <name|cpc-directory> [--reset <profile>] [--iocds <slot>]
/// [--as-built]`: the CPC process ([`ferrite::cpc`]), its build named
/// first (FE0004I), then the directory where a CPC's name was given
/// (FE0845I); `--iocds` names an IOCDS slot instead of the reset
/// profile's, as its SE does for a power-on reset that names one (D229
/// step 3c), and `--as-built` takes the slot's IOCDS as it is built, as
/// its SE starts it after building the slot where it has to (D242 Q4).
fn cpc(args: &[String]) -> Result<ExitCode, String> {
    let mut dir = None;
    let mut reset = "default".to_string();
    let mut iocds = ferrite::SlotChoice::default();
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--reset" => reset = it.next().ok_or_else(whole)?.clone(),
            "--iocds" => iocds.slot = Some(it.next().ok_or_else(whole)?.clone()),
            "--as-built" => iocds.as_built = true,
            _ if dir.is_none() => dir = Some(a.clone()),
            _ => return Err(whole()),
        }
    }
    let dir = dir.ok_or_else(whole)?;
    let say = |m: &Message| {
        use std::io::Write;
        let _ = writeln!(std::io::stderr().lock(), "{m}");
    };
    say(&Message::info(number::BUILD, ferrite::version::line()));
    let path = ferrite::systems::cpc_dir(&dir)?;
    if let Some(m) = ferrite::systems::taken(&dir, &path) {
        say(&m);
    }
    let dir = CpcDirectory::open(&path)?;
    Ok(if ferrite::cpc::serve(dir, &reset, &iocds)? {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    })
}

/// `ferrite se <name|cpc-directory> [--new-token]`: the Support Element's
/// process ([`ferrite_se_server`], D229 step 3), its build named first
/// (FE0004I), the directory where a CPC's name was given (FE0845I), then where it listens (FE0801I, FE0802W), where its token is
/// (FE0840I, the token itself with it where standard error is a terminal;
/// a new one with `--new-token`, D248) and the CPC process it took over
/// (FE0804I). It is recorded for the user's programs while it runs (D251
/// M2). It starts the CPC process as this executable's `ferrite cpc`
/// at a power-on reset, and serves until it is ended.
fn se(args: &[String]) -> Result<ExitCode, String> {
    let (dir, new_token) = match args {
        [dir] => (dir, false),
        [dir, flag] | [flag, dir] if flag == "--new-token" => (dir, true),
        _ => return Err(whole()),
    };
    let say = |m: &dyn std::fmt::Display| {
        use std::io::Write;
        let _ = writeln!(std::io::stderr().lock(), "{m}");
    };
    say(&Message::info(number::BUILD, ferrite::version::line()));
    let path = ferrite::systems::cpc_dir(dir)?;
    if let Some(m) = ferrite::systems::taken(dir, &path) {
        say(&m);
    }
    // In full, for the SE's own files, its CPC process and what the API
    // says of a path: `V1` alone tells neither the home nor its libraries.
    let path = std::path::absolute(&path).map_err(|e| format!("{}: {e}", path.display()))?;
    let directory = CpcDirectory::open(&path)?;
    let exe = std::env::current_exe().map_err(|e| format!("the ferrite executable: {e}"))?;
    let starter = ferrite_se_server::Processes::new(exe, directory.path.clone())
        .map_err(|e| format!("the CPC process's files: {e}"))?;
    let commit = ferrite::version::COMMIT;
    let mut config = ferrite_se_server::Config::of(
        &directory,
        ferrite::version::PACKAGE,
        (commit != "unknown").then_some(commit),
    );
    config.settings = ferrite_system::storage::settings();
    config.new_token = new_token;
    config.show_token = std::io::stderr().is_terminal();
    config.records = ferrite_system::places::run(ferrite_system::places::env);
    let (server, said) =
        ferrite_se_server::Server::bind(&config, Box::new(starter)).map_err(|m| m.to_string())?;
    for m in &said {
        say(m);
    }
    unrecord_at_end(Arc::clone(server.running()))?;
    server.serve();
    Ok(ExitCode::SUCCESS)
}

/// Removes the record of `ferrite se` ([`ferrite_se_server::Running`]) when
/// SIGTERM, or Ctrl-C at its terminal, ends it, as it would without this.
/// SIGINT is taken only where standard input is a terminal: a shell without
/// job control starts a command with `&` with SIGINT ignored and
/// `/dev/null` as its standard input, and one that is taken is ignored no
/// longer; so Ctrl-C ends an SE at a terminal even where its shell ignored
/// SIGINT (`trap '' INT`). SIGHUP is not taken at all, for `nohup`. The
/// record that then stays tells nothing without the SE's lock.
#[cfg(unix)]
fn unrecord_at_end(running: Arc<ferrite_se_server::Running>) -> Result<(), String> {
    use signal_hook::consts::{SIGINT, SIGTERM};
    let mut taken = vec![SIGTERM];
    if std::io::stdin().is_terminal() {
        taken.push(SIGINT);
    }
    let mut signals =
        signal_hook::iterator::Signals::new(taken).map_err(|e| format!("signals: {e}"))?;
    std::thread::Builder::new()
        .name("signals".into())
        .spawn(move || {
            for signal in signals.forever() {
                running.end();
                let _ = signal_hook::low_level::emulate_default_handler(signal);
            }
        })
        .map(|_| ())
        .map_err(|e| format!("the signals' thread: {e}"))
}

/// Removes the record of `ferrite se` when Ctrl-C or Ctrl-Break ends it.
#[cfg(windows)]
fn unrecord_at_end(running: Arc<ferrite_se_server::Running>) -> Result<(), String> {
    ctrlc::set_handler(move || {
        running.end();
        // STATUS_CONTROL_C_EXIT, the exit code without this handler.
        std::process::exit(0xC000_013A_u32 as i32);
    })
    .map_err(|e| format!("Ctrl-C: {e}"))
}

/// `ferrite facilities [<cpc-directory>]`: the facility catalogue, with
/// what a CPC directory installs.
fn facilities(args: &[String]) -> Result<ExitCode, String> {
    let dir = match args {
        [] => None,
        [d] => Some(CpcDirectory::open(Path::new(d))?),
        _ => return Err(whole()),
    };
    print!("{}", facilities_report(dir.as_ref())?);
    Ok(ExitCode::SUCCESS)
}

/// The summary line of an IOCDS.
fn summary(io: &iocp::Iocds) -> String {
    format!(
        "IOCDS {}: {} channel paths, {} control units, {} devices",
        io.name.trim(),
        io.paths.len(),
        io.control_units.len(),
        io.devices.len()
    )
}

/// IOCP's return code: 0, 4 with warnings, 8 with errors (no IOCDS).
fn return_code(iocds: Option<&iocp::Iocds>, messages: &[iocp::Message]) -> ExitCode {
    match iocds {
        Some(_) if messages.is_empty() => ExitCode::SUCCESS,
        Some(_) => ExitCode::from(4),
        None => ExitCode::from(8),
    }
}

/// The CPC directory and slot of `ferrite iocp build|report`: the slot of
/// the default reset profile unless one is given.
fn cpc_slot(args: &[String]) -> Result<(CpcDirectory, String), String> {
    let (dir, slot) = match args {
        [dir] => (dir, None),
        [dir, slot] => (dir, Some(slot.clone())),
        _ => return Err(whole()),
    };
    let dir = CpcDirectory::open(Path::new(dir))?;
    let slot = match slot {
        Some(s) => s,
        None => dir.reset_profile("default")?.iocds,
    };
    ferrite::slot_name(&slot)?;
    Ok((dir, slot))
}

/// `ferrite iocp`: a check of a source, writing nothing (IOCP's
/// WRTCDS=NO), with `--report` its listing and reports; `build`, a slot's
/// IOCDS built from its source and written with its report (WRTCDS=);
/// `report`, the reports of a slot's stored IOCDS (REPORT=; D223 Q8).
fn compile(args: &[String]) -> Result<ExitCode, String> {
    match args {
        [build, rest @ ..] if build == "build" => {
            let (dir, slot) = cpc_slot(rest)?;
            let b =
                ferrite_se::iocds::build(&dir, &slot, ferrite::VERSION, ferrite_se::iocds::now())?;
            for m in &b.messages {
                println!("{m}");
            }
            if let Some(e) = &b.unwritten {
                return Err(format!("IOCDS {slot} or its report not written: {e}"));
            }
            if let Some(io) = &b.iocds {
                println!("{}", summary(io));
                println!(
                    "IOCDS {slot} written: {} and {}",
                    dir.slot_file(&slot, "iocds").display(),
                    dir.slot_file(&slot, "report").display()
                );
            } else {
                println!("IOCDS {slot} not written: the source has errors; the slot is as it was");
            }
            Ok(return_code(b.iocds.as_ref(), &b.messages))
        }
        [report, rest @ ..] if report == "report" => {
            let (dir, slot) = cpc_slot(rest)?;
            let stored = dir.read_slot_file(&slot, "iocds")?;
            let source = dir.read_slot_file(&slot, "iocp")?;
            use ferrite_se::iocds::{Slot, Source, examine};
            match examine(stored.as_deref(), source.as_deref().map(str::as_bytes)) {
                Slot::Empty { .. } => Err(format!(
                    "IOCDS {slot} is empty: build it with ferrite iocp build"
                )),
                Slot::Unusable(why) => Err(ferrite::unusable(&slot, &why)),
                Slot::Built { stored, source } => {
                    if source == Source::Changed {
                        eprintln!(
                            "{slot}.iocp has changed since the IOCDS was built at {}: the \
                             report is of the IOCDS",
                            stored.generated.at
                        );
                    }
                    let now = ferrite_se::iocds::now();
                    let heading = ferrite_se::report::Heading {
                        version: ferrite::VERSION,
                        at: &now,
                        input: ferrite_se::report::Input::Slot {
                            slot: &slot,
                            written: &stored.generated.at,
                        },
                    };
                    print!(
                        "{}",
                        ferrite_se::report::report(&heading, None, Some(&stored.iocds))
                    );
                    Ok(ExitCode::SUCCESS)
                }
            }
        }
        _ => {
            let (file, report) = match args {
                [file] => (file, false),
                [file, flag] | [flag, file] if flag == "--report" => (file, true),
                _ => return Err(whole()),
            };
            let source = std::fs::read_to_string(file).map_err(|e| format!("{file}: {e}"))?;
            let (iocds, messages) = iocp::compile(&source);
            if report {
                let now = ferrite_se::iocds::now();
                let heading = ferrite_se::report::Heading {
                    version: ferrite::VERSION,
                    at: &now,
                    input: ferrite_se::report::Input::Cards,
                };
                print!(
                    "{}",
                    ferrite_se::report::report(
                        &heading,
                        Some((&source, &messages)),
                        iocds.as_ref()
                    )
                );
            } else {
                for m in &messages {
                    println!("{m}");
                }
            }
            if let Some(io) = &iocds {
                println!("{}", summary(io));
            }
            Ok(return_code(iocds.as_ref(), &messages))
        }
    }
}

/// `ferrite --version`: the build's line on standard output.
fn version() -> Result<ExitCode, String> {
    tell(&ferrite::version::line())
}

/// The message of an error that ends the command: the error itself where
/// it is a message already, else FE0001E.
fn failure(e: &str) -> String {
    if ferrite::message::is_message(e) {
        e.to_string()
    } else {
        Message::error(number::FAILED, e).to_string()
    }
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if matches!(args.first().map(String::as_str), Some("run" | "cpc" | "se")) {
        ferrite::descriptors::raise();
    }
    let result = match args.first().map(String::as_str) {
        command if asks_for_help(&args) => tell(&usage(command)),
        Some("run") => run(&args[1..]),
        Some("cpc") => ferrite::systems::command(&args[1..]).unwrap_or_else(|| cpc(&args[1..])),
        Some("image") => ferrite::images::command(&args[1..]),
        Some("templates") => ferrite::systems::templates(&args[1..]),
        Some("systems") => ferrite::systems::systems(&args[1..]),
        Some("se") => se(&args[1..]),
        Some("iocp") => compile(&args[1..]),
        Some("dasd") => ferrite::dasd::command(&args[1..]),
        Some("import") => ferrite::import::command(&args[1..]),
        Some("facilities") => facilities(&args[1..]),
        Some("--version" | "-V") if args.len() == 1 => version(),
        _ => Err(whole()),
    };
    result.unwrap_or_else(|e| {
        // Not a panic when standard error is gone, as after SIGHUP.
        use std::io::Write;
        let _ = writeln!(std::io::stderr().lock(), "{}", failure(&e));
        ExitCode::FAILURE
    })
}
