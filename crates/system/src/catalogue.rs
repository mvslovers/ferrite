//! Where templates and systems are found (D247 Q7), the later winning on
//! the same name:
//!
//! 1. built into the binary (`include_str!` of `cpc-templates/` and
//!    `cpc-systems/`), the ones its gate tested;
//! 2. `$FERRITE_HOME/templates/<name>/` and `$FERRITE_HOME/systems/<name>/`;
//! 3. a path given (`--template <dir>`, `--from <dir>`): an argument with
//!    `/` or `\`, or one that begins with `.`, is a path, any other a name;
//! 4. a release directory that carries its own `ferrite-system.toml` (a
//!    distribution that brings its own description), with the system's
//!    own files in `ferrite-system/` beside it.
//!
//! What comes from outside the binary is read by [`crate::files::read_dir`]
//! and checked as a built-in one is, and more strictly (Q7).

use std::collections::BTreeMap;
use std::fmt;
use std::path::{Path, PathBuf};

use crate::files::read_dir;
use crate::system::{self, System};
use crate::template::Template;

/// Where a template or a system was found.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Source {
    /// Built into the binary.
    BuiltIn,
    /// `$FERRITE_HOME/templates/<name>/` or `$FERRITE_HOME/systems/<name>/`.
    Home(PathBuf),
    /// A directory named on the command line.
    Path(PathBuf),
    /// A release directory with its own `ferrite-system.toml`.
    Release(PathBuf),
}

impl fmt::Display for Source {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Source::BuiltIn => f.write_str("built in"),
            Source::Home(p) | Source::Path(p) => write!(f, "{}", p.display()),
            Source::Release(p) => write!(f, "{}", p.join(system::RELEASE_MANIFEST).display()),
        }
    }
}

/// A file built into the binary: its path in its directory and its text.
pub type File = (&'static str, &'static str);

/// The files of a template or a system built into the binary.
macro_rules! built_in {
    ($dir:literal, $name:literal: $($file:literal),* $(,)?) => {
        (
            $name,
            &[$(($file, include_str!(concat!("../../../", $dir, "/", $name, "/", $file)))),*],
        )
    };
}

/// The templates built into the binary: each directory of
/// `cpc-templates/` and its files. A test checks that the directories
/// have no other file.
pub const BUILT_IN_TEMPLATES: &[(&str, &[File])] = &[
    built_in!("cpc-templates", "3033-mvsce":
        "template.toml",
        "README.md",
        "cpc.toml",
        "emio.toml",
        "iocds/A0.iocp",
    ),
    built_in!("cpc-templates", "3033-tk4":
        "template.toml",
        "README.md",
        "cpc.toml",
        "emio.toml",
        "iocds/A0.iocp",
        "jcl/dummy",
    ),
    built_in!("cpc-templates", "3033-tk5":
        "template.toml",
        "README.md",
        "cpc.toml",
        "emio.toml",
        "iocds/A0.iocp",
    ),
    built_in!("cpc-templates", "4381-vm370ce":
        "template.toml",
        "README.md",
        "cpc.toml",
        "emio.toml",
        "iocds/A0.iocp",
    ),
];

/// The systems built into the binary: each directory of `cpc-systems/`
/// and its files, `system.toml` first.
pub const BUILT_IN_SYSTEMS: &[(&str, &[File])] = &[
    built_in!("cpc-systems", "mvsce":
        "system.toml",
        "README.md",
        "profiles/load/default.toml",
        "SCRIPTS/SHUTDOWN.RC",
    ),
    built_in!("cpc-systems", "tk4":
        "system.toml",
        "README.md",
        "profiles/load/default.toml",
        "scripts/shutdown",
    ),
    built_in!("cpc-systems", "tk5":
        "system.toml",
        "README.md",
        "profiles/load/default.toml",
        "scripts/shutdown",
    ),
    built_in!("cpc-systems", "vm370ce":
        "system.toml",
        "README.md",
        "profiles/load/default.toml",
    ),
];

fn owned(files: &[File]) -> Vec<(String, String)> {
    files
        .iter()
        .map(|(p, t)| ((*p).to_string(), (*t).to_string()))
        .collect()
}

/// The built-in template of the directory `name` and the files `files`.
fn built_in_template(name: &str, files: &[File]) -> Result<Template, String> {
    let t = Template::parse(owned(files), Source::BuiltIn)?;
    if t.manifest.name != name {
        return Err(format!(
            "template {name}: template.toml names {}",
            t.manifest.name
        ));
    }
    Ok(t)
}

/// The built-in system of the directory `name` and the files `files`.
fn built_in_system(name: &str, files: &[File]) -> Result<System, String> {
    let mut files = owned(files);
    let i = files
        .iter()
        .position(|(p, _)| p == system::MANIFEST)
        .ok_or_else(|| format!("system {name}: no {}", system::MANIFEST))?;
    let (_, manifest) = files.remove(i);
    let s = System::parse(&manifest, files, Source::BuiltIn)?;
    if s.manifest.system != name {
        return Err(format!(
            "system {name}: system.toml names {}",
            s.manifest.system
        ));
    }
    Ok(s)
}

