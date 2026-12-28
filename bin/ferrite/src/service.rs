//! What the service element does for DIAGNOSE X'008', scripts and host
//! shell commands (D71).
//!
//! DIAGNOSE X'008' ([`ferrite_arch_s370::Diagnose8`]): the command text is
//! translated from EBCDIC, split at X'15' into commands, each trimmed,
//! empty ones skipped. They are carried out in order as the program's
//! ([`Origin::Program`]), each shown first (FE0309I), until one fails: a
//! message of severity E, whose number is the return code (FE0300E for a
//! command that failed, FE0310E for one refused, FE0314E for `sh` while it
//! is off), or a shell command's exit status that is not zero. With a
//! response buffer, the commands' messages go to it, a line each as
//! `ferrite run` shows them, and a shell command's output as it wrote it;
//! without one, they are shown as the operator's. Then the CPU gets the
//! answer.
//!
//! A shell command (`sh`, with `[diag8] shell = true`) runs on a thread of
//! its own, `sh -c` in the CPC directory, standard input empty, standard
//! error with standard output: the service element goes on meanwhile; a
//! DIAGNOSE X'008' that gave it waits for it, as on Hercules. Its output
//! and exit status are shown at its end (FE0313I).
//!
//! A load (D185) runs its load profile's `script`, the load
//! script, as console automation of the service element's, never in the
//! CPC: [`Service::load`] ends the load script that runs, reads the new
//! one, takes the mark its waits look from, loads, and starts it. A load
//! that a script gives runs none: that script drives the console already.
//! A system reset and the end of the run end it too
//! ([`Service::end_load_script`]).

use std::collections::{BTreeMap, VecDeque};
use std::path::Path;
use std::sync::Arc;
use std::sync::mpsc::Sender;

use ferrite_arch_s370::{Diagnose8, NEW_LINE};
use ferrite_control::OrderKind;
use ferrite_cpc::Input;
use ferrite_media::ebcdic;
use ferrite_se::config::CpcDirectory;

use crate::console::{Action, LoadOrder, Orders, Origin, execute_as, load_by};
use crate::message::{Message, Severity, number};
use crate::screen::Screen;
use crate::script::{Control, Script};

/// A DIAGNOSE X'008' in progress.
struct Task {
    /// The CPU and its request's number.
    cpu: u16,
    id: u64,
    /// The commands not yet carried out.
    commands: VecDeque<String>,
    /// The response, if the program gave a buffer.
    response: Option<Vec<u8>>,
    /// The return code.
    code: u32,
}

impl Task {
    fn new(cpu: u16, request: &Diagnose8) -> Self {
        let commands = request
            .text
            .split(|b| *b == NEW_LINE)
            .map(|c| ebcdic::decode(c).trim().to_string())
            .filter(|c| !c.is_empty())
            .collect();
        Self {
            cpu,
            id: request.id,
            commands,
            response: request.buffer.map(|_| Vec::new()),
            code: 0,
        }
    }

    /// Lines for the response, if there is a buffer: true; else false.
    fn respond<'a>(&mut self, lines: impl Iterator<Item = &'a str>) -> bool {
        let Some(response) = &mut self.response else {
            return false;
        };
        for line in lines {
            response.extend(ebcdic::encode(line));
            response.push(NEW_LINE);
        }
        true
    }

    /// A command's message: to the response or shown; one of severity E
    /// ends the commands, its number the return code.
    fn say(&mut self, m: Message, screen: &Screen) {
        let text = m.to_string();
        if !self.respond(text.lines()) {
            screen.message(m.clone());
        }
        if m.severity >= Severity::Error {
            self.fail(u32::from(m.number));
        }
    }

    fn fail(&mut self, code: u32) {
        self.code = code;
        self.commands.clear();
    }
}

/// Who waits for a shell command.
enum Waiter {
    /// The operator (or a script).
    Operator(String),
    /// A DIAGNOSE X'008'.
    Program(Task),
}

/// The load script of the last load (D185).
struct LoadScript {
    /// Its number, which its commands carry.
    id: u64,
    /// The file, as the profile names it.
    name: String,
    /// The load profile.
    profile: String,
    control: Arc<Control>,
}

