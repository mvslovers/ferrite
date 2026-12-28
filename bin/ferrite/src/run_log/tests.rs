use std::sync::mpsc;

use super::*;

/// A directory of a test, removed with the guard.
struct Scratch(PathBuf);

impl Scratch {
    fn new(name: &str) -> Self {
        let d = std::env::temp_dir().join(format!("ferrite-run-log-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        Self(d)
    }

    fn read(&self, name: &str) -> String {
        fs::read_to_string(self.0.join(name)).unwrap()
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn at(date: &str, time: &str, offset: &str) -> Stamp {
    Stamp {
        date: date.into(),
        time: time.into(),
        offset: offset.into(),
    }
}

const WARNING: &str = "\
*** This log has what the console printed and what was typed, and passwords can be
*** among it. Look through it before you give it to somebody.
";

/// The head of a run or of a new file.
fn head(day: &str, goes_on: &str) -> String {
    format!("*** {day}, CPC T{goes_on}\n{WARNING}")
}

#[test]
fn a_line_has_the_time_of_its_beginning() {
    let d = Scratch::new("lines");
    let mut w = Writer::new(&d.0, "CPC T", LIMIT);
    let t = |time| at("2026-12-28", time, "+01:00");
    w.begin(&t("10:00:00")).unwrap();
    w.lines(&t("10:00:01"), "FE0001E a\n        b").unwrap();
    // A prompt is in the file before its line ends, with the time it came.
    w.printed(&t("10:00:02"), "ENTER ").unwrap();
    assert!(d.read(FILE).ends_with("\n10:00:02  ENTER "));
    w.printed(&t("10:00:09"), "NAME:joe\n\nNEXT").unwrap();
    // A message ends the console's line.
    w.lines(&t("10:00:10"), "==> status").unwrap();
    w.printed(&t("10:00:11"), "\u{1b}[2Jx\ty\n").unwrap();
    assert_eq!(
        d.read(FILE),
        head("2026-12-28 10:00:00 +01:00", "")
            + "10:00:01  FE0001E a\n10:00:01          b\n10:00:02  ENTER NAME:joe\n\
               10:00:09  \n10:00:09  NEXT\n10:00:10  ==> status\n10:00:11  .[2Jx\ty\n"
    );
}

#[test]
fn a_new_day_and_a_new_offset_have_a_line() {
    let d = Scratch::new("day");
    let mut w = Writer::new(&d.0, "CPC T", LIMIT);
    w.begin(&at("2026-10-24", "23:59:58", "+02:00")).unwrap();
    w.lines(&at("2026-10-24", "23:59:59", "+02:00"), "a")
        .unwrap();
    w.lines(&at("2026-10-25", "02:59:59", "+02:00"), "b")
        .unwrap();
    w.lines(&at("2026-10-25", "02:00:00", "+01:00"), "c")
        .unwrap();
    assert_eq!(
        d.read(FILE),
        head("2026-10-24 23:59:58 +02:00", "")
            + "23:59:59  a\n*** 2026-10-25 +02:00\n02:59:59  b\n\
               *** 2026-10-25 +01:00\n02:00:00  c\n"
    );
}

/// A run is appended to the ones before, after the end of a last line that
/// a killed run left open.
#[test]
fn runs_are_appended() {
    let d = Scratch::new("append");
    fs::write(d.0.join(FILE), "10:00:00  ENTER ").unwrap();
    let mut w = Writer::new(&d.0, "CPC T", LIMIT);
    w.begin(&at("2026-12-28", "11:00:00", "+01:00")).unwrap();
    assert_eq!(
        d.read(FILE),
        "10:00:00  ENTER \n".to_string() + &head("2026-12-28 11:00:00 +01:00", "")
    );
}

#[test]
fn a_full_file_is_changed_for_a_new_one_with_the_warning() {
    let d = Scratch::new("change");
    let t = at("2026-12-28", "10:00:00", "+01:00");
    let first = head("2026-12-28 10:00:00 +01:00", "");
    let next = head("2026-12-28 10:00:00 +01:00", ", goes on from run.log.1");
    let limit = next.len() as u64 + 1;
    fs::write(d.0.join(BEFORE), "old").unwrap();
    let mut w = Writer::new(&d.0, "CPC T", limit);
    w.begin(&t).unwrap();
    // Two lines take the file to its limit; one entry with many lines
    // changes it as often as they need.
    let lines: Vec<String> = (0..7)
        .map(|n| format!("line {n} {}", "x".repeat(20)))
        .collect();
    w.lines(&t, &lines.join("\n")).unwrap();
    let (before, now) = (d.read(BEFORE), d.read(FILE));
    assert!(now.starts_with(&next), "{now}");
    assert!(before.starts_with(&next), "{before}");
    assert!(now.ends_with(&format!("10:00:00  {}\n", lines[6])));
    for text in [&before, &now] {
        assert!((text.len() as u64) < limit + 40, "{text}");
    }
    // A run that finds a full file begins a new one, with its own head.
    drop(w);
    let mut w = Writer::new(&d.0, "CPC T", 10);
    w.begin(&t).unwrap();
    assert_eq!(d.read(BEFORE), now);
    assert_eq!(d.read(FILE), first);
}

/// Another program has the file open meanwhile, as one that follows it,
/// and on Windows shares no renaming.
#[test]
fn a_reader_holds_up_no_change_of_files() {
    let d = Scratch::new("reader");
    let t = at("2026-12-28", "10:00:00", "+01:00");
    let mut w = Writer::new(&d.0, "CPC T", 300);
    w.begin(&t).unwrap();
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(windows)]
    {
        const FILE_SHARE_READ_WRITE: u32 = 1 | 2;
        std::os::windows::fs::OpenOptionsExt::share_mode(&mut options, FILE_SHARE_READ_WRITE);
    }
    let mut reader = options.open(d.0.join(FILE)).unwrap();
    let mut seen = String::new();
    reader.read_to_string(&mut seen).unwrap();
    assert_eq!(seen, head("2026-12-28 10:00:00 +01:00", ""));
    for n in 0..5 {
        w.lines(&t, &format!("line {n} {}", "x".repeat(20)))
            .unwrap();
    }
    assert!(d.read(BEFORE).contains("line 0 "));
    assert!(d.read(FILE).contains("goes on from run.log.1"));
    assert!(
        d.read(FILE)
            .ends_with(&format!("line 4 {}\n", "x".repeat(20)))
    );
}

/// Where the file cannot be changed it goes on, but not without a limit.
#[test]
fn a_file_that_cannot_be_changed_goes_on_to_twice_its_limit() {
    let d = Scratch::new("stuck");
    let t = at("2026-12-28", "10:00:00", "+01:00");
    let mut w = Writer::new(&d.0, "CPC T", 1000);
    w.begin(&t).unwrap();
    // No file takes the place of a directory.
    fs::create_dir(d.0.join(BEFORE)).unwrap();
    let mut written = 0;
    let ended = loop {
        match w.lines(&t, &"x".repeat(50)) {
            Ok(()) => written += 1,
            Err(e) => break e,
        }
        assert!(written < 100);
    };
    let size = d.read(FILE).len();
    assert!((2000..2300).contains(&size), "{size}: {ended}");
}

#[cfg(unix)]
#[test]
fn the_files_are_their_owners_alone() {
    use std::os::unix::fs::PermissionsExt;
    let mode = |p: PathBuf| fs::metadata(p).unwrap().permissions().mode() & 0o777;
    let t = at("2026-12-28", "10:00:00", "+01:00");
    // A new file.
    let d = Scratch::new("mode-new");
    let mut w = Writer::new(&d.0, "CPC T", 10);
    w.begin(&t).unwrap();
    assert_eq!(mode(d.0.join(FILE)), 0o600);
    // The new one after a change, and the one before.
    w.lines(&t, "a").unwrap();
    assert_eq!(mode(d.0.join(FILE)), 0o600);
    assert_eq!(mode(d.0.join(BEFORE)), 0o600);
    // Files there already, with more rights.
    let d = Scratch::new("mode-there");
    for name in [FILE, BEFORE] {
        fs::write(d.0.join(name), "x\n").unwrap();
        fs::set_permissions(d.0.join(name), fs::Permissions::from_mode(0o644)).unwrap();
    }
    Writer::new(&d.0, "CPC T", LIMIT).begin(&t).unwrap();
    assert_eq!(mode(d.0.join(FILE)), 0o600);
    assert_eq!(mode(d.0.join(BEFORE)), 0o600);
    // And one the text is copied to.
    fs::set_permissions(d.0.join(BEFORE), fs::Permissions::from_mode(0o644)).unwrap();
    copy_and_empty(&d.0.join(FILE), &d.0.join(BEFORE)).unwrap();
    assert_eq!(mode(d.0.join(BEFORE)), 0o600);
    assert_eq!(d.read(FILE), "");
    assert!(d.read(BEFORE).starts_with("x\n***"));
}

#[test]
fn one_run_at_a_time_writes_the_log() {
    let d = Scratch::new("two");
    let t = at("2026-12-28", "10:00:00", "+01:00");
    let mut w = Writer::new(&d.0, "CPC T", LIMIT);
    w.begin(&t).unwrap();
    assert!(Writer::new(&d.0, "CPC T", LIMIT).begin(&t).is_err());
    drop(w);
    Writer::new(&d.0, "CPC T", LIMIT).begin(&t).unwrap();
}

/// Also while one run changes the file: its lock is kept until the file has
/// its new name.
#[cfg(unix)]
#[test]
fn no_other_run_takes_the_file_during_its_change() {
    let d = Scratch::new("change-lock");
    let t = at("2026-12-28", "10:00:00", "+01:00");
    let mut w = Writer::new(&d.0, "CPC T", LIMIT);
    w.begin(&t).unwrap();
    let changed = w.change_by(|file, before| {
        let other = Writer::new(&d.0, "CPC T", LIMIT).begin(&t);
        assert_eq!(other.unwrap_err().to_string(), "another run writes it");
        fs::rename(file, before)
    });
    assert!(changed.unwrap());
    // And the new file is this run's as well.
    assert!(Writer::new(&d.0, "CPC T", LIMIT).begin(&t).is_err());
}

#[test]
fn the_token_is_never_in_the_log() {
    let d = Scratch::new("token");
    let token = "0123456789abcdef".repeat(4);
    let log = RunLog::open(&d.0, "CPC T", |e| panic!("{e}")).unwrap();
    log.keep_out(&token);
    log.message(&format!(
        "FE0840I the SE API's token {token} is in /c/se.token"
    ));
    log.message(&format!(
        "FE0313I sh cat se.token: sh: exit status 0\n{token}"
    ));
    log.printed(&format!("{token}\n"));
    log.entered(&format!("/{token}"));
    log.flush(FLUSHING);
    let text = d.read("logs/run.log");
    assert!(!text.contains(&token), "{text}");
    assert!(
        text.contains("  FE0840I the SE API's token is in /c/se.token\n"),
        "{text}"
    );
}

/// Without the SE API too: the token that the CPC directory's file holds,
/// and one that comes later, by a shell command.
#[test]
fn the_token_of_the_file_is_not_in_the_log() {
    let d = Scratch::new("token-file");
    let file = token::file(&d.0).unwrap();
    let write = |digits: &str| {
        let t = digits.repeat(4);
        token::write(&file, &token::ApiToken::parse(&t).unwrap()).unwrap();
        t
    };
    let first = write("0123456789abcdef");
    let log = RunLog::open(&d.0, "CPC T", |e| panic!("{e}")).unwrap();
    log.message(&first);
    let second = write("fedcba9876543210");
    log.keep_out_file();
    log.message(&format!("{first} {second}"));
    log.flush(FLUSHING);
    let _ = fs::remove_file(&file);
    let text = d.read("logs/run.log");
    assert!(!text.contains(&first) && !text.contains(&second), "{text}");
    assert_eq!(text.matches("(the SE API's token)").count(), 3, "{text}");
}

/// The directory's `.gitignore` is made once, and one that is there stays.
#[test]
fn the_logs_are_kept_out_of_a_repository() {
    let d = Scratch::new("ignore");
    drop(RunLog::open(&d.0, "CPC T", |e| panic!("{e}")).unwrap());
    let ignore = Path::new(DIRECTORY).join(".gitignore");
    assert_eq!(d.read(ignore.to_str().unwrap()), "*\n");
    let d = Scratch::new("ignore-own");
    fs::create_dir_all(d.0.join(DIRECTORY)).unwrap();
    fs::write(d.0.join(&ignore), "se.log\n").unwrap();
    drop(RunLog::open(&d.0, "CPC T", |e| panic!("{e}")).unwrap());
    assert_eq!(d.read(ignore.to_str().unwrap()), "se.log\n");
}

/// Without the file to copy, the one before keeps its text.
#[test]
fn a_copy_that_cannot_begin_costs_nothing() {
    let d = Scratch::new("copy");
    fs::write(d.0.join(BEFORE), "before").unwrap();
    assert!(copy_and_empty(&d.0.join(FILE), &d.0.join(BEFORE)).is_err());
    assert_eq!(d.read(BEFORE), "before");
}

/// A run that opened the file just before the change to a new one does not
/// take the old one for the log.
#[cfg(unix)]
#[test]
fn a_file_renamed_after_its_opening_is_told_apart() {
    let d = Scratch::new("renamed");
    let (path, before) = (d.0.join(FILE), d.0.join(BEFORE));
    fs::write(&path, "old").unwrap();
    let file = File::open(&path).unwrap();
    let renamed = || was_renamed(&file, &path, &before);
    assert!(!renamed());
    fs::rename(&path, &before).unwrap();
    assert!(renamed());
    fs::write(&path, "new").unwrap();
    assert!(renamed());
    // Other numbers alone, as some mounts give them, are no renaming.
    fs::write(d.0.join("other"), "other").unwrap();
    fs::rename(d.0.join("other"), &before).unwrap();
    assert!(!renamed());
    fs::remove_file(&before).unwrap();
    assert!(!renamed());
    // Nor is an error of the host's, here of a link that leads to itself.
    for link in [&path, &before] {
        let _ = fs::remove_file(link);
        std::os::unix::fs::symlink(link, link).unwrap();
        assert!(fs::metadata(link).is_err_and(|e| e.kind() != io::ErrorKind::NotFound));
        assert!(!renamed());
    }
}

/// A file that another program has for a moment is opened when it is free.
#[test]
fn the_opening_is_tried_again() {
    let d = Scratch::new("again");
    let path = d.0.join(FILE);
    let mut options = OpenOptions::new();
    options.read(true);
    assert!(open_within(&options, &path, Duration::ZERO).is_err());
    let later = path.clone();
    let writer = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(120));
        fs::write(later, "x").unwrap();
    });
    open_within(&options, &path, Duration::from_secs(30)).unwrap();
    writer.join().unwrap();
}

