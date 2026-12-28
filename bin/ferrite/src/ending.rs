//! How `ferrite run` ends (D183): when a system is up, what
//! Ctrl-C and the signals do, and the question a `quit` typed by a person
//! asks.
//!
//! A system is up while the CPC is loaded and some CPU is operating (an
//! enabled wait counts) or was stopped by the operator. A disabled wait,
//! a stop by the program, a check-stop (not implemented yet) and a CPC not
//! loaded are not up. While a system is up, Ctrl-C does not end the run,
//! and a `quit` a person typed asks once; SIGTERM, SIGHUP and SIGQUIT end
//! it as `quit force` does, writing and closing the media. Once the end
//! has begun, the first further Ctrl-C or signal names the disk images
//! not closed yet, and the end goes on; the next one ends the process at
//! once, naming them, without closing them. SIGKILL remains the way out
//! if a close hangs.
//!
//! A Ctrl-C before the end is decided by the loop of the commands, when
//! it takes the Ctrl-C from its inputs (D192): whether a
//! system is up is then what the CPUs reported before the Ctrl-C came,
//! since a CPU reports that it runs before its first instruction, on the
//! same queue. A further Ctrl-C while one has waited [`UNANSWERED`] for
//! the loop ends the run as SIGTERM does: the loop does not answer. The
//! signals and what comes during the end are decided at once, on the
//! thread that takes them.
//!
//! A run that a signal, or such a Ctrl-C, ends while a system is up has
//! an exit code of its own ([`STILL_UP`], D266): its media are in order,
//! but the system may not have been shut down. An end that somebody
//! ordered, by `quit` or by the power-off of the SE of `ferrite run
//! --api`, has not. What began the end decides ([`End::interrupted`]),
//! not the input at which the loop of the commands ends: one that came
//! before the signal can be the one.
//!
//! The CPC process, `ferrite cpc`, ends so as well ([`End::signal`]):
//! having no loop of commands, it takes a Ctrl-C as the signals, each
//! beginning its end, a power-off as by its service element.

use std::collections::{BTreeMap, VecDeque};
use std::path::PathBuf;
use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, Instant};

use ferrite_cpc::Interrupt;

use crate::message::{Message, number};

/// Whether a system is up: the CPC `loaded`, and some CPU `operating`
/// (an enabled wait counts) or `held`, stopped by the operator and still
/// stopped; each slice by CPU address.
pub fn up(loaded: bool, operating: &[bool], held: &[bool]) -> bool {
    loaded && operating.iter().chain(held).any(|&b| b)
}

/// How long a Ctrl-C passed to the loop of the commands waits for it
/// before a further Ctrl-C ends the run without it (D192): longer than a
/// loop that lags on a busy host takes, as long as the end waits for the
/// window to close.
pub const UNANSWERED: Duration = Duration::from_secs(2);

/// The exit code of a process that a Ctrl-C or signal ends at once: 128
/// and the signal's number, as a shell gives it.
pub fn exit_code(i: Interrupt) -> i32 {
    match i {
        Interrupt::HangUp => 129,
        Interrupt::CtrlC => 130,
        Interrupt::Quit => 131,
        Interrupt::Terminate => 143,
    }
}

/// The exit code of a run that a signal ended while a system was up, its
/// media written and closed (D266): 4, as the other commands end with a
/// warning.
pub const STILL_UP: u8 = 4;

/// The warning of such an end, with the state of the CPUs. It comes before
/// the media close and names no exit code: a medium that cannot take its
/// changes, or further signals, can still give the run another one.
pub fn still_up(state: &str) -> Message {
    Message::warning(
        number::STILL_UP,
        format!(
            "a system was still up ({state}) when the run was ended: it may have to recover at its next IPL"
        ),
    )
}

