//! The window of `ferrite run`. On a terminal it is split in two: above,
//! the messages of Ferrite and what the integrated console prints; below,
//! a status line and the input line, where the operator types commands
//! and, with `/`, lines for the console. The colors say what a line is:
//! the system's output at the console in the terminal's own color, its
//! messages that wait for the operator (an identifier ending in A or D,
//! or a reply identifier) in bold yellow, what the operator typed in
//! green, Ferrite's own messages dimmed, its warnings in dark yellow and
//! its errors in red. Page Up and Page Down scroll the
//! upper part, the arrow keys go through the lines typed before. Ctrl-C
//! is the run's Ctrl-C ([`crate::ending`], D183): while a system is up it
//! does not end the run. Ctrl-Z and Ctrl-\ are keys that do nothing.
//! SIGTSTP suspends the run as its default does, the terminal as before
//! the window until the run continues (SIGCONT), when the window comes
//! back. Without a terminal (scripts) there is no window: messages
//! go to standard error, the console's output to standard output, and
//! commands come from standard input, a line each. Either way what is shown
//! goes to the run's log as well ([`crate::run_log`]).

use std::collections::VecDeque;
use std::io::{self, Write};
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, Sender, TryRecvError, channel};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use crossterm::event::{self, Event as TermEvent, KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use crossterm::style::{Attribute, Color, Print, ResetColor, SetAttribute, SetForegroundColor};
use crossterm::terminal::{self, Clear, ClearType, EnterAlternateScreen, LeaveAlternateScreen};
use crossterm::{cursor, queue};
use ferrite_cpc::{Input, Interrupt};

use crate::message::{Message, Severity, number};
use crate::run_log::{self, RunLog};
use crate::transcript::Transcript;

/// The lines the upper part keeps.
const KEPT: usize = 10_000;

/// The prompt of the input line.
const PROMPT: &str = "==> ";

/// How long the end of the run waits, at most, for the window to end.
const CLOSING: Duration = Duration::from_secs(2);

/// What the window shows.
enum Event {
    Message(Message),
    Printed(String, bool),
    Proceed(u16, bool),
    State(String),
    /// SIGTSTP: the terminal as before, and the run stops until SIGCONT.
    Suspend,
    /// SIGCONT: the window again, drawn anew.
    Resume,
    Quit,
}

/// The window, or plain lines without a terminal. Clones show in the same
/// window.
#[derive(Clone)]
pub struct Screen {
    window: Option<Window>,
    /// What was shown, for the waits of scripts.
    transcript: Transcript,
    /// The log of the run, if it has one.
    log: Option<RunLog>,
}

/// The window's thread, and what it sends when it has ended.
type Thread = (JoinHandle<()>, Receiver<()>);

#[derive(Clone)]
struct Window {
    events: Sender<Event>,
    thread: Arc<Mutex<Option<Thread>>>,
}

impl Screen {
    /// Plain lines: messages on standard error, the console's output on
    /// standard output.
    pub fn plain() -> Self {
        Self {
            window: None,
            transcript: Transcript::default(),
            log: None,
        }
    }

    /// The window on the terminal, titled with the CPC's name: the lines
    /// the operator enters go to `inputs`, Ctrl-C to `interrupts`, and
    /// the steps of the machine are read from `steps` for the rate shown.
    pub fn window(
        title: &str,
        inputs: Sender<Input>,
        interrupts: Sender<Interrupt>,
        steps: Arc<AtomicU64>,
    ) -> io::Result<Self> {
        let mut ui = Ui::new(title.to_string());
        terminal::enable_raw_mode()?;
        let mut out = io::stdout();
        if let Err(e) = queue!(out, EnterAlternateScreen).and_then(|()| out.flush()) {
            let _ = terminal::disable_raw_mode();
            return Err(e);
        }
        // A panic leaves the terminal as it was before.
        let previous = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            restore();
            previous(info);
        }));
        let (events, received) = channel();
        let (ended, done) = channel();
        let thread = std::thread::spawn(move || {
            ui.serve(&received, &inputs, &interrupts, &steps);
            restore();
            ui.print_last();
            let _ = ended.send(());
        });
        Ok(Self {
            window: Some(Window {
                events,
                thread: Arc::new(Mutex::new(Some((thread, done)))),
            }),
            transcript: Transcript::default(),
            log: None,
        })
    }

    /// With the log of the run in the CPC directory `dir`, headed with
    /// `title`, and the message for the operator: where it is (FE0238I),
    /// or why there is none (FE0239W), which is also said when it ends
    /// before the run.
    pub fn logged(mut self, dir: &Path, title: &str) -> (Self, Message) {
        let file = dir.join(run_log::DIRECTORY).join(run_log::FILE);
        let file = std::path::absolute(&file).unwrap_or(file);
        let shown = file.display().to_string();
        let without = move |what: &str, e: &str| {
            Message::warning(number::NO_RUN_LOG, format!("{what}: {shown}: {e}"))
        };
        let (screen, ended) = (self.clone(), without.clone());
        let ended = move |e: String| {
            screen.message(ended("the run goes on without its log", &e));
        };
        let said = match RunLog::open(dir, title, ended) {
            Ok(log) => {
                log.log_panics();
                self.log = Some(log);
                Message::info(
                    number::RUN_LOG,
                    format!(
                        "the messages, the console and what is typed are logged in {}, \
                         passwords too where they are shown or typed",
                        file.display()
                    ),
                )
            }
            Err(e) => without("this run has no log", &e.to_string()),
        };
        (self, said)
    }

    /// The log of the run, if it has one.
    pub fn log(&self) -> Option<&RunLog> {
        self.log.as_ref()
    }

    /// A line typed or given by a script is carried out: the window has
    /// shown it, or the terminal; the log has it from here.
    pub fn entered(&self, line: &str) {
        if let Some(log) = &self.log
            && !line.trim().is_empty()
        {
            log.entered(line);
        }
    }

    /// Whether this is the window, not plain lines.
    pub fn is_window(&self) -> bool {
        self.window.is_some()
    }

    fn send(&self, e: Event) {
        if let Some(w) = &self.window {
            let _ = w.events.send(e);
        }
    }

    /// What was shown, for the waits of scripts: the console's lines but
    /// those typed, and the messages but those of the scripts and of
    /// DIAGNOSE X'008', which name what a script waits for.
    pub fn transcript(&self) -> Transcript {
        self.transcript.clone()
    }

    /// Shows a message.
    pub fn message(&self, m: Message) {
        if ![
            number::DIAGNOSE,
            number::SCRIPT,
            number::SCRIPT_FAILED,
            number::LOAD_SCRIPT_ENDED,
        ]
        .contains(&m.number)
        {
            for line in m.to_string().lines() {
                self.transcript.line(line.to_string());
            }
        }
        if let Some(log) = &self.log {
            log.message(&m.to_string());
        }
        match &self.window {
            Some(_) => self.send(Event::Message(m)),
            // Not a panic when standard error is gone, as after SIGHUP.
            None => {
                let _ = writeln!(io::stderr().lock(), "{m}");
            }
        }
    }

    /// Shows what the integrated console printed; `typed`, what the
    /// operator typed.
    pub fn printed(&self, text: String, typed: bool) {
        if !typed {
            self.transcript.printed(&text);
        }
        if let Some(log) = &self.log {
            log.printed(&text);
        }
        match &self.window {
            Some(_) => self.send(Event::Printed(text, typed)),
            None => {
                let mut out = io::stdout().lock();
                let _ = out.write_all(text.as_bytes());
                let _ = out.flush();
            }
        }
    }

    /// The PROCEED light of the integrated console at `device`: a read
    /// waits for the operator, or no longer. Without the window, the
    /// operator is told when a read begins to wait.
    pub fn proceed(&self, device: u16, on: bool) {
        match &self.window {
            Some(_) => self.send(Event::Proceed(device, on)),
            None if on => self.message(Message::info(
                number::PROCEED,
                format!("{device:03X}: a read waits for input: /<text>"),
            )),
            None => {}
        }
    }

    /// The state of the CPC for the status line.
    pub fn state(&self, text: &str) {
        self.send(Event::State(text.to_string()));
    }

    /// SIGTSTP: the window leaves the terminal as it was before, and the
    /// run stops until it continues (D183 Q5).
    pub fn suspend(&self) {
        self.send(Event::Suspend);
    }

    /// SIGCONT: the window takes the terminal again and is drawn anew.
    pub fn resume(&self) {
        self.send(Event::Resume);
    }

    /// Ends the window: the terminal is as before, with the last lines of
    /// the window printed on it. A window that does not end within
    /// `CLOSING` is left: after a hang-up (SIGHUP) the terminal's reader
    /// can keep its thread, and the run ends without it (D183). First the
    /// log of the run is written; it takes what is said after this too.
    pub fn close(&self) {
        self.close_after(run_log::FLUSHING);
    }

    /// The same for an end at once (D183), which a disk that hangs does not
    /// hold up.
    pub fn close_at_once(&self) {
        self.close_after(run_log::FLUSHING_AT_ONCE);
    }

    /// Closes the window once the log is written, or after `within`.
    fn close_after(&self, within: Duration) {
        if let Some(log) = &self.log {
            log.flush(within);
        }
        if let Some(w) = &self.window {
            let _ = w.events.send(Event::Quit);
            if let Some((t, done)) = w.thread.lock().ok().and_then(|mut t| t.take()) {
                match done.recv_timeout(CLOSING) {
                    Err(std::sync::mpsc::RecvTimeoutError::Timeout) => restore(),
                    _ => {
                        let _ = t.join();
                    }
                }
            }
        }
    }
}

