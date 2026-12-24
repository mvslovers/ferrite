//! The streams (D246 step 2): `events`, the SE's events as they come,
//! and `console --follow`, a console's last lines and then each new one.
//! Each line is written as it comes, for a person, for a script or as
//! one JSON object a line.
//!
//! A stream runs until it is interrupted (exit code 0, D246 Q2). A
//! stream lost is not opened again: it ends with exit code 3 where the
//! connection was never made, and 4 otherwise, naming the last event
//! seen and the SE's instance, from which `--since` and `--instance`
//! resume it. Events that cannot be had are a gap: a line of its own,
//! and for `console --follow` the console's lines read again.
//!
//! [`show`] is the short one of `do /text --show` (D251 Q6): what the
//! console writes after the text, until it is quiet.

use std::io::{self, Write};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::time::{Duration, Instant};

use ferrite_hmc::inventory::same;
use ferrite_se_api::{
    ConsoleLine, DeviceNumber, Event, EventType, Gap, GapReason, SinceQuery, Topic,
};
use ferrite_se_client::{Client, Events, Item, Lost, Request};
use serde_json::Value;

use crate::args::{DEFAULT_TOPICS, Format};
use crate::commands::{console_device, first_shown, op, or_dash, record, unsent, yes_no};
use crate::interrupt::on_interrupt;
use crate::outcome::{End, Fail, NOT_SENT, Outcome};

/// What the stream's loop takes, in the order it came.
enum Input {
    /// An item of the event stream, boxed as an error frame's problem
    /// is large.
    Item(Box<Item>),
    /// The user interrupted.
    Interrupted,
}

/// What the loop is handed, the stream's own matters taken care of.
enum Next {
    /// The SE answered the subscribe.
    Subscribed,
    /// An event.
    Event(Box<Event>),
    /// Events that cannot be had.
    Gap { sequence: u64, gap: Option<Gap> },
    /// The stream's end.
    End(End),
}

/// An open stream: its items, the SE's instance and the last event seen.
struct Watch {
    input: Receiver<Input>,
    events: Option<Events>,
    /// The SE's instance, once it answered.
    instance: Option<String>,
    /// The last event seen or reflected: the subscribe's, an event's, a
    /// gap's, a read's.
    last: u64,
    /// What follows `--since` where the stream is lost.
    resume: String,
}

impl Watch {
    /// Takes the interrupt and opens the stream with `open`, which hands
    /// each item to the sink it is given.
    fn open(
        resume: String,
        open: impl FnOnce(Box<dyn FnMut(Item) + Send>) -> io::Result<Events>,
    ) -> Result<Self, Fail> {
        let (tx, input) = mpsc::channel();
        let interrupted = tx.clone();
        on_interrupt(move || {
            let _ = interrupted.send(Input::Interrupted);
        })
        .map_err(|e| {
            End::fail(
                Outcome::NotSent,
                format!("not sent, nothing done: the interrupt cannot be taken: {e}"),
            )
        })?;
        let events = open(Box::new(move |item| {
            let _ = tx.send(Input::Item(Box::new(item)));
        }))
        .map_err(|e| End::fail(Outcome::NotSent, format!("not sent, nothing done: {e}")))?;
        Ok(Self {
            input,
            events: Some(events),
            instance: None,
            last: 0,
            resume,
        })
    }

    /// A read reflects the events up to `sequence`: a resume starts
    /// after them, so that no line is written twice.
    fn reflected(&mut self, sequence: u64) {
        self.last = self.last.max(sequence);
    }

    /// Whether the SE has answered the subscribe.
    fn subscribed(&self) -> bool {
        self.instance.is_some()
    }

    /// The next item for the loop.
    fn next(&mut self) -> Next {
        let input = self.input.recv();
        self.taken(input.unwrap_or(Input::Interrupted))
    }

    /// The next item for the loop; `None` where none came until `then`.
    fn next_until(&mut self, then: Instant) -> Option<Next> {
        let wait = then.saturating_duration_since(Instant::now());
        match self.input.recv_timeout(wait) {
            Err(RecvTimeoutError::Timeout) => None,
            input => Some(self.taken(input.unwrap_or(Input::Interrupted))),
        }
    }

