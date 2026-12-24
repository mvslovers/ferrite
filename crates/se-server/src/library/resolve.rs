//! A path of a media library, checked (D231): by the names' rules
//! (`ferrite_media::name`), then each component on the disk, at its use.
//! No link is followed: a component that is a symbolic link, or on
//! Windows a junction (std takes both for links), is refused, so that no
//! path leaves its library however its directories change between two
//! uses.

use std::fs::Metadata;
use std::io;
use std::path::{Path, PathBuf};

use ferrite_media::name::{self, Host, Library, NameError, Refusal};
use ferrite_se_api::{FieldError, Problem, ProblemType};

use crate::problem;

/// The status of `outside-media-library`.
pub(crate) const OUTSIDE: u16 = 403;

/// A path of a library, checked: where it is, and what is there.
#[derive(Debug)]
pub(crate) struct Resolved {
    /// The path on the disk.
    pub path: PathBuf,
    /// Its components, as the client named them.
    pub components: Vec<String>,
    /// What is there: none for a file that is not there (yet).
    pub metadata: Option<Metadata>,
}

/// Why a name is refused, as a problem: `outside-media-library` for what
/// would leave the library or is not a medium (a leading `/`, a dot, a
/// control entry of the CPC directory, an image's record), 422 `invalid`
/// for a name no host or Windows takes, the parameter `path` named.
pub(crate) fn refused(e: &NameError) -> Problem {
    match e.refusal {
        Refusal::Absolute | Refusal::Hidden | Refusal::ControlEntry | Refusal::Record => {
            problem(ProblemType::OutsideMediaLibrary, OUTSIDE, e.to_string())
        }
        _ => Problem::invalid(vec![FieldError::parameter("path", e.to_string())]),
    }
}

/// Resolves `path` in `library`, whose root is `root`: the names by the
/// rules of this host, or of every host for a name `new` (D231 Q4), then
/// each component on the disk: every one before the last a directory
/// that is there and no link, the last no link if it is there. A `new`
/// path may also name directories that are not there yet, which its
/// write makes.
pub(crate) fn resolve(
    root: &Path,
    library: Library,
    path: &str,
    new: bool,
) -> Result<Resolved, Problem> {
    let components = if new {
        name::check_new(path, library)
    } else {
        name::check(path, library, Host::THIS)
    }
    .map_err(|e| refused(&e))?;
    let mut at = root.to_path_buf();
    let last = components.len() - 1;
    let mut metadata = None;
    for (i, c) in components.iter().enumerate() {
        at.push(c);
        let m = match std::fs::symlink_metadata(&at) {
            Ok(m) => m,
            Err(e) if e.kind() == io::ErrorKind::NotFound && (i == last || new) => {
                at.extend(&components[i + 1..]);
                break;
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                return Err(problem(
                    ProblemType::NotFound,
                    404,
                    format!("{path}: no directory {c:?} in the library"),
                ));
            }
            Err(e) => return Err(crate::failed(format!("{path}: {e}"))),
        };
        if m.file_type().is_symlink() {
            return Err(problem(
                ProblemType::OutsideMediaLibrary,
                OUTSIDE,
                format!("{path}: {c:?} is a link, which the SE does not follow"),
            ));
        }
        if i < last && !m.is_dir() {
            return Err(problem(
                ProblemType::NotFound,
                404,
                format!("{path}: {c:?} is not a directory"),
            ));
        }
        if i == last {
            metadata = Some(m);
        }
    }
    Ok(Resolved {
        path: at,
        components: components.iter().map(|c| c.to_string()).collect(),
        metadata,
    })
}

#[cfg(test)]
mod tests;
