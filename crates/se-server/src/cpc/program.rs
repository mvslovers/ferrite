//! A program's commands, by DIAGNOSE X'008' (D71): of the
//! operator's commands the SE carries out `script FILE` alone, with which
//! a system shuts itself down. The script is `runScript`'s job, which no
//! client asked for; its file is one of the CPC directory, by a relative
//! path that stays inside it, so that a program starts only what the
//! CPC's user put there, and what it may do is what `runScript`'s may. It
//! is no console's task, so the lockout of disruptive tasks does not
//! touch it (D240 Q2).
//!
//! As in `ferrite run`: the text is EBCDIC, the commands separated by
//! X'15'; they are carried out in order, each said first (FE0309I), until
//! one fails, whose number is the return code; what they say goes to the
//! program's response buffer if it gave one. The return codes: 300 for a
//! script that cannot be read or has no steps, 310 for a path outside the
//! CPC directory, 810 for every other command, and for a script that the
//! SE cannot start, as another disruptive job runs. The SE says what
//! failed as FE0810E, whether there is a buffer or not.
//!
//! The CPU waits for the answer, so it always gets one. The commands are
//! carried out on a thread of their own: they read files and ask the CPC
//! for its state, while the SE goes on to follow its events.

use std::sync::Arc;
use std::thread;

use ferrite_command::console::{Action, Orders, Origin as By, execute_as};
use ferrite_command::message::number as said;
use ferrite_command::short;
use ferrite_control::{self as control, OrderKind, Severity};
use ferrite_media::ebcdic;
use ferrite_se::config::DEFAULT_LOAD;
use ferrite_se_api as api;

use super::script::{NO_STEPS, Ordered};
use super::{Link, message};
use crate::jobs::Origin;
use crate::{Se, number};

/// What separates the commands, and ends each line of the response.
const NEW_LINE: u8 = 0x15;

/// The commands of a DIAGNOSE X'008': its text split at X'15', each
/// trimmed, the empty ones left out.
fn commands(text: &[u8]) -> Vec<String> {
    text.split(|b| *b == NEW_LINE)
        .map(|c| ebcdic::decode(c).trim().to_string())
        .filter(|c| !c.is_empty())
        .collect()
}

/// Whether the command line is `script`, in any case; a short form would
/// count as its command.
fn is_script(line: &str) -> bool {
    short::words(line)
        .first()
        .is_some_and(|w| w.eq_ignore_ascii_case("script"))
}

impl Se {
    /// Carries out the commands `text` of the CPU `cpu`'s DIAGNOSE X'008'
    /// number `id` and answers it; `buffer`, whether the program gave a
    /// response buffer.
    pub(super) fn program(
        self: &Arc<Self>,
        cpc: Arc<dyn Link>,
        cpu: u16,
        id: u64,
        text: Vec<u8>,
        buffer: bool,
    ) {
        let (se, to) = (Arc::clone(self), Arc::clone(&cpc));
        let started = thread::Builder::new()
            .name("program".into())
            .spawn(move || {
                let (code, response) = se.commands_of(cpu, &text);
                se.answer(
                    &*to,
                    cpu,
                    id,
                    code,
                    if buffer { response } else { Vec::new() },
                );
            });
        if let Err(e) = started {
            let code = u32::from(number::PROGRAM_COMMANDS);
            self.say_program(cpu, &format!("no thread for its commands: {e}"), code);
            self.answer(&*cpc, cpu, id, code, Vec::new());
        }
    }

    /// Carries out a program's commands: the return code and the lines of
    /// the response.
    fn commands_of(self: &Arc<Self>, cpu: u16, text: &[u8]) -> (u32, Vec<u8>) {
        let mut response = Vec::new();
        let several = Ordered::new(self).cpus() > 1;
        for line in commands(text) {
            let from = if several {
                format!("CPU {cpu:X}: ")
            } else {
                String::new()
            };
            self.say(api::Message {
                cpu: u8::try_from(cpu).ok().map(api::CpuAddress),
                ..message(&control::Message::info(
                    said::DIAGNOSE,
                    format!("{from}DIAGNOSE X'008': {line}"),
                ))
            });
            let m = self.command_of(cpu, &line);
            for l in m.to_string().lines() {
                response.extend(ebcdic::encode(l));
                response.push(NEW_LINE);
            }
            if m.severity >= Severity::Error {
                let code = u32::from(m.number);
                let why = if m.number == number::PROGRAM_COMMANDS {
                    m.text
                } else {
                    m.to_string()
                };
                self.say_program(cpu, &why, code);
                return (code, response);
            }
        }
        (0, response)
    }

    /// Carries out one command of a program: its message, of severity E
    /// if it failed.
    fn command_of(self: &Arc<Self>, cpu: u16, line: &str) -> control::Message {
        let refused = |why: String| control::Message::error(number::PROGRAM_COMMANDS, why);
        let failed = |why: String| control::Message::error(said::COMMAND, why);
        if !is_script(line) {
            return refused(format!(
                "the SE carries out `script FILE` alone for a program, not `{line}`"
            ));
        }
        let directory = match self.directory() {
            Ok(d) => d,
            Err(e) => return failed(e),
        };
        let mut cpc = Ordered::new(self);
        let script = match execute_as(&mut cpc, &directory, DEFAULT_LOAD, line, By::Program) {
            Ok(Action::Script(script)) => script,
            // The path (FE0310E).
            Ok(Action::Continue(Some(m))) => return m,
            Ok(_) => return failed(format!("`{line}` is no script")),
            Err(e) => return failed(e),
        };
        if script.steps.is_empty() {
            return failed(format!("script {}: {}", script.name, NO_STEPS));
        }
        let name = script.name.clone();
        let by = format!("CPU {cpu:X}");
        match self.start_script(script, true, Some(&by), directory, &Origin::default()) {
            Ok((_, begun)) => begun,
            Err(p) => refused(format!(
                "script {name} does not start: {}",
                p.detail.unwrap_or_default()
            )),
        }
    }

    /// Says why a program's command failed, and its return code (FE0810E).
    fn say_program(&self, cpu: u16, why: &str, code: u32) {
        self.say(api::Message {
            cpu: u8::try_from(cpu).ok().map(api::CpuAddress),
            ..message(&control::Message::error(
                number::PROGRAM_COMMANDS,
                format!("CPU {cpu:X}: DIAGNOSE X'008', return code {code}: {why}"),
            ))
        });
    }

    /// Gives the CPU that waits in DIAGNOSE X'008' its answer.
    fn answer(&self, cpc: &dyn Link, cpu: u16, id: u64, code: u32, response: Vec<u8>) {
        let answer = OrderKind::Answer {
            cpu,
            id,
            code,
            response,
        };
        if let Err(p) = self.give(cpc, self.next_order(), answer) {
            let why = p.detail.unwrap_or_default();
            self.say_program(cpu, &format!("the answer failed: {why}"), code);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_commands_of_a_program() {
        let mut text = ebcdic::encode(" script scripts/shutdown ");
        text.extend([NEW_LINE, NEW_LINE, 0x40, NEW_LINE]);
        text.extend(ebcdic::encode("STATUS"));
        assert_eq!(commands(&text), ["script scripts/shutdown", "STATUS"]);
        assert_eq!(commands(&[]), [""; 0]);
        assert!(is_script("SCRIPT x"));
        assert!(is_script("script"));
        assert!(!is_script("scripts x"));
        assert!(!is_script("/script x"));
    }
}