/// The templates built into the binary.
pub fn built_in_templates() -> Result<Vec<Template>, String> {
    BUILT_IN_TEMPLATES
        .iter()
        .map(|(name, files)| built_in_template(name, files))
        .collect()
}

/// The systems built into the binary.
pub fn built_in_systems() -> Result<Vec<System>, String> {
    BUILT_IN_SYSTEMS
        .iter()
        .map(|(name, files)| built_in_system(name, files))
        .collect()
}

/// Whether the argument `arg` of `--template` or `--from` is a path: it
/// has `/` or `\`, or begins with `.`; any other is a name.
pub fn is_path(arg: &str) -> bool {
    arg.contains('/') || arg.contains('\\') || arg.starts_with('.')
}

/// The template in the directory `dir`, found as `source`.
pub fn template_dir(dir: &Path, source: Source) -> Result<Template, String> {
    Template::parse(read_dir(dir)?, source)
}

/// The system in the directory `dir` (its `system.toml` and its own
/// files), found as `source`.
pub fn system_dir(dir: &Path, source: Source) -> Result<System, String> {
    let mut files = read_dir(dir)?;
    let i = files
        .iter()
        .position(|(p, _)| p == system::MANIFEST)
        .ok_or_else(|| format!("{}: no {}", dir.display(), system::MANIFEST))?;
    let (_, manifest) = files.remove(i);
    System::parse(&manifest, files, source)
}

/// The system that the release directory `dir` carries, if it has a
/// `ferrite-system.toml`: its own files in `ferrite-system/`, if there.
pub fn release_system(dir: &Path) -> Result<Option<System>, String> {
    let manifest = dir.join(system::RELEASE_MANIFEST);
    let meta = match std::fs::symlink_metadata(&manifest) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(format!("{}: {e}", manifest.display())),
        Ok(m) => m,
    };
    if !meta.is_file() || meta.len() > crate::files::MAX_SIZE {
        return Err(format!(
            "{}: not a plain file of at most {} bytes",
            manifest.display(),
            crate::files::MAX_SIZE
        ));
    }
    let text =
        std::fs::read_to_string(&manifest).map_err(|e| format!("{}: {e}", manifest.display()))?;
    let own = dir.join(system::RELEASE_FILES);
    let files = if std::fs::symlink_metadata(&own).is_ok() {
        read_dir(&own)?
    } else {
        Vec::new()
    };
    System::parse(&text, files, Source::Release(dir.to_path_buf())).map(Some)
}

/// The template `arg`: a path (see [`is_path`]), or a name, found in
/// `$FERRITE_HOME/templates/` before the built-in ones.
pub fn template(arg: &str, home: Option<&Path>) -> Result<Template, String> {
    if is_path(arg) {
        return template_dir(Path::new(arg), Source::Path(PathBuf::from(arg)));
    }
    crate::name::catalogue(arg).map_err(|e| format!("--template {e}"))?;
    if let Some(home) = home {
        let dir = home.join("templates").join(arg);
        if std::fs::symlink_metadata(&dir).is_ok() {
            let t = template_dir(&dir, Source::Home(dir.clone()))?;
            if t.manifest.name != arg {
                return Err(format!(
                    "{}: template.toml names {}, not {arg}",
                    dir.display(),
                    t.manifest.name
                ));
            }
            return Ok(t);
        }
    }
    let all = built_in_templates()?;
    let names: Vec<String> = all.iter().map(|t| t.manifest.name.clone()).collect();
    all.into_iter()
        .find(|t| t.manifest.name == arg)
        .ok_or_else(|| {
            format!(
                "--template {arg}: no such template; `ferrite templates` lists them: {}",
                names.join(", ")
            )
        })
}

/// The system `arg`: a path (see [`is_path`]), a release directory with
/// its own `ferrite-system.toml` or a directory with `system.toml`, or a
/// name, found in `$FERRITE_HOME/systems/` before the built-in ones.
pub fn system(arg: &str, home: Option<&Path>) -> Result<System, String> {
    if is_path(arg) {
        let dir = Path::new(arg);
        if let Some(s) = release_system(dir)? {
            return Ok(s);
        }
        return system_dir(dir, Source::Path(PathBuf::from(arg)));
    }
    crate::name::catalogue(arg).map_err(|e| format!("--from {e}"))?;
    if let Some(home) = home {
        let dir = home.join("systems").join(arg);
        if std::fs::symlink_metadata(&dir).is_ok() {
            return home_system(arg, &dir);
        }
    }
    let all = built_in_systems()?;
    let names: Vec<String> = all.iter().map(|s| s.manifest.system.clone()).collect();
    all.into_iter()
        .find(|s| s.manifest.system == arg)
        .ok_or_else(|| {
            format!(
                "--from {arg}: no such system; `ferrite systems` lists them: {}",
                names.join(", ")
            )
        })
}

