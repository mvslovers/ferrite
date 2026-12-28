//! The log of `ferrite run`: `logs/run.log` of the CPC directory, written
//! as the run goes on, so that another program can read it meanwhile
//! (`tail -F`; on Windows Notepad, or PowerShell's `Get-Content -Wait`).
//! It has what the run shows ([`crate::screen`]): Ferrite's messages, what
//! the integrated console prints, and each line typed or given by a
//! script, marked with `==> `. A `/` line is in it twice, once as it was
//! given and once as the console printed it.
//!
//! The text is UTF-8 with a line feed after each line. A line has the
//! host's local time at which it began, two blanks, then the text; a line
//! of the console that has not ended, as a prompt, is in the file already.
//! Lines that begin with `*** ` are the log's own: the head of each run
//! and of each new file, with the date, the offset from UTC, the CPC, the
//! version and a warning of passwords; a line with the date and the offset
//! when either changes; and one for lines left out.
//!
//! At [`LIMIT`] bytes `run.log` becomes `run.log.1`, over the one before.
//! Both are their owner's alone on Unix (0600); on Windows the directory's
//! rights hold. One run at a time writes the log.
//!
//! A thread of its own writes the file, so that a slow disk delays the log
//! and never a CPU, whose output comes here from the machine's threads.
//! What waits for it is limited (16 MiB): beyond that, lines are left
//! out, and the log says how many. A log that cannot be written ends with
//! one warning (FE0239W), and the run goes on.
//!
//! Passwords are not taken out: which text is one cannot be told. The SE
//! API's token can, and is taken out whether the run serves the API or not:
//! the one that its file holds when the log is opened and when a shell
//! command has ended ([`RunLog::keep_out_file`]), and the one of `ferrite
//! run --api`, which may be new ([`RunLog::keep_out`]). It is looked for in
//! each entry as it stands: what a program of the guest changes, or prints
//! in pieces, is not found.

use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant, SystemTime};

use ferrite_se_api::token;
use jiff::{Timestamp, tz::TimeZone};

/// The log's directory in the CPC directory, the SE's too.
pub const DIRECTORY: &str = "logs";
/// The log's file.
pub const FILE: &str = "run.log";
/// The log's file before, which [`LIMIT`] makes of it.
pub const BEFORE: &str = "run.log.1";
/// The size at which [`FILE`] becomes [`BEFORE`], as the SE's log has it.
pub const LIMIT: u64 = 8 << 20;
/// The bytes that may wait for the log's thread.
const WAITING: usize = 16 << 20;
/// How long the end of a run waits for the log's thread, at most.
pub const FLUSHING: Duration = Duration::from_secs(2);
/// The same for an end at once: enough for a disk that answers.
pub const FLUSHING_AT_ONCE: Duration = Duration::from_millis(200);
/// How long the opening of the file is tried again: on Windows a virus
/// scanner or an indexer can have a file for a moment, a new one above all.
const OPENING: Duration = Duration::from_secs(if cfg!(windows) { 1 } else { 0 });
/// The pause between two of these tries.
const PAUSE: Duration = Duration::from_millis(50);
/// The name of the log's thread.
const THREAD: &str = "run-log";
/// What was typed or given by a script, as the window marks it.
const ENTERED: &str = "==> ";

/// What the log's thread is given.
enum Entry {
    /// Lines, each whole.
    Lines(String),
    /// What the console printed: a new line for each carrier return.
    Printed(String),
    /// Nothing more than an answer, when all before it is written.
    Flush(Sender<()>),
}

/// An entry with the time it came and the number of entries left out
/// before it.
struct Given {
    at: SystemTime,
    left_out: u64,
    entry: Entry,
}

/// The log of the run; clones write to the same one.
#[derive(Clone)]
pub struct RunLog {
    to: Sender<Given>,
    shared: Arc<Shared>,
}

/// What the log and its thread share.
#[derive(Default)]
struct Shared {
    /// The bytes that wait for the thread.
    waiting: AtomicUsize,
    /// The entries left out since the last one given.
    left_out: AtomicU64,
    /// The log has ended: its file could not be written.
    ended: AtomicBool,
    /// The CPC directory, whose token's file is looked at.
    dir: PathBuf,
    /// The SE API's token, and those it had before in this run.
    secrets: Mutex<Vec<String>>,
}

