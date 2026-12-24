//! Scripts: `script FILE` runs a file of steps in the background, so that
//! a DIAGNOSE X'008' that starts one completes at once (the messages a
//! script waits for come only while the system goes
//! on). A step a line, leading and trailing blanks ignored:
//!
//! - an operator command, as the operator types it, `/text` for the
//!   integrated console included; it goes to the service element as the
//!   operator's, so a script may give the commands that control the
//!   machine, which DIAGNOSE X'008' may not;
//! - `pause N`: N seconds, a decimal fraction allowed;
//! - `wait TEXT [SECONDS]`: until a line that contains TEXT (ASCII case
//!   ignored) has been shown since the last command before it began
//!   (before the first command: since the script was started; D108)
//!   ([`crate::transcript`]): what the integrated console printed or a
//!   message of Ferrite's. A pause or a wait between does not move that
//!   beginning, so a reply to the command counts however soon it comes.
//!   TEXT in double quotes may end with a number;
//!   unquoted, a last word that is a number is SECONDS. Without SECONDS
//!   it waits as long as it takes; when SECONDS pass first, the script
//!   ends (FE0312E);
//! - `reply TEXT ANSWER`: from here to the script's end, each question
//!   that the system numbers and that contains TEXT, in ASCII case ignored
//!   or in double quotes with blanks, as MVS's `*00 IKT010D ...`, is
//!   answered while the script waits or pauses, by `/R 00,ANSWER`
//!   ([`Replies`]); such an answer is no command that a `wait` looks from;
//! - empty lines and lines that begin with `#`: nothing.
//!
//! Each step is shown as it begins (FE0311I). A command that fails is
//! shown as the operator's are, and the script goes on.
//!
//! A load profile's `script` (D185) is a load script: the
//! service element reads it for each load that runs it and starts it once
//! the load has been initiated; its waits look from the moment before the
//! load began, as from a first command (D108). It may not give `load` or
//! `script` ([`for_load`]). A new load, a system reset and the end of the
//! run end it ([`Control`]); a re-IPL that the system does by itself is
//! no load of Ferrite's and does not.

use std::cell::Cell;
use std::sync::Arc;
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::mpsc::Sender;
use std::time::Instant;

use ferrite_cpc::Input;

use ferrite_command::script::Replies;
pub use ferrite_command::script::{Script, Step, for_load};

use crate::message::{Message, number};
use crate::screen::Screen;
use crate::transcript::Waited;

/// Whether a script runs, has come to its end by itself, or was ended by
/// the service element (a load script, D185).
#[derive(Debug, Default)]
pub struct Control(AtomicU8);

const RUNNING: u8 = 0;
const FINISHED: u8 = 1;
const ENDED: u8 = 2;

impl Control {
    /// The service element ends the script: whether it still ran. Its
    /// waits and pauses end when the transcript wakes them
    /// ([`crate::transcript::Transcript::wake`]); it gives no command
    /// more.
    pub fn end(&self) -> bool {
        self.0
            .compare_exchange(RUNNING, ENDED, Ordering::SeqCst, Ordering::SeqCst)
            .is_ok()
    }

    /// The script has come to its end by itself: whether the service
    /// element had not ended it.
    fn finish(&self) -> bool {
        self.0
            .compare_exchange(RUNNING, FINISHED, Ordering::SeqCst, Ordering::SeqCst)
            .is_ok()
    }

    /// Whether the service element has ended it.
    pub fn ended(&self) -> bool {
        self.0.load(Ordering::SeqCst) == ENDED
    }
}

/// Runs a script that `script` started on a thread of its own: its
/// commands go to `inputs` as the operator's, its steps are shown on
/// `screen`, whose transcript the waits look at. It ends at its end, when
/// a wait times out, or when the service element no longer takes
/// commands.
pub fn start(script: Script, inputs: Sender<Input>, screen: Screen) {
    // A wait before the first command looks from here: what comes while
    // the thread starts counts.
    let started = screen.transcript().mark();
    spawn(
        script,
        None,
        inputs,
        screen,
        started,
        Arc::new(Control::default()),
    );
}

