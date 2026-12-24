//! The record of an SE that runs (D251 M2, Q4): how the user's programs
//! find the SEs on this host, and how they know that one still runs.
//!
//! An SE, `ferrite se` or that of `ferrite run --api`, holds an exclusive
//! lock on `run/se.lock` of its CPC directory ([`lock_file`]) from before
//! it listens to its process's end, and the system releases the lock
//! however the process ends. Once it has the lock, and before anything
//! else, it removes `run/se.address` ([`clear_address`]), and writes it
//! anew when it listens ([`write_address`]). So where the lock is held,
//! the file, if it is there, is of the SE that holds it: what a client
//! goes by ([`running_at`]).
//!
//! The [`Record`] in the user's directory of them ([`crate::places::run`]),
//! `<CPC>-<key>.<host>.toml`, `<key>` the hash of the CPC directory's path
//! ([`token::key`]) and `<host>` that of the host's identity ([`host_id`]),
//! only leads there: it names the CPC, its directory and where the SE
//! listened. It may be left behind by an SE that was killed, or by one that
//! had another directory of records.
//!
//! A client sends the SE's token only to an SE of its own user that runs:
//! it connects first, then sees that the lock is held, then that the
//! address it is connected to is the one in `run/se.address`, and then
//! sends the token on that connection. In another order the port could
//! have passed to another program between two of them. What stays open are
//! moments, in which a client takes another program for the SE: that
//! between an SE's lock and its removal of the file that an SE killed
//! before it left, where the program has the killed one's port by then;
//! and that between the client's connection and its look at the lock,
//! where the program gives the port up and an SE starts there. The
//! process's number is in the record for the user to read, never as proof:
//! another process may have it by now.
//!
//! The directory and its files are the user's alone (0700 and 0600 on
//! Unix); a directory or a file that is another's, that others can write,
//! or that is a link is not taken. No record holds a token or names its
//! file.

use std::fs::{self, File, OpenOptions, TryLockError};
use std::io::{self, Write};
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use serde::{Deserialize, Serialize};

use crate::token;

/// The lock's file of the CPC directory `dir`, `run/se.lock`. It stays
/// when the SE ends: a lock holds the file, not its name.
pub fn lock_file(dir: &Path) -> PathBuf {
    dir.join("run").join("se.lock")
}

/// What an SE that runs says of itself.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Record {
    /// The CPC's name.
    pub name: String,
    /// The CPC directory, its full path.
    pub directory: PathBuf,
    /// Where a client on this host connects, `HOST:PORT`: for an SE that
    /// listens on every address the loopback one.
    pub address: String,
    /// The name of the host the SE runs on ([`host`]), for the user to
    /// read.
    pub host: String,
    /// That host's identity ([`host_id`]), as a home directory may be
    /// shared between hosts.
    pub host_id: String,
    /// The SE's process, for the user to read.
    pub pid: u32,
    /// The SE's Ferrite version, for the user to read.
    pub ferrite: String,
}

/// This host's identity, a hash of the one its system keeps:
/// `/etc/machine-id` on Linux, or the host's name where there is none; the
/// platform's UUID on macOS, never the name, which may be the network's
/// there and change with it; the name on Windows, which is its own. An
/// error where the system does not tell.
pub fn host_id() -> io::Result<&'static str> {
    static ID: OnceLock<Option<String>> = OnceLock::new();
    ID.get_or_init(|| system_id().map(|id| token::hash(id.as_bytes())))
        .as_deref()
        .ok_or_else(|| io::Error::other("this host's identity cannot be read (ioreg)"))
}