impl RunLog {
    /// Opens the log of the CPC directory `dir` and begins the run's part
    /// of it, headed with `title`; `say` is told, once and on the log's
    /// thread, why the log ended before the run.
    pub fn open(
        dir: &Path,
        title: &str,
        say: impl FnOnce(String) + Send + 'static,
    ) -> io::Result<Self> {
        let mut writer = Writer::new(&dir.join(DIRECTORY), title, LIMIT);
        writer.begin(&Stamp::of(SystemTime::now()))?;
        let log = Self::start(dir, writer, say)?;
        log.keep_out_file();
        Ok(log)
    }

    fn start(
        dir: &Path,
        writer: Writer,
        say: impl FnOnce(String) + Send + 'static,
    ) -> io::Result<Self> {
        let (to, from) = channel();
        let shared = Arc::new(Shared {
            dir: dir.to_path_buf(),
            ..Shared::default()
        });
        let of_thread = Arc::clone(&shared);
        std::thread::Builder::new()
            .name(THREAD.into())
            .spawn(move || serve(writer, &from, &of_thread, say))?;
        Ok(Self { to, shared })
    }

    /// Keeps `secret`, the SE API's token, out of the log from now on.
    pub fn keep_out(&self, secret: &str) {
        let mut secrets = self.secrets();
        if !secrets.iter().any(|s| s == secret) {
            secrets.push(secret.to_string());
        }
    }

    /// Keeps the token out that the CPC directory's token file holds now,
    /// if there is one.
    pub fn keep_out_file(&self) {
        if let Ok(token) = token::file(&self.shared.dir)
            .map_err(token::BadFile::Unread)
            .and_then(|file| token::read(&file))
        {
            self.keep_out(token.as_str());
        }
    }

    fn secrets(&self) -> std::sync::MutexGuard<'_, Vec<String>> {
        self.shared
            .secrets
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    /// A message, of one or more lines.
    pub fn message(&self, text: &str) {
        self.give(Entry::Lines(self.without_secret(text)));
    }

    /// A line typed or given by a script.
    pub fn entered(&self, line: &str) {
        self.message(&format!("{ENTERED}{line}"));
    }

    /// What the console printed.
    pub fn printed(&self, text: &str) {
        self.give(Entry::Printed(self.without_secret(text)));
    }

    /// Waits until what was given is written, at most `within`.
    pub fn flush(&self, within: Duration) {
        // The thread itself, in a panic of its own, would wait for itself.
        if std::thread::current().name() == Some(THREAD) {
            return;
        }
        let (done, written) = channel();
        self.give(Entry::Flush(done));
        let _ = written.recv_timeout(within);
    }

    /// A log whose thread is held up, as by a disk that hangs, while what
    /// comes with it is kept.
    #[cfg(test)]
    pub fn stuck() -> (Self, impl Sized) {
        let (to, from) = channel();
        let shared = Arc::default();
        (Self { to, shared }, from)
    }

    /// From now on a panic is logged, after what was done at one before,
    /// and the log written, as the process may end with it.
    pub fn log_panics(&self) {
        let log = self.clone();
        let previous = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            previous(info);
            log.message(&info.to_string());
            log.flush(FLUSHING);
        }));
    }

    /// `text` without the token: FE0840I then names its file alone.
    fn without_secret(&self, text: &str) -> String {
        let mut text = text.to_string();
        for secret in self.secrets().iter() {
            if text.contains(secret.as_str()) {
                text = text
                    .replace(&format!("token {secret} is"), "token is")
                    .replace(secret.as_str(), "(the SE API's token)");
            }
        }
        text
    }

    fn give(&self, entry: Entry) {
        let shared = &self.shared;
        let size = entry.size();
        if size > 0 {
            if shared.ended.load(Ordering::Relaxed) {
                return;
            }
            let before = shared.waiting.fetch_add(size, Ordering::Relaxed);
            // One entry alone may be larger.
            if before > 0 && before + size > WAITING {
                shared.waiting.fetch_sub(size, Ordering::Relaxed);
                shared.left_out.fetch_add(1, Ordering::Relaxed);
                return;
            }
        }
        let _ = self.to.send(Given {
            at: SystemTime::now(),
            left_out: shared.left_out.swap(0, Ordering::Relaxed),
            entry,
        });
    }
}