/// The terminal as before the window.
fn restore() {
    let mut out = io::stdout();
    let _ = queue!(out, cursor::Show, ResetColor, LeaveAlternateScreen);
    let _ = out.flush();
    let _ = terminal::disable_raw_mode();
}

/// The terminal for the window again, after a suspension.
fn enter() {
    let _ = terminal::enable_raw_mode();
    let mut out = io::stdout();
    let _ = queue!(out, EnterAlternateScreen, Clear(ClearType::All));
    let _ = out.flush();
}

/// The run stops as SIGTSTP's default does, the terminal as before the
/// window; when it continues, the window takes the terminal again.
fn suspend() {
    restore();
    #[cfg(unix)]
    let _ = signal_hook::low_level::raise(signal_hook::consts::SIGSTOP);
    enter();
}

/// The kind of a line of the upper part.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    /// Written by the program to the console.
    Console,
    /// Typed by the operator at the console.
    Typed,
    /// A message of Ferrite.
    Message(Severity),
    /// A command the operator entered.
    Echo,
}

/// A line of the upper part.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Line {
    kind: Kind,
    text: String,
}

/// The lines of the upper part, the last kept ones; a console line goes
/// on until its carrier returns.
#[derive(Debug, Default)]
struct Log {
    lines: VecDeque<Line>,
    /// The last line is a console line whose carrier has not returned.
    open: bool,
}