    /// The input as the loop has it.
    fn taken(&mut self, input: Input) -> Next {
        let item = match input {
            Input::Item(item) => *item,
            Input::Interrupted => return Next::End(self.quiet()),
        };
        match item {
            Item::Subscribed { subscribed, .. } => {
                self.last = subscribed.sequence;
                self.instance = Some(subscribed.instance);
                Next::Subscribed
            }
            Item::Event(e) => {
                self.last = self.last.max(e.sequence);
                Next::Event(e)
            }
            Item::Gap { sequence, gap } => {
                self.last = sequence;
                Next::Gap { sequence, gap }
            }
            Item::Refused(frame) => {
                let p = &frame.problem;
                let text = p.detail.as_ref().or(p.title.as_ref());
                let end = End::fail(
                    Outcome::Refused,
                    format!("refused: {}", text.map_or("the subscribe", |t| t)),
                )
                .with("problem", serde_json::to_value(p).unwrap_or(Value::Null));
                Next::End(self.ended(end))
            }
            Item::Unreadable { error, .. } => Next::End(self.ended(End::fail(
                Outcome::Invalid,
                format!("an event not of the API: {error}"),
            ))),
            Item::Dropped { cause, .. } => {
                let end = match (&self.instance, cause) {
                    (None, Lost::Open(e)) => End::from(e),
                    (None, cause) => End::fail(
                        Outcome::Unknown,
                        format!("the stream was lost before the SE answered: {cause}"),
                    ),
                    (Some(_), cause) if self.resume.is_empty() => {
                        End::fail(Outcome::Unknown, format!("the stream was lost ({cause})"))
                    }
                    (Some(instance), cause) => End::fail(
                        Outcome::Unknown,
                        format!(
                            "the stream was lost ({cause}): last event {} of SE instance \
                             {instance}; {} --since {} --instance {instance} resumes it",
                            self.last, self.resume, self.last
                        ),
                    )
                    .with("last_event", self.last)
                    .with("instance", instance.clone()),
                };
                Next::End(self.ended(end))
            }
        }
    }

    /// The end by the user, or of standard output: done.
    fn quiet(&self) -> End {
        let mut end = End::ok(Value::Null, String::new(), String::new());
        end.result = None;
        end.streamed = true;
        end
    }

    /// An end: where lines were written, nothing more on standard output.
    fn ended(&self, mut end: End) -> End {
        end.streamed = self.subscribed();
        end
    }

    /// Closes the stream, and ends with `end`.
    fn close(&mut self, end: End) -> End {
        if let Some(events) = self.events.take() {
            events.close();
        }
        end
    }
}

/// Standard output, a line at a time; a line not written (a closed pipe)
/// ends the stream.
struct Out(io::Stdout);

impl Out {
    fn line(&mut self, text: &str) -> bool {
        let mut out = self.0.lock();
        writeln!(out, "{text}").and_then(|()| out.flush()).is_ok()
    }
}

/// An event in a few words, by its type.
fn summary(e: &Event) -> String {
    match &e.kind {
        EventType::Status => e.status.as_ref().map_or_else(String::new, |c| {
            let mut s = c.state.to_string();
            if let Some(j) = &c.busy_job {
                s.push_str(&format!(", busy with job {j}"));
            }
            s
        }),
        EventType::Rate => e
            .rates
            .iter()
            .flatten()
            .map(|r| {
                format!(
                    "cpu {} {}",
                    or_dash(r.cpu),
                    r.mips
                        .map_or_else(|| "-".into(), |m| format!("{m:.1} MIPS"))
                )
            })
            .collect::<Vec<_>>()
            .join(", "),
        EventType::Message => e
            .message
            .as_ref()
            .map_or_else(String::new, |m| format!("{} {}", m.id, m.text)),
        EventType::HardwareMessage => match &e.hardware_message {
            Some(h) => match (&h.added, h.deleted) {
                (Some(a), _) => format!("added {}: {} {}", a.number, a.message.id, a.message.text),
                (None, Some(n)) => format!("deleted {n}"),
                (None, None) => String::new(),
            },
            None => String::new(),
        },
        EventType::Job => e.job.as_ref().map_or_else(String::new, |j| {
            let mut s = format!("job {} {}: {}", j.id, j.state, j.operation);
            if let Some(t) = &j.target {
                s.push_str(&format!(" {t}"));
            }
            s
        }),
        EventType::Console => e
            .console
            .as_ref()
            .map_or_else(String::new, |l| format!("{}: {}", l.device, l.text)),
        EventType::ConsoleRead => e.console_read.as_ref().map_or_else(String::new, |r| {
            format!(
                "{}: read waiting {}, typed ahead {}",
                or_dash(r.device.as_ref()),
                yes_no(r.waiting),
                or_dash(r.typed_ahead)
            )
        }),
        EventType::Device => e.device.as_ref().map_or_else(String::new, |d| {
            let mut s = format!(
                "{} attached {}, ready {}",
                d.number,
                yes_no(d.attached),
                yes_no(d.ready)
            );
            if let Some(m) = &d.medium {
                s.push_str(&format!(", medium {}", m.file.path));
            }
            s
        }),
        EventType::CompareHit => e.compare_hit.as_ref().map_or_else(String::new, |h| {
            let mut s = format!("compare {} on cpu {}", or_dash(h.compare), or_dash(h.cpu));
            if let Some(k) = &h.kind {
                s.push_str(&format!(", {k}"));
            }
            if let Some(a) = &h.address {
                s.push_str(&format!(" at {a}"));
            }
            s
        }),
        EventType::Gap | EventType::Unknown(_) => String::new(),
    }
}