impl Entry {
    /// What it counts for in [`WAITING`]: its text and some for itself.
    fn size(&self) -> usize {
        match self {
            Self::Lines(text) | Self::Printed(text) => text.len() + 64,
            Self::Flush(_) => 0,
        }
    }
}

/// The log's thread: writes until every [`RunLog`] is gone; after an error
/// it only answers.
fn serve(
    mut writer: Writer,
    from: &Receiver<Given>,
    shared: &Shared,
    say: impl FnOnce(String) + Send + 'static,
) {
    let mut say = Some(say);
    for given in from {
        if say.is_some() {
            let stamp = Stamp::of(given.at);
            let written = match given.left_out {
                0 => Ok(()),
                n => writer.left_out(&stamp, n),
            }
            .and_then(|()| match &given.entry {
                Entry::Lines(text) => writer.lines(&stamp, text),
                Entry::Printed(text) => writer.printed(&stamp, text),
                Entry::Flush(_) => Ok(()),
            });
            if let Err(e) = written {
                shared.ended.store(true, Ordering::Relaxed);
                if let Some(say) = say.take() {
                    say(e.to_string());
                }
            }
        }
        shared
            .waiting
            .fetch_sub(given.entry.size(), Ordering::Relaxed);
        if let Entry::Flush(done) = given.entry {
            let _ = done.send(());
        }
    }
}

/// A time as the log writes it, in the host's time zone.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Stamp {
    /// `YYYY-MM-DD`.
    date: String,
    /// `HH:MM:SS`.
    time: String,
    /// The offset from UTC, `+HH:MM`.
    offset: String,
}

impl Stamp {
    fn of(at: SystemTime) -> Self {
        // The host's clock beyond the years that jiff knows: 1970.
        let at = Timestamp::try_from(at)
            .unwrap_or_default()
            .to_zoned(TimeZone::system());
        Self {
            date: at.strftime("%Y-%m-%d").to_string(),
            time: at.strftime("%H:%M:%S").to_string(),
            offset: at.strftime("%:z").to_string(),
        }
    }
}

/// The log's file, and how far it is.
struct Writer {
    dir: PathBuf,
    title: String,
    limit: u64,
    file: Option<File>,
    /// The bytes in the file.
    size: u64,
    /// The size at which the file is changed for a new one: `limit`, or
    /// more after it could not be.
    change_at: u64,
    /// The date and the offset that the log named last.
    day: (String, String),
    /// The console's line in the file has not ended.
    open: bool,
    /// Text for the file, not yet written to it.
    text: String,
}

impl Writer {
    fn new(dir: &Path, title: &str, limit: u64) -> Self {
        Self {
            dir: dir.to_path_buf(),
            title: title.to_string(),
            limit,
            file: None,
            size: 0,
            change_at: limit,
            day: Default::default(),
            open: false,
            text: String::new(),
        }
    }

    /// Opens the file for a run, and writes the run's head.
    fn begin(&mut self, stamp: &Stamp) -> io::Result<()> {
        fs::create_dir_all(&self.dir)?;
        self.ignore();
        // One of a run before, with whatever rights it has.
        #[cfg(unix)]
        match File::open(self.dir.join(BEFORE)) {
            Ok(before) => owners_alone(&before)?,
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(e),
        }
        self.open_file()?;
        if self.size >= self.change_at {
            self.write()?;
            self.change()?;
        }
        self.head(stamp, "");
        self.write()
    }