impl Log {
    fn push(&mut self, kind: Kind, text: &str) {
        for l in text.lines() {
            self.lines.push_back(Line {
                kind,
                text: l.to_string(),
            });
        }
        self.open = false;
        self.trim();
    }

    /// Console output of `kind`: text with new lines for the carrier
    /// returns. The text before the first new line goes on the open line.
    fn printed(&mut self, kind: Kind, text: &str) {
        let mut parts = text.split('\n');
        let first = parts.next().unwrap_or("");
        let rest: Vec<&str> = parts.collect();
        let line = |text: &str| Line {
            kind,
            text: text.to_string(),
        };
        match self.lines.back_mut() {
            Some(l) if self.open => l.text.push_str(first),
            _ if !first.is_empty() || !rest.is_empty() => self.lines.push_back(line(first)),
            _ => {}
        }
        match rest.split_last() {
            None => self.open |= !first.is_empty(),
            Some((last, finished)) => {
                for f in finished {
                    self.lines.push_back(line(f));
                }
                self.open = !last.is_empty();
                if self.open {
                    self.lines.push_back(line(last));
                }
            }
        }
        self.trim();
    }

    fn trim(&mut self) {
        while self.lines.len() > KEPT {
            self.lines.pop_front();
        }
    }

    /// The rows of the lines on a screen `width` wide, the last `count`
    /// of them before the last `skip`.
    fn rows(&self, width: usize, count: usize, skip: usize) -> Vec<(Kind, String)> {
        let width = width.max(1);
        let mut rows = Vec::new();
        for l in self.lines.iter().rev() {
            let chars: Vec<char> = l.text.chars().collect();
            let mut pieces: Vec<String> = chars
                .chunks(width)
                .map(|c| c.iter().collect::<String>())
                .collect();
            if pieces.is_empty() {
                pieces.push(String::new());
            }
            for p in pieces.into_iter().rev() {
                rows.push((l.kind, p));
            }
            if rows.len() >= count + skip {
                break;
            }
        }
        let rows: Vec<_> = rows.into_iter().skip(skip).take(count).collect();
        rows.into_iter().rev().collect()
    }
}