/// An event's line in the format asked for.
fn event_line(e: &Event, format: Format) -> String {
    match format {
        Format::Json => serde_json::to_string(e).expect("an event is written as JSON"),
        Format::Plain => record(&[
            e.sequence.to_string(),
            e.time.clone(),
            e.kind.to_string(),
            e.cpc.clone(),
            or_dash(e.image.as_ref()),
            summary(e),
        ])
        .trim_end_matches('\n')
        .to_owned(),
        Format::Table => format!(
            "{} {} {} {} {}",
            e.sequence,
            e.time,
            e.cpc,
            e.kind,
            summary(e)
        )
        .trim_end()
        .to_owned(),
    }
}

/// A gap's line in the format asked for.
fn gap_line(sequence: u64, gap: Option<&Gap>, format: Format) -> String {
    let reason = gap.map_or_else(|| "-".to_owned(), |g| g.reason.to_string());
    let events = match gap.map(|g| (g.from, g.to)) {
        Some((Some(from), Some(to))) => format!("events {from} to {to}"),
        Some((Some(from), None)) => format!("events from {from}"),
        Some((None, Some(to))) => format!("events to {to}"),
        _ => "events".to_owned(),
    };
    match format {
        Format::Json => {
            let mut o = serde_json::Map::new();
            o.insert("type".into(), "gap".into());
            o.insert("sequence".into(), sequence.into());
            if let Some(Value::Object(g)) = gap.and_then(|g| serde_json::to_value(g).ok()) {
                o.extend(g);
            }
            Value::Object(o).to_string()
        }
        Format::Plain => record(&[
            sequence.to_string(),
            "-".into(),
            "gap".into(),
            "-".into(),
            "-".into(),
            format!("{events} lost ({reason})"),
        ])
        .trim_end_matches('\n')
        .to_owned(),
        Format::Table => format!("{sequence} gap: {events} lost ({reason})"),
    }
}

/// `events [<cpc>]`: the SE's events of `topics` as they come, only
/// `cpc`'s where it is named; after the event `since` where it is given,
/// of `instance` or else of the SE's present instance. An SE that has
/// restarted since `instance` answers with a gap (`instance`).
pub fn events(
    c: &Client,
    format: Format,
    cpc: Option<&str>,
    topics: &[Topic],
    since: Option<u64>,
    instance: Option<&str>,
) -> Result<End, Fail> {
    let instance = match (since, instance) {
        (Some(_), Some(i)) => Some(i.to_owned()),
        (Some(_), None) => Some(c.version()?.instance),
        (None, _) => None,
    };
    let mut resume = "ferritectl events".to_owned();
    if let Some(cpc) = cpc {
        resume.push_str(&format!(" {cpc}"));
    }
    if topics != DEFAULT_TOPICS {
        let names: Vec<&str> = topics.iter().map(Topic::name).collect();
        resume.push_str(&format!(" --topic {}", names.join(",")));
    }
    let topics = topics.to_vec();
    let mut watch = Watch::open(resume, |sink| match (&instance, since) {
        (Some(i), Some(n)) => c.events_since(topics, i, n, sink),
        _ => c.events(topics, sink),
    })?;
    let mut out = Out(io::stdout());
    loop {
        let line = match watch.next() {
            Next::End(end) => return Ok(watch.close(end)),
            Next::Subscribed => continue,
            Next::Event(e) if cpc.is_some_and(|cpc| !same(cpc, &e.cpc)) => continue,
            Next::Event(e) => event_line(&e, format),
            Next::Gap { sequence, gap } => gap_line(sequence, gap.as_ref(), format),
        };
        if !out.line(&line) {
            let end = watch.quiet();
            return Ok(watch.close(end));
        }
    }
}