    /// Keeps the logs, which can have passwords in them, out of a git
    /// repository that the CPC directory is in: one made before the log was
    /// has no `logs/` in its own `.gitignore`. A file that is there stays,
    /// and the log does not depend on it.
    fn ignore(&self) {
        let path = self.dir.join(".gitignore");
        let made = OpenOptions::new().write(true).create_new(true).open(&path);
        // An empty one would stay, and keep nothing out.
        if let Ok(mut file) = made
            && file.write_all(b"*\n").is_err()
        {
            drop(file);
            let _ = fs::remove_file(&path);
        }
    }

    /// Lines, each whole: a line of the console that has not ended ends
    /// before them, as in the window.
    fn lines(&mut self, stamp: &Stamp, text: &str) -> io::Result<()> {
        self.end_line();
        for line in text.lines() {
            self.begin_line(stamp)?;
            self.put(line);
            self.end_line();
        }
        self.write()
    }

    /// What the console printed: its last line may go on later.
    fn printed(&mut self, stamp: &Stamp, text: &str) -> io::Result<()> {
        for piece in text.split_inclusive('\n') {
            if !self.open {
                self.begin_line(stamp)?;
            }
            match piece.strip_suffix('\n') {
                Some(end) => {
                    self.put(end);
                    self.end_line();
                }
                None => self.put(piece),
            }
        }
        self.write()
    }

    /// The log's own line for `n` entries left out.
    fn left_out(&mut self, stamp: &Stamp, n: u64) -> io::Result<()> {
        self.end_line();
        self.begin_line(stamp)?;
        self.put(&format!(
            "*** {n} entries left out here: they came faster than the log could be written"
        ));
        self.end_line();
        self.write()
    }

    /// Begins a line with its time: in a new file when this one is full,
    /// and after a line with the date when that has changed.
    fn begin_line(&mut self, stamp: &Stamp) -> io::Result<()> {
        if self.size + self.text.len() as u64 >= self.change_at {
            self.write()?;
            if self.change()? {
                self.head(stamp, &format!(", goes on from {BEFORE}"));
            }
        }
        if (&self.day.0, &self.day.1) != (&stamp.date, &stamp.offset) {
            self.day = (stamp.date.clone(), stamp.offset.clone());
            self.text += &format!("*** {} {}\n", stamp.date, stamp.offset);
        }
        self.text += &stamp.time;
        self.text += "  ";
        self.open = true;
        Ok(())
    }

    fn end_line(&mut self) {
        if self.open {
            self.text.push('\n');
            self.open = false;
        }
    }

    /// Text of a line: a control character, which could move the cursor of
    /// a terminal that shows the log, as a point.
    fn put(&mut self, text: &str) {
        self.text.extend(text.chars().map(|c| match c {
            '\t' => c,
            c if c.is_control() => '.',
            c => c,
        }));
    }

    /// The head of a run, or of a new file in it.
    fn head(&mut self, stamp: &Stamp, goes_on: &str) {
        self.day = (stamp.date.clone(), stamp.offset.clone());
        self.text += &format!(
            "*** {} {} {}, {}{goes_on}\n\
             *** This log has what the console printed and what was typed, and passwords can be\n\
             *** among it. Look through it before you give it to somebody.\n",
            stamp.date, stamp.time, stamp.offset, self.title
        );
    }

    /// Writes the text to the file.
    fn write(&mut self) -> io::Result<()> {
        if let Some(file) = &mut self.file {
            file.write_all(self.text.as_bytes())?;
        }
        self.size += self.text.len() as u64;
        self.text.clear();
        Ok(())
    }