#[cfg(target_os = "macos")]
fn system_id() -> Option<String> {
    let out = std::process::Command::new("/usr/sbin/ioreg")
        .args(["-rd1", "-c", "IOPlatformExpertDevice"])
        .stdin(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .output()
        .ok()?;
    // `"IOPlatformUUID" = "<the UUID>"`
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .find_map(|l| l.split_once("\"IOPlatformUUID\" = \""))
        .and_then(|(_, rest)| rest.split_once('"'))
        .map(|(id, _)| id.to_owned())
        .filter(|id| !id.is_empty())
}

#[cfg(windows)]
fn system_id() -> Option<String> {
    Some(host())
}

#[cfg(all(unix, not(target_os = "macos")))]
fn system_id() -> Option<String> {
    let id = fs::read_to_string("/etc/machine-id").unwrap_or_default();
    let id = id.trim();
    // `uninitialized`: a system in its first start (machine-id(5)).
    Some(if id.len() == 32 {
        id.to_owned()
    } else {
        host()
    })
}

/// This host's name; empty where the system gives none.
pub fn host() -> String {
    #[cfg(unix)]
    return rustix::system::uname()
        .nodename()
        .to_string_lossy()
        .into_owned();
    #[cfg(not(unix))]
    return std::env::var("COMPUTERNAME").unwrap_or_default();
}

/// `name` as a part of a file's name: any character but a letter, a digit,
/// `-` and `_` of ASCII as `_`.
fn part(name: &str) -> String {
    name.chars()
        .map(|c| match c {
            '-' | '_' => c,
            c if c.is_ascii_alphanumeric() => c,
            _ => '_',
        })
        .collect()
}

/// What the names of the records of the CPC directory `directory` on the
/// host `host_id` end with: the directory's key and the host, as another
/// host that shares the user's home may have a directory of the same path.
fn ending(directory: &Path, host_id: &str) -> io::Result<String> {
    Ok(format!("-{}.{host_id}.toml", token::key(directory)?))
}

impl Record {
    /// The record of an SE of this process; an error is [`host_id`]'s.
    pub fn of_this_process(
        name: &str,
        directory: &Path,
        address: SocketAddr,
        ferrite: &str,
    ) -> io::Result<Self> {
        Ok(Self {
            name: name.to_owned(),
            directory: directory.to_owned(),
            address: address.to_string(),
            host: host(),
            host_id: host_id()?.to_owned(),
            pid: std::process::id(),
            ferrite: ferrite.to_owned(),
        })
    }

    /// Writes the record to `dir`, made where it is not there: through a
    /// temporary file renamed, so that a reader never sees half of it. The
    /// record's file. Only the SE that holds the lock writes it. Those of
    /// the same CPC directory on this host under another name, left by an
    /// SE that was killed before the CPC was renamed, are removed, and
    /// those of this host whose CPC directory is gone.
    pub fn write(&self, dir: &Path) -> io::Result<PathBuf> {
        make(dir)?;
        let ending = ending(&self.directory, &self.host_id)?;
        let file = dir.join(part(&self.name) + &ending);
        for (path, r) in read(dir)? {
            let gone = fs::symlink_metadata(&r.directory)
                .is_err_and(|e| e.kind() == io::ErrorKind::NotFound);
            let of_the_cpc = path != file && path.to_string_lossy().ends_with(&ending);
            if of_the_cpc || (gone && r.host_id == self.host_id) {
                let _ = fs::remove_file(path);
            }
        }
        let text = toml::to_string(self).map_err(io::Error::other)?;
        replace(&file, &text)?;
        Ok(file)
    }

    /// Whether the record is one of this host; else an error that names
    /// the host it is of.
    pub fn here(&self) -> Result<(), String> {
        if self.host_id == host_id().map_err(|e| e.to_string())? {
            return Ok(());
        }
        Err(format!(
            "{}'s SE runs on another host, {}",
            self.name, self.host
        ))
    }
}

/// The records in `dir`, by the CPC's name and its directory: none where
/// `dir` is not there. A file that is not the user's alone, or is no
/// record, is passed over; an error is a `dir` that is not the user's
/// alone.
pub fn all(dir: &Path) -> io::Result<Vec<Record>> {
    match fs::symlink_metadata(dir) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(e),
        Ok(m) => private(dir, &m, Kind::Directory)?,
    }
    let mut records: Vec<Record> = read(dir)?.into_iter().map(|(_, r)| r).collect();
    records.sort_by(|a, b| (&a.name, &a.directory).cmp(&(&b.name, &b.directory)));
    Ok(records)
}

/// The files of `dir` that are the user's alone and records, with them.
fn read(dir: &Path) -> io::Result<Vec<(PathBuf, Record)>> {
    Ok(fs::read_dir(dir)?
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.extension().is_some_and(|e| e == "toml"))
        .filter_map(|path| {
            let m = fs::symlink_metadata(&path).ok()?;
            private(&path, &m, Kind::File).ok()?;
            let record = toml::from_str(&fs::read_to_string(&path).ok()?).ok()?;
            Some((path, record))
        })
        .collect())
}

/// The file of the CPC directory `dir` that says where its SE listens, as
/// long as the lock is held: the address a client on this host connects
/// to, and the host's identity.
pub fn address_file(dir: &Path) -> PathBuf {
    dir.join("run").join("se.address")
}