/// The service element's part for DIAGNOSE X'008', scripts, load scripts
/// and shell commands.
pub struct Service {
    screen: Screen,
    inputs: Sender<Input>,
    /// The shell commands running, by number.
    shells: BTreeMap<u64, Waiter>,
    next: u64,
    /// The load script of the last load, if it had one.
    load_script: Option<LoadScript>,
    /// The number of the last load script.
    load_scripts: u64,
}

impl Service {
    /// Shows on `screen`; the scripts' commands and the shell commands'
    /// ends come back through `inputs`.
    pub fn new(screen: Screen, inputs: Sender<Input>) -> Self {
        Self {
            screen,
            inputs,
            shells: BTreeMap::new(),
            next: 0,
            load_script: None,
            load_scripts: 0,
        }
    }

    /// A load (D185): ends the load script that runs (a new load); reads
    /// the profile's script, unless the load leaves it out (`noscript`,
    /// `--no-script`) or a script gave it (`scripted`); takes the mark the
    /// script's waits look from; loads ([`load_by`]); and starts the
    /// script. The load's message (FE0302I) says what became of the
    /// script, and is shown if `say`; a script that cannot start is
    /// reported (FE0312E), and the load goes on without it. The usage
    /// counts the load's system reset kept (D197, FE0231W).
    pub fn load(
        &mut self,
        cpc: &mut dyn Orders,
        dir: &CpcDirectory,
        order: &LoadOrder,
        scripted: bool,
        say: bool,
    ) -> Result<Vec<Message>, String> {
        self.end_load_script("a new load");
        let script = match &order.profile.script {
            Some(file) if !order.noscript && !scripted => {
                match crate::script::for_load(&dir.resolve(file), file) {
                    Ok(script) => Some(script),
                    Err(e) => {
                        self.screen.message(Message::error(
                            number::SCRIPT_FAILED,
                            format!(
                                "load profile {}: the script does not start: {e}; the load goes on without it",
                                order.name
                            ),
                        ));
                        None
                    }
                }
            }
            _ => None,
        };
        // The load is the script's first command (D108): its waits look
        // at what the system shows from before the load on.
        let mark = self.screen.transcript().mark();
        let (mut m, standing) = load_by(cpc, order)?;
        match (&order.profile.script, &script) {
            (Some(file), Some(_)) => m.text.push_str(&format!(", script {file}")),
            (Some(_), None) => m.text.push_str(", without its script"),
            (None, _) => {}
        }
        if say {
            self.screen.message(m);
        }
        if let Some(script) = script {
            self.load_scripts += 1;
            let id = self.load_scripts;
            let control = Arc::new(Control::default());
            self.screen.message(Message::info(
                number::SCRIPT,
                format!(
                    "load profile {}: script {} started, {} steps",
                    order.name,
                    script.name,
                    script.steps.len()
                ),
            ));
            self.load_script = Some(LoadScript {
                id,
                name: script.name.clone(),
                profile: order.name.clone(),
                control: Arc::clone(&control),
            });
            crate::script::start_load(
                script,
                id,
                self.inputs.clone(),
                self.screen.clone(),
                mark,
                control,
            );
        }
        Ok(standing)
    }

    /// Ends the load script of the last load if it still runs, and says
    /// `why` (FE0316W, D185 Q6): a new load, a system reset, the end of
    /// the run.
    pub fn end_load_script(&mut self, why: &str) {
        if let Some(s) = self.load_script.take()
            && s.control.end()
        {
            self.screen.transcript().wake();
            self.screen.message(Message::warning(
                number::LOAD_SCRIPT_ENDED,
                format!(
                    "script {} of the load by profile {} ended: {why}",
                    s.name, s.profile
                ),
            ));
        }
    }

    /// Whether a script's command line is carried out: not one that the
    /// load script number `load` gave before a new load or a system reset
    /// ended it, still on its way then.
    pub fn current(&self, load: Option<u64>) -> bool {
        load.is_none_or(|id| self.load_script.as_ref().is_some_and(|s| s.id == id))
    }

    /// Runs a script in the background, and says so.
    pub fn script(&self, script: Script) -> Message {
        let m = Message::info(
            number::SCRIPT,
            format!(
                "script {} started, {} steps",
                script.name,
                script.steps.len()
            ),
        );
        crate::script::start(script, self.inputs.clone(), self.screen.clone());
        m
    }

    /// Starts a shell command for the operator.
    pub fn shell(&mut self, dir: &CpcDirectory, command: String) {
        self.start_shell(dir, command.clone(), Waiter::Operator(command));
    }