/// What a Ctrl-C or a signal does ([`End::interrupt`]).
#[derive(Debug, PartialEq, Eq)]
pub enum Verdict {
    /// Ctrl-C before the end: the loop of the commands decides it
    /// ([`End::ctrl_c`]), after what came before it on its inputs.
    Pass,
    /// Ctrl-C while a system is up: the run goes on, and the operator is
    /// told how to end it.
    Warn(Message),
    /// The end of the run begins now, as `quit force`; the operator is
    /// told so ([`ending`]).
    Begin,
    /// The end of the run begins now, as `quit force`, since the loop of
    /// the commands has not taken an earlier Ctrl-C (D192); the operator
    /// is told so. The loop ends when it takes that Ctrl-C.
    Unanswered(Message),
    /// The end has begun already, and the operator was told why.
    Begun,
    /// The end goes on, and the operator is told what it has not closed.
    GoOn(Message),
    /// The process ends at once with this exit code, without closing what
    /// the message names.
    Exit(i32, Message),
}

#[derive(Debug, Default)]
struct State {
    /// The Ctrl-Cs and signals since the end began; none before.
    ending: Option<u32>,
    /// A signal or an unanswered Ctrl-C began the end ([`End::interrupted`]).
    interrupted: bool,
    /// When each Ctrl-C passed to the loop of the commands and not taken
    /// by it yet came, the oldest first.
    passed: VecDeque<Instant>,
    /// The disk images the run writes that are not closed yet, by I/O
    /// address.
    open: BTreeMap<u16, PathBuf>,
}

impl State {
    /// A signal or an unanswered Ctrl-C begins the end.
    fn interrupted_now(&mut self) {
        self.ending = Some(0);
        self.interrupted = true;
    }
}

/// The end of the run, shared by the loop of the commands, the signals
/// and the window.
#[derive(Debug, Default)]
pub struct End(Mutex<State>);