/// Whether a line the system wrote to the console waits for the operator:
/// its message identifier ends in A (action) or D (decision), such as
/// IEA101A, or it begins with a reply identifier (`*nn`, `@nn`).
fn needs_reply(line: &str) -> bool {
    let Some(first) = line.split_whitespace().next() else {
        return false;
    };
    let id = match first.strip_prefix(['*', '@']) {
        Some(rest) if !rest.is_empty() && rest.bytes().all(|b| b.is_ascii_digit()) => {
            return true;
        }
        Some(rest) => rest,
        None => first,
    };
    let b = id.as_bytes();
    (7..=9).contains(&b.len())
        && b[..3].iter().all(u8::is_ascii_uppercase)
        && b[3..b.len() - 1].iter().all(u8::is_ascii_digit)
        && matches!(b[b.len() - 1], b'A' | b'D')
}

/// The color of a line of the upper part, and whether it is bold.
fn style(kind: Kind, text: &str) -> (Color, bool) {
    match kind {
        Kind::Console if needs_reply(text) => (Color::Yellow, true),
        Kind::Console => (Color::Reset, false),
        Kind::Typed | Kind::Echo => (Color::Green, false),
        Kind::Message(Severity::Trace | Severity::Debug | Severity::Info) => {
            (Color::DarkGrey, false)
        }
        Kind::Message(Severity::Warning) => (Color::DarkYellow, false),
        Kind::Message(Severity::Error | Severity::Fatal) => (Color::Red, true),
    }
}

/// The input line: editing and the lines entered before.
#[derive(Debug, Default)]
pub struct Editor {
    line: Vec<char>,
    cursor: usize,
    history: Vec<String>,
    /// The line of the history shown, counted from the last.
    back: Option<usize>,
}

/// What a key did to the input line.
#[derive(Debug, PartialEq, Eq)]
pub enum Edit {
    /// Nothing for the caller.
    None,
    /// The line was entered.
    Entered(String),
}

impl Editor {
    /// The text of the line.
    pub fn text(&self) -> String {
        self.line.iter().collect()
    }

    /// The cursor's position in the line, in characters.
    pub fn cursor(&self) -> usize {
        self.cursor
    }

