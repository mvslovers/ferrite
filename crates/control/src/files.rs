//! The files of the control connection (D229 Q7): the CPC process's port
//! in `run/cpc.port` of its CPC directory, and the token a service element
//! presents, in `run/cpc.token` (mode 0600) on Unix; on Windows, where std
//! cannot set an ACL, in `%LOCALAPPDATA%\Ferrite\tokens\<key>.token`,
//! private to the user by the profile's ACL, `<key>` the FNV-1a hash of the
//! CPC directory's full path.
//!
//! Beside them is `run/cpc.lock`, which the CPC process holds locked from
//! its start to its end, whichever way it ends: the system releases it. So
//! a service element that did not start the process, and so cannot wait for
//! it as for a child, sees when it is gone, on every host and without a
//! process id. The file stays: a lock holds the file, not its name.

use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};

/// The token of a CPC process: 32 bytes of the system's random source as
/// 64 hexadecimal digits (D229 Q8 (a): getrandom on every host).
#[derive(Clone)]
pub struct Token(String);

impl Token {
    /// A new token.
    pub fn new() -> io::Result<Self> {
        let mut bytes = [0u8; 32];
        getrandom::fill(&mut bytes)
            .map_err(|e| io::Error::other(format!("the system's random source: {e}")))?;
        Ok(Self(bytes.iter().map(|b| format!("{b:02x}")).collect()))
    }

    /// The token as the file has it.
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// Whether `presented` is the token, compared in constant time.
    pub fn matches(&self, presented: &str) -> bool {
        let (a, b) = (self.0.as_bytes(), presented.as_bytes());
        if a.len() != b.len() {
            return false;
        }
        let differ = a.iter().zip(b).fold(0u8, |d, (x, y)| d | (x ^ y));
        std::hint::black_box(differ) == 0
    }
}

impl std::fmt::Debug for Token {
    /// Never the token itself.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Token(..)")
    }
}

/// The 64-bit FNV-1a hash of `bytes`.
pub fn fnv1a(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0xcbf2_9ce4_8422_2325, |h, &b| {
        (h ^ u64::from(b)).wrapping_mul(0x0000_0100_0000_01b3)
    })
}

/// Where a CPC process's port, its token and its lock are.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Files {
    /// The port's file.
    pub port: PathBuf,
    /// The token's file.
    pub token: PathBuf,
    /// The file that the CPC process holds locked while it runs.
    pub lock: PathBuf,
}

impl Files {
    /// The files of the CPC directory `dir`.
    pub fn of(dir: &Path) -> io::Result<Self> {
        let run = dir.join("run");
        Ok(Self {
            port: run.join("cpc.port"),
            token: Self::token_of(dir)?,
            lock: run.join("cpc.lock"),
        })
    }

    #[cfg(not(windows))]
    fn token_of(dir: &Path) -> io::Result<PathBuf> {
        Ok(dir.join("run").join("cpc.token"))
    }

    #[cfg(windows)]
    fn token_of(dir: &Path) -> io::Result<PathBuf> {
        let base = std::env::var_os("LOCALAPPDATA").ok_or_else(|| {
            io::Error::other("LOCALAPPDATA is not set: the CPC's token has no private place")
        })?;
        let tokens = PathBuf::from(base).join("Ferrite").join("tokens");
        Ok(tokens.join(Self::key(dir)?))
    }

    /// The name of the token's file on Windows: the hash of the CPC
    /// directory's full path, links and junctions resolved, so that the
    /// service element and its CPC find the same file however each was
    /// given the directory; on Windows without case, as `C:\CPC` and
    /// `c:\cpc` are one directory there.
    pub fn key(dir: &Path) -> io::Result<String> {
        let full = fs::canonicalize(dir)?;
        #[cfg(windows)]
        let full = std::ffi::OsString::from(full.to_string_lossy().to_lowercase());
        #[cfg(not(windows))]
        let full = full.into_os_string();
        Ok(format!("{:016x}.token", fnv1a(full.as_encoded_bytes())))
    }

