//! The SE API's token at the SE's start (D248 Q1, Q2): kept across the
//! SE's starts in its file ([`ferrite_se_api::token::file`]), made at the
//! first start and again at a start with `--new-token`, and never changed
//! while the SE runs.
//!
//! A new token is written before the SE listens, through a temporary file
//! in the same directory, created new (0600 on Unix), written, flushed to
//! the disk and renamed over the token's file, the directory flushed after
//! the rename on Unix, so that a client that reads the file once `GET
//! /api/version` answers never reads half a token or an old one, and a
//! crash never leaves an empty file. A token's file that does not hold a
//! token, whose mode lets others read or write it, or, on Unix, that
//! another user owns, stops the start (FE0841E): the SE never replaces a
//! token on its own, which would drop every client that keeps it.

use std::io;
use std::path::{Path, PathBuf};

use ferrite_se_api::token::{self, ApiToken, BadFile};

/// How the token came to be the SE's at its start.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Placed {
    /// The file's, kept from an earlier start.
    Kept,
    /// A new one: there was no file, or the start asked for one.
    Made,
}

/// The SE's token at its start, for the CPC directory `dir`: its file's,
/// or a new one where there is none or `new` asks for one; with the file
/// and how it came. The error names the file and the way out.
pub(crate) fn place(dir: &Path, new: bool) -> Result<(ApiToken, PathBuf, Placed), String> {
    let file = token::file(dir).map_err(|e| format!("the SE API's token has no file: {e}"))?;
    if !new {
        match token::private(&file).and_then(|()| token::read(&file)) {
            Ok(t) => {
                return match owned(&file) {
                    Ok(true) => Ok((t, file, Placed::Kept)),
                    Ok(false) => Err(format!(
                        "{}: another user owns it: a start with --new-token replaces it",
                        file.display()
                    )),
                    Err(e) => Err(format!(
                        "{}: its owner cannot be checked: {e}",
                        file.display()
                    )),
                };
            }
            Err(BadFile::Unread(e)) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e @ BadFile::Open(_)) => {
                return Err(format!(
                    "{}: {e}: `chmod 600 {}` makes it its owner's alone, or a start with \
                     --new-token replaces it",
                    file.display(),
                    file.display()
                ));
            }
            Err(e) => {
                return Err(format!(
                    "{}: {e}: a start with --new-token replaces it",
                    file.display()
                ));
            }
        }
    }
    let made = ferrite_control::Token::new()
        .map_err(|e| format!("the SE API's token cannot be made: {e}"))?;
    let made = ApiToken::parse(made.as_str()).expect("a control token is an API token");
    token::write(&file, &made).map_err(|e| format!("{}: {e}", file.display()))?;
    Ok((made, file, Placed::Made))
}

/// Whether this process's effective user owns `file`, on Unix: std cannot
/// name that user, so a file the process creates beside `file`, whose
/// owner it is, names it. Elsewhere always.
fn owned(file: &Path) -> io::Result<bool> {
    #[cfg(unix)]
    {
        use std::fs;
        use std::os::unix::fs::MetadataExt;
        let dir = file.parent().unwrap_or(Path::new("."));
        let probe = dir.join(format!(".se.token.owner-{}", std::process::id()));
        match fs::remove_file(&probe) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
            _ => {}
        }
        let me = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&probe)
            .and_then(|f| f.metadata())
            .map(|m| m.uid());
        let _ = fs::remove_file(&probe);
        Ok(fs::metadata(file)?.uid() == me?)
    }
    #[cfg(not(unix))]
    {
        let _ = file;
        Ok(true)
    }
}

/// Unix only: on Windows the token's file lies in the user's own
/// `%LOCALAPPDATA%`, not in the directory a test makes, and no mode bits
/// guard it; `bin/ferrite/tests/se.rs` starts the SE there.
#[cfg(all(test, not(windows)))]
mod tests {
    use std::fs;

    use super::*;

    /// A CPC directory of its own under the system's temporary one.
    fn scratch(name: &str) -> PathBuf {
        let d =
            std::env::temp_dir().join(format!("ferrite-se-token-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn made_at_the_first_start_kept_after_and_new_on_request() {
        let d = scratch("place");
        let (first, file, how) = place(&d, false).unwrap();
        assert_eq!((file.clone(), how), (d.join("se.token"), Placed::Made));
        assert_eq!(
            fs::read_to_string(&file).unwrap(),
            format!("{}\n", first.as_str())
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(&file).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600);
        }
        let (again, _, how) = place(&d, false).unwrap();
        assert_eq!((again.as_str(), how), (first.as_str(), Placed::Kept));
        let (new, _, how) = place(&d, true).unwrap();
        assert_eq!(how, Placed::Made);
        assert_ne!(new.as_str(), first.as_str());
        assert_eq!(place(&d, false).unwrap().0.as_str(), new.as_str());
        // No temporary file is left, nor the owner's probe.
        let names: Vec<_> = fs::read_dir(&d)
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert_eq!(names, ["se.token"]);
        fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn a_damaged_or_open_file_stops_the_start_until_replaced() {
        let d = scratch("bad");
        let file = d.join("se.token");
        fs::write(&file, "not a token\n").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&file, fs::Permissions::from_mode(0o600)).unwrap();
        }
        let e = place(&d, false).unwrap_err();
        assert!(e.contains("does not hold a token"), "{e}");
        assert!(e.ends_with("a start with --new-token replaces it"), "{e}");
        assert_eq!(fs::read_to_string(&file).unwrap(), "not a token\n");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let (t, ..) = place(&d, true).unwrap();
            fs::set_permissions(&file, fs::Permissions::from_mode(0o644)).unwrap();
            let e = place(&d, false).unwrap_err();
            assert!(
                e.contains("its mode 644 lets others read or write it"),
                "{e}"
            );
            assert!(e.contains("`chmod 600 "), "{e}");
            fs::set_permissions(&file, fs::Permissions::from_mode(0o600)).unwrap();
            assert_eq!(place(&d, false).unwrap().0.as_str(), t.as_str());
        }
        fs::remove_dir_all(&d).unwrap();
    }
}
