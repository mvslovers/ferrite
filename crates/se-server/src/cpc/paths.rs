//! The directories of the SE's host, which no answer of the SE's
//! names: a client on another host can do nothing with them, and they
//! tell the user's name and how the host is laid out.
//!
//! The SE's texts come from everywhere, a profile's reader, the CPC
//! process, the file system. So they are not cleaned where they arise but
//! where they leave the SE: each event as it is published
//! ([`Events::publish`](crate::events::Events::publish)), a job as it
//! ends, a problem as its reply is written, and the log's entries as they
//! are read. The files of `logs/`, which the host's user reads, keep the
//! paths.
//!
//! What a user wrote stays as it is, a configuration file and a console's
//! line, and so does the path of a medium in no library of the SE's.

use std::path::{MAIN_SEPARATOR, Path, PathBuf};
use std::sync::{Mutex, MutexGuard, PoisonError};

use ferrite_se_api::{Event, Job, Message, Problem};
use ferrite_system::storage::{Roots, SETTINGS};

/// The directories, and the names that stand for them. No text needs a
/// look at a file: an event is published under the event log's lock,
/// which a file system that does not answer would hold for every stream.
#[derive(Debug, Default)]
pub(crate) struct Paths {
    /// The CPC directory and `ferrite.toml`, which stay as they are.
    fixed: Vec<Place>,
    roots: Mutex<Known>,
}

/// The home and the storage roots as the SE read them last.
#[derive(Debug, Default)]
struct Known {
    roots: Vec<(PathBuf, &'static str)>,
    /// Theirs and the fixed ones, the longest path first, as one may be in
    /// another.
    places: Vec<Place>,
}

/// A directory, or a file, in one way to write its path.
#[derive(Clone, Debug, PartialEq)]
struct Place {
    /// The path, without a separator at its end.
    at: String,
    name: &'static str,
    /// The CPC directory: a path in it starts after it.
    own: bool,
}

/// `path` in each way that a text may have it, called `name`: as it was
/// given, unless it is one name, which a text may have for something else;
/// in full; and with its links resolved, as far as it is there. A file
/// system's root is none.
fn places(path: &Path, name: &'static str) -> impl Iterator<Item = Place> + use<> {
    let given = (path.components().count() > 1).then(|| path.to_path_buf());
    let full = std::path::absolute(path).ok();
    let found = full.as_deref().and_then(|full| {
        full.ancestors().find_map(|there| {
            let rest = full.strip_prefix(there).ok()?;
            Some(crate::host::full(there).ok()?.join(rest))
        })
    });
    let ways = [given, full, found].into_iter().flatten();
    ways.filter(|way| way.file_name().is_some())
        .map(move |way| Place {
            // The components alone: no separator at the end.
            at: way.components().collect::<PathBuf>().display().to_string(),
            name,
            own: false,
        })
}

impl Paths {
    /// Those of the CPC directory `dir` and of the settings `settings`,
    /// with the storage roots these have now.
    pub fn new(dir: &Path, settings: Option<&Path>) -> Self {
        let own = |place| Place { own: true, ..place };
        let file = settings.map(|file| places(file, SETTINGS));
        let paths = Self {
            fixed: places(dir, "the CPC directory")
                .map(own)
                .chain(file.into_iter().flatten())
                .collect(),
            roots: Mutex::default(),
        };
        // Settings that do not read name none, and the defaults stay.
        let home = crate::library::home(dir);
        let roots = home.as_deref().and_then(|h| Roots::read(settings, h).ok());
        paths.know(&roots.unwrap_or_default(), home.as_deref());
        paths
    }

    fn known(&self) -> MutexGuard<'_, Known> {
        self.roots.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Notes the storage roots `roots` and the home, which the SE has just
    /// read for an operation, whose texts may name them.
    pub fn know(&self, roots: &Roots, home: Option<&Path>) {
        let mut all: Vec<_> = [
            (&roots.volumes, "volumes"),
            (&roots.output, "output"),
            (&roots.tapes, "tapes"),
            (&roots.dumps, "dumps"),
        ]
        .into_iter()
        .filter_map(|(root, name)| Some((root.clone()?, name)))
        .collect();
        if let Some(home) = home {
            all.push((roots.bases(home), "bases"));
            all.push((roots.downloads(home), "downloads"));
            all.push((home.to_path_buf(), "$FERRITE_HOME"));
        }
        if self.known().roots == all && !all.is_empty() {
            return;
        }
        // Not under the lock, as it asks the file system.
        let mut found = self.fixed.clone();
        found.extend(all.iter().flat_map(|(root, name)| places(root, name)));
        found.sort_by_key(|place| std::cmp::Reverse(place.at.len()));
        found.dedup();
        *self.known() = Known {
            roots: all,
            places: found,
        };
    }

    /// `text` without the host's directories: a path in the CPC directory
    /// from there on, one under a storage root by the root's name, one in
    /// the home from `$FERRITE_HOME` on.
    pub fn told(&self, text: String) -> String {
        if text.contains(MAIN_SEPARATOR) {
            told(&text, &self.known().places)
        } else {
            text
        }
    }

