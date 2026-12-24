//! The media libraries (D220 Q10, D231 step 2): the CPC's, its directory
//! without its control entries and its dot-files (D231 Q1); the shared
//! one, the storage root `bases` of ferrite.toml, or `$FERRITE_HOME/media`
//! without one (D247 Q6); and the image's, the directory
//! `images/<IMAGE>/` of the CPC's image without its record, which the
//! CPC's own image does not have (D247 step 5d). Every path a client names
//! is checked at its use by [`resolve::resolve`], which the
//! operations that name media files call too.

use std::io;
use std::path::{Component, Path, PathBuf};

use ferrite_media::name::{self, Library};
use ferrite_se::config::IMAGES;
use ferrite_se_api::{self as api, CpcStateName, MediaFile, MediaLibrary, Problem, ProblemType};

use crate::{Se, number};

pub(crate) mod dasd;
pub(crate) mod list;
pub(crate) mod resolve;
pub(crate) mod serve;

/// The libraries, in the order `listMedia` has them.
pub(crate) const LIBRARIES: [Library; 3] = [Library::Cpc, Library::Shared, Library::Image];

/// `library` as `listMedia` and a query name it.
pub(crate) fn wire(library: Library) -> MediaLibrary {
    match library {
        Library::Cpc => MediaLibrary::Cpc,
        Library::Shared => MediaLibrary::Shared,
        Library::Image => MediaLibrary::Image,
    }
}

/// The path `path` of `library` as a message names it: with its library
/// unless it is the CPC's.
pub(crate) fn shown(library: Library, path: &str) -> String {
    match library {
        Library::Cpc => path.to_string(),
        _ => format!("{}:{path}", wire(library).name()),
    }
}

/// The home of the CPC directory `dir`: `$FERRITE_HOME` where that is
/// `$FERRITE_HOME/cpcs/<cpc>`, else that of the SE's environment.
pub(crate) fn home(dir: &Path) -> Option<PathBuf> {
    dir.parent()
        .filter(|cpcs| cpcs.file_name().is_some_and(|n| n == "cpcs"))
        .and_then(Path::parent)
        .map(Path::to_path_buf)
        .or_else(|| ferrite_system::places::home(ferrite_system::places::env))
}

/// `path` as one of the directory `root`, by the names alone, `/` between
/// its components; none for `root` itself and for a path outside it.
pub(crate) fn within(root: &Path, path: &Path) -> Option<String> {
    let absolute = |p: &Path| std::path::absolute(p).map(|p| list::lexical(&p)).ok();
    let path = absolute(path)?;
    let rest = path.strip_prefix(absolute(root)?).ok()?;
    let mut parts = Vec::new();
    for c in rest.components() {
        match c {
            Component::Normal(c) => parts.push(c.to_string_lossy()),
            _ => return None,
        }
    }
    (!parts.is_empty()).then(|| parts.join("/"))
}

/// A message of the libraries': `FE08nn` and the severity's letter.
pub(crate) fn message(number: u16, severity: api::Severity, text: String) -> api::Message {
    let letter = match severity {
        api::Severity::Warning => 'W',
        api::Severity::Error => 'E',
        _ => 'I',
    };
    api::Message {
        id: format!("FE{number:04}{letter}"),
        severity,
        text,
        time: Some(crate::now()),
        cpu: None,
        device: None,
        acting_user: None,
        request_id: None,
        line: None,
    }
}

/// FE0820W for a new file, `shown` to the client, whose path on the host
/// is too long for Windows' programs bound by `MAX_PATH`: Ferrite opens it
/// (D228 N5); none for a shorter one.
pub(crate) fn long_path(shown: &str, path: &Path) -> Option<api::Message> {
    name::beyond_max_path(path).then(|| {
        let units = path.to_string_lossy().encode_utf16().count();
        message(
            number::LONG_PATH,
            api::Severity::Warning,
            format!(
                "{shown}: its path on the host has {units} UTF-16 units, 260 or more with \
                 its end: Windows programs bound by MAX_PATH cannot open it; Ferrite can"
            ),
        )
    })
}