    /// Opens the file to append to it, its owner's alone, and no other
    /// run's.
    fn open_file(&mut self) -> io::Result<()> {
        let mut options = OpenOptions::new();
        options.read(true).append(true).create(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
        // Shared with readers, and with who renames or deletes it, but with
        // no other writer. A lock (LockFileEx) would keep the readers out.
        #[cfg(windows)]
        {
            const FILE_SHARE_READ_DELETE: u32 = 1 | 4;
            std::os::windows::fs::OpenOptionsExt::share_mode(&mut options, FILE_SHARE_READ_DELETE);
        }
        let mut file = open_within(&options, &self.dir.join(FILE), OPENING)?;
        // A file system without locks does not cost the log.
        #[cfg(unix)]
        if matches!(file.try_lock(), Err(fs::TryLockError::WouldBlock))
            || was_renamed(&file, &self.dir.join(FILE), &self.dir.join(BEFORE))?
        {
            return Err(io::Error::other("another run writes it"));
        }
        owners_alone(&file)?;
        self.size = file.metadata()?.len();
        // The last line of a run that was killed may have no end.
        if self.size > 0 {
            let mut last = [0];
            file.seek(SeekFrom::End(-1))?;
            file.read_exact(&mut last)?;
            if last != *b"\n" {
                self.text.push('\n');
            }
        }
        self.file = Some(file);
        Ok(())
    }

    /// Makes [`BEFORE`] of the file and begins a new one; whether it did.
    /// Windows renames no file that a program has open without sharing
    /// that, as one that follows the log: then its text is copied, and the
    /// file emptied. Where that fails too the file goes on, up to twice its
    /// limit.
    fn change(&mut self) -> io::Result<bool> {
        self.change_by(|file, before| fs::rename(file, before))
    }

    /// The same with `rename` for the renaming, where a test looks.
    fn change_by(
        &mut self,
        rename: impl FnOnce(&Path, &Path) -> io::Result<()>,
    ) -> io::Result<bool> {
        // Elsewhere its lock keeps another run away until it has its new
        // name.
        if cfg!(windows) {
            self.file = None;
        }
        let (file, before) = (self.dir.join(FILE), self.dir.join(BEFORE));
        let changed = rename(&file, &before).or_else(|_| copy_and_empty(&file, &before));
        self.file = None;
        self.open_file()?;
        match changed {
            Ok(()) => {
                self.change_at = self.limit;
                Ok(true)
            }
            Err(e) if self.size >= 2 * self.limit => Err(e),
            Err(_) => {
                self.change_at = self.size + self.limit / 8;
                Ok(false)
            }
        }
    }
}

/// Opens `path`, trying again for `within`.
fn open_within(options: &OpenOptions, path: &Path, within: Duration) -> io::Result<File> {
    let start = Instant::now();
    loop {
        match options.open(path) {
            Err(_) if start.elapsed() < within => std::thread::sleep(PAUSE),
            opened => return opened,
        }
    }
}

/// Whether another run renamed `file` from `path` to `before` between its
/// opening and its lock. That `path` has another number is not enough: on
/// some network and FUSE mounts the number of an open file can differ from
/// the one of its path, and that must not cost the log.
#[cfg(unix)]
fn was_renamed(file: &File, path: &Path, before: &Path) -> io::Result<bool> {
    Ok(!is_at(file, path)? && is_at(file, before)?)
}

/// Whether `path` names `file`, by the numbers of the device and the inode.
#[cfg(unix)]
fn is_at(file: &File, path: &Path) -> io::Result<bool> {
    use std::os::unix::fs::MetadataExt;
    let ours = file.metadata()?;
    match fs::metadata(path) {
        Ok(there) => Ok((ours.dev(), ours.ino()) == (there.dev(), there.ino())),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e),
    }
}

/// Copies `file` over `before`, its owner's alone, and empties it.
/// `before` keeps its text where `file` cannot be opened.
fn copy_and_empty(file: &Path, before: &Path) -> io::Result<()> {
    let mut from = OpenOptions::new().read(true).write(true).open(file)?;
    let mut options = OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let mut to = options.open(before)?;
    owners_alone(&to)?;
    io::copy(&mut from, &mut to)?;
    from.set_len(0)
}

/// Takes the rights of the group and of others from a file that has some:
/// the mode given when a file is opened holds only for a new one.
#[cfg(unix)]
fn owners_alone(file: &File) -> io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    if file.metadata()?.permissions().mode() & 0o077 == 0 {
        return Ok(());
    }
    file.set_permissions(fs::Permissions::from_mode(0o600))
}

/// On Windows the directory's rights hold.
#[cfg(not(unix))]
fn owners_alone(_: &File) -> io::Result<()> {
    Ok(())
}

#[cfg(test)]
mod tests;