    fn text(&self, text: &mut String) {
        *text = self.told(std::mem::take(text));
    }

    /// `problem` without them.
    pub fn problem(&self, problem: &mut Problem) {
        if let Some(detail) = &mut problem.detail {
            self.text(detail);
        }
        for e in problem.errors.iter_mut().flatten() {
            self.text(&mut e.detail);
        }
    }

    /// `messages` without them.
    pub fn messages<'m>(&self, messages: impl IntoIterator<Item = &'m mut Message>) {
        for m in messages {
            self.text(&mut m.text);
        }
    }

    /// `job` without them, its messages and its error.
    pub fn job(&self, job: &mut Job) {
        if let Some(progress) = &mut job.progress {
            self.text(progress);
        }
        self.messages(job.messages.iter_mut().flatten());
        if let Some(p) = &mut job.error {
            self.problem(p);
        }
    }

    /// `event` without them: its message, its hardware message or its job.
    pub fn event(&self, event: &mut Event) {
        let kept = event.hardware_message.as_mut();
        let kept = kept.and_then(|h| Some(&mut h.added.as_mut()?.message));
        self.messages(event.message.iter_mut().chain(kept));
        if let Some(job) = &mut event.job {
            self.job(job);
        }
    }
}

/// `text` with each of `places`, the longest first, by its name.
fn told(text: &str, places: &[Place]) -> String {
    let mut out = String::new();
    let mut before = None;
    let mut rest = text;
    while let Some(c) = rest.chars().next() {
        if before.is_none_or(in_no_path)
            && let Some((name, after)) = places.iter().find_map(|p| p.named(rest))
        {
            out.push_str(name);
            before = Some(MAIN_SEPARATOR);
            rest = after;
            continue;
        }
        out.push(c);
        before = Some(c);
        rest = &rest[c.len_utf8()..];
    }
    out
}

/// Whether `c` is before or after a path in a text, and in none. A path
/// begins only after one, or at the text's start: within a longer path, a
/// directory's name is another directory's.
fn in_no_path(c: char) -> bool {
    c.is_whitespace() || "\"'`()[]{}<>:=,;|".contains(c)
}