/// The system `name` of `$FERRITE_HOME/systems/`, in its directory `dir`
/// there.
fn home_system(name: &str, dir: &Path) -> Result<System, String> {
    let s = system_dir(dir, Source::Home(dir.to_path_buf()))?;
    if s.manifest.system != name {
        return Err(format!(
            "{}: system.toml names {}, not {name}",
            dir.display(),
            s.manifest.system
        ));
    }
    Ok(s)
}

/// The entries of `$FERRITE_HOME/<kind>/`, by name; none if it is not
/// there.
fn home_entries(home: Option<&Path>, kind: &str) -> Result<Vec<(String, PathBuf)>, String> {
    home.map_or(Ok(Vec::new()), |home| dir_entries(&home.join(kind)))
}

/// The entries of the directory `dir`, by name, but its dot-files; none if
/// it is not there.
fn dir_entries(dir: &Path) -> Result<Vec<(String, PathBuf)>, String> {
    let rd = match std::fs::read_dir(dir) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(format!("{}: {e}", dir.display())),
        Ok(rd) => rd,
    };
    let mut out = Vec::new();
    for e in rd {
        let e = e.map_err(|e| format!("{}: {e}", dir.display()))?;
        let name = e.file_name().to_string_lossy().into_owned();
        if name.starts_with('.') {
            continue;
        }
        out.push((name, e.path()));
    }
    out.sort();
    Ok(out)
}

/// Every template, by name: the built-in ones and `$FERRITE_HOME`'s, one
/// there replacing the built-in one of its name. One that does not read
/// is listed by its error.
pub fn templates(home: Option<&Path>) -> Result<Vec<Result<Template, String>>, String> {
    let mut out: Vec<Result<Template, String>> =
        built_in_templates()?.into_iter().map(Ok).collect();
    for (name, dir) in home_entries(home, "templates")? {
        let t = crate::name::catalogue(&name)
            .map_err(|e| format!("{}: {e}", dir.display()))
            .and_then(|()| template_dir(&dir, Source::Home(dir.clone())));
        out.retain(|o| !matches!(o, Ok(b) if b.manifest.name == name));
        out.push(t);
    }
    Ok(out)
}

/// A system as a catalogue lists it ([`entries`]).
#[derive(Clone, Debug)]
pub struct Entry {
    /// Its name; for one that does not read, its directory's, which need
    /// not be a system's name.
    pub name: String,
    /// Where it was found.
    pub source: Source,
    /// The system, or why it does not read.
    pub system: Result<System, String>,
}

/// Every system, by name, each name once: the built-in ones;
/// `$FERRITE_HOME`'s, one there replacing the built-in one of its name;
/// and those that the release directories in `downloads`, the storage root
/// of that name, carry, which replace both (the later winning, Q7). One
/// that does not read is listed by its error, but a release's never
/// replaces another; so is a name that two release directories carry.
pub fn entries(home: Option<&Path>, downloads: Option<&Path>) -> Result<Vec<Entry>, String> {
    let mut all = BTreeMap::new();
    let mut add = |e: Entry| {
        all.insert(e.name.clone(), e);
    };
    for s in built_in_systems()? {
        add(Entry {
            name: s.manifest.system.clone(),
            source: Source::BuiltIn,
            system: Ok(s),
        });
    }
    for (name, dir) in home_entries(home, "systems")? {
        let system = crate::name::catalogue(&name)
            .map_err(|e| format!("{}: {e}", dir.display()))
            .and_then(|()| home_system(&name, &dir));
        add(Entry {
            name,
            source: Source::Home(dir),
            system,
        });
    }
    let mut carried: BTreeMap<String, PathBuf> = BTreeMap::new();
    let mut unread = Vec::new();
    for (name, dir) in downloads.map_or(Ok(Vec::new()), dir_entries)? {
        // An archive beside what it unpacked to.
        if !dir.is_dir() {
            continue;
        }
        let source = Source::Release(dir.clone());
        match release_system(&dir) {
            // A release that a system of the catalogue describes.
            Ok(None) => {}
            Ok(Some(s)) => {
                let name = s.manifest.system.clone();
                let system = match carried.insert(name.clone(), dir.clone()) {
                    None => Ok(s),
                    Some(other) => Err(format!(
                        "{} and {} both carry the system {name}: keep one of them there",
                        other.display(),
                        dir.display()
                    )),
                };
                add(Entry {
                    name,
                    source,
                    system,
                });
            }
            Err(why) => unread.push(Entry {
                name: name.to_ascii_lowercase(),
                source,
                system: Err(why),
            }),
        }
    }
    for e in unread {
        all.entry(e.name.clone()).or_insert(e);
    }
    Ok(all.into_values().collect())
}

/// Every system, by name, as [`entries`] lists them, without the
/// downloads.
pub fn systems(home: Option<&Path>) -> Result<Vec<Result<System, String>>, String> {
    Ok(entries(home, None)?.into_iter().map(|e| e.system).collect())
}
