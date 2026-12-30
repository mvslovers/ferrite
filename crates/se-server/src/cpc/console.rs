//! The integrated console (D49, D117) through the SE (D229 step 3b): a
//! line typed and CANCEL, carried out by the CPC process as `ferrite
//! run`'s `/` line and `cancel` are; the lines the console printed, as
//! `console` events and for `consoleOutput`; its PROCEED light and, of a
//! CPC process of version 5, its count typed ahead (draft.9) as
//! `console-read` events.
//!
//! A carrier return ends a line. A line the console has begun and not
//! ended is given when a read begins to wait, as the operator then needs
//! to see it; what the console prints after it on that line is a line of
//! its own.

use std::collections::VecDeque;
use std::sync::Arc;

use ferrite_control::{Backend, ConsoleOutput, ConsoleState, Order, OrderKind, ReplyKind};
use ferrite_se_api::{
    self as api, ConsoleBackend, ConsoleLine, ConsoleRead, DeviceNumber, EventType, LineSource,
    Problem, ProblemType,
};

use super::image::refusal;
use super::{Link, State, message};
use crate::{Se, problem};

/// The lines the SE keeps for `consoleOutput`: the stream has the rest.
const KEPT: usize = 1000;
/// `ferrite run`'s message for the audible alarm (docs/messages.md,
/// FE0503I): the SE says it as the console does.
const ALARM: u16 = 503;
/// The version of the control connection whose CPC process tells the
/// count typed ahead (draft.9).
const TYPED_AHEAD: u32 = 5;

/// The integrated console's lines: the one not ended yet, and the last
/// [`KEPT`] given.
#[derive(Debug, Default)]
pub(crate) struct Lines {
    /// The text of the line begun, and whether the operator typed its
    /// beginning.
    open: Option<(String, bool)>,
    kept: VecDeque<ConsoleLine>,
    /// The PROCEED light, as the last `console-read` event said.
    waiting: bool,
    /// The count typed ahead, as the last `console-read` event said;
    /// `None` while the CPC process does not tell it.
    typed_ahead: Option<u32>,
}

impl Lines {
    /// The keyboard of the console of a CPC process the SE begins to
    /// follow: whether a read waits, and the count typed ahead if the
    /// process tells it.
    pub(crate) fn follow(&mut self, (waiting, typed_ahead): (bool, Option<u32>)) {
        self.waiting = waiting;
        self.typed_ahead = typed_ahead;
    }

    /// The lines that `text`, printed by the console (`typed` by the
    /// operator), ends: each carrier return ends one, the line begun
    /// first.
    fn printed(&mut self, text: &str, typed: bool) -> Vec<(String, bool)> {
        let mut parts = text.split('\n');
        let mut line = self.open.take().unwrap_or((String::new(), typed));
        line.0.push_str(parts.next().unwrap_or_default());
        let mut ended = Vec::new();
        for part in parts {
            ended.push(std::mem::replace(&mut line, (part.to_string(), typed)));
        }
        self.open = (!line.0.is_empty()).then_some(line);
        ended
    }

    /// The line begun, given as it is: a read waits.
    fn begun(&mut self) -> Option<(String, bool)> {
        self.open.take()
    }

    fn keep(&mut self, line: ConsoleLine) {
        self.kept.push_back(line);
        if self.kept.len() > KEPT {
            self.kept.pop_front();
        }
    }

    /// The lines kept whose events follow `since`, oldest first.
    fn since(&self, since: Option<u64>) -> Vec<ConsoleLine> {
        let since = since.unwrap_or(0);
        self.kept
            .iter()
            .filter(|l| l.sequence > since)
            .cloned()
            .collect()
    }
}

/// A console of the path that is not the integrated console the last
/// CPC process named (`console`): 404.
fn not_the_console(device: &DeviceNumber, console: Option<u16>) -> Problem {
    let detail = match console {
        Some(c) => format!(
            "{} is not the integrated console, {}",
            device.0,
            DeviceNumber::new(None, c).0
        ),
        None => "the SE knows no integrated console: no CPC process it served named one".into(),
    };
    problem(ProblemType::NotFound, 404, detail)
}

/// A console as the CPC process said it.
fn console(c: ConsoleState) -> api::Console {
    api::Console {
        device: DeviceNumber::new(None, c.device),
        kind: (!c.device_type.is_empty()).then_some(c.device_type),
        backend: match c.backend {
            Backend::Integrated => ConsoleBackend::Integrated,
            Backend::Telnet => ConsoleBackend::Telnet,
        },
        read_waiting: c.read_waiting,
        typed_ahead: Some(u32::from(c.typed_ahead)),
        connected: c.connected,
    }
}

