//! The steps of a script, parsed: an operator command as the operator
//! types it, `pause N`, `wait TEXT [SECONDS]`, `reply TEXT ANSWER`, and
//! empty lines and `#` comments, which are nothing. A load profile's
//! script (D185) may not give `load` or `script` ([`for_load`]). The
//! scripts run in `ferrite run` and in the Support Element (D229), each
//! of which gives their commands as the operator's.

use std::path::Path;
use std::time::Duration;

use crate::short;

/// A step of a script.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Step {
    /// An operator command, or `/text`.
    Command(String),
    /// `pause N`.
    Pause(Duration),
    /// `wait TEXT [SECONDS]`.
    Wait {
        /// What a line must contain.
        text: String,
        /// How long at most.
        timeout: Option<Duration>,
    },
    /// `reply TEXT ANSWER`: from here to the script's end, while it waits
    /// or pauses, each question of the system's that contains TEXT is
    /// answered with ANSWER ([`Replies`]).
    Reply {
        /// What the question must contain.
        text: String,
        /// The answer to it.
        answer: String,
    },
}

/// The answers that a script gives by itself (its steps `reply`), to the
/// questions of an operating system that numbers them: MVS's and VS1's
/// `*00 IKT010D ...`, answered by `/R 00,ANSWER`. A script needs them for
/// a question that comes only at times, which a `wait` cannot tell.
#[derive(Debug, Default)]
pub struct Replies {
    steps: Vec<Answer>,
    /// The lines answered.
    answered: Vec<u64>,
}

/// A step `reply` that was carried out.
#[derive(Debug)]
struct Answer {
    /// The first line that counts.
    from: u64,
    /// The step's line in the script.
    step: usize,
    /// The text wanted, in upper case.
    text: String,
    answer: String,
}

impl Replies {
    /// The step `reply text answer` in line `step` of the script, which
    /// looks at the lines numbered `from` and later.
    pub fn add(&mut self, from: u64, step: usize, text: &str, answer: &str) {
        self.steps.push(Answer {
            from,
            step,
            text: text.to_ascii_uppercase(),
            answer: answer.to_string(),
        });
    }

    /// The first line that counts for any; none without a step.
    pub fn from(&self) -> Option<u64> {
        self.steps.iter().map(|a| a.from).min()
    }

    /// The command that answers the line `line`, numbered `n`, where it is
    /// a question that one of the steps answers, and was not answered yet;
    /// with the line of that step.
    pub fn to(&self, n: u64, line: &str) -> Option<(usize, String)> {
        if self.answered.contains(&n) {
            return None;
        }
        // `*` before a question that waits for an action, `@` for a
        // problem program's.
        let line = line.trim_start_matches([' ', '*', '@']);
        let (number, question) = line.split_at_checked(2)?;
        if !number.bytes().all(|b| b.is_ascii_digit()) || !question.starts_with(' ') {
            return None;
        }
        let question = question.to_ascii_uppercase();
        self.steps
            .iter()
            .find(|a| n >= a.from && question.contains(&a.text))
            .map(|a| (a.step, format!("/R {number},{}", a.answer)))
    }

    /// The line numbered `n` has its answer.
    pub fn answered(&mut self, n: u64) {
        self.answered.push(n);
    }
}

/// A script: its name as given, and its steps with their line numbers.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Script {
    /// The file as the command named it.
    pub name: String,
    /// The steps, each with its line number.
    pub steps: Vec<(usize, Step)>,
}

/// Seconds, a decimal fraction allowed.
fn seconds(text: &str) -> Option<Duration> {
    text.parse::<f64>()
        .ok()
        .filter(|s| s.is_finite() && *s >= 0.0)
        .and_then(|s| Duration::try_from_secs_f64(s).ok())
}

/// The steps of a script's text.
pub fn parse(name: &str, source: &str) -> Result<Script, String> {
    let mut steps = Vec::new();
    for (k, line) in source.lines().enumerate() {
        let n = k + 1;
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let (word, rest) = line
            .split_once(char::is_whitespace)
            .map_or((line, ""), |(w, r)| (w, r.trim()));
        let step = if word.eq_ignore_ascii_case("pause") {
            Step::Pause(
                seconds(rest).ok_or_else(|| format!("{name}, line {n}: pause N, N in seconds"))?,
            )
        } else if word.eq_ignore_ascii_case("wait") {
            wait(rest).ok_or_else(|| format!("{name}, line {n}: wait TEXT [SECONDS]"))?
        } else if word.eq_ignore_ascii_case("reply") {
            reply(rest).ok_or_else(|| format!("{name}, line {n}: reply TEXT ANSWER"))?
        } else {
            Step::Command(line.to_string())
        };
        steps.push((n, step));
    }
    Ok(Script {
        name: name.to_string(),
        steps,
    })
}

/// A load profile's script (D185), from `path`, named `name` as the
/// profile names it: read and parsed for one load. It may not give `load`
/// (its load has been initiated when it starts, and a load would end it
/// and load again) nor `script` (a script it started could load and so
/// start it again, without end).
pub fn for_load(path: &Path, name: &str) -> Result<Script, String> {
    let source = std::fs::read_to_string(path).map_err(|e| format!("{name}: {e}"))?;
    let script = parse(name, &source)?;
    for (n, step) in &script.steps {
        let Step::Command(line) = step else { continue };
        let words = short::words(line);
        let word = words.first().copied().unwrap_or_default();
        if word.eq_ignore_ascii_case("load") {
            return Err(format!(
                "{name}, line {n}: a load profile's script may not load; it starts once its load has been initiated"
            ));
        }
        if word.eq_ignore_ascii_case("script") {
            return Err(format!(
                "{name}, line {n}: a load profile's script may not start a script"
            ));
        }
    }
    Ok(script)
}