    /// Opens the lock's file for the CPC process, made where it is not
    /// there (0600 on Unix), to be locked exclusively and held to the
    /// process's end.
    pub fn open_lock(&self) -> io::Result<File> {
        if let Some(run) = self.lock.parent() {
            fs::create_dir_all(run)?;
        }
        let mut options = OpenOptions::new();
        options.read(true).write(true).create(true).truncate(false);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
        options.open(&self.lock)
    }

    /// Writes the files for a CPC process that listens on `port` with
    /// `token`: first it removes a port a CPC left, so that a reader never
    /// pairs the new token with an old port, which another CPC may have
    /// now; then the token, a new file (0600 on Unix when it
    /// is created); then the port through a temporary file and a rename,
    /// so that a reader never sees half of it, and finds the token there
    /// already once it finds the port.
    pub fn write(&self, port: u16, token: &Token) -> io::Result<()> {
        for f in [&self.token, &self.port] {
            if let Some(parent) = f.parent() {
                fs::create_dir_all(parent)?;
            }
        }
        for f in [&self.port, &self.token] {
            match fs::remove_file(f) {
                Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
                _ => {}
            }
        }
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        // The user's alone by its mode on Unix; Windows has no mode, and
        // std sets no ACL, so the token lies in the user's profile there,
        // whose ACL keeps it private (`token_of`, D229 Q7).
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
        let mut file = options.open(&self.token)?;
        file.write_all(token.as_str().as_bytes())?;
        file.sync_all()?;
        let mut temporary = self.port.clone().into_os_string();
        temporary.push(".new");
        let temporary = PathBuf::from(temporary);
        fs::write(&temporary, port.to_string())?;
        rename(&temporary, &self.port)
    }

    /// Reads the port and the token, as the service element does at each
    /// opening; each file is closed at once, so that the CPC's rename of a
    /// new port does not fail on Windows. A new token never comes with the
    /// port of another process: the port is read again after the token, and
    /// where it is another by then, [`Files::write`] came between, and both
    /// are read once more. As that removes the old port before it writes a
    /// new token, an old port that is still there has its own token. Only
    /// where the new process has the very port of the old one can it come
    /// with the old token, or a part of the new one; the new process
    /// refuses those, and no other program gets them.
    pub fn read(&self) -> io::Result<(u16, String)> {
        self.read_with(|| {})
    }

    /// [`Files::read`], with `between` called after each first look at the
    /// port, for the tests.
    fn read_with(&self, mut between: impl FnMut()) -> io::Result<(u16, String)> {
        loop {
            let port = self.read_port()?;
            between();
            let token = fs::read_to_string(&self.token)?;
            if self.read_port()? == port {
                return Ok((port, token.trim().to_string()));
            }
        }
    }

    /// The port in its file.
    fn read_port(&self) -> io::Result<u16> {
        let port = fs::read_to_string(&self.port)?;
        port.trim().parse().map_err(|_| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                format!("{} has no port: {port:?}", self.port.display()),
            )
        })
    }

    /// Removes the port and the token, at the CPC process's end (D229
    /// Q10); the lock's file stays.
    pub fn remove(&self) -> io::Result<()> {
        for f in [&self.port, &self.token] {
            match fs::remove_file(f) {
                Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
                _ => {}
            }
        }
        Ok(())
    }
}