/// Whether `device` names the integrated console `console`: on channel
/// set 0, as `ferrite run` has it.
fn is_console(device: &DeviceNumber, console: Option<u16>) -> bool {
    match (device.parse(), console) {
        (Some((None | Some(0), number)), Some(c)) => number == c,
        _ => false,
    }
}

impl Se {
    /// What the integrated console at `device` shows: lines it printed
    /// and ended, its PROCEED light and its alarm, published as events;
    /// the lines kept.
    pub(crate) fn console_output(&self, s: &mut State, device: u16, output: ConsoleOutput) {
        let number = DeviceNumber::new(None, device);
        match output {
            ConsoleOutput::Printed { text, typed } => {
                for line in s.lines.printed(&text, typed) {
                    self.publish_line(s, &number, line);
                }
            }
            ConsoleOutput::Proceed(waiting) => {
                s.lines.waiting = waiting;
                if waiting && let Some(line) = s.lines.begun() {
                    self.publish_line(s, &number, line);
                }
                self.publish_read(s, number);
            }
            ConsoleOutput::TypedAhead(n) => {
                s.lines.typed_ahead = Some(u32::from(n));
                self.publish_read(s, number);
            }
            ConsoleOutput::Alarm => self.say(api::Message {
                id: format!("FE{ALARM:04}I"),
                severity: api::Severity::Info,
                text: format!("{}: audible alarm", number.0),
                time: Some(crate::now()),
                cpu: None,
                device: Some(number.clone()),
                acting_user: None,
                request_id: None,
                line: None,
            }),
        }
    }

    /// Publishes the keyboard of the console at `device`: whether a read
    /// waits, and the count typed ahead if the SE knows it.
    fn publish_read(&self, s: &State, device: DeviceNumber) {
        self.events.publish(EventType::ConsoleRead, |e| {
            e.console_read = Some(ConsoleRead {
                device: Some(device),
                waiting: Some(s.lines.waiting),
                typed_ahead: s.lines.typed_ahead,
            });
        });
    }

    /// The keyboard of the integrated console `device` as the SE begins to
    /// follow a CPC process of `version`: of a process it `started`, no
    /// read waits and nothing is typed ahead, and what changes later comes
    /// as events; of a process it takes over, as its consoles say (D241
    /// Q3), since what changed before went to the SE before it. The count
    /// typed ahead only of a process that tells it.
    pub(crate) fn keyboard(
        &self,
        cpc: &dyn Link,
        version: u32,
        device: u16,
        started: bool,
    ) -> (bool, Option<u32>) {
        let told = version >= TYPED_AHEAD;
        if started {
            return (false, told.then_some(0));
        }
        match self.order(cpc, OrderKind::Consoles) {
            Ok(ReplyKind::Consoles(all)) => all
                .iter()
                .find(|c| c.device == device && c.backend == Backend::Integrated)
                .map_or((false, None), |c| {
                    (c.read_waiting, told.then_some(u32::from(c.typed_ahead)))
                }),
            _ => (false, None),
        }
    }

    /// Publishes a line of the console, and keeps it.
    fn publish_line(&self, s: &mut State, device: &DeviceNumber, (text, typed): (String, bool)) {
        let mut line = ConsoleLine {
            // The event it goes out with gives both.
            sequence: 0,
            time: String::new(),
            device: device.clone(),
            source: if typed {
                LineSource::Operator
            } else {
                LineSource::System
            },
            attention: None,
            text,
        };
        let mut kept = None;
        self.events.publish(EventType::Console, |e| {
            line.sequence = e.sequence;
            line.time = e.time.clone();
            kept = Some(line.clone());
            e.console = Some(line);
        });
        if let Some(line) = kept {
            s.lines.keep(line);
        }
    }

    /// Gives the integrated console at `device` the order `kind`, a line
    /// or CANCEL, and says the CPC process's message (FE0502I, FE0510I).
    fn at_console(&self, device: &DeviceNumber, kind: OrderKind) -> Result<(), Problem> {
        self.refresh();
        let cpc = {
            let s = self.state();
            let cpc = self.serving(&s)?;
            if !is_console(device, s.console) {
                return Err(not_the_console(device, s.console));
            }
            cpc
        };
        let reply = cpc
            .order(Order::new(self.next_order(), kind))
            .map_err(|r| refusal(&r))?;
        match reply.kind {
            ReplyKind::Done { messages, .. } => {
                for m in &messages {
                    self.say(message(m));
                }
                Ok(())
            }
            other => Err(crate::failed(format!(
                "the CPC replied to the console's order with {other:?}"
            ))),
        }
    }