/// A file that takes no more ends the log with one word of it, and holds
/// up nobody.
#[test]
fn an_error_is_told_once() {
    let d = Scratch::new("error");
    let mut w = Writer::new(&d.0, "CPC T", 10);
    w.begin(&at("2026-12-28", "10:00:00", "+01:00")).unwrap();
    fs::create_dir(d.0.join(BEFORE)).unwrap();
    let (say, said) = mpsc::channel();
    let log = RunLog::start(&d.0, w, move |e| say.send(e).unwrap()).unwrap();
    for _ in 0..100 {
        log.message("a line");
    }
    log.flush(FLUSHING);
    assert_eq!(said.try_iter().count(), 1);
    assert!(log.shared.ended.load(Ordering::Relaxed));
    log.message("a line");
    log.flush(FLUSHING);
    assert_eq!(log.shared.waiting.load(Ordering::Relaxed), 0);
}

/// What a disk that hangs keeps waiting is limited, and what was left out
/// is told.
#[test]
fn what_waits_for_the_disk_is_limited() {
    let (to, from) = channel();
    let log = RunLog {
        to,
        shared: Arc::default(),
    };
    // Nobody writes yet.
    let much = "x".repeat(WAITING / 4);
    for _ in 0..10 {
        log.message(&much);
    }
    assert!(log.shared.waiting.load(Ordering::Relaxed) <= WAITING);
    let left_out = log.shared.left_out.load(Ordering::Relaxed);
    assert_eq!(left_out, 7);
    // Room again: the next line comes after a word of those left out.
    let d = Scratch::new("limited");
    let mut w = Writer::new(&d.0, "CPC T", u64::MAX / 4);
    w.begin(&at("2026-12-28", "10:00:00", "+01:00")).unwrap();
    let shared = Arc::clone(&log.shared);
    let thread = std::thread::spawn(move || serve(w, &from, &shared, |e| panic!("{e}")));
    while log.shared.waiting.load(Ordering::Relaxed) > 0 {
        std::thread::sleep(Duration::from_millis(5));
    }
    log.message("the next");
    drop(log);
    thread.join().unwrap();
    let text = d.read(FILE);
    let last: Vec<&str> = text.lines().rev().take(2).collect();
    assert!(last[0].ends_with("  the next"), "{}", last[0]);
    assert!(
        last[1].contains("*** 7 entries left out here"),
        "{}",
        last[1]
    );
}

/// A panic, which may end the process, is in the log when its hook has
/// run.
#[test]
fn a_panic_is_in_the_log() {
    let d = Scratch::new("panic");
    let log = RunLog::open(&d.0, "CPC T", |e| panic!("{e}")).unwrap();
    log.message("before");
    log.log_panics();
    let panicked = std::panic::catch_unwind(|| panic!("a test's panic"));
    // The hook of this process again as it was.
    let _ = std::panic::take_hook();
    assert!(panicked.is_err());
    let text = d.read("logs/run.log");
    assert!(text.contains("  before\n"), "{text}");
    assert!(text.contains("  a test's panic\n"), "{text}");
}