    /// Takes a key.
    pub fn key(&mut self, code: KeyCode, modifiers: KeyModifiers) -> Edit {
        let control = modifiers.contains(KeyModifiers::CONTROL);
        match code {
            KeyCode::Char('a') if control => self.cursor = 0,
            KeyCode::Char('e') if control => self.cursor = self.line.len(),
            KeyCode::Char('u') if control => {
                self.line.drain(..self.cursor);
                self.cursor = 0;
            }
            KeyCode::Char('k') if control => self.line.truncate(self.cursor),
            KeyCode::Char(_) if control => {}
            KeyCode::Char(c) => {
                self.line.insert(self.cursor, c);
                self.cursor += 1;
            }
            KeyCode::Backspace if self.cursor > 0 => {
                self.cursor -= 1;
                self.line.remove(self.cursor);
            }
            KeyCode::Delete if self.cursor < self.line.len() => {
                self.line.remove(self.cursor);
            }
            KeyCode::Left => self.cursor = self.cursor.saturating_sub(1),
            KeyCode::Right => self.cursor = (self.cursor + 1).min(self.line.len()),
            KeyCode::Home => self.cursor = 0,
            KeyCode::End => self.cursor = self.line.len(),
            KeyCode::Esc => {
                self.line.clear();
                self.cursor = 0;
                self.back = None;
            }
            KeyCode::Up => {
                let back = self.back.map_or(0, |b| b + 1);
                if back < self.history.len() {
                    self.show(back);
                }
            }
            KeyCode::Down => match self.back {
                Some(0) | None => {
                    self.back = None;
                    self.line.clear();
                    self.cursor = 0;
                }
                Some(b) => self.show(b - 1),
            },
            KeyCode::Enter => {
                let text = self.text();
                if !text.trim().is_empty() && self.history.last() != Some(&text) {
                    self.history.push(text.clone());
                }
                self.line.clear();
                self.cursor = 0;
                self.back = None;
                return Edit::Entered(text);
            }
            _ => {}
        }
        Edit::None
    }

    fn show(&mut self, back: usize) {
        self.back = Some(back);
        self.line = self.history[self.history.len() - 1 - back]
            .chars()
            .collect();
        self.cursor = self.line.len();
    }
}

/// The window's state, on its thread.
struct Ui {
    title: String,
    log: Log,
    editor: Editor,
    state: String,
    proceed: Option<u16>,
    /// Rows scrolled back from the end.
    scrolled: usize,
    /// The steps and the time of the last rate, and the rate.
    sampled: (u64, Instant),
    rate: f64,
}

impl Ui {
    fn new(title: String) -> Self {
        Self {
            title,
            log: Log::default(),
            editor: Editor::default(),
            state: "starting".into(),
            proceed: None,
            scrolled: 0,
            sampled: (0, Instant::now()),
            rate: 0.0,
        }
    }

    fn take(&mut self, e: Event) {
        let before = self.log.lines.len();
        match e {
            Event::Message(m) => self.log.push(Kind::Message(m.severity), &m.to_string()),
            Event::Printed(text, typed) => {
                let kind = if typed { Kind::Typed } else { Kind::Console };
                self.log.printed(kind, &text);
            }
            Event::Proceed(device, on) => self.proceed = on.then_some(device),
            Event::State(s) => self.state = s,
            Event::Suspend | Event::Resume | Event::Quit => {}
        }
        // Scrolled back, the view stays where it is.
        if self.scrolled > 0 {
            self.scrolled += self.log.lines.len().saturating_sub(before);
        }
    }