impl Place {
    /// What stands for this place where `text` begins with it, on its own
    /// or in a path, and what comes after; `None` where it does not, as
    /// where a name only begins as its own.
    fn named<'t>(&self, text: &'t str) -> Option<(&'static str, &'t str)> {
        // Windows' verbatim paths.
        let text = match text.strip_prefix(r"\\?\") {
            Some(path) if cfg!(windows) => path,
            _ => text,
        };
        let after = text.strip_prefix(&*self.at)?;
        let begins_a_name = |c: char| c.is_alphanumeric() || matches!(c, '-' | '_');
        // A dot at a sentence's end is none of the name.
        if after.trim_start_matches('.').starts_with(begins_a_name) {
            return None;
        }
        let within = after
            .strip_prefix(MAIN_SEPARATOR)
            .filter(|p| self.own && !p.is_empty() && !p.starts_with(in_no_path));
        Some(match within {
            Some(path) => ("", path),
            None => (self.name, after),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `path` in this host's way.
    fn at(path: &str) -> String {
        let root = if cfg!(windows) { "C:" } else { "" };
        let path = path.replace('/', std::path::MAIN_SEPARATOR_STR);
        if path.starts_with(MAIN_SEPARATOR) {
            root.to_owned() + &path
        } else {
            path
        }
    }

    fn place(path: &str, name: &'static str) -> Place {
        let own = name == "the CPC directory";
        Place {
            at: at(path),
            name,
            own,
        }
    }

    /// Each text, with a path of this host's in it, and what is told.
    fn check(places: &[Place], texts: &[(&str, &str)]) {
        for (text, shown) in texts {
            let (before, path) = text.split_once('~').unwrap_or(("", text));
            let text = format!("{before}{}", at(path));
            let once = told(&text, places);
            assert_eq!(once, shown.replace('/', std::path::MAIN_SEPARATOR_STR));
            // A job's texts go through it more than once.
            assert_eq!(told(&once, places), once);
        }
    }

    #[test]
    fn a_directory_by_its_name() {
        let places = [
            place("/srv/home/cpcs/TEST", "the CPC directory"),
            place("/srv/home/media", "bases"),
            place("/srv/home", "$FERRITE_HOME"),
        ];
        check(
            &places,
            &[
                ("/srv/home/cpcs/TEST/emio.toml: denied", "emio.toml: denied"),
                (
                    "in ~/srv/home/cpcs/TEST: done",
                    "in the CPC directory: done",
                ),
                ("in ~/srv/home/cpcs/TEST/", "in the CPC directory/"),
                ("a link to ~/srv/home/cpcs/TEST/../x", "a link to ../x"),
                (
                    "in ~/srv/home/cpcs/TEST2/x",
                    "in $FERRITE_HOME/cpcs/TEST2/x",
                ),
                ("a \"~/srv/home/media/m\"", "a \"bases/m\""),
                ("(~/srv/home/media)", "(bases)"),
                // A sentence's end; with more after the dot it is another.
                ("none in ~/srv/home. Next", "none in $FERRITE_HOME. Next"),
            ],
        );
        for same in ["/srv/home.old: denied", "/srv/home2/x", "/usr/bin/x"] {
            assert_eq!(told(&at(same), &places), at(same));
        }
        // More than once in a text.
        let home = at("/srv/home");
        assert_eq!(
            told(&format!("{home}: none under {home}"), &places),
            "$FERRITE_HOME: none under $FERRITE_HOME"
        );
    }

    /// A directory's path within another path is not that directory.
    #[cfg(unix)]
    #[test]
    fn no_path_is_cut_in_its_middle() {
        let places = [
            place("/tapes", "tapes"),
            place("/reset", "volumes"),
            place("/data", "bases"),
            place("/tmp/x/cpcs/T1", "the CPC directory"),
        ];
        check(
            &places,
            &[
                ("images/T1/tapes/a.het", "images/T1/tapes/a.het"),
                ("profiles/reset/nosuch.toml", "profiles/reset/nosuch.toml"),
                ("https://x.org/data/tk5.zip", "https://x.org/data/tk5.zip"),
                (
                    "/private/tmp/x/cpcs/T1/cpc.toml",
                    "/private/tmp/x/cpcs/T1/cpc.toml",
                ),
                ("path=/data/a:/tapes/b", "path=bases/a:tapes/b"),
                ("I/O on 2026/12/22", "I/O on 2026/12/22"),
            ],
        );
    }

    #[cfg(windows)]
    #[test]
    fn a_verbatim_path() {
        let places = [place("/x/cpcs/T1", "the CPC directory")];
        assert_eq!(told(r"\\?\C:\x\cpcs\T1\cpc.toml", &places), "cpc.toml");
        let other = r"\\?\C:\y\cpc.toml";
        assert_eq!(told(other, &places), other);
    }

    /// Each directory by every way to write its path, and the storage
    /// roots as they were read last.
    #[test]
    fn the_places_of_a_cpc_directory() {
        let host = std::env::temp_dir().join(format!("ferrite-paths-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&host);
        let dir = host.join("home").join("cpcs").join("TEST");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::create_dir_all(host.join("config")).unwrap();
        let settings = host.join("config").join("ferrite.toml");
        // One root in another, and both in none of the defaults' places.
        let (tapes, dumps) = (host.join("disk"), host.join("disk").join("dumps"));
        let text = format!("[storage]\ntapes = {tapes:?}\ndumps = {dumps:?}\n");
        std::fs::write(&settings, text).unwrap();
        let paths = Paths::new(&dir, Some(&settings));
        let sep = MAIN_SEPARATOR;
        let shown = |paths: &Paths, path: &Path| paths.told(path.display().to_string());
        let home = host.join("home");
        let all = [
            (dir.join("a.toml"), "a.toml".to_owned()),
            (home.join("media").join("m"), format!("bases{sep}m")),
            (home.join("downloads"), "downloads".into()),
            (home.join("cpcs"), format!("$FERRITE_HOME{sep}cpcs")),
            (tapes.join("t"), format!("tapes{sep}t")),
            (dumps.join("d"), format!("dumps{sep}d")),
            (settings.clone(), "ferrite.toml".into()),
        ];
        for (path, name) in &all {
            assert_eq!(shown(&paths, path), *name);
        }
        // Settings that do not read hide what the defaults name.
        std::fs::write(&settings, "[storage").unwrap();
        let of_the_defaults = Paths::new(&dir, Some(&settings));
        for (path, name) in &all[..4] {
            assert_eq!(shown(&of_the_defaults, path), *name);
        }
        // The roots as they are read later.
        let roots = Roots {
            volumes: Some(host.join("later")),
            ..Roots::default()
        };
        paths.know(&roots, Some(&home));
        assert_eq!(shown(&paths, &host.join("later")), "volumes");
        assert_eq!(shown(&paths, &tapes), tapes.display().to_string());

        // By a link, and what is at its end, the bases not there yet.
        #[cfg(unix)]
        {
            let link = host.join("link");
            std::os::unix::fs::symlink(&home, &link).unwrap();
            let paths = Paths::new(&link.join("cpcs").join("TEST"), None);
            for home in [&link, &home.canonicalize().unwrap()] {
                assert_eq!(shown(&paths, &home.join("cpcs/TEST/a.toml")), "a.toml");
                assert_eq!(shown(&paths, &home.join("media/m")), "bases/m");
                assert_eq!(shown(&paths, &home.join("x")), "$FERRITE_HOME/x");
            }
        }
        // A relative one, in full as well.
        let paths = Paths::new(&Path::new("nosuch").join("cpcs").join("T1"), None);
        let full = std::path::absolute("nosuch").unwrap();
        assert_eq!(shown(&paths, &full.join("cpcs").join("T1").join("a")), "a");
        assert_eq!(
            shown(&paths, &full.join("media").join("m")),
            format!("bases{sep}m")
        );
        let given = Path::new("nosuch").join("cpcs").join("T1").join("a");
        assert_eq!(shown(&paths, &given), "a");
        std::fs::remove_dir_all(&host).unwrap();
    }
}