/// Makes the directory `dir` and those above it that are not there, and
/// returns the ones it made, the outermost first, for [`unmake_dirs`] to
/// remove when what they were made for fails: a refused or failed upload,
/// or a DASD job's, leaves no empty directory behind.
pub(crate) fn make_dirs(dir: &Path) -> io::Result<Vec<PathBuf>> {
    let mut missing = Vec::new();
    let mut d = dir;
    while std::fs::symlink_metadata(d).is_err() {
        missing.push(d.to_path_buf());
        match d.parent() {
            Some(p) => d = p,
            None => break,
        }
    }
    let mut made = Vec::new();
    for d in missing.into_iter().rev() {
        match std::fs::create_dir(&d) {
            Ok(()) => made.push(d),
            // Made meanwhile by another request, which keeps it.
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
            Err(e) => {
                unmake_dirs(&made);
                return Err(e);
            }
        }
    }
    Ok(made)
}

/// Removes the directories that [`make_dirs`] `made`, the innermost
/// first, as long as each is empty: one that another request has put a
/// file into meanwhile stays, and so do those above it.
pub(crate) fn unmake_dirs(made: &[PathBuf]) {
    for d in made.iter().rev() {
        match std::fs::remove_dir(d) {
            Ok(()) => {}
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(_) => break,
        }
    }
}

/// The files that belong to the file `path` beside it and are there, its
/// sidecar and its tracks file (`ferrite_dasd::companions`, D199 Q1,
/// D219), each with its path in the library, where `shown` is the file's.
pub(crate) fn companions(path: &Path, shown: &str) -> Vec<(PathBuf, String)> {
    let base = path.to_string_lossy();
    ferrite_dasd::companions(path)
        .into_iter()
        .filter(|c| std::fs::symlink_metadata(c).is_ok())
        .map(|c| {
            let end = c
                .to_string_lossy()
                .strip_prefix(&*base)
                .map(str::to_owned)
                .unwrap_or_default();
            (c, format!("{shown}{end}"))
        })
        .collect()
}

/// Removes the files that belong to the file `path` beside it
/// ([`companions`]) once the file is deleted or replaced, `done`: they
/// hold the home address flags and the CE and SA tracks of the volume
/// that was there, which a drive would take for those of a new file of
/// that name. 500 for one that cannot be removed, named.
pub(crate) fn remove_companions(path: &Path, shown: &str, done: &str) -> Result<(), Problem> {
    for (c, named) in companions(path, shown) {
        match std::fs::remove_file(&c) {
            Ok(()) => {}
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => {
                return Err(crate::failed(format!(
                    "{shown}: {done}, but {named} could not be removed: {e}; it belongs to \
                     the volume that was there: delete it"
                )));
            }
        }
    }
    Ok(())
}

/// The library a client names, the CPC's by default; none for a name
/// this version does not know.
pub(crate) fn library_of(library: Option<&MediaLibrary>) -> Option<Library> {
    match library {
        Some(MediaLibrary::Shared) => Some(Library::Shared),
        Some(MediaLibrary::Image) => Some(Library::Image),
        Some(MediaLibrary::Cpc) | None => Some(Library::Cpc),
        Some(_) => None,
    }
}

impl Se {
    /// The devices of the CPC's `emio.toml`, which hold their files from
    /// the power-on reset to the power-off; while the SE cannot ask the
    /// CPC process, they are taken to hold them. A CPC process of version
    /// 3 says what each holds (D242). A configuration
    /// the CPC cannot read names no file: the power-on refuses it.
    pub(crate) fn devices(&self) -> list::Devices {
        let attached = matches!(
            self.cpc().state,
            CpcStateName::NotOperating
                | CpcStateName::Operating
                | CpcStateName::StatusCheck
                | CpcStateName::Incompatible
        );
        let states = self.device_states();
        self.directory()
            .map(|d| list::Devices::of(&d, &self.name, attached, states.as_deref()))
            .unwrap_or_default()
    }