impl End {
    /// Before the end, with the disk images the run writes, by I/O
    /// address ([`crate::PoweredOn::written`]).
    pub fn new(open: BTreeMap<u16, PathBuf>) -> Self {
        Self(Mutex::new(State {
            open,
            ..State::default()
        }))
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// The end begins, if it has not.
    pub fn begin(&self) {
        let mut s = self.state();
        if s.ending.is_none() {
            s.ending = Some(0);
        }
    }

    /// Whether the end has begun.
    pub fn begun(&self) -> bool {
        self.state().ending.is_some()
    }

    /// Whether a signal, or a Ctrl-C that the loop of the commands did not
    /// answer, began the end, whether a system was up or not. Not an order
    /// ([`Self::begin`]), nor a Ctrl-C that the loop took while no system
    /// was up ([`Self::ctrl_c`]): what comes up after it changes nothing.
    pub fn interrupted(&self) -> bool {
        self.state().interrupted
    }

    /// The device at an I/O address has closed its medium.
    pub fn closed(&self, address: u16) {
        self.state().open.remove(&address);
    }

    /// The disk images the run writes that are not closed yet, by I/O
    /// address and file; none when each is closed.
    pub fn not_closed(&self) -> Option<String> {
        let s = self.state();
        (!s.open.is_empty()).then(|| open(&s.open))
    }

    /// A Ctrl-C or a signal: what it does now. Before the end, a Ctrl-C
    /// is passed to the loop of the commands ([`Verdict::Pass`]), unless
    /// one passed before has waited [`UNANSWERED`] for it.
    pub fn interrupt(&self, i: Interrupt) -> Verdict {
        self.interrupt_at(i, Instant::now())
    }

    /// A Ctrl-C or a signal where no loop of commands decides a Ctrl-C,
    /// as in the CPC process (`ferrite cpc`, D229 step 2): before the end
    /// each begins it ([`Verdict::Begin`]); during the end as
    /// [`Self::interrupt`].
    pub fn signal(&self, i: Interrupt) -> Verdict {
        {
            let mut s = self.state();
            if s.ending.is_none() {
                s.interrupted_now();
                return Verdict::Begin;
            }
        }
        self.interrupt(i)
    }

    /// [`Self::interrupt`] at the time `now`.
    fn interrupt_at(&self, i: Interrupt, now: Instant) -> Verdict {
        let mut s = self.state();
        match s.ending {
            None if i == Interrupt::CtrlC => match s.passed.front() {
                Some(&first) if now.saturating_duration_since(first) >= UNANSWERED => {
                    s.interrupted_now();
                    Verdict::Unanswered(Message::info(
                        number::ENDING,
                        format!(
                            "Ctrl-C again: the commands do not answer (an earlier Ctrl-C has waited {:.1} s for them): the run ends as quit force does, writing and closing the media",
                            now.saturating_duration_since(first).as_secs_f64()
                        ),
                    ))
                }
                _ => {
                    s.passed.push_back(now);
                    Verdict::Pass
                }
            },
            None => {
                s.interrupted_now();
                Verdict::Begin
            }
            Some(n) => {
                s.ending = Some(n + 1);
                let open = open(&s.open);
                if n == 0 {
                    Verdict::GoOn(Message::warning(
                        number::END_GOES_ON,
                        if s.open.is_empty() {
                            format!(
                                "{} during the end: the run ends; no disk image is open",
                                i.name()
                            )
                        } else {
                            format!(
                                "{} during the end: the end goes on writing and closing the media; disk images not closed yet: {open}; once more ends the run at once without closing them",
                                i.name()
                            )
                        },
                    ))
                } else {
                    Verdict::Exit(
                        exit_code(i),
                        Message::error(
                            number::ENDED_AT_ONCE,
                            if s.open.is_empty() {
                                format!(
                                    "{} again: the run ends at once; no disk image is open",
                                    i.name()
                                )
                            } else {
                                format!(
                                    "{} again: the run ends at once; disk images not closed: {open}; ferrite dasd check tells what each needs",
                                    i.name()
                                )
                            },
                        ),
                    )
                }
            }
        }
    }

    /// A Ctrl-C that [`Self::interrupt`] passed, as the loop of the
    /// commands takes it: `up`, the state of the CPUs while a system is
    /// up, as the status line shows it, warns; none begins the end. If a
    /// signal or a Ctrl-C the loop did not answer began the end meanwhile,
    /// it does nothing more ([`Verdict::Begun`]).
    pub fn ctrl_c(&self, up: Option<&str>) -> Verdict {
        let mut s = self.state();
        s.passed.pop_front();
        match (s.ending, up) {
            (Some(_), _) => Verdict::Begun,
            (None, Some(state)) => Verdict::Warn(Message::warning(
                number::CTRL_C_UP,
                format!(
                    "Ctrl-C does not end the run while a system is up ({state}): shut the system down, then quit; quit typed while it is up asks once, quit force ends the run at once"
                ),
            )),
            (None, None) => {
                s.ending = Some(0);
                Verdict::Begin
            }
        }
    }
}

/// The disk images, `address path, ...`.
fn open(images: &BTreeMap<u16, PathBuf>) -> String {
    images
        .iter()
        .map(|(a, p)| format!("{a:03X} {}", p.display()))
        .collect::<Vec<_>>()
        .join(", ")
}

/// The message of an end that a Ctrl-C or a signal begins.
pub fn ending(i: Interrupt) -> Message {
    Message::info(
        number::ENDING,
        format!(
            "{}: the run ends as quit force does, writing and closing the media",
            i.name()
        ),
    )
}

/// The question a `quit` typed by a person asks while a system is up (D183
/// Q2): once; the next line typed, if it is `quit`, ends the run, and
/// any other command drops the question.
#[derive(Debug, Default)]
pub struct Question {
    asked: bool,
}

impl Question {
    /// A `quit` (`force`), `typed` by a person or not (a script, a pipe),
    /// while a system is `up` or not: whether it ends the run now. If not,
    /// it has asked, and the operator is told so with [`Self::asking`].
    pub fn quit(&mut self, force: bool, typed: bool, up: bool) -> bool {
        if force || !typed || !up || self.asked {
            self.asked = false;
            true
        } else {
            self.asked = true;
            false
        }
    }