/// The operands of `wait`.
fn wait(rest: &str) -> Option<Step> {
    let (text, timeout) = if let Some(quoted) = rest.strip_prefix('"') {
        let (text, after) = quoted.split_once('"')?;
        let after = after.trim();
        let timeout = if after.is_empty() {
            None
        } else {
            Some(seconds(after)?)
        };
        (text.to_string(), timeout)
    } else {
        match rest.rsplit_once(char::is_whitespace) {
            Some((text, last)) if seconds(last).is_some() => {
                (text.trim().to_string(), seconds(last))
            }
            _ => (rest.to_string(), None),
        }
    };
    (!text.is_empty()).then_some(Step::Wait { text, timeout })
}

/// The operands of `reply`: TEXT is one word, or in double quotes.
fn reply(rest: &str) -> Option<Step> {
    let (text, answer) = match rest.strip_prefix('"') {
        Some(quoted) => quoted.split_once('"')?,
        None => rest.split_once(char::is_whitespace)?,
    };
    let (text, answer) = (text.to_string(), answer.trim().to_string());
    (!text.is_empty() && !answer.is_empty()).then_some(Step::Reply { text, answer })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_steps_of_a_script() {
        let source = "\
# TK5's shutdown
pause 30
/f bsppilot,shutnow

  wait HASP099 600
wait $HASP085
wait \"RC 0\" 1.5
WAIT \"two words\"
wait disabled wait
Pause 0.5
display psw
reply IKT010D FSTOP
Reply \"SPECIFY SYSTEM PARAMETERS\" CLPA,SQA=2
";
        let s = parse("scripts/shutdown", source).unwrap();
        let wait = |text: &str, timeout: Option<f64>| Step::Wait {
            text: text.into(),
            timeout: timeout.map(Duration::from_secs_f64),
        };
        let reply = |text: &str, answer: &str| Step::Reply {
            text: text.into(),
            answer: answer.into(),
        };
        assert_eq!(
            s.steps,
            vec![
                (2, Step::Pause(Duration::from_secs(30))),
                (3, Step::Command("/f bsppilot,shutnow".into())),
                (5, wait("HASP099", Some(600.0))),
                (6, wait("$HASP085", None)),
                (7, wait("RC 0", Some(1.5))),
                (8, wait("two words", None)),
                (9, wait("disabled wait", None)),
                (10, Step::Pause(Duration::from_millis(500))),
                (11, Step::Command("display psw".into())),
                (12, reply("IKT010D", "FSTOP")),
                (13, reply("SPECIFY SYSTEM PARAMETERS", "CLPA,SQA=2")),
            ]
        );
        for bad in [
            "pause",
            "pause x",
            "pause -1",
            "wait",
            "wait \"x",
            "wait \"\" 5",
            "wait \"x\" y",
            "reply",
            "reply IKT010D",
            "reply \"IKT010D FSTOP",
            "reply \"\" FSTOP",
            "reply \"IKT010D\"",
        ] {
            let e = parse("f", bad).unwrap_err();
            assert!(e.starts_with("f, line 1: "), "{bad}: {e}");
        }
    }

    /// A load script may give what the short forms stand for, and no short
    /// form is a way to `load` or `script`. None stands for these today: this
    /// is for one that would.
    #[test]
    fn the_short_forms_in_a_load_script() {
        let path = std::env::temp_dir().join(format!("ferrite-short-{}", std::process::id()));
        let refused = |line: &str| {
            std::fs::write(&path, line).unwrap();
            for_load(&path, "s").err()
        };
        for word in ["load", "script"] {
            assert!(refused(word).is_some(), "{word}");
        }
        for (command, long) in short::COMMANDS {
            let line = format!("{command} x");
            let full = format!("{} x", long.join(" "));
            assert_eq!(refused(&line), refused(&full), "{line}");
        }
        std::fs::remove_file(&path).unwrap();
    }

    /// A question is answered by its number, once, from its step on.
    #[test]
    fn the_replies_of_a_script() {
        let mut replies = Replies::default();
        assert_eq!(replies.from(), None);
        let question = "*07 IKT010D 00001 USERS ACTIVE, REPLY 'SIC' OR 'FSTOP'";
        assert_eq!(replies.to(5, question), None);
        replies.add(5, 3, "ikt010d", "FSTOP");
        assert_eq!(replies.from(), Some(5));
        assert_eq!(replies.to(4, question), None);
        assert_eq!(replies.to(5, question), Some((3, "/R 07,FSTOP".into())));
        let other = replies.to(6, " 12 IKT010D");
        assert_eq!(other, Some((3, "/R 12,FSTOP".into())));
        for other in [
            "*07 IEA101A SPECIFY SYSTEM PARAMETERS",
            "IKT010D 00001 USERS ACTIVE",
            "R 07,'IKT010D'",
            "IEE600I REPLY TO 07 IS;'IKT010D'",
            "*0",
            "*07",
            "",
        ] {
            assert_eq!(replies.to(6, other), None, "{other}");
        }
        replies.answered(5);
        assert_eq!(replies.to(5, question), None);
        assert!(replies.to(8, question).is_some());
    }
}