    /// Removes from the libraries the temporary files of uploads that
    /// never ended ([`serve::sweep`]), each told by FE0825I: run at the
    /// SE's start, beside its serving. A library that is not there has
    /// none.
    pub(crate) fn sweep(&self) {
        for library in LIBRARIES {
            let Ok(root) = self.library_root(library) else {
                continue;
            };
            for path in serve::sweep(&root, library) {
                let shown = shown(library, &path);
                self.say(message(
                    number::UPLOAD_SWEPT,
                    api::Severity::Info,
                    format!("{shown}: removed, the temporary file of an upload that never ended"),
                ));
            }
        }
    }

    /// The root of `library`: 404 for the shared one of an SE without a
    /// home and for the image's of a CPC whose image is its own, 409
    /// `wrong-state` for that of an image on storage that is not there.
    pub(crate) fn library_root(&self, library: Library) -> Result<PathBuf, Problem> {
        let none = |detail: String| crate::problem(ProblemType::NotFound, 404, detail);
        match library {
            Library::Cpc => Ok(self.dir.clone()),
            Library::Shared => match self.storage_roots()? {
                Some((roots, home)) => Ok(roots.bases(&home)),
                None => Err(none(
                    "no shared library: the SE has no $FERRITE_HOME".into(),
                )),
            },
            Library::Image => match self.image_put_on()? {
                Some(name) => Ok(self.dir.join(IMAGES).join(name)),
                None => Err(none(format!(
                    "no image library: the image of the CPC {} is its own, with no system put \
                     on it",
                    self.name
                ))),
            },
        }
    }

    /// The roots of the libraries that are there now, to name the files the
    /// CPC process opened by ([`Self::media_ref`]): the image's before the
    /// CPC's, whose directory has it. Without a look at the images'
    /// storage, which may not answer.
    pub(crate) fn library_roots(&self) -> Vec<(Library, PathBuf)> {
        let image = self
            .seen_image_put_on()
            .map(|name| (Library::Image, self.dir.join(IMAGES).join(name)));
        let shared = self.library_root(Library::Shared).ok();
        image
            .into_iter()
            .chain([(Library::Cpc, self.dir.clone())])
            .chain(shared.map(|root| (Library::Shared, root)))
            .collect()
    }

    /// The files of one library, or of each that is there (`listMedia`):
    /// the CPC's first, with the kinds the devices give them and the
    /// devices that hold them ([`Se::devices`]).
    pub(crate) fn media(&self, library: Option<MediaLibrary>) -> Result<Vec<MediaFile>, Problem> {
        let devices = self.devices();
        let roots = self.library_roots();
        let mut files = Vec::new();
        for name in LIBRARIES {
            if library.as_ref().is_some_and(|l| *l != wire(name)) {
                continue;
            }
            let root = match self.library_root(name) {
                Ok(root) => root,
                // Not one of the CPC's, or not there now, which FE0842W
                // told: the others are listed.
                Err(p) if library.is_none() && matches!(p.status, Some(404 | 409)) => continue,
                Err(p) => return Err(p),
            };
            files.extend(list::files(&root, &roots, name, &devices)?);
        }
        Ok(files)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn directories_made_and_unmade() {
        let dir = std::env::temp_dir().join(format!("ferrite-dirs-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let made = make_dirs(&dir.join("a/b/c")).unwrap();
        assert_eq!(made, [dir.join("a"), dir.join("a/b"), dir.join("a/b/c")]);
        assert!(make_dirs(&dir.join("a/b/c")).unwrap().is_empty());
        // A file put in meanwhile keeps its directory, and those above.
        std::fs::write(dir.join("a/b/kept"), b"").unwrap();
        unmake_dirs(&made);
        assert!(!dir.join("a/b/c").exists());
        assert!(dir.join("a/b/kept").exists());
        std::fs::remove_file(dir.join("a/b/kept")).unwrap();
        unmake_dirs(&made);
        assert!(!dir.join("a").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_path_too_long_for_max_path() {
        assert!(long_path("a", Path::new("/l/a")).is_none());
        let long = format!("/l/{}", "x".repeat(300));
        let m = long_path("x", Path::new(&long)).unwrap();
        assert_eq!(m.id, "FE0820W");
        assert!(m.text.contains("303 UTF-16 units"), "{}", m.text);
    }
}