/// A console line in the format asked for.
fn console_line(line: &ConsoleLine, format: Format) -> String {
    match format {
        Format::Json => serde_json::to_string(line).expect("a console line is written as JSON"),
        Format::Plain => record(&[
            line.sequence.to_string(),
            line.time.clone(),
            line.device.to_string(),
            line.text.clone(),
        ])
        .trim_end_matches('\n')
        .to_owned(),
        Format::Table => line.text.clone(),
    }
}

/// Whether two device numbers name the same device.
fn same_device(a: &DeviceNumber, b: &DeviceNumber) -> bool {
    match (a.parse(), b.parse()) {
        (Some(a), Some(b)) => a == b,
        _ => a.0.eq_ignore_ascii_case(&b.0),
    }
}

/// The console's lines after the event `since` (all it keeps where
/// `None`), and the last event the read reflects.
fn read_console(
    c: &Client,
    cpc: &str,
    device: &str,
    since: Option<u64>,
) -> Result<(Vec<ConsoleLine>, Option<u64>), Fail> {
    let query = SinceQuery {
        since,
        instance: None,
    };
    let request = Request::operation(op("consoleOutput"), &[cpc, device]).query(&query);
    let response = c.send(request)?;
    let all: Vec<ConsoleLine> = response.json()?;
    let newest = all.iter().map(|l| l.sequence).max();
    let reflected = response.event_sequence().into_iter().chain(newest).max();
    Ok((all, reflected))
}

/// The last `lines` of `all` ([`first_shown`]), as written.
fn last_lines(all: &[ConsoleLine], lines: Option<usize>, format: Format) -> Vec<String> {
    let from = first_shown(all, lines, format);
    all[from..]
        .iter()
        .map(|l| console_line(l, format))
        .collect()
}

/// `console <cpc> [<device>] --follow`: the console's last `lines`
/// lines (after the event `since` where it is given, of `instance` or
/// else of the SE's present instance), then each new line as it comes.
/// The lines are read once the stream is subscribed, and an event the
/// read already reflects is not written again. After a gap the console's
/// lines are read again, as it keeps them longer than the SE its events:
/// those after the last line written, or, where the SE has restarted,
/// its last `lines` lines.
pub fn follow(
    c: &Client,
    format: Format,
    cpc: &str,
    device: Option<&str>,
    since: Option<u64>,
    instance: Option<&str>,
    lines: Option<usize>,
) -> Result<End, Fail> {
    let device = console_device(c, cpc, device)?;
    let number = DeviceNumber(device.clone());
    // A resume writes every line after the last one written.
    let resume = format!("ferritectl console {cpc} {device} --follow --lines 0");
    let mut watch = Watch::open(resume, |sink| c.events(vec![Topic::Console], sink))?;
    let mut out = Out(io::stdout());
    // The last event of the lines written: a console event not above it
    // is a line already written.
    let mut read: Option<u64> = None;
    loop {
        let lines_now: Vec<String> = match watch.next() {
            Next::End(end) => return Ok(watch.close(end)),
            Next::Subscribed if read.is_some() => continue,
            Next::Subscribed => {
                // The event `since` of an instance before the SE's
                // restart: the events after it are lost, and the
                // console's lines begin again.
                let restarted = instance.is_some_and(|i| watch.instance.as_deref() != Some(i));
                if restarted {
                    let gap = Gap {
                        reason: GapReason::Instance,
                        from: None,
                        to: None,
                    };
                    let line = gap_line(watch.last, Some(&gap), Format::Table);
                    let _ = writeln!(io::stderr(), "ferritectl: {line}");
                }
                let since = since.filter(|_| !restarted);
                let (all, reflected) = match read_console(c, cpc, &device, since) {
                    Ok(r) => r,
                    Err(end) => {
                        let end = watch.ended(*end);
                        return Ok(watch.close(end));
                    }
                };
                let reflected = reflected.unwrap_or(watch.last);
                watch.reflected(reflected);
                read = Some(reflected);
                last_lines(&all, lines, format)
            }
            Next::Event(e) => {
                let mine = e.kind == EventType::Console
                    && same(&e.cpc, cpc)
                    && read.is_some_and(|r| e.sequence > r);
                match &e.console {
                    Some(l) if mine && same_device(&l.device, &number) => {
                        read = Some(e.sequence);
                        vec![console_line(l, format)]
                    }
                    _ => continue,
                }
            }
            Next::Gap { sequence, gap } => {
                let line = gap_line(sequence, gap.as_ref(), Format::Table);
                let _ = writeln!(io::stderr(), "ferritectl: {line}");
                let Some(last) = read else {
                    continue;
                };
                let restarted = gap
                    .as_ref()
                    .is_some_and(|g| g.reason == GapReason::Instance);
                let since = (!restarted).then_some(last);
                let (all, reflected) = match read_console(c, cpc, &device, since) {
                    Ok(r) => r,
                    Err(end) => {
                        let end = watch.ended(*end);
                        return Ok(watch.close(end));
                    }
                };
                let reflected = reflected.unwrap_or(watch.last);
                watch.reflected(reflected);
                if restarted {
                    read = Some(reflected);
                    last_lines(&all, lines, format)
                } else {
                    read = Some(last.max(reflected));
                    last_lines(&all, Some(0), format)
                }
            }
        };
        for line in &lines_now {
            if !out.line(line) {
                let end = watch.quiet();
                return Ok(watch.close(end));
            }
        }
    }
}