    /// Takes events and keys until the window is to close.
    fn serve(
        &mut self,
        events: &Receiver<Event>,
        inputs: &Sender<Input>,
        interrupts: &Sender<Interrupt>,
        steps: &AtomicU64,
    ) {
        let mut out = io::stdout();
        let mut dirty = true;
        loop {
            loop {
                match events.try_recv() {
                    Ok(Event::Quit) | Err(TryRecvError::Disconnected) => {
                        let _ = self.draw(&mut out);
                        return;
                    }
                    Ok(Event::Suspend) => {
                        suspend();
                        dirty = true;
                    }
                    Ok(Event::Resume) => {
                        enter();
                        dirty = true;
                    }
                    Ok(e) => {
                        self.take(e);
                        dirty = true;
                    }
                    Err(TryRecvError::Empty) => break,
                }
            }
            // A terminal that is gone (SIGHUP) fails every poll and read:
            // the window waits instead of spinning, until the run ends.
            let gone = || std::thread::sleep(Duration::from_millis(25));
            match event::poll(Duration::from_millis(25)) {
                Ok(true) => match event::read() {
                    Ok(TermEvent::Key(k)) => {
                        self.key(k, inputs, interrupts);
                        dirty = true;
                    }
                    Ok(TermEvent::Resize(..)) => dirty = true,
                    Ok(_) => {}
                    Err(_) => gone(),
                },
                Ok(false) => {}
                Err(_) => gone(),
            }
            let (s, t) = self.sampled;
            if t.elapsed() >= Duration::from_secs(1) {
                let now = steps.load(Ordering::Relaxed);
                self.rate = now.saturating_sub(s) as f64 / t.elapsed().as_secs_f64() / 1e6;
                self.sampled = (now, Instant::now());
                dirty = true;
            }
            if dirty {
                let _ = self.draw(&mut out);
                dirty = false;
            }
        }
    }

    fn key(&mut self, k: KeyEvent, inputs: &Sender<Input>, interrupts: &Sender<Interrupt>) {
        if k.kind == KeyEventKind::Release {
            return;
        }
        let rows = terminal::size()
            .map_or(24, |(_, h)| usize::from(h))
            .saturating_sub(2);
        match k.code {
            // The run's Ctrl-C (D183), which the window has as a key.
            KeyCode::Char('c') if k.modifiers.contains(KeyModifiers::CONTROL) => {
                let _ = interrupts.send(Interrupt::CtrlC);
            }
            KeyCode::PageUp => self.scrolled += rows.max(2) / 2,
            KeyCode::PageDown => self.scrolled = self.scrolled.saturating_sub(rows.max(2) / 2),
            code => {
                if let Edit::Entered(line) = self.editor.key(code, k.modifiers) {
                    self.scrolled = 0;
                    if !line.starts_with('/') && !line.trim().is_empty() {
                        self.log.push(Kind::Echo, &format!("{PROMPT}{line}"));
                    }
                    // A person typed it (D183).
                    let _ = inputs.send(Input::Typed(line));
                }
            }
        }
    }

    fn draw(&mut self, out: &mut impl Write) -> io::Result<()> {
        let (w, h) = terminal::size()?;
        let (width, height) = (usize::from(w), usize::from(h));
        let rows = height.saturating_sub(2).max(1);
        // Not further back than the lines go.
        if self.scrolled > 0 {
            let total = self.log.rows(width, usize::MAX / 2, 0).len();
            self.scrolled = self.scrolled.min(total.saturating_sub(rows));
        }
        let shown = self.log.rows(width, rows, self.scrolled);
        queue!(out, cursor::Hide)?;
        for y in 0..rows {
            queue!(out, cursor::MoveTo(0, y as u16))?;
            // The rows at the bottom of the upper part.
            let at = (y + shown.len()).checked_sub(rows);
            if let Some((kind, text)) = at.and_then(|i| shown.get(i)) {
                let (color, bold) = style(*kind, text);
                if bold {
                    queue!(out, SetAttribute(Attribute::Bold))?;
                }
                queue!(
                    out,
                    SetForegroundColor(color),
                    Print(text),
                    ResetColor,
                    SetAttribute(Attribute::Reset)
                )?;
            }
            queue!(out, Clear(ClearType::UntilNewLine))?;
        }
        // The status line.
        let mut status = format!(" Ferrite  {}  |  {}", self.title, self.state);
        if self.rate > 0.0 {
            status += &format!("  |  {:.1} million/s", self.rate);
        }
        if let Some(d) = self.proceed {
            status += &format!("  |  {d:03X} PROCEED: /<text>");
        }
        if self.scrolled > 0 {
            status += &format!("  |  {} rows back (Page Down)", self.scrolled);
        }
        let status: String = status.chars().take(width).collect();
        let pad = width.saturating_sub(status.chars().count());
        queue!(
            out,
            cursor::MoveTo(0, (height.saturating_sub(2)) as u16),
            SetAttribute(Attribute::Reverse),
            Print(status),
            Print(" ".repeat(pad)),
            SetAttribute(Attribute::Reset),
        )?;
        // The input line, scrolled so that the cursor shows.
        let room = width.saturating_sub(PROMPT.len()).max(1);
        let chars: Vec<char> = self.editor.text().chars().collect();
        let cursor = self.editor.cursor();
        let first = cursor.saturating_sub(room - 1);
        let visible: String = chars.iter().skip(first).take(room).collect();
        queue!(
            out,
            cursor::MoveTo(0, (height.saturating_sub(1)) as u16),
            Print(PROMPT),
            Print(visible),
            Clear(ClearType::UntilNewLine),
            cursor::MoveTo((PROMPT.len() + cursor - first) as u16, (height - 1) as u16),
            cursor::Show,
        )?;
        out.flush()
    }