    fn start_shell(&mut self, dir: &CpcDirectory, command: String, waiter: Waiter) {
        self.next += 1;
        let id = self.next;
        self.shells.insert(id, waiter);
        let inputs = self.inputs.clone();
        let cwd = dir.path.clone();
        std::thread::spawn(move || {
            let (output, status) = run_shell(&command, &cwd);
            let _ = inputs.send(Input::Shell { id, output, status });
        });
    }

    /// A CPU's DIAGNOSE X'008': its commands carried out; the answer
    /// given now, or when a shell command it gave has ended.
    pub fn diagnose(
        &mut self,
        cpc: &mut dyn Orders,
        dir: &CpcDirectory,
        default_load: &str,
        cpu: u16,
        request: &Diagnose8,
    ) {
        self.advance(cpc, dir, default_load, Task::new(cpu, request));
    }

    /// A shell command has ended: its output and status for the operator,
    /// or for the DIAGNOSE X'008' that waits for it, which goes on.
    pub fn shell_ended(
        &mut self,
        cpc: &mut dyn Orders,
        dir: &CpcDirectory,
        default_load: &str,
        id: u64,
        output: &str,
        status: Option<i32>,
    ) {
        // A shell command can have had an SE make its API's token, and the
        // program that gets the output can print it.
        if let Some(log) = self.screen.log() {
            log.keep_out_file();
        }
        let ended = match status {
            Some(s) => Message::info(
                number::SHELL,
                format!("sh: exit status {s}\n{}", output.trim_end()),
            ),
            None => Message::error(number::SHELL_FAILED, output.trim_end().to_string()),
        };
        match self.shells.remove(&id) {
            Some(Waiter::Operator(command)) => {
                let mut m = ended;
                m.text = format!("sh {command}: {}", m.text.trim_end());
                self.screen.message(m);
            }
            Some(Waiter::Program(mut task)) => {
                match status {
                    Some(s) => {
                        if !task.respond(output.lines()) {
                            self.screen.message(ended);
                        }
                        if s != 0 {
                            task.fail(s as u32);
                        }
                    }
                    None => task.say(ended, &self.screen),
                }
                self.advance(cpc, dir, default_load, task);
            }
            None => {}
        }
    }

    /// Carries out a DIAGNOSE X'008''s commands until they are done, and
    /// answers the CPU ([`OrderKind::Answer`]); or until one starts a
    /// shell command, whose end goes on.
    fn advance(
        &mut self,
        cpc: &mut dyn Orders,
        dir: &CpcDirectory,
        default_load: &str,
        mut task: Task,
    ) {
        let cpus = cpc.cpus();
        while let Some(line) = task.commands.pop_front() {
            let from = if cpus > 1 {
                format!("CPU {:X}: ", task.cpu)
            } else {
                String::new()
            };
            self.screen.message(Message::info(
                number::DIAGNOSE,
                format!("{from}DIAGNOSE X'008': {line}"),
            ));
            match execute_as(cpc, dir, default_load, &line, Origin::Program) {
                Ok(Action::Continue(None)) => {}
                Ok(Action::Continue(Some(m))) => task.say(m, &self.screen),
                Ok(Action::Script(script)) => {
                    let m = self.script(script);
                    task.say(m, &self.screen);
                }
                Ok(Action::Shell(command)) => {
                    self.start_shell(dir, command, Waiter::Program(task));
                    return;
                }
                // Refused to the program (MACHINE_CONTROL).
                Ok(Action::Quit { .. }) => unreachable!("quit is not the program's"),
                Ok(Action::Load(_)) => unreachable!("load is not the program's"),
                Ok(Action::Reset { .. }) => unreachable!("reset is not the program's"),
                Err(e) => task.say(Message::error(number::COMMAND, e), &self.screen),
            }
        }
        let answer = OrderKind::Answer {
            cpu: task.cpu,
            id: task.id,
            code: task.code,
            response: task.response.unwrap_or_default(),
        };
        if let Err(e) = cpc.order(answer) {
            self.screen.message(Message::error(number::COMMAND, e));
        }
    }
}