/// Renames `from` over `to`. On Windows the rename fails while a service
/// element has the file open to read it, which it does only briefly, so
/// it is tried again for up to 100 ms (D229 Q7).
fn rename(from: &Path, to: &Path) -> io::Result<()> {
    #[cfg(windows)]
    {
        let until = std::time::Instant::now() + std::time::Duration::from_millis(100);
        loop {
            match fs::rename(from, to) {
                Err(e)
                    if e.kind() == io::ErrorKind::PermissionDenied
                        && std::time::Instant::now() < until =>
                {
                    std::thread::sleep(std::time::Duration::from_millis(5));
                }
                done => return done,
            }
        }
    }
    #[cfg(not(windows))]
    fs::rename(from, to)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A directory of its own under the target directory's temporary one.
    fn scratch(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("ferrite-control-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn a_token_is_64_hex_digits_and_new_each_time() {
        let (a, b) = (Token::new().unwrap(), Token::new().unwrap());
        assert_eq!(a.as_str().len(), 64);
        assert!(a.as_str().bytes().all(|c| c.is_ascii_hexdigit()));
        assert_ne!(a.as_str(), b.as_str());
        assert!(a.matches(a.as_str()));
        assert!(!a.matches(b.as_str()));
        assert!(!a.matches(&a.as_str()[..63]));
        assert!(!a.matches(""));
        assert_eq!(format!("{a:?}"), "Token(..)");
    }

    #[test]
    fn fnv1a_of_the_reference_strings() {
        // The FNV reference values for "" and "a".
        assert_eq!(fnv1a(b""), 0xcbf2_9ce4_8422_2325);
        assert_eq!(fnv1a(b"a"), 0xaf63_dc4c_8601_ec8c);
        assert_eq!(fnv1a(b"foobar"), 0x8594_4171_f739_67e8);
    }

    #[test]
    fn the_key_is_the_same_by_any_path_to_the_directory() {
        let d = scratch("key");
        fs::create_dir_all(d.join("cpc")).unwrap();
        let a = Files::key(&d.join("cpc")).unwrap();
        let b = Files::key(&d.join("cpc").join("..").join("cpc")).unwrap();
        assert_eq!(a, b);
        assert_eq!(a.len(), 16 + ".token".len());
        assert_ne!(a, Files::key(&d).unwrap());
        fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn the_files_written_read_replaced_and_removed() {
        let d = scratch("files");
        let files = Files::of(&d).unwrap();
        assert_eq!(files.port, d.join("run").join("cpc.port"));
        // Files a CPC left are replaced.
        fs::create_dir_all(d.join("run")).unwrap();
        fs::write(&files.port, "1").unwrap();
        #[cfg(not(windows))]
        fs::write(&files.token, "old").unwrap();
        let token = Token::new().unwrap();
        files.write(4711, &token).unwrap();
        assert_eq!(files.read().unwrap(), (4711, token.as_str().to_string()));
        assert_eq!(fs::read_to_string(&files.port).unwrap(), "4711");
        let mut temporary = files.port.clone().into_os_string();
        temporary.push(".new");
        assert!(!PathBuf::from(temporary).exists());
        // The mode on Unix; on Windows the token's place in the profile
        // stands for it (`token_of`, D229 Q7; D228 Q10).
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(&files.token).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
        }
        // The lock's file, opened again as it is, stays.
        drop(files.open_lock().unwrap());
        assert_eq!(files.lock, d.join("run").join("cpc.lock"));
        files.open_lock().unwrap().try_lock().unwrap();
        files.remove().unwrap();
        assert!(!files.port.exists() && !files.token.exists());
        assert!(files.lock.exists());
        files.remove().unwrap();
        fs::write(&files.port, "x").unwrap();
        assert_eq!(files.read().unwrap_err().kind(), io::ErrorKind::InvalidData);
        fs::remove_dir_all(&d).unwrap();
    }

    /// A CPC process that starts replaces the files of one that was killed
    /// while a service element reads them: the old port never comes with
    /// the new token, neither once both files are new nor while the new
    /// port is not there yet.
    #[test]
    fn files_replaced_while_they_are_read_are_of_one_process() {
        let d = scratch("replaced");
        let files = Files::of(&d).unwrap();
        let (old, new) = (Token::new().unwrap(), Token::new().unwrap());
        files.write(4711, &old).unwrap();
        let mut looks = 0;
        let read = files.read_with(|| {
            looks += 1;
            if looks == 1 {
                files.write(4712, &new).unwrap();
            }
        });
        assert_eq!(read.unwrap(), (4712, new.as_str().to_string()));
        assert_eq!(looks, 2);

        files.write(4711, &old).unwrap();
        let read = files.read_with(|| {
            files.write(4712, &new).unwrap();
            fs::remove_file(&files.port).unwrap();
        });
        assert_eq!(read.unwrap_err().kind(), io::ErrorKind::NotFound);
        files.remove().unwrap();
        fs::remove_dir_all(&d).unwrap();
    }
}