    /// `consoleInput` and the stream's `console-input`: a line typed at
    /// the integrated console, ended with END; REQUEST first if no read
    /// waits (D117). Its line comes as a `console` event.
    pub fn console_input(&self, device: &DeviceNumber, text: &str) -> Result<(), Problem> {
        self.at_console(
            device,
            OrderKind::Console {
                text: text.to_string(),
            },
        )
    }

    /// `consoleCancel`: CANCEL at the integrated console.
    pub fn console_cancel(&self, device: &DeviceNumber) -> Result<(), Problem> {
        self.at_console(device, OrderKind::Cancel)
    }

    /// `listConsoles` (D241 Q3): the CPC process's consoles, each with
    /// its keyboard, by its `Consoles`; of a CPC process of the version
    /// before, or without its connection, the integrated console alone as
    /// the SE knows it; none before the power-on reset.
    pub fn consoles(&self) -> Vec<api::Console> {
        let (cpc, ordered) = {
            let s = self.state();
            let Some(h) = &s.held else {
                return Vec::new();
            };
            let ordered = h.protocol.is_some_and(|p| p >= 2) && self.serving(&s).is_ok();
            (Arc::clone(&h.cpc), ordered)
        };
        if ordered && let Ok(ReplyKind::Consoles(all)) = self.order(&*cpc, OrderKind::Consoles) {
            return all.into_iter().map(console).collect();
        }
        let s = self.state();
        s.console
            .filter(|_| s.held.is_some())
            .map(|device| api::Console {
                device: DeviceNumber::new(None, device),
                kind: None,
                backend: ConsoleBackend::Integrated,
                read_waiting: s.lines.waiting,
                typed_ahead: None,
                connected: None,
            })
            .into_iter()
            .collect()
    }

    /// `consoleOutput`: the lines of the integrated console the SE keeps,
    /// those after the event `since`; also when no CPC process serves. A
    /// `since` of another instance than this SE's is 409 `other-instance`.
    pub fn console_lines(
        &self,
        device: &DeviceNumber,
        query: &api::SinceQuery,
    ) -> Result<Vec<ConsoleLine>, Problem> {
        let s = self.state();
        if !is_console(device, s.console) {
            return Err(not_the_console(device, s.console));
        }
        if let (Some(since), Some(other)) = (query.since, &query.instance)
            && other != self.events.instance()
        {
            return Err(problem(
                ProblemType::OtherInstance,
                409,
                format!(
                    "{since} is an event of {other}, and this SE is {}: read again without since",
                    self.events.instance()
                ),
            ));
        }
        Ok(s.lines.since(query.since))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn texts(lines: Vec<(String, bool)>) -> Vec<String> {
        lines.into_iter().map(|(t, _)| t).collect()
    }

    #[test]
    fn a_carrier_return_ends_a_line() {
        let mut l = Lines::default();
        assert_eq!(texts(l.printed("IEA101A SPECIFY", false)), [] as [&str; 0]);
        assert_eq!(
            texts(l.printed(" SYSTEM PARAMETERS\nIEE\n", false)),
            ["IEA101A SPECIFY SYSTEM PARAMETERS", "IEE"]
        );
        // A carrier return on an empty line is an empty line.
        assert_eq!(texts(l.printed("\n", false)), [""]);
        // The line begun is given when a read waits; what follows is a
        // line of its own, the operator's.
        assert!(l.printed("R 00,", false).is_empty());
        assert_eq!(l.begun(), Some(("R 00,".into(), false)));
        assert_eq!(l.begun(), None);
        assert_eq!(l.printed("CLPA\n", true), [("CLPA".into(), true)]);
    }

    #[test]
    fn the_lines_since_an_event() {
        let mut l = Lines::default();
        for n in 1..=(KEPT as u64 + 2) {
            l.keep(ConsoleLine {
                sequence: n,
                time: String::new(),
                device: DeviceNumber::new(None, 9),
                source: LineSource::System,
                attention: None,
                text: String::new(),
            });
        }
        assert_eq!(l.since(None).len(), KEPT);
        assert_eq!(l.since(None)[0].sequence, 3);
        assert_eq!(l.since(Some(KEPT as u64)).len(), 2);
    }

    #[test]
    fn the_integrated_console_by_its_number() {
        let at = |d: &str| DeviceNumber(d.into());
        assert!(is_console(&at("009"), Some(9)));
        assert!(is_console(&at("0:0009"), Some(9)));
        assert!(!is_console(&at("1:009"), Some(9)));
        assert!(!is_console(&at("01F"), Some(9)));
        assert!(!is_console(&at("009"), None));
        assert_eq!(
            not_the_console(&at("01F"), Some(9)).detail.as_deref(),
            Some("01F is not the integrated console, 009")
        );
    }
}