/// Removes the file of an SE of `dir` that was killed: what the SE that has
/// the lock does before anything else.
pub fn clear_address(dir: &Path) -> io::Result<()> {
    let path = address_file(dir);
    match fs::remove_file(&path) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => Err(named(&path, e)),
        _ => Ok(()),
    }
}

/// Says that the SE of `dir`, which has the lock, is reached at `address`.
pub fn write_address(dir: &Path, address: SocketAddr) -> io::Result<()> {
    let path = address_file(dir);
    replace(&path, &format!("{address} {}\n", host_id()?)).map_err(|e| named(&path, e))
}

/// Opens the lock's file of the CPC directory `dir` for its SE, made where
/// it is not there, the user's alone.
pub fn open_lock(dir: &Path) -> io::Result<File> {
    let path = lock_file(dir);
    if let Some(run) = path.parent() {
        fs::create_dir_all(run)?;
    }
    match private_new(&path) {
        Ok(file) => return Ok(file),
        Err(e) if e.kind() != io::ErrorKind::AlreadyExists => return Err(e),
        Err(_) => {}
    }
    private(&path, &fs::symlink_metadata(&path)?, Kind::File)?;
    OpenOptions::new().read(true).write(true).open(&path)
}

/// Whether an SE of this user runs for the CPC directory `dir`: its lock
/// is held, on a file that is the user's alone. Asked after the
/// connection is made and before anything is sent on it. A lock that is
/// free is held for this look alone, and shared, so that two clients do
/// not take each other for the SE; an SE that starts just then tries
/// again.
pub fn running(dir: &Path) -> io::Result<()> {
    let path = lock_file(dir);
    let none = || {
        io::Error::new(
            io::ErrorKind::NotConnected,
            format!("no SE runs for {}", dir.display()),
        )
    };
    let metadata = match fs::symlink_metadata(&path) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Err(none()),
        other => other.map_err(|e| named(&path, e))?,
    };
    private(&path, &metadata, Kind::File)?;
    let file = File::open(&path).map_err(|e| named(&path, e))?;
    match file.try_lock_shared() {
        Err(TryLockError::WouldBlock) => Ok(()),
        Ok(()) => Err(none()),
        Err(TryLockError::Error(e)) => Err(named(&path, e)),
    }
}

/// Whether the SE that runs for the CPC directory `dir` is the one at
/// `address`, to which the caller is connected and has sent nothing yet:
/// its lock is held ([`running`]), and then `run/se.address` names the
/// address on this host. In that order, as an SE that starts takes the
/// lock first and then removes the file it found.
pub fn running_at(dir: &Path, address: SocketAddr) -> io::Result<()> {
    running(dir)?;
    let at = self::address(dir)?;
    if at == address {
        return Ok(());
    }
    Err(io::Error::new(
        io::ErrorKind::NotConnected,
        format!(
            "the SE of {} listens on {at}, not on {address}",
            dir.display()
        ),
    ))
}

/// The address at which the SE of the CPC directory `dir` says it is
/// reached on this host: where a client connects to while the SE runs
/// ([`running`]), whatever its record says.
pub fn address(dir: &Path) -> io::Result<SocketAddr> {
    let path = address_file(dir);
    let not_there = |why: String| Err(io::Error::new(io::ErrorKind::NotConnected, why));
    let m = match fs::symlink_metadata(&path) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            return not_there(format!(
                "the SE of {} says no address: it starts, or is not recorded (FE0844I)",
                dir.display()
            ));
        }
        other => other.map_err(|e| named(&path, e))?,
    };
    private(&path, &m, Kind::File)?;
    let text = fs::read_to_string(&path).map_err(|e| named(&path, e))?;
    let (at, host) = text.trim_end().split_once(' ').unwrap_or_default();
    if host != host_id()? {
        return not_there(format!("the SE of {} runs on another host", dir.display()));
    }
    at.parse()
        .map_err(|_| named(&path, io::Error::other("it holds no address")))
}

fn named(path: &Path, e: io::Error) -> io::Error {
    io::Error::new(e.kind(), format!("{}: {e}", path.display()))
}

/// Makes the directory `dir` and those above it, the user's alone, and
/// sees that one that was there is.
fn make(dir: &Path) -> io::Result<()> {
    let mut builder = fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    builder.create(dir).map_err(|e| named(dir, e))?;
    private(dir, &fs::symlink_metadata(dir)?, Kind::Directory)
}