    /// After the window: its last lines as plain lines on the terminal.
    fn print_last(&self) {
        let height = terminal::size().map_or(24, |(_, h)| usize::from(h));
        let skip = self
            .log
            .lines
            .len()
            .saturating_sub(height.saturating_sub(1));
        let mut out = io::stdout().lock();
        for l in self.log.lines.iter().skip(skip) {
            let _ = writeln!(out, "{}", l.text);
        }
        let _ = out.flush();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An end at once gives the log a moment, and waits no longer for a
    /// disk that hangs.
    #[test]
    fn an_end_at_once_waits_only_a_moment_for_the_log() {
        let (log, _held) = RunLog::stuck();
        let screen = Screen {
            log: Some(log),
            ..Screen::plain()
        };
        let start = Instant::now();
        screen.close_at_once();
        let waited = start.elapsed();
        assert!(waited >= run_log::FLUSHING_AT_ONCE, "{waited:?}");
        assert!(waited < run_log::FLUSHING, "{waited:?}");
    }

    fn keys(e: &mut Editor, text: &str) {
        for c in text.chars() {
            e.key(KeyCode::Char(c), KeyModifiers::NONE);
        }
    }

    #[test]
    fn editing_and_history() {
        let mut e = Editor::default();
        keys(&mut e, "lod");
        e.key(KeyCode::Left, KeyModifiers::NONE);
        keys(&mut e, "a");
        assert_eq!((e.text().as_str(), e.cursor()), ("load", 3));
        assert_eq!(
            e.key(KeyCode::Enter, KeyModifiers::NONE),
            Edit::Entered("load".into())
        );
        keys(&mut e, "/r 0,noreq");
        e.key(KeyCode::Home, KeyModifiers::NONE);
        e.key(KeyCode::Delete, KeyModifiers::NONE);
        assert_eq!(e.text(), "r 0,noreq");
        e.key(KeyCode::Char('a'), KeyModifiers::CONTROL);
        keys(&mut e, "/");
        e.key(KeyCode::Enter, KeyModifiers::NONE);
        // Up: the lines before, newest first; Down back to an empty line.
        e.key(KeyCode::Up, KeyModifiers::NONE);
        assert_eq!(e.text(), "/r 0,noreq");
        e.key(KeyCode::Up, KeyModifiers::NONE);
        e.key(KeyCode::Up, KeyModifiers::NONE);
        assert_eq!(e.text(), "load");
        e.key(KeyCode::Down, KeyModifiers::NONE);
        assert_eq!(e.text(), "/r 0,noreq");
        e.key(KeyCode::Down, KeyModifiers::NONE);
        assert_eq!(e.text(), "");
        // Backspace, Ctrl-U, Ctrl-K, Esc.
        keys(&mut e, "status");
        e.key(KeyCode::Backspace, KeyModifiers::NONE);
        assert_eq!(e.text(), "statu");
        e.key(KeyCode::Left, KeyModifiers::NONE);
        e.key(KeyCode::Char('k'), KeyModifiers::CONTROL);
        assert_eq!(e.text(), "stat");
        e.key(KeyCode::Char('u'), KeyModifiers::CONTROL);
        assert_eq!((e.text().as_str(), e.cursor()), ("", 0));
        keys(&mut e, "x");
        e.key(KeyCode::Esc, KeyModifiers::NONE);
        assert_eq!(e.text(), "");
    }

    #[test]
    fn what_a_line_is_and_its_color() {
        assert!(needs_reply(
            "IEA101A SPECIFY SYSTEM PARAMETERS FOR RELEASE 03.8 .VS2"
        ));
        assert!(needs_reply(" *01 IEF238D JOB1 - REPLY DEVICE NAME"));
        assert!(needs_reply("*02 $HASP426 SPECIFY OPTIONS"));
        assert!(needs_reply(" IKT010D 10 SESSION(S) IN PROGRESS"));
        assert!(!needs_reply(" IEE360I SMF NOW RECORDING"));
        assert!(!needs_reply(" $HASP373 HELLO STARTED"));
        assert!(!needs_reply("   JES2     JES2     IEFPROC   V=V"));
        assert!(!needs_reply(""));
        assert_eq!(
            style(Kind::Console, "IEA101A SPECIFY"),
            (Color::Yellow, true)
        );
        assert_eq!(style(Kind::Console, " IEE360I SMF"), (Color::Reset, false));
        assert_eq!(style(Kind::Typed, "d a,l"), (Color::Green, false));
        assert_eq!(
            style(Kind::Message(Severity::Info), "FE0501I 009: a read waits"),
            (Color::DarkGrey, false)
        );
        assert_eq!(
            style(Kind::Message(Severity::Error), "FE0300E unknown command"),
            (Color::Red, true)
        );
    }

    #[test]
    fn console_lines_go_on_until_the_carrier_returns() {
        let mut log = Log::default();
        log.printed(Kind::Console, "IEA101A ");
        log.printed(Kind::Console, "SPECIFY\nNEXT\n");
        log.push(Kind::Message(Severity::Info), "FE0201I up");
        log.printed(Kind::Console, "A");
        log.printed(Kind::Console, "B\n\nC\n");
        let texts: Vec<&str> = log.lines.iter().map(|l| l.text.as_str()).collect();
        assert_eq!(
            texts,
            ["IEA101A SPECIFY", "NEXT", "FE0201I up", "AB", "", "C"]
        );
        // Rows of a narrow screen, the last three, and three before the last two.
        let rows: Vec<String> = log.rows(4, 3, 0).into_iter().map(|r| r.1).collect();
        assert_eq!(rows, ["AB", "", "C"]);
        let rows: Vec<String> = log.rows(4, 3, 2).into_iter().map(|r| r.1).collect();
        assert_eq!(rows, ["01I ", "up", "AB"]);
    }

    /// The transcript for the scripts' waits leaves out what names the
    /// text waited for: the scripts' and DIAGNOSE's own messages, and what
    /// the operator typed.
    #[test]
    fn the_transcript_leaves_out_its_own_lines() {
        let screen = Screen::plain();
        let t = screen.transcript();
        let mark = t.mark();
        let now = || Some(Instant::now());
        screen.message(Message::info(
            number::SCRIPT,
            "script s: wait for \"IEE334I\"",
        ));
        screen.message(Message::error(number::SCRIPT_FAILED, "IEE334I not seen"));
        screen.message(Message::info(number::DIAGNOSE, "DIAGNOSE X'008': IEE334I"));
        screen.printed("IEE334I\n".into(), true);
        assert!(!t.wait_for(mark, "IEE334I", now()));
        screen.printed("IEE334I HALT EOD SUCCESSFUL\n".into(), false);
        assert!(t.wait_for(mark, "IEE334I", now()));
        let mark = t.mark();
        screen.message(Message::warning(
            number::DISABLED_WAIT,
            "disabled wait, PSW 000A0000",
        ));
        assert!(t.wait_for(mark, "FE0210W DISABLED WAIT", now()));
    }
}