/// Runs a load profile's script, the load script number `id`, as
/// [`start`] runs one (D185): its waits look from `mark`, taken before
/// the load began, and `control` lets the service element end it; its
/// commands carry its number, so that those still on their way when it
/// is ended are dropped.
pub fn start_load(
    script: Script,
    id: u64,
    inputs: Sender<Input>,
    screen: Screen,
    mark: u64,
    control: Arc<Control>,
) {
    spawn(script, Some(id), inputs, screen, mark, control);
}

fn spawn(
    script: Script,
    load: Option<u64>,
    inputs: Sender<Input>,
    screen: Screen,
    started: u64,
    control: Arc<Control>,
) {
    std::thread::spawn(move || {
        run(
            &script,
            |line| inputs.send(Input::Script { load, line }).is_ok(),
            &screen,
            started,
            &control,
        );
    });
}

/// Runs the steps of `script` on this thread: `give` gives a command and
/// tells whether the service element still takes commands; a wait
/// before the first command looks from `started`; once `control` is
/// ended, it ends at once, saying nothing (the service element said why).
fn run(
    script: &Script,
    mut give: impl FnMut(String) -> bool,
    screen: &Screen,
    started: u64,
    control: &Control,
) {
    let name = &script.name;
    let transcript = screen.transcript();
    let say = |text: String| screen.message(Message::info(number::SCRIPT, text));
    let ended = || control.ended();
    // Where the last command began, which a wait looks from (D108). The
    // mark is taken before the command is given, so every line the
    // command causes lies after it, however soon the system answers. A
    // pause or a wait does not move it: the moment one begins is the
    // script thread's and has no order to what the system shows (a
    // reply shown before the thread took a mark for the pause after the
    // command was lost when each step moved it).
    let mut since = started;
    let mut replies = Replies::default();
    // Waits for a line that `wanted` takes, and answers meanwhile.
    let wait = |replies: &mut Replies,
                give: &mut dyn FnMut(String) -> bool,
                since: u64,
                wanted: &dyn Fn(&str) -> bool,
                deadline: Option<Instant>| loop {
        let question = Cell::new(None);
        let seen = |n: u64, line: &str| {
            let Some((_, answer)) = replies.to(n, line) else {
                return n >= since && wanted(line);
            };
            question.set(Some((n, answer)));
            true
        };
        let from = replies.from().map_or(since, |from| from.min(since));
        let waited = transcript.wait_unless(from, &seen, deadline, &ended);
        let Some((n, answer)) = question.take() else {
            return waited;
        };
        replies.answered(n);
        say(format!("script {name}: {answer}"));
        if !give(answer) {
            control.finish();
            return Waited::Ended;
        }
    };
    for (n, step) in &script.steps {
        if ended() {
            return;
        }
        match step {
            Step::Command(line) => {
                since = transcript.mark();
                say(format!("script {name}: {line}"));
                if !give(line.clone()) {
                    control.finish();
                    return;
                }
            }
            Step::Pause(d) => {
                say(format!("script {name}: pause {}", d.as_secs_f64()));
                let deadline = Instant::now().checked_add(*d);
                if wait(&mut replies, &mut give, u64::MAX, &|_| false, deadline) == Waited::Ended {
                    return;
                }
            }
            Step::Wait { text, timeout } => {
                let within = timeout.map_or(String::new(), |t| format!(", {} s", t.as_secs_f64()));
                say(format!("script {name}: wait for {text:?}{within}"));
                let deadline = timeout.and_then(|t| Instant::now().checked_add(t));
                let text_of = text.to_ascii_uppercase();
                let wanted = |line: &str| line.to_ascii_uppercase().contains(&text_of);
                match wait(&mut replies, &mut give, since, &wanted, deadline) {
                    Waited::Seen => {}
                    Waited::Ended => return,
                    Waited::TimedOut => {
                        if control.finish() {
                            screen.message(Message::error(
                                number::SCRIPT_FAILED,
                                format!(
                                    "script {name}, line {n}: {text:?} not seen in {} s; the script ends",
                                    timeout.unwrap_or_default().as_secs_f64()
                                ),
                            ));
                        }
                        return;
                    }
                }
            }
            Step::Reply { text, answer } => {
                say(format!("script {name}: reply {answer} to {text:?}"));
                replies.add(transcript.mark(), *n, text, answer);
            }
        }
    }
    if control.finish() {
        say(format!("script {name} ended"));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use std::time::Duration;

    fn shown(screen: &Screen, text: &str) {
        screen.message(Message::info(number::DISPLAY, text));
    }

    /// Runs `steps` on this thread after the screen showed `before`; the
    /// system answers each command by `answer`, which may show lines at
    /// once, before the script's next step begins, or start a thread
    /// that shows them later: the commands the script gave.
    fn commands(
        before: &[&str],
        steps: Vec<Step>,
        mut answer: impl FnMut(&Screen, &str),
    ) -> Vec<String> {
        let screen = Screen::plain();
        for line in before {
            shown(&screen, line);
        }
        let started = screen.transcript().mark();
        let script = Script {
            name: "t".into(),
            steps: steps.into_iter().enumerate().collect(),
        };
        let mut given = Vec::new();
        run(
            &script,
            |line| {
                answer(&screen, &line);
                given.push(line);
                true
            },
            &screen,
            started,
            &Control::default(),
        );
        given
    }

    /// The system shows `reply` at once when it is given `command`.
    fn replies<'a>(command: &'a str, reply: &'a [&'a str]) -> impl FnMut(&Screen, &str) + 'a {
        move |s, line| {
            if line == command {
                reply.iter().for_each(|r| shown(s, r));
            }
        }
    }

    fn pause(seconds: f64) -> Step {
        Step::Pause(Duration::from_secs_f64(seconds))
    }

    fn wait(text: &str, seconds: f64) -> Step {
        Step::Wait {
            text: text.into(),
            timeout: Some(Duration::from_secs_f64(seconds)),
        }
    }

    fn command(line: &str) -> Step {
        Step::Command(line.into())
    }

    /// The cases of D108. The script runs on the test's thread and the
    /// system's replies are shown while the command is given, before the
    /// next step begins (the case a system that answers at once makes),
    /// so no outcome depends on the order of threads; a wait that is
    /// not to see its text times out in 50 ms.
    #[test]
    fn a_wait_looks_from_the_beginning_of_the_last_command() {
        // What came before the script began does not count, also after a
        // pause.
        let given = commands(
            &["READY"],
            vec![pause(0.01), wait("READY", 0.05), command("next")],
            |_, _| {},
        );
        assert!(given.is_empty(), "{given:?}");
        // A reply to the command before it counts, case ignored.
        let given = commands(
            &[],
            vec![command("first"), wait("ready", 0.05), command("next")],
            replies("first", &["SYSTEM READY"]),
        );
        assert_eq!(given, ["first", "next"]);
        // A pause between does not move the beginning: the reply shown
        // before the pause began counts (when each step moved it, a reply
        // this soon was lost).
        let given = commands(
            &[],
            vec![
                command("first"),
                pause(0.01),
                wait("REPLY", 0.05),
                command("second"),
            ],
            replies("first", &["REPLY"]),
        );
        assert_eq!(given, ["first", "second"]);
        // Nor does a wait between: the second wait sees the reply's first
        // line, shown before the first wait began.
        let given = commands(
            &[],
            vec![
                command("first"),
                wait("$HASP099", 0.05),
                wait("$HASP085", 0.05),
                command("second"),
            ],
            replies("first", &["$HASP085 JES2 TERM", "$HASP099 COMPLETE"]),
        );
        assert_eq!(given, ["first", "second"]);
        // What came before the last command does not count.
        let given = commands(
            &[],
            vec![
                command("first"),
                command("second"),
                wait("REPLY", 0.05),
                command("third"),
            ],
            replies("first", &["REPLY"]),
        );
        assert_eq!(given, ["first", "second"]);
        // A reply from another thread counts whenever it comes: before the
        // pause, during it or during the wait (30 s only against a hang).
        let given = commands(
            &[],
            vec![
                command("first"),
                pause(0.01),
                wait("REPLY", 30.0),
                command("second"),
            ],
            |s, line| {
                if line == "first" {
                    let s = s.clone();
                    std::thread::spawn(move || shown(&s, "REPLY"));
                }
            },
        );
        assert_eq!(given, ["first", "second"]);
    }

    /// `reply` answers the system's question while the script waits, once
    /// and only if it comes; the wait goes on from the command before it.
    #[test]
    fn a_question_answered_while_the_script_waits() {
        let reply = || Step::Reply {
            text: "IKT010D".into(),
            answer: "FSTOP".into(),
        };
        let question = "*03 IKT010D 00001 USERS ACTIVE, REPLY 'SIC' OR 'FSTOP'";
        let system = |s: &Screen, line: &str| match line {
            "/STOP TSO" => s.printed(format!("{question}\n"), false),
            "/R 03,FSTOP" => shown(s, "TSO ENDED"),
            _ => {}
        };
        for waits in [wait("TSO ENDED", 10.0), pause(0.05)] {
            let steps = vec![
                reply(),
                command("/STOP TSO"),
                waits,
                wait("TSO ENDED", 10.0),
                command("next"),
            ];
            let given = commands(&[], steps, system);
            assert_eq!(given, ["/STOP TSO", "/R 03,FSTOP", "next"]);
        }
        // No answer without the question, nor to one from before the step.
        let steps = vec![command("/STOP TSO"), reply(), pause(0.05), command("next")];
        assert_eq!(commands(&[], steps, system), ["/STOP TSO", "next"]);
    }

    /// A wait before the first command looks from where the script was
    /// started, not from where its thread began: what came between counts.
    #[test]
    fn a_first_wait_looks_from_the_start() {
        let screen = Screen::plain();
        let started = screen.transcript().mark();
        shown(&screen, "READY");
        let script = Script {
            name: "t".into(),
            steps: vec![(1, wait("READY", 0.2)), (2, command("next"))],
        };
        let mut given = Vec::new();
        run(
            &script,
            |line| {
                given.push(line);
                true
            },
            &screen,
            started,
            &Control::default(),
        );
        assert_eq!(given, ["next"]);
    }

    /// A load script (D185): one that loads or starts a script is
    /// refused; ended by the service element, it gives no command more,
    /// in a wait or a pause.
    #[test]
    fn a_load_script() {
        let dir = std::env::temp_dir().join(format!("ferrite-load-script-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = |text: &str| {
            let p = dir.join("s.script");
            std::fs::write(&p, text).unwrap();
            for_load(&p, "s.script")
        };
        let s = file("wait \"Change TOD clock\" 60\n/no\n# load\n/load\n").unwrap();
        assert_eq!(s.steps.len(), 3);
        let e = file("/no\n  LOAD default\n").unwrap_err();
        assert!(
            e.starts_with("s.script, line 2: a load profile's script may not load"),
            "{e}"
        );
        let e = file("script other\n").unwrap_err();
        assert!(
            e.contains("line 1: a load profile's script may not start a script"),
            "{e}"
        );
        assert!(file("pause x\n").is_err());
        assert!(
            for_load(&dir.join("none"), "none")
                .unwrap_err()
                .starts_with("none: ")
        );
        let _ = std::fs::remove_dir_all(&dir);
        for second in [
            Step::Wait {
                text: "never".into(),
                timeout: None,
            },
            Step::Pause(Duration::from_secs(600)),
        ] {
            let screen = Screen::plain();
            let control = Arc::new(Control::default());
            let script = Script {
                name: "t".into(),
                steps: vec![(1, command("first")), (2, second), (3, command("third"))],
            };
            let (tx, rx) = std::sync::mpsc::channel();
            let (s, c) = (screen.clone(), Arc::clone(&control));
            let thread = std::thread::spawn(move || {
                run(
                    &script,
                    |line| tx.send(line).is_ok(),
                    &s,
                    s.transcript().mark(),
                    &c,
                )
            });
            assert_eq!(rx.recv().unwrap(), "first");
            assert!(control.end());
            screen.transcript().wake();
            thread.join().unwrap();
            assert!(rx.try_recv().is_err());
            // Ended already: not again.
            assert!(!control.end() && control.ended());
        }
        // Come to its end by itself: no longer to be ended.
        let control = Control::default();
        assert!(control.finish() && !control.end() && !control.ended());
    }
}