    /// A line typed that is not `quit`: a command drops the question, an
    /// empty line does not.
    pub fn typed(&mut self, line: &str) {
        if !line.trim().is_empty() {
            self.asked = false;
        }
    }

    /// The question, with the state of the CPUs of the system that is up.
    pub fn asking(state: &str) -> Message {
        Message::warning(
            number::QUIT_ASKS,
            format!(
                "a system is up ({state}): quit again ends the run without the system's shutdown; any other command keeps it running"
            ),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_is_up() {
        // Not loaded: never up.
        assert!(!up(false, &[true], &[false]));
        // Operating (an enabled wait counts), or stopped by the operator.
        assert!(up(true, &[true], &[false]));
        assert!(up(true, &[false], &[true]));
        // A disabled wait, a stop by the program, a check-stop: none.
        assert!(!up(true, &[false], &[false]));
        // Several CPUs: up while any is operating or held.
        assert!(up(true, &[false, true], &[false, false]));
        assert!(up(true, &[false, false], &[false, true]));
        assert!(!up(true, &[false, false], &[false, false]));
    }

    /// What began the end is kept, whatever comes after it (D266).
    #[test]
    fn whether_a_signal_began_the_end() {
        // Ordered; a signal during the end changes nothing.
        let end = End::default();
        assert!(!end.interrupted());
        end.begin();
        end.interrupt(Interrupt::Terminate);
        assert!(!end.interrupted());
        // A signal; the loop then ends at an earlier input.
        for i in [Interrupt::Terminate, Interrupt::HangUp, Interrupt::Quit] {
            let end = End::default();
            assert_eq!(end.interrupt(Interrupt::CtrlC), Verdict::Pass);
            assert!(!end.interrupted());
            assert_eq!(end.interrupt(i), Verdict::Begin);
            assert_eq!(end.ctrl_c(Some("operating")), Verdict::Begun);
            end.begin();
            assert!(end.interrupted(), "{i:?}");
        }
        // A Ctrl-C while no system is up, as the loop found, did not.
        let end = End::default();
        assert_eq!(end.interrupt(Interrupt::CtrlC), Verdict::Pass);
        assert_eq!(end.ctrl_c(None), Verdict::Begin);
        assert!(!end.interrupted());
        // One that warned did not; one that is not answered did.
        let end = End::default();
        let t = Instant::now();
        assert_eq!(end.interrupt_at(Interrupt::CtrlC, t), Verdict::Pass);
        assert!(matches!(end.ctrl_c(Some("operating")), Verdict::Warn(_)));
        assert!(!end.interrupted());
        assert_eq!(end.interrupt_at(Interrupt::CtrlC, t), Verdict::Pass);
        assert!(matches!(
            end.interrupt_at(Interrupt::CtrlC, t + UNANSWERED),
            Verdict::Unanswered(_)
        ));
        assert!(end.interrupted());
    }

    #[test]
    fn ctrl_c_and_the_signals() {
        let end = End::new(BTreeMap::new());
        // Before the end, Ctrl-C is the loop's to decide (D192); up, it
        // warns, again and again.
        for _ in 0..3 {
            assert_eq!(end.interrupt(Interrupt::CtrlC), Verdict::Pass);
            match end.ctrl_c(Some("operating")) {
                Verdict::Warn(m) => {
                    let m = m.to_string();
                    assert!(m.starts_with("FE0222W "), "{m}");
                    assert!(m.contains("(operating)") && m.contains("quit force"), "{m}");
                }
                v => panic!("{v:?}"),
            }
        }
        assert!(!end.begun());
        // SIGTERM, SIGHUP and SIGQUIT end at once, up or not.
        for i in [Interrupt::Terminate, Interrupt::HangUp, Interrupt::Quit] {
            let end = End::new(BTreeMap::new());
            assert_eq!(end.interrupt(i), Verdict::Begin, "{i:?}");
            assert!(end.begun());
        }
        // Not up: Ctrl-C ends.
        assert_eq!(end.interrupt(Interrupt::CtrlC), Verdict::Pass);
        assert_eq!(end.ctrl_c(None), Verdict::Begin);
        assert!(end.begun());
        // Once the end has begun, the thread decides at once.
        assert!(matches!(end.interrupt(Interrupt::CtrlC), Verdict::GoOn(_)));
    }

    /// A Ctrl-C passed to the loop, and a signal the thread took before
    /// the loop took the Ctrl-C: the signal has begun the end; the
    /// Ctrl-C, up or not, does nothing more, and is not counted as one
    /// during the end.
    #[test]
    fn a_signal_before_the_loop_takes_a_ctrl_c() {
        let end = End::new(BTreeMap::new());
        assert_eq!(end.interrupt(Interrupt::CtrlC), Verdict::Pass);
        assert_eq!(end.interrupt(Interrupt::CtrlC), Verdict::Pass);
        assert_eq!(end.interrupt(Interrupt::Terminate), Verdict::Begin);
        assert_eq!(end.ctrl_c(None), Verdict::Begun);
        assert_eq!(end.ctrl_c(Some("operating")), Verdict::Begun);
        assert!(matches!(
            end.interrupt(Interrupt::Terminate),
            Verdict::GoOn(_)
        ));
        assert!(matches!(
            end.interrupt(Interrupt::Terminate),
            Verdict::Exit(143, _)
        ));
    }

    /// A further Ctrl-C while one passed to the loop has waited for it:
    /// below [`UNANSWERED`] it is passed as well; from it on, the run ends
    /// (D192). One the loop has taken does not count.
    #[test]
    fn a_ctrl_c_the_loop_does_not_answer() {
        let ms = Duration::from_millis;
        let t = Instant::now();
        let end = End::new(BTreeMap::from([(0x190, PathBuf::from("vol.cckd"))]));
        // A quick second Ctrl-C goes to the loop too, and both warn.
        assert_eq!(end.interrupt_at(Interrupt::CtrlC, t), Verdict::Pass);
        assert_eq!(
            end.interrupt_at(Interrupt::CtrlC, t + ms(1_999)),
            Verdict::Pass
        );
        assert!(matches!(end.ctrl_c(Some("operating")), Verdict::Warn(_)));
        assert!(matches!(end.ctrl_c(Some("operating")), Verdict::Warn(_)));
        // Taken by the loop: a Ctrl-C long after is passed.
        let t = t + ms(10_000);
        assert_eq!(end.interrupt_at(Interrupt::CtrlC, t), Verdict::Pass);
        assert!(!end.begun());
        // Not taken: the oldest waiting decides, here 2.1 s.
        assert_eq!(
            end.interrupt_at(Interrupt::CtrlC, t + ms(1_500)),
            Verdict::Pass
        );
        match end.interrupt_at(Interrupt::CtrlC, t + ms(2_100)) {
            Verdict::Unanswered(m) => {
                let m = m.to_string();
                assert!(
                    m.starts_with("FE0223I Ctrl-C again: the commands do not answer (an earlier Ctrl-C has waited 2.1 s"),
                    "{m}"
                );
                assert!(m.contains("as quit force does"), "{m}");
            }
            v => panic!("{v:?}"),
        }
        assert!(end.begun());
        // The loop, when it takes the Ctrl-Cs, ends without a word more.
        assert_eq!(end.ctrl_c(Some("operating")), Verdict::Begun);
        // During the end as D183 has it: the images named, then at once.
        match end.interrupt_at(Interrupt::CtrlC, t + ms(3_000)) {
            Verdict::GoOn(m) => assert!(m.to_string().contains("190 vol.cckd"), "{m}"),
            v => panic!("{v:?}"),
        }
        assert!(matches!(
            end.interrupt_at(Interrupt::CtrlC, t + ms(3_100)),
            Verdict::Exit(130, _)
        ));
    }

    #[test]
    fn during_the_end() {
        let images = BTreeMap::from([
            (0x140, PathBuf::from("v140.cckd")),
            (0x141, PathBuf::from("v141.cckd")),
        ]);
        let end = End::new(images);
        assert_eq!(
            end.not_closed().as_deref(),
            Some("140 v140.cckd, 141 v141.cckd")
        );
        // A quit began the end: Ctrl-C no longer warns.
        end.begin();
        end.closed(0x140);
        assert_eq!(end.not_closed().as_deref(), Some("141 v141.cckd"));
        match end.interrupt(Interrupt::CtrlC) {
            Verdict::GoOn(m) => {
                let m = m.to_string();
                assert!(m.starts_with("FE0224W Ctrl-C during the end: "), "{m}");
                assert!(m.contains("not closed yet: 141 v141.cckd;"), "{m}");
                assert!(!m.contains("140"), "{m}");
            }
            v => panic!("{v:?}"),
        }
        // The next one ends at once, with the code of its signal.
        match end.interrupt(Interrupt::Terminate) {
            Verdict::Exit(143, m) => {
                let m = m.to_string();
                assert!(m.starts_with("FE0225E SIGTERM again: "), "{m}");
                assert!(m.contains("not closed: 141 v141.cckd;"), "{m}");
            }
            v => panic!("{v:?}"),
        }
        // All closed: said so.
        let end = End::new(BTreeMap::new());
        assert_eq!(end.not_closed(), None);
        assert_eq!(end.interrupt(Interrupt::HangUp), Verdict::Begin);
        match end.interrupt(Interrupt::HangUp) {
            Verdict::GoOn(m) => assert!(m.to_string().contains("no disk image is open")),
            v => panic!("{v:?}"),
        }
        assert!(matches!(
            end.interrupt(Interrupt::Quit),
            Verdict::Exit(131, _)
        ));
        assert_eq!(exit_code(Interrupt::CtrlC), 130);
        assert_eq!(exit_code(Interrupt::HangUp), 129);
    }

    /// The CPC process: a Ctrl-C begins the end as the signals do; during
    /// it, the first further one names the images not closed, the next
    /// ends at once; a power-off its service element began counts as the
    /// end begun.
    #[test]
    fn the_cpc_process_s_signals() {
        for i in [
            Interrupt::CtrlC,
            Interrupt::Terminate,
            Interrupt::HangUp,
            Interrupt::Quit,
        ] {
            let end = End::new(BTreeMap::from([(0x190, PathBuf::from("vol.cckd"))]));
            assert_eq!(end.signal(i), Verdict::Begin, "{i:?}");
            match end.signal(i) {
                Verdict::GoOn(m) => assert!(m.to_string().contains("190 vol.cckd"), "{m}"),
                v => panic!("{v:?}"),
            }
            assert!(matches!(end.signal(i), Verdict::Exit(c, _) if c == exit_code(i)));
        }
        let end = End::new(BTreeMap::new());
        end.begin();
        assert!(matches!(end.signal(Interrupt::CtrlC), Verdict::GoOn(_)));
    }

    #[test]
    fn the_question_of_quit() {
        let mut q = Question::default();
        // Not up, not typed, or force: at once.
        assert!(q.quit(false, true, false));
        assert!(q.quit(false, false, true));
        assert!(q.quit(true, true, true));
        // Typed while up: asks once; the next quit ends.
        assert!(!q.quit(false, true, true));
        assert!(q.quit(false, true, true));
        // Another command drops the question; an empty line does not.
        assert!(!q.quit(false, true, true));
        q.typed("");
        assert!(q.quit(false, true, true));
        assert!(!q.quit(false, true, true));
        q.typed("display psw");
        assert!(!q.quit(false, true, true));
        // A quit force after the question ends too.
        assert!(q.quit(true, true, true));
        let m = Question::asking("operating").to_string();
        assert!(m.starts_with("FE0221W a system is up (operating): "), "{m}");
    }
}