/// Writes `text` to the file `path`, the user's alone: through a temporary
/// file renamed, so that a reader never sees half of it.
fn replace(path: &Path, text: &str) -> io::Result<()> {
    let temporary = path.with_extension(format!("new-{}", std::process::id()));
    match fs::remove_file(&temporary) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
        _ => {}
    }
    let written = private_new(&temporary)
        .and_then(|mut f| f.write_all(text.as_bytes()))
        .and_then(|()| fs::rename(&temporary, path));
    if written.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    written
}

/// Makes the file `path` new, the user's alone.
fn private_new(path: &Path) -> io::Result<File> {
    let mut options = OpenOptions::new();
    options.read(true).write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    options.open(path)
}

/// What [`private`] wants a path to be.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Directory,
    File,
}

/// Whether `path`, of the metadata `m`, not followed, is a directory or a
/// file of the user's alone: no link, and on Unix owned by the process's
/// effective user, without a permission for the group or others.
fn private(path: &Path, m: &fs::Metadata, kind: Kind) -> io::Result<()> {
    let bad = |why: String| {
        Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            format!("{}: {why}", path.display()),
        ))
    };
    let as_wanted = match kind {
        Kind::Directory => m.is_dir(),
        Kind::File => m.is_file(),
    };
    if !as_wanted {
        return bad(match kind {
            Kind::Directory => "not a directory, or a link to one".into(),
            Kind::File => "not a file, or a link to one".into(),
        });
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::{MetadataExt, PermissionsExt};
        if m.uid() != rustix::process::geteuid().as_raw() {
            return bad("another user owns it".into());
        }
        let mode = m.permissions().mode() & 0o777;
        if mode & 0o077 != 0 {
            return bad(format!("its mode {mode:03o} is open to others"));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Scratch(PathBuf);

    impl Scratch {
        fn new(name: &str) -> Self {
            let d = std::env::temp_dir()
                .join(format!("ferrite-se-record-{}-{name}", std::process::id()));
            let _ = fs::remove_dir_all(&d);
            fs::create_dir_all(d.join("cpc")).unwrap();
            Self(d)
        }

        fn record(&self, name: &str) -> Record {
            let directory = fs::canonicalize(self.0.join("cpc")).unwrap();
            let address = "127.0.0.1:9950".parse().unwrap();
            Record::of_this_process(name, &directory, address, "0").unwrap()
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn a_record_written_and_read() {
        let s = Scratch::new("write");
        let run = s.0.join("state/run");
        assert_eq!(all(&run).unwrap(), []);
        let old = s.record("OLD/1");
        let file = old.write(&run).unwrap();
        let name = file.file_name().unwrap().to_string_lossy().into_owned();
        assert!(name.starts_with("OLD_1-"), "{name}");
        assert_eq!(all(&run).unwrap(), [old]);
        // The CPC was renamed: its directory has one record; another
        // host's stays.
        let mut far = s.record("FAR");
        far.host_id = "elsewhere".into();
        let far = far.write(&run).unwrap();
        let record = s.record("MVS1");
        record.write(&run).unwrap();
        assert_eq!(all(&run).unwrap().len(), 2);
        fs::remove_file(far).unwrap();
        let file = record.write(&run).unwrap();
        assert_eq!(all(&run).unwrap(), std::slice::from_ref(&record));
        assert_eq!(record.write(&run).unwrap(), file);
        assert_eq!(fs::read_dir(&run).unwrap().count(), 1);
        // One whose CPC directory is gone goes with the next one written.
        fs::create_dir(s.0.join("gone")).unwrap();
        let mut gone = s.record("GONE");
        gone.directory = fs::canonicalize(s.0.join("gone")).unwrap();
        gone.write(&run).unwrap();
        fs::remove_dir(s.0.join("gone")).unwrap();
        assert_eq!(all(&run).unwrap().len(), 2);
        record.write(&run).unwrap();
        assert_eq!(all(&run).unwrap(), std::slice::from_ref(&record));
        // What is no record is passed over.
        fs::write(run.join("x.toml"), "name = 1\n").unwrap();
        assert_eq!(all(&run).unwrap(), [record]);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = |p: &Path| fs::metadata(p).unwrap().permissions().mode() & 0o777;
            assert_eq!((mode(&run), mode(&file)), (0o700, 0o600));
            fs::set_permissions(&file, fs::Permissions::from_mode(0o644)).unwrap();
            assert_eq!(all(&run).unwrap(), []);
            fs::set_permissions(&run, fs::Permissions::from_mode(0o755)).unwrap();
            assert!(all(&run).is_err());
            assert!(s.record("MVS1").write(&run).is_err());
            let link = s.0.join("link");
            fs::set_permissions(&run, fs::Permissions::from_mode(0o700)).unwrap();
            std::os::unix::fs::symlink(&run, &link).unwrap();
            assert!(all(&link).is_err());
        }
    }

    #[test]
    fn a_record_of_another_host_names_it() {
        let s = Scratch::new("host");
        let mut record = s.record("MVS1");
        assert_eq!(record.here(), Ok(()));
        // The host's name may change while the SE runs.
        record.host = "elsewhere".into();
        assert_eq!(record.here(), Ok(()));
        record.host_id = "another".into();
        let e = record.here().unwrap_err();
        assert!(e.contains("runs on another host, elsewhere"), "{e}");
        assert_eq!(host_id().unwrap().len(), 16);
    }

    /// The lock alone does not say that the SE is at the address.
    #[test]
    fn an_se_runs_at_the_address_it_says() {
        let s = Scratch::new("at");
        let dir = s.0.join("cpc");
        let refused = |a: &str| {
            let e = running_at(&dir, a.parse().unwrap()).unwrap_err();
            assert_eq!(e.kind(), io::ErrorKind::NotConnected, "{e}");
            e.to_string()
        };
        let lock = open_lock(&dir).unwrap();
        let here = "127.0.0.1:9950".parse().unwrap();
        write_address(&dir, here).unwrap();
        assert!(refused("127.0.0.1:9950").contains("no SE runs"));
        lock.try_lock().unwrap();
        running_at(&dir, here).unwrap();
        assert_eq!(address(&dir).unwrap(), here);
        let e = refused("127.0.0.1:9951");
        assert!(
            e.contains("listens on 127.0.0.1:9950, not on 127.0.0.1:9951"),
            "{e}"
        );
        refused("[::1]:9950");
        clear_address(&dir).unwrap();
        clear_address(&dir).unwrap();
        assert!(refused("127.0.0.1:9950").contains("says no address"));
        write_address(&dir, here).unwrap();
        fs::write(address_file(&dir), "127.0.0.1:9950 another\n").unwrap();
        assert!(refused("127.0.0.1:9950").contains("another host"));
        fs::write(address_file(&dir), "").unwrap();
        refused("127.0.0.1:9950");
        fs::write(address_file(&dir), format!("x {}\n", host_id().unwrap())).unwrap();
        assert!(address(&dir).is_err());
        write_address(&dir, "[::1]:9950".parse().unwrap()).unwrap();
        running_at(&dir, "[::1]:9950".parse().unwrap()).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let open = fs::Permissions::from_mode(0o644);
            fs::set_permissions(address_file(&dir), open).unwrap();
            let e = running_at(&dir, "[::1]:9950".parse().unwrap()).unwrap_err();
            assert_eq!(e.kind(), io::ErrorKind::PermissionDenied, "{e}");
        }
    }

    #[test]
    fn an_se_runs_while_its_lock_is_held() {
        // On macOS a process is started for it, and has a copy of every
        // file open here, a lock of another test too, until it is `ioreg`.
        host_id().unwrap();
        let s = Scratch::new("lock");
        let dir = s.0.join("cpc");
        let none = |e: io::Error| assert_eq!(e.kind(), io::ErrorKind::NotConnected, "{e}");
        none(running(&dir).unwrap_err());
        let lock = open_lock(&dir).unwrap();
        none(running(&dir).unwrap_err());
        lock.try_lock().unwrap();
        running(&dir).unwrap();
        running(&dir).unwrap();
        drop(lock);
        none(running(&dir).unwrap_err());
        // The file stays, and the next SE takes it.
        let lock = open_lock(&dir).unwrap();
        lock.try_lock().unwrap();
        running(&dir).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let open = fs::Permissions::from_mode(0o644);
            fs::set_permissions(lock_file(&dir), open).unwrap();
            let e = running(&dir).unwrap_err();
            assert_eq!(e.kind(), io::ErrorKind::PermissionDenied, "{e}");
            assert!(open_lock(&dir).is_err());
        }
    }
}