/// How long a console writes nothing before [`show`] ends.
const QUIET: Duration = Duration::from_secs(1);

/// `do /text --show`: sends `input` to the console `device` of the CPC, and
/// shows the lines the console writes from then on, until none came for
/// [`QUIET`] after one, or for `limit` in all. The stream is open before the
/// text is sent, so that no line is missed; where it cannot be had, the text
/// is not sent. Once the SE has the text the command is done, whatever
/// becomes of the lines: standard error says where they may not be all.
pub fn show(
    c: &Client,
    format: Format,
    cpc: &str,
    device: &str,
    input: Request,
    limit: Duration,
) -> Result<End, Fail> {
    let number = DeviceNumber(device.to_owned());
    let mut watch = Watch::open(String::new(), |sink| c.events(vec![Topic::Console], sink))?;
    loop {
        match watch.next() {
            Next::Subscribed => break,
            Next::Event(_) | Next::Gap { .. } => {}
            Next::End(end) => {
                let end = if end.outcome == Outcome::Ok {
                    End::fail(Outcome::NotSent, format!("{NOT_SENT}interrupted"))
                } else {
                    *unsent(Box::new(end), "the console's lines cannot be had")
                };
                return Ok(watch.close(end));
            }
        }
    }
    let status = match c.send(input) {
        Ok(response) => response.status,
        Err(e) => return Ok(watch.close(End::from(e))),
    };
    let note = |text: &str| {
        let _ = writeln!(io::stderr(), "ferritectl: {text}");
    };
    let mut out = Out(io::stdout());
    let mut shown: Vec<ConsoleLine> = Vec::new();
    let mut last = watch.last;
    let ends = Instant::now() + limit;
    let mut quiet = ends;
    loop {
        let lines = match watch.next_until(quiet.min(ends)) {
            None if quiet < ends => break,
            None => {
                let seconds = limit.as_secs_f64();
                note(&if shown.is_empty() {
                    format!(
                        "no line came in {seconds} s; ferritectl console {cpc} shows later ones"
                    )
                } else {
                    format!(
                        "lines still came after {seconds} s; ferritectl console {cpc} shows later \
                         ones"
                    )
                });
                break;
            }
            Some(Next::Subscribed) => continue,
            Some(Next::Event(e)) => {
                let event = *e;
                let mine = event.kind == EventType::Console && same(&event.cpc, cpc);
                match event.console {
                    Some(l) if mine && event.sequence > last && same_device(&l.device, &number) => {
                        last = event.sequence;
                        vec![l]
                    }
                    _ => continue,
                }
            }
            Some(Next::Gap { sequence, gap }) => {
                note(&gap_line(sequence, gap.as_ref(), Format::Table));
                match read_console(c, cpc, device, Some(last)) {
                    Ok((all, reflected)) => {
                        last = last.max(reflected.unwrap_or(sequence));
                        all
                    }
                    Err(end) => {
                        let why = end.message.as_deref().unwrap_or_default();
                        note(&format!(
                            "the text was sent; the console's lines are lost: {why}"
                        ));
                        break;
                    }
                }
            }
            Some(Next::End(end)) => {
                // Interrupted, it has no message.
                if let Some(why) = &end.message {
                    note(&format!(
                        "the text was sent; the console's lines are lost: {why}"
                    ));
                }
                break;
            }
        };
        if lines.is_empty() {
            continue;
        }
        quiet = Instant::now() + QUIET;
        // One JSON object at the end, as every command that ends by itself.
        let written = format == Format::Json
            || lines
                .iter()
                .all(|line| out.line(&console_line(line, format)));
        shown.extend(lines);
        if !written {
            break;
        }
    }
    let value = serde_json::to_value(&shown).expect("console lines are written as JSON");
    let end = End::ok(value, String::new(), String::new()).with("status", status);
    Ok(watch.close(end))
}
