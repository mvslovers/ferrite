//! A test's scratch directory: `ferrite-<name>-<pid>` in the system's
//! temporary directory (`std::env::temp_dir`, so `TMPDIR` where set),
//! empty at the start and removed when the guard is dropped, also when
//! the test panics. With `FERRITE_KEEP_SCRATCH` set, the directory of a
//! test that panics stays for a look. What a killed run leaves behind
//! stays: a directory whose process no longer runs may be removed.
//! On Windows what a program has in the user's profile for the directory
//! goes with it.
//!
//! Shared by the crate's tests: `common` declares it, the integration
//! tests without `common` and the unit tests (`lib.rs`) take it by path.

use std::ffi::OsStr;
use std::ops::Deref;
use std::path::{Path, PathBuf};

/// The directory, removed with the guard.
pub struct Scratch(PathBuf);

impl Scratch {
    /// The empty directory `ferrite-<name>-<pid>`; what an earlier run of
    /// the same process number left there goes first.
    pub fn new(name: &str) -> Scratch {
        let d = std::env::temp_dir().join(format!("ferrite-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        Scratch(d)
    }
}

impl Deref for Scratch {
    type Target = Path;
    fn deref(&self) -> &Path {
        &self.0
    }
}

impl AsRef<Path> for Scratch {
    fn as_ref(&self) -> &Path {
        &self.0
    }
}

impl AsRef<OsStr> for Scratch {
    fn as_ref(&self) -> &OsStr {
        self.0.as_os_str()
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        if std::thread::panicking() && std::env::var_os("FERRITE_KEEP_SCRATCH").is_some() {
            eprintln!("scratch directory kept: {}", self.0.display());
            return;
        }
        #[cfg(windows)]
        forget(&self.0);
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Removes what the SE and the CPC process of the CPC directory `dir` have
/// in the user's profile on Windows, and elsewhere in `dir`: their tokens,
/// and the record of an SE that was killed. The tests' own process looks
/// for the tokens there too, so that the programs get no other place.
#[cfg(windows)]
fn forget(dir: &Path) {
    use ferrite_se_api::{places, token};
    let tokens = [
        token::file(dir),
        ferrite_control::files::Files::of(dir).map(|f| f.token),
    ];
    for file in tokens.into_iter().flatten() {
        let _ = std::fs::remove_file(file);
    }
    let (Ok(key), Some(records)) = (token::key(dir), places::run(places::env)) else {
        return;
    };
    for entry in std::fs::read_dir(records).into_iter().flatten().flatten() {
        let name = entry.file_name();
        if name.to_string_lossy().contains(&format!("-{key}.")) {
            let _ = std::fs::remove_file(entry.path());
        }
    }
}