/// Runs a shell command, `sh -c` in `cwd`: its output (standard error
/// with standard output) and exit status (128 and the signal for one a
/// signal ended); none when it could not be started, the output why.
pub fn run_shell(command: &str, cwd: &Path) -> (String, Option<i32>) {
    let run = std::process::Command::new("sh")
        .arg("-c")
        .arg(format!("exec 2>&1\n{command}"))
        .current_dir(cwd)
        .stdin(std::process::Stdio::null())
        .output();
    match run {
        Ok(out) => {
            let status = out.status.code().unwrap_or_else(|| signal(&out.status));
            (
                String::from_utf8_lossy(&out.stdout).into_owned(),
                Some(status),
            )
        }
        Err(e) => (format!("sh {command}: {e}"), None),
    }
}

#[cfg(unix)]
fn signal(status: &std::process::ExitStatus) -> i32 {
    use std::os::unix::process::ExitStatusExt;
    128 + status.signal().unwrap_or(0)
}

#[cfg(not(unix))]
fn signal(_: &std::process::ExitStatus) -> i32 {
    255
}

#[cfg(test)]
mod tests {
    use super::*;

    /// By `sh`, which Windows does not have.
    #[cfg(unix)]
    #[test]
    fn a_shell_command_runs_in_its_directory() {
        let dir = std::env::temp_dir();
        let (out, status) = run_shell("pwd; echo to-stderr >&2; exit 3", &dir);
        assert_eq!(status, Some(3));
        let lines: Vec<&str> = out.lines().collect();
        assert_eq!(
            std::fs::canonicalize(lines[0]).unwrap(),
            std::fs::canonicalize(&dir).unwrap()
        );
        assert_eq!(lines[1], "to-stderr");
        assert_eq!(run_shell("kill -9 $$", &dir).1, Some(128 + 9));
        let (out, status) = run_shell("true", Path::new("/no/such/directory"));
        assert_eq!(status, None);
        assert!(out.starts_with("sh true: "), "{out}");
    }

    /// The SE API's token that a program gets by its shell command, and
    /// then prints, is not in the log.
    #[test]
    fn a_token_in_a_response_is_not_logged() {
        use ferrite_se_api::token;

        struct Cpc;
        impl Orders for Cpc {
            fn cpus(&self) -> u16 {
                1
            }
            fn order(&mut self, _: OrderKind) -> Result<ferrite_control::ReplyKind, String> {
                Err("no CPC".into())
            }
        }

        let path = std::env::temp_dir().join(format!("ferrite-response-{}", std::process::id()));
        std::fs::create_dir_all(&path).unwrap();
        std::fs::write(
            path.join("cpc.toml"),
            "name = \"T\"\nmodel = \"3033\"\nstorage = 1\n",
        )
        .unwrap();
        let dir = CpcDirectory::open(&path).unwrap();
        let (screen, _) = Screen::plain().logged(&path, "CPC T");
        let (inputs, _ends) = std::sync::mpsc::channel();
        let mut service = Service::new(screen.clone(), inputs);
        let request = Diagnose8 {
            id: 7,
            text: Vec::new(),
            buffer: Some(100),
        };
        service
            .shells
            .insert(1, Waiter::Program(Task::new(0, &request)));

        let token = "0123456789abcdef".repeat(4);
        let file = token::file(&path).unwrap();
        token::write(&file, &token::ApiToken::parse(&token).unwrap()).unwrap();
        service.shell_ended(&mut Cpc, &dir, "", 1, &token, Some(0));
        screen.printed(format!("GOT {token}\n"), false);
        screen.close();
        let log = std::fs::read_to_string(path.join("logs/run.log")).unwrap();
        let _ = std::fs::remove_file(&file);
        let _ = std::fs::remove_dir_all(&path);
        assert!(log.contains("GOT (the SE API's token)\n"), "{log}");
        assert!(!log.contains(&token), "{log}");
    }

    #[test]
    fn the_commands_of_a_request() {
        let text = [
            ebcdic::encode("  display psw "),
            vec![NEW_LINE, NEW_LINE],
            ebcdic::encode("status"),
            vec![NEW_LINE, 0x40, 0x40],
        ]
        .concat();
        let t = Task::new(
            1,
            &Diagnose8 {
                id: 7,
                text,
                buffer: Some(100),
            },
        );
        assert_eq!(t.commands, ["display psw", "status"]);
        assert_eq!((t.cpu, t.id, t.response, t.code), (1, 7, Some(vec![]), 0));
    }
}
